//! The computer's memory, of which an engine that grows without end must not take all.
use renium_headless::{GB, processes};
use renium_ipc::linux;
use serde_json::Value;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_TIMEOUT};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::System::JobObjects::*;
use windows_sys::Win32::System::Memory::*;
use windows_sys::Win32::System::ProcessStatus::*;
use windows_sys::Win32::System::SystemInformation::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::w;

pub struct Room {
    pub all: u64,
    pub free: u64,
    /// What stays free for the other programs. With less Windows begins to use its pagefile: Windows
    /// 10 does at 1.4 of 32 GB, and at 0.4 to 0.7 of 8 GB.
    pub kept: u64,
}

impl Room {
    pub fn now() -> Self {
        // SAFETY: plain structure of the size it names.
        let m = unsafe {
            let mut m: MEMORYSTATUSEX = std::mem::zeroed();
            m.dwLength = size_of_val(&m) as u32;
            GlobalMemoryStatusEx(&mut m);
            m
        };
        Self {
            all: m.ullTotalPhys,
            // Where the pagefile is small or off, programs can be promised less than is free.
            free: m.ullAvailPhys.min(m.ullAvailPageFile),
            kept: (m.ullTotalPhys / 16).min(4 * GB),
        }
    }

    pub fn told(&self) -> String {
        let gb = |n: u64| n as f64 / GB as f64;
        let (free, all) = (gb(self.free), gb(self.all));
        format!("{free:.1} GB of this computer's {all:.0} GB of memory are free")
    }
}

/// A systemd scope can have less room than Wine reports for the whole host.
pub fn linux_room(editor: HANDLE) -> Option<u64> {
    let proc = linux::processes()?;
    // SAFETY: the editor is open. /proc/self would refer to the Wine server.
    let pid = linux::number(unsafe { GetProcessId(editor) })?;
    let group = std::fs::read_to_string(proc.join(pid.to_string()).join("cgroup")).ok()?;
    let path = group.lines().find_map(|s| s.strip_prefix("0::/"))?;
    let dir = Path::new(r"\\?\unix\sys\fs\cgroup").join(path.replace('/', "\\"));
    let read = |file: &str| {
        std::fs::read_to_string(dir.join(file))
            .ok()?
            .trim()
            .parse::<u64>()
            .ok()
    };
    Some(read("memory.max")?.saturating_sub(read("memory.current")?))
}

/// What an engine takes until a small place is open, and each process of a test, at the least.
const START: u64 = GB / 2;
/// How long that can take to show in the memory that is free, in milliseconds.
const SHOWS: u64 = 15_000;

/// A driver and its latest start. Until `SHOWS` ms after that start, `parts` counts the
/// processes whose memory is still to be claimed. A closed driver leaves just its time.
#[derive(Clone, Copy)]
#[repr(C)]
struct Start {
    pid: u32,
    parts: u32,
    until: u64,
}

/// What begins now, known to all drivers of this session. They look one after another, so that many
/// at once do not count on the same free memory.
pub struct Starts {
    map: HANDLE,
    all: *mut [Start; 1024],
    turn: HANDLE,
}

impl Starts {
    pub fn new() -> Option<Self> {
        let size = size_of::<[Start; 1024]>();
        // SAFETY: shared memory of its own, new or from another driver, which begins as zeros.
        unsafe {
            let map = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                std::ptr::null(),
                PAGE_READWRITE,
                0,
                size as u32,
                if cfg!(test) {
                    w!("Local\\ReniumEngineStartsTest")
                } else {
                    w!("Local\\ReniumEngineStarts")
                },
            );
            let turn = CreateMutexW(std::ptr::null(), 0, w!("Local\\ReniumEngineStartsTurn"));
            let all = MapViewOfFile(map, FILE_MAP_WRITE, 0, 0, size).Value.cast();
            let starts = Self { map, all, turn };
            (!all.is_null() && !turn.is_null()).then_some(starts)
        }
    }

    /// Do `what` with everybody's entries, alone, and the number of this driver's.
    fn with<T>(&self, what: impl FnOnce(&mut [Start; 1024], usize) -> T) -> Option<T> {
        // SAFETY: the memory is mapped as long as `self`, and only the owner of the turn has it.
        unsafe {
            if WaitForSingleObject(self.turn, 5_000) == WAIT_TIMEOUT {
                return None;
            }
            let all = &mut *self.all;
            let me = std::process::id();
            let own = all.iter().position(|s| s.pid == me);
            let own = own
                .or_else(|| {
                    let now = GetTickCount64();
                    all.iter().position(|s| s.pid == 0 && s.until <= now)
                })
                .or_else(|| all.iter().position(|s| !processes::runs(s.pid)));
            let done = own.map(|own| {
                all[own].pid = me;
                what(all, own)
            });
            ReleaseMutex(self.turn);
            done
        }
    }

    /// Bursts of starts filled Wine's server and Roblox began answering Studio's machine checks
    /// with 429. Let a few engines start together, then give each a turn before it asks anything.
    pub fn stagger(
        &self,
        deadline: Option<Instant>,
        pause: impl FnOnce(Duration) -> Result<(), String>,
    ) -> Result<(), String> {
        if linux::processes().is_none() {
            return Ok(());
        }
        let delay = self.with(|all, own| {
            // SAFETY: it only gives the time.
            let now = unsafe { GetTickCount64() };
            let recent = all.iter().map(|s| s.until).filter(|&t| t > now);
            let mut until = now + SHOWS;
            if recent.clone().count() >= 20 {
                until = until.max(recent.max().unwrap() + 1_000);
            }
            // A turn we cannot take would also delay every driver behind us.
            let ms = until - now - SHOWS;
            if deadline.is_some_and(|end| Instant::now() + Duration::from_millis(ms) >= end) {
                return Err("the next turn to start Studio is after the launch timeout".to_owned());
            }
            // Reserve the turn, but count the memory only when the engine actually begins.
            all[own].parts = 0;
            all[own].until = until;
            Ok(ms)
        });
        if let Some(ms @ 1..) = delay.transpose()?
            && let Err(why) = pause(Duration::from_millis(ms))
        {
            // A cancelled open made no requests. Give its turn back.
            self.with(|all, own| all[own].until = 0);
            return Err(why);
        }
        Ok(())
    }

    /// Reserve room for `parts` processes and return the previous start's expiry.
    /// None while others begin that can turn out to need less.
    pub fn begin(&self, parts: u32) -> Result<Option<u64>, String> {
        self.with(|all, own| {
            // SAFETY: it only gives the time.
            let (room, now) = (Room::now(), unsafe { GetTickCount64() });
            let free = room.free.saturating_sub(room.kept) / START;
            let begun = all.iter().enumerate();
            let begun = begun.filter(|(i, s)| *i != own && s.until > now);
            let begun: u64 = begun.map(|(_, s)| u64::from(s.parts)).sum();
            let others = || {
                let mut all = all.iter().enumerate();
                all.any(|(i, s)| i != own && s.pid != 0 && processes::runs(s.pid))
            };
            if free < begun + u64::from(parts) && others() {
                return match free < u64::from(parts) {
                    true => Err(room.told()),
                    false => Ok(None),
                };
            }
            let previous = all[own].until;
            all[own].parts = parts;
            all[own].until = now + SHOWS;
            Ok(Some(previous))
        })
        .unwrap_or(Ok(Some(0)))
    }

    /// The memory is now in use. An in-process test made no new machine check.
    pub fn done(&self, previous: Option<u64>) {
        self.with(|all, own| {
            all[own].parts = 0;
            if let Some(until) = previous {
                all[own].until = until;
            }
        });
    }
}

impl Drop for Starts {
    fn drop(&mut self) {
        if !self.all.is_null() && !self.turn.is_null() {
            self.with(|all, own| {
                // A short-lived editor still made its requests. Count it until SHOWS expires.
                all[own].pid = 0;
                all[own].parts = 0;
            });
        }
        // SAFETY: what `new` made; nobody uses it any more.
        unsafe {
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.all.cast(),
            });
            CloseHandle(self.map);
            CloseHandle(self.turn);
        }
    }
}

#[test]
fn closing_releases_the_memory_but_still_counts_as_a_recent_start() {
    let next = Starts::new().unwrap();
    let first = Starts::new().unwrap();
    assert!(first.begin(1).unwrap().is_some());
    let slot = first.with(|_, own| own).unwrap();
    // Run in this editor needs room while starting, but makes no new machine check.
    first.with(|all, i| all[i].until = 1);
    let previous = first.begin(1).unwrap();
    first.done(previous);
    assert_eq!(
        first.with(|all, i| (all[i].parts, all[i].until)),
        Some((0, 1))
    );
    assert!(first.begin(3).unwrap().is_some());
    drop(first);
    let (own, old) = next.with(|all, own| (own, all[slot])).unwrap();
    assert_ne!(slot, own);
    assert_eq!(old.parts, 0);
    assert_eq!(old.pid, 0);
    assert_ne!(old.until, 0);
    if linux::processes().is_some() {
        // Twenty recent starts. An open that cannot wait must leave the next turn free.
        let before = next.with(|all, i| {
            for entry in all.iter_mut().filter(|s| s.pid == 0).take(20) {
                entry.until = old.until + SHOWS;
            }
            all[i].until
        });
        let short = Instant::now() + Duration::from_millis(100);
        assert!(next.stagger(Some(short), |_| unreachable!()).is_err());
        assert_eq!(next.with(|all, i| all[i].until), before);
        let closed = Err("closed".to_owned());
        assert_eq!(next.stagger(None, |_| closed.clone()), closed);
        assert_eq!(next.with(|all, i| all[i].until), Some(0));
    }
}

/// The bytes `process` has for itself.
pub fn held(process: HANDLE) -> u64 {
    // SAFETY: plain structure of the size it names.
    unsafe {
        let mut m: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        K32GetProcessMemoryInfo(process, &mut m, size_of_val(&m) as u32);
        m.PagefileUsage as u64
    }
}

/// The editor's engine holds the job too. If the driver is killed, it can still save, and what is left of
/// a test ends with it. While a process opens, Studio can be renewing its sign-in: then each ends by itself.
pub fn limit(job: HANDLE, most: u64, opened: bool) -> bool {
    // SAFETY: plain structure of the size given.
    unsafe {
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        if opened {
            limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        }
        limits.ProcessMemoryLimit = most as usize;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        ) != 0
    }
}

/// An engine that ends while it starts a process of a test can leave it asleep before its first step,
/// where nothing ends it. Awake it finds itself alone and ends.
pub fn wake(job: HANDLE) {
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtResumeProcess(process: HANDLE) -> i32;
    }
    #[repr(C)]
    struct List {
        assigned: u32,
        count: u32,
        pids: [usize; renium_ipc::MAX_TEST_CLIENTS + 2],
    }
    // SAFETY: the two counts precede the array of process numbers, and each handle is our own.
    unsafe {
        let mut list: List = std::mem::zeroed();
        QueryInformationJobObject(
            job,
            JobObjectBasicProcessIdList,
            (&raw mut list).cast(),
            size_of::<List>() as u32,
            std::ptr::null_mut(),
        );
        for &pid in &list.pids[..list.count as usize] {
            let process = OpenProcess(PROCESS_SUSPEND_RESUME, 0, pid as u32);
            if !process.is_null() {
                NtResumeProcess(process);
                CloseHandle(process);
            }
        }
    }
}

/// How much of the disk the files in `folder` take, and how much of it is free.
pub fn disk(folder: &Path) -> (u64, u64) {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    // The entry of an open file says how long it was once.
    let long = files.filter_map(|file| Some(std::fs::metadata(file.path()).ok()?.len()));
    let name: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let (mut free, none) = (u64::MAX, std::ptr::null_mut());
    // SAFETY: a terminated name and a valid out pointer.
    unsafe { GetDiskFreeSpaceExW(name.as_ptr(), &mut free, none, none) };
    (long.sum(), free)
}

const PREFIX: &str = "renium-headless-";

/// The folders of drivers that are gone. Only those we made.
fn orphans() -> impl Iterator<Item = PathBuf> {
    let folders = std::fs::read_dir(std::env::temp_dir())
        .into_iter()
        .flatten();
    folders.flatten().filter_map(|folder| {
        let name = folder.file_name();
        let (pid, _) = name.to_str()?.strip_prefix(PREFIX)?.split_once('-')?;
        let pid = pid.parse().ok()?;
        // Don't open a file in every live editor's folder at each start.
        if !folder.file_type().ok()?.is_dir() || processes::runs(pid) {
            return None;
        }
        // The engine can still be saving after its driver is gone.
        let path = folder.path();
        let engine = std::fs::read_to_string(path.join(MARK)).ok()?;
        (!engine.parse().is_ok_and(processes::runs)).then_some(path)
    })
}

/// Whoever opens `place` next can tell that the copies in this folder are of it.
pub fn mark(scratch: &Path, place: &Value) {
    let _ = std::fs::write(scratch.join(PLACE), place.to_string());
}

/// The folders of drivers that had this place open when they were ended.
pub fn left_of(place: &Value) -> Vec<PathBuf> {
    let same = |other: Value| match (place.as_str(), other.as_str()) {
        (Some(a), Some(b)) => a.to_lowercase() == b.to_lowercase(),
        _ => place["placeId"].is_u64() && place["placeId"] == other["placeId"],
    };
    let of = |folder: &PathBuf| {
        let had = std::fs::read(folder.join(PLACE)).unwrap_or_default();
        serde_json::from_slice(&had).is_ok_and(same)
    };
    orphans().filter(of).collect()
}

#[test]
fn finds_what_a_killed_driver_left_of_a_place() {
    let folder = std::env::temp_dir().join(format!("{PREFIX}4294967295-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    used_by(&folder, u32::MAX);
    let finds = |marked: Value, asked: Value| {
        mark(&folder, &marked);
        left_of(&asked) == [folder.clone()]
    };
    let file = finds(
        r"C:\Games\Größe.rbxl".into(),
        r"c:\games\GRÖSSE.rbxl".into(),
    );
    let same = finds(r"C:\Games\Größe.rbxl".into(), r"c:\games\GRÖßE.rbxl".into());
    let published = serde_json::json!({ "placeId": 7, "universeId": 8 });
    let old = serde_json::json!({ "placeId": 7, "universeId": 8, "version": 3 });
    let id = finds(published.clone(), old);
    let other = finds(published.clone(), r"C:\7".into());
    // The engine can outlive its driver for a moment.
    used_by(&folder, std::process::id());
    let saving = finds(published.clone(), published);
    std::fs::remove_dir_all(&folder).unwrap();
    assert_eq!(
        (file, same, id, other, saving),
        (false, true, true, false, false)
    );
}

/// A fresh folder for each engine. Clean up after killed drivers.
pub fn scratch() -> std::io::Result<tempfile::TempDir> {
    for path in orphans() {
        // A killed driver never got to take out Studio's recovery copy.
        let empty = match std::fs::read_dir(path.join("AutoSaves")) {
            Ok(mut files) => files.next().is_none(),
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        };
        let _ = std::fs::remove_dir_all(if empty { path } else { path.join("Logs") });
    }
    let dir = tempfile::Builder::new()
        .prefix(&format!("{PREFIX}{}-", std::process::id()))
        .tempdir()?;
    std::fs::File::create_new(dir.path().join(MARK))?;
    Ok(dir)
}

/// Holds the number of the engine that uses the folder.
const MARK: &str = ".renium-headless";

/// Holds the place that is open there.
const PLACE: &str = ".renium-headless-place";

pub fn used_by(scratch: &Path, engine: u32) {
    let _ = std::fs::write(scratch.join(MARK), engine.to_string());
}

/// Removes it. An engine cut off while it opened can hold files until it has ended by itself, which
/// the next start then removes.
pub fn clear(scratch: &Path) {
    if std::fs::remove_dir_all(scratch).is_err() && scratch.is_dir() {
        // Whoever closed the place gave up what it did not save.
        let _ = std::fs::remove_file(scratch.join(PLACE));
        let _ = std::fs::write(scratch.join(MARK), []);
    }
}
