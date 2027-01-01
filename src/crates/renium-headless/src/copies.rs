//! Renium's own copies of Roblox Studio, and which of them to start from.
use anyhow::{Result, bail, ensure};
pub use renium_fetch::{newest as offered, offline};
use serde::Deserialize;
use std::{
    env,
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
};

pub const EXE: &str = "RobloxStudioBeta.exe";
pub const BRIDGE: &str = "WebView2Loader.dll";
pub const BACKEND_DLL: &str = "renium_backend.dll";
pub const MANIFEST: &str = "manifest.json";
/// In a copy whose engine could not open a place.
pub const UNFIT: &str = ".renium-unfit";

#[derive(Deserialize)]
pub struct BundleHead {
    schema: u32,
    pub version: String,
    pub launchable: Option<bool>,
    pub mode: Option<String>,
    #[serde(default)]
    pub missing: Vec<String>,
}

pub fn cache_dir() -> PathBuf {
    env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(env::temp_dir)
        .join("ReniumStudio")
}

/// The folder of the build that a person starts on Linux or the Mac, where a starter runs us.
pub fn first() -> Option<PathBuf> {
    env::var_os("RENIUM_FIRST").map(PathBuf::from)
}

pub fn programs() -> PathBuf {
    let exe = env::current_exe().unwrap_or_default();
    exe.parent().unwrap_or(Path::new("")).into()
}

/// This build's folder. Under a starter the programs are in its folder `app`.
pub fn here() -> PathBuf {
    let mut dir = programs();
    if first().is_some() {
        dir.pop();
    }
    dir
}

/// Where the builds are that Renium fetches of itself.
pub fn builds() -> PathBuf {
    env::var_os("RENIUM_BUILDS")
        .map_or_else(|| cache_dir().join(renium_fetch::BUILDS), PathBuf::from)
}

pub fn number() -> u32 {
    let text = fs::read_to_string(programs().join("build.txt"));
    text.map_or(0, |n| n.trim().parse().unwrap_or_default())
}

/// The builds that Renium fetched, the newest first. A program that somebody compiled has no number,
/// and doesn't give way to them.
pub fn all() -> Vec<(u32, PathBuf)> {
    if number() == 0 {
        return Vec::new();
    }
    let entries = fs::read_dir(builds()).into_iter().flatten().flatten();
    let builds = entries.filter_map(|e| Some((e.file_name().to_str()?.parse().ok()?, e.path())));
    let mut builds: Vec<_> = builds.collect();
    builds.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
    builds
}

pub fn tidy() {
    if fetched() {
        for dir in shared(&cache_dir()) {
            crate::follow::sweep(&dir);
        }
    }
    let own = number();
    for (i, (_, dir)) in all().into_iter().filter(|(n, _)| *n < own).enumerate() {
        if i == 0 {
            crate::follow::sweep(&dir.join("engine"));
        } else if !["renium-shell.exe", "renium-headless.exe"]
            .iter()
            .any(|f| crate::follow::in_use(&dir.join(f)))
        {
            crate::follow::remove(&dir);
        }
    }
}

/// Whether Renium fetched this build itself.
pub fn fetched() -> bool {
    here().parent() == Some(&builds())
}

/// Our copies, one folder for each Studio version. A build that Renium fetched keeps its own beside it,
/// so that it can get ready while the one before still runs. Other builds share the cache.
pub fn folder() -> PathBuf {
    if fetched() {
        return programs().join("engine");
    }
    available(&cache_dir())
}

pub fn shared(cache: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![cache.join("engine")];
    dirs.extend(
        (2..)
            .map(|n| cache.join(format!("engine-{n}")))
            .take_while(|d| d.is_dir()),
    );
    dirs
}

/// Prefer our existing copy even if a lower numbered folder has become free.
fn available(cache: &Path) -> PathBuf {
    let dirs = shared(cache);
    // On the usual single-copy start the caller already checks the backend bytes.
    if let [only] = dirs.as_slice()
        && !busy(only)
    {
        return only.clone();
    }
    dirs.iter()
        .find(|dir| newest_ready(dir).is_some())
        .or_else(|| dirs.iter().find(|dir| !busy(dir)))
        .cloned()
        .unwrap_or_else(|| cache.join(format!("engine-{}", dirs.len() + 1)))
}

/// The numbers of a version, to tell which of two is newer.
pub fn version_number(version: &str) -> [u32; 4] {
    let mut parts = version.split('.').map(|n| n.parse().unwrap_or_default());
    std::array::from_fn(|_| parts.next().unwrap_or_default())
}

pub fn is_release_version(s: &str) -> bool {
    let mut count = 0usize;
    for part in s.split('.') {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        count += 1;
    }
    count == 4
}

/// The versions in `parent`, the newest first, whatever became of them.
pub fn versions(parent: &Path) -> Vec<String> {
    let entries = fs::read_dir(parent).into_iter().flatten().flatten();
    let mut versions: Vec<_> = entries
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| is_release_version(name))
        .collect();
    versions.sort_by_key(|name| std::cmp::Reverse(version_number(name)));
    versions
}

/// The newest complete copy in `parent` that belongs to this Renium and is not known to fail.
pub fn newest_ready(parent: &Path) -> Option<PathBuf> {
    newest_but(parent, OsStr::new(""))
}

pub fn newest_but(parent: &Path, not: &OsStr) -> Option<PathBuf> {
    let backend = own_backend();
    let ready = |name: &String| is_ready_bundle(&parent.join(name), name, backend.as_deref());
    versions(parent)
        .iter()
        .filter(|name| not != OsStr::new(name))
        .find(|name| ready(name) && !unfit(&parent.join(name)))
        .map(|name| parent.join(name))
}

/// Whether this Renium could not work with the copy at `dir`. A newer Renium tries it again.
pub fn unfit(dir: &Path) -> bool {
    dir.join(UNFIT).exists() && own_backend().is_none_or(|b| files_identical(&dir.join(BRIDGE), &b))
}

/// Whether an engine runs from one of the copies in `parent`.
pub fn busy(parent: &Path) -> bool {
    let bridge = |version: &String| parent.join(version).join(BRIDGE);
    versions(parent).iter().any(|v| in_use(&bridge(v)))
}

/// Whether a program runs from `file`, or has it loaded. Windows lets nobody write to it then;
/// that it can be opened for deleting says nothing.
pub fn in_use(file: &Path) -> bool {
    conflict(file).is_some()
}

pub fn conflict(file: &Path) -> Option<std::io::Error> {
    OpenOptions::new()
        .write(true)
        .open(file)
        .err()
        .filter(sharing_violation)
}

pub fn sharing_violation(e: &std::io::Error) -> bool {
    e.raw_os_error() == Some(32) // ERROR_SHARING_VIOLATION
}

/// The library beside this program that the engine of a copy loads.
pub fn own_backend() -> Option<PathBuf> {
    let path = env::current_exe().ok()?.parent()?.join(BACKEND_DLL);
    path.is_file().then_some(path)
}

pub fn is_ready_bundle(dir: &Path, version: &str, expected_backend: Option<&Path>) -> bool {
    let Some(head) = read_bundle_head(dir) else {
        return false;
    };
    let bridge = dir.join(BRIDGE);
    head.schema == 5
        && head.version == version
        && head.launchable != Some(false)
        && head.mode.is_none()
        && exe_version(&dir.join(EXE)).ok().as_deref() == Some(version)
        && bridge.is_file()
        // The editor can share Rodium's cache, but needs its own window resources.
        && expected_backend.is_none_or(|b| {
            (!b.with_file_name("renium-shell.exe").is_file() || dir.join("ui_spec.json").is_file())
                && files_identical(&bridge, b)
        })
}

pub fn read_bundle_head(dir: &Path) -> Option<BundleHead> {
    let mut file = File::open(dir.join(MANIFEST)).ok()?;
    let len = file.metadata().ok()?.len();
    if len <= 4096 {
        let mut bytes = Vec::with_capacity(len as usize);
        file.read_to_end(&mut bytes).ok()?;
        return serde_json::from_slice(&bytes).ok();
    }
    let mut buf = [0u8; 1024];
    let n = file.read(&mut buf).ok()?;
    let head = &buf[..n];
    let mut tail = [0u8; 64];
    file.seek(SeekFrom::End(-(tail.len() as i64))).ok()?;
    file.read_exact(&mut tail).ok()?;
    if head.starts_with(b"{\"schema\":5,")
        && tail.trim_ascii_end().ends_with(b"}]}")
        && let Some(cut) = head.windows(8).position(|w| w == b"\"bundle\"")
        && let Ok(prefix) = std::str::from_utf8(&head[..cut])
        && let Ok(parsed) = serde_json::from_str::<BundleHead>(&format!(
            "{}}}",
            prefix.trim_end().trim_end_matches(',')
        ))
    {
        return Some(parsed);
    }
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut bytes = Vec::with_capacity(len as usize);
    file.read_to_end(&mut bytes).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn files_identical(a: &Path, b: &Path) -> bool {
    let (Ok(mut fa), Ok(mut fb)) = (File::open(a), File::open(b)) else {
        return false;
    };
    let (Ok(ma), Ok(mb)) = (fa.metadata(), fb.metadata()) else {
        return false;
    };
    if !ma.is_file() || !mb.is_file() || ma.len() != mb.len() {
        return false;
    }
    let mut ba = [0u8; 64 * 1024];
    let mut bb = [0u8; 64 * 1024];
    loop {
        let Ok(na) = fa.read(&mut ba) else {
            return false;
        };
        if na == 0 {
            return true;
        }
        if fb.read_exact(&mut bb[..na]).is_err() || ba[..na] != bb[..na] {
            return false;
        }
    }
}

pub fn exe_version(exe: &Path) -> Result<String> {
    #[link(name = "version")]
    unsafe extern "system" {
        fn GetFileVersionInfoSizeW(file: *const u16, handle: *mut u32) -> u32;
        fn GetFileVersionInfoW(file: *const u16, handle: u32, len: u32, data: *mut u8) -> i32;
        fn VerQueryValueW(
            block: *const u8,
            sub_block: *const u16,
            buffer: *mut *const core::ffi::c_void,
            len: *mut u32,
        ) -> i32;
    }
    let wide: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    let mut handle = 0u32;
    let size = unsafe { GetFileVersionInfoSizeW(wide.as_ptr(), &mut handle) };
    ensure!(size > 0, "no version resource in {}", exe.display());
    let mut buf = vec![0u8; size as usize];
    let ok = unsafe { GetFileVersionInfoW(wide.as_ptr(), 0, size, buf.as_mut_ptr()) };
    ensure!(
        ok != 0,
        "failed reading version info from {}",
        exe.display()
    );
    // Read StringFileInfo FileVersion so build numbers > 65535 are preserved (matches renium-prep).
    let trans_key: Vec<u16> = "\\VarFileInfo\\Translation"
        .encode_utf16()
        .chain([0])
        .collect();
    let mut ptr: *const core::ffi::c_void = std::ptr::null();
    let mut len = 0u32;
    let mut langs = Vec::new();
    if unsafe { VerQueryValueW(buf.as_ptr(), trans_key.as_ptr(), &mut ptr, &mut len) } != 0
        && !ptr.is_null()
        && len >= 4
    {
        for i in 0..(len as usize / 4) {
            let pair = unsafe { std::ptr::read_unaligned(ptr.cast::<[u16; 2]>().add(i)) };
            langs.push(pair);
        }
    }
    if langs.is_empty() {
        langs.push([0x0409, 0x04b0]);
    }
    for [lang, cp] in langs {
        let sub: Vec<u16> = format!("\\StringFileInfo\\{lang:04x}{cp:04x}\\FileVersion")
            .encode_utf16()
            .chain([0])
            .collect();
        let (mut vptr, mut vlen) = (std::ptr::null(), 0u32);
        if unsafe { VerQueryValueW(buf.as_ptr(), sub.as_ptr(), &mut vptr, &mut vlen) } != 0
            && !vptr.is_null()
            && vlen > 0
        {
            let slice = unsafe { std::slice::from_raw_parts(vptr.cast::<u16>(), vlen as usize) };
            let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
            let raw = String::from_utf16_lossy(&slice[..end]).replace(',', ".");
            let fields: Vec<_> = raw.split('.').map(str::trim).collect();
            if fields.len() == 4 && fields.iter().all(|n| n.parse::<u32>().is_ok()) {
                return Ok(fields.join("."));
            }
        }
    }
    bail!("missing string FileVersion in {}", exe.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number() {
        let newer = |a, b| version_number(a) > version_number(b);
        assert!(newer("0.751.0.7511598", "0.751.0.7511587"));
        assert!(newer("0.1000.0.1", "0.751.0.7511598"));
        assert!(!newer("0.751.0.7511598", "0.751.0.7511598"));
    }

    #[test]
    fn files_identical_rejects_mismatched_backend_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let old_dll = dir.path().join("WebView2Loader.dll");
        let new_dll = dir.path().join("renium_backend.dll");
        fs::write(&old_dll, b"backend-v1-old-wire").unwrap();
        fs::write(&new_dll, b"backend-v2-new-wire").unwrap();
        assert!(!files_identical(&old_dll, &new_dll));
        fs::write(&old_dll, b"backend-v2-new-wire").unwrap();
        assert!(files_identical(&old_dll, &new_dll));
    }

    #[test]
    fn a_third_build_can_start_while_two_others_are_running() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path();
        let [first, _second] = ["engine", "engine-2"].map(|name| {
            let version = cache.join(name).join("0.751.0.7511608");
            fs::create_dir_all(&version).unwrap();
            let dll = version.join(BRIDGE);
            fs::write(&dll, "other build").unwrap();
            fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(dll)
                .unwrap()
        });
        assert_eq!(available(cache), cache.join("engine-3"));
        drop(first);
        assert_eq!(available(cache), cache.join("engine"));
    }

    #[test]
    fn a_running_program_is_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let running = env::current_exe().unwrap();
        let idle = dir.path().join("engine.exe");
        fs::copy(&running, &idle).unwrap();
        assert!(!in_use(&idle) && !in_use(&dir.path().join("none.exe")));
        assert!(in_use(&running));
    }
}
