//! The time by which Studio tells touch gestures apart while a headless test plays input.
//!
//! A finger that is up again within 0.2 s has tapped, one that stays for 0.5 s presses long, and
//! a swipe is a matter of speed. Studio sees the finger once a frame and reads the real clock
//! then, so on a computer that is busy for longer than that, a tap was none or a long press. While
//! input is played, this clock stops where the computer falls behind: a frame lasts at most as
//! long as at 60 a second, and a wait as long as it was asked for.
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::*};

struct Clock {
    /// When Studio's clock said `real`, this one said `shown`. It goes on up to `till`.
    real: f64,
    shown: f64,
    till: f64,
}

impl Clock {
    fn at(&self, real: f64) -> f64 {
        (self.shown + real - self.real).min(self.till)
    }

    fn allow(&mut self, real: f64, seconds: f64) {
        let shown = self.at(real);
        // Two players can have input at once. The longer wait counts.
        let before = Some(self.till).filter(|t| t.is_finite());
        *self = Clock {
            real,
            shown,
            till: before.map_or(shown + seconds, |t| t.max(shown + seconds)),
        };
    }
}

static CLOCK: Mutex<Clock> = Mutex::new(Clock {
    real: 0.0,
    shown: 0.0,
    till: f64::INFINITY,
});
static NOW: AtomicUsize = AtomicUsize::new(0);
type Now = unsafe extern "C-unwind" fn(*mut f64) -> *mut f64;

/// Studio's clock, which starts with the process.
fn real() -> f64 {
    let mut now = 0.0;
    // SAFETY: prep found the function by what its callers do with the answer.
    unsafe { std::mem::transmute::<usize, Now>(NOW.load(Acquire))(&mut now) };
    now
}

unsafe extern "C-unwind" fn now(out: *mut f64) -> *mut f64 {
    // SAFETY: the caller's local.
    unsafe { *out = CLOCK.lock().unwrap().at(real()) };
    out
}

/// Let the clock go on for so long at most, or as the real one again with `INFINITY`.
pub fn allow(seconds: f64) {
    if NOW.load(Acquire) != 0 {
        CLOCK.lock().unwrap().allow(real(), seconds);
    }
}

/// `calls` of Studio's clock, per the manifest: all that its touch service makes.
pub fn install(base: usize, calls: &[u32]) {
    if calls.contains(&0) {
        return;
    }
    for &call in calls {
        // SAFETY: prep found the calls, and no place is open yet.
        unsafe {
            crate::frame::redirect_call(base, base + call as usize, now as Now as usize, &NOW)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::Clock;

    #[test]
    fn a_tap_stays_one_on_a_busy_computer() {
        let mut clock = Clock {
            real: 0.0,
            shown: 0.0,
            till: f64::INFINITY,
        };
        assert_eq!(clock.at(7.0), 7.0);
        // The finger comes down, and each of the two frames until it is up takes 0.6 s.
        clock.allow(10.0, 0.02);
        clock.allow(10.6, 0.05);
        clock.allow(11.2, 0.02);
        let up = clock.at(11.8);
        assert!(up > 10.0 && up < 10.1, "{up}");
        // A wait on a computer with time to spare is a real one, also beside another player's.
        clock.allow(12.0, 1.2);
        clock.allow(12.1, 0.02);
        assert!((clock.at(12.6) - up - 0.6).abs() < 1e-9);
        assert!((clock.at(20.0) - up - 1.2).abs() < 1e-9);
        // Then it goes on from there.
        clock.allow(20.0, f64::INFINITY);
        assert!((clock.at(25.0) - up - 6.2).abs() < 1e-9);
    }
}
