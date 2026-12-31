//! The place that a test runs.
//!
//! Studio writes the edited place out once the server's and the client's DataModel are there, and
//! the server then reads that. Renium does it while the two are being made, when nothing else needs
//! the place: the test gets the place as it was when that began.
//!
//! The server doesn't wait for the end of it either. It gets a text that only names the place, and
//! its reader takes each chunk as soon as it is written (`Flow`). Studio packs the chunks for a text
//! of tens of megabytes, copies that twice and unpacks them again. Here they go over as they are.
//! Some of what Studio does before the server loads needs Edit, so the write begins behind that.
use crate::luau::{self, members};
use crate::speed::Speed;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::*};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

/// The engine's request: whether the camera belongs to it, and where all goes.
#[repr(C)]
struct Ask {
    camera: bool,
    out: *mut Place,
}
type Write = unsafe extern "C-unwind" fn(*const Ask, usize);

/// A `std::string` with the place, four of its ids, and from `CAMERA` on its camera.
#[repr(C)]
struct Place([usize; 16]);

impl Place {
    fn new() -> Self {
        let mut place = Self([0; 16]);
        place.0[3] = 15;
        place
    }

    /// Keep Studio's ids and camera. If the exchange failed, leave no place for the test to load.
    unsafe fn change(&mut self, dir: &std::path::Path) {
        let file = dir.join("place");
        let _cleanup = luau::Defer(|| {
            let _ = std::fs::remove_file(&file);
        });
        let mut original = Place::new();
        self.0[..4].swap_with_slice(&mut original.0[..4]);
        // SAFETY: the writer just returned this MSVC string, now owned by original.
        let bytes = unsafe { members::string_bytes(&raw const original as usize) };
        if bytes.is_empty() || std::fs::write(&file, bytes).is_err() {
            return;
        }
        drop(original);
        if crate::launch::change_test_copy(&file, dir)
            && let Ok(changed) = std::fs::read(&file)
        {
            // SAFETY: can_change checked Studio's allocator. Studio now owns this string.
            self.0[..4].copy_from_slice(&unsafe { luau::language::given(&changed) });
        }
    }

    /// Fill in what a request wants.
    unsafe fn hand(mut self, ask: *const Ask) {
        // SAFETY: the engine's own request, with room for a place of its own.
        unsafe {
            let (ours, out) = (&raw mut self.0 as *mut u8, (*ask).out as *mut u8);
            std::ptr::swap_nonoverlapping(ours, out, 32);
            std::ptr::copy_nonoverlapping(ours.add(32), out.add(32), 28);
            if (*ask).camera {
                let at = *CAMERA.get().unwrap();
                std::ptr::copy_nonoverlapping(ours.add(at), out.add(at), 49);
            }
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        if self.0[3] > 15 {
            // SAFETY: the engine's own text, of which nobody else knows.
            unsafe { members::free(self.0[0], self.0[3] + 1) };
        }
    }
}

static WRITE: AtomicUsize = AtomicUsize::new(0);
static CAMERA: OnceLock<usize> = OnceLock::new();

pub fn can_change() -> bool {
    WRITE.load(Acquire) != 0 && luau::language::can_give()
}

/// What a start has of the place. Studio's writer can wait for a lock of its own and go on in another
/// thread, so `START` is free while it writes.
enum Start {
    Over,
    /// The server is about to ask for it.
    Coming,
    Asked,
    Writing,
    /// Whose it is.
    Written(usize, Place),
    /// The server got the name of it, and the first chunk isn't there yet.
    Named,
    /// The server reads the chunks.
    Flowing,
    /// The server got all of it.
    Reading,
}
static START: Mutex<Start> = Mutex::new(Start::Over);
static CHANGED: Condvar = Condvar::new();

/// The chunk of the text that the server gets instead, with the flow's number.
const NAME: &[u8; 4] = b"RNUM";
/// The file's header before it. How many types and objects there are comes with the first chunk.
const HEADER: [u8; 32] = *b"<roblox!\x89\xff\r\n\x1a\n\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";

/// The writer's own buffer: where, how much is in it, and how much fits.
#[repr(C)]
struct Buffer([usize; 3]);

/// The bytes of a chunk.
pub enum Bytes {
    Own(Vec<u8>),
    /// The writer's buffer and how much is in it. The reader frees it as one that it unpacked to.
    Studio([usize; 2]),
}

impl Drop for Bytes {
    fn drop(&mut self) {
        if let Self::Studio([at, len]) = *self {
            // SAFETY: nobody read this chunk, so it is still ours.
            unsafe { members::release(at, len) };
        }
    }
}

/// A chunk's name and bytes.
pub type Chunk = ([u8; 4], Bytes);

/// A place that a server reads while Edit writes it.
#[derive(Default)]
struct Flow {
    number: u32,
    /// Edit was told to write it.
    asked: AtomicBool,
    chunks: Mutex<Chunks>,
    more: Condvar,
}

#[derive(Default)]
struct Chunks {
    /// How many types and objects there are.
    counts: Option<[u32; 2]>,
    /// Those that are written and not read yet.
    next: VecDeque<Chunk>,
    /// Nothing comes behind them.
    all: bool,
}

impl Flow {
    fn new() -> Arc<Self> {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        Arc::new(Self {
            number: NUMBER.fetch_add(1, Relaxed),
            ..Default::default()
        })
    }

    /// Until it is `ready` or nothing comes any more.
    fn wait(
        &self,
        longest: Duration,
        ready: fn(&Chunks) -> bool,
    ) -> std::sync::MutexGuard<'_, Chunks> {
        let chunks = self.chunks.lock().unwrap();
        let waits = |c: &mut Chunks| !c.all && !ready(c);
        self.more
            .wait_timeout_while(chunks, longest, waits)
            .unwrap()
            .0
    }

    fn end(&self) {
        self.chunks.lock().unwrap().all = true;
        self.more.notify_all();
    }

    /// Nobody wants the rest of it.
    fn drop_rest(&self) {
        self.chunks.lock().unwrap().next.clear();
        self.end();
    }

    /// Have Edit write it on its next step.
    fn begin(self: &Arc<Self>) {
        if self.asked.swap(true, Relaxed) {
            return;
        }
        let end = End(self.clone());
        let work = move || {
            let edit = luau::edit_data_model();
            if edit != 0 && !end.0.chunks.lock().unwrap().all {
                end.0.write(edit);
            }
        };
        luau::submit(0, luau::Job::After(luau::AfterDrag(Box::new(work))));
    }

    /// In a step of Edit.
    fn write(self: &Arc<Self>, edit: usize) {
        let mut out = Place::new();
        *NOW.lock().unwrap() = Some(self.clone());
        IN_CHUNKS.store(&raw const out as usize, Relaxed);
        let _end = luau::Defer(|| {
            IN_CHUNKS.store(0, Relaxed);
            *NOW.lock().unwrap() = None;
        });
        // SAFETY: a step of this DataModel.
        unsafe { write_to(&mut out, edit) };
    }
}

/// Without it the server would wait for a write that Studio dropped or that failed.
struct End(Arc<Flow>);

impl Drop for End {
    fn drop(&mut self) {
        self.0.end();
    }
}

/// The chunk writer's `(text, buffer, name, flags)`.
type Add =
    unsafe extern "C-unwind" fn(*const *mut Place, *mut Buffer, *const [u8; 4], i32) -> usize;
type Text =
    unsafe extern "C-unwind" fn(*mut Place, usize, usize, usize, usize, usize, usize) -> usize;
type Task = unsafe extern "C-unwind" fn(*mut u8, usize, *mut [usize; 4]) -> *mut u8;
type Head = unsafe extern "C-unwind" fn(*mut u8, usize, *mut [u32; 8]) -> *mut u8;

static TEXT: AtomicUsize = AtomicUsize::new(0);
static ADD: AtomicUsize = AtomicUsize::new(0);
static TASK: AtomicUsize = AtomicUsize::new(0);
static HEAD: AtomicUsize = AtomicUsize::new(0);
/// The table of the work that writes a test's place.
static WORK: AtomicUsize = AtomicUsize::new(0);
/// The place that Edit only names, for the server that asks for it now.
static ASKS: AtomicUsize = AtomicUsize::new(0);
/// The places that get their ids and camera alone, and that go to the server in chunks.
static WITHOUT_TEXT: AtomicUsize = AtomicUsize::new(0);
static IN_CHUNKS: AtomicUsize = AtomicUsize::new(0);
/// The second.
static NOW: Mutex<Option<Arc<Flow>>> = Mutex::new(None);
/// What servers got the names of.
static FLOWS: Mutex<Vec<Arc<Flow>>> = Mutex::new(Vec::new());
static MANY: AtomicUsize = AtomicUsize::new(0);

pub fn install(base: usize, [write, prologue, camera]: [u32; 3], stream: [u32; 8]) {
    let [
        text,
        add,
        add_prologue,
        task,
        task_prologue,
        work,
        head,
        head_prologue,
    ] = stream;
    if head != 0 {
        // SAFETY: a call in the mapped host image and what it is to, per the manifest.
        unsafe {
            let hook = read_head as *const () as usize;
            let head = base + head as usize;
            crate::frame::redirect_from(base, &[head], head_prologue as usize, hook, &HEAD);
        }
    }
    if write == 0 || !Speed::PlayPlace.on() {
        return;
    }
    let _ = CAMERA.set(camera as usize);
    // SAFETY: functions of the mapped host image, their prologues and two calls, per the manifest;
    // the engine has not run them yet.
    unsafe {
        let detour = |at: u32, prologue: u32, hook, original| {
            crate::frame::detour(base + at as usize, prologue as usize, hook, original)
        };
        detour(write, prologue, give as *const () as usize, &WRITE);
        if text != 0 && Speed::PlayStream.on() && crate::patch::test_sources() {
            WORK.store(base + work as usize, Relaxed);
            detour(add, add_prologue, add_chunk as *const () as usize, &ADD);
            detour(task, task_prologue, do_work as *const () as usize, &TASK);
            let text = base + text as usize;
            crate::frame::redirect_call(base, text, write_text as *const () as usize, &TEXT);
        }
    }
}

unsafe extern "C-unwind" fn write_text(
    out: *mut Place,
    a: usize,
    b: usize,
    c: usize,
    d: usize,
    e: usize,
    f: usize,
) -> usize {
    if out as usize == WITHOUT_TEXT.load(Relaxed) {
        return 0;
    }
    // SAFETY: the engine's own function and arguments.
    unsafe { std::mem::transmute::<usize, Text>(TEXT.load(Acquire))(out, a, b, c, d, e, f) }
}

fn adder() -> Add {
    // SAFETY: the detour's copy of the engine's function.
    unsafe { std::mem::transmute(ADD.load(Acquire)) }
}

unsafe extern "C-unwind" fn add_chunk(
    text: *const *mut Place,
    buffer: *mut Buffer,
    name: *const [u8; 4],
    flags: i32,
) -> usize {
    // SAFETY: the engine's own arguments, here and below.
    let out = unsafe { *text };
    if out as usize != IN_CHUNKS.load(Relaxed) {
        return unsafe { adder()(text, buffer, name, flags) };
    }
    let flow = NOW.lock().unwrap().clone().unwrap();
    let mut chunks = flow.chunks.lock().unwrap();
    let first = chunks.counts.is_none();
    // Without a reader any more there is no use for it.
    if chunks.all {
        return 0;
    }
    // SAFETY: the file's header is in the text by now, and the buffer is the writer's, which it
    // empties before its next chunk or grows anew.
    let (name, bytes) = unsafe {
        if first {
            chunks.counts = Some(*((*out).0[0] as *const [u32; 2]).add(2));
        }
        let [at, len, _] = (*buffer).0;
        let bytes = if len < 1 << 16 {
            Bytes::Own(std::slice::from_raw_parts(at as *const u8, len).to_vec())
        } else {
            (*buffer).0 = [0; 3];
            Bytes::Studio([at, len])
        };
        (*name, bytes)
    };
    chunks.next.push_back((name, bytes));
    drop(chunks);
    flow.more.notify_all();
    if first {
        turn(Start::Flowing, |s| matches!(s, Start::Named));
    }
    0
}

/// Whether a server may ask for a chunk.
pub fn flows() -> bool {
    MANY.load(Acquire) != 0
}

/// The one that a server got by this chunk.
fn named([name, number]: [[u8; 4]; 2]) -> Option<Arc<Flow>> {
    let number = u32::from_le_bytes(number);
    let this = |f: &&Arc<Flow>| &name == NAME && f.number == number;
    FLOWS.lock().unwrap().iter().find(this).cloned()
}

/// The one that the test now starting reads.
fn last() -> Option<Arc<Flow>> {
    FLOWS.lock().unwrap().last().cloned()
}

/// Longer than Edit is ever busy. Studio itself waits for it without an end.
const LONG: Duration = Duration::from_secs(600);

/// The next chunk of the place that a server got by this chunk, once it is written.
pub fn next(by: [[u8; 4]; 2]) -> Option<Chunk> {
    let flow = named(by)?;
    let next = (flow.wait(LONG, |c| !c.next.is_empty()).next).pop_front();
    // Studio says what is wrong with a place that ends too early.
    if next.as_ref().is_none_or(|n| &n.0 == b"END\0") {
        let mut flows = FLOWS.lock().unwrap();
        flows.retain(|f| f.number != flow.number);
        MANY.store(flows.len(), Release);
        drop(flows);
        turn(Start::Over, |s| matches!(s, Start::Named | Start::Flowing));
    }
    next
}

/// `(result, stream, header)`. The reader makes room for as many types and objects as it says.
unsafe extern "C-unwind" fn read_head(
    result: *mut u8,
    stream: usize,
    header: *mut [u32; 8],
) -> *mut u8 {
    // SAFETY: the engine's own function and arguments.
    unsafe {
        let out = std::mem::transmute::<usize, Head>(HEAD.load(Acquire))(result, stream, header);
        if flows()
            && let Some(flow) = crate::patch::place_name(stream).and_then(named)
        {
            flow.begin();
            if let Some(counts) = flow.wait(LONG, |c| c.counts.is_some()).counts {
                [(*header)[4], (*header)[5]] = counts;
            }
        } else {
            crate::spare::head_fits(stream, header);
        }
        out
    }
}

/// Studio has Edit write the place, and later the server load it, and waits for each. Edit needn't
/// even be free for a place that it writes in chunks already.
unsafe extern "C-unwind" fn do_work(
    result: *mut u8,
    model: usize,
    work: *mut [usize; 4],
) -> *mut u8 {
    let ask = work.cast::<Ask>();
    // SAFETY: the engine's own function and arguments, here and below. The two bits of its table say
    // that the work is in `work` itself and that nothing has to end it.
    if unsafe { (*work)[3] } == WORK.load(Relaxed) | 2 {
        if matches!(*START.lock().unwrap(), Start::Coming) {
            ASKS.store(unsafe { (*ask).out } as usize, Release);
        }
    } else if let Some(flow) = last() {
        // What needs Edit is done now. Nobody has a lock of the server's yet, for which something
        // that has Edit could wait, so the reader only waits for a write that goes on.
        flow.begin();
        drop(flow.wait(LONG, |c| c.counts.is_some()));
    }
    unsafe { std::mem::transmute::<usize, Task>(TASK.load(Acquire))(result, model, work) }
}

fn engine() -> Write {
    // SAFETY: the detour's copy of the engine's function.
    unsafe { std::mem::transmute(WRITE.load(Acquire)) }
}

/// In a step of `edit`, which holds its lock as the engine does for this call.
unsafe fn write_to(out: &mut Place, edit: usize) {
    // SAFETY: caller contract.
    unsafe { engine()(&Ask { camera: true, out }, edit) };
}

/// The ids and the camera, and instead of the text one that names `flow`.
unsafe fn name(ask: *const Ask, edit: usize, flow: &Flow) {
    // SAFETY: a request for a place of `edit`, in a step of it.
    unsafe {
        let out = (*ask).out;
        WITHOUT_TEXT.store(out as usize, Relaxed);
        let end = luau::Defer(|| WITHOUT_TEXT.store(0, Relaxed));
        engine()(ask, edit);
        drop(end);
        // The text has to be the engine's own, so its writer makes it. The first chunk is only as
        // long as the file's header, which goes over it.
        for bytes in [&mut [0; 16][..], &mut flow.number.to_le_bytes()] {
            let mut buffer = Buffer([bytes.as_mut_ptr() as usize, bytes.len(), bytes.len()]);
            adder()(&out, &mut buffer, NAME, 2);
        }
        *((*out).0[0] as *mut [u8; 32]) = HEADER;
    }
}

/// A test starts, and its server asks for the place in a moment. One that comes in chunks is written
/// only then: before that Studio's main thread needs Edit, which the write would keep from it.
pub fn coming() {
    if TEXT.load(Acquire) == 0 {
        write_ahead();
    } else if luau::ALONE.load(Relaxed) {
        turn(Start::Coming, |s| matches!(s, Start::Over));
    }
}

/// Write the place on its next step, unless the engine is there first. In Team Create the engine
/// writes a copy of the place instead, and to write the place itself there crashed it.
fn write_ahead() {
    if !luau::ALONE.load(Relaxed)
        || WRITE.load(Acquire) == 0
        || !turn(Start::Asked, |s| matches!(s, Start::Over))
    {
        return;
    }
    let work = || {
        let edit = luau::edit_data_model();
        if edit == 0 || !turn(Start::Writing, |s| matches!(s, Start::Asked)) {
            return;
        }
        let writes = |s: &Start| matches!(s, Start::Writing);
        // Studio writes the place itself where this ends by an exception.
        let _end = luau::Defer(|| {
            turn(Start::Over, writes);
        });
        let mut out = Place::new();
        // SAFETY: the DataModel of the step that this runs in.
        unsafe { write_to(&mut out, edit) };
        // Unless the start is over meanwhile.
        turn(Start::Written(edit, out), writes);
    };
    luau::submit(0, luau::Job::After(luau::AfterDrag(Box::new(work))));
}

/// Go on to `next` if the start is where `from` wants it.
fn turn(next: Start, from: impl Fn(&Start) -> bool) -> bool {
    let mut start = START.lock().unwrap();
    let goes = from(&start);
    if goes {
        *start = next;
        CHANGED.notify_all();
    }
    goes
}

/// Studio needs Edit to write the place and again briefly to pick it up.
/// Let the server start reading it while recovery locks Edit for its own write.
pub fn before_recovery() {
    // A dropped Play mustn't hold up recovery. But a start that gives way takes as long again as the copy,
    // and behind a Stop, or on a busy computer, it can need a while until its server asks.
    let [brief, longer] = [200, 2000].map(Duration::from_millis);
    let mut start = START.lock().unwrap();
    // Recovery would wait for the end of the write anyway, but this keeps a thread of Studio's.
    for (longest, still) in [
        (
            longer,
            (|s| matches!(s, Start::Coming | Start::Asked)) as fn(&mut Start) -> bool,
        ),
        (Duration::from_secs(10), |s| matches!(s, Start::Writing)),
        (brief, |s| matches!(s, Start::Written(..))),
        (longer, |s| matches!(s, Start::Named)),
    ] {
        start = CHANGED.wait_timeout_while(start, longest, still).unwrap().0;
    }
}

/// Stop takes back a start while its server reads the place, which Studio waits for: let it end here.
/// Who is whose child comes last, so this server has nothing in it and runs no script.
pub(crate) fn cut() {
    for flow in FLOWS.lock().unwrap().iter() {
        let mut chunks = flow.chunks.lock().unwrap();
        chunks.counts.get_or_insert_default();
        chunks.next.clear();
        let end = Bytes::Own(b"</roblox>".to_vec());
        chunks.next.push_back((*b"END\0", end));
        drop(chunks);
        flow.end();
    }
}

/// Studio can still cancel a Solo while it copies the place for the server.
pub(crate) fn copying() -> bool {
    !matches!(*START.lock().unwrap(), Start::Over)
}

/// The first end of a stream after handoff closes the window, even if another
/// package finished before the place. One in chunks knows its own end.
pub(crate) fn end_of_stream() {
    turn(Start::Over, |s| matches!(s, Start::Reading));
}

/// What was written ahead, for a server that `reads` it now.
fn take(reads: bool) -> Option<(usize, Place)> {
    let next = if reads { Start::Reading } else { Start::Over };
    let before = std::mem::replace(&mut *START.lock().unwrap(), next);
    CHANGED.notify_all();
    match before {
        Start::Written(of, place) => Some((of, place)),
        _ => None,
    }
}

/// A server gets the name of this one.
fn hand(flow: Arc<Flow>) {
    let mut flows = FLOWS.lock().unwrap();
    // A server that failed in the middle of a place never came to its end.
    if flows.len() > 1 {
        flows.remove(0).drop_rest();
    }
    flows.push(flow);
    MANY.store(flows.len(), Release);
    crate::trace::line(format_args!(
        "play: the server reads the place while Edit writes it"
    ));
}

/// The start is over.
pub fn forget() {
    take(false);
}

/// Edit rests. The server of a test that was stopped in the middle of the place left the remainder.
pub fn settle() {
    if flows() && !copying() {
        MANY.store(0, Release);
        for flow in FLOWS.lock().unwrap().drain(..) {
            flow.drop_rest();
        }
        crate::trace::line(format_args!("play: nobody reads the rest of the place"));
    }
}

unsafe extern "C-unwind" fn give(ask: *const Ask, data_model: usize) {
    // SAFETY: the engine's own arguments.
    unsafe {
        let copy = crate::worker::take_test_copy(true);
        let asks = ASKS.swap(0, AcqRel);
        if copy.is_none() && asks != 0 && asks == (*ask).out as usize {
            let flow = Flow::new();
            // Unless the start is over meanwhile.
            if turn(Start::Named, |s| matches!(s, Start::Coming)) {
                name(ask, data_model, &flow);
                hand(flow);
                return;
            }
        }
        let ahead = take(luau::ALONE.load(Relaxed) && crate::patch::test_sources());
        match ahead.filter(|p| p.0 == data_model) {
            Some((_, place)) => place.hand(ask),
            None => engine()(ask, data_model),
        }
        if let Some(dir) = copy {
            (*(*ask).out).change(&dir);
        }
    }
}
