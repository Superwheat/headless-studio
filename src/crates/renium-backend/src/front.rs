//! Whether the person is at this program. The engine's windows are hidden and leave the keyboard to the person, so Qt
//! never sees one of them in front.
use crate::iat::{Redirect, redirect};
use crate::qt;
use std::ffi::c_int;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

const CHANGED: &str = "?applicationStateChanged@QGuiApplication@@QEAAXW4ApplicationState@Qt@@@Z";
/// A signal of the same class and form that nobody sends.
const OURS: &str = "?layoutDirectionChanged@QGuiApplication@@QEAAXW4LayoutDirection@Qt@@@Z";
const STATE: &str = "?applicationState@QGuiApplication@@SA?AW4ApplicationState@Qt@@XZ";

static FRONT: AtomicBool = AtomicBool::new(true);
static CONNECT: AtomicUsize = AtomicUsize::new(0);

/// `Qt::ApplicationActive`, or `ApplicationSuspended`: a DataModel made in any other state is heard until the next change.
unsafe extern "C" fn state() -> c_int {
    4 * c_int::from(FRONT.load(Relaxed))
}

/// Stands for `applicationStateChanged`. Qt leaves a connection to a function that is no signal out.
unsafe extern "C" fn no_signal(_: usize, _: c_int) {}

/// Only the DataModelSoundManager listens on the program itself for the program's state: it hears `OURS`. The other
/// listeners stay out. One of them slows the process to 15 frames a second.
unsafe extern "C" fn connect(
    out: *mut usize,
    sender: usize,
    signal: *const usize,
    receiver: usize,
    slot: usize,
    call: usize,
    mut kind: c_int,
    types: usize,
    meta: usize,
) -> *mut usize {
    type Connect = unsafe extern "C" fn(
        *mut usize,
        usize,
        *const usize,
        usize,
        usize,
        usize,
        c_int,
        usize,
        usize,
    ) -> *mut usize;
    // SAFETY: the genuine import saved at redirection, with the caller's arguments; `signal` is its pointer to member.
    unsafe {
        let mut ours = [0; 2];
        let signal = if sender == receiver
            && *signal == no_signal as *const () as usize
            && let Ok(signal) = qt::export("Qt5Gui.dll", OURS)
        {
            ours[0] = signal as usize;
            ours.as_ptr()
        } else {
            signal
        };
        let genuine: Connect = std::mem::transmute(CONNECT.load(Relaxed));
        let disconnect =
            if sender != 0 && receiver != 0 && !signal.is_null() && crate::headless::no_shell() {
                widget_connection(sender, *signal, receiver, slot, &mut kind)
            } else {
                None
            };
        let connection = genuine(out, sender, signal, receiver, slot, call, kind, types, meta);
        if let Some(disconnect) = disconnect {
            disconnect(connection);
        }
        connection
    }
}

type Disconnect = unsafe extern "C" fn(*const usize) -> bool;

unsafe fn widget_connection(
    sender: usize,
    signal: usize,
    receiver: usize,
    slot: usize,
    kind: &mut c_int,
) -> Option<Disconnect> {
    use crate::speed::Speed;
    struct Signals {
        triggered: usize,
        document: [usize; 2],
        thread: unsafe extern "C" fn(usize) -> usize,
        current: unsafe extern "C" fn() -> usize,
        disconnect: Disconnect,
    }
    static API: std::sync::OnceLock<Option<Signals>> = std::sync::OnceLock::new();
    let q = API
        .get_or_init(|| {
            let core = "Qt5Core.dll";
            let widgets = "Qt5Widgets.dll";
            Some(Signals {
                triggered: qt::export(widgets, "?triggered@QAction@@QEAAX_N@Z").ok()? as usize,
                document: [
                    "?focusChanged@QApplication@@QEAAXPEAVQWidget@@0@Z",
                    "?tabBarDoubleClicked@QTabBar@@QEAAXH@Z",
                ]
                .map(|name| qt::export(widgets, name).unwrap_or_default() as usize),
                thread: qt::bind_dyn(core, "?thread@QObject@@QEBAPEAVQThread@@XZ").ok()?,
                current: qt::bind_dyn(core, "?currentThread@QThread@@SAPEAV1@XZ").ok()?,
                disconnect: qt::bind_dyn(
                    core,
                    "?disconnect@QObject@@SA_NAEBVConnection@QMetaObject@@@Z",
                )
                .ok()?,
            })
        })
        .as_ref()?;
    // SAFETY: connectImpl has the live receiver. Only read its name on its own thread.
    unsafe {
        // Every script open reconnects the same two member functions. Let Qt keep
        // one connection per sender, signal, receiver and slot (UniqueConnection).
        if *kind == 0
            && slot != 0
            && signal != 0
            && q.document.contains(&signal)
            && Speed::DocumentSignals.on()
            && (q.thread)(receiver) == (q.current)()
            && qt::class_name(receiver).as_deref() == Ok("DocumentPanelManager")
        {
            *kind = 0x80;
        }
        // Both ends are the status button, which outlives every test. Let Qt
        // release this slot and its weak queue reference immediately.
        (sender == receiver
            && slot == 0
            && *kind == 1
            && signal == q.triggered
            && Speed::ConnectionIndicator.on()
            && (q.thread)(sender) == (q.current)()
            && qt::object_name(sender).as_deref() == Ok("connectionIndicatorAction"))
        .then_some(q.disconnect)
    }
}

/// # Safety
/// `module` is a mapped image whose imports are bound.
pub unsafe fn consider(module: *const u8, path: &str) {
    if !crate::is_host_path(path) {
        return;
    }
    for (dll, symbol, hook) in [
        ("Qt5Gui.dll", CHANGED, no_signal as *const () as usize),
        ("Qt5Gui.dll", STATE, state as *const () as usize),
        ("Qt5Core.dll", qt::CONNECT, connect as *const () as usize),
    ] {
        // SAFETY: caller contract; the engine passes the first import to QObject::connect, and the
        // other hooks have the signatures of theirs.
        match unsafe { redirect(module, dll, symbol, hook) } {
            Ok(Redirect::Done(genuine)) if symbol == qt::CONNECT => CONNECT.store(genuine, Relaxed),
            Ok(Redirect::Done(_)) => {}
            _ => crate::trace::fault(crate::fault::IMPORT, "the focus is not redirected"),
        }
    }
}

/// The person came to the view of this process, or left it. "Only Play Audio from Window in Focus"
/// goes by it. A process that has no windows yet has nothing to be heard either.
pub fn set(on: bool) -> Result<(), String> {
    FRONT.store(on, Relaxed);
    let _ = qt::on_main(|| {
        // SAFETY: reads a flag.
        if let Err(e) = qt::emit(OURS, unsafe { state() }) {
            crate::trace::line(format_args!("front: {e}"));
        }
    });
    Ok(())
}
