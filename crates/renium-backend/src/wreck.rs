//! For finding faults, in no release (feature `wreck`): what is freed is written over at once and
//! kept for a while before its memory may be used again. Whoever still reads it gets a word that no
//! address can be and that names the block, so the crash comes there and then, and [`explain`]
//! tells what had been freed and by whom. Whoever still writes to it, or frees it twice, is told of
//! in `wreck-PID.txt` in the folder for temporary files, or in that of `RENIUM_WRECK_DIR`.
//!
//! It watches the engine's allocator, mimalloc, which Studio's C library and Qt use too, and this
//! library's own. The engine's pools, in which instances lie, give every block back to it. What
//! scripts leave behind lies in pages of Luau's, where it is kept for a while, too.
//!
//! `RENIUM_WRECK=0` leaves it off, `RENIUM_WRECK=try` does each of these wrongs once, to see it
//! told, and `RENIUM_WRECK_MB` says how much it keeps.
use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::io::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::*};
use std::sync::{Mutex, MutexGuard};
use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows_sys::Win32::System::Memory::*;
use windows_sys::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};

const MARK: u64 = 0xDB;
const FRAMES: usize = 10;
/// What is known of so many blocks, the last ones freed; of Luau's as many again.
const RECORDS: usize = 1 << 19;
const LUAU: u32 = 1 << 31;
/// Luau's allocator in the checked image. Also check the prologues before watching frees.
const LUAU_NEW: usize = 0x3ade0c0;
const SAVES: [u8; 15] = *b"\x48\x89\x5c\x24\x08\x48\x89\x6c\x24\x10\x48\x89\x74\x24\x18";
/// How much of each Luau machine's is kept.
const LUAU_KEEP: usize = 4 << 20;
const SHARDS: usize = 16;
const PLACES: usize = 1 << 16;
/// Anything larger goes back at once: Windows takes its pages.
const LARGE: usize = 1 << 20;

/// The `n`th word of the block freed as number `id`.
fn word(id: u32, n: usize) -> u64 {
    MARK << 56 | u64::from(id) << 24 | n as u64 & 0xFF_FFFF
}

#[derive(Clone, Copy)]
struct Record {
    id: u32,
    thread: u32,
    /// Where it is while it is kept.
    at: usize,
    size: usize,
    /// What its first word said: of an object, its class as far as it was still there.
    first: u64,
    frames: [usize; FRAMES],
}

#[derive(Clone, Copy)]
struct Held {
    at: usize,
    size: usize,
    id: u32,
    ours: bool,
}

/// The same of Luau's, with what its own function wants to know.
#[derive(Clone, Copy)]
struct Block {
    at: usize,
    size: usize,
    id: u32,
    function: usize,
    kind: usize,
    page: usize,
}

#[derive(Default)]
struct Kept {
    closing: bool,
    bytes: usize,
    blocks: VecDeque<Block>,
}

struct Ring {
    places: *mut Held,
    first: usize,
    len: usize,
    bytes: usize,
}
// SAFETY: its memory is only reached under the ring's lock.
unsafe impl Send for Ring {}

static ON: AtomicBool = AtomicBool::new(false);
static NEXT: AtomicU32 = AtomicU32::new(1);
static NEXT_LUAU: AtomicU32 = AtomicU32::new(1);
/// What the hooked places did, in the order of [`install`]'s list.
static OWN: [AtomicUsize; 6] = [const { AtomicUsize::new(0) }; 6];
static LUAU_KEPT: [Mutex<BTreeMap<usize, Kept>>; SHARDS] =
    [const { Mutex::new(BTreeMap::new()) }; SHARDS];
static POOLED: AtomicUsize = AtomicUsize::new(0);
static RECORD: AtomicUsize = AtomicUsize::new(0);
/// Objects of the engine in the first half; the many small things besides them don't push them out.
static RINGS: [Mutex<Ring>; 2 * SHARDS] = [const {
    Mutex::new(Ring {
        places: std::ptr::null_mut(),
        first: 0,
        len: 0,
        bytes: 0,
    })
}; 2 * SHARDS];
static KEEP: AtomicUsize = AtomicUsize::new(0);
static FREE: AtomicUsize = AtomicUsize::new(0);
static FREE_PREPARED: AtomicUsize = AtomicUsize::new(0);
static ROOM: AtomicUsize = AtomicUsize::new(0);
static IMAGE: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

struct Ours;
#[global_allocator]
static OURS: Ours = Ours;

// SAFETY: Rust's own allocator, whose blocks come back to it later.
unsafe impl GlobalAlloc for Ours {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        // The kept one goes back without its layout, which counts only for a wide alignment.
        if ON.load(Relaxed) && layout.align() <= 16 {
            unsafe { retire(at as usize, layout.size(), true) }
        } else {
            unsafe { System.dealloc(at, layout) }
        }
    }
}

fn reserve<T>(n: usize) -> *mut T {
    // SAFETY: fresh memory of its own, all zero.
    unsafe {
        VirtualAlloc(
            std::ptr::null(),
            n * size_of::<T>(),
            MEM_RESERVE | MEM_COMMIT,
            PAGE_READWRITE,
        )
        .cast()
    }
}

/// Before the engine makes anything of a place.
pub fn install(base: usize) {
    let set = |name| crate::trace::env(name);
    let how = set("RENIUM_WRECK").unwrap_or_default();
    if how == "0" {
        return;
    }
    let mb = set("RENIUM_WRECK_MB").and_then(|n| n.parse().ok());
    KEEP.store((mb.unwrap_or(192usize) << 20) / (2 * SHARDS), Relaxed);
    RECORD.store(reserve::<Record>(2 * RECORDS) as usize, Relaxed);
    for ring in &RINGS {
        ring.lock().unwrap().places = reserve(PLACES);
    }
    // SAFETY: the mapped host image, and exports of the loaded mimalloc. The hooks copy 14 bytes:
    // whole instructions of the first, which is checked, and nothing runs those of the second.
    unsafe {
        let pe = base + *((base + 0x3C) as *const u32) as usize;
        IMAGE[0].store(base, Relaxed);
        IMAGE[1].store(base + *((pe + 0x50) as *const u32) as usize, Relaxed);
        let dll = GetModuleHandleA(c"mimalloc.dll".as_ptr().cast());
        let of =
            |name: &std::ffi::CStr| GetProcAddress(dll, name.as_ptr().cast()).unwrap() as usize;
        ROOM.store(of(c"mi_usable_size"), Relaxed);
        let free = of(c"mi_free");
        let known = *b"\x48\x83\xec\x28\x4c\x8b\xd1\x48\x8b\xd1\x48\xc1\xea\x10";
        assert_eq!(*(free as *const [u8; 14]), known, "another mi_free");
        ON.store(true, Relaxed);
        let hook = freed as *const () as usize;
        crate::frame::detour(free, 14, hook, &FREE);
        crate::frame::detour(of(c"mi_free_prepared"), 14, hook, &FREE_PREPARED);
        let places: [(usize, &[u8], *const ()); 6] = [
            // luaM_freegco_, luaM_free_ and what frees a vector
            (0x3addda0, &SAVES, luau_freed::<0> as _),
            (0x3addd00, &SAVES, luau_freed::<1> as _),
            (
                0x3addf40,
                b"\x48\x89\x5c\x24\x08\x57\x48\x83\xec\x20\x48\x8b\x59\x20",
                luau_vector_freed as _,
            ),
            // luaM_realloc_ and close_state
            (0x3ade4f0, &SAVES, luau_moved as _),
            (
                0x3acb2f0,
                b"\x48\x89\x5c\x24\x08\x57\x48\x83\xec\x20\x48\x8b\x51\x38",
                luau_closed as _,
            ),
            // RSL::AtomicPoolArena's free
            (
                0x33e6650,
                b"\x48\x89\x54\x24\x10\x53\x48\x83\xec\x50\x48\x8b\x41\x28",
                pool_freed as _,
            ),
        ];
        let known = places.iter().all(|&(at, is, _)| {
            std::slice::from_raw_parts(crate::fixed::at(at) as *const u8, is.len()) == is
        });
        if known {
            for (&(at, is, hook), own) in places.iter().zip(&OWN) {
                crate::frame::detour(crate::fixed::at(at), is.len(), hook as usize, own);
            }
        }
        say(if known {
            "on\n"
        } else {
            "on, but not in Luau and pools\n"
        });
        if how == "try" {
            let make: extern "C" fn(usize) -> *mut u64 = std::mem::transmute(of(c"mi_malloc"));
            let free: extern "C" fn(*mut u64) = std::mem::transmute(free);
            std::thread::spawn(move || wrong(make, free));
        }
    }
}

/// Once the engine has started: write to freed memory, free it again, and follow an address in it.
unsafe fn wrong(make: extern "C" fn(usize) -> *mut u64, free: extern "C" fn(*mut u64)) {
    std::thread::sleep(std::time::Duration::from_secs(12));
    // SAFETY: none; that is what it is for.
    unsafe {
        let [a, b, c] = [0x208, 0x88, 0x40].map(|n| make(n));
        [a, b, c].into_iter().for_each(|at| free(at));
        a.add(3).write(5);
        free(b);
        // Push `a` out of what is kept.
        (0..200_000).for_each(|_| free(make(0x208)));
        let c = make(0x40);
        free(c);
        let to = std::hint::black_box(c.add(2).read_volatile() as *const u64);
        let pooled = POOLED.load(Relaxed);
        let of = |one: &Mutex<BTreeMap<usize, Kept>>| {
            let all = one.lock().unwrap_or_else(|e| e.into_inner());
            all.values().map(|kept| kept.blocks.len()).sum::<usize>()
        };
        let luau: usize = LUAU_KEPT.iter().map(of).sum();
        say(&format!(
            "{pooled} blocks came back from pools, {luau} of Luau's are kept\n"
        ));
        say(&format!("the try goes on, {:#x}\n", to.read_volatile()));
    }
}

unsafe extern "C" fn freed(at: usize) {
    if at != 0 {
        unsafe {
            let room: extern "C" fn(usize) -> usize = std::mem::transmute(ROOM.load(Relaxed));
            retire(at, room(at), false);
        }
    }
}

unsafe fn own<F: Copy>(n: usize) -> F {
    // SAFETY: one of the hooked functions, as the caller names it.
    unsafe { std::mem::transmute_copy(&OWN[n].load(Acquire)) }
}

/// The machine a Luau thread belongs to, and whether nobody else listens to what it allocates.
unsafe fn machine(state: usize) -> (usize, bool) {
    unsafe {
        let global = *((state + 0x20) as *const usize);
        let [freed, made] = [0x670, 0x6d0].map(|at| *((global + at) as *const usize));
        (global, freed == 0 && made == 0)
    }
}

/// Give back what was kept, on the machine's main thread: the one that freed it may be gone.
unsafe fn luau_give_back(global: usize, it: Block) {
    unsafe {
        look(it.at, it.size, it.id);
        let main = *((global + 0x1e8) as *const usize);
        own::<extern "C" fn(usize, usize, usize, usize, usize)>(it.function)(
            main, it.at, it.size, it.kind, it.page,
        );
    }
}

/// The first byte written there is 0, which means "nothing here" to whatever goes through a page.
unsafe extern "C" fn luau_freed<const N: usize>(
    state: usize,
    at: usize,
    size: usize,
    kind: usize,
    page: usize,
) {
    unsafe {
        let (global, alone) = machine(state);
        // Anything larger comes from mimalloc.
        if size.wrapping_sub(1) >= 1024 || !alone {
            type Free = extern "C" fn(usize, usize, usize, usize, usize);
            return own::<Free>(N)(state, at, size, kind, page);
        }
        let id = LUAU | NEXT_LUAU.fetch_add(1, Relaxed);
        mark(at, size, id, 0);
        let it = Block {
            at,
            size,
            id,
            function: N,
            kind,
            page,
        };
        let mut old = [None; 8];
        {
            let mut all = luau_kept(global);
            let kept = all.entry(global).or_default();
            if kept.closing {
                old[0] = Some(it);
            } else {
                kept.bytes += size;
                kept.blocks.push_back(it);
                // Not while it sweeps: with its last block a page goes, too, perhaps the next one.
                if *((global + 0x11) as *const u8) != 4 {
                    for to in &mut old {
                        if kept.bytes <= LUAU_KEEP {
                            break;
                        }
                        *to = kept.blocks.pop_front();
                        kept.bytes -= to.map_or(0, |it| it.size);
                    }
                }
            }
        }
        for it in old.into_iter().flatten() {
            luau_give_back(global, it);
        }
    }
}

fn luau_kept(global: usize) -> MutexGuard<'static, BTreeMap<usize, Kept>> {
    let one = &LUAU_KEPT[global / 0x1000 % SHARDS];
    one.lock().unwrap_or_else(|e| e.into_inner())
}

/// Written over, but not kept: a page full of vectors is swept without a look at the first byte.
unsafe extern "C" fn luau_vector_freed(state: usize, at: usize, page: usize) {
    unsafe {
        mark(at, 16, LUAU | NEXT_LUAU.fetch_add(1, Relaxed), 0);
        own::<extern "C" fn(usize, usize, usize)>(2)(state, at, page);
    }
}

/// What grows out of a small block leaves it behind, such as a thread's stack.
unsafe extern "C-unwind" fn luau_moved(
    state: usize,
    at: usize,
    size: usize,
    to: usize,
    kind: u8,
) -> usize {
    unsafe {
        if at == 0 || size.wrapping_sub(1) >= 1024 || !machine(state).1 {
            type Move = extern "C-unwind" fn(usize, usize, usize, usize, u8) -> usize;
            return own::<Move>(3)(state, at, size, to, kind);
        }
        type New = extern "C-unwind" fn(usize, usize, u8) -> usize;
        let new: New = std::mem::transmute(crate::fixed::at(LUAU_NEW));
        let made = new(state, to, kind);
        if made != 0 {
            std::ptr::copy_nonoverlapping(at as *const u8, made as *mut u8, size.min(to));
        }
        luau_freed::<1>(state, at, size, kind.into(), 0);
        made
    }
}

unsafe extern "C" fn luau_closed(state: usize) {
    unsafe {
        let global = machine(state).0;
        let blocks = {
            let mut all = luau_kept(global);
            let kept = all.entry(global).or_default();
            kept.closing = true;
            std::mem::take(&mut kept.blocks)
        };
        for it in blocks {
            luau_give_back(global, it);
        }
        own::<extern "C" fn(usize)>(4)(state);
        luau_kept(global).remove(&global);
    }
}

/// A pool keeps a block only as long as it counts some that are out; with none it frees it.
unsafe extern "C" fn pool_freed(
    pool: usize,
    at: usize,
    size: usize,
    align: usize,
    error: usize,
) -> usize {
    POOLED.fetch_add(1, Relaxed);
    unsafe {
        (*((pool + 0x18) as *const AtomicUsize)).store(0, Relaxed);
        type Free = extern "C" fn(usize, usize, usize, usize, usize) -> usize;
        own::<Free>(5)(pool, at, size, align, error)
    }
}

unsafe fn give_back(it: Held) {
    unsafe {
        if it.ours {
            System.dealloc(it.at as _, Layout::from_size_align_unchecked(it.size, 16));
        } else {
            std::mem::transmute::<usize, extern "C" fn(usize)>(FREE.load(Acquire))(it.at);
        }
    }
}

fn record(id: u32) -> *mut Record {
    let luau = if id & LUAU != 0 { RECORDS } else { 0 };
    (RECORD.load(Relaxed) as *mut Record).wrapping_add(luau + id as usize % RECORDS)
}

/// Note who frees it, which is `kept` there for now, and write over all of it.
unsafe fn mark(at: usize, size: usize, id: u32, kept: usize) -> u64 {
    // SAFETY: a block that its owner has just given up.
    unsafe {
        let words = std::slice::from_raw_parts_mut(at as *mut u64, size / 8);
        let first = words.first().copied().unwrap_or(0);
        *record(id) = Record {
            id,
            thread: GetCurrentThreadId(),
            at: kept,
            size,
            first,
            frames: here(),
        };
        for (n, to) in words.iter_mut().enumerate() {
            *to = word(id, n);
        }
        std::ptr::write_bytes((at + size / 8 * 8) as *mut u8, MARK as u8, size % 8);
        first
    }
}

unsafe fn retire(at: usize, size: usize, ours: bool) {
    // SAFETY: a block that its owner has just given up.
    unsafe {
        let first = if size < 8 { 0 } else { *(at as *const u64) };
        if first >> 56 == MARK && first & 0xFF_FFFF == 0 {
            let id = (first >> 24) as u32;
            let known = *record(id);
            if known.id == id && known.at == at {
                let mut text = format!("FREED TWICE: {}", about(id));
                stack(&mut text, &here());
                return say(&text);
            }
        }
        let id = NEXT.fetch_add(1, Relaxed) & !LUAU;
        mark(at, size, id, at);
        let it = Held { at, size, id, ours };
        if size > LARGE {
            (*record(id)).at = 0;
            return give_back(it);
        }
        let object = (IMAGE[0].load(Relaxed)..IMAGE[1].load(Relaxed)).contains(&(first as usize));
        let shard = GetCurrentThreadId() as usize / 4 % SHARDS + usize::from(!object) * SHARDS;
        let mut new = Some(it);
        while new.is_some() {
            let mut old = [None; 32];
            {
                let mut ring = RINGS[shard].lock().unwrap_or_else(|e| e.into_inner());
                let keep = KEEP.load(Relaxed);
                for to in &mut old {
                    if ring.len < PLACES && ring.bytes + size <= keep.max(size) {
                        let place = (ring.first + ring.len) % PLACES;
                        ring.places.add(place).write(it);
                        (ring.len, ring.bytes) = (ring.len + 1, ring.bytes + size);
                        new = None;
                        break;
                    }
                    let oldest = *ring.places.add(ring.first);
                    ring.first = (ring.first + 1) % PLACES;
                    (ring.len, ring.bytes) = (ring.len - 1, ring.bytes - oldest.size);
                    *to = Some(oldest);
                }
            }
            for it in old.into_iter().flatten() {
                look(it.at, it.size, it.id);
                (*record(it.id)).at = 0;
                give_back(it);
            }
        }
    }
}

/// Has somebody written to it since?
unsafe fn look(at: usize, size: usize, id: u32) {
    let words = unsafe { std::slice::from_raw_parts(at as *const u64, size / 8) };
    let mut changed = words.iter().enumerate().filter(|&(n, &w)| w != word(id, n));
    let Some((n, w)) = changed.next() else { return };
    static TOLD: AtomicU32 = AtomicU32::new(0);
    if TOLD.fetch_add(1, Relaxed) < 200 {
        let more = changed.count();
        say(&format!(
            "WRITTEN AFTER IT WAS FREED: {w:#x} at +{:#x}, and {more} words more, of {}",
            8 * n,
            about(id)
        ));
    }
}

fn here() -> [usize; FRAMES] {
    let mut frames = [0; FRAMES];
    // SAFETY: room for as many as it is asked for.
    unsafe {
        RtlCaptureStackBackTrace(
            3,
            FRAMES as u32,
            frames.as_mut_ptr().cast(),
            std::ptr::null_mut(),
        )
    };
    frames
}

fn stack(text: &mut String, frames: &[usize]) {
    for at in frames.iter().take_while(|&&at| at != 0) {
        let _ = writeln!(text, "    {}", crate::stacks::place(*at));
    }
}

/// The class whose table of functions this is.
fn class(table: u64) -> Option<String> {
    let [from, to] = [&IMAGE[0], &IMAGE[1]].map(|n| n.load(Relaxed));
    let inside = |at: usize| (from + 8..to - 0x100).contains(&at) && at.is_multiple_of(4);
    // SAFETY: reads inside the mapped image alone.
    unsafe {
        let table = table as usize;
        let about = inside(table).then(|| *((table - 8) as *const usize))?;
        let name = inside(about).then(|| from + *((about + 12) as *const u32) as usize + 16)?;
        let name = inside(name).then(|| std::slice::from_raw_parts(name as *const u8, 0x100))?;
        name.starts_with(b".?A").then(|| {
            let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            String::from_utf8_lossy(&name[..end]).into_owned()
        })
    }
}

fn about(id: u32) -> String {
    // SAFETY: memory of our own; one that changes meanwhile has another number.
    let known = unsafe { *record(id) };
    if known.id != id {
        return format!("block {id}, freed long ago\n");
    }
    let mut text = format!("block {id}, {:#x} bytes", known.size);
    match class(known.first) {
        Some(name) => drop(write!(text, " of {name}")),
        None => drop(write!(text, " that began with {:#x}", known.first)),
    }
    // Memory that somebody took again and has not filled yet.
    if id & LUAU != 0 {
        text += ", one of Luau's";
    } else if known.at == 0 {
        text += ", no longer kept: perhaps read before anything was put there";
    }
    let _ = writeln!(text, ", freed by thread {}:", known.thread);
    stack(&mut text, &known.frames);
    text
}

/// Which of them came from freed memory.
pub fn explain(registers: &[(&'static str, u64)]) -> String {
    let mut text = String::new();
    for (name, value) in registers {
        let _ = write!(text, "{name}={value:x} ");
    }
    text += "\n";
    for (name, value) in registers.iter().filter(|r| r.1 >> 56 == MARK) {
        let (id, n) = ((value >> 24) as u32, value & 0xFF_FFFF);
        let _ = write!(
            text,
            "READ AFTER IT WAS FREED: {name} is about word {n:#x} (+{:#x}) of {}",
            8 * n,
            about(id)
        );
    }
    say(&text);
    text
}

fn say(text: &str) {
    static FILE: Mutex<()> = Mutex::new(());
    // SAFETY: always sound.
    let id = unsafe { GetCurrentProcessId() };
    let to = crate::trace::env("RENIUM_WRECK_DIR").map_or_else(std::env::temp_dir, Into::into);
    let file = to.join(format!("wreck-{id}.txt"));
    let _one = FILE.lock().unwrap_or_else(|e| e.into_inner());
    if let Ok(mut file) = std::fs::File::options()
        .create(true)
        .append(true)
        .open(file)
    {
        let _ = file.write_all(text.as_bytes());
    }
    crate::trace::line(format_args!("wreck: {text}"));
}
