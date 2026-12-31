//! The place goes on while the engine destroys a copy of it, and the next test starts.
//!
//! All DataModels take their steps in common rounds, and a round ends when the jobs of each have had
//! their turn. The engine holds a DataModel's lock for as long as it destroys it, seconds in a big
//! place, and the first of its jobs waited for that lock, and with it every other place. The engine
//! takes no more work for a DataModel by then, so its jobs now sit out their turns. The engine also
//! waited, with the lock in its hand, for those who had come in and were waiting for the lock.
//!
//! A test ends with its client, whose player leaves the server, and then the server, where the
//! game's last scripts save. Behind that the server's part of the debugger lets go of Studio's, which
//! would otherwise take the next test's server for this one and forget it. Studio's part hears of it
//! in a step of another place, and the next test starts behind that. Then nobody has anything of the
//! server any more, and the engine destroys it in a task of its own. In headless the client goes the
//! same way, and the server ends as soon as the player has left it. A test that a plugin asks for
//! before that, or before Studio has its own button for one on again, would be lost, and waits.
use crate::{frame, luau, speed::Speed, trace::line};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::*};
use std::time::{Duration, Instant};

/// Lets the game of the context's DataModel end, calls back, then locks and destroys it.
type End = unsafe extern "C-unwind" fn(usize, &Then);
/// The last thing to do before the lock, and its argument.
type Then = (Option<unsafe extern "C-unwind" fn(usize)>, usize);
/// The manager's part of that.
type Close = unsafe extern "C-unwind" fn(usize) -> usize;
/// `(arbiter, job)`: whether the job has another turn in the next round.
type Turn = unsafe extern "C-unwind" fn(usize, usize) -> bool;

/// `(server's part of the debugger, old provider, new provider)`: it comes to a DataModel or leaves it.
type Provide = unsafe extern "C-unwind" fn(usize, usize, usize);
/// Has the server's part of the debugger let go of Studio's.
type LetGo = unsafe extern "C-unwind" fn(usize);

/// `(controller, request)`: starts the test a plugin asks for, or refuses while it has another. It
/// destroys the request.
type Ask = unsafe extern "C-unwind" fn(usize, usize);
type Post = unsafe extern "C-unwind" fn(usize, usize) -> usize;

/// Moves the closure of a task from its second argument to its first, runs it without a second one
/// and frees it when both are the same.
type Task = unsafe extern "C-unwind" fn(*mut usize, *mut usize) -> *mut usize;

/// Where an `EngineContext` has its `DataModelManager`, and that its DataModel.
const MANAGER: usize = 0x30;
const MODEL: usize = 0x20;
/// Where that manager holds the lock, and there the context the closing task itself came into.
const HELD: usize = 0x38;
const INSIDE: usize = 0x20;
/// Whether it did.
const ENTERED: usize = 0x38;
/// `StudioGameStateType_PlayClient` and `StudioGameStateType_PlayServer`.
const CLIENT: u32 = 1;
const SERVER: u32 = 2;
/// The headless client's provider, from the time its view lets go until destruction ends.
static DETACHED_CLIENT: AtomicUsize = AtomicUsize::new(0);
/// While the last server finishes its scripts, its client is already gone.
static DRAINING_SERVER: AtomicBool = AtomicBool::new(false);
static END: [AtomicUsize; 1] = [const { AtomicUsize::new(0) }; 1];
static CLOSE: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
/// See `Rules::closing_wait`.
static WAIT: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
static STATE: AtomicU32 = AtomicU32::new(0);
static TURN: AtomicUsize = AtomicUsize::new(0);
/// The DataModels that are destroyed right now.
static CLOSING: [AtomicUsize; 8] = [const { AtomicUsize::new(0) }; 8];
/// The DataModel that the main thread opens a script of right now.
static OPENS: AtomicUsize = AtomicUsize::new(0);
/// The managers whose games have ended already.
static ENDED: Mutex<Vec<usize>> = Mutex::new(Vec::new());
/// The client whose task destroys it, while its server still has its player, and whether that began.
static LEAVES: AtomicUsize = AtomicUsize::new(0);
static LEAVING: AtomicBool = AtomicBool::new(false);
static REPLICATOR: [AtomicUsize; 1] = [const { AtomicUsize::new(0) }; 1];
/// The server's side of the player's connection and that server, and the same once its client has ended.
static PLAYER: Mutex<[[usize; 2]; 2]> = Mutex::new([[0; 2]; 2]);
/// `(job, stats)`: takes out the players whose connections are lost.
type Step = unsafe extern "C-unwind" fn(usize, usize) -> usize;
static STEP: [AtomicUsize; 1] = [const { AtomicUsize::new(0) }; 1];
/// Where that job has its DataModel.
static STEPS: AtomicUsize = AtomicUsize::new(0);
/// `(connection, reason)`: what it does with each.
type Disconnect = unsafe extern "C-unwind" fn(usize, u32);
static DISCONNECT: AtomicUsize = AtomicUsize::new(0);
/// See `Rules::saves`, and whether that job has yet to look for a server that ends.
static SAVES: [AtomicUsize; 1] = [const { AtomicUsize::new(0) }; 1];
static SAVES_AT: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];
static LOOKS: AtomicBool = AtomicBool::new(false);
/// What starts a task of the engine: see `Rules::task`.
static TASK: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];
static PROVIDE: [AtomicUsize; 1] = [const { AtomicUsize::new(0) }; 1];
static LET_GO: AtomicUsize = AtomicUsize::new(0);
/// The server's part of the debugger in every DataModel that has one, and its provider.
static DEBUGGERS: Mutex<Vec<[usize; 2]>> = Mutex::new(Vec::new());
static HEARD: AtomicUsize = AtomicUsize::new(0);
static ASK: AtomicUsize = AtomicUsize::new(0);
static POST: AtomicUsize = AtomicUsize::new(0);
/// The calls of scripts and plugins whose requests are among them, and whether a test of the driver was
/// starting by then.
static CALLS: Mutex<Vec<(usize, bool)>> = Mutex::new(Vec::new());
/// The driver starts its own server the same way, with the next call.
static OWN: AtomicBool = AtomicBool::new(false);

pub(crate) fn own_call(next: bool) {
    OWN.store(next, Relaxed);
}

/// What waits for the test of a request, the same in every copy of it.
unsafe fn call(request: usize) -> usize {
    // SAFETY: a field of a live request, as the caller says.
    unsafe { *((request + 0x50) as *const usize) }
}

/// Messages sent from the edit DataModel that the controller has yet to receive.
static POSTED: AtomicUsize = AtomicUsize::new(0);
/// Where the controller has the test, and the request its kind.
static ASKED: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
/// Where a `RunService` has its state.
static RUN_STATE: AtomicUsize = AtomicUsize::new(0);
/// Stands for a controller that has a test: what refuses looks at nothing else in it. Studio's other
/// threads follow what the real one has.
static TAKEN: [usize; 256] = [1; 256];
/// Where the controller has the test that a plugin asked for last.
static TEST: AtomicUsize = AtomicUsize::new(0);
/// Studio's parts of the debugger: that of the place, then those of a test's copies.
static HEARS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
/// When the engine destroyed a copy last. What tells Studio's debugger of it can go with another copy,
/// and then never comes.
static GONE: Mutex<Option<Instant>> = Mutex::new(None);
const HEARING: Duration = Duration::from_secs(10);
/// The start that waits for the end of the last test.
struct Waiting {
    controller: usize,
    request: Vec<usize>,
    script: bool,
    end: Instant,
}
static WAITS: Mutex<Option<Waiting>> = Mutex::new(None);

/// Between taking a plugin request and Studio putting the test in its controller, a stop
/// on the main thread must still see it. Don't hold WAITS across a call into Studio.
static ASKING: AtomicUsize = AtomicUsize::new(0);

fn asking() -> impl Drop {
    struct Asking;
    impl Drop for Asking {
        fn drop(&mut self) {
            ASKING.fetch_sub(1, Release);
        }
    }
    ASKING.fetch_add(1, AcqRel);
    Asking
}

/// The test with a server that a script asked for, until Studio starts the server: it writes the place
/// first, and nothing else shows by then that a test comes.
static SERVER_TEST: AtomicUsize = AtomicUsize::new(0);
/// Stands for that test while the controller doesn't have it yet.
const COMES: usize = 1;

/// Held while the driver or a script looks for the other's test and shows its own. Asked for a Run and a
/// server in one moment, Studio starts both and then waits for ever at the end of the Run. Of a Run and a
/// Solo it starts one, and nobody knows which.
static STARTING: Mutex<()> = Mutex::new(());
/// The test that starts is the driver's.
static DRIVEN: AtomicBool = AtomicBool::new(false);

pub(crate) fn one_start() -> impl Drop {
    STARTING.lock().unwrap()
}

pub(crate) fn driven(starts: bool) {
    DRIVEN.store(starts, Release);
}

/// Studio starts a server, and the play state tells of its test.
pub(crate) fn server_starts() {
    SERVER_TEST.store(0, Release);
}

/// Whether the test that the controller got last has had its server started.
static HAS_SERVER: AtomicBool = AtomicBool::new(true);
static NO_CHILD: [AtomicUsize; 1] = [AtomicUsize::new(0)];
/// `(&message)`: Studio has none of a test's processes left, and ends the test it has.
type NoChild = unsafe extern "C-unwind" fn(usize);

pub(crate) fn server_started() {
    HAS_SERVER.store(true, Release);
}

/// We see the end of a server by ourselves and let the next test start then. Studio's notice of that end
/// can come behind it, until Studio has the next server's process. It ended the new test, whose caller got
/// no value and whose server ran on alone.
unsafe extern "C-unwind" fn no_child(message: usize) {
    if !HAS_SERVER.load(Acquire) || crate::launch::server_runs() {
        return line(format_args!(
            "play: the end of the last server comes to the next test"
        ));
    }
    // SAFETY: the engine's own function and argument.
    unsafe { std::mem::transmute::<usize, NoChild>(NO_CHILD[0].load(Relaxed))(message) }
}

static OVER: [AtomicUsize; 1] = [AtomicUsize::new(0)];
/// Where a test has that its start failed.
static FAILED: AtomicUsize = AtomicUsize::new(0);
/// The test that a plugin asked for last has begun.
static BEGAN: AtomicBool = AtomicBool::new(false);
static END_TEST: [AtomicUsize; 1] = [AtomicUsize::new(0)];
/// The end of that test is asked for.
static ENDS: AtomicBool = AtomicBool::new(false);

type ClosePlace = unsafe extern "C-unwind" fn(usize, usize) -> usize;
type TaskLocal = unsafe extern "C-unwind" fn(usize) -> usize;
static PLACE: AtomicUsize = AtomicUsize::new(0);
static TASK_KEY: AtomicUsize = AtomicUsize::new(0);
static TASK_LOCAL: AtomicUsize = AtomicUsize::new(0);

/// ClosePlace runs after the save decision. Both the DataModel's closing signal and the release
/// of the document need the UI thread. Interrupting either can leave the model destroyed and the
/// document locked. Set aside just this fiber's stop token until both finish.
unsafe extern "C-unwind" fn close_place(task: usize, result: usize) -> usize {
    // A script's EndTest can close the server before it hears from the editor.
    if crate::launch::test_server() {
        luau::last_threads::leaving();
    }
    crate::beat::closes();
    crate::worker::closes();
    struct Restore(*mut [usize; 2], [usize; 2]);
    impl Drop for Restore {
        fn drop(&mut self) {
            // SAFETY: the task owns this slot across fiber switches and during unwinding.
            unsafe { self.0.write(self.1) }
        }
    }
    // SAFETY: the manifest identifies the task-local lookup and checks the shared pointer at
    // 0x20. Move both words together so the reference stays alive without changing its count.
    unsafe {
        let close = std::mem::transmute::<usize, ClosePlace>(PLACE.load(Acquire));
        let local = std::mem::transmute::<usize, TaskLocal>(TASK_LOCAL.load(Relaxed));
        let data = local(*(TASK_KEY.load(Relaxed) as *const usize));
        let slot = (data + 0x20) as *mut [usize; 2];
        let _restore = Restore(slot, slot.replace([0; 2]));
        close(task, result)
    }
}

pub fn install(base: usize, rules: &frame::Rules) {
    let [place, prologue, key, local] = rules.close_place.map(|n| n as usize);
    if place != 0 {
        TASK_KEY.store(base + key, Relaxed);
        TASK_LOCAL.store(base + local, Relaxed);
        let hook = close_place as ClosePlace as usize;
        // SAFETY: a function of the mapped host image and its prologue, per the manifest.
        unsafe { frame::detour(base + place, prologue, hook, &PLACE) };
    }
    let [test, ..] = rules.test_messages;
    if test != 0 {
        let [test, asks, ends, left] = rules.test_messages.map(|slot| base + slot as usize);
        let [leaves, takes] = [
            leave as Leave as usize,
            message::<0> as TestMessage as usize,
        ];
        let result = message::<1> as TestMessage as usize;
        // SAFETY: slots of tables of the mapped host image, per the manifest.
        unsafe {
            frame::replace_slots(test, [leaves], &LEAVE);
            frame::replace_slots(asks, [takes], std::array::from_ref(&MESSAGES[0]));
            frame::replace_slots(ends, [result], std::array::from_ref(&MESSAGES[1]));
            frame::replace_slots(left, [no_child as NoChild as usize], &NO_CHILD);
        }
    }
    let [context, manager, state, turn, prologue] = rules.closing;
    let (task, [provide, let_go]) = (rules.task, rules.debugger_end);
    if context != 0 && Speed::EditAfterStop.on() {
        STATE.store(state, Relaxed);
        if rules.closing_wait[0] != 0 {
            for (to, rva) in WAIT.iter().zip(rules.closing_wait) {
                to.store(base + rva as usize, Relaxed);
            }
        }
        if task[0] != 0 && provide != 0 && Speed::PlayAfterStop.on() {
            for (to, rva) in TASK.iter().zip(task) {
                to.store(base + rva as usize, Relaxed);
            }
            LET_GO.store(base + let_go as usize, Relaxed);
            let [provides, step, disconnect, model] = rules.replicator.map(|n| n as usize);
            let waits = rules.closing_wait[0] != 0 && provides != 0;
            if waits && crate::headless::no_shell() && Speed::PlayBesideClient.on() {
                let ours = [left as Provide as usize];
                DISCONNECT.store(base + disconnect, Relaxed);
                STEPS.store(model, Relaxed);
                // SAFETY: slots of vtables of the mapped host image, per the manifest.
                unsafe {
                    frame::replace_slots(base + provides, ours, &REPLICATOR);
                    frame::replace_slots(base + step, [lost as Step as usize], &STEP);
                }
            }
            let [saves, at @ ..] = rules.saves.map(|n| n as usize);
            if saves != 0 && crate::headless::no_shell() {
                for (to, at) in SAVES_AT.iter().zip(at) {
                    to.store(at, Relaxed);
                }
                // SAFETY: a slot of a vtable of the mapped host image, per the manifest.
                unsafe { frame::replace_slots(base + saves, [saved as Step as usize], &SAVES) };
            }
            let ours = [provided as Provide as usize];
            // SAFETY: a slot of a vtable of the mapped host image, per the manifest.
            unsafe { frame::replace_slots(base + provide as usize, ours, &PROVIDE) };
            let [hears, prologue] = rules.debugger_heard.map(|n| n as usize);
            if hears != 0 {
                // SAFETY: a function of the mapped host image and its prologue, per the manifest.
                unsafe { frame::detour(base + hears, prologue, heard as Provide as usize, &HEARD) };
            }
            let [asks, prologue, test, kind, state] = rules.test_ask.map(|n| n as usize);
            if asks != 0 {
                ASKED[0].store(test, Relaxed);
                ASKED[1].store(kind, Relaxed);
                RUN_STATE.store(state, Relaxed);
                // SAFETY: as above.
                unsafe { frame::detour(base + asks, prologue, ask as Ask as usize, &ASK) };
                let [send, prologue] = rules.test_post.map(|n| n as usize);
                if send != 0 {
                    // SAFETY: as above.
                    unsafe { frame::detour(base + send, prologue, post as Post as usize, &POST) };
                }
                let [slot, failed] = rules.test_over.map(|n| n as usize);
                if slot != 0 {
                    FAILED.store(failed, Relaxed);
                    // SAFETY: a slot of a vtable of the mapped host image, per the manifest.
                    unsafe {
                        frame::replace_slots(base + slot, [over as Over as usize], &OVER);
                        if rules.test_stop[0] != 0 {
                            let ours = [end_test as EndTest as usize];
                            frame::replace_slots(base + slot - 4 * 8, ours, &END_TEST);
                        }
                    }
                }
            }
            let [stops, prologue, teleports, room, success] = rules.test_stop.map(|n| n as usize);
            if stops != 0 {
                let ours = stop_test as StopTest as usize;
                // SAFETY: as above.
                unsafe {
                    frame::detour(base + stops, prologue, ours, &STOP_TEST);
                    let ours = start_has::<0> as StartHas as usize;
                    frame::detour(base + teleports, room, ours, &STARTS[0]);
                    let ours = start_has::<1> as StartHas as usize;
                    frame::replace_slots(base + success, [ours], std::array::from_ref(&STARTS[1]));
                    let [moves, prologue, stays, room] = rules.test_moves.map(|n| n as usize);
                    if moves != 0 {
                        let ours = test_moves as Moves as usize;
                        frame::detour(base + moves, prologue, ours, &MOVE);
                        let ours = test_stays as Stays as usize;
                        frame::detour(base + stays, room, ours, &STAY);
                    }
                    let [starts, prologue] = rules.interface.map(|n| n as usize);
                    if starts != 0 {
                        let ours = interface as StopTest as usize;
                        frame::detour(base + starts, prologue, ours, &INTERFACE);
                    }
                }
            }
        }
        // SAFETY: slots of vtables and a function of the mapped host image and its prologue, per
        // the manifest; the engine has not run them yet.
        unsafe {
            frame::replace_slots(base + context as usize, [end as End as usize], &END);
            let ours = [drain as Close, lock].map(|f| f as usize);
            frame::replace_slots(base + manager as usize, ours, &CLOSE);
            let turn = base + turn as usize;
            frame::detour(turn, prologue as usize, skip as Turn as usize, &TURN);
        }
    }
}

/// `(test, 1)`: destroys a test with a server and frees it.
type Leave = unsafe extern "C-unwind" fn(usize, u32) -> usize;
/// `(&test, name, number, text, sender)`: takes a message of the test's server. Main thread.
type TestMessage = unsafe extern "C-unwind" fn(*const usize, usize, usize, usize, usize) -> usize;
static LEAVE: [AtomicUsize; 1] = [AtomicUsize::new(0)];
static MESSAGES: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
/// The tests that are gone and may still have messages in the main thread's queue.
static LEFT: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// A test stops listening when Studio destroys it. A message that came just before then waits for the
/// main thread with the test's address in it. The server answers every Stop, so the two often meet.
unsafe extern "C-unwind" fn leave(test: usize, how: u32) -> usize {
    LEFT.lock().unwrap().push(test);
    // SAFETY: the engine's own function and arguments.
    let left = unsafe { std::mem::transmute::<usize, Leave>(LEAVE[0].load(Relaxed))(test, how) };
    let _ = SERVER_TEST.compare_exchange(test, 0, AcqRel, Relaxed);
    // Behind every such message. The next test can have this address.
    let _ = crate::qt::on_main(move || {
        let mut left = LEFT.lock().unwrap();
        if let Some(i) = left.iter().position(|l| *l == test) {
            left.remove(i);
        }
    });
    left
}

unsafe extern "C-unwind" fn message<const N: usize>(
    test: *const usize,
    name: usize,
    number: usize,
    text: usize,
    sender: usize,
) -> usize {
    // SAFETY: the engine's own function and arguments, the first a copy of the test's address.
    unsafe {
        if LEFT.lock().unwrap().contains(&*test) {
            line(format_args!("play: a message for a test that is gone"));
            return 0;
        }
        // The result wakes ExecuteMultiplayerTestAsync before the server's
        // shutdown notice. A Play right behind it must wait for that server.
        if N == 1 && crate::headless::no_shell() {
            luau::tell_ending();
        }
        std::mem::transmute::<usize, TestMessage>(MESSAGES[N].load(Relaxed))(
            test, name, number, text, sender,
        )
    }
}

unsafe extern "C-unwind" fn end(context: usize, then: &Then) {
    // SAFETY: the engine's own objects, functions and arguments. Studio lets go of the context
    // without freeing it.
    unsafe {
        let manager = *((context + MANAGER) as *const usize);
        if manager == 0 {
            return destroy(context, then);
        }
        let model = *((manager + MODEL) as *const usize);
        let state = *((model + STATE.load(Relaxed) as usize) as *const u32);
        if state == CLIENT && frame::test_ending() && REPLICATOR[0].load(Relaxed) != 0 {
            drain(manager);
            if let Some(call) = then.0 {
                call(then.1);
            }
            mark(model);
            DETACHED_CLIENT.store(model + luau::instance(), Release);
            LEAVING.store(false, Relaxed);
            LEAVES.store(model, Release);
            let mut player = PLAYER.lock().unwrap();
            player[1] = player[0];
            drop(player);
            return start(context);
        }
        if state == SERVER && frame::test_ending() && TASK[0].load(Relaxed) != 0 {
            player_leaves();
            let waits = last_scripts();
            DRAINING_SERVER.store(crate::headless::no_shell(), Release);
            LOOKS.store(!waits, Release);
            let drained = luau::Defer(|| DRAINING_SERVER.store(false, Release));
            drain(manager);
            drop(drained);
            if let Some(call) = then.0 {
                call(then.1);
            }
            mark(model);
            return start(context);
        }
        // The process must not end under a task that still destroys one.
        while frame::shutting_down() && CLOSING.iter().any(|c| c.load(Acquire) != 0) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // Studio interrupts a task by an exception. A mark left by one takes every turn from the place
        // that has this address next, and the process waits for it at its end.
        let _closed = luau::Defer(|| {
            if state == CLIENT {
                DETACHED_CLIENT.store(0, Release);
            }
            clear(model);
        });
        destroy(context, then);
    }
}

/// The game's last scripts run without the player, as they do when the engine destroys the client first.
fn player_leaves() {
    let asked = Instant::now();
    // The task that destroys the client may get no thread while this one waits.
    while LEAVES.load(Acquire) != 0
        && (LEAVING.load(Acquire) || asked.elapsed() < Duration::from_secs(1))
    {
        std::thread::sleep(Duration::from_millis(1));
    }
    // The next server's job must not find it.
    PLAYER.lock().unwrap()[1] = [0; 2];
}

/// The client can finish while the game is still saving for the player. In a published
/// game give those scripts their time even then. Whether one still waits afterwards.
fn last_scripts() -> bool {
    let asked = Instant::now();
    let published = crate::headless::no_shell() && luau::PLACE_ID.load(Relaxed) != 0;
    while luau::last_threads::wait()
        && (published || DETACHED_CLIENT.load(Acquire) != 0)
        && asked.elapsed() < Duration::from_secs(30)
    {
        std::thread::sleep(Duration::from_millis(1));
    }
    let waits = luau::last_threads::wait();
    luau::last_threads::forget();
    waits
}

/// The server's side of a player's connection comes to a DataModel or leaves it, and takes the player along.
/// Studio frees it up to a third of a second later.
unsafe extern "C-unwind" fn left(connection: usize, old: usize, new: usize) {
    // A single client can leave while the server keeps running.
    if new == 0 && old != 0 && crate::launch::test_server() {
        luau::last_threads::leaving();
    }
    // SAFETY: the engine's own function and arguments.
    unsafe {
        std::mem::transmute::<usize, Provide>(REPLICATOR[0].load(Relaxed))(connection, old, new)
    }
    let mut player = PLAYER.lock().unwrap();
    if new != 0 {
        player[0] = [connection, new - luau::instance()];
        return;
    }
    for of in player.iter_mut().filter(|of| of[0] == connection) {
        *of = [0; 2];
    }
    drop(player);
    LEAVES.store(0, Release);
}

/// The client's scripts have ended. Its connection only closes in the middle of its destruction, and the
/// server's last scripts wait for that: in a big place most of the time until the next start. With Team
/// Create the edited place has such a job too, which holds only its own lock.
unsafe extern "C-unwind" fn lost(job: usize, stats: usize) -> usize {
    // SAFETY: the engine's own functions and arguments, and a pointer in the job, per the manifest. A
    // connection that has left is not in `PLAYER` any more, and it can only leave in a step of its server,
    // as this is one.
    unsafe {
        let model = *((job + STEPS.load(Relaxed)) as *const usize);
        let mut player = PLAYER.lock().unwrap();
        let ours = player[1][0] != 0 && player[1][1] == model;
        let connection = if ours {
            std::mem::take(&mut player[1])[0]
        } else {
            0
        };
        drop(player);
        if connection != 0 {
            luau::last_threads::player_leaves();
            std::mem::transmute::<usize, Disconnect>(DISCONNECT.load(Relaxed))(connection, REASON);
        }
        std::mem::transmute::<usize, Step>(STEP[0].load(Relaxed))(job, stats)
    }
}
/// Why, as when the client closes the connection.
const REASON: u32 = 285;

/// A server that ends waits until everything is saved. The engine looks for that once a second, also when
/// the game has saved nothing: here it looks at once, and then as ever.
unsafe extern "C-unwind" fn saved(job: usize, stats: usize) -> usize {
    // SAFETY: the engine's own function and objects, in the job's own step.
    unsafe {
        if LOOKS.load(Acquire) {
            let [has, since, waits, left, whom] = SAVES_AT.each_ref().map(|n| n.load(Relaxed));
            let service = *((job + has) as *const usize);
            if *((service + waits) as *const bool)
                && *((service + whom) as *const usize) != 0
                && *((service + left) as *const f64) < 0.0
                && LOOKS.swap(false, AcqRel)
            {
                *((job + since) as *mut f64) = 1.0;
            }
        }
        std::mem::transmute::<usize, Step>(SAVES[0].load(Relaxed))(job, stats)
    }
}

unsafe extern "C-unwind" fn provided(debugger: usize, old: usize, new: usize) {
    let mut debuggers = DEBUGGERS.lock().unwrap();
    debuggers.retain(|d| d[0] != debugger);
    if new != 0 {
        debuggers.push([debugger, new]);
    }
    drop(debuggers);
    // SAFETY: the engine's own function and arguments.
    unsafe { std::mem::transmute::<usize, Provide>(PROVIDE[0].load(Relaxed))(debugger, old, new) }
    // Edit hears this only after writing the place. Start reading scripts while it writes.
    if new == 0 && old != 0 && old == DETACHED_CLIENT.load(Acquire) {
        crate::worker::on_client_closed();
    }
}

unsafe extern "C-unwind" fn heard(connection: usize, old: usize, new: usize) {
    // SAFETY: the engine's own function and arguments.
    unsafe { std::mem::transmute::<usize, Provide>(HEARD.load(Relaxed))(connection, old, new) }
    let mut hears = HEARS.lock().unwrap();
    hears.retain(|c| *c != connection);
    if new != 0 {
        return hears.push(connection);
    }
    let left = hears.len();
    drop(hears);
    match left {
        // What waits after it asked for a start would ask again.
        1 => crate::worker::on_play_closed(),
        // The place and the server are left.
        2 if frame::test_ending() => crate::worker::on_client_closed(),
        _ => {}
    }
}

/// The script can return to its caller before Studio dispatches this message on another fiber.
unsafe extern "C-unwind" fn post(to: usize, request: usize) -> usize {
    // SAFETY: the engine's move constructor with its original arguments.
    let message = unsafe { std::mem::transmute::<usize, Post>(POST.load(Acquire))(to, request) };
    let _one = one_start();
    if !OWN.swap(false, Relaxed) {
        let late = DRIVEN.load(Acquire) && luau::play_state() == renium_ipc::PlayState::Starting;
        // SAFETY: a field of the request that was just moved there.
        CALLS.lock().unwrap().push((unsafe { call(message) }, late));
    }
    POSTED.fetch_add(1, Release);
    message
}

unsafe extern "C-unwind" fn ask(controller: usize, request: usize) {
    let _asking = asking();
    // Take over the request before retiring the message. Retries never post another message.
    let _ = POSTED.try_update(Release, Relaxed, |n| n.checked_sub(1));
    // SAFETY: Studio supplied the controller and the request.
    unsafe {
        let mut calls = CALLS.lock().unwrap();
        let at = calls.iter().position(|c| c.0 == call(request));
        let script = at.map(|at| calls.swap_remove(at));
        drop(calls);
        if script.is_some_and(|(_, late)| late) {
            // Nothing else of the driver's test can show in the controller yet.
            let ask = std::mem::transmute::<usize, Ask>(ASK.load(Relaxed));
            return ask(TAKEN.as_ptr() as usize, request);
        }
        take(controller, request, script.is_some(), None)
    }
}

/// `script`: not the driver's own.
unsafe fn take(controller: usize, request: usize, script: bool, retry: Option<Instant>) {
    // SAFETY: the engine's own function and arguments. It only looks whether there is a test.
    unsafe {
        let ask = std::mem::transmute::<usize, Ask>(ASK.load(Relaxed));
        // Studio dispatches starts on different fibers. It replaces the result
        // callbacks before marking the controller busy, so a second start can
        // strand the first caller. Use Studio's own refusal during that gap.
        static TAKING: AtomicBool = AtomicBool::new(false);
        if TAKING.swap(true, Acquire) {
            return ask(TAKEN.as_ptr() as usize, request);
        }
        let taking = luau::Defer(|| TAKING.store(false, Release));
        let [test, kind] = ASKED.each_ref().map(|a| a.load(Relaxed));
        let test = (controller + test) as *const usize;
        let local = match *((request + kind) as *const u32) {
            0 => Some(("simulationPlayAction", renium_ipc::PlayMode::Solo)),
            1 => Some(("simulationRunAction", renium_ipc::PlayMode::Run)),
            _ => None,
        };
        // Studio would keep that test and never start it.
        if local.is_some() && edit_runs() {
            return ask(TAKEN.as_ptr() as usize, request);
        }
        // A server started ahead for this request still needs Studio's command,
        // even if Stop has already arrived.
        if *test != 0 {
            return ask(controller, request);
        }
        if local.is_none() && !script && crate::launch::saving_server() {
            HAS_SERVER.store(false, Release);
            return ask(controller, request);
        }
        let end = retry.unwrap_or_else(|| Instant::now() + crate::worker::AFTER_ANOTHER);
        let mut waits = WAITS.lock().unwrap();
        if waits.is_some() || Instant::now() >= end {
            drop(waits);
            ask(TAKEN.as_ptr() as usize, request);
        } else if busy()
            || local.is_some()
                && retry.is_none()
                && crate::headless::no_shell()
                && luau::dirty()
                && luau::NEEDS_COPY.load(Relaxed)
        {
            line(format_args!(
                "play: a plugin's start waits: {}",
                frame::what_closes()
            ));
            // The kind and one more number are the last in it.
            let words = std::slice::from_raw_parts(request as *const usize, kind / 8 + 1);
            *waits = Some(Waiting {
                controller,
                request: words.to_vec(),
                script,
                end,
            });
            drop(taking);
            ask_again(end);
        } else {
            drop(waits);
            HAS_SERVER.store(false, Release);
            let Some((action, mode)) = local else {
                if script && LEAVE[0].load(Relaxed) != 0 {
                    SERVER_TEST.store(COMES, Release);
                }
                // Its server can be there before Studio returns, and the test gone again.
                let _there = luau::Defer(|| {
                    let there = *test;
                    if SERVER_TEST
                        .compare_exchange(COMES, there, AcqRel, Relaxed)
                        .is_ok()
                        && *test != there
                    {
                        server_starts();
                    }
                });
                return ask(controller, request);
            };
            line(format_args!(
                "play: a plugin's start is taken, the debugger has {} places",
                HEARS.lock().unwrap().len()
            ));
            test_starts(action);
            luau::request_play(mode);
            luau::bytecode::prepare();
            BEGAN.store(false, Relaxed);
            ENDS.store(false, Relaxed);
            TEST.store(test as usize, Release);
            // Studio may refuse, or interrupt the task.
            let none = luau::Defer(|| {
                if *test == 0 {
                    TEST.store(0, Release);
                }
            });
            ask(controller, request);
            drop(none);
            if *test == 0 {
                return;
            }
            crate::worker::follow_start(action);
        }
    }
}

/// A script runs the edited place itself (`RunService:Run`), or has paused it. Studio takes the start of
/// a test in it then, and drops it without a word.
pub(crate) fn edit_runs() -> bool {
    let (run, state) = (luau::open_run(), RUN_STATE.load(Relaxed));
    // SAFETY: a number in the service of the open place.
    run != 0
        && state != 0
        && unsafe { AtomicU32::from_ptr((run + state) as *mut u32) }.load(Relaxed) != 0
}

fn busy() -> bool {
    use renium_ipc::{PlayMode, PlayState};
    // EndTest gives the script its result before the server exits. Until then
    // its watcher would take the next server for one of its own children.
    frame::play_closing()
        || matches!(
            luau::play_state(),
            PlayState::Stopping | PlayState::Running(PlayMode::Server { .. })
        )
}

fn ask_again(end: Instant) {
    std::thread::spawn(move || {
        while busy() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = crate::qt::on_main(move || resume(end));
    });
}

// A plugin asks on a Studio worker. Only Qt's thread can dispatch the
// recovery timer before Studio suspends it for the test.
fn resume(end: Instant) {
    if Instant::now() < end && !crate::worker::recover_before_play() {
        return crate::worker::retry_write(move || resume(end));
    }
    // SAFETY: there is such a task where this was asked.
    unsafe { start(0) }
}

/// A plugin's start can be queued, on its way to Studio, or accepted but without a
/// running test yet. The driver thread cannot inspect the controller itself.
pub(crate) fn waits() -> bool {
    // A request can move between ASKING and this queue in either direction.
    let waits = WAITS.lock().unwrap();
    waits.is_some()
        || POSTED.load(Acquire) != 0
        || ASKING.load(Acquire) != 0
        || SERVER_TEST.load(Acquire) != 0
        || TEST.load(Acquire) != 0 && !BEGAN.load(Acquire)
}

type Over = unsafe extern "C-unwind" fn(usize);

/// Studio is back in Edit and tells the test it has, which can be the next one already: that would
/// end without a value before it begins.
unsafe extern "C-unwind" fn over(test: usize) {
    // SAFETY: the engine's own function and argument, and a field of that.
    unsafe {
        let began = BEGAN.load(Acquire);
        if began || *((test + FAILED.load(Relaxed)) as *const bool) {
            if !began {
                TEST.store(0, Release);
            }
            std::mem::transmute::<usize, Over>(OVER[0].load(Relaxed))(test);
        } else {
            line(format_args!(
                "play: the end of the last test comes to the next"
            ));
        }
    }
}

/// `(test, value)`: ends it with an `Any`, whose second word is null when it is empty, and destroys that.
type EndTest = unsafe extern "C-unwind" fn(usize, *const usize);

/// Behind the start of a test that has been ended already, Studio ends it once more, without a value.
/// Both ends wait for the main thread, and the first to get it gives the test its value. The end that
/// came first is behind the start as well: see `stop_test`.
unsafe extern "C-unwind" fn end_test(test: usize, value: *const usize) {
    // SAFETY: the engine's own function and arguments.
    unsafe {
        if !ENDS.swap(true, Relaxed) || *value.add(1) != 0 {
            std::mem::transmute::<usize, EndTest>(END_TEST[0].load(Relaxed))(test, value);
        }
    }
}

pub(crate) fn on_test_running() {
    BEGAN.store(true, Release);
}

/// Studio still has the test a plugin asked for.
pub(crate) fn asked() -> bool {
    let test = TEST.load(Relaxed) as *const usize;
    // SAFETY: a field of the controller, which goes with the place at the earliest.
    !test.is_null() && unsafe { *test != 0 }
}

/// `(manager)`: ends the copy of the place that a test runs. Main thread.
type StopTest = unsafe extern "C-unwind" fn(usize);
static STOP_TEST: AtomicUsize = AtomicUsize::new(0);
static INTERFACE: AtomicUsize = AtomicUsize::new(0);
/// One pending Stop per start, and whether its player will never be seen.
static STOPPING: Mutex<Option<(Instant, bool)>> = Mutex::new(None);

pub(crate) fn stop_done() {
    *STOPPING.lock().unwrap() = None;
}

pub(crate) fn stop_pending() -> bool {
    STOPPING.lock().unwrap().is_some()
}

/// The last part of what Studio does at a start for its teleports, and the last of all: `(it, ..)`.
type StartHas = unsafe extern "C-unwind" fn(usize, usize, usize) -> usize;
static STARTS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

unsafe extern "C-unwind" fn start_has<const N: usize>(it: usize, out: usize, with: usize) -> usize {
    // SAFETY: the engine's own function and arguments.
    let done =
        unsafe { std::mem::transmute::<usize, StartHas>(STARTS[N].load(Relaxed))(it, out, with) };
    crate::worker::test_has(N);
    done
}

/// `(session, place)`: the player of the test goes to another place of the experience, which Studio has
/// loaded by now. It ends the test, and once it is back in Edit it starts one in that place.
type Moves = unsafe extern "C-unwind" fn(usize, usize) -> usize;
static MOVE: AtomicUsize = AtomicUsize::new(0);
/// Tells the game why its player stays: `(player, place, why)`.
type Stays = unsafe extern "C-unwind" fn(usize, usize, usize) -> usize;
static STAY: AtomicUsize = AtomicUsize::new(0);
pub(crate) static MOVES: AtomicBool = AtomicBool::new(false);

unsafe extern "C-unwind" fn test_moves(session: usize, place: usize) -> usize {
    line(format_args!("play: the player goes to another place"));
    // The test can be over before this returns.
    MOVES.store(true, Release);
    // SAFETY: the engine's own function and arguments.
    unsafe { std::mem::transmute::<usize, Moves>(MOVE.load(Relaxed))(session, place) }
}

unsafe extern "C-unwind" fn test_stays(player: usize, place: usize, why: usize) -> usize {
    MOVES.store(false, Release);
    // SAFETY: as above.
    unsafe { std::mem::transmute::<usize, Stays>(STAY.load(Relaxed))(player, place, why) }
}

/// Whether the test that ended goes on in another place.
pub(crate) fn moves() -> bool {
    MOVES.swap(false, AcqRel)
}

/// Once the server has loaded, interrupting Studio's teleport tasks can end the engine.
/// Wait out the start there, and for scripted tests whose return value Studio can lose.
unsafe extern "C-unwind" fn stop_test(manager: usize) {
    if !crate::worker::starts() {
        stop_done();
        return stop_started(manager);
    }
    // Studio retries Stop while loading. Keep the first decision even after
    // the server appears, and don't leave a second waiter for the next test.
    let mut pending = STOPPING.lock().unwrap();
    if pending.is_some() {
        return;
    }
    let early = !crate::worker::test_seen();
    let requested =
        crate::headless::no_shell() && luau::play_state() == renium_ipc::PlayState::Stopping;
    let wait = (Instant::now(), early || requested);
    *pending = Some(wait);
    drop(pending);
    // Let Studio take CancelPlaySolo while it copies the place. Keep the waiter
    // in case it drops Stop. Returning to Edit withdraws that waiter.
    if early
        && requested
        && luau::play_mode() == renium_ipc::PlayMode::Solo
        && !asked()
        && crate::play_place::copying()
    {
        crate::play_place::cut();
        stop_started(manager);
    } else {
        line(format_args!(
            "play: the end of the test waits for its start"
        ));
    }
    std::thread::spawn(move || {
        while crate::worker::starts() {
            std::thread::sleep(Duration::from_millis(10));
            if *STOPPING.lock().unwrap() != Some(wait) {
                return;
            }
        }
        let _ = crate::qt::on_main(move || {
            if STOPPING.lock().unwrap().take_if(|w| *w == wait).is_some()
                && (asked() || luau::play_state() != renium_ipc::PlayState::Stopped)
            {
                stop_started(manager);
            }
        });
    });
}

/// `(context)`: starts Roblox's interface scripts in a DataModel, the longest part of a player's start.
/// The first ones, the server's, show here that the test is there, which its end waits for.
unsafe extern "C-unwind" fn interface(context: usize) {
    if STOPPING.lock().unwrap().is_some_and(|(_, unseen)| unseen) && crate::worker::test_seen() {
        return line(format_args!("play: no interface for a player nobody sees"));
    }
    // SAFETY: the engine's own function and argument.
    unsafe { std::mem::transmute::<usize, StopTest>(INTERFACE.load(Relaxed))(context) };
}

fn stop_started(manager: usize) {
    // SAFETY: the engine's own function and argument, valid until the place closes.
    unsafe { std::mem::transmute::<usize, StopTest>(STOP_TEST.load(Relaxed))(manager) };
}

/// That test has not run yet. Studio still has one that is over for a moment.
pub(crate) fn dropped() -> bool {
    asked() && !BEGAN.load(Relaxed)
}

/// The place is closed, and the test asked for in it.
pub(crate) fn forget_test() {
    stop_done();
    POSTED.store(0, Release);
    CALLS.lock().unwrap().clear();
    TEST.store(0, Relaxed);
    server_starts();
    *WAITS.lock().unwrap() = None;
}

/// Studio's debugger still has a copy that a test ran.
pub(crate) fn debugged() -> bool {
    HEARS.lock().unwrap().len() > 1
}

/// It may still hear that the last of them is gone.
pub(crate) fn hears() -> bool {
    debugged() && (GONE.lock().unwrap()).is_some_and(|at| at.elapsed() < HEARING)
}

/// A test starts: no later one waits for what an earlier one may have left.
pub(crate) fn test_starts(action: &str) {
    stop_done();
    crate::worker::test_starts(action);
    HEARS.lock().unwrap().truncate(1);
}

unsafe fn destroy(context: usize, then: &Then) {
    // SAFETY: Studio ends the game but leaves the context alive.
    unsafe {
        std::mem::transmute::<usize, End>(END[0].load(Relaxed))(context, then);
        crate::holes::release_modules(context);
    }
}

/// Destroys the context of a server in a task of the engine, whose parts ask for one and may wait in it.
/// Without one the start that waits goes on.
unsafe fn start(context: usize) {
    /// The closure of a fiber, which moves it to itself.
    type Closure = [u128; 10];
    let [_, lane, init, create, detach] = TASK.each_ref().map(|t| t.load(Relaxed));
    let (mut closure, mut fiber) = (Closure::default(), 0usize);
    frame::begin();
    // SAFETY: the engine's own functions, called as its own launch of a task calls them, with the
    // stack and the priority of that.
    unsafe {
        type Init = unsafe extern "C-unwind" fn(*mut Closure, *const usize, Task);
        std::mem::transmute::<usize, Init>(init)(&mut closure, &context, task);
        type Create = unsafe extern "C-unwind" fn(
            *mut usize,
            *const core::ffi::c_char,
            *mut Closure,
            usize,
            u8,
            usize,
            u32,
        );
        std::mem::transmute::<usize, Create>(create)(
            &mut fiber,
            c"ReniumAfterTest".as_ptr(),
            &mut closure,
            0x4_0000,
            1,
            *(lane as *const usize),
            0,
        );
        type Detach = unsafe extern "C-unwind" fn(*mut usize);
        std::mem::transmute::<usize, Detach>(detach)(&mut fiber);
    }
}

unsafe extern "C-unwind" fn task(to: *mut usize, from: *mut usize) -> *mut usize {
    // SAFETY: as above, and the string is a `std::string`, which the engine takes. Studio asked for the
    // start in a task as well, of a controller that goes with the place, which forgets what waits.
    unsafe {
        if from.is_null() {
            let context = *to;
            let mut name = (*b"ReniumAfterTest\0", 15usize, 15usize);
            type Begin = unsafe extern "C-unwind" fn(*mut ([u8; 16], usize, usize));
            std::mem::transmute::<usize, Begin>(TASK[0].load(Relaxed))(&mut name);
            // Studio's own tasks catch what interrupts them. Without that it would end Studio.
            let done = crate::task::completes(|| {
                if context != 0 {
                    let manager = *((context + MANAGER) as *const usize);
                    let model = *((manager + MODEL) as *const usize);
                    let client = model + luau::instance();
                    let beside = DETACHED_CLIENT.load(Acquire) == client;
                    ENDED.lock().unwrap().push(manager);
                    let _closed = luau::Defer(|| {
                        // One that has this address next would end without its last scripts.
                        ENDED.lock().unwrap().retain(|m| *m != manager);
                        let _ = DETACHED_CLIENT.compare_exchange(client, 0, AcqRel, Relaxed);
                        clear(model);
                        let _ = LEAVES.compare_exchange(model, 0, AcqRel, Relaxed);
                    });
                    if beside {
                        LEAVING.store(true, Release);
                    }
                    destroy(context, &(None, 0));
                    if !beside {
                        frame::local_server_destroyed();
                    }
                } else {
                    let _asking = asking();
                    let waits = WAITS.lock().unwrap().take();
                    if let Some(mut w) = waits {
                        let request = w.request.as_mut_ptr() as usize;
                        take(w.controller, request, w.script, Some(w.end));
                    }
                }
            });
            if !done {
                line(format_args!(
                    "play: Studio interrupted the task after a test"
                ));
            }
            frame::end();
        } else if to != from {
            *to = *from;
        }
    }
    to
}

unsafe extern "C-unwind" fn drain(manager: usize) -> usize {
    let mut ended = ENDED.lock().unwrap();
    if let Some(at) = ended.iter().position(|m| *m == manager) {
        ended.swap_remove(at);
        return 0;
    }
    drop(ended);
    // SAFETY: as above.
    unsafe { std::mem::transmute::<usize, Close>(CLOSE[0].load(Relaxed))(manager) }
}

pub(crate) fn draining_server() -> bool {
    DRAINING_SERVER.load(Acquire)
}

unsafe extern "C-unwind" fn lock(manager: usize) -> usize {
    // SAFETY: as above. The engine waits once more behind this, when nobody is in there or comes in.
    unsafe {
        let model = *((manager + MODEL) as *const usize);
        mark(model);
        // Who asked for the lock before the engine has it still gets it, below. That takes a moment.
        let until = Instant::now() + Duration::from_millis(200);
        while OPENS.load(SeqCst) == model && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(1));
        }
        let state = *((model + STATE.load(Relaxed) as usize) as *const u32);
        let provider = model + luau::instance();
        let beside = DETACHED_CLIENT.load(Acquire) == provider;
        if beside || frame::test_ending() && state == CLIENT && crate::headless::no_shell() {
            DETACHED_CLIENT.store(provider, Release);
        }
        let done = std::mem::transmute::<usize, Close>(CLOSE[1].load(Relaxed))(manager);
        let held = *((manager + HELD) as *const usize);
        if WAIT[0].load(Relaxed) != 0 && *((held + ENTERED) as *const bool) {
            let [wait, take, give] =
                (WAIT.each_ref()).map(|f| std::mem::transmute::<usize, Close>(f.load(Relaxed)));
            give(model + 8);
            // Studio gives it back, also when it interrupts the wait.
            let taken = luau::Defer(|| {
                take(model + 8);
            });
            wait(*((held + INSIDE) as *const usize));
            drop(taken);
            // Taking the lock flushes the server's pending tasks. A debugger
            // "continued" among them still needs the connection to Studio.
            if beside || state == SERVER && frame::test_ending() {
                let debugger = (DEBUGGERS.lock().unwrap().iter())
                    .find(|d| d[1] == provider)
                    .copied();
                if let Some([debugger, _]) = debugger {
                    std::mem::transmute::<usize, LetGo>(LET_GO.load(Relaxed))(debugger);
                }
            }
        }
        done
    }
}

/// `open` opens a script of `model` on the main thread and needs its lock for that. The engine keeps that
/// one from the moment it destroys the DataModel until the main thread has done its part, so both would
/// wait for ever. Answers whether it was opened.
pub(crate) fn opens(model: usize, open: impl FnOnce()) -> bool {
    OPENS.store(model, SeqCst);
    let _done = luau::Defer(|| OPENS.store(0, SeqCst));
    let there = model == 0 || CLOSING.iter().all(|c| c.load(SeqCst) != model);
    if there {
        open();
    }
    there
}

fn mark(model: usize) {
    luau::language::gone(model);
    luau::stands::gone(model);
    *GONE.lock().unwrap() = Some(Instant::now());
    if CLOSING.iter().all(|c| c.load(Relaxed) != model) {
        let _ = (CLOSING.iter()).find(|c| c.compare_exchange(0, model, AcqRel, Relaxed).is_ok());
    }
}

fn clear(model: usize) {
    crate::forget::closed(model);
    *GONE.lock().unwrap() = Some(Instant::now());
    for closing in &CLOSING {
        let _ = closing.compare_exchange(model, 0, AcqRel, Relaxed);
    }
}

unsafe extern "C-unwind" fn skip(arbiter: usize, job: usize) -> bool {
    // A DataModel is an arbiter, behind the pointer to its first vtable.
    if CLOSING.iter().any(|c| c.load(Acquire) + 8 == arbiter) {
        return true;
    }
    // SAFETY: as above.
    unsafe { std::mem::transmute::<usize, Turn>(TURN.load(Relaxed))(arbiter, job) }
}
