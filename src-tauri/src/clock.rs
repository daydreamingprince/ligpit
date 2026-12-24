//! Time limits that do not count time spent asleep.
//!
//! On macOS `std::time::Instant` reads `CLOCK_UPTIME_RAW` (`mach_absolute_time`),
//! which does not advance while the computer sleeps. On Windows `Instant`
//! reads `QueryPerformanceCounter`, which does count sleep and hibernate.
//! `Clock::now` therefore uses the unbiased Windows interrupt time there so
//! every time limit measures awake time on both platforms. `including_sleep`
//! is only used to notice that a sleep happened so cut-off readings can be
//! tried again.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

/// Longest single wait slice on Windows, where a wait cut short by waking is
/// resumed correctly. macOS stalls are already excluded from its clock, so it
/// can wait the full remaining time in one call.
#[cfg(windows)]
pub(crate) const WAIT_SLICE: Duration = Duration::from_millis(25);
const MIN_SLEEP_GAP: Duration = Duration::from_millis(250);

pub trait Clock: Send + Sync {
    /// Returns `(awake time, time including sleep)`.
    fn sample(&self) -> (Duration, Duration);

    fn now(&self) -> Duration {
        self.sample().0
    }
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn sample(&self) -> (Duration, Duration) {
        platform::sample()
    }
}

pub fn system() -> Arc<dyn Clock> {
    Arc::new(SystemClock)
}

#[cfg(target_os = "macos")]
mod platform {
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    #[repr(C)]
    struct Timespec {
        tv_sec: i64,
        tv_nsec: i64,
    }

    unsafe extern "C" {
        fn clock_gettime(clock_id: i32, tp: *mut Timespec) -> i32;
    }

    // Darwin CLOCK_MONOTONIC keeps counting while the computer sleeps.
    const CLOCK_MONOTONIC: i32 = 6;

    pub(super) fn sample() -> (Duration, Duration) {
        static START: OnceLock<Instant> = OnceLock::new();
        let awake = START.get_or_init(Instant::now).elapsed();
        let mut ts = Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        let total = if unsafe { clock_gettime(CLOCK_MONOTONIC, &mut ts) } == 0 && ts.tv_sec >= 0 {
            Duration::from_secs(ts.tv_sec as u64)
                + Duration::from_nanos(ts.tv_nsec.clamp(0, 999_999_999) as u64)
        } else {
            awake
        };
        (awake, total)
    }
}

#[cfg(windows)]
mod platform {
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};
    use windows::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTimePrecise;

    pub(super) fn sample() -> (Duration, Duration) {
        let ticks = unsafe { QueryUnbiasedInterruptTimePrecise() };
        let awake = Duration::from_nanos(ticks.saturating_mul(100));
        static START: OnceLock<Instant> = OnceLock::new();
        let total = START.get_or_init(Instant::now).elapsed();
        (awake, total)
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod platform {
    use std::sync::OnceLock;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    pub(super) fn sample() -> (Duration, Duration) {
        static START: OnceLock<Instant> = OnceLock::new();
        let awake = START.get_or_init(Instant::now).elapsed();
        let total = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::ZERO);
        (awake, total)
    }
}

/// Waits for a message until `timeout` of awake time has passed.
pub(crate) fn wait_for<T>(
    receiver: &Receiver<T>,
    clock: &dyn Clock,
    timeout: Duration,
) -> Result<T, WaitError> {
    let deadline = clock.now().saturating_add(timeout);
    loop {
        let now = clock.now();
        if now >= deadline {
            return Err(WaitError::Timeout);
        }
        let remaining = deadline.saturating_sub(now);
        #[cfg(windows)]
        let wait = remaining.min(WAIT_SLICE);
        #[cfg(not(windows))]
        let wait = remaining;
        match receiver.recv_timeout(wait) {
            Ok(value) => return Ok(value),
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Err(WaitError::Disconnected),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WaitError {
    Timeout,
    Disconnected,
}

/// Sleep time that passed between two clock samples, ignoring ordinary awake
/// time between them.
pub(crate) fn sleep_between(before: (Duration, Duration), after: (Duration, Duration)) -> Duration {
    let awake = after.0.saturating_sub(before.0);
    let total = after.1.saturating_sub(before.1);
    total.saturating_sub(awake)
}

pub(crate) fn woke_from_sleep(before: (Duration, Duration), after: (Duration, Duration)) -> bool {
    sleep_between(before, after) >= MIN_SLEEP_GAP
}

#[cfg(debug_assertions)]
#[derive(Debug)]
pub struct FakeClock {
    inner: std::sync::Mutex<(Duration, Duration)>,
    samples: std::sync::atomic::AtomicUsize,
}

#[cfg(debug_assertions)]
impl FakeClock {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: std::sync::Mutex::new((Duration::ZERO, Duration::ZERO)),
            samples: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    pub fn advance_awake(&self, amount: Duration) {
        let mut state = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.0 = state.0.saturating_add(amount);
    }

    pub fn advance_asleep(&self, amount: Duration) {
        let mut state = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.1 = state.1.saturating_add(amount);
    }

    pub fn samples(&self) -> usize {
        self.samples.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[cfg(debug_assertions)]
impl Clock for FakeClock {
    fn sample(&self) -> (Duration, Duration) {
        self.samples
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let state = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (state.0, state.0.saturating_add(state.1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::thread;

    #[test]
    fn waiting_does_not_time_out_while_only_sleep_time_passes() {
        let clock = FakeClock::new();
        let (_sender, receiver) = mpsc::channel::<()>();
        let wait_clock = Arc::clone(&clock);
        let handle = thread::spawn(move || {
            wait_for(&receiver, wait_clock.as_ref(), Duration::from_millis(100))
        });
        thread::sleep(Duration::from_millis(30));
        clock.advance_asleep(Duration::from_secs(3600));
        thread::sleep(Duration::from_millis(80));
        assert!(
            !handle.is_finished(),
            "sleep time must not count against the limit"
        );
        clock.advance_awake(Duration::from_millis(101));
        assert_eq!(handle.join().expect("wait thread"), Err(WaitError::Timeout));
    }

    #[test]
    fn waiting_times_out_when_awake_time_passes() {
        let clock = FakeClock::new();
        let (_sender, receiver) = mpsc::channel::<()>();
        let wait_clock = Arc::clone(&clock);
        let handle = thread::spawn(move || {
            wait_for(&receiver, wait_clock.as_ref(), Duration::from_millis(100))
        });
        thread::sleep(Duration::from_millis(30));
        clock.advance_awake(Duration::from_millis(101));
        assert_eq!(handle.join().expect("wait thread"), Err(WaitError::Timeout));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn waiting_on_mac_does_not_wake_in_short_slices() {
        let clock = FakeClock::new();
        let (_sender, receiver) = mpsc::channel::<()>();
        let wait_clock = Arc::clone(&clock);
        let started = std::time::Instant::now();
        let handle = thread::spawn(move || {
            wait_for(&receiver, wait_clock.as_ref(), Duration::from_millis(120))
        });
        thread::sleep(Duration::from_millis(60));
        clock.advance_awake(Duration::from_millis(121));
        assert_eq!(handle.join().expect("wait thread"), Err(WaitError::Timeout));
        // The fake clock stands still until it is advanced, so a slow computer
        // that oversleeps the pause above earns one more full wait each 120 ms.
        let full_waits = started.elapsed().as_millis() / 120;
        assert!(
            clock.samples() as u128 <= 3 + full_waits,
            "{full_waits} full 120 ms waits sampled the clock {} times",
            clock.samples()
        );
    }

    #[test]
    fn notices_sleep_but_not_ordinary_waiting() {
        let before = (Duration::from_secs(10), Duration::from_secs(100));
        assert!(!woke_from_sleep(
            before,
            (Duration::from_secs(11), Duration::from_secs(101))
        ));
        assert!(woke_from_sleep(
            before,
            (Duration::from_secs(10), Duration::from_secs(3700))
        ));
    }
}
