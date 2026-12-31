//! Studio asks a person about a plugin or a command that runs too long. What asks is in a list of
//! the place and points at the place's monitor, which leaves it there when it closes. A test that
//! stops closes its monitor before its scripts, so one that then ran out of time ended Studio.
use super::*;

/// See `HangMonitor` in renium-prep.
#[derive(Clone, Copy, Deserialize)]
pub struct Rule {
    added: (usize, usize),
    asks: (usize, usize),
    closed: (usize, usize),
    monitor: usize,
    stepped: (usize, usize),
    slot: usize,
}

static OWN: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
static MONITOR: AtomicUsize = AtomicUsize::new(0);
static SLOT: AtomicUsize = AtomicUsize::new(0);
static ALL: Mutex<Monitors> = Mutex::new(Monitors {
    open: Vec::new(),
    used: Vec::new(),
});
static LEFT: std::sync::Condvar = std::sync::Condvar::new();

struct Monitors {
    /// Those that are there, each with its place: another place's can get the memory of one that
    /// closed.
    open: Vec<[usize; 2]>,
    /// Those that Studio's code is at work with, which stay until it is done. No lock is held
    /// meanwhile, because the task goes on on another thread where that code waits.
    used: Vec<usize>,
}

struct Use(usize);

impl Use {
    /// If there is a monitor like that.
    fn of(monitor: usize, there: impl Fn(&[usize; 2]) -> bool) -> Option<Self> {
        let mut all = ALL.lock().unwrap();
        all.open.iter().any(there).then(|| {
            all.used.push(monitor);
            Self(monitor)
        })
    }
}

impl Drop for Use {
    fn drop(&mut self) {
        let mut all = ALL.lock().unwrap();
        let at = all.used.iter().position(|&used| used == self.0);
        all.used.swap_remove(at.unwrap());
        LEFT.notify_all();
    }
}

pub(super) fn install(base: usize, rule: Option<Rule>) {
    let Some(rule) = rule else { return };
    MONITOR.store(rule.monitor, Relaxed);
    SLOT.store(rule.slot, Relaxed);
    let hooks = [
        (rule.added, added as *const () as usize),
        (rule.asks, asks as *const () as usize),
        (rule.closed, closed as *const () as usize),
        (rule.stepped, stepped as *const () as usize),
    ];
    for (((at, prologue), hook), own) in hooks.into_iter().zip(&OWN) {
        // SAFETY: functions of the mapped host image and their prologues, per the manifest.
        unsafe { crate::frame::detour(base + at, prologue, hook, own) };
    }
}

unsafe extern "C-unwind" fn added(monitor: usize, place: usize, whom: usize, how: usize) {
    ALL.lock().unwrap().open.push([monitor, place]);
    type Added = unsafe extern "C-unwind" fn(usize, usize, usize, usize);
    // SAFETY: the engine's own function with its own arguments, here and below.
    unsafe { std::mem::transmute::<usize, Added>(OWN[0].load(Relaxed))(monitor, place, whom, how) }
}

/// Whether the script may go on. Without its monitor it ends like any other. The time it began is an
/// object of its own to Studio, so it comes in an ordinary register. After a Yes it tells whether this
/// is still the same run.
unsafe extern "C-unwind" fn asks(of: *const [usize; 2], l: usize, began: u64, who: u32) -> bool {
    // SAFETY: what `added` was given lies at the start of the entry in the list.
    let monitor = unsafe { *of };
    let Some(_stays) = Use::of(monitor[0], |open| *open == monitor) else {
        line(format_args!(
            "luau: a script of identity {who} ran out of time after its monitor {:#x} closed",
            monitor[0]
        ));
        return false;
    };
    type Asks = unsafe extern "C-unwind" fn(*const [usize; 2], usize, u64, u32) -> bool;
    unsafe { std::mem::transmute::<usize, Asks>(OWN[1].load(Relaxed))(of, l, began, who) }
}

unsafe extern "C-unwind" fn closed(object: usize, flags: u32) -> usize {
    let monitor = object + MONITOR.load(Relaxed);
    let mut all = ALL.lock().unwrap();
    all.open.retain(|open| open[0] != monitor);
    drop(LEFT.wait_while(all, |all| all.used.contains(&monitor)));
    type Closed = unsafe extern "C-unwind" fn(usize, u32) -> usize;
    unsafe { std::mem::transmute::<usize, Closed>(OWN[2].load(Relaxed))(object, flags) }
}

/// After a question, the place's next step puts its monitor back. The monitor can close meanwhile.
unsafe extern "C-unwind" fn stepped(slot: usize) {
    // SAFETY: the slot belongs to the signal that runs it.
    let monitor = unsafe { *((slot + SLOT.load(Relaxed)) as *const usize) };
    if let Some(_stays) = Use::of(monitor, |open| open[0] == monitor) {
        type Stepped = unsafe extern "C-unwind" fn(usize);
        unsafe { std::mem::transmute::<usize, Stepped>(OWN[3].load(Relaxed))(slot) }
    }
}

#[cfg(test)]
#[test]
fn a_closed_monitor_is_not_asked() {
    unsafe extern "C-unwind" fn add(_: usize, _: usize, _: usize, _: usize) {}
    unsafe extern "C-unwind" fn ask(_: *const [usize; 2], _: usize, began: u64, _: u32) -> bool {
        began == 1.5f64.to_bits()
    }
    unsafe extern "C-unwind" fn close(object: usize, _: u32) -> usize {
        assert!(!ALL.lock().unwrap().used.contains(&(object + 0x390)));
        object
    }
    unsafe extern "C-unwind" fn step(slot: usize) {
        unsafe { *(slot as *mut usize) += 1 };
    }
    let own = [
        add as *const () as usize,
        ask as *const () as usize,
        close as *const () as usize,
        step as *const () as usize,
    ];
    for (slot, own) in OWN.iter().zip(own) {
        slot.store(own, Relaxed);
    }
    MONITOR.store(0x390, Relaxed);
    SLOT.store(8, Relaxed);
    let mut slot = [0usize, 0x1390];
    let asked = |entry: [usize; 2]| unsafe { asks(&entry, 0, 1.5f64.to_bits(), 5) };
    // SAFETY: the functions above touch nothing.
    unsafe {
        added(0x1390, 1, 0, 0);
        assert!(asked([0x1390, 1]));
        stepped(slot.as_mut_ptr() as usize);
        closed(0x1000, 1);
        assert!(!asked([0x1390, 1]));
        stepped(slot.as_mut_ptr() as usize);
        assert_eq!(slot[0], 1);
        // The next test's monitor in the same memory.
        added(0x1390, 2, 0, 0);
        assert!(!asked([0x1390, 1]) && asked([0x1390, 2]));
        // One that is asked stays until then, and holds up nobody else.
        let stays = Use::of(0x1390, |_| true).unwrap();
        let closes = std::thread::spawn(|| closed(0x1000, 1));
        while asked([0x1390, 2]) {
            std::thread::yield_now();
        }
        added(0x2390, 3, 0, 0);
        assert!(asked([0x2390, 3]) && !closes.is_finished());
        drop(stays);
        assert_eq!(closes.join().unwrap(), 0x1000);
        closed(0x2000, 1);
    }
}
