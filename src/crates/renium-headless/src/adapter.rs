//! Which graphics adapter the engine draws with.
use serde_json::{Value, json};
use std::process::Command;
use std::sync::OnceLock;

/// The answer to `adapter`, from a process of its own: the graphics driver does not leave the one
/// that has asked for it.
pub fn asked(timeout: std::time::Duration) -> Result<Value, String> {
    static FOUND: OnceLock<Value> = OnceLock::new();
    if let Some(found) = FOUND.get() {
        return Ok(found.clone());
    }
    let own = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut child = Command::new(own);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        child.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    let out = renium_headless::checked_output(
        child.arg("--probe-adapter"),
        timeout,
        "graphics adapter query",
    )
    .map_err(|e| e.to_string())?;
    let found = serde_json::from_str(&out).map_err(|e| format!("graphics adapter reply: {e}"))?;
    Ok(FOUND.get_or_init(|| found).clone())
}

#[cfg(target_os = "macos")]
pub fn found() -> Result<Value, String> {
    use objc2_metal::{MTLCreateSystemDefaultDevice, MTLDevice};
    let device = MTLCreateSystemDefaultDevice().ok_or("no Metal device")?;
    Ok(json!({ "name": device.name().to_string(), "graphics_card": true }))
}

/// The one Studio takes: the fastest.
#[cfg(windows)]
pub fn found() -> Result<Value, String> {
    use windows::Win32::Graphics::Dxgi::{
        DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, IDXGIAdapter1,
        IDXGIFactory6,
    };
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::core::{Error, GUID, HRESULT, Interface as _, s, w};
    const MICROSOFT: u32 = 0x1414;
    const MESA: u32 = 0x10005;
    // SAFETY: Windows' own function by its documented signature.
    let adapter = unsafe {
        LoadLibraryW(w!("dxgi.dll")).and_then(|dxgi| {
            let create = GetProcAddress(dxgi, s!("CreateDXGIFactory1"));
            let create = create.ok_or_else(Error::from_thread)?;
            type Create = extern "system" fn(*const GUID, *mut Option<IDXGIFactory6>) -> HRESULT;
            let create: Create = std::mem::transmute(create);
            let mut factory = None;
            create(&IDXGIFactory6::IID, &mut factory).ok()?;
            let factory = factory.ok_or_else(Error::empty)?;
            let first: IDXGIAdapter1 =
                factory.EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE)?;
            first.GetDesc1()
        })
    };
    let adapter = adapter.map_err(|e| match renium_ipc::linux::vulkan_hint() {
        Some(hint) => format!("no graphics adapter: {} {hint}", e.message()),
        None => format!("no graphics adapter: {}", e.message()),
    })?;
    let name = adapter.Description.split(|c| *c == 0).next().unwrap();
    let software = adapter.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0
        || [MICROSOFT, MESA].contains(&adapter.VendorId);
    Ok(json!({ "name": String::from_utf16_lossy(name), "graphics_card": !software }))
}
