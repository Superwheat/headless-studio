//! The engine's `QFileDialog` statics (LocalizationService's CSV prompts, the Explorer's CSV
//! actions and every other engine file prompt) would open a native dialog on the hidden
//! engine window. Each asks the frontend for the same dialog instead (mode, caption, start
//! path and Qt filter string) and waits in a nested event loop, as the modal dialog does.
use crate::{luau, qt, trace::line};
use core::ffi::c_void;
use renium_ipc::Message;
use std::sync::{Mutex, OnceLock};

/// The prompts being answered, the newest last.
static WAIT: Mutex<Vec<Prompt>> = Mutex::new(Vec::new());

struct Prompt {
    event_loop: usize,
    number: u64,
    /// From the frontend.
    answer: Option<String>,
}

struct Qt {
    visible: unsafe extern "C" fn(usize, bool),
    selected: unsafe extern "C" fn(usize, *mut c_void) -> *mut c_void,
    done: unsafe extern "C-unwind" fn(usize, i32),
    from_utf8: unsafe extern "C" fn(*mut c_void, *const u8, i32) -> *mut c_void,
    split: unsafe extern "C" fn(*const c_void, *mut c_void, u16, i32, i32) -> *mut c_void,
    loop_new: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void,
    loop_exec: unsafe extern "C" fn(*mut c_void, i32) -> i32,
    loop_exit: unsafe extern "C" fn(*mut c_void, i32),
    loop_drop: unsafe extern "C" fn(*mut c_void),
    free: unsafe extern "C" fn(*mut c_void),
}

fn bindings() -> &'static Qt {
    static QT: OnceLock<Qt> = OnceLock::new();
    QT.get_or_init(|| {
        let c = "Qt5Core.dll";
        let bind = || -> Result<Qt, String> {
            Ok(Qt {
                visible: qt::bind_dyn("Qt5Widgets.dll", VISIBLE)?,
                selected: qt::bind_dyn("Qt5Widgets.dll", SELECTED)?,
                done: qt::bind_dyn("Qt5Widgets.dll", "?done@QFileDialog@@MEAAXH@Z")?,
                from_utf8: qt::bind_dyn(c, "?fromUtf8@QString@@SA?AV1@PEBDH@Z")?,
                split: qt::bind_dyn(
                    c,
                    "?split@QString@@QEBA?AVQStringList@@VQChar@@W4SplitBehavior@1@W4CaseSensitivity@Qt@@@Z",
                )?,
                loop_new: qt::bind_dyn(c, "??0QEventLoop@@QEAA@PEAVQObject@@@Z")?,
                loop_exec: qt::bind_dyn(
                    c,
                    "?exec@QEventLoop@@QEAAHV?$QFlags@W4ProcessEventsFlag@QEventLoop@@@@@Z",
                )?,
                loop_exit: qt::bind_dyn(c, "?exit@QEventLoop@@QEAAXH@Z")?,
                loop_drop: qt::bind_dyn(c, "??1QEventLoop@@UEAA@XZ")?,
                free: qt::bind_dyn("ucrtbase.dll", "free")?,
            })
        };
        bind().unwrap_or_else(|e| crate::trace::fault(crate::fault::IMPORT, &e))
    })
}

/// Redirect the host's `QFileDialog` statics.
///
/// # Safety
/// `module` is a mapped image with bound imports.
pub unsafe fn consider(module: *const u8, path: &str) {
    if !crate::is_host_path(path) {
        return;
    }
    let instances = [
        (VISIBLE.to_owned(), visible as *const () as usize),
        (SELECTED.to_owned(), selected as *const () as usize),
    ];
    let options = "V?$QFlags@W4Option@QFileDialog@@@@@Z";
    for (symbol, hook) in [
        (
            format!(
                "?getExistingDirectory@QFileDialog@@SA?AVQString@@PEAVQWidget@@AEBV2@1{options}"
            ),
            folder as *const () as usize,
        ),
        (
            format!(
                "?getOpenFileName@QFileDialog@@SA?AVQString@@PEAVQWidget@@AEBV2@11PEAV2@{options}"
            ),
            open_file as *const () as usize,
        ),
        (
            format!(
                "?getOpenFileNames@QFileDialog@@SA?AVQStringList@@PEAVQWidget@@AEBVQString@@11PEAV4@{options}"
            ),
            open_files as *const () as usize,
        ),
        (
            format!(
                "?getSaveFileName@QFileDialog@@SA?AVQString@@PEAVQWidget@@AEBV2@11PEAV2@{options}"
            ),
            save_file as *const () as usize,
        ),
    ]
    .into_iter()
    .chain(instances.into_iter().filter(|_| crate::headless::no_shell()))
    {
        // SAFETY: caller contract; each hook matches its export's signature.
        if let Err(e) = unsafe { crate::iat::redirect(module, "Qt5Widgets.dll", &symbol, hook) } {
            crate::trace::fault(crate::fault::IMPORT, &format!("{path}: {e}"));
        }
    }
}

const VISIBLE: &str = "?setVisible@QFileDialog@@UEAAX_N@Z";
const SELECTED: &str = "?selectedFiles@QFileDialog@@QEBA?AVQStringList@@XZ";

thread_local! {
    // The importer reads selectedFiles in finished. File permissions read it after show returns.
    static CHOICES: std::cell::RefCell<Vec<(qt::Tracked, String)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The 3D importer and file permissions open a QFileDialog instance. The latter destroys
/// its dialog on return, so finish it while it still lives.
unsafe extern "C-unwind" fn visible(dialog: usize, show: bool) {
    let _ours = crate::trace::Ours;
    if !show {
        // SAFETY: the original Qt export and the caller's live dialog.
        return unsafe { (bindings().visible)(dialog, false) };
    }
    let reply = || -> Result<(), String> {
        let tracked = qt::track(dialog)?;
        let caption = &qt::window_title(dialog)?;
        let paths = wait(
            crate::message_box::fresh(),
            Message::FileDialog {
                mode: 1,
                caption,
                dir: "",
                filter: "",
            },
        );
        if let Some(dialog) = tracked.live() {
            let accepted = !paths.is_empty();
            CHOICES.with_borrow_mut(|answers| {
                answers.retain(|(q, _)| q.live().is_some_and(|w| w != dialog));
                answers.push((tracked, paths.replace('\\', "/")));
            });
            // SAFETY: a live QFileDialog on the main thread. done emits finished.
            unsafe { (bindings().done)(dialog, i32::from(accepted)) };
        }
        Ok(())
    };
    if let Err(e) = reply() {
        line(format_args!("file dialog: {e}"));
    }
}

unsafe extern "C" fn selected(dialog: usize, ret: *mut c_void) -> *mut c_void {
    CHOICES.with_borrow(|answers| {
        if let Some((_, paths)) = answers.iter().find(|(q, _)| q.is(dialog)) {
            list(ret, paths)
        } else {
            // SAFETY: the original Qt export with its dialog and hidden return slot.
            unsafe { (bindings().selected)(dialog, ret) }
        }
    })
}

/// Ask the frontend, then wait for `answer`. `mode`: 0 folder, 1 file, 2 files, 3 save.
fn ask(mode: u8, caption: *const c_void, dir: *const c_void, filter: *const c_void) -> String {
    // SAFETY: the engine passes live `const QString&` arguments.
    let text = |s: *const c_void| unsafe { qt::borrowed(s) };
    let (caption, dir) = (text(caption), text(dir));
    let filter = if filter.is_null() {
        String::new()
    } else {
        text(filter)
    };
    line(format_args!("file dialog: {mode} {caption:?}"));
    let place = mode == 3 && crate::worker::save_asks(&filter);
    let known = crate::worker::recovery().map(str::to_owned);
    let known = known.or_else(|| place.then(crate::worker::save_chosen).flatten());
    let mut paths = known.unwrap_or_else(|| {
        wait(
            crate::message_box::fresh(),
            Message::FileDialog {
                mode,
                caption: &caption,
                dir: &dir,
                filter: &filter,
            },
        )
    });
    if place {
        // Studio's own rule (0x73cccb0), so that the file waited for is the one it writes.
        let lower = paths.to_ascii_lowercase();
        if !(paths.is_empty() || lower.ends_with(".rbxl") || lower.ends_with(".rbxlx")) {
            paths.push_str(".rbxl");
        }
        crate::worker::save_asked(&mut paths);
    }
    // QFileDialog returns paths with `/` separators.
    paths.replace('\\', "/")
}

/// Send `message` to the frontend and wait in a nested event loop, as a modal dialog does,
/// until `answer` resumes it with the frontend's answer to this `number`.
pub fn wait(number: u64, message: Message) -> String {
    let q = bindings();
    let Ok(wait) = qt::malloc(64) else {
        return String::new();
    };
    // SAFETY: a QEventLoop (a QObject) constructed in place and destroyed below.
    unsafe {
        std::ptr::write_bytes(wait as *mut u8, 0, 64);
        (q.loop_new)(wait, std::ptr::null_mut());
    }
    // A prompt asked while another waits nests in it, and returns first.
    WAIT.lock().unwrap().push(Prompt {
        event_loop: wait as usize,
        number,
        answer: None,
    });
    luau::reply(number, message);
    // SAFETY: as above; the loop ends at `answer`.
    unsafe { (q.loop_exec)(wait, 0) };
    let answer = {
        let mut waiting = WAIT.lock().unwrap();
        // Not always the newest: Studio's tasks take turns on this thread, each with its own stack.
        let own = waiting.iter().position(|w| w.event_loop == wait as usize);
        waiting.remove(own.unwrap()).answer
    };
    // SAFETY: the loop has returned; destroyed, then freed by the runtime that allocated it.
    unsafe {
        (q.loop_drop)(wait);
        (q.free)(wait);
    }
    answer.unwrap_or_default()
}

/// `FileDialogResult` and `MessageBoxResult`: resume the prompt of this `number` with the frontend's
/// answer, newline-separated paths or a StandardButton. Another prompt can have come since.
pub fn answer(number: u64, text: &str) -> Result<(), String> {
    let text = text.to_owned();
    qt::on_main(move || {
        let mut waiting = WAIT.lock().unwrap();
        let open = |w: &&mut Prompt| w.number == number && w.answer.is_none();
        let Some(wait) = waiting.iter_mut().rev().find(open) else {
            return;
        };
        wait.answer = Some(text);
        let event_loop = wait.event_loop as *mut c_void;
        drop(waiting);
        // SAFETY: the prompt's event loop is running.
        unsafe { (bindings().loop_exit)(event_loop, 0) };
        // It returns after the menus that a plugin has opened since.
        crate::plugins::leave_menus();
    })
}

/// Whether a prompt that has its answer waits for what began after it.
pub fn answered() -> bool {
    WAIT.lock().unwrap().iter().any(|w| w.answer.is_some())
}

fn string(ret: *mut c_void, paths: &str) -> *mut c_void {
    let first = paths.lines().next().unwrap_or_default();
    // SAFETY: static QString::fromUtf8 into the caller's return slot.
    unsafe { (bindings().from_utf8)(ret, first.as_ptr(), first.len() as i32) }
}

unsafe extern "C" fn folder(
    ret: *mut c_void,
    _: *mut c_void,
    caption: *const c_void,
    dir: *const c_void,
    _: u32,
) -> *mut c_void {
    string(ret, &ask(0, caption, dir, std::ptr::null()))
}

unsafe extern "C" fn open_file(
    ret: *mut c_void,
    _: *mut c_void,
    caption: *const c_void,
    dir: *const c_void,
    filter: *const c_void,
    _: *mut c_void,
    _: u32,
) -> *mut c_void {
    string(ret, &ask(1, caption, dir, filter))
}

unsafe extern "C" fn open_files(
    ret: *mut c_void,
    _: *mut c_void,
    caption: *const c_void,
    dir: *const c_void,
    filter: *const c_void,
    _: *mut c_void,
    _: u32,
) -> *mut c_void {
    list(ret, &ask(2, caption, dir, filter))
}

fn list(ret: *mut c_void, paths: &str) -> *mut c_void {
    // QString::split('\n', SkipEmptyParts, CaseSensitive) builds the QStringList.
    qt::with_string(paths, |s| unsafe { (bindings().split)(s, ret, 10, 1, 1) }).unwrap_or(ret)
}

unsafe extern "C" fn save_file(
    ret: *mut c_void,
    _: *mut c_void,
    caption: *const c_void,
    dir: *const c_void,
    filter: *const c_void,
    _: *mut c_void,
    _: u32,
) -> *mut c_void {
    string(ret, &ask(3, caption, dir, filter))
}
