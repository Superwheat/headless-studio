//! What the open place and plugins do by themselves while nobody touches them: Luau threads that
//! sleep, listeners of `Heartbeat` and its like, tweens, sounds. The parked engine steps for them
//! (see `frame`).
use super::*;
use crate::message_box::{self, About};
use renium_ipc::patience;
use std::time::{Duration, Instant};

/// See `OwnWork` in renium-prep.
#[derive(Clone, Copy, Deserialize)]
pub struct Rule {
    clock: usize,
    ticks: usize,
    tasks: usize,
    task_due: usize,
    waits: usize,
    waits_in: usize,
    wait_due: usize,
    tweens: usize,
    new_tweens: usize,
    timers: usize,
    timer_due: usize,
    timer_changes: [(usize, usize); 2],
    interrupt: usize,
    states: usize,
    stride: usize,
    hidden: u32,
    limits: (usize, usize),
    since: [usize; 2],
    deadline: usize,
    context: usize,
    timeout: usize,
    began: (usize, usize),
    now: usize,
    ask: [usize; 3],
}

static RULE: OnceLock<Rule> = OnceLock::new();
/// The open place's `ScriptContext`, `TweenService` and `TimerService`, once they exist.
static SERVICES: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
/// Calls, returns and turns of loops since the last `look`, up to `BUSY`, in code of the place or
/// a plugin, not in the engine's own scripts.
static CALLS: AtomicU32 = AtomicU32::new(0);
/// Code that needs many steps for its work does as much in each. A listener that only looks takes a
/// few, Tag Editor's, which builds its tooltip anew every time, some hundred.
const BUSY: u32 = 5000;
/// As many before the `look` before that, of `PreRender` and of `Heartbeat`.
static BEFORE: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
/// Whether listeners of `PreRender` ran since the last `look` of `Heartbeat`.
static RENDERED: AtomicBool = AtomicBool::new(false);
/// When a sound last started, on the bridge's clock, while one plays (see `plays`).
static PLAYS: AtomicU64 = AtomicU64::new(0);
/// When the sleeping threads wake for which the engine does. What it adds itself while nobody asks
/// for anything, like its timer of 10 s, sleeps as long as it rests.
static OWN: Mutex<Vec<f64>> = Mutex::new(Vec::new());
/// When the first of them was to wake at the last `look`, on the engine's clock.
static DUE: AtomicU64 = AtomicU64::new(f64::INFINITY.to_bits());

/// What takes a timer away and what sets one.
static CHANGES: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
/// How many threads change a timer, and whether `timers` reads them.
static CHANGING: AtomicU32 = AtomicU32::new(0);
static READING: AtomicBool = AtomicBool::new(false);

/// Studio's script analysis changes timers on a thread of its own, without a lock.
fn change<T>(i: usize, call: impl FnOnce(usize) -> T) -> T {
    CHANGING.fetch_add(1, SeqCst);
    let _end = Defer(|| {
        CHANGING.fetch_sub(1, SeqCst);
    });
    // On a busy computer the one that reads may have to wait for this processor.
    while READING.load(SeqCst) {
        std::thread::yield_now();
    }
    call(CHANGES[i].load(Acquire))
}

unsafe extern "C-unwind" fn cancel(service: usize, id: u32) {
    type Call = unsafe extern "C-unwind" fn(usize, u32);
    // SAFETY: the engine's own function with its own arguments.
    change(0, |f| unsafe {
        std::mem::transmute::<usize, Call>(f)(service, id)
    })
}

unsafe extern "C-unwind" fn delay(service: usize, work: usize, seconds: f64) -> u32 {
    type Call = unsafe extern "C-unwind" fn(usize, usize, f64) -> u32;
    // SAFETY: as above.
    change(1, |f| unsafe {
        std::mem::transmute::<usize, Call>(f)(service, work, seconds)
    })
}

/// When the timers of `TimerService` are due. None while another thread changes one: that may want
/// what this thread holds, so nobody waits for it.
unsafe fn timers(rule: &Rule, service: usize) -> Option<Vec<f64>> {
    READING.store(true, SeqCst);
    let times = (CHANGING.load(SeqCst) == 0).then(|| {
        let mut times = Vec::new();
        // A node begins with its left child, its parent and its right child. The end stands for a
        // missing one, and its parent is the root.
        // SAFETY: the map of a live service, which nobody changes now.
        unsafe {
            let [end, count] = *((service + rule.timers) as *const [usize; 2]);
            let mut nodes = vec![*((end + 8) as *const usize)];
            while let Some(node) = nodes.pop().filter(|_| times.len() <= count) {
                if node != end {
                    let [left, _, right] = *(node as *const [usize; 3]);
                    nodes.extend([left, right]);
                    times.push(*((node + rule.timer_due) as *const f64));
                }
            }
        }
        times
    });
    READING.store(false, SeqCst);
    times
}

/// `headless`: what the engine calls while a script runs longer than Studio allows, 10 s.
static LIMITS: AtomicUsize = AtomicUsize::new(0);
static BEGAN: AtomicUsize = AtomicUsize::new(0);
static PATIENT: OnceLock<Rule> = OnceLock::new();

/// Studio counts a script's seconds by the clock. Where other programs want the processors as well, most
/// of them pass without the script, and a game that only has much to load ends like one that never would.
/// So each script has these seconds for itself, if they come within five minutes. Nobody looks before
/// Studio's time is over: what it works from then on stands for what it worked before.
struct Turn {
    /// When the script went on, by Studio's clock, which can be seconds late on a busy computer.
    began: u64,
    since: Instant,
    /// The thread it was on at the last look, and what that had worked. It can go on in another.
    thread: (u32, Duration),
    worked: Duration,
    over: bool,
}

impl Turn {
    /// The seconds a script has.
    const TIME: f64 = 10.;
    /// Windows counts what a thread works in steps of 16 ms.
    const LEAST: f64 = 0.25;

    fn new(began: f64, now: Instant, thread: (u32, Duration)) -> Self {
        Self {
            began: began.to_bits(),
            since: now,
            thread,
            worked: Duration::ZERO,
            over: false,
        }
    }

    /// What it has worked since the first look.
    fn work(&mut self, thread: (u32, Duration)) -> Duration {
        if thread.0 == self.thread.0 {
            self.worked += thread.1 - self.thread.1;
        }
        self.thread = thread;
        self.worked
    }

    /// Whether it had its time.
    fn over(&mut self, now: Instant, thread: (u32, Duration)) -> bool {
        self.work(thread);
        let (worked, passed) = (self.worked.as_secs_f64(), (now - self.since).as_secs_f64());
        self.over |= passed >= Self::LEAST
            && (worked / passed * Self::TIME + worked >= Self::TIME
                || Self::TIME + passed
                    >= patience::most(Duration::from_secs_f64(Self::TIME)).as_secs_f64());
        self.over
    }
}

/// Has a `look` at the script that went on at `began` and is on this thread now.
fn turn<T>(began: f64, look: impl FnOnce(&mut Turn, Instant, (u32, Duration)) -> T) -> T {
    static TURNS: Mutex<Vec<Turn>> = Mutex::new(Vec::new());
    // SAFETY: a plain question.
    let thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    let (now, thread) = (Instant::now(), (thread, patience::thread()));
    let mut turns = TURNS.lock().unwrap();
    let at = (turns.iter().position(|t| t.began == began.to_bits())).unwrap_or_else(|| {
        turns.retain(|t| now - t.since < Duration::from_secs(600));
        turns.push(Turn::new(began, now, thread));
        turns.len() - 1
    });
    look(&mut turns[at], now, thread)
}

/// Whether the script that went on at `began` had as much time as Studio means to give it.
fn had_its_time(began: f64) -> bool {
    turn(began, |turn, now, thread| {
        let (was, over) = (turn.over, turn.over(now, thread));
        if over && !was {
            let more = (now - turn.since).as_secs_f64();
            line(format_args!(
                "luau: a script had its time after {more:.1} s more"
            ));
        }
        over
    })
}

/// Of a plugin Studio then asks a person whether to stop it, and the plugin runs on until the answer. While
/// it asks it ends the next one without a question. On a busy computer a plugin that only has much to do
/// gets there, so that one waits for its own question. In a test that is to stop nobody is asked: it ends
/// the plugin.
unsafe extern "C-unwind" fn patient(limits: usize, l: L) {
    /// When the one began that Studio asked about last.
    static ASKED: AtomicU64 = AtomicU64::new(0);
    /// The identity of a plugin of the user.
    const PLUGIN: u32 = 5;
    let rule = PATIENT.get().unwrap();
    // The Edit place is there as long as a test. Otherwise it may just have closed.
    let stops =
        play_state() == renium_ipc::PlayState::Stopping && !globals().contains(&global_of(l));
    // SAFETY: called in the place of the engine's function, with its arguments; see `OwnWork`.
    unsafe {
        let [started, at] = rule.since;
        let started: unsafe extern "C" fn(L) -> usize = std::mem::transmute(started);
        let began = *((started(l) + at) as *const f64);
        let all_end = *((limits + rule.deadline) as *const u8) != 0;
        let plugin = identity(l) == PLUGIN && !all_end;
        // Luau calls this between any two instructions, which makes a script many times slower. Studio's
        // watchdog sets it again for the next look.
        let look = AtomicUsize::from_ptr((global_of(l) + rule.interrupt) as *mut usize);
        if !all_end && !stops && look.load(Relaxed) != interrupt as *const () as usize {
            look.store(0, Relaxed);
        }
        let mut now = began;
        std::mem::transmute::<usize, unsafe extern "C" fn(&mut f64)>(rule.now)(&mut now);
        // A place that closes gives its scripts 30 s more.
        let late = all_end && now >= *((limits + rule.deadline - 8) as *const f64);
        // Behind that, or where a Stop has ended the threads, the engine ends all but the plugin that it
        // still asks about.
        let mut about = if late { About::Ended } else { About::Script };
        let mut time = None;
        if let Some(test) = due_threads::ending(limits - rule.context).filter(|_| !late) {
            let [data, ..] = IDENTITY.get().unwrap().map(|n| n as usize);
            let script = THREAD_SCRIPT.get().unwrap().map_or(0, |script| {
                *((*((l as usize + data) as *const usize) + script) as *const usize)
            });
            // What saves a game can be in the same script of the server.
            let who = if test == 0 {
                due_threads::root(l)
            } else {
                // What a driver runs has no script, and one can stand for all of it.
                script.max(1)
            };
            let ran = turn(began, |turn, _, thread| {
                let ran = turn.work(thread).as_secs_f64();
                // What had its time before the Stop, like a plugin that Studio asks about, gets no more.
                if turn.over { ran.max(Turn::TIME) } else { ran }
            });
            if let Some(again) = due_threads::goes_on(test, who, ran) {
                // What was ended before is looked at until it is ended once more.
                if !again {
                    look.store(0, Relaxed);
                }
                return;
            }
            if ran < Turn::TIME {
                log::cut(true);
            }
            time = Some(AllowedTime::set(limits + rule.timeout));
            about = About::Ended;
        } else if !all_end && !stops && !had_its_time(began) {
            return;
        }
        let began = began.to_bits();
        if plugin && time.is_none() {
            if stops {
                about = About::Ended;
            } else if message_box::asks_native() && ASKED.load(Relaxed) != began {
                return;
            } else {
                about = About::Plugin;
                ASKED.store(began, Relaxed);
            }
        }
        message_box::about(about);
        let own: unsafe extern "C-unwind" fn(usize, L) = std::mem::transmute(LIMITS.load(Relaxed));
        // It ends the script by an exception.
        own(limits, l);
        drop(time);
    }
}

/// The seconds of a script in a context whose test is to stop, for the one that is ended now.
struct AllowedTime(*mut f64, f64);

impl AllowedTime {
    /// # Safety
    /// `at` is that number in a live context, which stays while the script is ended.
    unsafe fn set(at: usize) -> Self {
        let at = at as *mut f64;
        // SAFETY: as the caller says.
        Self(at, unsafe { at.replace(due_threads::MOMENT) })
    }
}

impl Drop for AllowedTime {
    fn drop(&mut self) {
        // SAFETY: as above.
        unsafe { self.0.write(self.1) };
    }
}

/// The thread that looks whether a script runs too long asks this first. In a test that is to stop
/// `patient` then hears of whatever runs, also of what that thread knows nothing of.
unsafe extern "C-unwind" fn began(context: usize, out: usize) -> usize {
    if due_threads::ending(context).is_some() {
        let rule = PATIENT.get().unwrap();
        let limits = context + rule.context;
        let [ask, back, look] = rule.ask;
        // SAFETY: what the engine calls itself for the live context that asks.
        unsafe {
            let ask: unsafe extern "C" fn(usize, usize, usize) = std::mem::transmute(ask);
            ask(limits - back, look, 0);
        }
    }
    type Began = unsafe extern "C-unwind" fn(usize, usize) -> usize;
    // SAFETY: the engine's own function with its own arguments.
    unsafe { std::mem::transmute::<usize, Began>(BEGAN.load(Relaxed))(context, out) }
}

/// The timers not in a test's own server and client processes, which never park.
pub(super) fn install(base: usize, rule: Option<Rule>) {
    if let Some(mut rule) = rule.filter(|_| crate::headless::on()) {
        rule.since[0] += base;
        rule.now += base;
        rule.ask[0] += base;
        rule.ask[2] += base;
        let _ = PATIENT.set(rule);
        let hooks = [
            (rule.limits, patient as *const () as usize, &LIMITS),
            (rule.began, began as *const () as usize, &BEGAN),
        ];
        for ((at, n), hook, own) in hooks {
            // SAFETY: as below.
            unsafe { crate::frame::detour(base + at, n, hook, own) };
        }
    }
    let peer = crate::LAUNCH.get().is_some_and(|l| l.role.is_some());
    if let Some(mut rule) = rule.filter(|_| !peer) {
        let hooks = [cancel as *const () as usize, delay as *const () as usize];
        for (((at, n), hook), own) in rule.timer_changes.into_iter().zip(hooks).zip(&CHANGES) {
            // SAFETY: functions of the mapped host image and their prologues, per the manifest,
            // which the engine has not run yet.
            unsafe { crate::frame::detour(base + at, n, hook, own) };
        }
        rule.clock += base;
        rule.ticks += base;
        let _ = RULE.set(rule);
    }
}

/// The next tick of the engine's clock reads the time, whatever it missed.
pub(crate) fn set_clock() {
    if let Some(rule) = RULE.get() {
        // SAFETY: a counter of the engine's, which it touches only in a tick.
        unsafe { (rule.ticks as *mut u32).write(0) };
    }
}

/// A script drew something that no changed property tells of.
pub(super) static DREW: AtomicBool = AtomicBool::new(false);

/// Each of these methods (see `draws` in renium-prep) sets `DREW`, then goes on as before.
pub(super) fn hear_draws(base: usize, slots: &[usize]) {
    use windows_sys::Win32::System::Memory::*;
    const SIZE: usize = 32;
    let mut old = 0;
    // SAFETY: vtable slots of the mapped host image, per the manifest, whose protection is
    // restored. No argument is in `rax`.
    unsafe {
        let code = VirtualAlloc(
            std::ptr::null(),
            slots.len() * SIZE,
            MEM_RESERVE | MEM_COMMIT,
            PAGE_READWRITE,
        ) as *mut [u8; SIZE];
        if code.is_null() {
            return;
        }
        for (i, slot) in slots.iter().enumerate() {
            let (slot, code) = ((base + slot) as *mut usize, code.add(i));
            // mov rax, DREW; mov byte [rax], 1; mov rax, the method; jmp rax
            let mut text = *b"\x48\xb8........\xc6\x00\x01\x48\xb8........\xff\xe0\xcc\xcc\xcc\xcc\xcc\xcc\xcc";
            text[2..10].copy_from_slice(&(DREW.as_ptr() as usize).to_le_bytes());
            text[15..23].copy_from_slice(&slot.read().to_le_bytes());
            code.write(text);
            VirtualProtect(slot.cast(), 8, PAGE_READWRITE, &mut old);
            slot.write(code as usize);
            VirtualProtect(slot.cast(), 8, old, &mut old);
        }
        VirtualProtect(code.cast(), slots.len() * SIZE, PAGE_EXECUTE_READ, &mut old);
    }
}

/// No place is open: what is known belongs to the one before.
pub(super) fn reset() {
    for service in &SERVICES {
        service.store(0, Relaxed);
    }
    crate::frame::works(false, false);
    crate::frame::works(true, false);
    crate::frame::wake_in(f64::INFINITY, false);
}

fn find_services(s: S) {
    for (slot, name) in SERVICES
        .iter()
        .zip(["ScriptContext", "TweenService", "TimerService"])
        .filter(|(slot, _)| slot.load(Relaxed) == 0)
    {
        let service = s.method(s.global(c"game"), c"FindService", 1, |s| (s.str(name), 1).1);
        // SAFETY: an Instance userdata holds its shared_ptr.
        let at = unsafe { ((api().topointer)(s.0, service) as *const usize).as_ref() };
        slot.store(at.copied().unwrap_or(0), Relaxed);
        s.truncate(service - 2);
    }
}

fn identity(l: L) -> u32 {
    let [data, identity, _] = IDENTITY.get().unwrap().map(|n| n as usize);
    // SAFETY: the engine's data of a live thread, at the offsets its own `require` reads.
    unsafe { *((*((l as usize + data) as *const usize) + identity) as *const u32) }
}

/// Luau calls this before some of its instructions. It takes itself away once it knows enough.
unsafe extern "C-unwind" fn interrupt(l: L, gc: c_int) {
    /// The identity of the engine's own scripts.
    const BUILT_IN: u32 = 6;
    if gc < 0 && identity(l) != BUILT_IN && CALLS.fetch_add(1, Relaxed) >= BUSY {
        disarm();
    }
}

pub(super) fn ran() {
    CALLS.fetch_max(1, Relaxed);
}

pub(super) fn states() -> [L; 3] {
    states_of(SERVICES[0].load(Relaxed))
}

/// Who sleeps in `task.wait`, `task.delay`, `wait` and `delay` of a place whose `ScriptContext` this is. An
/// entry begins with what Studio knows a thread by, the same each time that one sleeps. In order.
/// SAFETY: only while the DataModel of that place is held.
pub(super) unsafe fn sleepers(context: usize) -> Vec<usize> {
    let (Some(rule), 1..) = (RULE.get(), context) else {
        return Vec::new();
    };
    // SAFETY: as in `look`.
    unsafe {
        let waits = *((context + rule.waits) as *const usize);
        let heaps = [
            (context + rule.tasks, rule.task_due),
            (waits + rule.waits_in, rule.wait_due),
        ];
        let heaps = heaps.into_iter().take(1 + (waits != 0) as usize);
        let mut sleepers = Vec::new();
        for (heap, due) in heaps {
            let [first, last] = *(heap as *const [usize; 2]);
            sleepers.extend(
                (first..last)
                    .step_by(due + 8)
                    .map(|entry| *(entry as *const usize)),
            );
        }
        sleepers.sort_unstable();
        sleepers
    }
}

/// The Luau states of a place whose `ScriptContext` this is.
pub(super) fn states_of(context: usize) -> [L; 3] {
    let (Some(rule), 1..) = (RULE.get(), context) else {
        return [std::ptr::null_mut(); 3];
    };
    [0, 1, 2].map(|i| {
        let at = context + rule.states + i * rule.stride;
        // SAFETY: a field of the live context.
        let halves = unsafe { *(at as *const [u32; 2]) }.map(|half| match rule.hidden {
            1 => half ^ at as u32,
            2 => half.wrapping_sub(at as u32),
            3 => half.wrapping_add(at as u32),
            _ => (at as u32).wrapping_sub(half),
        });
        let state = u64::from(halves[0]) | u64::from(halves[1]) << 32;
        state as L
    })
}

/// `lua_State::global` of the open place's Luau states, 0 for one that is not there.
fn globals() -> [usize; 3] {
    states().map(|l| if l.is_null() { 0 } else { global_of(l) })
}

fn swap(from: usize, to: usize) -> bool {
    let Some(rule) = RULE.get() else { return false };
    globals()
        .map(|global| {
            // SAFETY: a field of a live Luau state's global state.
            global != 0
                && unsafe { AtomicUsize::from_ptr((global + rule.interrupt) as *mut usize) }
                    .compare_exchange(from, to, Relaxed, Relaxed)
                    .is_ok()
        })
        .contains(&true)
}

/// The instance at 1 says with its property at 2 that it plays a sound, which ends in a step.
pub(super) fn plays(s: S) {
    let playing = s.field(REGISTRY, c"renium.playing");
    s.dup(1);
    s.dup(2);
    // SAFETY: a table and two values on the stack of a live thread.
    unsafe { (api().rawset)(s.0, playing) };
    PLAYS.store(crate::frame::clock().max(1), Relaxed);
}

fn still_plays(s: S) -> bool {
    let playing = s.field(REGISTRY, c"renium.playing");
    let mut any = false;
    // SAFETY: as above; a key may be cleared while the table is walked.
    unsafe {
        (api().pushnil)(s.0);
        while (api().next)(s.0, playing) != 0 {
            let property = s.text(-1).unwrap_or_default();
            let on = with_cstr(&property, |name| s.field(playing + 1, name));
            if (api().toboolean)(s.0, on) != 0 {
                any = true;
            } else {
                s.dup(playing + 1);
                (api().pushnil)(s.0);
                (api().rawset)(s.0, playing);
            }
            s.truncate(playing + 1);
        }
    }
    s.truncate(playing - 1);
    any
}

/// What the bridge itself runs from here to the next `arm` does not count.
pub(super) fn disarm() -> bool {
    swap(interrupt as *const () as usize, 0)
}

pub(super) unsafe extern "C-unwind" fn arm(_: L) -> c_int {
    swap(0, interrupt as *const () as usize);
    0
}

/// After the listeners of `PreRender` or, with `heartbeat`, of `Heartbeat` in the place's own
/// step, which holds its DataModel. In every step the engine clears `interrupt`, wakes the
/// threads that are due, then fires `Heartbeat`, the bridge's listener last. So a thread of the
/// bridge wakes with them to arm again.
pub(super) fn look(l: L, heartbeat: bool) {
    let Some(rule) = RULE.get() else { return };
    let calls = CALLS.swap(0, Relaxed);
    let mut ran = calls != 0;
    // Listeners that find nothing to do take as many in every step.
    if calls != BEFORE[usize::from(heartbeat)].swap(calls, Relaxed) {
        crate::frame::ran();
    }
    if SCENE.load(Relaxed) || DREW.load(Relaxed) || calls >= BUSY {
        crate::frame::live();
    }
    let pace = crate::frame::pace();
    if !heartbeat {
        RENDERED.fetch_or(ran, Relaxed);
        crate::frame::works(true, ran && pace.is_none());
    } else {
        ran |= RENDERED.swap(false, Relaxed);
        let mut works = ran && pace.is_none();
        let s = S(l);
        find_services(s);
        // A plugin without a require call never installed its Heartbeat. Finish
        // the requested collection on this step under the same DataModel lock.
        if PLUGIN_AT.load(Relaxed) <= 1 {
            let plugins = states()[1];
            if !plugins.is_null() {
                collect_edit(plugins, &PLUGIN_AT, PLUGIN_GROWTH_KIB);
            }
        }
        let [context, tweens, service] = [0, 1, 2].map(|i| SERVICES[i].load(Relaxed));
        let (mut now, mut next, mut times) = (0., f64::INFINITY, Vec::new());
        let listens;
        // SAFETY: containers of services that live as long as the DataModel, and change only
        // while that is held; each entry of a queue holds its time.
        unsafe {
            let clock: unsafe extern "C" fn(*mut f64) -> *mut f64 = std::mem::transmute(rule.clock);
            clock(&mut now);
            let entries = |vector: usize| {
                let [first, last] = *(vector as *const [usize; 2]);
                first..last
            };
            // The time is the last member of an entry.
            let mut heap = |vector: usize, due: usize| {
                let entries = entries(vector).step_by(due + 8);
                times.extend(entries.map(|entry| *((entry + due) as *const f64)));
            };
            if context != 0 {
                heap(context + rule.tasks, rule.task_due);
                let waits = *((context + rule.waits) as *const usize);
                if waits != 0 {
                    heap(waits + rule.waits_in, rule.wait_due);
                }
            }
            let due = if service == 0 {
                Some(Vec::new())
            } else {
                timers(rule, service)
            };
            {
                let mut own = OWN.lock().unwrap();
                if let Some(due) = due {
                    times.extend(due);
                    if crate::frame::asked() {
                        *own = times;
                    } else {
                        own.retain(|time| times.contains(time));
                    }
                } else {
                    // The next step looks again.
                    works = true;
                }
                next = own.iter().copied().fold(next, f64::min);
            }
            works |= tweens != 0
                && ([rule.tweens, rule.new_tweens].iter())
                    .any(|at| !entries(tweens + at).is_empty());
            let due = f64::from_bits(DUE.swap(next.to_bits(), Relaxed)) <= now;
            works |= due;
            let listeners = pace.filter(|_| ran && !due);
            listens = listeners.is_some();
            if let Some(pace) = listeners {
                // The time that passed is for them, not for what a timer then begins: they get one
                // step before it.
                let before = next - 1. / 60.;
                next = if before > now { before } else { next }.min(now + pace);
            }
            // It takes some steps until a sound is heard.
            let started = PLAYS.load(Relaxed);
            if started != 0 && !still_plays(s) {
                PLAYS.store(0, Relaxed);
            } else if started != 0 && crate::frame::clock() < started + 5000 {
                works = true;
            } else if started != 0 {
                next = next.min(now + 0.1);
            }
            // What code of the place loads from this PC comes without a word: look now and then.
            if let Some(wait) = crate::frame::awaits(listens) {
                next = next.min(now + wait);
            }
            // What others change in Team Create takes a step to get here, and so does its end.
            if !ALONE.load(Relaxed) && place_open() {
                next = next.min(now + 0.5);
            }
            let task = s.field(GLOBALS, c"task");
            s.field(task, c"delay");
            (api().pushnumber)(l, 0.);
            (api().pushcclosurek)(l, arm, c"renium".as_ptr(), 0, std::ptr::null());
            (api().call)(l, 2, 0);
            s.truncate(task - 1);
        }
        if (ran || works) && collects_edit() {
            // Destroyed clones can hold megabytes of native data behind tiny Luau wrappers.
            // A script resuming after task.wait can do this before we arm the interrupt.
            static LAST: AtomicUsize = AtomicUsize::new(0);
            let bytes = crate::frame::private_bytes();
            if bytes.abs_diff(LAST.load(Relaxed)) >= 4 << 20 {
                LAST.store(bytes, Relaxed);
                COLLECT_AT.store(1, Relaxed);
                PLUGIN_AT.store(1, Relaxed);
            }
        }
        // In this order: an alarm that rings at once must find its ring still there.
        crate::frame::works(false, works);
        crate::frame::wake_in((next - now) * 1000., listens);
    }
    // SAFETY: as above.
    unsafe { arm(l) };
}

#[cfg(test)]
#[test]
fn a_script_has_its_seconds_for_itself() {
    // After how many seconds one ends that never pauses and gets this share of the processor, on two
    // threads in turn.
    let ends = |share: f64| {
        let (start, before) = (Instant::now(), Duration::from_secs(3));
        let mut turn = Turn::new(5., start, (1, before));
        (1..10_000)
            .map(|n| (n / 50 % 2 + 1, Duration::from_millis(50 * u64::from(n))))
            .find(|&(id, passed)| turn.over(start + passed, (id, before + passed.mul_f64(share))))
            .map(|(_, passed)| 10. + passed.as_secs_f64())
            .unwrap()
    };
    assert_eq!(ends(1.), 10.25);
    assert!((12.4..12.8).contains(&ends(0.8)));
    assert!((19.9..20.5).contains(&ends(0.5)));
    assert!((99.5..102.5).contains(&ends(0.1)));
    assert_eq!(ends(0.02), 300.);
}
