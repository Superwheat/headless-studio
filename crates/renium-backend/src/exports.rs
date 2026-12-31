//! The WebView2 loader contract. Every entry point fails with `E_FAIL` and clears its
//! documented out parameter, so no browser process can start.
use core::ffi::c_void;

pub const E_FAIL: i32 = 0x8000_4005_u32 as i32;

/// # Safety
/// `result` is null or valid for one `i32` write.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn CompareBrowserVersions(
    _version1: *const u16,
    _version2: *const u16,
    result: *mut i32,
) -> i32 {
    if !result.is_null() {
        // SAFETY: caller contract.
        unsafe { result.write(0) };
    }
    crate::trace::line(format_args!("WebView2 CompareBrowserVersions -> E_FAIL"));
    E_FAIL
}

/// # Safety
/// No argument is dereferenced.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn CreateCoreWebView2EnvironmentWithOptions(
    _browser_folder: *const u16,
    _user_data_folder: *const u16,
    _options: *mut c_void,
    _handler: *mut c_void,
) -> i32 {
    crate::trace::line(format_args!(
        "WebView2 CreateCoreWebView2EnvironmentWithOptions -> E_FAIL"
    ));
    E_FAIL
}

/// # Safety
/// `version` is null or valid for one pointer write.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetAvailableCoreWebView2BrowserVersionString(
    _browser_folder: *const u16,
    version: *mut *mut u16,
) -> i32 {
    if !version.is_null() {
        // SAFETY: caller contract.
        unsafe { version.write(core::ptr::null_mut()) };
    }
    crate::trace::line(format_args!(
        "WebView2 GetAvailableCoreWebView2BrowserVersionString -> E_FAIL"
    ));
    E_FAIL
}
