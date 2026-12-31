//! What a game does for a player who leaves at the end of a test, like saving after a moment. When the
//! engine destroys the client first, the server's scripts have that long for it. Here the player leaves
//! before, and the server waits for the client only while one of these threads does.
use super::*;

/// Where a thread has its status, see `LuauRules::leaving` in renium-prep.
static STATUS: OnceLock<usize> = OnceLock::new();
/// What the engine has every Luau state call for a new thread `(parent, thread)`, and with no parent for one
/// that goes.
type Told = unsafe extern "C-unwind" fn(L, L);
static ENGINE: AtomicUsize = AtomicUsize::new(0);
/// Whether new threads belong to the player who leaves. Changes under the lock of `THREADS`, as `ASKED` does:
/// nobody takes a thread that goes from the list once that is unset, so the list has to be empty by then.
static LEAVES: AtomicBool = AtomicBool::new(false);
/// Whether anybody still asks for them.
static ASKED: AtomicBool = AtomicBool::new(false);
/// Whether one of them waited in the last step of the server.
static WAITS: AtomicBool = AtomicBool::new(false);
/// The global states of the server, which is no running test any more by then, and those of other places.
/// Its Actors have more that nobody lists.
static SERVER: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
static OTHERS: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
static THREADS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
/// Who sleeps in the server: before the player leaves, and later who has begun to in that step. A listener
/// that has run before without waiting gets its thread again, of which `told` hears nothing.
static SLEEPERS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
/// `lua_State::status` of a thread that waits.
const YIELDED: u8 = 1;

pub(super) fn install(base: usize, rule: Option<[usize; 3]>) {
    let Some([at, prologue, status]) = rule else {
        return;
    };
    let _ = STATUS.set(status);
    // SAFETY: a function of the mapped host image and its prologue, per the manifest, before any VM starts.
    unsafe { crate::frame::detour(base + at, prologue, told as *const () as usize, &ENGINE) };
}

unsafe extern "C-unwind" fn told(parent: L, thread: L) {
    // SAFETY: the engine's own function with its own arguments.
    unsafe { std::mem::transmute::<usize, Told>(ENGINE.load(Relaxed))(parent, thread) };
    if !ASKED.load(Acquire) {
        return;
    }
    let mut threads = THREADS.lock().unwrap();
    if parent.is_null() {
        threads.retain(|t| *t != thread as usize);
    } else if LEAVES.load(Acquire) {
        let global = global_of(thread);
        if !OTHERS.iter().any(|o| o.load(Relaxed) == global) {
            threads.push(thread as usize);
        }
    }
}

/// The player leaves in this step of the server.
pub(crate) fn player_leaves() {
    if STATUS.get().is_none() {
        return;
    }
    let mut threads = THREADS.lock().unwrap();
    threads.clear();
    // SAFETY: in a step of that server.
    *SLEEPERS.lock().unwrap() = unsafe { own_work::sleepers(due_threads::server()) };
    let globals = |states: [L; 3]| states.map(|l| if l.is_null() { 0 } else { global_of(l) });
    let server = globals(own_work::states_of(due_threads::server()));
    let [a, b, c] = globals(own_work::states());
    let others = [a, b, c, PLAY_VMS[1].load(Relaxed)];
    for (slot, global) in (SERVER.iter().zip(server)).chain(OTHERS.iter().zip(others)) {
        slot.store(global, Relaxed);
    }
    ASKED.store(true, Release);
    LEAVES.store(true, Release);
}

/// A `Heartbeat` of a test with this global state. Deferred listeners have begun by the first one, and none of
/// them runs now: one that does looks like one that is done.
pub(super) fn stepped(global: usize) {
    let Some(status) = STATUS.get().filter(|_| ASKED.load(Acquire)) else {
        return;
    };
    let threads = THREADS.lock().unwrap();
    if ASKED.load(Acquire) && SERVER.iter().any(|s| s.load(Relaxed) == global) {
        // SAFETY: the engine tells of a thread that goes before it frees it, which waits for this lock.
        let waits = |t: &usize| unsafe { *((t + status) as *const u8) } == YIELDED;
        let waits = threads.iter().any(waits);
        // SAFETY: in a step of that server.
        let now = unsafe { own_work::sleepers(due_threads::server()) };
        let mut sleepers = SLEEPERS.lock().unwrap();
        if LEAVES.swap(false, AcqRel) {
            let before = std::mem::replace(&mut *sleepers, now);
            sleepers.retain(|s| before.binary_search(s).is_err());
        } else {
            sleepers.retain(|s| now.binary_search(s).is_ok());
        }
        WAITS.store(waits || !sleepers.is_empty(), Relaxed);
    }
}

/// A separate server has only its own place. Players can leave in the
/// same step, or while another player's save still waits.
pub(crate) fn leaving() {
    let _held = THREADS.lock().unwrap();
    SERVER[0].store(EDIT_VM.load(Relaxed), Relaxed);
    ASKED.store(true, Release);
    LEAVES.store(true, Release);
}

pub(super) unsafe extern "C-unwind" fn pending(l: L) -> c_int {
    // A player can leave before the editor asks this server to stop.
    if unsafe { (api().toboolean)(l, 1) } != 0 {
        unsafe { (api().pushboolean)(l, (!LEAVES.load(Acquire)).into()) };
        return 1;
    }
    // Check here too. Heartbeat can stop before the last scripts resume.
    THREADS.lock().unwrap().retain(|t| *t != l as usize);
    stepped(global_of(l));
    let more = wait();
    if !more {
        forget();
    }
    unsafe { (api().pushboolean)(l, more.into()) };
    1
}

/// Whether something still goes on for that player, or nothing here can tell.
pub(crate) fn wait() -> bool {
    STATUS.get().is_none() || LEAVES.load(Acquire) || WAITS.load(Relaxed)
}

/// Nothing of that server is asked for any more.
pub(crate) fn forget() {
    let mut threads = THREADS.lock().unwrap();
    ASKED.store(false, Release);
    LEAVES.store(false, Release);
    WAITS.store(false, Relaxed);
    threads.clear();
    SLEEPERS.lock().unwrap().clear();
}
