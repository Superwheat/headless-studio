//! Diagnostic trace and fatal faults.
//!
//! `RENIUM_BRIDGE_TRACE`, when set, names a file that receives one timestamped line per
//! bridge decision. A fault reports `BackendFault` on the pipe when possible and ends the
//! process with its code. It never shows UI.
use renium_ipc::{Frame, Message, encode};
use std::fmt::{Arguments, Write as _};
use std::io::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Instant;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Storage::FileSystem::WriteFile;
use windows_sys::Win32::System::Environment::GetEnvironmentVariableW;
use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

static FILE: Mutex<Option<(std::fs::File, Instant)>> = Mutex::new(None);
static ENABLED: AtomicBool = AtomicBool::new(false);

pub fn env(name: &str) -> Option<String> {
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let mut buf = [0u16; 1024];
    // SAFETY: valid NUL-terminated name and buffer.
    let n = unsafe { GetEnvironmentVariableW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    (n != 0 && (n as usize) < buf.len()).then(|| String::from_utf16_lossy(&buf[..n as usize]))
}

pub fn open(path: Option<&str>) {
    if let Some(path) = path {
        // Append so a second engine inheriting RENIUM_BRIDGE_TRACE never truncates an earlier trace.
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path);
        if let Ok(file) = file {
            *FILE.lock().unwrap_or_else(|e| e.into_inner()) = Some((file, Instant::now()));
            ENABLED.store(true, Relaxed);
        }
    }
}

pub fn enabled() -> bool {
    ENABLED.load(Relaxed)
}

pub fn line(args: Arguments<'_>) {
    if !ENABLED.load(Relaxed) {
        return;
    }
    let mut guard = FILE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((file, start)) = guard.as_mut() {
        let mut text = String::with_capacity(160);
        let _ = writeln!(
            text,
            "{:>10.3} [{}] {args}",
            start.elapsed().as_secs_f64() * 1e3,
            // SAFETY: always valid.
            unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }
        );
        let _ = file.write_all(text.as_bytes());
    }
}

static LAST: Mutex<String> = Mutex::new(String::new());

/// The engine has no console for Rust's own message: a panic goes to the trace, and one that ends
/// the process also to the window.
pub fn say_panics() {
    std::panic::set_hook(Box::new(|info| {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        // Always the second panic of a hook the engine called; the first says why.
        if info.payload_as_str() == Some("panic in a function that cannot unwind") {
            fault(crate::fault::PANIC, &last);
        }
        *last = info.to_string();
        line(format_args!("{last}"));
    }));
}

/// For a function that Studio calls and that calls Studio in turn. What Studio throws in there passes, to
/// where Studio catches it, but a panic of ours ends here.
pub struct Ours;

impl Drop for Ours {
    fn drop(&mut self) {
        if std::thread::panicking() {
            fault(
                crate::fault::PANIC,
                &LAST.lock().unwrap_or_else(|e| e.into_inner()),
            );
        }
    }
}

/// Report a fatal bridge fault and end the process without showing anything.
pub fn fault(code: u32, detail: &str) -> ! {
    line(format_args!("FAULT {code:#x}: {detail}"));
    if let Some(launch) = crate::LAUNCH.get() {
        let frame = Frame {
            request: 0,
            document: 0,
            revision: 0,
            message: Message::BackendFault { code, detail },
        };
        let mut buf = [0u8; 1024];
        if let Ok(bytes) = encode(&frame, &mut buf) {
            let mut written = 0;
            // SAFETY: the write end of the inherited pipe; best effort before exit.
            unsafe {
                WriteFile(
                    launch.tx as HANDLE,
                    bytes.as_ptr(),
                    bytes.len() as u32,
                    &mut written,
                    std::ptr::null_mut(),
                )
            };
        }
    }
    // SAFETY: ends this process.
    unsafe { TerminateProcess(GetCurrentProcess(), code) };
    unreachable!()
}

pub fn module_path(module: *mut core::ffi::c_void) -> String {
    let mut buf = [0u16; 1024];
    // SAFETY: valid buffer; a null or unknown module yields zero.
    let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) };
    plain(String::from_utf16_lossy(&buf[..n as usize]))
}

/// The same path without a `\\?\` prefix, the form the loader reports in notifications.
/// A process started through a `\\?\` path reports its modules with that prefix.
pub fn plain(path: String) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        path
    }
}

/// Read a NUL-terminated UTF-16 string, or describe an atom.
///
/// # Safety
/// `text` is null, an atom below 0x10000, or a valid NUL-terminated string.
pub unsafe fn wide(text: *const u16) -> String {
    if text.is_null() {
        return String::new();
    }
    if (text as usize) < 0x10000 {
        return format!("#atom{}", text as usize);
    }
    let mut len = 0;
    // SAFETY: caller contract.
    while unsafe { *text.add(len) } != 0 && len < 512 {
        len += 1;
    }
    // SAFETY: len characters were just read.
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_open_appends_without_truncating() {
        let path = std::env::temp_dir().join(format!("renium-trace-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let p = path.to_string_lossy().into_owned();
        open(Some(&p));
        line(format_args!("engine-one"));
        open(Some(&p));
        line(format_args!("engine-two"));
        *FILE.lock().unwrap_or_else(|e| e.into_inner()) = None;
        ENABLED.store(false, Relaxed);
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(text.contains("engine-one"), "first trace truncated: {text}");
        assert!(text.contains("engine-two"), "second trace missing: {text}");
    }
}
