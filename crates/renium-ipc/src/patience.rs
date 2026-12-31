//! Many Studios side by side can want more of the processors than there is. Each is then slow, and as
//! healthy as one that is alone. The clock cannot tell it from one that stands still, but what it
//! worked meanwhile can.
#[cfg(windows)]
use crate::linux;
use std::time::Duration;
#[cfg(windows)]
use windows_sys::Win32::Foundation::{FILETIME, HANDLE};
#[cfg(windows)]
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetProcessId, GetProcessTimes, GetThreadTimes,
    WaitForSingleObject,
};
#[cfg(windows)]
use windows_sys::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTime;

/// What the main thread of a process that waits for something still does now and then is less than this
/// part of the time.
const REST: u32 = 100;
/// The same of all threads. Those of a Studio whose main thread stands still work for 3.5 % of the time,
/// and on Windows after a test for 5.6 %.
const REST_ALL: u32 = 10;

/// Whatever it works, nobody waits longer than this for something with such a limit. Of a busy computer a
/// Studio can get less than a tenth of a processor.
pub fn most(limit: Duration) -> Duration {
    (limit * 6).max(Duration::from_secs(300))
}

/// How long the computer has run without the time it slept. `Instant` counts that too on Windows, so
/// limits that ran before would be over as it wakes up.
#[cfg(windows)]
pub fn awake() -> Duration {
    let mut ticks = 0;
    // SAFETY: a place for the number.
    unsafe { QueryUnbiasedInterruptTime(&mut ticks) };
    Duration::from_nanos(ticks * 100)
}

/// The same on the Mac, where `Instant` stands still in its sleep.
#[cfg(not(windows))]
pub fn awake() -> Duration {
    use std::{sync::LazyLock, time::Instant};
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed()
}

/// How long the threads of a process have worked in all, and its main thread alone where that is known.
#[derive(Clone, Copy, Debug, Default)]
pub struct Work {
    pub all: Duration,
    pub main: Duration,
}

/// A limit for what a program does. It is over once the program had that much time of the processors
/// for itself, or wanted none for as long.
#[derive(Clone, Copy)]
pub struct Patience {
    limit: Duration,
    /// This and the other times are `awake`.
    began: Duration,
    /// What it had worked then.
    before: Duration,
    /// When it last worked, and what it had worked then.
    last: (Duration, Work),
    look: Duration,
    over: bool,
}

impl Patience {
    pub fn new(limit: Duration, worked: Work) -> Self {
        let began = awake();
        Self {
            limit,
            began,
            before: worked.all,
            last: (began, worked),
            look: began,
            over: false,
        }
    }

    /// However often this is asked, it only looks now and then at what the program worked.
    pub fn over(&mut self, worked: impl FnOnce() -> Work) -> bool {
        self.over_at(awake(), worked)
    }

    fn over_at(&mut self, now: Duration, worked: impl FnOnce() -> Work) -> bool {
        if self.over || now < self.look {
            return self.over;
        }
        self.look = now + self.limit / REST;
        let worked = worked();
        let (limit, last) = (self.limit, self.last.1);
        if worked.main.saturating_sub(last.main) > limit / REST
            || worked.all.saturating_sub(last.all) > limit / REST_ALL
        {
            self.last = (now, worked);
        }
        let passed = now - self.began;
        self.over = passed >= self.limit
            && (worked.all.saturating_sub(self.before) >= self.limit
                || now - self.last.0 >= self.limit
                || passed >= most(self.limit));
        self.over
    }
}

#[cfg(windows)]
fn sum(times: &[FILETIME; 4]) -> Duration {
    let ticks = |t: &FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    Duration::from_nanos((ticks(&times[2]) + ticks(&times[3])) * 100)
}

/// What `process` has worked, whose main thread may be `main` or null. Wine knows it only of the process
/// that asks, and Linux of any that left its number.
///
/// # Safety
/// Both are open.
#[cfg(windows)]
pub unsafe fn process(process: HANDLE, main: HANDLE) -> Work {
    if let Some(proc) = linux::processes()
        // SAFETY: as the caller says.
        && let pid = unsafe { GetProcessId(process) }
        && pid != std::process::id()
    {
        let Some(number) = linux::number(pid).map(|n| n.to_string()) else {
            return Work::default();
        };
        let own = proc.join(&number);
        let main = linux::worked(&own.join("task").join(number));
        return Work {
            all: linux::worked(&own).unwrap_or_default(),
            main: main.unwrap_or_default(),
        };
    }
    let mut times = [[FILETIME::default(); 4]; 2];
    let [
        [created, ended, kernel, user],
        [begun, over, inside, outside],
    ] = &mut times;
    // SAFETY: four places of the size of a time for each.
    unsafe {
        GetProcessTimes(process, created, ended, kernel, user);
        if !main.is_null() {
            GetThreadTimes(main, begun, over, inside, outside);
        }
    }
    let [all, main] = times.each_ref().map(sum);
    Work { all, main }
}

/// What this process has worked.
#[cfg(windows)]
pub fn own() -> Work {
    // SAFETY: a process is always open for itself.
    unsafe { process(GetCurrentProcess(), std::ptr::null_mut()) }
}

/// How long this thread has worked.
#[cfg(windows)]
pub fn thread() -> Duration {
    let mut times = [FILETIME::default(); 4];
    let [created, ended, kernel, user] = &mut times;
    // SAFETY: as above.
    unsafe { GetThreadTimes(GetCurrentThread(), created, ended, kernel, user) };
    sum(&times)
}

/// Whether `of`, whose main thread may be `main` or null, ends within its patience.
///
/// # Safety
/// Both are open.
#[cfg(windows)]
pub unsafe fn ends(of: HANDLE, main: HANDLE, limit: Duration) -> bool {
    // SAFETY: as the caller says.
    unsafe {
        let mut patience = Patience::new(limit, process(of, main));
        while WaitForSingleObject(of, (limit.as_millis() as u32).clamp(1, 250)) != 0 {
            if patience.over(|| process(of, main)) {
                return false;
            }
        }
        true
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::ptr::null_mut;
    use std::time::Instant;

    /// After how many seconds the wait for a program ends whose threads and main thread work these shares
    /// of one processor.
    fn after(share: impl Fn(u32) -> (f64, f64)) -> u32 {
        let work = |all, main| Work {
            all: Duration::from_secs_f64(all),
            main: Duration::from_secs_f64(main),
        };
        let mut patience = Patience::new(Duration::from_secs(10), work(7., 3.));
        let (mut all, mut main) = (7., 3.);
        (1..)
            .find(|&at| {
                all += share(at).0;
                main += share(at).1;
                let now = patience.began + Duration::from_secs(at.into());
                patience.over_at(now, || work(all, main))
            })
            .unwrap()
    }

    #[test]
    fn a_program_without_processor_time_has_longer() {
        assert_eq!(after(|_| (1., 1.)), 10, "one that never comes to its end");
        assert_eq!(after(|_| (0.056, 0.)), 10, "one that stands still");
        assert_eq!(after(|_| (0.25, 0.)), 40);
        assert_eq!(after(|_| (0.04, 0.04)), 250);
        assert_eq!(after(|_| (0.02, 0.02)), 300);
        assert_eq!(after(|at| if at < 20 { (0.3, 0.3) } else { (0., 0.) }), 29);
        assert_eq!(
            after(|_| (8., 1.)),
            10,
            "not sooner for one with many threads"
        );
    }

    #[test]
    fn a_wait_ends_with_the_program_or_its_patience() {
        use std::os::windows::{io::AsRawHandle, process::CommandExt};
        let start = |test: &str| {
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", test, "--ignored"])
                .creation_flags(0x0800_0000)
                .spawn()
                .unwrap()
        };
        let limit = Duration::from_millis(300);
        let mut short = start("none");
        let handle = short.as_raw_handle() as HANDLE;
        // SAFETY: open as long as `short`.
        assert!(unsafe { ends(handle, null_mut(), Duration::from_secs(20)) });
        short.wait().unwrap();
        // A process that rests: this one, whose handle no end signals.
        let rests = Instant::now();
        // SAFETY: this process's own handle is always there.
        assert!(!unsafe { ends(GetCurrentProcess(), null_mut(), limit) });
        assert!(rests.elapsed() >= limit && rests.elapsed() < limit * 10);
        // Windows and Wine count both in steps of 10 to 16 ms, each for itself.
        let (began, before) = (thread(), own().all);
        while thread() - began < Duration::from_millis(100) {}
        assert!(own().all - before >= Duration::from_millis(50));
        // One that works on and on. Wine knows what it worked once it has begun.
        let mut busy = start("patience::tests::works_on_and_on");
        let handle = busy.as_raw_handle() as HANDLE;
        // SAFETY: open as long as `busy`.
        let (ended, worked) = unsafe {
            let started = Instant::now();
            while process(handle, null_mut()).all.is_zero() {
                assert!(started.elapsed() < Duration::from_secs(20));
                std::thread::sleep(Duration::from_millis(10));
            }
            let ended = ends(handle, null_mut(), limit * 3);
            (ended, process(handle, null_mut()))
        };
        busy.kill().unwrap();
        busy.wait().unwrap();
        assert!(!ended && worked.all >= limit, "{worked:?}");
    }

    #[test]
    #[ignore = "the other program of the test above"]
    fn works_on_and_on() {
        linux::leave_number();
        while thread() < Duration::from_secs(20) {}
    }
}
