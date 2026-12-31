//! The engine hands each line of its log to a debugger as well. Without one, Windows raises and
//! handles an exception for it and looks for a program that listens instead, 1,600 times while a
//! place opens and as often when a test starts.
use crate::iat::{Redirect, redirect};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::*};
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Diagnostics::Debug::IsDebuggerPresent;
use windows_sys::Win32::System::Memory::{FILE_MAP_WRITE, OpenFileMappingW};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;

static NARROW: AtomicUsize = AtomicUsize::new(0);
static WIDE: AtomicUsize = AtomicUsize::new(0);

/// Whether anybody reads the lines: a debugger, or a program such as DebugView, looked for once a second.
fn read() -> bool {
    /// When to look again, in ms, times two, and whether somebody listened the last time.
    static LOOK: AtomicU64 = AtomicU64::new(0);
    // SAFETY: plain queries; the section handle is closed again.
    unsafe {
        if IsDebuggerPresent() != 0 {
            return true;
        }
        let (now, last) = (GetTickCount64(), LOOK.load(Relaxed));
        if now < last >> 1 {
            return last & 1 == 1;
        }
        let there = OpenFileMappingW(FILE_MAP_WRITE, 0, windows_sys::core::w!("DBWIN_BUFFER"));
        if !there.is_null() {
            CloseHandle(there);
        }
        LOOK.store((now + 1000) << 1 | u64::from(!there.is_null()), Relaxed);
        !there.is_null()
    }
}

unsafe extern "system" fn narrow(text: *const u8) {
    if read() {
        // SAFETY: OutputDebugStringA, saved at redirection.
        let genuine: unsafe extern "system" fn(*const u8) =
            unsafe { std::mem::transmute(NARROW.load(Acquire)) };
        // SAFETY: forwards the call.
        unsafe { genuine(text) }
    }
}

unsafe extern "system" fn wide(text: *const u16) {
    if read() {
        // SAFETY: OutputDebugStringW, saved at redirection.
        let genuine: unsafe extern "system" fn(*const u16) =
            unsafe { std::mem::transmute(WIDE.load(Acquire)) };
        // SAFETY: forwards the call.
        unsafe { genuine(text) }
    }
}

/// # Safety
/// `module` is a mapped image whose imports are bound.
pub unsafe fn attach(module: *const u8) {
    for (symbol, ours, genuine) in [
        ("OutputDebugStringA", narrow as *const () as usize, &NARROW),
        ("OutputDebugStringW", wide as *const () as usize, &WIDE),
    ] {
        // SAFETY: caller contract; each hook matches its import.
        if let Ok(Redirect::Done(saved)) = unsafe { redirect(module, "kernel32.dll", symbol, ours) }
        {
            genuine.store(saved, Release);
        }
    }
}

#[test]
fn a_program_that_listens_gets_the_lines() {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Memory::{CreateFileMappingW, PAGE_READWRITE};
    assert!(!read());
    // SAFETY: a section of our own, closed below.
    let section = unsafe {
        let name = windows_sys::core::w!("DBWIN_BUFFER");
        CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            std::ptr::null(),
            PAGE_READWRITE,
            0,
            4096,
            name,
        )
    };
    assert!(!read(), "it looks once a second");
    std::thread::sleep(std::time::Duration::from_millis(1050));
    assert!(read());
    // SAFETY: as above.
    unsafe { CloseHandle(section) };
}
