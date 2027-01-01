//! Discover and prepare local copies of Roblox Studio on Windows.
use crate::copies::*;
pub use crate::copies::{in_use, newest_ready, sharing_violation, unfit, version_number, versions};
use anyhow::{Context, Result, bail, ensure};
use std::{
    env,
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows::{
    Win32::System::Registry::{
        HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegGetValueW,
        RegSetKeyValueW,
    },
    core::{HSTRING, PCWSTR},
};

const PREP_EXE: &str = "renium-prep.exe";
const MARKER_SUFFIX: &str = ".renium-followed";
/// In a copy whose engine has opened a place.
const WORKED: &str = ".renium-worked";
const LOCK_NAME: &str = ".renium-follow.lock";
/// A copy in the making, and the one it replaces, with the time behind it.
const NEXT: &str = "next-";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const BELOW_NORMAL: u32 = 0x4000;
const LOCKFILE_EXCLUSIVE_LOCK: u32 = 2;

pub struct Prepare {
    pub installed_dir: PathBuf,
    pub version: String,
    pub parent: PathBuf,
    pub prep: PathBuf,
    pub backend: PathBuf,
    /// The bundle of this version is damaged: replace it, however complete it looks.
    pub again: bool,
    /// We fetched this Studio, nobody else changes it: its files need no second place on the disk.
    pub link: bool,
    /// The person works meanwhile.
    pub low: bool,
    /// The copy that Roblox refuses. The new one takes from it what `renium-prep` does not
    /// recognize in the newer Studio; without this it is made whole or not at all.
    pub instead_of: Option<PathBuf>,
}

/// The disk is full: another Studio version would not help.
#[derive(Debug)]
pub struct NoRoom(pub PathBuf);

impl std::fmt::Display for NoRoom {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&own!(
            "The disk is full. Rodium needs about 3 GB for Roblox Studio in {folder}. Make room and try again.",
            folder = self.0.display()
        ))
    }
}

impl std::error::Error for NoRoom {}

/// This Renium can make no copy of the Studio `version`, so the next start need not try.
pub fn refuse(parent: &Path, version: &str) -> Result<()> {
    let dir = parent.join(version);
    fs::create_dir_all(&dir)?;
    fs::copy(own_backend().context(BACKEND_DLL)?, dir.join(BRIDGE))?;
    fs::write(parent.join(format!(".{version}{MARKER_SUFFIX}")), version)?;
    mark_unfit(&dir)
}

pub fn mark_unfit(bundle: &Path) -> Result<()> {
    fs::write(bundle.join(UNFIT), "").context("writing into our copy of Roblox Studio")
}

/// Whether the copy lacks something of its Studio that this Renium does not know.
pub fn incomplete(bundle: &Path) -> bool {
    read_bundle_head(bundle).is_some_and(|head| !head.missing.is_empty())
}

/// The engine of `bundle` has opened a place: the older copies may go.
pub fn worked(bundle: &Path) {
    if let (Some(parent), Some(version)) = (bundle.parent(), bundle.file_name())
        && let Some(version) = version.to_str().filter(|v| is_release_version(v))
    {
        let _ = fs::write(bundle.join(WORKED), "");
        let _ = fs::remove_file(bundle.join(UNFIT));
        sweep_followed(parent, version);
        tidy(parent);
    }
}

/// The engine of `bundle` ended before it opened a place. The copy to go on with: a newer one when
/// there is one, else the older one that was kept until this one works.
pub fn other(bundle: &Path) -> Option<PathBuf> {
    let (parent, version) = (bundle.parent()?, bundle.file_name()?);
    let number = |v: &OsStr| version_number(&v.to_string_lossy());
    let other = newest_but(parent, version)?;
    if number(other.file_name()?) < number(version) {
        if bundle.join(WORKED).exists() {
            return None;
        }
        mark_unfit(bundle).ok()?;
    }
    Some(other)
}

/// Delete the Studios we fetched that are older than `keep`.
pub fn sweep_fetched(versions: &Path, keep: &str) {
    for entry in fs::read_dir(versions).into_iter().flatten().flatten() {
        if exe_version(&entry.path().join(EXE))
            .is_ok_and(|v| version_number(&v) < version_number(keep))
        {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

pub enum Decision {
    Keep,
    Switch(PathBuf),
    Prepare(Prepare),
}

pub fn decide(bundle: &Path, follow_versions: Option<&Path>) -> Decision {
    if follow_versions.is_none() && env::var_os("RENIUM_ISOLATE_DIR").is_some() {
        return Decision::Keep;
    }
    let Some(head) = read_bundle_head(bundle) else {
        return Decision::Keep;
    };
    if (follow_versions.is_none()
        && (head.mode.is_some()
            || exe_version(&bundle.join(EXE)).ok().as_deref() != Some(head.version.as_str())))
        || head.launchable == Some(false)
        || !is_release_version(&head.version)
    {
        return Decision::Keep;
    }
    let (installed_dir, version) = match installed(follow_versions) {
        Ok(v) => v,
        Err(err) => {
            log_fallback(bundle, &err);
            return Decision::Keep;
        }
    };
    let canonical = fs::canonicalize(bundle).unwrap_or_else(|_| bundle.to_path_buf());
    let Some(parent) = canonical.parent().map(Path::to_path_buf) else {
        return Decision::Keep;
    };
    if version == head.version {
        return Decision::Keep;
    }
    // Studio updates itself only when it is started; the copy at hand may be the newer one.
    if follow_versions.is_none() && version_number(&version) < version_number(&head.version) {
        return Decision::Keep;
    }
    let target = parent.join(&version);
    if unfit(&target) {
        return Decision::Keep;
    }
    let expected_backend = own_backend();
    if is_ready_bundle(&target, &version, expected_backend.as_deref()) {
        return Decision::Switch(target);
    }
    let (prep, backend) = match tools() {
        Ok(t) => t,
        Err(err) => {
            log_fallback(bundle, &err);
            return Decision::Keep;
        }
    };
    Decision::Prepare(Prepare {
        installed_dir,
        version,
        parent,
        prep,
        backend,
        again: false,
        link: false,
        low: false,
        instead_of: None,
    })
}

/// The Studio of this version that we fetched.
fn fetched(version: &OsStr) -> Option<PathBuf> {
    let versions = fs::read_dir(cache_dir().join("studio/Versions")).ok()?;
    let mut dirs = versions.flatten().map(|e| e.path());
    dirs.find(|dir| exe_version(&dir.join(EXE)).is_ok_and(|v| version == OsStr::new(&v)))
}

/// The job that builds a damaged `bundle` again, from the Studio we fetched for it or the installed one.
pub fn rebuild(bundle: &Path, follow_versions: Option<&Path>) -> Result<Prepare> {
    let fetched = bundle.file_name().and_then(fetched);
    let link = fetched.is_some();
    let (installed_dir, version) = match fetched {
        Some(dir) => (dir, bundle.file_name().unwrap().to_string_lossy().into()),
        None => installed(follow_versions)?,
    };
    let (prep, backend) = tools()?;
    let parent = std::path::absolute(bundle)?;
    Ok(Prepare {
        installed_dir,
        version,
        parent: parent.parent().context("bundle folder")?.to_path_buf(),
        prep,
        backend,
        again: true,
        link,
        low: false,
        instead_of: None,
    })
}

/// Studio as its own installer has it, and its version.
pub fn installed(follow_versions: Option<&Path>) -> Result<(PathBuf, String)> {
    let installed_dir = match follow_versions {
        Some(dir) => discover_from_dir(dir)?,
        None => discover_from_registry()?,
    };
    let version = exe_version(&installed_dir.join(EXE))?;
    ensure!(
        is_release_version(&version),
        "unexpected Studio version {version}"
    );
    Ok((installed_dir, version))
}

/// The two files beside this program that make a copy.
pub fn tools() -> Result<(PathBuf, PathBuf)> {
    let exe = env::current_exe().context("current_exe")?;
    let dir = exe.parent().context("program directory")?;
    let [prep, backend] = [PREP_EXE, BACKEND_DLL].map(|name| dir.join(name));
    for file in [&prep, &backend] {
        ensure!(
            file.is_file(),
            own!(
                "{file} is missing. Unpack the whole download of Rodium into a folder and start it there. If you did, a virus scanner may have taken the file away.",
                file = file.display()
            )
        );
    }
    Ok((prep, backend))
}

/// The copy is made beside the one it replaces, which stays until the new one is whole: whatever
/// breaks a preparation off, the PC too, leaves the person the engine they had. Nobody waits until
/// the 20,000 files of the old one are gone: `tidy` does that later.
pub fn prepare(job: &Prepare) -> Result<PathBuf> {
    let target = job.parent.join(&job.version);
    let _lock = lock(&job.parent.join(LOCK_NAME), true)?;
    if !job.again && is_ready_bundle(&target, &job.version, Some(&job.backend)) {
        eprintln!("follow: reusing {}", target.display());
        return Ok(target);
    }
    if let Some(e) = conflict(&target.join(BRIDGE)) {
        return Err(e).with_context(|| target.display().to_string());
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?;
    let next = job.parent.join(format!("{NEXT}{:x}", now.as_millis()));
    let (made, old) = (next.join(&job.version), next.join("old"));
    let retire = || match target.exists() {
        true => replace(&target, &old),
        false => Ok(()),
    };
    make(job, &made)
        .or_else(|e| {
            // There may be room for one copy, but not for two.
            if !e.is::<NoRoom>() {
                return Err(e);
            }
            retire()?;
            left(&job.parent).iter().for_each(|dir| remove(dir));
            make(job, &made)
        })
        .and_then(|()| retire())
        .and_then(|()| {
            replace(&made, &target).inspect_err(|_| {
                let _ = fs::rename(&old, &target);
            })
        })
        .inspect_err(|_| remove(&next))?;
    let marker = job.parent.join(format!(".{}{MARKER_SUFFIX}", job.version));
    let _ = fs::write(&marker, job.version.as_bytes());
    eprintln!(
        "follow: prepared {} from {}",
        target.display(),
        job.installed_dir.display()
    );
    Ok(target)
}

/// What preparations left in `parent`, also those of a Renium that replaced a copy first.
fn left(parent: &Path) -> Vec<PathBuf> {
    let old = |name: &str| {
        let version = name
            .strip_suffix(".partial")
            .or(name.strip_suffix(".stale"));
        name.starts_with(NEXT) || version.is_some_and(is_release_version)
    };
    let entries = fs::read_dir(parent).into_iter().flatten().flatten();
    let entries = entries.filter(|e| e.file_name().to_str().is_some_and(old));
    entries.map(|e| e.path()).collect()
}

/// Deletes the copies in `parent` that were replaced or never finished, unless one is being made.
/// Each has a name of its own, so a preparation that starts meanwhile is safe.
pub fn tidy(parent: &Path) {
    let Ok(held) = lock(&parent.join(LOCK_NAME), false) else {
        return;
    };
    let left = left(parent);
    drop(held);
    left.iter().for_each(|dir| remove(dir));
}

/// Rename the copy at `from`. A virus scanner can hold a file in it for a moment.
fn replace(from: &Path, to: &Path) -> Result<()> {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        match fs::rename(from, to) {
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32)) && Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(10));
            }
            done => return done.with_context(|| from.display().to_string()),
        }
    }
}

fn make(job: &Prepare, made: &Path) -> Result<()> {
    let mut command = Command::new(&job.prep);
    command
        .arg("prepare")
        .arg(&job.installed_dir)
        .arg(made)
        .arg("--backend")
        .arg(&job.backend)
        .args(job.link.then_some("--link"))
        .args((job.instead_of.iter()).flat_map(|b| [OsStr::new("--instead-of"), b.as_os_str()]))
        .env("RUST_BACKTRACE", "0")
        .creation_flags(CREATE_NO_WINDOW | if job.low { BELOW_NORMAL } else { 0 });
    let (status, error) = crate::setup_output(&mut command, |_| ())
        .with_context(|| format!("running {}", job.prep.display()))?;
    if status.code() == Some(4) {
        bail!(NoRoom(job.parent.clone()));
    }
    if !status.success() {
        let detail = error.trim();
        if detail.is_empty() {
            bail!("renium-prep exited {status}");
        }
        bail!("renium-prep exited {status}: {detail}");
    }
    ensure!(
        is_ready_bundle(made, &job.version, Some(&job.backend)),
        "prepared bundle {} is incomplete",
        made.display()
    );
    // Test the staged copy before the rename makes it visible to other starts.
    // A first sign-in cannot open a test place until the browser has finished.
    // Older launchers still need their original filename in an automatic update.
    let mut driver = job.prep.with_file_name("rodium.exe");
    if !driver.is_file() {
        driver.set_file_name("renium-headless.exe");
    }
    if (job.low || job.instead_of.is_some())
        && driver.is_file()
        && !env::args_os().any(|arg| arg == "--sign-in")
    {
        let status = Command::new(driver)
            .arg("--bundle")
            .arg(made)
            .arg("--try")
            .creation_flags(CREATE_NO_WINDOW | if job.low { BELOW_NORMAL } else { 0 })
            .status()?;
        ensure!(status.success(), "rodium --try: {status}");
    }
    Ok(())
}

/// Delete the copies in `parent` that nobody works with.
pub fn sweep(parent: &Path) {
    sweep_followed(parent, "4294967295");
}

/// Deletes `dir` and what in it can go. A file in use stays, also when only another copy of Studio
/// uses it, because copies of a Studio we fetched share their files.
pub fn remove(dir: &Path) {
    // First: whatever breaks this off, a copy that lacks files no longer counts as whole.
    let _ = fs::remove_file(dir.join(MANIFEST));
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            remove(&entry.path());
        } else {
            let _ = fs::remove_file(entry.path());
        }
    }
    let _ = fs::remove_dir(dir);
}

/// Remove older bundles that this mechanism itself prepared, never unmarked bundles or ones in use,
/// nor a newer one that waits for the next start.
fn sweep_followed(parent: &Path, keep_version: &str) {
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(ver) = marker_version(name) else {
            continue;
        };
        if version_number(ver) >= version_number(keep_version) || !is_safe_segment(ver) {
            continue;
        }
        let dir = parent.join(ver);
        if dir.exists() {
            if in_use(&dir.join(BRIDGE)) {
                continue;
            }
            remove(&dir);
        }
        if !dir.exists() {
            let _ = fs::remove_file(entry.path());
        }
    }
}

pub fn log_fallback(bundle: &Path, err: &anyhow::Error) {
    let msg = format!("{err:#}").replace(['\r', '\n'], " ");
    eprintln!("follow: keeping {} ({msg})", bundle.display());
}

fn marker_version(name: &str) -> Option<&str> {
    name.strip_prefix('.')?.strip_suffix(MARKER_SUFFIX)
}

/// Hold `path` as long as the file lives; `wait` for another Renium that holds it.
pub fn lock(path: &Path, wait: bool) -> Result<File> {
    #[repr(C)]
    #[derive(Default)]
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        event: *mut core::ffi::c_void,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LockFileEx(
            file: *mut core::ffi::c_void,
            flags: u32,
            reserved: u32,
            low: u32,
            high: u32,
            overlapped: *mut Overlapped,
        ) -> i32;
    }
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
        .with_context(|| format!("opening {}", path.display()))?;
    let mut ov = Overlapped::default();
    let ok = unsafe {
        LockFileEx(
            file.as_raw_handle(),
            LOCKFILE_EXCLUSIVE_LOCK | u32::from(!wait),
            0,
            1,
            0,
            &mut ov,
        )
    };
    ensure!(
        ok != 0,
        "locking {}: {}",
        path.display(),
        std::io::Error::last_os_error()
    );
    Ok(file)
}

fn is_safe_segment(s: &str) -> bool {
    !s.is_empty() && !s.contains(['/', '\\', ':']) && s != "." && s != ".."
}

/// Roblox's sign-in in the browser ends with a link that Studio takes and hands to the engine that
/// waits for it. Where no Studio is installed, the newest of our own in `versions` takes it.
pub fn take_links(versions: &Path) -> Result<()> {
    let command = r"roblox-studio-auth\shell\open\command";
    let taken = reg_sz(HKEY_CLASSES_ROOT, command, "")
        .is_some_and(|c| c.split('"').any(|part| Path::new(part).is_file()));
    let own = fs::read_dir(versions).into_iter().flatten().flatten();
    let own = own.filter_map(|e| {
        let exe = e.path().join(EXE);
        Some((version_number(&exe_version(&exe).ok()?), exe))
    });
    let Some((_, exe)) = own.max().filter(|_| !taken) else {
        return Ok(());
    };
    let command = format!(r"Software\Classes\{command}");
    let class = r"Software\Classes\roblox-studio-auth";
    for (key, name, text) in [
        (class, "", "URL: Roblox Protocol".into()),
        (class, "URL Protocol", String::new()),
        (&command, "", format!("\"{}\" %1", exe.display())),
    ] {
        let text = HSTRING::from(text);
        // SAFETY: an HSTRING ends with a NUL, which the length includes.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(key),
                &HSTRING::from(name),
                REG_SZ.0,
                Some(PCWSTR(text.as_ptr()).0.cast()),
                (text.len() as u32 + 1) * 2,
            )
        }
        .ok()
        .context("registering for Roblox's sign-in link")?;
    }
    Ok(())
}

fn reg_sz(root: HKEY, subkey: &str, name: &str) -> Option<String> {
    let subkey = HSTRING::from(subkey);
    let name = HSTRING::from(name);
    let mut bytes = 0u32;
    unsafe {
        RegGetValueW(
            root,
            &subkey,
            &name,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut bytes),
        )
    }
    .ok()
    .ok()?;
    if bytes < 2 {
        return None;
    }
    let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
    unsafe {
        RegGetValueW(
            root,
            &subkey,
            &name,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    }
    .ok()
    .ok()?;
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let text = String::from_utf16_lossy(&buf[..len]).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn discover_from_registry() -> Result<PathBuf> {
    const ENV_KEY: &str = r"Software\ROBLOX Corporation\Environments\roblox-studio";
    const CLASS_KEY: &str = r"Software\Classes\roblox-studio\shell\open\command";
    if let Some(exe) = reg_sz(HKEY_CURRENT_USER, ENV_KEY, "clientExe") {
        let exe = PathBuf::from(exe.trim_matches('"'));
        if exe
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|n| n.eq_ignore_ascii_case(EXE))
            && exe.is_file()
            && let Some(dir) = exe.parent()
        {
            return Ok(dir.to_path_buf());
        }
    }
    let ver = reg_sz(HKEY_CURRENT_USER, ENV_KEY, "version")
        .or_else(|| reg_sz(HKEY_CURRENT_USER, CLASS_KEY, "version"))
        .context("Studio version not found in registry")?;
    ensure!(is_safe_segment(&ver), "invalid registry version {ver}");
    let dir = crate::local_app_data()
        .context("LocalAppData unavailable")?
        .join("Roblox")
        .join("Versions")
        .join(&ver);
    ensure!(
        dir.join(EXE).is_file(),
        "missing {}",
        dir.join(EXE).display()
    );
    Ok(dir)
}

fn discover_from_dir(versions_dir: &Path) -> Result<PathBuf> {
    let pointer = versions_dir.join("version");
    if pointer.exists() {
        let name = fs::read_to_string(&pointer)
            .with_context(|| format!("reading {}", pointer.display()))?;
        let name = name.trim();
        ensure!(is_safe_segment(name), "invalid version pointer {name}");
        let dir = versions_dir.join(name);
        ensure!(
            dir.join(EXE).is_file(),
            "missing {}",
            dir.join(EXE).display()
        );
        return Ok(dir);
    }
    let mut matches = Vec::new();
    for entry in
        fs::read_dir(versions_dir).with_context(|| format!("reading {}", versions_dir.display()))?
    {
        let entry = entry?;
        let name = entry.file_name();
        if name.to_str().is_some_and(|n| n.starts_with("version-"))
            && entry.path().join(EXE).is_file()
        {
            matches.push(entry.path());
        }
    }
    ensure!(
        matches.len() == 1,
        "expected unique version-* directory in {}, found {}",
        versions_dir.display(),
        matches.len()
    );
    Ok(matches.pop().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preparation_that_fails_leaves_the_copy_it_was_to_replace() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("engine");
        let write = |name: &str| {
            let file = parent.join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, name).unwrap();
            file
        };
        let old = write("0.751.0.1/WebView2Loader.dll");
        write("0.751.0.1.partial/a/a.png");
        let held = write("0.751.0.1.partial/b/b.png");
        write("0.751.0.1.partial/c/c.png");
        write("next-1/0.751.0.1.partial/a.png");
        write("notes.partial/a.png");
        let mut share = OpenOptions::new();
        std::os::windows::fs::OpenOptionsExt::share_mode(share.read(true), 1);
        let holder = share.open(&held).unwrap();
        let job = Prepare {
            installed_dir: dir.path().into(),
            version: "0.751.0.1".into(),
            parent: parent.clone(),
            // It ends well and makes nothing.
            prep: env::var_os("ComSpec").unwrap().into(),
            backend: held.clone(),
            again: false,
            link: false,
            low: false,
            instead_of: None,
        };
        let folders = || {
            let mut names: Vec<_> = (fs::read_dir(&parent).unwrap().flatten())
                .filter(|e| e.path().is_dir())
                .map(|e| e.file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };
        assert!(prepare(&job).is_err());
        assert!(old.exists());
        let all = ["0.751.0.1", "0.751.0.1.partial", "next-1", "notes.partial"];
        assert_eq!(folders(), all);
        let making = lock(&parent.join(LOCK_NAME), true).unwrap();
        tidy(&parent);
        assert_eq!(folders(), all);
        drop(making);
        tidy(&parent);
        assert_eq!(
            folders(),
            ["0.751.0.1", "0.751.0.1.partial", "notes.partial"]
        );
        assert!(old.exists() && held.exists());
        drop(holder);
        tidy(&parent);
        assert_eq!(folders(), ["0.751.0.1", "notes.partial"]);
    }
}
