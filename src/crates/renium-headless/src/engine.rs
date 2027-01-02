//! One hidden engine and the server and clients of its test: start, messages, end.
use crate::installed;
use crate::output::{Output, closing_error};
use crate::page::{LINK, Page, Shown};
use crate::room::{self, Room, Starts};
use crate::{Account, NEW, PLAIN};
use renium_headless::plugins::{self, Plugins, Press, button, item, panel, plain, question, there};
use renium_headless::{GB, INSTANCE, first_answers, listen, renewals, team};
use renium_ipc::patience::{self, Patience, Work};
use renium_ipc::{
    Capture, Captured, Frame, Hello, HttpMethod, LoginAction, LoginWait, MAX_PAYLOAD, Message,
    PlaceSecurity, PlayMode, PlayRole, PlayState, PluginInfo, PublishFailure, RESTORED, Secret,
    TEAM_CHANGES, UNTRUSTED, decode_body, encode_body, machine_checks,
};
use serde_json::{Value, json, value::RawValue};
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tempfile::TempDir;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_TEMPORARY, FILE_FLAG_DELETE_ON_CLOSE,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
};
use windows_sys::Win32::System::JobObjects::*;
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::StationsAndDesktops::*;
use windows_sys::Win32::System::Threading::*;

const WRAPPED: &str = renium_ipc::HEADLESS_COMMAND;
/// How often a wait looks whether somebody stops the test.
const LOOK: Duration = Duration::from_millis(250);
/// How long an engine or a test waits for others that begin and may leave it no memory.
const FULL: Duration = Duration::from_secs(60);
/// How long a player has to close after its test.
const LEAVE: Duration = Duration::from_secs(3);
/// How long a dialog or a caught exception can explain a process ending.
const RECENT: Duration = Duration::from_secs(10);
/// How long a game may take to run a line of code. Studio ends a script that never yields after 10 s.
const ANSWER: Duration = Duration::from_secs(12);
const MUTE: &str = "runs no code: it still loads, its physics has too much to work out, or one of its scripts never yields";

/// The code of a fault in the engine, whose text says where.
const FAULT: u32 = 0xE0B1_001A;
const STUCK: u32 = 0xE0B1_0019;
/// Studio gave up its own start, as it does without an answer from Roblox.
const START: u32 = 0xE0B1_0018;

/// What the open engine is doing, for `status`. Without one null, or why the last one ended by itself.
static NOW: Mutex<Value> = Mutex::new(Value::Null);

/// What a request hears that needs an open place.
pub fn none() -> String {
    match NOW.lock().unwrap().as_str() {
        Some(how) => format!("no place is open: {how}"),
        None => "no place is open".into(),
    }
}

/// Why a session of Team Create ended by a cut, with what was changed meanwhile or without.
pub fn cut_off(kept: bool) -> String {
    let kept = if kept {
        ", with what was changed since"
    } else {
        ""
    };
    format!(
        "The connection to Roblox was cut off, which ended this session of Team Create. The place \
         opens again by itself as soon as it can{kept}"
    )
}

/// What `status` says until it does. None once it did, or nobody wants it any more.
static WAITS: Mutex<Option<Value>> = Mutex::new(None);

pub fn waits(place: Option<&Value>, kept: bool) {
    *WAITS.lock().unwrap() = place.map(|place| {
        json!({
            "place": place,
            "unsaved": kept,
            "play": "Stopped",
            "processes": [],
            "teamCreate": true,
            "reconnects": cut_off(kept),
        })
    });
}

/// The state of the open engine and what its processes use now. It waits for nothing, so any
/// thread may ask while a request is being done.
pub fn status() -> Result<Value, String> {
    if let Some(how_far) = &*crate::installed::PREPARING.lock().unwrap() {
        return Ok(json!({ "preparing": how_far }));
    }
    if let Some(waits) = &*WAITS.lock().unwrap() {
        return Ok(waits.clone());
    }
    let mut now = NOW.lock().unwrap().clone();
    if now["preparing"].is_string() {
        return Ok(now);
    }
    let processes = now.get_mut("processes").and_then(Value::as_array_mut);
    let processes = processes.ok_or_else(none)?;
    renium_headless::processes::measure(processes);
    Ok(now)
}

fn wide(s: impl AsRef<str>) -> Vec<u16> {
    s.as_ref().encode_utf16().chain([0]).collect()
}

/// Moves a file, also to another drive, and never replaces one.
fn moves(from: &Path, to: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_COPY_ALLOWED, MoveFileExW};
    let [from, to] = [from, to].map(|path| wide(path.to_string_lossy()));
    // SAFETY: two terminated paths.
    unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_COPY_ALLOWED) != 0 }
}

fn os_error(what: &str) -> String {
    format!("{what}: {}", std::io::Error::last_os_error())
}

/// Studio never ran the code.
const LEFT_BEFORE: &str = "the player went to another place before the code ran";

/// The screen has its size from the first render step on, and what lies on it a step later.
const PLAYER: &str = "local r = game:GetService('RunService') \
    r.RenderStepped:Wait() r.Heartbeat:Wait() \
    return game:GetService('Players').LocalPlayer ~= nil";

/// The same, once the client has heard that its view has the focus: that lets go of every key.
const FOCUSED: &str = "local r = game:GetService('RunService') \
    local U, till = game:GetService('UserInputService'), os.clock() + 2 \
    repeat r.RenderStepped:Wait() \
    until U:GetLastInputType() == Enum.UserInputType.Focus or os.clock() > till \
    r.Heartbeat:Wait() \
    return game:GetService('Players').LocalPlayer ~= nil";

struct Peer {
    name: String,
    pipe: u64,
    to: SyncSender<Vec<u8>>,
    process: HANDLE,
    pid: u32,
    /// Only undo a priority change our worker made for this process.
    lowered: Arc<AtomicBool>,
    /// On crowded Windows tests, this player's processor and the pool it can draw on.
    placement: Option<(usize, usize)>,
    /// Its main thread, of the edited place's process.
    main: HANDLE,
    /// Keep the Linux counter open while this process is in the test.
    stat: Option<(u32, File)>,
    opened: bool,
    replacement: bool,
    /// Studio can catch an exception. Only report it if this process then crashes.
    fault: Option<(Instant, String)>,
    probe: Option<Probe>,
    plugins: Plugins,
    /// Studio's id of the menu in `plugins.menu`.
    menu: Option<u64>,
    /// The items of the submenus of a menu that comes, by their numbers.
    submenus: HashMap<u64, Value>,
    /// When its plugins last showed something else.
    heard: Instant,
    upload: Option<Upload>,
    saved: Option<Value>,
    /// Since when a script of a test stands still in it, and where.
    stands: Option<(Instant, Value)>,
}

/// What goes to Roblox for a plugin: the request and as much of its answer as came. Whoever pressed Save
/// may have stopped waiting for it. How it ended is known once Studio's window for it is asked to close,
/// and only when that is closed can a plugin ask for the next one.
struct Upload {
    id: u64,
    answer: Vec<u8>,
    ended: Option<Value>,
}

/// A readiness answer may arrive while another process is still opening.
struct Probe {
    id: u64,
    answer: Option<Result<Returned, String>>,
}

/// What came of a command: its values, or in their place the error.
#[derive(serde::Deserialize)]
struct Returned {
    ok: bool,
    values: Box<RawValue>,
}

/// A pipe and its frame, or None when it closed. The next test reuses the names.
type Event = (u64, Option<Vec<u8>>);

/// A timeout ends the caller's wait. Studio can still ask where to save and finish writing.
struct Saving {
    id: u64,
    path: Option<String>,
    file: String,
}

pub struct Engine {
    first_answers: Option<std::sync::Arc<first_answers::Tests>>,
    /// The edit session first, then the processes of a test with a server and clients.
    peers: Vec<Peer>,
    /// The players of a test that is over. They still close, and can print something as they do.
    leaving: Vec<(Peer, Patience)>,
    /// Arrival order in this test. A player can leave before the next one joins.
    clients: usize,
    events: Receiver<Event>,
    sender: Sender<Event>,
    next: u64,
    release: [u8; 32],
    job: HANDLE,
    /// Number of processes that need to finish starting before a forced close is safe.
    opening: usize,
    desktop: HDESK,
    pub play: PlayState,
    /// A `play` is at work. Who stops its test from another connection means just that.
    begins: bool,
    start_error: Option<String>,
    /// Players that crashed before opening and may yet be replaced by the server.
    unreplaced: Vec<(String, String)>,
    /// When that changed.
    played: Option<Instant>,
    /// When somebody last did something in it that plugins can answer.
    pub acted: Instant,
    /// How much of each log was looked through for what a game raised while it closed. None once
    /// its process has ended and all of it was.
    logged: HashMap<PathBuf, Option<u64>>,
    /// The errors a test's server told of itself since it was to end.
    told: Vec<String>,
    /// The ones passed on from its log, which the server may still tell of itself.
    foretold: Vec<String>,
    /// The version of the engine; the path of its place's file, or the numbers of a published one;
    /// and whether that lacks changes.
    version: String,
    missing: Vec<String>,
    pub place: Value,
    pub unsaved: bool,
    changed_at: u64,
    /// The file that Studio opened for it, a copy with changes that `place` still lacks.
    restored: Option<PathBuf>,
    /// Studio asked to sign in again while this place was open.
    signed_out: bool,
    /// The place is edited together with others in Team Create.
    pub team: bool,
    opened_id: Option<u64>,
    /// When a session of it began last.
    pub joined: Option<Instant>,
    /// Whether that session was a new one, if it is known.
    pub began: Option<bool>,
    /// The version it began with and the newest one then, if both have the same content.
    pub same: Option<[u64; 2]>,
    /// Something was saved to Roblox since then.
    pub sent: bool,
    /// It changed since it last became a version there.
    changed: bool,
    /// Studio hasn't finished the step that distinguishes a local mark from an edit.
    team_mark: bool,
    /// Its Team Create session is over, and Studio tries to come back.
    lost: bool,
    /// While Team Create is switched: whether Studio still has to ask if it really ends.
    ends_team: Option<bool>,
    /// The number of the last dialog of a loading place that went away again.
    loaded: Option<u64>,
    /// Such a dialog is there.
    loading: bool,
    /// Since when Studio says that the place closes once it is saved.
    closes_saved: Option<Instant>,
    /// The temporary folder with this engine's plugins, logs and recovery copies.
    own: Option<PathBuf>,
    /// Its recovery copies stay when it ends.
    leaves: bool,
    test_copy: Option<TempDir>,
    /// What nobody may clear away during the session: its launch rules, read-only for the editor and
    /// all its children, and the plugins it was given, which every test reads again.
    kept: Vec<File>,
    assistant_lock: Option<tempfile::TempPath>,
    keep_scripts: bool,
    stops: bool,
    /// The test DataModel the commands go to.
    focus: Option<PlayRole>,
    /// A switch can take effect after the request that asked for it timed out.
    switching: Option<u64>,
    /// The player went to another place, which nobody has waited for yet.
    arrives: bool,
    /// Whether to offer a sign-in when nobody is signed in, then whether Studio has a code for it,
    /// and Roblox's page when it has none.
    sign_in: bool,
    account: Option<Account>,
    /// Somebody sits here and signs in on Roblox's page.
    pub here: bool,
    coded: Option<bool>,
    page: Option<Page>,
    /// The address for that page until it opens, and who hears of a code.
    address: Option<(String, SyncSender<()>)>,
    /// When to ask Studio for its code again, and how long it got for the last one.
    again: Option<Instant>,
    code_wait: Duration,
    /// It is on screen that Roblox gives no more codes for the moment.
    limited: bool,
    pub output: Output,
    saving: Option<Saving>,
    /// Where the last `save` went.
    pub wrote: Value,
    publishing: Option<u64>,
    /// The answer to a plugin's next file dialog, one path per line.
    pub files: Option<String>,
    /// What the edited place says from the end of a test on, while recordings of its players come in,
    /// and until when it is held back.
    held: VecDeque<Vec<u8>>,
    hold: Instant,
    /// The engine's last box or fault, and when it came.
    said: Option<(Instant, String)>,
    shots: Vec<Shot>,
    /// The connection whose request may end with the test, when another one stops that.
    pub asker: Option<u64>,
    /// How the engine ended.
    pub gone: Option<String>,
    /// Roblox no longer accepts this version of Studio.
    refused: bool,
    /// Roblox does not answer: Studio gave up its start, or waits with its sign-in. It is the same
    /// with any copy.
    pub offline: bool,
    /// Tells when the network announces a proxy that leads to Roblox, if this engine doesn't get there.
    announced: Option<Receiver<()>>,
    /// What a proxy answers instead of letting Studio through.
    refusal: Option<u32>,
    /// Since when Studio has trusted nobody who answers for Roblox.
    pub distrusts: Option<Instant>,
    /// The main thread stopped before sign-in, so we can repeat the open.
    pub stuck: bool,
    /// Its login is over. Until then a fresh engine can take this one's place.
    signed_in: bool,
    /// The folder for changes that were not saved, and what became of them.
    left: PathBuf,
    pub rescued: Option<Value>,
    /// A cut ended its session of Team Create, and this file has what was changed since. It is empty if
    /// that was nothing.
    pub cut: Option<PathBuf>,
    crowd: Crowd,
    starts: Option<Starts>,
    /// Why the last test was ended, when nobody asked for that.
    ended: Option<String>,
}

/// What an engine knows of the computer's memory.
#[derive(Default)]
struct Crowd {
    looked: Option<Instant>,
    looks: u32,
    /// The last look found plenty of memory, and nobody asks the engine for anything now.
    ample: bool,
    rests: bool,
    /// When the disk and the processors were looked at last.
    around: Option<Instant>,
    check: Option<std::thread::JoinHandle<Option<String>>>,
    /// The seconds that processors had worked for it, and when.
    worked: Option<(Instant, f64)>,
    /// What its place needs: what it took once it was open, or by the number of its instances. With a
    /// request for that number, and the memory at the last one.
    place: u64,
    asked: Option<(u64, Instant)>,
    counted: u64,
    /// What a process could have before too little was free, and since when that is so.
    could: u64,
    since: Option<Instant>,
    /// What Windows gives a process at the most, and whether all have come. Under Wine each change of
    /// it is a question to the server that all engines share.
    limit: Option<(u64, bool)>,
    /// Why this engine is the one to give some back, whether it does so now, and whether only its
    /// end helps.
    why: Option<String>,
    gives: bool,
    ends: bool,
    /// Held by the one of all engines that does, and until when.
    turn: Option<(Turn, Instant)>,
}

/// A mutex of all engines in this session, owned by the thread of one.
struct Turn(HANDLE);

impl Turn {
    /// None while another engine has it.
    fn take(name: &str) -> Option<Self> {
        let name = wide(name);
        // SAFETY: a terminated name, and the handle it gives.
        unsafe {
            let turn = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            if WaitForSingleObject(turn, 0) == WAIT_TIMEOUT {
                CloseHandle(turn);
                return None;
            }
            Some(Self(turn))
        }
    }

    // Starting 150 Vulkan devices at once kept every game from answering
    // the driver's probe. With twelve at a time all 150 answered.
    fn view() -> Option<Self> {
        (0..12).find_map(|i| Self::take(&format!(r"Local\ReniumView{i}")))
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        // SAFETY: the mutex this thread owns.
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

impl Peer {
    fn move_to(&self, from: usize, to: usize) -> bool {
        let (mut mask, mut system) = (0, 0);
        // SAFETY: the peer owns its query handle. Open a separate handle to set
        // affinity only if nobody else changed the mask.
        unsafe {
            if GetProcessAffinityMask(self.process, &mut mask, &mut system) == 0 || mask != from {
                return false;
            }
            let process = OpenProcess(PROCESS_SET_INFORMATION, 0, self.pid);
            if process.is_null() {
                return false;
            }
            let changed = SetProcessAffinityMask(process, to);
            CloseHandle(process);
            changed != 0
        }
    }

    /// CPU time, Linux process number and its start time. An open stat file stays with that
    /// process even if Linux gives its number to another player.
    fn sample(&mut self) -> Option<(Duration, u32, u64)> {
        use renium_ipc::linux;
        if self.stat.is_none() {
            let pid = linux::number(self.pid)?;
            let stat = linux::processes()?.join(pid.to_string()).join("stat");
            self.stat = Some((pid, File::open(stat).ok()?));
        }
        let (pid, file) = self.stat.as_ref()?;
        let (cpu, start) = linux::times(file)?;
        Some((cpu, *pid, start))
    }

    /// An opening process may still be renewing the sign-in. Its pipe
    /// worker will end it when we drop the pipe.
    fn terminate_if_opened(&self) {
        if self.opened {
            // SAFETY: this peer owns the handle.
            unsafe { TerminateProcess(self.process, 1) };
        }
    }

    fn worked(&self) -> Work {
        // SAFETY: as above.
        unsafe { patience::process(self.process, self.main) }
    }

    fn patience(&self, limit: Duration) -> Patience {
        Patience::new(limit, self.worked())
    }

    /// Whether what it was asked for is over its `patience`.
    fn late(&self, patience: &mut Patience) -> bool {
        patience.over(|| self.worked())
    }
}

impl Drop for Peer {
    /// Wait for it to let go of its logs before removing the engine's folder.
    fn drop(&mut self) {
        // SAFETY: handles this session owns.
        unsafe {
            if self.opened {
                patience::ends(self.process, self.main, Duration::from_secs(10));
            }
            CloseHandle(self.process);
            if !self.main.is_null() {
                CloseHandle(self.main);
            }
        }
    }
}

/// A capture the engine works on, and the request it came with.
struct Shot {
    id: u64,
    path: String,
    on: Option<String>,
    peer: String,
    pipe: u64,
    until: Instant,
    /// Time between requested frames of a recording.
    interval: Option<Duration>,
    /// Under Wine, give the next view a turn once this one starts drawing.
    starting: Option<Turn>,
    /// Waiting for a turn, with the path above, and whether finish has arrived.
    queued: Option<(Capture<'static>, bool)>,
    /// When to try for a turn or check whether the game still runs.
    late: Instant,
    /// The request that checks it, or zero once the game or renderer has answered.
    asked: Option<u64>,
    /// How long that may take.
    patience: Option<Patience>,
    result: Option<Result<Captured, String>>,
}

/// The exception that ended `process`, whose pipe is closed; none for an end by the engine or by
/// Studio.
fn crash(process: HANDLE) -> Option<u32> {
    let mut code = 0;
    // SAFETY: a process handle the session owns.
    unsafe {
        patience::ends(process, std::ptr::null_mut(), Duration::from_secs(5));
        GetExitCodeProcess(process, &mut code);
    }
    (code >= 0xc000_0000).then_some(code)
}

/// What this program itself has to say to the engine that signs in, as if a peer had said it.
fn told(message: Message<'_>) -> Event {
    let frame = Frame {
        request: 0,
        document: 0,
        revision: 0,
        message,
    };
    (0, encode_body(&frame).ok())
}

fn read(pipe: u64, from: File, events: Sender<Event>) {
    let mut from = BufReader::new(from);
    let mut parts = Vec::new();
    loop {
        let mut header = [0; 4];
        let body = from.read_exact(&mut header).ok().and_then(|()| {
            let len = u32::from_le_bytes(header) as usize;
            let mut body = vec![0; len.min(MAX_PAYLOAD)];
            from.read_exact(&mut body).ok().map(|()| body)
        });
        let Some(body) = body else {
            let _ = events.send((pipe, None));
            return;
        };
        let body = match decode_body(&body).map(|f| f.message) {
            Ok(Message::ReplyPart { bytes, last }) => {
                parts.extend_from_slice(bytes);
                if !last {
                    continue;
                }
                std::mem::take(&mut parts)
            }
            _ => body,
        };
        if events.send((pipe, Some(body))).is_err() {
            return;
        }
    }
}

fn pipe() -> Result<(HANDLE, HANDLE), String> {
    let inherit = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: TRUE,
    };
    let (mut rx, mut tx) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: valid out pointers.
    if unsafe { CreatePipe(&mut rx, &mut tx, &inherit, 1 << 20) } == 0 {
        return Err(os_error("CreatePipe"));
    }
    Ok((rx, tx))
}

// Wait before claiming memory or starting Studio. Leave the engine's own retry
// policy alone if the allowance changes between here and the actual check.
fn machine_timeout(end: Option<Instant>) -> Duration {
    end.map_or(FULL, |at| at.saturating_duration_since(Instant::now()))
}

impl Engine {
    /// Start the engine of the prepared `bundle` on a desktop of its own, at a viewport of
    /// `size`. It ends with this process. It loads the `plugins`, and the user's with `own_plugins`;
    /// with either it is otherwise as the user's Studio, with everything on the internet that Studio
    /// has. For a `sign_in` it is the user's Studio, which keeps it.
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        bundle: &Path,
        size: (u32, u32),
        trace: Option<&Path>,
        plugins: &[PathBuf],
        own_plugins: bool,
        sign_in: bool,
        account: Option<&Account>,
        left: PathBuf,
        place: &Value,
        deadline: Option<Instant>,
        asker: Option<u64>,
    ) -> Result<Self, String> {
        // The backend needs about 35 KB of a 10 MB manifest. Skip the file lists and
        // preparation records once here and keep the launch rules verbatim.
        // As in the backend, old manifests may omit the last three sections.
        fn empty_rules() -> &'static RawValue {
            serde_json::from_str("{}").expect("empty rules")
        }
        #[derive(serde::Deserialize, serde::Serialize)]
        struct Manifest<'a> {
            schema: u32,
            launchable: bool,
            version: String,
            #[serde(default, skip_serializing)]
            missing: Vec<String>,
            exe_sha256: String,
            #[serde(borrow)]
            luau: &'a RawValue,
            render: &'a RawValue,
            #[serde(default = "empty_rules")]
            auth: &'a RawValue,
            #[serde(default = "empty_rules")]
            net: &'a RawValue,
            #[serde(default = "empty_rules")]
            widgets: &'a RawValue,
        }
        let mut manifest = bundle.join("manifest.json");
        let bytes = std::fs::read(&manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
        let m: Manifest = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if m.schema != 5 || !m.launchable {
            return Err(format!("{} is not a launchable bundle", bundle.display()));
        }
        let mut release = [0; 32];
        for (byte, pair) in release.iter_mut().zip(m.exe_sha256.as_bytes().chunks(2)) {
            *byte = std::str::from_utf8(pair)
                .ok()
                .and_then(|p| u8::from_str_radix(p, 16).ok())
                .ok_or("the manifest has no release digest")?;
        }
        let rules = serde_json::to_vec(&m).map_err(|e| e.to_string())?;
        let version = m.version;
        let missing = m.missing;
        drop(bytes);
        // A large group can queue for minutes. Close can still cancel an open.
        let pause = |wait: Duration| {
            let until = Instant::now() + wait;
            while let Some(left) = until.checked_duration_since(Instant::now()) {
                std::thread::sleep(left.min(LOOK));
                crate::check_stop(asker, None)?;
            }
            Ok(())
        };
        machine_checks::wait_for(1, machine_timeout(deadline), pause)?;
        let starts = Starts::new();
        if let Some(starts) = &starts {
            starts.stagger(deadline, pause)?;
        }
        let remaining = |limit: Duration| {
            deadline.map_or(limit, |end| {
                limit.min(end.saturating_duration_since(Instant::now()))
            })
        };
        if remaining(FULL).is_zero() {
            return Err("timed out".into());
        }
        let until = Instant::now() + remaining(FULL);
        while let Some(starts) = &starts {
            let full = |room| format!("there is too little memory for another engine: {room}");
            if starts.begin(1).map_err(full)?.is_some() {
                break;
            }
            crate::check_stop(asker, None)?;
            if Instant::now() > until {
                return Err(full(Room::now().told()));
            }
            std::thread::sleep(LOOK);
        }
        let asked = Instant::now();
        let proxy = first_answers::needed(until);
        // That takes longer than a moment only where neither way led to Roblox.
        let second = Duration::from_secs(1);
        if asked.elapsed() > 7 * second && proxy.is_none() && remaining(FULL) <= second {
            return Err(crate::unreached(None));
        }
        let first_answers = first_answers::ask(proxy.as_deref()).ok();
        let name = format!("renium-headless-{}", std::process::id());
        let given = std::env::var_os("RENIUM_ISOLATE_DIR");
        let scratch = room::scratch().map_err(|e| format!("creating the engine's folder: {e}"))?;
        // If we cannot share the small copy, each process can still read the bundle.
        let path = scratch.path().join("manifest.json");
        let mut kept: Vec<File> = File::options()
            .write(true)
            .create_new(true)
            .share_mode(FILE_SHARE_READ)
            .attributes(FILE_ATTRIBUTE_TEMPORARY)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
            .open(&path)
            .and_then(|mut file| {
                file.write_all(&rules)?;
                manifest = path;
                Ok(file)
            })
            .into_iter()
            .collect();
        // Even a test profile can be shared by several editors. A --plugin file
        // belongs only to this session and must never replace a file there.
        let folder = scratch.path().join("Plugins");
        for (plugin, name) in plugins::given(plugins)? {
            std::fs::create_dir_all(&folder)
                .and_then(|()| std::fs::copy(plugin, folder.join(name)))
                .map_err(|e| format!("{}: {e}", plugin.display()))?;
        }
        for copy in folder.read_dir().into_iter().flatten().flatten() {
            let hold = File::options()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .open(copy.path());
            kept.extend(hold);
        }
        let (desktop, name) = hidden_desktop(&name);
        // SAFETY: a new unnamed job.
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if desktop.is_null() || job.is_null() {
            return Err(os_error("creating the engine's desktop and job"));
        }
        let (sender, events) = channel();
        let mut engine = Self {
            first_answers,
            peers: Vec::new(),
            leaving: Vec::new(),
            clients: 0,
            events,
            sender,
            next: 0,
            release,
            job,
            opening: 1,
            desktop,
            play: PlayState::Stopped,
            begins: false,
            start_error: None,
            unreplaced: Vec::new(),
            played: None,
            acted: Instant::now(),
            logged: HashMap::new(),
            told: Vec::new(),
            foretold: Vec::new(),
            version,
            missing,
            place: Value::Null,
            unsaved: false,
            changed_at: 0,
            restored: None,
            signed_out: false,
            team: false,
            opened_id: None,
            joined: None,
            began: None,
            same: None,
            sent: false,
            changed: false,
            team_mark: false,
            lost: false,
            ends_team: None,
            loaded: None,
            loading: false,
            closes_saved: None,
            own: Some(scratch.keep()),
            leaves: false,
            kept,
            assistant_lock: None,
            keep_scripts: false,
            stops: false,
            test_copy: None,
            focus: None,
            switching: None,
            arrives: false,
            sign_in,
            here: false,
            account: account.cloned(),
            coded: None,
            address: None,
            again: None,
            code_wait: Duration::from_secs(5),
            limited: false,
            page: None,
            output: Output::default(),
            saving: None,
            wrote: Value::Null,
            publishing: None,
            files: None,
            held: VecDeque::new(),
            hold: Instant::now(),
            said: None,
            shots: Vec::new(),
            asker,
            gone: None,
            refused: false,
            offline: false,
            announced: None,
            refusal: None,
            distrusts: None,
            stuck: false,
            signed_in: false,
            left,
            rescued: None,
            cut: None,
            crowd: Crowd::default(),
            starts,
            ended: None,
        };
        if !engine.missing.is_empty() {
            let text = format!(
                "Rodium has partial support for Studio {}. The missing rules are {}. Check for a newer version of Rodium.",
                engine.version,
                engine.missing.join(", ")
            );
            eprintln!("{text}");
            engine.print(json!({"level":"warning", "from":"headless", "text":text}));
        }
        if !room::limit(job, u64::MAX, false) {
            return Err(os_error("SetInformationJobObject"));
        }
        let (rx, tx) = (pipe()?, pipe()?);
        let mut parent = std::ptr::null_mut();
        // SAFETY: our own pipe ends stay out of the child; it may only duplicate handles into us and
        // wait for our end.
        unsafe {
            SetHandleInformation(rx.1, HANDLE_FLAG_INHERIT, 0);
            SetHandleInformation(tx.0, HANDLE_FLAG_INHERIT, 0);
            let me = GetCurrentProcess();
            let rights = PROCESS_DUP_HANDLE | PROCESS_SYNCHRONIZE;
            if DuplicateHandle(me, me, me, &mut parent, rights, TRUE, 0) == 0 {
                return Err(os_error("DuplicateHandle"));
            }
        }
        let mut contract = vec![
            (
                "RENIUM_BRIDGE_HANDLES",
                format!("{},{},{}", rx.0 as usize, tx.1 as usize, parent as usize),
            ),
            ("RENIUM_MANIFEST_PATH", manifest.display().to_string()),
            ("RENIUM_HEADLESS", format!("{}x{}", size.0, size.1)),
            ("RENIUM_NO_SHELL", "1".into()),
        ];
        if renium_ipc::linux::processes().is_none() {
            // Windows serializes theme queries across editors. Use Qt's built-in style
            // for hidden controls, keeping the native font metrics for panel sizes.
            contract.push(("QT_STYLE_OVERRIDE", "Fusion".into()));
        }
        // Studio's settings, plugins and logs are the user's; a script brings its own.
        let own = engine.own.as_ref().unwrap();
        contract.push((
            "RENIUM_HEADLESS_LOGS",
            own.join("Logs").display().to_string(),
        ));
        if given.is_some() && !plugins.is_empty() {
            contract.push(("RENIUM_SESSION_PLUGINS", folder.display().to_string()));
        } else if given.is_none() && !sign_in {
            // Even without plugins, Studio needs the session's AutoSaves folder.
            contract.push(("RENIUM_ISOLATE_DIR", own.display().to_string()));
            if own_plugins && let Some(local) = std::env::var_os("LOCALAPPDATA") {
                let folder = renium_ipc::plugins_dir(Path::new(&local));
                contract.push(("RENIUM_OWN_PLUGINS", folder.display().to_string()));
            }
        }
        // Only a script's own folder keeps what a game sends from Roblox and everybody else.
        if given.is_none() {
            contract.push(("RENIUM_ONLINE", "1".into()));
        }
        if let Some(port) = first_answers::port() {
            contract.push(("RENIUM_FIRST_ANSWERS", port.to_string()));
        } else {
            engine.first_answers = None;
        }
        if let Some(at) = proxy {
            // A game may ask a server of its developer's at home.
            const NEAR: &str = "localhost,::1,127.0.0.0/8,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16";
            contract.push(("HTTPS_PROXY", format!("http://{at}")));
            contract.push(("HTTP_PROXY", format!("http://{at}")));
            contract.push(("NO_PROXY", NEAR.into()));
        }
        if let Some(address) = renewals::address() {
            contract.push(("RENIUM_RENEWALS", address));
        }
        // Also the default by its number: somebody can change that in Studio, and the server and the
        // players of a test are to be who the editor is.
        if let Some(account) = account {
            let id = match account.id {
                id if id == NEW.id => "new".into(),
                id => id.to_string(),
            };
            contract.push(("RENIUM_ACCOUNT", id));
        }
        if let Some(t) = trace {
            contract.push(("RENIUM_BRIDGE_TRACE", t.display().to_string()));
        }
        let mut environment: Vec<u16> = Vec::new();
        for (name, value) in std::env::vars_os() {
            let name = name.to_string_lossy();
            if !contract.iter().any(|(n, _)| name.eq_ignore_ascii_case(n)) {
                environment.extend(wide(format!("{name}={}", value.to_string_lossy())));
            }
        }
        for (name, value) in contract {
            environment.extend(wide(format!("{name}={value}")));
        }
        environment.push(0);
        let process = start_process(
            bundle,
            &arguments(place),
            &name,
            &environment,
            &[rx.0, tx.1, parent],
            job,
        );
        if let Ok([editor, _]) = process {
            // SAFETY: the new process's handle.
            room::used_by(own, unsafe { GetProcessId(editor) });
        }
        // SAFETY: the child has its own copies, or none.
        unsafe {
            for h in [rx.0, tx.1, parent] {
                CloseHandle(h);
            }
        }
        // SAFETY: our private pipe ends.
        let (to, from) = unsafe { (File::from_raw_handle(rx.1), File::from_raw_handle(tx.0)) };
        let hello = engine.join("edit".into(), process?, to, from);
        // Of an engine that ends already here `open` tells why, as another copy of Studio may do.
        let limit = remaining(Duration::from_secs(180));
        if let Err(why) = hello.and_then(|id| engine.answer(id, limit, None))
            && engine.unusable().is_none()
        {
            return Err(why);
        }
        Ok(engine)
    }

    /// Greet a process of the session and read what it sends.
    fn join(
        &mut self,
        name: String,
        [process, main]: [HANDLE; 2],
        mut to: File,
        from: File,
    ) -> Result<u64, String> {
        // Every Hello advances next. The edit session always has pipe zero.
        let (events, pipe) = (self.sender.clone(), self.next);
        std::thread::spawn(move || read(pipe, from, events));
        // A stopped process can fill its pipe even with a single command. Keep
        // writes ordered and bounded without blocking deadlines or other peers.
        let (send, writes) = sync_channel::<Vec<u8>>(32);
        std::thread::spawn(move || {
            for bytes in writes {
                if to.write_all(&bytes).is_err() {
                    break;
                }
            }
        });
        self.peers.push(Peer {
            name,
            pipe,
            to: send,
            process,
            // SAFETY: this peer owns the handle. Avoid asking Wine for every ID on every join.
            pid: unsafe { GetProcessId(process) },
            lowered: Arc::default(),
            placement: None,
            main,
            stat: None,
            opened: false,
            replacement: false,
            fault: None,
            probe: None,
            plugins: Plugins::default(),
            menu: None,
            submenus: HashMap::new(),
            heard: Instant::now(),
            upload: None,
            saved: None,
            stands: None,
        });
        self.tell();
        let hello = Message::Hello(Hello {
            version: renium_ipc::VERSION,
            capabilities: Hello::EDIT | Hello::PLAY,
            release_sha256: self.release,
        });
        let last = self.peers.len() - 1;
        self.send(last, hello)
    }

    fn send(&mut self, peer: usize, message: Message<'_>) -> Result<u64, String> {
        self.next += 1;
        self.send_as(self.next, peer, message)
    }

    /// `request` is the number of the box or dialog that this answers, or one of ours.
    fn send_as(&mut self, request: u64, peer: usize, message: Message<'_>) -> Result<u64, String> {
        let frame = Frame {
            request,
            document: 0,
            revision: 0,
            message,
        };
        let body = encode_body(&frame).map_err(|e| format!("message: {e:?}"))?;
        let bytes = [&(body.len() as u32).to_le_bytes(), &body[..]].concat();
        let Some(peer) = self.peers.get_mut(peer) else {
            let gone = self.gone.clone();
            return Err(gone.unwrap_or_else(|| "no such process".into()));
        };
        peer.to
            .try_send(bytes)
            .map_err(|e| format!("{} is not reading its requests: {e}", peer.name))?;
        Ok(request)
    }

    /// Take in events until `done` holds or `until` passes; `done` sees each reply.
    fn pump(
        &mut self,
        until: Instant,
        mut done: impl FnMut(&mut Self, Option<&Frame<'_>>) -> Option<Result<Vec<u8>, String>>,
    ) -> Result<Vec<u8>, String> {
        // A zero wait drains pending events. Yield even if more keep coming:
        // recv_timeout(0) succeeds for as long as anything is queued.
        let deadline = until.max(Instant::now() + Duration::from_millis(5));
        loop {
            if let Some(gone) = &self.gone {
                return Err(gone.clone());
            }
            if let Some(result) = done(self, None) {
                return result;
            }
            if self.stops {
                // Until this folder is gone, Studio waits for whoever changes the test's copy.
                let asked = |copy: &mut TempDir| copy.path().join(crate::trial::ASKED).exists();
                self.test_copy.take_if(asked);
            }
            // Before Studio acts on Play we can cancel it. Afterwards Stop must wait
            // for Studio to finish starting the simulation.
            let begins = self.begins || self.play == PlayState::Starting;
            let grace = match self.play {
                PlayState::Stopped => None,
                _ if begins => Some(Duration::ZERO),
                _ => Some(crate::listen::STOP_GRACE),
            };
            crate::check_stop(self.asker, grace)?;
            if let Some(why) = self.crowded() {
                return Err(why);
            }
            let found = |announced: &Receiver<()>| announced.try_recv().is_ok();
            let found = self.offline && self.announced.as_ref().is_some_and(found);
            if (found || self.distrusts.is_some_and(Self::sure)) && !self.peers[0].opened {
                // Studio takes a proxy or other certificates only when it starts.
                self.gone = Some(self.unreached());
                continue;
            }
            for (p, _) in self
                .leaving
                .extract_if(.., |(p, patience)| p.late(patience))
            {
                p.terminate_if_opened();
            }
            let now = Instant::now();
            if now >= deadline {
                return Err("timed out".into());
            }
            if self.again.take_if(|at| *at <= now).is_some() {
                // No answer yet, or a failed one some seconds ago.
                match self.coded.is_none() && crate::page::available() {
                    true => self.no_code(),
                    false => self.ask_code()?,
                }
            }
            let wait = until.saturating_duration_since(now);
            let look = match begins {
                true => Duration::from_millis(20),
                false => LOOK,
            };
            let films = now < self.hold && self.films();
            let held = self.held.pop_front_if(|_| !films);
            let late = held.is_some();
            let event = held.map(|body| (0, Some(body)));
            let (pipe, body) = match event
                .map_or_else(|| self.events.recv_timeout(wait.min(look)), Ok)
            {
                Ok(event) => event,
                Err(RecvTimeoutError::Timeout) if wait > look => continue,
                Err(RecvTimeoutError::Timeout) => return Err("timed out".into()),
                Err(RecvTimeoutError::Disconnected) => unreachable!("the engine holds a sender"),
            };
            let Some(at) = self.peers.iter().position(|p| p.pipe == pipe) else {
                let Some(at) = self.leaving.iter().position(|(p, _)| p.pipe == pipe) else {
                    continue;
                };
                if let Some(body) = body {
                    let frame = decode_body(&body).map_err(|e| format!("message: {e:?}"))?;
                    let name = self.leaving[at].0.name.clone();
                    self.prints(&name, &frame.message);
                } else {
                    let (peer, _) = self.leaving.remove(at);
                    self.left(&peer, false)?;
                }
                continue;
            };
            let Some(body) = body else {
                if at == 0 {
                    let why = self.why().map(|w| format!(": {w}")).unwrap_or_default();
                    let crash = self.recover();
                    self.offline = crash == Some(START);
                    let crash = crash.filter(|_| !self.offline);
                    let crash = crash.map(|c| format!(" ({c:#x})"));
                    let crash = crash.unwrap_or_default();
                    return Err(self.over(format!("the engine ended{crash}{why}")));
                }
                let peer = self.peers.remove(at);
                if !peer.opened {
                    self.opening = self.opening.saturating_sub(1);
                }
                self.tell();
                self.left(&peer, self.begins)?;
                continue;
            };
            let frame = decode_body(&body).map_err(|e| format!("message: {e:?}"))?;
            let over = matches!(frame.message, Message::PlayStateChanged(PlayState::Stopped));
            if at == 0 && !late && (!self.held.is_empty() || over && self.films()) {
                if self.held.is_empty() {
                    self.hold = Instant::now() + Duration::from_secs(10);
                }
                self.held.push_back(body);
                continue;
            }
            self.note(at, &frame)?;
            if frame.request != 0
                && let Some(result) = done(self, Some(&frame))
            {
                return result.map(|_| body);
            }
        }
    }

    /// Whether a process of a test still has a capture.
    fn films(&self) -> bool {
        let of = |s: &Shot| self.peers.iter().skip(1).any(|p| p.pipe == s.pipe);
        self.shots.iter().any(|s| s.result.is_none() && of(s))
    }

    /// Keep the first cause through Stop. A failed launch isn't a game that ended at once.
    fn fail_start(&mut self, why: String) -> Result<(), String> {
        if self.start_error.is_none() {
            self.start_error = Some(why);
            self.send(0, Message::StopPlay)?;
        }
        Ok(())
    }

    /// A process of a test has ended.
    fn left(&mut self, peer: &Peer, starting: bool) -> Result<(), String> {
        let final_attempt = peer.name == "server" || peer.replacement;
        if let Some(code) = crash(peer.process).filter(|&code| code != START) {
            let mut text = format!("the process crashed ({code:#x})");
            if let Some((at, detail)) = &peer.fault
                && at.elapsed() < RECENT
            {
                text.push('\n');
                text.push_str(detail);
            }
            if starting && (peer.opened || final_attempt) {
                return self.fail_start(format!("{}: {text}", peer.name));
            }
            self.print(json!({ "level": "error", "from": peer.name, "text": text }));
            if starting {
                self.unreplaced.push((peer.name.clone(), text));
            }
        } else if starting && !peer.opened && final_attempt {
            self.fail_start(format!("{} exited before opening the place", peer.name))?;
        }
        Ok(())
    }

    /// Pass on what the process called `name` prints.
    fn prints(&mut self, name: &str, message: &Message<'_>) {
        let (level, text, role) = match message {
            Message::LogMessage {
                level,
                text,
                engine: true,
                ..
            } => {
                let level = format!("{level:?}").to_lowercase();
                return self.print(json!({ "level": level, "from": "studio", "text": text }));
            }
            Message::OutputMessage {
                level, text, role, ..
            }
            | Message::LogMessage {
                level, text, role, ..
            } => (level, text, role),
            _ => return,
        };
        let from = match role {
            Some(PlayRole::Server) if name == "edit" => "server",
            Some(PlayRole::Client) if name == "edit" => "client",
            _ => name,
        };
        let level = format!("{level:?}").to_lowercase();
        if (&*level, from) == ("error", "server") && !matches!(self.play, PlayState::Running(_)) {
            let line = text.lines().next().unwrap_or_default().trim_end();
            if let Some(at) = self.foretold.iter().position(|told| told == line) {
                self.foretold.remove(at);
                return;
            }
            self.told.push(line.into());
        }
        self.print(json!({ "level": level, "from": from, "text": text }));
    }

    /// Both sides of a test in the editor's process are gone.
    fn leave_place(&mut self) {
        self.peers[0].stands = None;
        self.peers[0].plugins.end_test();
        self.focus = None;
        self.switching = None;
        self.arrives = false;
    }

    fn note(&mut self, peer: usize, frame: &Frame<'_>) -> Result<(), String> {
        if let Message::BackendFault { detail, .. } = frame.message
            && let Some(probe) = &mut self.peers[peer].probe
            && probe.id == frame.request
        {
            probe.answer = Some(Err(detail.to_owned()));
        }
        self.uploaded(peer, frame)?;
        let name = self.peers[peer].name.as_str();
        if self.publishing == Some(frame.request)
            && matches!(
                frame.message,
                Message::PublishFinished { .. } | Message::BackendFault { .. }
            )
        {
            self.publishing = None;
        }
        if let Some(save) = self.saving.take_if(|s| s.id == frame.request)
            && let Some(asked) = save.path
            && let Message::DocumentSaved { path } = frame.message
            && let Some(file) = Path::new(path).file_name()
        {
            // Studio can add an extension. Keep the caller's long folder name.
            self.wrote = json!(Path::new(&asked).with_file_name(file));
            // With Team Create the place is the one on Roblox, and the file only a copy of it.
            if !self.team {
                self.place = self.wrote.clone();
                self.restored = None;
                self.placed();
            }
        }
        if let Some(shot) = self.shots.iter_mut().find(|s| s.id == frame.request) {
            shot.result = match &frame.message {
                Message::DrawingPicture => {
                    shot.starting = None;
                    if let Some(interval) = shot.interval {
                        // The renderer is answering. Only probe again if progress stops.
                        let next = Instant::now() + interval;
                        shot.late = shot.late.max(next + ANSWER);
                        shot.until = shot.until.max(next + renium_headless::SAVE_FRAME);
                        shot.asked = None;
                    } else {
                        // A long still can hold the thread that would run the probe.
                        shot.asked = Some(0);
                    }
                    None
                }
                Message::Captured(c) => Some(Ok(*c)),
                Message::BackendFault { detail, .. } => Some(Err((*detail).to_owned())),
                other => Some(Err(format!("unexpected reply {other:?}"))),
            };
        }
        match &frame.message {
            Message::LogMessage { .. } | Message::OutputMessage { .. } => {
                let name = self.peers[peer].name.clone();
                self.prints(&name, &frame.message);
            }
            Message::CommandResult(body) => {
                let id = frame.request;
                if let Some(probe) = &mut self.peers[peer].probe
                    && probe.id == id
                {
                    probe.answer = Some(serde_json::from_slice(body).map_err(|e| e.to_string()));
                } else if self.crowd.asked.is_some_and(|(n, _)| n == id) {
                    let count = u64::from(serde_json::from_slice::<u32>(body).unwrap_or(0));
                    self.crowd.place = self.crowd.place.max(count * INSTANCE);
                    self.crowd.asked = None;
                } else if let Some(shot) = self.shots.iter_mut().find(|s| s.asked == Some(id)) {
                    shot.asked = Some(0);
                }
            }
            Message::PlayStateChanged(state) if name == "edit" => {
                if self.play != *state && !matches!(state, PlayState::Running(_)) {
                    // A queued Solo picture must not capture Edit after Stop.
                    for s in self.shots.iter_mut().filter(|s| s.queued.is_some()) {
                        s.result = Some(Err("the view changed before the capture began".into()));
                    }
                }
                let left = matches!(self.play, PlayState::Running(_));
                (self.play, self.played) = (*state, Some(Instant::now()));
                self.ended = None;
                // Studio may be asking something at Stop; its answer does not wait for the disk.
                if *state != PlayState::Stopping {
                    self.closing_errors();
                }
                // The previous game's last save can fail while this one is still starting.
                if matches!(state, PlayState::Running(_)) {
                    self.told.clear();
                    self.foretold.clear();
                }
                if *state == PlayState::Starting && left {
                    self.leave_place();
                    self.arrives = true;
                }
                if *state == PlayState::Stopped {
                    self.leave_place();
                    // Clients whose server ended by itself wait for it a long time.
                    for p in self.peers.drain(1..).filter(|p| p.opened) {
                        let patience = p.patience(LEAVE);
                        self.leaving.push((p, patience));
                    }
                    self.opening = usize::from(!self.peers[0].opened);
                }
                self.tell();
            }
            Message::DebugStateChanged {
                stack, exception, ..
            } => {
                let since = self.peers[peer].stands.take().map(|s| s.0);
                self.peers[peer].stands = stack.first().map(|f| {
                    let mut at = json!({ "script": f.name, "line": f.line });
                    if let Some(error) = exception {
                        at["error"] = error.trim().into();
                    }
                    (since.unwrap_or_else(Instant::now), at)
                });
                self.tell();
            }
            // What Studio asks for when Roblox no longer accepts its version. The copy cannot update
            // itself.
            Message::RelaunchRequested { args } if args.contains("forceretrystartupupdate") => {
                self.refused = true;
                self.gone = Some("Roblox no longer accepts this version of Studio".into());
            }
            Message::TeamMark(pending) if name == "edit" => self.team_mark = *pending,
            Message::Edited { at } if name == "edit" => {
                self.team_mark = false;
                self.changed_at = *at;
                self.changed = true;
                self.unsaved = !self.team;
                self.tell();
            }
            Message::HistoryState { dirty, .. } if name == "edit" => {
                // Studio can have saved it by itself.
                self.sent |= self.changed && !dirty;
                // In Team Create Roblox has every change at once.
                self.changed = *dirty;
                self.unsaved = *dirty && !self.team;
                self.tell();
            }
            Message::CloudState {
                team_create,
                place_id,
                ..
            } if name == "edit" => {
                self.opened_id = Some(*place_id);
                let lost = self.team && !team_create && self.ends_team.is_none();
                if *team_create && !self.team {
                    self.joined = Some(Instant::now());
                    self.sent = false;
                }
                self.team = *team_create;
                self.unsaved &= !self.team;
                self.tell();
                if lost {
                    return Err(self.team_ended());
                }
            }
            Message::CancellableDialog(state) => {
                let state: Value = serde_json::from_str(state).unwrap_or_default();
                let (shown, session) = (state["enabled"] == true, state["session"].as_u64());
                let over = if self.ends_team.is_some() {
                    // Another editor of the experience can switch it off at the same moment. Studio then
                    // tries again and again to join a session that is over.
                    !shown && state["cancelButtonEnabled"] == true
                } else {
                    // Studio opens the place again by itself. It lost the session, and the place stopped
                    // before it could say so.
                    let stopped = self.play == PlayState::Stopped;
                    shown && self.team && stopped && self.loaded.is_some() && session > self.loaded
                };
                self.loading = shown;
                if !shown {
                    self.loaded = session;
                }
                if over {
                    return Err(self.team_ended());
                }
            }
            Message::LoginWaiting(wait) => {
                if *wait == LoginWait::Refused(UNTRUSTED) {
                    self.distrusts = Some(Instant::now());
                    return Ok(());
                }
                self.offline = !matches!(wait, LoginWait::Over | LoginWait::Turn);
                if *wait == LoginWait::Over && !self.signed_in {
                    self.signed_in = true;
                    self.tell();
                }
                self.refusal = match wait {
                    LoginWait::Refused(answer) => Some(*answer),
                    _ => None,
                };
                self.distrusts = self.distrusts.filter(|_| self.offline);
                if self.offline && !self.peers[0].opened && self.announced.is_none() {
                    self.announced = Some(first_answers::look());
                }
            }
            Message::LoginRequested { .. } if name == "edit" && !self.place.is_null() => {
                // This notification can arrive in the middle of a save or while nobody is listening.
                if !self.signed_out {
                    self.signed_out = true;
                    self.tell();
                    let text = format!(
                        "Studio signed out. Save your changes locally, then sign in with {} and reopen the place.",
                        Account::sign_in(self.account.as_ref())
                    );
                    self.print(json!({ "level": "warning", "from": "headless", "text": text }));
                }
            }
            Message::LoginRequested { ended } => {
                let why = match (ended, &self.account) {
                    (true, Some(a)) => {
                        format!("Roblox rejected the saved Studio sign-in of {}", a.name)
                    }
                    (true, None) => "Roblox rejected the saved Studio sign-in".into(),
                    (false, Some(a)) if a.id == NEW.id => "sign in with the account to add".into(),
                    (false, _) => "nobody is signed in to Studio here".into(),
                };
                if !self.sign_in {
                    let why = format!(
                        "{why}: sign in with {}, then open again",
                        Account::sign_in(self.account.as_ref())
                    );
                    if self.begins && peer != 0 {
                        return self.fail_start(format!("{name}: {why}"));
                    }
                    return Err(why);
                }
                println!("{}{}.", why[..1].to_uppercase(), &why[1..]);
                // The address needs no connection. A code can take a while or get lost.
                if self.coded.is_none() && self.again.is_none() && self.page.is_none() {
                    self.send(0, Message::LoginPage(LoginAction::Page))?;
                }
                if !self.here {
                    self.ask_code()?;
                }
            }
            Message::CloudResponse { body, .. } if self.sign_in => {
                let told: Value = serde_json::from_slice(body).unwrap_or_default();
                let told = &told["loginDevice"];
                if told["nowhere"] == true {
                    println!("\nThe page could not open here.");
                    self.here = false;
                    self.ask_code()?;
                } else if told["limit"] == true {
                    if !std::mem::replace(&mut self.limited, true) {
                        println!(
                            "\nRoblox gives one internet address 10 codes a minute, and they are used up. Rodium waits for the next one."
                        );
                    }
                } else if let Some(code) = told["code"].as_str() {
                    self.again = None;
                    self.limited = false;
                    self.coded.get_or_insert(true);
                    if let Some((_, ready)) = &self.address {
                        let _ = ready.try_send(());
                    }
                    println!(
                        "\nNear this computer: on a device where you are signed in to Roblox, go to More > Quick sign in and enter {code}\nIn a browser that is https://www.roblox.com/crossdevicelogin/ConfirmCode\nIt can sign Studio out on your other computers."
                    );
                } else if told["none"] == true
                    || told["failed"] == true && self.coded.is_none() && crate::page::available()
                {
                    self.no_code();
                } else if told["failed"] == true && self.coded != Some(false) {
                    // Roblox gives an address 10 codes a minute.
                    self.again = Some(Instant::now() + Duration::from_secs(7));
                }
            }
            Message::LoginUrl(url) if self.here => {
                println!(
                    "\nSign in to Roblox {}\nTo sign in from another device: {} --no-browser",
                    crate::page::here().unwrap_or_default(),
                    Account::sign_in(self.account.as_ref())
                );
                let (events, address) = (self.sender.clone(), url.0.to_owned());
                self.page = Some(Page::show(url.0.into(), move |shown| {
                    let _ = match shown {
                        Shown::Answer(link) => {
                            events.send(told(Message::LoginAnswer(Secret(&link))))
                        }
                        Shown::Closed => events.send(told(Message::LoginFailed(
                            "the window was closed before anybody had signed in",
                        ))),
                        // Then it is as on a computer without a screen.
                        _ => {
                            let body = br#"{"loginDevice":{"nowhere":true}}"#;
                            let _ = events.send(told(Message::CloudResponse { status: 200, body }));
                            events.send(told(Message::LoginUrl(Secret(&address))))
                        }
                    };
                }));
            }
            Message::LoginUrl(url) => {
                println!(
                    "\nYou can use the address below to sign in from anywhere, even if no code appears.\nOpen a new browser tab, press F12 and choose Network. Then open this address in that tab and sign in.\n{}\nIf the browser asks to open Roblox Studio, cancel. The last \"authorizations\" in the list has a response with a link that begins with {LINK}/?code=. Copy it and enter it here within a minute. Give it to nobody else.",
                    url.0
                );
                let events = self.sender.clone();
                let (ready, page) = sync_channel(1);
                if self.coded == Some(true) {
                    let _ = ready.try_send(());
                }
                self.address = Some((url.0.into(), ready));
                let mut needs_link = true;
                std::thread::spawn(move || {
                    let started = Instant::now();
                    for line in std::io::stdin().lines().map_while(Result::ok) {
                        if let Some(at) = line.find(LINK) {
                            let link = line[at..].split(['\'', '"', ' ']).next().unwrap();
                            let link = link.replace(r"\u0026", "&");
                            let _ = events.send(told(Message::LoginAnswer(Secret(&link))));
                            needs_link = false;
                        }
                    }
                    // The page can still be opening when a script closes its input.
                    let wait = crate::page::FIRST_CODE.saturating_sub(started.elapsed());
                    if needs_link && page.recv_timeout(wait).is_err() {
                        let _ = events.send(told(Message::LoginFailed(
                            "input closed before you entered the link. Run the command again in a terminal.",
                        )));
                    }
                });
                self.open_page();
            }
            // From the page or the terminal.
            Message::LoginAnswer(link) => {
                self.again = None;
                self.send(0, Message::LoginAnswer(*link))?;
            }
            Message::LoginFailed(why) if self.sign_in => {
                return Err(match *why {
                    "" => "this link belongs to another sign-in: start this one again".into(),
                    why => why.to_owned(),
                });
            }
            // Back to its start page after the box that says why a place does not open.
            Message::StartPage { .. } => {
                // EndTest can shut down a server while a player is still joining.
                // Keep the player's warning and wait for the test to finish.
                let leaving = self.play == PlayState::Stopping && name.starts_with("client");
                if let Some(why) = self.why()
                    && !leaving
                {
                    return Err(why);
                }
            }
            Message::PlayFocus { role, .. } if self.focus != *role => {
                self.focus = *role;
                self.switching = None;
            }
            Message::CancelPlayFocus | Message::BackendFault { .. }
                if self.switching == Some(frame.request) =>
            {
                self.switching = None
            }
            Message::BackendFault {
                code: FAULT,
                detail,
            } => {
                let why = detail.lines().next().unwrap_or_default();
                let fault = if peer == 0 {
                    &mut self.said
                } else {
                    &mut self.peers[peer].fault
                };
                *fault = Some((Instant::now(), why.to_owned()));
            }
            Message::BackendFault { code: STUCK, .. } if peer == 0 && !self.peers[0].opened => {
                self.stuck = true;
                return Err("Studio stopped responding before sign-in".into());
            }
            Message::BackendFault {
                code: START,
                detail,
            } if self.begins && peer != 0 && !self.peers[peer].opened => {
                self.fail_start(format!("{name}: {detail}"))?;
            }
            Message::BackendFault { detail, .. } if frame.request == 0 => {
                self.said = Some((Instant::now(), (*detail).to_owned()));
                self.print(json!({ "level": "error", "from": "engine", "text": detail }));
            }
            Message::DialogState(state) => {
                for (text, answer) in self.peers[peer].plugins.dialogs(state) {
                    self.print(json!({ "level": "error", "from": "studio", "text": text }));
                    self.send(peer, Message::DialogResponse(&answer))?;
                }
            }
            // The engine waits for an answer to each of its dialogs.
            Message::FileDialog {
                mode,
                caption,
                filter,
                ..
            } => {
                let files = if *mode == 3
                    && filter.contains(".rbxl")
                    && let Some(s) = &mut self.saving
                {
                    Some(std::mem::take(&mut s.file))
                } else {
                    self.files.take()
                };
                let path = match files {
                    Some(files) if files.is_empty() => {
                        let why = "Studio asks for another file, as the place's own is read-only, in \
                                   use or not there; give `save` a `path`";
                        self.said = Some((Instant::now(), why.into()));
                        files
                    }
                    Some(files) => files,
                    None => {
                        let text = format!(
                            "a plugin asked for a file ({caption}) and got none; name it in `files` of \
                             the request that leads there"
                        );
                        self.print(json!({ "level": "warning", "from": name, "text": text }));
                        String::new()
                    }
                };
                self.send_as(frame.request, peer, Message::FileDialogResult(&path))?;
            }
            Message::Plugins(list) => {
                let one =
                    |p: &PluginInfo| json!({ "id": p.id, "name": p.name, "enabled": p.enabled });
                self.peers[peer].plugins.list = list.iter().map(one).collect();
            }
            Message::PluginCommandsChanged {
                removed, upserted, ..
            } => {
                let Peer { plugins, heard, .. } = &mut self.peers[peer];
                *heard = Instant::now();
                removed
                    .iter()
                    .for_each(|id| drop(plugins.buttons.remove(*id)));
                for c in upserted.iter() {
                    let button = button(c.uri, c.text, c.tooltip, c.enabled, c.checked);
                    plugins
                        .buttons
                        .insert(c.uri.into(), (c.model.into(), button));
                }
            }
            Message::PluginWidgetsChanged { removed, upserted } => {
                let Peer { plugins, heard, .. } = &mut self.peers[peer];
                *heard = Instant::now();
                removed
                    .iter()
                    .for_each(|id| drop(plugins.panels.remove(*id)));
                for w in upserted.iter() {
                    plugins
                        .panels
                        .insert(w.id.into(), panel(w.id, w.title, w.open));
                }
            }
            Message::PluginMenuShown { menu: 0, .. } => self.clear_menu(peer),
            Message::PluginMenuShown { menu, items } => {
                let of = &mut self.peers[peer];
                of.heard = Instant::now();
                // Submenus arrive before their parent. Only keep a menu here while building the tree.
                if let Some(id) = of.menu.replace(*menu) {
                    of.submenus.insert(id, of.plugins.menu.take());
                }
                let shown = items.iter().enumerate().filter(|(_, i)| !i.separator);
                let shown = shown.map(|(at, i)| {
                    // One that is in several others, or in itself, came once.
                    let items = (i.submenu)
                        .map(|sub| of.submenus.remove(&sub).unwrap_or_else(|| json!([])));
                    item(*menu, at, i.text, i.enabled, i.checked, items)
                });
                of.plugins.menu = shown.collect();
            }
            Message::KeepScriptChanges => {
                let keep = self.keep_scripts;
                let answer = Message::MessageBoxResult(if keep { 1 } else { 2 });
                self.send_as(frame.request, peer, answer)?;
                if !keep {
                    let text = "Discarded script changes made during Play. Use stop with keepScripts set to true to keep them in Edit.";
                    self.print(json!({ "level": "warning", "from": "studio", "text": text }));
                }
            }
            Message::MessageBox {
                title,
                text,
                details,
                default,
                buttons,
                labels,
                ..
            } => {
                // Studio can announce the shutdown with just an OK box and exit
                // normally, without asking for a relaunch.
                let outdated = *title == "Roblox Studio"
                    && text.starts_with("The version of Roblox Studio is out of date.");
                if outdated && peer == 0 && self.place.is_null() {
                    self.refused = true;
                }
                // Studio cannot continue. Its default button just opens Creator Hub.
                if peer == 0
                    && self.place.is_null()
                    && *title == "Roblox Studio"
                    && text.starts_with("This system does not meet the minimum requirements")
                {
                    return Err(if Room::now().all < 3 * GB {
                        format!("{text}. Try a machine with at least 4 GB of memory.")
                    } else {
                        format!("{text}. {details}")
                    });
                }
                const YES: u32 = 0x4000;
                if buttons & YES != 0 && self.ends_team == Some(true) {
                    self.ends_team = Some(false);
                    self.send_as(frame.request, peer, Message::MessageBoxResult(YES))?;
                    return Ok(());
                }
                let runs = *details == renium_ipc::RUNS_ON;
                let more = if runs { String::new() } else { plain(details) };
                let said = format!("{}\n{more}", plain(text));
                let said = said.trim().replace('\n', ": ");
                // What a plugin may do is for the user to say, and Studio keeps it.
                if let Some(mut asked) = question(&said, *buttons, labels) {
                    asked["box"] = frame.request.into();
                    if runs {
                        asked["running"] = true.into();
                    }
                    let (one, on) = (labels.join(", "), there(name));
                    let text = format!("{said} (`press` one of {one}{on})");
                    self.print(json!({ "level": "warning", "from": "studio", "text": text }));
                    self.peers[peer].plugins.asked.push(asked);
                    return Ok(());
                }
                self.print(json!({ "level": "warning", "from": name, "text": said }));
                self.said = Some((Instant::now(), said));
                // "Studio will close automatically when complete" is no question. Studio ends it.
                if labels.is_empty() {
                    self.closes_saved = Some(Instant::now());
                    return Ok(());
                }
                // "Try Again" would ask for ever; the other button closes the box.
                const RETRY: u32 = 0x80000;
                let answer = match *default {
                    RETRY => buttons & !RETRY,
                    default => default,
                };
                self.send_as(frame.request, peer, Message::MessageBoxResult(answer))?;
                if outdated && self.begins && peer != 0 && !self.peers[peer].opened {
                    self.fail_start(format!("{}: {text}", self.peers[peer].name))?;
                }
            }
            Message::MessageBoxGone => self.peers[peer].plugins.gone(frame.request),
            // Studio's window for assets on Roblox. A plugin that wants the number of one can have it.
            Message::AssetConfig(job) => {
                let job: Value = serde_json::from_str(job).unwrap_or_default();
                let asked = plugins::asset(&job, name);
                let text = match &asked {
                    Ok((_, text)) | Err(text) => text,
                };
                self.print(json!({ "level": "warning", "from": "studio", "text": text }));
                match asked {
                    Ok((asked, _)) => self.peers[peer].plugins.asked.push(asked),
                    Err(_) => {
                        self.send(peer, Message::AssetConfig(r#"{"op":"close","id":0}"#))?;
                    }
                }
            }
            Message::DocumentOpened { .. } => {
                if name == "edit" {
                    // Also when Studio opened it again by itself, as it does for Team Create.
                    (self.changed, self.unsaved, self.same) = (false, false, None);
                    self.team_mark = false;
                }
                if !self.peers[peer].opened {
                    self.peers[peer].opened = true;
                    self.opening = self.opening.saturating_sub(1);
                    self.crowd.looked = None;
                }
                self.tell();
            }
            Message::PlayPeer {
                role,
                process,
                rx,
                tx,
            } => {
                let name = match role {
                    PlayRole::Server => {
                        self.clients = 0;
                        "server".to_owned()
                    }
                    PlayRole::Client => {
                        self.clients += 1;
                        format!("client{}", self.clients)
                    }
                };
                self.join_test(name, *process, *rx, *tx)?;
            }
            Message::ReplacePlayer {
                number,
                process,
                rx,
                tx,
            } => {
                let name = format!("client{number}");
                // The old pipe and the server's announcement can arrive in either order.
                self.unreplaced.retain(|(old, _)| old != &name);
                if let Ok(at) = self.peer(&name) {
                    let old = self.peers.remove(at);
                    self.left(&old, false)?;
                } else {
                    self.opening += 1;
                }
                self.join_test(name, *process, *rx, *tx)?;
                self.peers.last_mut().unwrap().replacement = true;
                // The unnumbered "client" always picks the first player.
                self.peers.sort_by_key(|p| {
                    p.name
                        .strip_prefix("client")
                        .and_then(|n| n.parse::<u8>().ok())
                });
            }
            _ => {}
        }
        Ok(())
    }

    fn join_test(&mut self, name: String, process: u64, rx: u64, tx: u64) -> Result<(), String> {
        // SAFETY: handles the bridge duplicated into this process for us.
        let (to, from) = unsafe {
            (
                File::from_raw_handle(tx as _),
                File::from_raw_handle(rx as _),
            )
        };
        self.join(name, [process as HANDLE, std::ptr::null_mut()], to, from)?;
        Ok(())
    }

    /// Send `message` and wait for its reply.
    fn call(
        &mut self,
        peer: usize,
        message: Message<'_>,
        timeout: Duration,
    ) -> Result<Vec<u8>, String> {
        let id = self.send(peer, message)?;
        self.answer(id, timeout, (peer != 0).then_some(self.peers[peer].pipe))
    }

    fn answer(&mut self, id: u64, timeout: Duration, test: Option<u64>) -> Result<Vec<u8>, String> {
        self.pump(Instant::now() + timeout, |e, frame| {
            // A departing player closes its pipe. Run and Solo lose their scripts
            // at Stop but keep the editor's pipe.
            if let Some(pipe) = test {
                if e.play == PlayState::Stopped {
                    return Some(Err("the test ended before the request finished".into()));
                }
                if e.arrives {
                    return Some(Err(crate::LEFT.into()));
                }
                if let Err(why) = e.on_pipe(pipe) {
                    return Some(Err(why));
                }
            }
            let frame = frame.filter(|f| f.request == id)?;
            Some(match frame.message {
                Message::BackendFault { detail, .. } => Err(detail.to_owned()),
                Message::TransactionRejected { reason } => Err(reason.to_owned()),
                Message::DocumentSaved { path: "" } => {
                    Err("the place was not saved, its file is as it was".into())
                }
                _ => Ok(Vec::new()),
            })
        })
    }

    fn ask_code(&mut self) -> Result<(), String> {
        self.code_wait = (self.code_wait * 2).min(Duration::from_secs(60));
        self.again = Some(Instant::now() + self.code_wait);
        self.send(0, Message::QuickSignIn(true))?;
        Ok(())
    }

    /// Studio has no code, or did not get one in time. Roblox's page has one where it can open.
    fn no_code(&mut self) {
        self.again = None;
        self.coded = Some(false);
        self.open_page();
    }

    /// Needs the address, which can come after the word that Studio has no code.
    fn open_page(&mut self) {
        let Some((url, ready)) = self.address.take_if(|_| self.coded == Some(false)) else {
            return;
        };
        if !crate::page::available() {
            return;
        }
        let events = self.sender.clone();
        self.page = Some(Page::open(url, false, move |shown| {
            if !matches!(shown, Shown::Limit) {
                let _ = ready.try_send(());
            }
            let body = match shown {
                Shown::Answer(link) => {
                    let _ = events.send(told(Message::LoginAnswer(Secret(&link))));
                    return;
                }
                Shown::Code(code) => json!({ "loginDevice": { "code": code } }),
                Shown::Limit => json!({ "loginDevice": { "limit": true } }),
                Shown::Closed | Shown::Nowhere => return,
            };
            let _ = events.send(told(Message::CloudResponse {
                status: 200,
                body: body.to_string().as_bytes(),
            }));
        }));
    }

    /// The user's number, once somebody is signed in. Until then the terminal shows the code to
    /// enter on another device, and the next one when it is too old.
    pub fn sign_in(&mut self) -> Result<u64, String> {
        let state = self.call(0, Message::QueryAccounts, Duration::from_secs(1800))?;
        match decode_body(&state).map(|f| f.message) {
            Ok(Message::AccountsState {
                active: Some(a), ..
            }) => Ok(a.user_id),
            other => Err(format!("unexpected reply {other:?}")),
        }
    }

    /// The name Studio's program takes `path` by. It saves into a new file beside the place, whose name
    /// is 14 characters longer.
    fn fitting(path: &str) -> Result<String, String> {
        let short = renium_headless::fitting(Path::new(path), 246);
        let short = short.display().to_string();
        match short.encode_utf16().count() {
            n @ 260.. => Err(format!(
                "Studio takes a path of up to 259 characters. Shorten this one (Studio sees {n}): {path}"
            )),
            _ => Ok(short),
        }
    }

    /// Open what `place` is the name of in `status`, as in `changes`, a copy of it from a session that
    /// ended with unsaved changes. The place's own file stays as it is until a save.
    pub fn open(
        &mut self,
        place: Value,
        changes: Option<&Path>,
        timeout: Duration,
    ) -> Result<(), String> {
        let until = Instant::now() + timeout;
        if place.is_null() {
            // Start page only. Wait for sign-in before asking Studio for the user's lists.
            self.pump(until, |e, _| e.signed_in.then(|| Ok(Vec::new())))?;
            return Ok(());
        }
        let id = |key: &str| place[key].as_u64().ok_or(format!("{key} is missing"));
        let changed = changes
            .map(|from| {
                // Scripts and plugins see the name of the file.
                let own = self.own.as_ref().ok_or("the editor has closed")?;
                let name = Path::new(place.as_str().unwrap_or_default()).file_stem();
                let mut file = own.join(RESTORED).join(name.unwrap_or_default());
                file.as_mut_os_string().push(".");
                file.as_mut_os_string()
                    .push(from.extension().unwrap_or_default());
                std::fs::create_dir_all(file.parent().unwrap())
                    .and_then(|()| std::fs::copy(from, &file))
                    .map_err(|e| format!("{}: {e}", from.display()))?;
                Ok::<_, String>(file)
            })
            .transpose()?;
        let path = match &changed {
            Some(file) => Some(Self::fitting(&file.to_string_lossy())?),
            None => place.as_str().map(Self::fitting).transpose()?,
        };
        // The window may just have closed it.
        if let Some(rest) = place["placeId"].as_u64().and_then(team::rest) {
            self.wait(rest.min(timeout))?;
        }
        let message = match &path {
            Some(path) => Message::OpenDocument { path },
            None => Message::OpenCloudPlace {
                universe_id: id("universeId")?,
                place_id: id("placeId")?,
            },
        };
        if place["version"].is_u64() {
            // The engine opens an older version by itself as it starts.
            self.pump(until, |e, _| e.peers[0].opened.then(|| Ok(Vec::new())))?;
        } else {
            if let Some(place) = place["placeId"].as_u64() {
                let members = self.ask_roblox(&team::members_url(place), false);
                self.began = members.ok().and_then(|answer| team::empty(&answer));
            }
            self.call(0, message, timeout)?;
        }
        self.said = None;
        // The first step reports Team Create as well as giving the camera and UI their size.
        self.pump(until, |e, _| e.opened_id.map(|_| Ok(Vec::new())))?;
        self.place = crate::opened(place, self.opened_id.unwrap())?;
        self.unsaved |= changed.is_some();
        self.restored = changed;
        self.crowd.place = room::held(self.peers[0].process);
        if let Some(starts) = &self.starts {
            starts.done(None);
        }
        self.placed();
        Ok(())
    }

    /// Why another copy of Studio may open the place that this one did not: Roblox refuses this one,
    /// or its engine ended by itself.
    pub fn unusable(&self) -> Option<&'static str> {
        match self.refused {
            true => Some(installed::REFUSED),
            false if self.offline => None,
            // Studio can end before we write Hello or Open, before we read the end of its pipe.
            // SAFETY: the editor owns the process handle.
            false => self
                .peers
                .first()
                .is_none_or(|p| unsafe { WaitForSingleObject(p.process, 0) == WAIT_OBJECT_0 })
                .then_some(installed::FAILED),
        }
    }

    /// The previous save can still change which file the next one will write.
    fn wait_saved(&mut self, until: Instant) -> Result<(), String> {
        self.pump(until, |e, _| e.saving.is_none().then(|| Ok(Vec::new())))
            .map(drop)
    }

    /// Save to the place's file, or to `path`, which is its file from then on. With Team Create `path`
    /// gets a copy.
    pub fn save(&mut self, path: Option<String>, timeout: Duration) -> Result<(), String> {
        let until = Instant::now() + timeout;
        self.wait_saved(until)?;
        if self.team && path.is_none() {
            return Err("choose a local file first".into());
        }
        self.wrote = self.place.clone();
        // For Studio the place is in the copy that it opened.
        let path = path.or_else(|| {
            self.restored.as_ref()?;
            self.place.as_str().map(str::to_owned)
        });
        let save_as = path.is_some();
        if let Some(file) = path.as_deref().or(self.place.as_str()) {
            if let Ok(info) = std::fs::metadata(file) {
                if info.is_dir() {
                    return Err(format!("{file} is a folder. Choose a file to save to"));
                }
                if info.permissions().readonly() {
                    return Err("the place was not saved, its file is write-protected".into());
                }
            } else if let Some(parent) = Path::new(file).parent().filter(|p| p.is_file()) {
                return Err(format!("{} is a file. Choose a folder", parent.display()));
            }
        }
        let file = path.as_deref().map_or(Ok(String::new()), Self::fitting)?;
        self.said = None;
        let id = self.send(0, Message::SaveDocument { save_as })?;
        self.saving = Some(Saving {
            id,
            path: path.clone(),
            file,
        });
        match self.answer(id, until.saturating_duration_since(Instant::now()), None) {
            Ok(_) => Ok(()),
            Err(e) if e == "timed out" => Err("timed out, the save may still finish".into()),
            Err(mut e) => {
                self.send(0, Message::KeepStepping(1000))?;
                e = self.with_reason(e, until);
                // Studio reports "access denied" even when a reader simply
                // disallows replacement. Ask for the same access without changing the file.
                if let Some(file) = path.as_deref().or(self.place.as_str())
                    && File::options()
                        .access_mode(DELETE)
                        .open(file)
                        .is_err_and(|e| e.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32))
                {
                    e = format!("Another program holds {file}. Release its lock and retry. {e}");
                }
                Err(e)
            }
        }
    }

    // Studio's GamePublishFinished goes to every listener, without a request number.
    // A publish still pending after a timeout must not answer the next one.
    fn wait_cloud(&mut self, until: Instant) -> Result<(), String> {
        self.wait_saved(until)?;
        self.pump(until, |e, _| e.publishing.is_none().then(|| Ok(Vec::new())))
            .map(drop)
            .map_err(|e| match &e[..] {
                "timed out" => "timed out waiting for the previous publish".into(),
                _ => e,
            })
    }

    pub fn save_version(&mut self, notes: &Value, timeout: Duration) -> Result<Value, String> {
        self.wait_cloud(Instant::now() + timeout)?;
        let mut args = self.place.clone();
        args["notes"] = notes.clone();
        let saved = self.studio_tool(json!({"name":"save_place","args":args}), timeout)?;
        self.sent |= saved["status"] == "Saved";
        Ok(saved)
    }

    /// Send the open place to Roblox as a new version of `to`, its experience and its number there.
    /// Players get it with `live`.
    pub fn publish(
        &mut self,
        to: Option<[u64; 2]>,
        live: bool,
        timeout: Duration,
    ) -> Result<(), String> {
        let until = Instant::now() + timeout;
        self.wait_cloud(until)?;
        if self.play != PlayState::Stopped {
            return Err("cannot publish during a test".into());
        }
        // An older version is a copy of its own.
        let own =
            |key: &str| (self.place["version"].is_null()).then(|| self.place[key].as_u64())?;
        let own = own("universeId").zip(own("placeId")).map(|(u, p)| [u, p]);
        let [universe_id, place_id] = to
            .or(own)
            .ok_or("this place is not on Roblox; give the placeId and universeId to replace")?;
        // A file or another place on Roblox stays what is open. An older version goes to its place.
        let stays = self.place.is_string() || own.is_some_and(|own| own != [universe_id, place_id]);
        self.sent = true;
        let id = self.send(
            0,
            Message::PublishPlace {
                universe_id,
                place_id,
                publish: live,
            },
        )?;
        self.publishing = Some(id);
        let finished = |_: &mut Self, frame: Option<&Frame<'_>>| {
            Some(match frame.filter(|f| f.request == id)?.message {
                Message::PublishFinished {
                    universe_id: actual,
                    ..
                } if actual != 0 && actual != universe_id => {
                    Err("Studio confirmed a different experience".into())
                }
                Message::PublishFinished { success: true, .. } => Ok(Vec::new()),
                Message::PublishFinished {
                    success: false,
                    failure,
                    message,
                    ..
                } => Err(match failure {
                    PublishFailure::TeamCreateConflict => {
                        "not sent: somebody edits this place in Team Create".into()
                    }
                    _ if message.is_empty() => "Roblox did not take the place".into(),
                    _ => format!("Roblox did not take the place: {message}"),
                }),
                Message::BackendFault { detail, .. } => Err(detail.to_owned()),
                _ => return None,
            })
        };
        let left = until.saturating_duration_since(Instant::now());
        self.pump(Instant::now() + left, finished)
            .map_err(|e| match &e[..] {
                "timed out" => "timed out, the place may still get to Roblox".into(),
                _ => e,
            })?;
        if stays {
            return Ok(());
        }
        self.place = json!({ "placeId": place_id, "universeId": universe_id });
        self.restored = None;
        self.placed();
        Ok(())
    }

    /// Turn Team Create on or off for the open place. The engine then opens it again, from Roblox.
    /// False if it does not: Roblox can switch it off without ending a session that has only begun, and
    /// Studio waits for that end.
    pub fn team_create(&mut self, on: bool, timeout: Duration) -> Result<bool, String> {
        const SAVES: Duration = Duration::from_secs(10);
        const ENDS: Duration = Duration::from_secs(4);
        let until = Instant::now() + timeout;
        self.wait_cloud(until)?;
        if self.play != PlayState::Stopped {
            return Err("cannot switch Team Create during a test".into());
        }
        if self.place["placeId"].is_null() || self.place["version"].is_u64() {
            return Err("this place is not on Roblox".into());
        }
        if self.team == on {
            return Ok(true);
        }
        // Studio itself saves the place when it is switched off, with what others changed.
        self.sent |= !on;
        let left = until.saturating_duration_since(Instant::now());
        if on && let Some(next) = self.next_team() {
            self.wait(next.saturating_duration_since(Instant::now()).min(left))?;
        } else if !on && (self.changed || self.team_mark) {
            // Studio opens the last version again, and that lacks what was changed right before.
            self.publish(None, false, left)?;
        }
        let left = until.saturating_duration_since(Instant::now());
        self.ends_team = Some(!on);
        self.closes_saved = None;
        let url = team::enabled_url(&self.place["universeId"]);
        let (mut look, mut outlives) = (Instant::now() + ENDS, 0);
        let done = self
            .call(0, Message::SetTeamCreate { enabled: on }, left)
            .and_then(|_| {
                loop {
                    // At rest the place would not hear from Roblox that it has to open again.
                    self.send(0, Message::KeepStepping(1000))?;
                    let end = until.min(Instant::now() + Duration::from_secs(1));
                    match self.pump(end, |e, _| (e.team == on).then(|| Ok(Vec::new()))) {
                        // The save went through the session, which another editor has ended.
                        Err(e)
                            if e == "timed out"
                                && self.closes_saved.is_some_and(|t| t.elapsed() > SAVES) =>
                        {
                            break Err(self.team_ended());
                        }
                        Err(e) if e == "timed out" && end < until => (),
                        done => break done,
                    }
                    if !on && !self.loading && Instant::now() > look {
                        let answer = self.ask_roblox(&url, false);
                        outlives += u32::from(answer.is_ok_and(|answer| team::is_off(&answer)));
                        if outlives == 2 {
                            break Ok(Vec::new());
                        }
                        look = Instant::now() + ENDS;
                    }
                }
            });
        self.ends_team = None;
        done?;
        if self.team != on {
            return Ok(false);
        }
        self.began = Some(on);
        self.wait(Duration::from_millis(50))?;
        Ok(true)
    }

    pub fn studio_tool(&mut self, work: Value, timeout: Duration) -> Result<Value, String> {
        // Even a read of Assistant settings leaves an empty lock in %TMP%.
        // Let Studio share it normally. Only clean up a file we created, and
        // keep its name from being reused until the editor exits.
        if self.assistant_lock.is_none()
            && matches!(
                work["name"].as_str(),
                Some(
                    "list_skills"
                        | "get_permissions"
                        | "request_permission_change"
                        | "upload_access"
                )
            )
        {
            let path = std::env::temp_dir().join("AssistantSettings.lock");
            if let Ok(file) = File::options()
                .write(true)
                .create_new(true)
                .attributes(FILE_ATTRIBUTE_HIDDEN)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .open(&path)
            {
                self.kept.push(file);
                self.assistant_lock = tempfile::TempPath::try_from_path(path).ok();
            }
        }
        // A reference image can be larger than one IPC frame.
        let json = work.to_string();
        drop(work);
        let page = MAX_PAYLOAD / 2;
        let data = if json.len() > page {
            for bytes in json.as_bytes().chunks(page) {
                self.send(0, Message::AssetDataChunk(bytes))?;
            }
            ""
        } else {
            &json
        };
        let id = self.send(0, Message::Mcp(data))?;
        drop(json);
        let answer = self.answer_awake(id, timeout, None)?;
        match decode_body(&answer).map(|f| f.message) {
            Ok(Message::Mcp(result)) => serde_json::from_str(result).map_err(|e| e.to_string()),
            _ => Err("unexpected reply from Studio".into()),
        }
    }

    /// What Roblox answers the signed-in user at `url`.
    pub fn ask_roblox(&mut self, url: &str, post: bool) -> Result<Value, String> {
        let (method, body): (_, &[u8]) = match post {
            true => (HttpMethod::Post, b"{}"),
            false => (HttpMethod::Get, b""),
        };
        let content_type = "application/json";
        let request = Message::CloudRequest {
            method,
            url,
            content_type,
            body,
        };
        let answer = self.call(0, request, Duration::from_secs(20))?;
        match decode_body(&answer).map(|f| f.message) {
            Ok(Message::CloudResponse { status: 200, body }) => {
                Ok(serde_json::from_slice(body).unwrap_or_default())
            }
            Ok(Message::CloudResponse { status, .. }) => Err(format!("Roblox answered {status}")),
            other => Err(format!("unexpected reply {other:?}")),
        }
    }

    /// The version that the place began with, whose it is, 0 for a group's, and who the user is.
    pub fn session(&mut self) -> Result<[u64; 3], String> {
        let code = r#"local user = game.CreatorType == Enum.CreatorType.User
            return game.PlaceVersion, if user then game.CreatorId else 0,
                game:GetService("StudioService"):GetUserId()"#;
        let got = self.run(code, Some("edit"), Duration::from_secs(20))?;
        serde_json::from_str(got.get()).map_err(|e| e.to_string())
    }

    /// Roblox makes no version of a session that somebody switches off. Studio's recovery copy is
    /// complete by now.
    fn team_ended(&mut self) -> String {
        self.team = false;
        self.unsaved = self.changed || self.team_mark;
        let changes = self.own.as_ref().map(|own| own.join(TEAM_CHANGES));
        self.keep_copy();
        self.lost = true;
        if let Some(changes) = changes.filter(|file| file.is_file()) {
            let name = format!("{} changes.rbxm", self.place["placeId"]);
            let to = self.recovery_path(Path::new(&name));
            let kept = changes.metadata().is_ok_and(|file| file.len() > 0);
            self.cut = Some(self.take_out(changes, to));
            waits(Some(&self.place), kept);
            return self.gone.insert(cut_off(kept)).clone();
        }
        let why = "Team Create ended for this editor, as when somebody switches it off or the account \
                   opens the place elsewhere; open the place again and look whether its last changes \
                   are there";
        self.over(why.into())
    }

    /// Whoever opens the place again soon can get a session without the last changes. So this saves
    /// them and gives a time before which nobody should.
    fn leave_team(&mut self) -> (Option<Instant>, Result<(), String>) {
        let limit = Duration::from_secs(120);
        let mut saved = Ok(());
        let changed = self.changed || self.team_mark;
        if self.team && changed && self.gone.is_none() {
            if self.play != PlayState::Stopped {
                let _ = self.stop(limit);
            }
            self.sent = true;
            saved = self.publish(None, false, limit);
        } else if self.team
            && !changed
            && !self.sent
            && let (Some(same), Some(place)) = (self.same, self.place["placeId"].as_u64())
        {
            // Without it the next session here may be joined twice.
            let _ = team::ends_unchanged(place, same);
        }
        (self.next_team(), saved)
    }

    /// Before this no other session should begin: for some 15 s after one began, Roblox often gives
    /// the next one the same version, without what was saved in between.
    fn next_team(&self) -> Option<Instant> {
        let joined = self.joined.filter(|_| self.sent)?;
        Some(joined + Duration::from_secs(20))
    }

    /// Two sessions of the same place can leave copies in the same folder. Studio needs
    /// another 14 characters for the file it writes before the rename.
    fn recovery_path(&self, place: &Path) -> PathBuf {
        // The program that started us can remove the port's folder when it leaves.
        let _ = std::fs::create_dir_all(&self.left);
        let name = place.file_stem().unwrap_or_default().to_string_lossy();
        let kind = place.extension().unwrap_or_default().to_string_lossy();
        let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
        let suffix = format!("{}-{}.{kind}", now.as_millis(), std::process::id());
        let copy = self.left.join(format!("{name} {suffix}"));
        // A folder of Linux takes names of 255 bytes.
        if copy.to_string_lossy().encode_utf16().count() > 245 || name.len() + suffix.len() > 240 {
            self.left.join(suffix)
        } else {
            copy
        }
    }

    /// Unsaved changes go to a new file in the folder for them, and the place's own stays as it is.
    pub fn rescue(&mut self, timeout: Duration) -> Result<(), String> {
        self.listen();
        self.wait_saved(Instant::now() + timeout)?;
        if !self.unsaved {
            return Ok(());
        }
        if self.play != PlayState::Stopped {
            self.stop(timeout)?;
        }
        let published = format!("{}.rbxl", self.place["placeId"]);
        let place = Path::new(self.place.as_str().unwrap_or(&published));
        let copy = self.recovery_path(place);
        let original = self.place.clone();
        if let Err(e) = self.save(Some(copy.display().to_string()), timeout) {
            let temp = std::env::temp_dir();
            if self.gone.is_some() || self.saving.is_some() || self.left == temp {
                return Err(e);
            }
            // The folder or its drive is no longer writable.
            let copy = temp.join(copy.file_name().unwrap());
            self.save(Some(copy.display().to_string()), timeout)?;
        }
        self.rescued = Some(json!({ "place": original, "copy": self.wrote }));
        Ok(())
    }

    /// Let go of the engine's processes. One that crashed or had to be ended leaves the lock of its
    /// place, and a later Studio with the same process number would count as the one that has it open.
    fn part(&mut self) {
        let editor = self.peers.first().map(|p| p.pid);
        self.peers.clear();
        self.end_leaving();
        room::wake(self.job);
        if let Some(editor) = editor
            && let Some(place) = self.place.as_str()
            && let Ok(place) = Self::fitting(place)
            && let lock = format!("{place}.lock")
            && let Ok(text) = std::fs::read_to_string(&lock)
            && text.lines().next() == Some(&editor.to_string())
        {
            let _ = std::fs::remove_file(lock);
        }
    }

    /// Keep Studio's last recovery copy before removing the engine's folder.
    /// Return the exit code if the engine crashed.
    fn recover(&mut self) -> Option<u32> {
        let code = crash(self.peers[0].process);
        // The rest of a test would go on alone, and each of its processes leaves a newer copy of its own
        // place when it ends by itself.
        for p in &self.peers[1..] {
            p.terminate_if_opened();
        }
        self.part();
        self.keep_copy();
        code
    }

    fn keep_copy(&mut self) {
        let copies = self.own.as_ref().filter(|_| self.unsaved);
        let restored = || {
            let file = self.restored.clone()?;
            Some((file.metadata().ok()?.modified().ok()?, file))
        };
        let last =
            copies.and_then(|own| crate::latest_recovery(&own.join("AutoSaves")).or_else(restored));
        if let Some((saved, last)) = last {
            let to = self.recovery_path(&last);
            let copy = self.take_out(last, to);
            let age = saved.elapsed().unwrap_or_default().as_secs();
            self.rescued = Some(json!({ "place": self.place, "copy": copy, "age": age }));
        }
    }

    /// Moves `file` out of the engine's folder, and returns where it is then.
    fn take_out(&mut self, file: PathBuf, to: PathBuf) -> PathBuf {
        if moves(&file, &to) {
            return to;
        }
        // Leave the only complete copy where it is, also when the driver drops.
        self.own = None;
        file
    }

    /// Puts in what an earlier session of this place left in the file `changes`. An error names what
    /// could not be.
    pub fn put_back(&mut self, changes: &Path) -> Result<(), String> {
        let path = changes.to_string_lossy();
        let id = self.send(0, Message::PutBack { path: &path })?;
        let until = Instant::now() + Duration::from_secs(300);
        loop {
            // At rest nothing of it would go to Roblox either.
            self.send(0, Message::KeepStepping(3000))?;
            match self.answer(id, Duration::from_secs(1), None) {
                Err(e) if e == "timed out" && Instant::now() < until => (),
                done => return done.map(drop),
            }
        }
    }

    /// Say which place is open here, for when this driver is killed.
    pub fn mark(&self) {
        if let Some(own) = &self.own {
            room::mark(own, &self.place);
        }
    }

    /// The changes of this place that earlier drivers left when they were ended. They are told once.
    pub fn left_before(&self) -> Vec<Value> {
        let each = |folder: PathBuf| {
            let (saved, last) = crate::latest_recovery(&folder.join("AutoSaves"))?;
            let mut copy = self.recovery_path(&last);
            if moves(&last, &copy) {
                let _ = std::fs::remove_dir_all(folder);
            } else {
                // Another driver has just taken it, or it can't be moved.
                copy = last.exists().then_some(last)?;
            }
            let age = saved.elapsed().unwrap_or_default().as_secs();
            Some(json!({ "copy": copy, "age": age }))
        };
        let folders = room::left_of(&self.place).into_iter();
        folders.filter_map(each).collect()
    }

    /// Nobody asked to close the place, so what was not saved stays for whoever opens it next. Studio
    /// has a recovery copy as soon as somebody changed something.
    pub fn leave(&mut self, timeout: Duration) {
        self.asker = None;
        let Some(copies) = self.own.as_ref().map(|own| own.join("AutoSaves")) else {
            return;
        };
        let Some((_, last)) = crate::latest_recovery(&copies).filter(|_| self.unsaved) else {
            return;
        };
        self.leaves = true;
        // Saving takes that copy away, and can be cut off itself.
        let _ = std::fs::hard_link(last, copies.join("Left_0.rbxl"));
        if self.play == PlayState::Stopped || self.stop(timeout).is_ok() {
            let newest = copies.join("Left_1.rbxl").display().to_string();
            let _ = self.save(Some(newest), timeout);
        }
    }

    /// The folder with the logs of its processes, which ends with it.
    fn logs(&self) -> Option<PathBuf> {
        self.own.as_ref().map(|own| own.join("Logs"))
    }

    /// Pass on what a game raised in `BindToClose`, which can go on for 30 s after its test.
    fn closing_errors(&mut self) {
        let Some(files) = self.logs().and_then(|logs| logs.read_dir().ok()) else {
            return;
        };
        for path in files.flatten().map(|file| file.path()) {
            let entry = self.logged.entry(path.clone()).or_insert(Some(0));
            let Some(mut seen) = *entry else { continue };
            // Its process has ended if nobody can write to it any more. Each file asks Wine's server
            // a few times, and every process of every test leaves one.
            let alone = File::options()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
                .open(&path);
            let over = alone.is_ok();
            let Ok(mut file) = alone.or_else(|_| File::open(&path)) else {
                continue;
            };
            let len = file.seek(SeekFrom::End(0)).unwrap_or(0);
            // A game can print without end; its last moment is at the end.
            let from = seen.max(len.saturating_sub(16 << 20));
            if from < len && file.seek(SeekFrom::Start(from)).is_ok() {
                let mut log = BufReader::with_capacity(64 << 10, file.take(len - from));
                let mut line = Vec::new();
                seen = from;
                loop {
                    // Keep only one line. The writer may finish the last one on the next pass.
                    line.clear();
                    if log.read_until(b'\n', &mut line).is_err() || !line.ends_with(b"\n") {
                        break;
                    }
                    seen += line.len() as u64;
                    let Some(error) = closing_error(&String::from_utf8_lossy(&line)) else {
                        continue;
                    };
                    // A server in a process of its own can still say it itself, before or after this.
                    if let Some(at) = self.told.iter().position(|told| error["text"] == **told) {
                        self.told.remove(at);
                    } else {
                        self.foretold
                            .extend(error["text"].as_str().map(str::to_owned));
                        self.output.print(error);
                    }
                }
            }
            *entry = (!over).then_some(seen);
        }
    }

    /// The engine's last box or fault, if it is why something ends now, such as too many Studio
    /// windows. One from long before has nothing to do with it.
    fn why(&mut self) -> Option<String> {
        let (at, text) = self.said.take()?;
        (at.elapsed() < RECENT).then_some(text)
    }

    // Studio can show the reason just after reporting a failed save or a stopped test.
    fn with_reason(&mut self, mut error: String, until: Instant) -> String {
        let early = self.why();
        // A warning about the recovery copy can precede Play's own refusal.
        if early.is_none() || self.begins {
            let until = until.min(Instant::now() + Duration::from_secs(1));
            let _ = self.pump(until, |e, _| e.said.is_some().then(|| Ok(Vec::new())));
        }
        for why in early.into_iter().chain(self.why()) {
            self.output.lines.retain(|o| o["text"] != why.as_str());
            error = format!("{error}: {why}");
        }
        error
    }

    /// Whether that isn't only its first second. Trying again brings no other certificate.
    pub fn sure(distrusts: Instant) -> bool {
        distrusts.elapsed() > Duration::from_secs(10)
    }

    /// Why a place could not open in time while Roblox did not answer.
    pub fn unreached(&self) -> String {
        crate::unreached(self.distrusts.map(|_| UNTRUSTED).or(self.refusal))
    }

    /// The engine has ended, and where the changes are that were not saved.
    fn over(&mut self, how: String) -> String {
        let left = match &self.rescued {
            Some(about) => {
                let copy = about["copy"].as_str().unwrap_or_default();
                match about["age"].as_u64() {
                    Some(age) => format!("; a copy from {age} s before is {copy}"),
                    None => format!("; a copy with its unsaved changes is {copy}"),
                }
            }
            None if self.unsaved => "; its changes since the last save are lost".into(),
            None => String::new(),
        };
        self.gone.insert(how + &left).clone()
    }

    /// Why this engine has to give memory back; looked at four times a second, and once while it rests
    /// with plenty of memory: under Wine each look asks the server that all engines share. An engine
    /// as large as its place makes it never has to, whoever fills the computer. Of several the one
    /// that holds most comes first, and the others wait for what that brings.
    fn crowded(&mut self) -> Option<String> {
        // A wait can end a moment before its time.
        let pause = if self.crowd.rests { LOOK * 4 } else { LOOK / 2 };
        if self.crowd.looked.is_some_and(|at| at.elapsed() < pause) {
            return None;
        }
        self.crowd.looks += 1;
        // Each file asks Wine's server a few times, too.
        if (self.crowd.rests || self.crowd.looks.is_multiple_of(4))
            && self.play == PlayState::Stopped
            && self
                .played
                .is_some_and(|at| at.elapsed() < Duration::from_secs(35))
        {
            self.closing_errors();
        }
        self.crowd
            .turn
            .take_if(|(_, until)| Instant::now() > *until);
        if let Some(check) = self.crowd.check.take_if(|c| c.is_finished()) {
            self.crowd.around = Some(Instant::now());
            if let Ok(Some(why)) = check.join() {
                self.crowd.ends = true;
                self.crowd.why = Some(why.clone());
                return Some(why);
            }
        }
        let around = self.crowd.around.get_or_insert_with(Instant::now);
        if self.crowd.check.is_none() && around.elapsed() > Duration::from_secs(10) {
            self.crowd.check = Some(self.make_way());
        }
        let room = Room::now();
        let held = self
            .peers
            .iter()
            .map(|p| (room::held(p.process), &p.name[..]));
        // Even a check that overran its interval must leave time to read replies.
        let usage = crate::memory_use(held);
        self.crowd.looked = Some(Instant::now());
        let (largest, most, who) = usage?;
        let usual = renium_headless::usual(self.crowd.place, room.all);
        let more = room.free.saturating_sub(room.kept);
        self.crowd.ample = more > 2 * room.kept;
        if more > 0 || self.crowd.since.is_none() {
            self.crowd.could = largest + more;
        }
        // Until the next look Windows gives a process this much and refuses it more.
        let limit = usual.max(self.crowd.could) + room.kept / 2;
        let all_came = self.opening == 0;
        let same = |(before, came): (u64, bool)| {
            came == all_came && before.abs_diff(limit) < room.kept / 8
        };
        if !self.crowd.limit.is_some_and(same) {
            room::limit(self.job, limit, all_came);
            self.crowd.limit = Some((limit, all_came));
        }
        let gb = most as f64 / GB as f64;
        let why = format!("{who} took {gb:.1} GB of memory, and {}", room.told());
        // Somebody can fill a place after it was opened.
        let grown = most > usual / 4 * 3 && most > self.crowd.counted / 10 * 11;
        let edits = self.play == PlayState::Stopped && self.crowd.place > 0;
        if grown && edits && self.crowd.asked.is_none() {
            let id = self.knock(0);
            self.crowd.asked = Some((id, Instant::now()));
            self.crowd.counted = most;
        }
        if most < usual || more > 0 {
            self.crowd.turn = None;
        }
        if more > 0 {
            self.crowd.since = None;
            return None;
        }
        let since = *self.crowd.since.get_or_insert_with(Instant::now);
        if most < usual || self.crowd.why.is_some() {
            return None;
        }
        if self.crowd.gives {
            return (room.free < room.kept / 4).then_some(why);
        }
        // After a test its memory comes back within some seconds.
        let counts = self
            .crowd
            .asked
            .is_some_and(|(_, at)| at.elapsed() < Duration::from_secs(5));
        let waits = (counts || self.crowd.turn.is_some()) && room.free >= room.kept / 4;
        if waits || since.elapsed().as_secs_f64() * gb < 2.0 {
            return None;
        }
        if self.crowd.turn.is_none() {
            let until = Instant::now() + Duration::from_secs(15);
            self.crowd.turn = Some((Turn::take(r"Local\ReniumEngineRoom")?, until));
        }
        self.crowd.why = Some(why.clone());
        Some(why)
    }

    /// A game can keep every processor busy without end. While the engine takes more than half of
    /// them, other programs come first; otherwise it has its share beside one that takes them all.
    fn make_way(&mut self) -> std::thread::JoinHandle<Option<String>> {
        // A full status request can tie up the driver for seconds with 100 players on Wine.
        let worked = if renium_ipc::linux::processes().is_some() {
            self.peers
                .iter_mut()
                .filter_map(|p| p.sample().map(|(cpu, ..)| cpu))
                .sum::<Duration>()
                .as_secs_f64()
        } else {
            crate::reported_seconds()
        };
        let busy = crate::uses_most_processors(&mut self.crowd.worked, worked);
        // Windows already passes a lower starting priority on to the children.
        // SAFETY: the current process.
        let lower =
            busy && unsafe { GetPriorityClass(GetCurrentProcess()) } == NORMAL_PRIORITY_CLASS;
        let (from, to) = if lower {
            (NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS)
        } else {
            (BELOW_NORMAL_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS)
        };
        // A player can leave while the check runs. Pass owned handles, not process IDs.
        let changes: Vec<_> = self
            .peers
            .iter()
            .filter(|p| p.lowered.load(Relaxed) != lower)
            // SAFETY: the peer holds its query handle. The worker owns the new one.
            .filter_map(|p| unsafe {
                let access = PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION;
                let one = OpenProcess(access, 0, p.pid);
                (!one.is_null()).then(|| (OwnedHandle::from_raw_handle(one), p.lowered.clone()))
            })
            .collect();
        // With 100 players on Wine these two jobs can take seconds. Never hold
        // up the replies from the game behind them.
        let logs = self.logs();
        std::thread::spawn(move || {
            for (process, lowered) in changes {
                // Check here, as `rbx pf` can change priority while the worker waits.
                // SAFETY: the handle stays open for both calls.
                unsafe {
                    let handle = process.as_raw_handle();
                    let current = GetPriorityClass(handle);
                    // `pf off` may already have restored normal priority.
                    if !lower && current == NORMAL_PRIORITY_CLASS
                        || current == from && SetPriorityClass(handle, to) != 0
                    {
                        lowered.store(lower, Relaxed);
                    }
                }
            }
            let (log, free) = room::disk(&logs?);
            (log > free.clamp(GB, 10 * GB)).then(|| {
                let gb = log as f64 / GB as f64;
                format!("its log took {gb:.1} GB of the disk, as a script prints without end")
            })
        })
    }

    /// Give memory back when there is too little: the test ends first, then the engine, whose unsaved
    /// changes go to a file.
    pub fn yield_room(&mut self) -> Option<String> {
        let why = self.crowd.why.take().filter(|_| self.gone.is_none())?;
        self.crowd.gives = true;
        // If the memory runs out meanwhile, `crowded` ends the wait.
        let test = self.play != PlayState::Stopped;
        let ended = if test {
            self.stop(Duration::from_secs(50))
        } else {
            Ok(())
        };
        if test && ended.is_ok() && !self.crowd.ends {
            self.crowd.gives = false;
            self.ended = Some(format!("the test was ended because {why}"));
            self.tell();
            return self.ended.clone();
        }
        let still = ended.is_err() || !self.answers(Duration::from_secs(30));
        if (still || self.rescue(Duration::from_secs(60)).is_err()) && self.gone.is_none() {
            self.end_now();
        }
        let why = why.replace("the engine", "it");
        Some(self.over(format!("the engine was ended because {why}")))
    }

    fn end_now(&mut self) {
        if self.opening == 0 {
            // SAFETY: the job this session owns.
            unsafe { TerminateJobObject(self.job, 1) };
        } else {
            self.peers[0].terminate_if_opened();
        }
        self.recover();
    }

    /// End an engine that answers nothing for `limit`. Its last recovery copy has to do.
    pub fn abandon(&mut self, limit: Duration) -> bool {
        let still = self.gone.is_none() && !self.answers(limit) && self.gone.is_none();
        if still {
            self.end_now();
            self.over("the engine was ended because it no longer answered".into());
        }
        still
    }

    /// Whether the test is over already: its own script can end it at once.
    pub fn play(&mut self, mode: PlayMode, timeout: Option<Duration>) -> Result<bool, String> {
        self.begins = true;
        let over = self.begin(mode, timeout);
        self.begins = false;
        self.unreplaced.clear();
        self.start_error.take().map_or(over, Err)
    }

    fn begin(&mut self, mode: PlayMode, timeout: Option<Duration>) -> Result<bool, String> {
        // An explicit timeout covers the whole request. Otherwise a real step forward
        // (processes started, place opened, player ready) gives the next step its own time.
        let wait = timeout.unwrap_or(Duration::from_secs(180));
        let end = timeout.map(|limit| Instant::now() + limit);
        let deadline = || end.unwrap_or_else(|| Instant::now() + wait);
        // A timed-out save can still be writing when Play asks for a recovery copy.
        self.wait_saved(deadline())?;
        if self.play == PlayState::Stopping {
            self.wait_stopped(deadline())?;
        }
        self.last_words(deadline().min(Instant::now() + LEAVE))?;
        self.end_leaving();
        let peers = match mode {
            PlayMode::Server { clients } => {
                self.server_room(clients, 0)?;
                2 + usize::from(clients)
            }
            _ => 1,
        };
        // The editor is already signed in. Solo and Run start no new engines.
        machine_checks::wait_for(peers - 1, machine_timeout(end), |wait| self.wait(wait))?;
        let until = deadline().min(Instant::now() + FULL);
        let mut previous = None;
        while let Some(starts) = &self.starts {
            let full = |room| format!("there is too little memory for a test: {room}");
            if let Some(last) = starts.begin(peers as u32).map_err(full)? {
                previous = (peers == 1).then_some(last);
                break;
            }
            if Instant::now() > until {
                return Err(full(Room::now().told()));
            }
            self.wait(LOOK)?;
        }
        let left = deadline()
            .checked_duration_since(Instant::now())
            .ok_or("timed out")?;
        if peers > 1 {
            if !room::limit(self.job, u64::MAX, false) {
                return Err(os_error("SetInformationJobObject"));
            }
            self.opening = peers - 1;
            (self.crowd.looked, self.crowd.limit) = (None, None);
            if let Some(tests) = &self.first_answers {
                tests.prepare(peers - 1);
            }
        }
        self.clients = 0;
        self.said = None;
        if self.play == PlayState::Stopped {
            self.output.begin_play();
        }
        self.call(0, Message::StartPlay(mode), left)?;
        // A test in one process says last which side has the focus. A player can have
        // left again before the last one comes.
        let mut ran = false;
        self.pump_test(deadline(), |e, _| {
            ran |= matches!(e.play, PlayState::Running(_));
            match e.play {
                PlayState::Running(_)
                    if match mode {
                        PlayMode::Server { clients } => {
                            e.clients >= usize::from(renium_ipc::initial_players(clients))
                        }
                        _ => e.focus.is_some(),
                    } =>
                {
                    Some(Ok(Vec::new()))
                }
                PlayState::Stopped => Some(Ok(Vec::new())),
                _ => None,
            }
        })
        .map_err(|e| {
            let there: Vec<_> = self.peers.iter().map(|p| &p.name[..]).collect();
            match e == "timed out" && peers > 1 {
                true => format!("{e}: of the test only {} is there", there.join(", ")),
                false => e,
            }
        })?;
        if !ran {
            return Err(self.with_reason("the test did not start".into(), deadline()));
        }
        if let PlayMode::Server { clients } = mode
            && clients > renium_ipc::PLAYERS_PER_CALL
            && matches!(self.play, PlayState::Running(_))
        {
            self.add_players(clients, deadline())?;
            self.pump_test(deadline(), |e, _| {
                (e.clients >= usize::from(clients) || !matches!(e.play, PlayState::Running(_)))
                    .then(|| Ok(Vec::new()))
            })?;
            if matches!(self.play, PlayState::Running(_))
                && renium_ipc::linux::processes().is_none()
            {
                self.place_players();
            }
        }
        // The first frame can precede both the command bar and the plugin link to a busy
        // Edit. Look for Studio's services without creating them early.
        const STUDIO: &str = "local s = game:FindService('PluginConnectionService') \
            local c = s and s:GetPluginConnectionsOfType(Enum.PluginConnectionTargetType.Edit)[1] \
            local e = game:FindService('ScriptEditorService') \
            if e and c and c.Connected then \
                for _,d in e:GetScriptDocuments() do if d:IsCommandBar() then return true end end \
            end return 'Studio'";
        let probe = |code: &'static str| match mode {
            PlayMode::Server { .. } => {
                std::borrow::Cow::Owned(format!("{code} and (function() {STUDIO} end)()"))
            }
            _ => std::borrow::Cow::Borrowed(code),
        };
        // The server can answer commands before Studio starts the simulation.
        let server: &str = &probe("return game:GetService('RunService'):IsRunning()");
        let player: &str = &probe(PLAYER);
        let ready: Vec<_> = match mode {
            PlayMode::Solo | PlayMode::Here => vec![(None, FOCUSED)],
            PlayMode::Run => vec![(None, server)],
            // Without its server a client gets no place.
            PlayMode::Server { clients } => [(Some("server".to_owned()), server)]
                .into_iter()
                .chain((1..=clients).map(|n| (Some(format!("client{n}")), player)))
                .collect(),
        };
        let ending = |state| matches!(state, PlayState::Stopping | PlayState::Stopped);
        // Let the players take their first two steps concurrently. Collect replies
        // below, with the usual retries if a command never reaches the place.
        for (on, code) in &ready {
            let Some(name) = on else { continue };
            self.pump_test(deadline(), |e, _| {
                let loading = e.peers.iter().any(|p| p.name == *name && !p.opened);
                (!loading || ending(e.play)).then(|| Ok(Vec::new()))
            })
            .map_err(|why| format!("{name} opening the place: {why}"))?;
            if ending(self.play) {
                break;
            }
            let Ok(peer) = self.peer(name) else {
                continue;
            };
            let Ok(id) = self.send_command(peer, None, code, self.next + 1) else {
                break;
            };
            self.peers[peer].probe = Some(Probe { id, answer: None });
        }
        'probes: for (on, mut code) in ready {
            if ending(self.play) {
                break;
            }
            let until = deadline();
            let mut answered = false;
            loop {
                let left = until.saturating_duration_since(Instant::now());
                let reply = self.command(code, on.as_deref(), left, true);
                // The simulation is ready. Don't wait for two more frames on each retry.
                if matches!(&reply, Ok(v) if v.get() == r#"["Studio"]"#) {
                    code = STUDIO;
                }
                // The last probe can run out of time after the client already answered false.
                answered |= reply.is_ok();
                match reply {
                    _ if ending(self.play) => break 'probes,
                    Ok(v) if v.get() == "[true]" => break,
                    // A game can send its player on at once. Keep the original play deadline.
                    Err(e) if e == crate::LEFT && self.arrives && Instant::now() < until => {
                        continue;
                    }
                    Err(e) if e != "timed out" => {
                        if self.stood(None).is_some() {
                            return Err(e);
                        }
                        // A test that ends loses its processes first. A player that leaves
                        // by itself leaves the test to the others.
                        let left = |e: &Self| {
                            on.as_deref().is_some_and(|name| e.peer(name).is_err())
                                && e.peer("server").is_ok()
                        };
                        let missing = left(self);
                        let time = Duration::from_secs(if missing { 1 } else { 5 });
                        let soon = until.min(Instant::now() + time);
                        match self.pump(soon, |e, _| {
                            let back = missing && on.as_deref().is_some_and(|n| e.peer(n).is_ok());
                            (ending(e.play) || back).then(|| Ok(Vec::new()))
                        }) {
                            Ok(_) if ending(self.play) => break 'probes,
                            Ok(_) => continue,
                            Err(_) if left(self) => break,
                            Err(_) => return Err(e),
                        }
                    }
                    _ if Instant::now() >= until => {
                        let side = on.as_deref().unwrap_or("the test");
                        if code == STUDIO {
                            return Err(format!(
                                "timed out waiting for {side}'s command bar and plugin connection to Edit"
                            ));
                        }
                        if answered && code == server {
                            return Err("timed out: the server did not start running".into());
                        }
                        if answered {
                            return Err(format!("timed out: {side} has no player"));
                        }
                        return Err(format!("timed out: {side} is there but {MUTE}"));
                    }
                    _ => self.wait(Duration::from_millis(50))?,
                }
            }
        }
        // A player can crash after receiving its invitation but before opening the place.
        // In that case the server never sends a replacement.
        if let Some((name, why)) = self.unreplaced.first()
            && !ending(self.play)
        {
            self.output
                .lines
                .retain(|o| o["from"] != name.as_str() || o["text"] != why.as_str());
            self.fail_start(format!("{name}: {why}"))?;
        }
        if self.play == PlayState::Stopping || self.start_error.is_some() {
            self.wait_stopped(deadline())?;
        }
        if let Some(starts) = &self.starts {
            starts.done(previous);
        }
        if matches!(self.play, PlayState::Running(PlayMode::Server { .. }))
            && self.clients > usize::from(renium_ipc::PLAYERS_PER_CALL)
            && renium_ipc::linux::processes().is_some()
            && let Some(starter) = std::env::var_os("RENIUM_STARTER")
        {
            // Wine's affinity masks have only 64 bits. Have the Linux starter place the
            // players together once they have loaded, when they start competing with the server.
            let players = self
                .peers
                .iter_mut()
                .filter(|p| p.name.starts_with("client"));
            let _ = std::process::Command::new(starter)
                .arg("--players")
                .args(players.filter_map(|p| {
                    let (_, pid, start) = p.sample()?;
                    Some(format!("{pid}:{start}"))
                }))
                .stdin(std::process::Stdio::null())
                .spawn();
        }
        Ok(self.play == PlayState::Stopped)
    }

    /// Keep client workers from competing with the server on every processor
    /// while it connects the players and starts sending them the place.
    fn place_players(&mut self) {
        // A Windows affinity mask describes just one processor group. Respect
        // the caller's mask and leave smaller tests free to use every processor.
        let (mut allowed, mut system) = (0, 0);
        // SAFETY: the current process and two writable masks.
        unsafe {
            if GetActiveProcessorGroupCount() != 1
                || GetProcessAffinityMask(GetCurrentProcess(), &mut allowed, &mut system) == 0
            {
                return;
            }
        }
        let cpus: Vec<_> = (0..usize::BITS)
            .map(|i| 1usize << i)
            .filter(|cpu| allowed & cpu != 0)
            .collect();
        if cpus.len() < 4 || self.clients <= cpus.len() {
            return;
        }
        // As in the Linux starter, spare the first fifth for the server.
        let pool = &cpus[cpus.len().div_ceil(5)..];
        let shared = pool.iter().sum();
        let players = self
            .peers
            .iter_mut()
            .filter(|p| p.name.starts_with("client"));
        for (player, &cpu) in players.zip(pool.iter().cycle()) {
            if player.move_to(allowed, cpu) {
                player.placement = Some((cpu, shared));
            }
        }
    }

    pub fn stop_with_scripts(&mut self, timeout: Duration, keep: bool) -> Result<(), String> {
        self.keep_scripts = keep;
        let result = self.stop(timeout);
        self.keep_scripts = false;
        result
    }

    fn stop(&mut self, timeout: Duration) -> Result<(), String> {
        self.stops = true;
        let stopped = (self.call(0, Message::StopPlay, timeout))
            .and_then(|_| self.wait_stopped(Instant::now() + timeout));
        self.stops = false;
        stopped?;
        self.last_words(Instant::now() + timeout.min(Duration::from_secs(1)))
    }

    /// Give the players of the last test until then to close by themselves.
    fn last_words(&mut self, until: Instant) -> Result<(), String> {
        let gone = |e: &mut Self| e.leaving.is_empty().then(|| Ok(Vec::new()));
        match self.pump(until, |e, _| gone(e)) {
            Err(e) if e != "timed out" => Err(e),
            _ => Ok(()),
        }
    }

    fn end_leaving(&mut self) {
        for (p, _) in self.leaving.drain(..) {
            p.terminate_if_opened();
        }
    }

    fn wait_stopped(&mut self, until: Instant) -> Result<(), String> {
        let stopped = self.pump(until, |e, _| {
            (e.play == PlayState::Stopped).then(|| Ok(Vec::new()))
        });
        if matches!(&stopped, Err(e) if e == "timed out") {
            return Err("timed out waiting for the test to end".into());
        }
        stopped.map(drop)
    }

    /// Let time pass; an Edit session keeps stepping through it.
    pub fn wait(&mut self, time: Duration) -> Result<(), String> {
        self.send(0, Message::KeepStepping(time.as_millis() as u32))?;
        match self.pump(Instant::now() + time, |_, _| None) {
            Err(e) if e != "timed out" => Err(e),
            _ => Ok(()),
        }
    }

    fn peer(&self, name: &str) -> Result<usize, String> {
        let named = |p: &Peer| p.name == name || name == "client" && p.name.starts_with("client");
        // A player that left stays here until its pipe closes. `status` leaves it out before that, and
        // before its handle tells of its end.
        let runs = |p: &Peer| renium_headless::processes::listed(p.pid);
        let peer = (self.peers.iter().position(|p| named(p) && runs(p)))
            .or_else(|| self.peers.iter().position(named));
        peer.ok_or_else(|| format!("{name} has ended"))
    }

    /// Resolve the default and the first player once for the whole wait.
    pub fn wait_side(&self, on: Option<&str>) -> Result<String, String> {
        let side = on.unwrap_or(match self.play {
            PlayState::Stopped => "edit",
            PlayState::Running(PlayMode::Run) => "server",
            _ => "client",
        });
        if side == "client" && self.peers.len() > 1 {
            return Ok(self.peers[self.peer(side)?].name.clone());
        }
        Ok(side.into())
    }

    /// Studio may already have taken a cancelled toggle. Before choosing a side,
    /// wait for its new view or for confirmation that the toggle was cancelled.
    fn finish_switch(&mut self, until: Instant) -> Result<(), String> {
        let Some(id) = self.switching else {
            return Ok(());
        };
        self.pump_test(until, |e, frame| {
            if matches!(e.play, PlayState::Stopping | PlayState::Stopped) {
                return Some(Err("the test ended".into()));
            }
            if Instant::now() >= until {
                return Some(Err("timed out".into()));
            }
            if let Some(f) = frame.filter(|f| f.request == id)
                && let Message::BackendFault { detail, .. } = f.message
            {
                return Some(Err(detail.into()));
            }
            e.switching.is_none().then(|| Ok(Vec::new()))
        })?;
        Ok(())
    }

    /// Whether the program with the edited place, and with both sides of Solo, has a capture.
    fn filmed(&self) -> bool {
        self.shots.iter().any(|s| s.pipe == self.peers[0].pipe)
    }

    /// The side of Solo that runs code out of view, so that the capture of the other goes on.
    fn beside(&self, on: Option<&str>) -> Option<PlayRole> {
        // Studio shows Run's one DataModel as a server, but no client is beside it.
        if self.play == PlayState::Running(PlayMode::Run) {
            return None;
        }
        let side = match on {
            Some("server") => PlayRole::Server,
            Some("client") | None => PlayRole::Client,
            _ => return None,
        };
        let shown = self.focus.filter(|_| self.switching.is_none())?;
        (shown != side && self.filmed()).then_some(side)
    }

    /// Wait for the next place to be as ready as the first one was after `play`.
    fn arrive(&mut self, until: Instant) -> Result<(), String> {
        while self.arrives {
            self.pump_test(until, |e, _| match e.play {
                PlayState::Stopped => Some(Err("the test ended".into())),
                PlayState::Running(_) if e.focus.is_some() => Some(Ok(Vec::new())),
                _ => None,
            })
            .map_err(|why| format!("{why} while the place that the player went to was starting"))?;
            self.arrives = false;
            loop {
                let left = until.saturating_duration_since(Instant::now());
                match self.command(FOCUSED, Some("client"), left, true) {
                    Ok(there) if there.get() == "[true]" => break,
                    Ok(_) if Instant::now() < until => self.wait(Duration::from_millis(50))?,
                    Ok(_) => {
                        self.arrives = true;
                        return Err("timed out waiting for the player in the next place".into());
                    }
                    Err(_) if self.arrives => break,
                    Err(why) => {
                        self.arrives = self.play != PlayState::Stopped;
                        return Err(format!("{why} in the place that the player went to"));
                    }
                }
            }
        }
        Ok(())
    }

    /// The process that runs code for `on`, with its test DataModel in focus.
    fn target(&mut self, on: Option<&str>, timeout: Duration) -> Result<usize, String> {
        let until = Instant::now() + timeout;
        if on != Some("edit") {
            self.arrive(until)?;
        }
        if self.play == PlayState::Stopped && matches!(on, Some("server" | "client")) {
            // Studio can return from the script before dispatching its Play request.
            // Only the backend knows whether there is a start to wait for.
            self.call(0, Message::CheckPlay, timeout)?;
            self.pump(until, |e, _| {
                // A Stop from another connection can already end this test.
                if let Err(why) = crate::check_stop(e.asker, Some(Duration::ZERO)) {
                    return Some(Err(why));
                }
                (e.play != PlayState::Stopped).then(|| Ok(Vec::new()))
            })
            .map_err(|why| format!("{why} while the script's test was starting"))?;
        }
        // Somebody who names no side means the player's.
        let run = self.play == PlayState::Running(PlayMode::Run);
        let player = (!run && (self.focus.is_some() || self.peers.len() > 1)).then_some("client");
        let Some(on) = on.or(player) else {
            return Ok(0);
        };
        if let Ok(i) = self.peer(on) {
            // AddPlayers announces each process before it has a place to receive requests.
            // Another player can leave in the meantime, changing both indices and "client".
            if i != 0 && !self.peers[i].opened {
                let pipe = self.peers[i].pipe;
                self.pump_test(until, |e, _| {
                    let loading = e.peers.iter().any(|p| p.pipe == pipe && !p.opened);
                    (!loading).then(|| Ok(Vec::new()))
                })
                .map_err(|why| format!("{why} while {on} was loading"))?;
                return self
                    .peers
                    .iter()
                    .position(|p| p.pipe == pipe)
                    .ok_or_else(|| format!("{on} has ended"));
            }
            // Beside a test with programs of its own the edited place is as free as in Studio.
            if i == 0 && self.play != PlayState::Stopped && self.peers.len() == 1 {
                return Err(
                    "this test runs in the edited place's program: ask its server or client".into(),
                );
            }
            return Ok(i);
        }
        let role = match on {
            // The one DataModel of Run is its server.
            "server" if run => return Ok(0),
            "client" if run => return Err("a Run test has no client".into()),
            "server" => PlayRole::Server,
            "client" => PlayRole::Client,
            _ => return Err(format!("no {on:?} in this session")),
        };
        self.finish_switch(until)
            .map_err(|e| format!("waiting for the last switch: {e}"))?;
        if self.focus != Some(role) {
            if self.focus.is_none() {
                // A test that a script starts runs before Studio shows its sides.
                let starts = |e: &Self| {
                    let runs = match e.play {
                        PlayState::Running(mode) => mode != PlayMode::Run,
                        state => state == PlayState::Starting,
                    };
                    runs && e.peers.len() == 1
                };
                if !starts(self) {
                    return Err(format!("no test with a {on} is running"));
                }
                self.pump_test(until, |e, _| {
                    (e.focus.is_some() || !starts(e)).then(|| Ok(Vec::new()))
                })
                .map_err(|why| format!("{why} while the {on} was starting"))?;
                return self.target(Some(on), until.saturating_duration_since(Instant::now()));
            }
            if self.filmed() {
                let other = if on == "client" { "server" } else { "client" };
                return Err(format!(
                    "Solo shows one side at a time, and its {other} is being captured. Ask again \
                     afterwards, or play in server mode with one client to use both at once"
                ));
            }
            self.switching = Some(self.send(0, Message::TogglePlayFocus)?);
            if let Err(e) = self.finish_switch(until) {
                if self.switching.is_some() {
                    let _ = self.send(0, Message::CancelPlayFocus);
                }
                return Err(format!("switching to the {on}: {e}"));
            }
        }
        Ok(0)
    }

    /// A readiness probe may have been sent more than once with the same result id.
    fn command_result(
        &mut self,
        id: u64,
        sent: u64,
        pipe: u64,
        until: Instant,
        committed: &mut bool,
    ) -> Result<Returned, String> {
        let body = self.pump(until, |e, frame| {
            // Nothing follows the end of a process's pipe.
            if e.on_pipe(pipe).is_err() {
                return Some(Err("the test ended before the code did".into()));
            }
            let f = frame?;
            match f.message {
                Message::CommandResult(_) if f.request == id => Some(Ok(Vec::new())),
                Message::TransactionCommitted if f.request == sent => {
                    *committed = true;
                    None
                }
                Message::BackendFault { detail, .. } if f.request == sent => {
                    Some(Err(detail.to_owned()))
                }
                _ => None,
            }
        })?;
        let Message::CommandResult(text) = decode_body(&body).unwrap().message else {
            unreachable!()
        };
        serde_json::from_slice(text).map_err(|e| e.to_string())
    }

    /// Run Luau and return the array of what it returned.
    pub fn run(
        &mut self,
        code: &str,
        on: Option<&str>,
        timeout: Duration,
    ) -> Result<Box<RawValue>, String> {
        self.command(code, on, timeout, false)
    }

    /// Whether a command for `peer` is for the edited place, and not for a test.
    fn edits(&self, peer: usize) -> bool {
        peer == 0 && (self.play == PlayState::Stopped || self.peers.len() > 1)
    }

    fn send_command(
        &mut self,
        peer: usize,
        beside: Option<PlayRole>,
        code: &str,
        id: u64,
    ) -> Result<u64, String> {
        // Run and Solo share Edit's process. A test can start or end between target()
        // and the engine's next step, so check again before calling user code.
        let edit = self.edits(peer);
        let changed = if edit { "started" } else { "ended" };
        let wrapped = format!(
            r#"{WRAPPED} local user = setfenv(function(...) {code}
end, (...))
local _, reply = ...
if game:GetService("RunService"):IsEdit() ~= {edit} then error("the test {changed} before the code ran", 0) end
task.spawn(function() local r = table.pack(xpcall(user, function(e) return debug.traceback(tostring(e), 2) end))
local H = game:GetService("HttpService")
{PLAIN}
local told, out = pcall(function()
	local out = {{}}
	local size = 0
	for i = 2, r.n do
		out[i - 1] = H:JSONEncode(plain(r[i], {{}}))
		size += #out[i - 1]
		if size > 0x10000000 then error("it is over 256 MB", 0) end
	end
	return table.concat(out, ",")
end)
if not told then
	local why = if type(out) == "string" then plain(out, {{}}) else type(out)
	out = H:JSONEncode("what it returned cannot be told: " .. why)
end
local text = '{{"ok":' .. tostring(r[1] and told) .. ',"values":[' .. out .. "]}}"
reply({id}, text) end)"#
        );
        let message = match beside {
            Some(side) => Message::RunBeside {
                side,
                code: &wrapped,
            },
            None => Message::RunCommand { code: &wrapped },
        };
        self.send(peer, message)
    }

    /// Retry only when Studio discarded the command before running it. A script error is final.
    fn command(
        &mut self,
        code: &str,
        on: Option<&str>,
        timeout: Duration,
        readiness: bool,
    ) -> Result<Box<RawValue>, String> {
        let until = Instant::now() + timeout;
        let result = loop {
            match self.command_once(code, on, until, readiness) {
                Err(e) if e == LEFT_BEFORE && Instant::now() < until => {
                    self.wait(Duration::from_millis(20))?;
                    if self.play == PlayState::Stopped {
                        return Err("the test ended before the code ran".into());
                    }
                    if readiness && self.arrives {
                        return Err(crate::LEFT.into());
                    }
                }
                done => break done?,
            }
        };
        if result.ok {
            return Ok(result.values);
        }
        let [why] = serde_json::from_str(result.values.get()).unwrap_or(["error".to_owned()]);
        Err(why)
    }

    fn command_once(
        &mut self,
        code: &str,
        on: Option<&str>,
        until: Instant,
        readiness: bool,
    ) -> Result<Returned, String> {
        let beside = self.beside(on);
        let peer = match beside {
            Some(_) => 0,
            None => self.target(on, until.saturating_duration_since(Instant::now()))?,
        };
        if !readiness && Instant::now() >= until {
            return Err("timed out before the code ran".into());
        }
        let (side, pipe) = (self.peers[peer].name.clone(), self.peers[peer].pipe);
        let test = self.play != PlayState::Stopped && on != Some("edit");
        let edit = self.edits(peer);
        let (id, early) = match self.peers[peer].probe.take_if(|_| readiness) {
            Some(probe) => (probe.id, probe.answer),
            None => (self.send_command(peer, beside, code, self.next + 1)?, None),
        };
        let mut sent = id;
        let mut over = false;
        let mut committed = false;
        // Most Edit commands answer on their first step. Keep a longer one awake only if it yields.
        let mut quick = edit && !readiness;
        loop {
            if let Some(answer) = early {
                return answer;
            }
            if peer == 0 {
                self.send(0, Message::KeepStepping(if quick { 250 } else { 1500 }))?;
            }
            let wait = Duration::from_millis(if quick { 100 } else { 1000 });
            quick = false;
            let slice = until.min(Instant::now() + wait);
            match self.command_result(id, sent, pipe, slice, &mut committed) {
                Ok(result) => return Ok(result),
                Err(e) if e == "timed out" && Instant::now() < until => {
                    // Other sides of the test can answer, but none is ready before all are.
                    let own = self.peer(&side).ok().filter(|_| !readiness);
                    // A paused process still runs commands. It sends a synchronous result before
                    // committing, so only a commit without a result tells us the command yielded.
                    if (peer == 0 || readiness || committed)
                        && let Some(why) = self.stood(own)
                    {
                        return Err(why);
                    }
                    // What it returned may still be on its way as the test ends.
                    if over {
                        return Err("the test ended before the code did".into());
                    }
                    over = test && self.play == PlayState::Stopped
                        || readiness && self.play == PlayState::Stopping;
                    if test && self.arrives {
                        return Err(crate::LEFT.into());
                    }
                    // Early probes can be lost. Keep the same answer id so a slow frame can
                    // still satisfy the probe after we have sent the next one.
                    if readiness && !over {
                        sent = self.send_command(self.peer(&side)?, None, code, id)?;
                    }
                }
                // A plugin's test was there before the engine told of it.
                Err(e) if edit && e == "the session ended before the code ran" => {
                    return Err("the test started before the code ran".into());
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Keys, text, mouse and touch for a test, by default for its (first) client; for the panel of a
    /// plugin; or for the edited place's 3D view.
    pub fn input(
        &mut self,
        events: &str,
        panel: Option<&str>,
        on: Option<&str>,
        until: Instant,
    ) -> Result<(), String> {
        if self.play == PlayState::Stopped && panel.is_none() && on.is_none() {
            return Err("no test is running; with `on` edit the events go to the edited place's 3D view, as for a plugin's tool".into());
        }
        self.act(events, panel, on, until).map(drop)
    }

    /// Ask Studio's editor at the caret of its active script, including plugin suggestions.
    pub fn complete(&mut self, timeout: Duration) -> Result<Value, String> {
        if self.play != PlayState::Stopped {
            return Err("Script completions are available in Edit".into());
        }
        let id = self.send(
            0,
            Message::AskScript {
                ask: renium_ipc::ScriptAsk::Complete,
                id: 0,
                line: 0,
                col: 0,
                before: "",
            },
        )?;
        let items: Value = Self::json_reply(&self.answer_awake(id, timeout, None)?)?;
        Ok(json!({ "items": items }))
    }

    /// The texts, buttons and text boxes that a panel or the 3D view shows.
    pub fn look(
        &mut self,
        panel: Option<&str>,
        on: Option<&str>,
        timeout: Duration,
    ) -> Result<Value, String> {
        let body = self.act(r#"[{"look":true}]"#, panel, on, Instant::now() + timeout)?;
        Self::json_reply(&body)
    }

    fn json_reply<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, String> {
        match decode_body(body).map(|f| f.message) {
            Ok(Message::CloudResponse { body, .. }) => {
                serde_json::from_slice(body).map_err(|e| e.to_string())
            }
            other => Err(format!("unexpected reply {other:?}")),
        }
    }

    fn act(
        &mut self,
        events: &str,
        panel: Option<&str>,
        on: Option<&str>,
        until: Instant,
    ) -> Result<Vec<u8>, String> {
        let left = || until.saturating_duration_since(Instant::now());
        let (peer, panel) = match panel {
            Some(name) => {
                let peer = self.host(on, left())?;
                self.open_panel(peer, name, left())?
            }
            None => (self.target(on, left())?, String::new()),
        };
        if Instant::now() >= until {
            return Err("timed out before Studio received the request".into());
        }
        let id = self.send(
            peer,
            Message::PlayInput {
                events,
                panel: &panel,
            },
        )?;
        let test = (!self.edits(peer)).then_some(self.peers[peer].pipe);
        self.answer_awake(id, left(), test)
    }

    /// Wait for the reply to `id`, which the edited place can only give while it does not rest.
    fn answer_awake(
        &mut self,
        id: u64,
        timeout: Duration,
        test: Option<u64>,
    ) -> Result<Vec<u8>, String> {
        let until = Instant::now() + timeout;
        loop {
            if self.play == PlayState::Stopped {
                self.send(0, Message::KeepStepping(1500))?;
            }
            let rest = until.saturating_duration_since(Instant::now());
            match self.answer(id, rest.min(Duration::from_secs(1)), test) {
                Err(e) if e == "timed out" && Instant::now() < until => {}
                result => return result,
            }
        }
    }

    /// The process whose plugins `on` means. Every process of a test has its own. Without `on` they
    /// are those of the edited place's, on the side in view.
    fn host(&mut self, on: Option<&str>, timeout: Duration) -> Result<usize, String> {
        let until = Instant::now() + timeout;
        match on {
            Some(_) => self.target(on, timeout),
            None => {
                self.arrive(until)?;
                self.finish_switch(until)?;
                Ok(0)
            }
        }
    }

    /// Where this process is in `peers`, and whether Studio still asks about a plugin that works on. That
    /// it is done can be known a moment later than what it did.
    fn works_on(&mut self, peer: usize, timeout: Duration) -> Result<(usize, bool), String> {
        let pipe = self.peers[peer].pipe;
        let until = Instant::now() + timeout.min(Duration::from_secs(1));
        let waited = self.pump(until, |e, _| {
            let runs = |p: &Peer| p.pipe == pipe && p.plugins.running().is_some();
            (!e.peers.iter().any(runs)).then(|| Ok(Vec::new()))
        });
        match waited {
            Err(e) if e != "timed out" => Err(e),
            waited => Ok((self.on_pipe(pipe)?, waited.is_err())),
        }
    }

    /// The plugins, and what they show.
    pub fn plugins(&mut self, on: Option<&str>, timeout: Duration) -> Result<Value, String> {
        let peer = self.host(on, timeout)?;
        let (mut peer, runs) = self.works_on(peer, timeout)?;
        if !runs {
            peer = self.list_plugins(peer, timeout)?;
        }
        Ok(self.peers[peer].plugins.listed(self.side(peer)))
    }

    pub fn manage_plugin(&mut self, job: Value, timeout: Duration) -> Result<Value, String> {
        let json = &job.to_string();
        let id = self.send(0, Message::PluginManagement { json })?;
        let data = self.answer_awake(id, timeout, None)?;
        match decode_body(&data).map(|f| f.message) {
            Ok(Message::PluginManagement { json }) => {
                serde_json::from_str(json).map_err(|e| e.to_string())
            }
            _ => Err("expected a plugin management reply".into()),
        }
    }

    pub fn local_secrets(
        &mut self,
        op: PlaceSecurity,
        until: Instant,
    ) -> Result<Vec<[String; 2]>, String> {
        if self.play != PlayState::Stopped {
            return Err(crate::secrets::IN_TEST.into());
        }
        let place = self.place["placeId"].as_u64().unwrap_or(0);
        let id = self.send(0, Message::PlaceSecurity(place, op))?;
        let left = until.saturating_duration_since(Instant::now());
        Self::json_reply(&self.answer_awake(id, left, None)?)
    }

    /// Have a process tell its plugins, and where it is in `peers` then, as another can leave meanwhile.
    fn list_plugins(&mut self, peer: usize, timeout: Duration) -> Result<usize, String> {
        let pipe = self.peers[peer].pipe;
        let id = self.send(peer, Message::QueryPlugins)?;
        self.answer_awake(id, timeout, (peer != 0).then_some(pipe))?;
        self.on_pipe(pipe)
    }

    fn on_pipe(&self, pipe: u64) -> Result<usize, String> {
        let at = self.peers.iter().position(|p| p.pipe == pipe);
        at.ok_or_else(|| "that process of the test has ended".into())
    }

    /// The DataModel on view, or none for a process that has just one.
    fn side(&self, peer: usize) -> &'static str {
        match self.focus {
            _ if peer != 0 => "",
            Some(PlayRole::Client) => "PlayClient",
            Some(PlayRole::Server) => "PlayServer",
            None if self.play == PlayState::Running(PlayMode::Run) => "PlayServer",
            None => "Edit",
        }
    }

    /// What plugins show once request `id` is done and nothing about it has changed for a moment, or
    /// why the request failed.
    fn settle(&mut self, peer: usize, id: u64, timeout: Duration) -> Result<Value, String> {
        const QUIET: Duration = Duration::from_millis(300);
        let pipe = self.peers[peer].pipe;
        let (until, asked) = (Instant::now() + timeout, self.peers[peer].plugins.pending());
        // The engine answers this after what `id` made a plugin do, unless a menu or a question waits.
        // Asked once more, because a click reaches the plugin only in the step after it.
        let (mut after, mut left) = (self.send(peer, Message::QueryPlugins)?, 2);
        self.peers[peer].heard = Instant::now();
        loop {
            let peer = self.on_pipe(pipe)?;
            self.send(peer, Message::KeepStepping(1500))?;
            let quiet = self.peers[peer].heard + QUIET;
            let now = Instant::now();
            if left == 0 && (now >= quiet || now >= until) {
                return Ok(self.peers[peer].plugins.shown(self.side(peer)));
            }
            if now >= until {
                return Err("timed out waiting for the plugin to answer".into());
            }
            let next = if left == 0 {
                quiet
            } else {
                now + Duration::from_secs(1)
            };
            let waited = self.pump(until.min(next), |e, frame| {
                let waits = |p: &Peer| p.menu.is_some() || p.plugins.pending() > asked;
                if left > 0 && e.peers.iter().any(|p| p.pipe == pipe && waits(p)) {
                    return Some(Ok(Vec::new()));
                }
                let f = frame.filter(|f| f.request == id || f.request == after)?;
                match f.message {
                    Message::BackendFault { detail, .. } => Some(Err(detail.to_owned())),
                    _ => (f.request == after).then(|| Ok(Vec::new())),
                }
            });
            match waited {
                Ok(_) if left == 2 => {
                    (after, left) = (self.send(self.on_pipe(pipe)?, Message::QueryPlugins)?, 1);
                }
                Ok(_) => left = 0,
                Err(e) if e == "timed out" => {}
                Err(e) => return Err(e),
            }
        }
    }

    /// The id of a plugin's open panel, which `on` has.
    pub fn panel(
        &mut self,
        name: &str,
        on: Option<&str>,
        timeout: Duration,
    ) -> Result<String, String> {
        let peer = self.host(on, timeout)?;
        self.open_panel(peer, name, timeout).map(|p| p.1)
    }

    fn open_panel(
        &mut self,
        peer: usize,
        name: &str,
        timeout: Duration,
    ) -> Result<(usize, String), String> {
        if let Ok(id) = self.peers[peer].plugins.panel(name, self.side(peer)) {
            return Ok((peer, id));
        }
        self.once_there(peer, timeout, |plugins, side| plugins.panel(name, side))
    }

    /// Where this process is in `peers`, and what `look` finds in its plugins, which can come a moment
    /// after what somebody did, and later on a busy computer.
    fn once_there<T>(
        &mut self,
        peer: usize,
        timeout: Duration,
        look: impl Fn(&Plugins, &str) -> Result<T, String>,
    ) -> Result<(usize, T), String> {
        let (pipe, until) = (self.peers[peer].pipe, Instant::now() + timeout);
        let logs = self.logs();
        let mut last = self.played.map_or(self.acted, |at| at.max(self.acted));
        let mut missing = None;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let peer = match self.list_plugins(self.on_pipe(pipe)?, left) {
                // What is missing says more than that the time for it is over.
                Err(e) if e == "timed out" => return Err(missing.unwrap_or(e)),
                listed => listed?,
            };
            let current = |path: &Path| self.logged.get(path) != Some(&None);
            match look(&self.peers[peer].plugins, self.side(peer)) {
                Err(e) if plugins::may_appear(&mut last, until, logs.as_deref(), current) => {
                    missing = Some(e);
                    self.wait(Duration::from_millis(100))?;
                }
                found => return Ok((peer, found?)),
            }
        }
    }

    /// The end of what goes to Roblox, which closes Studio's window for it.
    fn uploaded(&mut self, peer: usize, frame: &Frame<'_>) -> Result<(), String> {
        let of = &mut self.peers[peer].upload;
        let Some(upload) = of.as_mut().filter(|u| u.id == frame.request) else {
            return Ok(());
        };
        if let Some(answer) = upload.ended.take() {
            *of = None;
            self.peers[peer].saved = Some(answer);
            return Ok(());
        }
        let answer: Value = match &frame.message {
            Message::AssetResult { data, last } => {
                upload.answer.extend_from_slice(data);
                if !last {
                    return Ok(());
                }
                serde_json::from_slice(&upload.answer).map_err(|e| e.to_string())?
            }
            Message::BackendFault { detail, .. } => json!({ "error": detail }),
            _ => return Ok(()),
        };
        self.print(plugins::saved_line(&answer));
        let id = self.send(peer, Message::AssetConfig(r#"{"op":"close","id":0}"#))?;
        let (answer, ended) = (Vec::new(), Some(answer));
        self.peers[peer].upload = Some(Upload { id, answer, ended });
        Ok(())
    }

    /// Put what a plugin wants to save on Roblox, as `how` says.
    fn upload(&mut self, peer: usize, how: &Value, timeout: Duration) -> Result<Value, String> {
        if self.peers[peer].upload.is_some() {
            return Err(plugins::STILL_SAVING.into());
        }
        self.peers[peer].saved = None;
        let job = plugins::submit(how).to_string();
        let id = self.send(peer, Message::AssetConfig(&job))?;
        let (pipe, answer) = (self.peers[peer].pipe, Vec::new());
        let ended = None;
        self.peers[peer].upload = Some(Upload { id, answer, ended });
        let until = Instant::now() + timeout;
        loop {
            let peer = self.on_pipe(pipe)?;
            self.send(peer, Message::KeepStepping(1500))?;
            let next = until.min(Instant::now() + Duration::from_secs(1));
            let ended = self.pump(next, |e, _| {
                let peer = e.on_pipe(pipe).ok()?;
                e.peers[peer].saved.as_ref().map(|_| Ok(Vec::new()))
            });
            let peer = self.on_pipe(pipe)?;
            match (self.peers[peer].saved.take(), ended) {
                (Some(answer), _) => return plugins::saved(&answer).map(|_| answer.clone()),
                (None, Err(e)) if e == "timed out" && Instant::now() < until => {}
                (None, Err(e)) if e == "timed out" => return Err(plugins::STILL_SAVING.into()),
                (None, Err(e)) => return Err(e),
                (None, Ok(_)) => unreachable!(),
            }
        }
    }

    /// Press the button of a plugin, choose from the menu it shows, close and open its panel, or answer
    /// what Studio asks. What there is of that then.
    pub fn press(
        &mut self,
        name: &str,
        how: &Value,
        on: Option<&str>,
        timeout: Duration,
    ) -> Result<Value, String> {
        let until = Instant::now() + timeout;
        // An answer needs no side in view, and a switch between them can wait for it.
        let mut peer = match on.map(|on| self.peer(on)) {
            Some(Err(_)) if self.peers.len() > 1 => self.host(on, timeout)?,
            of => of.and_then(Result::ok).unwrap_or(0),
        };
        let mut press = self.peers[peer].plugins.press(name, self.side(peer));
        if !matches!(press, Ok(Press::Answer(_))) {
            peer = self.host(on, timeout)?;
            peer = self.works_on(peer, timeout)?.0;
            press = self.peers[peer].plugins.press(name, self.side(peer));
        }
        let press = match press {
            Ok(press) => press,
            Err(e) if self.peers[peer].plugins.running().is_some() => return Err(e),
            Err(_) => {
                let press;
                (peer, press) = self.once_there(peer, timeout, |p, side| p.press(name, side))?;
                press
            }
        };
        if Instant::now() >= until {
            return Err("timed out before pressing the button".into());
        }
        let close;
        let mut asked = None;
        let runs = self.peers[peer].plugins.running().is_some();
        match press {
            Press::Answer(_) | Press::Asset(_) | Press::Save => {
                let last = self.peers[peer].plugins.asked.pop();
                asked = last.and_then(|asked| asked["box"].as_u64());
            }
            Press::Access(_) => (),
            Press::Item(..) => self.clear_menu(peer),
            Press::Panel(..) | Press::Button(_) => self.leave_menu()?,
        }
        if let Press::Save = press {
            let pipe = self.peers[peer].pipe;
            let saved = self.upload(peer, how, until.saturating_duration_since(Instant::now()))?;
            let (peer, left) = (self.on_pipe(pipe)?, until - Instant::now().min(until));
            let asked = self.send(peer, Message::QueryPlugins)?;
            let mut shown = self.settle(peer, asked, left)?;
            shown["asset"] = saved["id"].clone();
            if !saved["issues"].is_null() {
                shown["issues"] = saved["issues"].clone();
            }
            return Ok(shown);
        }
        self.next += 1;
        let sent = self.send_as(
            asked.unwrap_or(self.next),
            peer,
            match &press {
                Press::Answer(at) => Message::MessageBoxResult(1 << at),
                Press::Access(response) => Message::DialogResponse(response),
                Press::Asset(id) => {
                    close = format!(r#"{{"op":"close","id":{id}}}"#);
                    Message::AssetConfig(&close)
                }
                Press::Item(menu, index) => Message::ChoosePluginMenuItem {
                    menu: *menu,
                    index: Some(*index),
                },
                Press::Panel(id, open) => Message::SetPluginWidgetOpen { id, open: *open },
                Press::Save => unreachable!("it is up there"),
                // Of a place under test, whose actions have the names of the edited place's.
                Press::Button(uri) if uri.contains('\u{1f}') => Message::InvokeExplorerAction(uri),
                Press::Button(uri) => Message::ActivatePluginCommand { uri },
            },
        )?;
        let left = until.saturating_duration_since(Instant::now());
        if runs && matches!(press, Press::Answer(1)) {
            // The plugin keeps the engine, which answers nobody meanwhile.
            let pipe = self.peers[peer].pipe;
            self.answer(sent, left, (peer != 0).then_some(pipe))?;
            let peer = self.on_pipe(pipe)?;
            return Ok(self.peers[peer].plugins.shown(self.side(peer)));
        }
        self.settle(peer, sent, left)
    }

    /// As `pump`, for what a test does only while none of its scripts stands still.
    fn pump_test(
        &mut self,
        until: Instant,
        mut done: impl FnMut(&mut Self, Option<&Frame<'_>>) -> Option<Result<Vec<u8>, String>>,
    ) -> Result<Vec<u8>, String> {
        self.pump(until, |e, f| done(e, f).or_else(|| e.stood(None).map(Err)))
    }

    /// Where a script of a test has stood still for a moment, in any process or in `peer`. A game that
    /// lets its scripts go on by itself does so at once.
    fn stood(&self, peer: Option<usize>) -> Option<String> {
        let of = (self.peers.iter().enumerate()).filter(|(at, _)| peer.is_none_or(|p| p == *at));
        let (since, at) = of.map(|(_, p)| p.stands.as_ref()).find(Option::is_some)??;
        (since.elapsed() >= LOOK * 4).then(|| plugins::stands(at))
    }

    /// What keeps the engine from everything else: a script that stands still, or a plugin about which
    /// Studio asks.
    pub fn busy(&self) -> Option<String> {
        if let Some(why) = self.stood(None) {
            return Some(why);
        }
        let mut of = self.peers.iter();
        plugins::busy(of.find_map(|p| p.plugins.running())?)
    }

    fn clear_menu(&mut self, peer: usize) {
        let peer = &mut self.peers[peer];
        peer.menu = None;
        peer.plugins.menu = Value::Null;
        peer.submenus.clear();
    }

    /// A click elsewhere closes a plugin's menu, and the plugin hears of no choice.
    pub fn leave_menu(&mut self) -> Result<(), String> {
        for peer in 0..self.peers.len() {
            if let Some(menu) = self.peers[peer].menu {
                self.clear_menu(peer);
                self.send(peer, Message::ChoosePluginMenuItem { menu, index: None })?;
            }
        }
        Ok(())
    }

    /// Begin a capture. `captured` has its result, under the number this returns.
    pub fn capture(&mut self, c: Capture<'_>, on: Option<&str>) -> Result<u64, String> {
        // Even a capture that doesn't wait for assets needs time to switch views.
        let timeout = Duration::from_millis(c.timeout_ms.max(60_000).into());
        let peer = if c.panel.is_empty() {
            self.target(on, timeout)?
        } else {
            self.host(on, timeout)?
        };
        let now = Instant::now();
        let until = now + renium_headless::limit(&c);
        let interval = (c.frames > 1 && !c.path.is_empty())
            .then(|| Duration::from_millis(c.interval_ms.into()));
        let path = c.path.to_owned();
        let view = c.panel.is_empty() && renium_ipc::linux::processes().is_some();
        let starting = view.then(Turn::view).flatten();
        self.next += 1;
        let id = self.next;
        let (queued, late) = if view && starting.is_none() {
            // Keep serving other connections while this picture waits.
            let c = Capture {
                path: "",
                panel: "",
                ..c
            };
            (Some((c, false)), now + LOOK)
        } else {
            let late = now + renium_headless::late(&c);
            self.send_as(id, peer, Message::Capture(c))?;
            // Let the software renderer use more than the player's single processor.
            if let Some((cpu, shared)) = self.peers[peer].placement {
                self.peers[peer].move_to(cpu, shared);
            }
            (None, late)
        };
        self.shots.push(Shot {
            id,
            path,
            on: on.map(str::to_owned),
            peer: self.peers[peer].name.clone(),
            pipe: self.peers[peer].pipe,
            until,
            interval,
            starting,
            queued,
            late,
            asked: None,
            patience: None,
            result: None,
        });
        Ok(id)
    }

    /// The command bar would record this check as an edit, even during a save.
    fn knock(&mut self, peer: usize) -> u64 {
        let _ = self.send(peer, Message::KeepStepping(1500));
        let _ = self.send(peer, Message::QueryInstanceCount);
        self.next
    }

    fn server_room(&self, clients: u8, running: usize) -> Result<(), String> {
        let room = Room::now();
        let mut free = room.free.saturating_sub(room.kept);
        // Private bytes miss Wine's allocations on the Linux side. With plugins
        // we measured 680 MiB per process even in a small place, and 41 GiB at 50.
        let floor = if renium_ipc::linux::processes().is_some() {
            if let Some(left) = room::linux_room(self.peers[0].process) {
                free = free.min(left);
            }
            832
        } else {
            384
        };
        crate::server_room(clients, running, self.crowd.place, free, floor)
    }

    pub fn prepare(
        &mut self,
        mode: &str,
        folder: Option<&Path>,
        clients: Option<u8>,
    ) -> Result<(), String> {
        let home = self.own.as_deref().ok_or("the editor has closed")?;
        if let Some(clients) = clients {
            if folder.is_none() && matches!(self.play, PlayState::Running(PlayMode::Server { .. }))
            {
                return self.server_room(clients, self.peers.len() - 1);
            }
            self.server_room(clients, 0)?;
        }
        let copy = crate::trial::prepare(home, folder)?;
        let path = copy
            .as_ref()
            .map(|dir| dir.path().to_str().ok_or("invalid test path"))
            .transpose()?;
        let message = match (clients, path) {
            (Some(clients), copy) => Message::PrepareServer { clients, copy },
            (_, Some(path)) if mode == "solo" => Message::PrepareSoloCopy(path),
            (_, Some(path)) => Message::PrepareTestCopy(path),
            (_, None) => Message::PreparePlay(2 - u8::from(mode == "run")),
        };
        self.call(0, message, Duration::from_secs(60))?;
        self.test_copy = copy;
        Ok(())
    }

    /// Whether the edited place runs code.
    fn answers(&mut self, limit: Duration) -> bool {
        let id = self.knock(0);
        let mut patience = self.peers.first().map(|p| p.patience(limit));
        loop {
            // QueryInstanceCount replies with a bare number. Only its arrival matters here.
            match self.answer(id, LOOK, None) {
                Err(e) if e == "timed out" => (),
                result => return result.is_ok(),
            }
            let of = self.peers.first().zip(patience.as_mut());
            if of.is_none_or(|(peer, patience)| peer.late(patience)) {
                return false;
            }
        }
    }

    /// End the captures that `params` name, or all, with one more frame.
    pub fn finish(&mut self, params: &Value) -> Result<(), String> {
        let on = params["on"].as_str();
        let mut of = Vec::new();
        let mut queued = false;
        for s in &mut self.shots {
            if on.is_some() && on != s.on.as_deref() || !renium_headless::ends(params, &s.path) {
                continue;
            }
            if let Some((_, finish)) = &mut s.queued {
                *finish = true;
                queued = true;
            } else {
                of.push((s.pipe, s.id));
            }
        }
        if of.is_empty() && !queued {
            return Err("no capture is running".into());
        }
        let end = Instant::now() + Duration::from_secs(60);
        for (pipe, id) in of {
            let left = end
                .checked_duration_since(Instant::now())
                .ok_or("timed out")?;
            self.call(self.on_pipe(pipe)?, Message::FinishCapture(id), left)?;
        }
        Ok(())
    }

    fn begin_queued(&mut self, at: usize, peer: usize, now: Instant) -> Result<(), String> {
        let s = &mut self.shots[at];
        if now >= s.until {
            return Err("timed out waiting for other views to start drawing".into());
        }
        let Some(turn) = Turn::view() else {
            s.late = now + LOOK;
            return Ok(());
        };
        s.starting = Some(turn);
        let (c, finish) = s.queued.take().unwrap();
        s.late = now + renium_headless::late(&c);
        let (id, path) = (s.id, s.path.clone());
        self.send_as(id, peer, Message::Capture(Capture { path: &path, ..c }))?;
        if finish {
            self.send(peer, Message::FinishCapture(id))?;
        }
        Ok(())
    }

    /// The captures that ended since the last call.
    pub fn captured(&mut self) -> Vec<(u64, Result<Captured, String>)> {
        self.listen();
        let now = Instant::now();
        let late = |s: &Shot| s.result.is_none() && s.asked.is_none() && now > s.late;
        while let Some(at) = self.shots.iter().position(late) {
            let peer = self.on_pipe(self.shots[at].pipe).ok();
            if let Some(p) = peer
                && self.shots[at].queued.is_some()
            {
                self.shots[at].result = self.begin_queued(at, p, now).err().map(Err);
                continue;
            }
            self.shots[at].asked = Some(peer.map_or(0, |p| self.knock(p)));
            self.shots[at].patience = peer.map(|p| self.peers[p].patience(ANSWER));
        }
        let mut done = Vec::new();
        for at in (0..self.shots.len()).rev() {
            let peer = self.on_pipe(self.shots[at].pipe);
            let s = &mut self.shots[at];
            let mute = s.asked.is_some_and(|id| id != 0)
                && (peer.as_ref().ok().zip(s.patience.as_mut()))
                    .is_some_and(|(p, patience)| self.peers[*p].late(patience));
            if s.result.is_none() && peer.is_ok() && !mute && now <= s.until {
                continue;
            }
            let s = self.shots.remove(at);
            if let Ok(p) = peer
                && let Some((cpu, shared)) = self.peers[p].placement
                && !self.shots.iter().any(|other| other.pipe == s.pipe)
            {
                self.peers[p].move_to(shared, cpu);
            }
            let result = s.result.unwrap_or_else(|| {
                // A renderer that recovers must not keep recording an expired request.
                if let Ok(peer) = peer {
                    let _ = self.send(peer, Message::FinishCapture(s.id));
                }
                if mute {
                    Err(format!("no picture came: {} {MUTE}", s.peer))
                } else {
                    Err(format!("no picture came from {}", s.peer))
                }
            });
            done.push((s.id, result));
        }
        done
    }

    pub fn print(&mut self, line: Value) {
        self.output.print(line)
    }

    /// Take in what the engine sent so far.
    pub fn listen(&mut self) {
        self.crowd.rests = self.crowd.ample && self.play == PlayState::Stopped;
        let _ = self.pump(Instant::now(), |_, _| None);
        self.crowd.rests = false;
    }

    /// The open place has another name.
    fn placed(&self) {
        if let Some(own) = &self.own {
            listen::leave_note(own, json!({ "place": self.place }));
        }
        self.tell();
    }

    /// Keep what `status` says up to date.
    fn tell(&self) {
        // rbx keeps the first engine that has a name here, and expects its plugin from that one.
        if !self.signed_in && self.peers.first().is_some_and(|p| !p.opened) {
            *NOW.lock().unwrap() = json!({ "preparing": "Roblox Studio is starting." });
            return;
        }
        let process = |p: &Peer| {
            let mut info = json!({ "name": p.name, "pid": p.pid });
            if !p.opened {
                info["loading"] = true.into();
            }
            info
        };
        let mut now = json!({
            "engine": self.version,
            "place": self.place,
            "unsaved": self.unsaved,
            "changed_at": self.changed_at,
            "play": format!("{:?}", self.play),
            "logs": self.logs(),
            "processes": self.peers.iter().map(process).collect::<Vec<_>>(),
        });
        if let Some(a) = &self.account {
            now["account"] = json!({ "id": a.id, "name": a.name });
        }
        if !self.missing.is_empty() {
            now["missing"] = json!(self.missing);
        }
        if let (Some(why), PlayState::Stopped) = (&self.ended, self.play) {
            now["ended"] = why.as_str().into();
        }
        if let Some((p, (_, at))) = (self.peers.iter()).find_map(|p| Some((p, p.stands.as_ref()?)))
        {
            now["stands"] = at.clone();
            if self.peers.len() > 1 {
                now["stands"]["on"] = p.name.as_str().into();
            }
        }
        if self.signed_out {
            now["signed_out"] = true.into();
        }
        if self.team {
            now["teamCreate"] = true.into();
        }
        *NOW.lock().unwrap() = now;
    }

    // The test can still print after Stop. Keep reading until the editor closes
    // its pipe, without acting on new requests from an engine that's leaving.
    fn last_output(&mut self, limit: Duration) {
        self.play = PlayState::Stopped;
        let mut patience = self.peers[0].patience(limit);
        while !self.peers[0].late(&mut patience) {
            let (pipe, body) = if let Some(body) = self.held.pop_front() {
                (0, body)
            } else {
                match self.events.recv_timeout(LOOK) {
                    Ok((pipe, Some(body))) => (pipe, body),
                    Ok((0, None)) | Err(RecvTimeoutError::Disconnected) => break,
                    Ok((_, None)) | Err(RecvTimeoutError::Timeout) => continue,
                }
            };
            let mut of = self.peers.iter().chain(self.leaving.iter().map(|(p, _)| p));
            if let Ok(frame) = decode_body(&body)
                && let Some(peer) = of.find(|p| p.pipe == pipe)
            {
                let name = peer.name.clone();
                self.prints(&name, &frame.message);
            }
        }
        self.closing_errors();
    }

    /// The engine closes its place itself, which releases the place's lock file.
    pub fn shutdown(&mut self) -> Result<(), String> {
        self.test_copy = None;
        self.asker = None;
        // Whoever asked for this save heard that it may still finish.
        let late = self.saving.as_ref().filter(|_| self.gone.is_none());
        let late = late.map(|s| s.id);
        let late = late.and_then(|id| self.answer(id, Duration::from_secs(20), None).err());
        let (next, saved) = self.leave_team();
        *NOW.lock().unwrap() = self.gone.take().into();
        if !self.peers.is_empty() {
            // Send Shutdown even when the command bar is stuck. Stop interrupts
            // the script and starts the game's 30 s to save.
            let over = |at: Instant| at.elapsed() > Duration::from_secs(30);
            let saves = self.play != PlayState::Stopped || self.played.is_some_and(|at| !over(at));
            let still = late.as_deref() == Some("timed out");
            let sent = self.send(0, Message::Shutdown).is_ok();
            let limit = if still {
                0
            } else if self.lost || !self.peers[0].opened && !self.sign_in {
                // A failed open or a lost session can still be waiting for the network. There is no
                // place to close.
                1
            } else {
                10
            };
            if saves && sent {
                self.last_output(Duration::from_secs(50));
            }
            let (editor, limit) = (&self.peers[0], Duration::from_secs(limit));
            // SAFETY: handles this session owns.
            unsafe { patience::ends(editor.process, editor.main, limit) };
        }
        // SAFETY: as above. During startup a lost pipe ends the engine
        // after sign-in.
        let error = unsafe {
            if self.opening == 0 {
                TerminateJobObject(self.job, 1);
            }
            self.part();
            let error = (CloseHandle(self.job) == 0).then(|| os_error("CloseHandle"));
            self.job = std::ptr::null_mut();
            CloseDesktop(self.desktop);
            error
        };
        if late.is_some() {
            self.keep_copy();
        }
        self.kept.clear();
        if let Some(own) = self.own.as_ref().filter(|_| !self.leaves) {
            room::clear(own);
        }
        crate::finish_team(next, saved)?;
        if let Some(why) = late {
            return Err(self.over(format!("the last save did not finish: {why}")));
        }
        error.map_or(Ok(()), Err)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if !self.job.is_null()
            && let Err(e) = self.shutdown()
        {
            eprintln!("rodium: {e}");
        }
    }
}

/// A new desktop, and the name with which a program starts on it.
///
/// Windows never tells its compositor that a desktop of the visible station is gone. It keeps each
/// one until the user signs out and goes through all of them for every picture on the screen, which
/// takes two processors after 20,000. So the desktop is made in the station without a screen that
/// every sign-in has for hidden programs.
fn hidden_desktop(name: &str) -> (HDESK, String) {
    use std::ptr::null;
    static HIDDEN: Mutex<usize> = Mutex::new(0);
    let mut hidden = HIDDEN.lock().unwrap();
    let wide = wide(name);
    let named = || format!("{}\\{name}", station());
    // SAFETY: a new desktop in a station whose handle stays open as long as this process.
    unsafe {
        let visible = GetProcessWindowStation();
        // Only WinSta0 has a graphics device under Wine.
        if *hidden == 0 && renium_ipc::linux::processes().is_none() {
            *hidden = CreateWindowStationW(null(), 0, GENERIC_ALL, null()) as usize;
        }
        if *hidden != 0 && SetProcessWindowStation(*hidden as HWINSTA) != 0 {
            // By default a station without a screen gives its desktops too little room for
            // Studio's windows. This is what the visible one gives, in KB.
            let (all, room) = (GENERIC_ALL, 20 << 10);
            let desktop =
                CreateDesktopExW(wide.as_ptr(), null(), null(), 0, all, null(), room, null());
            let made = (desktop, named());
            SetProcessWindowStation(visible);
            if !made.0.is_null() {
                return made;
            }
        }
        // Wine has no CreateDesktopExW.
        let desktop = CreateDesktopW(wide.as_ptr(), null(), null(), 0, GENERIC_ALL, null());
        (desktop, named())
    }
}

/// The name of this process's window station.
fn station() -> String {
    let mut name = [0u16; 256];
    // SAFETY: a buffer of the size given.
    unsafe {
        GetUserObjectInformationW(
            GetProcessWindowStation(),
            UOI_NAME,
            name.as_mut_ptr().cast(),
            size_of_val(&name) as u32,
            std::ptr::null_mut(),
        );
    }
    let end = name.iter().position(|c| *c == 0).unwrap_or_default();
    String::from_utf16_lossy(&name[..end])
}

/// What Studio starts itself with for "Open local copy" of an older version.
fn arguments(place: &Value) -> String {
    let [universe, id, version] = ["universeId", "placeId", "version"].map(|k| &place[k]);
    match version.is_u64() {
        true => format!(
            " -task EditPlaceRevision -universeId {universe} -placeId {id} -placeVersion {version}"
        ),
        false => String::new(),
    }
}

/// The process and its main thread.
fn start_process(
    bundle: &Path,
    arguments: &str,
    desktop: &str,
    environment: &[u16],
    handles: &[HANDLE; 3],
    job: HANDLE,
) -> Result<[HANDLE; 2], String> {
    // The shell's launch.rs says why the engine has this name.
    let host = bundle.join("RobloxStudioBeta.exe");
    let exe = bundle.join("renium-engine.exe");
    let exe = if exe.exists() || std::fs::hard_link(&host, &exe).is_ok() {
        exe
    } else {
        host
    };
    let mut size = 0;
    // SAFETY: the documented two-call setup of an attribute list; every buffer outlives
    // CreateProcessW.
    unsafe {
        InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size);
        let mut list = vec![0u8; size];
        let attributes: LPPROC_THREAD_ATTRIBUTE_LIST = list.as_mut_ptr().cast();
        if InitializeProcThreadAttributeList(attributes, 1, 0, &mut size) == 0
            || UpdateProcThreadAttribute(
                attributes,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_ptr().cast::<c_void>(),
                size_of_val(handles),
                std::ptr::null_mut(),
                std::ptr::null(),
            ) == 0
        {
            return Err(os_error("process attributes"));
        }
        let mut desktop = wide(desktop);
        let mut info: STARTUPINFOEXW = std::mem::zeroed();
        info.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        info.StartupInfo.lpDesktop = desktop.as_mut_ptr();
        info.lpAttributeList = attributes;
        let mut process: PROCESS_INFORMATION = std::mem::zeroed();
        let mut create = || {
            CreateProcessW(
                wide(exe.display().to_string()).as_ptr(),
                wide(format!("\"{}\"{arguments}", exe.display())).as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                TRUE,
                CREATE_SUSPENDED
                    | CREATE_NO_WINDOW
                    | CREATE_UNICODE_ENVIRONMENT
                    | EXTENDED_STARTUPINFO_PRESENT,
                environment.as_ptr().cast(),
                wide(bundle.display().to_string()).as_ptr(),
                &info.StartupInfo,
                &mut process,
            )
        };
        // Under Wine one of many starts at once can fail, its process ended before it began.
        let ok = if create() == 0 { create() } else { 1 };
        let started = if ok == 0 {
            Err(os_error(&exe.display().to_string()))
        } else if AssignProcessToJobObject(job, process.hProcess) == 0 {
            let e = os_error("AssignProcessToJobObject");
            TerminateProcess(process.hProcess, 1);
            CloseHandle(process.hProcess);
            CloseHandle(process.hThread);
            Err(e)
        } else {
            // The handle stays open there until the process ends, see `room::limit`.
            let (me, engine) = (GetCurrentProcess(), process.hProcess);
            let (own, same) = (&mut std::ptr::null_mut(), DUPLICATE_SAME_ACCESS);
            DuplicateHandle(me, job, engine, own, 0, 0, same);
            ResumeThread(process.hThread);
            Ok([process.hProcess, process.hThread])
        };
        DeleteProcThreadAttributeList(attributes);
        started
    }
}
