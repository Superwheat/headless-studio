//! Native bridge for a prepared Studio bundle, installed as `WebView2Loader.dll`.
//!
//! The host imports `WebView2Loader.dll` at load time, so the Windows loader maps this
//! module from the bundle and runs its initializer after every import table is bound and
//! before the host entry point. Without `RENIUM_BRIDGE_HANDLES` the module is inert and only
//! provides the loader exports, each failing with `E_FAIL`.
#![cfg(windows)]

mod audio_discovery;
mod beat;
mod beta_features;
mod boards;
mod closing;
mod content;
mod counters;
mod d3d;
mod d3d_shader;
mod d3d_tile;
mod debug_text;
mod effects;
mod exports;
mod file_dialog;
mod fixed;
mod forget;
mod frame;
mod front;
mod fs;
mod gui_events;
mod headless;
mod hits;
mod holes;
mod iat;
mod input_config;
mod launch;
mod luau;
mod merge;
mod message_box;
mod models;
mod navigate;
mod net;
mod packages;
mod patch;
mod pictures;
mod place_text;
mod play_place;
mod plugin_settings;
mod plugins;
mod pools;
mod processes;
mod qt;
mod reopened;
mod selection;
mod service;
mod shapes;
mod shaping;
mod shared;
mod signin;
mod slides;
mod sockets;
mod sound;
mod spare;
mod speed;
mod stacks;
mod studio_settings;
mod surfaces;
mod task;
mod texts;
mod touch;
mod trace;
mod unknown;
mod window;
mod worker;
#[cfg(feature = "wreck")]
mod wreck;

use std::sync::OnceLock;
use windows_sys::Win32::Foundation::{HINSTANCE, TRUE};
use windows_sys::Win32::System::SystemServices::{
    DLL_PROCESS_ATTACH, DLL_PROCESS_DETACH, DLL_THREAD_ATTACH,
};

pub use exports::{
    CompareBrowserVersions, CreateCoreWebView2EnvironmentWithOptions, E_FAIL,
    GetAvailableCoreWebView2BrowserVersionString,
};

/// Drop one `shared_ptr` reference as its destructor does; true when it was the last.
///
/// # Safety
/// Caller owns one MSVC shared pointer reference to this control block.
unsafe fn release_shared(control: usize) -> bool {
    use std::sync::atomic::{AtomicI32, Ordering::AcqRel};
    if control == 0 {
        return false;
    }
    unsafe {
        let count = |o: usize| &*((control + o) as *const AtomicI32);
        let vtable = *(control as *const *const unsafe extern "C-unwind" fn(usize));
        if count(8).fetch_sub(1, AcqRel) != 1 {
            return false;
        }
        (*vtable)(control);
        release_weak(control);
    }
    true
}

/// Make a `shared_ptr` reference out of a `weak_ptr` as its `lock` does; false where nothing is left.
///
/// # Safety
/// `control` is 0 or the control block of a live MSVC weak pointer.
unsafe fn lock_weak(control: usize) -> bool {
    use std::sync::atomic::{AtomicI32, Ordering::*};
    if control == 0 {
        return false;
    }
    let count = unsafe { &*((control + 8) as *const AtomicI32) };
    let one_more = |n| (n != 0).then_some(n + 1);
    count.try_update(AcqRel, Relaxed, one_more).is_ok()
}

/// Drop one `weak_ptr` reference as its destructor does.
///
/// # Safety
/// Caller owns one MSVC weak pointer reference to this control block.
unsafe fn release_weak(control: usize) {
    use std::sync::atomic::{AtomicI32, Ordering::AcqRel};
    unsafe {
        let vtable = *(control as *const *const unsafe extern "C-unwind" fn(usize));
        if (*((control + 12) as *const AtomicI32)).fetch_sub(1, AcqRel) == 1 {
            (*vtable.add(1))(control);
        }
    }
}

/// Launch parameters, read once under the loader lock, then scrubbed from the environment
/// so that processes the engine starts without the launch hook stay inert.
pub(crate) struct Launch {
    pub rx: usize,
    pub tx: usize,
    pub parent: usize,
    pub manifest: Option<String>,
    pub luid: Option<u64>,
    pub trace: Option<String>,
    /// Set in the server and client processes of a multi-client test.
    pub role: Option<renium_ipc::PlayRole>,
    /// Where an early server or player hears its command line.
    pub told: Option<usize>,
    /// The player's shared datagram queues, including for a player added later.
    pub datagrams: Option<usize>,
}

/// The launch contract's environment variables.
pub(crate) const CONTRACT: [&str; 7] = [
    "RENIUM_BRIDGE_HANDLES",
    "RENIUM_MANIFEST_PATH",
    "RENIUM_ADAPTER_LUID",
    "RENIUM_BRIDGE_TRACE",
    "RENIUM_PLAY_ROLE",
    "RENIUM_PLAYER_LINE",
    "RENIUM_PLAYER_DATAGRAMS",
];

pub(crate) static LAUNCH: OnceLock<Launch> = OnceLock::new();

/// Process exit codes for faults raised before the pipe is usable.
pub(crate) mod fault {
    pub const HOST: u32 = 0xE0B1_0001;
    pub const IMPORT: u32 = 0xE0B1_0002;
    pub const HANDLES: u32 = 0xE0B1_0003;
    pub const NOTIFY: u32 = 0xE0B1_0004;
    pub const SWITCH: u32 = 0xE0B1_0005;
    pub const PANIC: u32 = 0xE0B1_0006;
}

fn c16(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

unsafe extern "C" {
    /// The shared C runtime's environment, which Qt reads.
    fn _wputenv_s(name: *const u16, value: *const u16) -> i32;
}

/// # Safety
/// Called only by the Windows loader.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(_: HINSTANCE, reason: u32, _: *mut ()) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        // SAFETY: under the loader lock, as attach requires.
        unsafe { attach() };
    } else if reason == DLL_THREAD_ATTACH {
        holes::thread_start();
    } else if reason == DLL_PROCESS_DETACH {
        worker::cleanup_temp_dir();
    }
    TRUE
}

type InitTerm = unsafe extern "C" fn(*const usize, *const usize) -> i32;
static INITIALIZERS: OnceLock<InitTerm> = OnceLock::new();

// The executable calls _initterm_e after the loader lock is released, before
// its static constructors. Even those use the name lookup that we redirect.
unsafe extern "C" fn initialize(first: *const usize, last: *const usize) -> i32 {
    // SAFETY: the worker publishes the original import once installation is complete.
    unsafe { INITIALIZERS.wait()(first, last) }
}

/// Lock-safe attach: environment, import-slot checks and redirection, loader notification
/// and one worker thread that starts running after the loader lock is released.
unsafe fn attach() {
    let Some(handles) = trace::env("RENIUM_BRIDGE_HANDLES") else {
        return;
    };
    let [_, manifest, luid, path, role, told, datagrams] = CONTRACT.map(trace::env);
    for name in CONTRACT {
        let name = c16(name);
        // SAFETY: NUL-terminated names; both calls only edit environment blocks.
        unsafe {
            windows_sys::Win32::System::Environment::SetEnvironmentVariableW(
                name.as_ptr(),
                std::ptr::null(),
            );
            _wputenv_s(name.as_ptr(), [0u16].as_ptr());
        }
    }
    trace::open(path.as_deref());
    trace::say_panics();
    let Some(mut launch) = parse_handles(&handles) else {
        trace::fault(
            fault::HANDLES,
            "RENIUM_BRIDGE_HANDLES is not three base-10 handles",
        );
    };
    launch.manifest = manifest;
    launch.luid = luid.and_then(|v| v.trim().parse().ok());
    launch.trace = path;
    launch.role = match role.as_deref() {
        Some("server") => Some(renium_ipc::PlayRole::Server),
        Some("client") => Some(renium_ipc::PlayRole::Client),
        _ => None,
    };
    launch.told = told.and_then(|h| h.parse().ok());
    launch.datagrams = datagrams.and_then(|h| h.parse().ok());
    let parent = launch.parent;
    let _ = LAUNCH.set(launch);
    // The global Qt scale factor multiplies every window's device pixel ratio; an
    // inherited value would scale the viewport (see qt::consider).
    // SAFETY: NUL-terminated strings; the runtime is initialized before this module, and
    // Qt reads the runtime's copy of the environment.
    unsafe { _wputenv_s(c16("QT_SCALE_FACTOR").as_ptr(), c16("1").as_ptr()) };

    // The contract grants only PROCESS_DUP_HANDLE, which excludes every query; the handle is
    // checked for validity here and proven by its first DuplicateHandle.
    let mut flags = 0;
    // SAFETY: only reads the handle table entry.
    if unsafe { windows_sys::Win32::Foundation::GetHandleInformation(parent as _, &mut flags) } == 0
    {
        trace::fault(fault::HANDLES, "the parent handle is not a valid handle");
    }
    // SAFETY: GetModuleHandleW(null) is the host image, mapped for the process lifetime.
    let host =
        unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) };
    if !is_host_path(&trace::module_path(host as _)) {
        trace::fault(fault::HOST, "host is not RobloxStudioBeta.exe");
    }
    // SAFETY: modules are mapped and their import tables bound before initializers run.
    unsafe { window::attach() };
    // SAFETY: only the host's imports, with _initterm_e's signature. Never wait in DllMain.
    let init = unsafe {
        match iat::redirect(
            host.cast(),
            "api-ms-win-crt-runtime-l1-1-0.dll",
            "_initterm_e",
            initialize as InitTerm as usize,
        ) {
            Ok(iat::Redirect::Done(address)) => std::mem::transmute::<usize, InitTerm>(address),
            Ok(iat::Redirect::Absent) => trace::fault(fault::IMPORT, "host lacks _initterm_e"),
            Err(e) => trace::fault(fault::IMPORT, &e),
        }
    };
    trace::line(format_args!("attach complete"));
    // The host's main thread can stop before it calls into Qt.
    let main = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    std::thread::Builder::new()
        .name("renium-bridge".into())
        .spawn(move || worker::run(main, init))
        .unwrap_or_else(|_| trace::fault(fault::HANDLES, "cannot start bridge thread"));
    std::thread::spawn(renium_ipc::linux::leave_number);
}

fn parse_handles(text: &str) -> Option<Launch> {
    let mut parts = text.split(',').map(|p| p.trim().parse::<usize>().ok());
    let launch = Launch {
        rx: parts.next()??,
        tx: parts.next()??,
        parent: parts.next()??,
        manifest: None,
        luid: None,
        trace: None,
        role: None,
        told: None,
        datagrams: None,
    };
    parts.next().is_none().then_some(launch)
}

pub(crate) fn is_host_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with("\\robloxstudiobeta.exe") || lower.ends_with("\\renium-engine.exe")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handle_list_is_exactly_three_decimal_values() {
        let l = parse_handles("12,4096,7").unwrap();
        assert_eq!((l.rx, l.tx, l.parent), (12, 4096, 7));
        for bad in ["", "1,2", "1,2,3,4", "0x1,2,3", "a,b,c"] {
            assert!(parse_handles(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn host_path_accepts_studio_and_its_name_here() {
        assert!(is_host_path(r"C:\bundle\RobloxStudioBeta.exe"));
        assert!(is_host_path(r"C:\bundle\renium-engine.exe"));
        assert!(is_host_path(r"C:\bundle\RENIUM-ENGINE.EXE"));
        assert!(!is_host_path(r"C:\bundle\other.exe"));
    }
}
