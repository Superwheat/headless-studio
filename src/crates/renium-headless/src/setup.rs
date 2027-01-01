//! Studio installation shared by the Windows command line and the desktop.
use crate::{
    copies::cache_dir,
    follow::{self, Prepare, version_number},
};
use anyhow::{Context, Result, bail};
use std::{
    ffi::OsStr,
    fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    sync::LazyLock,
};
use windows::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW};

/// The Studio this Renium was last proven with, for a PC without a Studio, or with one it cannot use:
/// Roblox's folder name and the number. The tests and the release read the same file, so a step to
/// another Studio is one line there (docs/updates.md).
pub static PROVEN: LazyLock<[&str; 2]> = LazyLock::new(|| {
    let line = include_str!("../../../studio.txt").trim();
    line.split_once(' ').unwrap().into()
});

fn offline() -> &'static str {
    own!(
        "Rodium could not reach Roblox. Check your internet connection and try again. What has arrived so far is kept."
    )
}

/// Our copies, the same folder as long as this program runs.
static COPIES: LazyLock<PathBuf> = LazyLock::new(crate::copies::folder);

pub fn copies() -> PathBuf {
    COPIES.clone()
}

pub fn make(say: impl Fn(String, Option<u32>), advice: fn() -> &'static str) -> Result<PathBuf> {
    say(own!("Looking for Roblox Studio on this PC.").into(), None);
    let (prep, _) = follow::tools()?;
    fs::create_dir_all(copies()).with_context(|| {
        let folder = copies();
        own!(
            "Rodium cannot write to its folder {folder}.",
            folder = folder.display()
        )
    })?;
    if !media() {
        bail!(own!(
            "Roblox Studio needs the media features of Windows, which this edition comes without. Install the Media Feature Pack under Settings, Apps, Optional features, restart the PC and try again."
        ));
    }
    // A second start waits here for the first and finds its work done.
    let lock = copies().join("setup.lock");
    let _lock = follow::lock(&lock, false).or_else(|_| {
        say(
            own!("Another start is getting Studio ready. This one goes on after it.").into(),
            None,
        );
        follow::lock(&lock, true)
    })?;
    if let Some(ready) = follow::newest_ready(&copies()) {
        return Ok(ready);
    }
    let from = |installed_dir: PathBuf, version: &str, link| {
        say(preparing(version), None);
        // One that was tried may be fine by its files.
        if follow::unfit(&copies().join(version)) {
            bail!(own!("Its engine did not start."));
        }
        copy(installed_dir, version.into(), link, false, None)
    };
    // Another build can start using a copy while we wait for the setup lock.
    // Downloading the same Studio again cannot resolve a local sharing violation.
    let retry = |e: &anyhow::Error| {
        !e.is::<follow::NoRoom>() && !e.downcast_ref().is_some_and(follow::sharing_violation)
    };
    if let Ok((dir, version)) = follow::installed(None) {
        settings(&prep)?;
        match from(dir, &version, false) {
            // It may be damaged, so the same version from Roblox may still do.
            Err(e) if retry(&e) => eprintln!("setup: Studio {version}: {e:#}"),
            made => return made,
        }
    }
    let mut unfit: Option<(String, anyhow::Error)> = None;
    // Studio is not here, or it is one this Renium cannot use: the proven one, then Roblox's newest.
    for only in [Some(*PROVEN), None] {
        let args = only.map(|[folder, version]| ["--only", folder, version].map(OsStr::new));
        let args = args.as_ref().map_or(&[][..], |a| a);
        let fetched = fetch(&prep, args, false, |done, total, waits| {
            let part = (done < total).then(|| (done * 1000 / total) as u32);
            say(loading(done, total, waits), part);
        });
        let (dir, version) = match fetched {
            // Roblox does not hand it out any more.
            Err(e) if only.is_some() && retry(&e) && !e.to_string().starts_with(offline()) => {
                eprintln!("setup: {e:#}");
                continue;
            }
            fetched => fetched?,
        };
        if unfit.as_ref().is_some_and(|(v, _)| *v == version) {
            continue;
        }
        settings(&prep)?;
        match from(dir, &version, true) {
            Err(e) if retry(&e) => unfit = Some((version, e)),
            made => return made,
        }
    }
    let (version, e) = unfit.context("no Roblox Studio")?;
    let refused = own!(
        "This version of Rodium cannot use Roblox Studio {version}.",
        version
    );
    bail!("{refused} {}\n\n{e:#}", advice())
}

/// Windows' N editions come without the libraries Studio cannot be loaded without.
fn media() -> bool {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let system = Path::new(&windows).join("System32");
    ["mfplat.dll", "evr.dll"]
        .iter()
        .all(|dll| system.join(dll).exists())
}

/// `renium-prep` with these arguments. `hear` gets each line it writes; the last one is returned.
pub fn prep(prep: &Path, args: &[&OsStr], low: bool, mut hear: impl FnMut(&str)) -> Result<String> {
    let priority = if low {
        BELOW_NORMAL_PRIORITY_CLASS.0
    } else {
        0
    };
    let mut command = Command::new(prep);
    command
        .args(args)
        .env("RUST_BACKTRACE", "0")
        .creation_flags(CREATE_NO_WINDOW.0 | priority);
    let mut last = String::new();
    let (status, error) = crate::setup_output(&mut command, |line| {
        hear(&line);
        last = line;
    })
    .with_context(|| format!("running {}", prep.display()))?;
    match status.code() {
        Some(0) => Ok(last),
        Some(3) => bail!("{}\n\n{}", offline(), error.trim()),
        Some(4) => bail!(follow::NoRoom(cache_dir())),
        _ if error.trim().is_empty() => bail!("renium-prep exited {status}"),
        _ => bail!("{}", error.trim()),
    }
}

/// Studio's folder and version.
fn fetch(
    tool: &Path,
    options: &[&OsStr],
    low: bool,
    hear: impl FnMut(u64, u64, bool),
) -> Result<(PathBuf, String)> {
    let dir = cache_dir().join("studio");
    let args = [&["fetch".as_ref(), dir.as_os_str()], options].concat();
    let named = prep(tool, &args, low, megabytes(hear))?;
    named_in(&dir, &named)
}

/// Hears the lines in which a load says how many MB of how many have arrived, and whether it waits
/// for the connection.
pub fn megabytes(mut hear: impl FnMut(u64, u64, bool)) -> impl FnMut(&str) {
    move |line| {
        let told = line.strip_suffix(" waits");
        if let Some((done, total)) = told.unwrap_or(line).split_once(' ')
            && let (Ok(done), Ok(total)) = (done.parse(), total.parse())
        {
            hear(done, total, told.is_some());
        }
    }
}

/// What the last line of `fetch` names.
fn named_in(dir: &Path, line: &str) -> Result<(PathBuf, String)> {
    let (folder, version) = line.split_once(' ').context("no Studio was named")?;
    Ok((dir.join("Versions").join(folder), version.into()))
}

/// Studio writes Roblox's public settings at its first start; on a PC where it never ran, we do.
fn settings(tool: &Path) -> Result<()> {
    let dir = crate::local_app_data().context("LocalAppData unavailable")?;
    let file = dir.join("Roblox/ClientSettings/StudioAppSettings.json");
    if !file.is_file() {
        prep(
            tool,
            &["settings".as_ref(), file.as_os_str()],
            false,
            |_| (),
        )?;
    }
    Ok(())
}

/// While the person works with the copy `version`: a newer Studio is taken over for the next start.
pub fn keep_up(version: String) {
    if let Err(e) = newer(&version, true, |_| ()) {
        eprintln!("setup: no newer Studio: {e:#}");
    }
}

/// A copy of a Studio newer than `version`, when there is one this Renium may use: the installed one,
/// else Roblox's newest. `low` leaves the PC to the person. Else Roblox refuses `version`, and one
/// that failed before gets another try. What we fetched for older ones goes. None when there is no
/// newer one, or this Renium cannot make a copy of it.
pub fn newer(version: &str, low: bool, say: impl Fn(String)) -> Result<Option<PathBuf>> {
    let (tool, _) = follow::tools()?;
    fs::create_dir_all(copies())?;
    let _lock = match follow::lock(&copies().join("update.lock"), !low) {
        Err(_) if low => return Ok(None),
        lock => lock?,
    };
    let dir = cache_dir().join("studio");
    follow::sweep_fetched(&dir.join("Versions"), version);
    if !low
        && let Some(ready) = follow::newest_ready(&copies())
        && let Some(number) = ready.file_name().and_then(OsStr::to_str)
        && version_number(number) > version_number(version)
    {
        return Ok(Some(ready));
    }
    let usable = |v: &str| {
        version_number(v) > version_number(version) && !(low && follow::unfit(&copies().join(v)))
    };
    let (installed_dir, newest, link) = match follow::installed(None) {
        Ok((dir, installed)) if usable(&installed) => (dir, installed, false),
        _ => {
            // A local installation can be ahead of the download server. Check
            // the offer before downloading, then fetch exactly the one checked.
            let offer = match crate::copies::offered() {
                Err(e) if crate::copies::offline(&e) => bail!("{}\n\n{e:#}", offline()),
                result => result?,
            };
            if !usable(&offer.version) {
                return Ok(None);
            }
            let args = ["--only", &offer.folder, &offer.version].map(OsStr::new);
            let hear = |done, total, waits| say(loading(done, total, waits));
            let (dir, newest) = fetch(&tool, &args, low, hear)?;
            (dir, newest, true)
        }
    };
    say(preparing(&newest));
    let instead_of = (!low).then(|| copies().join(version));
    match copy(installed_dir, newest.clone(), link, low, instead_of) {
        Err(e) if !e.is::<follow::NoRoom>() => {
            eprintln!("setup: this version of Rodium cannot use the newer Studio: {e:#}");
            if low {
                follow::refuse(&copies(), &newest)?;
                let _ = fs::write(
                    copies().join(version).join(".renium-update"),
                    own!(
                        "This version of Rodium cannot use Roblox Studio {version}.",
                        version = newest
                    ),
                );
            }
            Ok(None)
        }
        made => made.map(Some),
    }
}

/// A copy of the Studio this Renium was proven with, instead of the `failed` one of a newer Studio.
pub fn proven(failed: &Path, say: impl Fn(String)) -> Result<PathBuf> {
    let (tool, _) = follow::tools()?;
    follow::mark_unfit(failed)?;
    let args = ["--only", PROVEN[0], PROVEN[1]].map(OsStr::new);
    let hear = |done, total, waits| say(loading(done, total, waits));
    let (dir, version) = fetch(&tool, &args, false, hear)?;
    say(preparing(&version));
    copy(dir, version, true, false, None)
}

fn copy(
    installed_dir: PathBuf,
    version: String,
    link: bool,
    low: bool,
    instead_of: Option<PathBuf>,
) -> Result<PathBuf> {
    let (prep, backend) = follow::tools()?;
    follow::prepare(&Prepare {
        installed_dir,
        version,
        parent: copies(),
        prep,
        backend,
        again: false,
        link,
        low,
        instead_of,
    })
}

fn loading(done: u64, total: u64, waits: bool) -> String {
    if waits {
        own!(
            "No connection to Roblox. The download goes on by itself once it is back: {done} of {total} MB.",
            done,
            total
        )
    } else if done < total {
        own!(
            "Downloading Roblox Studio from Roblox: {done} of {total} MB.",
            done,
            total
        )
    } else {
        own!("Unpacking Roblox Studio.").into()
    }
}

fn preparing(version: &str) -> String {
    own!(
        "Preparing Roblox Studio {version}. This takes about a minute.",
        version
    )
}
