//! Roblox sends the settings of all its programs, and Studio knows less than half of them. For each
//! of the other 22,000 the engine keeps an object, its name and its value: 5 MB in every process.
//! Until something looks for such a name, all that goes over the settings passes these by. So in
//! headless only the hash of the name and the value stay, equal ones once, and the engine sets one
//! as it always did when it looks for the name.
use crate::speed::Speed;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, atomic::AtomicUsize, atomic::Ordering::*};

/// See `Unknown` in renium-prep.
#[derive(Default, Deserialize)]
pub struct Rules {
    set: u32,
    #[serde(default)]
    pub entry: u32,
    search: [u32; 2],
    read: [u32; 2],
    lock: [u32; 3],
}

/// An MSVC `std::string`.
type Text = [usize; 4];

/// What the engine was told: the value with a NUL behind it, who may change it, and what it passes on
/// to those who listen.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Set(Box<[u8]>, u32, u32, u8);

type SetNow = unsafe extern "C-unwind" fn(usize, *const Text, *const Text, u32, u32, u8) -> bool;
type Search = unsafe extern "C-unwind" fn(usize, *mut [usize; 2], *const Text, u64) -> usize;
type Read = unsafe extern "C-unwind" fn(usize, *const Text) -> i32;
type Lock = unsafe extern "C-unwind" fn(usize);

static SET: AtomicUsize = AtomicUsize::new(0);
static SEARCH: AtomicUsize = AtomicUsize::new(0);
static READ: AtomicUsize = AtomicUsize::new(0);
static LOCK: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
/// The engine's settings, which begin with the map of their names.
static SETTINGS: AtomicUsize = AtomicUsize::new(0);
/// The values by the hashes of their names, and each of them once.
type Kept = (BTreeMap<u64, Arc<Set>>, BTreeSet<Arc<Set>>);
static KEPT: Mutex<Kept> = Mutex::new((BTreeMap::new(), BTreeSet::new()));

pub fn install(base: usize, rules: &Rules) {
    let at = |rva: u32| base + rva as usize;
    // Counting flags for a new player needs this lock even when every flag is kept.
    let lock = match rules.lock {
        [0, ..] if crate::fixed::known() => [
            crate::fixed::at(0x33e5b70),
            crate::fixed::at(0x33e5c10),
            0x40,
        ],
        [lock, unlock, part] => [at(lock), at(unlock), part as usize],
    };
    for (to, n) in LOCK.iter().zip(lock) {
        to.store(n, Relaxed);
    }
    if rules.set == 0 || !crate::headless::no_shell() || !Speed::Unknown.on() {
        return;
    }
    // SAFETY: functions and one call of the host image, before any of it has run.
    unsafe {
        let [search, prologue] = rules.search;
        let hook = look as Search as usize;
        crate::frame::detour(at(search), prologue as usize, hook, &SEARCH);
        let [read, prologue] = rules.read;
        let hook = read_locked as Read as usize;
        crate::frame::detour(at(read), prologue as usize, hook, &READ);
        crate::frame::redirect_call(base, at(rules.set), set as SetNow as usize, &SET);
    }
}

unsafe fn bytes<'a>(text: *const Text) -> &'a [u8] {
    // SAFETY: the caller's string, which has its text in place up to 15 bytes.
    unsafe {
        let [at, _, len, room] = *text;
        let at = if room > 15 {
            at as *const u8
        } else {
            text.cast()
        };
        std::slice::from_raw_parts(at, len)
    }
}

/// The engine sets something, with its lock held. It answers whether it knew the name.
unsafe extern "C-unwind" fn set(
    settings: usize,
    name: *const Text,
    value: *const Text,
    by: u32,
    kind: u32,
    tell: u8,
) -> bool {
    // SAFETY: the engine's own call and functions.
    unsafe {
        let text = bytes(name);
        // One with a `_` may be the filter of another. And the engine changes those by 2 all at once.
        if by != 2 && !text.contains(&b'_') {
            // As the engine has it, FNV-1a.
            let hash = text.iter().fold(0xcbf29ce484222325u64, |hash, &b| {
                (hash ^ u64::from(b)).wrapping_mul(0x100000001b3)
            });
            let new = Set([bytes(value), &[0]].concat().into(), by, kind, tell);
            let mut kept = KEPT.lock().unwrap();
            let (names, values) = &mut *kept;
            match names.get(&hash) {
                Some(old) if **old == new => return true,
                Some(_) => {}
                None => {
                    let mut found = [0; 2];
                    let search = std::mem::transmute::<usize, Search>(SEARCH.load(Relaxed));
                    search(settings, &mut found, name, hash);
                    if found[1] == 0 {
                        SETTINGS.store(settings, Relaxed);
                        let one = values.get(&new).cloned().unwrap_or_else(|| {
                            let new = Arc::new(new);
                            values.insert(new.clone());
                            new
                        });
                        names.insert(hash, one);
                        return false;
                    }
                }
            }
        }
        std::mem::transmute::<usize, SetNow>(SET.load(Relaxed))(
            settings, name, value, by, kind, tell,
        )
    }
}

/// The engine's search in any map with names for keys. Those of the settings are only searched with
/// their lock held.
unsafe extern "C-unwind" fn look(
    map: usize,
    out: *mut [usize; 2],
    name: *const Text,
    hash: u64,
) -> usize {
    // SAFETY: the engine's own call.
    unsafe {
        if map == SETTINGS.load(Relaxed) {
            give(map, name, hash);
        }
        std::mem::transmute::<usize, Search>(SEARCH.load(Relaxed))(map, out, name, hash)
    }
}

#[cold]
unsafe fn give(settings: usize, name: *const Text, hash: u64) {
    let Some(set) = KEPT.lock().unwrap().0.remove(&hash) else {
        return;
    };
    let Set(value, by, kind, tell) = &*set;
    let len = value.len() - 1;
    let mut text = [value.as_ptr() as usize, 0, len, len];
    // SAFETY: the engine's own function, which copies the value.
    unsafe {
        if len < 16 {
            text = [0, 0, len, 15];
            std::ptr::copy_nonoverlapping(value.as_ptr(), text.as_mut_ptr().cast(), len);
        }
        let set = std::mem::transmute::<usize, SetNow>(SET.load(Relaxed));
        set(settings, name, &text, *by, *kind, *tell);
    }
}

/// # Safety
/// The caller has Studio's settings table and does not already hold its lock.
pub(crate) unsafe fn with_lock<T>(settings: usize, read: impl FnOnce() -> T) -> T {
    // SAFETY: the lock in Studio's settings table.
    unsafe { with_lock_at(settings + LOCK[2].load(Relaxed), read) }
}

/// # Safety
/// The caller has an initialized Studio lock that it does not already hold.
pub(crate) unsafe fn with_lock_at<T>(at: usize, read: impl FnOnce() -> T) -> T {
    // SAFETY: the engine's own functions. Its callers don't hold the lock.
    unsafe {
        std::mem::transmute::<usize, Lock>(LOCK[0].load(Relaxed))(at);
        let release = std::mem::transmute::<usize, Lock>(LOCK[1].load(Relaxed));
        let _done = crate::luau::Defer(|| release(at));
        read()
    }
}

/// The one function that searches the settings without their lock.
unsafe extern "C-unwind" fn read_locked(settings: usize, name: *const Text) -> i32 {
    // SAFETY: Studio's table and lookup function, as above.
    unsafe {
        with_lock(settings, || {
            std::mem::transmute::<usize, Read>(READ.load(Relaxed))(settings, name)
        })
    }
}
