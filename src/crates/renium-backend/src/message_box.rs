//! The engine's message boxes would open on the hidden engine window, where no one sees or
//! answers them. The shell shows each instead, as Studio shows it.
//!
//! The `QMessageBox` statics (Studio's error box for a failed paste, insert or plugin install,
//! Insert Tool's starter pack question, the place diff's version warnings, the animation and
//! mesh importers' errors) ask the frontend and wait as a file dialog does, then return the
//! StandardButton that answered.
//!
//! The boxes Studio builds itself, RbxQt::DEPRECATED_PopupMessageBox (the place file lock
//! notice and its other C++ confirmations), RESTRICTED_RuiDialog (RestartController's restart
//! question) and QMessageBoxes, reach the host's `QWidget::show`
//! or `QDialog::exec`: the engine does not show them, the frontend does, and its answer clicks
//! the box's own button, so Studio's handlers run, and `exec` returns, as for a click. Any other
//! dialog the host execs, but QFileDialog (whose native dialog reaches the frontend), would wait
//! unseen for an answer: it is rejected, as Escape would, and the trace says so.
use crate::{file_dialog::wait, qt, trace::line};
use core::ffi::c_void;
use renium_ipc::{ConnectionCallout, MESSAGE_BOX_CHECKED, Message};
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::ptr::null;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::JobObjects::*;
use windows_sys::Win32::System::Threading::{INFINITE, TerminateProcess, WaitForSingleObject};
use windows_sys::Win32::UI::WindowsAndMessaging::{IDNO, IDYES};

/// The manifest's `widgets` block.
#[derive(Default, serde::Deserialize)]
pub struct Rules {
    /// Offset of RbxQt::DEPRECATED_PopupMessageBox's icon kind.
    #[serde(default)]
    pub popup_icon: u32,
    /// RVA of the host's StandardButton -> text, which labels that box's own push buttons.
    #[serde(default)]
    pub button_text: u32,
    #[serde(default)]
    pub name_store: Option<[u32; 5]>,
}

/// QMessageBox::Yes and QMessageBox::No.
const YES: u32 = 0x4000;
const NO: u32 = 0x10000;
/// QMessageBox::Cancel.
const CANCEL: u32 = 0x400000;
/// QMessageBox::Retry.
const RETRY: u32 = 0x80000;

/// The first of a box's own named buttons (`controls`): Continue in "Low System Resources".
const CONTINUE: u32 = 1;

enum Asked {
    /// The engine waits on it in `wait`.
    Waited,
    /// A box of Studio's own and its trace line so far.
    Shown(qt::Tracked, String),
    /// `native`'s process.
    Native(OwnedHandle),
}

static ICON: AtomicU32 = AtomicU32::new(0);
static TEXT: AtomicUsize = AtomicUsize::new(0);
static SHOW: AtomicUsize = AtomicUsize::new(0);
static EXEC: AtomicUsize = AtomicUsize::new(0);
/// The boxes the frontend shows for the engine, newest last (each modal over the one before), with
/// their numbers.
static SHOWN: Mutex<Vec<(u64, Asked)>> = Mutex::new(Vec::new());
/// Studio's question at Stop whether to keep script changes, until it is answered.
static KEEP: Mutex<Option<qt::Tracked>> = Mutex::new(None);
/// Why the save failed, which Studio leaves out of its box: what the disk says, else Output.
static WHY: Mutex<(Option<String>, String)> = Mutex::new((None, String::new()));

/// What a box is told and answered under. A window has the newest one in front, but two scripts can
/// run too long at once, and a headless program must not answer the one for the other.
fn number() -> u64 {
    if crate::headless::no_shell() {
        fresh()
    } else {
        0
    }
}

/// A number that no request has.
pub fn fresh() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1 << 48);
    NEXT.fetch_add(1, Relaxed)
}

pub fn install(host: usize, rules: &Rules) {
    ICON.store(rules.popup_icon, Relaxed);
    if rules.button_text != 0 {
        TEXT.store(host + rules.button_text as usize, Relaxed);
    }
}

/// Redirect the host's `QMessageBox` statics, `QWidget::show` and `QDialog::exec`.
///
/// # Safety
/// `module` is a mapped image with bound imports.
pub unsafe fn consider(module: *const u8, path: &str) {
    if !crate::is_host_path(path) {
        return;
    }
    let standard = "@QMessageBox@@SA?AW4StandardButton@1@PEAVQWidget@@AEBVQString@@1V?$QFlags@W4StandardButton@QMessageBox@@@@W421@@Z";
    let (show, exec) = (shown as *const () as usize, exec as *const () as usize);
    let status = status as *const () as usize;
    for (symbol, hook) in [
        (
            format!("?question{standard}"),
            question as *const () as usize,
        ),
        (format!("?warning{standard}"), warning as *const () as usize),
        (
            format!("?critical{standard}"),
            critical as *const () as usize,
        ),
        (
            "?information@QMessageBox@@SAHPEAVQWidget@@AEBVQString@@1HHH@Z".to_owned(),
            information as *const () as usize,
        ),
        ("?show@QWidget@@QEAAXXZ".to_owned(), show),
        (
            "?showMessage@QStatusBar@@QEAAXAEBVQString@@H@Z".to_owned(),
            status,
        ),
        // Its direct calls, and every Studio dialog's vtable slot, whose thunk jumps through it.
        ("?exec@QDialog@@UEAAHXZ".to_owned(), exec),
    ] {
        // SAFETY: caller contract; each hook matches its export's signature.
        match unsafe { crate::iat::redirect(module, "Qt5Widgets.dll", &symbol, hook) } {
            Ok(crate::iat::Redirect::Done(genuine)) if hook == show => SHOW.store(genuine, Relaxed),
            Ok(crate::iat::Redirect::Done(genuine)) if hook == exec => EXEC.store(genuine, Relaxed),
            Ok(_) => {}
            Err(e) => crate::trace::fault(crate::fault::IMPORT, &format!("{path}: {e}")),
        }
    }
}

/// The static helpers have no QPushButtons to inspect. Ask the platform
/// theme for the same translated captions, including their shortcuts.
fn standard_captions(buttons: u32) -> Vec<String> {
    qt::bind_dyn::<usize>(
        "Qt5Gui.dll",
        "?defaultStandardButtonText@QPlatformTheme@@SA?AVQString@@H@Z",
    )
    .and_then(|f| {
        (0..18)
            .map(|i| 0x400 << i)
            .filter(|&b| buttons & b != 0)
            .map(|b| qt::string_for(f, b))
            .collect()
    })
    .unwrap_or_default()
}

fn standard<'a>(
    icon: u8,
    [title, text]: [&'a str; 2],
    buttons: u32,
    default: u32,
    labels: &'a [String],
) -> Message<'a> {
    Message::MessageBox {
        icon,
        title,
        text,
        buttons,
        default,
        popup: false,
        custom_escape: None,
        custom_roles: &[],
        details: "",
        check: None,
        labels: labels.iter().map(String::as_str).collect::<Vec<_>>().into(),
    }
}

/// What `native` asks about.
#[derive(Clone, Copy, PartialEq)]
#[repr(u8)]
pub enum About {
    /// A command, or a script of the place or of Roblox.
    Script,
    Plugin,
    /// A plugin of a test that is to stop. Nobody is asked.
    Ended,
}
static ABOUT: AtomicU8 = AtomicU8::new(About::Script as u8);

/// `headless`: what a question from here on is about.
pub fn about(what: About) {
    ABOUT.store(what as u8, Relaxed);
    if what == About::Ended {
        for (_, asked) in &*SHOWN.lock().unwrap() {
            end_native(asked, IDYES);
        }
    }
}

/// Whether Studio asks about a script that runs.
pub fn asks_native() -> bool {
    let shown = SHOWN.lock().unwrap();
    shown
        .iter()
        .any(|(_, asked)| matches!(asked, Asked::Native(_)))
}

fn end_native(asked: &Asked, code: i32) {
    if let Asked::Native(process) = asked {
        line(format_args!("native dialog answer {code}"));
        // SAFETY: an owned handle of the process that never ran.
        unsafe { TerminateProcess(process.as_raw_handle(), code as u32) };
    }
}

/// Studio asks whether to stop a command or a plugin that ran past the script timeout, and until
/// the answer that script keeps the engine. It asks with a process of its own (0x86fd720), as its
/// windows hang, and the exit code is the answer. The frontend does not hang and asks instead;
/// `process` stays suspended. `args` are its title, text and "YESNO", each in quotes.
pub fn native(process: HANDLE, args: &str) {
    // SAFETY: the caller's live process handle.
    let copy = || unsafe { BorrowedHandle::borrow_raw(process) }.try_clone_to_owned();
    let mut words = args.trim_matches('"').split("\" \"");
    let (Ok(asked), Ok(ended), Some(title), Some(text)) =
        (copy(), copy(), words.next(), words.next())
    else {
        // Studio waits for an answer. After this one the script goes on, and Studio asks again.
        // SAFETY: the caller's live process handle.
        unsafe { TerminateProcess(process, IDNO as u32) };
        return;
    };
    let about = ABOUT.load(Relaxed);
    if about == About::Ended as u8 {
        return end_native(&Asked::Native(asked), IDYES);
    }
    // An engine that is ended during the question takes the process with it.
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: a new job, the limits' own size, and the caller's live process handle.
    let job = unsafe {
        let job = CreateJobObjectW(null(), null());
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        );
        AssignProcessToJobObject(job, process);
        OwnedHandle::from_raw_handle(job)
    };
    line(format_args!("native dialog: {title:?} {text:?} shown"));
    let number = number();
    SHOWN.lock().unwrap().push((number, Asked::Native(asked)));
    let unseen = crate::headless::no_shell();
    if unseen && about == About::Plugin as u8 {
        // The person who uses the engine decides, and has all the time for it.
        let text = format!("{title}. {text}");
        let labels = ["Yes", "No"].map(str::to_owned);
        let mut question = standard(2, [title, &text], 1 | 2, 2, &labels);
        if let Message::MessageBox { details, .. } = &mut question {
            *details = renium_ipc::RUNS_ON;
        }
        crate::luau::reply(number, question);
    } else {
        let labels = standard_captions(YES | NO);
        let question = standard(2, [title, text], YES | NO, YES, &labels);
        crate::luau::reply(number, question);
    }
    std::thread::spawn(move || {
        // SAFETY: an owned handle.
        unsafe { WaitForSingleObject(ended.as_raw_handle(), INFINITE) };
        drop(job);
        // Not answered: the script came to its end, and Studio ended the process.
        let mut shown = SHOWN.lock().unwrap();
        let gone = if unseen {
            shown.extract_if(.., |s| s.0 == number).next().is_some()
        } else {
            matches!(shown.last(), Some((_, Asked::Native(_))))
        };
        if gone {
            crate::luau::reply(number, Message::MessageBoxGone);
        }
    });
}

/// `QStatusBar::showMessage` of the host, whose window nobody sees. Main thread.
unsafe extern "C" fn status(_: *mut c_void, text: *const c_void, _: i32) {
    // SAFETY: the engine passes a live `const QString&`.
    let text = unsafe { qt::borrowed(text) };
    line(format_args!("status: {text:?}"));
    crate::worker::status(&text);
}

/// `icon` is QMessageBox::Icon: 1 Information, 2 Warning, 3 Critical, 4 Question.
fn show(
    class: &str,
    icon: u8,
    title: *const c_void,
    text: *const c_void,
    buttons: u32,
    default: u32,
) -> u32 {
    // SAFETY: the engine passes live `const QString&` arguments.
    let (title, text) = unsafe { (qt::borrowed(title), qt::borrowed(text)) };
    let labels = standard_captions(buttons);
    let answer = waited(standard(icon, [&title, &text], buttons, default, &labels));
    line(format_args!(
        "message box: {class} icon {icon} {title:?} {text:?} buttons {buttons:#x} answer {answer:#x}"
    ));
    answer
}

unsafe extern "C" fn question(
    _: *mut c_void,
    title: *const c_void,
    text: *const c_void,
    buttons: u32,
    default: u32,
) -> u32 {
    show("QMessageBox::question", 4, title, text, buttons, default)
}

unsafe extern "C" fn warning(
    _: *mut c_void,
    title: *const c_void,
    text: *const c_void,
    buttons: u32,
    default: u32,
) -> u32 {
    show("QMessageBox::warning", 2, title, text, buttons, default)
}

unsafe extern "C" fn critical(
    _: *mut c_void,
    title: *const c_void,
    text: *const c_void,
    buttons: u32,
    default: u32,
) -> u32 {
    show("QMessageBox::critical", 3, title, text, buttons, default)
}

/// The old API's three buttons; Studio passes StandardButton values without the Default or
/// Escape flags, which exec() then returns as they are.
unsafe extern "C" fn information(
    _: *mut c_void,
    title: *const c_void,
    text: *const c_void,
    button0: i32,
    button1: i32,
    button2: i32,
) -> i32 {
    let buttons = (button0 | button1 | button2) as u32;
    show("QMessageBox::information", 1, title, text, buttons, 0) as i32
}

/// Ask the frontend and wait for its answer in a nested event loop, as a modal box does.
fn waited(message: Message) -> u32 {
    let number = number();
    SHOWN.lock().unwrap().push((number, Asked::Waited));
    wait(number, message).parse().unwrap_or(0)
}

/// A box as the frontend draws it.
#[derive(Clone)]
struct Shown {
    class: String,
    popup: bool,
    custom_escape: Option<u32>,
    custom_roles: Vec<u8>,
    icon: u8,
    title: String,
    text: String,
    details: String,
    buttons: u32,
    default: u32,
    check: Option<bool>,
    /// Named buttons in layout order.
    labels: Vec<String>,
}

const RUI: &core::ffi::CStr = c"RESTRICTED_RuiDialog";
const POPUP: &core::ffi::CStr = c"RbxQt::DEPRECATED_PopupMessageBox";

/// The box `w` as the frontend draws it, if it is one.
fn read(w: usize) -> Option<Result<Shown, String>> {
    if qt::inherits(w, POPUP) {
        Some(popup(w))
    } else if qt::inherits(w, c"QMessageBox") {
        Some(message_box(w))
    } else if qt::inherits(w, RUI) {
        Some(rui(w))
    } else {
        None
    }
}

/// `QWidget::show` of the host. Main thread.
unsafe extern "C-unwind" fn shown(widget: *mut c_void) {
    let _ours = crate::trace::Ours;
    let w = widget as usize;
    if qt::inherits(w, crate::input_config::CLASS) {
        match crate::input_config::open(w) {
            Ok(()) => return,
            Err(e) => line(format_args!("input config: shown by the engine: {e}")),
        }
    }
    if crate::merge::ours(w) {
        match crate::merge::open(w) {
            Ok(()) => return,
            Err(e) => line(format_args!("merge: shown by the engine: {e}")),
        }
    }
    match read(w).map(|r| r.and_then(|b| ask(w, &b))) {
        Some(Ok(())) => return,
        Some(Err(e)) => line(format_args!(
            "message box: shown by the engine: {}",
            reason(w, e)
        )),
        None => {}
    }
    // SAFETY: the genuine export, saved when the slot was redirected.
    unsafe {
        std::mem::transmute::<usize, unsafe extern "C-unwind" fn(*mut c_void)>(SHOW.load(Relaxed))(
            widget,
        )
    }
}

fn label(w: usize, name: &str) -> Result<String, String> {
    match qt::children(w, "QLabel", Some(name))?.first() {
        Some(&l) => qt::string_of(l, "?text@QLabel@@QEBA?AVQString@@XZ"),
        None => Ok(String::new()),
    }
}

thread_local! {
    static CONNECTION: std::cell::RefCell<Option<(qt::Tracked, Box<ConnectionCallout>)>> = const { std::cell::RefCell::new(None) };
}

/// The legacy ConnectionIndicatorDialog calls setVisible directly. Its QDialog
/// metaobject has no custom class name. Read the model on Show and LayoutRequest
/// (Team Create can change status while open), and release it on Hide.
pub fn connection_event(w: usize, kind: u16) -> Result<(), String> {
    if kind == 17 {
        if !qt::inherits(w, c"QDialog") || qt::object_name(w)? != "ConnectionIndicatorDialog" {
            return Ok(());
        }
    } else if !CONNECTION.with_borrow(|slot| slot.as_ref().is_some_and(|(d, _)| d.is(w))) {
        return Ok(());
    }
    if kind == 18 {
        drop(CONNECTION.take());
        crate::luau::reply(0, Message::ConnectionIndicator(None));
        return Ok(());
    }
    let geometry: unsafe extern "C" fn(usize) -> *const [i32; 4] =
        qt::bind_dyn("Qt5Widgets.dll", "?geometry@QWidget@@QEBAAEBVQRect@@XZ")?;
    let enabled: unsafe extern "C" fn(usize) -> bool =
        qt::bind_dyn("Qt5Widgets.dll", "?isEnabled@QWidget@@QEBA_NXZ")?;
    // SAFETY: the live dialog and its children are on this Qt thread.
    let [l, _, r, _] = unsafe { *geometry(w) };
    let tip = match qt::children(w, "QLabel", Some("TipLabel"))?.first() {
        Some(&t) if unsafe { enabled(t) } => qt::string_of(t, "?text@QLabel@@QEBA?AVQString@@XZ")?,
        _ => String::new(),
    };
    let Some(&title) = qt::children(w, "QLabel", Some("TitleLabel"))?.first() else {
        return Ok(());
    };
    let data = ConnectionCallout {
        width: r - l + 1,
        alert: qt::string_of(title, "?styleSheet@QWidget@@QEBA?AVQString@@XZ")?.contains("red"),
        title: qt::string_of(title, "?text@QLabel@@QEBA?AVQString@@XZ")?,
        message: label(w, "MessageLabel")?,
        tip,
    };
    if !CONNECTION.with_borrow(|slot| {
        slot.as_ref()
            .is_some_and(|(d, old)| d.is(w) && **old == data)
    }) {
        CONNECTION.set(Some((qt::track(w)?, Box::new(data.clone()))));
        crate::luau::reply(0, Message::ConnectionIndicator(Some(Box::new(data))));
    }
    Ok(())
}

pub fn dismiss_connection() -> Result<(), String> {
    let close: unsafe extern "C" fn(usize) -> bool =
        qt::bind_dyn("Qt5Widgets.dll", "?close@QWidget@@QEAA_NXZ")?;
    qt::on_main(move || {
        if let Some((dialog, _)) = CONNECTION.take()
            && let Some(w) = dialog.live()
        {
            // SAFETY: the tracked dialog is still live on its owner thread.
            unsafe { close(w) };
        }
    })
}

fn reason(w: usize, why: String) -> String {
    if qt::inherits(w, POPUP) {
        let text = label(w, "MessageBoxTextLabel").unwrap_or_default();
        let details = label(w, "MessageBoxDetailsLabel").unwrap_or_default();
        format!("{why}: {text:?} details {details:?}")
    } else {
        why
    }
}

/// RbxQt::DEPRECATED_PopupMessageBox: the labels its constructor names, the kind its updater
/// draws by, its button box and "do not ask again" check box.
fn popup(w: usize) -> Result<Shown, String> {
    let at = ICON.load(Relaxed) as usize;
    if at == 0 {
        return Err("RbxQt::DEPRECATED_PopupMessageBox without the manifest's popup_icon".into());
    }
    with_buttons(
        w,
        // SAFETY: the kind member of a live box, at the offset its updater reads.
        unsafe { *((w + at) as *const i32) } as u8,
        label(w, "MessageBoxTextLabel")?,
        label(w, "MessageBoxDetailsLabel")?,
    )
}

fn message_box(w: usize) -> Result<Shown, String> {
    let icon: unsafe extern "C" fn(usize) -> i32 =
        qt::bind_dyn("Qt5Widgets.dll", "?icon@QMessageBox@@QEBA?AW4Icon@1@XZ")?;
    with_buttons(
        w,
        // SAFETY: a const member of a live QMessageBox.
        unsafe { icon(w) } as u8,
        qt::string_of(w, "?text@QMessageBox@@QEBA?AVQString@@XZ")?,
        qt::string_of(w, "?informativeText@QMessageBox@@QEBA?AVQString@@XZ")?,
    )
}

fn with_buttons(w: usize, icon: u8, text: String, details: String) -> Result<Shown, String> {
    let (mut pushes, custom_escape, custom_roles) = controls(w)?;
    if custom_escape.is_none() {
        pushes.sort_unstable_by_key(|p| p.0);
    }
    let (buttons, default, check) = buttons(w, &pushes)?;
    Ok(Shown {
        class: qt::class_name(w)?,
        popup: qt::inherits(w, POPUP),
        custom_escape,
        custom_roles,
        icon,
        title: qt::window_title(w)?,
        text,
        details,
        buttons: if custom_escape.is_some() { 0 } else { buttons },
        default,
        check,
        labels: captions(&pushes)?,
    })
}

/// RESTRICTED_RuiDialog: its title, the text and warning labels its setters create in that
/// order (the warning's icon label last), and its named push buttons.
fn rui(w: usize) -> Result<Shown, String> {
    const TEXT: &str = "?text@QLabel@@QEBA?AVQString@@XZ";
    let texts = (qt::children(w, "QLabel", None)?.into_iter())
        .map(|l| qt::string_of(l, TEXT))
        .collect::<Result<Vec<_>, _>>()?;
    let pushes = pushes(w)?;
    Ok(Shown {
        class: qt::class_name(w)?,
        popup: false,
        custom_escape: None,
        custom_roles: Vec::new(),
        icon: 0,
        title: qt::window_title(w)?,
        text: texts.first().cloned().unwrap_or_default(),
        details: texts.get(1).cloned().unwrap_or_default(),
        buttons: pushes.iter().fold(0, |all, p| all | p.0),
        default: pushes.iter().find(|p| p.2).map_or(0, |p| p.0),
        check: None,
        labels: captions(&pushes)?,
    })
}

type Push = (u32, usize, bool);

fn captions(pushes: &[Push]) -> Result<Vec<String>, String> {
    pushes
        .iter()
        .map(|p| qt::string_of(p.1, "?text@QAbstractButton@@QEBA?AVQString@@XZ"))
        .collect()
}

/// The box's push buttons, from its QDialogButtonBox (where a QMessageBox keeps its buttons
/// too): each one's StandardButton, the button, and whether it is the default. A
/// RESTRICTED_RuiDialog's named buttons go in the box's Windows layout order, by role, as
/// `1 << index`. Custom message boxes use one-based positions in that same order.
pub(crate) fn pushes(w: usize) -> Result<Vec<Push>, String> {
    Ok(controls(w)?.0)
}

type Controls = (Vec<Push>, Option<u32>, Vec<u8>);

fn controls(w: usize) -> Result<Controls, String> {
    let w5 = "Qt5Widgets.dll";
    let standard: unsafe extern "C" fn(usize, usize) -> u32 = qt::bind_dyn(
        w5,
        "?standardButton@QDialogButtonBox@@QEBA?AW4StandardButton@1@PEAVQAbstractButton@@@Z",
    )?;
    let role: unsafe extern "C" fn(usize, usize) -> i32 = qt::bind_dyn(
        w5,
        "?buttonRole@QDialogButtonBox@@QEBA?AW4ButtonRole@1@PEAVQAbstractButton@@@Z",
    )?;
    let is_default: unsafe extern "C" fn(usize) -> bool =
        qt::bind_dyn(w5, "?isDefault@QPushButton@@QEBA_NXZ")?;
    let bar = *qt::children(w, "QDialogButtonBox", None)?
        .first()
        .ok_or("no QDialogButtonBox")?;
    let buttons = qt::children(bar, "QPushButton", None)?;
    // FileSyncStudioDependence (0x7f40530, 0x7f406c0) adds translated and user-named
    // actions by role and compares clickedButton() by identity, not by StandardButton.
    // PopupMessageBox::addButton (0x7523740) also takes arbitrary text and a role.
    // Keep the host's own StandardButton codes when every caption maps to one.
    let popup = qt::inherits(w, POPUP);
    let rui = qt::inherits(w, RUI);
    let message = qt::inherits(w, c"QMessageBox");
    let mut pushes = Vec::with_capacity(buttons.len());
    for &b in &buttons {
        // SAFETY: const members of live buttons of a live button box.
        let (mut code, is) = unsafe { (standard(bar, b), is_default(b)) };
        if code == 0 && !message && !rui {
            code = own(b, popup)?;
        }
        pushes.push((code, b, is));
    }
    if rui || pushes.iter().any(|p| p.0 == 0) {
        // QDialogButtonBox's WinLayout rank of each ButtonRole: Reset, Yes, Accept,
        // Destructive, No, Action, Reject, Apply, Help.
        const RANK: [u8; 9] = [2, 6, 3, 5, 8, 1, 4, 0, 7];
        let mut named: Vec<_> = (pushes.into_iter())
            // SAFETY: const members of live buttons of a live button box.
            .map(|(_, b, is)| unsafe { (role(bar, b), b, is) })
            .collect();
        named.sort_by_key(|n| RANK.get(n.0 as usize).copied());
        let escape = if popup {
            // Plain QDialog::reject (0x7522c30), never click Continue on Escape.
            Some(0)
        } else if message {
            let explicit: extern "C" fn(usize) -> usize =
                qt::bind_dyn(w5, "?escapeButton@QMessageBox@@QEBAPEAVQAbstractButton@@XZ")?;
            let escape = explicit(w);
            // QMessageBoxPrivate::detectEscapeButton: explicit, Cancel, sole button,
            // then a unique RejectRole or NoRole.
            let unique = |role| {
                let mut it = named.iter().enumerate().filter(|(_, b)| b.0 == role);
                let (i, _) = it.next()?;
                it.next().is_none().then_some(i)
            };
            let i = named
                .iter()
                .position(|p| p.1 == escape)
                .or_else(|| {
                    named
                        .iter()
                        .position(|p| unsafe { standard(bar, p.1) == 0x400000 })
                })
                .or_else(|| (named.len() == 1).then_some(0))
                .or_else(|| unique(1))
                .or_else(|| unique(6));
            Some(i.map_or(0, |i| i as u32 + 1))
        } else {
            None
        };
        let roles = if message {
            named.iter().map(|n| n.0 as u8).collect()
        } else {
            Vec::new()
        };
        let pushes = named
            .into_iter()
            .enumerate()
            .map(|(i, (_, b, is))| (if rui { 1 << i } else { i as u32 + 1 }, b, is))
            .collect();
        return Ok((pushes, escape, roles));
    }
    Ok((pushes, None, Vec::new()))
}

/// The box's StandardButtons, the default one and its check box, if any.
fn buttons(w: usize, pushes: &[Push]) -> Result<(u32, u32, Option<bool>), String> {
    let checked: unsafe extern "C" fn(usize) -> bool =
        qt::bind_dyn("Qt5Widgets.dll", "?isChecked@QAbstractButton@@QEBA_NXZ")?;
    let check = qt::children(w, "QCheckBox", None)?.first().map(|&c| {
        // SAFETY: a live check box of the live box.
        unsafe { checked(c) }
    });
    Ok((
        pushes.iter().fold(0, |all, p| all | p.0),
        pushes.iter().find(|p| p.2).map_or(0, |p| p.0),
        check,
    ))
}

/// The label Studio assigns to a custom button created from a StandardButton.
pub fn button_text(code: u32) -> Option<String> {
    let f = TEXT.load(Relaxed);
    (f != 0).then(|| qt::string_for(f, code).ok())?
}

/// One of RbxQt::DEPRECATED_PopupMessageBox's own push buttons, which its button box does not
/// know as standard: the StandardButton whose text, as the host labels them, it carries.
fn own(b: usize, popup: bool) -> Result<u32, String> {
    let text = qt::string_of(b, "?text@QAbstractButton@@QEBA?AVQString@@XZ")?;
    (0..18)
        .map(|i| 0x400 << i)
        .find(|&code| button_text(code).is_some_and(|t| t == text))
        .or_else(|| popup.then_some(0))
        .ok_or_else(|| format!("a button the shell does not draw: {text:?}"))
}

impl Shown {
    fn message(&self) -> Message<'_> {
        Message::MessageBox {
            icon: self.icon,
            title: &self.title,
            // The box of a failed save has only its title, small above the picture.
            text: if self.text.is_empty() {
                &self.title
            } else {
                &self.text
            },
            buttons: self.buttons,
            default: self.default,
            popup: self.popup,
            custom_escape: self.custom_escape,
            custom_roles: &self.custom_roles,
            details: &self.details,
            check: self.check,
            labels: self
                .labels
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .into(),
        }
    }

    /// "Low System Resources" (Continue, Close), asked before a place opens when the open Studio
    /// windows, counted at 2 GB each, need more than the PC's memory. Renium takes far less and
    /// goes on without asking. Only the link is the same in every language; the refusal of a
    /// window too many has it as well, but only one button, and is shown.
    fn low_spec(&self) -> bool {
        self.popup && self.labels.len() == 2 && self.details.contains("/studio/setup")
    }

    fn trace(&self) -> String {
        format!(
            "message box: {} icon {} {:?} {:?} details {:?} buttons {:#x} default {:#x} check {:?} labels {:?}",
            self.class,
            self.icon,
            self.title,
            self.text,
            self.details,
            self.buttons,
            self.default,
            self.check,
            self.labels
        )
    }
}

/// Ask the frontend for `b`; the engine does not show the box.
fn ask(w: usize, b: &Shown) -> Result<(), String> {
    let tracked = qt::track(w)?;
    if b.low_spec() {
        line(format_args!("{} answered with Continue", b.trace()));
        return qt::on_main(move || {
            if let Some(Err(e)) = tracked.live().map(|w| click(w, CONTINUE)) {
                line(format_args!("the engine's low resources box stays: {e}"));
            }
        });
    }
    // "Studio will close automatically when complete": the shell says itself what a close waits
    // for, and the engine ends this box only with its place.
    if b.labels.is_empty() && qt::awaits(false) {
        line(format_args!("{} left out", b.trace()));
        return Ok(());
    }
    line(format_args!("{} shown", b.trace()));
    let number = number();
    let asked = Asked::Shown(tracked, b.trace());
    SHOWN.lock().unwrap().push((number, asked));
    crate::luau::box_shown();
    // TestModeModifiedScriptSavePreferenceController (0x16b40b0) asks Yes, No, Always Save.
    // Closing this popup cancels Stop, so headless needs a choice even without a default.
    let keep = c"Studio.App.ScriptSetting.KeepTheseChanges";
    if b.popup
        && b.custom_escape.is_some()
        && b.labels.len() == 3
        && qt::tr(qt::meta(w), keep.as_ptr(), None).is_ok_and(|text| text == b.text)
    {
        *KEEP.lock().unwrap() = Some(qt::track(w)?);
        if crate::headless::no_shell() {
            crate::luau::reply(number, Message::KeepScriptChanges);
            return Ok(());
        }
    }
    let local = qt::object_name(w)? == "LocalFileSaveError";
    let saving = local && crate::worker::saving();
    // Play can report a failed recovery copy just before its own refusal.
    // If the box already says why, deliver it before the next request.
    if !local || (!saving && !b.text.is_empty()) {
        crate::luau::reply(number, b.message());
        return Ok(());
    }
    let mut b = b.clone();
    let folder = crate::fs::autosaves().map(|f| f.join("_").to_string_lossy().into_owned());
    let autosave = folder.and_then(|f| crate::worker::obstacle(&f));
    std::thread::spawn(move || {
        // The error in Output may come after the box.
        let start = std::time::Instant::now();
        let rest = || std::time::Duration::from_millis(300).saturating_sub(start.elapsed());
        let said = || WHY.lock().unwrap().1.clone();
        while saving && said().is_empty() && !rest().is_zero() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // Studio's autosave came while the place itself is being written, and was refused.
        // A recovered place may be the one that is saved.
        let text = said();
        if saving && text.contains("_AutoRecovery_") && crate::worker::save_error(&text).is_none() {
            why(None);
            let _ = answer(number, b.default);
            return;
        }
        if saving {
            crate::worker::save_failed();
        }
        std::thread::sleep(rest());
        let (disk, output) = why(autosave);
        // Only the box of a refused lock has a text, which blames another Studio.
        if disk.is_some() || b.text.is_empty() {
            b.text.clear();
            b.details.push_str(&disk.unwrap_or(output));
        }
        crate::luau::reply(number, b.message());
    });
    Ok(())
}

/// `autosave`: what keeps the disk from taking Studio's own recovery files.
fn why(autosave: Option<String>) -> (Option<String>, String) {
    let (disk, output) = std::mem::take(&mut *WHY.lock().unwrap());
    let autosave = autosave.filter(|_| output.contains("_AutoRecovery_"));
    (disk.or(autosave), output)
}

pub fn save_blocked(disk: Option<String>) {
    let mut why = WHY.lock().unwrap();
    why.0 = disk.or(why.0.take());
}

/// Studio did not get the file's lock and says so in Output only, which may be closed.
pub fn save_refused() {
    let _ = qt::on_main(|| {
        let title = "Save File Failure";
        let (disk, output) = why(None);
        let ok = standard_captions(0x400).concat();
        waited(Message::MessageBox {
            icon: 2,
            title,
            text: title,
            buttons: 0x400,
            default: 0x400,
            popup: true,
            custom_escape: None,
            custom_roles: &[],
            details: &disk.unwrap_or(output),
            check: None,
            labels: vec![&*ok].into(),
        });
    });
}

/// An error in Output: the reason for a failed save, if it names the place or the file Studio
/// writes before it replaces the place (0x1cade20).
pub fn save_error(text: &str) {
    let place = crate::luau::document_path().unwrap_or_default();
    let name = std::path::Path::new(&place).file_name();
    let saved = crate::worker::save_error(text);
    save_blocked(saved.as_deref().and_then(crate::worker::obstacle));
    if saved.is_some()
        || text.contains("_Saving_")
        || text.contains("_AutoRecovery_")
        || name.is_some_and(|n| text.contains(&*n.to_string_lossy()))
    {
        text.clone_into(&mut WHY.lock().unwrap().1);
    }
}

pub fn save_begins() {
    *WHY.lock().unwrap() = Default::default();
}

/// `QDialog::exec` of the host. Main thread.
unsafe extern "C-unwind" fn exec(dialog: *mut c_void) -> i32 {
    let _ours = crate::trace::Ours;
    let w = dialog as usize;
    let why = match read(w) {
        Some(Ok(b)) => match asked(w, &b) {
            Ok(result) => return result,
            Err(e) => e,
        },
        Some(Err(e)) => e,
        // SAFETY: the genuine export, saved when the slot was redirected.
        None if qt::inherits(w, c"QFileDialog") => unsafe {
            return std::mem::transmute::<usize, unsafe extern "C-unwind" fn(*mut c_void) -> i32>(
                EXEC.load(Relaxed),
            )(dialog);
        },
        None if qt::inherits(w, c"CommitScriptsDialog") => match commit(w) {
            Ok(result) => return result,
            Err(e) => e,
        },
        None => "the shell does not draw it".into(),
    };
    let class = qt::class_name(w).unwrap_or_default();
    let why = reason(w, why);
    let title = qt::window_title(w).unwrap_or_default();
    // SAFETY: a live QDialog; `reject` is its slot 49 (QDialog's open, exec, done, accept,
    // reject follow QWidget's virtuals), so a subclass's own reject runs.
    unsafe {
        let reject: unsafe extern "C-unwind" fn(usize) =
            std::mem::transmute(*(*(w as *const *const usize)).add(49));
        reject(w);
    }
    // A rejected dialog's result is QDialog::Rejected, which exec returns.
    line(format_args!(
        "dialog: {class} {title:?} rejected, exec 0: {why}"
    ));
    0
}

/// "Commit Scripts" (0x67b3f60): the frontend knows the drafts, and the engine takes the message
/// from the window's field when `exec` returns that it was accepted.
fn commit(w: usize) -> Result<i32, String> {
    let set: unsafe extern "C" fn(usize, *const c_void) = qt::bind_dyn(
        "Qt5Widgets.dll",
        "?setPlainText@QPlainTextEdit@@QEAAXAEBVQString@@@Z",
    )?;
    let fields = qt::children(w, "QPlainTextEdit", None)?;
    let &field = fields.first().ok_or("no field for the message")?;
    let caption = |key: &core::ffi::CStr| qt::tr(qt::meta(w), key.as_ptr(), None);
    let captions = [
        qt::window_title(w)?,
        caption(c"Studio.App.CommitScriptsDialog.ScriptSectionHeader")?,
        caption(c"Studio.App.CommitScriptsDialog.CommitMessagePlaceHolderText")?,
        caption(c"Studio.App.CommitScriptsDialog.CommitButtonText")?,
        standard_captions(CANCEL).concat(),
    ];
    let tracked = qt::track(w)?;
    let captions = captions.each_ref().map(|c| &**c);
    let answer = wait(fresh(), Message::CommitScripts(captions));
    let message = answer
        .strip_prefix('\n')
        .filter(|_| tracked.live().is_some());
    line(format_args!("commit scripts: {}", message.is_some()));
    if let Some(message) = message {
        // SAFETY: a slot of the live dialog's own field.
        qt::with_string(message, |text| unsafe { set(field, text) })?;
    }
    Ok(message.is_some().into())
}

/// An exec'd box: the frontend's answer clicks its button, and exec returns what Qt's own
/// exec would after that click.
fn asked(w: usize, b: &Shown) -> Result<i32, String> {
    let result: unsafe extern "C" fn(usize) -> i32 =
        qt::bind_dyn("Qt5Widgets.dll", "?result@QDialog@@QEBAHXZ")?;
    let tracked = qt::track(w)?;
    let answer = if b.low_spec() {
        CONTINUE
    } else {
        waited(b.message())
    };
    let (outcome, result) = match tracked.live() {
        // SAFETY: a const member of the live dialog.
        Some(w) => match click(w, answer) {
            Ok(()) => (
                "clicked".into(),
                tracked.live().map_or(0, |w| unsafe { result(w) }),
            ),
            Err(e) => (e, 0),
        },
        None => ("the box is gone".into(), 0),
    };
    line(format_args!(
        "{} answer {answer:#x}: {outcome}, exec {result}",
        b.trace()
    ));
    Ok(result)
}

/// Whether the engine asks the user something.
pub fn asks() -> bool {
    !SHOWN.lock().unwrap().is_empty()
}

/// Whether Stop waits for the answer about script changes. Main thread.
pub fn stop_waits() -> bool {
    let asked = KEEP.lock().unwrap();
    asked.as_ref().is_some_and(|w| w.live().is_some())
}

/// `MessageBoxResult`: the answer to the box of this `number`, or to the newest one that the window
/// shows.
pub fn answer(number: u64, answer: u32) -> Result<(), String> {
    let number = if crate::headless::no_shell() {
        number
    } else {
        0
    };
    let asked = {
        let mut shown = SHOWN.lock().unwrap();
        let at = shown.iter().rposition(|s| s.0 == number);
        at.map(|at| shown.remove(at).1)
    };
    let (tracked, trace) = match asked {
        Some(Asked::Shown(tracked, trace)) => (tracked, trace),
        Some(Asked::Waited) => {
            return crate::file_dialog::answer(number, &answer.to_string());
        }
        Some(asked @ Asked::Native(_)) => {
            let yes = answer == YES || answer == 1;
            end_native(&asked, if yes { IDYES } else { IDNO });
            return Ok(());
        }
        None => {
            line(format_args!("message box answer {answer:#x}: no box asked"));
            if crate::headless::no_shell() {
                return Err("the question is no longer open".into());
            }
            return Ok(());
        }
    };
    let sent = qt::on_main(move || {
        let live = tracked.live();
        KEEP.lock().unwrap().take_if(|w| w.live() == live);
        let outcome = match live {
            Some(w) => click(w, answer).map_or_else(|e| e, |()| "clicked".into()),
            None => "the box is gone".into(),
        };
        line(format_args!("{trace} answer {answer:#x}: {outcome}"));
        crate::luau::box_answered(answer & RETRY != 0);
    });
    if let Err(e) = sent {
        line(format_args!("message box answer {answer:#x} lost: {e}"));
        if crate::headless::no_shell() {
            return Err(e);
        }
    }
    Ok(())
}

/// Set the check box as the frontend left it, then click the answering button; Escape or the
/// title bar's close (no button) closes the box, as Studio's own would.
fn click(w: usize, answer: u32) -> Result<(), String> {
    let w5 = "Qt5Widgets.dll";
    let press: unsafe extern "C-unwind" fn(usize) =
        qt::bind_dyn(w5, "?click@QAbstractButton@@QEAAXXZ")?;
    let set_checked: unsafe extern "C-unwind" fn(usize, bool) =
        qt::bind_dyn(w5, "?setChecked@QAbstractButton@@QEAAX_N@Z")?;
    let close: unsafe extern "C-unwind" fn(usize) -> bool =
        qt::bind_dyn(w5, "?close@QWidget@@QEAA_NXZ")?;
    if let Some(&c) = qt::children(w, "QCheckBox", None)?.first() {
        // SAFETY: a live check box of the live box.
        unsafe { set_checked(c, answer & MESSAGE_BOX_CHECKED != 0) };
    }
    let code = answer & !MESSAGE_BOX_CHECKED;
    // SAFETY: live widgets on the main thread.
    unsafe {
        match pushes(w)?.iter().find(|p| p.0 == code) {
            Some(p) => press(p.1),
            None => {
                close(w);
            }
        }
    }
    Ok(())
}
