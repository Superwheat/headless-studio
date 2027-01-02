//! Windows makes and updates its own copies of Studio. On Linux the starter outside Wine
//! (linux/renium-headless.sh) makes them and gives this program the one to work with.
use anyhow::Context;
use renium_headless::{copies, follow, setup};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Threading::*;

/// How far the copy of Studio is, while it is being made.
pub static PREPARING: Mutex<Option<String>> = Mutex::new(None);

/// A command that works even if the program is not on PATH.
pub fn command() -> String {
    let program = std::env::current_exe().unwrap_or_default();
    let script = program.ancestors().nth(2).map(|dir| dir.join("rodium"));
    let rodium = program.with_file_name("rodium.exe");
    let program = if rodium.is_file() { rodium } else { program };
    // On Windows the folder Rodium answers to that name.
    match script.filter(|script| script.is_file()) {
        // On Linux a script over the program starts it, and the whole tree is Wine's drive Z.
        Some(script) => format!("'{}'", script.display().to_string()[2..].replace('\\', "/")),
        // As both shells of Windows take it, whatever the path holds.
        None => format!("cmd /c \"{}\"", program.display()),
    }
}

/// The number of this release, 0 for a program that somebody compiled.
pub fn number() -> u32 {
    copies::number()
}

/// Add the new command to the directory already on PATH, only after the trial passes.
/// A hard link survives retirement of the download. The original starter stays intact.
pub fn offer_command() {
    if copies::fetched() {
        let old = copies::cache_dir().with_file_name(r"Programs\Headless Studio");
        if old.join("renium-headless.exe").is_file()
            && let Ok(exe) = std::env::current_exe()
        {
            let _ = fs::hard_link(exe, old.join("rodium.exe"));
        }
    }
}

/// This program in the newest build that has opened a place here, when that is a newer one.
pub fn newer() -> Option<PathBuf> {
    newest(copies::number(), "renium-headless.exe").map(|(_, exe)| exe)
}

fn newest(own: u32, program: &str) -> Option<(u32, PathBuf)> {
    let (n, dir) = copies::all().into_iter().find(|(n, dir)| {
        let has = |name| dir.join(name).exists();
        *n > own && (has("worked") || has("worked-headless")) && !has("unfit") && has(program)
    })?;
    Some((n, dir.join(program)))
}

impl crate::Release {
    pub fn current() -> Self {
        Self {
            running: copies::number(),
            ..Self::default()
        }
    }

    pub fn newer(&self) -> Option<u32> {
        let program = if starter().is_some() {
            "renium-headless"
        } else {
            "renium-headless.exe"
        };
        newest(self.running, program).map(|(n, _)| n)
    }
}

/// Roblox no longer accepts the copy of Studio.
pub const REFUSED: &str = "refused";
/// The copy's engine ended before it opened a place.
pub const FAILED: &str = "failed";
/// In a copy whose engine has opened a place.
const WORKED: &str = ".renium-worked";

/// The program that makes copies of Studio where Renium runs under Wine.
fn starter() -> Option<PathBuf> {
    std::env::var_os("RENIUM_STARTER").map(PathBuf::from)
}

/// Whether we may work with another copy of Studio than `bundle`, which somebody named when it is
/// `given`. One that has worked before is not to blame when an engine ends.
pub fn may_change(bundle: &Path, given: bool, why: &str) -> bool {
    (!given || starter().is_some()) && (why == REFUSED || !bundle.join(WORKED).exists())
}

/// The folder with the copy of Studio in `bundle`.
pub type Studio = PathBuf;

pub fn copy(bundle: &Path) -> Studio {
    bundle.into()
}

/// The copies older than this one are needed no longer.
pub fn worked(bundle: &Path, given: bool) {
    if !given || starter().is_some() {
        let _ = std::fs::write(bundle.join(WORKED), "");
    }
}

/// The copy of Studio to go on with.
pub fn another(bundle: &Path, why: &str) -> Result<PathBuf, String> {
    let version = bundle.file_name().unwrap_or_default().to_string_lossy();
    let Some(starter) = starter() else {
        return preparing(|| {
            if why == REFUSED {
                setup::newer(&version, false, say)?.context(
                    "Roblox no longer accepts this version of Studio, and this version of Rodium cannot use the newer one.",
                )
            } else {
                follow::other(bundle).map_or_else(|| setup::proven(bundle, say), Ok)
            }
        });
    };
    // Wine cannot tell when a program outside of it ends, nor what it prints.
    // A previous attempt can still be writing, even for this same driver.
    let request =
        tempfile::tempdir_in(bundle.parent().unwrap_or(bundle)).map_err(|e| e.to_string())?;
    let answer = request.path().join("answer");
    let outside = answer.display().to_string()[2..].replace('\\', "/");
    Command::new(starter)
        .args(["--other", why, &outside, &version])
        .args(renium_ipc::signs_in().then_some("--sign-in"))
        .stdin(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    preparing(|| wait_for_copy(&answer))
}

/// On Linux the launcher can make the first copy while we already serve status.
pub fn initial_copy() -> Result<Option<PathBuf>, String> {
    let Some(dir) = starter().and_then(|_| std::env::var_os("RENIUM_PREPARING")) else {
        return Ok(None);
    };
    let dir = PathBuf::from(dir);
    if !dir
        .file_name()
        .is_some_and(|s| s.to_string_lossy().starts_with(".starting-"))
    {
        return Err("invalid Studio setup directory".into());
    }
    let answer = dir.join("answer");
    let result = preparing(|| wait_for_copy(&answer));
    let _ = fs::remove_file(answer.with_extension("progress"));
    let _ = fs::remove_file(answer);
    let _ = fs::remove_dir(dir);
    result.map(Some)
}

fn wait_for_copy(answer: &Path) -> anyhow::Result<PathBuf> {
    // Another editor may already have the copy, or Studio may have to be loaded first.
    let until = Instant::now() + renium_headless::SETUP_LIMIT;
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        std::thread::sleep(left.min(Duration::from_millis(100)));
        let said = match fs::read_to_string(answer) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if let Ok(progress) = fs::read_to_string(answer.with_extension("progress"))
                    && !progress.is_empty()
                {
                    say(progress.trim().into());
                }
                continue;
            }
            Err(e) => return Err(e.into()),
            Ok(said) => said,
        };
        let said = said.trim();
        let ready = said.strip_prefix("ok ");
        return ready
            .map(|p| format!("Z:{p}").into())
            .ok_or_else(|| anyhow::anyhow!("{said}"));
    }
    anyhow::bail!("nothing came of it in an hour")
}

/// The copy of Studio. It is made the first time, and again after updates.
pub fn bundle() -> Result<PathBuf, String> {
    if let Some(ready) = copies::newest_ready(&setup::copies()) {
        return Ok(ready);
    }
    preparing(|| {
        setup::make(
            |text, _| say(text),
            || "Look for a newer version of Rodium.",
        )
    })
}

fn say(text: String) {
    let mut now = PREPARING.lock().unwrap();
    if now.as_ref() != Some(&text) {
        eprintln!("{text}");
        *now = Some(text);
    }
}

fn preparing(make: impl FnOnce() -> anyhow::Result<PathBuf>) -> Result<PathBuf, String> {
    say("Preparing Roblox Studio.".into());
    let made = make();
    *PREPARING.lock().unwrap() = None;
    made.map_err(|e| format!("{e:#}"))
}

/// Let the download finish even if the driver closes with its place.
pub fn keep_up(bundle: Option<&Path>) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let _ = Command::new(exe)
        .arg("--keep-up")
        .args(bundle.and_then(Path::file_name))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS)
        .spawn();
}

pub fn update(version: Option<&str>) -> anyhow::Result<()> {
    // With no successful open, leave every Studio copy alone. Look for a repair
    // even if the last ordinary check was earlier today.
    let (stamp, interval) = if let Some(version) = version {
        anyhow::ensure!(
            copies::is_release_version(version),
            "invalid Studio version"
        );
        let bundle = setup::copies().join(version);
        anyhow::ensure!(bundle.join(WORKED).exists(), "no open Studio");
        follow::worked(&bundle);
        setup::keep_up(version.into());
        copies::tidy();
        ("looked", 86400)
    } else {
        ("repair-checked", 300)
    };

    // A newer build must itself save and reopen a place before the next start can use it.
    let cache = copies::cache_dir();
    let looked = copies::builds().join(stamp);
    let at = fs::metadata(&looked).and_then(|m| m.modified());
    if !renium_fetch::configured()
        || at.is_ok_and(|at| {
            at.elapsed()
                .is_ok_and(|past| past < Duration::from_secs(interval))
        })
    {
        return Ok(());
    }
    if let Ok(bytes) = fs::read(cache.join("settings.json"))
        && let Ok(settings) = serde_json::from_slice::<serde_json::Value>(&bytes)
        && settings["updates"] == false
    {
        return Ok(());
    }
    fs::create_dir_all(copies::builds())?;
    let _lock = follow::lock(&copies::builds().join("trying"), false)?;
    let build = renium_fetch::update(
        &cache,
        &copies::here(),
        version.unwrap_or_default(),
        &|_, _, _| {},
    );
    // Repeated failed opens must back off even while the feed is unreachable.
    if version.is_none() || build.is_ok() {
        mark_checked(&looked)?;
    }
    if let Some(build) = build? {
        let dir = copies::builds().join(build.to_string());
        if !["worked", "worked-headless", "unfit"]
            .iter()
            .any(|f| dir.join(f).exists())
        {
            let status = Command::new(dir.join("renium-headless.exe"))
                .arg("--try")
                .creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS)
                .status();
            if !status.is_ok_and(|s| s.success()) {
                let why = format!(
                    "Rodium {} failed its trial. Continuing with the current build.",
                    crate::release_name(build)
                );
                if let Some(version) = version {
                    fs::write(setup::copies().join(version).join(".renium-update"), &why)?;
                }
                anyhow::bail!(why);
            }
            fs::write(dir.join("worked-headless"), "")?;
        }
    }
    Ok(())
}

fn mark_checked(path: &Path) -> std::io::Result<()> {
    // Windows can keep yesterday's timestamp when an empty file is truncated to zero.
    fs::write(path, b"\n")
}

#[test]
fn checking_again_refreshes_an_empty_update_stamp() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("looked");
    let old = std::time::UNIX_EPOCH;
    fs::File::create(&path).unwrap().set_modified(old).unwrap();
    mark_checked(&path).unwrap();
    assert!(fs::metadata(path).unwrap().modified().unwrap() > old);
}
