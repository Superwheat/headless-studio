//! Memory between the objects that outlive a test or a place.
//!
//! The engine's allocator, mimalloc, keeps blocks of one size together, 64 KB of them or more, and
//! gives such a page back when its last block is free. What outlives a test lies scattered, and a
//! page stays for a few objects. After loading a test or at rest, one thread takes the free blocks between
//! them, as any code may with `malloc`, returns the 4 KB pages of the system that lie wholly in
//! what it took, and keeps those blocks. The next test or place gets them all back and fills the
//! gaps first, so what it leaves behind lies with the rest and not in pages of its own.
use crate::d3d::Raw;
use crate::qt::bind_dyn;
use crate::speed::Speed;
use std::cell::Cell;
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::*};
use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::System::Memory::*;

const PAGE: usize = 4096;
const SMALL: usize = 64 * 1024;
const MEDIUM: usize = 512 * 1024;
const MEDIUM_BLOCK: usize = 8 * 1024;
/// Under Wine each place is two of the 65,530 mappings that Linux allows a program, of which the
/// engine has about 6,000 of its own. After 50 tests there were 7,353 places.
const MOST: usize = 20_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass {
    Load,
    Later,
    Picture,
}

/// Blocks of `size` bytes in a row, `count` of them, and the last byte the allocator gave each: it
/// may keep the kind of memory there or leave it uninitialized.
struct Taken {
    at: usize,
    count: usize,
    size: usize,
    last: MaybeUninit<u8>,
    pass: Pass,
}

static TAKEN: Mutex<Vec<Taken>> = Mutex::new(Vec::new());
static WHOLE: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static WANTED: AtomicBool = AtomicBool::new(false);

struct Mimalloc {
    trim_workers: bool,
    current: unsafe extern "C" fn() -> Raw,
    backing: unsafe extern "C" fn() -> Raw,
    new: unsafe extern "C" fn(i32, bool, usize) -> Raw,
    reserve: unsafe extern "C" fn(usize, bool, bool, bool, &mut usize) -> i32,
    set: unsafe extern "C" fn(Raw) -> Raw,
    delete: unsafe extern "C" fn(Raw),
    collect: unsafe extern "C" fn(bool),
    malloc: unsafe extern "C" fn(usize) -> Raw,
    free: unsafe extern "C" fn(Raw),
    size: unsafe extern "C" fn(*const std::ffi::c_void) -> usize,
}

static API: OnceLock<Option<Mimalloc>> = OnceLock::new();

fn mimalloc() -> Option<&'static Mimalloc> {
    API.get_or_init(|| {
        let dll = "mimalloc.dll";
        Some(Mimalloc {
            trim_workers: crate::headless::no_shell()
                && Speed::Trim.on()
                && crate::window::wine().is_none(),
            current: bind_dyn(dll, "mi_heap_get_default").ok()?,
            backing: bind_dyn(dll, "mi_heap_get_backing").ok()?,
            new: bind_dyn(dll, "mi_heap_new_ex").ok()?,
            reserve: bind_dyn(dll, "mi_reserve_os_memory_ex").ok()?,
            set: bind_dyn(dll, "mi_heap_set_default").ok()?,
            delete: bind_dyn(dll, "mi_heap_delete").ok()?,
            collect: bind_dyn(dll, "mi_collect").ok()?,
            malloc: bind_dyn(dll, "mi_malloc").ok()?,
            free: bind_dyn(dll, "mi_free").ok()?,
            size: bind_dyn(dll, "mi_usable_size").ok()?,
        })
    })
    .as_ref()
}

fn current_backing(mi: &Mimalloc) -> Option<Raw> {
    // SAFETY: both getters return this thread's heaps. Leave a caller's own heap alone.
    unsafe {
        let heap = (mi.current)();
        (!heap.is_null() && heap == (mi.backing)()).then_some(heap)
    }
}

/// The profiler takes memory before our thread attach, VCRuntime and DbgHelp after it.
/// A pool worker may never reach one of Studio's waits, so share those pages at startup.
pub fn thread_start() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, QueueUserAPC};

    extern "system" fn share(_: usize) {
        if let Some(Some(mi)) = API.get()
            && let Some(heap) = current_backing(mi)
        {
            // SAFETY: as in collect(), this leaves live blocks intact.
            unsafe { (mi.delete)(heap) };
        }
    }

    // Under the loader lock, never resolve exports or wait for initialization.
    if let Some(Some(mi)) = API.get()
        && mi.trim_workers
    {
        // SAFETY: only this thread, before its entry point. The callback carries no data
        // and belongs to the backend that stays loaded for the life of the engine.
        if unsafe { QueueUserAPC(Some(share), GetCurrentThread(), 0) } == 0 {
            share(0);
        }
    }
}

// Some of what a test allocates outlives it: thousands of flag names, the last 300 milestones of
// loading, tables of each peer, the last 512 lines of the log. Allocate those together so that
// each leaves the page of the temporary objects around it free.
/// `collect` gives up the pages of these heaps after each test, and the heaps of the next one, on
/// whatever thread, take them over and fill them up. They have an arena of their own for that: in
/// a shared one the allocator would mix their pages with the others, and with a tag it finds
/// neither kind behind the other. Address space only, of which a test keeps a few KB.
fn kept_arena(mi: &Mimalloc) -> usize {
    static ARENA: OnceLock<usize> = OnceLock::new();
    *ARENA.get_or_init(|| {
        let mut arena = 0;
        // SAFETY: plain numbers and a place for the result, which stays 0 if there is no room.
        unsafe { (mi.reserve)(256 << 20, false, false, true, &mut arena) };
        arena
    })
}
thread_local! {
    static KEPT: Cell<Raw> = const { Cell::new(std::ptr::null_mut()) };
    static PRIMITIVES: Cell<Raw> = const { Cell::new(std::ptr::null_mut()) };
}
static COUNT_FLAG: AtomicUsize = AtomicUsize::new(0);
static FLAG_ENTRY: AtomicUsize = AtomicUsize::new(0);
static MILESTONE: AtomicUsize = AtomicUsize::new(0);
static SESSION: AtomicUsize = AtomicUsize::new(0);
static PEER_NUMBER: AtomicUsize = AtomicUsize::new(0);
static PEER_TEXT: AtomicUsize = AtomicUsize::new(0);
static RECORD: AtomicUsize = AtomicUsize::new(0);
static DRAWN: AtomicUsize = AtomicUsize::new(0);
static NEW: AtomicUsize = AtomicUsize::new(0);
static PRIMITIVE: AtomicUsize = AtomicUsize::new(0);
static RESERVE: AtomicUsize = AtomicUsize::new(0);
static PRINTED: AtomicUsize = AtomicUsize::new(0);
static TEXT: AtomicUsize = AtomicUsize::new(0);
static CACHE_KEY: AtomicUsize = AtomicUsize::new(0);

fn kept<R>(f: impl FnOnce() -> R) -> R {
    on_heap(&KEPT, kept_arena, f)
}

/// Run `f` with this thread's own heap as the default. It must not take one of Studio's locks.
/// A waiting task can resume on another thread, leaving this heap current on the first.
fn on_heap<R>(
    slot: &'static std::thread::LocalKey<Cell<Raw>>,
    arena: fn(&Mimalloc) -> usize,
    f: impl FnOnce() -> R,
) -> R {
    struct Restore(&'static Mimalloc, Raw);
    impl Drop for Restore {
        fn drop(&mut self) {
            // SAFETY: the previous default of this same thread, including on unwind.
            unsafe { (self.0.set)(self.1) };
        }
    }
    let mi = mimalloc().unwrap();
    let mut heap = slot.get();
    if heap.is_null() {
        // SAFETY: only this thread owns its heap.
        heap = unsafe { (mi.new)(0, false, arena(mi)) };
        slot.set(heap);
    }
    // SAFETY: as above. The call is synchronous and blocks can be freed from any thread.
    let _restore = (!heap.is_null()).then(|| Restore(mi, unsafe { (mi.set)(heap) }));
    f()
}

pub fn group_flags(base: usize, [at, prologue]: [u32; 2], entry: u32) {
    if mimalloc().is_some() {
        let (at, prologue) = (base + at as usize, prologue as usize);
        // SAFETY: prep knows this function and its position-independent prologue. No script has
        // run yet.
        unsafe {
            crate::frame::detour(at, prologue, count_flag as *const () as usize, &COUNT_FLAG);
            if entry != 0 {
                let hook = flag_entry as Drawn as usize;
                crate::frame::redirect_call(base, base + entry as usize, hook, &FLAG_ENTRY);
            }
        }
    }
}

/// Keep objects that outlive a test together, and parts' primitives apart from their bodies.
/// For functions that take locks we switch heaps only for the allocation itself.
/// Leave the shared signal initializer intact. rbx checks its code before tracking attribute changes.
pub fn group_kept(base: usize, rules: &crate::frame::Rules) {
    if mimalloc().is_none() {
        return;
    }
    let hooks: [(usize, &AtomicUsize); 6] = [
        (milestone as Build as usize, &MILESTONE),
        (session as Build as usize, &SESSION),
        (peer_number as PeerNumber as usize, &PEER_NUMBER),
        (peer_text as PeerText as usize, &PEER_TEXT),
        (record as Build as usize, &RECORD),
        (drawn as Drawn as usize, &DRAWN),
    ];
    for (&[at, prologue], (hook, original)) in rules.kept.iter().zip(hooks) {
        if at != 0 {
            // SAFETY: prep knows the function, whose prologue is of whole position-independent
            // instructions. No place is open yet.
            unsafe { crate::frame::detour(base + at as usize, prologue as usize, hook, original) };
        }
    }
    let text = (text as Drawn as usize, &TEXT);
    let allocate = (new as New as usize, &NEW);
    let hooks: [(usize, &AtomicUsize); 12] = [
        allocate,
        (reserve as Build as usize, &RESERVE),
        allocate,
        (printed as Build as usize, &PRINTED),
        text,
        text,
        text,
        text,
        allocate,
        (cache_key as Build as usize, &CACHE_KEY),
        text,
        (primitive as New as usize, &PRIMITIVE),
    ];
    let calls = rules
        .kept_calls
        .iter()
        .chain(&rules.redirect_cache)
        .chain(&rules.primitive_alloc);
    for (&at, (hook, original)) in calls.zip(hooks) {
        if at != 0 {
            // SAFETY: prep matched the function around this call, and no place is open yet.
            unsafe { crate::frame::redirect_call(base, base + at as usize, hook, original) };
        }
    }
}

type Build = unsafe extern "C-unwind" fn(usize, usize) -> usize;
type New = unsafe extern "C-unwind" fn(usize) -> usize;
type Drawn = unsafe extern "C-unwind" fn(usize, usize, usize) -> usize;
type PeerNumber = unsafe extern "C-unwind" fn(usize, usize, usize, f64, usize) -> usize;
type PeerText = unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize) -> usize;

unsafe extern "C-unwind" fn milestone(out: usize, from: usize) -> usize {
    // SAFETY: the original function with the caller's arguments; so are the ones below.
    kept(|| unsafe { std::mem::transmute::<usize, Build>(MILESTONE.load(Acquire))(out, from) })
}

unsafe extern "C-unwind" fn session(out: usize, from: usize) -> usize {
    kept(|| unsafe { std::mem::transmute::<usize, Build>(SESSION.load(Acquire))(out, from) })
}

unsafe extern "C-unwind" fn record(out: usize, from: usize) -> usize {
    kept(|| unsafe { std::mem::transmute::<usize, Build>(RECORD.load(Acquire))(out, from) })
}

unsafe extern "C-unwind" fn drawn(entries: usize, out: usize, key: usize) -> usize {
    kept(|| unsafe { std::mem::transmute::<usize, Drawn>(DRAWN.load(Acquire))(entries, out, key) })
}

unsafe extern "C-unwind" fn new(size: usize) -> usize {
    kept(|| unsafe { std::mem::transmute::<usize, New>(NEW.load(Acquire))(size) })
}

// In the stock allocator a primitive and its body share a size class. Most bodies go
// away on anchoring. Keep primitives together, outside the fixed-size kept arena.
unsafe extern "C-unwind" fn primitive(size: usize) -> usize {
    let allocate = unsafe { std::mem::transmute::<usize, New>(PRIMITIVE.load(Acquire)) };
    on_heap(&PRIMITIVES, |_| 0, || unsafe { allocate(size) })
}

unsafe extern "C-unwind" fn reserve(table: usize, size: usize) -> usize {
    kept(|| unsafe { std::mem::transmute::<usize, Build>(RESERVE.load(Acquire))(table, size) })
}

/// Shutdown empties the module table. Avatar rules can still name the context, so
/// let Studio resize just that table to zero, releasing both entries and buckets.
pub(crate) unsafe fn release_modules(context: usize) {
    let resize = RESERVE.load(Acquire);
    let table = context + 0x50;
    // SAFETY: the same table and capacity setter as in reserve, after the last module
    // has been destroyed. Its first field is the number of entries to move.
    unsafe {
        if resize != 0 && *(table as *const u32) == 0 {
            std::mem::transmute::<usize, Build>(resize)(table, 0);
        }
    }
}

unsafe extern "C-unwind" fn printed(out: usize, from: usize) -> usize {
    kept(|| unsafe { std::mem::transmute::<usize, Build>(PRINTED.load(Acquire))(out, from) })
}

unsafe extern "C-unwind" fn text(to: usize, from: usize, length: usize) -> usize {
    kept(|| unsafe { std::mem::transmute::<usize, Drawn>(TEXT.load(Acquire))(to, from, length) })
}

unsafe extern "C-unwind" fn cache_key(out: usize, from: usize) -> usize {
    kept(|| unsafe { std::mem::transmute::<usize, Build>(CACHE_KEY.load(Acquire))(out, from) })
}

unsafe extern "C-unwind" fn peer_number(
    tables: usize,
    peer: usize,
    name: usize,
    value: f64,
    also: usize,
) -> usize {
    kept(|| unsafe {
        let original: PeerNumber = std::mem::transmute(PEER_NUMBER.load(Acquire));
        original(tables, peer, name, value, also)
    })
}

unsafe extern "C-unwind" fn peer_text(
    tables: usize,
    peer: usize,
    name: usize,
    value: usize,
    also: usize,
) -> usize {
    kept(|| unsafe {
        let original: PeerText = std::mem::transmute(PEER_TEXT.load(Acquire));
        original(tables, peer, name, value, also)
    })
}

// The first Solo adds thousands of names to the settings map.
unsafe extern "C-unwind" fn flag_entry(map: usize, out: usize, name: usize) -> usize {
    // SAFETY: only the synchronous map insertion, with its three arguments.
    // The caller handles locking and notifications outside the heap switch.
    kept(|| unsafe {
        std::mem::transmute::<usize, Drawn>(FLAG_ENTRY.load(Acquire))(map, out, name)
    })
}

unsafe extern "C-unwind" fn count_flag(
    registry: usize,
    owner: usize,
    name: usize,
    kind: usize,
    value: usize,
    lock: usize,
) -> usize {
    type Count = unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize, usize) -> usize;
    // SAFETY: counting is synchronous and the original function sees the same six
    // arguments, including the registry lock.
    kept(|| unsafe {
        let count: Count = std::mem::transmute(COUNT_FLAG.load(Acquire));
        count(registry, owner, name, kind, value, lock)
    })
}

/// Return empty pages to the system and partially occupied ones to other threads.
/// `mi_collect` alone leaves the latter with this thread between tests.
pub fn collect() {
    if !Speed::Trim.on() {
        return;
    }
    let Some(mi) = mimalloc() else { return };
    // SAFETY: in Studio's allocator, delete abandons the backing heap's pages but keeps
    // the heap itself. A caller can make a separate heap current and still own it.
    unsafe {
        if let Some(heap) = current_backing(mi) {
            // mi_heap_delete transfers any live blocks to the backing heap.
            for slot in [&KEPT, &PRIMITIVES] {
                let own = slot.replace(std::ptr::null_mut());
                if !own.is_null() {
                    (mi.delete)(own);
                }
            }
            (mi.delete)(heap);
            (mi.collect)(true);
        }
    }
}

/// A test or a place starts: it needs much memory at once.
pub fn make_way() {
    WANTED.store(true, Release);
    crate::frame::trim_when_parked();
}

/// If something starts, give the blocks back to the allocator, on the thread that took them, and trim
/// what the last test left of its stacks.
pub fn give_way() {
    if !WANTED.swap(false, AcqRel) {
        return;
    }
    crate::frame::trim_stacks();
    release();
}

/// Put the blocks back on the thread that took them.
pub fn release() {
    let Some(mi) = mimalloc() else { return };
    let started = std::time::Instant::now();
    let mut taken = TAKEN.lock().unwrap();
    if taken.is_empty() {
        return;
    }
    let places = put_back(mi, &mut taken, |_| true);
    collect();
    crate::trace::line(format_args!(
        "holes: {places} places free again, {:?}",
        started.elapsed()
    ));
}

/// Give what `which` picks back to the allocator. Returns the number of places.
fn put_back(mi: &Mimalloc, taken: &mut Vec<Taken>, which: impl Fn(&Taken) -> bool) -> usize {
    let before = taken.len();
    taken.retain(|t| {
        if !which(t) {
            return true;
        }
        let (start, len) = t.pages();
        // SAFETY: every block here came from `malloc` and is nobody else's; its pages are there
        // again before it goes back.
        unsafe {
            // Under memory pressure the pages can still be inaccessible. Retry next time.
            if VirtualAlloc(start as _, len, MEM_COMMIT, PAGE_READWRITE).is_null() {
                return true;
            }
            for block in (t.at..).step_by(t.size).take(t.count) {
                *((block + t.size - 1) as *mut MaybeUninit<u8>) = t.last;
                (mi.free)(block as Raw);
            }
        }
        false
    });
    before - taken.len()
}

impl Taken {
    /// The system's pages wholly in it: where they start and how many bytes.
    fn pages(&self) -> (usize, usize) {
        let start = self.at.next_multiple_of(PAGE);
        let end = (self.at + self.count * self.size) & !(PAGE - 1);
        (start, end.saturating_sub(start))
    }
}

/// Return what is free between the engine's objects, beside what is returned already or, with
/// `again`, anew. On a thread that has nothing else in the allocator, once the burst of
/// allocations has passed.
pub fn give_back(edit: bool, again: bool) {
    // Objects between gaps can disappear at the next edit. Let the allocator
    // recover those whole pages before looking for gaps again. Leave the first
    // pass after loading alone, so a small edit needn't recommit a whole place.
    trim(if edit { Pass::Later } else { Pass::Load }, |t| {
        again || edit && t.pass != Pass::Load
    });
}

/// During Play, objects such as respawning characters come and go. Revisit
/// gaps from previous passes and the 512 KB pages even from the load. After
/// a picture, reuse just the gaps from earlier pictures. Otherwise a film can
/// leave a new set of nearly empty pages behind every time.
pub fn in_play(later: bool, picture: bool) {
    if later {
        trim(Pass::Later, |t| {
            t.pass != Pass::Load || t.size >= MEDIUM_BLOCK
        });
    } else if picture {
        trim(Pass::Picture, |t| t.pass == Pass::Picture);
    } else {
        trim(Pass::Load, |_| false);
    }
}

fn trim(pass: Pass, old: impl Fn(&Taken) -> bool) {
    if !Speed::Holes.on() {
        return;
    }
    let started = std::time::Instant::now();
    let mut taken = TAKEN.lock().unwrap();
    let mut whole = WHOLE.lock().unwrap();
    let Some(mi) = mimalloc() else { return };
    let pass = if taken.iter().all(&old) {
        Pass::Load
    } else {
        pass
    };
    let (all, back) = take_gaps(mi, &mut taken, pass, false, &mut whole, old);
    // The pages of the kept heaps, which hold small objects, open only to one of their own.
    // Most are nearly empty, so only a row as long as a whole page is a new one. A heap with a
    // tag would show how long that is, but in mimalloc 3.1.6 a thread that looks for a page and
    // comes upon one of another tag whose last block goes at that moment waits for itself.
    let (kept, more) = kept(|| take_gaps(mi, &mut taken, pass, true, &mut whole, |_| false));
    let (all, back) = (all + kept, back + more);
    collect();
    crate::trace::line(format_args!(
        "holes: {} KB back to the system, {} places in all, {all} blocks taken, {:?}",
        back >> 10,
        taken.len(),
        started.elapsed()
    ));
}

/// Take what is free in the pages that this thread's current heap can take over, with `kept` only
/// between small blocks. What `old` picks goes back to the allocator first, one size at a time: all
/// at once would take 50 MB or more meanwhile. Returns how many blocks it went through and the
/// bytes the system got back. `whole` has the blocks in a page for each size in turn, which a pass
/// without `kept` finds out.
fn take_gaps(
    mi: &Mimalloc,
    taken: &mut Vec<Taken>,
    pass: Pass,
    kept: bool,
    whole: &mut Vec<usize>,
    old: impl Fn(&Taken) -> bool,
) -> (usize, usize) {
    let most = if kept { 4096 } else { SMALL };
    let (mut size, mut blocks, mut all, mut back) = (0, Vec::new(), 0, 0);
    let mut nth = 0;
    // SAFETY: blocks from `malloc`, which are nobody else's.
    unsafe {
        // Play or Open needs the blocks again. Finish only the size already in hand.
        'sizes: while size < most && !WANTED.load(Acquire) && (!kept || nth < whole.len()) {
            // Blocks come from pages that are there already as long as there are any. New pages
            // follow, which give their blocks in order.
            let want = size + 1;
            let (mut row, mut new) = (0, 0);
            while new < 2 {
                let block = (mi.malloc)(want) as usize;
                if block == 0 {
                    for &probe in &blocks {
                        (mi.free)(probe as Raw);
                    }
                    break 'sizes;
                }
                size = (mi.size)(block as Raw);
                if blocks.is_empty() && put_back(mi, taken, |t| t.size == size && old(t)) != 0 {
                    collect();
                }
                // At 8 KB and up even one live block can leave a consecutive
                // run almost 512 KB long. Only a full row means a fresh page.
                let many = if kept {
                    whole[nth]
                } else if size < MEDIUM_BLOCK {
                    (48 * 1024usize).div_ceil(size)
                } else {
                    (MEDIUM - 1) / size
                };
                if blocks.last().is_some_and(|&before| before + size == block) {
                    row += 1;
                } else {
                    new = if row < many { 0 } else { new };
                    row = 1;
                }
                new += usize::from(row == many);
                blocks.push(block);
            }
            all += blocks.len();
            // The final small page was only sampled up to 48 KB. Its first
            // block tells us the header size for full pages of this class.
            let last = blocks[blocks.len() - row];
            let full = if size < MEDIUM_BLOCK {
                (SMALL - last % SMALL) / size
            } else {
                (MEDIUM - 1) / size
            };
            // The row can have begun behind live blocks, so the longest one counts.
            match whole.get_mut(nth) {
                Some(most) => *most = full.max(*most),
                None => whole.push(full),
            }
            nth += 1;
            blocks.sort_unstable();
            // Each allocator page starts with its own header, so a contiguous
            // run belongs to one page even when it crosses a 64 KB boundary.
            for run in blocks.chunk_by(|a, b| a + size == *b) {
                if run.len() == full || run[0] == last {
                    // Give the probe and whole pages back through the allocator.
                    for &block in run {
                        (mi.free)(block as Raw);
                    }
                    continue;
                }
                let whole = Taken {
                    at: run[0],
                    count: run.len(),
                    size,
                    last: MaybeUninit::uninit(),
                    pass,
                };
                let (start, len) = whole.pages();
                // Only the blocks that touch those pages stay.
                let first = (start - whole.at) / size;
                let end = if len == 0 {
                    first
                } else {
                    (start + len - whole.at).div_ceil(size)
                };
                for (i, &block) in run.iter().enumerate() {
                    if i < first || i >= end {
                        (mi.free)(block as Raw);
                    }
                }
                if len != 0 {
                    let last = *((run[first] + size - 1) as *const MaybeUninit<u8>);
                    if taken.len() >= MOST || VirtualFree(start as _, len, MEM_DECOMMIT) == 0 {
                        for &block in &run[first..end] {
                            (mi.free)(block as Raw);
                        }
                        continue;
                    }
                    back += len;
                    taken.push(Taken {
                        at: run[first],
                        count: end - first,
                        size,
                        last,
                        pass,
                    });
                }
            }
            blocks.clear();
        }
    }
    (all, back)
}
