//! Keep the Mac responsive when a game uses too much memory, disk or CPU.
use super::{Duration, Engine, Instant, NOW, Path, PathBuf, fs, json, symlink, unsaved};
use renium_headless::{GB, INSTANCE, usual};
use std::ffi::CStr;
use std::io;
use std::os::unix::ffi::OsStrExt;

#[derive(Default)]
pub(super) struct Crowd {
    looked: Option<Instant>,
    worked: Option<(Instant, f64)>,
    lowered: Vec<u32>,
    // What its place needs: what it took once it was open, or by the number of
    // its instances. With the memory it had when they were last counted.
    pub(super) place: u64,
    counted: u64,
    since: Option<Instant>,
    // Why this engine is the one to give memory back, whether it does so now,
    // and whether only its end helps.
    why: Option<String>,
    pub(super) gives: bool,
    ends: bool,
    // Held by the one of all engines that does, and until when.
    turn: Option<(super::UserLock, Instant)>,
}

fn system<T: Default>(name: &CStr) -> T {
    let (mut value, mut size) = (T::default(), size_of::<T>());
    // SAFETY: a terminated name, and no more than `size` bytes are written.
    unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            (&raw mut value).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        );
    }
    value
}

fn turn() -> Option<super::UserLock> {
    super::user_lock("renium-headless.room").ok()
}

/// Free pages and reclaimable file cache. Speculative pages occur in both.
pub(super) fn available() -> u64 {
    let free = system::<u64>(c"vm.page_free_count");
    let files = system::<u64>(c"vm.page_pageable_external_count");
    let pages = (free + files).saturating_sub(system(c"vm.page_speculative_count"));
    let reserve = (system::<u64>(c"hw.memsize") / 16).min(4 * GB);
    (pages * system::<u64>(c"hw.pagesize")).saturating_sub(reserve)
}

// How much of the disk the files in `folder` take, and how much of it is free.
fn disk(folder: &Path) -> (u64, u64) {
    let files = fs::read_dir(folder).into_iter().flatten().flatten();
    let long = files.filter_map(|file| Some(file.metadata().ok()?.len()));
    let free = std::ffi::CString::new(folder.as_os_str().as_bytes())
        .ok()
        .and_then(|name| {
            // SAFETY: a terminated name and the structure asked for.
            unsafe {
                let mut disk: libc::statfs = std::mem::zeroed();
                (libc::statfs(name.as_ptr(), &mut disk) == 0)
                    .then(|| disk.f_bavail * u64::from(disk.f_bsize))
            }
        });
    (long.sum(), free.unwrap_or(u64::MAX))
}

// The private home keeps Studio's data and its sign-in for the next session.
// Logs and recovery files belong to one session, as on Windows.
const SHARED: [&str; 6] = [
    "",
    "Roblox",
    STORAGE,
    "Application Support",
    "Application Support/Roblox",
    "Application Support/Roblox/RobloxStudio",
];
// Which settings of plugins it has is up to the session.
const STORAGE: &str = "Roblox/rbx-storage";
const SIGN_IN: &str = "HTTPStorages";
const LOGS: &str = "Logs/Roblox";
// Each session has this file for itself, and beside it as it was at the start.
pub(super) const SETTINGS: &str = "Library/Roblox/GlobalSettings_13.xml";
pub(super) const STAGED: &str = "settings.xml";
const RECOVERY: &str = "Application Support/Roblox/RobloxStudio/AutoSaves";

// Studio empties its temporary captures at startup. It keeps two files with the breakpoints and
// open scripts of each place, and a test would stand still at a breakpoint of another session.
const PRIVATE: [&str; 5] = [
    LOGS,
    RECOVERY,
    STORAGE,
    "Roblox/tmp-capture-storage",
    "Roblox/placeIDEState",
];

fn own(path: &Path) -> bool {
    PRIVATE.iter().any(|own| Path::new(own).starts_with(path))
}

/// The account of this session has its sign-in in the folder `signed_in`.
pub(super) fn library(home: &Path, bundle: &Path, signed_in: &Path) -> io::Result<()> {
    let shared = bundle.join("home/Library");
    for name in [STORAGE, SIGN_IN, SHARED[5]] {
        fs::create_dir_all(shared.join(name))?;
    }
    fs::create_dir_all(signed_in)?;
    let (shared, library) = (fs::canonicalize(shared)?, home.join("Library"));
    for folder in PRIVATE {
        fs::create_dir_all(library.join(folder))?;
    }
    for folder in SHARED {
        for entry in fs::read_dir(shared.join(folder))? {
            let path = Path::new(folder).join(entry?.file_name());
            if path.as_os_str() == SIGN_IN {
                symlink(fs::canonicalize(signed_in)?, library.join(path))?;
            } else if !own(&path) {
                symlink(shared.join(&path), library.join(path))?;
            }
        }
    }
    Ok(())
}

pub(super) fn remove(home: &Path) {
    // Studio seldom writes its settings. A copy it left alone must not undo
    // what another session has saved since.
    let read = |file| fs::read(home.join(file)).ok();
    if read(SETTINGS) == read(STAGED) {
        let _ = fs::remove_file(home.join(SETTINGS));
    }
    // What Studio made there for the first time is for the next session too.
    let shared = home.with_file_name("home").join("Library");
    for folder in SHARED {
        let entries = fs::read_dir(home.join("Library").join(folder));
        for entry in entries.into_iter().flatten().flatten() {
            let path = Path::new(folder).join(entry.file_name());
            if !own(&path) && entry.file_type().is_ok_and(|t| !t.is_symlink()) {
                let _ = fs::rename(entry.path(), shared.join(path));
            }
        }
    }
    let _ = fs::remove_dir_all(home);
}

// All sessions share one temporary folder. Every Studio, server and player makes a socket there that
// others reach it by and a folder for what it loads, and removes neither.
pub(super) fn clear(home: &Path) {
    clear_with(home, super::is_studio);
}

fn clear_with(home: &Path, is_studio: impl Fn(u32) -> Option<bool>) {
    let shared = home.with_file_name("home").join("tmp");
    for (folder, kind) in [("", "RBX_STUDIO_NS-"), ("Roblox", "ContentProvider_")] {
        let entries = fs::read_dir(shared.join(folder));
        for entry in entries.into_iter().flatten().flatten() {
            let name = entry.file_name();
            let pid = (name.to_str()).and_then(|name| name.strip_prefix(kind)?.parse().ok());
            // Another program can have the number by now.
            if pid.is_some_and(|n| super::gone(n) || is_studio(n) == Some(false)) {
                let path = entry.path();
                let _ = fs::remove_file(&path).or_else(|_| fs::remove_dir_all(path));
            }
        }
    }
}

#[test]
fn clear_keeps_what_a_running_studio_has() {
    let bundle = tempfile::tempdir().unwrap();
    let tmp = bundle.path().join("home/tmp");
    let files = tmp.join("Roblox");
    let home = bundle.path().join("s-1-1");
    let live = std::process::id();
    for end in [live.to_string(), i32::MAX.to_string(), "other".into()] {
        fs::create_dir_all(files.join(format!("ContentProvider_{end}/part"))).unwrap();
        fs::write(tmp.join(format!("RBX_STUDIO_NS-{end}")), "").unwrap();
    }
    // First count this test as Studio, then as another program that got the same PID.
    let exe = std::env::current_exe().unwrap();
    let name = exe.file_name().unwrap().as_bytes();
    clear_with(&home, |pid| super::runs(pid, name));
    let names = |folder: &Path| {
        let entries = fs::read_dir(folder).unwrap();
        let mut names: Vec<_> = entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    };
    let kept = |kind: &str| [format!("{kind}{live}"), format!("{kind}other")];
    assert_eq!(names(&files), kept("ContentProvider_"));
    let mut above = kept("RBX_STUDIO_NS-").to_vec();
    above.push("Roblox".into());
    assert_eq!(names(&tmp), above);

    clear(&home);
    assert_eq!(names(&files), ["ContentProvider_other"]);
    assert_eq!(names(&tmp), ["RBX_STUDIO_NS-other", "Roblox"]);
}

// The staged save is already complete. Keep it through a failed replacement or a driver
// kill without writing the place again. A successful save removes the link.
pub(super) fn saving(home: &Path, staged: &Path, kind: &str) -> PathBuf {
    let copy = home.join("Library").join(RECOVERY).join("Renium");
    for ext in ["rbxl", "rbxlx"] {
        let _ = fs::remove_file(copy.with_extension(ext));
    }
    let copy = copy.with_extension(kind);
    let _ = fs::hard_link(staged, &copy);
    copy
}

// The newest completed save, and when it was written.
fn recovery(home: &Path) -> Option<(std::time::SystemTime, PathBuf)> {
    crate::latest_recovery(&home.join("Library").join(RECOVERY))
}

// The editor holds activity locked until it has finished saving after a driver kill.
// Keep the folder if there is a recovery file that nobody was told of.
pub(super) fn sweep(bundle: &Path) {
    for folder in fs::read_dir(bundle).into_iter().flatten().flatten() {
        let name = folder.file_name();
        let pid = name
            .to_str()
            .and_then(|name| name.strip_prefix("s-")?.split_once('-'))
            .and_then(|(pid, _)| i32::from_str_radix(pid, 16).ok());
        // SAFETY: signal zero tests liveness without sending a signal.
        if pid.is_some_and(|pid| pid > 0 && unsafe { libc::kill(pid, 0) } != 0)
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
            && fs::File::open(folder.path().join("activity")).is_ok_and(|f| f.try_lock().is_ok())
        {
            let home = folder.path();
            if home.join("Library").is_symlink() || recovery(&home).is_none() {
                remove(&home);
            } else {
                let _ = fs::remove_dir_all(home.join("Library").join(LOGS));
            }
        }
    }
    clear(&bundle.join("home"));
}

#[test]
fn sweep_leaves_an_editor_finishing_its_save() {
    let bundle = tempfile::tempdir().unwrap();
    let home = bundle.path().join("s-7fffffff-test");
    fs::create_dir(&home).unwrap();
    let activity = fs::File::create(home.join("activity")).unwrap();
    activity.try_lock_shared().unwrap();
    sweep(bundle.path());
    assert!(home.exists());
    drop(activity);
    sweep(bundle.path());
    assert!(!home.exists());
}

// An ordinary user cannot take back a change to nice. Darwin's background flag
// is reversible. Leave a flag already set by another program alone.
fn background(pid: u32, lower: bool) -> bool {
    // SAFETY: a live child and a buffer of the size requested by proc_pidinfo.
    unsafe {
        if lower {
            const PROC_FLAG_EXT_DARWINBG: u32 = 0x10000;
            let mut info: libc::proc_bsdshortinfo = std::mem::zeroed();
            let size = size_of_val(&info) as i32;
            let n = libc::proc_pidinfo(
                pid as i32,
                libc::PROC_PIDT_SHORTBSDINFO,
                0,
                (&raw mut info).cast(),
                size,
            );
            if n != size || info.pbsi_flags & PROC_FLAG_EXT_DARWINBG != 0 {
                return false;
            }
        }
        let priority = if lower { libc::PRIO_DARWIN_BG } else { 0 };
        libc::setpriority(libc::PRIO_DARWIN_PROCESS, pid, priority) == 0
    }
}

impl Engine {
    fn make_way(&mut self, edit: u32) {
        let busy = crate::uses_most_processors(&mut self.crowd.worked, crate::reported_seconds());
        let previous = std::mem::take(&mut self.crowd.lowered);
        for pid in std::iter::once(edit).chain(self.peers.iter().map(|p| p.1)) {
            let mut low = previous.contains(&pid);
            if low != busy
                && (pid == edit || self.owns_test_process(pid as i32))
                && background(pid, busy)
            {
                low = busy;
            }
            if low {
                self.crowd.lowered.push(pid);
            }
        }
    }

    fn usual(&self) -> u64 {
        usual(self.crowd.place, system(c"hw.memsize"))
    }

    // Why this engine has to give memory back, looked at four times a second
    // by the rule of the other systems. macOS keeps a third of its memory for
    // files and compresses the rest before it writes any to the disk. So its
    // own warning counts instead of what is free. It comes when compressed
    // memory takes half, and that is before any goes to the disk.
    pub(super) fn crowded(&mut self) -> Option<String> {
        if self
            .crowd
            .looked
            .is_some_and(|at| at.elapsed() < Duration::from_millis(250))
        {
            return None;
        }
        self.crowd.looked = Some(Instant::now());
        let edit = self.process.as_ref()?.id();
        let due = self
            .crowd
            .worked
            .is_none_or(|(at, _)| at.elapsed() >= Duration::from_secs(10));
        if due && self.crowd.why.is_none() && !self.crowd.gives {
            self.make_way(edit);
            let (log, free) = disk(&self.home.join("Library").join(LOGS));
            if log > free.clamp(GB, 10 * GB) {
                let gb = log as f64 / GB as f64;
                let why =
                    format!("its log took {gb:.1} GB of the disk, as a script prints without end");
                self.crowd.ends = true;
                self.crowd.why = Some(why.clone());
                return Some(why);
            }
        }
        self.crowd
            .turn
            .take_if(|(_, until)| Instant::now() > *until);
        // 1 is no pressure, 2 a warning, 4 critical.
        let pressure: i32 = system(c"kern.memorystatus_vm_pressure_level");
        let peers = self.peers.iter().map(|(name, pid)| (&name[..], *pid));
        let held = |(name, pid)| Some((super::usage(pid)?.ri_phys_footprint, name));
        let processes = std::iter::once(("edit", edit))
            .chain(peers)
            .filter_map(held);
        let (_, most, who) = crate::memory_use(processes)?;
        let fits = most < self.usual();
        if pressure < 2 || fits {
            self.crowd.turn = None;
        }
        if pressure < 2 {
            self.crowd.since = None;
            return None;
        }
        let since = *self.crowd.since.get_or_insert_with(Instant::now);
        if fits || self.crowd.why.is_some() {
            return None;
        }
        let gb = most as f64 / GB as f64;
        let why = format!("{who} took {gb:.1} GB of memory, and macOS is running short of it");
        let critical = pressure >= 4;
        if self.crowd.gives {
            return critical.then_some(why);
        }
        // After a test its memory comes back within some seconds.
        if self.crowd.turn.is_some() && !critical || since.elapsed().as_secs_f64() * gb < 2.0 {
            return None;
        }
        if self.crowd.turn.is_none() {
            self.crowd.turn = Some((turn()?, Instant::now() + Duration::from_secs(15)));
        }
        self.crowd.why = Some(why.clone());
        Some(why)
    }

    // Studio has ended with changes that were not saved.
    pub(super) fn recover(&mut self) {
        if unsaved()
            && let Some((saved, last)) = recovery(&self.home)
        {
            let mut copy = self.recovery_path(&last.extension().unwrap().to_string_lossy());
            if fs::rename(&last, &copy).is_err() && super::copy_complete(&last, &copy).is_err() {
                copy = std::env::temp_dir().join(copy.file_name().unwrap());
                if super::copy_complete(&last, &copy).is_err() {
                    copy = last;
                }
            }
            let age = saved.elapsed().unwrap_or_default().as_secs();
            self.rescued = Some(json!({ "place": self.place, "copy": copy, "age": age }));
        }
    }

    pub(super) fn over(&mut self, how: String) -> String {
        let left = match &self.rescued {
            Some(about) => {
                let copy = about["copy"].as_str().unwrap_or_default();
                match about["age"].as_u64() {
                    Some(age) => format!("; a copy from {age} s before is {copy}"),
                    None => format!("; a copy with its unsaved changes is {copy}"),
                }
            }
            None if unsaved() => "; its changes since the last save are lost".into(),
            None => String::new(),
        };
        self.gone.insert(how + &left).clone()
    }

    // Somebody can fill a place after it was opened.
    pub(super) fn count(&mut self, limit: Duration) -> Result<(), String> {
        let all = self.evaluate(json!({"count":true}), Some("edit"), limit, None)?;
        self.crowd.place = self
            .crowd
            .place
            .max(all[0].as_u64().unwrap_or_default() * INSTANCE);
        Ok(())
    }

    pub(super) fn count_grown(&mut self) {
        let Some(edit) = self.process.as_ref().map(|p| p.id()) else {
            return;
        };
        let held = super::usage(edit).map_or(0, |r| r.ri_phys_footprint);
        if self.crowd.since.is_some()
            && held > self.usual() / 4 * 3
            && held > self.crowd.counted / 10 * 11
        {
            self.crowd.counted = held;
            let _ = self.count(Duration::from_secs(5));
        }
    }

    // The test ends first, then the engine, whose unsaved changes go to a file.
    pub(super) fn give_back(&mut self) -> Option<String> {
        let why = self.crowd.why.take().filter(|_| self.gone.is_none())?;
        self.trace(format_args!("giving memory or disk back: {why}"));
        self.crowd.gives = true;
        let limit = Duration::from_secs(5);
        let test = self.playing.is_some();
        let ended = self.stop(super::SERVER_END);
        if test && ended.is_ok() && !self.crowd.ends {
            self.crowd.gives = false;
            let text = format!("the test was ended because {why}");
            NOW.lock().unwrap()["ended"] = text.as_str().into();
            return Some(text);
        }
        // Only wait for the copy if Studio's own thread still answers.
        let saved = ended
            .and_then(|()| self.editor(json!({"commands":true}), Instant::now() + limit))
            .and_then(|_| self.rescue(Duration::from_secs(60)));
        let why = why.replace("the engine", "it");
        let why = format!("the engine was ended because {why}");
        Some(match saved {
            Ok(()) => self.over(why),
            Err(_) => self.end_now(why),
        })
    }

    fn end_now(&mut self, mut why: String) -> String {
        if let Some(studio) = &mut self.process {
            match renium_headless::terminate(studio) {
                Ok(_) => self.recover(),
                Err(e) => why = format!("could not confirm that Studio closed: {e}"),
            }
        }
        self.over(why)
    }

    /// End an engine that answers nothing for `limit`. Its last recovery copy has to do.
    pub fn abandon(&mut self, limit: Duration) -> bool {
        let still = self.gone.is_none() && !self.answers(limit) && self.gone.is_none();
        if still {
            self.end_programs();
            self.end_now("the engine was ended because it no longer answered".into());
        }
        still
    }
}
