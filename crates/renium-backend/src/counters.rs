//! The counters that Studio sends to Roblox while it starts.
//!
//! What reports them is there for as long as somebody holds it. Until Studio's own start takes hold
//! of it, each counter makes one and lets it go, and to let it go is to wait for Roblox's answer, a
//! second at most. The main thread stood still for that at the crash handler's counter, and again
//! at the one for Studio's settings. The request goes on without the wait, so while Studio starts
//! there is none. Studio waits as before when it closes, or its last counters would be lost.
//!
//! It also waits where an answer has come, on a thread of its own: Studio counts each answer, and an
//! answer that comes while it is waited for is not counted. Without that wait each led to the next
//! report, 1,400 of them while a slow line brought Studio's settings, and the question for the
//! sign-in stood eight seconds behind them.
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering::*};
use std::sync::{OnceLock, RwLock};
use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;

type End = unsafe extern "C-unwind" fn(usize);

static END: AtomicUsize = AtomicUsize::new(0);
/// Studio's setting for the longest wait, in milliseconds.
static WAIT: AtomicUsize = AtomicUsize::new(0);
/// What takes an answer of Roblox's.
static ANSWERED: OnceLock<std::ops::Range<usize>> = OnceLock::new();

/// Whether this counter is about an answer that has just come.
fn answered() -> bool {
    let mut way = [std::ptr::null_mut(); 12];
    // SAFETY: as many as fit.
    let n = unsafe { RtlCaptureStackBackTrace(0, 12, way.as_mut_ptr(), std::ptr::null_mut()) };
    let answers = ANSWERED.get();
    answers.is_some_and(|f| {
        way[..n as usize]
            .iter()
            .any(|at| f.contains(&(*at as usize)))
    })
}

unsafe extern "C-unwind" fn end(reporter: usize) {
    // SAFETY: the function of the redirected call, and a value in Studio's data section.
    let (end, wait) = unsafe {
        (
            std::mem::transmute::<usize, End>(END.load(Acquire)),
            AtomicI32::from_ptr(WAIT.load(Acquire) as *mut i32),
        )
    };
    if crate::frame::shutting_down() || answered() {
        return unsafe { end(reporter) };
    }
    let before = wait.swap(0, AcqRel);
    unsafe { end(reporter) };
    // Unless Roblox's settings have come in between.
    let _ = wait.compare_exchange(0, before, AcqRel, Relaxed);
}

// A reporter can be making an HTTP request on a worker while the main thread replaces
// Studio's initial User-Agent. Its string assignment publishes the new capacity before
// the pointer. A request can then take the old inline text for a heap address. Protect
// just construction and replacement. The lock is gone before a request is sent.
static AGENT: RwLock<()> = RwLock::new(());
static REQUEST: AtomicUsize = AtomicUsize::new(0);
static SET_AGENT: AtomicUsize = AtomicUsize::new(0);
type Request = unsafe extern "C-unwind" fn(usize) -> usize;
type SetAgent = unsafe extern "C-unwind" fn(usize);

unsafe extern "C-unwind" fn request(this: usize) -> usize {
    let _read = AGENT.read().unwrap();
    // SAFETY: both calls construct the same HttpRequest base with no other arguments.
    unsafe { std::mem::transmute::<usize, Request>(REQUEST.load(Acquire))(this) }
}

unsafe extern "C-unwind" fn set_agent(value: usize) {
    let _write = AGENT.write().unwrap();
    // SAFETY: both calls pass the new string to Studio's setter unmodified.
    unsafe { std::mem::transmute::<usize, SetAgent>(SET_AGENT.load(Acquire))(value) }
}

/// Protect the shared User-Agent even with ordinary waits. Only shorten the wait when
/// the manifest identifies both sides of the handoff.
///
/// # Safety
/// The engine at `base` is the one of the manifest and has sent no counter yet.
pub unsafe fn install(base: usize, [call, wait]: [u32; 2], [from, to]: [u32; 2], agent: [u32; 4]) {
    use crate::frame::redirect_call;
    if agent.contains(&0) {
        return;
    }
    let [a, b, c, d] = agent;
    let read = request as Request as usize;
    let write = set_agent as SetAgent as usize;
    // SAFETY: the manifest identifies each pair of calls before Studio starts.
    unsafe {
        for site in [a, b] {
            redirect_call(base, base + site as usize, read, &REQUEST);
        }
        for site in [c, d] {
            redirect_call(base, base + site as usize, write, &SET_AGENT);
        }
    }
    if call == 0
        || from == 0
        || REQUEST.load(Acquire) == 0
        || SET_AGENT.load(Acquire) == 0
        || !crate::speed::Speed::Counters.on()
    {
        return;
    }
    let _ = ANSWERED.set(base + from as usize..base + to as usize);
    WAIT.store(base + wait as usize, Release);
    let call = base + call as usize;
    unsafe { redirect_call(base, call, end as End as usize, &END) };
}
