//! Roblox's own sign-in page. Whoever sits at the computer signs in on it: in a window with
//! Microsoft's WebView2, on Linux in their own browser. Where nobody does, WebView2 opens it unseen.
//! It has a code for another device also where Studio offers none. The program presses the page's
//! button for the code and reads the code; everything else stays between the page and Roblox.
use renium_headless::processes;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::channel;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::Win32::Foundation::{
    E_FAIL, ERROR_INVALID_WINDOW_HANDLE, HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::StationsAndDesktops::{
    GetProcessWindowStation, GetUserObjectInformationW, UOI_FLAGS, USEROBJECTFLAGS,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR, w};

/// How long to give the page for a first code when the terminal input has closed.
pub const FIRST_CODE: Duration = Duration::from_secs(40);

/// How the link begins that Roblox's page ends with.
pub const LINK: &str = "roblox-studio-auth:";

const PREFIX: &str = "renium-sign-in-";
const BROWSER: &str = "msedgewebview2.exe";

/// True for a page that has loaded, else how much of it is there.
const LOADED: &str = "location.hostname && (document.readyState === 'complete'
    || document.all.length + performance.getEntriesByType('resource').length)";

/// The code, once it is there. Until then it presses the button for it, which two of the page's
/// three layouts keep behind another. Roblox decides for each new browser which one it gets, and
/// gives 10 codes a minute to an address.
const CODE: &str = r"(() => {
    const find = s => document.querySelector(s);
    const code = find('[data-testid=cross-device-login-code]')?.textContent;
    if (code) return code;
    const quick = find('#cross-device-login-button');
    const button = quick || find('#other-sign-in-options-button')
        || find('[data-testid=login-alternative-methods] button:not([data-sso-provider])');
    const recent = at => Date.now() - at < 7000;
    if (button && !recent(button.pressed) && !recent(window.reniumPressed)) {
        button.pressed = Date.now();
        if (quick) window.reniumPressed = button.pressed;
        button.click();
    }
})()";

pub enum Shown {
    Code(String),
    /// Roblox gives this address no more for the moment.
    Limit,
    /// The link with which the page hands the sign-in to Studio.
    Answer(String),
    /// Somebody closed the window.
    Closed,
    /// Nobody can see a page here.
    Nowhere,
}

/// Open until it is dropped.
pub struct Page {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

thread_local! {
    /// What the window of this thread shows.
    static VIEW: RefCell<Option<ICoreWebView2Controller>> = const { RefCell::new(None) };
    static CLOSED: Cell<bool> = const { Cell::new(false) };
}

/// Who opens the person's browser where we run under Wine, for which there is no WebView2.
fn starter() -> Option<PathBuf> {
    let shows = |name| std::env::var_os(name).is_some_and(|screen| !screen.is_empty());
    let screen = shows("RENIUM_DISPLAY") || shows("RENIUM_WAYLAND_DISPLAY");
    std::env::var_os("RENIUM_STARTER")
        .filter(|_| screen)
        .map(PathBuf::from)
}

/// What to tell somebody at this computer. None without a screen, as over SSH and in a service.
pub fn here() -> Option<&'static str> {
    if starter().is_some() {
        return Some(
            "in your browser, which opens the page now. At the end it asks whether to open Rodium: agree.",
        );
    }
    let mut flags = USEROBJECTFLAGS::default();
    // SAFETY: the flags of our own window station, in a struct of the size it is told.
    let seen = unsafe {
        GetProcessWindowStation().is_ok_and(|station| {
            let size = size_of_val(&flags) as u32;
            let to = Some((&raw mut flags).cast());
            GetUserObjectInformationW(HANDLE(station.0), UOI_FLAGS, to, size, None).is_ok()
        })
    };
    (seen && flags.dwFlags & WSF_VISIBLE as u32 != 0 && available())
        .then_some("in the window that opens now. Rodium notices it by itself.")
}

/// What a browser's thread and the one that watches over it tell each other.
#[derive(Default)]
struct Life {
    /// Goes up four times a second.
    beats: AtomicU32,
    /// Nobody needs the browser any more.
    stop: AtomicBool,
    /// Its window is on the screen.
    seen: AtomicBool,
}

impl Page {
    /// For somebody to sign in on.
    pub fn show(url: String, tell: impl Fn(Shown) + Clone + Send + 'static) -> Self {
        let Some(starter) = starter() else {
            return Self::open(url, true, tell);
        };
        let stop = Arc::new(AtomicBool::new(false));
        let over = stop.clone();
        let thread = std::thread::spawn(move || {
            tell(match browse(&starter, &url, &over) {
                Ok(link) if link.starts_with(LINK) => Shown::Answer(link),
                _ => Shown::Nowhere,
            });
        });
        Self { stop, thread }
    }

    /// With WebView2, in a window or for its code alone.
    pub fn open(url: String, window: bool, tell: impl Fn(Shown) + Clone + Send + 'static) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let over = stop.clone();
        let thread = std::thread::spawn(move || {
            std::thread::spawn(sweep);
            let folder = std::env::temp_dir().join(format!("{PREFIX}{}", std::process::id()));
            let mut refused = false;
            for browser in 1.. {
                let life = Arc::new(Life::default());
                // This computer or its connection can be slow.
                let patience = Duration::from_secs(60.min(5 << browser.min(4)));
                let (url, own) = (url.clone(), folder.join(browser.to_string()));
                let (says, theirs) = (tell.clone(), life.clone());
                let worker = std::thread::spawn(move || {
                    // SAFETY: COM and a timer for this thread alone. The timer wakes `pump`.
                    unsafe {
                        SetTimer(None, 0, 250, None);
                        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                    }
                    let shown = show(&url, &own, window, patience, &says, &theirs);
                    if CLOSED.get() {
                        theirs.stop.store(true, Relaxed);
                        says(Shown::Closed);
                    }
                    matches!(shown, Err(Error::WindowsError(e)) if e.code() == ERROR_INVALID_WINDOW_HANDLE.to_hresult())
                });
                // Some of WebView2's calls wait for the browser without an end, a few even after it
                // has ended. Such a thread is left behind.
                let limit = patience.as_secs() * 4 + 20;
                let (mut last, mut still) = (0, 0);
                while !worker.is_finished() && still < limit + 20 {
                    std::thread::sleep(Duration::from_millis(250));
                    life.stop.fetch_or(over.load(Relaxed), Relaxed);
                    let beats = life.beats.load(Relaxed);
                    still = if beats == last { still + 1 } else { 0 };
                    last = beats;
                    if still == limit {
                        processes::end_children(BROWSER);
                    }
                }
                if life.stop.swap(true, Relaxed) {
                    break;
                }
                processes::end_children(BROWSER);
                // No desktop, as over SSH. The browser instructions are on screen.
                let refuses = worker.is_finished() && worker.join().unwrap_or(false);
                if refuses && refused || window && !life.seen.load(Relaxed) && browser == 3 {
                    if window {
                        tell(Shown::Nowhere);
                    }
                    break;
                }
                refused = refuses;
                for _ in 0..4 * browser.min(10) {
                    if !over.load(Relaxed) {
                        std::thread::sleep(Duration::from_millis(250));
                    }
                }
            }
            // The browser's processes end some moments after the page.
            for _ in 0..40 {
                if !folder.exists() || std::fs::remove_dir_all(&folder).is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        });
        Self { stop, thread }
    }
}

/// The link from the person's browser. Wine can't tell what a program outside of it prints, so the
/// starter's helper leaves it in a folder. It ends when that is gone, or this program.
fn browse(starter: &Path, url: &str, over: &AtomicBool) -> std::io::Result<String> {
    let builds = std::env::var_os("RENIUM_BUILDS").unwrap_or_default();
    let own = Path::new(&builds).parent().unwrap_or(starter);
    let ask = tempfile::Builder::new()
        .prefix(".sign-in-")
        .tempdir_in(own)?;
    std::fs::write(ask.path().join("address"), url)?;
    Command::new(starter)
        .arg("--browse")
        .arg(ask.path().file_name().unwrap())
        .stdin(Stdio::null())
        .spawn()?;
    let answer = ask.path().join("answer");
    while !answer.exists() && !over.load(Relaxed) {
        std::thread::sleep(Duration::from_millis(200));
    }
    std::fs::read_to_string(answer)
}

/// Ctrl+C leaves the browser's folder behind.
fn sweep() {
    let folders = std::fs::read_dir(std::env::temp_dir())
        .into_iter()
        .flatten();
    for folder in folders.flatten() {
        let name = folder.file_name();
        let pid = name
            .to_str()
            .and_then(|n| n.strip_prefix(PREFIX)?.parse().ok());
        if pid.is_some_and(|pid| !processes::runs(pid)) {
            let _ = std::fs::remove_dir_all(folder.path());
        }
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        let end = Instant::now() + Duration::from_secs(10);
        while !self.thread.is_finished() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Whether WebView2 is on this computer.
pub fn available() -> bool {
    let mut version = PWSTR::null();
    // SAFETY: `version` is null or a string `take_pwstr` frees.
    unsafe {
        GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut version).is_ok()
            && !take_pwstr(version).is_empty()
    }
}

/// Dispatch this thread's messages until `done` has something, for `limit` at most.
fn pump<T>(life: &Life, limit: Duration, mut done: impl FnMut() -> Option<T>) -> Result<Option<T>> {
    let end = Instant::now() + limit;
    loop {
        life.beats.fetch_add(1, Relaxed);
        if life.stop.load(Relaxed) || CLOSED.get() {
            return Err(Error::TaskCanceled);
        }
        let value = done();
        if value.is_some() || Instant::now() >= end {
            return Ok(value);
        }
        let mut message = MSG::default();
        // SAFETY: only messages retrieved on this thread.
        unsafe {
            let _ = GetMessageW(&mut message, None, 0, 0);
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

/// The window around the page, still hidden. It is as wide as the page needs, on the first screen.
fn frame() -> Result<HWND> {
    // SAFETY: a class and a window of this thread, which dispatches their messages.
    unsafe {
        // Else Windows enlarges the page's picture.
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let module = GetModuleHandleW(None)?.into();
        let class = w!("RodiumSignIn");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(hears),
            hInstance: module,
            hIcon: LoadIconW(None, IDI_APPLICATION)?,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: class,
            ..Default::default()
        });
        let style = WS_OVERLAPPEDWINDOW;
        let title = w!("Sign in to Roblox");
        let (ex, at) = (Default::default(), CW_USEDEFAULT);
        let window = CreateWindowExW(
            ex,
            class,
            title,
            style,
            at,
            at,
            0,
            0,
            None,
            None,
            Some(module),
            None,
        )?;
        let mut free = RECT::default();
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&raw mut free).cast()),
            Default::default(),
        )?;
        let scaled = |size: i32| size * GetDpiForWindow(window) as i32 / 96;
        let (width, height) = (free.right - free.left, free.bottom - free.top);
        let (w, h) = (scaled(520).min(width), scaled(780).min(height));
        let (x, y) = (free.left + (width - w) / 2, free.top + (height - h) / 2);
        SetWindowPos(window, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE)?;
        Ok(window)
    }
}

fn fit(window: HWND, view: &ICoreWebView2Controller) -> Result<()> {
    let mut inner = RECT::default();
    // SAFETY: a window and a view of this thread.
    unsafe {
        GetClientRect(window, &mut inner)?;
        Ok(view.SetBounds(inner)?)
    }
}

/// Before the other windows, also when an agent without a window of its own has started us. What
/// its program was told about its first window, often to hide it, is not for this one.
fn reveal(window: HWND) {
    let stay = SWP_NOMOVE | SWP_NOSIZE;
    // SAFETY: a window and a view of this thread.
    unsafe {
        let _ = SetWindowPos(
            window,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            stay | SWP_SHOWWINDOW,
        );
        let _ = SetWindowPos(window, Some(HWND_NOTOPMOST), 0, 0, 0, 0, stay);
        // A view that was made in a hidden window stays white until it hears this.
        if let Some(view) = VIEW.with_borrow(Clone::clone) {
            let _ = view.SetIsVisible(false);
            let _ = view.SetIsVisible(true);
        }
        if !SetForegroundWindow(window).as_bool() {
            let _ = FlashWindow(window, true);
        }
    }
}

/// The site that the page is from, as there is no address to see.
fn entitle(window: HWND, page: &ICoreWebView2) -> Result<()> {
    let mut url = PWSTR::null();
    // SAFETY: `url` is a string that `take_pwstr` frees; the window is of this thread.
    unsafe {
        page.Source(&mut url)?;
        let url = take_pwstr(url);
        let site = url.split('/').nth(2).filter(|site| !site.is_empty());
        let title = site.map_or("Sign in to Roblox".into(), |site| {
            format!("Sign in to Roblox: {site}")
        });
        Ok(SetWindowTextW(window, &HSTRING::from(title))?)
    }
}

unsafe extern "system" fn hears(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let view = VIEW.with_borrow(Clone::clone);
    // SAFETY: what Windows gives with each message, for a window and a view of this thread.
    unsafe {
        match (message, view) {
            (WM_SIZE, Some(view)) => {
                let _ = fit(window, &view);
            }
            (WM_MOVE, Some(view)) => {
                let _ = view.NotifyParentWindowPositionChanged();
            }
            (WM_SETFOCUS, Some(view)) => {
                let _ = view.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
            }
            (WM_DPICHANGED, _) => {
                let RECT {
                    left: x,
                    top: y,
                    right,
                    bottom,
                } = *(l.0 as *const RECT);
                let keep = SWP_NOZORDER | SWP_NOACTIVATE;
                let _ = SetWindowPos(window, None, x, y, right - x, bottom - y, keep);
            }
            (WM_CLOSE, _) => {
                CLOSED.set(true);
                let _ = ShowWindow(window, SW_HIDE);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(window, message, w, l)
    }
}

/// One browser, until it is of no more use. `patience` is how long a page may stand still.
fn show(
    url: &str,
    folder: &Path,
    window: bool,
    patience: Duration,
    tell: &(impl Fn(Shown) + Clone + 'static),
    life: &Arc<Life>,
) -> Result<()> {
    // SAFETY: COM calls on this thread, whose messages are dispatched until the end.
    unsafe {
        let options = CoreWebView2EnvironmentOptions::default();
        // Crash reports would hold the page's memory: send none.
        options.set_is_custom_crash_reporting_enabled(true);
        let (tx, rx) = channel();
        CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            &HSTRING::from(folder),
            &ICoreWebView2EnvironmentOptions::from(options),
            &CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |done, value| {
                let _ = tx.send(done.and(value.ok_or(E_FAIL.into())));
                Ok(())
            })),
        )?;
        let environment = pump(life, 2 * patience, || rx.try_recv().ok())?.ok_or(E_FAIL)??;
        let environment: ICoreWebView2Environment10 = environment.cast()?;
        let options = environment.CreateCoreWebView2ControllerOptions()?;
        options.SetIsInPrivateModeEnabled(true)?;
        let (tx, rx) = channel();
        let window = window.then(frame).transpose()?;
        environment.CreateCoreWebView2ControllerWithOptions(
            window.unwrap_or(HWND_MESSAGE),
            &options,
            &CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |done, value| {
                let _ = tx.send(done.and(value.ok_or(E_FAIL.into())));
                Ok(())
            })),
        )?;
        let controller = pump(life, 2 * patience, || rx.try_recv().ok())?.ok_or(E_FAIL)??;
        VIEW.set(window.map(|_| controller.clone()));
        let shown = watch(&controller, url, window, patience, tell, life);
        VIEW.set(None);
        if let Some(window) = window {
            let _ = ShowWindow(window, SW_HIDE);
        }
        if shown.is_ok() {
            // `Close` waits for a browser, also for one that hangs.
            processes::end_children(BROWSER);
        }
        let _ = controller.Close();
        shown
    }
}

fn watch(
    controller: &ICoreWebView2Controller,
    url: &str,
    window: Option<HWND>,
    mut patience: Duration,
    tell: &(impl Fn(Shown) + Clone + 'static),
    life: &Arc<Life>,
) -> Result<()> {
    // SAFETY: as in `show`.
    unsafe {
        match window {
            Some(window) => fit(window, controller)?,
            None => controller.SetBounds(RECT {
                left: 0,
                top: 0,
                right: 1000,
                bottom: 1000,
            })?,
        }
        let page = controller.CoreWebView2()?;
        let (answer, signed) = (tell.clone(), life.clone());
        page.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                let args = args.ok_or(E_FAIL)?;
                let mut url = PWSTR::null();
                args.Uri(&mut url)?;
                let url = take_pwstr(url);
                if url.starts_with(LINK) {
                    args.SetCancel(true)?;
                    if let Some(window) = window {
                        let _ = ShowWindow(window, SW_HIDE);
                    }
                    answer(Shown::Answer(url));
                    signed.stop.store(true, Relaxed);
                }
                Ok(())
            })),
            &mut 0,
        )?;
        let limit = tell.clone();
        page.cast::<ICoreWebView2_2>()?
            .add_WebResourceResponseReceived(
                &WebResourceResponseReceivedEventHandler::create(Box::new(move |_, args| {
                    let args = args.ok_or(E_FAIL)?;
                    let (mut status, mut url) = (0, PWSTR::null());
                    args.Response()?.StatusCode(&mut status)?;
                    args.Request()?.Uri(&mut url)?;
                    // The page itself or its question for a code.
                    if take_pwstr(url).contains("/login") && status == 429 {
                        limit(Shown::Limit);
                    }
                    Ok(())
                })),
                &mut 0,
            )?;
        let missed = Rc::new(Cell::new(false));
        let miss = missed.clone();
        page.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                let args = args.ok_or(E_FAIL)?;
                let (mut loaded, mut why) = (true.into(), Default::default());
                args.IsSuccess(&mut loaded)?;
                args.WebErrorStatus(&mut why)?;
                // A load that the next one replaces is cancelled.
                if !loaded.as_bool() && why != COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED {
                    miss.set(true);
                }
                Ok(())
            })),
            &mut 0,
        )?;
        let dead = Rc::new(Cell::new(false));
        let died = dead.clone();
        page.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                let mut kind = Default::default();
                args.ok_or(E_FAIL)?.ProcessFailedKind(&mut kind)?;
                died.set(
                    died.get()
                        || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED
                        || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
                );
                Ok(())
            })),
            &mut 0,
        )?;
        let script = match window {
            Some(_) => LOADED.into(),
            None => format!("{CODE} || {LOADED}"),
        };
        let (url, script) = (HSTRING::from(url), HSTRING::from(script));
        let mut last = String::new();
        // Somebody can be typing on it from then on.
        let mut ready = false;
        for load in 1.. {
            page.Navigate(&url)?;
            let (mut seen, mut since) = (Value::Null, Instant::now());
            let began = since;
            loop {
                let (tx, rx) = channel();
                page.ExecuteScript(
                    &script,
                    &ExecuteScriptCompletedHandler::create(Box::new(move |_, answer| {
                        let _ = tx.send(answer);
                        Ok(())
                    })),
                )?;
                let told = || (dead.get() || missed.get()).then(String::new);
                let answer = pump(life, patience, || rx.try_recv().ok().or_else(told))?;
                let hangs = answer.is_none();
                match serde_json::from_str(&answer.unwrap_or_default()) {
                    Ok(Value::String(code)) if !code.is_empty() && code != last => {
                        last.clone_from(&code);
                        tell(Shown::Code(code));
                    }
                    Ok(now @ (Value::Bool(_) | Value::Number(_))) if now != seen => {
                        (seen, since) = (now, Instant::now());
                    }
                    _ => {}
                }
                if let Some(window) = window {
                    ready |= seen == true;
                    let _ = entitle(window, &page);
                    let waits = !ready && !missed.get() && began.elapsed() < Duration::from_secs(2);
                    if !waits && !life.seen.swap(true, Relaxed) {
                        reveal(window);
                    }
                }
                // Its code is gone with it, so that the next browser shows a new one.
                if dead.get() {
                    return Ok(());
                }
                if missed.get() {
                    break;
                }
                // Never reload while someone might be entering a code.
                if last.is_empty() && !ready && since.elapsed() >= patience {
                    patience *= 2;
                    // Only a page that is partly there has something to keep for a second try.
                    // A whole one without a code stays so, but another browser can get another
                    // layout.
                    if hangs || load > 1 || !seen.is_number() {
                        return Ok(());
                    }
                    break;
                }
                pump(life, Duration::from_millis(500), || {
                    dead.get().then_some(())
                })?;
            }
            // No connection. A browser that somebody has signed in with goes on with its sign-in.
            if missed.take() {
                if last.is_empty() && load > 4 && window.is_none() {
                    return Ok(());
                }
                pump(life, Duration::from_secs(2 * load.min(5)), || {
                    dead.get().then_some(())
                })?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Opens Roblox's public page and makes a code nobody uses.
    #[test]
    #[ignore = "needs WebView2 and the internet"]
    fn the_page_shows_a_code() {
        assert!(available());
        let (tx, rx) = channel();
        let page = Page::open("https://www.roblox.com/login".into(), false, move |shown| {
            if let Shown::Code(code) = shown {
                let _ = tx.send(code);
            }
        });
        let started = std::time::Instant::now();
        let code = rx.recv_timeout(FIRST_CODE).unwrap();
        println!("a code of {} after {:?}", code.len(), started.elapsed());
        drop(page);
        println!("closed after {:?}", started.elapsed());
        let folder = format!("{PREFIX}{}", std::process::id());
        assert!(!std::env::temp_dir().join(folder).exists());
        assert_eq!(code.len(), 6);
    }
}
