//! The rows Studio's Properties widget lists. It asks `members` for an instance's member
//! descriptors, builds an item for each that `visible` accepts and an item factory takes, and shows
//! an item while no selected instance hides it (all found by `renium-prep`, see its `Members`).
//! Studio calls them from its Qt main thread; here they run on the Lua job that holds the DataModel,
//! the first two once per class. None touches Qt or the widget's own unlocked cache: the engine state
//! they read is behind magic statics, atomics and the reflection cache's lock, and the factory maps
//! are filled once, as the widget is built.
use crate::trace::line;
use core::ffi::{CStr, c_char, c_void};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::mem::transmute;
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Clone, Copy, Deserialize)]
pub struct Rule {
    members: u32,
    visible: u32,
    free: u32,
    descriptor: u32,
    name: u32,
    standard: u32,
    attribute: u32,
    hides: u32,
    items: Items,
}

/// See `renium-prep`'s `Items`.
#[derive(Clone, Copy, Deserialize)]
struct Items {
    add_row: Option<u32>,
    maps: u32,
    lists: [u32; 2],
    slot: u32,
    id: u32,
    scalar: [u32; 2],
    types: [u32; 2],
}

/// A row's name, its engine `Reflection::PropertyDescriptor`, which lives as long as the process,
/// and the widget's `IPropertyDescriptor`, kept alive while the row is cached.
#[derive(Debug)]
pub struct Row {
    pub name: String,
    descriptor: usize,
    member: usize,
    control: usize,
}

impl Drop for Row {
    fn drop(&mut self) {
        // SAFETY: walk transferred one shared_ptr reference to this row.
        unsafe { crate::release_shared(self.control) };
    }
}

/// The slots of `IPropertyDescriptor` the widget edits a property through.
const READ_ONLY: u32 = 0x18;
const GET: u32 = 0x28;
const SET: u32 = 0x30;

/// The engine's variant: its type, the operations on what it holds (none, or the third destroys
/// it), and that.
#[repr(C)]
struct Variant {
    ty: usize,
    ops: *const [usize; 3],
    value: [usize; 8],
}

impl Row {
    pub fn read_only(&self) -> bool {
        // SAFETY: a member `walk` checked the interface of.
        unsafe { slot(self.member, READ_ONLY) as u8 != 0 }
    }

    /// The property's value on `instance` (its `shared_ptr<Instance>`), for a property scripts cannot
    /// reach. `f` reads it in place, or replaces it and asks for that to be set. The engine copies
    /// what it is given, so the replacement stays the caller's.
    pub fn value<T>(
        &self,
        instance: *const c_void,
        f: impl FnOnce(&mut [usize; 8]) -> (T, bool),
    ) -> T {
        // SAFETY: the widget's own calls, on the DataModel's job, for an instance of the row's class.
        unsafe {
            type Get = unsafe extern "C-unwind" fn(usize, *mut Variant, usize) -> *mut Variant;
            type Set = unsafe extern "C-unwind" fn(usize, usize, *const Variant);
            type Destroy = unsafe extern "C-unwind" fn(*mut u8);
            let method =
                |at: u32| *((*(self.member as *const usize) + at as usize) as *const usize);
            let instance = *(instance as *const usize);
            let mut v: Variant = std::mem::zeroed();
            transmute::<usize, Get>(method(GET))(self.member, &mut v, instance);
            let held = v.value;
            let (out, set) = f(&mut v.value);
            if set {
                transmute::<usize, Set>(method(SET))(self.member, instance, &v);
                v.value = held;
            }
            if !v.ops.is_null() {
                transmute::<usize, Destroy>((*v.ops)[2])(v.value.as_mut_ptr().cast());
            }
            out
        }
    }
}

static RULE: OnceLock<(usize, Rule)> = OnceLock::new();
/// Proof only (`RENIUM_MEMBER_RECHECK`): every describe walks again and must agree.
pub static RECHECK: AtomicBool = AtomicBool::new(false);
static ROWS: Mutex<BTreeMap<String, Option<Arc<[Row]>>>> = Mutex::new(BTreeMap::new());
/// Proof only (`RENIUM_MEMBER_FAULT=<class>`): that class's members are checked at a pointer past
/// their vtable's, a wrong vtable.
static FAULT: OnceLock<String> = OnceLock::new();

pub fn install(base: usize, rule: Option<Rule>) {
    RECHECK.store(std::env::var_os("RENIUM_MEMBER_RECHECK").is_some(), Relaxed);
    if let Ok(class) = std::env::var("RENIUM_MEMBER_FAULT") {
        let _ = FAULT.set(class);
    }
    if let Some(rule) = rule {
        // A selection in the invisible Properties tree needlessly loads all class
        // descriptions. Only its Qt row lookup returns null. rows() and plugins
        // still use the original descriptors and factories.
        if !cfg!(feature = "oracle")
            && crate::headless::no_shell()
            && crate::speed::Speed::Descriptions.on()
            && let Some(at) = rule.items.add_row
        {
            // SAFETY: prep found a five-byte call followed by a null check.
            unsafe { crate::net::patch_code(base + at as usize, &[0xb8, 0, 0, 0, 0]) };
        }
        let _ = RULE.set((base, rule));
    }
}

/// Which of `rows` the widget hides for `instance` (its `shared_ptr<Instance>`) as it is now, added
/// to what it hides for the instances before it.
pub fn hide(instance: *const c_void, rows: &[Row], hidden: &mut [bool]) {
    let Some((_, r)) = RULE.get() else { return };
    // SAFETY: a live Instance, and its own class's descriptors, on the DataModel's job.
    unsafe {
        type Hides = unsafe extern "C-unwind" fn(usize, usize) -> bool;
        let this = *(instance as *const usize);
        let hides = *((*(this as *const usize) + r.hides as usize) as *const Hides);
        for (row, hidden) in rows.iter().zip(hidden) {
            *hidden = *hidden || hides(this, row.descriptor);
        }
    }
}

/// The rows Studio's widget builds for the class of `instance` (its `shared_ptr<Instance>`), or None
/// to list every readable property: no rule, or a member of a kind the rule was not derived for.
pub fn rows(class: &str, instance: *const c_void) -> Option<Arc<[Row]>> {
    let cached = ROWS.lock().unwrap().get(class).cloned();
    if let Some(rows) = &cached
        && !RECHECK.load(Relaxed)
    {
        return rows.clone();
    }
    let rows: Option<Arc<[Row]>> = walk(class, instance).map(Into::into);
    let names = |rows: &Option<Arc<[Row]>>| {
        let rows = rows.as_ref()?;
        Some(rows.iter().map(|r| r.name.clone()).collect::<Vec<_>>())
    };
    if let Some(prior) = cached
        && names(&prior) != names(&rows)
    {
        line(format_args!(
            "properties: recheck: {class} differs from {prior:?}"
        ));
    }
    (ROWS.lock().unwrap()).insert(class.into(), rows.clone());
    rows
}

fn walk(class: &str, instance: *const c_void) -> Option<Vec<Row>> {
    let &(base, r) = RULE.get()?;
    let at = |rva: u32| base + rva as usize;
    let start = std::time::Instant::now();
    let mut list = [0usize; 3];
    // SAFETY: the widget's own call, (out vector, &shared_ptr<Instance>), on the DataModel's job;
    // each member is checked by its vtable's RTTI before any call through it.
    unsafe {
        type Members = unsafe extern "C-unwind" fn(*mut [usize; 3], *const c_void);
        type Visible = unsafe extern "C-unwind" fn(usize, *const [usize; 2]) -> bool;
        transmute::<usize, Members>(at(r.members))(&mut list, instance);
        let count = (list[1] - list[0]) / 16;
        let items = std::slice::from_raw_parts(list[0] as *const [usize; 2], count);
        let mut rows = Some(Vec::new());
        let (mut released, mut kinds) = (0, Vec::<(&CStr, u32)>::new());
        let wrong = FAULT.get().is_some_and(|c| c == class) as usize * 8;
        for item in items {
            let found = kind(base, &r, item[0] + wrong);
            if let Ok((_, td)) = found {
                let td = CStr::from_ptr((td + 16) as *const c_char);
                match kinds.iter_mut().find(|k| k.0 == td) {
                    Some(k) => k.1 += 1,
                    None => kinds.push((td, 1)),
                }
            }
            match found.map(|k| k.0) {
                Ok(true) => {
                    if let Some(rows) = &mut rows
                        && transmute::<usize, Visible>(at(r.visible))(0, item)
                    {
                        let descriptor = slot(item[0], r.descriptor);
                        if has_item(base, &r.items, slot(item[0], r.items.slot), descriptor) {
                            rows.push(Row {
                                name: String::from_utf8_lossy(property_name(descriptor))
                                    .into_owned(),
                                descriptor,
                                member: item[0],
                                control: item[1],
                            });
                            continue; // the row keeps this reference
                        }
                    }
                }
                Ok(false) => {}
                Err(vtable) => {
                    if rows.take().is_some() {
                        line(format_args!(
                            "properties: fault: {class} member vtable {vtable:#x} is no kind the rule knows; every readable property listed"
                        ));
                    }
                }
            }
            released += crate::release_shared(item[1]) as u32;
        }
        if list[0] != 0 {
            free(list[0], (list[2] - list[0]) & !15);
        }
        let us = start.elapsed().as_micros();
        line(format_args!(
            "properties: {class} {count} members {kinds:?}, {released} released to zero, buffer freed, {us} us, rows {:?}",
            rows.as_ref()
                .map(|r| r.iter().map(|r| &r.name).collect::<Vec<_>>()),
        ));
        rows
    }
}

/// Frees the `n` bytes a vector or string of the engine holds at `p`: a big block keeps its
/// allocation's start just before it.
pub unsafe fn free(p: usize, n: usize) {
    // SAFETY: caller contract.
    unsafe {
        if n >= 0x1000 {
            release(*(p as *const usize).sub(1), n + 0x27);
        } else {
            release(p, n);
        }
    }
}

/// Frees `n` bytes that the engine has allocated at `p`.
pub unsafe fn release(p: usize, n: usize) {
    type Free = unsafe extern "C-unwind" fn(usize, usize);
    if let Some((base, r)) = RULE.get() {
        // SAFETY: caller contract.
        unsafe { transmute::<usize, Free>(base + r.free as usize)(p, n) };
    }
}

/// The object `this`'s virtual getter at `slot`.
unsafe fn slot(this: usize, slot: u32) -> usize {
    unsafe {
        let method = *((*(this as *const usize) + slot as usize) as *const usize);
        transmute::<usize, unsafe extern "C-unwind" fn(usize) -> usize>(method)(this)
    }
}

/// Whether the widget has an item factory for a property of the type `ty`.
unsafe fn has_item(base: usize, r: &Items, ty: usize, descriptor: usize) -> bool {
    // An MSVC unordered_map's list: its end node, then (next, previous, key, value) nodes. The
    // maps are empty until the widget exists, which says nothing of the property.
    let listed = |list: u32, found: &dyn Fn(*const usize) -> bool| unsafe {
        let end = *((base + (r.maps + list) as usize) as *const *const *const usize);
        let first = *end;
        let mut node = first;
        while node != end.cast() && !found(node.add(2)) {
            node = *node.cast::<*const usize>();
        }
        node != end.cast() || first == end.cast()
    };
    let id = unsafe { *((ty + r.id as usize) as *const u32) };
    unsafe {
        (r.scalar.iter()).any(|&at| *((ty + at as usize) as *const bool))
            || (r.types.iter()).any(|&f| {
                transmute::<usize, unsafe extern "C-unwind" fn() -> usize>(base + f as usize)()
                    == ty
            })
            || listed(r.lists[0], &|key| *key.cast::<u32>() == id)
            || listed(r.lists[1], &|key| *key == descriptor)
    }
}

/// Whether the object at `this` is a StandardPropertyDescriptor (true) or an
/// AttributePropertyDescriptor (false), and its type descriptor, by its vtable's RTTI: the complete
/// object locator before it must lie in the image and name itself; a standard one lists that type
/// among its bases.
unsafe fn kind(base: usize, r: &Rule, this: usize) -> Result<(bool, usize), usize> {
    let u32_at = |p: usize| unsafe { *(p as *const u32) as usize };
    let vtable = unsafe { *(this as *const usize) };
    let size = u32_at(base + u32_at(base + 0x3c) + 0x50);
    let inside = |p: usize| p >= base && p < base + size;
    let col = if inside(vtable) {
        unsafe { *(vtable as *const usize).sub(1) }
    } else {
        0
    };
    if !inside(col) || u32_at(col) != 1 || u32_at(col + 20) != col - base {
        return Err(vtable);
    }
    let td = base + u32_at(col + 12);
    if td == base + r.attribute as usize {
        return Ok((false, td));
    }
    let hierarchy = base + u32_at(col + 16);
    let bases = base + u32_at(hierarchy + 12);
    let standard = (0..u32_at(hierarchy + 8))
        .any(|i| u32_at(base + u32_at(bases + 4 * i)) == r.standard as usize);
    if standard {
        Ok((true, td))
    } else {
        Err(vtable)
    }
}

/// # Safety
/// `descriptor` is a Reflection property descriptor. Studio keeps it and its name
/// for the life of the engine.
pub(crate) unsafe fn property_name(descriptor: usize) -> &'static [u8] {
    let Some((_, r)) = RULE.get() else { return &[] };
    unsafe { string_bytes(*((descriptor + r.name as usize) as *const usize)) }
}

/// # Safety
/// `s` points to an MSVC std::string that stays alive and unchanged for the borrow.
pub(crate) unsafe fn string_bytes<'a>(s: usize) -> &'a [u8] {
    unsafe {
        let [len, cap] = [16, 24].map(|o| *((s + o) as *const usize));
        let text = if cap >= 16 {
            *(s as *const *const u8)
        } else {
            s as *const u8
        };
        std::slice::from_raw_parts(text, len)
    }
}
