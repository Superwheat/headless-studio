//! Steps for listeners alone.
//!
//! In Studio the listeners of `Heartbeat` and `RenderStepped` run sixty times a second, also while
//! nobody does anything, and code counts these steps and makes its waits out of them. For that a
//! whole step of the engine wakes all its workers, which takes some 3 ms of processor time. So
//! `frame` lets a resting engine step twice a second at most, and in between the main thread raises
//! the signals itself, out of the wait in which it rests: the listeners get every step, and nobody
//! else wakes. When one of them does something that the engine has to see, whole steps follow at
//! once (see `own_work::look`).
//!
//! In a place that is only open the engine raises nothing else in a step: `Stepped` and the like
//! belong to a running one.
use crate::{frame, headless, luau, speed::Speed, task, trace::line};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};
use std::time::Instant;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, SetWaitableTimer,
    TIMER_ALL_ACCESS,
};

/// `raise(dm, seconds)`: input, then `PreRender`, `RenderStepped` and what is bound to a step.
type Raise = unsafe extern "C-unwind" fn(usize, f32);

/// Microseconds from one step to the next.
const STEP: u64 = 16_667;

static RAISE: AtomicUsize = AtomicUsize::new(0);
/// `input(UserInputService, seconds)`, of which `raise` is mostly made.
static INPUT: AtomicUsize = AtomicUsize::new(0);
/// Where a job that raises `Heartbeat` has its DataModel.
static DATA_MODEL: AtomicUsize = AtomicUsize::new(0);
/// That of the open place, 0 until its next whole step.
static JOB: AtomicUsize = AtomicUsize::new(0);
/// The place closes, and its jobs with it.
static CLOSES: AtomicBool = AtomicBool::new(false);
/// When the listeners of `PreRender` and of `Heartbeat` ran last, and whether that was in one of
/// these steps.
static LAST: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static ALONE: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];
/// When the next one is due.
static NEXT: AtomicU64 = AtomicU64::new(0);
/// The main thread takes one now.
static INSIDE: AtomicBool = AtomicBool::new(false);

fn clock() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_micros() as u64
}

/// See `Render::beat` in renium-prep.
pub(crate) fn install(base: usize, rules: [u32; 5]) {
    let [raise, of_raise, input, of_input, data_model] = rules.map(|n| n as usize);
    if raise == 0 || !headless::no_shell() || !Speed::LightSteps.on() {
        return;
    }
    DATA_MODEL.store(data_model, Relaxed);
    // SAFETY: functions of the mapped host image and their prologues, per the manifest.
    unsafe {
        let hook = pre_render as *const () as usize;
        frame::detour(base + raise, of_raise, hook, &RAISE);
        let hook = hear_input as *const () as usize;
        frame::detour(base + input, of_input, hook, &INPUT);
    }
}

/// Seconds since these listeners last ran. In a whole step the engine counts them from the last
/// whole one.
fn told(i: usize, seconds: f64) -> f64 {
    let now = clock();
    let last = LAST[i].swap(now, Relaxed);
    if ALONE[i].swap(false, Relaxed) {
        seconds.min((now - last) as f64 / 1e6)
    } else {
        seconds
    }
}

/// Time the camera and physics separately, and only for the view being recorded.
pub(crate) fn frame_seconds(dm: usize, dt: f64, render: bool) -> f64 {
    use std::sync::Mutex;
    static CARRY: [Mutex<(usize, f64)>; 2] = [const { Mutex::new((0, 0.)) }; 2];
    let recording = dm != 0 && headless::FULL_RATE.load(Relaxed) == dm;
    // Cameras can follow os.clock(). Let an early callback wait for its slot,
    // at most two milliseconds. A late one never waits.
    if render && recording {
        static NEXT_RENDER: AtomicU64 = AtomicU64::new(0);
        let now = clock();
        let due = NEXT_RENDER.load(Relaxed).clamp(now, now + STEP / 8);
        NEXT_RENDER.store(due + STEP, Relaxed);
        if due > now {
            std::thread::sleep(std::time::Duration::from_micros(due - now));
        }
    }
    let mut carry = CARRY[usize::from(render)].lock().unwrap();
    if carry.0 != dm {
        if !recording {
            return dt;
        }
        *carry = (dm, 0.);
    }
    recorded_step(dt, &mut carry.1, recording)
}

/// Scheduling jitter across a physics tick boundary can turn two equal frames into
/// a short and a long one. Carry the difference to the next step. A missed frame
/// or the end of the film settles it in real time.
fn recorded_step(dt: f64, carry: &mut f64, recording: bool) -> f64 {
    let elapsed = dt + *carry;
    let step = if recording && (elapsed - 1. / 60.).abs() < 1. / 120. {
        1. / 60.
    } else {
        elapsed.max(0.)
    };
    *carry = elapsed - step;
    step
}

#[test]
fn recording_preserves_elapsed_time() {
    let mut carry = 0.;
    for (dt, recording) in [(0.04, true), (0.016, false)] {
        let frame = recorded_step(0.015, &mut carry, true);
        assert_eq!(frame, 1. / 60.);
        let next = recorded_step(dt, &mut carry, recording);
        assert!((frame + next - 0.015 - dt).abs() < 1e-12);
        assert_eq!(carry, 0.);
    }
}

unsafe extern "C-unwind" fn pre_render(dm: usize, seconds: f32) {
    let seconds = if dm == luau::open_place() {
        told(0, seconds.into())
    } else {
        seconds.into()
    };
    let seconds = frame_seconds(dm, seconds, true) as f32;
    // SAFETY: the engine's own function with its own arguments.
    unsafe { std::mem::transmute::<usize, Raise>(RAISE.load(Relaxed))(dm, seconds) }
}

/// Keys and the like that come end the rest, so in a step for listeners alone there are none.
unsafe extern "C-unwind" fn hear_input(service: usize, seconds: f32) {
    if !inside() {
        // SAFETY: as above.
        unsafe { std::mem::transmute::<usize, Raise>(INPUT.load(Relaxed))(service, seconds) }
    }
}

/// A whole step raises `Heartbeat`, `seconds` after the last one.
///
/// # Safety
/// `job` is a live `HeartbeatTask`.
pub(crate) unsafe fn whole(job: usize, seconds: f64) -> f64 {
    let data_model = DATA_MODEL.load(Relaxed);
    // SAFETY: a pointer in the job, per the manifest.
    if !on()
        || CLOSES.load(Relaxed)
        || unsafe { *((job + data_model) as *const usize) } != luau::open_place()
    {
        return seconds;
    }
    NEXT.store(clock() + STEP, Relaxed);
    JOB.store(job, Release);
    told(1, seconds)
}

pub(crate) fn opened() {
    JOB.store(0, Release);
    CLOSES.store(false, Release);
}

/// On the main thread, before the place and its jobs go.
pub(crate) fn closes() {
    CLOSES.store(true, Relaxed);
    JOB.store(0, Release);
}

pub(crate) fn closing() -> bool {
    CLOSES.load(Acquire)
}

pub(crate) fn on() -> bool {
    DATA_MODEL.load(Relaxed) != 0
}

pub(crate) fn inside() -> bool {
    INSIDE.load(Relaxed)
}

/// What ends the main thread's rest for the next one.
pub(crate) enum Next {
    Timer(HANDLE),
    /// Milliseconds. Under Wine a wait ends on time by itself, and to set a timer costs as much there
    /// as the listeners do.
    In(u32),
}

/// None if no step is to come.
pub(crate) fn next() -> Option<Next> {
    static TIMER: OnceLock<usize> = OnceLock::new();
    // A whole step that `closes` overtook puts its job back.
    if JOB.load(Acquire) == 0 || closing() || inside() || !frame::rests_between_listeners() {
        return None;
    }
    let left = NEXT.load(Relaxed).saturating_sub(clock());
    if crate::window::wine().is_some() {
        return Some(Next::In(left.div_ceil(1000) as u32));
    }
    // SAFETY: a timer without a name, which only the main thread sets and waits for.
    unsafe {
        let timer = *TIMER.get_or_init(|| {
            let none = std::ptr::null();
            [CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, 0]
                .into_iter()
                .map(|flags| {
                    CreateWaitableTimerExW(none, none.cast(), flags, TIMER_ALL_ACCESS) as usize
                })
                .find(|timer| *timer != 0)
                .unwrap_or(0)
        }) as HANDLE;
        // In tenths of a microsecond, less than zero from now on.
        let left = left.max(1) as i64 * -10;
        let set =
            !timer.is_null() && SetWaitableTimer(timer, &left, 0, None, std::ptr::null(), 0) != 0;
        set.then_some(Next::Timer(timer))
    }
}

/// It is due.
pub(crate) fn step() {
    let (now, due, job) = (clock(), NEXT.load(Relaxed), JOB.load(Acquire));
    NEXT.store(if due + STEP > now { due } else { now } + STEP, Relaxed);
    if job == 0 {
        return;
    }
    // The steps' own clock stands still in a rest.
    crate::qt::set_clock();
    let dm = luau::open_place();
    let since = |i: usize| {
        let now = clock();
        ALONE[i].store(true, Relaxed);
        (now - LAST[i].swap(now, Relaxed)) as f64 / 1e6
    };
    INSIDE.store(true, Relaxed);
    let mut ended = false;
    // SAFETY: the open place and its job, which `closes` forgets before they go. The engine's view
    // raises `PreRender` on this thread too, and the lock gives it the right to change the place.
    // Nobody else would catch an exception of Studio's here, where Qt waits for a message.
    let raised = unsafe {
        luau::locked(dm, || {
            ended = task::completes(|| {
                std::mem::transmute::<usize, Raise>(RAISE.load(Relaxed))(dm, since(0) as f32);
                frame::heartbeat(job, since(1));
            });
        })
    };
    INSIDE.store(false, Relaxed);
    if raised.is_err() {
        closes();
    } else if !ended {
        line(format_args!(
            "beat: Studio threw an exception in a step for listeners"
        ));
        // `whole` brings it back.
        JOB.store(0, Release);
    }
    frame::go_on();
}
