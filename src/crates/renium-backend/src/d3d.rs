//! Engine device and swap chain creation.
//!
//! The host's `d3d11!D3D11CreateDevice` and `dxgi!CreateDXGIFactory` import slots are
//! redirected like the window entry points. Device creation uses the adapter named by
//! `RENIUM_ADAPTER_LUID`. Each factory the engine creates gets a private copy of its vtable
//! whose swap chain constructors return a bridge-owned chain (see `chain`); dxgi.dll itself
//! is never patched.
use crate::iat::{Redirect, redirect};
use crate::trace::{self, line};
use core::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{
    AtomicU32, AtomicU64, AtomicUsize,
    Ordering::{AcqRel, Acquire, Relaxed, Release},
};

#[allow(clippy::upper_case_acronyms)]
pub type HRESULT = i32;
pub const S_OK: HRESULT = 0;
const DXGI_ERROR_DEVICE_REMOVED: HRESULT = 0x887A_0005u32 as i32;
const DXGI_ERROR_NOT_CURRENTLY_AVAILABLE: HRESULT = 0x887A_0022u32 as i32;
const E_OUTOFMEMORY: HRESULT = 0x8007_000Eu32 as i32;
/// What Studio was last told instead of getting a device.
pub static REFUSED: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
pub const E_INVALIDARG: HRESULT = 0x8007_0057u32 as i32;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Guid(pub u32, pub u16, pub u16, pub [u8; 8]);

macro_rules! guid {
    ($a:literal, $b:literal, $c:literal, $d:expr) => {
        Guid($a, $b, $c, $d)
    };
}

pub const IID_IDXGI_FACTORY1: Guid = guid!(
    0x770aae78,
    0xf26f,
    0x4dba,
    [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87]
);
pub const IID_IDXGI_FACTORY2: Guid = guid!(
    0x50c83a1c,
    0xe072,
    0x4c48,
    [0x87, 0xb0, 0x36, 0x30, 0xfa, 0x36, 0xa6, 0xd0]
);

pub type Raw = *mut c_void;

/// The `n`-th entry of a COM object's vtable.
///
/// # Safety
/// `obj` is a live COM object whose vtable has more than `n` entries.
pub unsafe fn slot(obj: Raw, n: usize) -> usize {
    unsafe { *(*(obj as *const *const usize)).add(n) }
}

pub unsafe fn release(obj: Raw) {
    if !obj.is_null() {
        let f: unsafe extern "system" fn(Raw) -> u32 = unsafe { std::mem::transmute(slot(obj, 2)) };
        unsafe { f(obj) };
    }
}

/// One reference from Create*, GetResource, GetDevice or OMGetRenderTargets.
pub(crate) struct Owned(pub Raw);
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { release(self.0) }
    }
}

pub unsafe fn query(obj: Raw, iid: &Guid) -> Option<Raw> {
    let f: unsafe extern "system" fn(Raw, *const Guid, *mut Raw) -> HRESULT =
        unsafe { std::mem::transmute(slot(obj, 0)) };
    let mut out = std::ptr::null_mut();
    (unsafe { f(obj, iid, &mut out) } >= 0 && !out.is_null()).then_some(out)
}

static CREATE_DEVICE: AtomicUsize = AtomicUsize::new(0);
static CREATE_DEVICE_AND_SWAP_CHAIN: AtomicUsize = AtomicUsize::new(0);
static CREATE_FACTORY: AtomicUsize = AtomicUsize::new(0);
static CREATE_FACTORY1: AtomicUsize = AtomicUsize::new(0);
static CREATE_FACTORY2: AtomicUsize = AtomicUsize::new(0);
static GET_PROC: AtomicUsize = AtomicUsize::new(0);
static CO_CREATE_INSTANCE: AtomicUsize = AtomicUsize::new(0);
static UMD_WAIT_SINGLE: AtomicUsize = AtomicUsize::new(0);

const CLSID_MM_DEVICE_ENUMERATOR: Guid = guid!(
    0xbcde0395,
    0xe52f,
    0x467c,
    [0x8e, 0x3d, 0xc4, 0x57, 0x92, 0x91, 0x69, 0x2e]
);
const IID_IMM_DEVICE_ENUMERATOR: Guid = guid!(
    0xa95664d2,
    0x9614,
    0x4f35,
    [0xa7, 0x46, 0xde, 0x8d, 0xb6, 0x36, 0x17, 0xe6]
);
const IID_IAUDIO_CLIENT: Guid = guid!(
    0x1cb9ad4c,
    0xdbfa,
    0x4c32,
    [0xb1, 0x78, 0xc2, 0xf5, 0x68, 0xa7, 0x03, 0xb2]
);
const IID_IAUDIO_RENDER_CLIENT: Guid = guid!(
    0xf294acfc,
    0x3146,
    0x4483,
    [0xa7, 0xbf, 0xad, 0xdc, 0xa7, 0xc2, 0x60, 0xe2]
);

const CREATE_SWAP_CHAIN: usize = 10;
const CREATE_SWAP_CHAIN_FOR_HWND: usize = 15;
const CREATE_SWAP_CHAIN_FOR_COMPOSITION: usize = 24;

/// Redirect the host image's device and factory imports. Called for each mapped module.
///
/// # Safety
/// `module` is a mapped image with bound imports.
pub unsafe fn consider(module: *const u8, path: &str) {
    if !crate::is_host_path(path) {
        return;
    }
    for (dll, symbol, hook, original) in [
        (
            "d3d11.dll",
            "D3D11CreateDevice",
            create_device as *const () as usize,
            &CREATE_DEVICE,
        ),
        (
            "dxgi.dll",
            "CreateDXGIFactory",
            create_factory as *const () as usize,
            &CREATE_FACTORY,
        ),
        // The graphics engine resolves its entry points by name at run time.
        (
            "kernel32.dll",
            "GetProcAddress",
            get_proc as *const () as usize,
            &GET_PROC,
        ),
    ] {
        // SAFETY: caller contract; hooks match the documented signatures.
        match unsafe { redirect(module, dll, symbol, hook) } {
            Ok(Redirect::Absent) => trace::fault(
                crate::fault::IMPORT,
                &format!("{path} does not import {dll}!{symbol}"),
            ),
            Ok(Redirect::Done(genuine)) => {
                original.store(genuine, Relaxed);
                line(format_args!("redirect {symbol} in {path}"));
            }
            Err(e) => trace::fault(crate::fault::IMPORT, &format!("{path}: {e}")),
        }
    }
    {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
        let ole = unsafe { GetModuleHandleA(c"ole32.dll".as_ptr() as _) };
        if !ole.is_null()
            && let Some(p) = unsafe { GetProcAddress(ole, c"CoCreateInstance".as_ptr() as _) }
        {
            CO_CREATE_INSTANCE.store(p as usize, Release);
        }
        if let Ok(Redirect::Done(genuine)) = unsafe {
            redirect(
                module,
                "ole32.dll",
                "CoCreateInstance",
                co_create_instance as *const () as usize,
            )
        } {
            CO_CREATE_INSTANCE.store(genuine, Release);
            line(format_args!("redirect CoCreateInstance in {path}"));
        }
    }
}

type GetProc = unsafe extern "system" fn(Raw, *const u8) -> usize;

/// Hand the bridge's constructors to run-time lookups of the device and factory entries.
unsafe extern "system" fn get_proc(module: Raw, name: *const u8) -> usize {
    let original: GetProc = unsafe { std::mem::transmute(GET_PROC.load(Relaxed)) };
    let genuine = unsafe { original(module, name) };
    if genuine == 0 || (name as usize) >> 16 == 0 {
        return genuine;
    }
    let hook = match unsafe { core::ffi::CStr::from_ptr(name as _) }.to_bytes() {
        b"D3D11CreateDevice" => Some((&CREATE_DEVICE, create_device as *const () as usize)),
        b"D3D11CreateDeviceAndSwapChain" => Some((
            &CREATE_DEVICE_AND_SWAP_CHAIN,
            create_device_and_swap_chain as *const () as usize,
        )),
        b"CreateDXGIFactory" => Some((&CREATE_FACTORY, create_factory as *const () as usize)),
        b"CreateDXGIFactory1" => Some((&CREATE_FACTORY1, create_factory1 as *const () as usize)),
        b"CreateDXGIFactory2" => Some((&CREATE_FACTORY2, create_factory2 as *const () as usize)),
        b"CoCreateInstance" if crate::fs::isolate_dir().is_some() => Some((
            &CO_CREATE_INSTANCE,
            co_create_instance as *const () as usize,
        )),
        _ => None,
    };
    match hook {
        Some((slot, hook)) => {
            slot.store(genuine, Relaxed);
            hook
        }
        None => genuine,
    }
}

unsafe extern "system" fn create_factory1(iid: *const Guid, out: *mut Raw) -> HRESULT {
    let original: unsafe extern "system" fn(*const Guid, *mut Raw) -> HRESULT =
        unsafe { std::mem::transmute(CREATE_FACTORY1.load(Relaxed)) };
    let hr = unsafe { original(iid, out) };
    if hr >= 0 {
        unsafe { wrap_factory(*out) };
    }
    hr
}

unsafe extern "system" fn create_factory2(flags: u32, iid: *const Guid, out: *mut Raw) -> HRESULT {
    let original: unsafe extern "system" fn(u32, *const Guid, *mut Raw) -> HRESULT =
        unsafe { std::mem::transmute(CREATE_FACTORY2.load(Relaxed)) };
    let hr = unsafe { original(flags, iid, out) };
    if hr >= 0 {
        unsafe { wrap_factory(*out) };
    }
    hr
}

/// The adapter the frontend named since, and the one the engine's device is on. 0 is none.
static WANTED: AtomicU64 = AtomicU64::new(0);
static ADAPTER: AtomicU64 = AtomicU64::new(0);

/// The adapter LUID the frontend named, as `((HighPart as u64) << 32) | LowPart`.
pub fn wanted_luid() -> Option<u64> {
    match WANTED.load(Relaxed) {
        0 => crate::LAUNCH.get().and_then(|l| l.luid),
        luid => Some(luid),
    }
}

/// `DrawOn`: the frontend has another device, on the adapter `luid`.
pub fn draw_on(luid: u64) {
    WANTED.store(luid, Relaxed);
    crate::frame::share_again();
}

/// Whether the engine needs another device: the driver was reset or updated, a card came or went.
/// Only while the last device it made is in use.
unsafe fn device_gone(chain: Raw) -> bool {
    let mut device = std::ptr::null_mut();
    let get_device: unsafe extern "system" fn(Raw, *const Guid, *mut Raw) -> HRESULT =
        unsafe { std::mem::transmute(slot(chain, 7)) };
    if unsafe { get_device(chain, &crate::frame::IID_ID3D11_DEVICE, &mut device) } < 0 {
        return true;
    }
    let gone = unsafe { lost(device) };
    unsafe { release(device) };
    gone
}

pub unsafe fn lost(device: Raw) -> bool {
    let reason: unsafe extern "system" fn(Raw) -> HRESULT =
        unsafe { std::mem::transmute(slot(device, 39)) };
    let hr = unsafe { reason(device) };
    hr < 0 || wanted_luid().is_some_and(|luid| luid != ADAPTER.load(Relaxed))
}

#[repr(C)]
struct AdapterDesc1 {
    description: [u16; 128],
    vendor_id: u32,
    device_id: u32,
    sub_sys_id: u32,
    revision: u32,
    dedicated_video_memory: usize,
    dedicated_system_memory: usize,
    shared_system_memory: usize,
    luid_low: u32,
    luid_high: i32,
    flags: u32,
}

/// Whether `device` is the processor's drawing: Mesa's, which has a vendor number of its own, or
/// Windows' "Microsoft Basic Render Driver".
pub(crate) unsafe fn by_processor(device: Raw) -> bool {
    const IID_IDXGI_DEVICE: Guid = Guid(
        0x54ec_77fa,
        0x1377,
        0x44e6,
        [0x8c, 0x32, 0x88, 0xfd, 0x5f, 0x44, 0xc8, 0x4c],
    );
    unsafe {
        let Some(dxgi) = query(device, &IID_IDXGI_DEVICE) else {
            return false;
        };
        let get_adapter: unsafe extern "system" fn(Raw, *mut Raw) -> HRESULT =
            std::mem::transmute(slot(dxgi, 7));
        let mut adapter = std::ptr::null_mut();
        let found = get_adapter(dxgi, &mut adapter) >= 0;
        release(dxgi);
        if !found {
            return false;
        }
        // Without the flags at its end, `GetDesc` fills the same.
        let mut desc: AdapterDesc1 = std::mem::zeroed();
        let get_desc: unsafe extern "system" fn(Raw, *mut AdapterDesc1) -> HRESULT =
            std::mem::transmute(slot(adapter, 8));
        get_desc(adapter, &mut desc);
        release(adapter);
        desc.vendor_id == 0x10005 || (desc.vendor_id, desc.device_id) == (0x1414, 0x8c)
    }
}

/// The DXGI adapter whose LUID is `luid`, from a fresh factory.
unsafe fn adapter_by_luid(luid: u64) -> Option<Raw> {
    let create = match CREATE_FACTORY1.load(Relaxed) {
        0 => {
            use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
            let wide: Vec<u16> = "dxgi.dll\0".encode_utf16().collect();
            let h = unsafe { GetModuleHandleW(wide.as_ptr()) };
            if h.is_null() {
                0
            } else {
                unsafe { GetProcAddress(h, c"CreateDXGIFactory1".as_ptr() as _) }
                    .map_or(0, |f| f as usize)
            }
        }
        f => f,
    };
    if create == 0 {
        return None;
    }
    let create: unsafe extern "system" fn(*const Guid, *mut Raw) -> HRESULT =
        unsafe { std::mem::transmute(create) };
    let mut factory = std::ptr::null_mut();
    if unsafe { create(&IID_IDXGI_FACTORY1, &mut factory) } < 0 {
        return None;
    }
    let enum_adapters1: unsafe extern "system" fn(Raw, u32, *mut Raw) -> HRESULT =
        unsafe { std::mem::transmute(slot(factory, 12)) };
    let mut found = None;
    for i in 0.. {
        let mut adapter = std::ptr::null_mut();
        if unsafe { enum_adapters1(factory, i, &mut adapter) } < 0 {
            break;
        }
        // SAFETY: plain data; GetDesc1 fills it.
        let mut desc: AdapterDesc1 = unsafe { std::mem::zeroed() };
        let get_desc1: unsafe extern "system" fn(Raw, *mut AdapterDesc1) -> HRESULT =
            unsafe { std::mem::transmute(slot(adapter, 10)) };
        if unsafe { get_desc1(adapter, &mut desc) } >= 0
            && ((desc.luid_high as u32 as u64) << 32 | u64::from(desc.luid_low)) == luid
        {
            found = Some(adapter);
            break;
        }
        unsafe { release(adapter) };
    }
    unsafe { release(factory) };
    found
}

type CreateDevice = unsafe extern "system" fn(
    Raw,
    u32,
    *mut c_void,
    u32,
    *const u32,
    u32,
    u32,
    *mut Raw,
    *mut u32,
    *mut Raw,
) -> HRESULT;

/// Ask DXGI to release driver caches on a live D3D11 device.
pub(crate) unsafe fn trim(device: Raw) {
    const IID_IDXGI_DEVICE3: Guid = Guid(
        0x6007896c,
        0x3244,
        0x4afd,
        [0xbf, 0x18, 0xa6, 0xd3, 0xbe, 0xda, 0x50, 0x23],
    );
    if let Some(dxgi3) = unsafe { query(device, &IID_IDXGI_DEVICE3) } {
        let trim: unsafe extern "system" fn(Raw) = unsafe { std::mem::transmute(slot(dxgi3, 17)) };
        unsafe {
            trim(dxgi3);
            release(dxgi3);
        }
    }
}

/// WARP can cache the 240 MiB shadow target for several seconds after the last device is
/// gone. Trimming before release misses it. A fresh, empty device shares WARP's cache.
pub(crate) fn trim_warp() {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{Foundation::FreeLibrary, System::LibraryLoader::*};
    // SAFETY: this runs after Studio drops the renderer. Hold the library while calling
    // D3D11CreateDevice with D3D_DRIVER_TYPE_WARP and D3D11_SDK_VERSION.
    unsafe {
        let mut dll = null_mut();
        // Once WARP itself has unloaded there is no cache left to trim.
        if GetModuleHandleA(c"d3d10warp.dll".as_ptr().cast()).is_null()
            || GetModuleHandleExA(0, c"d3d11.dll".as_ptr().cast(), &mut dll) == 0
        {
            return;
        }
        if let Some(raw) = GetProcAddress(dll, c"D3D11CreateDevice".as_ptr().cast()) {
            let create: CreateDevice = std::mem::transmute(raw);
            let mut device = null_mut();
            if create(
                null_mut(),
                5,
                null_mut(),
                0,
                null(),
                0,
                7,
                &mut device,
                null_mut(),
                null_mut(),
            ) >= 0
            {
                trim(device);
                release(device);
            }
        }
        FreeLibrary(dll);
    }
}

struct PrewarmedDevice {
    luid: u64,
    device: usize,
    level: u32,
    context: usize,
}

impl Drop for PrewarmedDevice {
    fn drop(&mut self) {
        unsafe {
            if self.context != 0 {
                release(self.context as Raw);
            }
            if self.device != 0 {
                release(self.device as Raw);
            }
        }
    }
}

/// The LocalAppData folder, made if it is missing. It is not there while its drive is gone.
pub(crate) fn local_app_data() -> std::path::PathBuf {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::*;
    let folder = |flags: i32| {
        let mut path = std::ptr::null_mut();
        // SAFETY: a NUL-terminated path of Windows', ours to free.
        unsafe {
            let hr = SHGetKnownFolderPath(
                &FOLDERID_LocalAppData,
                flags as u32,
                std::ptr::null_mut(),
                &mut path,
            );
            let folder = trace::wide(path);
            CoTaskMemFree(path as _);
            (hr >= 0).then_some(folder)
        }
    };
    folder(KF_FLAG_CREATE)
        .or_else(|| folder(KF_FLAG_DONT_VERIFY))
        .unwrap_or_default()
        .into()
}

/// Whether a graphics card's driver may start. NVIDIA's keeps a cache in the LocalAppData folder it
/// asks Windows for; without one it walks all of `C:\` and deletes every empty folder it finds.
fn driver_may_start() -> bool {
    local_app_data().is_dir()
}

static PREWARM: std::sync::Mutex<Option<std::thread::JoinHandle<Option<PrewarmedDevice>>>> =
    std::sync::Mutex::new(None);

/// Pre-create the D3D11 device on `RENIUM_ADAPTER_LUID` off the main thread while Studio runs
/// early FastFlags/Qt startup, so its later `D3D11CreateDevice` call returns immediately, and read
/// the list of shaders that call needs.
pub fn prewarm() {
    if !crate::speed::Speed::Prewarm.on() || crate::headless::on() {
        return;
    }
    if crate::LAUNCH
        .get()
        .is_some_and(|l| l.role == Some(renium_ipc::PlayRole::Server))
    {
        return;
    }
    let Some(luid) = wanted_luid() else { return };
    let raw = CREATE_DEVICE.load(Relaxed);
    if raw == 0 {
        return;
    }
    let Ok(job) = std::thread::Builder::new()
        .name("renium-d3d-prewarm".into())
        .spawn(move || -> Option<PrewarmedDevice> {
            let adapter = driver_may_start().then(|| unsafe { adapter_by_luid(luid) })??;
            let original: CreateDevice = unsafe { std::mem::transmute(raw) };
            // D3D_FEATURE_LEVEL_{11_1, 11_0, 10_1, 10_0}, D3D11_SDK_VERSION = 7.
            let levels = [0xb100u32, 0xb000, 0xa100, 0xa000];
            let (mut dev, mut lvl, mut ctx) = (std::ptr::null_mut(), 0u32, std::ptr::null_mut());
            let hr = unsafe {
                original(
                    adapter,
                    0,
                    std::ptr::null_mut(),
                    0,
                    levels.as_ptr(),
                    levels.len() as u32,
                    7,
                    &mut dev,
                    &mut lvl,
                    &mut ctx,
                )
            };
            unsafe { release(adapter) };
            if hr < 0 || dev.is_null() || ctx.is_null() {
                line(format_args!("d3d: prewarm failed ({hr:#x})"));
                return None;
            }
            line(format_args!(
                "d3d: prewarmed device level {lvl:#x} on adapter {luid}"
            ));
            if crate::speed::Speed::LazyShaders.on() {
                crate::d3d_shader::read_ahead();
            }
            Some(PrewarmedDevice {
                luid,
                device: dev as usize,
                level: lvl,
                context: ctx as usize,
            })
        })
    else {
        return;
    };
    if let Ok(mut slot) = PREWARM.lock() {
        *slot = Some(job);
    }
}

/// The engine's device is on this adapter now. One it did not get is not asked for again.
unsafe fn on_adapter(device: Raw, wanted: Option<u64>) {
    if let Ok(luid) = unsafe { crate::frame::adapter_luid(device) } {
        ADAPTER.store(luid, Relaxed);
        if wanted.is_some() && wanted == wanted_luid() {
            WANTED.store(luid, Relaxed);
        }
    }
}

unsafe extern "system" fn create_device(
    adapter: Raw,
    driver: u32,
    software: *mut c_void,
    flags: u32,
    levels: *const u32,
    count: u32,
    sdk: u32,
    device: *mut Raw,
    level: *mut u32,
    context: *mut Raw,
) -> HRESULT {
    let original: CreateDevice = unsafe { std::mem::transmute(CREATE_DEVICE.load(Relaxed)) };
    let wanted = wanted_luid();
    if flags == 0
        && sdk == 7
        && !device.is_null()
        && !context.is_null()
        && let Some(job) = PREWARM.lock().ok().and_then(|mut g| g.take())
        && let Some(mut pre) = job.join().ok().flatten()
        && wanted == Some(pre.luid)
        && (if levels.is_null() {
            count == 0 && pre.level <= 0xb000
        } else {
            unsafe { std::slice::from_raw_parts(levels, count as usize) }.contains(&pre.level)
        })
    {
        unsafe {
            *device = pre.device as Raw;
            if !level.is_null() {
                *level = pre.level;
            }
            *context = pre.context as Raw;
            pre.device = 0;
            pre.context = 0;
            hook_gpu_umd();
            crate::d3d_tile::attach(*device, *context);
            on_adapter(*device, wanted);
        }
        line(format_args!(
            "d3d: D3D11CreateDevice prewarmed adapter RENIUM_ADAPTER_LUID level {:#x} -> 0x0",
            pre.level
        ));
        return S_OK;
    }
    // Without the folder the processor draws (D3D_DRIVER_TYPE_WARP), which needs no driver.
    let card = driver_may_start();
    let (adapter, driver) = if card {
        (adapter, driver)
    } else {
        (std::ptr::null_mut(), 5)
    };
    let chosen = wanted
        .filter(|_| card)
        .and_then(|luid| unsafe { adapter_by_luid(luid) });
    // Later the card can be gone, or have another number after an update of its driver. Studio
    // knows what to try then, down to the processor.
    let first = ADAPTER.load(Relaxed) == 0;
    if let (Some(luid), None, true) = (wanted, chosen, first && card) {
        trace::fault(
            crate::worker::code::D3D,
            &format!("d3d: no DXGI adapter has RENIUM_ADAPTER_LUID {luid}"),
        );
    }
    let create = |adapter: Raw, driver: u32| unsafe {
        original(
            adapter, driver, software, flags, levels, count, sdk, device, level, context,
        )
    };
    let mut hr = DXGI_ERROR_DEVICE_REMOVED;
    if let Some(a) = chosen {
        // D3D_DRIVER_TYPE_UNKNOWN with an explicit adapter.
        hr = create(a, 0);
        unsafe { release(a) };
    }
    if chosen.is_none() || hr < 0 && !first {
        hr = create(adapter, driver);
    }
    line(format_args!(
        "d3d: D3D11CreateDevice adapter {:?} driver {driver} flags {flags:#x} -> {hr:#x}",
        chosen.map(|_| "RENIUM_ADAPTER_LUID")
    ));
    if hr >= 0 {
        unsafe {
            hook_gpu_umd();
            if !device.is_null() && !context.is_null() {
                crate::d3d_tile::attach(*device, *context);
                on_adapter(*device, wanted);
            }
        }
    } else {
        REFUSED.store(hr, Relaxed);
        // At this one Studio ends itself, with all that is not saved. At any other it throws, and
        // `headless::attach` answers for the picture.
        if hr == E_OUTOFMEMORY && crate::headless::on() {
            hr = DXGI_ERROR_NOT_CURRENTLY_AVAILABLE;
        }
    }
    hr
}

/// A device such as Studio asks for, from the card or else from the processor. While somebody has it,
/// there is one for the next view.
pub(crate) fn spare_device() -> Option<Owned> {
    use std::ptr::{null, null_mut};
    // D3D_DRIVER_TYPE_HARDWARE and _WARP.
    [1, 5].into_iter().find_map(|driver| {
        let mut device = Owned(null_mut());
        // SAFETY: Studio's own call. Without a context the device is not taken for that of its view.
        let hr = unsafe {
            create_device(
                null_mut(),
                driver,
                null_mut(),
                0,
                null(),
                0,
                7,
                &mut device.0,
                null_mut(),
                null_mut(),
            )
        };
        (hr >= 0).then_some(device)
    })
}

/// The engine presents through DXGI factories; a combined call would bypass them.
#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn create_device_and_swap_chain(
    adapter: Raw,
    driver: u32,
    software: *mut c_void,
    flags: u32,
    levels: *const u32,
    count: u32,
    sdk: u32,
    desc: *const c_void,
    chain: *mut Raw,
    device: *mut Raw,
    level: *mut u32,
    context: *mut Raw,
) -> HRESULT {
    let _ = (
        software, levels, count, sdk, desc, chain, device, level, context,
    );
    trace::fault(
        crate::worker::code::D3D,
        &format!(
            "d3d: D3D11CreateDeviceAndSwapChain(adapter {adapter:?}, driver {driver}, flags {flags:#x}) is not bridged"
        ),
    )
}

unsafe extern "system" fn create_factory(iid: *const Guid, out: *mut Raw) -> HRESULT {
    let original: unsafe extern "system" fn(*const Guid, *mut Raw) -> HRESULT =
        unsafe { std::mem::transmute(CREATE_FACTORY.load(Relaxed)) };
    let hr = unsafe { original(iid, out) };
    if hr >= 0 {
        unsafe { wrap_factory(*out) };
    }
    hr
}

// A D3D11 context can own its vtable. Its address can change on each picture
// or be reused after destruction. Share by contents and keep our own originals.
struct Shadow {
    original: Box<[usize]>,
    table: Box<[usize]>,
}

impl Shadow {
    fn address(&self) -> usize {
        // The preceding word points to the original entries for `original`.
        self.table[1..].as_ptr() as usize
    }
}

static COPIES: std::sync::Mutex<Vec<Shadow>> = std::sync::Mutex::new(Vec::new());

/// The base of the module that holds `address`.
pub(crate) fn module_of(address: usize) -> Option<usize> {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        GetModuleHandleExW,
    };
    let mut module = std::ptr::null_mut();
    // SAFETY: lookup by address without changing reference counts.
    let found = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            address as *const u16,
            &mut module,
        )
    };
    (found != 0).then_some(module as usize)
}

pub(crate) fn in_module(address: usize) -> bool {
    module_of(address).is_some()
}

/// The executable section of the module that holds `address`, as an address range.
fn code_section(address: usize) -> Option<std::ops::Range<usize>> {
    let base = module_of(address)?;
    // SAFETY: a mapped image starts with its DOS and NT headers.
    unsafe {
        let nt = base + *((base + 0x3c) as *const u32) as usize;
        let sections = *((nt + 6) as *const u16) as usize;
        let optional = *((nt + 20) as *const u16) as usize;
        let table = nt + 24 + optional;
        (0..sections)
            .map(|i| table + i * 40)
            .filter(|&h| *((h + 36) as *const u32) & 0x2000_0000 != 0)
            .map(|h| {
                let start = base + *((h + 12) as *const u32) as usize;
                start..start + *((h + 8) as *const u32) as usize
            })
            .find(|r| r.contains(&address))
    }
}

/// The number of leading entries of `vtable` that point into the code of its module.
/// Implementations append private virtuals after the public interface methods.
unsafe fn vtable_len(vtable: *const usize) -> usize {
    let Some(code) = code_section(unsafe { *vtable }) else {
        return 0;
    };
    (0..1024)
        .take_while(|&i| code.contains(&unsafe { *vtable.add(i) }))
        .count()
}

pub(crate) unsafe fn shadow_inner(
    obj: Raw,
    min_len: usize,
    hooks: &[(usize, usize)],
    fatal: bool,
) -> usize {
    if obj.is_null() {
        return 0;
    }
    let mut copies = COPIES.lock().unwrap_or_else(|e| e.into_inner());
    let genuine = unsafe { *(obj as *const *const usize) } as usize;
    if let Some(t) = copies.iter().find(|t| t.address() == genuine) {
        return t.original.len();
    }
    let len = unsafe { vtable_len(genuine as *const usize) };
    if len < min_len {
        if fatal {
            trace::fault(
                crate::worker::code::D3D,
                &format!("d3d: vtable {genuine:#x} has {len} code entries, need {min_len}"),
            );
        }
        return 0;
    }
    let entries = unsafe { std::slice::from_raw_parts(genuine as *const usize, len) };
    let mut table = vec![0; len + 1].into_boxed_slice();
    table[1..].copy_from_slice(entries);
    for &(i, hook) in hooks {
        table[1 + i] = hook;
    }
    let copy = match copies
        .iter()
        .find(|t| *t.original == *entries && t.table[1..] == table[1..])
    {
        Some(t) => t.address(),
        None => {
            let original = Box::<[usize]>::from(entries);
            table[0] = original.as_ptr() as usize;
            let shadow = Shadow { original, table };
            let address = shadow.address();
            copies.push(shadow);
            address
        }
    };
    unsafe { *(obj as *mut usize) = copy };
    len
}

/// Give `obj` a private copy of its vtable with `hooks` in place of the genuine entries.
/// Objects of one class share one copy. Returns the number of entries copied.
unsafe fn shadow(obj: Raw, min_len: usize, hooks: &[(usize, usize)]) -> usize {
    unsafe { shadow_inner(obj, min_len, hooks, true) }
}

/// Give `factory` a private vtable whose swap chain constructors are the bridge's.
unsafe fn wrap_factory(factory: Raw) {
    // Every slot this table replaces is in IDXGIFactory2. DXMT on a Mac ends at IDXGIFactory6.
    let Some(two) = (unsafe { query(factory, &IID_IDXGI_FACTORY2) }) else {
        line(format_args!(
            "d3d: factory without IDXGIFactory2 left unwrapped"
        ));
        return;
    };
    unsafe { release(two) };
    if two != factory {
        line(format_args!(
            "d3d: IDXGIFactory2 is a separate subobject; left unwrapped"
        ));
        return;
    }
    let len = unsafe {
        shadow(
            factory,
            CREATE_SWAP_CHAIN_FOR_COMPOSITION + 1,
            &[
                (CREATE_SWAP_CHAIN, create_swap_chain as *const () as usize),
                (
                    CREATE_SWAP_CHAIN_FOR_HWND,
                    create_swap_chain_for_hwnd as *const () as usize,
                ),
                (
                    CREATE_SWAP_CHAIN_FOR_COMPOSITION,
                    create_swap_chain_for_composition as *const () as usize,
                ),
            ],
        )
    };
    line(format_args!(
        "d3d: factory {factory:?} wrapped ({len} entries)"
    ));
}

/// The genuine implementation of vtable entry `i` of the wrapped object `obj`.
pub(crate) unsafe fn original(obj: Raw, i: usize) -> usize {
    unsafe {
        let copy = *(obj as *const *const usize);
        *(*copy.sub(1) as *const usize).add(i)
    }
}

#[test]
fn contexts_share_a_shadow_without_borrowing_their_tables() {
    let entry = create_factory as *const () as usize;
    let hook = create_factory1 as *const () as usize;
    let mut first = [entry, 0];
    let second = first;
    let mut tables = [first.as_ptr(), second.as_ptr()];
    for table in &mut tables {
        // Two one-method objects, each with its own terminated table.
        let obj = std::ptr::from_mut(table).cast();
        assert_eq!(unsafe { shadow_inner(obj, 1, &[(0, hook)], false) }, 1);
    }
    assert_eq!(tables[0], tables[1]);
    first.fill(0);
    let obj = (&raw mut tables[1]).cast();
    assert_eq!(unsafe { slot(obj, 0) }, hook);
    assert_eq!(unsafe { original(obj, 0) }, entry);
}

unsafe extern "system" fn create_swap_chain(
    factory: Raw,
    device: Raw,
    desc: *const u32,
    out: *mut Raw,
) -> HRESULT {
    // DXGI_SWAP_CHAIN_DESC: BufferDesc{W,H,Refresh{N,D},Format,Scanline,Scaling}, Sample{C,Q},
    // BufferUsage, BufferCount, OutputWindow(8, aligned), Windowed, SwapEffect, Flags.
    if desc.is_null() {
        return E_INVALIDARG;
    }
    let hwnd = unsafe { desc.add(12).cast::<usize>().read_unaligned() };
    if crate::headless::on() {
        crate::plugins::note_main_thread();
        let chain = unsafe { Chain::create(factory, device, desc) };
        unsafe { *out = chain };
        crate::frame::adopt(chain, hwnd);
        return S_OK;
    }
    let f: unsafe extern "system" fn(Raw, Raw, *const u32, *mut Raw) -> HRESULT =
        unsafe { std::mem::transmute(original(factory, CREATE_SWAP_CHAIN)) };
    let hr = unsafe { f(factory, device, desc, out) };
    if trace::enabled() {
        let d = |i| unsafe { *desc.add(i) };
        line(format_args!(
            "d3d: CreateSwapChain hwnd {hwnd:#x} {}x{} format {} buffers {} effect {} -> {hr:#x}",
            d(0),
            d(1),
            d(4),
            d(10),
            d(15)
        ));
    }
    if hr >= 0 {
        crate::plugins::note_main_thread();
        let chain = unsafe { *out };
        unsafe {
            shadow(
                chain,
                18,
                &[
                    (2, chain_release as *const () as usize),
                    (8, chain_present as *const () as usize),
                    (9, chain_get_buffer as *const () as usize),
                    (13, chain_resize as *const () as usize),
                ],
            )
        };
        crate::frame::adopt(chain, hwnd);
    }
    hr
}

unsafe extern "system" fn chain_release(chain: Raw) -> u32 {
    let f: unsafe extern "system" fn(Raw) -> u32 =
        unsafe { std::mem::transmute(original(chain, 2)) };
    let n = unsafe { f(chain) };
    if n == 0 {
        crate::frame::released(chain);
    }
    n
}

/// Nothing the engine draws is displayed; the viewport's frames leave through the shared
/// surface, so the genuine Present never runs. What it would say of a lost device is said here,
/// and Studio makes another (0x5328500).
unsafe extern "system" fn chain_present(chain: Raw, _sync: u32, flags: u32) -> HRESULT {
    if flags & 1 == 0 {
        crate::plugins::note_present();
        crate::d3d_tile::note_present();
    }
    if unsafe { device_gone(chain) } {
        line(format_args!("d3d: the device of {chain:?} is gone"));
        return DXGI_ERROR_DEVICE_REMOVED;
    }
    crate::frame::present(chain, flags)
}

unsafe extern "system" fn chain_get_buffer(
    chain: Raw,
    index: u32,
    iid: *const Guid,
    out: *mut Raw,
) -> HRESULT {
    if let Some(hr) = crate::frame::buffer(chain, index, iid, out) {
        return hr;
    }
    let f: unsafe extern "system" fn(Raw, u32, *const Guid, *mut Raw) -> HRESULT =
        unsafe { std::mem::transmute(original(chain, 9)) };
    unsafe { f(chain, index, iid, out) }
}

unsafe extern "system" fn chain_resize(
    chain: Raw,
    count: u32,
    w: u32,
    h: u32,
    format: u32,
    flags: u32,
) -> HRESULT {
    crate::frame::resizing(chain);
    let f: unsafe extern "system" fn(Raw, u32, u32, u32, u32, u32) -> HRESULT =
        unsafe { std::mem::transmute(original(chain, 13)) };
    let hr = unsafe { f(chain, count, w, h, format, flags) };
    if trace::enabled() {
        line(format_args!(
            "d3d: ResizeBuffers {chain:?} {w}x{h} format {format} -> {hr:#x}"
        ));
    }
    hr
}

/// What headless gives the engine for a swap chain. Nothing of it is ever shown, and Windows has
/// none for a program without a desktop, such as one started over SSH or by a service.
#[repr(C)]
struct Chain {
    vtable: *const [usize; 18],
    refs: AtomicU32,
    factory: Raw,
    device: Raw,
    /// `DXGI_SWAP_CHAIN_DESC`, as in `create_swap_chain`.
    desc: [u32; 18],
}

impl Chain {
    unsafe fn create(factory: Raw, device: Raw, desc: *const u32) -> Raw {
        static VTABLE: OnceLock<[usize; 18]> = OnceLock::new();
        let vtable = VTABLE.get_or_init(|| {
            [
                Self::query as *const () as usize,
                Self::add_ref as *const () as usize,
                Self::release as *const () as usize,
                Self::nothing as *const () as usize,
                Self::nothing as *const () as usize,
                Self::none as *const () as usize,
                Self::parent as *const () as usize,
                Self::device as *const () as usize,
                chain_present as *const () as usize,
                Self::buffer as *const () as usize,
                Self::nothing as *const () as usize,
                Self::fullscreen as *const () as usize,
                Self::desc as *const () as usize,
                Self::resize as *const () as usize,
                Self::nothing as *const () as usize,
                Self::none as *const () as usize,
                Self::none as *const () as usize,
                Self::none as *const () as usize,
            ]
        });
        unsafe {
            for held in [factory, device] {
                std::mem::transmute::<usize, extern "system" fn(Raw) -> u32>(slot(held, 1))(held);
            }
            Box::into_raw(Box::new(Self {
                vtable,
                refs: AtomicU32::new(1),
                factory,
                device,
                desc: desc.cast::<[u32; 18]>().read_unaligned(),
            }))
            .cast()
        }
    }

    unsafe extern "system" fn query(this: *mut Self, iid: *const Guid, out: *mut Raw) -> HRESULT {
        const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;
        // IUnknown, IDXGIObject, IDXGIDeviceSubObject, IDXGISwapChain
        let known = [
            Guid(0, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]),
            Guid(
                0xaec2_2fb8,
                0x76f3,
                0x4639,
                0x9be0_28eb_43a6_7a2e_u64.to_be_bytes(),
            ),
            Guid(
                0x3d3e_0379,
                0xf9de,
                0x4d58,
                0xbb6c_18d6_2992_f1a6_u64.to_be_bytes(),
            ),
            Guid(
                0x310d_36a0,
                0xd2e7,
                0x4c0a,
                0xaa04_6a9d_23b8_886a_u64.to_be_bytes(),
            ),
        ];
        unsafe {
            if !known.contains(&*iid) {
                *out = std::ptr::null_mut();
                return E_NOINTERFACE;
            }
            Self::add_ref(this);
            *out = this.cast();
        }
        S_OK
    }
    unsafe extern "system" fn add_ref(this: *mut Self) -> u32 {
        unsafe { (*this).refs.fetch_add(1, AcqRel) + 1 }
    }
    unsafe extern "system" fn release(this: *mut Self) -> u32 {
        let left = unsafe { (*this).refs.fetch_sub(1, AcqRel) - 1 };
        if left == 0 {
            crate::frame::released(this.cast());
            let chain = unsafe { Box::from_raw(this) };
            unsafe {
                release(chain.device);
                release(chain.factory);
            }
        }
        left
    }
    /// Private data, full screen, the size of the window.
    unsafe extern "system" fn nothing(_: *mut Self) -> HRESULT {
        S_OK
    }
    /// The screen it is on, and what became of its frames there.
    unsafe extern "system" fn none(_: *mut Self) -> HRESULT {
        const DXGI_ERROR_NOT_FOUND: HRESULT = 0x887a_0002_u32 as i32;
        DXGI_ERROR_NOT_FOUND
    }
    unsafe fn ask(of: Raw, iid: *const Guid, out: *mut Raw) -> HRESULT {
        unsafe {
            std::mem::transmute::<usize, extern "system" fn(Raw, *const Guid, *mut Raw) -> HRESULT>(
                slot(of, 0),
            )(of, iid, out)
        }
    }
    unsafe extern "system" fn parent(this: *mut Self, iid: *const Guid, out: *mut Raw) -> HRESULT {
        unsafe { Self::ask((*this).factory, iid, out) }
    }
    unsafe extern "system" fn device(this: *mut Self, iid: *const Guid, out: *mut Raw) -> HRESULT {
        unsafe { Self::ask((*this).device, iid, out) }
    }
    unsafe extern "system" fn fullscreen(_: *mut Self, on: *mut u32, output: *mut Raw) -> HRESULT {
        unsafe {
            if !on.is_null() {
                *on = 0;
            }
            if !output.is_null() {
                *output = std::ptr::null_mut();
            }
        }
        S_OK
    }
    unsafe extern "system" fn desc(this: *mut Self, out: *mut [u32; 18]) -> HRESULT {
        unsafe { out.write_unaligned((*this).desc) };
        S_OK
    }
    /// Whoever holds the last one lets it go before it asks for another.
    unsafe extern "system" fn buffer(
        this: *mut Self,
        index: u32,
        iid: *const Guid,
        out: *mut Raw,
    ) -> HRESULT {
        if let Some(hr) = crate::frame::buffer(this.cast(), index, iid, out) {
            return hr;
        }
        unsafe {
            let (device, desc) = ((*this).device, &(*this).desc);
            // D3D11_TEXTURE2D_DESC, as in `frame`: to draw into and to read from.
            let texture = [desc[0], desc[1], 1, 1, desc[4], 1, 0, 0, 0x28, 0, 0];
            let mut made = std::ptr::null_mut();
            let hr = std::mem::transmute::<
                usize,
                extern "system" fn(Raw, *const u32, *const u8, *mut Raw) -> HRESULT,
            >(slot(device, 5))(
                device, texture.as_ptr(), std::ptr::null(), &mut made
            );
            if hr < 0 {
                return hr;
            }
            let hr = Self::ask(made, iid, out);
            release(made);
            hr
        }
    }
    unsafe extern "system" fn resize(
        this: *mut Self,
        _count: u32,
        w: u32,
        h: u32,
        format: u32,
        _flags: u32,
    ) -> HRESULT {
        crate::frame::resizing(this.cast());
        let desc = unsafe { &mut (*this).desc };
        (desc[0], desc[1]) = (w, h);
        if format != 0 {
            desc[4] = format;
        }
        line(format_args!("d3d: ResizeBuffers {this:?} {w}x{h}"));
        S_OK
    }
}

/// The engine creates its chains with `CreateSwapChain`; any other constructor is a path
/// the bridge does not cover.
unsafe extern "system" fn create_swap_chain_for_hwnd(
    _: Raw,
    _: Raw,
    hwnd: Raw,
    _: *const u32,
    _: *const c_void,
    _: Raw,
    _: *mut Raw,
) -> HRESULT {
    trace::fault(
        crate::worker::code::D3D,
        &format!("d3d: CreateSwapChainForHwnd({hwnd:?}) is not bridged"),
    )
}

unsafe extern "system" fn create_swap_chain_for_composition(
    _: Raw,
    _: Raw,
    _: *const u32,
    _: Raw,
    _: *mut Raw,
) -> HRESULT {
    trace::fault(
        crate::worker::code::D3D,
        "d3d: CreateSwapChainForComposition is not bridged",
    )
}

unsafe fn hook_gpu_umd() {
    use windows_sys::Win32::System::LibraryLoader::{
        GetModuleHandleA, GetModuleHandleW, GetProcAddress,
    };
    let k32 = unsafe { GetModuleHandleA(c"kernel32.dll".as_ptr() as _) };
    let Some(p) = (!k32.is_null())
        .then(|| unsafe { GetProcAddress(k32, c"WaitForSingleObject".as_ptr() as _) })
        .flatten()
    else {
        return;
    };
    UMD_WAIT_SINGLE.store(p as usize, Release);
    for dll in [
        "nvwgf2umx.dll",
        "atidxx64.dll",
        "amdxc64.dll",
        "igd10iumd64.dll",
        "igd10um64xe.dll",
    ] {
        let wide: Vec<u16> = dll.encode_utf16().chain([0]).collect();
        let h = unsafe { GetModuleHandleW(wide.as_ptr()) };
        if !h.is_null()
            && let Ok(Redirect::Done(genuine)) = unsafe {
                redirect(
                    h as *const u8,
                    "kernel32.dll",
                    "WaitForSingleObject",
                    umd_wait_single as *const () as usize,
                )
            }
        {
            UMD_WAIT_SINGLE.store(genuine, Release);
            line(format_args!("d3d: parked UMD WaitForSingleObject in {dll}"));
        }
    }
}

unsafe extern "system" fn umd_wait_single(handle: Raw, timeout: u32) -> u32 {
    unsafe { crate::plugins::park_wait_single(UMD_WAIT_SINGLE.load(Acquire), handle, timeout) }
}

struct AudioClient {
    ptr: usize,
    event: usize,
    started: bool,
    /// The WAVEFORMATEX it was made with.
    format: Vec<u8>,
}

static AUDIO_CLIENTS: std::sync::Mutex<Vec<AudioClient>> = std::sync::Mutex::new(Vec::new());

fn with_audio(client: Raw, f: impl FnOnce(&mut AudioClient)) {
    if let Some(c) = AUDIO_CLIENTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter_mut()
        .find(|c| c.ptr == client as usize)
    {
        f(c);
    }
}

/// If `handle` is a running `IAudioClient` event, stop the client on the caller's audio thread,
/// wait for `wake`, and restart it. Returns `false` for non-audio handles.
pub(crate) fn park_audio_wait(handle: Raw, wake: Raw) -> bool {
    use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};
    let h = handle as usize;
    let ptr = {
        let list = AUDIO_CLIENTS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(c) = list.iter().find(|c| c.event == h) else {
            return false;
        };
        if !c.started {
            return false;
        }
        let add_ref: unsafe extern "system" fn(Raw) -> u32 =
            unsafe { std::mem::transmute(original(c.ptr as Raw, 1)) };
        unsafe { add_ref(c.ptr as Raw) };
        c.ptr
    };
    let stop: unsafe extern "system" fn(Raw) -> HRESULT =
        unsafe { std::mem::transmute(original(ptr as Raw, 11)) };
    let start: unsafe extern "system" fn(Raw) -> HRESULT =
        unsafe { std::mem::transmute(original(ptr as Raw, 10)) };
    let stopped = unsafe { stop(ptr as Raw) } == S_OK;
    if stopped {
        unsafe { WaitForSingleObject(wake, INFINITE) };
        let mut resume = false;
        with_audio(ptr as Raw, |c| resume = c.started && c.event == h);
        if resume && unsafe { start(ptr as Raw) } < 0 {
            with_audio(ptr as Raw, |c| c.started = false);
        }
    }
    unsafe { audio_release(ptr as Raw) };
    stopped
}

unsafe fn wrap_out(hr: HRESULT, out: *mut Raw, min_len: usize, hooks: &[(usize, usize)]) {
    if hr >= 0 && !out.is_null() {
        unsafe { shadow_inner(*out, min_len, hooks, false) };
    }
}

unsafe extern "system" fn co_create_instance(
    clsid: *const Guid,
    outer: Raw,
    ctx: u32,
    iid: *const Guid,
    out: *mut Raw,
) -> HRESULT {
    let genuine: unsafe extern "system" fn(
        *const Guid,
        Raw,
        u32,
        *const Guid,
        *mut Raw,
    ) -> HRESULT = unsafe { std::mem::transmute(CO_CREATE_INSTANCE.load(Acquire)) };
    let hr = unsafe { genuine(clsid, outer, ctx, iid, out) };
    if hr >= 0
        && unsafe { *clsid } == CLSID_MM_DEVICE_ENUMERATOR
        && unsafe { *iid } == IID_IMM_DEVICE_ENUMERATOR
    {
        unsafe {
            wrap_out(
                hr,
                out,
                8,
                &[
                    (3, mm_enum_endpoints as *const () as usize),
                    (4, mm_get_default as *const () as usize),
                    (5, mm_get_device as *const () as usize),
                ],
            );
        }
    }
    hr
}

/// Whether what plays (`flow` 0) is asked for, and plays without a device of this machine.
fn ours(flow: u32) -> bool {
    flow == 0 && crate::headless::on()
}

unsafe extern "system" fn mm_enum_endpoints(
    this: Raw,
    flow: u32,
    mask: u32,
    out: *mut Raw,
) -> HRESULT {
    let f: unsafe extern "system" fn(Raw, u32, u32, *mut Raw) -> HRESULT =
        unsafe { std::mem::transmute(original(this, 3)) };
    let hr = if ours(flow) {
        unsafe { *out = crate::sound::devices() };
        S_OK
    } else {
        unsafe { f(this, flow, mask, out) }
    };
    unsafe { wrap_out(hr, out, 5, &[(4, mm_collection_item as *const () as usize)]) };
    hr
}

unsafe extern "system" fn mm_collection_item(this: Raw, index: u32, out: *mut Raw) -> HRESULT {
    let f: unsafe extern "system" fn(Raw, u32, *mut Raw) -> HRESULT =
        unsafe { std::mem::transmute(original(this, 4)) };
    let hr = unsafe { f(this, index, out) };
    unsafe { wrap_out(hr, out, 7, &[(3, mm_device_activate as *const () as usize)]) };
    hr
}

unsafe extern "system" fn mm_get_default(
    this: Raw,
    flow: u32,
    role: u32,
    out: *mut Raw,
) -> HRESULT {
    let f: unsafe extern "system" fn(Raw, u32, u32, *mut Raw) -> HRESULT =
        unsafe { std::mem::transmute(original(this, 4)) };
    let hr = if ours(flow) {
        unsafe { *out = crate::sound::device() };
        S_OK
    } else {
        unsafe { f(this, flow, role, out) }
    };
    unsafe { wrap_out(hr, out, 7, &[(3, mm_device_activate as *const () as usize)]) };
    hr
}

unsafe extern "system" fn mm_get_device(this: Raw, id: *const u16, out: *mut Raw) -> HRESULT {
    let f: unsafe extern "system" fn(Raw, *const u16, *mut Raw) -> HRESULT =
        unsafe { std::mem::transmute(original(this, 5)) };
    let hr = if ours(0) && unsafe { crate::sound::is_ours(id) } {
        unsafe { *out = crate::sound::device() };
        S_OK
    } else {
        unsafe { f(this, id, out) }
    };
    unsafe { wrap_out(hr, out, 7, &[(3, mm_device_activate as *const () as usize)]) };
    hr
}

unsafe extern "system" fn mm_device_activate(
    this: Raw,
    iid: *const Guid,
    ctx: u32,
    params: Raw,
    out: *mut Raw,
) -> HRESULT {
    let f: unsafe extern "system" fn(Raw, *const Guid, u32, Raw, *mut Raw) -> HRESULT =
        unsafe { std::mem::transmute(original(this, 3)) };
    let hr = unsafe { f(this, iid, ctx, params, out) };
    if hr >= 0 && !iid.is_null() && !out.is_null() && unsafe { *iid } == IID_IAUDIO_CLIENT {
        let client = unsafe { *out };
        let hooks = [
            (2, audio_release as *const () as usize),
            (3, audio_initialize as *const () as usize),
            (10, audio_start as *const () as usize),
            (11, audio_stop as *const () as usize),
            (13, audio_set_event as *const () as usize),
            (14, audio_get_service as *const () as usize),
        ];
        if unsafe { shadow_inner(client, 15, &hooks, false) } > 0 {
            let mut list = AUDIO_CLIENTS.lock().unwrap_or_else(|e| e.into_inner());
            if !list.iter().any(|c| c.ptr == client as usize) {
                list.push(AudioClient {
                    ptr: client as usize,
                    event: 0,
                    started: false,
                    format: Vec::new(),
                });
            }
        }
    }
    hr
}

unsafe extern "system" fn audio_release(client: Raw) -> u32 {
    let mut list = AUDIO_CLIENTS.lock().unwrap_or_else(|e| e.into_inner());
    let [add_ref, release]: [unsafe extern "system" fn(Raw) -> u32; 2] =
        [1, 2].map(|slot| unsafe { std::mem::transmute(original(client, slot)) });
    // The last one goes without the lock: Wine's calls `Stop`, and `audio_stop` takes the lock.
    let _held = if unsafe { add_ref(client) } == 2 {
        list.retain(|c| c.ptr != client as usize);
        drop(list);
        None
    } else {
        Some(list)
    };
    unsafe {
        release(client);
        release(client)
    }
}

unsafe extern "system" fn audio_initialize(
    client: Raw,
    mode: u32,
    flags: u32,
    length: i64,
    period: i64,
    format: *const u8,
    session: *const Guid,
) -> HRESULT {
    type Initialize =
        unsafe extern "system" fn(Raw, u32, u32, i64, i64, *const u8, *const Guid) -> HRESULT;
    let f: Initialize = unsafe { std::mem::transmute(original(client, 3)) };
    let hr = unsafe { f(client, mode, flags, length, period, format, session) };
    if hr >= 0 {
        let format = unsafe { crate::sound::format_of(format) };
        with_audio(client, |c| c.format = format);
    }
    hr
}

unsafe extern "system" fn audio_start(client: Raw) -> HRESULT {
    let f: unsafe extern "system" fn(Raw) -> HRESULT =
        unsafe { std::mem::transmute(original(client, 10)) };
    let hr = unsafe { f(client) };
    if hr >= 0 {
        with_audio(client, |c| c.started = true);
    }
    hr
}

unsafe extern "system" fn audio_stop(client: Raw) -> HRESULT {
    let f: unsafe extern "system" fn(Raw) -> HRESULT =
        unsafe { std::mem::transmute(original(client, 11)) };
    let hr = unsafe { f(client) };
    if hr >= 0 {
        with_audio(client, |c| c.started = false);
    }
    hr
}

unsafe extern "system" fn audio_set_event(client: Raw, event: Raw) -> HRESULT {
    let f: unsafe extern "system" fn(Raw, Raw) -> HRESULT =
        unsafe { std::mem::transmute(original(client, 13)) };
    let hr = unsafe { f(client, event) };
    if hr >= 0 {
        with_audio(client, |c| c.event = event as usize);
    }
    hr
}

unsafe extern "system" fn audio_get_service(
    client: Raw,
    riid: *const Guid,
    out: *mut Raw,
) -> HRESULT {
    let f: unsafe extern "system" fn(Raw, *const Guid, *mut Raw) -> HRESULT =
        unsafe { std::mem::transmute(original(client, 14)) };
    let hr = unsafe { f(client, riid, out) };
    if hr >= 0 && !riid.is_null() && unsafe { *riid } == IID_IAUDIO_RENDER_CLIENT {
        let hooks = [
            (3, audio_get_buffer as *const () as usize),
            (4, audio_release_buffer as *const () as usize),
        ];
        unsafe {
            wrap_out(hr, out, 5, &hooks);
            let render = *out as usize;
            with_audio(client, |c| {
                let mut buffers = BUFFERS.lock().unwrap();
                buffers.retain(|b| b.render != render);
                buffers.push(Buffer {
                    render,
                    format: c.format.clone(),
                    data: 0,
                });
            });
        }
        if crate::fs::isolate_dir().is_some() {
            line(format_args!(
                "audio: silenced IAudioRenderClient under RENIUM_ISOLATE_DIR"
            ));
        }
    }
    hr
}

/// What an `IAudioRenderClient` is given.
struct Buffer {
    render: usize,
    format: Vec<u8>,
    data: usize,
}

static BUFFERS: std::sync::Mutex<Vec<Buffer>> = std::sync::Mutex::new(Vec::new());

unsafe extern "system" fn audio_get_buffer(render: Raw, frames: u32, out: *mut Raw) -> HRESULT {
    let f: unsafe extern "system" fn(Raw, u32, *mut Raw) -> HRESULT =
        unsafe { std::mem::transmute(original(render, 3)) };
    let hr = unsafe { f(render, frames, out) };
    if hr >= 0 && crate::sound::taping() {
        let mut buffers = BUFFERS.lock().unwrap();
        if let Some(b) = buffers.iter_mut().find(|b| b.render == render as usize) {
            b.data = unsafe { *out } as usize;
        }
    }
    hr
}

unsafe extern "system" fn audio_release_buffer(render: Raw, frames: u32, flags: u32) -> HRESULT {
    let f: unsafe extern "system" fn(Raw, u32, u32) -> HRESULT =
        unsafe { std::mem::transmute(original(render, 4)) };
    const SILENT: u32 = 2;
    if crate::sound::taping() {
        let mut buffers = BUFFERS.lock().unwrap();
        if let Some(b) = buffers.iter_mut().find(|b| b.render == render as usize)
            && b.data != 0
        {
            let (data, silent) = (b.data as *const u8, flags & SILENT != 0);
            unsafe { crate::sound::heard(b.render, &b.format, data, frames, silent) };
            b.data = 0;
        }
    }
    let nobody = u32::from(crate::fs::isolate_dir().is_some()) * SILENT;
    unsafe { f(render, frames, flags | nobody) }
}

static NV_CREATE_FILE_W: AtomicUsize = AtomicUsize::new(0);

/// Redirect `NvMemMapStoragex.dll`'s `.nvph` shader cache files into `%LOCALAPPDATA%\ReniumStudio\dxcache`.
///
/// # Safety
/// `module` is a mapped `NvMemMapStoragex.dll` image with bound imports.
pub unsafe fn consider_nv_cache(module: *const u8, path: &str) {
    let hook = nv_cache_create_file_w as *const () as usize;
    if let Ok(Redirect::Done(genuine)) =
        unsafe { redirect(module, "kernel32.dll", "CreateFileW", hook) }
    {
        NV_CREATE_FILE_W.store(genuine, Release);
        line(format_args!("d3d: isolated NVIDIA DXCache in {path}"));
    }
}

fn nv_cache_dir() -> &'static [u16] {
    use std::os::windows::ffi::OsStrExt;
    static DIR: std::sync::OnceLock<Vec<u16>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::var_os("LOCALAPPDATA")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("ReniumStudio\\dxcache");
        let _ = std::fs::create_dir_all(&dir);
        dir.as_os_str()
            .encode_wide()
            .chain([b'\\' as u16])
            .collect()
    })
}

unsafe extern "system" fn nv_cache_create_file_w(
    name: *const u16,
    access: u32,
    share: u32,
    sa: *mut c_void,
    disp: u32,
    flags: u32,
    tmpl: Raw,
) -> Raw {
    const PROBE: [u16; 8] = [b'0' as u16; 8];
    let orig: unsafe extern "system" fn(*const u16, u32, u32, *mut c_void, u32, u32, Raw) -> Raw =
        unsafe { std::mem::transmute(NV_CREATE_FILE_W.load(Acquire)) };
    if !name.is_null() {
        let mut len = 0;
        while unsafe { *name.add(len) } != 0 {
            len += 1;
        }
        let s = unsafe { std::slice::from_raw_parts(name, len) };
        if len >= 5
            && s[len - 5..]
                .iter()
                .zip(*b".nvph")
                .all(|(&c, b)| c < 128 && (c as u8).eq_ignore_ascii_case(&b))
        {
            let file = match s
                .iter()
                .rposition(|&c| c == b'\\' as u16 || c == b'/' as u16)
            {
                Some(i) => &s[i + 1..],
                None => s,
            };
            if !file.is_empty() {
                let prefix = nv_cache_dir();
                let mut out = Vec::with_capacity(prefix.len() + file.len() + 1);
                out.extend_from_slice(prefix);
                out.extend_from_slice(file);
                out.push(0);
                let (d, f) = if disp == 1 && file.starts_with(&PROBE) {
                    (2, flags | 0x0400_0000)
                } else {
                    (disp, flags)
                };
                return unsafe { orig(out.as_ptr(), access, share, sa, d, f, tmpl) };
            }
        }
    }
    unsafe { orig(name, access, share, sa, disp, flags, tmpl) }
}
