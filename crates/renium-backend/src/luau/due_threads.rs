//! Studio resumes all threads that are due in one step. Where a test has millions, or some that never
//! yield, its Stop would wait for all of them, and with it the place behind the test.
use super::*;
use std::time::{Duration, Instant};

/// See `DueThreads` in renium-prep.
#[derive(Clone, Copy, Deserialize)]
pub struct Rule {
    resume: [(usize, usize); 2],
    deadline: usize,
    limited: usize,
}

static RULE: OnceLock<Rule> = OnceLock::new();
static RESUME: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

struct Resuming {
    part: usize,
    since: Instant,
    ended: bool,
}

/// Who resumes threads now, which also goes on inside another. Each lives as long as it does.
static RESUMING: Mutex<Vec<Resuming>> = Mutex::new(Vec::new());

pub(super) fn install(base: usize, rule: Option<Rule>) {
    let Some(rule) = rule else { return };
    let _ = RULE.set(rule);
    let hooks = [
        resume::<0> as *const () as usize,
        resume::<1> as *const () as usize,
    ];
    for (((at, prologue), hook), own) in rule.resume.into_iter().zip(hooks).zip(&RESUME) {
        // SAFETY: functions of the mapped host image and their prologues, per the manifest.
        unsafe { crate::frame::detour(base + at, prologue, hook, own) };
    }
}

unsafe extern "C-unwind" fn resume<const N: usize>(
    part: usize,
    a: usize,
    b: usize,
    c: usize,
) -> usize {
    RESUMING.lock().unwrap().push(Resuming {
        part,
        since: Instant::now(),
        ended: false,
    });
    // Also where it ends by an exception: `end` would write into a context that is gone.
    let _end = Defer(|| {
        let mut resuming = RESUMING.lock().unwrap();
        let last = resuming.iter().rposition(|r| r.part == part).unwrap();
        // `BindToClose` and what else a test does at its end have their time.
        if resuming.remove(last).ended && !resuming.iter().any(|r| r.part == part && r.ended) {
            limit(part, false);
        }
    });
    type Resume = unsafe extern "C-unwind" fn(usize, usize, usize, usize) -> usize;
    // SAFETY: the engine's own function with its own arguments.
    unsafe { std::mem::transmute::<usize, Resume>(RESUME[N].load(Relaxed))(part, a, b, c) }
}

fn limit(part: usize, on: bool) {
    let rule = RULE.get().unwrap();
    // SAFETY: two fields of a live context, which its scripts only read.
    unsafe {
        AtomicU64::from_ptr((part + rule.deadline) as *mut u64).store(0, Relaxed);
        AtomicBool::from_ptr((part + rule.limited) as *mut bool).store(on, Release);
    }
}

static STOP_SERVER: AtomicBool = AtomicBool::new(false);

/// A separate server has one test. Its play state lives in Edit.
pub(crate) fn stop_server() {
    STOP_SERVER.store(true, Relaxed);
    loop {
        end();
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The test DataModel `i` takes a step. It takes some more once it is to stop, and where a listener held
/// one up for the 10 s that a script may run, those that follow get a second each.
pub(super) fn step(l: L, i: usize) {
    static LAST: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    let now = crate::frame::clock();
    let last = LAST[i].swap(now, Relaxed);
    if now - last > 10_000
        && (STOP_SERVER.load(Relaxed) || play_state() == renium_ipc::PlayState::Stopping)
    {
        let limited = run(l, |t| {
            let s = S(t);
            let context = s.service(c"ScriptContext");
            s.method(context, c"SetTimeout", 0, |s| (s.num(1.), 1).1);
        });
        line(format_args!("luau: a Stop limits the scripts: {limited:?}"));
    }
}

/// The `ScriptContext` of the server and of the client of a test in this program.
static TESTS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
/// Whether each is to stop: the next one can be asked for while it closes.
static STOPS: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];

/// The test that runs is to stop, or is over. The next one can start before anybody looks at its scripts.
pub(super) fn stops() {
    for (stops, _) in (STOPS.iter().zip(&TESTS)).filter(|(_, test)| test.load(Relaxed) != 0) {
        stops.store(true, Relaxed);
    }
}

/// What ran out of time in each since the Stop, and how often.
static ENDED: [Mutex<Vec<(usize, i32)>>; 2] = [const { Mutex::new(Vec::new()) }; 2];

pub(super) fn begins(s: S, client: bool) {
    let context = s.service(c"ScriptContext");
    // SAFETY: an Instance userdata holds its shared_ptr.
    let context = unsafe { *((api().topointer)(s.0, context) as *const usize) };
    ENDED[client as usize].lock().unwrap().clear();
    STOPS[client as usize].store(false, Relaxed);
    log::cut(false);
    find_stack(s.0);
    TESTS[client as usize].store(context, Relaxed);
}

/// The server's.
pub(super) fn server() -> usize {
    TESTS[0].load(Relaxed)
}

/// Another place opens in Edit. Its `ScriptContext` can lie where that of a test was.
pub(super) fn forget() {
    TESTS.iter().for_each(|t| t.store(0, Relaxed));
}

/// Where a thread has the start of its stack, 0 if that is not known.
static STACK: AtomicUsize = AtomicUsize::new(0);

/// Of a new thread with one value, its stack, its base and its top follow each other.
fn find_stack(l: L) {
    // SAFETY: a new thread, which is as long as `thread_classes` says, and is dropped again.
    let fields = unsafe {
        let t = (api().newthread)(l);
        (api().pushnil)(t);
        let fields = *(t as *const [usize; 17]);
        (api().settop)(l, -2);
        fields
    };
    let has = |at: usize| fields.contains(&at);
    let stack = (fields.iter()).position(|&at| at != 0 && has(at + VALUE) && has(at + 2 * VALUE));
    STACK.store(stack.map_or(0, |i| i * 8), Relaxed);
}

/// The size of a value on it.
const VALUE: usize = 16;

/// The function that a thread began with, 0 if that is not known.
pub(super) unsafe fn root(l: L) -> usize {
    match STACK.load(Relaxed) {
        0 => 0,
        // SAFETY: a field of a live thread that runs, which has the function above the first value.
        at => unsafe { *((*((l as usize + at) as *const usize) + VALUE) as *const usize) },
    }
}

/// Whether this is a test in this program.
pub(super) fn of_test(context: usize) -> bool {
    context != 0 && TESTS.iter().any(|t| t.load(Relaxed) == context)
}

/// Which of them this is, if it is to stop or Studio still puts it away. Edit counts as the first one when it
/// only has to save.
pub(super) fn ending(context: usize) -> Option<usize> {
    let test = TESTS.iter().position(|t| t.load(Relaxed) == context);
    if crate::worker::left() {
        return test.or(Some(0));
    }
    let test = test?;
    let ends = STOPS[test].load(Relaxed)
        || STOP_SERVER.load(Relaxed)
        // A Stop can come before this part of the test.
        || play_state() == renium_ipc::PlayState::Stopping;
    if ends {
        STOPS[test].store(true, Relaxed);
    }
    ends.then_some(test)
}

/// The least that a script has, in seconds.
pub(super) const MOMENT: f64 = 0.02;

/// Whether `who` may run on, which has worked for `ran` seconds in such a test. Each step runs all that listens
/// to it, and Edit waits for each. So what never yields has half as long every time. A server may have
/// something to save, for which its first one has the 10 s that Studio gives. `Some` says whether this one
/// was ended before.
pub(super) fn goes_on(test: usize, who: usize, ran: f64) -> Option<bool> {
    let mut ended = ENDED[test].lock().unwrap();
    let time = if test == 0 && ended.is_empty() {
        10.
    } else {
        1.
    };
    let at = ended.iter().position(|e| e.0 == who && who != 0);
    let times = at.map_or(0, |at| ended[at].1);
    if ran < (time / f64::from(times).exp2()).max(MOMENT) {
        return Some(times > 0);
    }
    match at {
        Some(at) => ended[at].1 += 1,
        None => {
            line(format_args!(
                "luau: a Stop ends {who:#x} of test {test} after {ran:.2} s"
            ));
            ended.push((who, 1));
        }
    }
    None
}

/// The test in this program is to stop. No script may run for more than 10 s, so what has resumed
/// threads for longer goes on for too long.
pub(crate) fn end() {
    for r in &mut *RESUMING.lock().unwrap() {
        if !r.ended && r.since.elapsed() > Duration::from_secs(10) {
            line(format_args!(
                "luau: a Stop ends the threads of {:#x}",
                r.part
            ));
            r.ended = true;
            limit(r.part, true);
        }
    }
}

#[cfg(test)]
#[test]
fn what_never_yields_has_less_time_each_time() {
    ENDED.iter().for_each(|e| e.lock().unwrap().clear());
    let (server, client) = (0, 1);
    // A server's first one has Studio's time, and a client's a second.
    assert_eq!(goes_on(server, 7, 9.9), Some(false));
    assert_eq!(goes_on(server, 7, 10.), None);
    assert_eq!(goes_on(client, 8, 0.9), Some(false));
    assert_eq!(goes_on(client, 8, 1.), None);
    assert_eq!(goes_on(server, 7, 0.4), Some(true));
    assert_eq!(goes_on(server, 7, 0.5), None);
    assert_eq!(goes_on(server, 7, 0.25), None);
    // Another one does not suffer for it, and who is not known is not taken for another.
    assert_eq!(goes_on(server, 9, 0.9), Some(false));
    assert_eq!(goes_on(server, 0, 1.), None);
    assert_eq!(goes_on(server, 0, 0.9), Some(false));
    for _ in 0..90 {
        assert_eq!(goes_on(server, 7, MOMENT / 2.), Some(true));
        goes_on(server, 7, 0.3);
    }
    assert_eq!(goes_on(server, 7, MOMENT), None);
}

#[cfg(test)]
#[test]
fn an_exception_leaves_no_context_listed() {
    RESUME[0].store(crate::task::throws as *const () as usize, Relaxed);
    let context = 0x1234;
    // SAFETY: that takes no arguments, and `end` finds nothing it could write to.
    assert!(!unsafe {
        crate::task::completes(|| {
            resume::<0>(context, 0, 0, 0);
        })
    });
    assert!(!(RESUMING.lock().unwrap().iter()).any(|r| r.part == context));
}
