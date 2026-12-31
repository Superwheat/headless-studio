//! Headless window policy for every module mapped from the bundle.
//!
//! Each bundled module's `user32` window entry points are redirected before that module
//! runs: at attach for modules already mapped, and from the loader notification for later
//! ones such as Qt's `qwindows.dll`. A window that would be top-level is created
//! message-only (`HWND_MESSAGE` parent, no `WS_VISIBLE`) from the start, so it can never be
//! shown, enumerated as a top-level window or composed by DWM. Nothing is hidden or
//! reparented after creation. Native file dialogs and ownerless fatal installation errors
//! use the Renium owner. Other system message boxes are declined and traced.
use crate::iat::{Redirect, redirect};
use crate::speed::Speed;
use crate::trace::{self, line, wide};
use core::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};
use windows_sys::Win32::Foundation::{HWND, LPARAM, UNICODE_STRING};
use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleHandleExW, GetModuleHandleW, GetProcAddress,
};
use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
use windows_sys::Win32::System::ProcessStatus::K32EnumProcessModules;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::GetCurrentProcess;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::GUID;

type CreateW = unsafe extern "system" fn(
    u32,
    *const u16,
    *const u16,
    u32,
    i32,
    i32,
    i32,
    i32,
    HWND,
    HMENU,
    *mut c_void,
    *const c_void,
) -> HWND;
type CreateA = unsafe extern "system" fn(
    u32,
    *const u8,
    *const u8,
    u32,
    i32,
    i32,
    i32,
    i32,
    HWND,
    HMENU,
    *mut c_void,
    *const c_void,
) -> HWND;
type Show = unsafe extern "system" fn(HWND, i32) -> i32;
type CoCreate =
    unsafe extern "system" fn(*const GUID, *mut c_void, u32, *const GUID, *mut *mut c_void) -> i32;
type ShowModal = unsafe extern "system" fn(*mut c_void, HWND) -> i32;
type Reparent = unsafe extern "system" fn(HWND, HWND) -> HWND;
type FontEnumProc = unsafe extern "system" fn(*const LogFontW, *const c_void, u32, isize) -> i32;
type EnumFontFamiliesExW =
    unsafe extern "system" fn(*mut c_void, *mut LogFontW, FontEnumProc, isize, u32) -> i32;
type RegisterRawInputDevicesFn = unsafe extern "system" fn(*const RawInputDevice, u32, u32) -> i32;
type GetRawInputDataFn =
    unsafe extern "system" fn(*mut c_void, u32, *mut c_void, *mut u32, u32) -> u32;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RawInputDevice {
    usage_page: u16,
    usage: u16,
    flags: u32,
    target: HWND,
}

const RIDEV_REMOVE: u32 = 0x0000_0001;
const RIDEV_INPUTSINK: u32 = 0x0000_0100;
const RID_INPUT: u32 = 0x1000_0003;
const RIM_TYPEMOUSE: u32 = 0;
const RAWINPUT_MOUSE_LEN: usize = 48;

#[repr(C)]
#[derive(Clone, Copy)]
struct LogFontW {
    head: [u8; 28],
    face: [u16; 32],
}

static CREATE_W: AtomicUsize = AtomicUsize::new(0);
static CREATE_A: AtomicUsize = AtomicUsize::new(0);
static SHOW: AtomicUsize = AtomicUsize::new(0);
static SET_PARENT: AtomicUsize = AtomicUsize::new(0);
static FOREGROUND: AtomicUsize = AtomicUsize::new(0);
static FOCUS: AtomicUsize = AtomicUsize::new(0);
static IN_FRONT: AtomicUsize = AtomicUsize::new(0);
/// The tick in which no window was in front, plus one.
static NOBODY: AtomicU64 = AtomicU64::new(0);
static ENUM_FONTS: AtomicUsize = AtomicUsize::new(0);
static REGISTER_RAW_INPUT: AtomicUsize = AtomicUsize::new(0);
static GET_RAW_INPUT_DATA: AtomicUsize = AtomicUsize::new(0);
static CLIP_ACTIVE: AtomicBool = AtomicBool::new(false);
static LOCK_BY_RMB: AtomicBool = AtomicBool::new(false);
static RMB_HELD: AtomicBool = AtomicBool::new(false);
static RAW_FIRST_LOGGED: AtomicBool = AtomicBool::new(false);
static HOST_DIR: std::sync::OnceLock<String> = std::sync::OnceLock::new();
static CO_CREATE: AtomicUsize = AtomicUsize::new(0);
/// Each file dialog vtable whose `IModalWindow::Show` is redirected, and the original.
static SHOW_MODAL: std::sync::Mutex<Vec<(usize, usize)>> = std::sync::Mutex::new(Vec::new());
/// CLSID_FileOpenDialog and CLSID_FileSaveDialog in memory order.
const FILE_DIALOGS: [u128; 2] = [
    u128::from_le_bytes(*b"\x9c\x5a\x1c\xdc\x8a\xe8\xde\x4d\xa5\xa1\x60\xf8\x2a\x20\xae\xf7"),
    u128::from_le_bytes(*b"\xf3\xe2\xb4\xc0\x21\xba\x73\x47\x8d\xba\x33\x5e\xc9\x46\xeb\x8b"),
];

fn allow_raw_mouse(clip_active: bool, lock_by_rmb: bool, rmb_held: bool, shell_fg: bool) -> bool {
    shell_fg && clip_active && (!lock_by_rmb || rmb_held)
}

pub(crate) fn mouse_locked_active() -> bool {
    allow_raw_mouse(
        CLIP_ACTIVE.load(Acquire),
        LOCK_BY_RMB.load(Acquire),
        RMB_HELD.load(Acquire),
        true,
    )
}

pub(crate) fn on_play_button(button: u8, down: bool) {
    if button == 1 {
        RMB_HELD.store(down, Release);
    }
}

pub(crate) fn clear_mouse_lock() {
    let was = CLIP_ACTIVE.swap(false, AcqRel);
    LOCK_BY_RMB.store(false, Release);
    RMB_HELD.store(false, Release);
    RAW_FIRST_LOGGED.store(false, Release);
    if was {
        crate::luau::reply(
            0,
            renium_ipc::Message::PlayMouseLock {
                locked: false,
                by_rmb: false,
            },
        );
    }
}

/// (symbol, hook, saved original)
fn table(host: bool) -> [(&'static str, usize, Option<&'static AtomicUsize>); 13] {
    [
        (
            "CreateWindowExW",
            create_w as *const () as usize,
            Some(&CREATE_W),
        ),
        (
            "CreateWindowExA",
            create_a as *const () as usize,
            Some(&CREATE_A),
        ),
        ("ShowWindow", show as *const () as usize, Some(&SHOW)),
        (
            "SetParent",
            set_parent as *const () as usize,
            Some(&SET_PARENT),
        ),
        (
            "SetForegroundWindow",
            set_foreground as *const () as usize,
            Some(&FOREGROUND),
        ),
        ("SetFocus", set_focus as *const () as usize, Some(&FOCUS)),
        (
            "MessageBoxW",
            (if host { host_box_w } else { box_w }) as *const () as usize,
            None,
        ),
        ("MessageBoxA", box_a as *const () as usize, None),
        ("MessageBoxExW", box_ex_w as *const () as usize, None),
        ("ClipCursor", clip_cursor as *const () as usize, None),
        ("SetCursorPos", set_cursor_pos as *const () as usize, None),
        (
            "RegisterRawInputDevices",
            register_raw_input_devices as *const () as usize,
            Some(&REGISTER_RAW_INPUT),
        ),
        (
            "GetRawInputData",
            get_raw_input_data as *const () as usize,
            Some(&GET_RAW_INPUT_DATA),
        ),
    ]
}

/// Redirect window entry points in every bundled module now mapped, then watch loads.
///
/// # Safety
/// Under the loader lock during process attach.
pub unsafe fn attach() {
    // SAFETY: the host image.
    let host = unsafe { GetModuleHandleW(std::ptr::null()) };
    let path = trace::module_path(host);
    let dir = path[..path.rfind('\\').unwrap_or(0) + 1].to_ascii_lowercase();
    let _ = HOST_DIR.set(dir);
    let mut modules = vec![std::ptr::null_mut(); 1024];
    let mut needed = 0;
    // SAFETY: valid buffer; the loader lock keeps the list stable.
    unsafe {
        K32EnumProcessModules(
            GetCurrentProcess(),
            modules.as_mut_ptr(),
            (modules.len() * 8) as u32,
            &mut needed,
        )
    };
    modules.truncate(needed as usize / 8);
    for module in modules {
        let path = trace::module_path(module);
        // SAFETY: a mapped module.
        unsafe { consider(module as *const u8, &path) };
    }
    register_notification();
}

/// The caller has already folded case and separators.
pub(crate) fn bundled_name(path: &str) -> Option<&str> {
    path.strip_prefix(HOST_DIR.get()?.as_str())
}

pub(crate) fn bundled(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    bundled_name(&lower).is_some() && !lower.ends_with("\\webview2loader.dll")
}

/// # Safety
/// `module` is a mapped image whose imports are bound.
unsafe fn consider(module: *const u8, path: &str) {
    // SAFETY: caller contract; fs::consider filters to host, Qt5Core, and C/C++ runtimes.
    unsafe { crate::fs::consider(module, path) };
    if path
        .to_ascii_lowercase()
        .ends_with("\\nvmemmapstoragex.dll")
    {
        // SAFETY: mapped NVIDIA shader cache module with bound imports.
        unsafe { crate::d3d::consider_nv_cache(module, path) };
    }
    if !bundled(path) {
        return;
    }
    // SAFETY: caller contract.
    unsafe { crate::d3d::consider(module, path) };
    // SAFETY: as above.
    unsafe { crate::qt::consider(module, path) };
    // SAFETY: as above.
    unsafe { crate::launch::consider(module, path) };
    // SAFETY: as above.
    unsafe { crate::front::consider(module, path) };
    // SAFETY: as above.
    unsafe { crate::plugins::consider(module, path) };
    // SAFETY: as above.
    unsafe { crate::file_dialog::consider(module, path) };
    // SAFETY: as above.
    unsafe { crate::message_box::consider(module, path) };
    let qwindows = path.to_ascii_lowercase().ends_with("\\qwindows.dll");
    if qwindows && crate::headless::no_shell() && wine().is_none() && Speed::Fonts.on() {
        // SAFETY: only Qt's Windows platform plugin, before it creates the UI.
        let _ = unsafe {
            redirect(
                module,
                "gdi32.dll",
                "GetCharABCWidthsI",
                glyph_width as *const () as usize,
            )
        };
    }
    if qwindows && crate::headless::no_shell() {
        // SAFETY: a bundled platform plugin, before Qt creates the theme.
        unsafe { watch_palettes(module as usize) };
    }
    if qwindows
        && Speed::Fonts.on()
        && let Ok(Redirect::Done(genuine)) = unsafe {
            redirect(
                module,
                "gdi32.dll",
                "EnumFontFamiliesExW",
                enum_font_families_ex_w as *const () as usize,
            )
        }
    {
        ENUM_FONTS.store(genuine, Relaxed);
        line(format_args!("redirect EnumFontFamiliesExW in {path}"));
    }
    if qwindows
        && wine().is_some()
        && crate::headless::no_shell()
        && Speed::InFront.on()
        // SAFETY: as above.
        && let Ok(Redirect::Done(genuine)) =
            unsafe { redirect(module, "user32.dll", "GetForegroundWindow", in_front as *const () as usize) }
    {
        IN_FRONT.store(genuine, Release);
    }
    if qwindows && wine().is_some() && crate::headless::no_shell() {
        // SAFETY: as above.
        let _ = unsafe {
            redirect(
                module,
                "user32.dll",
                "GetKeyboardLayoutList",
                keyboards as *const () as usize,
            )
        };
    }
    if path.to_ascii_lowercase().ends_with("\\mimalloc.dll") && Speed::Mimalloc.on() {
        // SAFETY: mapped mimalloc image with bound exports.
        unsafe { tune_mimalloc(module) };
    }
    if crate::is_host_path(path) {
        if Speed::DebugText.on() {
            // SAFETY: caller contract.
            unsafe { crate::debug_text::attach(module) };
        }
        // SAFETY: caller contract; hook matches mimalloc's mi_option_set signature.
        if let Ok(Redirect::Done(genuine)) = unsafe {
            redirect(
                module,
                "mimalloc.dll",
                "mi_option_set",
                mi_option_set_hook as *const () as usize,
            )
        } {
            MI_OPTION_SET.store(genuine, Relaxed);
            line(format_args!("redirect mi_option_set in {path}"));
        }
        if let Ok(Redirect::Done(genuine)) = unsafe {
            redirect(
                module,
                "kernel32.dll",
                "VirtualProtect",
                crate::frame::virtual_protect_hook as *const () as usize,
            )
        } {
            crate::frame::set_virtual_protect(genuine);
            line(format_args!("redirect VirtualProtect in {path}"));
        }
        if Speed::InstanceCounter.on() {
            unsafe { hook_instance_counter(module, path) };
        }
    }
    // SAFETY: caller contract; the hook matches CoCreateInstance.
    if let Ok(Redirect::Done(genuine)) = unsafe {
        redirect(
            module,
            "ole32.dll",
            "CoCreateInstance",
            co_create as *const () as usize,
        )
    } {
        CO_CREATE.store(genuine, Relaxed);
        line(format_args!("redirect CoCreateInstance in {path}"));
    }
    // SAFETY: null requests the executable, independent of bundled DLLs.
    let host = unsafe { GetModuleHandleW(std::ptr::null()) };
    for (symbol, hook, original) in table(module == host.cast::<u8>()) {
        // SAFETY: caller contract; hooks match the user32 signatures.
        match unsafe { redirect(module, "user32.dll", symbol, hook) } {
            Ok(Redirect::Absent) => {}
            Ok(Redirect::Done(genuine)) => {
                if let Some(original) = original {
                    original.store(genuine, Relaxed);
                }
                line(format_args!("redirect {symbol} in {path}"));
            }
            Err(e) => trace::fault(crate::fault::IMPORT, &format!("{path}: {e}")),
        }
    }
}

#[repr(C)]
struct LoadedData {
    flags: u32,
    full_name: *const UNICODE_STRING,
    base_name: *const UNICODE_STRING,
    base: *mut c_void,
    size: u32,
}

type Notify = unsafe extern "system" fn(u32, *const LoadedData, *mut c_void);

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    fn LdrRegisterDllNotification(
        flags: u32,
        callback: Notify,
        context: *mut c_void,
        cookie: *mut *mut c_void,
    ) -> i32;
    fn NtQueryInformationProcess(
        process: *mut c_void,
        class: u32,
        info: *mut c_void,
        size: u32,
        written: *mut u32,
    ) -> i32;
}

/// The process that started the engine: the shell, or the edit engine for a test client.
fn launcher() -> u32 {
    static PID: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *PID.get_or_init(|| {
        // PROCESS_BASIC_INFORMATION; its last field is InheritedFromUniqueProcessId.
        let mut info = [0usize; 6];
        // SAFETY: ProcessBasicInformation (0) of this process into a buffer of its size.
        unsafe {
            NtQueryInformationProcess(
                GetCurrentProcess(),
                0,
                info.as_mut_ptr().cast(),
                48,
                std::ptr::null_mut(),
            )
        };
        info[5] as u32
    })
}

fn shell_pid() -> u32 {
    static PID: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *PID.get_or_init(|| {
        let parent = launcher();
        if crate::LAUNCH.get().is_none_or(|l| l.role.is_none()) || parent == 0 {
            return parent;
        }
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, parent) };
        if handle.is_null() {
            return parent;
        }
        let mut info = [0usize; 6];
        let status = unsafe {
            NtQueryInformationProcess(
                handle,
                0,
                info.as_mut_ptr().cast(),
                48,
                std::ptr::null_mut(),
            )
        };
        unsafe { CloseHandle(handle) };
        if status == 0 && info[5] != 0 {
            info[5] as u32
        } else {
            parent
        }
    })
}

fn shell_foreground() -> bool {
    let fg = unsafe { GetForegroundWindow() };
    if fg.is_null() {
        return false;
    }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(fg, &mut pid) != 0 && pid == shell_pid() }
}

fn patch_raw_input_devices(devices: &mut [RawInputDevice]) {
    for d in devices {
        if d.usage_page == 1 && d.usage == 2 && (d.flags & RIDEV_REMOVE) == 0 && !d.target.is_null()
        {
            d.flags |= RIDEV_INPUTSINK;
        }
    }
}

fn filter_raw_mouse_data(buf: &mut [u8], allow: bool) {
    if !allow
        && buf.len() >= RAWINPUT_MOUSE_LEN
        && u32::from_le_bytes(buf[0..4].try_into().unwrap()) == RIM_TYPEMOUSE
    {
        buf[0x1c..0x2c].fill(0);
    }
}

unsafe extern "system" fn clip_cursor(rect: *const c_void) -> i32 {
    let locked = !rect.is_null();
    let by_rmb = locked && RMB_HELD.load(Acquire);
    let prev = CLIP_ACTIVE.swap(locked, AcqRel);
    LOCK_BY_RMB.store(by_rmb, Release);
    if locked {
        RAW_FIRST_LOGGED.store(false, Release);
    }
    if trace::enabled() {
        line(format_args!(
            "ClipCursor locked={locked} by_rmb={by_rmb} from {}",
            caller()
        ));
    }
    if prev != locked || locked {
        crate::luau::reply(0, renium_ipc::Message::PlayMouseLock { locked, by_rmb });
    }
    1
}

unsafe extern "system" fn set_cursor_pos(_x: i32, _y: i32) -> i32 {
    1
}

unsafe extern "system" fn register_raw_input_devices(
    devices: *const RawInputDevice,
    count: u32,
    size: u32,
) -> i32 {
    let original: RegisterRawInputDevicesFn =
        unsafe { std::mem::transmute(REGISTER_RAW_INPUT.load(Relaxed)) };
    if !devices.is_null()
        && count > 0
        && count <= 64
        && size as usize == size_of::<RawInputDevice>()
    {
        let mut patched = unsafe { std::slice::from_raw_parts(devices, count as usize) }.to_vec();
        patch_raw_input_devices(&mut patched);
        let ok = unsafe { original(patched.as_ptr(), count, size) };
        if trace::enabled() {
            line(format_args!(
                "RegisterRawInputDevices count={count} ok={ok} d0=({},{},{:#x},{:?})",
                patched[0].usage_page, patched[0].usage, patched[0].flags, patched[0].target
            ));
        }
        return ok;
    }
    unsafe { original(devices, count, size) }
}

unsafe extern "system" fn get_raw_input_data(
    raw: *mut c_void,
    cmd: u32,
    data: *mut c_void,
    size: *mut u32,
    header_size: u32,
) -> u32 {
    let original: GetRawInputDataFn =
        unsafe { std::mem::transmute(GET_RAW_INPUT_DATA.load(Relaxed)) };
    let got = unsafe { original(raw, cmd, data, size, header_size) };
    if cmd == RID_INPUT
        && !data.is_null()
        && got != u32::MAX
        && (got as usize) >= RAWINPUT_MOUSE_LEN
    {
        let allow = mouse_locked_active() && shell_foreground();
        let slice = unsafe { std::slice::from_raw_parts_mut(data.cast::<u8>(), got as usize) };
        if trace::enabled()
            && allow
            && u32::from_le_bytes(slice[0..4].try_into().unwrap()) == RIM_TYPEMOUSE
            && !RAW_FIRST_LOGGED.swap(true, AcqRel)
        {
            let dx = i32::from_le_bytes(slice[0x24..0x28].try_into().unwrap());
            let dy = i32::from_le_bytes(slice[0x28..0x2c].try_into().unwrap());
            line(format_args!("GetRawInputData first mouse dx={dx} dy={dy}"));
        }
        filter_raw_mouse_data(slice, allow);
    }
    got
}

fn register_notification() {
    let mut cookie = std::ptr::null_mut();
    // SAFETY: documented ntdll entry point; the callback lives for the process lifetime.
    let status =
        unsafe { LdrRegisterDllNotification(0, on_load, std::ptr::null_mut(), &mut cookie) };
    if status != 0 {
        trace::fault(
            crate::fault::NOTIFY,
            &format!("LdrRegisterDllNotification {status:#x}"),
        );
    }
}

/// Runs under the loader lock after the module is mapped and bound, before its initializer.
unsafe extern "system" fn on_load(reason: u32, data: *const LoadedData, _: *mut c_void) {
    const LOADED: u32 = 1;
    if reason != LOADED || data.is_null() {
        return;
    }
    // SAFETY: the loader passes valid notification data.
    let (base, path) = unsafe {
        let data = &*data;
        let name = &*data.full_name;
        let text = std::slice::from_raw_parts(name.Buffer, name.Length as usize / 2);
        (
            data.base as *const u8,
            trace::plain(String::from_utf16_lossy(text)),
        )
    };
    line(format_args!("load {path}"));
    // SAFETY: mapped and bound, not yet initialized.
    unsafe { consider(base, &path) };
}

/// The module and RVA of the code that called the hook.
fn caller() -> String {
    let mut frames = [std::ptr::null_mut(); 8];
    // SAFETY: valid buffer.
    let n = unsafe { RtlCaptureStackBackTrace(1, 8, frames.as_mut_ptr(), std::ptr::null_mut()) };
    let own = caller as *const () as usize;
    let ours = |a: usize| {
        let mut m = std::ptr::null_mut();
        let mut o = std::ptr::null_mut();
        // SAFETY: lookups by address without changing reference counts.
        unsafe {
            let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
            GetModuleHandleExW(flags, a as *const u16, &mut m);
            GetModuleHandleExW(flags, own as *const u16, &mut o);
        }
        m == o
    };
    let Some(&address) = frames[..n as usize].iter().find(|&&f| !ours(f as usize)) else {
        return "?".into();
    };
    let mut module = std::ptr::null_mut();
    // SAFETY: lookup by address without changing reference counts.
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            address as *const u16,
            &mut module,
        )
    };
    let path = trace::module_path(module);
    let name = path.rsplit('\\').next().unwrap_or("?").to_owned();
    format!("{name}+{:#x}", address as usize - module as usize)
}

/// Top-level and owned windows become message-only. Children keep their parent.
fn policy(style: u32, parent: HWND) -> (u32, HWND, bool) {
    if style & WS_CHILD != 0 || parent == HWND_MESSAGE {
        (style, parent, false)
    } else {
        (style & !WS_VISIBLE, HWND_MESSAGE, true)
    }
}

// Qt asks about the same few glyphs hundreds of times while laying out the hidden window.
// Keep Windows' exact measurements for the same font on the same DC within one clock tick.
unsafe extern "system" fn glyph_width(
    dc: *mut c_void,
    first: u32,
    count: u32,
    list: *const u16,
    out: *mut windows_sys::Win32::Graphics::Gdi::ABC,
) -> i32 {
    use windows_sys::Win32::Graphics::Gdi::{ABC, GetCharABCWidthsI, GetCurrentObject, OBJ_FONT};
    type Width = ((usize, usize, u32, u64), ABC);
    static WIDTHS: std::sync::Mutex<[Option<Width>; 64]> = std::sync::Mutex::new([None; 64]);

    // SAFETY: Qt calls GetCharABCWidthsI with room for count ABCs. Only reuse a
    // single glyph given by index, and only after a successful Windows measurement.
    unsafe {
        if count != 1 || !list.is_null() || out.is_null() {
            return GetCharABCWidthsI(dc, first, count, list, out);
        }
        let font = GetCurrentObject(dc, OBJ_FONT as u32);
        let key = (dc as usize, font as usize, first, GetTickCount64());
        let index = first as usize % 64;
        if let Some((old, abc)) = WIDTHS.lock().unwrap()[index]
            && old == key
        {
            *out = abc;
            return 1;
        }
        let ok = GetCharABCWidthsI(dc, first, count, list, out);
        if ok != 0 {
            WIDTHS.lock().unwrap()[index] = Some((key, *out));
        }
        ok
    }
}

struct FontFilter {
    orig_proc: FontEnumProc,
    orig_lparam: isize,
}

fn keep_qt_font_face(face: &[u16]) -> bool {
    let end = face.iter().position(|&c| c == 0).unwrap_or(face.len());
    let name = &face[..end];
    let eq = |lit: &[u8]| {
        name.len() == lit.len()
            && name
                .iter()
                .zip(lit)
                .all(|(&u, &b)| u < 128 && (u as u8).eq_ignore_ascii_case(&b))
    };
    let starts = |lit: &[u8]| {
        name.len() >= lit.len()
            && name[..lit.len()]
                .iter()
                .zip(lit)
                .all(|(&u, &b)| u < 128 && (u as u8).eq_ignore_ascii_case(&b))
    };
    eq(b"segoe ui") || eq(b"ms shell dlg 2") || starts(b"source sans pro")
}

unsafe extern "system" fn filter_font_enum(
    lf: *const LogFontW,
    tm: *const c_void,
    font_type: u32,
    lparam: isize,
) -> i32 {
    let ctx = unsafe { &*(lparam as *const FontFilter) };
    if lf.is_null() || !keep_qt_font_face(unsafe { &(*lf).face }) {
        return 1;
    }
    unsafe { (ctx.orig_proc)(lf, tm, font_type, ctx.orig_lparam) }
}

unsafe extern "system" fn enum_font_families_ex_w(
    hdc: *mut c_void,
    lf: *mut LogFontW,
    proc: FontEnumProc,
    lparam: isize,
    flags: u32,
) -> i32 {
    let genuine: EnumFontFamiliesExW = unsafe { std::mem::transmute(ENUM_FONTS.load(Relaxed)) };
    if !lf.is_null() && unsafe { (*lf).face[0] } == 0 {
        let mut ctx = FontFilter {
            orig_proc: proc,
            orig_lparam: lparam,
        };
        return unsafe { genuine(hdc, lf, filter_font_enum, (&raw mut ctx) as isize, flags) };
    }
    unsafe { genuine(hdc, lf, proc, lparam, flags) }
}

unsafe extern "system" fn create_w(
    ex: u32,
    class: *const u16,
    title: *const u16,
    style: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    parent: HWND,
    menu: HMENU,
    instance: *mut c_void,
    param: *const c_void,
) -> HWND {
    let (new_style, new_parent, headless) = policy(style, parent);
    if headless {
        await_home();
    }
    // SAFETY: original user32 export saved at redirection.
    let original: CreateW = unsafe { std::mem::transmute(CREATE_W.load(Relaxed)) };
    let hwnd = unsafe {
        original(
            ex, class, title, new_style, x, y, w, h, new_parent, menu, instance, param,
        )
    };
    if none_made(hwnd.is_null()) {
        no_windows()
    }
    if trace::enabled() {
        // SAFETY: class and title follow the CreateWindowExW contract.
        let (class, title) = unsafe { (wide(class), wide(title)) };
        line(format_args!(
            "CreateWindowExW {} class={class:?} title={title:?} style={style:#x} ex={ex:#x} parent={parent:?} {w}x{h} -> {hwnd:?} from {}",
            if headless { "message-only" } else { "child" },
            caller()
        ));
    }
    hwnd
}

/// Whether this is one of so many windows in a row that were not made that there will be none. Qt does
/// not take no for an answer: it asks for the same one again, each time from within the last, until its
/// stack is full.
fn none_made(failed: bool) -> bool {
    thread_local!(static IN_A_ROW: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });
    let so_far = if failed { IN_A_ROW.get() + 1 } else { 0 };
    IN_A_ROW.set(so_far);
    so_far >= 200
}

fn no_windows() -> ! {
    let why = std::io::Error::last_os_error();
    let wine = if wine().is_some() {
        " (Wine makes none without its graphics driver, which the Linux package sets up)"
    } else {
        ""
    };
    trace::fault(
        crate::worker::code::WINDOWS,
        &format!(
            "the system makes no windows for Studio, which needs some even without a screen: {why}{wine}"
        ),
    )
}

unsafe extern "system" fn create_a(
    ex: u32,
    class: *const u8,
    title: *const u8,
    style: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    parent: HWND,
    menu: HMENU,
    instance: *mut c_void,
    param: *const c_void,
) -> HWND {
    let (new_style, new_parent, headless) = policy(style, parent);
    if headless {
        await_home();
    }
    // SAFETY: original user32 export saved at redirection.
    let original: CreateA = unsafe { std::mem::transmute(CREATE_A.load(Relaxed)) };
    let hwnd = unsafe {
        original(
            ex, class, title, new_style, x, y, w, h, new_parent, menu, instance, param,
        )
    };
    if trace::enabled() {
        line(format_args!(
            "CreateWindowExA {} style={style:#x} parent={parent:?} -> {hwnd:?} from {}",
            if headless { "message-only" } else { "child" },
            caller()
        ));
    }
    hwnd
}

unsafe extern "system" fn show(hwnd: HWND, command: i32) -> i32 {
    // SAFETY: original user32 export saved at redirection.
    let original: Show = unsafe { std::mem::transmute(SHOW.load(Relaxed)) };
    if trace::enabled() {
        // SAFETY: plain user32 query.
        let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
        line(format_args!(
            "ShowWindow {hwnd:?} cmd={command} root={root:?} from {}",
            caller()
        ));
    }
    // SAFETY: forwards the call; message-only windows never become visible, so they need not become active either.
    unsafe {
        let quiet = command == SW_SHOW || command == SW_SHOWNORMAL;
        let quiet = quiet && takes_foreground() && IsWindowVisible(GetAncestor(hwnd, GA_ROOT)) == 0;
        let shown = original(hwnd, if quiet { SW_SHOWNOACTIVATE } else { command });
        NOBODY.store(0, Relaxed);
        shown
    }
}

/// The build name of the Wine this runs under, nothing on Windows. That of linux/ ends in "(Renium)".
pub(crate) fn wine() -> Option<&'static [u8]> {
    // Nobody waits for another's answer here: the lookup takes the loader's lock, and a hook asks
    // while it holds that.
    static BUILD: AtomicUsize = AtomicUsize::new(0);
    const WINDOWS: usize = 1;
    let mut build = BUILD.load(Relaxed);
    if build == 0 {
        // SAFETY: plain lookups of an export of Wine's ntdll.dll, whose text stays.
        let asked = unsafe {
            let ntdll = GetModuleHandleW(windows_sys::core::w!("ntdll.dll"));
            GetProcAddress(ntdll, windows_sys::core::s!("wine_get_build_id")).map(|build| {
                let build: extern "C" fn() -> *const std::ffi::c_char = std::mem::transmute(build);
                build() as usize
            })
        };
        build = asked.unwrap_or(WINDOWS);
        BUILD.store(build, Relaxed);
    }
    // SAFETY: Wine's own text.
    (build != WINDOWS).then(|| unsafe { std::ffi::CStr::from_ptr(build as _) }.to_bytes())
}

/// Windows gives the foreground to a message-only window of a program that the one in front has started, Wine to every
/// one that asks for the first time. Each engine start would then take the keyboard from Renium's window, or from what
/// the person works in, until they click into it. The Wine of linux/ is cured of it.
fn takes_foreground() -> bool {
    !wine_of_ours()
}

/// The Wine of linux/, which says so in its build name.
pub(crate) fn wine_of_ours() -> bool {
    wine().is_some_and(|build| build.ends_with(b"(Renium)"))
}

/// Qt asks with each control it styles whether its window is in front, 4,000 times while a place
/// opens. While no window is, Wine asks its server each time.
unsafe extern "system" fn in_front() -> HWND {
    // SAFETY: plain queries; the original user32 export was saved at redirection.
    unsafe {
        let now = GetTickCount64() + 1;
        if NOBODY.load(Relaxed) == now {
            return std::ptr::null_mut();
        }
        let original: unsafe extern "system" fn() -> HWND =
            std::mem::transmute(IN_FRONT.load(Acquire));
        let front = original();
        NOBODY.store(if front.is_null() { now } else { 0 }, Relaxed);
        front
    }
}

/// Qt looks for a keyboard that writes from right to left, whose Ctrl and Shift turn a text around.
/// Wine names every one there is and reads each from its registry; without a window nobody has any.
unsafe extern "system" fn keyboards(_: i32, _: *mut c_void) -> i32 {
    0
}

/// Wine's desktop comes up in two steps. A thread that asks for the home of message-only windows
/// between them is told of none and never asks again: its hidden windows would be on the desktop.
fn await_home() {
    static UP: std::sync::Once = std::sync::Once::new();
    if wine().is_none() {
        return;
    }
    UP.call_once(|| {
        // SAFETY: a window of a thread that ends with this question.
        let up = || unsafe {
            let (class, null) = (windows_sys::core::w!("STATIC"), std::ptr::null_mut());
            let hwnd = CreateWindowExW(
                0,
                class,
                class,
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null,
                null,
                null,
            );
            GetAncestor(hwnd, GA_PARENT) != GetDesktopWindow()
        };
        for tries in 0..500 {
            if std::thread::spawn(up).join().unwrap_or(true) {
                if tries > 0 {
                    line(format_args!("Wine's desktop was there after {tries} looks"));
                }
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    });
}

unsafe extern "system" fn set_foreground(hwnd: HWND) -> i32 {
    // SAFETY: plain queries; the original user32 export was saved at redirection.
    unsafe {
        if takes_foreground() && IsWindowVisible(hwnd) == 0 {
            return 0;
        }
        let original: unsafe extern "system" fn(HWND) -> i32 =
            std::mem::transmute(FOREGROUND.load(Relaxed));
        let done = original(hwnd);
        NOBODY.store(0, Relaxed);
        done
    }
}

/// In a thread without an active window the frame of the window asked for gets the foreground, too.
unsafe extern "system" fn set_focus(hwnd: HWND) -> HWND {
    // SAFETY: plain queries; the original user32 export was saved at redirection.
    unsafe {
        if takes_foreground() && IsWindowVisible(hwnd) == 0 && GetActiveWindow().is_null() {
            return std::ptr::null_mut();
        }
        let original: unsafe extern "system" fn(HWND) -> HWND =
            std::mem::transmute(FOCUS.load(Relaxed));
        let done = original(hwnd);
        NOBODY.store(0, Relaxed);
        done
    }
}

/// Qt detaches a native child to top level with `SetParent(hwnd, NULL)`. The creation policy
/// applies to that request as well: the window becomes message-only, never desktop-level.
unsafe extern "system" fn set_parent(hwnd: HWND, parent: HWND) -> HWND {
    // SAFETY: original user32 export saved at redirection.
    let original: Reparent = unsafe { std::mem::transmute(SET_PARENT.load(Relaxed)) };
    let target = if parent.is_null() {
        HWND_MESSAGE
    } else {
        parent
    };
    // SAFETY: forwards the call with the policy applied to a desktop-level request. Another Wine gives the keyboard to
    // a pop-up that moves into a hidden window, as every message box of the engine does: it goes straight back.
    let previous = unsafe {
        let front = takes_foreground().then(|| GetForegroundWindow());
        let previous = original(hwnd, target);
        if let Some(front) = front.filter(|&front| front != GetForegroundWindow()) {
            SetForegroundWindow(front);
        }
        previous
    };
    if trace::enabled() {
        line(format_args!(
            "SetParent {hwnd:?} to {parent:?}{} from {}",
            if parent.is_null() {
                " -> message-only"
            } else {
                ""
            },
            caller()
        ));
    }
    previous
}

/// Qt's native file dialog shows itself with `IModalWindow::Show(owner)`, slot 3 of every
/// file dialog interface. Its vtable is the system class's own, so the slot is redirected
/// once per class.
unsafe extern "system" fn co_create(
    clsid: *const GUID,
    outer: *mut c_void,
    context: u32,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    // SAFETY: original ole32 export saved at redirection.
    let original: CoCreate = unsafe { std::mem::transmute(CO_CREATE.load(Relaxed)) };
    let hr = unsafe { original(clsid, outer, context, iid, out) };
    // SAFETY: a non-null CLSID per the CoCreateInstance contract.
    if hr < 0
        || clsid.is_null()
        || !FILE_DIALOGS.contains(&unsafe { clsid.cast::<u128>().read_unaligned() })
    {
        return hr;
    }
    // SAFETY: a created COM object starts with its vtable pointer.
    const MODAL: crate::d3d::Guid = crate::d3d::Guid(
        0xb4db1657,
        0x70d7,
        0x485e,
        [0x8e, 0x3e, 0x6f, 0xcb, 0x5a, 0x5c, 0x18, 0x02],
    );
    let Some(dialog) = (unsafe { crate::d3d::query(*out, &MODAL) }) else {
        return hr;
    };
    let slot = unsafe { dialog.cast::<*mut usize>().read().add(3) };
    let mut list = SHOW_MODAL.lock().unwrap_or_else(|e| e.into_inner());
    if !list.iter().any(|&(v, _)| v == slot as usize) {
        let mut old = 0;
        // SAFETY: one pointer-sized slot of the class's vtable in its image.
        unsafe {
            if VirtualProtect(slot.cast(), 8, PAGE_READWRITE, &mut old) != 0 {
                list.push((slot as usize, slot.read()));
                slot.write(show_modal as *const () as usize);
                VirtualProtect(slot.cast(), 8, old, &mut old);
            }
        }
    }
    drop(list);
    unsafe { crate::d3d::release(dialog) };
    hr
}

unsafe extern "system" fn show_modal(dialog: *mut c_void, owner: HWND) -> i32 {
    // A native picker outside the Qt file prompts has no user to close it in headless.
    if crate::headless::no_shell() {
        return 0x8007_04c7_u32 as i32; // HRESULT_FROM_WIN32(ERROR_CANCELLED)
    }
    // SAFETY: `dialog` is a file dialog interface whose slot 3 was redirected.
    let slot = unsafe { dialog.cast::<*mut usize>().read().add(3) } as usize;
    let original = SHOW_MODAL
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find_map(|&(v, f)| (v == slot).then_some(f))
        .expect("redirected vtable");
    let shown = self::owner(owner);
    line(format_args!(
        "file dialog Show owner {owner:?} -> {shown:?} from {}",
        caller()
    ));
    // SAFETY: the class's own Show, with an owner window.
    unsafe { std::mem::transmute::<usize, ShowModal>(original)(dialog, shown) }
}

/// Studio shows a native dialog over the window it acts for, which here is a message-only
/// engine window (or none). The Renium window the user acts in stands for it: the root
/// owner of the shell's topmost visible window. The system then places the dialog over it
/// and disables it while the dialog is up, as it does Studio's.
fn owner(owner: HWND) -> HWND {
    let mut pid = 0;
    // SAFETY: plain user32 and kernel32 queries.
    unsafe {
        if !owner.is_null()
            && GetWindowThreadProcessId(owner, &mut pid) != 0
            && pid != GetCurrentProcessId()
        {
            return owner;
        }
    }
    unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> i32 {
        // SAFETY: `data` is the search state below.
        let (shell, found) = unsafe { &mut *(data as *mut (u32, HWND)) };
        let mut pid = 0;
        // SAFETY: plain user32 queries on an enumerated window.
        unsafe {
            if GetWindowThreadProcessId(hwnd, &mut pid) != 0
                && pid == *shell
                && IsWindowVisible(hwnd) != 0
            {
                *found = GetAncestor(hwnd, GA_ROOTOWNER);
                return 0;
            }
        }
        1
    }
    let mut search = (launcher(), owner);
    // SAFETY: the callback reads the search state only during the call.
    unsafe { EnumWindows(Some(each), &mut search as *mut _ as LPARAM) };
    search.1
}

/// The answer that declines a message box of the given type.
fn decline(kind: u32) -> i32 {
    match kind & 0xF {
        0x0 => IDOK,    // MB_OK
        0x2 => IDABORT, // MB_ABORTRETRYIGNORE
        0x4 => IDNO,    // MB_YESNO
        _ => IDCANCEL,  // OKCANCEL, YESNOCANCEL, RETRYCANCEL, CANCELTRYCONTINUE
    }
}

unsafe extern "system" fn host_box_w(
    parent: HWND,
    text: *const u16,
    caption: *const u16,
    kind: u32,
) -> i32 {
    // On startup Studio reports a missing connection here, then exits without
    // sending anything else that would tell why.
    if kind & MB_TYPEMASK == MB_OK {
        // SAFETY: the caller's message is NUL-terminated.
        let detail = unsafe { wide(text) };
        // Another start goes through once Roblox answers again.
        if crate::signin::ahead() && crate::net::hold::unanswered() {
            trace::fault(crate::worker::code::START, &detail);
        }
        if crate::headless::no_shell() {
            let _ = crate::worker::reply(
                0,
                renium_ipc::Message::BackendFault {
                    code: crate::fault::HOST,
                    detail: &detail,
                },
            );
        }
    }
    // CorruptedInstallationDialog passes a translated detail to MessageBoxW with the
    // system's default error caption and OK. Never show an unowned backend window.
    if parent.is_null() && caption.is_null() && kind == MB_ICONERROR {
        let shell = owner(parent);
        if !shell.is_null() {
            // SAFETY: the caller's wide string and the visible shell on this desktop.
            // This DLL's user32 imports are excluded from the redirects in bundled().
            return unsafe { MessageBoxW(shell, text, caption, kind) };
        }
    }
    // SAFETY: same contract as MessageBoxW.
    unsafe { box_w(parent, text, caption, kind) }
}

unsafe extern "system" fn box_w(_: HWND, text: *const u16, caption: *const u16, kind: u32) -> i32 {
    let answer = decline(kind);
    if trace::enabled() {
        // SAFETY: message box strings are NUL-terminated.
        let (text, caption) = unsafe { (wide(text), wide(caption)) };
        line(format_args!(
            "MessageBoxW declined ({answer}) caption={caption:?} text={text:?} from {}",
            caller()
        ));
    }
    answer
}

unsafe extern "system" fn box_ex_w(
    owner: HWND,
    text: *const u16,
    caption: *const u16,
    kind: u32,
    _: u16,
) -> i32 {
    // SAFETY: same contract as MessageBoxW.
    unsafe { box_w(owner, text, caption, kind) }
}

unsafe extern "system" fn box_a(_: HWND, text: *const u8, caption: *const u8, kind: u32) -> i32 {
    let read = |p: *const u8| {
        if p.is_null() {
            String::new()
        } else {
            // SAFETY: NUL-terminated ANSI text.
            unsafe { std::ffi::CStr::from_ptr(p.cast()) }
                .to_string_lossy()
                .into_owned()
        }
    };
    let answer = decline(kind);
    if trace::enabled() {
        line(format_args!(
            "MessageBoxA declined ({answer}) caption={:?} text={:?} from {}",
            read(caption),
            read(text),
            caller()
        ));
    }
    answer
}

static IC_ORIG: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];
static IC_CACHE: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
const IC_BYTES: usize = 0x88;

unsafe fn is_ic_name(name: *const u16) -> bool {
    !name.is_null()
        && b"RobloxStudio_"
            .iter()
            .enumerate()
            .all(|(i, &b)| unsafe { *name.add(i) } == u16::from(b))
        && unsafe { *name.add(13) != 0 }
}

unsafe fn ic_once(
    slot: usize,
    rel: usize,
    exists: bool,
    make: impl FnOnce() -> *mut c_void,
) -> *mut c_void {
    use std::sync::atomic::Ordering::{AcqRel, Acquire};
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, SetLastError};
    let cur = IC_CACHE[slot].load(Acquire);
    if cur != 0 {
        if exists {
            unsafe { SetLastError(ERROR_ALREADY_EXISTS) };
        }
        return cur as *mut c_void;
    }
    let h = make();
    if !h.is_null()
        && let Err(prev) = IC_CACHE[slot].compare_exchange(0, h as usize, AcqRel, Acquire)
    {
        let drop_fn: unsafe extern "system" fn(*mut c_void) -> i32 =
            unsafe { std::mem::transmute(IC_ORIG[rel].load(Relaxed)) };
        unsafe { drop_fn(h) };
        if exists {
            unsafe { SetLastError(ERROR_ALREADY_EXISTS) };
        }
        return prev as *mut c_void;
    }
    h
}

/// Studio counts its instances for its crash reports in memory all of them share. One that is ended
/// while it holds the lock leaves it taken for good: every start after it waits 5 s, again and
/// again. So the lock and the memory of an engine have no name.
unsafe extern "system" fn ic_mutex(sa: *const c_void, own: i32, name: *const u16) -> *mut c_void {
    let f: unsafe extern "system" fn(*const c_void, i32, *const u16) -> *mut c_void =
        unsafe { std::mem::transmute(IC_ORIG[2].load(Relaxed)) };
    if sa.is_null() && own == 0 && unsafe { is_ic_name(name) } {
        return unsafe { ic_once(0, 0, true, || f(sa, 0, std::ptr::null())) };
    }
    unsafe { f(sa, own, name) }
}

unsafe extern "system" fn ic_mapping(
    file: *mut c_void,
    sa: *const c_void,
    prot: u32,
    hi: u32,
    lo: u32,
    name: *const u16,
) -> *mut c_void {
    let f: unsafe extern "system" fn(
        *mut c_void,
        *const c_void,
        u32,
        u32,
        u32,
        *const u16,
    ) -> *mut c_void = unsafe { std::mem::transmute(IC_ORIG[3].load(Relaxed)) };
    if file == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE
        && sa.is_null()
        && hi == 0
        && lo == IC_BYTES as u32
        && unsafe { is_ic_name(name) }
    {
        return unsafe { ic_once(1, 0, true, || f(file, sa, prot, 0, lo, std::ptr::null())) };
    }
    unsafe { f(file, sa, prot, hi, lo, name) }
}

unsafe extern "system" fn ic_map(
    m: *mut c_void,
    acc: u32,
    hi: u32,
    lo: u32,
    n: usize,
) -> *mut c_void {
    let f: unsafe extern "system" fn(*mut c_void, u32, u32, u32, usize) -> *mut c_void =
        unsafe { std::mem::transmute(IC_ORIG[4].load(Relaxed)) };
    let map = IC_CACHE[1].load(std::sync::atomic::Ordering::Acquire);
    if map != 0 && m as usize == map && hi == 0 && lo == 0 && n == IC_BYTES {
        return unsafe { ic_once(2, 1, false, || f(m, acc, 0, 0, n)) };
    }
    unsafe { f(m, acc, hi, lo, n) }
}

unsafe extern "system" fn ic_unmap(base: *const c_void) -> i32 {
    if IC_CACHE[2].load(std::sync::atomic::Ordering::Acquire) == base as usize && !base.is_null() {
        return 1;
    }
    let f: unsafe extern "system" fn(*const c_void) -> i32 =
        unsafe { std::mem::transmute(IC_ORIG[1].load(Relaxed)) };
    unsafe { f(base) }
}

unsafe extern "system" fn ic_close(h: *mut c_void) -> i32 {
    use std::sync::atomic::Ordering::Acquire;
    let v = h as usize;
    if v != 0 && (v == IC_CACHE[0].load(Acquire) || v == IC_CACHE[1].load(Acquire)) {
        return 1;
    }
    let f: unsafe extern "system" fn(*mut c_void) -> i32 =
        unsafe { std::mem::transmute(IC_ORIG[0].load(Relaxed)) };
    unsafe { f(h) }
}

unsafe fn hook_instance_counter(module: *const u8, path: &str) {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    let k32 = unsafe { GetModuleHandleA(c"kernel32.dll".as_ptr().cast()) };
    if k32.is_null() {
        return;
    }
    let hooks: [(&std::ffi::CStr, usize); 5] = [
        (c"CloseHandle", ic_close as *const () as usize),
        (c"UnmapViewOfFile", ic_unmap as *const () as usize),
        (c"CreateMutexW", ic_mutex as *const () as usize),
        (c"CreateFileMappingW", ic_mapping as *const () as usize),
        (c"MapViewOfFile", ic_map as *const () as usize),
    ];
    for (i, (sym, _)) in hooks.iter().enumerate() {
        let Some(p) = (unsafe { GetProcAddress(k32, sym.as_ptr().cast()) }) else {
            return;
        };
        IC_ORIG[i].store(p as usize, Relaxed);
    }
    for (i, (sym, hook)) in hooks.into_iter().enumerate() {
        let name = sym.to_str().unwrap_or("");
        if let Ok(Redirect::Done(genuine)) = unsafe { redirect(module, "kernel32.dll", name, hook) }
        {
            IC_ORIG[i].store(genuine, Relaxed);
            line(format_args!("redirect {name} in {path}"));
        }
    }
}

static REFRESH_PALETTES: AtomicUsize = AtomicUsize::new(0);
static QWINDOWS: AtomicUsize = AtomicUsize::new(0);

unsafe fn watch_palettes(base: usize) {
    // This QWindowsTheme::refreshPalettes overwrites owned pointers on every theme
    // notification. Match the exact qwindows build (CodeView GUID) and untouched prologue.
    const GUID: [u8; 16] = 0x77f100f1_b512_b940_be57_97796d16405du128.to_be_bytes();
    const START: [u8; 15] = [
        0x40, 0x55, 0x57, 0x48, 0x8d, 0x6c, 0x24, 0xb1, 0x48, 0x81, 0xec, 0x98, 0, 0, 0,
    ];
    // SAFETY: mapped PE. The first 15 bytes are whole position-independent instructions.
    unsafe {
        let nt = base + *((base + 0x3c) as *const u32) as usize;
        if *((nt + 8) as *const u32) == 0x6a864e67
            && *((nt + 0x50) as *const u32) == 0x16f000
            && *((base + 0x12e0e0) as *const [u8; 16]) == GUID
            && *((base + 0x32800) as *const [u8; 15]) == START
            && QWINDOWS.compare_exchange(0, base, Relaxed, Relaxed).is_ok()
        {
            crate::frame::detour(
                base + 0x32800,
                START.len(),
                refresh_palettes as *const () as usize,
                &REFRESH_PALETTES,
            );
        }
    }
}

unsafe extern "C-unwind" fn refresh_palettes(theme: usize) {
    static GENERATION: AtomicUsize = AtomicUsize::new(0);
    // SAFETY: this build's theme constructor zeros the 17 slots before its first refresh.
    // Its destructor calls ~QPalette and the plugin's sized delete on each non-null slot.
    unsafe {
        let refresh: unsafe extern "C-unwind" fn(usize) =
            std::mem::transmute(REFRESH_PALETTES.load(Acquire));
        let slots = (theme + 0x10) as *const [usize; 17];
        let old = *slots;
        let generation = GENERATION.fetch_add(1, Relaxed);
        refresh(theme);
        if GENERATION.load(Relaxed) != generation.wrapping_add(1) {
            return; // A nested refresh may already have released these.
        }
        let base = QWINDOWS.load(Relaxed);
        let destroy = *((base + 0xf7328) as *const unsafe extern "C-unwind" fn(usize));
        let delete: unsafe extern "C-unwind" fn(usize, usize) = std::mem::transmute(base + 0xf28a0);
        for p in old {
            if p != 0 && !(*slots).contains(&p) {
                destroy(p);
                delete(p, 16);
            }
        }
    }
}

const MIMALLOC_OVERRIDES: &[(&[u8], isize, isize)] = &[
    (b"eager_commit", 0, 0),
    (b"arena_eager_commit", 0, 0),
    (b"abandoned_page_purge", 1, 1),
    (b"purge_delay", 1, 500),
    (b"page_reclaim_on_free", 1, 1),
    (b"page_retire_cycles", 1, 16),
    (b"generic_collect", 500, 500),
    (b"arena_reserve", 65_536, 65_536),
    (b"page_full_retain", 0, 0),
    (b"page_commit_on_demand", 1, 1),
];

type MiSet = unsafe extern "C" fn(i32, isize);

#[derive(Default)]
struct MiOptions {
    pinned: Vec<(i32, isize, isize)>,
    purge_delay: Option<(i32, isize)>,
}

static MI_OPTION_SET: AtomicUsize = AtomicUsize::new(0);
static MIMALLOC_PINNED: std::sync::OnceLock<(MiSet, MiOptions)> = std::sync::OnceLock::new();
static MIMALLOC_BOOT: AtomicBool = AtomicBool::new(true);

pub(crate) fn enable_idle_mimalloc() {
    if !MIMALLOC_BOOT.swap(false, AcqRel) {
        return;
    }
    let Some((set, opts)) = MIMALLOC_PINNED.get() else {
        return;
    };
    // SAFETY: the setter and option numbers came from the same loaded allocator.
    for &(opt, idle, boot) in &opts.pinned {
        if idle != boot {
            unsafe { set(opt, idle) };
        }
    }
}

/// Give the next Solo server 32 ms to reuse pages the last one just freed.
pub(crate) fn reuse_pages(reuse: bool) {
    if !MIMALLOC_BOOT.load(Acquire)
        && let Some((set, opts)) = MIMALLOC_PINNED.get()
        && let Some((opt, idle)) = opts.purge_delay
    {
        // SAFETY: this option and the setter belong to the same loaded allocator.
        unsafe { set(opt, if reuse { 32 } else { idle }) };
    }
}

unsafe extern "C" fn mi_option_set_hook(opt: i32, val: isize) {
    let boot = MIMALLOC_BOOT.load(Acquire);
    let val = MIMALLOC_PINNED
        .get()
        .and_then(|(_, opts)| opts.pinned.iter().find(|&&(o, _, _)| o == opt))
        .map(|&(_, idle, b)| if boot { b } else { idle })
        .unwrap_or(val);
    let genuine: unsafe extern "C" fn(i32, isize) =
        unsafe { std::mem::transmute(MI_OPTION_SET.load(Relaxed)) };
    unsafe { genuine(opt, val) };
}

/// Structural match of mimalloc's `mi_option_desc_t` table inside a mapped `.data` slice,
/// yielding `(enum_index, idle_value, boot_value)` triples for `MIMALLOC_OVERRIDES`.
fn resolve_mimalloc_options<'a>(
    data: &[u8],
    mut read_name: impl FnMut(usize) -> Option<&'a [u8]>,
) -> MiOptions {
    const STRIDE: usize = 32;
    let u64_at = |off: usize| u64::from_le_bytes(data[off..off + 8].try_into().unwrap());
    let ptr_at = |off: usize| usize::from_le_bytes(data[off..off + 8].try_into().unwrap());
    let mut table_off = None;
    let mut off = 0;
    while off + 3 * STRIDE <= data.len() {
        if u64_at(off + 8) == 0
            && read_name(ptr_at(off + 16)) == Some(b"show_errors")
            && u64_at(off + STRIDE + 8) == 1
            && read_name(ptr_at(off + STRIDE + 16)) == Some(b"show_stats")
            && u64_at(off + 2 * STRIDE + 8) == 2
            && read_name(ptr_at(off + 2 * STRIDE + 16)) == Some(b"verbose")
        {
            table_off = Some(off);
            break;
        }
        off += 8;
    }
    let Some(tbl) = table_off else {
        return MiOptions::default();
    };
    let mut out = MiOptions::default();
    for i in 0..128usize {
        let entry = tbl + i * STRIDE;
        if entry + STRIDE > data.len() || u64_at(entry + 8) != i as u64 {
            break;
        }
        let Some(name) = read_name(ptr_at(entry + 16)) else {
            break;
        };
        if let Some(&(_, idle, boot)) = MIMALLOC_OVERRIDES.iter().find(|&&(w, _, _)| w == name) {
            out.pinned.push((i as i32, idle, boot));
            if name == b"purge_delay" {
                out.purge_delay = Some((i as i32, idle));
            }
        }
    }
    out
}

/// The start of the allocator's `has_room(page, kind, token)`, and what it reads of the page 0x52 on:
/// the kind of the page, how many bits a block has for its own, and which of them are taken.
const ROOM: [u8; 38] = *b"\x48\x8b\xc4\x4c\x89\x40\x18\x48\x83\xec\x48\x48\x89\x58\x08\x48\x89\x70\x20\x8b\xf2\x48\x89\x78\xf8\x4c\x89\x60\xf0\x4c\x89\x68\xe8\x4c\x8b\xe9\x4c\x89";
const ROOM_READS: [u8; 14] = *b"\x45\x8b\x65\x14\x41\x0f\xb6\x7d\x12\x41\x0f\xb7\x45\x46";
static HAS_ROOM: AtomicUsize = AtomicUsize::new(0);

/// A page of the allocator has blocks of at most fifteen kinds, and one with fifteen took no block of
/// another kind, however empty it was: a few things that stay kept it from everything else. Such a block
/// now goes under a kind the page has, of the same tag if it can.
unsafe extern "C" fn lend(page: *const u8, kind: u32, token: *mut u8) -> u8 {
    // SAFETY: the allocator's own function, arguments and fields, which `ROOM` stands for.
    unsafe {
        let has_room: unsafe extern "C" fn(*const u8, u32, *mut u8) -> u8 =
            std::mem::transmute(HAS_ROOM.load(Acquire));
        if has_room(page, kind, token) != 0 {
            return 1;
        }
        if (kind ^ *page.add(0x14).cast::<u32>()) >> 16 != 0 {
            return 0;
        }
        let kinds = &*page.add(0x84).cast::<[u16; 15]>();
        let same = (kinds.iter()).position(|k| (k ^ kind as u16) & 0x3ff == 0);
        *token.add(0x13) = 1 + same.unwrap_or(0) as u8;
        1
    }
}

unsafe fn tune_mimalloc(module: *const u8) {
    use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
    let Some(set_fn) = (unsafe { GetProcAddress(module as _, c"mi_option_set".as_ptr().cast()) })
    else {
        return;
    };
    let mi_option_set: MiSet = unsafe { std::mem::transmute(set_fn) };
    let base = module as usize;
    let (code, data, image_end) = unsafe {
        if *(base as *const u16) != 0x5A4D {
            return;
        }
        let nt = base + *((base + 0x3c) as *const u32) as usize;
        if *(nt as *const u32) != 0x0000_4550 {
            return;
        }
        let sections = *((nt + 6) as *const u16) as usize;
        let optional = *((nt + 20) as *const u16) as usize;
        let image_end = base + *((nt + 24 + 56) as *const u32) as usize;
        let table = nt + 24 + optional;
        let mut data = None;
        for i in 0..sections {
            let h = table + i * 40;
            let name = std::slice::from_raw_parts(h as *const u8, 8);
            if name.starts_with(b".data\0") {
                let start = base + *((h + 12) as *const u32) as usize;
                let size = *((h + 8) as *const u32) as usize;
                if start >= base && start.saturating_add(size) <= image_end {
                    data = Some(std::slice::from_raw_parts(start as *const u8, size));
                }
                break;
            }
        }
        let [size, _, _, _, start] = *((nt + 24 + 4) as *const [u32; 5]);
        let code = (base + start as usize) as *const u8;
        let code = std::slice::from_raw_parts(code, size as usize);
        (code, data, image_end)
    };
    let mut room = (code.windows(0x52 + ROOM_READS.len()))
        .filter(|w| w.starts_with(&ROOM) && w.ends_with(&ROOM_READS));
    if let (Some(room), None) = (room.next(), room.next()) {
        let room = room.as_ptr() as usize;
        // SAFETY: a function whose first 15 bytes are whole instructions, and no thread is in it yet.
        unsafe { crate::frame::detour(room, 15, lend as *const () as usize, &HAS_ROOM) };
    }
    let Some(data) = data else { return };
    let image_range = base..image_end;
    let options = resolve_mimalloc_options(data, |ptr| {
        if !image_range.contains(&ptr) || ptr + 1 >= image_range.end {
            return None;
        }
        let max = (image_range.end - ptr).min(64);
        let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, max) };
        let nul = bytes.iter().position(|&b| b == 0)?;
        Some(&bytes[..nul])
    });
    for &(opt, _, boot) in &options.pinned {
        unsafe { mi_option_set(opt, boot) };
    }
    let _ = MIMALLOC_PINNED.set((mi_option_set, options));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_long_row_of_windows_not_made_ends_studio() {
        assert!((1..200).all(|_| !none_made(true)));
        assert!(!none_made(false));
        assert!((1..200).all(|_| !none_made(true)));
        assert!(none_made(true));
    }

    /// Windows lets a program that the one in front has just started take the keyboard, also for a window nobody sees.
    #[test]
    fn hidden_windows_leave_the_keyboard_to_the_person() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
        let class = windows_sys::core::w!("STATIC");
        let null = std::ptr::null_mut();
        CREATE_W.store(CreateWindowExW as *const () as usize, Relaxed);
        SHOW.store(ShowWindow as *const () as usize, Relaxed);
        FOREGROUND.store(SetForegroundWindow as *const () as usize, Relaxed);
        FOCUS.store(SetFocus as *const () as usize, Relaxed);
        SET_PARENT.store(SetParent as *const () as usize, Relaxed);
        let left = |what| {
            let mut pid = 0;
            // SAFETY: plain queries.
            let ours = unsafe {
                GetWindowThreadProcessId(GetForegroundWindow(), &mut pid);
                pid == GetCurrentProcessId()
            };
            assert!(!ours, "{what} took it");
        };
        // SAFETY: windows of this thread, which end with it.
        unsafe {
            let make = |style| create_w(0, class, class, style, 0, 0, 9, 9, null, null, null, null);
            let hwnd = make(WS_POPUP | WS_VISIBLE);
            left("creating");
            set_focus(hwnd);
            left("SetFocus");
            set_foreground(hwnd);
            left("SetForegroundWindow");
            show(hwnd, SW_SHOWNORMAL);
            left("ShowWindow");
            let popup = CreateWindowExW(
                0, class, class, WS_POPUP, 0, 0, 9, 9, null, null, null, null,
            );
            // Another Wine takes it here, and it goes back to the window that had it.
            let front = GetForegroundWindow();
            set_parent(popup, null);
            if !front.is_null() {
                left("SetParent");
            }
        }
    }

    #[test]
    fn resolves_mimalloc_options_structurally() {
        let names: &[&[u8]] = &[
            b"show_errors",
            b"show_stats",
            b"verbose",
            b"eager_commit",
            b"arena_reserve",
            b"unrelated_opt",
            b"page_retire_cycles",
            b"purge_delay",
        ];
        let mut data = vec![0u8; 16 + names.len() * 32];
        for (i, _) in names.iter().enumerate() {
            let off = 16 + i * 32;
            data[off + 8..off + 16].copy_from_slice(&(i as u64).to_le_bytes());
            data[off + 16..off + 24].copy_from_slice(&(1000 + i).to_le_bytes());
        }
        let found = resolve_mimalloc_options(&data, |p| names.get(p.checked_sub(1000)?).copied());
        assert_eq!(found.purge_delay, Some((7, 1)));
        assert_eq!(
            found.pinned,
            vec![(3, 0, 0), (4, 65_536, 65_536), (6, 1, 16), (7, 1, 500)]
        );
        let empty = resolve_mimalloc_options(&[0u8; 128], |_| None);
        assert!(empty.pinned.is_empty());
        assert_eq!(empty.purge_delay, None);
    }

    #[test]
    fn filters_wildcard_qt_font_enumeration_to_studio_ui_faces() {
        let u16s = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        for keep in [
            "Segoe UI",
            "segoe ui",
            "MS Shell Dlg 2",
            "Source Sans Pro",
            "Source Sans Pro Semibold",
            "Source Sans Pro Bold",
        ] {
            assert!(keep_qt_font_face(&u16s(keep)), "must keep {keep}");
        }
        for skip in [
            "",
            "Arial",
            "Consolas",
            "Segoe UI Variable Text",
            "Segoe Print",
            "Yu Gothic UI",
        ] {
            assert!(!keep_qt_font_face(&u16s(skip)), "must skip {skip}");
        }
    }

    #[test]
    fn raw_input_patch_adds_inputsink_only_to_registered_mouse() {
        let hwnd = 0x1234usize as HWND;
        let mut devices = [
            RawInputDevice {
                usage_page: 1,
                usage: 2,
                flags: 0,
                target: hwnd,
            },
            RawInputDevice {
                usage_page: 1,
                usage: 6,
                flags: 0,
                target: hwnd,
            },
            RawInputDevice {
                usage_page: 1,
                usage: 2,
                flags: RIDEV_REMOVE,
                target: std::ptr::null_mut(),
            },
            RawInputDevice {
                usage_page: 1,
                usage: 2,
                flags: 0,
                target: std::ptr::null_mut(),
            },
        ];
        patch_raw_input_devices(&mut devices);
        assert_eq!(devices[0].flags, RIDEV_INPUTSINK);
        assert_eq!(devices[1].flags, 0);
        assert_eq!(devices[2].flags, RIDEV_REMOVE);
        assert_eq!(devices[3].flags, 0);
    }

    #[test]
    fn raw_mouse_filter_zeros_deltas_and_buttons_when_blocked() {
        let mut buf = [0u8; RAWINPUT_MOUSE_LEN];
        buf[0..4].copy_from_slice(&RIM_TYPEMOUSE.to_le_bytes());
        buf[0x18..0x1a].copy_from_slice(&0u16.to_le_bytes());
        buf[0x1c..0x20].copy_from_slice(&0x0004u32.to_le_bytes());
        buf[0x20..0x24].copy_from_slice(&2u32.to_le_bytes());
        buf[0x24..0x28].copy_from_slice(&15i32.to_le_bytes());
        buf[0x28..0x2c].copy_from_slice(&(-9i32).to_le_bytes());

        let mut allowed = buf;
        filter_raw_mouse_data(&mut allowed, true);
        assert_eq!(allowed, buf);

        let mut blocked = buf;
        filter_raw_mouse_data(&mut blocked, false);
        assert_eq!(&blocked[0x1c..0x2c], &[0u8; 16]);
        assert_eq!(&blocked[0..0x1c], &buf[0..0x1c]);

        let mut keyboard = buf;
        keyboard[0..4].copy_from_slice(&1u32.to_le_bytes());
        let expected = keyboard;
        filter_raw_mouse_data(&mut keyboard, false);
        assert_eq!(keyboard, expected);
    }

    #[test]
    fn allow_raw_mouse_stops_immediately_on_rmb_release_but_keeps_lock_center() {
        // Active RMB orbit lock
        assert!(allow_raw_mouse(true, true, true, true));
        // RMB released while Studio hasn't torn down monitor yet: stop immediately
        assert!(!allow_raw_mouse(true, true, false, true));
        // LockCenter (first person / ShiftLock): stays active without RMB held
        assert!(allow_raw_mouse(true, false, false, true));
        // Shell unfocused or clip inactive: always blocked
        assert!(!allow_raw_mouse(true, true, true, false));
        assert!(!allow_raw_mouse(true, false, false, false));
        assert!(!allow_raw_mouse(false, false, true, true));
    }
}
