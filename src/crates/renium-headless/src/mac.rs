//! Apple silicon Studio. A local plugin joins from Edit, the test server
//! and the client. Each side keeps one request open on a private loopback
//! port until we have work for it.
use crate::output::{Output, closing_error};
use crate::{Account, NEW, PLAIN, accounts, installed, mac_way};
#[path = "mac_plugins.rs"]
mod mac_plugins;
#[path = "mac_renewals.rs"]
mod mac_renewals;
#[path = "mac_room.rs"]
mod mac_room;
use renium_headless::listen;
use renium_headless::plugins::{Dialog, Plugins};
use renium_ipc::patience::{Patience, Work};
use renium_ipc::{Capture, Captured, PlaceSecurity, PlayMode};
use serde_json::{Value, json, value::RawValue};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{
    DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink,
};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

static NOW: Mutex<Value> = Mutex::new(Value::Null);
/// The file that Studio makes when something in the open place changes.
static EDITED: Mutex<PathBuf> = Mutex::new(PathBuf::new());

// prepare.sh reads the same startup modules as the Windows starter, once per kit.
#[path = "../../renium-prep/src/patch_tree.rs"]
mod patch_tree;
#[allow(dead_code)]
#[path = "../../renium-prep/src/rbx.rs"]
mod rbx;

/// The scripts of the patch in parts, for the pack that `patch_text` made of it, and those of the
/// tools that have packages. How many files there are and where each begins and ends comes first.
pub fn patch_tree(
    mut files: impl Iterator<Item = String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut file = || fs::read(files.next().ok_or(std::io::ErrorKind::NotFound)?);
    let (patch, texts) = (file()?, file()?);
    let tool = |path: &str| -> anyhow::Result<Vec<u8>> {
        let tool = fs::read(path)?;
        let marked = rbx::marked_chunk(
            &texts,
            &rbx::source_chunk(&tool)?,
            rbx::largest_chunk(&tool)?,
        )?;
        patch_tree::pack(&tool, &[&4u32.to_le_bytes()[..], &marked].concat())
    };
    let mut trees = vec![patch_tree::pack(&patch, &texts)?];
    for path in files {
        match tool(&path) {
            Ok(tree) if tree[4..8] != 1u32.to_le_bytes() => trees.push(tree),
            Ok(_) => (),
            Err(e) => eprintln!("{path} is not in parts: {e:#}"),
        }
    }
    let mut out = (trees.len() as u32).to_le_bytes().to_vec();
    let mut at = 4 + 8 * trees.len();
    for tree in &trees {
        out.extend((at as u32).to_le_bytes());
        out.extend(((at + tree.len()) as u32).to_le_bytes());
        at = (at + tree.len()).next_multiple_of(4);
    }
    for tree in trees {
        out.resize(out.len().next_multiple_of(4), 0);
        out.extend(tree);
    }
    std::io::stdout().write_all(&out)?;
    Ok(())
}

pub fn patch_text(
    mut files: impl Iterator<Item = String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let patch = fs::read(files.next().ok_or("missing patch file")?)?;
    // On Mac the patch stays mapped for the life of the editor, just like its tools.
    let tools = files.filter_map(|path| rbx::source_chunk(&fs::read(path).ok()?).ok());
    std::io::stdout().write_all(&rbx::patch_pack(&patch, tools)?)?;
    Ok(())
}

pub fn plugin_flags(files: impl Iterator<Item = String>) -> Result<(), Box<dyn std::error::Error>> {
    let mut files = files.peekable();
    let skills = files.next_if(|s| s.starts_with("--skills="));
    let mut flags = rbx::PluginFlags::default();
    let mut lacks = None;
    for path in files {
        let read = rbx::strings(&fs::read(&path)?)
            .and_then(|scripts| rbx::plugin_flags(&path, &scripts, &mut flags));
        if let Err(e) = read {
            lacks.get_or_insert(e);
        }
    }
    if let Some(e) = lacks {
        eprintln!("Not all settings of Studio's plugins could be read: {e:#}");
    }
    if let Some(path) = skills {
        serde_json::to_writer(
            fs::File::create_new(&path["--skills=".len()..])?,
            &flags.skills,
        )?;
    }
    serde_json::to_writer(std::io::stdout(), &flags)?;
    Ok(())
}

/// What one process printed: the library in it writes each line down as Studio's Output shows it, with its
/// time, its level, who printed it and on which side.
#[derive(Default)]
struct Printed {
    file: Option<fs::File>,
    rest: Vec<u8>,
}

struct Line {
    at: u64,
    level: &'static str,
    from: &'static str,
    text: String,
}

impl Printed {
    fn read(&mut self, path: &Path) -> Vec<Line> {
        // Studio can start a new file only once we have claimed this one.
        // Drain the previous file first, including its last complete line.
        if let Ok(next) = fs::File::open(path)
            && fs::remove_file(path).is_ok()
            && let Some(mut old) = self.file.replace(next)
        {
            let _ = old.read_to_end(&mut self.rest);
        }
        // A busy script can keep appending while we read. Take only the
        // bytes present at this step, leaving the next ones for the next step.
        if let Some(file) = &mut self.file
            && let Ok(size) = file.metadata()
            && let Ok(at) = std::io::Seek::stream_position(file)
        {
            let _ = file
                .take(size.len().saturating_sub(at))
                .read_to_end(&mut self.rest);
        }
        let mut lines = Vec::new();
        let mut rest = &self.rest[..];
        while let Some((&head, after)) = rest.split_first_chunk::<16>()
            && let size = u32::from_le_bytes(head[8..12].try_into().unwrap())
            && let Some((text, after)) = after.split_at_checked(size as usize)
        {
            const ENGINE: u8 = 4;
            const LOOKS: u8 = 5;
            const TRUST: u8 = 6;
            const TRACE: u8 = 7;
            rest = after;
            lines.push(Line {
                at: u64::from_le_bytes(head[..8].try_into().unwrap()),
                level: ["print", "info", "warning", "error"][usize::from(head[12].min(3))],
                from: match (head[13], head[14]) {
                    (ENGINE, _) => "studio",
                    (LOOKS, _) => "looks",
                    (TRUST, _) => "trust",
                    (TRACE, _) => "trace",
                    (_, 0) => "edit",
                    (_, 1) => "client",
                    _ => "server",
                },
                text: String::from_utf8_lossy(text).into_owned(),
            });
        }
        self.rest.drain(..self.rest.len() - rest.len());
        if self.rest.capacity() > 4 << 20 {
            self.rest.shrink_to(4096);
        }
        lines
    }
}

// rbx needs the socket path from the listener file, before open starts.
fn session(bundle: &Path) -> PathBuf {
    static NAME: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let t = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
        format!("s-{:x}-{:x}", std::process::id(), t.subsec_nanos())
    });
    bundle.join(&*NAME)
}

// Studio saves absolute paths from the current HOME in the shared settings.
// Keep local plugins per process and don't recreate a past session on write.
fn reset_session_dirs(xml: &mut String) {
    for name in [
        "PluginsDir",
        "DefaultInstancesDir",
        "IconOverrideDir",
        "LocalAssetsFolder",
    ] {
        let tag = format!("<QDir name=\"{name}\">");
        if let Some((before, rest)) = xml.split_once(&tag)
            && let Some((dir, after)) = rest.split_once("</QDir>")
            && (name == "PluginsDir" || session_documents(dir))
        {
            xml.replace_range(before.len()..xml.len() - after.len(), "");
        }
    }
}

fn session_documents(dir: &str) -> bool {
    let Some((home, _)) = dir.rsplit_once("/Documents/Roblox/") else {
        return false;
    };
    let Some((_, id)) = home.rsplit_once("/s-") else {
        return false;
    };
    let session = match id.split_once("/p") {
        Some((s, pid)) if pid.parse::<u32>().is_ok() => s,
        _ => id,
    };
    session.split_once('-').is_some_and(|(pid, time)| {
        u32::from_str_radix(pid, 16).is_ok() && u32::from_str_radix(time, 16).is_ok()
    })
}

#[test]
fn session_paths_expire_but_custom_folders_remain() {
    let custom = r#"<QDir name="LocalAssetsFolder">/My Assets</QDir>"#;
    let mut xml = format!(
        r#"<QDir name="PluginsDir">/previous</QDir>{custom}<QDir name="DefaultInstancesDir">/bundle/s-1bab-3817b208/Documents/Roblox/DefaultInstances</QDir>"#
    );
    for _ in 0..2 {
        reset_session_dirs(&mut xml);
        assert_eq!(xml, custom);
    }
}

pub struct NativeHelper {
    file: PathBuf,
    pub dir: PathBuf,
    _alias: Option<tempfile::TempDir>,
}

impl NativeHelper {
    pub fn new(file: PathBuf, bundle: &Path) -> std::io::Result<Self> {
        let home = session(bundle);
        let mut dir = home.join("native");
        // Leave room for /renium-studio-PID.sock and its NUL. Keep the socket in
        // the sandbox and its parent pointing at the session for rbx's AutoSaves.
        let mut alias = None;
        if dir.as_os_str().len() > 78 {
            let short = tempfile::Builder::new()
                .permissions(fs::Permissions::from_mode(0o700))
                .tempdir_in("/private/tmp")?;
            let link = short.path().join("home");
            symlink(home, &link)?;
            dir = link.join("native");
            alias = Some(short);
        }
        Ok(Self {
            file,
            dir,
            _alias: alias,
        })
    }
}

#[test]
fn long_helper_path_still_reaches_the_session() {
    let temp = tempfile::tempdir().unwrap();
    let bundle = temp.path().join("b".repeat(80));
    let native = session(&bundle).join("native");
    let helper = NativeHelper::new("helper.dylib".into(), &bundle).unwrap();
    fs::create_dir_all(&native).unwrap();
    let name = "renium-studio-99999.sock";
    let socket = helper.dir.join(name);
    let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    assert!(native.join(name).exists());
    drop(helper);
    assert!(!socket.exists());
}

pub fn none() -> String {
    "no place is open".into()
}

/// Pass the page and its answer directly between Studio and the user's
/// browser helper. Neither URL belongs in arguments, the trace or the console.
fn sign_in(studio: &mut Command, folder: &Path, apart: bool) -> std::io::Result<Child> {
    let helper = std::env::var_os("RENIUM_BROWSER")
        .map(PathBuf::from)
        .or_else(|| {
            let app = folder.join("kit/SignIn.app/Contents/MacOS/SignIn");
            app.is_file().then_some(app)
        })
        .ok_or_else(|| std::io::Error::other("use the Mac package or set RENIUM_BROWSER"))?;
    let mut browser = Command::new(helper);
    if apart {
        // Else the browser signs in whoever is signed in there.
        browser.env("RENIUM_ADD_ACCOUNT", "1");
    }
    let mut browser = browser
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    studio
        .env("RENIUM_SIGN_IN", "1")
        .stdin(browser.stdout.take().unwrap())
        .stdout(browser.stdin.take().unwrap());
    Ok(browser)
}

fn gone(pid: u32) -> bool {
    // SAFETY: signal zero tests liveness without sending a signal.
    let found = unsafe { libc::kill(pid as i32, 0) } == 0;
    !found && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

/// Whether this process is a Studio, a server or a player, of any session. None if macOS does not tell.
fn is_studio(pid: u32) -> Option<bool> {
    runs(pid, b"/ReniumEngine")
}

fn runs(pid: u32, suffix: &[u8]) -> Option<bool> {
    let mut path = [0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the buffer has the advertised size.
    let n = unsafe { libc::proc_pidpath(pid as i32, path.as_mut_ptr().cast(), path.len() as u32) };
    (n > 0).then(|| path[..n as usize].ends_with(suffix))
}

/// Whether a request to this process gets no answer any more. The editor, 0, has its own check.
fn ended(pid: u32) -> bool {
    pid != 0 && gone(pid)
}
const ENDED: &str = "the player or server ended before it answered";

fn usage(pid: u32) -> Option<libc::rusage_info_v4> {
    // SAFETY: proc_pid_rusage writes the V4 structure requested.
    unsafe {
        let mut r: libc::rusage_info_v4 = std::mem::zeroed();
        (libc::proc_pid_rusage(pid as i32, libc::RUSAGE_INFO_V4, (&raw mut r).cast()) == 0)
            .then_some(r)
    }
}

/// How long all its threads have worked. Apple counts it in the units of mach_absolute_time.
fn worked(r: &libc::rusage_info_v4) -> Duration {
    // SAFETY: a plain structure, filled by the call.
    let time = unsafe {
        let mut time: mach2::mach_time::mach_timebase_info = std::mem::zeroed();
        mach2::mach_time::mach_timebase_info(&mut time);
        time
    };
    let ticks = r.ri_user_time + r.ri_system_time;
    Duration::from_nanos(ticks * u64::from(time.numer) / u64::from(time.denom))
}

/// How long `stop` waits for a server that does not end the test. Studio gives `BindToClose` 30 s, and
/// a listener that never yields holds up its start for some more.
const SERVER_END: Duration = Duration::from_secs(45);
/// How often a picture that does not come has Studio look for its panel.
const LOOK: Duration = Duration::from_millis(500);

fn process_worked(pid: u32) -> Work {
    Work {
        all: usage(pid).as_ref().map(worked).unwrap_or_default(),
        ..Work::default()
    }
}

/// Whether the place has changes that are in no file, or on their way to one. Team Create has them all at once.
fn unsaved() -> bool {
    let edited = EDITED.lock().unwrap().clone();
    let changed = fs::metadata(edited.with_file_name("edited-at")).ok();
    let edited = edited.is_file() || edited.with_file_name("edited-saved").is_file();
    let mut now = NOW.lock().unwrap();
    if now.is_object() {
        now["changed_at"] = changed
            .map_or(0, |f| f.mtime() * 1000 + f.mtime_nsec() / 1_000_000)
            .into();
    }
    if now.is_object() && now["teamCreate"].is_null() && edited {
        now["unsaved"] = true.into();
    }
    now["unsaved"] == true
}

// Studio announces these in launch order, before their plugins can answer.
fn test_processes() -> String {
    let path = EDITED.lock().unwrap().with_file_name("test-processes");
    fs::read_to_string(path).unwrap_or_default()
}

fn launches(list: &str) -> Vec<(String, u32)> {
    list.lines()
        .filter_map(|s| s.parse().ok())
        .enumerate()
        .filter_map(|(i, pid)| {
            let name = if i == 0 {
                "server".to_owned()
            } else {
                format!("client{i}")
            };
            (!gone(pid)).then_some((name, pid))
        })
        .collect()
}

pub fn status() -> Result<Value, String> {
    if let Some(text) = &*installed::PREPARING.lock().unwrap() {
        return Ok(json!({ "preparing": text }));
    }
    unsaved();
    let mut now = NOW.lock().unwrap().clone();
    if now["preparing"].is_string() {
        return Ok(json!({ "preparing": now["preparing"] }));
    }
    let active = now["play"] != "Stopped";
    let processes = now["processes"].as_array_mut().ok_or_else(none)?;
    let mut ending = false;
    if active {
        let list = test_processes();
        for (i, (name, pid)) in launches(&list).into_iter().enumerate() {
            if !processes.iter().any(|p| p["pid"] == pid) {
                processes.insert(i + 1, json!({"name":name, "pid":pid, "loading":true}));
            }
        }
        ending =
            processes.iter().any(|p| p["name"] == "server") && list.lines().any(|s| s == "ending");
    }
    for info in processes {
        let pid = info["pid"].as_u64().ok_or_else(none)?;
        if let Some(r) = usage(pid as u32) {
            info["cpu_ms"] = json!(worked(&r).as_millis() as u64);
            info["working_set_mb"] = json!(r.ri_resident_size >> 20);
            info["private_mb"] = json!(r.ri_phys_footprint >> 20);
            info["peak_private_mb"] = json!(r.ri_lifetime_max_phys_footprint >> 20);
        }
    }
    if ending {
        now["play"] = "Stopping".into();
    }
    Ok(now)
}

/// A message of the plugin that waits for its reply.
struct Caller {
    stream: TcpStream,
    number: String,
    at: Instant,
}

/// What the plugin was told last. A reply can get lost, and then its message comes again.
#[derive(Default)]
struct Replies(Vec<(Instant, String, Value, Option<Instant>)>);

impl Replies {
    /// A command with an end is not repeated after it.
    fn give(&mut self, to: Caller, body: Value, end: Option<Instant>) {
        let _ = send(&to.stream, &body);
        // The plugin gives up sooner.
        self.0
            .retain(|(at, ..)| at.elapsed() < Duration::from_secs(60));
        self.0.push((Instant::now(), to.number, body, end));
    }

    fn again(&mut self, to: Caller) -> Result<(), Caller> {
        let Some(at) = self.0.iter().position(|(_, n, ..)| *n == to.number) else {
            return Err(to);
        };
        let (_, _, body, end) = self.0.remove(at);
        let late = end.is_some_and(|end| end <= Instant::now());
        self.give(to, if late { json!({}) } else { body }, end);
        Ok(())
    }
}

#[test]
fn a_message_that_comes_again_gets_the_reply_that_was_lost() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let caller = |number: &str| {
        let plugin = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let caller = Caller {
            stream: listener.accept().unwrap().0,
            number: number.into(),
            at: Instant::now(),
        };
        (plugin, caller)
    };
    let mut replies = Replies::default();
    for (number, end, expected) in [
        ("1", None, r#"{"id":7}"#),
        ("2", Some(Instant::now()), "{}"),
    ] {
        replies.give(caller(number).1, json!({"id":7}), end);
        let (mut plugin, again) = caller(number);
        assert!(replies.again(again).is_ok());
        let mut text = String::new();
        plugin.read_to_string(&mut text).unwrap();
        assert_eq!(text.rsplit("\r\n").next(), Some(expected));
    }
    assert!(replies.again(caller("3").1).is_err());
}

/// Which of our plugins sent the message with this number.
fn sender(number: &str) -> &str {
    number.get(..36).unwrap_or(number)
}

/// The message, its number, and why it comes again.
fn incoming(mut stream: &TcpStream, token: &str) -> Option<(Value, String, Option<String>)> {
    stream.set_nonblocking(false).ok()?;
    let end = Instant::now() + Duration::from_secs(1);
    let mut buf = [0; 8192];
    let mut used = 0;
    loop {
        stream
            .set_read_timeout(Some(end.checked_duration_since(Instant::now())?))
            .ok()?;
        let n = stream.read(&mut buf[used..]).ok()?;
        if n == 0 {
            return None;
        }
        used += n;
        let mut headers = [httparse::EMPTY_HEADER; 48];
        let mut req = httparse::Request::new(&mut headers);
        let httparse::Status::Complete(start) = req.parse(&buf[..used]).ok()? else {
            continue;
        };
        let header = |name| {
            req.headers
                .iter()
                .find(|h| h.name.eq_ignore_ascii_case(name))
                .map(|h| h.value)
        };
        if req.method != Some("POST") || header("X-Renium")? != token.as_bytes() {
            return None;
        }
        let text = |name| header(name).map(|h| String::from_utf8_lossy(h).into_owned());
        let (number, again) = (text("X-Message")?, text("X-Again"));
        let length: usize = std::str::from_utf8(header("Content-Length")?)
            .ok()?
            .parse()
            .ok()?;
        // Studio asks before it sends more than 1 MB, and waits a second for the answer.
        let asks = header("Expect").is_some();
        let mut body = Vec::from(&buf[start..used]);
        if length < body.len() {
            return None;
        }
        if asks {
            listen::write_reply(stream, b"HTTP/1.1 100 Continue\r\n\r\n", end).ok()?;
        }
        // This is our plugin. A busy computer may take longer over its answer.
        let end = Instant::now() + Duration::from_secs(10);
        while body.len() < length {
            stream
                .set_read_timeout(Some(end.checked_duration_since(Instant::now())?))
                .ok()?;
            let size = (length - body.len()).min(buf.len());
            let n = stream.read(&mut buf[..size]).ok()?;
            if n == 0 {
                return None;
            }
            body.extend_from_slice(&buf[..n]);
        }
        return Some((serde_json::from_slice(&body).ok()?, number, again));
    }
}

fn send(stream: &TcpStream, body: &Value) -> Result<(), String> {
    let text = body.to_string();
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        text.len()
    );
    let end = Instant::now() + Duration::from_secs(1);
    listen::write_reply(stream, head.as_bytes(), end)
        .and_then(|_| listen::write_reply(stream, text.as_bytes(), end))
        .map_err(|e| e.to_string())
}

struct Shot {
    id: u64,
    pid: u32,
    prefix: PathBuf,
    path: String,
    on: Option<String>,
    film: bool,
    interval: Duration,
    settled: bool,
    next: u32,
    until: Instant,
    // Begun in a test, which shares this process with Edit or not.
    test: bool,
    // Its player went to another place meanwhile.
    left: bool,
    ending: bool,
    // Solo's server has a view of its own beside the player's.
    server: bool,
    // When to see next whether the plugin's panel it is of is still there.
    check_panel: Option<Instant>,
}

// A copy to another volume can run out of space partway through. Publish
// the complete file with its timestamp, which gives a film its timing.
fn copy_complete(file: &Path, out: &Path) -> std::io::Result<()> {
    let part = tempfile::NamedTempFile::new_in(out.parent().unwrap_or(out))?;
    fs::copy(file, part.path())?;
    part.as_file().set_modified(file.metadata()?.modified()?)?;
    part.as_file().sync_all()?;
    part.persist(out)?;
    Ok(())
}

impl Shot {
    fn deliver(file: &Path, out: &Path) -> Result<(), String> {
        fs::rename(file, out)
            .or_else(|e| {
                if e.raw_os_error() != Some(libc::EXDEV) {
                    return Err(e);
                }
                copy_complete(file, out)?;
                fs::remove_file(file)
            })
            .map_err(|e| format!("{}: {e}", out.display()))
    }

    fn progress(&mut self) -> Result<Option<Captured>, String> {
        let report = self.prefix.with_extension("json");
        let done = report.is_file();
        if !self.path.is_empty() {
            loop {
                let image = self
                    .prefix
                    .with_file_name(format!("shot-{}-{}.png", self.id, self.next));
                if !image.is_file() {
                    break;
                }
                let mut out = PathBuf::from(&self.path);
                if self.film {
                    let name = out.file_stem().unwrap_or_default().to_string_lossy();
                    out.set_file_name(format!("{name}-{:05}.png", self.next));
                }
                Self::deliver(&image, &out)?;
                self.next += 1;
                if self.film && !self.ending {
                    let next = Instant::now() + self.interval;
                    self.until = self.until.max(next + renium_headless::SAVE_FRAME);
                }
            }
        }
        if done {
            let data = fs::read(&report).map_err(|e| e.to_string())?;
            let _ = fs::remove_file(report);
            let mut answer: Value = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
            if let Some(error) = answer["error"].as_str() {
                return Err(error.into());
            }
            if answer["sound"] == true {
                let path = Path::new(&self.path).with_extension("wav");
                Self::deliver(&self.prefix.with_extension("wav"), &path)?;
            }
            if !self.settled {
                answer["settled"] = false.into();
            }
            return serde_json::from_value(answer)
                .map(Some)
                .map_err(|e| e.to_string());
        }
        if Instant::now() >= self.until {
            return Err("no picture came from Mac Studio".into());
        }
        Ok(None)
    }
}

const NO_TEST: &str = "Roblox did not answer the sign-in of the test's programs. It is still saved. Play again in a minute.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum LoginFailure {
    #[default]
    Unanswered,
    SignedOut,
    Rejected,
}

impl LoginFailure {
    fn message(self, test: bool) -> &'static str {
        match self {
            Self::SignedOut => "Mac Studio is signed out. Run rodium --sign-in.",
            Self::Rejected => {
                "Mac Studio is signed out. Roblox rejected the saved sign-in. Run rodium --sign-in."
            }
            Self::Unanswered if test => NO_TEST,
            Self::Unanswered => {
                "Roblox did not answer Studio's sign-in. It is still saved. Open again in a minute."
            }
        }
    }
}

#[derive(Default)]
struct Login {
    asks: bool,
    failure: LoginFailure,
}

impl Login {
    // Let Studio try to recover. Only its request for a login page ends the attempt.
    fn observe(&mut self, line: &str) -> Option<LoginFailure> {
        if line.contains("[FLog::LoginController] Cached security cookie was rejected") {
            self.failure = LoginFailure::Rejected;
        } else if let Some((_, why)) = line.split_once("Reauthorization required due to") {
            self.failure = if why.contains("Empty refresh token") {
                LoginFailure::SignedOut
            } else if !why.contains("concurrent_request")
                && ["status 400", "status 401", "status 403"]
                    .iter()
                    .any(|s| why.contains(s))
            {
                LoginFailure::Rejected
            } else {
                LoginFailure::Unanswered
            };
        } else if let Some((_, what)) = line.split_once("[FLog::KeyValueStorage] ") {
            if self.asks && what.contains("Key not found") {
                self.failure = LoginFailure::SignedOut;
            }
            self.asks = what.contains("Reading from") && what.contains("Auth/userid.");
            if self.asks {
                self.failure = LoginFailure::Unanswered;
            }
        } else if line.contains("[FLog::QuickSignInUtil]")
            || line.contains("[FLog::LoginController] Failed to fetch meta data")
        {
            return Some(self.failure);
        }
        None
    }
}

#[test]
fn rejected_cookie_needs_a_new_sign_in_only_if_studio_asks() {
    let mut login = Login::default();
    let page = "[FLog::QuickSignInUtil] status: 429";
    let rejected = "[FLog::LoginController] Cached security cookie was rejected, re-authenticating";
    assert_eq!(login.observe(rejected), None);
    assert_eq!(login.observe(page), Some(LoginFailure::Rejected));
    login.observe("Reauthorization required due to concurrent_request. status 400");
    assert_eq!(login.observe(page), Some(LoginFailure::Unanswered));
}

const CHANGED: &str = "the place changed on disk. Save to a different path to keep both versions";
const RUNNING: &str = "a test session is already running";
/// Studio takes a start then and drops it.
const EDIT_RUNS: &str = "A script is running the edited place itself. End that with RunService:Stop() before you start a test.";
const IN_USE: &str = "the place is in use or read-only. Save to a different path";
const AUTO_SAVING: &str = "auto save is in progress";
/// The answer to a command that did not run, as Studio has no `loadstring` for it.
const NOT_COMPILED: &str = "Renium: loadstring is unavailable";

// Studio reports these separately, sometimes after the caller has timed out.
// In particular, a local write can never confirm a publish.
#[derive(Default)]
struct Saves {
    file: Option<Result<(), String>>,
    published: Option<Result<(), String>>,
    team_error: Option<String>,
    /// When Output had an error about the file being saved.
    error: Option<Instant>,
}

impl Saves {
    /// Of a file that Studio cannot even make, it says nothing more.
    fn failed(&self) -> bool {
        self.error
            .is_some_and(|at| at.elapsed() >= Duration::from_secs(1))
    }
}

/// A copy of the place that Studio was asked for. It tells the end of each in the same words.
struct Copying {
    dir: tempfile::TempDir,
    staged: PathBuf,
    id: u64,
    /// Since when Studio is at it.
    taken: Option<Instant>,
}

fn digest(file: &Path) -> Option<u64> {
    renium_ipc::digest(fs::File::open(file).ok()?).ok()
}

fn version(file: &fs::Metadata) -> (u64, u64, u64, i64, i64) {
    (
        file.dev(),
        file.ino(),
        file.len(),
        file.mtime(),
        file.mtime_nsec(),
    )
}

/// `name` with room for what Studio adds to it for a recovery copy: the Mac takes 255 characters.
fn shorter(name: &std::ffi::OsStr) -> std::borrow::Cow<'_, std::ffi::OsStr> {
    let room = 255 - "_AutoRecovery_10_AutoRecovery_XXXXXX".len();
    let path = Path::new(name);
    let (Some(stem), Some(kind)) = (path.file_stem(), path.extension()) else {
        return name.into();
    };
    if name.len() <= room {
        return name.into();
    }
    let stem = stem.to_string_lossy();
    let starts = stem.char_indices().map(|(at, _)| at);
    let cut = starts.take_while(|at| at + kind.len() < room).last();
    let mut short = std::ffi::OsString::from(&stem[..cut.unwrap_or_default()]);
    short.push(".");
    short.push(kind);
    short.into()
}

#[test]
fn a_long_name_leaves_room_for_studio() {
    let long = format!("{}.rbxlx", "é".repeat(124));
    let short = shorter(long.as_ref());
    assert!(short.len() <= 219 && short.len() > 214);
    assert!(short.to_str().unwrap().ends_with("é.rbxlx"));
    assert_eq!(&*shorter("a.rbxl".as_ref()), "a.rbxl");
}

/// The file that a link leads to, there or not yet. Whoever saves through a link keeps it.
fn behind(path: &Path) -> PathBuf {
    let mut file = path.to_owned();
    // The Mac itself follows no more than 32.
    for _ in 0..32 {
        let Ok(to) = fs::read_link(&file) else { break };
        file = file.parent().unwrap_or(Path::new("")).join(to);
    }
    file
}

/// Read-only, or locked in Finder.
fn protected(info: &fs::Metadata) -> bool {
    let locked = libc::UF_IMMUTABLE | libc::UF_APPEND | libc::SF_IMMUTABLE | libc::SF_APPEND;
    info.permissions().readonly() || std::os::macos::fs::MetadataExt::st_flags(info) & locked != 0
}

/// A new file in `folder` that shares the content of `from` until one of them changes. Not every
/// disk can do that.
fn shared(from: &Path, folder: &Path) -> std::io::Result<tempfile::NamedTempFile> {
    let name = |path: &Path| std::ffi::CString::new(path.as_os_str().as_bytes());
    let from = name(from)?;
    tempfile::Builder::new().make_in(folder, |path| {
        let to = name(path)?;
        // SAFETY: both names are terminated.
        if unsafe { libc::clonefile(from.as_ptr(), to.as_ptr(), 0) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        fs::File::options().read(true).write(true).open(path)
    })
}

// Studio opens a private copy. Reserve the original for one editor without
// holding up other programs that lock it while saving.
fn place_lock(info: &fs::Metadata) -> std::io::Result<UserLock> {
    user_lock(&format!("renium-place-{}-{}", info.dev(), info.ino()))
}

// Remove the name before closing the descriptor. A crash leaves an unlocked,
// reusable file.
type UserLock = (tempfile::TempPath, fs::File);

fn user_lock(name: &str) -> std::io::Result<UserLock> {
    // Two editors may have different TMPDIRs. Ask macOS for the directory
    // shared by all processes of this user.
    let mut buf = [0u8; libc::PATH_MAX as usize];
    // SAFETY: buf is writable for the supplied length, including the final NUL.
    let n = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_TEMP_DIR,
            buf.as_mut_ptr().cast(),
            buf.len(),
        )
    };
    if n <= 1 || n > buf.len() {
        return Err(std::io::Error::other("cannot locate the Mac lock folder"));
    }
    let dir = Path::new(std::ffi::OsStr::from_bytes(&buf[..n - 1]));
    let path = dir.join(name);
    loop {
        let held = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_EXLOCK | libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(&path)
            .map_err(|e| {
                std::io::Error::new(e.kind(), format!("lock in {}: {e}", dir.display()))
            })?;
        if held.metadata()?.nlink() != 0 {
            return Ok((tempfile::TempPath::try_from_path(path)?, held));
        }
    }
}

pub struct Engine {
    pub(super) home: PathBuf,
    account: Option<Account>,
    /// Where the account is signed in.
    signed_in: PathBuf,
    test_copy: Option<tempfile::TempDir>,
    prepared_server: Option<renium_ipc::PreparedServer>,
    selection: Option<tempfile::TempDir>,
    native_dir: Option<PathBuf>,
    /// The user's folder of local plugins, and what was copied from it, with its length and date.
    local: Option<(PathBuf, mac_plugins::Copied)>,
    left: PathBuf,
    pub place: Value,
    /// Where the last `save` went.
    pub wrote: Value,
    size: (u32, u32),
    shots: Vec<Shot>,
    // Views a picture gave a size of its own: the process, and if it is Solo's server.
    sized: Vec<(u32, bool)>,
    saved: Option<tempfile::TempDir>,
    copying: Option<Copying>,
    /// What the last `save` was asked for that ran into its time limit.
    late: Option<Option<String>>,
    /// The place's file as Studio last read or wrote it, with the digest of its content.
    on_disk: Option<(fs::Metadata, Option<u64>)>,
    writer: Option<UserLock>,
    /// Studio tells of changes.
    watches: bool,
    /// A script runs the edited place itself (`RunService:Run`).
    edit_runs: bool,
    recovering: Arc<AtomicBool>,
    saves: Arc<Mutex<Saves>>,
    publishing: bool,
    /// The errors that a game raised in `BindToClose`, and what Studio said in an alert.
    closing: Arc<Mutex<Vec<Value>>>,
    studio: Command,
    process: Option<Child>,
    browser: Option<Child>,
    activity: fs::File,
    /// Changes with every request, for a recovery copy that keeps the place to give way.
    asks: u8,
    trace: Option<(fs::File, Instant)>,
    last_work: Instant,
    // The view adapter recognized this Studio.
    adapted: bool,
    /// The place is edited together with others in Team Create, which has every change at once.
    pub team: bool,
    /// Team Create is being switched off here.
    ends_team: bool,
    /// When a session of it began last.
    pub joined: Option<Instant>,
    /// Whether that session was a new one, if it is known. Studio joins as it starts, and before that
    /// nothing here can ask Roblox.
    pub began: Option<bool>,
    /// The version it began with and the newest one then, if both have the same content.
    pub same: Option<[u64; 2]>,
    /// Something was saved to Roblox since then.
    pub sent: bool,
    /// It changed since it last became a version on Roblox.
    changed: bool,
    /// The script that ends Studio is not there.
    exits: bool,
    /// Why Team Create ended for this editor.
    lost: Arc<Mutex<Option<String>>>,
    /// Why an editor, server or player reached the login page.
    unsigned: Arc<Mutex<Option<LoginFailure>>>,
    resting: bool,
    camera: bool,
    listener: TcpListener,
    token: String,
    pending: HashMap<String, Caller>,
    replies: Replies,
    deferred: VecDeque<Value>,
    ready_players: HashMap<String, u32>,
    bar: Option<(u64, u32, String, Instant)>,
    next: u64,
    // The host waits for its own play request to return. For a test started
    // by another plugin there is no request, so Studio signals the end.
    playing: Option<PlayMode>,
    /// Whether `play` is still at work.
    begins: bool,
    server_view: bool,
    /// The player of a Solo is on its way to another place: whether its server and its client are still
    /// to come. How often that was, and whose messages come from the place before.
    arrives: [bool; 2],
    moves: u32,
    left_by: String,
    /// When somebody last did something in it that plugins can answer, or a test began.
    pub acted: Instant,
    gamepad: bool,
    /// What plugins ask of Studio's window for assets, the last one behind, and on which side.
    asked: Vec<(String, Value)>,
    /// Studio's boxes that wait for a choice, the last one behind, and in which process.
    boxes: Vec<(u32, Value)>,
    /// The processes in which a script of a test stands still, since when, and where.
    stands: Vec<(u32, Instant, Value)>,
    /// What the plugins of a process showed last, and which process.
    shown: (u32, Plugins),
    /// Only a question from this process can end its `press`.
    pressing: Option<u32>,
    /// The test is to end, so nobody is asked about a script of it that works on and on.
    stopping: bool,
    /// Somebody waits for a command, which can take as long as it likes meanwhile.
    commands: bool,
    /// The questions of Studio's dialogs, such as for files of the computer, and the side that takes the
    /// answers.
    access: Vec<(String, Dialog)>,
    /// The user's plugins from the store, by number.
    stored: Value,
    /// Upload number and answer. A previous upload can finish while this one waits.
    uploaded: (u64, Option<Value>),
    peers: Vec<(String, u32)>,
    departed: Vec<(String, u32)>,
    /// The server that was told to end the test, and how long it still has.
    server_end: Option<(u32, Patience)>,
    /// The server and players that have come since the start, also those that have left again.
    arrived: HashSet<u32>,
    printed: HashMap<u32, Printed>,
    /// The users whose characters in the test have the default looks because Roblox gave no answer.
    looks: HashSet<u64>,
    /// Studio trusts nobody who answers for Roblox.
    distrusts: bool,
    /// When the driver last looked for what was printed.
    heard: Instant,
    // Clients reach the host through the editor's plugin, which has to hear
    // of a server that rbx or a script started.
    relay: bool,
    /// The test that a script starts has a client, or hasn't told yet that it is Run.
    client_comes: bool,
    play_request: Option<u64>,
    /// The last command for Edit that a starting test took along.
    stray: Option<u64>,
    crowd: mac_room::Crowd,
    pub output: Output,
    pub asker: Option<u64>,
    pub gone: Option<String>,
    pub rescued: Option<Value>,
    /// How Studio ended before it had opened a place.
    ended: Option<ExitStatus>,
    /// It came as far as to a place or to its sign-in.
    came: bool,
    /// Its copy stays while we work with it.
    _held: Option<fs::File>,
}

impl Engine {
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        copy: &installed::Studio,
        size: (u32, u32),
        trace: Option<&Path>,
        plugins: &[PathBuf],
        own: bool,
        signin: bool,
        account: Option<&Account>,
        left: PathBuf,
        _place: &Value,
        asker: Option<u64>,
    ) -> Result<Self, String> {
        let bundle = &copy.bundle;
        let held = installed::hold(&copy.folder);
        let studio = copy.folder.join("studio");
        if !studio.is_file() {
            return Err(format!("{} is missing", studio.display()));
        }
        let make = || -> std::io::Result<Self> {
            let trace = trace
                .map(|path| {
                    fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .mode(0o600)
                        .open(path)
                })
                .transpose()?
                .map(|file| (file, Instant::now()));
            let listener = TcpListener::bind(("127.0.0.1", 0))?;
            listener.set_nonblocking(true)?;
            let token = listen::token()?;
            let port = listener.local_addr()?.port();
            mac_room::sweep(bundle);
            let home = session(bundle);
            // What a sign-in that broke off has left is no longer good.
            let shared = bundle.join("home");
            let new = account.filter(|_| signin).map(|a| Account {
                id: NEW.id,
                ..a.clone()
            });
            let account = new.as_ref().or(account);
            let signed_in = accounts::folder(&shared, account);
            if signin && account.is_some() {
                let _ = fs::remove_dir_all(&signed_in);
            }
            let mut studio = Command::new(studio);
            studio
                .env("RENIUM_ROOT", bundle)
                .env("RENIUM_SESSION", home.file_name().unwrap())
                .env_remove("RENIUM_SIGN_IN")
                .env("RENIUM_SIZE", format!("{}x{}", size.0, size.1));
            fs::DirBuilder::new().mode(0o700).create(&home)?;
            let mut engine = Self {
                trace,
                native_dir: None,
                local: None,
                activity: fs::File::create(home.join("activity"))?,
                asks: 0,
                last_work: Instant::now(),
                adapted: false,
                team: false,
                ends_team: false,
                joined: None,
                began: None,
                same: None,
                sent: false,
                exits: false,
                changed: false,
                lost: Arc::default(),
                unsigned: Arc::default(),
                resting: false,
                camera: false,
                home,
                account: account.cloned(),
                signed_in,
                left,
                place: Value::Null,
                wrote: Value::Null,
                size,
                shots: Vec::new(),
                sized: Vec::new(),
                saved: None,
                copying: None,
                late: None,
                on_disk: None,
                writer: None,
                watches: false,
                edit_runs: false,
                test_copy: None,
                prepared_server: None,
                selection: None,
                recovering: Arc::default(),
                saves: Arc::default(),
                publishing: false,
                closing: Arc::default(),
                studio,
                process: None,
                browser: None,
                listener,
                token,
                pending: HashMap::new(),
                replies: Replies::default(),
                deferred: VecDeque::new(),
                ready_players: HashMap::new(),
                bar: None,
                next: 0,
                playing: None,
                server_view: false,
                arrives: [false; 2],
                moves: 0,
                left_by: String::new(),
                acted: Instant::now(),
                gamepad: false,
                asked: Vec::new(),
                boxes: Vec::new(),
                stands: Vec::new(),
                shown: Default::default(),
                pressing: None,
                stopping: false,
                commands: false,
                access: Vec::new(),
                stored: Value::Null,
                uploaded: (0, None),
                peers: Vec::new(),
                departed: Vec::new(),
                server_end: None,
                looks: HashSet::new(),
                distrusts: false,
                arrived: HashSet::new(),
                printed: HashMap::new(),
                heard: Instant::now(),
                relay: false,
                client_comes: false,
                play_request: None,
                begins: false,
                stray: None,
                crowd: Default::default(),
                output: Output::default(),
                asker,
                gone: None,
                rescued: None,
                ended: None,
                came: false,
                _held: held,
            };
            mac_room::library(&engine.home, bundle, &engine.signed_in)?;
            // Studio's sandbox keeps it from files elsewhere.
            if let Some(file) = std::env::var_os("SSL_CERT_FILE") {
                let own = engine.home.join("certificates.pem");
                if fs::copy(file, &own).is_ok() {
                    engine.studio.env("RENIUM_CERTIFICATES", own);
                }
            }
            engine.remember_access()?;
            // Another session can save its own plugin folder in the shared file
            // before this Studio reads it, which would then miss our plugin.
            let settings = engine.home.join(mac_room::SETTINGS);
            if let Ok(mut xml) = fs::read_to_string(&settings) {
                reset_session_dirs(&mut xml);
                fs::write(engine.home.join(mac_room::STAGED), &xml)?;
                fs::remove_file(&settings)?;
                fs::write(settings, xml)?;
            }
            let local = engine.home.join(mac_plugins::LOCAL);
            fs::create_dir_all(&local)?;
            let given = renium_headless::plugins::given(plugins).map_err(std::io::Error::other)?;
            for (file, name) in given {
                mac_plugins::own_copy(file, &local.join(name))?;
            }
            let bridge = format!(
                "local url, token = 'http://localhost:{port}/', '{}'\n{PLAIN}\n{}\n{}\nlocal function playInput(...)\n{}\nend\n{}\n{}\n{}\nlocal function watchQuality(...)\n{}\nend\nlocal function playQuality(...)\n{}\nend\nlocal function giveLooks(...)\n{}\nend\n{}",
                engine.token,
                include_str!("../../renium-backend/src/json.luau"),
                include_str!("../../renium-backend/src/camera_fov.luau"),
                include_str!("../../renium-backend/src/input.luau"),
                include_str!("../../renium-backend/src/asset_config.luau"),
                include_str!("../../renium-backend/src/controller.luau"),
                include_str!("../../renium-backend/src/store_plugin.luau"),
                include_str!("../../renium-backend/src/quality.luau"),
                include_str!("../../renium-backend/src/play_quality.luau"),
                include_str!("../../renium-backend/src/looks.luau"),
                concat!(
                    include_str!("../../renium-backend/src/studio_path.luau"),
                    "\n",
                    include_str!("../../renium-backend/src/studio_tools.luau"),
                    "\n",
                    include_str!("../../renium-backend/src/gen3d_mesh.luau"),
                    "\n",
                    include_str!("../../renium-backend/src/generation.luau"),
                    "\n",
                    include_str!("../../renium-backend/src/studio_assets.luau"),
                    "\n",
                    include_str!("../../renium-backend/src/studio_assistant.luau"),
                    "\n",
                    include_str!("mac.luau")
                )
            );
            fs::write(local.join("ReniumHeadless.lua"), bridge)?;
            fs::write(
                local.join("ReniumHeadlessPid.lua"),
                "game:GetService('StudioTestService'):SetAttribute('ReniumProcess', 0)",
            )?;
            // Last, so that none of the user's takes the place of one that is there.
            if own {
                engine.add_user_plugins()?;
            }
            engine.studio.env("RENIUM_TOKEN", &engine.token);
            engine.studio.env("RENIUM_PORT", port.to_string());
            // The first sign-in has none to renew.
            if !signin {
                let url = mac_renewals::serve(&shared, &engine.signed_in)?;
                engine.studio.env("RENIUM_RENEWALS", url);
            }
            // Terminal signals go to the driver, which closes Studio normally.
            engine.studio.process_group(0);
            if signin {
                engine.browser = Some(sign_in(
                    &mut engine.studio,
                    &copy.folder,
                    account.is_some(),
                )?);
            } else {
                engine.studio.stdin(Stdio::null()).stdout(Stdio::piped());
            }
            Ok(engine)
        };
        make().map_err(|e| e.to_string())
    }

    // Trace decisions, never the Studio log, URLs, source or returned values.
    fn trace(&self, args: std::fmt::Arguments<'_>) {
        if let Some((file, start)) = &self.trace {
            let ms = start.elapsed().as_secs_f64() * 1e3;
            let line = format!("{ms:>10.3} [{}] {args}\n", std::process::id());
            let mut file = file;
            let _ = file.write_all(line.as_bytes());
        }
    }

    /// Studio's log goes with the session's folder. A trace keeps its end after a crash.
    fn trace_log(&self) {
        if self.trace.is_none() {
            return;
        }
        let logs = fs::read_dir(self.home.join("Library/Logs/Roblox"));
        let newest = logs
            .into_iter()
            .flatten()
            .flatten()
            .max_by_key(|f| f.metadata().and_then(|m| m.modified()).ok());
        if let Some(log) = newest.and_then(|f| fs::File::open(f.path()).ok())
            && let Ok(meta) = log.metadata()
        {
            let mut buf = [0; 8000];
            let start = meta.len().saturating_sub(buf.len() as u64);
            let end = &mut buf[..(meta.len() - start) as usize];
            if log.read_exact_at(end, start).is_ok() {
                self.trace(format_args!("its log:\n{}", String::from_utf8_lossy(end)));
            }
        }
    }

    /// rbx uses a native companion as well as a Studio plugin. Keep the
    /// library, its local socket and the exported snapshots in this session.
    pub fn native_helper(&mut self, helper: &NativeHelper) -> Result<(), String> {
        fs::create_dir(&helper.dir)
            .and_then(|_| fs::copy(&helper.file, helper.dir.join("helper.dylib")))
            .map_err(|e| format!("{}: {e}", helper.file.display()))?;
        self.studio.env("RENIUM_NATIVE_DIR", &helper.dir);
        self.native_dir = Some(helper.dir.clone());
        Ok(())
    }

    /// Waits until `way` leads to Roblox, and says so like Studio's own requests (hold.h).
    fn await_way(&mut self, way: mac_way::Search) -> Result<(), String> {
        let start = Instant::now();
        let mut told = false;
        let mut print = |text: String| {
            self.output
                .print(json!({"level":"warning", "from":"studio", "text":text}));
        };
        loop {
            if let Some(found) = way.found(Duration::from_millis(100)) {
                let seconds = start.elapsed().as_secs();
                found.map_err(|refusal| match (told, refusal) {
                    (false, None) => "timed out".into(),
                    _ => crate::unreached(refusal),
                })?;
                if told {
                    print(format!("The connection is back after {seconds} s."));
                }
                return Ok(());
            }
            if crate::INTERRUPTED.load(Ordering::Relaxed) {
                return Err("interrupted".into());
            }
            crate::check_stop(self.asker, None)?;
            if !told && start.elapsed() >= Duration::from_secs(5) {
                told = true;
                print(format!(
                    "No connection to {} for 5 s. What was asked for goes on once it is back.",
                    mac_way::HOST
                ));
            }
        }
    }

    /// Whether a proxy or a filter answers in Roblox's place.
    pub fn distrusts(&mut self) -> bool {
        self.hear();
        self.distrusts
    }

    /// The command that signs the account of this session in again.
    fn names_account(&self, why: &str) -> String {
        why.replace("--sign-in", &Account::option(self.account.as_ref()))
    }

    /// Roblox did not answer the sign-in, which is still good.
    pub fn unanswered(&self) -> bool {
        *self.unsigned.lock().unwrap() == Some(LoginFailure::Unanswered)
    }

    /// Open what `place` is the name of in `status`, as in `changes`, a copy of it from a session that
    /// ended with unsaved changes. The place's own file stays as it is until a save.
    pub fn open(
        &mut self,
        place: Value,
        changes: Option<&Path>,
        timeout: Duration,
    ) -> Result<(), String> {
        // Look for the way while preparing the local copy. Any wait counts for open.
        let end = Instant::now() + timeout;
        let way = mac_way::Search::new(end);
        let cmd = &mut self.studio;
        // Let Studio end the place and unload plugins in the normal order.
        // The plugin raises this signal only after the caller has closed Edit.
        let quit = self.home.join("quit.luau");
        fs::write(
            &quit,
            r#"--[[Renium]] local service = game:GetService("StudioTestService")
if not service:GetAttribute("ReniumClosed") then
    service:GetAttributeChangedSignal("ReniumClosed"):Wait()
end
service:SetAttribute("ReniumClosed", nil)
"#,
        )
        .map_err(|e| e.to_string())?;
        self.exits = !place["version"].is_null();
        if !self.exits {
            cmd.args(["--task", "RunScript", "--runScriptFile"])
                .arg(quit)
                .arg("--quitAfterExecution");
        } else {
            // The only task that looks at the version. Studio does not end by itself then.
            cmd.args(["--task", "EditPlaceRevision", "--placeVersion"])
                .arg(place["version"].to_string());
        }
        let mut restored = None;
        if place.is_null() {
            // Our Mac bridge runs in Edit. Give it a blank document in this session's folder.
            let file = self.home.join("Start.rbxlx");
            fs::write(&file, br#"<roblox version="4"></roblox>"#).map_err(|e| e.to_string())?;
            cmd.arg("--localPlaceFile").arg(file);
        } else if let Some(path) = place.as_str() {
            let file = Path::new(path);
            let source = fs::File::open(file).map_err(|e| format!("{path}: {e}"))?;
            let info = source.metadata().map_err(|e| format!("{path}: {e}"))?;
            self.writer = match place_lock(&info) {
                Ok(lock) => source.try_lock().is_ok().then_some(lock),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => None,
                Err(e) => return Err(format!("{path}: {e}")),
            };
            if self.writer.is_none() || protected(&info) {
                self.output
                    .print(json!({"level":"warning", "from":"studio", "text":IN_USE}));
            }
            let name = file.file_name().ok_or("missing place name")?;
            let mut copy = self.home.join(shorter(name));
            if let Some(kind) = changes.and_then(Path::extension) {
                copy.set_extension(kind);
            }
            let from = changes.unwrap_or(file);
            mac_plugins::own_copy(from, &copy).map_err(|e| format!("{}: {e}", from.display()))?;
            self.on_disk = Some((info, digest(if changes.is_some() { file } else { &copy })));
            restored = changes.map(|_| copy.clone());
            cmd.arg("--localPlaceFile").arg(copy);
        } else {
            cmd.arg("--placeId")
                .arg(place["placeId"].to_string())
                .arg("--universeId")
                .arg(
                    place["universeId"]
                        .as_u64()
                        .ok_or("universeId is missing")?
                        .to_string(),
                );
        }
        self.await_way(way)?;
        mac_way::tell_studio(&mut self.studio);
        if crate::INTERRUPTED.load(Ordering::Relaxed) {
            return Err("interrupted".into());
        }
        let mut child = self
            .studio
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        enum Ready {
            Place,
            BrowserWaiting(bool),
            Adapted,
            // No place came, and why.
            Failed(String),
        }
        let (tx, rx) = mpsc::channel();
        let signing_in = self.browser.is_some();
        let mut logs: Vec<Box<dyn Read + Send>> = vec![Box::new(child.stderr.take().unwrap())];
        if let Some(stdout) = child.stdout.take() {
            logs.push(Box::new(stdout));
        }
        for log in logs {
            let tx = tx.clone();
            let saves = self.saves.clone();
            let staged = self.home.file_name().unwrap_or_default().to_string_lossy();
            let staged = format!("/{staged}/.tmp");
            let recovering = self.recovering.clone();
            let closing = self.closing.clone();
            let lost = self.lost.clone();
            let unsigned = self.unsigned.clone();
            std::thread::spawn(move || {
                let mut login = Login::default();
                let mut reported = None;
                for line in BufReader::new(log).split(b'\n').map_while(Result::ok) {
                    let s = String::from_utf8_lossy(&line);
                    if s.contains("[FLog::DataModelAutoSaver] Start auto-save") {
                        recovering.store(true, Ordering::Relaxed);
                    } else if s.contains("[FLog::DataModelAutoSaver] Auto-save is skipped") {
                        // Identical recovery copies never reach displayLocalSaveResult.
                        recovering.store(false, Ordering::Relaxed);
                    } else if s.contains("[FLog::CreatorError] Error: Error saving file ")
                        && s.contains(AUTO_SAVING)
                    {
                        saves.lock().unwrap().file = Some(Err(AUTO_SAVING.into()));
                    } else if s.contains("[FLog::CreatorError] Error: Error saving file ")
                        && s.contains(&staged)
                    {
                        saves.lock().unwrap().error = Some(Instant::now());
                    } else if s.contains("[FLog::DataModelLocalFileSaver]")
                        && s.contains("displayLocalSaveResult")
                        && !recovering.swap(false, Ordering::Relaxed)
                    {
                        let ok = s.contains("local save success");
                        saves.lock().unwrap().file = Some(
                            ok.then_some(())
                                .ok_or_else(|| "Studio could not save the place".into()),
                        );
                    } else if let Some((_, why)) =
                        s.split_once("[FLog::TeamCreateManager] Disconnected due to ")
                    {
                        // The first one is Studio leaving by itself.
                        if !why.starts_with("DisconnectClientInitiated") {
                            let why = why.split(". LostConnection").next().unwrap_or_default();
                            saves.lock().unwrap().file = None;
                            *lost.lock().unwrap() = Some(why.into());
                        }
                    } else if s.contains("[FLog::StudioPublishStatusLabel] Publish succeeded") {
                        saves.lock().unwrap().published = Some(Ok(()));
                    } else if let Some((_, why)) =
                        s.split_once("[FLog::PublishSessionStateController] Errored ")
                    {
                        // Often the reason is only in the output.
                        let why = why.split("'. Go to ").next().unwrap_or_default();
                        let why = why.trim_start_matches('\'');
                        saves.lock().unwrap().published = Some(Err(if why.is_empty() {
                            "Roblox did not take the place".into()
                        } else {
                            format!("Roblox did not take the place: {why}")
                        }));
                    } else if let Some((_, why)) =
                        s.split_once("[FLog::RobloxTeamCreateWidget] Enable TC failed: ")
                    {
                        saves.lock().unwrap().team_error =
                            Some(format!("Team Create stays off: {why}"));
                    } else if s
                        .contains("[FLog::PublishSessionStateController] Go to PublishCancelled")
                    {
                        saves.lock().unwrap().published =
                            Some(Err("Studio did not send the place".into()));
                    } else if let Some(error) = closing_error(&s) {
                        if error["text"].as_str() != reported.take().as_deref() {
                            closing.lock().unwrap().push(error);
                        }
                    } else if s.contains("[FLog::CloseDataModel] Drain:") {
                        reported = None;
                    } else if let Some((_, text)) =
                        s.split_once(",Error [FLog::CreatorError] Error: ")
                    {
                        // Before a close handler yields, LogService can also report its error.
                        reported = Some(text.trim_end().to_owned());
                    } else if let Some(why) = renium_ipc::place_failure(&s) {
                        let _ = tx.send(Ok(Ready::Failed(why.into())));
                    } else if s.contains("State: PlaceIdle") {
                        let _ = tx.send(Ok(Ready::Place));
                    } else if s == "ReniumAdapted" {
                        let _ = tx.send(Ok(Ready::Adapted));
                    } else if s.contains("Rodium could not reach its local process") {
                        let _ = tx.send(Err("Studio could not connect to the local headless port"));
                    } else if !signing_in && let Some(failure) = login.observe(&s) {
                        *unsigned.lock().unwrap() = Some(failure);
                        let _ = tx.send(Err(failure.message(false)));
                    } else if let Some(text) = s.strip_prefix("ReniumAlert ") {
                        // About the sign-in the caller hears from us.
                        if unsigned.lock().unwrap().is_none() {
                            let text = text.trim();
                            let line = json!({"level":"error", "from":"studio", "text":text});
                            closing.lock().unwrap().push(line);
                        }
                    } else if s == "ReniumBrowserWaiting" {
                        let _ = tx.send(Ok(Ready::BrowserWaiting(true)));
                    } else if s == "ReniumBrowserAnswered" {
                        let _ = tx.send(Ok(Ready::BrowserWaiting(false)));
                    } else if signing_in && s == "ReniumBrowserFailed" {
                        let _ = tx.send(Err("Studio's browser helper returned no sign-in link. \
                            Check RENIUM_BROWSER and run rodium --sign-in again."));
                    }
                }
            });
        }
        let pid = child.id();
        self.trace(format_args!("launched Studio pid={pid}"));
        self.process = Some(child);
        self.place = place;
        self.leave_note();
        let mut opening = json!({
            // Roblox can still refuse this Studio, and a newer one takes its place. rbx keeps the first
            // that `status` names.
            "preparing": "Roblox Studio is starting.",
            "place": self.place, "unsaved": false, "play": "Stopped",
            "logs": self.home.join("Library/Logs/Roblox"),
            "processes": [{ "pid": pid, "name": "edit" }]
        });
        if let Some(native) = &self.native_dir {
            opening["native_dir"] = json!(native);
        }
        *NOW.lock().unwrap() = opening;
        *EDITED.lock().unwrap() = self.home.join("edited");
        self.last_work = Instant::now();
        let mut idle = false;
        let mut waiting_for_browser = false;
        let mut version = Value::Null;
        loop {
            for ready in rx.try_iter() {
                let ready = ready.map_err(|why| self.names_account(why))?;
                if !self.came && !matches!(ready, Ready::Adapted) {
                    self.came = true;
                    if let Some(now) = NOW.lock().unwrap().as_object_mut() {
                        now.remove("preparing");
                    }
                }
                match ready {
                    Ready::Place => idle = true,
                    Ready::BrowserWaiting(waiting) => waiting_for_browser = waiting,
                    Ready::Adapted => self.adapted = true,
                    Ready::Failed(why) => {
                        self.quit();
                        let place = self.place.as_str().map(|path| format!("\"{path}\""));
                        let place = place.unwrap_or_else(|| self.place["placeId"].to_string());
                        return Err(format!("We could not open the place {place}. {why}"));
                    }
                }
            }
            if let Some(browser) = &mut self.browser {
                let helper = browser.try_wait().map_err(|e| e.to_string())?;
                if crate::INTERRUPTED.load(Ordering::Relaxed) {
                    // A pending prompt can be cancelled. A cached login or an
                    // answer already delivered to Studio may still be saving.
                    if !waiting_for_browser || helper.is_some_and(|s| s.success()) {
                        self.finish_startup();
                    }
                    return Err("interrupted".into());
                }
                if let Some(status) = helper
                    && !status.success()
                {
                    return Err(format!("Studio sign-in helper exited ({status})"));
                }
            }
            if idle && !version.is_null() {
                break;
            }
            if let Some(hello) = self.step(end)?
                && hello["side"] == "edit"
            {
                version = hello["engine"].clone();
                if let Some(id) = hello["user"].as_u64().filter(|id| *id > 0) {
                    self.account = Some(Account {
                        id,
                        name: accounts::note(&self.signed_in, id),
                        default: self.account.as_ref().is_none_or(|a| a.default),
                    });
                }
                if let Some(id) = hello["placeId"].as_u64() {
                    self.place = crate::opened(self.place.take(), id)?;
                }
                self.team = hello["team"] == true;
                self.joined = self.team.then(Instant::now);
            }
        }
        self.trace(format_args!("edit ready {version}"));
        let watch = json!({"watch":true, "joined":self.team});
        self.watches = self.editor(watch, end)?["watches"] == true;
        self.doubt();
        if let Some(copy) = restored {
            let _ = fs::write(self.home.join("edited"), "");
            // Studio makes no copy of its own before the next edit.
            let kind = copy.extension().unwrap_or_default().to_string_lossy();
            mac_room::saving(&self.home, &copy, &kind);
        }
        let mut now = NOW.lock().unwrap();
        now["engine"] = version;
        now["place"] = self.place.clone();
        if let Some(a) = &self.account {
            now["account"] = json!({ "id": a.id, "name": a.name });
        }
        if self.team {
            now["teamCreate"] = true.into();
        }
        drop(now);
        self.crowd.place = usage(pid).map_or(0, |r| r.ri_phys_footprint);
        self.last_work = Instant::now();
        Ok(())
    }

    /// Why another copy of Studio may open the place that this one did not. One that Roblox refuses
    /// starts itself again for the update, which studio.m ends, and leaves as if all were well.
    pub fn unusable(&self) -> Option<&'static str> {
        match self.ended?.success() {
            true => (!self.came).then_some(installed::REFUSED),
            false => Some(installed::FAILED),
        }
    }

    // Without a place there is no plugin that could end Studio.
    fn quit(&mut self) {
        let end = Instant::now() + Duration::from_secs(5);
        let _ = self.editor(json!({"press":true, "button":"fileExitAction"}), end);
        while self.gone.is_none() && self.step(end).is_ok() {}
    }

    // Startup can be renewing the saved sign-in when a short open expires.
    // Let the plugin reach its normal close channel. Count from launch unless
    // the user may have spent minutes in the browser.
    pub fn finish_startup(&mut self) {
        let start = if self.browser.is_some() {
            Instant::now()
        } else {
            self.last_work
        };
        let end = start + Duration::from_secs(30);
        if self.process.is_none() {
            return;
        }
        while self.next == 0 && !self.pending.contains_key("close") && self.step(end).is_ok() {}
    }

    fn check_edits(&mut self) {
        // Studio took these into its last copy of the place. They count again if that got nowhere.
        let saved = fs::remove_file(self.home.join("edited-saved")).is_ok();
        self.changed |= saved || self.home.join("edited").is_file();
        let mut now = NOW.lock().unwrap();
        if saved && now["teamCreate"].is_null() {
            now["unsaved"] = true.into();
        }
        drop(now);
        unsaved();
    }

    /// Studio counts changes anew when it is asked to save, before anything is written. If this driver
    /// dies meanwhile, or after a save that failed, Studio finds this note and keeps a copy (studio.m).
    fn saving(&mut self) {
        self.check_edits();
        if unsaved() {
            let _ = fs::write(self.home.join("saving"), "");
        }
    }

    fn arrived(&self) {
        let _ = fs::remove_file(self.home.join("saving"));
    }

    // A place counts as changed if the adapter doesn't know this Studio.
    fn doubt(&self) {
        if !self.watches {
            let _ = fs::write(self.home.join("edited"), "");
        }
    }

    fn poll(&mut self) -> Result<Option<Value>, String> {
        if let Some(status) = self
            .process
            .as_mut()
            .unwrap()
            .try_wait()
            .map_err(|e| e.to_string())?
        {
            if let Some(gone) = &self.gone {
                return Err(gone.clone());
            }
            self.trace(format_args!("Studio exited ({status})"));
            if status.code() == Some(78) && self.home.with_file_name("home").is_symlink() {
                return Err("Mac Studio cannot use a home link outside its sandbox. Keep home inside the bundle folder.".into());
            }
            self.ended = NOW.lock().unwrap()["engine"].is_null().then_some(status);
            self.trace_log();
            self.recover();
            return Err(self.over(format!("Studio exited ({status})")));
        }
        if let Some(why) = self.crowded() {
            return Err(why);
        }
        if let Some((pid, patience)) = &mut self.server_end
            && patience.over(|| process_worked(*pid))
        {
            self.server_end = None;
            // Its players see that and end too, but not one that hangs as well.
            self.end_programs();
            self.print(json!({"level":"error", "from":"engine",
                "text":"the server did not end the test, so it was closed"}));
        }
        // After a switch Studio opens the place again by itself. When another editor was first with
        // it, Studio can take that for a lost session as well: it writes a recovery copy and only
        // closes the place.
        let lost = {
            let mut lost = self.lost.lock().unwrap();
            let opens_again = self.ends_team && self.saves.lock().unwrap().file.is_none();
            if opens_again { None } else { lost.take() }
        };
        if let Some(why) = lost.filter(|_| self.team || self.ends_team) {
            self.trace(format_args!("Team Create ended: {why}"));
            self.check_edits();
            self.team = false;
            {
                let mut now = NOW.lock().unwrap();
                now.as_object_mut().unwrap().remove("teamCreate");
                now["unsaved"] = self.changed.into();
            }
            // The plugin goes with Edit, so its usual Stop reply may never
            // arrive. Ask Studio directly while it still has a test.
            if self.playing.is_some() {
                let end = Instant::now() + SERVER_END;
                self.tell_stop(true);
                self.end_scripts();
                while Instant::now() < end {
                    if self
                        .editor(json!({"endTest":true}), end)
                        .is_ok_and(|r| r["waiting"] == false)
                        || self.listen(Duration::from_millis(100)).is_err()
                    {
                        break;
                    }
                }
            }
            // Roblox makes no version of a session that somebody switches off. Studio writes a
            // recovery copy before it closes the place.
            let end = Instant::now() + Duration::from_secs(30);
            while self.saves.lock().unwrap().file.is_none() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(10));
            }
            self.recover();
            return Err(self.over(format!(
                "Team Create ended for this editor ({why}); open the place again and look whether \
                 its last changes are there"
            )));
        }
        self.read_boxes();
        self.end_unsigned();
        if self.heard.elapsed() > Duration::from_millis(100) {
            self.hear();
        }
        // Edit stays active in a multi-process test. No EditModeActive
        // transition tells us when a plugin's server or one player leaves.
        let count = self.peers.len();
        self.peers.retain(|(name, pid)| {
            if !gone(*pid) {
                return true;
            }
            if let Some(caller) = self.pending.remove(name) {
                self.replies.give(caller, Value::Null, None);
            }
            self.ready_players.remove(name);
            self.stands.retain(|s| s.0 != *pid);
            self.departed.push((name.clone(), *pid));
            false
        });
        if count != self.peers.len() {
            if self.peers.is_empty() && self.play_request.is_none() {
                self.ended();
            } else {
                self.report_peers();
            }
        }
        for (_, caller) in self
            .pending
            .extract_if(|_, c| c.at.elapsed() >= Duration::from_secs(8))
        {
            self.replies.give(caller, json!({}), None);
        }
        let (stream, _) = match self.listener.accept() {
            Ok(pair) => pair,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        let Some((mut response, number, again)) = incoming(&stream, &self.token) else {
            self.trace(format_args!("a message broke off"));
            return Ok(None);
        };
        let mut caller = Caller {
            stream,
            number,
            at: Instant::now(),
        };
        if let Some(why) = &again {
            self.trace(format_args!("a message came again ({why})"));
            if let Some(old) = self
                .pending
                .values_mut()
                .find(|c| c.number == caller.number)
            {
                *old = caller;
                return Ok(None);
            }
            match self.replies.again(caller) {
                Ok(()) => return Ok(None),
                Err(new) => caller = new,
            }
        }
        if let Some(number) = response["counted"].as_u64()
            && let Some(server) = response["pid"].as_u64()
        {
            if let Ok(mut list) = fs::OpenOptions::new()
                .append(true)
                .open(self.home.join("test-processes"))
            {
                let _ = list.write_all(format!("#{server}:{number}\n").as_bytes());
            }
            self.replies.give(caller, Value::Null, None);
            return Ok(None);
        }
        let native = if let Some(id) = response["ready"].as_u64() {
            Some(self.submit_bar(id, response["switch"] == true))
        } else if response["activate"] == true && self.playing == Some(PlayMode::Solo) {
            Some(self.editor(
                json!({"press":true, "button":"simulationToggleAccuratePlaySoloAction"}),
                Instant::now() + Duration::from_secs(2),
            ))
        } else if !response["gamepad"].is_null()
            || response["viewport"] == true
            || response["complete"] == true
        {
            let pid = response["pid"].as_u64().unwrap_or_default() as u32;
            self.gamepad |= pid == 0 && response["gamepad"].is_string();
            Some(self.editor_on(
                pid,
                response.take(),
                Instant::now() + Duration::from_secs(2),
            ))
        } else {
            None
        };
        if let Some(result) = native {
            let mut answer = result.unwrap_or_else(|e| json!({"error":e}));
            answer["native"] = true.into();
            self.replies.give(caller, answer, None);
            return Ok(None);
        }
        if response["ended"] == true {
            self.replies.give(caller, json!({"stray":self.stray}), None);
            if self.play_request.is_none() && self.peers.is_empty() {
                self.ended();
            }
            return Ok(None);
        }
        let mut side = response["side"]
            .as_str()
            .ok_or("missing Studio side")?
            .to_owned();
        // Keep the address already published while the player was loading.
        if side.starts_with("client")
            && let Some(pid) = response["pid"].as_u64().map(|n| n as u32)
        {
            if let Some((name, _)) = self.peers.iter().find(|p| p.1 == pid) {
                side.clone_from(name);
            } else if let Some((name, _)) =
                launches(&test_processes()).into_iter().find(|p| p.1 == pid)
            {
                side = name;
            }
        }
        // Edit speaks for Solo's client, also when the test has ended meanwhile.
        if side == "client"
            && self.playing.is_none()
            && (response["renew"] == true || again.is_some())
        {
            self.replies.give(caller, Value::Null, None);
            return Ok(None);
        }
        if let Some(news) = response["news"]
            .as_array_mut()
            .filter(|news| !news.is_empty())
        {
            self.hear();
            news.drain(..).for_each(|news| self.told(&side, news));
        }
        if let Some(id) = response["stray"].as_u64() {
            self.trace(format_args!("command {id} reached {side}"));
            self.stray = Some(id);
        }
        if let Some(runs) = response["runs"].as_bool() {
            self.edit_runs = runs;
        }
        if response["leaves"] == true && self.playing == Some(PlayMode::Solo) {
            self.left_by = sender(&caller.number).to_owned();
            self.leave_place();
        }
        if response["flush"] == true {
            self.replies.give(caller, Value::Null, None);
            return Ok(None);
        }
        if let Some(pid) = response["pid"].as_u64() {
            let pid = pid as u32;
            if !self.peers.iter().any(|(_, id)| *id == pid) {
                self.rest(false);
                if !matches!(self.playing, Some(PlayMode::Server { .. })) {
                    let clients = response["clients"].as_u64().unwrap_or(1) as u8;
                    let clients =
                        renium_ipc::PreparedServer::count(self.prepared_server.take(), clients);
                    self.playing = Some(PlayMode::Server { clients });
                }
                // Solo already has focus. Give a separate player focus on its first
                // message, saving a round trip through Edit and the player's scheduler.
                if side.starts_with("client") {
                    let _ = self.editor_on(
                        pid,
                        json!({"viewport":true, "focus":true}),
                        Instant::now() + Duration::from_secs(2),
                    );
                    // The test can end while Qt answers.
                    if self.playing.is_none() {
                        self.replies.give(caller, Value::Null, None);
                        return Ok(None);
                    }
                }
                self.relay |= side == "server" && self.play_request.is_none();
                self.peers.push((side.clone(), pid));
                self.arrived.insert(pid);
                // Players can finish starting out of order. "client" means
                // the first numbered player still here.
                self.peers.sort_by_key(|(name, _)| {
                    name.strip_prefix("client")
                        .and_then(|n| n.parse::<u32>().ok())
                });
                self.acted = Instant::now();
                self.report_peers();
            }
        } else if self.play_request.is_none()
            && (side == "client" && self.playing != Some(PlayMode::Solo)
                || self.playing.is_none() && (side == "server" || response["testing"] == true))
        {
            self.rest(false);
            // A script's test counts from its call. Its player tells that it isn't Run.
            let mode = if side == "client" {
                PlayMode::Solo
            } else {
                PlayMode::Run
            };
            self.client_comes = true;
            self.playing = Some(mode);
            self.acted = Instant::now();
            self.report_peers();
        }
        if side == "server" && response["run"] == true {
            self.client_comes = false;
        }
        if self.arrives() && sender(&caller.number) != self.left_by {
            match &side[..] {
                "stop" if !self.stopping => NOW.lock().unwrap()["play"] = "Starting".into(),
                "server" => self.arrives[0] = false,
                "client" if response["id"].is_null() && response["renew"] != true => {
                    self.arrives[1] = false
                }
                _ => {}
            }
            if !self.arrives() {
                self.report_peers();
            }
        }
        let finished = self.play_request.is_some_and(|id| response["id"] == id);
        if response["apart"] == true {
            // The editor's async call returns before its children exit.
            self.replies.give(caller, json!({}), None);
            self.play_request = self.play_request.filter(|_| !finished);
        } else if side.starts_with("client")
            && let Some(pid) = response["pid"].as_u64()
        {
            // All the players share one poll in Edit, but each still has to
            // finish its last command before it can take another.
            self.ready_players.insert(side, pid as u32);
            self.replies.give(caller, Value::Null, None);
        } else if sender(&caller.number) == self.left_by {
            // The last answer of a server that is no longer there.
            self.replies.give(caller, Value::Null, None);
        } else if let Some(old) = self.pending.insert(side, caller) {
            self.replies.give(old, json!({}), None);
        }
        // Solo's five outstanding polls fill Studio's HTTP pool. Edit can't
        // take commands during Solo, so let its plugin wait locally instead.
        if self.playing == Some(PlayMode::Solo)
            && let Some(caller) = self.pending.remove("edit")
        {
            self.replies.give(caller, json!({}), None);
        }
        if self.relay
            && let Some(caller) = self.pending.remove("edit")
        {
            self.relay = false;
            self.replies.give(caller, json!({"relay":true}), None);
        }
        if let Some(id) = response["id"].as_u64() {
            self.trace(format_args!(
                "reply {id} error={}",
                response["error"].is_string()
            ));
            self.last_work = Instant::now();
        }
        if finished && self.peers.is_empty() {
            self.ended();
        }
        Ok(Some(response))
    }

    /// Its player goes to another place of the experience, or the test ends. What still waits for work
    /// belongs to the place before.
    fn leave_place(&mut self) {
        self.arrives = [true; 2];
        self.moves += 1;
        self.asked.retain(|(side, _)| side == "edit");
        self.access.retain(|(side, _)| side == "edit");
        self.server_view = false;
        for shot in self.shots.iter_mut().filter(|s| s.test && s.pid == 0) {
            shot.left = true;
        }
        for side in ["server", "stop", "client"] {
            if let Some(caller) = self.pending.remove(side) {
                self.replies.give(caller, Value::Null, None);
            }
        }
        self.report_peers();
    }

    fn arrives(&self) -> bool {
        self.arrives != [false; 2]
    }

    fn report_peers(&self) {
        self.trace(format_args!(
            "play {:?} peers {:?}",
            self.playing, self.peers
        ));
        let mut now = NOW.lock().unwrap();
        if self.playing.is_some() {
            now.as_object_mut().unwrap().remove("ended");
        }
        let processes = now["processes"].as_array_mut().unwrap();
        processes.truncate(1);
        processes.extend(
            self.peers
                .iter()
                .map(|(name, pid)| json!({"name":name, "pid":pid})),
        );
        now["play"] = match self.playing {
            None => "Stopped".into(),
            Some(_) if self.arrives() => "Stopping".into(),
            Some(mode) => format!("Running({mode:?})").into(),
        };
        drop(now);
        self.tell_stands();
    }

    fn ended(&mut self) {
        self.hear();
        self.asked.retain(|(side, _)| side == "edit");
        // What the test still said must not be heard after it.
        self.read_boxes();
        self.boxes.retain(|(pid, _)| *pid == 0);
        self.stands.clear();
        self.access.retain(|(side, _)| side == "edit");
        if fs::remove_file(self.home.join("discarded-scripts")).is_ok() {
            self.print(json!({"level":"warning", "from":"studio",
                "text":"Discarded script changes made during Play. Use stop with keepScripts set to true to keep them in Edit."}));
        }
        self.playing = None;
        self.server_end = None;
        self.looks.clear();
        self.server_view = false;
        self.arrives = [false; 2];
        self.play_request = None;
        // Edit can still be waiting on behalf of a client that just left.
        for (_, caller) in self
            .pending
            .extract_if(|name, _| name != "edit" && name != "close" && name != "players")
        {
            self.replies.give(caller, Value::Null, None);
        }
        self.ready_players.clear();
        self.peers.clear();
        self.report_peers();
        if std::mem::take(&mut self.gamepad) {
            let _ = self.editor(
                json!({"gamepad":false}),
                Instant::now() + Duration::from_secs(2),
            );
        }
    }

    fn step(&mut self, end: Instant) -> Result<Option<Value>, String> {
        if let Some(reply) = self.deferred.pop_front() {
            return Ok(Some(reply));
        }
        self.step_for(end, 100)
    }

    // The polling interval can pass while this thread is off the CPU.
    // Only the request's deadline ends the wait.
    fn step_for(&mut self, end: Instant, ms: u64) -> Result<Option<Value>, String> {
        let left = end
            .checked_duration_since(Instant::now())
            .ok_or("timed out")?;
        self.listen(left.min(Duration::from_millis(ms)))
    }

    fn listen(&mut self, left: Duration) -> Result<Option<Value>, String> {
        // A `play` has nothing to finish once somebody stops its test.
        let grace = match self.begins {
            true => Duration::ZERO,
            false => listen::STOP_GRACE,
        };
        // A script's test shows here only once its server speaks. Its programs are there before.
        let tests = self.playing.is_some()
            || !listen::STOPS.lock().unwrap().is_empty()
                && (self.programs()).any(|pid| self.owns_test_process(pid as i32));
        crate::check_stop(self.asker, tests.then_some(grace))?;
        self.leave_press()?;
        let mut watch = libc::pollfd {
            fd: self.listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let ms = left.as_nanos().div_ceil(1_000_000).min(100);
        // SAFETY: watch contains a borrowed descriptor and lives through this call.
        unsafe {
            libc::poll(&mut watch, 1, ms as i32);
        }
        self.poll()
    }

    fn rest(&mut self, idle: bool) {
        if self.resting != idle && self.activity.write_at(&[idle as u8], 0).is_ok() {
            self.trace(format_args!("idle={idle}"));
            self.resting = idle;
        }
    }

    fn wants_place(&mut self) {
        self.asks = self.asks.wrapping_add(1);
        let _ = self.activity.write_at(&[self.asks], 1);
    }

    fn number(&mut self, work: &mut Value, target: impl std::fmt::Display) {
        self.next += 1;
        if self.trace.is_some() {
            let keys = work.as_object().unwrap().keys().collect::<Vec<_>>();
            self.trace(format_args!("{target} request {} {keys:?}", self.next));
        }
        work["id"] = self.next.into();
    }

    fn ask(&mut self, side: &str, mut work: Value, end: Instant) -> Result<u64, String> {
        self.wants_place();
        self.rest(false);
        let caller = loop {
            let left = end
                .checked_duration_since(Instant::now())
                .ok_or("timed out before Studio received the request")?;
            if let Some(caller) = self.pending.remove(side) {
                break caller;
            }
            if let Some(&pid) = self.ready_players.get(side)
                && let Some(caller) = self.pending.remove("players")
            {
                self.ready_players.remove(side);
                work["player"] = pid.into();
                break caller;
            }
            self.listen(left)?;
            if side == "stop" {
                self.playing.ok_or("the test has ended")?;
            } else if side != "close" {
                let pid = self.target(Some(side))?.1;
                self.stood(Some(pid)).map_or(Ok(()), Err)?;
            }
        };
        self.number(&mut work, side);
        self.replies.give(caller, work, Some(end));
        Ok(self.next)
    }

    // The local plugin signals when the result event exists. Only the
    // caller's source goes to Studio, never code supplied by a plugin.
    fn submit_bar(&mut self, id: u64, switch: bool) -> Result<Value, String> {
        let (_, pid, source, end) = self
            .bar
            .take_if(|bar| bar.0 == id && Instant::now() < bar.3)
            .ok_or("command expired")?;
        let switch = switch && self.playing == Some(PlayMode::Solo);
        let result = self.editor_on(pid, json!({"bar":source, "switch":switch}), end)?;
        // Studio enables the Solo toggle a moment after both sides appear. The plugin asks again
        // then, unless its place has gone meanwhile.
        if result["waiting"] == true {
            self.bar = Some((id, pid, source, end));
        }
        Ok(result)
    }

    pub fn local_secrets(
        &mut self,
        op: PlaceSecurity,
        until: Instant,
    ) -> Result<Vec<[String; 2]>, String> {
        if self.playing.is_some() {
            return Err(crate::secrets::IN_TEST.into());
        }
        let left = until.saturating_duration_since(Instant::now());
        let text = self.evaluate_text(json!({"secrets":op}), Some("edit"), left, None)?;
        serde_json::from_str(&text).map_err(|e| e.to_string())
    }

    pub fn complete(&mut self, timeout: Duration) -> Result<Value, String> {
        if self.playing.is_some() {
            return Err("Script completions are available in Edit".into());
        }
        let mut reply = self.evaluate(
            json!({"complete":timeout.as_secs_f64()}),
            Some("edit"),
            timeout,
            None,
        )?;
        // Luau drops nil fields. The other hosts use null for a suggestion without an edit.
        for item in reply["items"].as_array_mut().unwrap() {
            item.as_object_mut()
                .unwrap()
                .entry("textEdit")
                .or_insert(Value::Null);
        }
        Ok(reply)
    }

    pub fn run(
        &mut self,
        code: &str,
        on: Option<&str>,
        timeout: Duration,
    ) -> Result<Box<RawValue>, String> {
        let end = Instant::now() + timeout;
        let result = loop {
            let left = end.saturating_duration_since(Instant::now());
            let solo = self.playing == Some(PlayMode::Solo);
            let result = self.evaluate_text(
                json!({"bar":left.as_secs_f64(), "solo":solo}),
                on,
                left,
                Some(code),
            );
            // Studio never got to this code, so it is for the place that the player goes to.
            let missed = self.bar.is_some() && matches!(&result, Err(e) if e == crate::LEFT);
            if !missed || Instant::now() >= end {
                break result;
            }
        };
        self.commands = false;
        let ended = self.end_commands();
        // Until the plugin signals ready, the source lives only here.
        // Drop it even on interruption, before a late signal can take it.
        if self.bar.take().is_some() && matches!(&result, Err(e) if e == "timed out") {
            return Err("timed out before Studio received the code".into());
        }
        if ended && matches!(&result, Err(e) if e == "timed out") {
            return Err(
                "timed out, and Studio ended the code, which ran on without a pause".into(),
            );
        }
        RawValue::from_string(result?).map_err(|e| e.to_string())
    }

    /// Studio starts a test's client after its server and shows the client then. Code entered
    /// for the server in between ends up at the client, so whoever asks for either waits.
    pub fn await_client(&mut self, on: Option<&str>, timeout: Duration) -> Result<(), String> {
        let end = Instant::now() + timeout;
        // A script can return before EditModeActive changes. When the caller
        // names a test side, ask Studio whether its first poll is still to come.
        while self.playing.is_none() && on.is_some() && self.testing(end)? {
            self.step_for(end, 20)?;
        }
        while self.playing == Some(PlayMode::Run) && self.client_comes {
            self.step(end)
                .map_err(|why| format!("{why} while the client was starting"))?;
            self.stood(None).map_or(Ok(()), Err)?;
        }
        let side = on.unwrap_or("client");
        if matches!(self.playing, Some(PlayMode::Server { .. }))
            && self.target(on).is_err()
            && let Some((_, pid)) = launches(&test_processes())
                .into_iter()
                .find(|(name, _)| name == side || (side == "client" && name.starts_with("client")))
        {
            while !self.arrived.contains(&pid) && !gone(pid) && self.playing.is_some() {
                self.step(end)
                    .map_err(|why| format!("{why} while {side} was loading"))?;
            }
        }
        Ok(())
    }

    pub fn wait_side(&self, on: Option<&str>) -> Result<String, String> {
        self.target(on).map(|(side, _)| side.to_owned())
    }

    fn target<'a>(&'a self, on: Option<&'a str>) -> Result<(&'a str, u32), String> {
        if matches!(self.playing, Some(PlayMode::Server { .. })) {
            if on == Some("edit") {
                return Ok(("edit", 0));
            }
            let side = on.unwrap_or("client");
            return self
                .peers
                .iter()
                .find(|(name, _)| name == side || (side == "client" && name.starts_with("client")))
                .map(|(name, pid)| (name.as_str(), *pid))
                .ok_or_else(|| format!("no {side} runs here"));
        }
        let side = match on {
            Some("client1") => "client",
            Some(s) => s,
            None if self.playing.is_none() => "edit",
            None if self.playing == Some(PlayMode::Solo) => "client",
            None => "server",
        };
        if side == "edit" && self.playing.is_some() {
            return Err(
                "this test runs in the edited place's program: ask its server or client".into(),
            );
        }
        if (side == "edit") != self.playing.is_none()
            || side == "client" && self.playing == Some(PlayMode::Run)
            || !matches!(side, "edit" | "server" | "client")
        {
            return Err(format!("no {side} runs here"));
        }
        Ok((side, 0))
    }

    fn evaluate(
        &mut self,
        work: Value,
        on: Option<&str>,
        timeout: Duration,
        command: Option<&str>,
    ) -> Result<Value, String> {
        let text = self.evaluate_text(work, on, timeout, command)?;
        serde_json::from_str(&text).map_err(|e| e.to_string())
    }

    fn evaluate_text(
        &mut self,
        work: Value,
        on: Option<&str>,
        timeout: Duration,
        command: Option<&str>,
    ) -> Result<String, String> {
        let end = Instant::now() + timeout;
        // Compiled inside the command bar of Edit, even syntax errors come back through the result
        // event. Play disables loadstring, and so does a place where something looked up
        // NetworkClient. There the code runs as it is.
        if let Some(code) = command
            && self.target(on)?.0 == "edit"
        {
            let compiled = format!(
                r#"local ready, code, wrong = pcall(loadstring, {code:?}, "=CommandBar")
if not ready then error({NOT_COMPILED:?}, 0) end
return assert(code, wrong)()"#
            );
            let done = self.evaluate_code(work.clone(), on, end, Some(&compiled));
            if !matches!(&done, Err(e) if e.starts_with(NOT_COMPILED)) {
                return done;
            }
        }
        self.evaluate_code(work, on, end, command)
    }

    fn evaluate_code(
        &mut self,
        work: Value,
        on: Option<&str>,
        end: Instant,
        command: Option<&str>,
    ) -> Result<String, String> {
        while on != Some("edit") && self.arrives() {
            let starting = "while the place that the player went to was starting";
            self.step(end).map_err(|why| format!("{why} {starting}"))?;
            if self.playing.is_none() {
                return Err(format!("the test ended {starting}"));
            }
            self.stood(None).map_or(Ok(()), Err)?;
        }
        let (side, pid) = self.target(on)?;
        let side = side.to_owned();
        let switches_view = command.is_some() || work["activate"].is_number();
        let id = self.ask(&side, work, end)?;
        let moves = self.moves;
        if let Some(code) = command {
            let source = format!(
                r#"--[[Renium]] local function user(...) {code}
end
local reply = game:GetService("StudioTestService"):FindFirstChild("ReniumCommand{id}")
if not reply then game:GetService("StudioTestService"):SetAttribute("ReniumStray", {id}) return end
reply:SetAttribute("Begun", true)
{PLAIN}
local values = table.pack(xpcall(user, function(e) return debug.traceback(tostring(e), 2) end))
if not values[1] then reply:Fire(false, values[2]) return end
local told, out = pcall(function()
    local size = 0
    for i = 2, values.n do
        values[i] = game:GetService("HttpService"):JSONEncode(plain(values[i], {{}}))
        size += #values[i]
        if size > 0x10000000 then error("it is over 256 MB", 0) end
    end
    return "[" .. table.concat(values, ",", 2, values.n) .. "]"
end)
if not told then
    out = "what it returned cannot be told: " .. if type(out) == "string" then plain(out, {{}}) else type(out)
end
reply:Fire(told, out)"#
            );
            self.bar = Some((id, pid, source, end));
            // One that has asked by now is older than this.
            self.end_commands();
            self.commands = true;
        }
        loop {
            if let Some(mut answer) = self.step(end)?
                && answer["id"] == id
            {
                if switches_view && self.playing == Some(PlayMode::Solo) {
                    self.server_view = side == "server";
                }
                if let Some(error) = answer["error"].as_str() {
                    return Err(error.into());
                }
                return match answer["values"].take() {
                    Value::String(values) => Ok(values),
                    _ => Err("missing Luau result".into()),
                };
            }
            // An Edit script can itself start and await a test. Only its
            // players and server disappear when that test ends.
            if side != "edit" {
                if self.moves != moves && !self.arrives() && self.playing.is_some() {
                    return Err(crate::LEFT.into());
                }
                if self.target(Some(&side)).is_err() {
                    return Err(if self.playing.is_none() {
                        "the test ended before the code did".into()
                    } else {
                        format!("{side} left the test before the code ended")
                    });
                }
            } else if self.stray == Some(id) {
                return Err("the test started before the code ran".into());
            }
            self.stood(Some(pid)).map_or(Ok(()), Err)?;
        }
    }

    fn server_room(&self, clients: u8, running: usize) -> Result<(), String> {
        crate::server_room(
            clients,
            running,
            self.crowd.place,
            mac_room::available(),
            320,
        )
    }

    pub fn prepare(
        &mut self,
        mode: &str,
        folder: Option<&Path>,
        clients: Option<u8>,
    ) -> Result<(), String> {
        if let Some(clients) = clients
            && folder.is_none()
            && matches!(self.playing, Some(PlayMode::Server { .. }))
        {
            return self.server_room(clients, self.peers.len());
        }
        if self.playing.is_some() {
            return Err(RUNNING.into());
        }
        if let Some(clients) = clients {
            self.server_room(clients, 0)?;
        }
        let copy = crate::trial::prepare(&self.home, folder)?;
        let solo = copy.is_some() && mode == "solo";
        let result = self.editor(
            json!({"wake":true, "testCopy":copy.as_ref().map(|dir| dir.path()), "solo":solo}),
            Instant::now() + Duration::from_secs(5),
        )?;
        if copy.is_some() && result[if solo { "soloTestCopy" } else { "testCopy" }] != true {
            return Err("this Studio cannot prepare a test copy".into());
        }
        self.test_copy = copy;
        self.prepared_server = clients.map(renium_ipc::PreparedServer::new);
        if self.test_copy.is_none() && clients.is_none() {
            self.evaluate(
                json!({"prepare":mode == "run"}),
                Some("edit"),
                Duration::from_secs(5),
                None,
            )?;
        }
        Ok(())
    }

    pub fn play(&mut self, mode: PlayMode, timeout: Duration) -> Result<bool, String> {
        self.begins = true;
        let end = Instant::now() + timeout;
        let mut over = self.begin(mode, end);
        while over.as_ref().is_err_and(|e| e == NO_TEST) && Instant::now() + crate::AGAIN < end {
            std::thread::sleep(crate::AGAIN);
            let way = self.await_way(mac_way::Search::new(end));
            over = way.and_then(|()| self.begin(mode, end));
        }
        // A game that ends its test at once has a server and players that still close then,
        // and some of them have not spoken yet. A request behind this one would meet them.
        let end = end.min(Instant::now() + Duration::from_secs(10));
        while over == Ok(true)
            && (self.playing.is_some()
                || self
                    .programs()
                    .any(|pid| self.owns_test_process(pid as i32)))
            && self.step_for(end, 20).is_ok()
        {}
        self.begins = false;
        over
    }

    /// Waits for the last server test to leave. A script has its result before that, and some of
    /// its programs speak only then.
    fn alone(&mut self, end: Instant) -> Result<(), String> {
        while matches!(self.playing, Some(PlayMode::Server { .. }))
            && test_processes().lines().any(|s| s == "ending")
        {
            self.step(end)?;
        }
        match self.playing {
            Some(_) => Err(RUNNING.into()),
            None => Ok(()),
        }
    }

    fn begin(&mut self, mode: PlayMode, end: Instant) -> Result<bool, String> {
        self.alone(end)?;
        if self.edit_runs && matches!(mode, PlayMode::Solo | PlayMode::Run) {
            return Err(EDIT_RUNS.into());
        }
        self.output.begin_play();
        self.copy_plugins();
        self.prepared_server = None;
        self.arrived = self.programs().collect();
        let earlier = self.arrived.len();
        // StudioTestService requires an argument that ordinary Solo and Run don't supply.
        let id = match mode {
            PlayMode::Solo | PlayMode::Run => {
                let action = if mode == PlayMode::Solo {
                    "simulationPlayAction"
                } else {
                    "simulationRunAction"
                };
                // Studio takes no start while it still puts the last test away.
                while let Err(error) = self.editor(json!({"press":true, "button":action}), end) {
                    if error != "the plugin button is unavailable" || Instant::now() >= end {
                        return Err(error);
                    }
                    self.step_for(end, 20)?;
                    // Nor beside the test of a script that came first.
                    self.alone(end)?;
                }
                None
            }
            PlayMode::Server { clients } => {
                // StudioTestService starts a server without pressing Play in the editor.
                self.server_room(clients, 0)?;
                let clients = renium_ipc::initial_players(clients);
                if self.watches
                    && self.editor(json!({"recover":true, "clients":clients}), end)?["testing"]
                        == true
                {
                    return Err(RUNNING.into());
                }
                Some(self.ask("edit", json!({"clients":clients}), end)?)
            }
            PlayMode::Here => return Err("Play Here is unavailable in Mac Studio".into()),
        };
        self.play_request = id;
        self.unsigned.lock().unwrap().take();
        self.client_comes = false;
        self.playing = Some(mode);
        NOW.lock().unwrap()["play"] = "Starting".into();
        let mut extra = match mode {
            PlayMode::Server { clients } if clients > renium_ipc::PLAYERS_PER_CALL => Some(clients),
            _ => None,
        };
        while !self.pending.contains_key("server")
            || self.arrives()
            || (mode == PlayMode::Solo && !self.pending.contains_key("client"))
            || matches!(mode, PlayMode::Server { clients } if self.arrived.len() - earlier <= usize::from(clients))
        {
            let unsigned = self.unsigned.lock().unwrap().take();
            if let Some(failure) = unsigned {
                self.end_programs();
                let _ = self.stop(Duration::from_secs(10));
                return Err(self.names_account(failure.message(true)));
            }
            if let Some(answer) = self.step(end)?
                && id.is_some_and(|id| answer["id"] == id)
            {
                if let Some(error) = answer["error"].as_str() {
                    return Err(error.into());
                }
                return Ok(true);
            }
            if self.playing.is_none() {
                // Solo with a refused copy ends before either side has spoken.
                if self
                    .test_copy
                    .take_if(|dir| {
                        !dir.path().is_dir() || dir.path().join(renium_ipc::REFUSED_COPY).exists()
                    })
                    .is_some()
                {
                    return Err("the test copy was cancelled".into());
                }
                return Ok(true);
            }
            if let Some(why) = self.stood(None) {
                self.report_peers();
                return Err(why);
            }
            // A player can leave before it has said anything.
            if self.pending.contains_key("server") {
                let left: Vec<_> = self.programs().filter(|&pid| gone(pid)).collect();
                self.arrived.extend(left);
                if let Some(clients) = extra
                    && self.arrived.len() - earlier
                        > usize::from(renium_ipc::initial_players(clients))
                {
                    extra = None;
                    self.add_players(clients, end)?;
                }
            }
        }
        self.acted = Instant::now();
        self.report_peers();
        Ok(false)
    }

    /// Ends the server and players of a test, also those that have not come.
    fn end_programs(&self) -> bool {
        let mut ended = false;
        for pid in self.programs() {
            ended |= self.end_program(pid as i32);
        }
        ended
    }

    /// A program of a test that has no answer from Roblox about signing in stands at an alert, which nobody
    /// sees here. `play` begins such a test anew. One that a script started ends and says why.
    fn end_unsigned(&mut self) {
        if self.begins || NOW.lock().unwrap()["engine"].is_null() {
            return;
        }
        let Some(failure) = self.unsigned.lock().unwrap().take() else {
            return;
        };
        let here = |pid| self.peers.iter().any(|p| p.1 == pid);
        let stand: Vec<_> = (self.programs())
            .filter(|&pid| !here(pid) && self.owns_test_process(pid as i32))
            .collect();
        for &pid in &stand {
            self.end_program(pid as i32);
        }
        if !stand.is_empty() {
            let why = self.names_account(failure.message(true));
            self.print(json!({"level":"error", "from":"engine", "text":why}));
        }
    }

    /// The server and players that have a folder.
    fn programs(&self) -> impl Iterator<Item = u32> + use<> {
        let folders = fs::read_dir(&self.home).into_iter().flatten().flatten();
        folders.filter_map(|entry| {
            let name = entry.file_name();
            name.to_str()?.strip_prefix('p')?.parse().ok()
        })
    }

    fn end_program(&self, pid: i32) -> bool {
        // SAFETY: only signal this test's own process.
        self.owns_test_process(pid) && unsafe { libc::kill(pid, libc::SIGKILL) == 0 }
    }

    fn owns_test_process(&self, pid: i32) -> bool {
        // Another editor's test can have both the same executable and a recycled PID.
        // testHome records the kernel's start time before any plugin runs.
        let Ok(started) = fs::read_to_string(self.directory(pid as u32).join("started")) else {
            return false;
        };
        pid > 0
            && is_studio(pid as u32) == Some(true)
            && usage(pid as u32).is_some_and(|r| r.ri_proc_start_abstime.to_string() == started)
    }

    fn testing(&mut self, end: Instant) -> Result<bool, String> {
        Ok(self.editor(json!({"testing":true}), end)?["testing"] == true)
    }

    /// A script's server test shows here only once its server speaks. Studio writes the place and
    /// starts the server before that. True when this ended the test without one.
    fn await_asked(&mut self, end: Instant) -> Result<bool, String> {
        let mut ended = false;
        while self.playing.is_none() {
            let soon = end.min(Instant::now() + Duration::from_secs(2));
            if !self.testing(soon).unwrap_or(false) {
                return Ok(ended);
            }
            // No server comes while somebody changes its copy. Without this folder Studio refuses the start.
            // And the game has nothing to save in a program that has not spoken.
            // Count the programs we end. A server can start between two scans.
            ended |= self.end_copy() | self.end_programs();
            self.step_for(end, 20)?;
        }
        Ok(false)
    }

    pub fn stop_with_scripts(&mut self, timeout: Duration, keep: bool) -> Result<(), String> {
        let end = Instant::now() + timeout;
        if self.await_asked(end)? {
            return Ok(());
        }
        if self.playing.is_none() {
            return Err("no test session is running".into());
        }
        let timeout = end.saturating_duration_since(Instant::now());
        if !keep {
            return self.stop(timeout);
        }
        let answer = self.home.join("keep-scripts");
        fs::write(&answer, []).map_err(|e| e.to_string())?;
        let result = self.stop(timeout);
        let _ = fs::remove_file(answer);
        result
    }

    // Studio's process is about to end. A picture's renderer has to go first:
    // without Studio's scheduler, destroying it crashes now and then.
    fn release(&mut self, pid: u32) {
        let end = Instant::now() + Duration::from_secs(1);
        while self.adapted
            && self
                .editor_on(pid, json!({"release":true}), end)
                .is_ok_and(|r| r["waiting"] == true)
        {
            let _ = self.listen(Duration::from_millis(10));
        }
    }

    fn stop(&mut self, timeout: Duration) -> Result<(), String> {
        if self.playing.is_none() {
            return Ok(());
        }
        self.stopping = true;
        if self.server_end.is_none()
            && let Some(&(_, pid)) = self.peers.iter().find(|(name, _)| name == "server")
        {
            self.server_end = Some((pid, Patience::new(SERVER_END, process_worked(pid))));
        }
        self.tell_stop(true);
        self.end_scripts();
        let result = self.end_play(timeout);
        self.stopping = false;
        self.tell_stop(false);
        // A script can come to its end before the answer about it is read.
        let _ = fs::remove_file(self.directory(0).join("answer"));
        result
    }

    /// Whether Studio's main thread still takes requests.
    fn answers(&mut self, limit: Duration) -> bool {
        let Some(pid) = self.process.as_ref().map(Child::id) else {
            return false;
        };
        let mut patience = Patience::new(limit, process_worked(pid));
        while !patience.over(|| process_worked(pid)) {
            let end = Instant::now() + Duration::from_secs(1);
            match self.editor(json!({"release":true}), end) {
                Err(e) if e.starts_with("timed out") => (),
                result => return !result.is_err_and(|e| e == ENDED),
            }
        }
        false
    }

    /// Until its folder is gone, Studio waits for whoever changes the test's copy.
    fn end_copy(&mut self) -> bool {
        self.test_copy
            .take_if(|copy| copy.path().join(crate::trial::ASKED).exists())
            .is_some()
    }

    fn end_play(&mut self, timeout: Duration) -> Result<(), String> {
        let mut end = Instant::now() + timeout;
        // EndTest tears down the children's Metal layers and audio units.
        // Let them complete the current frame and close the WAV first.
        if self.shots.iter().any(|s| s.test) {
            let until = end.min(Instant::now() + Duration::from_secs(2));
            let _ = self.finish_matching(|s| s.test, until);
            while Instant::now() < until
                && self
                    .shots
                    .iter()
                    .any(|s| s.test && !s.prefix.with_extension("json").exists())
            {
                self.step(end)?;
            }
        }
        let mut waits = matches!(self.playing, Some(PlayMode::Server { .. }));
        while self.playing.is_some() && !self.pending.contains_key("stop") {
            self.end_copy();
            let step = self.step(end);
            if step.is_err() && self.peers.is_empty() && std::mem::take(&mut waits) {
                // The server did not come at all. Without it Studio ends the test.
                self.end_programs();
                end = Instant::now() + Duration::from_secs(10);
            } else {
                step?;
            }
        }
        // EndTest can disconnect a busy player before Edit forwards Stop.
        // If a command took the player's poll, use Edit's independent poll.
        // It can take a script timeout to renew and another to forward.
        let now = Instant::now();
        let budget = end.saturating_duration_since(now) * 2 / 3;
        let until = now + budget.min(Duration::from_secs(20));
        let mut sent = false;
        while self.playing == Some(PlayMode::Solo)
            && !self.pending.contains_key("client")
            && let Some(left) = until.checked_duration_since(Instant::now())
        {
            if let Some(caller) = self.pending.remove("close") {
                self.replies
                    .give(caller, json!({"stopping":true}), Some(until));
                sent = true;
            }
            self.listen(left)?;
            if sent && self.pending.contains_key("close") {
                break;
            }
        }
        if self.playing.is_some() {
            for pid in self.peers.iter().map(|p| p.1).collect::<Vec<_>>() {
                self.release(pid);
            }
            // A test that ends by itself just now takes along what Edit waited with for a Stop.
            if let Err(error) = self.ask("stop", json!({"stop":true}), end)
                && self.playing.is_some()
            {
                return Err(error);
            }
        }
        while self.playing.is_some() {
            // The first one had gone with the player, who is in another place now.
            if self.pending.contains_key("stop")
                && let Err(error) = self.ask("stop", json!({"stop":true}), end)
                && self.playing.is_some()
            {
                return Err(error);
            }
            // A command or a poll renewal can still be on its way from Solo's client.
            if self.playing == Some(PlayMode::Solo)
                && let Some(caller) = self.pending.remove("client")
            {
                self.replies
                    .give(caller, json!({"stopping":true}), Some(end));
            }
            self.step(end)?;
        }
        Ok(())
    }

    pub fn wait(&mut self, duration: Duration) -> Result<(), String> {
        self.rest(false);
        let end = Instant::now() + duration;
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            self.listen(left)?;
        }
        self.last_work = Instant::now();
        Ok(())
    }

    pub fn yield_room(&mut self) -> Option<String> {
        // A pending edit request means the plugin has finished the last command.
        // Keep Play, explicit waits and Luau that outlives a timeout running.
        if self.playing.is_none()
            && self.shots.is_empty()
            && self.pending.contains_key("edit")
            && self.last_work.elapsed() >= Duration::from_secs(2)
        {
            self.rest(true);
        }
        if self.playing.is_none() && self.pending.contains_key("edit") {
            self.count_grown();
        }
        let failed = self.poll().err();
        self.hear();
        let saves = self.saves.lock().unwrap();
        let over = saves.file.is_some() || saves.failed();
        drop(saves);
        // Whoever asked for this save heard that it may still finish.
        if over
            && failed.is_none()
            && self.copying.is_some()
            && let Some(path) = self.late.take()
        {
            let _ = self.save(path, Duration::from_secs(20));
        }
        self.give_back().or(failed)
    }

    /// Take over what was printed since the last time.
    fn hear(&mut self) {
        self.heard = Instant::now();
        let mut lines = Vec::new();
        let gone = self.departed.iter();
        for (name, pid) in std::iter::once(&(String::new(), 0))
            .chain(gone)
            .chain(&self.peers)
        {
            let path = self.directory(*pid).join("lines");
            for line in self.printed.entry(*pid).or_default().read(&path) {
                match line.from {
                    "looks" => self.looks.extend(line.text.parse::<u64>()),
                    "trust" => self.distrusts = line.text.is_empty(),
                    "trace" => self.trace(format_args!("web: {}", line.text)),
                    _ => (),
                }
                if matches!(line.from, "looks" | "trust" | "trace") {
                    continue;
                }
                let from = if *pid == 0 || line.from == "studio" {
                    line.from
                } else {
                    name
                };
                lines.push((
                    line.at,
                    json!({"level":line.level, "from":from, "text":line.text}),
                ));
            }
        }
        lines.sort_by_key(|(at, _)| *at);
        lines.into_iter().for_each(|(_, line)| self.print(line));
        if !self.looks.is_empty()
            && let Some(caller) = self.pending.remove("server")
        {
            let looks = std::mem::take(&mut self.looks);
            self.replies.give(caller, json!({"looks":looks}), None);
        }
        let last = std::mem::take(&mut *self.closing.lock().unwrap());
        last.into_iter().for_each(|line| self.print(line));
    }

    pub fn print(&mut self, line: Value) {
        self.output.print(line)
    }

    pub fn input(
        &mut self,
        events: &str,
        panel: Option<&str>,
        on: Option<&str>,
        until: Instant,
    ) -> Result<(), String> {
        if self.playing.is_none() && panel.is_none() && on != Some("edit") {
            return Err("no test is running. Use on edit for the edited place".into());
        }
        // Studio connects the Edit camera to the controller on the first
        // rendered frame. The connection survives releasing the renderer.
        if on == Some("edit") && panel.is_none() && !self.camera {
            self.editor(json!({"camera":true}), until)?;
            self.camera = true;
        }
        self.act(events, panel, on, until).map(drop)
    }

    pub fn look(
        &mut self,
        panel: Option<&str>,
        on: Option<&str>,
        timeout: Duration,
    ) -> Result<Value, String> {
        self.act(r#"[{"look":true}]"#, panel, on, Instant::now() + timeout)
    }

    fn act(
        &mut self,
        events: &str,
        panel: Option<&str>,
        on: Option<&str>,
        until: Instant,
    ) -> Result<Value, String> {
        let left = || until.saturating_duration_since(Instant::now());
        let mut work = json!({"input":events});
        let mut target = on;
        if let Some(name) = panel {
            let side = on.unwrap_or(self.plugin_on());
            work["panel"] = self.open_panel(name, side, left())?["id"].take();
            target = Some(side);
        } else if self.playing == Some(PlayMode::Solo) {
            work["activate"] = left().as_secs_f64().into();
        }
        self.evaluate(work, target, left(), None)
    }

    pub fn capture(&mut self, c: Capture<'_>, on: Option<&str>) -> Result<u64, String> {
        let on = on.or_else(|| (!c.panel.is_empty()).then(|| self.plugin_on()));
        // A draw leaves no picture, so without a size it takes the view as it is.
        let keep = c.path.is_empty() && c.width == 0 && c.height == 0;
        let dimension = |n, default| if n == 0 { default } else { n };
        let w = dimension(c.width, self.size.0);
        let h = dimension(c.height, self.size.1);
        if w.min(h) == 0 || w.max(h) > 16384 {
            return Err("a picture takes 1 to 16384 pixels per side".into());
        }
        let until = Instant::now() + renium_headless::limit(&c);
        // Studio draws one side of Solo, which a command on the other side switches.
        let solo = self.playing == Some(PlayMode::Solo) && c.panel.is_empty();
        let server = solo && on == Some("server");
        if solo {
            // Before the first frame we can still switch to the new place.
            loop {
                let left = until.saturating_duration_since(Instant::now());
                let limit = left.min(Duration::from_secs(10));
                let work = json!({"activate":limit.as_secs_f64()});
                match self.evaluate(work, on, limit, None) {
                    Ok(_) => break,
                    Err(why) if why == crate::LEFT && Instant::now() < until => continue,
                    Err(why) => return Err(why),
                }
            }
        }
        // The adapter asks the renderer itself, after each frame. Without it
        // the renderer never rests, and its queue has to do.
        let limit = c.timeout_ms.min(5000);
        let loaded = self.adapted
            || self.evaluate(
                json!({"preload":limit as f64 / 1000.0}),
                on,
                Duration::from_millis(limit as u64 + 5000),
                None,
            )?[0]
                == true;
        let pid = self.target(on)?.1;
        // The screen of a simulated device has a size of its own.
        let (id, taken) = self.editor_request(pid,
            json!({"capture":true, "draw": c.path.is_empty(), "panel":c.panel, "server":server, "width":c.width, "height":c.height, "keep":keep,
            "frames":c.frames, "interval":c.interval_ms, "linger":c.linger_ms, "timeout":c.timeout_ms,
            "progress":c.wait_for_progress,
            "sound":c.sound && c.frames > 1 && !c.path.is_empty()}),
            until,
        )?;
        let view = (pid, server);
        if taken["sized"] == true && !keep && !self.sized.contains(&view) {
            self.sized.push(view);
        }
        self.shots.push(Shot {
            id,
            pid,
            prefix: self.directory(pid).join(format!("shot-{id}")),
            path: c.path.into(),
            on: on.map(str::to_owned),
            film: c.frames > 1,
            interval: Duration::from_millis(c.interval_ms.into()),
            settled: loaded,
            next: 0,
            until,
            test: self.playing.is_some() && on != Some("edit"),
            left: false,
            ending: false,
            server,
            check_panel: (!c.panel.is_empty()).then(|| Instant::now() + LOOK),
        });
        Ok(id)
    }

    pub fn finish(&mut self, params: &Value) -> Result<(), String> {
        let on = params["on"].as_str();
        self.finish_matching(
            |s| (on.is_none() || on == s.on.as_deref()) && renium_headless::ends(params, &s.path),
            Instant::now() + Duration::from_secs(5),
        )
    }

    fn finish_matching(
        &mut self,
        matches: impl Fn(&Shot) -> bool,
        end: Instant,
    ) -> Result<(), String> {
        let mut by_pid = HashMap::<_, Vec<_>>::new();
        for s in self.shots.iter().filter(|s| matches(s)) {
            by_pid.entry(s.pid).or_default().push(s.id);
        }
        if by_pid.is_empty() {
            return Err("no capture is running".into());
        }
        for (pid, ids) in by_pid {
            self.editor_on(pid, json!({"finish":ids}), end)?;
        }
        Ok(())
    }

    pub fn captured(&mut self) -> Vec<(u64, Result<Captured, String>)> {
        // Of a panel that closes no more frames come, and Studio says so only when asked.
        let now = Instant::now();
        let mut look = Vec::new();
        for shot in &mut self.shots {
            if shot.check_panel.is_some_and(|at| now >= at) {
                shot.check_panel = Some(now + LOOK);
                look.push(shot.pid);
            }
        }
        look.dedup();
        for pid in look {
            if pid == 0 || self.peers.iter().any(|(_, peer)| *peer == pid) {
                let _ = self.editor_on(pid, json!({"closed":true}), now + LOOK);
            }
        }
        let mut done = Vec::new();
        let mut failed = HashMap::<_, Vec<_>>::new();
        let mut ending = Vec::new();
        let arrives = self.arrives();
        self.shots.retain_mut(|shot| {
            let live = shot.pid == 0 || self.peers.iter().any(|(_, pid)| *pid == shot.pid);
            let ended = shot.pid == 0 && shot.test && self.playing.is_none();
            let left = shot.left && !arrives;
            let result = match shot.progress().transpose() {
                // The next frame would show Edit. A recording keeps what it has.
                None if ended && !shot.film => Err("the test ended before the picture".into()),
                None if left && !shot.film => {
                    Err("the player went to another place before the first picture".into())
                }
                None if live => {
                    if (ended || shot.left && shot.film) && !shot.ending {
                        shot.ending = true;
                        shot.until = shot.until.min(Instant::now() + Duration::from_secs(2));
                        ending.push(shot.id);
                    }
                    return true;
                }
                None => Err("the Studio process exited during capture".into()),
                Some(result) => result,
            };
            if live && result.is_err() {
                failed.entry(shot.pid).or_default().push(shot.id);
            }
            done.push((shot.id, result));
            false
        });
        // A child can exit with its final frames and WAV still in its home.
        // Only remove that directory after delivering every pending capture.
        if !self.departed.is_empty() {
            self.hear();
        }
        for (_, pid) in std::mem::take(&mut self.departed) {
            let _ = fs::remove_dir_all(self.directory(pid));
            self.printed.remove(&pid);
        }
        for (pid, ids) in failed {
            let _ = self.editor_on(
                pid,
                json!({"finish":ids, "discard":true}),
                Instant::now() + Duration::from_secs(1),
            );
        }
        if !ending.is_empty() {
            let end = Instant::now() + Duration::from_secs(1);
            let _ = self.editor(json!({"finish":ending}), end);
        }
        // As on Windows, the game's screen has its own size again after a picture.
        let (busy, over): (Vec<_>, _) =
            std::mem::take(&mut self.sized)
                .into_iter()
                .partition(|&view| {
                    self.shots
                        .iter()
                        .any(|s| s.check_panel.is_none() && (s.pid, s.server) == view)
                });
        self.sized = busy;
        for (pid, server) in over {
            if pid == 0 || self.peers.iter().any(|(_, peer)| *peer == pid) {
                let _ = self.editor_on(
                    pid,
                    json!({"resize":true, "server":server}),
                    Instant::now() + Duration::from_secs(1),
                );
            }
        }
        done
    }

    // Like a Luau request, an editor command wakes Studio. Its reply comes
    // from the Qt main thread, independently of any plugin request in flight.
    fn editor(&mut self, work: Value, end: Instant) -> Result<Value, String> {
        self.editor_on(0, work, end)
    }

    fn directory(&self, pid: u32) -> PathBuf {
        if pid == 0 {
            self.home.clone()
        } else {
            self.home.join(format!("p{pid}"))
        }
    }

    fn editor_on(&mut self, pid: u32, work: Value, end: Instant) -> Result<Value, String> {
        self.editor_request(pid, work, end)
            .map(|(_, result)| result)
    }

    fn editor_request(
        &mut self,
        pid: u32,
        work: Value,
        end: Instant,
    ) -> Result<(u64, Value), String> {
        let id = self.editor_ask(pid, work, end)?;
        self.editor_reply(pid, id, end).map(|result| (id, result))
    }

    fn editor_ask(&mut self, pid: u32, mut work: Value, end: Instant) -> Result<u64, String> {
        let home = self.directory(pid);
        let request = home.join("request.json");
        // Studio can be too busy yet for a copy that it was asked for, and this would replace it.
        while pid == 0 && self.copying.as_ref().is_some_and(|c| c.taken.is_none()) {
            if !request.exists() || Instant::now() >= end {
                break;
            }
            self.step_for(end, 10)?;
        }
        if Instant::now() >= end {
            return Err("timed out before Studio received the request".into());
        }
        // A test needs a copy with the last edits, so the one at work goes on.
        let tests = ["simulationPlayAction", "simulationRunAction"];
        if work["recover"].is_null() && !tests.iter().any(|name| work["button"] == *name) {
            self.wants_place();
        }
        self.number(&mut work, format_args!("Qt pid={pid}"));
        // A step while awaiting this reply can serve another editor command.
        let id = self.next;
        let part = home.join("request.part");
        fs::write(&part, work.to_string())
            .and_then(|_| fs::rename(part, request))
            .and_then(|_| {
                fs::OpenOptions::new()
                    .write(true)
                    .open(home.join("activity"))
            })
            .and_then(|file| file.write_all_at(&[2], 0))
            .map_err(|e| e.to_string())?;
        self.resting = false;
        self.last_work = Instant::now();
        Ok(id)
    }

    fn editor_reply(&mut self, pid: u32, id: u64, end: Instant) -> Result<Value, String> {
        let reply = self.directory(pid).join(format!("reply-{id}.json"));
        // Qt answers a resize in under a frame. Back off for longer commands.
        let mut interval = 1;
        while !reply.exists() {
            // While Qt gives a joining player focus, another player's Luau
            // command can finish. Its caller is still waiting in step.
            if let Some(answer) = self.step_for(end, interval)?
                && answer["id"].is_number()
            {
                self.deferred.push_back(answer);
            }
            interval = (interval * 2).min(10);
            // It can have answered just before it ended.
            if ended(pid) && !reply.exists() {
                return Err(ENDED.into());
            }
        }
        let data = fs::read(&reply).map_err(|e| e.to_string())?;
        let _ = fs::remove_file(reply);
        let result: Value = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
        match result["error"].as_str() {
            Some(error) => Err(error.into()),
            None => Ok(result),
        }
    }

    /// A click elsewhere closes the menus of plugins, which hear of no choice.
    pub fn leave_menu(&mut self) -> Result<(), String> {
        for pid in std::iter::once(0).chain(self.peers.clone().into_iter().map(|p| p.1)) {
            let open = self.directory(pid).join("menu");
            let end = Instant::now() + Duration::from_secs(2);
            if open.exists() && self.editor_on(pid, json!({"press":true}), end).is_ok() {
                while open.exists() && self.step_for(end, 5).is_ok() {}
            }
        }
        Ok(())
    }

    pub fn save(&mut self, path: Option<String>, timeout: Duration) -> Result<(), String> {
        let end = Instant::now() + timeout;
        // The save before this one comes first, as it would have without its time limit.
        if let Some(earlier) = self.late.take()
            && earlier != path
            && unsaved()
        {
            let _ = self.save(earlier, timeout);
        }
        let timeout = end.saturating_duration_since(Instant::now());
        let file = path
            .as_deref()
            .or(self.place.as_str())
            .ok_or("choose a local file first")?;
        let mut dest = PathBuf::from(file);
        if dest.is_dir() {
            return Err(format!("{file} is a folder. Choose a file to save to"));
        }
        let lower = file.to_ascii_lowercase();
        let kind = if lower.ends_with(".rbxlx") {
            "rbxlx"
        } else {
            if !lower.ends_with(".rbxl") {
                dest.as_mut_os_string().push(".rbxl");
            }
            "rbxl"
        };
        let existing = dest.metadata().ok();
        // Case and Unicode normalization can give one file several spellings.
        let same = self.place.as_str().map(Path::new).is_some_and(|open| {
            open == dest
                || open
                    .metadata()
                    .ok()
                    .zip(existing.as_ref())
                    .is_some_and(|(a, b)| a.dev() == b.dev() && a.ino() == b.ino())
        });
        // Of a file that somebody deleted there is no other version to keep, nor of one that only
        // got another date or was written again as it was, by a sync client or git.
        let ours = |now: &fs::Metadata| {
            self.on_disk.as_ref().is_some_and(|(was, content)| {
                version(was) == version(now)
                    || was.len() == now.len() && content.is_some() && *content == digest(&dest)
            })
        };
        if same && existing.as_ref().is_some_and(|now| !ours(now)) {
            return Err(CHANGED.into());
        }
        if same && self.writer.is_none() {
            return Err(IN_USE.into());
        }
        if existing.as_ref().is_some_and(protected) {
            return Err("the place was not saved, its file is write-protected".into());
        }
        let _other = if !same && let Some(old) = &existing {
            Some(place_lock(old).map_err(|e| {
                if e.kind() == std::io::ErrorKind::WouldBlock {
                    IN_USE.to_owned()
                } else {
                    format!("{file}: {e}")
                }
            })?)
        } else {
            None
        };
        let done = self.write_place(dest, kind, existing.as_ref(), timeout, false);
        let late = done.as_ref().is_err_and(|e| e.starts_with("timed out"));
        self.late = late.then_some(path);
        if late && self.copying.is_some() {
            return Err("timed out, the save may still finish".into());
        }
        done
    }

    fn write_place(
        &mut self,
        mut dest: PathBuf,
        kind: &str,
        existing: Option<&fs::Metadata>,
        timeout: Duration,
        rescue: bool,
    ) -> Result<(), String> {
        // Studio starts to watch anew as it copies the place, so that a later change counts.
        self.saving();
        let end = Instant::now() + timeout;
        let staged = self.stage(dest.file_name().unwrap(), end);
        self.check_edits();
        let (dir, staged) = staged?;
        let pending = mac_room::saving(&self.home, &staged, kind);
        self.saved = Some(dir);
        let ours = self.on_disk.as_ref().and_then(|(_, content)| *content);
        let replace = |dest: &Path| {
            let dest = &behind(dest);
            let folder = dest.parent().unwrap();
            // On the disk where Studio wrote the place, it is not written again.
            let out = shared(&staged, folder).or_else(|_| {
                let mut out = tempfile::NamedTempFile::new_in(folder)?;
                std::io::copy(&mut fs::File::open(&staged)?, &mut out)?;
                std::io::Result::Ok(out)
            })?;
            if let Some(old) = existing {
                out.as_file().set_permissions(old.permissions())?;
            }
            out.as_file().sync_all()?;
            let written = out.as_file().metadata()?;
            // A recovery is a new file we never edit. It must still be possible
            // to leave it beside the listener when the lock directory is full.
            let writer = (!rescue).then(|| place_lock(&written)).transpose()?;
            if let Some(old) = existing {
                // Serialize competing saves through the old inode. A writer
                // that opened it before a replacement must recheck the path.
                let file = fs::File::open(dest)?;
                file.try_lock().map_err(|e| match e {
                    fs::TryLockError::WouldBlock => std::io::Error::other(
                        "another program holds the file. Release its lock and retry the save",
                    ),
                    fs::TryLockError::Error(e) => e,
                })?;
                // It may have got another date while Studio wrote.
                if dest.metadata().ok().as_ref().map(version) != Some(version(old))
                    && (ours.is_none() || digest(dest) != ours)
                {
                    return Err(std::io::Error::other(CHANGED));
                }
                out.persist(dest)?;
            } else if let Err(e) = out.persist_noclobber(dest) {
                // On exFAT a file can only move over another. Take the free name, then replace that.
                if e.error.raw_os_error() != Some(libc::ENOTSUP) {
                    return Err(e.error);
                }
                fs::File::create_new(dest)?;
                e.file.persist(dest).inspect_err(|_| {
                    let _ = fs::remove_file(dest);
                })?;
            }
            Ok((written, writer))
        };
        // The listener's folder can disappear when its owner leaves. Try the
        // same complete save on the temporary volume without asking Studio again.
        let mut result = replace(&dest);
        if rescue && result.is_err() {
            let temp = std::env::temp_dir();
            if self.left != temp {
                dest = temp.join(dest.file_name().unwrap());
                result = replace(&dest);
            }
        }
        let (written, writer) = result.map_err(|e| format!("{}: {e}", dest.display()))?;
        let _ = fs::remove_file(pending);
        self.arrived();
        self.wrote = json!(dest);
        // With Team Create the place is the one on Roblox, and the file only a copy of it.
        if self.team {
            return Ok(());
        }
        self.on_disk = Some((written, digest(&staged)));
        self.writer = writer;
        self.place = self.wrote.clone();
        self.leave_note();
        self.doubt();
        let mut now = NOW.lock().unwrap();
        now["place"] = self.place.clone();
        now["unsaved"] = false.into();
        Ok(())
    }

    // Studio makes the Save As filename the DataModel name. Keep it
    // visible to scripts and rbx, and make the directory unique instead.
    fn stage(
        &mut self,
        name: &std::ffi::OsStr,
        end: Instant,
    ) -> Result<(tempfile::TempDir, PathBuf), String> {
        let name = shorter(name);
        // The one before, whose time ran out, can have everything that is wanted now.
        let same = |copy: &Path| copy.file_name() == Some(&*name);
        match self.copied(end) {
            Ok(Some((dir, copy))) if same(&copy) && !self.home.join("edited").exists() => {
                return Ok((dir, copy));
            }
            Err(e) if self.copying.is_some() => return Err(e),
            _ => (),
        }
        // Studio refuses Save As while it writes a recovery copy. Both report
        // the same completion, and recovery can start while Save As is on its way.
        loop {
            if self.recovering.load(Ordering::Relaxed) {
                self.wants_place();
            }
            while self.recovering.load(Ordering::Relaxed) {
                // Studio can omit the end of a recovery. Let the next Save
                // ask Studio again. An active writer still says AUTO_SAVING.
                self.step_for(end, 10).inspect_err(|e| {
                    if e == "timed out" {
                        self.recovering.store(false, Ordering::Relaxed);
                    }
                })?;
            }
            let dir = tempfile::tempdir_in(&self.home).map_err(|e| e.to_string())?;
            let staged = dir.path().join(&name);
            let mut saves = self.saves.lock().unwrap();
            (saves.file, saves.error) = (None, None);
            drop(saves);
            let file = staged.strip_prefix(&self.home).unwrap();
            let id = self.editor_ask(0, json!({"save":file}), end)?;
            self.copying = Some(Copying {
                dir,
                staged,
                id,
                taken: None,
            });
            match self.copied(end) {
                Ok(Some(copy)) => return Ok(copy),
                Err(e) if e != AUTO_SAVING => return Err(e),
                _ => (),
            }
        }
    }

    /// Wait for the copy that Studio was asked for. One whose time runs out stays, with its folder,
    /// but not for ever, as Studio may never tell its end.
    fn copied(&mut self, end: Instant) -> Result<Option<(tempfile::TempDir, PathBuf)>, String> {
        let done = self.await_copy(end);
        let waits = done.as_ref().is_err_and(|e| e == "timed out");
        let old = |at: Instant| at.elapsed() > Duration::from_secs(60);
        let copy = self.copying.take_if(|c| !waits || c.taken.is_some_and(old));
        done.map(|()| copy.map(|c| (c.dir, c.staged)))
    }

    fn await_copy(&mut self, end: Instant) -> Result<(), String> {
        let Some(copy) = &self.copying else {
            return Ok(());
        };
        let (id, staged) = (copy.id, copy.staged.clone());
        if copy.taken.is_none() {
            self.editor_reply(0, id, end)?;
            if let Some(copy) = &mut self.copying {
                copy.taken = Some(Instant::now());
            }
        }
        loop {
            let mut saves = self.saves.lock().unwrap();
            let failed = saves.failed();
            let result = saves.file.take();
            drop(saves);
            match result {
                None if failed => return Err("Studio could not save the place".into()),
                Some(Err(e)) => return Err(e),
                Some(Ok(())) if staged.is_file() => return Ok(()),
                _ => self.step_for(end, 10)?,
            };
        }
    }

    // Both Publish and Team Create can save to Roblox. A late reply cannot
    // name the operation that sent it, so let it finish before another starts.
    fn wait_cloud(&mut self, end: Instant) -> Result<(), String> {
        while self.publishing && self.saves.lock().unwrap().published.is_none() {
            self.step_for(end, 10)?;
        }
        self.publishing = false;
        Ok(())
    }

    pub fn save_version(&mut self, notes: &Value, timeout: Duration) -> Result<Value, String> {
        let end = Instant::now() + timeout;
        self.wait_cloud(end)?;
        self.saving();
        self.editor(json!({"watch":true,"publish":true}), end)?;
        let mut args = self.place.clone();
        args["notes"] = notes.clone();
        let left = end.saturating_duration_since(Instant::now());
        let saved = self.studio_tool(json!({"name":"save_place","args":args}), left)?;
        self.check_edits();
        if saved["status"] == "Saved" {
            self.sent = true;
            self.arrived();
            self.changed = false;
            self.doubt();
            NOW.lock().unwrap()["unsaved"] = false.into();
        }
        Ok(saved)
    }

    /// Send the open place to Roblox as a new version. Players get it with `live`.
    pub fn publish(
        &mut self,
        to: Option<[u64; 2]>,
        live: bool,
        timeout: Duration,
    ) -> Result<(), String> {
        if self.playing.is_some() {
            return Err("cannot publish during a test".into());
        }
        // An older version is a copy of its own.
        let number =
            |key: &str| (self.place["version"].is_null()).then(|| self.place[key].as_u64())?;
        let own = number("universeId")
            .zip(number("placeId"))
            .map(|(u, p)| [u, p]);
        let [universe, place] = to
            .or(own)
            .ok_or("this place is not on Roblox; give the placeId and universeId to replace")?;
        // A file or another place on Roblox stays what is open. An older version goes to its place.
        let stays = self.place.is_string() || own.is_some_and(|own| own != [universe, place]);
        let end = Instant::now() + timeout;
        self.wait_cloud(end)?;
        self.saving();
        // Studio does not send an older version as it is, but the file it was saved to.
        if !self.place["version"].is_null() {
            self.saved = Some(self.stage("Place.rbxl".as_ref(), end)?.0);
        }
        // Studio sends a place to the one whose numbers it has.
        let number = |engine: &mut Self, universe: &Value, place: &Value| {
            let code = format!(
                "local u, p = game.GameId, game.PlaceId game:SetUniverseId({universe}) game:SetPlaceId({place}) return u, p"
            );
            let left = end.saturating_duration_since(Instant::now());
            let was = engine.run(&code, Some("edit"), left.max(Duration::from_secs(2)))?;
            serde_json::from_str::<Value>(was.get()).map_err(|e| e.to_string())
        };
        self.editor(json!({"watch":true,"publish":true}), end)?;
        let before = if own == Some([universe, place]) {
            None
        } else {
            Some(number(self, &universe.into(), &place.into())?)
        };
        self.saves.lock().unwrap().published = None;
        self.sent = true;
        let action = if live {
            "publishToRobloxAction"
        } else {
            "savePlaceToRobloxAction"
        };
        let press = self.editor(json!({"press":true,"button":action,"changed":true}), end);
        self.publishing = press.is_ok() || matches!(&press, Err(e) if e == "timed out");
        let sent = press.and_then(|_| {
            self.wait_cloud(end)?;
            self.saves.lock().unwrap().published.take().unwrap()
        });
        self.check_edits();
        if let Some(before) = before
            && (stays || sent.is_err())
        {
            let _ = number(self, &before[0], &before[1]);
        }
        if let Err(e) = sent {
            return Err(match &e[..] {
                "timed out" => "timed out, the place may still get to Roblox".into(),
                _ => e,
            });
        }
        if stays {
            return Ok(());
        }
        self.arrived();
        self.changed = false;
        self.doubt();
        self.on_disk = None;
        self.writer = None;
        self.place = json!({ "placeId": place, "universeId": universe });
        self.leave_note();
        let mut now = NOW.lock().unwrap();
        now["place"] = self.place.clone();
        now["unsaved"] = false.into();
        Ok(())
    }

    /// Turn Team Create on or off for the open place. The engine then opens it again, from Roblox.
    /// False if it does not.
    pub fn team_create(&mut self, on: bool, timeout: Duration) -> Result<bool, String> {
        if self.playing.is_some() {
            return Err("cannot switch Team Create during a test".into());
        }
        if self.place["placeId"].is_null() || !self.place["version"].is_null() {
            return Err("this place is not on Roblox".into());
        }
        if self.team == on {
            return Ok(true);
        }
        // Studio itself saves the place when it is switched off, with what others changed.
        self.sent |= !on;
        let end = Instant::now() + timeout;
        self.wait_cloud(end)?;
        self.saving();
        if on && let Some(next) = self.next_team() {
            self.wait(next.saturating_duration_since(Instant::now()).min(timeout))?;
        } else if !on && self.changed {
            // Studio opens the last version again, and that lacks what was changed right before.
            self.publish(None, false, timeout)?;
        }
        {
            let mut saves = self.saves.lock().unwrap();
            saves.published = None;
            saves.team_error = None;
            saves.file = None;
        }
        self.ends_team = !on;
        let done = self.reopen_for_team(on, end);
        self.ends_team = false;
        self.team = self.gone.is_none() && done.is_ok() == on;
        done?;
        if on {
            self.joined = Some(Instant::now());
            self.sent = false;
        }
        self.began = Some(on);
        self.arrived();
        self.changed = false;
        self.editor(json!({"watch":true, "joined":on}), end)?;
        self.doubt();
        let mut now = NOW.lock().unwrap();
        if on {
            now["teamCreate"] = true.into();
        } else {
            now.as_object_mut().unwrap().remove("teamCreate");
        }
        now["unsaved"] = false.into();
        Ok(true)
    }

    fn reopen_for_team(&mut self, on: bool, end: Instant) -> Result<(), String> {
        self.editor(json!({"team":on}), end)?;
        // The session is over when it is switched off, and that is no loss. The script that ends
        // Studio goes with the place, the plugin starts again with it.
        self.team = false;
        self.exits = true;
        loop {
            // Studio first saves the place to Roblox.
            {
                let mut saves = self.saves.lock().unwrap();
                if let Some(e) = saves
                    .team_error
                    .take()
                    .or_else(|| saves.published.take()?.err())
                {
                    return Err(e);
                }
            }
            if let Some(hello) = self.step(end)?
                && hello["side"] == "edit"
                && hello["engine"].is_string()
            {
                self.trace(format_args!("open again, team={}", hello["team"]));
                if hello["team"] == on {
                    return Ok(());
                }
            }
        }
    }

    pub fn studio_tool(&mut self, mut work: Value, timeout: Duration) -> Result<Value, String> {
        if work["args"]["source"] == "local" {
            work["args"]["home"] = json!(self.home);
            if self.place.is_string() {
                work["args"]["original"] = self.place.clone();
            }
        }
        let mut request = json!({});
        request["studioTool"] = work;
        self.evaluate(request, Some("edit"), timeout, None)
    }

    /// What Roblox answers the signed-in user at `url`.
    pub fn ask_roblox(&mut self, url: &str, post: bool) -> Result<Value, String> {
        let mut request = json!({"Url":url, "Method":"GET"});
        if post {
            request = json!({"Url":url, "Method":"POST", "Body":"{}",
                "Headers":{"Content-Type":"application/json"}});
        }
        let limit = Duration::from_secs(20);
        let answer = self.evaluate(json!({"cloud":request}), Some("edit"), limit, None)?;
        match (answer["status"].as_u64(), answer["body"].as_str()) {
            (Some(200), Some(body)) => Ok(serde_json::from_str(body).unwrap_or_default()),
            _ => Err(format!("Roblox answered {}", answer["status"])),
        }
    }

    /// The version that the place began with, whose it is, 0 for a group's, and who the user is.
    pub fn session(&mut self) -> Result<[u64; 3], String> {
        let limit = Duration::from_secs(20);
        let got = self.evaluate_text(json!({"session":true}), Some("edit"), limit, None)?;
        serde_json::from_str(&got).map_err(|e| e.to_string())
    }

    /// Whoever opens the place again soon can get a session without the last changes. So this saves
    /// them and gives a time before which nobody should.
    fn leave_team(&mut self) -> (Option<Instant>, Result<(), String>) {
        self.check_edits();
        let mut saved = Ok(());
        if self.team && self.changed && self.gone.is_none() {
            self.sent = true;
            saved = self.publish(None, false, Duration::from_secs(30));
        } else if self.team
            && !self.changed
            && !self.sent
            && let (Some(same), Some(place)) = (self.same, self.place["placeId"].as_u64())
        {
            // Without it the next session here may warn of an older version.
            let _ = renium_headless::team::ends_unchanged(place, same);
        }
        (self.next_team(), saved)
    }

    /// Before this no other session should begin: for some 15 s after one began, Roblox often gives
    /// the next one the same version, without what was saved in between.
    fn next_team(&self) -> Option<Instant> {
        let joined = self.joined.filter(|_| self.sent)?;
        Some(joined + Duration::from_secs(20))
    }

    fn recovery_path(&self, kind: &str) -> PathBuf {
        // The listener's owner can leave and remove the folder first.
        let _ = fs::create_dir_all(&self.left);
        let published = format!("{}.rbxl", self.place["placeId"]);
        let place = Path::new(self.place.as_str().unwrap_or(&published));
        let name = place.file_stem().unwrap_or_default().to_string_lossy();
        let time = std::time::UNIX_EPOCH
            .elapsed()
            .unwrap_or_default()
            .as_millis();
        let suffix = format!("{time}-{}.{kind}", std::process::id());
        if name.len() + suffix.len() < 255 {
            self.left.join(format!("{name} {suffix}"))
        } else {
            self.left.join(suffix)
        }
    }

    pub fn rescue(&mut self, timeout: Duration) -> Result<(), String> {
        if !unsaved() {
            return Ok(());
        }
        self.stop(timeout)?;
        let place = self.place.as_str().unwrap_or_default();
        let kind = if place.to_ascii_lowercase().ends_with(".rbxlx") {
            "rbxlx"
        } else {
            "rbxl"
        };
        let copy = self.recovery_path(kind);
        let original = self.place.clone();
        self.write_place(copy, kind, None, timeout, true)?;
        self.rescued = Some(json!({ "place": original, "copy": self.wrote }));
        Ok(())
    }

    pub fn shutdown(&mut self) -> Result<(), String> {
        self.test_copy = None;
        self.rest(false);
        self.asker = None;
        let mut still = false;
        // Studio was busy when somebody asked for this save.
        let mut late = None;
        if let Some(path) = self.late.take()
            && unsaved()
            && self.gone.is_none()
        {
            late = self.save(path, Duration::from_secs(20)).err();
            if late.as_ref().is_some_and(|e| e.starts_with("timed out")) {
                late = Some("timed out".into());
                still = true;
            }
        }
        // A previous Stop may have taken the last poll and still be saving.
        if self.gone.is_none() {
            let _ = self.stop(SERVER_END);
        }
        let (next, saved) = self.leave_team();
        if self.process.is_some() && self.gone.is_none() && !still {
            self.release(0);
        }
        if self.exits && (self.changed || !self.team) && self.gone.is_none() && !still {
            // Studio stays when it counts changes that are in no file, and it counts more than we do.
            let _ = self.stage(
                "Place.rbxl".as_ref(),
                Instant::now() + Duration::from_secs(30),
            );
        }
        let end = Instant::now() + Duration::from_secs(3);
        let closing = self.process.is_some()
            && !still
            && (self.gone.is_none() || self.crowd.gives)
            && (self.next != 0 || self.pending.contains_key("close"))
            && if self.exits {
                self.editor(json!({"press":true, "button":"fileExitAction"}), end)
                    .is_ok()
            } else {
                self.ask("close", json!({"close":true}), end).is_ok()
            };
        if let Some(mut child) = self.process.take() {
            self.trace(format_args!("closing Studio pid={}", child.id()));
            let mut late_polls = Vec::new();
            if closing {
                let end = Instant::now() + Duration::from_secs(10);
                while Instant::now() < end && matches!(child.try_wait(), Ok(None)) {
                    // Even a successful write can be lost. The plugin asks
                    // again only if it never received Close.
                    if !self.exits
                        && let Ok((stream, _)) = self.listener.accept()
                        && let Some((message, ..)) = incoming(&stream, &self.token)
                    {
                        if message["side"] == "close" {
                            let _ = send(&stream, &json!({"close":true}));
                        } else {
                            // Edit can poll again just after Close. As with the polls
                            // in pending, neither reply nor disconnect while Studio
                            // unloads the plugin that would receive the callback.
                            late_polls.push(stream);
                        }
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            let status = renium_headless::terminate(&mut child)
                .map_err(|e| format!("could not confirm that Studio closed: {e}"))?;
            self.trace(format_args!("closed Studio ({status})"));
            self.hear();
        }
        if late.is_some() {
            self.recover();
        }
        crate::finish_team(next, saved)?;
        late.map_or(Ok(()), |why| {
            Err(self.over(format!("the last save did not finish: {why}")))
        })
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if self.process.is_some()
            && let Err(e) = self.shutdown()
        {
            eprintln!("rodium: {e}");
        }
        if let Some(mut browser) = self.browser.take() {
            let _ = renium_headless::terminate(&mut browser);
        }
        *NOW.lock().unwrap() = Value::Null;
        mac_room::clear(&self.home);
        // If neither recovery destination was writable, the session holds the only copy.
        if let Some(copy) = self.rescued.as_ref().and_then(|r| r["copy"].as_str())
            && Path::new(copy).starts_with(&self.home)
        {
            return;
        }
        mac_room::remove(&self.home);
    }
}
