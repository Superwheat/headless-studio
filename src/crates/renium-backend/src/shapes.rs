//! Meshes that an older Studio saved have collision shapes in an old format. Studio converts them
//! as it reads a place, mesh after mesh on one thread, and stops after three seconds. What is left
//! then it converts again for every test. Miner's Haven has 1,476 such meshes and 449 shapes. Here
//! each shape is converted once, on several threads, and Studio gets the result for every mesh.
use crate::task::{Local, completes};
use crate::{frame::detour, luau::language::given_by, speed::Speed, trace::line};
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use windows_sys::Win32::System::LibraryLoader::GetProcAddress;

/// An MSVC `std::string`.
type Text = [usize; 4];
/// Mass, centre and inertia, which older shapes do not have. The conversion only writes them.
type Weight = [f32; 13];
/// By where Studio keeps the old shape, and whether the mesh lacks a weight.
type Key = (usize, bool);
type Convert = unsafe extern "C-unwind" fn(*mut Text, *const Text, *mut Weight) -> *mut Text;
type All = unsafe extern "C-unwind" fn(usize, usize) -> usize;

static CONVERT: AtomicUsize = AtomicUsize::new(0);
static ALL: AtomicUsize = AtomicUsize::new(0);
static ENGINE: OnceLock<Engine> = OnceLock::new();

/// `each(root, visitor)` goes through the meshes below `root`. `data` is where a mesh keeps its
/// shape, and `text` the bytes there. `header` reads what a shape says about itself.
struct Engine {
    each: unsafe extern "C-unwind" fn(usize, *const Visitor),
    data: unsafe extern "C-unwind" fn(usize) -> usize,
    text: unsafe extern "C-unwind" fn(usize) -> *const Text,
    header: unsafe extern "C-unwind" fn(*mut Header, *const [usize; 2], usize) -> *const Header,
    weighs: unsafe extern "C-unwind" fn(usize) -> bool,
    shape: usize,
    allocate: unsafe extern "C-unwind" fn(usize) -> usize,
    free: unsafe extern "C-unwind" fn(usize),
}

#[repr(C)]
#[derive(Default)]
struct Header {
    valid: bool,
    block: bool,
    version: u32,
    rest: u32,
}

/// The engine's function object, with a reference to what it keeps.
#[repr(C)]
struct Visitor {
    keys: *mut Vec<Key>,
    room: [usize; 2],
    calls: &'static [unsafe extern "C-unwind" fn(*mut Vec<Key>, *const [usize; 2]); 1],
}

/// What Studio's walk through the meshes finds converted.
static READY: Local<Shapes> = Local::new();

#[derive(Default)]
struct Shapes(HashMap<Key, (Text, Weight)>);

impl Drop for Shapes {
    fn drop(&mut self) {
        for (text, _) in self.0.values() {
            // SAFETY: the engine made it. A block of a page or more has its start before the text.
            match *text {
                [_, _, _, ..16] => {}
                [at, _, _, ..0xFFF] => unsafe { (ENGINE.get().unwrap().free)(at) },
                [at, ..] => unsafe { (ENGINE.get().unwrap().free)(*((at - 8) as *const usize)) },
            }
        }
    }
}

/// # Safety
/// `F` is the type of the function at `address`.
unsafe fn function<F: Copy>(address: usize) -> F {
    // SAFETY: caller contract.
    unsafe { std::mem::transmute_copy(&address) }
}

/// # Safety
/// The addresses are the manifest's for the host image at `base`, and none of the functions runs.
pub unsafe fn install(base: usize, rule: &[u32; 10]) {
    if rule[0] == 0 || !Speed::Shapes.on() {
        return;
    }
    // SAFETY: `base` is the module.
    let export = |name: &std::ffi::CStr| unsafe { GetProcAddress(base as _, name.as_ptr().cast()) };
    let (Some(allocate), Some(free)) = (export(c"rbxAllocate"), export(c"rbxDeallocate")) else {
        return line(format_args!("shapes: Studio's memory has other names"));
    };
    let [convert, n, all, m, each, data, text, header, weighs, shape] = rule.map(|n| n as usize);
    // SAFETY: caller contract.
    unsafe {
        let _ = ENGINE.set(Engine {
            each: function(base + each),
            data: function(base + data),
            text: function(base + text),
            header: function(base + header),
            weighs: function(base + weighs),
            shape,
            allocate: function(allocate as *const () as usize),
            free: function(free as *const () as usize),
        });
        detour(base + convert, n, converted as *const () as usize, &CONVERT);
        detour(base + all, m, convert_all as *const () as usize, &ALL);
    }
}

unsafe fn convert(out: *mut Text, old: *const Text, weight: *mut Weight) -> *mut Text {
    // SAFETY: the engine's own function with its own arguments.
    unsafe { std::mem::transmute::<usize, Convert>(CONVERT.load(Relaxed))(out, old, weight) }
}

unsafe fn bytes<'a>(text: *const Text) -> &'a [u8] {
    // SAFETY: a live `std::string`, whose text is in place up to 15 bytes.
    unsafe {
        let [at, _, len, room] = *text;
        std::slice::from_raw_parts(if room > 15 { at as _ } else { text.cast() }, len)
    }
}

unsafe extern "C-unwind" fn visit(keys: *mut Vec<Key>, mesh: *const [usize; 2]) {
    let engine = ENGINE.get().unwrap();
    // SAFETY: Studio's walk hands over a mesh, which it holds and has locked for writing.
    unsafe {
        let [mesh, _] = *mesh;
        let text = (engine.text)((engine.data)(mesh + engine.shape));
        let old = bytes(text);
        let (mut header, view) = (Header::default(), [old.as_ptr() as usize, old.len()]);
        // The same shapes as Studio converts.
        let h = &*(engine.header)(&mut header, &view, 0);
        if h.valid && !h.block && (3..8).contains(&h.version) {
            (*keys).push((text as usize, !(engine.weighs)(mesh)));
        }
    }
}

unsafe extern "C-unwind" fn convert_all(root: usize, wanted: usize) -> usize {
    let mut shapes = Shapes::default();
    if wanted as u8 != 0 {
        let mut keys = Vec::new();
        let visitor = Visitor {
            keys: &mut keys,
            room: [0; 2],
            calls: &[visit],
        };
        // SAFETY: the engine's own walk over the place that it is about to go through.
        unsafe { (ENGINE.get().unwrap().each)(root, &visitor) };
        let meshes = keys.len();
        keys.sort_unstable();
        keys.dedup();
        if meshes > 1 {
            let started = std::time::Instant::now();
            // SAFETY: the caller keeps the place locked until Studio's own walk is over.
            shapes = unsafe { ready(&keys) };
            line(format_args!(
                "shapes: {} for {meshes} meshes converted, {:?}",
                shapes.0.len(),
                started.elapsed()
            ));
        }
    }
    // SAFETY: the engine's own function with its own arguments.
    let walk = || unsafe { std::mem::transmute::<usize, All>(ALL.load(Relaxed))(root, wanted) };
    if shapes.0.is_empty() {
        return walk();
    }
    READY.with(shapes, walk).0
}

unsafe fn ready(keys: &[Key]) -> Shapes {
    let next = AtomicUsize::new(0);
    let work = || {
        let mut made = Vec::new();
        while let Some(&key) = keys.get(next.fetch_add(1, Relaxed)) {
            let (mut out, mut weight) = ([0; 4], [0.; 13]);
            let of = if key.1 {
                &raw mut weight
            } else {
                std::ptr::null_mut()
            };
            // SAFETY: caller contract. The conversion only reads the old shape. Studio throws at a
            // damaged one. Its own walk comes to that and knows what to do.
            let good = unsafe {
                completes(|| {
                    convert(&mut out, key.0 as *const Text, of);
                })
            };
            if good {
                made.push((key, (out, weight)));
            }
        }
        made
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    std::thread::scope(|scope| {
        // Not on this one, which is a task of Studio's and may change threads.
        let threads: Vec<_> = (0..threads.min(keys.len()))
            .filter_map(|_| std::thread::Builder::new().spawn_scoped(scope, work).ok())
            .collect();
        let made = threads.into_iter().flat_map(|t| t.join().unwrap());
        Shapes(made.collect())
    })
}

/// Studio converts one mesh's shape.
unsafe extern "C-unwind" fn converted(
    out: *mut Text,
    old: *const Text,
    weight: *mut Weight,
) -> *mut Text {
    let key = (old as usize, !weight.is_null());
    let ready = READY.get(|ready| ready.0.get(&key).copied()).flatten();
    // SAFETY: the engine's own arguments, and a text in its own memory for it to keep. Ours stays
    // until the walk that this is in is over.
    unsafe {
        let Some((new, of)) = ready else {
            return convert(out, old, weight);
        };
        *out = given_by(ENGINE.get().unwrap().allocate, bytes(&new));
        if !weight.is_null() {
            *weight = of;
        }
        out
    }
}
