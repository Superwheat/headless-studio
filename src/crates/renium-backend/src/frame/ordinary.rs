//! The ordinary editor runs no bridge. Its Qt extension loads just the profiler
//! addresses from the trusted prep manifest beside this DLL.
use super::{PROFILER_IDLE, PROFILER_STATE, Rules, idle_profiler, private_bytes};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

#[derive(serde::Deserialize)]
struct Manifest {
    exe_sha256: String,
    render: Rules,
}

#[unsafe(no_mangle)]
pub extern "C" fn renium_studio_memory() -> Option<extern "C" fn()> {
    let exe = std::env::current_exe().ok()?;
    if !exe
        .file_name()?
        .eq_ignore_ascii_case("RobloxStudioBeta.exe")
    {
        return None;
    }
    let dir = std::path::PathBuf::from(std::env::var_os("QT_PLUGIN_PATH")?);
    let bytes = std::fs::read(dir.join("manifest.json")).ok()?;
    let manifest: Manifest = serde_json::from_slice(&bytes).ok()?;
    let p = manifest.render.profiler;
    let idle = p.idle?;
    let mut hash = Sha256::new();
    std::io::copy(&mut std::fs::File::open(exe).ok()?, &mut hash).ok()?;
    if manifest.exe_sha256 != format!("{:x}", hash.finalize()) || p.state == 0 || idle.contains(&0)
    {
        return None;
    }
    // SAFETY: null selects the executable whose digest we just checked.
    let base = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    PROFILER_IDLE
        .set(idle.map(|rva| base + rva as usize))
        .ok()?;
    PROFILER_STATE.store(base + p.state as usize, Relaxed);
    Some(tick)
}

extern "C" fn tick() {
    // A Stop or place close drops hundreds of MiB. Avoid cycling the buffers
    // on every timer tick while the editor is still writing waypoint labels.
    static PEAK: AtomicUsize = AtomicUsize::new(0);
    let now = private_bytes();
    if now != 0 && PEAK.fetch_max(now, Relaxed) > now + (256 << 20) {
        PEAK.store(now, Relaxed);
        idle_profiler(true);
    }
}
