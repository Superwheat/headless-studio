//! The folder that `mac/headless/prepare.sh` made works without `/Applications`: it has a copy of
//! Studio that stays as it is. A newer release is prepared beside it after a successful open
//! (docs/updates.md), by the adapter that came along in `kit`. The sign-in in `home`
//! stays where it is.
use crate::mac_way;
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Roblox no longer accepts the copy of Studio.
pub const REFUSED: &str = "refused";
/// The copy's engine ended before it opened a place.
pub const FAILED: &str = "failed";
/// In a copy whose engine has opened a place.
const WORKED: &str = ".renium-worked";
/// In one that never did.
const UNFIT: &str = ".renium-unfit";
/// Leads to the copy in use, once there is another than the first.
const NOW: &str = "now";
/// Held by everybody who works with a copy.
const IN_USE: &str = ".in-use";

pub static PREPARING: Mutex<Option<String>> = Mutex::new(None);

fn build(kit: &Path) -> u32 {
    fs::read_to_string(kit.join("build.txt"))
        .ok()
        .and_then(|n| n.trim().parse().ok())
        .unwrap_or_default()
}

/// The number of this release, 0 for a program that somebody compiled.
pub fn number() -> u32 {
    let dir = program().unwrap_or_default();
    build(&dir).max(build(&copy(&dir).folder.join("kit")))
}

/// The folder with this program, also when a link in another one started it.
fn program() -> std::io::Result<PathBuf> {
    let exe = std::env::current_exe()?.canonicalize()?;
    Ok(exe.parent().unwrap_or(Path::new("/")).into())
}

/// Where the unpacked program installs itself. Sockets lie below it, whose paths have at most 103 letters.
fn root() -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    let root = home.join(".rodium");
    let old = home.join(".headless-studio");
    if !root.exists() && old.join("home").is_dir() {
        // Keep the sign-in, running engines and old archive shortcuts together.
        let _ = symlink(&old, &root);
        return Some(old);
    }
    Some(root)
}

/// Whether what is installed counts further. A kit that somebody compiled has no number and is taken.
fn newer(installed: &Path, kit: &Path) -> bool {
    build(kit) > 0 && build(installed) > build(kit)
}

/// A shortcut to the original archive also runs a newer, tried host.
pub fn forward() -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    let kit = program()?;
    // The old updater installed only the original executable. Its first start adds
    // the new command without replacing any file or pointing into a temporary kit.
    if let Some(home) = std::env::home_dir() {
        let old = home.join(".headless-studio");
        if old.canonicalize().is_ok_and(|dir| kit.starts_with(dir)) {
            let _ = symlink("renium-headless", old.join("rodium"));
            let _ = symlink(".headless-studio", home.join(".rodium"));
            let bin = home.join(".local/bin");
            if fs::read_link(bin.join("renium-headless")).ok() == Some(old.join("renium-headless"))
            {
                let _ = symlink(old.join("rodium"), bin.join("rodium"));
            }
        }
    }
    if kit.join("release").is_file()
        && let Some(root) = root()
        && newer(&copy(&root).folder.join("kit"), &kit)
    {
        let host = install(&kit, &root)
            .map_err(std::io::Error::other)?
            .join("renium-headless");
        return Err(Command::new(host).args(std::env::args_os().skip(1)).exec());
    }
    Ok(())
}

/// How the messages name this program.
pub fn command() -> String {
    "rodium".into()
}

pub fn bundle() -> Result<PathBuf, String> {
    location(true)
}

/// The native helper needs its future socket path before the listener can start.
/// Defer the actual download until open, when status can report its progress.
pub fn location(prepare: bool) -> Result<PathBuf, String> {
    let dir = &program().map_err(|e| e.to_string())?;
    if dir.join("release").is_file() {
        let root = root().ok_or("no home directory")?;
        return if prepare {
            let installed = preparing(|| install(dir, &root))?;
            if let Some(home) = std::env::home_dir() {
                let _ = symlink(".rodium", home.join(".headless-studio"));
            }
            Ok(installed)
        } else {
            Ok(root)
        };
    }
    if copy(dir).folder.join("studio").is_file() {
        return Ok(dir.into());
    }
    if dir.join(NOW).symlink_metadata().is_ok() {
        return Err(format!(
            "Studio is missing in {}. Please install Rodium once more.",
            dir.display()
        ));
    }
    Err("use --bundle with the directory made by mac/headless/prepare.sh".into())
}

fn preparing(work: impl FnOnce() -> Result<PathBuf, String>) -> Result<PathBuf, String> {
    *PREPARING.lock().unwrap() = Some("Preparing Mac Studio.".into());
    let result = work();
    *PREPARING.lock().unwrap() = None;
    result
}

fn copying(bundle: &Path) -> Result<File, String> {
    let file = File::create(bundle.join(".copying")).map_err(|e| e.to_string())?;
    renium_headless::lock_until(&file, Instant::now() + renium_headless::SETUP_LIMIT)
        .map_err(|e| format!("waiting for Studio setup: {e}"))?;
    Ok(file)
}

/// Running the unpacked program installs it once. Two first starts share the download.
fn install(kit: &Path, bundle: &Path) -> Result<PathBuf, String> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(bundle)
        .map_err(|e| e.to_string())?;
    let release = fs::read(kit.join("release")).map_err(|e| e.to_string())?;
    // A check in the background must not hold up an ordinary open.
    let installed = |folder: &Path| {
        let have = folder.join("kit");
        if folder.join("Studio.app").is_dir()
            && (fs::read(have.join("release")).is_ok_and(|id| id == release) || newer(&have, kit))
        {
            return fs::metadata(have.join("renium-headless")).ok();
        }
        None
    };
    if let Some(host) = installed(&copy(bundle).folder)
        && fs::metadata(bundle.join("renium-headless")).is_ok_and(|exe| exe.ino() == host.ino())
    {
        return Ok(bundle.into());
    }
    let _lock = copying(bundle)?;
    let current = copy(bundle).folder;
    if installed(&current).is_some() {
        // A previous install may have switched now just before it stopped.
        return lead_to(bundle, &current);
    }
    // Where only the copy of Studio is gone, `now` still says whose folder it is.
    if bundle.join("renium-headless").exists()
        && !current.join("studio").is_file()
        && bundle.join(NOW).symlink_metadata().is_err()
    {
        return Err(format!("{} is not a folder of Rodium", bundle.display()));
    }
    eprintln!("Preparing Mac Studio in {}", bundle.display());
    prepare(bundle, kit, "", "", None)
}

/// Another session can switch `now` while this one is still opening.
#[derive(PartialEq)]
pub struct Studio {
    pub bundle: PathBuf,
    pub folder: PathBuf,
}

pub fn copy(bundle: &Path) -> Studio {
    let folder = std::env::var_os("RENIUM_TRIAL")
        .map(PathBuf::from)
        .filter(|test| test.ancestors().nth(2) == Some(bundle) && test.join(".trial").is_file())
        .or_else(|| {
            fs::read_link(bundle.join(NOW))
                .ok()
                .map(|link| bundle.join(link))
        })
        .filter(|dir| dir.join("studio").is_file())
        .unwrap_or_else(|| bundle.into());
    Studio {
        bundle: bundle.into(),
        folder,
    }
}

impl crate::Release {
    pub fn current() -> Self {
        // The archive has its own build.txt. The installed host is a hard link
        // into the kit that was current when this process started.
        let root = location(false).ok();
        let exe = std::env::current_exe().and_then(|p| p.canonicalize()).ok();
        let running = match exe.as_deref().and_then(Path::parent) {
            Some(dir) if dir.join("release").is_file() => build(dir),
            Some(dir) => build(&copy(dir).folder.join("kit")),
            None => 0,
        };
        Self {
            running,
            root,
            ..Self::default()
        }
    }

    pub fn newer(&self) -> Option<u32> {
        let n = build(&copy(self.root.as_ref()?).folder.join("kit"));
        (n > self.running).then_some(n)
    }
}

/// Nobody takes this copy away while the file is open.
pub fn hold(copy: &Path) -> Option<File> {
    let file = File::create(copy.join(IN_USE)).ok()?;
    file.try_lock_shared().ok()?;
    Some(file)
}

/// One that has worked before is not to blame when an engine ends.
pub fn may_change(studio: &Studio, _given: bool, why: &str) -> bool {
    !studio.folder.join(".trial").exists()
        && (why == REFUSED || !studio.folder.join(WORKED).exists())
}

/// The copies before this one are needed no longer.
pub fn worked(studio: &Studio, _given: bool) {
    let Studio { bundle, folder } = studio;
    let _ = fs::remove_file(folder.join(UNFIT));
    let worked = folder.join(WORKED);
    if !worked.exists() && fs::write(worked, "").is_err() || folder == bundle {
        return;
    }
    // Keep the choice stable during cleanup. Try busy copies again on the next open.
    let free = |p| File::create(p).ok().filter(|file| file.try_lock().is_ok());
    let Some(_lock) = free(bundle.join(".copying")) else {
        return;
    };
    if copy(bundle) != *studio {
        return;
    }
    for old in copies(bundle).into_iter().filter(|old| old != folder) {
        if let Some(_idle) = free(old.join(IN_USE)) {
            if old == *bundle {
                let _ = fs::remove_dir_all(old.join("Studio.app"));
            } else {
                let _ = fs::remove_dir_all(old);
            }
        }
    }
}

/// All copies here with an engine, the first one too.
fn copies(bundle: &Path) -> Vec<PathBuf> {
    let beside = fs::read_dir(bundle).into_iter().flatten().flatten();
    let beside = beside.filter(|e| e.file_name().to_string_lossy().starts_with("studio-"));
    let all = beside.map(|e| e.path()).chain([bundle.to_owned()]);
    all.filter(|copy| copy.join("Studio.app").is_dir() && version(copy).is_some())
        .collect()
}

fn version(copy: &Path) -> Option<String> {
    let version = fs::read_to_string(copy.join("version")).ok()?;
    Some(version.trim().into())
}

/// Makes the copy of Studio to go on with, or goes back to the one before.
pub fn another(studio: &Studio, why: &str) -> Result<PathBuf, String> {
    preparing(|| replace(studio, why))
}

fn replace(studio: &Studio, why: &str) -> Result<PathBuf, String> {
    let (bundle, was) = (&studio.bundle, &studio.folder);
    let _lock = copying(bundle)?;
    // Another program that works with this folder may have been faster.
    if copy(bundle) != *studio {
        return Ok(bundle.clone());
    }
    let mut refused = String::new();
    if why == REFUSED {
        refused = version(was).ok_or("prepare it again with a newer version of Rodium")?;
    } else {
        let _ = fs::write(was.join(UNFIT), "");
        let fine = |copy: &PathBuf| copy.join(WORKED).exists() && !copy.join(UNFIT).exists();
        if let Some(before) = copies(bundle).into_iter().find(fine) {
            if let Some(bad) = version(was) {
                let _ = fs::write(before.join(".skipped"), bad);
            }
            return lead_to(bundle, &before);
        }
    }
    let unfit = copies(bundle).into_iter();
    let unfit = unfit.filter(|copy| copy.join(UNFIT).exists());
    let unfit: Vec<String> = unfit.filter_map(|copy| version(&copy)).collect();
    // Older automatic copies kept their kit beside the original engine.
    let mut kit = was.join("kit");
    if !kit.is_dir() {
        kit = bundle.join("kit");
    }
    prepare(bundle, &kit, &refused, &unfit.join(" "), None)
}

fn recent(folder: &Path) -> bool {
    fs::metadata(folder.join(".checked"))
        .and_then(|m| m.modified())
        .is_ok_and(|time| {
            time.elapsed()
                .is_ok_and(|age| age < Duration::from_secs(300))
        })
}

/// Let a slow download finish even when the place that started it closes.
pub fn keep_up(opened: Option<&Path>) {
    let Some(bundle) = opened.map(Path::to_owned).or_else(|| location(false).ok()) else {
        return;
    };
    let folder = copy(&bundle).folder;
    if !folder.join("kit/release").is_file() || recent(&folder) {
        return;
    }
    if let Some(version) = version(&folder) {
        let _ = Command::new("/usr/bin/nice")
            .args(["-n", "15"])
            .arg(bundle.join("renium-headless"))
            .arg("--keep-up")
            .args(opened.map(|_| version))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

pub fn update(expected: Option<&str>) -> anyhow::Result<()> {
    let bundle = &program()?;
    let lock = File::create(bundle.join(".copying"))?;
    if lock.try_lock().is_err() {
        return Ok(());
    }
    let current = copy(bundle).folder;
    let Some(studio) = version(&current) else {
        return Ok(());
    };
    if expected.is_some_and(|v| v != studio || !current.join(WORKED).exists()) || recent(&current) {
        return Ok(());
    }
    fs::write(current.join(".checked"), "")?;
    let kit = current.join("kit");
    if renium_fetch::configured()
        && let Ok(Some(n)) = renium_fetch::native_update(bundle, &kit, &studio)
    {
        let new = bundle.join(renium_fetch::BUILDS).join(n.to_string());
        if build(&new) == n {
            // After a failed open, prefer Roblox's latest just as after a refusal.
            let after = if expected.is_none() { &studio } else { "" };
            match prepare(bundle, &new, after, "", Some(&current)) {
                Ok(_) => {
                    let _ = fs::remove_dir_all(new);
                    return Ok(());
                }
                Err(why) => {
                    let _ = fs::write(
                        current.join(".renium-update"),
                        format!(
                            "Rodium {} was not installed because {why}.",
                            crate::release_name(n)
                        ),
                    );
                }
            }
        }
    }
    let Some(expected) = expected else {
        return Ok(());
    };
    let skip = fs::read_to_string(current.join(".skipped")).unwrap_or_default();
    if let Err(why) = prepare(bundle, &kit, "", &skip, Some(&current)) {
        let _ = fs::write(
            current.join(".renium-update"),
            format!("Continuing with Studio {expected} because {why}."),
        );
        return Err(anyhow::Error::msg(why));
    }
    Ok(())
}

fn prepare(
    bundle: &Path,
    kit: &Path,
    refused: &str,
    unfit: &str,
    checking: Option<&Path>,
) -> Result<PathBuf, String> {
    // Up to two gigabytes of a preparation that was killed. `.copying` is held, so nobody works there.
    let left = fs::read_dir(bundle).into_iter().flatten().flatten();
    for old in left.filter(|e| e.file_name().to_string_lossy().starts_with(".tmp")) {
        let _ = fs::remove_dir_all(old.path());
    }
    let stage = tempfile::tempdir_in(bundle).map_err(|e| e.to_string())?;
    let new = stage.path().join("engine");
    let home = bundle.join("home");
    let mut command = Command::new("/bin/bash");
    let new_host = checking.is_some_and(|old| kit != old.join("kit"));
    if let Some(current) = checking {
        command.env("RENIUM_CHECK", version(current).ok_or("no current Studio")?);
        if new_host {
            command.env("RENIUM_TRY", "1");
        }
    }
    if home.is_dir() {
        command.env("RENIUM_UNFIT", unfit);
    }
    command
        .arg(kit.join("prepare.sh"))
        .arg(&new)
        .env("RENIUM_REFUSED", refused);
    // What it cannot load it says itself.
    let _ = mac_way::find(Instant::now() + Duration::from_secs(8), || true);
    mac_way::tell(&mut command);
    let hear = |line| {
        let _ = writeln!(std::io::stderr(), "{line}");
        *PREPARING.lock().unwrap() = Some(line);
    };
    let (status, said) =
        renium_headless::setup_output(&mut command, hear).map_err(|e| e.to_string())?;
    if let Some(old) = checking {
        if status.code() == Some(10) && !new_host {
            return Ok(bundle.into());
        }
        if status.code() == Some(21)
            && !new_host
            && let Some(partial) = version(&new)
        {
            let _ = fs::write(old.join(".skipped"), &partial);
            return Err(format!(
                "Rodium has only partial support for Studio {partial}"
            ));
        }
    }
    if !status.success() || version(&new).is_none() {
        let why = said.trim().lines().last().unwrap_or_default();
        return Err(format!("could not prepare Mac Studio ({why})"));
    }
    if checking.is_some() || !refused.is_empty() && !renium_ipc::signs_in() {
        // Try exactly this kit, with the same private home. No fallback or recursive updates.
        let try_kit = || -> std::io::Result<_> {
            fs::write(new.join(".trial"), "")?;
            let mut trial = Command::new(new.join("renium-headless"));
            trial
                .arg("--bundle")
                .arg(bundle)
                .env("RENIUM_TRIAL", &new)
                .arg("--try");
            let result = renium_headless::setup_output(&mut trial, |_| ())?;
            fs::remove_file(new.join(".trial"))?;
            Ok(result)
        };
        let (status, said) = try_kit().map_err(|e| e.to_string())?;
        if !status.success() || !new.join(WORKED).is_file() {
            if new_host {
                // A recovery trial can share the original fault (for instance a
                // missing sign-in). Only a working session can rule out a kit.
                if refused.is_empty() {
                    let _ = fs::write(kit.join("unfit"), "");
                }
            } else if let Some(old) = checking
                && let Some(v) = version(&new)
            {
                let _ = fs::write(old.join(".skipped"), v);
            }
            let failed = "the new Mac Studio failed its trial";
            let reason = said.lines().rev().find_map(|s| s.strip_prefix("rodium: "));
            return Err(match reason {
                Some(why) => format!("{failed} ({why})"),
                None => failed.into(),
            });
        }
        if checking.is_none() {
            // The open that was interrupted by a refusal is still pending.
            fs::remove_file(new.join(WORKED)).map_err(|e| e.to_string())?;
        }
    }
    if !home.is_dir() {
        fs::rename(new.join("home"), home).map_err(|e| e.to_string())?;
    }
    // Two Renium releases can use the same Studio version, even at the same time.
    let folder = tempfile::Builder::new()
        .prefix("studio-")
        .tempdir_in(bundle)
        .map_err(|e| e.to_string())?;
    fs::rename(new, folder.path()).map_err(|e| e.to_string())?;
    lead_to(bundle, &folder.keep())
}

fn lead_to(bundle: &Path, copy: &Path) -> Result<PathBuf, String> {
    let (now, new) = (bundle.join(NOW), bundle.join(".now"));
    let _ = fs::remove_file(&new);
    let to = match copy == bundle {
        true => ".".as_ref(),
        false => copy.file_name().unwrap_or_default(),
    };
    symlink(to, &new)
        .and_then(|()| fs::rename(new, now))
        .map_err(|e| e.to_string())?;
    // Older updaters switch this file too. Both names must follow the same switch.
    let host = copy.join("kit/renium-headless");
    if host.is_file() {
        let next = bundle.join(".headless");
        let _ = fs::remove_file(&next);
        fs::hard_link(host, &next)
            .and_then(|()| fs::rename(next, bundle.join("renium-headless")))
            .map_err(|e| e.to_string())?;
        if !bundle.join("rodium").exists() {
            symlink("renium-headless", bundle.join("rodium")).map_err(|e| e.to_string())?;
        }
    }
    Ok(bundle.into())
}

#[test]
fn a_package_upgrade_keeps_the_home_and_the_running_engine() {
    let temp = tempfile::tempdir().unwrap();
    let kit = temp.path();
    let root = kit.join("installed");
    fs::write(kit.join("release"), "one").unwrap();
    let script = kit.join("prepare.sh");
    let make = r#"set -e
        mkdir -p "$1/Studio.app" "$1/kit"
        [[ -n ${RENIUM_UNFIT+set} ]] || mkdir "$1/home"
        touch "$1/studio"
        echo 1 > "$1/version"
        cp "$(dirname "$0")/release" "$1/kit/"
        cp "$1/kit/release" "$1/kit/renium-headless""#;
    fs::write(&script, make).unwrap();
    let killed = root.join(".tmpkilled");
    fs::create_dir_all(killed.join("engine")).unwrap();
    install(kit, &root).unwrap();
    assert!(!killed.exists());
    let first = copy(&root);
    let mut session = crate::Release {
        running: 1,
        root: Some(root.clone()),
        ..Default::default()
    };
    assert!(session.notice("run", false).is_none());
    let _used = hold(&first.folder).unwrap();
    fs::write(root.join("home/kept"), "").unwrap();
    install(kit, &root).unwrap();
    assert_eq!(copy(&root).folder, first.folder);
    // A background check cannot block another open or select an incomplete layout.
    {
        let _lock = copying(&root).unwrap();
        install(kit, &root).unwrap();
        let same = first.folder.join("kit");
        fs::write(
            same.join("prepare.sh"),
            r#"mkdir "$1"; echo 2 > "$1/version"; exit 21"#,
        )
        .unwrap();
        assert!(prepare(&root, &same, "", "", Some(&first.folder)).is_err());
        assert_eq!(
            fs::read_to_string(first.folder.join(".skipped")).unwrap(),
            "2"
        );
        // A complete Studio can fail later in the trial. Keep the old one and the reason.
        fs::write(
            same.join("prepare.sh"),
            r#"mkdir "$1"; echo 3 > "$1/version"; touch "$1/studio"
            printf '#!/bin/sh\necho "rodium: Stop failed" >&2\nexit 1\n' > "$1/renium-headless"
            chmod +x "$1/renium-headless""#,
        )
        .unwrap();
        let why = prepare(&root, &same, "", "", Some(&first.folder)).unwrap_err();
        assert!(why.contains("Stop failed"), "{why}");
        assert_eq!(
            fs::read_to_string(first.folder.join(".skipped")).unwrap(),
            "3"
        );
        let repair = root.join("repair");
        fs::create_dir(&repair).unwrap();
        fs::copy(same.join("prepare.sh"), repair.join("prepare.sh")).unwrap();
        let why = prepare(&root, &repair, "1", "", Some(&first.folder)).unwrap_err();
        assert!(why.contains("Stop failed") && !repair.join("unfit").exists());
        assert_eq!(copy(&root).folder, first.folder);
    }
    fs::write(kit.join("release"), "two").unwrap();
    install(kit, &root).unwrap();
    let second = copy(&root);
    worked(&second, false);
    assert!(root.join("home/kept").exists() && first.folder.join("Studio.app").is_dir());
    assert_eq!(fs::read_to_string(root.join("rodium")).unwrap(), "two");
    let host = root.join("renium-headless");
    assert_eq!(fs::read_to_string(&host).unwrap(), "two");
    // Installing again helps when somebody deleted the copy.
    fs::rename(&second.folder, root.join("away")).unwrap();
    install(kit, &root).unwrap();
    assert!(copy(&root).folder.join("studio").is_file() && root.join("home/kept").exists());
    fs::remove_dir_all(copy(&root).folder).unwrap();
    fs::rename(root.join("away"), &second.folder).unwrap();
    lead_to(&root, &second.folder).unwrap();
    // Interrupt the upgrade between moving `now` and replacing the executable.
    fs::remove_file(&host).unwrap();
    fs::hard_link(first.folder.join("kit/renium-headless"), &host).unwrap();
    install(kit, &root).unwrap();
    assert_eq!(copy(&root).folder, second.folder);
    assert_eq!(fs::read_to_string(host).unwrap(), "two");
    fs::write(kit.join("release"), "three").unwrap();
    fs::write(script, "exit 1").unwrap();
    assert!(install(kit, &root).is_err());
    assert_eq!(copy(&root).folder, second.folder);
    // Launching the original archive after a signed upgrade keeps the tried kit. One's own is taken.
    fs::write(second.folder.join("kit/build.txt"), "2").unwrap();
    assert!(install(kit, &root).is_err());
    fs::write(kit.join("build.txt"), "1").unwrap();
    install(kit, &root).unwrap();
    assert_eq!(copy(&root).folder, second.folder);

    assert!(session.notice("status", false).is_none());
    assert!(session.notice("run", false).is_some());
    assert!(session.notice("run", false).is_none());
    assert!(session.notice("run", true).is_some());
    assert!(session.notice("run", true).is_none());
}

#[cfg(test)]
fn check_preparation(check: &str) {
    let temp = tempfile::tempdir().unwrap();
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../mac/headless/prepare.sh");
    let status = Command::new("/bin/bash")
        .current_dir(temp.path())
        .args(["-euc", check, script])
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn a_refusal_can_skip_two_outdated_studios() {
    let check = r#"
        eval "$(sed -n '/^fine()/,/^}/p; /^choose()/,/^}/p' "$0")"
        RENIUM_REFUSED=0.750.0.7502041 TMPDIR=stage
        version() { echo 0.751.0.7511605; }
        latest() { echo version-test 0.751.0.7511608; }
        load() { return "$cut"; }
        lay() { selected=$1; lacks=0; }
        cut=0; choose; test "$selected" = stage/loaded.noindex/RobloxStudio.app
        cut=1; choose; test "$selected" = /Applications/RobloxStudio.app
    "#;
    check_preparation(check);
}

#[test]
fn repeated_repairs_reuse_only_a_valid_download_of_the_same_upload() {
    let check = r#"
        eval "$(sed -n '/^load()/,/^}/p' "$0")"
        RENIUM_TRY=1 RENIUM_REFUSED=1 requests=0
        download() { ((++requests)); echo "$2" > "$3"; }
        unpack() { [[ $(<"$1") == "$3" ]]; }
        mkdir now
        trial() {
            dst="$1/engine"
            TMPDIR=$dst
            mkdir -p "$dst"
            load "version-$2" 2
        }
        trial one a; trial two a
        [[ $requests == 1 ]]
        echo broken > now/.studio-version-a.zip
        trial three a
        [[ $requests == 2 ]]
        trial four b
        [[ $requests == 3 && ! -e now/.studio-version-a.zip ]]
    "#;
    check_preparation(check);
}

#[test]
fn a_cut_download_goes_on_where_it_was() {
    use std::io::{BufRead, BufReader};
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("load");
    let all: Vec<u8> = (0..300_000u32).map(|n| (n % 251) as u8).collect();
    let line = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../mac/headless/prepare.sh");
    let mut load = Command::new("/bin/bash")
        .args([
            "-euc",
            r#"eval "$(sed -n '/^bring()/,/^}/p' "$0")"; bring "$1" "$2""#,
        ])
        .args([script, &format!("http://{}/x", line.local_addr().unwrap())])
        .arg(&file)
        .env("no_proxy", "*")
        .spawn()
        .unwrap();
    for (from, to) in [(0, 100_000), (100_000, 300_000)] {
        let (mut client, _) = line.accept().unwrap();
        let asked = BufReader::new(client.try_clone().unwrap()).lines();
        let asked: Vec<_> = asked
            .map_while(|l| l.ok().filter(|l| !l.is_empty()))
            .collect();
        let range = asked.iter().any(|l| l == &format!("Range: bytes={from}-"));
        assert_eq!(range, from > 0, "{asked:?}");
        let status = ["200 OK", "206 Partial Content"][usize::from(range)];
        let (left, last) = (all.len() - from, all.len() - 1);
        write!(
            client,
            "HTTP/1.1 {status}\r\nContent-Length: {left}\r\nContent-Range: bytes {from}-{last}/{}\r\n\r\n",
            all.len()
        )
        .unwrap();
        client.write_all(&all[from..to]).unwrap();
    }
    assert!(load.wait().unwrap().success());
    assert!(fs::read(file).unwrap() == all);
}

#[test]
fn a_new_copy_takes_over_and_the_one_before_can_come_back() {
    let folder = tempfile::tempdir().unwrap();
    let bundle = &folder.path().canonicalize().unwrap();
    let make = |copy: &Path, version: &str| {
        fs::create_dir_all(copy.join("Studio.app")).unwrap();
        fs::write(copy.join("studio"), "").unwrap();
        fs::write(copy.join("version"), format!("{version}\n")).unwrap();
    };
    make(bundle, "1");
    fs::create_dir(bundle.join("home")).unwrap();
    let first = copy(bundle);
    let used = hold(&first.folder).unwrap();
    assert!(may_change(&first, true, FAILED));
    worked(&first, true);
    assert!(!may_change(&first, true, FAILED) && may_change(&first, true, REFUSED));
    // The kit's own prepare.sh stands in for the real one.
    fs::create_dir(bundle.join("kit")).unwrap();
    let script = "echo said >&2; [ \"$RENIUM_UNFIT\" != 2 ] || exit 1; mkdir -p \"$1/Studio.app\"; \
        touch \"$1/studio\" \"$1/.renium-worked\"; ln -s /usr/bin/true \"$1/renium-headless\"; \
        echo 2 > \"$1/version\"; echo $RENIUM_REFUSED > \"$1/refused\"";
    fs::write(bundle.join("kit/prepare.sh"), script).unwrap();
    another(&first, REFUSED).unwrap();
    let next = copy(bundle);
    let second = &next.folder;
    assert_eq!(version(second).as_deref(), Some("2"));
    // Neither a late success nor a late refusal of the first copy belongs to the second.
    worked(&first, true);
    assert!(!second.join(WORKED).exists());
    another(&first, REFUSED).unwrap();
    assert_eq!(fs::read_to_string(second.join("refused")).unwrap(), "1\n");
    // It ends before it opens a place, and the first one goes on.
    assert!(may_change(&next, true, FAILED));
    another(&next, FAILED).unwrap();
    assert_eq!(copy(bundle).folder, *bundle);
    let error = another(&first, REFUSED).unwrap_err();
    assert!(error.contains("said"), "{error}");
    // Once it works, only who still uses the older one keeps it.
    lead_to(bundle, second).unwrap();
    worked(&next, true);
    assert!(bundle.join("Studio.app").is_dir() && !second.join(UNFIT).exists());
    drop(used);
    worked(&next, true);
    assert!(!bundle.join("Studio.app").exists() && bundle.join("studio").exists());
}
