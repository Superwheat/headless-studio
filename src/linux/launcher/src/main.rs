//! renium-setup: what the starter needs before Wine is there, without a library of the system.
//!     renium-setup fetch DIR [--have VERSION | --proven]
//!                                 Roblox's newest Studio unless that is VERSION, or the one this build was proven with; see
//!                                 crates/renium-fetch; prints "done total" in MB while it loads, with "waits" behind it while there is no connection, and the version's folder
//!                                 name and number at the end; exit codes: 3 no connection or no answer, 4 the disk is full
//!     renium-setup update DIR HAVE STUDIO
//!                                 our build newer than the one in the folder HAVE, for a person with this Studio, into
//!                                 DIR/builds-headless; prints the same, and at the end the build's number if there is one
//!     renium-setup players PID:START ...   share Linux processors among the players of a headless test
//!     renium-setup browse FOLDER STARTER PID   Roblox's sign-in page in the person's browser (browser.rs)
//!     renium-setup link LINK      what that page ends with, from the browser
#[cfg(target_os = "linux")]
mod browser;
#[cfg(target_os = "linux")]
mod players;

fn progress(done: u64, total: u64, waits: bool) {
    println!("{} {}{}", done >> 20, total >> 20, if waits { " waits" } else { "" });
}

fn fetch(dir: &str, have: Option<&str>, proven: bool) -> anyhow::Result<()> {
    let offer = if proven {
        let line = include_str!("../../../studio.txt");
        let (folder, version) = line.trim().split_once(' ').unwrap();
        renium_fetch::Offer { folder: folder.into(), version: version.into() }
    } else {
        renium_fetch::newest()?
    };
    if have != Some(&offer.version) {
        let last = std::cell::Cell::new(None);
        renium_fetch::fetch(dir.as_ref(), &offer, &|done, total, waits| {
            let now = Some((done >> 20, waits));
            if last.replace(now) != now {
                progress(done, total, waits);
            }
        })?;
    }
    println!("{} {}", offer.folder, offer.version);
    Ok(())
}

fn update(dir: &str, have: &str, studio: &str) -> anyhow::Result<()> {
    if let Some(build) = renium_fetch::update(dir.as_ref(), have.as_ref(), studio, &progress)? {
        println!("{build}");
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args[..] {
        ["fetch", dir] => fetch(dir, None, false).map(|()| 0),
        ["fetch", dir, "--have", have] => fetch(dir, Some(have), false).map(|()| 0),
        ["fetch", dir, "--proven"] => fetch(dir, None, true).map(|()| 0),
        ["update", dir, have, studio] => update(dir, have, studio).map(|()| 0),
        #[cfg(target_os = "linux")]
        ["players", ref clients @ ..] => {
            players::place(clients);
            Ok(0)
        }
        #[cfg(target_os = "linux")]
        ["browse", ask, starter, driver] => browser::browse(ask, starter, driver).map(|()| 0),
        #[cfg(target_os = "linux")]
        ["link", link] => browser::link(link).map(|()| 0),
        _ => Err(anyhow::anyhow!(
            "usage: renium-setup fetch DIR [--have VERSION | --proven] | update DIR HAVE STUDIO"
        )),
    };
    std::process::exit(done.unwrap_or_else(|e| {
        eprintln!("{e:#}");
        if renium_fetch::full(&e) {
            4
        } else if renium_fetch::offline(&e) {
            3
        } else {
            2
        }
    }));
}
