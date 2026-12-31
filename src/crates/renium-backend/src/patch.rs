//! Studio's own scripts for the copies of a place that a test runs.
//!
//! Each copy gets them from `DataModelPatch.rbxm`, 0.4 s of work. Studio reads the file ahead while
//! the place is edited and holds what comes of it; Renium does not (`Speed::PatchPreload`), so a
//! start read it for the server and then for the client. Now it reads for both at once, beside the
//! engine's other work, as soon as the pointer rests on Play or the test is asked for. One that a
//! plugin starts is known when Studio begins with it.
use crate::{play_place::Bytes, release_shared, speed::Speed};
use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering::*};
use std::sync::{Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};

pub(crate) mod source;
mod text;
pub(crate) mod tree;
pub(crate) use text::open;

/// `getCachedPatch(loader, &out, config)`: it drops the reference to `config`.
type Read = unsafe extern "C-unwind" fn(usize, *mut [usize; 4], *const [usize; 2]) -> usize;

/// `(tasks, out, request)`: makes the DataModels of a test, a client's too if the request begins so.
type Start = unsafe extern "C-unwind" fn(usize, usize, *const bool) -> usize;

static READ: AtomicUsize = AtomicUsize::new(0);
static START: AtomicUsize = AtomicUsize::new(0);
/// Where a configurer has its loader and its `shared_ptr` to the config.
static FIELDS: OnceLock<[usize; 2]> = OnceLock::new();
/// The engine's `DataModelPatchConfigurer`, which lives as long as the engine: known once a place
/// is open, when Studio would read ahead.
pub static CONFIGURER: AtomicUsize = AtomicUsize::new(0);

/// Two `shared_ptr`s: where the scripts come from, and the scripts.
struct Patch([usize; 4]);

impl Drop for Patch {
    fn drop(&mut self) {
        // SAFETY: the references the engine's function gave out.
        unsafe {
            release_shared(self.0[3]);
            release_shared(self.0[1]);
        }
    }
}

pub static CHECK: OnceLock<[usize; 2]> = OnceLock::new();

/// Studio checks the signature of the file only once its start page can be used, or 15 s after the
/// first copy was read, and keeps the 19 MB of every copy until then: ten quick tests kept 400 MB.
/// Renium has no such page, so it says what Studio's says, and each copy is checked when it is read.
pub fn check_at_once() {
    type Files = unsafe extern "C-unwind" fn(*mut [usize; 2]) -> usize;
    if let Some([files, check]) = CHECK.get() {
        let mut out = [0; 2];
        // SAFETY: the engine's functions, called as its start page does: the first gives a
        // `shared_ptr` out, the second takes what that points to.
        unsafe {
            std::mem::transmute::<usize, Files>(*files)(&mut out);
            std::mem::transmute::<usize, unsafe extern "C-unwind" fn(usize)>(*check)(out[0]);
            release_shared(out[1]);
        }
    }
}

/// Server first, then client. A change from preparing Solo to running just a server keeps its copy.
static COMING: Mutex<([usize; 2], VecDeque<JoinHandle<Patch>>)> =
    Mutex::new(([0; 2], VecDeque::new()));
/// What gives back the copies that nobody took. None once Studio ends. Only used with `COMING` held.
static BACK: Mutex<Option<Vec<JoinHandle<()>>>> = Mutex::new(Some(Vec::new()));

/// The client can read ahead until its copy is taken or discarded.
fn preparing_client() -> bool {
    let id = std::thread::current().id();
    let coming = COMING.lock().unwrap();
    coming.1.back().is_some_and(|c| c.thread().id() == id)
}

pub fn install(base: usize, rules: &crate::frame::Rules) {
    let [read, prologue, loader, config] = rules.patch_read;
    if read != 0 && Speed::PlayPatches.on() {
        let [chunk, chunk_prologue] = rules.patch_chunk;
        if let Some(slots) = rules.patch_text
            && chunk != 0
            && Speed::PatchText.on()
        {
            text::install(base, slots);
            let (chunk, hook) = (base + chunk as usize, read_chunk as *const () as usize);
            // SAFETY: as below.
            unsafe { crate::frame::detour(chunk, chunk_prologue as usize, hook, &READ_CHUNK) };
            if let Some(tree) = &rules.patch_tree
                && crate::headless::no_shell()
                && Speed::PatchTree.on()
            {
                tree::install(base, tree);
            }
        }
        let _ = FIELDS.set([loader as usize, config as usize]);
        let hook = patch as *const () as usize;
        // SAFETY: a function of the mapped host image and its prologue, per the manifest; the
        // engine has not run it yet.
        unsafe { crate::frame::detour(base + read as usize, prologue as usize, hook, &READ) };
        if rules.patch_notes[0] != 0 {
            let hooks = [notes::<0>, notes::<1>, notes::<2>, notes::<3>, notes::<4>];
            for ((at, hook), note) in rules.patch_notes.into_iter().zip(hooks).zip(&NOTES) {
                // SAFETY: a call in that function, which nobody runs yet.
                unsafe {
                    let hook = hook as *const () as usize;
                    crate::frame::redirect_call(base, base + at as usize, hook, note)
                };
            }
        }
        let [start, start_prologue] = rules.test_start;
        if start != 0 {
            let hook = self::start as *const () as usize;
            // SAFETY: as above.
            unsafe {
                crate::frame::detour(base + start as usize, start_prologue as usize, hook, &START)
            };
        }
    }
}

unsafe extern "C-unwind" fn start(tasks: usize, out: usize, request: *const bool) -> usize {
    // SAFETY: the engine's own function and arguments.
    unsafe {
        read(1 + usize::from(*request));
        std::mem::transmute::<usize, Start>(START.load(Relaxed))(tasks, out, request)
    }
}

/// What Studio's function does to put down the name of the patch it read, in its five places.
static NOTES: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];

/// Two copies are read at once. Both put the same texts into one record of the loader, most of them
/// without a lock. The first text is longer than what a string has room for, and one thread could find
/// the size of the new room there, but not yet the room. That ended Studio at the start of a test.
unsafe extern "C-unwind" fn notes<const N: usize>(record: usize, what: usize) {
    static ALONE: Mutex<()> = Mutex::new(());
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: Studio's own function and arguments.
    unsafe {
        let note: unsafe extern "C-unwind" fn(usize, usize) =
            std::mem::transmute(NOTES[N].load(Acquire));
        note(record, what)
    }
}

unsafe fn engine(loader: usize, out: *mut [usize; 4], config: *const [usize; 2]) -> usize {
    // On a Studio where these places aren't known, one copy is read after the other.
    static ALONE: Mutex<()> = Mutex::new(());
    let known = NOTES.iter().all(|note| note.load(Acquire) != 0);
    let _alone = (!known).then(|| ALONE.lock().unwrap_or_else(|e| e.into_inner()));
    let _reading = text::reading();
    // SAFETY: the detour's copy of the engine's function.
    unsafe { std::mem::transmute::<usize, Read>(READ.load(Acquire))(loader, out, config) }
}

/// Counts the calls of `read`.
static READS: AtomicUsize = AtomicUsize::new(0);

/// `read` for a test that is expected. If none comes within 10 s, the memory goes back.
pub fn expect(copies: usize) {
    if copies == 0 {
        return discard();
    }
    read(copies);
    let last = READS.load(Relaxed);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(10));
        if READS.load(Relaxed) == last {
            discard();
        }
    });
}

fn discard() {
    read(0);
    crate::luau::bytecode::clear();
}

/// Read Studio's scripts in a separate server or player as soon as its loader is ready.
/// Only the engine's request for the same loader and config can take the copy.
pub fn prepare(base: usize, [get, kind, table]: [u32; 3]) {
    if get == 0 || FIELDS.get().is_none() || CHECK.get().is_none() || !Speed::PatchPreload.on() {
        return;
    }
    type Get = unsafe extern "C-unwind" fn(&mut [usize; 2], u32, bool) -> usize;
    let mut patch = [0; 2];
    // SAFETY: Studio's lookup from the manifest gives us a shared_ptr to the configurer.
    // The engine retains it for its lifetime. As in Edit, check each copy when it is read.
    unsafe {
        std::mem::transmute::<usize, Get>(base + get as usize)(&mut patch, kind, false);
        if patch[0] != 0 && *(patch[0] as *const usize) == base + table as usize {
            check_at_once();
            read_from(patch[0], 1);
        }
        release_shared(patch[1]);
    }
}

/// Have the scripts for `copies` DataModels read, and give back what is there beyond that.
pub fn read(copies: usize) {
    READS.fetch_add(1, Relaxed);
    read_from(CONFIGURER.load(Acquire), copies);
}

fn read_from(configurer: usize, copies: usize) {
    let Some(fields) = FIELDS.get().filter(|_| configurer != 0) else {
        return;
    };
    let mut coming = COMING.lock().unwrap();
    let mut back = BACK.lock().unwrap();
    let Some(back) = back.as_mut() else { return };
    let [loader, config] = fields.map(|n| configurer + n);
    // SAFETY: the engine's object, with offsets from its code, which lives until `finish` is through.
    // Each call gets the reference to the config that it drops.
    let (loader, config) = unsafe { (*(loader as *const usize), *(config as *const [usize; 2])) };
    let source = [loader, config[0]];
    let kept = if coming.0 == source {
        copies.min(coming.1.len())
    } else {
        0
    };
    coming.0 = source;
    let over = coming.1.split_off(kept);
    if !over.is_empty() {
        back.retain(|b| !b.is_finished());
        back.push(std::thread::spawn(move || {
            over.into_iter().for_each(|copy| drop(copy.join()));
            crate::frame::trim_when_quiet();
        }));
    }
    for i in kept..copies {
        let warm = (i == 1 || crate::luau::player()) && Speed::PatchClient.on();
        unsafe { &*((config[1] + 8) as *const AtomicI32) }.fetch_add(1, Relaxed);
        let worker = std::thread::spawn(move || unsafe { fresh(loader, config, warm) });
        coming.1.push_back(worker);
    }
}

/// Studio is about to end, and frees its loader and its pools then. Begin with no other copy, and
/// wait for those that are being read or given back. What was read stays, as Studio's own does.
pub fn finish() {
    let mut coming = COMING.lock().unwrap();
    let copies = std::mem::take(&mut coming.1);
    let back = BACK.lock().unwrap().take().unwrap_or_default();
    // A reader for the client looks whether its copy is still wanted.
    drop(coming);
    let started = Instant::now();
    while copies.iter().any(|c| !c.is_finished()) || back.iter().any(|b| !b.is_finished()) {
        if started.elapsed() > Duration::from_secs(10) {
            crate::trace::line(format_args!("patch: still busy with a copy at the end"));
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    std::mem::forget(copies);
}

/// The scripts, without what waits in `tree.rs`. It drops the reference to `config`.
unsafe fn fresh(loader: usize, config: [usize; 2], warm: bool) -> Patch {
    let mut copy = Patch([0; 4]);
    // SAFETY: as `patch` gets them. The engine drops a reference for each time that it reads.
    unsafe {
        (*((config[1] + 8) as *const AtomicI32)).fetch_add(1, Relaxed);
        LARGEST.set(Largest::Unknown(true));
        engine(loader, &mut copy.0, &config);
        if IN_PARTS.replace(false) && copy.0[2] != 0 && !tree::wait(copy.0[2], warm) {
            crate::trace::line(format_args!(
                "patch: not the scripts it was taken apart from"
            ));
            copy = Patch([0; 4]);
            LARGEST.set(Largest::Unknown(false));
            engine(loader, &mut copy.0, &config);
        } else {
            release_shared(config[1]);
        }
    }
    copy
}

unsafe extern "C-unwind" fn patch(
    loader: usize,
    out: *mut [usize; 4],
    config: *const [usize; 2],
) -> usize {
    // SAFETY: the engine's own arguments.
    unsafe {
        let mut coming = COMING.lock().unwrap();
        let ours = coming.0 == [loader, (*config)[0]];
        let copy = coming.1.pop_front_if(|_| ours);
        drop(coming);
        if ours {
            crate::play_place::coming();
        }
        if let Some(copy) = copy.and_then(|c| c.join().ok()).filter(|c| c.0[2] != 0) {
            release_shared((*config)[1]);
            *out = std::mem::ManuallyDrop::new(copy).0;
            return out as usize;
        }
        // A server or a player in a process of its own. The engine's task may go on on another thread
        // in the middle of it, and `engine` knows by the thread what it reads.
        let config = *config;
        let read = std::thread::spawn(move || fresh(loader, config, false));
        *out = std::mem::ManuallyDrop::new(read.join().unwrap()).0;
        out as usize
    }
}

// A quarter of that work was one chunk, the text of all scripts: each copy unpacked its 18 MB to 91,
// took every text out of them and let the pool compare it. Now it reads the chunk from `text.rs`.

/// `readChunk(&result, stream, &chunk, &header, view, zstd)`: it gives back the first.
type ReadChunk =
    unsafe extern "C-unwind" fn(*mut u8, usize, *mut Chunk, *mut Header, usize, usize) -> *mut u8;

static READ_CHUNK: AtomicUsize = AtomicUsize::new(0);
/// The byte of a result that says that it holds an error.
const FAILED: usize = 0x28;

/// The engine's stream over a chunk's bytes, and the room it owns for them.
#[repr(C)]
struct Chunk {
    room: usize,
    bytes: *const u8,
    len: usize,
    at: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Header {
    name: [u8; 4],
    packed: u32,
    size: u32,
    _reserved: u32,
}

impl Header {
    /// With the chunk behind it.
    fn len(&self) -> i64 {
        let packed = if self.packed == 0 {
            self.size
        } else {
            self.packed
        };
        (size_of::<Self>() + packed as usize) as i64
    }
}

/// What this thread knows of the largest chunk of the file it reads.
enum Largest {
    /// It reads something else, or is past it.
    None,
    /// Whether the scripts may come in parts.
    Unknown(bool),
    /// Where it is, its header, and the bytes that stand in for it.
    Ahead(i64, Header, *const [u8]),
    /// `tree.rs` has all chunks from this one on.
    Parts(usize),
}

thread_local! {
    static LARGEST: Cell<Largest> = const { Cell::new(Largest::None) };
    static IN_PARTS: Cell<bool> = const { Cell::new(false) };
}

/// `std::istream`.
struct Stream(usize, &'static [usize; 3]);

impl Stream {
    fn new(stream: usize) -> Self {
        static CALLS: OnceLock<[usize; 3]> = OnceLock::new();
        // SAFETY: the engine has this library loaded, and these are its functions.
        let calls = CALLS.get_or_init(|| unsafe {
            let library = GetModuleHandleA(c"msvcp140.dll".as_ptr().cast());
            [
                c"?tellg@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAA?AV?$fpos@U_Mbstatet@@@2@XZ",
                c"?seekg@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV12@_JH@Z",
                c"?read@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV12@PEAD_J@Z",
            ]
            .map(|name| GetProcAddress(library, name.as_ptr().cast()).unwrap() as usize)
        });
        Self(stream, calls)
    }

    fn at(&self) -> i64 {
        let mut at = [0i64; 3];
        // SAFETY: a live stream, and as in all three the library's own signature.
        unsafe {
            std::mem::transmute::<usize, extern "C-unwind" fn(usize, *mut [i64; 3])>(self.1[0])(
                self.0, &mut at,
            )
        };
        at[0] + at[1]
    }

    fn go(&self, to: i64) {
        unsafe {
            std::mem::transmute::<usize, extern "C-unwind" fn(usize, i64, i32)>(self.1[1])(
                self.0, to, 0,
            )
        };
    }

    unsafe fn read<T>(&self, to: *mut T, len: usize) {
        unsafe {
            std::mem::transmute::<usize, extern "C-unwind" fn(usize, *mut T, i64)>(self.1[2])(
                self.0, to, len as i64,
            )
        };
    }

    /// The largest chunk from here on, if `text.rs` has it.
    fn largest(&self) -> Largest {
        let start = self.at();
        let (mut next, mut at, mut largest) = (start, 0, Header::default());
        loop {
            let mut header = Header::default();
            self.go(next);
            // SAFETY: room for that much, here and below.
            unsafe { self.read(&raw mut header, size_of::<Header>()) };
            if header.size > largest.size {
                (at, largest) = (next, header);
            }
            if matches!(&header.name, b"END\0" | b"\0\0\0\0") {
                break;
            }
            next += header.len();
        }
        self.go(at + size_of::<Header>() as i64);
        let bytes = text::stand_in([largest.packed, largest.size], |to| unsafe {
            self.read(to.as_mut_ptr(), to.len())
        });
        self.go(start);
        bytes.map_or(Largest::None, |bytes| Largest::Ahead(at, largest, bytes))
    }
}

unsafe extern "C-unwind" fn read_chunk(
    result: *mut u8,
    stream: usize,
    chunk: *mut Chunk,
    header: *mut Header,
    view: usize,
    zstd: usize,
) -> *mut u8 {
    if crate::play_place::flows()
        && let Some((name, bytes)) = unsafe { place_chunk(stream) }
    {
        thread_local! {
            /// Until the next one.
            static LAST: Cell<Vec<u8>> = const { Cell::new(Vec::new()) };
        }
        // SAFETY: the engine's own arguments, and the bytes are there while it reads them.
        unsafe {
            let (at, len) = match &mut *std::mem::ManuallyDrop::new(bytes) {
                Bytes::Own(own) => {
                    let place = (own.as_ptr(), own.len());
                    LAST.set(std::mem::take(own));
                    place
                }
                &mut Bytes::Studio([at, len]) => {
                    (*chunk).room = at;
                    (at as *const u8, len)
                }
            };
            *header = Header {
                name,
                size: len as u32,
                ..Default::default()
            };
            ((*chunk).bytes, (*chunk).len, (*chunk).at) = (at, len, 0);
            (*result, *result.add(FAILED)) = (0, 0);
            chunk_read(stream, name, std::slice::from_raw_parts(at, len));
        }
        return result;
    }
    let mut largest = LARGEST.replace(Largest::None);
    if let Largest::Unknown(parts) = largest {
        largest = Stream::new(stream).largest();
        if let Largest::Ahead(..) = largest
            && parts
            && tree::fits()
        {
            largest = Largest::Parts(0);
            IN_PARTS.set(true);
        }
    }
    let own = match largest {
        Largest::Ahead(at, there, bytes) if at == Stream::new(stream).at() => {
            Stream::new(stream).go(at + there.len());
            Some((there, bytes))
        }
        Largest::Parts(mut n) => loop {
            let part = tree::chunk(n);
            n += 1;
            LARGEST.set(Largest::Parts(n));
            if let tree::Chunk::Same = part {
                break None;
            }
            let (stream, mut there) = (Stream::new(stream), Header::default());
            let at = stream.at();
            // SAFETY: room for that much.
            unsafe { stream.read(&raw mut there, size_of::<Header>()) };
            stream.go(at + there.len());
            if let tree::Chunk::Part(bytes) = part {
                break Some((there, bytes as *const [u8]));
            }
        },
        ahead @ Largest::Ahead(..) => {
            LARGEST.set(ahead);
            None
        }
        _ => None,
    };
    if let Some((there, bytes)) = own {
        // SAFETY: the engine's own arguments. The bytes are there while this thread reads.
        unsafe {
            *header = there;
            (*chunk).bytes = bytes.cast();
            (*chunk).len = bytes.len();
            (*chunk).at = 0;
            *result = 0;
            *result.add(FAILED) = 0;
        }
        return result;
    }
    // SAFETY: the engine's own arguments.
    unsafe {
        let out = std::mem::transmute::<usize, ReadChunk>(READ_CHUNK.load(Acquire))(
            result, stream, chunk, header, view, zstd,
        );
        if *result.add(FAILED) == 0 && (*chunk).len != 0 && test_sources() {
            let bytes = std::slice::from_raw_parts((*chunk).bytes, (*chunk).len);
            chunk_read(stream, (*header).name, bytes);
        }
        out
    }
}

fn chunk_read(stream: usize, name: [u8; 4], bytes: &[u8]) {
    if &name == b"END\0" {
        crate::play_place::end_of_stream();
    }
    crate::luau::bytecode::source_chunk(stream, name, bytes);
}

/// The next chunk of a place that is read while it is written.
unsafe fn place_chunk(stream: usize) -> Option<crate::play_place::Chunk> {
    // SAFETY: caller contract.
    crate::play_place::next(unsafe { place_name(stream) }?)
}

/// The name and the first bytes of a file's first chunk. The stream stays where it is.
pub unsafe fn place_name(stream: usize) -> Option<[[u8; 4]; 2]> {
    let stream = Stream::new(stream);
    let at = stream.at();
    // Behind the file's header.
    if at != 32 {
        return None;
    }
    let mut there = (Header::default(), [0; 4]);
    // SAFETY: room for that much.
    unsafe {
        stream.read(&raw mut there.0, size_of::<Header>());
        stream.read(&raw mut there.1, 4);
    }
    stream.go(at);
    Some([there.0.name, there.1])
}

pub fn test_sources() -> bool {
    READ_CHUNK.load(Acquire) != 0
        && crate::headless::no_shell()
        && Speed::TestSources.on()
        && Speed::TestBytecode.on()
}

#[test]
fn nobody_reads_once_studio_ends() {
    static BEGUN: AtomicUsize = AtomicUsize::new(0);
    static INSIDE: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "C-unwind" fn slow(
        _: usize,
        out: *mut [usize; 4],
        _: *const [usize; 2],
    ) -> usize {
        BEGUN.fetch_add(1, SeqCst);
        INSIDE.fetch_add(1, SeqCst);
        std::thread::sleep(Duration::from_millis(150));
        INSIDE.fetch_sub(1, SeqCst);
        out as usize
    }
    let _ = FIELDS.set([0, 8]);
    READ.store(slow as Read as usize, Release);
    let control = [0usize, 1000];
    let configurer = [1, 2, control.as_ptr() as usize];
    let configurer = configurer.as_ptr() as usize;
    read_from(configurer, 2);
    // One of them is given back.
    read_from(configurer, 1);
    while BEGUN.load(SeqCst) < 2 {
        std::thread::yield_now();
    }
    finish();
    assert_eq!(INSIDE.load(SeqCst), 0);
    read_from(configurer, 2);
    assert!(COMING.lock().unwrap().1.is_empty());
}
