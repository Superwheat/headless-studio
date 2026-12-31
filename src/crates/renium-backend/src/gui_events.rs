//! A server watches every GUI mouse event for new listeners, even in storage.
//! Wait to connect that watcher until Studio is about to add the first listener.
use crate::speed::Speed;
use std::mem::transmute;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

type Watch = unsafe extern "C-unwind" fn(*mut usize, bool);
type Connected = unsafe extern "C-unwind" fn(*mut usize) -> bool;
type Fire = unsafe extern "C-unwind" fn(*mut usize);

static WATCH: OnceLock<Watch> = OnceLock::new();
static CONNECTED: AtomicUsize = AtomicUsize::new(0);
static FIRE: AtomicUsize = AtomicUsize::new(0);
static TYPES: OnceLock<[usize; 4]> = OnceLock::new();

pub fn install(base: usize, sites: &[u32]) {
    let &[watch, fire, a, b, c, d, ref checks @ ..] = sites else {
        return;
    };
    if !crate::headless::no_shell()
        || !Speed::GuiEvents.on()
        || crate::LAUNCH.get().unwrap().role == Some(renium_ipc::PlayRole::Client)
    {
        return;
    }
    TYPES.set([a, b, c, d].map(|v| base + v as usize)).unwrap();
    // SAFETY: prep matched the signal's prologue and the watcher checks.
    // No place has opened yet.
    unsafe {
        WATCH
            .set(transmute::<usize, Watch>(base + watch as usize))
            .unwrap();
        crate::frame::detour(
            base + fire as usize,
            15,
            notify as *const () as usize,
            &FIRE,
        );
        for &at in checks {
            crate::frame::redirect_call(
                base,
                base + at as usize,
                watching as *const () as usize,
                &CONNECTED,
            );
            if CONNECTED.load(Relaxed) == 0 {
                break;
            }
        }
    }
}

/// Empty signal data, as made by Studio. Keep one owner of each so the
/// last GUI object that drops its reference never frees the shared header.
#[repr(C)]
struct Empty {
    owners: AtomicU32,
    weak: u32,
    first: usize,
    priority: usize,
}

// Each address identifies the distance in words from the private on-connect
// signal to the EventReplicator in the same object.
static EMPTY: [Empty; 40] = [const {
    Empty {
        owners: AtomicU32::new(1),
        weak: 1,
        first: 0,
        priority: 0x7fff_ffff,
    }
}; 40];

unsafe extern "C-unwind" fn watching(connection: *mut usize) -> bool {
    // SAFETY: this is EventReplicator's connection at +40, after its pointer
    // to the private signal. Only defer a previously untouched GUI event.
    unsafe {
        let replicator = connection.sub(5);
        if TYPES.get().unwrap().contains(&*replicator) {
            let signal = *connection.sub(1) as *mut usize;
            let replicator = replicator as usize;
            let distance = replicator.wrapping_sub(signal as usize) / 8;
            if let Some(empty) = EMPTY.get(distance) {
                let marker = std::ptr::from_ref(empty) as usize;
                if *signal == marker {
                    // Re-entered by notify. Let Studio install the real watcher.
                    *signal = 0;
                    empty.owners.fetch_sub(1, Relaxed);
                } else if *signal == 0 && *signal.sub(1) == 0 && *connection == 0 {
                    empty.owners.fetch_add(1, Relaxed);
                    *signal = marker;
                    return true;
                }
            }
        }
        transmute::<usize, Connected>(CONNECTED.load(Relaxed))(connection)
    }
}

unsafe extern "C-unwind" fn notify(signal: *mut usize) {
    // SAFETY: only watching stores these headers. Its first call site is
    // inside Watch itself, so the shared header is gone before Studio fires.
    unsafe {
        let offset = (*signal).wrapping_sub(EMPTY.as_ptr() as usize);
        if offset < size_of_val(&EMPTY) {
            let index = offset / size_of::<Empty>();
            WATCH.get().unwrap()(signal.add(index), false);
        }
        transmute::<usize, Fire>(FIRE.load(Relaxed))(signal);
    }
}
