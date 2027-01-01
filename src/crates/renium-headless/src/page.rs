//! Roblox's own sign-in page in Microsoft's WebView2, which nobody sees. It has a code for another
//! device also where Studio offers none. The program presses the page's button for the code and
//! reads the code; everything else stays between the page and Roblox.
use std::cell::RefCell;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc::channel;
use std::thread::JoinHandle;
use std::time::Duration;
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::Win32::Foundation::{E_FAIL, HANDLE, LPARAM, RECT, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Threading::GetThreadId;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR};

/// How long to give the page for a first code when the terminal input has closed.
pub const FIRST_CODE: Duration = Duration::from_secs(40);

/// The code, once it is there. Until then it presses the button for it, which one of the page's
/// two layouts keeps behind another.
const CODE: &str = r"(() => {
    const find = s => document.querySelector(s);
    const code = find('[data-testid=cross-device-login-code]');
    if (code) return code.textContent;
    const button = find('#cross-device-login-button') || find('#other-sign-in-options-button');
    if (button && !(Date.now() - button.pressed < 5000)) {
        button.pressed = Date.now();
        button.click();
    }
    return '';
})()";

pub enum Shown {
    Code(String),
    /// The link with which the page hands the sign-in to Studio.
    Answer(String),
}

/// Open until it is dropped.
pub struct Page(JoinHandle<()>);

impl Page {
    pub fn open(url: String, tell: impl Fn(Shown) + Clone + Send + 'static) -> Self {
        Self(std::thread::spawn(move || {
            let name = format!("renium-sign-in-{}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            // The browser instructions are already on screen even if WebView2 cannot open here.
            let _ = show(&url, &folder, tell);
            // The browser's processes end some moments after the page.
            for _ in 0..40 {
                if !folder.exists() || std::fs::remove_dir_all(&folder).is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }))
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        // SAFETY: the join handle owns the thread throughout this call.
        let thread = unsafe { GetThreadId(HANDLE(self.0.as_raw_handle())) };
        let end = std::time::Instant::now() + Duration::from_secs(10);
        while thread != 0 && !self.0.is_finished() && std::time::Instant::now() < end {
            // SAFETY: a message without pointers.
            let _ = unsafe { PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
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

fn show(url: &str, folder: &Path, tell: impl Fn(Shown) + Clone + 'static) -> Result<()> {
    // SAFETY: COM calls on this thread, whose messages are dispatched until the end.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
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
        let environment: ICoreWebView2Environment10 = wait_with_pump(rx)??.cast()?;
        let options = environment.CreateCoreWebView2ControllerOptions()?;
        options.SetIsInPrivateModeEnabled(true)?;
        let (tx, rx) = channel();
        environment.CreateCoreWebView2ControllerWithOptions(
            HWND_MESSAGE,
            &options,
            &CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |done, value| {
                let _ = tx.send(done.and(value.ok_or(E_FAIL.into())));
                Ok(())
            })),
        )?;
        let controller = wait_with_pump(rx)??;
        controller.SetBounds(RECT {
            left: 0,
            top: 0,
            right: 1000,
            bottom: 1000,
        })?;
        let page = controller.CoreWebView2()?;
        let answer = tell.clone();
        page.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                let args = args.ok_or(E_FAIL)?;
                let mut url = PWSTR::null();
                args.Uri(&mut url)?;
                let url = take_pwstr(url);
                if url.starts_with("roblox-studio-auth:") {
                    args.SetCancel(true)?;
                    answer(Shown::Answer(url));
                    PostQuitMessage(0);
                }
                Ok(())
            })),
            &mut 0,
        )?;
        let url = HSTRING::from(url);
        page.Navigate(&url)?;
        let mut started = std::time::Instant::now();
        let mut retry = Duration::from_secs(10);
        SetTimer(None, 0, 500, None);
        let (last, mut message) = (Rc::new(RefCell::new(String::new())), MSG::default());
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            if message.message != WM_TIMER || !message.hwnd.is_invalid() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
                continue;
            }
            // A failed load can leave the page blank or without a button.
            // Never reload while someone might be entering a code.
            if last.borrow().is_empty() && started.elapsed() >= retry {
                page.Navigate(&url)?;
                started = std::time::Instant::now();
                retry *= 2;
            }
            let (tell, last) = (tell.clone(), last.clone());
            page.ExecuteScript(
                &HSTRING::from(CODE),
                &ExecuteScriptCompletedHandler::create(Box::new(move |_, code| {
                    let code = serde_json::from_str::<String>(&code).unwrap_or_default();
                    if !code.is_empty() && last.replace(code.clone()) != code {
                        tell(Shown::Code(code));
                    }
                    Ok(())
                })),
            )?;
        }
        controller.Close()?;
    }
    Ok(())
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
        let page = Page::open("https://www.roblox.com/login".into(), move |shown| {
            if let Shown::Code(code) = shown {
                let _ = tx.send(code);
            }
        });
        let started = std::time::Instant::now();
        let code = rx.recv_timeout(FIRST_CODE).unwrap();
        println!("a code of {} after {:?}", code.len(), started.elapsed());
        drop(page);
        println!("closed after {:?}", started.elapsed());
        assert_eq!(code.len(), 6);
    }
}
