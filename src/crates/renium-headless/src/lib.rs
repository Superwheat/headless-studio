//! What Renium Studio's window shares with the program without one: requests over a port, and what is
//! asked and answered there (docs/HEADLESS.md).
#![cfg(any(windows, target_os = "macos"))]
use renium_ipc::{Capture, Captured};
use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant};
// Setup is shared with the window, which translates these messages. Programs get English.
#[cfg(windows)]
macro_rules! own {
    ($text:literal) => { $text };
    ($text:literal, $($name:ident),+) => { format!($text, $($name = $name),+) };
    ($text:literal, $name:ident = $value:expr) => { format!($text, $name = $value) };
}

#[cfg(windows)]
fn local_app_data() -> Option<std::path::PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(Into::into)
}

#[cfg(windows)]
pub mod copies;
#[cfg(windows)]
pub use renium_fetch::configured as updates_configured;
#[cfg(windows)]
pub mod first_answers;
#[cfg(windows)]
pub mod follow;
pub mod listen;
pub mod plugins;
#[cfg(windows)]
pub mod processes;
#[cfg(windows)]
pub mod renewals;
#[cfg(windows)]
pub mod setup;
pub mod team;

pub const GB: u64 = 1 << 30;
/// What one instance of a place takes: 1.5 million parts take 8.25 GB.
pub const INSTANCE: u64 = 5500;

/// What a process of an engine may hold before it counts as one that grows without end. That goes by
/// what its `place` needs, or by `all` the computer's memory while the place opens. 600,000 instances
/// take 3.3 GB, and Studio refuses a script more than 4.
pub fn usual(place: u64, all: u64) -> u64 {
    let usual = match place {
        0 => all / 4,
        place => (3 * place).min(all / 2).max(place * 5 / 4),
    };
    usual.max(7 * GB / 2)
}

/// How long setup may take without anything new to say. The Linux launcher has the same allowance.
pub const SETUP_LIMIT: Duration = Duration::from_secs(3600);

/// Another program can be making the same copy or renewing the same sign-in.
pub fn lock_until(file: &std::fs::File, end: Instant) -> std::io::Result<()> {
    loop {
        match file.try_lock() {
            Err(std::fs::TryLockError::WouldBlock) => {
                let left = end
                    .checked_duration_since(Instant::now())
                    .ok_or(std::io::ErrorKind::TimedOut)?;
                std::thread::sleep(left.min(Duration::from_millis(50)));
            }
            result => return result.map_err(Into::into),
        }
    }
}

/// Killing a child only asks the OS to end it. Don't wait forever for confirmation.
pub fn terminate(child: &mut std::process::Child) -> std::io::Result<std::process::ExitStatus> {
    if let Some(status) = child.try_wait()? {
        return Ok(status);
    }
    child.kill()?;
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if Instant::now() >= end {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Setup writes progress to stdout and errors to stderr. Read both as it runs
/// so a full error pipe cannot block the next line of progress or the exit.
pub fn setup_output(
    command: &mut std::process::Command,
    hear: impl FnMut(String),
) -> std::io::Result<(std::process::ExitStatus, String)> {
    output(command, SETUP_LIMIT, "Studio setup", hear)
}

/// A helper can print its answer and still fail or hang on the way out.
pub fn checked_output(
    command: &mut std::process::Command,
    timeout: Duration,
    what: &str,
) -> std::io::Result<String> {
    let mut text = String::new();
    let (status, error) = output(command, timeout, what, |line| {
        text.push_str(&line);
        text.push('\n');
    })?;
    if !status.success() {
        let error = error.trim();
        return Err(std::io::Error::other(format!(
            "{what} failed ({status}) {error}"
        )));
    }
    Ok(text)
}

fn output(
    command: &mut std::process::Command,
    timeout: Duration,
    what: &str,
    mut hear: impl FnMut(String),
) -> std::io::Result<(std::process::ExitStatus, String)> {
    use std::io::{self, BufRead, BufReader};
    use std::process::Stdio;
    use std::sync::mpsc::{RecvTimeoutError, sync_channel};
    enum Report {
        Progress(io::Result<String>),
        Errors(String),
    }
    let mut end = Instant::now() + timeout;
    // On Mac, prepare.sh can be waiting for curl to finish a slow download.
    #[cfg(target_os = "macos")]
    std::os::unix::process::CommandExt::process_group(command, 0);
    let cancel = |mut child: std::process::Child| {
        #[cfg(target_os = "macos")]
        // SAFETY: this child leads its own group and has not been reaped.
        unsafe {
            libc::killpg(child.id() as i32, libc::SIGKILL);
        }
        let _ = terminate(&mut child);
    };
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let (progress, reports) = sync_channel(16);
    let errors = progress.clone();
    std::thread::spawn(move || {
        let _ = errors.send(Report::Errors(
            io::read_to_string(stderr).unwrap_or_default(),
        ));
    });
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if progress.send(Report::Progress(line)).is_err() {
                break;
            }
        }
    });
    let (mut error, mut last) = (String::new(), String::new());
    // Both pipes can close before the process ends or stay open in a descendant.
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        match reports.recv_timeout(left) {
            Ok(Report::Progress(Ok(line))) => {
                // It gets on: over a slow connection Studio takes hours.
                if line != last {
                    end = Instant::now() + timeout;
                    last.clone_from(&line);
                }
                hear(line);
            }
            Ok(Report::Progress(Err(e))) => {
                cancel(child);
                return Err(e);
            }
            Ok(Report::Errors(text)) => error = text,
            Err(RecvTimeoutError::Disconnected) => {
                if let Some(status) = child.try_wait()? {
                    return Ok((status, error));
                }
                std::thread::sleep(left.min(Duration::from_millis(20)));
            }
            Err(RecvTimeoutError::Timeout) => break,
        }
    }
    cancel(child);
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        format!("{what} timed out"),
    ))
}

#[cfg(target_os = "macos")]
#[test]
fn setup_timeout_ends_the_download_too() {
    let mut pid = None;
    let error = output(
        std::process::Command::new("/bin/bash").args(["-c", "sleep 5 & echo $!; wait"]),
        Duration::from_secs(1),
        "setup",
        |line| pid = line.parse().ok(),
    )
    .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    let pid = pid.unwrap();
    let end = Instant::now() + Duration::from_secs(1);
    // SAFETY: signal zero checks whether the shell's child has exited.
    while unsafe { libc::kill(pid, 0) } == 0 {
        assert!(Instant::now() < end, "the download outlived setup");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// `path` from the root of its drive, as Studio names it.
pub fn whole(path: &str) -> Result<String, String> {
    // Windows dialogs take newline-separated paths. A line break in a name
    // would send the first half to Studio as a different file.
    #[cfg(windows)]
    if path.bytes().any(|b| b < b' ') {
        return Err("a file name cannot contain control characters".into());
    }
    let whole = std::path::absolute(path).map_err(|e| e.to_string())?;
    let whole = plain(&whole.display().to_string());
    // Windows 10 and Wine take NUL.rbxl in any folder for a device, and what is saved there is lost.
    #[cfg(windows)]
    if let Some(name) = whole.strip_prefix(r"\\.\")
        && !path.starts_with(r"\\.\")
    {
        return Err(format!(
            "Windows keeps the name {name} for a device. Give the file another name"
        ));
    }
    Ok(whole)
}

#[cfg(windows)]
#[test]
fn no_file_is_taken_for_a_device() {
    for name in ["NUL", "nul.rbxl", "Con.old.rbxlx", "aux.png"] {
        let path = whole(&format!(r"C:\games\{name}"));
        assert!(path.is_err() || path.is_ok_and(|p| p.ends_with(name)));
    }
    assert!(whole(r"C:\games\Console.rbxl").is_ok());
}

/// `path` without the `\\?\` that some programs and Windows itself put before it.
pub fn plain(path: &str) -> String {
    match path.strip_prefix(r"\\?\") {
        Some(rest) if rest.starts_with(r"UNC\") => format!(r"\{}", &rest[3..]),
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.into(),
        _ => path.into(),
    }
}

/// `file` as it is with fewer than `room` characters, else with its folder's short name, where the drive
/// has one: from 260 characters on Studio's program neither opens nor saves a file.
/// On a network drive that does not answer this takes Windows half a minute.
#[cfg(windows)]
pub fn fitting(file: &Path, room: usize) -> std::path::PathBuf {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

    let short = || {
        // With the `\\?\` that Windows wants for a long one.
        let folder = std::fs::canonicalize(file.parent()?).ok()?;
        let folder: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
        let mut short = vec![0; 1 << 15];
        // SAFETY: Windows writes no more than the buffer holds.
        let len = unsafe { GetShortPathNameW(folder.as_ptr(), short.as_mut_ptr(), 1 << 15) };
        let short = plain(&String::from_utf16_lossy(&short[..len as usize]));
        // None when Windows cannot look into one of the folders above.
        (len != 0).then_some(Path::new(&short).join(file.file_name()?))
    };
    let fits = file.as_os_str().encode_wide().count() < room;
    let short = if fits { None } else { short() };
    short.unwrap_or_else(|| file.into())
}

/// What a `capture` asks for, in `size` when it names none.
pub fn capture<'a>(params: &'a Value, path: &'a str, size: [u32; 2]) -> Capture<'a> {
    let seconds = |key: &str, default: f64| params[key].as_f64().unwrap_or(default);
    let number = |key: &str, default: u32| {
        let given = params[key].as_u64();
        given.map_or(default, |n| n.min(u32::MAX.into()) as u32)
    };
    let panel = params["panel"].as_str().unwrap_or_default();
    let fps = seconds("fps", 30.0).clamp(0.01, 1000.0);
    Capture {
        path,
        width: number("width", size[0]),
        height: number("height", size[1]),
        frames: number("frames", 1).max(1),
        // At Studio's full rate take consecutive frames. Two can finish less
        // than 16 ms apart even when their game steps are exactly on time.
        interval_ms: if fps >= 60.0 && panel.is_empty() {
            0
        } else {
            (1000.0 / fps) as u32
        },
        timeout_ms: (seconds("timeout", 8.0).clamp(0.0, 86_400.0) * 1000.0) as u32,
        wait_for_progress: params["timeout"].is_null() && panel.is_empty(),
        linger_ms: 0,
        sound: params["sound"] == true,
        panel,
    }
}

/// What a `draw` asks for: every frame as for a person until `seconds` after the first, and no file.
pub fn draw(params: &Value, size: [u32; 2]) -> Capture<'_> {
    let seconds = params["seconds"].as_f64().unwrap_or(0.0);
    Capture {
        frames: 2,
        interval_ms: (seconds.clamp(0.0, 86_400.0) * 1000.0) as u32,
        ..capture(params, "", size)
    }
}

/// Whether `finish` with these `params` ends the capture that writes `path`.
pub fn ends(params: &Value, path: &str) -> bool {
    if let Some(only) = params["path"].as_str() {
        return path == only;
    }
    match params["of"].as_str() {
        Some("draw") => path.is_empty(),
        Some("capture") => !path.is_empty(),
        _ => true,
    }
}

fn duration(c: &Capture<'_>, loading_ms: u32) -> Duration {
    let frames = c.frames.saturating_mul(c.interval_ms.max(100));
    Duration::from_millis(u64::from(loading_ms) + u64::from(frames))
}

/// When to check for a stalled script if the renderer hasn't answered.
pub fn late(c: &Capture<'_>) -> Duration {
    duration(c, c.timeout_ms)
}

/// How long a frame can take to draw and save after the view is ready.
pub const SAVE_FRAME: Duration = Duration::from_secs(60);

/// Allow time to build the view, draw the requested frames and save the result.
pub fn limit(c: &Capture<'_>) -> Duration {
    duration(c, c.loading_ms()) + SAVE_FRAME
}

/// The answer to a `capture`, or to a `draw`, which has no path.
pub fn captured(path: &str, c: &Captured) -> Value {
    let mut answer = json!({ "width": c.width, "height": c.height, "frames": c.frames,
        "loaded": c.settled, "engine_ms": c.ms });
    if !path.is_empty() {
        answer["path"] = path.into();
    }
    if c.sound {
        answer["sound"] = Path::new(path)
            .with_extension("wav")
            .display()
            .to_string()
            .into();
    }
    answer
}

#[test]
fn full_rate_capture_takes_consecutive_frames() {
    let interval =
        |fps| capture(&json!({"frames": 2, "fps": fps}), "run.png", [320, 180]).interval_ms;
    assert_eq!(interval(60), 0);
    assert_ne!(interval(59), 0);
}

#[test]
fn time_to_draw_after_loading() {
    let end = |params| limit(&capture(&params, "view.png", [1920, 1080]));
    assert_eq!(end(json!({})), end(json!({"timeout": 180})));
    assert_eq!(end(json!({"panel": "Tools"})), end(json!({"timeout": 8})));
}
