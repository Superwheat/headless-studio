//! A plugin can start the test without sending the driver another request.
//! Only the driver sees the caller's folder. Studio has a fresh private one
//! for each test, so late answers cannot reach the next test or Edit.
use renium_ipc::{REFUSED_COPY, send_test_copy};
use std::path::Path;
use std::time::{Duration, Instant};
use std::{fs, io};
use tempfile::TempDir;

/// In the private folder once a test has asked for its copy.
pub const ASKED: &str = "asked";

pub fn prepare(home: &Path, folder: Option<&Path>) -> Result<Option<TempDir>, String> {
    let Some(folder) = folder else {
        return Ok(None);
    };
    if !folder.is_absolute() || !fs::read_dir(folder).is_ok_and(|mut d| d.next().is_none()) {
        return Err("testCopy must name an empty directory by its absolute path".into());
    }
    let private = tempfile::tempdir_in(home).map_err(|e| e.to_string())?;
    let dir = private.path().to_owned();
    let folder = folder.to_owned();
    std::thread::Builder::new()
        .spawn(move || {
            if let Err(e) = exchange(&dir, &folder) {
                // Without our directory Studio refuses the start.
                if fs::remove_dir_all(&dir).is_err() {
                    let _ = fs::write(dir.join(REFUSED_COPY), "");
                }
                eprintln!("testCopy: {e}");
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(Some(private))
}

fn exchange(dir: &Path, folder: &Path) -> io::Result<()> {
    let source = dir.join("source");
    let until = Instant::now() + Duration::from_secs(180);
    while !source.exists() {
        if !dir.is_dir() {
            return Ok(());
        }
        if Instant::now() >= until || !folder.is_dir() {
            return Err(io::Error::other("no test asked for the copy"));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let place = folder.join("place.rbxl");
    let ready = folder.join("ready.rbxl");
    let claimed = folder.join("taken.rbxl");
    let error = folder.join("error");
    fs::write(dir.join(ASKED), "")?;
    send_test_copy(&source, &place)?;
    let mut until = Instant::now() + Duration::from_secs(5);
    let mut taken = false;
    loop {
        if !dir.is_dir() {
            return Ok(());
        }
        if !folder.is_dir() || error.exists() {
            return Err(io::Error::other("the caller cancelled the test copy"));
        }
        if Instant::now() >= until {
            return Err(io::Error::other("timed out waiting for the test copy"));
        }
        if ready.is_file() && !place.exists() {
            return send_test_copy(&ready, &dir.join("changed"));
        }
        if !taken && claimed.is_file() {
            taken = true;
            until = Instant::now() + Duration::from_secs(120);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}
