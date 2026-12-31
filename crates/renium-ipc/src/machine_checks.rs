//! Studio needs one machine check per editor, server and player. Share only the number
//! Roblox said were left and when that allowance resets. Other machines may use it too.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_WRITE, MapViewOfFile, PAGE_READWRITE,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::w;

const NAME: *const u16 = if cfg!(test) {
    w!("Local\\ReniumMachineChecksTest")
} else {
    w!("Local\\ReniumMachineChecks")
};

fn shared() -> Option<&'static AtomicU64> {
    static WORD: OnceLock<Option<&AtomicU64>> = OnceLock::new();
    // SAFETY: the same aligned, initially zero word in each process. Keep the handle
    // as long as the view. Wine forgets the name when the last handle closes.
    *WORD.get_or_init(|| unsafe {
        let map = CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            std::ptr::null(),
            PAGE_READWRITE,
            0,
            8,
            NAME,
        );
        if map.is_null() {
            return None;
        }
        let view = MapViewOfFile(map, FILE_MAP_WRITE, 0, 0, 8);
        if view.Value.is_null() {
            CloseHandle(map);
        }
        view.Value.cast::<AtomicU64>().as_ref()
    })
}

// Put the count in the low bits so a whole group can claim its checks at once.
const COUNT: u64 = 0xffff;

pub fn report(left: u32, seconds: u32) {
    if let Some(word) = shared() {
        // SAFETY: system uptime is common to the engine and the driver.
        let now = unsafe { GetTickCount64() };
        let until = now + u64::from(seconds) * 1000;
        let left = u64::from(left).min(COUNT);
        // A late reply can still count checks another driver has already claimed.
        let _ = word.try_update(Relaxed, Relaxed, |old| {
            (old >> 16 <= now || left <= old & COUNT).then_some(until << 16 | left)
        });
    }
}

/// Another engine may have received a new limit while we slept. Check again
/// before launching, keeping the original timeout across all waits.
pub fn wait_for(
    needed: usize,
    timeout: Duration,
    mut pause: impl FnMut(Duration) -> Result<(), String>,
) -> Result<(), String> {
    let started = Instant::now();
    let mut left = timeout;
    loop {
        let wait = reserve(needed);
        if wait.is_zero() {
            return Ok(());
        }
        if wait > left {
            return Err(format!(
                "Roblox's machine check limit resets in {:.1} s, after the launch timeout",
                wait.as_secs_f32()
            ));
        }
        pause(wait)?;
        left = timeout.saturating_sub(started.elapsed());
    }
}

fn reserve(needed: usize) -> Duration {
    if needed == 0 {
        return Duration::ZERO;
    }
    let Some(word) = shared() else {
        return Duration::ZERO;
    };
    // SAFETY: just the clock.
    let now = unsafe { GetTickCount64() };
    match word.try_update(Relaxed, Relaxed, |old| {
        (old >> 16 > now && needed as u64 <= old & COUNT).then(|| old - needed as u64)
    }) {
        Ok(_) => Duration::ZERO,
        Err(old) => Duration::from_millis((old >> 16).saturating_sub(now)),
    }
}

#[test]
fn wait_only_for_a_group_too_large_for_the_current_allowance() {
    report(2, 60);
    // SAFETY: the next engine must still be able to open the mapping by name.
    unsafe {
        let next = windows_sys::Win32::System::Memory::OpenFileMappingW(FILE_MAP_WRITE, 0, NAME);
        assert!(!next.is_null());
        CloseHandle(next);
    }
    assert!(!reserve(3).is_zero());
    assert!(reserve(2).is_zero());
    // Another driver must not claim those same checks, even if an older
    // reply from an engine still allowed one.
    report(1, 60);
    assert!(!reserve(1).is_zero());
    // Another editor receives a longer Retry-After while this driver waits.
    report(0, 20);
    let result = wait_for(1, Duration::from_secs(30), |_| {
        report(0, 60);
        Ok(())
    });
    assert!(result.unwrap_err().contains("after the launch timeout"));
    report(0, 0);
    assert!(reserve(1).is_zero());
}
