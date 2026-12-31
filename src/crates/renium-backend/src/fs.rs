//! File-system isolation hooks on Studio, `Qt5Core.dll`, `msvcp140.dll` and `ucrtbase.dll`.
//!
//! Always blocks `%LOCALAPPDATA%\Roblox\OTAPlugins` so OTA built-in plugins cannot bypass the
//! bundle strip policy. When `RENIUM_ISOLATE_DIR` is set (`none`/empty to block, or a scratch
//! root directory to redirect into `<root>\Plugins`, `<root>\AutoSaves`,
//! `<root>\CustomRibbonTabs` and `<root>\DefaultInstances`), local user plugins, AutoSaves, the
//! account's ribbon and its default instances are isolated from the user's real `%LOCALAPPDATA%\Roblox` folders.
use crate::iat::{Redirect, redirect};
use crate::speed::Speed;
use crate::trace::{self, line, wide};
use core::ffi::{CStr, c_char, c_void};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Seek as _, Write as _};
use std::mem::ManuallyDrop;
use std::os::windows::{ffi::OsStringExt as _, io::FromRawHandle as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_DISK_FULL, ERROR_FILE_NOT_FOUND,
    ERROR_INVALID_PARAMETER, ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION, FILETIME, GENERIC_READ,
    GENERIC_WRITE, GetLastError, HANDLE, INVALID_HANDLE_VALUE, SetLastError,
};
use windows_sys::Win32::Storage::FileSystem::{
    CREATE_ALWAYS, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, FindClose,
    FindFirstFileW, FindNextFileW, GetFileAttributesExW, INVALID_FILE_ATTRIBUTES, OPEN_ALWAYS,
    OPEN_EXISTING, WIN32_FILE_ATTRIBUTE_DATA, WIN32_FIND_DATAW,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_ALL_ACCESS, KEY_READ, KEY_WRITE,
    REG_OPTION_VOLATILE, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteTreeW,
    RegEnumKeyExW, RegEnumValueW, RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW, RegSetValueExW,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, GetProcessTimes, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION,
};

const HRESULT_FILE_NOT_FOUND: i32 = -2147024894;

enum Action {
    Pass,
    Block,
    Redirect(Vec<u16>),
}

/// Configured `RENIUM_ISOLATE_DIR`: `None` when unset, `Some(None)` when blocking (`none` or
/// empty), `Some(Some(root))` when redirecting into folders of `<root>`.
pub(crate) fn isolate_dir() -> Option<Option<&'static Path>> {
    static DIR: OnceLock<Option<Option<PathBuf>>> = OnceLock::new();
    DIR.get_or_init(|| {
        let val = std::env::var_os("RENIUM_ISOLATE_DIR")?;
        let s = val.to_string_lossy();
        let trimmed = s.trim_end_matches(['\\', '/']);
        Some(
            (!trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("none"))
                .then(|| PathBuf::from(trimmed)),
        )
    })
    .as_ref()
    .map(|o| o.as_deref())
}

/// The user's folder of local plugins, for a session without a window that has the user's plugins, with
/// their settings and those from the store.
pub(crate) fn own_plugins() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| std::env::var_os("RENIUM_OWN_PLUGINS").map(PathBuf::from))
        .as_deref()
}

/// Local plugins in order of precedence. A test profile replaces the user's
/// folders, but the session's --plugin files still take precedence over it.
pub(crate) fn plugin_dirs() -> [Option<&'static Path>; 2] {
    static DIRS: OnceLock<[Option<PathBuf>; 2]> = OnceLock::new();
    let dirs = DIRS.get_or_init(|| {
        let local = match isolate_dir() {
            Some(None) => return [None, None],
            Some(Some(root)) => root.join("Plugins"),
            None => crate::d3d::local_app_data().join("Roblox/Plugins"),
        };
        match std::env::var_os("RENIUM_SESSION_PLUGINS") {
            Some(dir) => [Some(dir.into()), Some(local)],
            None => [Some(local), own_plugins().map(Path::to_path_buf)],
        }
    });
    dirs.each_ref().map(Option::as_deref)
}

/// Where the engine finds `file` of the folder of local plugins.
pub(crate) fn plugin_path(file: &str) -> Option<PathBuf> {
    let [session, own] = plugin_dirs();
    let given = session.map(|dir| dir.join(file));
    match own.filter(|own| own.is_dir()) {
        Some(own) => Some(given.filter(|g| g.is_file()).unwrap_or(own.join(file))),
        None => given,
    }
}

/// The files of the local plugins that start with a place.
pub(crate) fn plugin_files() -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = Vec::new();
    for dir in plugin_dirs().into_iter().flatten() {
        for file in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if !files
                .iter()
                .any(|f| f.file_name() == Some(&file.file_name()))
            {
                files.push(file.path());
            }
        }
    }
    files
}

/// Studio's folder for recovery files; none when it is blocked.
pub(crate) fn autosaves() -> Option<PathBuf> {
    match isolate_dir() {
        Some(root) => Some(root?.join("AutoSaves")),
        None => Some(
            PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"Roblox\RobloxStudio\AutoSaves"),
        ),
    }
}

/// A recovery copy's name in our own folder. Studio adds up to 45 characters to that of the place, and
/// when Windows or the disk finds the result too long, there is no copy.
pub(crate) fn copy_name(file: &str) -> String {
    let start = file.rfind(['\\', '/']).map_or(0, |at| at + 1);
    let (cut, end) = (start + 100, file.len().saturating_sub(50));
    if end <= cut || isolate_dir().is_none() {
        return file.into();
    }
    let (cut, end) = (file.floor_char_boundary(cut), file.ceil_char_boundary(end));
    format!("{}{}", &file[..cut], &file[end..])
}

/// The newest recovery copy of the open place.
pub(crate) static COPY: Mutex<String> = Mutex::new(String::new());

pub(crate) fn last_copy() -> Option<PathBuf> {
    let copy = COPY.lock().unwrap();
    let file = Path::new(&*copy).file_name()?.to_str()?;
    let copy = autosaves()?.join(copy_name(file));
    // Studio reserves the final name with an empty file before it writes the copy.
    let whole = copy.metadata().is_ok_and(|m| m.is_file() && m.len() > 0);
    whole.then_some(copy)
}

/// Note the last copy of a new place for the next Start Page, as the shell's `unsaved.rs` notes
/// those of the autosave. `before` is the copy so far, or the file the place is in.
pub(crate) fn note_copy(copy: &Path, before: &str) -> Option<()> {
    let notes = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"ReniumStudio\Unsaved");
    let note = |copy: &Path| Some(notes.join(copy.file_name()?).with_extension("txt"));
    let old = note(Path::new(before)).filter(|n| n.exists());
    if before.is_empty() || old.is_some() {
        std::fs::create_dir_all(&notes).ok()?;
        std::fs::write(note(copy)?, copy.to_str()?).ok()?;
        std::fs::remove_file(old?).ok()?;
    }
    Some(())
}

/// Isolated logs directory (`<root>\Logs` for `RENIUM_ISOLATE_DIR=<root>`; for
/// `RENIUM_ISOLATE_DIR=none` a temporary folder), with `crashes` pre-created so Studio's
/// non-recursive `CreateDirectoryW("...\logs\crashes")` and `FLog` never fail.
pub(crate) fn isolate_logs_dir() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let mode = isolate_dir()?;
        let dir = match mode {
            Some(root) => root.join("Logs"),
            None => std::env::var_os("RENIUM_HEADLESS_LOGS")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    std::env::temp_dir().join(format!("renium-logs-{}", std::process::id()))
                }),
        };
        let _ = std::fs::create_dir_all(dir.join("crashes"));
        Some(dir)
    })
    .as_deref()
}

/// Studio's own log of this process.
static LOG: Mutex<Option<PathBuf>> = Mutex::new(None);

pub(crate) fn log_size() -> u64 {
    let log = LOG.lock().unwrap().clone();
    log.and_then(|log| std::fs::metadata(log).ok())
        .map_or(0, |log| log.len())
}

/// Why a place did not open, if the log has it behind its first `from` bytes.
pub(crate) fn place_failure(from: u64) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let log = LOG.lock().unwrap().clone()?;
    let mut log = std::fs::File::open(log).ok()?;
    log.seek(SeekFrom::Start(from)).ok()?;
    let mut new = Vec::new();
    log.read_to_end(&mut new).ok()?;
    let new = String::from_utf8_lossy(&new);
    new.lines()
        .find_map(renium_ipc::place_failure)
        .map(str::to_owned)
}

pub(crate) fn remove_registry() {
    // A root keeps its settings for the next start; that one removes them after copying.
    if matches!(isolate_dir(), Some(None))
        && let Some(root) = REG_ISOLATE_ROOT.get()
    {
        // SAFETY: valid NUL-terminated subkey under HKCU; deletes only this process's volatile key.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, root.as_ptr()) };
    }
}

fn eq_ascii(slice: &[u16], lit: &[u8]) -> bool {
    slice.len() == lit.len()
        && slice
            .iter()
            .zip(lit)
            .all(|(&c, &b)| c < 128 && (c as u8).eq_ignore_ascii_case(&b))
}

fn segment_tail<'a>(path: &'a [u16], seg: &[u8]) -> Option<&'a [u16]> {
    let n = seg.len();
    let i = (1..=path.len().saturating_sub(n)).find(|&i| {
        matches!(path[i - 1], 0x5C | 0x2F)
            && (i + n == path.len() || matches!(path[i + n], 0x5C | 0x2F | 0x2A))
            && eq_ascii(&path[i..i + n], seg)
    })?;
    Some(&path[i + n..])
}

fn contains_ascii(path: &[u16], needle: &[u8]) -> bool {
    path.windows(needle.len()).any(|w| eq_ascii(w, needle))
}

fn pair_tail<'a>(path: &'a [u16], parent: &[u8], leaf: &[u8]) -> Option<&'a [u16]> {
    let total = parent.len() + 1 + leaf.len();
    if path.len() <= total {
        return None;
    }
    for i in 1..=path.len() - total {
        let sep = i + parent.len();
        let end = sep + 1 + leaf.len();
        if matches!(path[i - 1], 0x5C | 0x2F)
            && matches!(path[sep], 0x5C | 0x2F)
            && (end == path.len() || matches!(path[end], 0x5C | 0x2F | 0x2A))
            && eq_ascii(&path[i..sep], parent)
            && eq_ascii(&path[sep + 1..end], leaf)
        {
            return Some(&path[end..]);
        }
    }
    None
}

/// Studio's settings as they are now, in a file of this process, which names the usual folder of local
/// plugins: any other Studio may name one of its own there, at any moment.
fn own_settings(path: &[u16]) -> Option<PathBuf> {
    if !contains_ascii(path, b"GlobalSettings_") || !is_settings_file(path) {
        return None;
    }
    let path = PathBuf::from(String::from_utf16_lossy(path));
    let name = path.file_name()?.to_str()?;
    let usual = crate::d3d::local_app_data().join("Roblox/Plugins");
    let text = with_plugins_dir(&std::fs::read_to_string(&path).ok()?, usual.to_str()?)?;
    let own = isolate_logs_dir()?.join(format!("{}-{name}", std::process::id()));
    std::fs::write(&own, text).ok()?;
    Some(own)
}

fn with_plugins_dir(settings: &str, dir: &str) -> Option<String> {
    let (before, rest) = settings.split_once("\"PluginsDir\">")?;
    let (_, after) = rest.split_once('<')?;
    let dir = dir.replace('\\', "/").replace('&', "&amp;");
    Some(format!("{before}\"PluginsDir\">{dir}<{after}"))
}

/// Where Studio keeps what plugins save with `SetSetting`, a file for each setting.
fn plugin_settings(path: &[u16]) -> Option<&[u16]> {
    pair_tail(path, b"rbx-storage", b"p36")
}

/// What follows `Roblox\<user id>\InstalledPlugins`: the store's plugins.
fn store_plugins(path: &[u16]) -> Option<&[u16]> {
    let name = b"installedplugins";
    let at = (1..(path.len() + 1).checked_sub(name.len())?).find(|&i| {
        matches!(path[i - 1], 0x5C | 0x2F) && eq_ascii(&path[i..i + name.len()], name)
    })?;
    Some(&path[at + name.len()..])
}

const SIGNED: &[u8] = b"optimized_embedded_signature";
const TRANSFORM: &[u8] = b"transformdragger.rbxm";

fn skip_tools() -> bool {
    // The shell drives its own tools. Separate players and servers have no Edit view.
    !crate::headless::no_shell() || crate::headless::tested()
}

fn should_block(path: &[u16]) -> bool {
    segment_tail(path, b"otaplugins").is_some()
        || skip_tools()
            && (pair_tail(path, b"builtinplugins", SIGNED).is_some()
                || pair_tail(path, SIGNED, TRANSFORM).is_some())
}

#[cfg(feature = "oracle")]
fn oracle() -> bool {
    static ACTIVE: OnceLock<bool> = OnceLock::new();
    *ACTIVE.get_or_init(|| std::env::var_os("RENIUM_ORACLE").is_some())
}

/// Studio reads the profile's overrides instead of the bundle's if that file exists, even
/// when it is empty. Keep the user's other switches in a private copy for this engine.
/// Studio drops a mouse button's press within 16 ms of its last, whichever window or test had
/// that. From a real mouse it may be a switch that bounces, here it is a script's next click.
fn client_settings(path: &[u16]) -> Option<PathBuf> {
    type Settings = serde_json::Map<String, serde_json::Value>;
    let tail = pair_tail(path, b"clientsettings", b"clientappsettings.json")?;
    if !tail.is_empty() || !crate::headless::no_shell() {
        return None;
    }
    let bundle = std::env::current_exe()
        .ok()?
        .with_file_name("ClientSettings/ClientAppSettings.json");
    let bytes = std::fs::read(std::ffi::OsString::from_wide(path)).ok()?;
    let mut local: Settings = serde_json::from_slice(&bytes).unwrap_or_default();
    local.extend(serde_json::from_slice::<Settings>(&std::fs::read(bundle).ok()?).ok()?);
    local.insert("FIntCLI20390_2".into(), "0".into());
    // One in a hundred editors records a large API usage report per DataModel.
    // Batching the two reports after Solo commits another 30–50 MiB at rest.
    local.insert("DFIntEngineApiMetricsActiveThrottle".into(), "0".into());
    // The MaterialVariant beta discards saved texture packs and changes Overlay
    // rendering in a random 5% of engines. Keep explicit beta choices.
    if Speed::MaterialPacks.on() {
        local
            .entry("FIntMaterialVariantAlphaModeRolloutHundredthPercent")
            .or_insert_with(|| "0".into());
    }
    let editor = !crate::qt::test_process();
    if editor {
        // Studio's fast duplicate ID check keeps one weak index instead of
        // two maps that each retain every instance in the place.
        local
            .entry("FFlagStudioUseFastCollisionDetector")
            .or_insert_with(|| "True".into());
        // With one shared package definition and overrides, reopening can duplicate
        // parts. Save each copy in full by default. Keep reading both formats.
        local
            .entry("FFlagExtractPackageDefinition_Dehydration")
            .or_insert_with(|| "False".into());
    }
    // Even a cached place needs asset locations. A third batch in flight shortens
    // the wait for the first picture. A fourth sends more small requests.
    if editor && Speed::AssetBatches.on() {
        local
            .entry("DFIntNumConcurrentBatchWorkflowsPerAssetProviderInstance")
            .or_insert_with(|| "3".into());
    }
    // Keep small join entries in SQLite. Studio's built-in 96 KiB limit avoids
    // creating and flushing hundreds of separate files on the first join.
    if crate::launch::join_cache() || (editor && Speed::JoinCache.on()) {
        local.insert("DFIntSQLiteCacheMaxBlobSizeBytes".into(), "98304".into());
    }
    // Studio lets twice this many downloads run at once. The first picture of a
    // large place can need thousands of files from a single host, and each waits
    // for the way there and back. More than 64 brings nothing even 40 ms away.
    if editor && Speed::AssetDownloads.on() {
        local
            .entry("FIntHttpCurlMaxCachedHandlesPerHost")
            .or_insert_with(|| "32".into());
    }
    // Let Studio handle early recovery requests after an edit and before Play.
    // It still checks that recovery is enabled and there are changes to save.
    local.insert(
        "FFlagDebugSimulateUserAutoSaveStarted".into(),
        "True".into(),
    );
    local.insert(
        "FIntAutoSaveTimeoutIntervalMs".into(),
        crate::plugins::RECOVERY_MS.to_string().into(),
    );
    // The ground shows the plain material for up to 600 frames until the pack of a MaterialVariant is
    // checked, which never comes in Edit once a test had it made. A picture draws only a few.
    local.insert("FIntMvTpValidationRetryLimit".into(), "1".into());
    // Roblox's own checks of the lengths in a file, which it has not switched on yet. Without them a
    // damaged animation rig crashes Studio, and a damaged attribute can ask for 50 GB.
    let lengths = ["AnimationRigValidateBinaryData", "CLI214416Fix"];
    // And its cure for a script that hears a StyleQuery switch and takes it out of its object. Without
    // it Studio writes into the query's memory after that is freed.
    let query = "CLI240840";
    // And its cure for a union without normals. Without it Studio crashes when it makes one ready to
    // be drawn.
    let normals = "CLI241302Fix";
    // And its end for the way from joint to joint up to the root of an IKControl. Without it joints
    // that move each other in a ring freeze the test.
    let joints = "IkControlFixHierarchyTraversal";
    for cure in lengths.into_iter().chain([query, normals, joints]) {
        local.insert(format!("DFFlag{cure}"), "True".into());
    }
    let own = PathBuf::from(std::env::var_os("RENIUM_HEADLESS_LOGS")?)
        .with_file_name(format!("{}-ClientAppSettings.json", std::process::id()));
    std::fs::write(&own, serde_json::to_vec(&local).ok()?).ok()?;
    Some(own)
}

fn resolve(op: &str, path: &[u16]) -> Action {
    if should_block(path) {
        if trace::enabled() {
            line(format_args!(
                "fs: block {op} {:?}",
                String::from_utf16_lossy(path)
            ));
        }
        return Action::Block;
    }
    let Some(mode) = isolate_dir() else {
        return Action::Pass;
    };
    let (target, tail) = if let Some(t) = pair_tail(path, b"roblox", b"logs") {
        let dir = isolate_logs_dir();
        if op == "CreateFileW" && contains_ascii(t, b"_Studio_") {
            let name = String::from_utf16_lossy(t);
            *LOG.lock().unwrap() = dir.map(|dir| dir.join(name.trim_start_matches(['\\', '/'])));
        }
        (dir.map(Path::to_path_buf), t)
    } else if let Some(t) = pair_tail(path, b"roblox", b"plugins") {
        let file = String::from_utf16_lossy(t);
        let file = file.trim_start_matches(['\\', '/']);
        (plugin_path(file), &t[t.len()..])
    } else if let Some((sub, t)) = pair_tail(path, b"robloxstudio", b"autosaves")
        .or_else(|| pair_tail(path, b"roblox", b"autosaves"))
        .map(|t| ("AutoSaves", t))
        .or_else(|| segment_tail(path, b"customribbontabs").map(|t| ("CustomRibbonTabs", t)))
        .or_else(|| segment_tail(path, b"defaultinstances").map(|t| ("DefaultInstances", t)))
        // The breakpoints and open scripts the user's Studio keeps of each place.
        .or_else(|| {
            let kept = pair_tail(path, b"roblox", b"placeidestate");
            Some((
                "placeIDEState",
                kept.filter(|_| crate::headless::no_shell())?,
            ))
        })
    {
        (mode.map(|root| root.join(sub)), t)
    } else if let Some((sub, t)) = store_plugins(path)
        .map(|t| ("InstalledPlugins", t))
        .or_else(|| plugin_settings(path).map(|t| ("PluginSettings", t)))
    {
        if own_plugins().is_some() {
            return Action::Pass;
        }
        (mode.map(|root| root.join(sub)), t)
    } else if op == "CreateFileW"
        && let Some(own) = client_settings(path)
    {
        (Some(own), &path[path.len()..])
    } else if let Some(own) = own_settings(path) {
        (Some(own), &path[path.len()..])
    } else {
        // Studio also obtains LocalAppData from Windows' known folders, bypassing
        // the driver's environment. Keep its caches and defaults in the fixture.
        #[cfg(feature = "oracle")]
        if oracle()
            && let Some(t) = pair_tail(path, b"local", b"roblox")
        {
            (mode.map(|root| root.join("Roblox")), t)
        } else {
            return Action::Pass;
        }
        #[cfg(not(feature = "oracle"))]
        return Action::Pass;
    };
    let Some(base) = target else {
        if trace::enabled() {
            line(format_args!(
                "fs: block {op} {:?}",
                String::from_utf16_lossy(path)
            ));
        }
        return Action::Block;
    };
    let mut out: Vec<u16> = base.as_os_str().to_string_lossy().encode_utf16().collect();
    if base.ends_with("AutoSaves") {
        out.extend(copy_name(&String::from_utf16_lossy(tail)).encode_utf16());
    } else {
        out.extend_from_slice(tail);
    }
    for c in &mut out {
        if *c == 0x2F {
            *c = 0x5C;
        }
    }
    out.push(0);
    if trace::enabled() {
        line(format_args!(
            "fs: redirect {op} {:?} -> {:?}",
            String::from_utf16_lossy(path),
            unsafe { wide(out.as_ptr()) }
        ));
    }
    Action::Redirect(out)
}

unsafe fn with_w<R>(
    op: &str,
    ptr: *const u16,
    err: u32,
    fail: R,
    f: impl FnOnce(*const u16) -> R,
) -> R {
    if ptr.is_null() {
        return f(ptr);
    }
    let mut len = 0;
    while len < 32_768 && unsafe { *ptr.add(len) } != 0 {
        len += 1;
    }
    match resolve(op, unsafe { std::slice::from_raw_parts(ptr, len) }) {
        Action::Pass => f(ptr),
        Action::Block => {
            unsafe { SetLastError(err) };
            fail
        }
        Action::Redirect(buf) => f(buf.as_ptr()),
    }
}

// On each test Studio checks its scripts and models again. Even a lookup
// can queue behind unrelated writes on NTFS. These files belong to the
// prepared engine, which stays fixed until its last user exits.
unsafe fn asset_info(p: *const u16) -> Option<WIN32_FILE_ATTRIBUTE_DATA> {
    static INFO: Mutex<BTreeMap<Vec<u16>, WIN32_FILE_ATTRIBUTE_DATA>> = Mutex::new(BTreeMap::new());
    if p.is_null() || !crate::headless::no_shell() || !Speed::AssetInfo.on() {
        return None;
    }
    // SAFETY: a terminated name from GetFileAttributesW or GetFileAttributesExW.
    let path = unsafe { wide_slice(p) };
    let ext = path.rsplit(|&c| c == b'.' as u16).next()?;
    if !eq_ascii(ext, b"lua") && !eq_ascii(ext, b"rbxm") {
        return None;
    }
    if let Some(info) = INFO.lock().unwrap().get(path) {
        return Some(*info);
    }
    let mut lower = String::from_utf16(path).ok()?.replace('/', "\\");
    lower.make_ascii_lowercase();
    let name = crate::window::bundled_name(lower.strip_prefix(r"\\?\").unwrap_or(&lower))?;
    if name.contains("..")
        || !(name.starts_with(r"extracontent\scripts\")
            || name.starts_with(r"extracontent\models\")
            || name.starts_with(r"builtinplugins\optimized_embedded_signature\")
            || name.starts_with(r"builtinstandaloneplugins\optimized_embedded_signature\"))
    {
        return None;
    }
    // Do not hold the lock over a disk operation or remember a failure.
    let mut info = WIN32_FILE_ATTRIBUTE_DATA::default();
    // SAFETY: the backend's own unredirected import, with storage for GetFileExInfoStandard.
    if unsafe { GetFileAttributesExW(p, 0, (&raw mut info).cast()) } != 0 {
        INFO.lock().unwrap().insert(path.to_vec(), info);
    } else {
        info.dwFileAttributes = INVALID_FILE_ATTRIBUTES;
    }
    Some(info)
}

unsafe fn asset_data(p: *const u16, level: i32, out: *mut c_void) -> Option<i32> {
    if level != 0 || out.is_null() {
        return None;
    }
    // SAFETY: GetFileExInfoStandard takes a writable WIN32_FILE_ATTRIBUTE_DATA.
    unsafe {
        let info = asset_info(p)?;
        if info.dwFileAttributes == INVALID_FILE_ATTRIBUTES {
            return Some(0);
        }
        out.cast::<WIN32_FILE_ATTRIBUTE_DATA>().write(info);
    }
    Some(1)
}

macro_rules! define_hooks {
    ($(($fn:ident, $orig:ident, $sym:literal, $err:expr, $fail:expr, ($($a:ident : $t:ty),*) -> $r:ty $(, $lookup:expr)?)),* $(,)?) => {
        $(
            static $orig: AtomicUsize = AtomicUsize::new(0);
            unsafe extern "system" fn $fn(name: *const u16, $($a: $t),*) -> $r {
                unsafe {
                    with_w($sym, name, $err, $fail, |p| {
                        $(if let Some(hit) = ($lookup)(p) { return hit; })?
                        let g: unsafe extern "system" fn(*const u16, $($t),*) -> $r =
                            std::mem::transmute($orig.load(Relaxed));
                        g(p, $($a),*)
                    })
                }
            }
        )*
        fn table() -> Vec<(&'static str, usize, &'static AtomicUsize)> {
            vec![
                $(($sym, $fn as *const () as usize, &$orig),)*
                ("FindFirstFileExW", find_first_ex_w as *const () as usize, &FIND_FIRST_EX_W),
                ("FindNextFileW", find_next_w as *const () as usize, &FIND_NEXT_W),
                ("CreateFileW", create_file_w as *const () as usize, &CREATE_FILE_W),
                ("DeleteFileW", delete_file_w as *const () as usize, &DELETE_FILE_W),
                ("MoveFileExW", move_file_ex_w as *const () as usize, &MOVE_FILE_EX_W),
                ("FlushFileBuffers", flush_file_buffers as *const () as usize, &FLUSH_FILE_BUFFERS),
            ]
        }
    };
}

static FIND_FIRST_EX_W: AtomicUsize = AtomicUsize::new(0);
static FIND_NEXT_W: AtomicUsize = AtomicUsize::new(0);
/// The plugin files left to report once Windows has reached the end of the directory.
static LISTED: Mutex<Vec<(usize, Vec<WIN32_FIND_DATAW>)>> = Mutex::new(Vec::new());

unsafe extern "system" fn find_first_ex_w(
    name: *const u16,
    level: i32,
    data: *mut c_void,
    op: i32,
    filter: *const c_void,
    flags: u32,
) -> HANDLE {
    type Find =
        unsafe extern "system" fn(*const u16, i32, *mut c_void, i32, *const c_void, u32) -> HANDLE;
    // SAFETY: the genuine function with its arguments.
    let find = unsafe {
        with_w(
            "FindFirstFileExW",
            name,
            ERROR_FILE_NOT_FOUND,
            INVALID_HANDLE_VALUE,
            |p| {
                let g: Find = std::mem::transmute(FIND_FIRST_EX_W.load(Relaxed));
                g(p, level, data, op, filter, flags)
            },
        )
    };
    if find == INVALID_HANDLE_VALUE {
        return find;
    }
    // SAFETY: the name of the successful search.
    let path = unsafe { wide_slice(name) };
    let mut listed = LISTED.lock().unwrap();
    listed.retain(|l| l.0 != find as usize);
    let listing = |parent: &[u8], folder: &[u8]| {
        pair_tail(path, parent, folder).is_some_and(|t| matches!(t, [0x5C | 0x2F, 0x2A]))
    };
    if skip_tools() && listing(b"builtinstandaloneplugins", SIGNED) {
        // Studio also lists the login and open-place plugins here. Give it those
        // in order, without advertising a tool that will fail to open.
        let mut files = Vec::new();
        // SAFETY: the search filled the caller's WIN32_FIND_DATAW, including a terminated name.
        unsafe {
            let first = data.cast::<WIN32_FIND_DATAW>();
            if eq_ascii(wide_slice((*first).cFileName.as_ptr()), TRANSFORM)
                && FindNextFileW(find, first) == 0
            {
                FindClose(find);
                SetLastError(ERROR_FILE_NOT_FOUND);
                return INVALID_HANDLE_VALUE;
            }
            let mut file: WIN32_FIND_DATAW = std::mem::zeroed();
            while FindNextFileW(find, &mut file) != 0 {
                if !eq_ascii(wide_slice(file.cFileName.as_ptr()), TRANSFORM) {
                    files.push(file);
                }
            }
        }
        files.reverse();
        listed.push((find as usize, files));
    } else if isolate_dir().is_some()
        && listing(b"roblox", b"plugins")
        && let [Some(session), Some(own)] = plugin_dirs()
        && own.is_dir()
    {
        listed.push((find as usize, given(session, own)));
    }
    find
}

/// The plugins in `root`, but those with the name of one in `own`.
fn given(root: &Path, own: &Path) -> Vec<WIN32_FIND_DATAW> {
    let files = std::fs::read_dir(root).into_iter().flatten().flatten();
    let files = files.filter(|f| !own.join(f.file_name()).exists());
    let found = files.filter_map(|f| {
        let path = crate::c16(f.path().to_str()?);
        // SAFETY: plain data, filled for a name that ends with 0.
        unsafe {
            let mut data: WIN32_FIND_DATAW = std::mem::zeroed();
            let find = FindFirstFileW(path.as_ptr(), &mut data);
            (find != INVALID_HANDLE_VALUE && FindClose(find) != 0).then_some(data)
        }
    });
    found.collect()
}

unsafe extern "system" fn find_next_w(find: HANDLE, data: *mut WIN32_FIND_DATAW) -> i32 {
    // SAFETY: the genuine function with its arguments, and the caller's room for one more.
    unsafe {
        let g: unsafe extern "system" fn(HANDLE, *mut WIN32_FIND_DATAW) -> i32 =
            std::mem::transmute(FIND_NEXT_W.load(Relaxed));
        if g(find, data) != 0 {
            return 1;
        }
        let error = GetLastError();
        let mut listed = LISTED.lock().unwrap();
        if let Some(i) = listed.iter().position(|l| l.0 == find as usize) {
            if let Some(plugin) = listed[i].1.pop() {
                *data = plugin;
                return 1;
            }
            listed.swap_remove(i);
        }
        SetLastError(error);
        0
    }
}

const WRITE_ACCESS: u32 = 0x5001_0006;

fn is_write_open(access: u32, disp: u32, flags: u32) -> bool {
    (access & WRITE_ACCESS) != 0 || disp != 3 || (flags & 0x0400_0000) != 0
}

fn is_settings_file(path: &[u16]) -> bool {
    let Some(sep) = path.iter().rposition(|&c| matches!(c, 0x5C | 0x2F)) else {
        return false;
    };
    sep >= 7
        && matches!(path[sep - 7], 0x5C | 0x2F)
        && eq_ascii(&path[sep - 6..sep], b"roblox")
        && (contains_ascii(&path[sep + 1..], b".xml") || contains_ascii(&path[sep + 1..], b".cfg"))
}

unsafe fn blocked_settings_w(op: &str, ptr: *const u16) -> bool {
    if ptr.is_null() {
        return false;
    }
    let mut len = 0;
    while len < 32_768 && unsafe { *ptr.add(len) } != 0 {
        len += 1;
    }
    let s = unsafe { std::slice::from_raw_parts(ptr, len) };
    let hit = is_settings_file(s);
    // Every write-open, move, copy and delete these hooks see, when tracing.
    if trace::enabled() {
        line(format_args!(
            "fs: {} {op} {:?}",
            if hit { "block write" } else { "write" },
            String::from_utf16_lossy(s)
        ));
    }
    hit
}

unsafe fn blocked_settings_a(op: &str, ptr: *const u8) -> bool {
    if ptr.is_null() {
        return false;
    }
    let s = unsafe { std::ffi::CStr::from_ptr(ptr.cast()) }.to_bytes();
    let Some(sep) = s.iter().rposition(|&c| matches!(c, b'\\' | b'/')) else {
        return false;
    };
    let hit = sep >= 7
        && matches!(s[sep - 7], b'\\' | b'/')
        && s[sep - 6..sep].eq_ignore_ascii_case(b"roblox")
        && (s[sep + 1..]
            .windows(4)
            .any(|w| w.eq_ignore_ascii_case(b".xml"))
            || s[sep + 1..]
                .windows(4)
                .any(|w| w.eq_ignore_ascii_case(b".cfg")));
    if trace::enabled() {
        line(format_args!(
            "fs: {} {op} {:?}",
            if hit { "block write" } else { "write" },
            String::from_utf8_lossy(s)
        ));
    }
    hit
}

static CREATE_FILE_W: AtomicUsize = AtomicUsize::new(0);
unsafe extern "system" fn create_file_w(
    name: *const u16,
    a: u32,
    s: u32,
    sec: *const c_void,
    d: u32,
    f: u32,
    t: HANDLE,
) -> HANDLE {
    if isolate_dir().is_some()
        && is_write_open(a, d, f)
        && unsafe { blocked_settings_w("CreateFileW", name) }
    {
        unsafe { SetLastError(ERROR_ACCESS_DENIED) };
        return INVALID_HANDLE_VALUE;
    }
    if is_write_open(a, d, f)
        && contains_ascii(unsafe { wide_slice(name) }, br"\ClientSettings\Studio")
    {
        crate::frame::settings_renewed();
    }
    let new_place = matches!(d, CREATE_NEW | CREATE_ALWAYS | OPEN_ALWAYS)
        && a & WRITE_ACCESS != 0
        && crate::worker::creating(&String::from_utf16_lossy(unsafe { wide_slice(name) }));
    let d = if new_place { CREATE_NEW } else { d };
    let open = || unsafe {
        with_w(
            "CreateFileW",
            name,
            ERROR_PATH_NOT_FOUND,
            INVALID_HANDLE_VALUE,
            |p| {
                let g: unsafe extern "system" fn(
                    *const u16,
                    u32,
                    u32,
                    *const c_void,
                    u32,
                    u32,
                    HANDLE,
                ) -> HANDLE = std::mem::transmute(CREATE_FILE_W.load(Relaxed));
                g(p, a, s, sec, d, f, t)
            },
        )
    };
    let mut file = open();
    // The engine opens a new place once more to compare it (0x1cb3850), and calls the save failed
    // when a virus scanner or a sync client was quicker: go on trying for 2 s. The same for a file
    // of Studio's own folder: a test goes on with an empty script when it can't read one of Roblox's.
    if file == INVALID_HANDLE_VALUE && unsafe { GetLastError() } == ERROR_SHARING_VIOLATION {
        let place = String::from_utf16_lossy(unsafe { wide_slice(name) });
        // When it can't open these settings, Studio goes on without its crash reporter, and crashes
        // in the next thread that turns to it (0x88993f9). Engines share nothing of value in them.
        if let Some(crashes) = place.strip_suffix(r"\crashes\settings.dat")
            && isolate_dir().is_some()
        {
            let own = format!(r"{crashes}\crashes\settings-{}.dat", std::process::id());
            let own: Vec<u16> = own.encode_utf16().chain([0]).collect();
            // SAFETY: the caller's arguments with another terminated name.
            return unsafe { create_file_w(own.as_ptr(), a, s, sec, d, f, t) };
        }
        let (started, mut error) = (Instant::now(), ERROR_SHARING_VIOLATION);
        while file == INVALID_HANDLE_VALUE
            && error == ERROR_SHARING_VIOLATION
            && !place.ends_with(".lock")
            && (crate::worker::names_saved(&place)
                || crate::window::bundled(&place.replace('/', "\\")))
            && started.elapsed() < Duration::from_secs(2)
        {
            std::thread::sleep(Duration::from_millis(20));
            (file, error) = (open(), unsafe { GetLastError() });
        }
        if started.elapsed() > Duration::from_millis(20) {
            line(format_args!(
                "fs: {place:?} was in use for {:?}",
                started.elapsed()
            ));
        }
        unsafe { SetLastError(error) };
    }
    if file != INVALID_HANDLE_VALUE && d == CREATE_NEW {
        if new_place {
            // SAFETY: the caller keeps ownership of the new file.
            let f = ManuallyDrop::new(unsafe { File::from_raw_handle(file) });
            crate::worker::created(&f);
        }
        let path = String::from_utf16_lossy(unsafe { wide_slice(name) });
        if path.ends_with(".rbxl.lock") || path.ends_with(".rbxlx.lock") {
            // Without room for its content QLockFile leaves the empty file open for good, and no
            // save under that name works any more, however much room is made.
            // SAFETY: a file just opened for writing; closed here only if Qt never sees it.
            let mut lock = ManuallyDrop::new(unsafe { File::from_raw_handle(file) });
            let fits = lock.write_all(&[b' '; 256]).is_ok();
            let _ = lock.set_len(0).and_then(|()| lock.rewind());
            if !fits {
                drop(ManuallyDrop::into_inner(lock));
                unsafe {
                    delete_file_w(name);
                    SetLastError(ERROR_DISK_FULL);
                }
                return INVALID_HANDLE_VALUE;
            }
            crate::worker::created_lock(path, &lock);
            PLACE_LOCK.store(file as usize, Relaxed);
        } else if path.ends_with(".lock.rmlock") {
            SHORT_LOCK.store(file as usize, Relaxed);
        }
    }
    file
}

/// Open a file as Studio would, with all that is done here for its own files.
pub(crate) fn open(path: &str, write: bool) -> std::io::Result<File> {
    let name: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let (access, how) = match write {
        true => (GENERIC_WRITE, CREATE_ALWAYS),
        false => (GENERIC_READ, OPEN_EXISTING),
    };
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
    let (none, normal) = (std::ptr::null_mut(), FILE_ATTRIBUTE_NORMAL);
    // SAFETY: a terminated name, and the file is the caller's.
    unsafe {
        let file = create_file_w(name.as_ptr(), access, share, none, how, normal, none);
        match file {
            INVALID_HANDLE_VALUE => Err(std::io::Error::last_os_error()),
            file => Ok(File::from_raw_handle(file)),
        }
    }
}

/// A place's new lock file, until Qt waits for the disk to have it.
static PLACE_LOCK: AtomicUsize = AtomicUsize::new(0);
/// From half a minute after a place was opened, each save takes a second lock beside the first and
/// deletes it at once. The disk need never have it: a save stood still for 20 s for that.
static SHORT_LOCK: AtomicUsize = AtomicUsize::new(0);
static FLUSH_FILE_BUFFERS: AtomicUsize = AtomicUsize::new(0);
/// Qt waits on the engine's main thread, before the place is read: seconds while the disk is busy. The
/// lock holds without it, so another thread waits.
unsafe extern "system" fn flush_file_buffers(file: HANDLE) -> i32 {
    let is = |lock: &AtomicUsize| {
        lock.compare_exchange(file as usize, 0, Relaxed, Relaxed)
            .is_ok()
    };
    if is(&SHORT_LOCK) {
        return 1;
    }
    unsafe {
        if is(&PLACE_LOCK)
            && let Ok(lock) = ManuallyDrop::new(File::from_raw_handle(file)).try_clone()
        {
            let waits = std::thread::Builder::new().spawn(move || {
                let started = Instant::now();
                let done = lock.sync_all();
                line(format_args!(
                    "fs: the place's lock on the disk after {:?}: {done:?}",
                    started.elapsed()
                ));
            });
            // A process that ends gets no more threads, and closing begins an automatic save.
            if waits.is_ok() {
                return 1;
            }
        }
        let flush: unsafe extern "system" fn(HANDLE) -> i32 =
            std::mem::transmute(FLUSH_FILE_BUFFERS.load(Relaxed));
        flush(file)
    }
}

static DELETE_FILE_W: AtomicUsize = AtomicUsize::new(0);
unsafe extern "system" fn delete_file_w(name: *const u16) -> i32 {
    if isolate_dir().is_some() && unsafe { blocked_settings_w("DeleteFileW", name) } {
        unsafe { SetLastError(ERROR_ACCESS_DENIED) };
        return 0;
    }
    let path = String::from_utf16_lossy(unsafe { wide_slice(name) });
    if let Some(file) = path.strip_suffix(".lock") {
        crate::luau::place_let_go(file);
    }
    // Each save removes the recovery copy before it, and an error there ends the whole editor.
    let copy = path.ends_with(".rbxl") && path.contains("_AutoRecovery_");
    let mut held = None;
    let removed = unsafe {
        with_w("DeleteFileW", name, ERROR_FILE_NOT_FOUND, 0, |p| {
            let g: unsafe extern "system" fn(*const u16) -> i32 =
                std::mem::transmute(DELETE_FILE_W.load(Relaxed));
            let file = || PathBuf::from(std::ffi::OsString::from_wide(wide_slice(p)));
            // It goes by the name even when that copy is long gone. The one that the worker saves
            // because the frontend is gone can have it now.
            let last = crate::worker::recovery().map(Path::new);
            if copy && last.is_some_and(|last| last.file_name() == file().file_name()) {
                return 1;
            }
            let removed = g(p);
            if removed == 0 && copy && busy(GetLastError()) {
                held = Some(file());
                return 1;
            }
            removed
        })
    };
    if let Some(copy) = held {
        remove_later(copy);
    }
    if removed != 0 && path.ends_with(".lock") {
        crate::worker::removed_lock(&path);
    }
    removed
}

/// Another program has the file open, such as a virus scanner or a backup.
fn busy(error: u32) -> bool {
    matches!(error, ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)
}

/// Remove a recovery copy as soon as others let it go, unless a later autosave has written it.
fn remove_later(copy: PathBuf) {
    line(format_args!("fs: {copy:?} is held and goes later"));
    let written = |copy: &Path| copy.metadata().and_then(|m| m.modified()).ok();
    let was = written(&copy);
    let _ = std::thread::Builder::new().spawn(move || {
        while was.is_some() && written(&copy) == was && std::fs::remove_file(&copy).is_err() {
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

static MOVE_FILE_EX_W: AtomicUsize = AtomicUsize::new(0);
unsafe extern "system" fn move_file_ex_w(src: *const u16, dst: *const u16, flags: u32) -> i32 {
    if isolate_dir().is_some()
        && unsafe {
            blocked_settings_w("MoveFileExW", src) || blocked_settings_w("MoveFileExW", dst)
        }
    {
        unsafe { SetLastError(ERROR_ACCESS_DENIED) };
        return 0;
    }
    let go = || unsafe {
        if crate::headless::no_shell()
            && let Err(error) = crate::worker::replacing(&String::from_utf16_lossy(wide_slice(dst)))
        {
            SetLastError(error);
            return 0;
        }
        with_w("MoveFileExW", src, ERROR_PATH_NOT_FOUND, 0, |s| {
            with_w("MoveFileExW", dst, ERROR_PATH_NOT_FOUND, 0, |d| {
                let g: unsafe extern "system" fn(*const u16, *const u16, u32) -> i32 =
                    std::mem::transmute(MOVE_FILE_EX_W.load(Relaxed));
                g(s, d, flags)
            })
        })
    };
    // A virus scanner or a sync client holds a place it noticed for some milliseconds, and the
    // engine gives up at once: go on trying for 2 s.
    let (mut moved, mut error) = (go(), unsafe { GetLastError() });
    if moved == 0 && busy(error) {
        let to = String::from_utf16_lossy(unsafe { wide_slice(dst) });
        let fixed = std::fs::metadata(&to).is_ok_and(|m| m.permissions().readonly());
        let started = Instant::now();
        while moved == 0
            && busy(error)
            && to.contains(".rbx")
            && !fixed
            && started.elapsed() < Duration::from_secs(2)
        {
            std::thread::sleep(Duration::from_millis(20));
            (moved, error) = (go(), unsafe { GetLastError() });
        }
        let waited = started.elapsed();
        line(format_args!(
            "fs: {to:?} was busy, moved: {moved} after {waited:?}"
        ));
        unsafe { SetLastError(error) };
    }
    // An autosave ends with X_AutoRecovery_0_AutoRecovery_abcdef.rbxl over X_AutoRecovery_0.rbxl.
    if moved != 0 {
        let copy = String::from_utf16_lossy(unsafe { wide_slice(dst) });
        let written = String::from_utf16_lossy(unsafe { wide_slice(src) });
        if let Some(name) = copy.strip_suffix(".rbxl")
            && name.contains("_AutoRecovery_")
            && written.starts_with(name)
        {
            crate::luau::reply(0, renium_ipc::Message::RecoveryCopy(&copy));
            *COPY.lock().unwrap() = copy;
        }
    }
    moved
}

macro_rules! define_write_guards {
    ($(($fn:ident, $orig:ident, $sym:literal, $fail:expr, ($($a:ident : $t:ty),*) -> $r:ty, $cond:expr)),* $(,)?) => {
        $(
            static $orig: AtomicUsize = AtomicUsize::new(0);
            unsafe extern "system" fn $fn($($a: $t),*) -> $r {
                if $cond {
                    unsafe { SetLastError(ERROR_ACCESS_DENIED) };
                    return $fail;
                }
                let g: unsafe extern "system" fn($($t),*) -> $r =
                    unsafe { std::mem::transmute($orig.load(Relaxed)) };
                unsafe { g($($a),*) }
            }
        )*
        fn write_guard_table() -> [(&'static str, usize, &'static AtomicUsize); 7] {
            [$(($sym, $fn as *const () as usize, &$orig),)*]
        }
    };
}

define_write_guards!(
    (create_file2, CREATE_FILE2, "CreateFile2", INVALID_HANDLE_VALUE, (n: *const u16, a: u32, s: u32, d: u32, p: *const c_void) -> HANDLE, is_write_open(a, d, 0) && unsafe { blocked_settings_w("CreateFile2", n) }),
    (replace_file_w, REPLACE_FILE_W, "ReplaceFileW", 0, (dst: *const u16, src: *const u16, b: *const u16, fl: u32, e: *mut c_void, r: *mut c_void) -> i32, unsafe { blocked_settings_w("ReplaceFileW", dst) || blocked_settings_w("ReplaceFileW", src) }),
    (move_file_w, MOVE_FILE_W, "MoveFileW", 0, (src: *const u16, dst: *const u16) -> i32, unsafe { blocked_settings_w("MoveFileW", src) || blocked_settings_w("MoveFileW", dst) }),
    (copy_file_w, COPY_FILE_W, "CopyFileW", 0, (src: *const u16, dst: *const u16, f: i32) -> i32, unsafe { blocked_settings_w("CopyFileW", dst) }),
    (create_file_a, CREATE_FILE_A, "CreateFileA", INVALID_HANDLE_VALUE, (n: *const u8, a: u32, s: u32, sec: *const c_void, d: u32, f: u32, t: HANDLE) -> HANDLE, is_write_open(a, d, f) && unsafe { blocked_settings_a("CreateFileA", n) }),
    (move_file_ex_a, MOVE_FILE_EX_A, "MoveFileExA", 0, (src: *const u8, dst: *const u8, f: u32) -> i32, unsafe { blocked_settings_a("MoveFileExA", src) || blocked_settings_a("MoveFileExA", dst) }),
    (delete_file_a, DELETE_FILE_A, "DeleteFileA", 0, (n: *const u8) -> i32, unsafe { blocked_settings_a("DeleteFileA", n) }),
);

define_hooks!(
    (find_first_w, FIND_FIRST_W, "FindFirstFileW", ERROR_FILE_NOT_FOUND, INVALID_HANDLE_VALUE, (d: *mut c_void) -> HANDLE),
    (get_attr_w, GET_ATTR_W, "GetFileAttributesW", ERROR_PATH_NOT_FOUND, INVALID_FILE_ATTRIBUTES, () -> u32, |p| asset_info(p).map(|d| d.dwFileAttributes)),
    (get_attr_ex_w, GET_ATTR_EX_W, "GetFileAttributesExW", ERROR_PATH_NOT_FOUND, 0, (l: i32, i: *mut c_void) -> i32, |p| asset_data(p, l, i)),
    (create_dir_w, CREATE_DIR_W, "CreateDirectoryW", ERROR_ACCESS_DENIED, 0, (s: *const c_void) -> i32),
    (remove_dir_w, REMOVE_DIR_W, "RemoveDirectoryW", ERROR_PATH_NOT_FOUND, 0, () -> i32),
    (sh_create_item, SH_CREATE_ITEM, "SHCreateItemFromParsingName", ERROR_FILE_NOT_FOUND, HRESULT_FILE_NOT_FOUND, (pbc: *const c_void, riid: *const c_void, ppv: *mut *mut c_void) -> i32),
);

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryKey(key: *mut c_void, class: u32, info: *mut c_void, len: u32, out: *mut u32) -> i32;
}

const SIGNIN_SUBKEYS: [&[u8]; 4] = [
    b"\\loggedinusersstore",
    b"\\robloxstudiomostrecentlogin",
    b"\\robloxstudiofirsttimeloggedin",
    b"\\https:",
];

static REG_ISOLATE_ROOT: OnceLock<Vec<u16>> = OnceLock::new();

fn is_signin_tail(tail: &[u16]) -> bool {
    #[cfg(feature = "oracle")]
    if oracle() {
        return false;
    }
    SIGNIN_SUBKEYS.iter().any(|p| {
        tail.len() >= p.len()
            && eq_ascii(&tail[..p.len()], p)
            && (tail.len() == p.len() || matches!(tail[p.len()], 0x5C | 0x2F))
    })
}

fn is_recent_name(name: &[u16]) -> bool {
    contains_ascii(name, b"rbxrecentfiles") || contains_ascii(name, b"file_sync_persistence_record")
}

unsafe fn copy_reg_tree(src: HKEY, dst: HKEY, is_root: bool) {
    use std::ptr::{null, null_mut};
    let (mut max_sub, mut max_val, mut max_data) = (0u32, 0u32, 0u32);
    if unsafe {
        RegQueryInfoKeyW(
            src,
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
            &mut max_sub,
            null_mut(),
            null_mut(),
            &mut max_val,
            &mut max_data,
            null_mut(),
            null_mut(),
        )
    } != 0
    {
        return;
    }
    let mut name = vec![0u16; max_val.max(max_sub) as usize + 2];
    let mut data = vec![0u8; max_data.max(1) as usize];
    for i in 0u32.. {
        let (mut nl, mut dl, mut kind) = (name.len() as u32, data.len() as u32, 0u32);
        if unsafe {
            RegEnumValueW(
                src,
                i,
                name.as_mut_ptr(),
                &mut nl,
                null_mut(),
                &mut kind,
                data.as_mut_ptr(),
                &mut dl,
            )
        } != 0
        {
            break;
        }
        // Without a window nobody can let a test go on that stops at each error.
        let stops =
            || crate::headless::no_shell() && eq_ascii(&name[..nl as usize], b"breakonerrormode");
        if is_root && (is_recent_name(&name[..nl as usize]) || stops()) {
            continue;
        }
        let ptr = if dl == 0 { null() } else { data.as_ptr() };
        unsafe { RegSetValueExW(dst, name.as_ptr(), 0, kind, ptr, dl) };
    }
    for j in 0u32.. {
        let mut nl = name.len() as u32;
        if unsafe {
            RegEnumKeyExW(
                src,
                j,
                name.as_mut_ptr(),
                &mut nl,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        } != 0
        {
            break;
        }
        let s = &name[..nl as usize];
        if is_root && (SIGNIN_SUBKEYS.iter().any(|p| eq_ascii(s, &p[1..])) || is_recent_name(s)) {
            continue;
        }
        let (mut s_sub, mut d_sub): (HKEY, HKEY) = (null_mut(), null_mut());
        if unsafe { RegOpenKeyExW(src, name.as_ptr(), 0, KEY_READ, &mut s_sub) } != 0 {
            continue;
        }
        if unsafe {
            RegCreateKeyExW(
                dst,
                name.as_ptr(),
                0,
                null(),
                REG_OPTION_VOLATILE,
                KEY_ALL_ACCESS,
                null(),
                &mut d_sub,
                null_mut(),
            )
        } == 0
        {
            unsafe {
                copy_reg_tree(s_sub, d_sub, false);
                RegCloseKey(d_sub);
            }
        }
        unsafe { RegCloseKey(s_sub) };
    }
}

/// Backend calls do not go through the host or Qt import hooks.
pub(crate) fn studio_settings_key() -> Vec<u16> {
    if isolate_dir().is_some() {
        isolate_reg_root().to_vec()
    } else {
        crate::c16(r"Software\Roblox\RobloxStudio")
    }
}

// A key outlives its engine for restarts. Windows and Wine can reuse the PID
// in that interval. Keep it in the low word so old PID-only keys still work.
fn registry_id(h: HANDLE, pid: u32) -> u128 {
    let [mut born, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: query handle and four writable times.
    unsafe { GetProcessTimes(h, &mut born, &mut end, &mut kernel, &mut user) };
    (u128::from(born.dwHighDateTime) << 64)
        | (u128::from(born.dwLowDateTime) << 32)
        | u128::from(pid)
}

fn own_registry_id() -> u128 {
    static ID: OnceLock<u128> = OnceLock::new();
    *ID.get_or_init(|| registry_id(unsafe { GetCurrentProcess() }, std::process::id()))
}

fn owner_gone(id: u128) -> bool {
    let pid = id as u32;
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if h.is_null() {
        return unsafe { GetLastError() == ERROR_INVALID_PARAMETER };
    }
    let mut code = 0;
    let exited = (unsafe { GetExitCodeProcess(h, &mut code) } != 0 && code != 259)
        || (id > u128::from(u32::MAX) && registry_id(h, pid) != id);
    unsafe { CloseHandle(h) };
    exited
}

fn isolate_reg_root() -> &'static [u16] {
    REG_ISOLATE_ROOT.get_or_init(|| {
        use std::ptr::null_mut;
        let id = own_registry_id();
        let root_w = crate::c16(&format!(r"Software\ReniumIsolate\{id}"));
        let mut dst: HKEY = null_mut();
        if unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                root_w.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_VOLATILE,
                KEY_ALL_ACCESS,
                std::ptr::null(),
                &mut dst,
                null_mut(),
            )
        } == 0
        {
            #[cfg(feature = "oracle")]
            if oracle() {
                unsafe { RegCloseKey(dst) };
                return root_w;
            }
            // The last engine of the same root, as a restart finds what Studio stored.
            let last = isolate_dir().flatten().map(|r| r.join("registry"));
            let before = last
                .as_ref()
                .and_then(|f| std::fs::read_to_string(f).ok()?.parse::<u128>().ok());
            if let Some(f) = &last
                && before.is_none_or(owner_gone)
            {
                let _ = std::fs::write(f, id.to_string());
            }
            let studio = r"Software\Roblox\RobloxStudio";
            for from in before
                .map(|b| format!(r"Software\ReniumIsolate\{b}"))
                .into_iter()
                .chain([studio.to_string()])
            {
                let (w, mut src) = (crate::c16(&from), null_mut());
                if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, w.as_ptr(), 0, KEY_READ, &mut src) }
                    == 0
                {
                    unsafe {
                        // The files a person had open last stay with Studio.
                        copy_reg_tree(src, dst, from == studio);
                        RegCloseKey(src);
                    }
                    line(format_args!(
                        "fs: isolated registry {id} seeded from {from}"
                    ));
                    break;
                }
            }
            unsafe { RegCloseKey(dst) };
        }
        let mut parent: HKEY = null_mut();
        if unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                crate::c16(r"Software\ReniumIsolate").as_ptr(),
                0,
                KEY_READ | KEY_WRITE,
                &mut parent,
            )
        } == 0
        {
            // The engine of another test may have ended a moment ago, with its next start still to
            // come: that one goes on from what is here. Ten minutes, in FILETIME's 100 ns.
            let recent = std::time::UNIX_EPOCH
                .elapsed()
                .map_or(0, |t| t.as_nanos() as u64 / 100 + 116_444_736_000_000_000)
                .saturating_sub(6_000_000_000);
            let (mut dead, mut buf) = (Vec::new(), [0u16; 64]);
            for i in 0u32.. {
                let (mut l, mut at) = (buf.len() as u32, FILETIME::default());
                if unsafe {
                    RegEnumKeyExW(
                        parent,
                        i,
                        buf.as_mut_ptr(),
                        &mut l,
                        null_mut(),
                        null_mut(),
                        null_mut(),
                        &mut at,
                    )
                } != 0
                {
                    break;
                }
                let written = u64::from(at.dwHighDateTime) << 32 | u64::from(at.dwLowDateTime);
                if let Ok(other) = String::from_utf16_lossy(&buf[..l as usize]).parse::<u128>()
                    && other != id
                    && written < recent
                    && owner_gone(other)
                {
                    dead.push(buf[..l as usize + 1].to_vec());
                }
            }
            for d in dead {
                unsafe { RegDeleteTreeW(parent, d.as_ptr()) };
            }
            unsafe { RegCloseKey(parent) };
        }
        root_w
    })
}

#[derive(Debug, PartialEq, Eq)]
enum RegTarget {
    Pass,
    Rewrite { subkey: Vec<u16>, volatile: bool },
    KeepVolatile,
}

impl RegTarget {
    /// Whether it is in this process's own copy.
    fn own(&self) -> bool {
        matches!(
            self,
            Self::KeepVolatile | Self::Rewrite { volatile: true, .. }
        )
    }

    /// The key and the name below it for the call.
    fn of(&self, h: *mut c_void, name: *const u16) -> (*mut c_void, *const u16) {
        match self {
            Self::Rewrite { subkey, .. } => (HKEY_CURRENT_USER, subkey.as_ptr()),
            _ => (h, name),
        }
    }
}

fn resolve_reg_path(full: &[u16], id: &str) -> RegTarget {
    if contains_ascii(full, b"\\software\\roblox\\robloxstudio")
        && let Some(tail) = pair_tail(full, b"roblox", b"robloxstudio")
    {
        if is_signin_tail(tail) {
            return RegTarget::Pass;
        }
        let mut out: Vec<u16> = format!("Software\\ReniumIsolate\\{id}")
            .encode_utf16()
            .collect();
        out.extend_from_slice(tail);
        out.push(0);
        return RegTarget::Rewrite {
            subkey: out,
            volatile: true,
        };
    }
    if contains_ascii(full, b"\\software\\reniumisolate\\")
        && let Some(tail) = pair_tail(full, b"reniumisolate", id.as_bytes())
    {
        if is_signin_tail(tail) {
            let mut out: Vec<u16> = "Software\\Roblox\\RobloxStudio".encode_utf16().collect();
            out.extend_from_slice(tail);
            out.push(0);
            return RegTarget::Rewrite {
                subkey: out,
                volatile: false,
            };
        }
        return RegTarget::KeepVolatile;
    }
    RegTarget::Pass
}

pub(crate) unsafe fn wide_slice<'a>(ptr: *const u16) -> &'a [u16] {
    if ptr.is_null() {
        return &[];
    }
    let mut len = 0;
    while len < 32_768 && unsafe { *ptr.add(len) } != 0 {
        len += 1;
    }
    unsafe { std::slice::from_raw_parts(ptr, len) }
}

/// What the hooks below learned, so that they and Qt, which looks for each setting anew, need not ask
/// Windows again. Under Wine each question goes to its server, 3,000 times while a place opens.
struct Keys {
    /// The path of each open key, empty outside the user's part.
    open: BTreeMap<usize, Vec<u16>>,
    /// Keys that are not in this process's own copy, where nobody else makes any.
    missing: BTreeSet<Vec<u16>>,
    /// How many were made there.
    made: u32,
    /// Keys that were not there either in the parts of all, and when. Qt looks in three of them for each
    /// setting that Studio's own part lacks.
    absent: BTreeMap<(u32, u32, Vec<u16>), Instant>,
}
/// Another program may make one at any time.
const ABSENT: Duration = Duration::from_secs(2);
static KEYS: Mutex<Keys> = Mutex::new(Keys {
    open: BTreeMap::new(),
    missing: BTreeSet::new(),
    made: 0,
    absent: BTreeMap::new(),
});

/// Open or make a key with `call`, at `path` in the process's `own` copy or elsewhere.
unsafe fn with_key(
    path: Vec<u16>,
    own: bool,
    makes: bool,
    out: *mut *mut c_void,
    call: impl FnOnce() -> i32,
) -> i32 {
    if !Speed::RegistryKeys.on() || out.is_null() {
        return call();
    }
    let made = {
        let keys = KEYS.lock().unwrap();
        if own && !makes && keys.missing.contains(&path) {
            // SAFETY: the caller's own out pointer, not null.
            unsafe { *out = std::ptr::null_mut() };
            return ERROR_FILE_NOT_FOUND as i32;
        }
        keys.made
    };
    let done = call();
    let mut keys = KEYS.lock().unwrap();
    if done == 0 {
        // SAFETY: a call that succeeded has filled it.
        keys.open.insert(unsafe { *out } as usize, path);
        if own && makes {
            keys.missing.clear();
            keys.made += 1;
        }
    } else if own && !makes && done == ERROR_FILE_NOT_FOUND as i32 && keys.made == made {
        keys.missing.insert(path);
    }
    done
}

static REG_CLOSE: AtomicUsize = AtomicUsize::new(0);
unsafe extern "system" fn reg_close(h: *mut c_void) -> i32 {
    // Before the call: after it, another thread can get the same number for another key.
    KEYS.lock().unwrap().open.remove(&(h as usize));
    let g: unsafe extern "system" fn(*mut c_void) -> i32 =
        unsafe { std::mem::transmute(REG_CLOSE.load(Relaxed)) };
    unsafe { g(h) }
}

unsafe fn reg_full_path(h: *mut c_void, sub: &[u16]) -> Option<Vec<u16>> {
    let (mut full, raw) = (Vec::new(), h as usize);
    if h == HKEY_CURRENT_USER || raw == 0x8000_0001 {
        full.push(0x5C);
    } else if raw >= 0x8000_0000 {
        return None;
    } else if let Some(known) = KEYS.lock().unwrap().open.get(&raw) {
        if known.is_empty() {
            return None;
        }
        full.extend_from_slice(known);
        if !sub.is_empty() && !matches!(sub[0], 0x5C | 0x2F) {
            full.push(0x5C);
        }
    } else {
        let (mut buf, mut out) = ([0u16; 514], 0u32);
        if unsafe { NtQueryKey(h, 3, buf.as_mut_ptr().cast(), 1024, &mut out) } < 0 || out < 4 {
            return None;
        }
        let bytes = unsafe { buf.as_ptr().cast::<u32>().read_unaligned() };
        let n = (bytes as usize / 2).min(buf.len() - 2);
        let key_path = &buf[2..2 + n];
        if !contains_ascii(key_path, b"\\registry\\user\\") {
            return None;
        }
        full.extend_from_slice(key_path);
        if !sub.is_empty() && !matches!(sub[0], 0x5C | 0x2F) {
            full.push(0x5C);
        }
    }
    full.extend_from_slice(sub);
    for c in &mut full {
        if *c == 0x2F {
            *c = 0x5C;
        }
    }
    Some(full)
}

unsafe fn resolve_reg_target(h: *mut c_void, sub: &[u16]) -> RegTarget {
    unsafe { reg_target_path(h, sub) }.0
}

/// Where a call for `sub` of `h` goes, and the path that is, empty outside the user's part.
unsafe fn reg_target_path(h: *mut c_void, sub: &[u16]) -> (RegTarget, Vec<u16>) {
    let Some(mut full) = (unsafe { reg_full_path(h, sub) }) else {
        return (RegTarget::Pass, Vec::new());
    };
    let target = resolve_reg_path(&full, &own_registry_id().to_string());
    if matches!(target, RegTarget::Rewrite { volatile: true, .. }) {
        let _ = isolate_reg_root();
    }
    if let RegTarget::Rewrite { subkey, .. } = &target {
        full = [&[0x5C], &subkey[..subkey.len() - 1]].concat();
    }
    while full.len() > 1 && full.last() == Some(&0x5C) {
        full.pop();
    }
    (target, full)
}

static REG_CREATE_W: AtomicUsize = AtomicUsize::new(0);
#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn reg_create_w(
    h: *mut c_void,
    name: *const u16,
    r: u32,
    cls: *const u16,
    opt: u32,
    sam: u32,
    sec: *const c_void,
    out: *mut *mut c_void,
    disp: *mut u32,
) -> i32 {
    let g: unsafe extern "system" fn(
        *mut c_void,
        *const u16,
        u32,
        *const u16,
        u32,
        u32,
        *const c_void,
        *mut *mut c_void,
        *mut u32,
    ) -> i32 = unsafe { std::mem::transmute(REG_CREATE_W.load(Relaxed)) };
    let (target, path) = unsafe { reg_target_path(h, wide_slice(name)) };
    let own = target.own();
    let opt = if own { opt | REG_OPTION_VOLATILE } else { opt };
    let (h, name) = target.of(h, name);
    unsafe {
        with_key(path, own, true, out, || {
            g(h, name, r, cls, opt, sam, sec, out, disp)
        })
    }
}

static REG_OPEN_W: AtomicUsize = AtomicUsize::new(0);
unsafe extern "system" fn reg_open_w(
    h: *mut c_void,
    name: *const u16,
    opt: u32,
    sam: u32,
    out: *mut *mut c_void,
) -> i32 {
    let g: unsafe extern "system" fn(*mut c_void, *const u16, u32, u32, *mut *mut c_void) -> i32 =
        unsafe { std::mem::transmute(REG_OPEN_W.load(Relaxed)) };
    let (target, path) = unsafe { reg_target_path(h, wide_slice(name)) };
    let ask =
        |h, name| unsafe { with_key(path, target.own(), false, out, || g(h, name, opt, sam, out)) };
    let wide = unsafe { wide_slice(name) };
    // Not Studio's own of this user: the sign-in is there, which others make.
    let shared = matches!(target, RegTarget::Pass)
        && (h as u32 == HKEY_LOCAL_MACHINE as u32
            || h as u32 == HKEY_CURRENT_USER as u32
                && contains_ascii(wide, b"\\organizationdefaults"));
    if !shared || out.is_null() || !Speed::RegistryKeys.on() {
        let (h, name) = target.of(h, name);
        return ask(h, name);
    }
    let key = (h as u32, sam, wide.to_vec());
    let known = KEYS.lock().unwrap().absent.get(&key).copied();
    if known.is_some_and(|at| at.elapsed() < ABSENT) {
        // SAFETY: the caller's own out pointer, not null.
        unsafe { *out = std::ptr::null_mut() };
        return ERROR_FILE_NOT_FOUND as i32;
    }
    let done = ask(h, name);
    if done == ERROR_FILE_NOT_FOUND as i32 {
        KEYS.lock().unwrap().absent.insert(key, Instant::now());
    }
    done
}

macro_rules! define_reg_redirect {
    ($(($fn:ident, $orig:ident, ($($a:ident : $t:ty),*))),* $(,)?) => {
        $(
            static $orig: AtomicUsize = AtomicUsize::new(0);
            #[allow(clippy::too_many_arguments)]
            unsafe extern "system" fn $fn(h: *mut c_void, name: *const u16, $($a: $t),*) -> i32 {
                let g: unsafe extern "system" fn(*mut c_void, *const u16, $($t),*) -> i32 =
                    unsafe { std::mem::transmute($orig.load(Relaxed)) };
                match unsafe { resolve_reg_target(h, wide_slice(name)) } {
                    RegTarget::Rewrite { subkey, .. } => unsafe {
                        g(HKEY_CURRENT_USER, subkey.as_ptr(), $($a),*)
                    },
                    _ => unsafe { g(h, name, $($a),*) },
                }
            }
        )*
    };
}

define_reg_redirect!(
    (reg_get_val_w, REG_GET_VAL_W, (val: *const u16, flags: u32, kind: *mut u32, data: *mut c_void, len: *mut u32)),
    (reg_del_key_w, REG_DEL_KEY_W, ()),
);

static REG_OPEN_A: AtomicUsize = AtomicUsize::new(0);
unsafe extern "system" fn reg_open_a(
    h: *mut c_void,
    name: *const u8,
    opt: u32,
    sam: u32,
    out: *mut *mut c_void,
) -> i32 {
    if !name.is_null() {
        let sub: Vec<u16> = unsafe { std::ffi::CStr::from_ptr(name.cast()) }
            .to_string_lossy()
            .encode_utf16()
            .collect();
        if let RegTarget::Rewrite { subkey, .. } = unsafe { resolve_reg_target(h, &sub) } {
            return unsafe {
                RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), opt, sam, out.cast()) as i32
            };
        }
    }
    let g: unsafe extern "system" fn(*mut c_void, *const u8, u32, u32, *mut *mut c_void) -> i32 =
        unsafe { std::mem::transmute(REG_OPEN_A.load(Relaxed)) };
    unsafe { g(h, name, opt, sam, out) }
}

static REG_GET_VAL_A: AtomicUsize = AtomicUsize::new(0);
#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn reg_get_val_a(
    h: *mut c_void,
    sub: *const u8,
    val: *const u8,
    flags: u32,
    kind: *mut u32,
    data: *mut c_void,
    len: *mut u32,
) -> i32 {
    let g: unsafe extern "system" fn(
        *mut c_void,
        *const u8,
        *const u8,
        u32,
        *mut u32,
        *mut c_void,
        *mut u32,
    ) -> i32 = unsafe { std::mem::transmute(REG_GET_VAL_A.load(Relaxed)) };
    if !sub.is_null() {
        let sub_w: Vec<u16> = unsafe { std::ffi::CStr::from_ptr(sub.cast()) }
            .to_string_lossy()
            .encode_utf16()
            .collect();
        if let RegTarget::Rewrite { subkey, .. } = unsafe { resolve_reg_target(h, &sub_w) } {
            let mut c = String::from_utf16_lossy(&subkey[..subkey.len() - 1]).into_bytes();
            c.push(0);
            return unsafe { g(HKEY_CURRENT_USER, c.as_ptr(), val, flags, kind, data, len) };
        }
    }
    unsafe { g(h, sub, val, flags, kind, data, len) }
}

macro_rules! define_reg_write_guard {
    ($(($fn:ident, $orig:ident, $sym:literal, ($($a:ident : $t:ty),*))),* $(,)?) => {
        $(
            static $orig: AtomicUsize = AtomicUsize::new(0);
            unsafe extern "system" fn $fn(h: *mut c_void, name: *const u16, $($a: $t),*) -> i32 {
                if unsafe { reg_full_path(h, &[]) }.is_some_and(|p| {
                    contains_ascii(&p, b"\\software\\roblox\\robloxstudio")
                        && pair_tail(&p, b"roblox", b"robloxstudio").is_some_and(|t| !is_signin_tail(t))
                }) {
                    if trace::enabled() {
                        line(format_args!("fs: block {} {:?}", $sym, String::from_utf16_lossy(unsafe { wide_slice(name) })));
                    }
                    return ERROR_ACCESS_DENIED as i32;
                }
                let g: unsafe extern "system" fn(*mut c_void, *const u16, $($t),*) -> i32 =
                    unsafe { std::mem::transmute($orig.load(Relaxed)) };
                unsafe { g(h, name, $($a),*) }
            }
        )*
    };
}

define_reg_write_guard!(
    (reg_set_w, REG_SET_W, "RegSetValueExW", (r: u32, kind: u32, data: *const u8, len: u32)),
    (reg_del_val_w, REG_DEL_VAL_W, "RegDeleteValueW", ()),
);

/// Whether `content` belongs to a Studio of Roblox that is there, not to a copy Renium made of one.
fn ordinary_studio(content: &Path) -> bool {
    content.join(r"..\RobloxStudioBeta.exe").is_file()
        && !content.join(r"..\renium-engine.exe").exists()
}

/// The content folder Studio last named in the registry.
fn named_content() -> Option<PathBuf> {
    let (mut buf, mut bytes) = ([0u16; 1024], 2048);
    let (key, value) = (
        crate::c16(r"Software\Roblox\RobloxStudio"),
        crate::c16("ContentFolder"),
    );
    // SAFETY: terminated names, and a buffer with its size; what arrives is terminated.
    let failed = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    (failed == 0).then(|| std::ffi::OsString::from_wide(unsafe { wide_slice(buf.as_ptr()) }).into())
}

static REG_SET_SHARED: AtomicUsize = AtomicUsize::new(0);
/// Other programs find a person's Studio through the folder that every Studio writes here when it ends
/// and never reads. An ordinary Studio stays named; Renium's copy is no program to start.
unsafe extern "system" fn reg_set_shared(
    h: *mut c_void,
    name: *const u16,
    r: u32,
    kind: u32,
    data: *const u8,
    len: u32,
) -> i32 {
    if eq_ascii(unsafe { wide_slice(name) }, b"ContentFolder")
        && named_content().is_some_and(|c| ordinary_studio(&c))
    {
        return 0;
    }
    let g: unsafe extern "system" fn(*mut c_void, *const u16, u32, u32, *const u8, u32) -> i32 =
        unsafe { std::mem::transmute(REG_SET_SHARED.load(Relaxed)) };
    unsafe { g(h, name, r, kind, data, len) }
}

fn reg_table() -> [(&'static str, usize, &'static AtomicUsize); 9] {
    [
        ("RegCloseKey", reg_close as *const () as usize, &REG_CLOSE),
        (
            "RegCreateKeyExW",
            reg_create_w as *const () as usize,
            &REG_CREATE_W,
        ),
        (
            "RegOpenKeyExW",
            reg_open_w as *const () as usize,
            &REG_OPEN_W,
        ),
        (
            "RegOpenKeyExA",
            reg_open_a as *const () as usize,
            &REG_OPEN_A,
        ),
        (
            "RegGetValueW",
            reg_get_val_w as *const () as usize,
            &REG_GET_VAL_W,
        ),
        (
            "RegGetValueA",
            reg_get_val_a as *const () as usize,
            &REG_GET_VAL_A,
        ),
        (
            "RegDeleteKeyW",
            reg_del_key_w as *const () as usize,
            &REG_DEL_KEY_W,
        ),
        (
            "RegSetValueExW",
            reg_set_w as *const () as usize,
            &REG_SET_W,
        ),
        (
            "RegDeleteValueW",
            reg_del_val_w as *const () as usize,
            &REG_DEL_VAL_W,
        ),
    ]
}

static OTHER_STUDIO: AtomicUsize = AtomicUsize::new(0);
/// Running Studios tell each other over a pipe when somebody picks a theme. An isolated engine keeps
/// its own: the message no longer reads as JSON, so Studio drops it.
unsafe extern "C" fn other_studio(stream: *mut c_void, bytes: *mut *mut u8) -> *mut c_void {
    use renium_ipc::{PlayMode, PlayState};
    let read: unsafe extern "C" fn(*mut c_void, *mut *mut u8) -> *mut c_void =
        unsafe { std::mem::transmute(OTHER_STUDIO.load(Relaxed)) };
    // SAFETY: Qt's own reader fills the QByteArray: its length at 4, where its bytes start at 16.
    let (stream, text) = unsafe {
        let stream = read(stream, bytes);
        let data = *bytes;
        let start = data.offset(data.add(16).cast::<isize>().read());
        let len = data.add(4).cast::<i32>().read() as usize;
        (stream, std::slice::from_raw_parts_mut(start, len))
    };
    if let Ok(said) = serde_json::from_slice::<serde_json::Value>(text) {
        // Studio looks at its settings in a later task, and one that ends has freed them by then.
        let ends =
            crate::frame::shutting_down() || crate::qt::test_process() && crate::beat::closing();
        let heard = match said["Event"].as_str() {
            Some("RequestThemeChange") => false,
            Some("StudioSettingsStoreCacheBust") => !ends,
            _ => true,
        };
        line(format_args!(
            "fs: another Studio says {}, heard {heard}",
            said["Event"]
        ));
        if !heard {
            text[0] = b' ';
        }
        // A script can end its server test before a player joins. Tell the driver at once,
        // even while BindToClose is still saving and the server process is alive.
        if crate::headless::no_shell()
            && matches!(
                crate::luau::play_state(),
                PlayState::Running(PlayMode::Server { .. })
            )
            && said["Event"]
                .as_str()
                .is_some_and(|s| s.as_bytes() == crate::launch::end_test())
        {
            crate::worker::server_ending();
        }
        // By Stop to the server, by a script to all, and from the server to its players.
        if crate::qt::test_process()
            && said["Event"].as_str().is_some_and(|event| {
                event == "AskServerToCleanupChildProcess"
                    || event == "AskClientProcessToGracefullyShutdown"
                    || event.as_bytes() == crate::launch::end_test()
            })
        {
            if crate::launch::test_server() {
                crate::luau::last_threads::leaving();
            }
            crate::spare::test_ends();
        }
        // The server of a test ends its players' programs with its own, a second after this and
        // whether they are done or not.
        if said["Event"] == "AskClientProcessToGracefullyShutdown" {
            crate::headless::leave();
        }
    }
    stream
}

const STREAM_OPEN: &str = "?_Fiopen@std@@YAPEAU_iobuf@@PEBDHH@Z";
static STREAM_OPEN_GENUINE: AtomicUsize = AtomicUsize::new(0);

/// A C++ stream opens a file. Studio gives an OBJ's name in UTF-8, which the runtime reads in the
/// system's own set of characters: one in a folder with umlauts was not found.
unsafe extern "C-unwind" fn stream_open(name: *const c_char, mode: i32, share: i32) -> usize {
    type Open<T> = unsafe extern "C-unwind" fn(*const T, i32, i32) -> usize;
    // SAFETY: the caller's NUL-terminated name and the exports' own signatures.
    unsafe {
        if let Ok(text) = CStr::from_ptr(name).to_str()
            && !text.is_ascii()
            && let Ok(open) = crate::qt::bind_dyn::<Open<u16>>(
                "MSVCP140.dll",
                "?_Fiopen@std@@YAPEAU_iobuf@@PEB_WHH@Z",
            )
        {
            return open(crate::c16(text).as_ptr(), mode, share);
        }
        let open: Open<c_char> = std::mem::transmute(STREAM_OPEN_GENUINE.load(Relaxed));
        open(name, mode, share)
    }
}

/// Redirect file-system IAT slots in the host, Qt5Core, and C/C++ runtimes.
///
/// # Safety
/// `module` is a mapped image with bound imports.
pub unsafe fn consider(module: *const u8, path: &str) {
    let lower = path.to_ascii_lowercase();
    if !crate::is_host_path(path)
        && !["\\qt5core.dll", "\\msvcp140.dll", "\\ucrtbase.dll"]
            .iter()
            .any(|s| lower.ends_with(s))
    {
        return;
    }
    let hooks = table();
    for dll in [
        "kernel32.dll",
        "api-ms-win-core-file-l1-1-0.dll",
        "api-ms-win-core-file-l2-1-0.dll",
        "shell32.dll",
    ] {
        for &(symbol, hook, original) in &hooks {
            match unsafe { redirect(module, dll, symbol, hook) } {
                Ok(Redirect::Done(genuine)) => {
                    original.store(genuine, Relaxed);
                    line(format_args!("fs: redirect {dll}!{symbol} in {path}"));
                }
                Ok(Redirect::Absent) => {}
                Err(e) => trace::fault(crate::fault::IMPORT, &format!("{path}: {e}")),
            }
        }
        if isolate_dir().is_some() {
            for (symbol, hook, original) in write_guard_table() {
                if let Ok(Redirect::Done(genuine)) = unsafe { redirect(module, dll, symbol, hook) }
                {
                    original.store(genuine, Relaxed);
                    line(format_args!("fs: redirect {dll}!{symbol} in {path}"));
                }
            }
        }
    }
    if crate::is_host_path(path) {
        let hook = stream_open as *const () as usize;
        // A Studio without it can do everything else.
        if let Ok(Redirect::Done(genuine)) =
            unsafe { redirect(module, "MSVCP140.dll", STREAM_OPEN, hook) }
        {
            STREAM_OPEN_GENUINE.store(genuine, Relaxed);
        }
    }
    if crate::is_host_path(path) && isolate_dir().is_some() {
        let symbol = "??5@YAAEAVQDataStream@@AEAV0@AEAVQByteArray@@@Z";
        let hook = other_studio as *const () as usize;
        match unsafe { redirect(module, "Qt5Core.dll", symbol, hook) } {
            Ok(Redirect::Done(genuine)) => OTHER_STUDIO.store(genuine, Relaxed),
            _ => trace::fault(crate::fault::IMPORT, &format!("{path}: no {symbol}")),
        }
    }
    if crate::is_host_path(path) || lower.ends_with("\\qt5core.dll") {
        let shared = [(
            "RegSetValueExW",
            reg_set_shared as *const () as usize,
            &REG_SET_SHARED,
        )];
        let isolated = isolate_dir().map(|_| reg_table());
        for &(symbol, hook, original) in isolated.as_ref().map_or(&shared[..], |t| t) {
            match unsafe { redirect(module, "advapi32.dll", symbol, hook) } {
                Ok(Redirect::Done(genuine)) => {
                    original.store(genuine, Relaxed);
                    line(format_args!("fs: redirect advapi32.dll!{symbol} in {path}"));
                }
                Ok(Redirect::Absent) => {}
                Err(e) => trace::fault(crate::fault::IMPORT, &format!("{path}: {e}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u16s(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn a_missing_key_is_looked_for_once_until_one_is_made() {
        let path = |name: &str| crate::c16(&format!(r"\Software\ReniumIsolate\7\{name}"));
        let mut out = 5 as *mut c_void;
        let to = &raw mut out;
        // SAFETY: a valid out pointer; the calls are closures.
        unsafe {
            assert_eq!(with_key(path("a"), true, false, to, || 2), 2);
            assert_eq!(
                with_key(path("a"), true, false, to, || panic!("asked again")),
                2
            );
            assert!(out.is_null());
            let make = || {
                *to = 0x77_7774 as *mut c_void;
                0
            };
            assert_eq!(with_key(path("a\\b"), true, true, to, make), 0);
            assert_eq!(
                with_key(path("a"), true, false, to, || 5),
                5,
                "it is there now"
            );
            assert_eq!(with_key(path("c"), false, false, to, || 2), 2);
            assert_eq!(
                with_key(path("c"), false, false, to, || 5),
                5,
                "others make those"
            );
            let full = reg_full_path(0x77_7774 as *mut c_void, &[0x64]).unwrap();
            assert!(full.starts_with(&path("a\\b")[..5]) && full.ends_with(&[0x5C, 0x64]));
        }
        KEYS.lock().unwrap().open.remove(&0x77_7774);
    }

    #[test]
    fn settings_name_the_usual_plugin_folder() {
        let settings = r#"<QDir name="PluginsDir">Z:/other</QDir><bool name="A">true</bool>"#;
        assert_eq!(
            with_plugins_dir(settings, r"C:\R&D\Plugins").as_deref(),
            Some(r#"<QDir name="PluginsDir">C:/R&amp;D/Plugins</QDir><bool name="A">true</bool>"#)
        );
        assert_eq!(with_plugins_dir("<roblox></roblox>", "C:/"), None);
    }

    #[test]
    fn blocks_ota_and_the_headless_tools_outside_headless_edit() {
        for p in [
            r"C:\bundle\BuiltInPlugins\Optimized_Embedded_Signature",
            r"C:\bundle\BuiltInStandalonePlugins\Optimized_Embedded_Signature\TransformDragger.rbxm",
            r"C:\Users\u\AppData\Local\Roblox\OTAPlugins",
            r"C:\Users\u\AppData\Local\Roblox\OTAPlugins\Deployed\BuiltInStandalonePlugins\StartPage_25298.rbxm",
            r"C:/Users/u/AppData/Local/Roblox/otaplugins/Deployed/OTAData.json",
            r"\\?\C:\Users\u\AppData\Local\Roblox\OTAPlugins\Deployed\BuiltInPlugins\*",
        ] {
            assert!(should_block(&u16s(p)), "should block {p}");
        }
        for p in [
            r"C:\Users\u\AppData\Local\Roblox\Plugins\Renium.rbxm",
            r"C:\Users\u\AppData\Local\Roblox\GlobalSettings_13.xml",
            r"C:\Users\u\AppData\Local\Roblox\1234567890\InstalledPlugins\0\settings.json",
            r"C:\bundle\BuiltInStandalonePlugins\CancellableDialog.rbxm",
            r"C:\Users\u\BuiltInPlugins\own.rbxl",
            r"C:\Users\u\Roblox\Plugins\TransformDragger.rbxm",
            r"C:\Users\u\AppData\Local\Roblox\OTAPluginsBackup\foo.rbxm",
        ] {
            assert!(!should_block(&u16s(p)), "must not block {p}");
        }
    }

    #[test]
    fn finds_the_plugins_of_the_store_and_all_settings() {
        for (path, tail) in [
            (
                r"C:\u\Roblox\12\InstalledPlugins\0\settings.json",
                r"\0\settings.json",
            ),
            (
                r"C:/u/Roblox/InstalledPlugins/PluginMetadata.json",
                "/PluginMetadata.json",
            ),
            (r"C:\u\Roblox\12\InstalledPlugins", ""),
        ] {
            assert_eq!(store_plugins(&u16s(path)), Some(&u16s(tail)[..]), "{path}");
        }
        assert_eq!(store_plugins(&u16s(r"C:\u\Roblox\Plugins\a.rbxm")), None);
        let setting = u16s(r"C:\u\Roblox\rbx-storage\p36\7e30");
        assert_eq!(plugin_settings(&setting), Some(&u16s(r"\7e30")[..]));
        assert_eq!(
            plugin_settings(&u16s(r"C:\u\Roblox\rbx-storage\p3\7e30")),
            None
        );
    }

    #[test]
    fn a_reused_pid_does_not_own_the_previous_engines_settings() {
        let id = own_registry_id();
        assert_eq!(id as u32, std::process::id());
        assert!(!owner_gone(id));
        assert!(owner_gone(id - (1 << 32)));
    }

    #[test]
    fn redirects_non_signin_studio_registry_and_keeps_signin_real() {
        let pid = "4242";
        assert_eq!(
            resolve_reg_path(&u16s(r"\Software\Roblox\RobloxStudio"), pid),
            RegTarget::Rewrite {
                subkey: "Software\\ReniumIsolate\\4242\0".encode_utf16().collect(),
                volatile: true,
            }
        );
        assert_eq!(
            resolve_reg_path(
                &u16s(r"\REGISTRY\USER\S-1-5-21-1\Software\Roblox\RobloxStudio\rbxDeviceSimulator"),
                pid
            ),
            RegTarget::Rewrite {
                subkey: "Software\\ReniumIsolate\\4242\\rbxDeviceSimulator\0"
                    .encode_utf16()
                    .collect(),
                volatile: true,
            }
        );
        for p in [
            r"\REGISTRY\USER\S-1-5-21-1\Software\Roblox\RobloxStudio\LoggedInUsersStore",
            r"\REGISTRY\USER\S-1-5-21-1\Software\Roblox\RobloxStudio\RobloxStudioMostRecentLogin",
            r"\REGISTRY\USER\S-1-5-21-1\Software\Roblox\RobloxStudio\RobloxStudioFirstTimeLoggedIn",
            r"\REGISTRY\USER\S-1-5-21-1\Software\Roblox\RobloxStudio\https:\www.roblox.com",
            r"\REGISTRY\USER\S-1-5-21-1\Software\Microsoft\Windows",
        ] {
            assert_eq!(resolve_reg_path(&u16s(p), pid), RegTarget::Pass, "{p}");
        }
        assert_eq!(
            resolve_reg_path(
                &u16s(r"\REGISTRY\USER\S-1-5-21-1\Software\ReniumIsolate\4242\LoggedInUsersStore"),
                pid
            ),
            RegTarget::Rewrite {
                subkey: "Software\\Roblox\\RobloxStudio\\LoggedInUsersStore\0"
                    .encode_utf16()
                    .collect(),
                volatile: false,
            }
        );
        assert_eq!(
            resolve_reg_path(
                &u16s(
                    r"\REGISTRY\USER\S-1-5-21-1\Software\ReniumIsolate\4242\https:\www.roblox.com"
                ),
                pid
            ),
            RegTarget::Rewrite {
                subkey: "Software\\Roblox\\RobloxStudio\\https:\\www.roblox.com\0"
                    .encode_utf16()
                    .collect(),
                volatile: false,
            }
        );
        assert_eq!(
            resolve_reg_path(
                &u16s(r"\REGISTRY\USER\S-1-5-21-1\Software\ReniumIsolate\4242\BreakOnErrorMode"),
                pid
            ),
            RegTarget::KeepVolatile
        );
    }
}
