//! Processes the engine starts.
//!
//! A multi-client test runs each server and client as another `RobloxStudioBeta.exe` from
//! the bundle, launched through `CreateProcessW` with `-task StartServer|StartClient` and no
//! inherited handles. The redirect gives such a child its own pipes to the shell, inherits
//! exactly those handles, reports them with `PlayPeer`, and only then lets it run. Every
//! other launch passes through unchanged; the contract was scrubbed from the environment
//! at attach, so those children stay inert.
//!
//! The engine starts a copy of itself through `QProcess::start` to switch or add an account.
//! That copy would run unbridged, so the redirect starts nothing and asks the frontend to
//! relaunch a bridged backend with the same arguments.
//!
//! Studio also starts its own executable through `CreateProcessW`, and only ever to relaunch
//! itself right before it ends: main's restart for a restart-required setting, the emergency
//! message's forced update retry and RestartController's restart at the main window's close.
//! That start becomes the same relaunch request, so Renium restarts, shell and bridged
//! engine, in and outside `RENIUM_ISOLATE_DIR`; Studio's start is refused.
//!
//! NativeDialog.exe, with which Studio asks whether to stop a script that runs too long, starts
//! but never runs: the frontend asks (see `message_box::native`).
//!
//! Every other start, through `CreateProcessW`, `CreateProcessA` or `ShellExecuteW`
//! (QDesktopServices, Studio's browser and folder opens), is traced. Under `RENIUM_ISOLATE_DIR`
//! none of them starts: Studio's installer, Explorer, the browser and the crash handler, which
//! would upload its dumps past the curl hook.
use crate::iat::{Redirect, redirect};
use crate::trace::{self, line};
use core::ffi::c_void;
use renium_ipc::patience::{self, Patience};
use renium_ipc::{Message, PlayRole};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;
use windows_sys::Win32::System::Environment::{
    FreeEnvironmentStringsW, GetCommandLineW, GetEnvironmentStringsW,
};
use windows_sys::Win32::System::Pipes::{CreatePipe, WaitNamedPipeW};
use windows_sys::Win32::System::Threading::*;
use windows_sys::core::BOOL;

type CreateProcess = unsafe extern "system" fn(
    *const u16,
    *mut u16,
    *const SECURITY_ATTRIBUTES,
    *const SECURITY_ATTRIBUTES,
    BOOL,
    u32,
    *const c_void,
    *const u16,
    *const STARTUPINFOW,
    *mut PROCESS_INFORMATION,
) -> BOOL;
type CreateProcessA = unsafe extern "system" fn(
    *const u8,
    *mut u8,
    *const SECURITY_ATTRIBUTES,
    *const SECURITY_ATTRIBUTES,
    BOOL,
    u32,
    *const c_void,
    *const u8,
    *const STARTUPINFOA,
    *mut PROCESS_INFORMATION,
) -> BOOL;
type ShellExecute = unsafe extern "system" fn(
    HWND,
    *const u16,
    *const u16,
    *const u16,
    *const u16,
    i32,
) -> HINSTANCE;
type Start = unsafe extern "C" fn(*mut c_void, *const c_void, *const c_void, u32);
type FromAscii = unsafe extern "C" fn(*const u8, i32) -> *mut c_void;
type Connect = unsafe extern "C" fn(*mut c_void, *const c_void, u32);

static CREATE: AtomicUsize = AtomicUsize::new(0);
static CREATE_A: AtomicUsize = AtomicUsize::new(0);
static SHELL: AtomicUsize = AtomicUsize::new(0);
static START: AtomicUsize = AtomicUsize::new(0);
static FROM_ASCII: AtomicUsize = AtomicUsize::new(0);
static MAIN_LOOP: AtomicUsize = AtomicUsize::new(0);
static CONNECT: AtomicUsize = AtomicUsize::new(0);
static TERMINATE: AtomicUsize = AtomicUsize::new(0);
static COMMAND_LINE: AtomicUsize = AtomicUsize::new(0);
const QPROCESS_START: &str =
    "?start@QProcess@@QEAAXAEBVQString@@AEBVQStringList@@V?$QFlags@W4OpenModeFlag@QIODevice@@@@@Z";
const SOCKET_CONNECT: &str =
    "?connectToServer@QLocalSocket@@QEAAXAEBVQString@@V?$QFlags@W4OpenModeFlag@QIODevice@@@@@Z";

/// Play children this process launched, for teardown: (role, local process handle).
static PEERS: Mutex<Vec<(PlayRole, Arc<OwnedHandle>)>> = Mutex::new(Vec::new());

/// # Safety
/// `module` is a mapped bundled image whose imports are bound, under the loader lock.
pub unsafe fn consider(module: *const u8, path: &str) {
    if path.to_ascii_lowercase().ends_with("\\qt5network.dll") && crate::headless::no_shell() {
        let hook = wait_peer as *const () as usize;
        // SAFETY: caller contract. Only Qt's wait on a busy local pipe.
        if let Err(e) = unsafe { redirect(module, "kernel32.dll", "WaitNamedPipeW", hook) } {
            trace::fault(crate::fault::IMPORT, &format!("{path}: {e}"));
        }
    }
    // Isolation fails closed: the host must import each start it can be refused.
    let required = crate::fs::isolate_dir().is_some() && crate::is_host_path(path);
    for (dll, symbol, hook, saved, needed) in [
        (
            "kernel32.dll",
            "CreateProcessW",
            create as *const () as usize,
            &CREATE,
            required,
        ),
        (
            "kernel32.dll",
            "CreateProcessA",
            create_a as *const () as usize,
            &CREATE_A,
            required,
        ),
        (
            "kernel32.dll",
            "TerminateProcess",
            terminate as *const () as usize,
            &TERMINATE,
            false,
        ),
        (
            "shell32.dll",
            "ShellExecuteW",
            shell_execute as *const () as usize,
            &SHELL,
            required,
        ),
        (
            "Qt5Core.dll",
            QPROCESS_START,
            start as *const () as usize,
            &START,
            false,
        ),
        (
            "Qt5Widgets.dll",
            "?exec@QApplication@@SAHXZ",
            main_loop as *const () as usize,
            &MAIN_LOOP,
            false,
        ),
        (
            "Qt5Network.dll",
            SOCKET_CONNECT,
            connect as *const () as usize,
            &CONNECT,
            false,
        ),
        (
            "kernel32.dll",
            "GetCommandLineW",
            command_line as *const () as usize,
            &COMMAND_LINE,
            false,
        ),
    ] {
        // SAFETY: caller contract; hooks match the imports' signatures.
        match unsafe { redirect(module, dll, symbol, hook) } {
            Ok(Redirect::Absent) if needed => trace::fault(
                crate::fault::IMPORT,
                &format!("{path}: no {dll}!{symbol} to refuse under RENIUM_ISOLATE_DIR"),
            ),
            Ok(Redirect::Absent) => {}
            Ok(Redirect::Done(genuine)) => {
                saved.store(genuine, Relaxed);
                line(format_args!("redirect {dll}!{symbol} in {path}"));
            }
            Err(e) => trace::fault(crate::fault::IMPORT, &format!("{path}: {e}")),
        }
    }
    if crate::is_host_path(path) {
        // SAFETY: caller contract.
        unsafe { crate::processes::install(module) };
        for (dll, symbol, hook, saved) in [
            (
                "api-ms-win-crt-runtime-l1-1-0.dll",
                "_beginthreadex",
                begin_thread as *const () as usize,
                &BEGIN_THREAD,
            ),
            (
                "kernel32.dll",
                "CreateThread",
                create_thread as *const () as usize,
                &CREATE_THREAD,
            ),
        ] {
            // SAFETY: caller contract; hooks match the imports' signatures.
            if let Ok(Redirect::Done(genuine)) = unsafe { redirect(module, dll, symbol, hook) } {
                saved.store(genuine, Relaxed);
            }
        }
        let symbol = "?fromAscii_helper@QString@@CAPEAU?$QTypedArrayData@G@@PEBDH@Z";
        // SAFETY: caller contract; the hook has the import's signature.
        match unsafe {
            redirect(
                module,
                "Qt5Core.dll",
                symbol,
                from_ascii as *const () as usize,
            )
        } {
            Ok(Redirect::Done(genuine)) => FROM_ASCII.store(genuine, Relaxed),
            _ => trace::fault(
                crate::fault::IMPORT,
                "server tests share Studio's server.rbxl",
            ),
        }
    }
}

/// Studio saves the place of every server test as `%LOCALAPPDATA%\Roblox\server.rbxl`, and the
/// server's process reads it from there. Two engines that start a test together would stop at the
/// file's lock or run each other's place, so each has its own file: the first number no running
/// engine holds, for as long as it runs. Its test processes inherit the name.
fn test_place() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| {
        trace::env("RENIUM_TEST_PLACE").unwrap_or_else(|| {
            let free = |n: &u32| {
                let name: Vec<u16> = format!("Local\\ReniumStudioTestPlace{n}\0")
                    .encode_utf16()
                    .collect();
                // SAFETY: a NUL-terminated name; a handle that is not ours is closed again.
                unsafe {
                    let mutex = CreateMutexW(std::ptr::null(), FALSE, name.as_ptr());
                    let free = GetLastError() != ERROR_ALREADY_EXISTS;
                    if !free {
                        CloseHandle(mutex);
                    }
                    free
                }
            };
            let name = format!("%1/server{}.rbxl", (1..).find(free).unwrap());
            // SAFETY: Windows guards its environment block.
            unsafe { std::env::set_var("RENIUM_TEST_PLACE", &name) };
            name
        })
    })
}

pub fn server_file() -> PathBuf {
    Path::new("Roblox").join(&test_place()["%1/".len()..])
}

/// The driver only gets the test's file. Wait outside its command loop,
/// as a plugin can start this test without sending the driver a request.
pub fn change_test_copy(place: &Path, dir: &Path) -> bool {
    use renium_ipc::{REFUSED_COPY, send_test_copy};
    use std::time::Instant;
    if let Err(e) = send_test_copy(place, &dir.join("source")) {
        line(format_args!("launch: cannot offer test copy: {e}"));
        return false;
    }
    let (changed, refused) = (dir.join("changed"), dir.join(REFUSED_COPY));
    let end = Instant::now() + Duration::from_secs(130);
    while dir.is_dir() && !refused.exists() && Instant::now() < end {
        if changed.is_file() {
            return send_test_copy(&changed, place)
                .inspect_err(|e| line(format_args!("launch: cannot use test copy: {e}")))
                .is_ok();
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    false
}

/// `EndTestFromAction` for this engine and its test processes, by the number of its test place.
pub fn end_test() -> [u8; 17] {
    let number = &test_place()["%1/server".len()..];
    let name = format!("EndTestOf{:0>8}", number.trim_end_matches(".rbxl"));
    name.into_bytes().try_into().unwrap()
}

unsafe extern "C" fn from_ascii(text: *const u8, len: i32) -> *mut c_void {
    // SAFETY: the genuine export, saved before the engine's own code runs.
    let genuine: FromAscii = unsafe { std::mem::transmute(FROM_ASCII.load(Relaxed)) };
    let shared = b"%1/server.rbxl";
    // SAFETY: the caller passes `len` readable bytes, or -1 for a NUL-terminated text.
    unsafe {
        if len as usize == shared.len() && std::slice::from_raw_parts(text, shared.len()) == shared
        {
            let own = test_place();
            return genuine(own.as_ptr(), own.len() as i32);
        }
        genuine(text, len)
    }
}

/// One job holds the editor, its server and all its players. If we cannot
/// get the whole list, keep Studio's wait as we do for our own test.
fn another_job(pid: usize) -> bool {
    use windows_sys::Win32::System::JobObjects::{
        JobObjectBasicProcessIdList, QueryInformationJobObject,
    };
    #[repr(C)]
    struct List {
        assigned: u32,
        count: u32,
        pids: [usize; renium_ipc::MAX_TEST_CLIENTS + 2],
    }
    // SAFETY: two counts and an array of process IDs.
    let mut list: List = unsafe { std::mem::zeroed() };
    // SAFETY: a null handle selects our job. The two counts precede the array of process IDs.
    let ok = unsafe {
        QueryInformationJobObject(
            std::ptr::null_mut(),
            JobObjectBasicProcessIdList,
            (&raw mut list).cast(),
            size_of::<List>() as u32,
            std::ptr::null_mut(),
        )
    };
    ok != 0 && list.assigned == list.count && !list.pids.contains(&pid)
}

/// Studio tells every other editor about each settings write. Once a stalled
/// editor has eight connections waiting, Qt would block the sender's main
/// thread for five seconds per write. Allow a turn to accept the notice.
fn pipe_wait(pipe: &str, ms: u32, outside: impl FnOnce(usize) -> bool) -> u32 {
    if pipe
        .strip_prefix(r"\\.\pipe\RBX_STUDIO_NS-")
        .and_then(|s| s.parse().ok())
        .is_some_and(outside)
    {
        ms.min(20)
    } else {
        ms
    }
}

unsafe extern "system" fn wait_peer(name: *const u16, ms: u32) -> BOOL {
    // SAFETY: Qt passes WaitNamedPipeW a terminated pipe name.
    let pipe = String::from_utf16_lossy(unsafe { crate::fs::wide_slice(name) });
    // SAFETY: the original arguments apart from the wait for an unrelated Studio.
    unsafe { WaitNamedPipeW(name, pipe_wait(&pipe, ms, another_job)) }
}

#[test]
fn a_busy_notification_pipe_delays_only_its_own_test() {
    let wait = |pipe| pipe_wait(pipe, 5000, |pid| pid != 7);
    assert_eq!(wait(r"\\.\pipe\RBX_STUDIO_NS-8"), 20);
    assert_eq!(wait(r"\\.\pipe\RBX_STUDIO_NS-7"), 5000);
    assert_eq!(wait(r"\\.\pipe\rbxProcessesServer-8"), 5000);
}

/// Studio keeps a connection to each Studio it has told something, by the number of the process, and
/// opens it for writing only: Qt then never notices that the other side has gone. A test's server that
/// got the number of an earlier one heard nothing, no Stop either. Open for reading too, it ends with
/// the other side, and Studio forgets it.
unsafe extern "C" fn connect(socket: *mut c_void, name: *const c_void, mode: u32) {
    const READ_ONLY: u32 = 1;
    // SAFETY: the genuine export, saved before the slot was redirected.
    let genuine: Connect = unsafe { std::mem::transmute(CONNECT.load(Relaxed)) };
    // SAFETY: the caller's arguments.
    unsafe { genuine(socket, name, mode | READ_ONLY) }
}

#[derive(Clone, Copy, Debug, Default, serde::Deserialize)]
pub struct Rules {
    start: u32,
    start_prologue: u8,
    held: u32,
    parse: u32,
    made: u32,
    router: Option<(u32, u8)>,
    #[serde(default)]
    target: [u32; 3],
    connect: u32,
    connect_prologue: u8,
    number: u32,
    number_prologue: u8,
    #[serde(default)]
    patch: [u32; 3],
    #[serde(default)]
    join_writes: [u32; 3],
}

static RULES: OnceLock<(usize, Rules)> = OnceLock::new();

/// A test process that loads early, and where it hears the command line Studio starts it with.
struct Early(PROCESS_INFORMATION, File);
// SAFETY: handles and numbers, which are the same on every thread.
unsafe impl Send for Early {}

/// The players of this server's test Studio has not asked for yet.
static EARLY: Mutex<VecDeque<(u8, Early)>> = Mutex::new(VecDeque::new());
static INITIAL_PLAYERS: AtomicUsize = AtomicUsize::new(0);
pub(crate) static PREPARED_SERVER: Mutex<Option<renium_ipc::PreparedServer>> = Mutex::new(None);
/// In Edit, the server awaiting Studio's command to open the saved place.
static SERVER: Mutex<Option<Early>> = Mutex::new(None);
static SERVER_TAKEN: Condvar = Condvar::new();
/// What Studio keeps for the call of its start: three objects.
type Slot = [usize; 3];

static OPEN: AtomicUsize = AtomicUsize::new(0);
/// What the process resumes with once it knows its command line.
static HELD: Mutex<Option<Slot>> = Mutex::new(None);
static TOLD: OnceLock<String> = OnceLock::new();
static TOLD_WIDE: OnceLock<Vec<u16>> = OnceLock::new();
static ROUTER: AtomicUsize = AtomicUsize::new(0);
static CONNECT_PLAYER: AtomicUsize = AtomicUsize::new(0);
static NUMBER: AtomicUsize = AtomicUsize::new(0);

/// `base` is the host image, which has not yet opened what it was started for.
pub fn install(base: usize, rules: &Rules) {
    if rules.start == 0 {
        return;
    }
    let _ = RULES.set((base, *rules));
    if crate::headless::no_shell() {
        install_target();
    }
    let detour = |at: u32, n: u8, hook, genuine| {
        // SAFETY: nobody runs these functions before the place is open.
        unsafe { crate::frame::detour(base + at as usize, n.into(), hook, genuine) }
    };
    let launch = crate::LAUNCH.get().unwrap();
    if launch.role == Some(PlayRole::Server) {
        let hook = number as *const () as usize;
        detour(rules.number, rules.number_prologue, hook, &NUMBER);
    }
    if let Some(file) = launch.datagrams {
        // SAFETY: this player inherited the mapping at launch.
        crate::sockets::relay::accept(unsafe { OwnedHandle::from_raw_handle(file as _) });
    }
    let Some(told) = launch.told else {
        return;
    };
    let hook = open as *const () as usize;
    detour(rules.start, rules.start_prologue, hook, &OPEN);
    if launch.role == Some(PlayRole::Client) {
        let hook = connect_player as *const () as usize;
        detour(rules.connect, rules.connect_prologue, hook, &CONNECT_PLAYER);
    } else if let Some((at, len)) = rules.router {
        detour(at, len, router as *const () as usize, &ROUTER);
    }
    // SAFETY: the pipe was made for this process.
    let mut told = unsafe { File::from_raw_handle(told as _) };
    std::thread::spawn(move || {
        let mut command = String::new();
        let _ = told.read_to_string(&mut command);
        let build_hulls = crate::patch::source::receive(&mut command);
        if command.is_empty() {
            line(format_args!("launch: no command for this test process"));
            if crate::headless::no_shell() {
                crate::signin::shutdown();
            }
            crate::worker::cleanup_temp_dir();
            // SAFETY: this process.
            unsafe { TerminateProcess(GetCurrentProcess(), 0) };
        }
        let _ = TOLD_WIDE.set(crate::c16(&command));
        let _ = TOLD.set(command);
        let held = HELD.lock().unwrap().take();
        line(format_args!("launch: told, waited for: {}", held.is_some()));
        if let Some(slot) = held {
            // SAFETY: what the start looks at lives as long as the program.
            let _ = crate::qt::on_main(move || unsafe { join(&slot) });
        }
        // The pipe reader is free now. Keep the loader itself moving.
        build_hulls();
    });
}

unsafe extern "C-unwind" fn open(slot: &Slot) {
    let _ours = crate::trace::Ours;
    if crate::LAUNCH.get().unwrap().role == Some(PlayRole::Client)
        && crate::speed::Speed::PlayerPatch.on()
    {
        let (base, rules) = RULES.get().unwrap();
        crate::patch::prepare(*base, rules.patch);
    }
    let mut held = HELD.lock().unwrap();
    if TOLD.get().is_none() {
        *held = Some(*slot);
        return;
    }
    drop(held);
    // SAFETY: the engine's own call.
    unsafe { join(slot) };
}

/// Options from Studio's real command, once Edit has finished writing the place.
fn options() -> *const usize {
    static OPTIONS: OnceLock<Box<[usize; 16]>> = OnceLock::new();
    OPTIONS
        .get_or_init(|| {
            let (base, rules) = RULES.get().unwrap();
            TOLD.wait();
            // SAFETY: Studio's parser reads the command line through GetCommandLineW.
            let parse: extern "C-unwind" fn(*mut usize, i32, *const *const u8) =
                unsafe { std::mem::transmute(base + rules.parse as usize) };
            let mut options = Box::new([0; 16]);
            parse(options.as_mut_ptr(), 0, std::ptr::null());
            options
        })
        .as_ptr()
}

unsafe extern "C-unwind" fn router(this: usize, a: usize, initial: *const usize) -> usize {
    let _ours = crate::trace::Ours;
    // SAFETY: the plugin router constructor reads the options by reference.
    let genuine: extern "C-unwind" fn(usize, usize, *const usize) -> usize =
        unsafe { std::mem::transmute(ROUTER.load(Relaxed)) };
    // The router reads only Edit's target and PID. When the early launch
    // already has both, Studio can finish starting up during the save.
    // SAFETY: this process's original command line.
    let early =
        TOLD.get().is_none() && unsafe { whole(GetCommandLineW()) }.contains(" -edittargetid ");
    let result = genuine(this, a, if early { initial } else { options() });
    // The server already has its script loader here. At open it is about to use it.
    if crate::speed::Speed::ServerPatch.on() {
        let (base, rules) = RULES.get().unwrap();
        crate::patch::prepare(*base, rules.patch);
    }
    result
}

/// Open what the command line from Studio asks for.
unsafe fn join(slot: &Slot) {
    let (base, rules) = RULES.get().unwrap();
    // SAFETY: Studio's own functions. The object is made anew in its place, and what it held stays for
    // whoever has it.
    unsafe {
        let made: extern "C-unwind" fn(usize, usize, *const usize) =
            std::mem::transmute(base + rules.made as usize);
        let genuine: extern "C-unwind" fn(&Slot) = std::mem::transmute(OPEN.load(Relaxed));
        made(slot[rules.held as usize / 8], 0, options());
        genuine(slot);
    }
}

/// What stands behind `option` in a command line.
fn after<'a>(command: &'a str, option: &str) -> &'a str {
    let rest = command.split(option).nth(1).unwrap_or_default();
    rest.split(' ').next().unwrap()
}

/// The event for this position and whether the other process already has it open.
fn numbered(server: &str, n: &str) -> (HANDLE, bool) {
    let name = format!("ReniumPlayers{n}Of{server}\0");
    // SAFETY: a name that ends with 0.
    unsafe {
        let event = CreateEventA(std::ptr::null(), TRUE, FALSE, name.as_ptr());
        (event, GetLastError() == ERROR_ALREADY_EXISTS)
    }
}

pub fn join_cache() -> bool {
    crate::headless::no_shell()
        && crate::LAUNCH
            .get()
            .is_some_and(|l| l.role == Some(PlayRole::Client) && l.told.is_some())
        && RULES
            .get()
            .is_some_and(|(_, r)| !r.join_writes.contains(&0))
        && crate::speed::Speed::JoinCache.on()
}

/// The server counts its players as they come. Those that load at the same time come in the order
/// Studio starts them in: each once the one before it was counted.
unsafe extern "C-unwind" fn connect_player(this: usize, a: usize) -> usize {
    let _ours = crate::trace::Ours;
    let told = TOLD.get().unwrap();
    // AddPlayers starts numbering at zero again. The early command has
    // this player's position in the entire test.
    // SAFETY: this process's original command line.
    let own = unsafe { whole(GetCommandLineW()) };
    let before = after(&own, "-instanceId StudioPlayer_");
    if before != "0" {
        if !before.is_empty() && join_cache() {
            // All players read the last join. Only the first updates the shared disk cache.
            // Stop the index write first so a partial change cannot publish an empty index.
            let (base, rules) = RULES.get().unwrap();
            let null = [0x31, 0xc0, 0x90, 0x90, 0x90];
            for at in rules.join_writes {
                // SAFETY: before the first connection. Return null from just the storage
                // lookups for the writes, keeping Studio's handling of misses and cleanup.
                if !unsafe { crate::net::patch_code(base + at as usize, &null) } {
                    break;
                }
            }
        }
        let server = after(told, "-parentPid ");
        let (counted, _) = numbered(server, before);
        let (progress, _) = numbered(server, "Progress");
        // A busy server can take over 30 s to admit everyone. Only stop waiting
        // after 30 s without a single admission, as on Mac.
        // SAFETY: both event handles stay open for the wait.
        unsafe {
            while WaitForMultipleObjects(2, [counted, progress].as_ptr(), FALSE, 30_000)
                == WAIT_OBJECT_0 + 1
            {
                ResetEvent(progress);
            }
            CloseHandle(progress);
            CloseHandle(counted);
        }
    }
    let genuine: extern "C-unwind" fn(usize, usize) -> usize =
        // SAFETY: the engine's own function with its arguments.
        unsafe { std::mem::transmute(CONNECT_PLAYER.load(Relaxed)) };
    genuine(this, a)
}

unsafe extern "C-unwind" fn number(players: usize, out: usize, a: usize, b: usize) -> usize {
    let _ours = crate::trace::Ours;
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let n = COUNT.fetch_add(1, Relaxed) + 1;
    // Only the players loading together wait for a number. AddPlayers starts on demand.
    if n < INITIAL_PLAYERS.load(Relaxed) {
        let server = std::process::id().to_string();
        let (counted, waiting) = numbered(&server, &n.to_string());
        let (progress, _) = numbered(&server, "Progress");
        // SAFETY: keep the signal alive only if the next player hasn't opened it yet.
        unsafe {
            SetEvent(counted);
            SetEvent(progress);
            CloseHandle(progress);
            if waiting {
                CloseHandle(counted);
            }
        }
    }
    // SAFETY: the engine's own function with its arguments.
    let genuine: extern "C-unwind" fn(usize, usize, usize, usize) -> usize =
        unsafe { std::mem::transmute(NUMBER.load(Relaxed)) };
    genuine(players, out, a, b)
}

unsafe extern "system" fn command_line() -> *const u16 {
    // SAFETY: always callable.
    TOLD_WIDE
        .get()
        .map_or_else(|| unsafe { GetCommandLineW() }, |told| told.as_ptr())
}

pub fn test_server() -> bool {
    crate::LAUNCH.get().unwrap().role == Some(PlayRole::Server)
}

/// The players load beside the server and join once Studio opens the place.
pub fn start_players() {
    if !test_server() || RULES.get().is_none() || !crate::speed::Speed::Players.on() {
        return;
    }
    std::thread::spawn(|| {
        let mut early = EARLY.lock().unwrap();
        // Only the actual server command has the settings and player count.
        let own = if crate::LAUNCH.get().unwrap().told.is_some() {
            TOLD.wait().clone()
        } else {
            // SAFETY: the command line of this process.
            unsafe { whole(GetCommandLineW()) }
        };
        let parent = |id: &str| format!("-parentPid {id} ");
        let (before, now) = (after(&own, "-parentPid "), std::process::id().to_string());
        let player = own
            .replace("StartServer", "StartClient")
            .replace(&parent(before), &parent(&now));
        let count = trace::env("RENIUM_TEST_CLIENTS")
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| players(&own));
        INITIAL_PLAYERS.store(count.into(), Relaxed);
        for n in 0..count {
            let command = player.replace("StudioServer", &format!("StudioPlayer_{n}"));
            match start_early(PlayRole::Client, &command, None) {
                Ok(started) => early.push_back((n + 1, started)),
                Err(e) => return line(format_args!("launch: no player beside the server: {e}")),
            }
        }
    });
}

static EDIT_TARGET: Mutex<Option<String>> = Mutex::new(None);
static TARGETS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

fn target_sites() -> Option<[usize; 3]> {
    let (base, rules) = RULES.get()?;
    crate::fixed::sites(*base, rules.target, [0xa094258, 0x2325e50, 0x818bc0])
}

fn install_target() {
    use crate::speed::Speed;
    if !crate::qt::test_process()
        && Speed::ServerBoot.on()
        && Speed::ServerTarget.on()
        && let Some([table, ..]) = target_sites()
    {
        let ours = [
            target::<0> as *const () as usize,
            target::<1> as *const () as usize,
        ];
        // SAFETY: PluginConnectionRouter's register and unregister slots in the checked image.
        unsafe { crate::frame::replace_slots(table, ours, &TARGETS) };
    }
}

unsafe extern "C-unwind" fn target<const N: usize>(router: usize, endpoint: usize) -> usize {
    // SAFETY: after each change, ask the router for Edit (type 0) as Studio
    // does at launch. Its optional holds a PID and an owned std::string.
    unsafe {
        let genuine: extern "C-unwind" fn(usize, usize) -> usize =
            std::mem::transmute(TARGETS[N].load(Relaxed));
        let result = genuine(router, endpoint);
        let [_, find, drop_target] = target_sites().unwrap();
        let find: extern "C-unwind" fn(usize, &mut [usize; 6], u32) -> usize =
            std::mem::transmute(find);
        let drop_target: extern "C-unwind" fn(&mut [usize; 6]) = std::mem::transmute(drop_target);
        let mut out = [0; 6];
        find(router, &mut out, 0);
        let mut edit = EDIT_TARGET.lock().unwrap();
        *edit = None;
        if out[5] != 0 {
            if out[0] == std::process::id() as usize {
                *edit = Some(crate::signin::string_at(out.as_ptr().add(1).cast()));
            }
            drop_target(&mut out);
        }
        result
    }
}

/// Start Studio while Edit saves the place. Only Studio's real launch below
/// lets this process open it, with the port and other options it chose.
pub fn prepare_server(request: u64) {
    if RULES.get().is_none_or(|(_, rules)| rules.router.is_none())
        || !crate::speed::Speed::ServerBoot.on()
    {
        return;
    }
    test_place(); // The server inherits this name.
    let pid = std::process::id();
    let mut command = format!(
        r#""{}" -task StartServer -instanceId StudioServer -parentPid {pid}"#,
        host()
    );
    if let Some(id) = EDIT_TARGET.lock().unwrap().as_ref()
        && id.len() == 36
        && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
    {
        command.push_str(&format!(" -edittargetid {id} -editpid {pid}"));
    }
    // Stop must see the pending start as soon as the process is registered.
    let mut server = SERVER.lock().unwrap();
    if !crate::worker::server_pending(request) {
        return;
    }
    match start_early(PlayRole::Server, &command, None) {
        Ok(child) => *server = Some(child),
        Err(e) => line(format_args!("launch: no early server: {e}")),
    }
}

/// Only between the start of a headless server test and its real command.
pub fn saving_server() -> bool {
    SERVER.try_lock().is_ok_and(|s| s.is_some())
}

/// Let the server open its copy while recovery writes its own. A stalled
/// launch or a caller holding the test file mustn't keep recovery waiting.
pub fn before_recovery() {
    drop(
        SERVER_TAKEN
            .wait_timeout_while(SERVER.lock().unwrap(), Duration::from_secs(2), |s| {
                s.is_some()
            })
            .unwrap(),
    );
}

/// Dropping the pipe ends a start that never got its command. Studio never
/// received the process handles, so they are ours to close.
pub fn cancel_server() -> bool {
    discard_server(&mut SERVER.lock().unwrap())
}

fn discard_server(pending: &mut Option<Early>) -> bool {
    let Some(Early(pi, _)) = pending.take() else {
        return false;
    };
    SERVER_TAKEN.notify_all();
    discard(pi);
    true
}

fn discard(pi: PROCESS_INFORMATION) {
    // SAFETY: both handles came from a successful start_early.
    unsafe {
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
    }
}

fn start_early(role: PlayRole, command: &str, replace: Option<u8>) -> Result<Early, String> {
    let (theirs, ours) = pipe(true)?;
    let (mut command, null) = (crate::c16(command), std::ptr::null());
    // SAFETY: plain data, and a command line of its own.
    unsafe {
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = size_of::<STARTUPINFOW>() as u32;
        let (mut pi, told, command) = (std::mem::zeroed(), Some(&theirs), command.as_mut_ptr());
        play_child(role, null, command, 0, null, &si, &mut pi, told, replace)?;
        Ok(Early(pi, ours.into()))
    }
}

/// Each player loads early but joins only when Studio starts it. Reusing the first
/// player's command let later players join before Studio asked for them.
fn early_player(command: &str) -> Option<(u8, PROCESS_INFORMATION, bool)> {
    let mut waiting = EARLY.lock().unwrap();
    let (number, Early(player, mut told)) = waiting.pop_front()?;
    let mut command = command.to_owned();
    crate::patch::source::send(player.hProcess, &mut command, Some(waiting.is_empty()));
    drop(waiting);
    Some((number, player, told.write_all(command.as_bytes()).is_ok()))
}

/// A broken pipe can precede process termination. Never retry a startup refusal.
fn replaceable(player: &PROCESS_INFORMATION) -> bool {
    let mut code = 0;
    // SAFETY: this is still the process handle that start_early returned.
    unsafe {
        WaitForSingleObject(player.hProcess, 1000) == WAIT_OBJECT_0
            && GetExitCodeProcess(player.hProcess, &mut code) != 0
            && code != crate::worker::code::START
    }
}

/// # Safety
/// `text` is null or ends with 0.
unsafe fn whole(text: *const u16) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: the caller's contract.
    unsafe {
        let len = (0..).find(|&n| *text.add(n) == 0).unwrap();
        String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
    }
}

/// `-task StartServer|StartClient` in a command line.
fn role(command: &str) -> Option<PlayRole> {
    let mut words = command.split_whitespace();
    while let Some(w) = words.next() {
        if w.eq_ignore_ascii_case("-task") {
            return match words
                .next()?
                .trim_matches('"')
                .to_ascii_lowercase()
                .as_str()
            {
                "startserver" => Some(PlayRole::Server),
                "startclient" => Some(PlayRole::Client),
                _ => None,
            };
        }
    }
    None
}

/// How many players a server's command line starts with it.
fn players(command: &str) -> u8 {
    let mut words = command.split_whitespace();
    words.find(|w| w.eq_ignore_ascii_case("-numTestServerPlayersUponStartup"));
    words.next().and_then(|n| n.parse().ok()).unwrap_or(0)
}

#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn create(
    app: *const u16,
    command: *mut u16,
    pa: *const SECURITY_ATTRIBUTES,
    ta: *const SECURITY_ATTRIBUTES,
    inherit: BOOL,
    flags: u32,
    env: *const c_void,
    dir: *const u16,
    si: *const STARTUPINFOW,
    pi: *mut PROCESS_INFORMATION,
) -> BOOL {
    // SAFETY: the genuine export, saved before the slot was redirected.
    let genuine: CreateProcess = unsafe { std::mem::transmute(CREATE.load(Relaxed)) };
    // SAFETY: a NUL-terminated command line or null.
    let text = unsafe { whole(command) };
    let Some(role) = role(&text) else {
        // SAFETY: as above.
        let app_text = unsafe { trace::wide(app) };
        let (first, args) = split(&text);
        let image = if app_text.is_empty() {
            first
        } else {
            &app_text
        };
        if image.replace('/', "\\").eq_ignore_ascii_case(&host()) {
            // The shell's Shutdown runs Studio's exit again (fileExitAction), whose exit signal
            // starts the exe a second time: one relaunch per engine.
            static ASKED: AtomicBool = AtomicBool::new(false);
            if !ASKED.swap(true, Relaxed) {
                relaunch(args);
            }
            // SAFETY: always callable.
            unsafe { SetLastError(ERROR_ACCESS_DENIED) };
            return FALSE;
        }
        if image.to_ascii_lowercase().ends_with("nativedialog.exe") {
            let flags = flags | CREATE_SUSPENDED;
            // SAFETY: the caller's arguments, for a process that never runs.
            let ok = unsafe { genuine(app, command, pa, ta, inherit, flags, env, dir, si, pi) };
            if ok != 0 {
                crate::message_box::native(unsafe { (*pi).hProcess }, args);
            }
            return ok;
        }
        if refused("CreateProcessW", &app_text, &text) {
            return FALSE;
        }
        let crash_handler = crate::speed::Speed::CrashTimers.on()
            && [&text, &app_text]
                .iter()
                .any(|t| t.to_ascii_lowercase().contains("robloxcrashhandler.exe"));
        let spawn_flags = if crash_handler {
            flags | CREATE_SUSPENDED
        } else {
            flags
        };
        let ok = unsafe { genuine(app, command, pa, ta, inherit, spawn_flags, env, dir, si, pi) };
        if ok != 0 && crash_handler && !pi.is_null() {
            const MASK: u32 = PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION;
            let state = PROCESS_POWER_THROTTLING_STATE {
                Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                ControlMask: MASK,
                StateMask: MASK,
            };
            unsafe {
                SetProcessInformation(
                    (*pi).hProcess,
                    ProcessPowerThrottling,
                    (&raw const state).cast(),
                    size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
                );
                if silence_winmm_timers((*pi).hProcess).is_some() {
                    line(format_args!("launch: crash handler winmm timers silenced"));
                }
                if flags & CREATE_SUSPENDED == 0 {
                    ResumeThread((*pi).hThread);
                }
            }
        }
        return ok;
    };
    line(format_args!("launch: {role:?} child {text}"));
    let mut replace = None;
    if role == PlayRole::Client {
        let player = early_player(&text);
        // The first invitation takes the server's compiled scripts for all the players.
        if test_server() && crate::patch::test_sources() {
            crate::luau::bytecode::clear();
        }
        if let Some((number, player, sent)) = player {
            if sent || !replaceable(&player) {
                // SAFETY: the caller's place for the new process.
                unsafe { *pi = player };
                return TRUE;
            }
            discard(player);
            replace = crate::headless::no_shell().then_some(number);
        }
    }
    if role == PlayRole::Server
        && let Some(Early(server, mut told)) = SERVER.lock().unwrap().take()
    {
        // Even a server that has exited is the test's only server. Its watcher
        // will report the exit as for a start on demand.
        let mut text = text;
        crate::patch::source::send(server.hProcess, &mut text, None);
        let _ = told.write_all(text.as_bytes());
        server_running();
        crate::closing::server_starts();
        crate::closing::server_started();
        SERVER_TAKEN.notify_all();
        // SAFETY: the caller's place for the new process.
        unsafe { *pi = server };
        return TRUE;
    }
    if role == PlayRole::Server {
        if crate::luau::play_state() == renium_ipc::PlayState::Stopped {
            // A plugin or a script of the place started the test.
            let clients = renium_ipc::PreparedServer::count(
                PREPARED_SERVER.lock().unwrap().take(),
                players(&text),
            );
            crate::luau::request_play(renium_ipc::PlayMode::Server { clients });
            crate::luau::set_play(0, renium_ipc::PlayState::Starting);
        }
        crate::closing::server_starts();
    }
    let _started = crate::luau::Defer(|| {
        if role == PlayRole::Server {
            crate::closing::server_started();
        }
    });
    let started = if let Some(number) = replace {
        // Keep the same wait for the preceding player even when several were replaced.
        start_early(role, &text, Some(number)).map(|Early(player, mut told)| {
            let _ = told.write_all(text.as_bytes());
            // SAFETY: the caller's place for the new process.
            unsafe { *pi = player };
        })
    } else {
        // SAFETY: the caller's arguments, with a launch that adds only the child's pipes.
        unsafe { play_child(role, app, command, flags, dir, si, pi, None, None) }
    };
    match started {
        Ok(()) => TRUE,
        Err(e) => {
            crate::luau::fail(0, &format!("launch of the {role:?} process failed: {e}"));
            if role == PlayRole::Server {
                crate::worker::server_ended();
            }
            // To the engine a test whose server never began goes on for ever, and it starts no other. One
            // that ends at once stands in for it.
            let mut ends: Vec<u16> = "cmd.exe /c exit\0".encode_utf16().collect();
            let (command, null) = (ends.as_mut_ptr(), std::ptr::null());
            let (pa, flags) = (std::ptr::null(), CREATE_NO_WINDOW);
            // SAFETY: as above, with the caller's places for the new process.
            unsafe { genuine(null, command, pa, pa, FALSE, flags, pa.cast(), null, si, pi) }
        }
    }
}

/// A command line's image, as its first argument names it, and the rest.
fn split(command: &str) -> (&str, &str) {
    let c = command.trim_start();
    let (image, rest) = match c.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"').unwrap_or((quoted, "")),
        None => c.split_once(char::is_whitespace).unwrap_or((c, "")),
    };
    (image, rest.trim())
}

/// The host executable's path.
fn host() -> String {
    // SAFETY: the host image.
    trace::module_path(unsafe {
        windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null())
    })
}

/// Trace a start other than a Play child; under `RENIUM_ISOLATE_DIR`, refuse it.
fn refused(call: &str, image: &str, command: &str) -> bool {
    let refuse = crate::fs::isolate_dir().is_some();
    let verdict = if refuse { "refused " } else { "" };
    line(format_args!(
        "launch: {verdict}{call} {image:?} {command:?}"
    ));
    if refuse {
        // SAFETY: always callable.
        unsafe { SetLastError(ERROR_ACCESS_DENIED) };
    }
    refuse
}

#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn create_a(
    app: *const u8,
    command: *mut u8,
    pa: *const SECURITY_ATTRIBUTES,
    ta: *const SECURITY_ATTRIBUTES,
    inherit: BOOL,
    flags: u32,
    env: *const c_void,
    dir: *const u8,
    si: *const STARTUPINFOA,
    pi: *mut PROCESS_INFORMATION,
) -> BOOL {
    let text = |s: *const u8| {
        if s.is_null() {
            return String::new();
        }
        // SAFETY: a NUL-terminated ANSI string.
        unsafe { core::ffi::CStr::from_ptr(s.cast()) }
            .to_string_lossy()
            .into_owned()
    };
    if refused("CreateProcessA", &text(app), &text(command)) {
        return FALSE;
    }
    // SAFETY: the genuine export, saved before the slot was redirected.
    let genuine: CreateProcessA = unsafe { std::mem::transmute(CREATE_A.load(Relaxed)) };
    // SAFETY: the caller's arguments, unchanged.
    unsafe { genuine(app, command, pa, ta, inherit, flags, env, dir, si, pi) }
}

unsafe extern "system" fn shell_execute(
    window: HWND,
    verb: *const u16,
    file: *const u16,
    parameters: *const u16,
    dir: *const u16,
    show: i32,
) -> HINSTANCE {
    // SAFETY: NUL-terminated strings or null.
    let (verb_text, file_text, parameters_text) = unsafe {
        (
            trace::wide(verb),
            trace::wide(file),
            trace::wide(parameters),
        )
    };
    // The authorize URL's query is one sign-in's own.
    let traced = file_text.split('?').next().unwrap_or_default();
    // Without WebView2 the engine opens Roblox's page by itself as soon as nobody is signed in.
    // Renium asks first, and "Sign in" opens a page of its own (`browse`), after which the answer
    // of this one would count for nothing.
    if traced.ends_with("/oauth/v1/authorize") {
        line(format_args!(
            "launch: the engine's own sign-in page stays closed"
        ));
        // Above 32: it started.
        return 33 as HINSTANCE;
    }
    if refused(
        &format!("ShellExecuteW {verb_text}"),
        traced,
        &parameters_text,
    ) {
        // SE_ERR_ACCESSDENIED
        return 5 as HINSTANCE;
    }
    // SAFETY: the genuine export, saved before the slot was redirected.
    let genuine: ShellExecute = unsafe { std::mem::transmute(SHELL.load(Relaxed)) };
    // SAFETY: the caller's arguments, unchanged.
    unsafe { genuine(window, verb, file, parameters, dir, show) }
}

/// Open a page in the user's browser as Studio does.
pub fn browse(url: &str) {
    if refused(
        "ShellExecuteW open",
        url.split('?').next().unwrap_or_default(),
        "",
    ) {
        return;
    }
    let (verb, url) = (crate::c16("open"), crate::c16(url));
    let none = std::ptr::null();
    // SAFETY: NUL-terminated strings; the genuine export is saved before the engine runs.
    unsafe {
        let genuine: ShellExecute = std::mem::transmute(SHELL.load(Relaxed));
        genuine(
            std::ptr::null_mut(),
            verb.as_ptr(),
            url.as_ptr(),
            none,
            none,
            1,
        )
    };
}

unsafe fn silence_winmm_timers(p: HANDLE) -> Option<()> {
    use windows_sys::Win32::System::Diagnostics::Debug::*;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtectEx};
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQueryInformationProcess(h: HANDLE, c: u32, i: *mut c_void, l: u32, o: *mut u32)
        -> i32;
    }
    let r = |a: usize, b: &mut [u8]| -> Option<()> {
        let mut n = 0;
        let ok = unsafe { ReadProcessMemory(p, a as _, b.as_mut_ptr().cast(), b.len(), &mut n) };
        (ok != 0 && n == b.len()).then_some(())
    };
    let u32_ = |b: &[u8], o: usize| Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?));
    let u16_ = |b: &[u8], o: usize| Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?));

    let mut pbi = [0usize; 6];
    if unsafe { NtQueryInformationProcess(p, 0, pbi.as_mut_ptr().cast(), 48, std::ptr::null_mut()) }
        < 0
    {
        return None;
    }
    let mut base_b = [0u8; 8];
    r(pbi[1] + 0x10, &mut base_b)?;
    let base = usize::from_le_bytes(base_b);

    let mut hdr = [0u8; 4096];
    r(base, &mut hdr)?;
    let pe = u32_(&hdr, 0x3c)? as usize;
    if hdr.get(pe..pe + 4) != Some(b"PE\0\0") || u16_(&hdr, pe + 24)? != 0x20b {
        return None;
    }
    let (imp_rva, imp_len) = (
        u32_(&hdr, pe + 144)? as usize,
        u32_(&hdr, pe + 148)? as usize,
    );
    let mut imp = vec![0u8; imp_len.min(1 << 20)];
    if imp_rva == 0 || imp.len() < 20 || r(base + imp_rva, &mut imp).is_none() {
        return None;
    }
    let (mut set_iat, mut begin_iat) = (0usize, 0usize);
    for d in imp.as_chunks::<20>().0 {
        let name_rva = u32_(d, 12)? as usize;
        if name_rva == 0 {
            break;
        }
        let mut dll = [0u8; 10];
        if r(base + name_rva, &mut dll).is_none() || !dll.eq_ignore_ascii_case(b"winmm.dll\0") {
            continue;
        }
        let (orig_rva, iat_rva) = (u32_(d, 0)? as usize, u32_(d, 16)? as usize);
        if orig_rva == 0 || iat_rva == 0 {
            return None;
        }
        for i in 0..256 {
            let mut tb = [0u8; 8];
            r(base + orig_rva + i * 8, &mut tb)?;
            let thunk = u64::from_le_bytes(tb);
            if thunk == 0 {
                break;
            }
            let mut sym = [0u8; 16];
            if thunk & (1 << 63) != 0 || r(base + thunk as usize + 2, &mut sym).is_none() {
                continue;
            }
            if sym.starts_with(b"timeSetEvent\0") {
                set_iat = iat_rva + i * 8;
            } else if sym.starts_with(b"timeBeginPeriod\0") {
                begin_iat = iat_rva + i * 8;
            }
        }
    }
    if set_iat == 0 || begin_iat == 0 {
        return None;
    }
    let sec_off = pe + 24 + u16_(&hdr, pe + 20)? as usize;
    let (mut set_site, mut begin_site, mut set_n, mut begin_n) = (0usize, 0usize, 0u32, 0u32);
    for i in 0..u16_(&hdr, pe + 6)? as usize {
        let s = hdr.get(sec_off + i * 40..sec_off + i * 40 + 40)?;
        let sz = u32_(s, 8)?.min(u32_(s, 16)?) as usize;
        if u32_(s, 36)? & 0x2000_0000 == 0 || !(6..=(32 << 20)).contains(&sz) {
            continue;
        }
        let va = u32_(s, 12)? as usize;
        let mut code = vec![0u8; sz];
        r(base + va, &mut code)?;
        for off in 0..code.len() - 5 {
            if code[off] == 0xFF && code[off + 1] == 0x15 {
                let disp = i32::from_le_bytes(code[off + 2..off + 6].try_into().ok()?) as isize;
                let dst = (va + off + 6).wrapping_add_signed(disp);
                if dst == set_iat {
                    (set_site, set_n) = (base + va + off, set_n + 1);
                } else if dst == begin_iat {
                    (begin_site, begin_n) = (base + va + off, begin_n + 1);
                }
            }
        }
    }
    if set_n != 1 || begin_n != 1 {
        return None;
    }
    let patches: [(usize, [u8; 6]); 2] = [
        (set_site, [0xB8, 0x01, 0x00, 0x00, 0x00, 0x90]),
        (begin_site, [0x31, 0xC0, 0x90, 0x90, 0x90, 0x90]),
    ];
    for &(a, _) in &patches {
        let mut live = [0u8; 2];
        r(a, &mut live)?;
        if live != [0xFF, 0x15] {
            return None;
        }
    }
    for (a, b) in patches {
        let (mut old, mut w) = (0u32, 0usize);
        if unsafe { VirtualProtectEx(p, a as _, 6, PAGE_EXECUTE_READWRITE, &mut old) } == 0 {
            return None;
        }
        let ok = unsafe { WriteProcessMemory(p, a as _, b.as_ptr().cast(), 6, &mut w) };
        unsafe {
            VirtualProtectEx(p, a as _, 6, old, &mut old);
            FlushInstructionCache(p, a as _, 6);
        }
        if ok == 0 || w != 6 {
            return None;
        }
    }
    Some(())
}

/// An anonymous pipe whose end `child_reads` (or the other) the child inherits.
fn pipe(child_reads: bool) -> Result<(OwnedHandle, OwnedHandle), String> {
    let (mut read, mut write) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: valid out pointers; neither end is inheritable until marked.
    if unsafe { CreatePipe(&mut read, &mut write, std::ptr::null(), 1 << 20) } == 0 {
        return Err(format!("CreatePipe: {}", std::io::Error::last_os_error()));
    }
    let (read, write) = unsafe {
        (
            OwnedHandle::from_raw_handle(read),
            OwnedHandle::from_raw_handle(write),
        )
    };
    let (child, ours) = if child_reads {
        (read, write)
    } else {
        (write, read)
    };
    // SAFETY: a handle this function created.
    if unsafe {
        SetHandleInformation(
            child.as_raw_handle(),
            HANDLE_FLAG_INHERIT,
            HANDLE_FLAG_INHERIT,
        )
    } == 0
    {
        return Err(format!(
            "SetHandleInformation: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok((child, ours))
}

pub(crate) fn duplicate(
    handle: HANDLE,
    target: HANDLE,
    access: u32,
    inherit: BOOL,
) -> Result<HANDLE, String> {
    let here = unsafe { GetCurrentProcess() };
    duplicate_from(here, handle, target, access, inherit)
}

pub(crate) fn duplicate_from(
    source: HANDLE,
    handle: HANDLE,
    target: HANDLE,
    access: u32,
    inherit: BOOL,
) -> Result<HANDLE, String> {
    let mut out = std::ptr::null_mut();
    let options = if access == 0 {
        DUPLICATE_SAME_ACCESS
    } else {
        0
    };
    let ok = unsafe { DuplicateHandle(source, handle, target, &mut out, access, inherit, options) };
    if ok == 0 {
        return Err(format!(
            "DuplicateHandle: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(out)
}

/// The current environment plus the child's contract, as a Unicode block.
fn environment(
    handles: &mut Vec<HANDLE>,
    role: PlayRole,
    told: Option<&OwnedHandle>,
    datagrams: Option<&OwnedHandle>,
) -> Result<Vec<u16>, String> {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let launch = crate::LAUNCH.get().unwrap();
    let mut block = Vec::new();
    // SAFETY: the process environment block, double-NUL terminated; freed below.
    unsafe {
        let env = GetEnvironmentStringsW();
        if env.is_null() {
            return Err(format!(
                "GetEnvironmentStringsW: {}",
                std::io::Error::last_os_error()
            ));
        }
        let mut len = 0;
        while *env.add(len) != 0 || *env.add(len + 1) != 0 {
            len += 1;
        }
        block.extend_from_slice(std::slice::from_raw_parts(env, len + 1));
        FreeEnvironmentStringsW(env);
    }
    let mut vars = vec![
        format!(
            "RENIUM_BRIDGE_HANDLES={},{},{}",
            handles[0] as usize, handles[1] as usize, handles[2] as usize
        ),
        format!(
            "RENIUM_PLAY_ROLE={}",
            if role == PlayRole::Server {
                "server"
            } else {
                "client"
            }
        ),
    ];
    for (name, handle) in [
        ("RENIUM_PLAYER_LINE", told),
        ("RENIUM_PLAYER_DATAGRAMS", datagrams),
    ] {
        if let Some(handle) = handle {
            let raw = handle.as_raw_handle();
            handles.push(raw);
            vars.push(format!("{name}={}", raw as usize));
        }
    }
    if role == PlayRole::Server
        && crate::luau::play_state() == renium_ipc::PlayState::Starting
        && let renium_ipc::PlayMode::Server { clients } = crate::luau::play_mode()
        && clients > renium_ipc::PLAYERS_PER_CALL
    {
        vars.push(format!("RENIUM_TEST_CLIENTS={clients}"));
    }
    vars.extend(
        launch
            .manifest
            .as_ref()
            .map(|m| format!("RENIUM_MANIFEST_PATH={m}")),
    );
    vars.extend(crate::d3d::wanted_luid().map(|l| format!("RENIUM_ADAPTER_LUID={l}")));
    vars.extend(launch.trace.as_ref().map(|t| {
        format!(
            "RENIUM_BRIDGE_TRACE={t}.{}.{}",
            std::process::id(),
            SEQ.fetch_add(1, Relaxed)
        )
    }));
    for var in vars {
        block.extend(var.encode_utf16().chain([0]));
    }
    block.push(0);
    Ok(block)
}

#[allow(clippy::too_many_arguments)]
unsafe fn play_child(
    role: PlayRole,
    app: *const u16,
    command: *mut u16,
    flags: u32,
    dir: *const u16,
    si: *const STARTUPINFOW,
    pi: *mut PROCESS_INFORMATION,
    told: Option<&OwnedHandle>,
    replace: Option<u8>,
) -> Result<(), String> {
    let (child_rx, shell_tx) = pipe(true)?;
    let (child_tx, shell_rx) = pipe(false)?;
    let shell = crate::LAUNCH.get().unwrap().parent as HANDLE;
    let here = unsafe { GetCurrentProcess() };
    let parent = unsafe { OwnedHandle::from_raw_handle(duplicate(shell, here, 0, TRUE)?) };
    let mut handles = vec![
        child_rx.as_raw_handle(),
        child_tx.as_raw_handle(),
        parent.as_raw_handle(),
    ];
    let relay = crate::sockets::relay::offer(role);
    let env = environment(&mut handles, role, told, relay.as_ref().map(|r| &r.file))?;
    let mut size = 0;
    // SAFETY: the standard two-call attribute list setup; `handles` outlives the launch.
    let mut list = unsafe {
        InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size);
        vec![0usize; size.div_ceil(size_of::<usize>())]
    };
    let attributes = list.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
    const STARTF_TITLEISAPPID: u32 = 0x0000_1000;
    let mut app_id: Vec<u16> = "Renium.Studio\0".encode_utf16().collect();
    let mut info: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    // SAFETY: as above; `si` is the caller's startup info, copied whole.
    let ok = unsafe {
        if InitializeProcThreadAttributeList(attributes, 1, 0, &mut size) == 0 {
            return Err(format!(
                "InitializeProcThreadAttributeList: {}",
                std::io::Error::last_os_error()
            ));
        }
        if UpdateProcThreadAttribute(
            attributes,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            handles.as_ptr() as *const c_void,
            size_of_val(&handles[..]),
            std::ptr::null_mut(),
            std::ptr::null(),
        ) == 0
        {
            let error = std::io::Error::last_os_error();
            DeleteProcThreadAttributeList(attributes);
            return Err(format!("UpdateProcThreadAttribute: {error}"));
        }
        info.StartupInfo = *si;
        info.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        if info.StartupInfo.dwFlags & STARTF_TITLEISAPPID == 0 {
            info.StartupInfo.lpTitle = app_id.as_mut_ptr();
            info.StartupInfo.dwFlags |= STARTF_TITLEISAPPID;
        }
        info.lpAttributeList = attributes;
        // Through this module's own import, where rbx follows the start of a test's processes.
        CreateProcessW(
            app,
            command,
            std::ptr::null(),
            std::ptr::null(),
            TRUE,
            flags | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
            env.as_ptr() as *const c_void,
            dir,
            &info.StartupInfo,
            pi,
        )
    };
    let error = std::io::Error::last_os_error();
    // SAFETY: the child holds its own copies now.
    unsafe { DeleteProcThreadAttributeList(attributes) };
    if ok == 0 {
        return Err(format!("CreateProcessW: {error}"));
    }
    let mut remote = [std::ptr::null_mut(); 3];
    let peer = (|| {
        let process = unsafe { (*pi).hProcess };
        let access = SYNCHRONIZE | PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION;
        // Only the server exchanges wake events with its players. Share its watcher handle.
        let local_access = if relay.is_some() {
            access | PROCESS_DUP_HANDLE
        } else {
            access
        };
        let local = Arc::new(unsafe {
            OwnedHandle::from_raw_handle(duplicate(process, here, local_access, FALSE)?)
        });
        remote[0] = duplicate(process, shell, access, FALSE)?;
        remote[1] = duplicate(shell_rx.as_raw_handle(), shell, 0, FALSE)?;
        remote[2] = duplicate(shell_tx.as_raw_handle(), shell, 0, FALSE)?;
        let [process, rx, tx] = remote.map(|h| h as u64);
        let peer = match replace {
            Some(number) => Message::ReplacePlayer {
                number,
                process,
                rx,
                tx,
            },
            None => Message::PlayPeer {
                role,
                process,
                rx,
                tx,
            },
        };
        if let Some(relay) = relay {
            // SAFETY: the player is still suspended. Its watcher starts below.
            relay.attach(unsafe { (*pi).dwProcessId }, local.clone());
        }
        if flags & CREATE_SUSPENDED == 0 && unsafe { ResumeThread((*pi).hThread) } == u32::MAX {
            return Err(format!("ResumeThread: {}", std::io::Error::last_os_error()));
        }
        let mut peers = PEERS.lock().unwrap();
        if role == PlayRole::Server && told.is_none() {
            server_running();
        }
        line(format_args!(
            "launch: {role:?} pid {} -> {peer:?}",
            unsafe { (*pi).dwProcessId }
        ));
        crate::worker::send(&renium_ipc::Frame {
            request: 0,
            document: 0,
            revision: 0,
            message: peer,
        })?;
        peers.push((role, local.clone()));
        std::thread::spawn(move || watch(role, local));
        Ok(())
    })();
    if peer.is_err() {
        unsafe {
            if role == PlayRole::Client {
                crate::sockets::relay::leave((*pi).dwProcessId, false);
            }
            for h in remote.into_iter().filter(|h| !h.is_null()) {
                DuplicateHandle(
                    shell,
                    h,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    0,
                    FALSE,
                    DUPLICATE_CLOSE_SOURCE,
                );
            }
            TerminateProcess((*pi).hProcess, 1);
            CloseHandle((*pi).hProcess);
            CloseHandle((*pi).hThread);
        }
    }
    peer
}

fn server_running() {
    // The server and its players have their own views. Edit can give its renderer back.
    if crate::headless::no_shell() {
        crate::headless::release_within(Duration::ZERO);
    }
    if crate::luau::play_state() == renium_ipc::PlayState::Starting {
        crate::luau::set_play(0, renium_ipc::PlayState::Running(crate::luau::play_mode()));
        // Edit can still have free pages from opening the place or from a Solo.
        crate::frame::test_loaded(false);
    }
}

unsafe extern "C" fn start(
    this: *mut c_void,
    program: *const c_void,
    args: *const c_void,
    mode: u32,
) {
    // SAFETY: the genuine export, saved before the slot was redirected.
    let genuine: Start = unsafe { std::mem::transmute(START.load(Relaxed)) };
    // SAFETY: the caller's live QString and QStringList.
    let (program_text, list) =
        unsafe { (crate::qt::borrowed(program), crate::qt::borrowed_list(args)) };
    if !program_text
        .replace('/', "\\")
        .eq_ignore_ascii_case(&host())
    {
        return unsafe { genuine(this, program, args, mode) };
    }
    // Studio's own arguments, quoted where they need it.
    let args = list
        .iter()
        .map(|a| {
            if a.is_empty() || a.contains(' ') {
                format!("\"{a}\"")
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    relaunch(&args);
}

/// The account request whose relaunch Studio is about to start.
static RELAUNCH: AtomicU64 = AtomicU64::new(0);

fn relaunch(args: &str) {
    line(format_args!("launch: relaunch requested {args}"));
    let _ = crate::worker::send(&renium_ipc::Frame {
        request: RELAUNCH.swap(0, Relaxed),
        document: 0,
        revision: 0,
        message: Message::RelaunchRequested { args },
    });
}

/// Run an account menu action of Studio, which ends in its relaunch (`start`). `switchUser`
/// actions exist only once Studio built its account menu: without it, request the relaunch
/// with the arguments Studio's switch builds.
pub fn account(request: u64, action: String, switch_to: Option<u64>) {
    RELAUNCH.store(request, Relaxed);
    let sent = crate::qt::on_main(move || match (crate::qt::trigger(&action), switch_to) {
        (Ok(()), _) => {}
        (Err(_), Some(id)) => relaunch(&format!("-accountswitching true -userid {id}")),
        (Err(e), None) => crate::luau::fail(RELAUNCH.swap(0, Relaxed), &e),
    });
    if let Err(e) = sent {
        crate::luau::fail(RELAUNCH.swap(0, Relaxed), &e);
    }
}

fn over(pid: u32) -> String {
    format!("ReniumMainLoopOver{pid}\0")
}

type BeginThread = unsafe extern "C" fn(usize, u32, usize, usize, u32, usize) -> usize;
type CreateThread = unsafe extern "system" fn(usize, usize, usize, usize, u32, usize) -> HANDLE;
static BEGIN_THREAD: AtomicUsize = AtomicUsize::new(0);
static CREATE_THREAD: AtomicUsize = AtomicUsize::new(0);
/// Address space for the stack of a thread. Studio's have 1 MB, which a test fills when its server gets
/// instances ready for the players that are some thousands deep.
const THREAD_STACK: usize = 4 << 20;

unsafe extern "C" fn begin_thread(
    security: usize,
    stack: u32,
    start: usize,
    data: usize,
    flags: u32,
    id: usize,
) -> usize {
    let stack = stack.max(THREAD_STACK as u32);
    let flags = flags | STACK_SIZE_PARAM_IS_A_RESERVATION;
    // SAFETY: the genuine import with the caller's own arguments, but for the address space.
    unsafe {
        std::mem::transmute::<usize, BeginThread>(BEGIN_THREAD.load(Relaxed))(
            security, stack, start, data, flags, id,
        )
    }
}

unsafe extern "system" fn create_thread(
    security: usize,
    stack: usize,
    start: usize,
    data: usize,
    flags: u32,
    id: usize,
) -> HANDLE {
    let stack = stack.max(THREAD_STACK);
    let flags = flags | STACK_SIZE_PARAM_IS_A_RESERVATION;
    // SAFETY: as above.
    unsafe {
        std::mem::transmute::<usize, CreateThread>(CREATE_THREAD.load(Relaxed))(
            security, stack, start, data, flags, id,
        )
    }
}

/// Studio's program leaves its main loop when the place is closed and its scripts have ended.
extern "C" fn main_loop() -> i32 {
    let mut code = 0;
    // SAFETY: the genuine import, which has this signature.
    let mut run = || unsafe {
        code = std::mem::transmute::<usize, extern "C" fn() -> i32>(MAIN_LOOP.load(Relaxed))()
    };
    // Studio goes down a tree of instances by calls in calls. On the 1 MB it has, moving one that is
    // some 3,000 deep was its end.
    match crate::task::Stack::new(64 << 20) {
        // SAFETY: Studio's own function, from which a panic does not come.
        Some(stack) => unsafe { stack.run(run) },
        None => run(),
    }
    // If aboutToQuit didn't tear down the runtime, main does it after exec returns.
    crate::spare::end_details();
    crate::headless::leave();
    crate::stacks::OVER.store(crate::headless::tested(), Relaxed);
    let name = over(std::process::id());
    unsafe { SetEvent(CreateEventA(std::ptr::null(), TRUE, FALSE, name.as_ptr())) };
    code
}

/// Whether `process` of a test ends within `ms`. Behind its main loop come only the program's own
/// clean-up and telemetry, for which Studio at times waits a second each, and once 28 in all.
unsafe fn ends(process: HANDLE, ms: u32) -> bool {
    unsafe {
        let name = over(GetProcessId(process));
        let over = CreateEventA(std::ptr::null(), TRUE, FALSE, name.as_ptr());
        let first = WaitForMultipleObjects(2, [process, over].as_ptr(), FALSE, ms);
        CloseHandle(over);
        if first == WAIT_FAILED {
            return WaitForSingleObject(process, ms) == WAIT_OBJECT_0;
        }
        first == WAIT_OBJECT_0
            || first == WAIT_OBJECT_0 + 1 && WaitForSingleObject(process, 1000) == WAIT_OBJECT_0
    }
}

/// Whether `process` of a test has yet to leave its main loop.
fn closes(process: HANDLE) -> bool {
    // SAFETY: the caller's open handle and an event of ours.
    unsafe {
        let name = over(GetProcessId(process));
        let over = CreateEventA(std::ptr::null(), TRUE, FALSE, name.as_ptr());
        let first = WaitForMultipleObjects(2, [process, over].as_ptr(), FALSE, 0);
        CloseHandle(over);
        first == WAIT_TIMEOUT
    }
}

/// The players of a test whose server closes, and how long each can take for itself and for a recording.
static LEAVING: Mutex<Vec<(Arc<OwnedHandle>, [Patience; 2])>> = Mutex::new(Vec::new());

/// Whether every player has closed or had its time for that, which begins with the first question. One
/// that nobody asked to close is only waited for while it records.
fn players_left(asked: bool) -> bool {
    let mut leaving = LEAVING.lock().unwrap();
    for (role, player) in PEERS.lock().unwrap().iter() {
        if *role == PlayRole::Client && !leaving.iter().any(|(p, _)| Arc::ptr_eq(p, player)) {
            let waits = [1, 10].map(|s| Patience::new(Duration::from_secs(s), worked(player)));
            leaving.push((player.clone(), waits));
        }
    }
    leaving.iter_mut().all(|(player, waits)| {
        let h = player.as_raw_handle();
        // SAFETY: a handle of ours that stays open.
        let films = crate::headless::captures(unsafe { GetProcessId(h) });
        !asked && !films || !closes(h) || waits[usize::from(films)].over(|| worked(player))
    })
}

/// The server of a test means to end its players' programs a second after it asked them to close, done
/// or not. But as it closes itself, that second is over at once, and the last lines of a player are
/// lost. Where other programs keep every processor busy, a recording takes longer still.
unsafe extern "system" fn terminate(process: HANDLE, code: u32) -> BOOL {
    // SAFETY: always sound.
    let own = process == unsafe { GetCurrentProcess() };
    if own && code != 0 {
        crate::stacks::ending(code, TERMINATE.load(Relaxed));
    }
    while !players_left(!own) {
        std::thread::sleep(Duration::from_millis(10));
    }
    if !own {
        crate::signin::before_terminating_player();
    }
    type Terminate = unsafe extern "system" fn(HANDLE, u32) -> BOOL;
    // SAFETY: the genuine import with its caller's arguments.
    unsafe { std::mem::transmute::<usize, Terminate>(TERMINATE.load(Relaxed))(process, code) }
}

fn worked(peer: &OwnedHandle) -> patience::Work {
    // SAFETY: open as long as it is here.
    unsafe { patience::process(peer.as_raw_handle(), std::ptr::null_mut()) }
}

/// A player can LeaveTest while the server keeps running. Give each process the same
/// time to finish cleanup after its main loop ends, then let its name and handles go.
fn watch(role: PlayRole, child: Arc<OwnedHandle>) {
    let process = child.as_raw_handle();
    let mut code = 0;
    unsafe {
        if !ends(process, INFINITE) {
            line(format_args!("launch: ending the {role:?}, which is done"));
            TerminateProcess(process, 0);
            WaitForSingleObject(process, 5000);
        }
        if role == PlayRole::Client {
            let clean = GetExitCodeProcess(process, &mut code) != 0 && code == 0;
            crate::sockets::relay::leave(GetProcessId(process), clean);
            PEERS
                .lock()
                .unwrap()
                .retain(|(_, p)| !Arc::ptr_eq(p, &child));
            return;
        }
        GetExitCodeProcess(process, &mut code);
    }
    // A server test ends with its server. A client it leaves has nothing left to play on.
    let crashed = code != 0 && crate::luau::play_state() != renium_ipc::PlayState::Stopping;
    line(format_args!("launch: the server ended with {code:#x}"));
    // If it died during the save, Studio must still get this process.
    // Reporting Stopped before the command would start a second server.
    drop(
        SERVER_TAKEN
            .wait_while(SERVER.lock().unwrap(), |s| s.is_some())
            .unwrap(),
    );
    let peers = std::mem::take(&mut *PEERS.lock().unwrap());
    let until = std::time::Instant::now() + Duration::from_secs(5);
    for (role, peer) in &peers {
        let h = peer.as_raw_handle();
        let left = until.saturating_duration_since(std::time::Instant::now());
        unsafe {
            if !ends(h, left.as_millis() as u32) {
                line(format_args!("launch: ending the {role:?} the server left"));
                crate::signin::before_terminating_player();
                TerminateProcess(h, 1);
                WaitForSingleObject(h, 5000);
            }
        }
    }
    line(format_args!(
        "launch: {} play processes exited",
        peers.len()
    ));
    crate::worker::server_ended();
    if crashed {
        let why = "The test ended because its server stopped working. Your place is as it was \
                   before the test.";
        crate::luau::fail(0, why);
    }
}

fn up(pid: u32) -> String {
    format!("ReniumTestPlaceOpen{pid}\0")
}

/// The event exists once the server opens its place. Edit signals it on Stop, even if a
/// script keeps the server from handling Studio's own message.
pub fn place_open() {
    let name = up(std::process::id());
    // SAFETY: NUL-terminated name. The event belongs to this server until it exits.
    let stop = unsafe { CreateEventA(std::ptr::null(), TRUE, FALSE, name.as_ptr()) } as usize;
    std::thread::spawn(move || {
        // SAFETY: the handle stays open for this process's one test.
        if unsafe { WaitForSingleObject(stop as HANDLE, INFINITE) } == WAIT_OBJECT_0 {
            crate::luau::stands::server_ends();
            crate::luau::due_threads::stop_server();
        }
    });
}

pub fn server_runs() -> bool {
    let peers = PEERS.lock().unwrap();
    let server = peers.iter().find(|p| p.0 == PlayRole::Server);
    // SAFETY: the process handle is ours.
    server.is_some_and(|(_, p)| unsafe { WaitForSingleObject(p.as_raw_handle(), 0) } != 0)
}

/// What the server of a test has worked.
pub fn server_worked() -> patience::Work {
    let peers = PEERS.lock().unwrap();
    let server = peers.iter().find(|p| p.0 == PlayRole::Server);
    server.map_or_else(Default::default, |(_, p)| worked(p))
}

/// Ends the server of a test: once its place is open only if `late`, as its scripts may still
/// save. False when there is none to end.
pub fn end_server(late: bool) -> bool {
    // Until Studio has asked for it, Stop must wait as for a start on demand.
    let mut pending = SERVER.lock().unwrap();
    if pending.is_some() && !late {
        return false;
    }
    let discarded = late && discard_server(&mut pending);
    let peers = PEERS.lock().unwrap();
    let server = peers.iter().find(|p| p.0 == PlayRole::Server);
    server.is_some_and(|(_, server)| unsafe {
        let h = server.as_raw_handle();
        let name = up(GetProcessId(h));
        let stop = OpenEventA(EVENT_MODIFY_STATE, FALSE, name.as_ptr());
        if !stop.is_null() {
            SetEvent(stop);
            CloseHandle(stop);
        } else {
            crate::signin::before_terminating_player();
        }
        (late || stop.is_null()) && TerminateProcess(h, 1) != 0
    }) || discarded
}

#[test]
fn each_player_gets_its_own_command() {
    let [first, closed, third] = [1, 2, 3].map(|number| {
        let (reader, writer) = pipe(true).unwrap();
        let player = Early(PROCESS_INFORMATION::default(), writer.into());
        EARLY.lock().unwrap().push_back((number, player));
        File::from(reader)
    });
    drop(closed);
    for (i, command) in ["first", "second", "third"].into_iter().enumerate() {
        let (number, _, sent) = early_player(command).unwrap();
        assert_eq!((number, sent), (i as u8 + 1, i != 1));
    }
    assert_eq!(std::io::read_to_string(first).unwrap(), "first");
    assert_eq!(std::io::read_to_string(third).unwrap(), "third");
}
