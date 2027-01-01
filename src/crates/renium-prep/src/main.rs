mod luau;
mod patch_tree;
mod pe;
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
mod qrc;
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
mod rbx;
mod stub;
#[cfg(feature = "desktop")]
mod ui_spec;

use anyhow::{Context, Result, bail, ensure};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const EXE: &str = "RobloxStudioBeta.exe";
const ALLOCATOR: &str = "mimalloc.dll";
const PATCH_TEXT: &str = "patch-text.pack";
const PATCH_TREE: &str = "patch-tree.pack";
const PLUGIN_TEXT: &str = "plugin-text.pack";
const STUDIO_TEXT: &str = "studio-text.pack";
const PLUGIN_FLAGS: &str = "plugin-flags.json";
const SKILLS: &str = "studio-skills.json";
/// The engine's name in a bundle (why: renium-shell's launch.rs), and the one older bundles have.
const HOST_ALIAS: &str = "renium-engine.exe";
const OLD_ALIAS: &str = "renium-shell.exe";
const MANIFEST: &str = "manifest.json";
/// The engine's own switches in a bundle, read at its start.
const FLAGS: &str = "ClientSettings/ClientAppSettings.json";
/// Studio opens no place beside twelve others, or when it thinks they fill the memory; an engine
/// without Studio's interface needs neither rule. And Studio can go on with another graphics device
/// when the driver is reset or updated (0x5328500), but Roblox has not switched that on for it yet.
/// Its counter ends at 4 losses in a minute: 5 is never, so that it does not end with unsaved work.
/// What a client has not taken in when its test ends holds the player, who holds the connection, which
/// holds that, and the client's world with them. Studio's own cure is off as well.
/// On unregister, also let PerformanceControl erase the peer's secondary metrics.
/// Otherwise every Solo leaves both its number and text tables in the editor.
/// And every test leaves about ten connections to Roblox behind, up to 65 with 0.15 MB each, and
/// new ones among 47,000 small blocks kept for later: 8 connections, and none of those blocks.
/// Use Studio's low-memory page count for SQLite. A scan of the asset cache can otherwise
/// leave another 1,024 pages per database in memory between tests.
/// A server makes room for every client it may have when it starts, 9 KB each and 1,023 of them by
/// Roblox's setting. Reserve only the test limit (renium_ipc::MAX_TEST_CLIENTS). Players load
/// beside the server and join in order (launch.rs), so Studio need not sleep between launches.
/// Studio looks for objects with the same id in tables it makes for a huge place, 2 MiB of them at
/// first. They grow by themselves.
/// Each of an engine's two schedulers has 1 MiB for what its tasks need for a moment, and asks the
/// allocator when that is full.
/// Give cached sign-in the same 25 seconds as Studio allows for renewal.
/// Use Studio's HTTP/2 fallback for file transfers from the first request. A stalled HTTP/3
/// connection can hold the whole queue, including the start of Play, for a minute.
const FLAG_VALUES: &[u8] =
    br#"{"FFlagGenerationServiceEnableGenerateAnimation":"True","FIntStudioMaxInstanceCount":"100000","FIntStudioPerInstanceMemoryMB":"1","FFlagDeviceRecoveryEnabled2":"True","FIntDeviceRecoveryMaxInWindow":"5","FFlagReplicatorClearPprTasksOnRemoval":"True","FFlagPerformanceControlEraseSecondaryMetricsOnUnregister":"True","DFIntHttpCurlConnectionCacheSize":"8","FIntPooledControlBlocks":"0","FIntSQLiteCacheSizePages":"16","FIntMaxClients":"100","FIntStudioStartPlayerSleepTimeMs":"0","FIntStudioPreAllocateUniqueIdCollisionDetectorSize":"1000","FIntTaskSchedulerMaxTempArenaSizeBytes":"65536","FIntStudioValidateCookieOnCachedLoginTimeoutMs":"25000","DFIntHttp3ConnectionRaceLostLimit":"0"}"#;
const SCHEMA: u32 = 5;
#[cfg(not(feature = "desktop"))]
const USAGE: &str = "usage: renium-prep [--trace] inspect DIR | prepare DIR OUT [--backend DLL] [--link] | verify OUT";
#[cfg(feature = "desktop")]
const USAGE: &str = "usage:
  renium-prep [--trace] inspect <studio-dir> > manifest.json
  renium-prep [--trace] prepare <studio-dir> <out-dir> [--backend <renium_backend.dll>] [--base <prepared-bundle> | --instead-of <prepared-bundle>] [--link]
  renium-prep [--trace] verify <bundle-dir>
  renium-prep fetch <dir> [--have <version> | --only <version-folder> <version>]
  renium-prep settings <StudioAppSettings.json>
  renium-prep update <dir> <program-dir> <studio-version>

--trace prints phase times and process memory to stderr.
--backend installs the given renium-backend build as the WebView2 loader instead of the
generated stub, after checking that it exports every required symbol and that each call
fails with E_FAIL.
--base hard-links unchanged bundle files from an existing prepared bundle of the same
Studio release instead of copying them from <studio-dir>.
--link hard-links unchanged files from <studio-dir> instead of copying them.
--instead-of names the bundle of another Studio release that no longer works. A release with
something this program does not recognize is refused; with it, the windows come from that bundle
and the engine goes without the part.
fetch puts the Studio that Roblox offers into <dir>/Versions, straight from Roblox, unless it is
the --have version. It prints \"done total\" in MB while it loads, then the folder and version.
--only fetches that one instead of the newest.
settings writes Roblox's public settings for Studio, which prepare reads.
update puts a build of Renium newer than the one in <program-dir> into <dir>/builds, if there is one
for that Studio. It prints \"done total\" in MB while it loads, then the number of the build.
Exit codes: 3 no answer from the server, 4 the disk is full.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
enum Decision {
    Keep,
    Strip,
    Stub,
}
use Decision::*;

#[derive(Serialize)]
struct File {
    path: String,
    bytes: u64,
    sha256: String,
    decision: Decision,
    reason: &'static str,
}

/// A file materialized in `backends/<version>/`, with its expected content.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct BundleFile {
    path: String,
    bytes: u64,
    sha256: String,
}

#[derive(Serialize, Deserialize)]
struct Stub {
    path: String,
    /// `generated` for the byte-built stub, `renium-backend` for the native bridge.
    provider: String,
    replaces_sha256: String,
    /// Union of the loader symbols imported across the load closure.
    required: Vec<String>,
    exports: Vec<String>,
}

#[derive(Default, Serialize)]
struct Closure {
    /// Bundled modules reached from the host import graph, with how they are reached.
    bundled: BTreeMap<String, &'static str>,
    /// Imported modules the bundle does not carry, resolved from the system at load time.
    system: BTreeSet<String>,
}

#[derive(Serialize, Deserialize)]
struct Manifest<C = Closure, P = Option<pe::Analysis>, F = Vec<File>> {
    schema: u32,
    /// Set only by a launch trace in M1. Offline preparation proves no runtime behavior.
    launchable: bool,
    version: String,
    /// What this Studio has and we did not recognize; only `--instead-of` lets that pass.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    missing: Vec<String>,
    exe_sha256: String,
    bundle: Vec<BundleFile>,
    stub: Option<Stub>,
    load_closure: C,
    /// Only `inspect` makes it.
    pe: P,
    /// Luau C API for the bridge's native driver, derived structurally from the host.
    luau: luau::Luau,
    /// The engine's frame event, for idle parking.
    render: luau::Render,
    /// Read-only `.rdata` slot for startup sign-in retry.
    auth: luau::Auth,
    /// Upload/publish isolation RVAs for `RENIUM_ISOLATE_DIR`.
    net: luau::Net,
    /// Members of Studio's Qt widgets the bridge reads.
    widgets: luau::Widgets,
    files: F,
}

/// Verification skips the audit data. Preparing from a base preserves it.
type ManifestView<T = serde::de::IgnoredAny> = Manifest<T, T, T>;

struct Trace(Option<Instant>);

impl Trace {
    fn new(enabled: bool) -> Self {
        Self(enabled.then(Instant::now))
    }

    fn mark(&self, what: &str) {
        if let Some(start) = self.0 {
            let ms = start.elapsed().as_secs_f64() * 1e3;
            let [wset, peak_wset, private, peak_private] = memory().map(|b| b >> 20);
            eprintln!(
                "{ms:>9.1} ms  wset {wset:>4} MiB (peak {peak_wset:>4})  private {private:>4} MiB (peak {peak_private:>4})  {what}"
            );
        }
    }
}

/// Working set, peak working set, private bytes and peak private bytes of this process.
#[cfg(windows)]
fn memory() -> [u64; 4] {
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        cb: u32,
        page_faults: u32,
        peak_working_set: usize,
        working_set: usize,
        quota: [usize; 4],
        pagefile: usize,
        peak_pagefile: usize,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, cb: u32) -> i32;
    }
    let mut c = Counters {
        cb: size_of::<Counters>() as u32,
        ..Default::default()
    };
    // SAFETY: the pseudo handle is always valid and the buffer matches cb.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    [
        c.working_set,
        c.peak_working_set,
        c.pagefile,
        c.peak_pagefile,
    ]
    .map(|v| v as u64)
}

#[cfg(not(windows))]
fn memory() -> [u64; 4] {
    [0; 4]
}

fn policy(path: &str) -> (Decision, &'static str) {
    let lower = path.to_ascii_lowercase();
    let root = lower.split('/').next().unwrap();
    match root {
        // The native open-place state machine waits on this standalone plugin: without it a
        // place never leaves `createAndShowIDEDoc`; with it `OpenPlaceSuccess` follows (M1A).
        "builtinstandaloneplugins" if lower.ends_with("/cancellabledialog.rbxm") => {
            (Keep, "document lifecycle dependency")
        }
        // Signed out, Studio runs no other standalone plugin that needs no user, so without it
        // the standalone DataModel has no Luau for the bridge.
        "builtinstandaloneplugins" if lower.ends_with("/loginpage.rbxm") => {
            (Keep, "standalone Luau while signed out")
        }
        // These own the Edit mouse and the state seen by Plugin:GetSelectedRibbonTool.
        // SelectRibbonTool(MaterialPicker) activates RobloxUIEditor in this host.
        "builtinplugins" | "builtinstandaloneplugins"
            if lower.ends_with("dragger.rbxm")
                || lower.ends_with("/pivoteditor.rbxm")
                || lower.ends_with("/viewselector.rbxm")
                || lower.ends_with("/uieditor.rbxm") =>
        {
            (Keep, "headless viewport tools")
        }
        "builtinplugins" | "builtinstandaloneplugins" => (Strip, "Studio editor plugin package"),
        // Its Properties load an icon for each terrain material, and a plugin may show any of them.
        "studiocontent" => (Keep, "pictures and models for the engine and plugins"),
        "studiofonts"
            if matches!(
                lower.as_str(),
                "studiofonts/sourcesanspro-regular.ttf"
                    | "studiofonts/sourcesanspro-bold.ttf"
                    | "studiofonts/sourcesanspro-semibold.ttf"
            ) =>
        {
            (Keep, "Studio Qt application font")
        }
        "studiofonts" => (Strip, "Studio editor resources"),
        "webview2runtimeinstaller" => (Strip, "WebView2 runtime installer"),
        "webview2loader.dll" => (Stub, "loader replaced by an E_FAIL stub"),
        "systemmenu.xml" | "startpagesystemmenu.xml" => (Strip, "Studio shell UI"),
        "nativedialog.exe" => (Keep, "carries the answer whether to stop a long script"),
        "robloxstudioinstaller.exe" | "studiomcp.exe" => {
            (Strip, "standalone installation or authoring tool")
        }
        "clientsettings" => (Strip, "local overrides"),
        _ if lower.ends_with(".crdownload") => (Strip, "download residue"),
        "robloxstudiobeta.exe" => (Keep, "host contains engine and native editor"),
        // Script-editor docs: about 15 MiB parsed at open (M2 RAM profile); no runtime reader.
        "content" if lower.starts_with("content/api_docs/") => (Strip, "script editor docs"),
        // The bridge pins D3D11; no other pack is ever read.
        "shaders" if !lower.ends_with("/shaders_d3d11.pack") => {
            (Strip, "shader pack for an unused graphics API")
        }
        "content" | "extracontent" | "platformcontent" | "shaders" => {
            (Keep, "runtime content or shaders")
        }
        "ssl" | "applicationconfig" | "appsettings.xml" => {
            (Keep, "runtime configuration or certificates")
        }
        "componenttypes.d.luau" | "reflectionmetadata.xml" => {
            (Keep, "type and reflection metadata")
        }
        "robloxstudio_license.html" => (Keep, "license notice"),
        "robloxcrashhandler.exe" => (Keep, "crash reporting dependency"),
        _ if lower.ends_with(".dll") => (Keep, "native dependency, removal unverified"),
        _ => (Keep, "conservative retention, dependency unknown"),
    }
}

struct Entry {
    path: String,
    bytes: u64,
    decision: Decision,
    reason: &'static str,
}

impl Entry {
    fn plugin(&self, suffix: &str) -> bool {
        (self.path.starts_with("BuiltInStandalonePlugins/")
            || self.path.starts_with("BuiltInPlugins/"))
            && self.path.ends_with(suffix)
    }
}

fn walk_raw(root: &Path) -> Result<Vec<(String, u64)>> {
    let meta = fs::symlink_metadata(root).with_context(|| root.display().to_string())?;
    ensure!(
        !meta.file_type().is_symlink(),
        "linked path: {}",
        root.display()
    );
    ensure!(meta.is_dir(), "not a directory: {}", root.display());

    let buckets: Mutex<Vec<Vec<(String, u64)>>> = Mutex::new(Vec::new());
    let first_err: Mutex<Option<anyhow::Error>> = Mutex::new(None);
    let aborted = AtomicBool::new(false);

    fn visit<'s>(
        scope: &rayon::Scope<'s>,
        mut abs: PathBuf,
        mut rel: String,
        buckets: &'s Mutex<Vec<Vec<(String, u64)>>>,
        first_err: &'s Mutex<Option<anyhow::Error>>,
        aborted: &'s AtomicBool,
    ) {
        let mut local = Vec::new();
        let mut subdirs = Vec::new();
        loop {
            if aborted.load(Ordering::Relaxed) {
                return;
            }
            subdirs.clear();
            let step: Result<()> = (|| {
                for entry in fs::read_dir(&abs).with_context(|| abs.display().to_string())? {
                    let entry = entry?;
                    let ft = entry.file_type()?;
                    ensure!(!ft.is_symlink(), "linked path: {}", entry.path().display());
                    let name = entry.file_name();
                    let name = name.to_str().context("non-UTF8 path")?;
                    let child_rel = if rel.is_empty() {
                        name.to_owned()
                    } else {
                        format!("{rel}/{name}")
                    };
                    if ft.is_dir() {
                        subdirs.push((entry.path(), child_rel));
                    } else {
                        ensure!(
                            ft.is_file(),
                            "not a regular file: {}",
                            entry.path().display()
                        );
                        local.push((child_rel, entry.metadata()?.len()));
                    }
                }
                Ok(())
            })();
            if let Err(err) = step {
                aborted.store(true, Ordering::Relaxed);
                first_err.lock().unwrap().get_or_insert(err);
                return;
            }
            let Some((next_abs, next_rel)) = subdirs.pop() else {
                break;
            };
            for (sub_abs, sub_rel) in subdirs.drain(..) {
                scope.spawn(move |s| visit(s, sub_abs, sub_rel, buckets, first_err, aborted));
            }
            (abs, rel) = (next_abs, next_rel);
        }
        if !local.is_empty() {
            buckets.lock().unwrap().push(local);
        }
    }

    rayon::scope(|s| {
        visit(
            s,
            root.to_path_buf(),
            String::new(),
            &buckets,
            &first_err,
            &aborted,
        )
    });
    if let Some(err) = first_err.into_inner().unwrap() {
        return Err(err);
    }
    let parts = buckets.into_inner().unwrap();
    let mut out = Vec::with_capacity(parts.iter().map(Vec::len).sum());
    for part in parts {
        out.extend(part);
    }
    out.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn walk(root: &Path) -> Result<Vec<Entry>> {
    Ok(walk_raw(root)?
        .into_iter()
        .map(|(path, bytes)| {
            let (decision, reason) = policy(&path);
            Entry {
                path,
                bytes,
                decision,
                reason,
            }
        })
        .collect())
}

/// Read-only mapping that denies writers and deletion for its lifetime.
fn map(path: &Path) -> Result<memmap2::Mmap> {
    let file = open(path)?;
    // SAFETY: the share mode prevents other writers while the mapping is alive.
    unsafe { memmap2::Mmap::map(&file) }.with_context(|| path.display().to_string())
}

fn open(path: &Path) -> Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 1); // FILE_SHARE_READ
    once_free(|| options.open(path)).with_context(|| path.display().to_string())
}

/// Somebody who deletes another link to a file, as in an old bundle, a second preparation, or a virus
/// scanner holds it for a moment (ERROR_SHARING_VIOLATION, for its folder ERROR_ACCESS_DENIED).
fn once_free<T>(mut take: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        match take() {
            Err(e)
                if cfg!(windows)
                    && matches!(e.raw_os_error(), Some(5 | 32))
                    && Instant::now() < end =>
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            done => return done,
        }
    }
}

/// Follow regular and delay-load imports from the host through bundled root-level modules.
/// Every reached module is kept, so the Windows loader finds it in the application directory.
fn load_closure(
    root: &Path,
    entries: &mut [Entry],
    host: &[u8],
) -> Result<(Closure, BTreeSet<String>)> {
    let index: HashMap<String, usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| !e.path.contains('/'))
        .map(|(i, e)| (e.path.to_ascii_lowercase(), i))
        .collect();
    let mut closure = Closure::default();
    let mut stub_required = BTreeSet::new();
    let mut seen = HashSet::from([EXE.to_ascii_lowercase()]);
    let mut queue = vec![pe::dependencies(host).context(EXE)?];
    while let Some(dependencies) = queue.pop() {
        for dependency in dependencies {
            let key = dependency.dll.to_ascii_lowercase();
            let Some(&i) = index.get(&key) else {
                closure.system.insert(key);
                continue;
            };
            let entry = &mut entries[i];
            if entry.path == EXE {
                continue;
            }
            if entry.decision == Stub {
                stub_required.extend(dependency.symbols);
                closure.bundled.insert(entry.path.clone(), "stub");
                continue;
            }
            let how = if dependency.delay {
                "delay-load import"
            } else {
                "load-time import"
            };
            if entry.reason != "load-time import" {
                (entry.decision, entry.reason) = (Keep, how);
            }
            closure.bundled.insert(entry.path.clone(), entry.reason);
            if seen.insert(key) {
                let image = map(&root.join(&entry.path))?;
                queue.push(pe::dependencies(&image).with_context(|| entry.path.clone())?);
            }
        }
    }
    for entry in entries.iter_mut().filter(|e| e.decision == Stub) {
        if !closure.bundled.contains_key(&entry.path) {
            (entry.decision, entry.reason) = (Strip, "WebView2 component, not imported");
        }
    }
    Ok((closure, stub_required))
}

fn should_compress(path: &Path, bytes: u64) -> bool {
    bytes >= (512 << 10)
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "exe"
                        | "dll"
                        | "pack"
                        | "otf"
                        | "json"
                        | "xml"
                        | "lua"
                        | "luau"
                        | "txt"
                        | "html"
                        | "csv"
                        | "dict"
                        | "dds"
                        | "tex"
                )
            })
}

#[cfg(windows)]
fn wof_compress_handle(file: &fs::File) {
    use std::{ffi::c_void, os::windows::io::AsRawHandle};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn DeviceIoControl(
            device: *mut c_void,
            code: u32,
            in_buf: *const c_void,
            in_len: u32,
            out_buf: *mut c_void,
            out_len: u32,
            returned: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
    }
    // FSCTL_SET_EXTERNAL_BACKING: WOF v1, FILE provider (2), FILE_PROVIDER v1, XPRESS8K (2).
    let input = [1u32, 2, 1, 2, 0];
    let mut returned = 0u32;
    // SAFETY: valid read+write handle and 20-byte WOF/FILE_PROVIDER_EXTERNAL_INFO_V1 buffer.
    unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            0x0009_030C,
            input.as_ptr().cast(),
            size_of_val(&input) as u32,
            std::ptr::null_mut(),
            0,
            &raw mut returned,
            std::ptr::null_mut(),
        );
    }
}

#[cfg(not(windows))]
fn wof_compress_handle(_: &fs::File) {}

fn write_bundle_file(dst: &Path, data: &[u8]) -> Result<()> {
    let compress = should_compress(dst, data.len() as u64);
    let mut file = fs::OpenOptions::new()
        .read(compress)
        .write(true)
        .create_new(true)
        .open(dst)?;
    file.write_all(data)?;
    if compress {
        wof_compress_handle(&file);
    }
    Ok(())
}

/// Hash a source file with one read, copying it into the bundle when given a target.
/// Copies, not hard links: a link shares data and metadata with the installation.
fn hash_file(source: &Path, bytes: u64, copy: Option<&Path>, buf: &mut [u8]) -> Result<String> {
    let mut file = open(source)?;
    let compress = copy.is_some_and(|target| should_compress(target, bytes));
    let mut out = copy
        .map(|target| {
            fs::OpenOptions::new()
                .read(compress)
                .write(true)
                .create_new(true)
                .open(target)
        })
        .transpose()?;
    let mut digest = Sha256::new();
    let mut read = 0;
    loop {
        let n = file.read(buf)?;
        if n == 0 {
            break;
        }
        read += n as u64;
        ensure!(read <= bytes, "size changed during preparation");
        digest.update(&buf[..n]);
        if let Some(out) = &mut out {
            out.write_all(&buf[..n])?;
        }
        #[cfg(windows)]
        if n < buf.len() && read == bytes {
            break;
        }
    }
    ensure!(read == bytes, "size changed during preparation");
    if compress && let Some(out) = &out {
        wof_compress_handle(out);
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn hash_exe_read(path: &Path) -> Result<(u64, String)> {
    let mut file = open(path)?;
    let mut buf = vec![0u8; 128 << 10];
    let mut digest = Sha256::new();
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        digest.update(&buf[..n]);
    }
    Ok((total, format!("{:x}", digest.finalize())))
}

/// Hash every entry for `inspect` (read-only), starting the host image on its own thread.
fn hash_readonly(root: &Path, entries: &[Entry], exe_index: usize) -> Result<Vec<String>> {
    let exe_path = root.join(EXE);
    let (exe_res, rest_res) = std::thread::scope(|s| {
        let exe_t = s.spawn(|| -> Result<String> {
            let (len, hash) = hash_exe_read(&exe_path)?;
            ensure!(
                len == entries[exe_index].bytes,
                "size changed during preparation"
            );
            Ok(hash)
        });
        let mut order: Vec<usize> = (0..entries.len()).filter(|&i| i != exe_index).collect();
        order.sort_unstable_by_key(|&i| std::cmp::Reverse(entries[i].bytes));
        let rest = order
            .into_par_iter()
            .map_init(
                || vec![0u8; 128 << 10],
                |buf, i| {
                    let entry = &entries[i];
                    let hash = hash_file(&root.join(&entry.path), entry.bytes, None, buf)
                        .with_context(|| entry.path.clone())?;
                    Ok((i, hash))
                },
            )
            .collect::<Result<Vec<_>>>();
        (exe_t.join().unwrap(), rest)
    });
    let mut hashes = vec![String::new(); entries.len()];
    hashes[exe_index] = exe_res?;
    for (i, hash) in rest_res? {
        hashes[i] = hash;
    }
    Ok(hashes)
}

fn ensure_linkable_source(root: &Path) -> Result<()> {
    let norm = |p: &Path| {
        let s = p.to_string_lossy();
        s.strip_prefix(r"\\?\")
            .unwrap_or(&s)
            .replace('/', r"\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    };
    let s = norm(root);
    let under = |d: &str| s == d || s.strip_prefix(d).is_some_and(|r| r.starts_with('\\'));
    let in_local = env::var_os("LOCALAPPDATA").is_some_and(|l| {
        let v = PathBuf::from(l).join("Roblox").join("Versions");
        under(&norm(&v)) || fs::canonicalize(&v).is_ok_and(|c| under(&norm(&c)))
    });
    ensure!(
        !in_local
            && !s.contains(r"\appdata\local\roblox\versions\")
            && !s.ends_with(r"\appdata\local\roblox\versions"),
        "refusing to --link into %LOCALAPPDATA%\\Roblox\\Versions: {}",
        root.display()
    );
    Ok(())
}

/// The digests that renium-fetch took as it unpacked this Studio. They count once, right after it: what
/// happens to the files later they do not know.
fn known_digests(root: &Path) -> BTreeMap<String, String> {
    let file = root.with_extension("sha256");
    let text = fs::read_to_string(&file).unwrap_or_default();
    let _ = fs::remove_file(file);
    let lines = text.lines().filter_map(|l| l.split_once("  "));
    lines.map(|(sum, path)| (path.into(), sum.into())).collect()
}

/// Pre-create unique target directories once, then copy (or hard-link)+hash kept files and hash the rest in parallel.
fn copy_and_hash_all(
    root: &Path,
    out: &Path,
    entries: &[Entry],
    exe_index: usize,
    link: bool,
) -> Result<Vec<String>> {
    let known = known_digests(root);
    let mut dirs = BTreeSet::new();
    let mut order = Vec::with_capacity(entries.len().saturating_sub(1));
    for (i, e) in entries.iter().enumerate() {
        if i == exe_index {
            continue;
        }
        if e.decision == Keep
            && let Some((parent, _)) = e.path.rsplit_once('/')
        {
            dirs.insert(parent);
        }
        order.push(i);
    }
    let mut leaf_dirs: Vec<&str> = Vec::with_capacity(dirs.len());
    for dir in dirs {
        if let Some(&prev) = leaf_dirs.last()
            && dir.starts_with(prev)
            && dir.as_bytes().get(prev.len()) == Some(&b'/')
        {
            leaf_dirs.pop();
        }
        leaf_dirs.push(dir);
    }
    let dir_next = std::sync::atomic::AtomicUsize::new(0);
    let workers = std::thread::available_parallelism()
        .map_or(4, usize::from)
        .min(16);
    std::thread::scope(|s| -> Result<()> {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                let leaf_dirs = &leaf_dirs;
                let dir_next = &dir_next;
                s.spawn(move || -> Result<()> {
                    while let Some(&dir) = leaf_dirs.get(dir_next.fetch_add(1, Ordering::Relaxed)) {
                        fs::create_dir_all(out.join(dir)).with_context(|| dir.to_owned())?;
                    }
                    Ok(())
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap()?;
        }
        Ok(())
    })?;
    // Put large files first for load balance, keep small files in path order for NTFS dir locality.
    let (mut big, mut small): (Vec<usize>, Vec<usize>) = order
        .into_iter()
        .partition(|&i| entries[i].bytes >= (2 << 20));
    big.sort_unstable_by_key(|&i| std::cmp::Reverse(entries[i].bytes));
    big.append(&mut small);
    let order = big;
    let one = |e: &Entry, buf: &mut [u8]| -> Result<String> {
        let (src, dst) = (root.join(&e.path), out.join(&e.path));
        let copy = if e.path == ALLOCATOR {
            None
        } else if e.decision == Keep && link {
            link_or_copy(&src, &dst).with_context(|| e.path.clone())?;
            None
        } else {
            (e.decision == Keep).then_some(dst)
        };
        if copy.is_none()
            && let Some(digest) = known.get(&e.path)
        {
            return Ok(digest.clone());
        }
        hash_file(&src, e.bytes, copy.as_deref(), buf).with_context(|| e.path.clone())
    };
    let next = std::sync::atomic::AtomicUsize::new(0);
    let aborted = AtomicBool::new(false);
    let (exe_res, parts) = std::thread::scope(|s| {
        let exe_t = s.spawn(|| one(&entries[exe_index], &mut vec![0u8; 256 << 10]));
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                let order = &order;
                let next = &next;
                let aborted = &aborted;
                let one = &one;
                s.spawn(move || -> Result<Vec<(usize, String)>> {
                    let mut buf = vec![0u8; 128 << 10];
                    let mut local = Vec::new();
                    loop {
                        if aborted.load(Ordering::Relaxed) {
                            return Ok(local);
                        }
                        let start = next.fetch_add(32, Ordering::Relaxed);
                        let Some(slice) = order.get(start..(start + 32).min(order.len())) else {
                            break;
                        };
                        if slice.is_empty() {
                            break;
                        }
                        for &i in slice {
                            match one(&entries[i], &mut buf) {
                                Ok(hash) => local.push((i, hash)),
                                Err(err) => {
                                    aborted.store(true, Ordering::Relaxed);
                                    return Err(err);
                                }
                            }
                        }
                    }
                    Ok(local)
                })
            })
            .collect();
        let parts: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        (exe_t.join().unwrap(), parts)
    });
    let mut hashes = vec![String::new(); entries.len()];
    hashes[exe_index] = exe_res?;
    for part in parts {
        for (i, hash) in part? {
            hashes[i] = hash;
        }
    }
    Ok(hashes)
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn loader(
    out: Option<&Path>,
    path: String,
    required: &[String],
    backend: Option<&[u8]>,
) -> Result<(BundleFile, String, Vec<String>)> {
    let generated;
    let (image, provider) = match backend {
        Some(image) => (image, "renium-backend"),
        None => {
            generated = stub::build(required)?;
            (generated.as_slice(), "generated")
        }
    };
    let exports: Vec<_> = pe::exports(image)?.into_iter().map(|e| e.0).collect();
    ensure!(
        required.iter().all(|r| exports.contains(r)),
        "{provider} loader does not export {required:?}"
    );
    if let Some(dir) = out {
        let dst = dir.join(&path);
        write_bundle_file(&dst, image)?;
        #[cfg(windows)]
        stub::check_loaded(&dst, required).with_context(|| format!("{provider} loader"))?;
    }
    let file = BundleFile {
        path,
        bytes: image.len() as u64,
        sha256: sha256(image),
    };
    Ok((file, provider.into(), exports))
}

// Both Windows packages use this preparer to download Studio. Only the editor
// ships renium-shell.exe. Keep a bare preparer strict for development builds.
#[cfg(feature = "desktop")]
fn standalone() -> bool {
    env::current_exe().is_ok_and(|exe| {
        !exe.with_file_name("renium-shell.exe").is_file()
            && ["rodium.exe", "renium-headless.exe"]
                .iter()
                .any(|driver| exe.with_file_name(driver).is_file())
    })
}

/// Inspect a release and, with `out`, materialize its bundle in the same pass.
fn plan(
    root: &Path,
    out: Option<&Path>,
    backend: Option<&[u8]>,
    host: Option<memmap2::Mmap>,
    link: bool,
    instead_of: Option<&Path>,
    trace: &Trace,
) -> Result<Manifest> {
    let mut entries = walk(root)?;
    trace.mark("walk");
    let exe_index = entries
        .iter()
        .position(|e| e.path == EXE)
        .with_context(|| format!("{EXE} not found in {}", root.display()))?;
    let host = match host {
        Some(h) => h,
        None => map(&root.join(EXE))?,
    };
    let (closure, stub_required) = load_closure(root, &mut entries, &host)?;
    trace.mark("load closure");

    let stub_original = entries.iter().position(|e| e.decision == Stub);
    ensure!(
        backend.is_none() || stub_original.is_some(),
        "no imported WebView2 loader"
    );

    let settings = studio_settings(root);
    let (hashes, (pe_res, (luau_res, (ui_res, stub_res))), texts) = std::thread::scope(|s| {
        let io_thread = {
            let entries = &entries;
            s.spawn(move || -> Result<Vec<String>> {
                let res = match out {
                    Some(dir) => copy_and_hash_all(root, dir, entries, exe_index, link),
                    None => hash_readonly(root, entries, exe_index),
                };
                trace.mark(match (out.is_some(), link) {
                    (true, true) => "hash + link",
                    (true, false) => "hash + copy",
                    (false, _) => "hash",
                });
                res
            })
        };
        let stub_thread = stub_original.map(|idx| {
            let path = entries[idx].path.clone();
            let required: Vec<String> = stub_required.into_iter().collect();
            s.spawn(
                move || -> Result<(BundleFile, String, Vec<String>, Vec<String>)> {
                    let (bf, provider, exports) = loader(out, path, &required, backend)?;
                    Ok((bf, provider, required, exports))
                },
            )
        });
        let texts = s.spawn(|| {
            let texts = Texts::new(root, &entries, &host);
            trace.mark("texts");
            texts
        });
        let plugins = || -> Result<_> {
            let mut flags = rbx::PluginFlags::default();
            let mut lacks = None;
            for e in entries.iter().filter(|e| e.plugin(".rbxm")) {
                let read = rbx::strings(&fs::read(root.join(&e.path))?)
                    .and_then(|scripts| rbx::plugin_flags(&e.path, &scripts, &mut flags));
                if let Err(e) = read {
                    lacks.get_or_insert(e);
                }
            }
            if let Some(e) = &lacks {
                eprintln!("renium-prep: not all settings of Studio's plugins: {e:#}");
            }
            ensure!(
                entries
                    .iter()
                    .all(|e| e.path != PLUGIN_FLAGS && e.path != SKILLS),
                "reserved {PLUGIN_FLAGS} or {SKILLS}"
            );
            let file = generated(out, PLUGIN_FLAGS.into(), &serde_json::to_vec(&flags)?)?;
            let skills = generated(out, SKILLS.into(), &serde_json::to_vec(&flags.skills)?)?;
            Ok((vec![file, skills], lacks.map(|_| "settings of plugins")))
        };
        let cpu = rayon::join(
            || {
                // Seconds of work for a report that only `inspect` shows.
                let analysis = out.is_none().then(|| pe::inspect(&host)).transpose();
                trace.mark("structural analysis");
                let luau = luau::derive(&host);
                trace.mark("luau api");
                (analysis, luau)
            },
            #[cfg(not(feature = "desktop"))]
            plugins,
            #[cfg(feature = "desktop")]
            || -> Result<(Vec<BundleFile>, Option<&str>)> {
                if standalone() {
                    return plugins();
                }
                let ui = ui_spec::extract(root, &host, &entries, &settings).context("ui spec");
                trace.mark("ui spec");
                let (ui, taken) = match (ui, instead_of) {
                    (Err(e), Some(bundle)) => {
                        eprintln!("renium-prep: {e:#}; the windows are those of the bundle before");
                        (ui_spec::taken_from(bundle, &host)?, true)
                    }
                    (ui, _) => (ui?, false),
                };
                for (path, _) in &ui {
                    ensure!(is_safe_rel_path(path), "invalid UI path: {path}");
                    ensure!(
                        entries.binary_search_by(|e| e.path.cmp(path)).is_err(),
                        "{path} exists in the release"
                    );
                }
                if let Some(dir) = out {
                    let parents: BTreeSet<_> = ui
                        .iter()
                        .filter_map(|(p, _)| Path::new(p).parent())
                        .filter(|p| !p.as_os_str().is_empty())
                        .collect();
                    for parent in parents {
                        fs::create_dir_all(dir.join(parent))?;
                    }
                }
                let files = ui
                    .into_par_iter()
                    .map(|(path, data)| generated(out, path, &data))
                    .collect::<Result<_>>()?;
                trace.mark("ui spec written");
                Ok((files, taken.then_some("windows")))
            },
        );
        let hashes = io_thread.join().unwrap();
        let stub_res = stub_thread.map(|t| t.join().unwrap());
        let texts = texts.join().unwrap();
        (hashes, (cpu.0.0, (cpu.0.1, (cpu.1, stub_res))), texts)
    });
    let version = pe::version(&host)?;
    drop(host);
    let (analysis, rules, hashes, (ui_bundle, lacks)) = (pe_res?, luau_res?, hashes?, ui_res?);
    let mut missing = luau::holes(&rules)?;
    missing.extend(lacks.map(Into::into));
    let (luau, mut render, auth, net, widgets) = rules;
    let mut studio = None;
    if render.studio_text[0] != 0 {
        studio = (texts.studio)
            .inspect_err(|e| eprintln!("renium-prep: no texts of Studio: {e:#}"))
            .ok();
        if studio.is_none() {
            render.studio_text = Default::default();
            missing.push("texts of Studio".into());
        }
    }
    ensure!(
        missing.is_empty() || instead_of.is_some() || out.is_none(),
        "not found in Studio {version}: {}",
        missing.join(", ")
    );

    let files: Vec<File> = entries
        .into_iter()
        .zip(hashes)
        .map(|(e, sha256)| File {
            path: e.path,
            bytes: e.bytes,
            sha256,
            decision: e.decision,
            reason: e.reason,
        })
        .collect();
    let exe_sha256 = files[exe_index].sha256.clone();
    let mut bundle: Vec<BundleFile> = files
        .iter()
        .filter(|f| f.decision == Keep)
        .map(|f| BundleFile {
            path: f.path.clone(),
            bytes: f.bytes,
            sha256: f.sha256.clone(),
        })
        .collect();
    allocator(root, out, &mut bundle)?;
    // Generated shell chrome travels with the bundle and is verified like any other file.
    bundle.extend(ui_bundle);
    bundle.push(write_flags(&settings, out)?);
    if let Some(text) = studio {
        ensure!(
            files.iter().all(|f| f.path != STUDIO_TEXT),
            "reserved {STUDIO_TEXT}"
        );
        bundle.push(generated(out, STUDIO_TEXT.into(), &text)?);
    }
    if render.patch_text.is_some() {
        let tree = texts.tree.filter(|_| render.patch_tree.is_some());
        let tree = tree.transpose().unwrap_or_else(|e| {
            eprintln!("renium-prep: no parts of the script tree: {e:#}");
            None
        });
        for (name, data) in [
            (PATCH_TEXT, texts.patch),
            (PATCH_TREE, tree),
            (PLUGIN_TEXT, texts.plugins),
        ] {
            if let Some(data) = data {
                ensure!(files.iter().all(|f| f.path != name), "reserved {name}");
                bundle.push(generated(out, name.into(), &data)?);
            }
        }
    }
    let mut stub = None;
    if let (Some(idx), Some(res)) = (stub_original, stub_res) {
        let (bf, provider, required, exports) = res?;
        bundle.push(bf);
        stub = Some(Stub {
            path: files[idx].path.clone(),
            provider,
            replaces_sha256: files[idx].sha256.clone(),
            required,
            exports,
        });
    }
    bundle.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    trace.mark("plan");
    Ok(Manifest {
        schema: SCHEMA,
        // Only a bundle carrying the bridge can start without editor UI; the generated stub
        // bundle is an offline artifact.
        launchable: stub
            .as_ref()
            .is_some_and(|s| s.provider == "renium-backend"),
        version,
        missing,
        exe_sha256,
        bundle,
        stub,
        load_closure: closure,
        pe: analysis,
        luau,
        render,
        auth,
        net,
        widgets,
        files,
    })
}

/// The bundle's own packs of what Studio brings, made whether its rules turn out to need them or not.
struct Texts {
    studio: Result<Vec<u8>>,
    patch: Option<Vec<u8>>,
    tree: Option<Result<Vec<u8>>>,
    plugins: Option<Vec<u8>>,
}

impl Texts {
    fn new(root: &Path, entries: &[Entry], host: &[u8]) -> Self {
        let patch = || {
            let patch = map(&root.join("ExtraContent/models/DataModelPatch/DataModelPatch.rbxm"));
            let texts = patch.and_then(|p| Ok((rbx::patch_pack(&p, [])?, p))).ok();
            let tree = (texts.as_ref()).map(|(texts, patch)| patch_tree::pack(patch, texts));
            (texts.map(|t| t.0), tree)
        };
        let (studio, ((patch, tree), plugins)) = rayon::join(
            || studio_text(host),
            || rayon::join(patch, || plugin_text(root, entries).ok()),
        );
        Self {
            studio,
            patch,
            tree,
            plugins,
        }
    }
}

/// Keep the plugins separate so they don't pin the entire patch after Stop.
fn plugin_text(root: &Path, entries: &[Entry]) -> Result<Vec<u8>> {
    let chunks: Vec<_> = entries
        .par_iter()
        .filter(|f| {
            f.decision == Keep
                && f.path.ends_with(".rbxm")
                && (f.path.starts_with("BuiltInPlugins/")
                    || f.path.starts_with("BuiltInStandalonePlugins/"))
        })
        .filter_map(|f| rbx::source_chunk(&map(&root.join(&f.path)).ok()?).ok())
        .collect();
    rbx::script_pack(&chunks)
}

/// The texts of Studio's interface in all its languages, in the form that `texts.rs` in the backend
/// reads. The languages have the same keys, so the file has them once.
fn studio_text(host: &[u8]) -> Result<Vec<u8>> {
    let exe = qrc::Resources::new(host).context("host resources")?;
    let own = exe.get("/AllStringsUntranslated/AllStringsUntranslated.csv")?;
    // How Studio finds the table of its edition for China is not known, so that one stays its own.
    let languages: Vec<_> = exe.languages().filter(|l| l.0 != "zh-cjv").collect();
    let languages = (languages.into_par_iter())
        .map(|(name, csv)| Ok((name, interface_texts(&qrc::expand(csv)?, 4)?)));
    let mut languages = languages.collect::<Result<Vec<_>>>()?;
    ensure!(languages.iter().any(|l| l.0 == "en-us"), "no English texts");
    languages.push((String::new(), interface_texts(&own, 2)?));
    let mut pack = vec![0; 4];
    let (mut known, mut list) = (HashMap::new(), Vec::new());
    for (mut language, texts) in languages {
        for strings in [column(texts.keys())?, column(texts.values())?] {
            let at = known.entry(strings).or_insert_with_key(|strings| {
                let at = pack.len();
                pack.extend_from_slice(strings);
                at
            });
            language += &format!(" {at}");
        }
        list.push(language);
    }
    let at = u32::try_from(pack.len())?;
    pack[..4].copy_from_slice(&at.to_le_bytes());
    pack.extend(column(list.iter())?);
    Ok(pack)
}

/// Where each of the strings begins and where the last one ends, then the strings.
fn column<'a>(strings: impl ExactSizeIterator<Item = &'a String>) -> Result<Vec<u8>> {
    let mut column = vec![0; 4 * (strings.len() + 1)];
    for (i, text) in strings.map(Some).chain([None]).enumerate() {
        let at = u32::try_from(column.len())?;
        column[4 * i..4 * i + 4].copy_from_slice(&at.to_le_bytes());
        column.extend(text.into_iter().flat_map(|t| t.bytes()));
    }
    Ok(column)
}

#[test]
fn a_table_of_texts_keeps_its_last_row() {
    let read = |csv: &str| interface_texts(csv.as_bytes(), 1).unwrap();
    let texts = read("Key,de-de\r\na,\"1, \"\"2\"\"\"\r\nb,{0}\r\nc,{{3}}");
    let texts: Vec<_> = texts.iter().map(|(k, t)| [&k[..], &t[..]]).collect();
    assert_eq!(texts, [["a", "1, \"2\""], ["b", ""], ["c", "{3}"]]);
    assert_eq!(read("Key,de-de\na,1\n").len(), 1);
}

/// Studio formats a text without arguments: two braces make one, and nothing comes of a text with a
/// gap to fill.
fn plain(text: &str) -> String {
    let text = text.replace("{{", "\u{1}").replace("}}", "\u{2}");
    match text.contains(['{', '}']) {
        true => String::new(),
        false => text.replace('\u{1}', "{").replace('\u{2}', "}"),
    }
}

/// The texts in one column of a table of Studio's, by their key.
fn interface_texts(csv: &[u8], column: usize) -> Result<BTreeMap<String, String>> {
    let mut rows = BTreeMap::new();
    let (mut row, mut field, mut quoted) = (Vec::new(), String::new(), false);
    // Nothing ends the last row of one of the tables.
    let mut chars = std::str::from_utf8(csv)?.chars().chain(['\n']).peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => field.push(chars.next().unwrap()),
            '"' => quoted = !quoted,
            ',' if !quoted => row.push(std::mem::take(&mut field)),
            '\n' if !quoted => {
                row.push(std::mem::take(&mut field));
                if let Some(text) = row.get(column).map(|t| plain(t)) {
                    rows.insert(row.swap_remove(0), text);
                }
                row.clear();
            }
            '\r' if !quoted => {}
            _ => field.push(c),
        }
    }
    rows.remove("Key").context("no heading")?;
    Ok(rows)
}

fn studio_settings(root: &Path) -> [serde_json::Value; 2] {
    [
        Some(root.join(FLAGS)),
        root.ancestors()
            .nth(2)
            .map(|dir| dir.join("ClientSettings/StudioAppSettings.json")),
    ]
    .map(|path| {
        path.and_then(|p| fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    })
}

fn write_flags(settings: &[serde_json::Value; 2], out: Option<&Path>) -> Result<BundleFile> {
    if let Some(dir) = out {
        let file = dir.join(FLAGS);
        fs::create_dir_all(file.parent().context(FLAGS)?)?;
    }
    // A single 503 at startup otherwise drops all store plugins for the session.
    // Keep Studio's published retry rules. Add only this GET, never a write or 429.
    const KEY: &str = "FStringHttpRetryOverridesDsv2Static";
    const LIST: &str = "GET:apis.roblox.com:/studio-user-data-api/plugin-metadata";
    if let Some(policy) = settings.iter().find_map(|s| s[KEY].as_str())
        && !policy.contains(LIST)
    {
        let mut flags: serde_json::Value = serde_json::from_slice(FLAG_VALUES)?;
        let join = if policy.is_empty() { "" } else { "|" };
        flags[KEY] = format!("{policy}{join}503:{LIST}:linear:1:1").into();
        return generated(out, FLAGS.into(), &serde_json::to_vec(&flags)?);
    }
    generated(out, FLAGS.into(), FLAG_VALUES)
}

/// Fit the engine's common allocations without rounding a 2,056-byte image label up
/// to 2,560 bytes, for instance. Only in a new bundle, before any heap exists.
fn allocator(root: &Path, out: Option<&Path>, bundle: &mut [BundleFile]) -> Result<()> {
    let Some(file) = bundle.iter_mut().find(|f| f.path == ALLOCATOR) else {
        return Ok(());
    };
    let mut image = fs::read(root.join(ALLOCATOR))?;
    ensure!(
        sha256(&image) == file.sha256,
        "allocator changed during preparation"
    );
    if compact_allocator(&mut image).is_none() {
        eprintln!("renium-prep: unrecognized {ALLOCATOR}, keeping Studio's allocation sizes");
    }
    *file = generated(out, ALLOCATOR.into(), &image)?;
    Ok(())
}

/// Identify the entire layout before changing any part of it. A rebuild can
/// move the queues independently of the code that chooses a queue.
fn compact_allocator(image: &mut [u8]) -> Option<()> {
    use pelite::pe64::{Pe, PeFile};
    let pe = PeFile::from_bytes(image).ok()?;
    let find = |name: &str, pattern: &[u8]| {
        let section = pe.section_headers().by_name(name)?;
        let bytes = pe.get_section_bytes(section).ok()?;
        let mut hits = bytes
            .windows(pattern.len())
            .enumerate()
            .filter(|(_, w)| *w == pattern);
        let (at, _) = hits.next()?;
        hits.next()
            .is_none()
            .then_some(section.PointerToRawData as usize + at)
    };

    // Both initial page queues: single words through eight, then four
    // classes per doubling, followed by the huge-block sentinel.
    let mut queues = [[0u8; 32]; 74];
    for (i, row) in queues.iter_mut().enumerate() {
        let size = match i {
            0..=8 => i.max(1) * 8,
            73 => 65544,
            _ => (5 + (i - 9) % 4) << (4 + (i - 9) / 4),
        };
        row[..8].copy_from_slice(&(size as u64).to_le_bytes());
    }
    let tables = [
        find(".rdata", queues.as_flattened())?,
        find(".data", queues.as_flattened())?,
    ];
    let text = |pattern: &[u8]| find(".text", pattern);
    // The aligned path and the three power-of-two tests in page accounting.
    let limits = [
        text(b"\x48\x3d\0\x04\0\0\x77\x29\x48\x8d\x48\xff\x48\x85\xc8\x75\x20")? + 2,
        text(b"\x49\x8d\x46\xff\x49\x85\xc6\x75\x18\x49\x81\xfe\0\x04\0\0\x77\x0f\x48\x8d\xb0\x80\0\0\0\x48\xf7\xd0")? + 12,
        text(b"\x49\x8d\x46\xff\x49\x85\xc6\x75\x1c\x49\x81\xfe\0\x04\0\0\x77\x13\x48\x8d\xb0\xc0\0\0\0\x48\xf7\xd0")? + 12,
        text(b"\x48\x85\xd6\x75\x18\x48\x81\xfe\0\x04\0\0\x77\x0f\x48\x8d\x8a\x80\0\0\0\x48\xf7\xd2")? + 8,
    ];

    // mi_bin rounds up to words and handles 0..=8 and >8192 separately.
    // Check both bounds, the word-count register, the bit scan and room
    // for the replacement (including trailing padding).
    let at = text(b"\x76\x06\xb8\x49\0\0\0\xc3\x48\xff")? + 8;
    let head = image.get(at.checked_sub(50)?..at - 8)?;
    let tail = image.get(at..at + 62)?;
    let word = if head.starts_with(b"\x48\x8d\x51\x07\x48\xc1\xea\x03\x48\x83\xfa\x08\x77\x15")
        && head.ends_with(b"\x48\x81\xfa\0\x20\0\0")
        && tail.starts_with(b"\x48\xff\xca\x48\x0f\xbd\xc2")
        && tail[34] == 0xc3
        && tail[61] == 0xc3
    {
        0x52 // rdx
    } else if head[2..].starts_with(b"\x48\x8d\x41\x07\x48\xc1\xe8\x03\x48\x83\xf8\x08\x77\x14")
        && head.ends_with(b"\x48\x3d\0\x20\0\0")
        && tail.starts_with(b"\x48\xff\xc8\x48\x0f\xbd\xc8")
        && tail[38] == 0xc3
        && tail[39..48] == [0xcc; 9]
    {
        0x50 // rax
    } else {
        return None;
    };
    let table = pe.file_offset_to_rva(tables[0]).ok()?;
    let next = pe.file_offset_to_rva(at + 30).ok()?;
    // Keep 16-byte alignment and leave power-of-two classes alone. Each
    // request must still be within one class of the usual calculation.
    for table in tables {
        for (index, size) in [
            (18, 400u16), // scripts, 392 bytes
            (21, 656),    // primitives, 648
            (22, 784),    // textures, 776
            (25, 1152),   // 1056 and 1152
            (29, 2064),   // image labels, 2056
            (30, 2912),   // text labels, 2904
        ] {
            let at = table + 32 * index;
            image[at..at + 2].copy_from_slice(&size.to_le_bytes());
        }
    }
    // Extend mimalloc's natural alignment for power-of-two blocks to 16 KiB.
    // Its aligned allocation path, both page layouts and capacity accounting
    // use the same limit. The padding fits in the page's existing remainder.
    // Studio's replication arenas then take 16 KiB each instead of 32 KiB.
    for at in limits {
        image[at..at + 4].copy_from_slice(&16384u32.to_le_bytes());
    }
    // mi_bin, 9..=8192 words. Find the usual index, then check the
    // actual bounds in the size table. Some callers keep r8-r11 live.
    let mut bin: [u8; 48] = [
        0x8d, word, 0xff, // lea edx, [word count - 1]
        0x0f, 0xbd, 0xca, // bsr ecx, edx
        0x89, 0xd0, // mov eax, edx
        0x83, 0xe9, 2, // sub ecx, 2
        0xd3, 0xe8, // shr eax, cl
        0x8d, 0x44, 0x88, 1, // lea eax, [rax+rcx*4+1] (eax is 4..7)
        0xc1, 0xe2, 3, // shl edx, 3 (start of last word)
        0xc1, 0xe0, 5, // shl eax, 5
        0x48, 0x8d, 0x0d, 0, 0, 0, 0, // lea rcx, [rip+queues]
        0x48, 0x01, 0xc1, // add rcx, rax
        0xc1, 0xe8, 5, // shr eax, 5
        0x3b, 0x51, 0xe0, // cmp edx, [rcx-32]
        0x83, 0xd8, 0, // sbb eax, 0
        0x3b, 0x11, // cmp edx, [rcx]
        0x83, 0xd8, 0xff, // sbb eax, -1
        0xc3, // ret
    ];
    bin[26..30].copy_from_slice(&table.wrapping_sub(next).to_le_bytes());
    image[at..at + bin.len()].copy_from_slice(&bin);
    Some(())
}

fn generated(out: Option<&Path>, path: String, data: &[u8]) -> Result<BundleFile> {
    if let Some(dir) = out {
        write_bundle_file(&dir.join(&path), data)?;
    }
    Ok(BundleFile {
        path,
        bytes: data.len() as u64,
        sha256: sha256(data),
    })
}

fn is_safe_rel_path(path: &str) -> bool {
    !path.contains(['\\', ':', '\0'])
        && path
            .split('/')
            .all(|c| !c.is_empty() && !c.ends_with(['.', ' ']))
}

fn read_manifest<T: serde::de::DeserializeOwned>(dir: &Path) -> Result<ManifestView<T>> {
    let view: ManifestView<T> = serde_json::from_slice(
        &fs::read(dir.join(MANIFEST)).with_context(|| dir.display().to_string())?,
    )?;
    ensure!(view.schema == SCHEMA, "manifest schema {}", view.schema);
    let (bundle, stub) = (&view.bundle, view.stub.as_ref());
    ensure!(
        bundle.iter().all(|f| is_safe_rel_path(&f.path))
            && bundle.windows(2).all(|w| w[0].path < w[1].path),
        "invalid bundle path or order"
    );
    let path = bundle
        .iter()
        .find(|f| f.path.eq_ignore_ascii_case("WebView2Loader.dll"));
    ensure!(
        path.map(|f| &f.path) == stub.map(|s| &s.path)
            && stub.is_none_or(|s| matches!(s.provider.as_str(), "generated" | "renium-backend"))
            && view.launchable == stub.is_some_and(|s| s.provider == "renium-backend"),
        "inconsistent loader in manifest"
    );
    Ok(view)
}

#[cfg(windows)]
fn same_file_inode(a: &Path, b: &Path) -> bool {
    use std::os::windows::io::AsRawHandle;
    #[repr(C)]
    #[derive(Default)]
    struct Info {
        a: u32,
        c: [u32; 2],
        ac: [u32; 2],
        w: [u32; 2],
        vol: u32,
        sh: u32,
        sl: u32,
        l: u32,
        ih: u32,
        il: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(h: *mut core::ffi::c_void, i: *mut Info) -> i32;
    }
    let id = |p: &Path| -> Option<(u32, u32, u32)> {
        let f = fs::File::open(p).ok()?;
        let mut info = Info::default();
        if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0 {
            return None;
        }
        Some((info.vol, info.ih, info.il))
    };
    matches!((id(a), id(b)), (Some(x), Some(y)) if x == y)
}

#[cfg(unix)]
fn same_file_inode(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    matches!((a.metadata(), b.metadata()), (Ok(a), Ok(b)) if (a.dev(), a.ino()) == (b.dev(), b.ino()))
}

/// Check that `dir` holds exactly the manifest's bundle, byte for byte.
fn verify(dir: &Path, trace: &Trace) -> Result<ManifestView> {
    let view: ManifestView = read_manifest(dir)?;
    ensure!(
        dir.file_name().and_then(|n| n.to_str()) == Some(&view.version),
        "bundle directory is not named {}",
        view.version
    );
    let host = map(&dir.join(EXE))?;
    ensure!(pe::version(&host)? == view.version, "host version mismatch");
    let (files, rules) = rayon::join(
        || check_prepared(dir, &view, None, true, trace),
        || verify_rules(&host, &view),
    );
    files?;
    rules?;
    trace.mark("rules");
    Ok(view)
}

fn verify_rules<T>(host: &[u8], view: &ManifestView<T>) -> Result<()> {
    // The bridge trusts these RVAs, so they must be what this host yields. Rule text is
    // audit only.
    let (mut luau, mut render, mut auth, mut net, mut widgets) = luau::derive(host)?;
    luau.rules.clone_from(&view.luau.rules);
    render.rules.clone_from(&view.render.rules);
    render
        .headless
        .rules
        .clone_from(&view.render.headless.rules);
    auth.rules.clone_from(&view.auth.rules);
    net.rules.clone_from(&view.net.rules);
    widgets.rules.clone_from(&view.widgets.rules);
    ensure!(
        luau == view.luau
            && render == view.render
            && auth == view.auth
            && net == view.net
            && widgets == view.widgets,
        "manifest luau, render, auth, net or widgets rules differ from the host's derivation"
    );
    Ok(())
}

fn verify_files(dir: &Path, bundle: &[BundleFile]) -> Result<()> {
    let mut order: Vec<usize> = (0..bundle.len())
        .filter(|&i| bundle[i].path != EXE)
        .collect();
    order.sort_unstable_by_key(|&i| std::cmp::Reverse(bundle[i].bytes));
    order
        .into_par_iter()
        .map_init(
            || vec![0u8; 128 << 10],
            |buf, i| {
                let f = &bundle[i];
                let hash = hash_file(&dir.join(&f.path), f.bytes, None, buf)
                    .with_context(|| f.path.clone())?;
                ensure!(hash == f.sha256, "{} digest mismatch", f.path);
                Ok(())
            },
        )
        .collect::<Result<()>>()
}

fn verify_stub(dir: &Path, stub: Option<&Stub>) -> Result<()> {
    if let Some(stub) = stub {
        let exports: Vec<String> = pe::exports(&fs::read(dir.join(&stub.path))?)?
            .into_iter()
            .map(|e| e.0)
            .collect();
        ensure!(exports == stub.exports, "stub exports differ from manifest");
        ensure!(
            stub.required.iter().all(|r| exports.contains(r)),
            "stub misses required imports"
        );
    }
    Ok(())
}

/// Check that all staged or installed files are there, writing the manifest only for a new bundle.
/// `read` them unless their digests were taken as this run made them.
fn check_prepared<C, P, F>(
    dir: &Path,
    manifest: &Manifest<C, P, F>,
    manifest_json: Option<&[u8]>,
    read: bool,
    trace: &Trace,
) -> Result<()> {
    let bundle = &manifest.bundle;
    let stub = manifest.stub.as_ref();
    let host_entry = bundle
        .iter()
        .find(|f| f.path == EXE)
        .filter(|f| f.sha256 == manifest.exe_sha256)
        .context("host digest mismatch")?;
    let exe_path = dir.join(EXE);
    let (host_res, (walk_and_write, files_res)) = std::thread::scope(|s| {
        let host_thread = read.then(|| s.spawn(|| hash_exe_read(&exe_path)));
        let rest = rayon::join(
            || -> Result<Vec<(String, u64)>> {
                let present = walk_raw(dir)?;
                if let Some(json) = manifest_json {
                    write_bundle_file(&dir.join(MANIFEST), json)?;
                }
                Ok(present)
            },
            || {
                if read {
                    verify_files(dir, bundle)?;
                }
                verify_stub(dir, stub)
            },
        );
        (host_thread.map(|t| t.join().unwrap()), rest)
    });
    let present = walk_and_write?;
    let alias = |p: &str| {
        manifest_json.is_none()
            && matches!(p, HOST_ALIAS | OLD_ALIAS)
            && same_file_inode(&exe_path, &dir.join(p))
    };
    let expected = bundle.iter().map(|f| (f.path.as_str(), f.bytes));
    ensure!(
        present
            .iter()
            .map(|(p, bytes)| (p.as_str(), *bytes))
            .filter(|&(p, _)| p != MANIFEST && !alias(p))
            .eq(expected),
        "bundle file set differs from the manifest"
    );
    files_res?;
    if let Some(host) = host_res {
        let (host_len, host_hash) = host?;
        ensure!(
            host_len == host_entry.bytes,
            "{EXE}: size changed during preparation"
        );
        ensure!(host_hash == host_entry.sha256, "{EXE} digest mismatch");
    }
    trace.mark("verify");
    Ok(())
}

fn link_or_copy(src: &Path, dst: &Path) -> Result<()> {
    if fs::hard_link(src, dst).is_err() {
        // Another disk, or one that knows no links.
        once_free(|| fs::copy(src, dst))?;
    }
    Ok(())
}

fn reusable_base(
    base: &Path,
    backend: Option<&[u8]>,
    host: &[u8],
    version: &str,
    trace: &Trace,
) -> Result<Option<ManifestView<serde_json::Value>>> {
    let manifest: ManifestView<serde_json::Value> = read_manifest(base)?;
    ensure!(
        manifest.version == version,
        "base bundle version {} does not match host {version}",
        manifest.version
    );
    ensure!(
        backend.is_none() || manifest.stub.is_some(),
        "no imported WebView2 loader"
    );
    ensure!(
        manifest
            .bundle
            .iter()
            .any(|f| f.path.ends_with("/SelectDragger.rbxm")),
        "base bundle predates the Edit tools, prepare again without --base"
    );
    #[cfg(feature = "desktop")]
    ensure!(
        manifest.bundle.iter().any(|f| f.path == ui_spec::FILE) || standalone(),
        "base bundle predates {}",
        ui_spec::FILE
    );
    let (hash, rules) = rayon::join(|| sha256(host), || verify_rules(host, &manifest));
    ensure!(
        hash == manifest.exe_sha256,
        "base bundle was prepared from a different host executable"
    );
    rules?;
    trace.mark("verify base host");
    // A 5.1.0 base lacks the Assistant guides and has older generated settings.
    // Prepare from the original Studio, leaving the old copy intact.
    let current = manifest.bundle.iter().any(|f| f.path == SKILLS);
    Ok(current.then_some(manifest))
}

fn prepare_from_base(
    root: &Path,
    staging: &Path,
    base: &Path,
    backend: Option<&[u8]>,
    mut manifest: ManifestView<serde_json::Value>,
    trace: &Trace,
) -> Result<(usize, u64, usize, usize)> {
    // Written anew: the base may be older than these switches.
    manifest.bundle.retain(|f| f.path != FLAGS);
    let stub_path = manifest.stub.as_ref().map(|s| s.path.as_str());
    let mut dirs = BTreeSet::new();
    for f in &manifest.bundle {
        if let Some((parent, _)) = f.path.rsplit_once('/') {
            dirs.insert(parent);
        }
    }
    for dir in dirs {
        fs::create_dir_all(staging.join(dir)).with_context(|| dir.to_owned())?;
    }

    let (link_res, stub_res) = std::thread::scope(|s| {
        let bundle = &manifest.bundle;
        let link_t = s.spawn(move || -> Result<()> {
            bundle.par_iter().try_for_each(|f| -> Result<()> {
                if Some(f.path.as_str()) == stub_path {
                    return Ok(());
                }
                let src = base.join(&f.path);
                let meta = fs::symlink_metadata(&src).with_context(|| f.path.clone())?;
                ensure!(
                    !meta.file_type().is_symlink() && meta.is_file(),
                    "base bundle entry is not a regular file: {}",
                    f.path
                );
                ensure!(
                    meta.len() == f.bytes,
                    "base bundle size mismatch: {}",
                    f.path
                );
                if f.path != ALLOCATOR {
                    link_or_copy(&src, &staging.join(&f.path)).with_context(|| f.path.clone())?;
                }
                Ok(())
            })
        });
        let stub_t = manifest.stub.as_ref().map(|stub| {
            s.spawn(move || loader(Some(staging), stub.path.clone(), &stub.required, backend))
        });
        (link_t.join().unwrap(), stub_t.map(|t| t.join().unwrap()))
    });
    link_res?;
    allocator(base, Some(staging), &mut manifest.bundle)?;
    trace.mark("hard-link base");
    if let (Some(stub), Some(res)) = (&mut manifest.stub, stub_res) {
        let (bf, provider, exports) = res?;
        stub.provider = provider;
        stub.exports = exports;
        let slot = manifest
            .bundle
            .binary_search_by(|f| f.path.cmp(&bf.path))
            .ok()
            .context("missing loader")?;
        manifest.bundle[slot] = bf;
    }
    let flags = write_flags(&studio_settings(root), Some(staging))?;
    let slot = manifest.bundle.partition_point(|f| f.path < flags.path);
    manifest.bundle.insert(slot, flags);
    manifest.launchable = manifest
        .stub
        .as_ref()
        .is_some_and(|s| s.provider == "renium-backend");
    let json = serde_json::to_vec(&manifest)?;
    check_prepared(staging, &manifest, Some(&json), true, trace)?;

    let bytes: u64 = manifest.bundle.iter().map(|f| f.bytes).sum();
    let stripped = manifest.files.as_array().map_or(0, |files| {
        files
            .iter()
            .filter(|f| f.get("decision").and_then(|d| d.as_str()) == Some("STRIP"))
            .count()
    });
    Ok((
        manifest.bundle.len(),
        bytes,
        stripped,
        manifest.stub.iter().count(),
    ))
}

fn prepare(
    root: &Path,
    requested: &Path,
    backend: Option<&Path>,
    base: Option<&Path>,
    instead_of: Option<&Path>,
    link: bool,
    trace: &Trace,
) -> Result<()> {
    let root = fs::canonicalize(root)?;
    if link {
        ensure_linkable_source(&root)?;
    }
    let backend = backend
        .map(|p| fs::read(p).with_context(|| p.display().to_string()))
        .transpose()?;
    let name = requested
        .file_name()
        .and_then(|n| n.to_str())
        .context("output needs a final directory name")?;
    let host = map(&root.join(EXE))?;
    let version = pe::version(&host)?;
    ensure!(
        name == version,
        "output directory must be named {version}, the release FileVersion"
    );
    let parent = requested.parent().filter(|p| !p.as_os_str().is_empty());
    let parent = parent.unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let parent = fs::canonicalize(parent)?;
    ensure!(
        !parent.starts_with(&root),
        "output must be outside the release directory"
    );
    let out = parent.join(name);
    let base = base
        .map(|p| fs::canonicalize(p).with_context(|| p.display().to_string()))
        .transpose()?;
    if let Some(base) = &base {
        ensure!(
            !out.starts_with(base) && !base.starts_with(&out),
            "output must be separate from base bundle"
        );
    }
    if out.exists() {
        drop(host);
        let root_exe = root.join(EXE);
        let (view, host_res) = std::thread::scope(|s| {
            let host_t = s.spawn(|| hash_exe_read(&root_exe));
            let view = verify(&out, trace).with_context(|| {
                format!(
                    "{} exists and is not a verified bundle; remove it to prepare again",
                    requested.display()
                )
            });
            (view, host_t.join().unwrap())
        });
        let view = view?;
        let (_, host) = host_res?;
        ensure!(
            host == view.exe_sha256,
            "{} was prepared from a different host executable",
            requested.display()
        );
        let loader = view.stub.as_ref().and_then(|s| {
            let file = view.bundle.iter().find(|f| f.path == s.path)?;
            Some((s.provider.as_str(), file.sha256.as_str()))
        });
        let wanted = backend.as_deref().map(sha256);
        let matches = match (loader, &wanted) {
            (Some(("renium-backend", have)), Some(want)) => have == want,
            (Some((provider, _)), None) => provider != "renium-backend",
            (None, _) => backend.is_none(),
            _ => false,
        };
        ensure!(
            matches,
            "{} holds a different WebView2 loader; remove it to prepare again",
            requested.display()
        );
        #[cfg(feature = "desktop")]
        ensure!(
            view.bundle.iter().any(|f| f.path == ui_spec::FILE) || standalone(),
            "{} predates {}; remove it to prepare again",
            requested.display(),
            ui_spec::FILE
        );
        println!("{} already prepared and verified", requested.display());
        return Ok(());
    }
    let staging = parent.join(format!("{name}.partial"));
    ensure!(
        !staging.exists(),
        "stale staging directory {}; remove it",
        requested
            .with_file_name(format!("{name}.partial"))
            .display()
    );
    fs::create_dir(&staging)?;
    let result = (|| -> Result<(usize, u64, usize, usize)> {
        let b = backend.as_deref();
        if let Some(base) = &base
            && let Some(manifest) = reusable_base(base, b, &host, &version, trace)?
        {
            drop(host);
            return prepare_from_base(&root, &staging, base, b, manifest, trace);
        }
        let manifest = plan(
            &root,
            Some(&staging),
            b,
            Some(host),
            link,
            instead_of,
            trace,
        )?;
        ensure!(
            manifest.version == version,
            "host changed during preparation"
        );
        let json = serde_json::to_vec(&manifest)?;
        check_prepared(&staging, &manifest, Some(&json), false, trace)?;
        let bytes: u64 = manifest.bundle.iter().map(|f| f.bytes).sum();
        let stripped = manifest
            .files
            .iter()
            .filter(|f| f.decision == Strip)
            .count();
        Ok((
            manifest.bundle.len(),
            bytes,
            stripped,
            manifest.stub.iter().count(),
        ))
    })();
    let (count, bytes, stripped, stubbed) = result
        .and_then(|summary| {
            // The name the engine runs under; the shell and renium-headless make it if it is missing.
            let _ = fs::hard_link(staging.join(EXE), staging.join(HOST_ALIAS));
            once_free(|| fs::rename(&staging, &out)).with_context(|| out.display().to_string())?;
            Ok(summary)
        })
        .inspect_err(|_| {
            // Only the staging directory this run created is removed.
            let _ = once_free(|| fs::remove_dir_all(&staging));
        })?;
    println!(
        "prepared {count} files, {bytes} bytes, {stripped} stripped, {stubbed} stubbed -> {}",
        requested.display()
    );
    Ok(())
}

/// Progress for the program that started this one; without it there is nobody to work for.
#[cfg(feature = "desktop")]
fn say(line: std::fmt::Arguments<'_>) {
    if writeln!(io::stdout(), "{line}").is_err() {
        std::process::exit(1);
    }
}

#[cfg(feature = "desktop")]
fn progress(done: u64, total: u64, waits: bool) {
    let waits = if waits { " waits" } else { "" };
    say(format_args!("{} {}{waits}", done >> 20, total >> 20));
}

#[cfg(feature = "desktop")]
fn fetch(dir: &Path, have: Option<&str>, only: Option<[&str; 2]>) -> Result<()> {
    let offer = match only {
        Some([folder, version]) => renium_fetch::Offer {
            folder: folder.into(),
            version: version.into(),
        },
        None => renium_fetch::newest()?,
    };
    if have != Some(&offer.version) {
        renium_fetch::fetch(dir, &offer, &progress)?;
    }
    say(format_args!("{} {}", offer.folder, offer.version));
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        #[cfg(feature = "desktop")]
        if renium_fetch::offline(&e) {
            eprintln!("{e:#}");
            std::process::exit(3);
        }
        eprintln!("Error: {e:?}");
        std::process::exit(match () {
            #[cfg(feature = "desktop")]
            () if renium_fetch::full(&e) => 4,
            () => 1,
        });
    }
}

fn run() -> Result<()> {
    let mut args: Vec<PathBuf> = env::args_os().skip(1).map(PathBuf::from).collect();
    let trace = Trace::new(args.first().is_some_and(|a| a == "--trace"));
    if trace.0.is_some() {
        trace.mark(concat!("built for ", include_str!("../../../studio.txt")).trim_end());
        args.remove(0);
    }
    let arg = |i: usize| args.get(i).map(PathBuf::as_path);
    match (args.first().and_then(|a| a.to_str()), args.len()) {
        (Some("inspect"), 2) => {
            let manifest = plan(arg(1).unwrap(), None, None, None, false, None, &trace)?;
            let mut out = io::BufWriter::new(io::stdout().lock());
            serde_json::to_writer(&mut out, &manifest)?;
            out.flush()?;
            trace.mark("write");
        }
        // For the next version of this program: see known.rs.
        (Some("known"), n) if n >= 2 => {
            let (older, more): (Vec<_>, Vec<_>) =
                (args[2..].iter()).partition(|a| Path::new(a).join(EXE).exists());
            let maps = older.iter().map(|dir| map(&Path::new(dir).join(EXE)));
            let maps = maps.collect::<Result<Vec<_>>>()?;
            let older: Vec<&[u8]> = maps.iter().map(|m| &m[..]).collect();
            let more: Vec<String> = more.iter().map(|a| a.to_string_lossy().into()).collect();
            let table = luau::known(&map(&arg(1).unwrap().join(EXE))?, &older, &more)?;
            io::stdout().lock().write_all(&table)?;
        }
        (Some("prepare"), n) if n >= 3 => {
            let (mut backend, mut base, mut instead_of) = (None, None, None);
            let (mut link, mut i) = (false, 3);
            while i < n {
                match (args[i].to_str(), arg(i + 1)) {
                    (Some("--link"), _) if !link => {
                        link = true;
                        i += 1;
                    }
                    (Some("--backend"), Some(p)) if backend.is_none() => {
                        backend = Some(p);
                        i += 2;
                    }
                    (Some("--base"), Some(p)) if base.is_none() => {
                        base = Some(p);
                        i += 2;
                    }
                    (Some("--instead-of"), Some(p)) if base.is_none() => {
                        instead_of = Some(p);
                        i += 2;
                    }
                    _ => bail!(USAGE),
                }
            }
            let (src, dst) = (arg(1).unwrap(), arg(2).unwrap());
            prepare(src, dst, backend, base, instead_of, link, &trace)?;
        }
        (Some("verify"), 2) => {
            let dir = fs::canonicalize(arg(1).unwrap())?;
            let view = verify(&dir, &trace)?;
            println!(
                "verified {} {} files and {} derived rules against manifest",
                view.version,
                view.bundle.len(),
                view.luau.rules.len()
                    + view.render.rules.len()
                    + view.auth.rules.len()
                    + view.net.rules.len()
                    + view.widgets.rules.len()
            );
        }
        #[cfg(feature = "desktop")]
        (Some("fetch"), 2..) => {
            let text = |i: usize| args.get(i).and_then(|a| a.to_str());
            match [text(2), text(3), text(4)] {
                [None, ..] => fetch(&args[1], None, None)?,
                [Some("--have"), have @ Some(_), None] => fetch(&args[1], have, None)?,
                [Some("--only"), Some(folder), Some(version)] => {
                    fetch(&args[1], None, Some([folder, version]))?;
                }
                _ => bail!(USAGE),
            }
        }
        #[cfg(feature = "desktop")]
        (Some("settings"), 2) => renium_fetch::settings(&args[1])?,
        #[cfg(feature = "desktop")]
        (Some("update"), 4) => {
            let studio = args[3].to_string_lossy();
            let build = renium_fetch::update(&args[1], &args[2], &studio, &progress)?;
            if let Some(build) = build {
                say(format_args!("{build}"));
            }
        }
        // Somebody took it for Renium: the two lie side by side.
        #[cfg(feature = "desktop")]
        (None, _) => {
            let shell = env::current_exe()?.with_file_name("renium-shell.exe");
            if std::process::Command::new(shell).spawn().is_err() {
                bail!(USAGE);
            }
        }
        _ => bail!(USAGE),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_by_package_not_extension() {
        for path in [
            "BuiltInPlugins/signed/Toolbox.rbxm",
            "BuiltInStandalonePlugins/Ribbon.rbxm",
            "StudioFonts/a.ttf",
            "StudioFonts/SourceSansPro-It.ttf",
            "WebView2RuntimeInstaller/setup.exe",
            "StudioMCP.exe",
            "RobloxStudioInstaller.exe",
            "SystemMenu.xml",
            "StartPageSystemMenu.xml",
            ".crdownload",
            "content/api_docs/en-us.json",
            "shaders/shaders_vulkan_desktop.pack",
            "shaders/shaders_d3d10.pack",
        ] {
            assert_eq!(policy(path).0, Strip, "{path}");
        }
        assert_eq!(policy("WEBVIEW2LOADER.DLL").0, Stub);
        for path in [
            "ExtraContent/models/ServerCoreScripts.rbxm",
            "BuiltInPlugins/Optimized_Embedded_Signature/ViewSelector.rbxm",
            "shaders/shaders_d3d11.pack",
            "content/avatar/character.rbxm",
            "StudioContent/x.png",
            "Qt5Network.dll",
            "Qt5PrintSupport.dll",
            "StudioFonts/SourceSansPro-Regular.ttf",
            "StudioFonts/SourceSansPro-Bold.ttf",
            "StudioFonts/SourceSansPro-Semibold.ttf",
            "Qt5Widgets.dll",
            "QtitanDocking.dll",
            "Plugins/Qt5/platforms/qwindows.dll",
        ] {
            assert_eq!(policy(path).0, Keep, "{path}");
        }
    }

    #[test]
    fn malformed_host_cannot_produce_a_plan() {
        assert!(pe::inspect(b"MZ").is_err());
        assert!(pe::dependencies(b"MZ").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn closure_keeps_imported_modules_and_stubs_the_loader() {
        let dir = env::temp_dir().join(format!("renium-closure-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // The test binary imports KERNEL32.dll. An import-free image stands in for it.
        let names = ["CompareBrowserVersions".to_string()];
        let image = stub::build(&names).unwrap();
        fs::write(dir.join("kernel32.dll"), &image).unwrap();
        let paths = [
            "BuiltInPlugins/a.rbxm",
            "WebView2Loader.dll",
            "kernel32.dll",
        ];
        let mut entries: Vec<Entry> = paths
            .into_iter()
            .map(|p| {
                let (decision, reason) = policy(p);
                Entry {
                    path: p.into(),
                    bytes: 0,
                    decision,
                    reason,
                }
            })
            .collect();
        let host = fs::read(env::current_exe().unwrap()).unwrap();
        let (closure, required) = load_closure(&dir, &mut entries, &host).unwrap();
        assert_eq!(entries[0].decision, Strip);
        assert_eq!(entries[1].decision, Strip, "unimported loader is stripped");
        assert_eq!(
            (entries[2].decision, entries[2].reason),
            (Keep, "load-time import")
        );
        assert_eq!(closure.bundled.keys().collect::<Vec<_>>(), ["kernel32.dll"]);
        assert!(!closure.system.is_empty() && required.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hash_file_detects_exact_grew_and_shrank_sizes() {
        let dir = env::temp_dir().join(format!("renium-hash-size-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("sample.bin");
        let mut buf = vec![0u8; 16];
        for len in [0usize, 5, 16, 17, 32] {
            let data: Vec<u8> = (0..len).map(|i| (i * 31) as u8).collect();
            fs::write(&src, &data).unwrap();
            let got = hash_file(&src, len as u64, None, &mut buf).unwrap();
            assert_eq!(got, sha256(&data));
            assert!(hash_file(&src, len as u64 + 1, None, &mut buf).is_err());
            if len > 0 {
                assert!(hash_file(&src, len as u64 - 1, None, &mut buf).is_err());
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn verify_rejects_path_traversal_in_manifest() {
        assert!(is_safe_rel_path("a/b/c.lua"));
        assert!(is_safe_rel_path("RobloxStudioBeta.exe"));
        assert!(!is_safe_rel_path("../outside.dll"));
        assert!(!is_safe_rel_path("a/../b.dll"));
        assert!(!is_safe_rel_path(r"a\b.dll"));
        assert!(!is_safe_rel_path("/abs/path"));
        assert!(!is_safe_rel_path(""));
        assert!(!is_safe_rel_path("a/file:stream"));
        assert!(!is_safe_rel_path("a/./b"));
        assert!(!is_safe_rel_path("a//b"));
    }

    #[test]
    fn link_mode_hardlinks_kept_files_and_refuses_roblox_versions() {
        assert!(
            ensure_linkable_source(Path::new(r"C:\Users\u\AppData\Local\Roblox\Versions\v1"))
                .is_err()
        );
        assert!(ensure_linkable_source(Path::new(r"C:\spec\Versions\version-1")).is_ok());
        let root = env::temp_dir().join(format!("renium-link-{}", std::process::id()));
        let (src, out) = (root.join("src"), root.join("out"));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(src.join("content")).unwrap();
        fs::create_dir_all(&out).unwrap();
        fs::write(src.join(EXE), b"host").unwrap();
        fs::write(src.join("content/a.bin"), b"kept").unwrap();
        fs::write(src.join("SystemMenu.xml"), b"strip").unwrap();
        let entries = walk(&src).unwrap();
        let exe_idx = entries.iter().position(|e| e.path == EXE).unwrap();
        let hashes = copy_and_hash_all(&src, &out, &entries, exe_idx, true).unwrap();
        assert_eq!(hashes.len(), 3);
        assert!(!out.join("SystemMenu.xml").exists());
        fs::write(out.join("content/a.bin"), b"same").unwrap();
        assert_eq!(fs::read(src.join("content/a.bin")).unwrap(), b"same");
        fs::remove_dir_all(&out).unwrap();
        assert_eq!(fs::read(src.join("content/a.bin")).unwrap(), b"same");
        fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn open_waits_for_a_file_somebody_holds_for_a_moment() {
        use std::os::windows::fs::OpenOptionsExt;
        let path = env::temp_dir().join(format!("renium-held-{}", std::process::id()));
        fs::write(&path, b"held").unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        let free = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            drop(held);
        });
        assert_eq!(&map(&path).unwrap()[..], b"held");
        free.join().unwrap();
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn host_alias_inode_check_accepts_hardlink_and_rejects_copy() {
        let dir = env::temp_dir().join(format!("renium-alias-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join(EXE);
        let alias = dir.join(HOST_ALIAS);
        fs::write(&exe, b"host-binary").unwrap();
        fs::hard_link(&exe, &alias).unwrap();
        assert!(same_file_inode(&exe, &alias));

        fs::remove_file(&alias).unwrap();
        fs::write(&alias, b"host-binary").unwrap();
        assert!(!same_file_inode(&exe, &alias));
        fs::remove_dir_all(&dir).unwrap();
    }
}
