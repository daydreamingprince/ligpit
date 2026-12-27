//! The per-folder reminder timer, the shared notifier system and the clock it
//! sleeps on. The engine is driven directly by fake clocks in tests; the
//! production timer thread only waits on a signal or the next due moment.

use crate::reminder_settings::{load_settings, ReminderPermission, ReminderSettingsData};
use crate::reminders::{tick_shared, Notice, Notifier, Reminders};
use chrono::{DateTime, FixedOffset, Local};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

/// The timer never sleeps more than an hour without checking the clock again,
/// so a computer sleep or a changed clock is noticed soon after waking.
pub const MAX_WAIT_SLICE: Duration = Duration::from_secs(60 * 60);
/// A notifier refused by the system is tried again after this wait.
pub const NOTICE_RETRY_DELAY: Duration = Duration::from_secs(15 * 60);
/// While a renamed paper is being searched for, check again soon without spinning.
pub const SEARCH_RETRY_DELAY: Duration = Duration::from_secs(5);

static ACTIVE_TIMERS: AtomicUsize = AtomicUsize::new(0);

pub trait PermissionAsker: Send + Sync {
    fn request_permission(&self) -> ReminderPermission;
}

/// The one notifier and permission state shared by commands and timers.
pub struct ReminderNotificationSystem {
    notifier: Mutex<Box<dyn Notifier + Send>>,
    permission: Mutex<ReminderPermission>,
    asker: Box<dyn PermissionAsker>,
}

impl ReminderNotificationSystem {
    pub fn new(notifier: Box<dyn Notifier + Send>, asker: Box<dyn PermissionAsker>) -> Arc<Self> {
        Arc::new(Self {
            notifier: Mutex::new(notifier),
            permission: Mutex::new(ReminderPermission::Prompt),
            asker,
        })
    }

    pub fn permission(&self) -> ReminderPermission {
        *self
            .permission
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn request_permission(&self) -> ReminderPermission {
        let answer = self.asker.request_permission();
        *self
            .permission
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = answer;
        answer
    }

    pub fn notify(&self, notice: &Notice) -> bool {
        self.notifier
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .notify(notice)
    }
}

#[derive(Debug)]
struct SignalState {
    generation: u64,
}

pub struct TimerSignal {
    stopped: AtomicBool,
    state: Mutex<SignalState>,
    cv: Condvar,
}

impl TimerSignal {
    fn new() -> Self {
        Self {
            stopped: AtomicBool::new(false),
            state: Mutex::new(SignalState { generation: 0 }),
            cv: Condvar::new(),
        }
    }

    pub fn generation(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .generation
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    fn stopped_flag(&self) -> &AtomicBool {
        &self.stopped
    }

    pub fn wake(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.generation = state.generation.wrapping_add(1);
        self.cv.notify_all();
    }

    fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.wake();
    }

    pub fn wait(&self, observed: u64, timeout: Option<Duration>) -> u64 {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        loop {
            if self.is_stopped() || state.generation != observed {
                return state.generation;
            }
            match timeout {
                Some(duration) => {
                    let (next, _) = self
                        .cv
                        .wait_timeout(state, duration)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    state = next;
                    if self.is_stopped() || state.generation != observed {
                        return state.generation;
                    }
                    return state.generation;
                }
                None => {
                    state = self
                        .cv
                        .wait(state)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
            }
        }
    }
}

pub trait TimerClock: Send + Sync {
    fn now(&self) -> DateTime<FixedOffset>;
    fn attach(&self, _signal: &Arc<TimerSignal>) {}
    fn wait(&self, signal: &TimerSignal, observed: u64, timeout: Option<Duration>) -> u64 {
        signal.wait(observed, timeout)
    }
}

/// The longest single sleep before the wall clock is looked at again. A wait
/// does not count the time the computer is asleep, so one long wait would run
/// on after waking.
const WALL_CHECK_SLICE: Duration = Duration::from_secs(30);

/// Waits for a wake-up, or until `timeout` has passed on the wall clock.
fn wait_by_wall_clock(
    signal: &TimerSignal,
    observed: u64,
    timeout: Duration,
    slice: Duration,
    wall: impl Fn() -> SystemTime,
) -> u64 {
    let started = wall();
    loop {
        // A clock turned back also ends the wait, so the moment is worked out
        // again from the new time.
        let Ok(passed) = wall().duration_since(started) else {
            return signal.generation();
        };
        let left = timeout.saturating_sub(passed);
        if left.is_zero() {
            return signal.generation();
        }
        let generation = signal.wait(observed, Some(left.min(slice)));
        if signal.is_stopped() || generation != observed {
            return generation;
        }
    }
}

pub struct SystemTimerClock;

impl TimerClock for SystemTimerClock {
    fn now(&self) -> DateTime<FixedOffset> {
        Local::now().fixed_offset()
    }

    fn wait(&self, signal: &TimerSignal, observed: u64, timeout: Option<Duration>) -> u64 {
        match timeout {
            Some(timeout) => {
                wait_by_wall_clock(signal, observed, timeout, WALL_CHECK_SLICE, SystemTime::now)
            }
            None => signal.wait(observed, None),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimerStep {
    pub wait: Option<Duration>,
    pub notices: usize,
    pub reminders: usize,
}

pub struct TimerEngine {
    vault: PathBuf,
    app_data: PathBuf,
    reminders: Arc<Mutex<Reminders>>,
    system: Arc<ReminderNotificationSystem>,
}

impl TimerEngine {
    pub fn new(
        vault: PathBuf,
        app_data: PathBuf,
        reminders: Arc<Mutex<Reminders>>,
        system: Arc<ReminderNotificationSystem>,
    ) -> Self {
        Self {
            vault,
            app_data,
            reminders,
            system,
        }
    }

    pub fn vault(&self) -> &std::path::Path {
        &self.vault
    }

    pub fn step(&mut self, now: DateTime<FixedOffset>) -> TimerStep {
        self.step_cancellable(now, None)
    }

    pub fn step_cancellable(
        &mut self,
        now: DateTime<FixedOffset>,
        cancel: Option<&AtomicBool>,
    ) -> TimerStep {
        let settings: ReminderSettingsData = load_settings(&self.app_data).settings;
        if !settings.notices {
            return TimerStep {
                wait: None,
                notices: 0,
                reminders: 0,
            };
        }
        if self.system.permission() == ReminderPermission::Denied {
            return TimerStep {
                wait: None,
                notices: 0,
                reminders: 0,
            };
        }
        let cancelled = || cancel.is_some_and(|flag| flag.load(Ordering::SeqCst));
        if cancelled() {
            return TimerStep {
                wait: None,
                notices: 0,
                reminders: 0,
            };
        }
        {
            let mut guard = self
                .reminders
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Err(_error) = guard.ensure_notices_started(now) {
                return TimerStep {
                    wait: Some(NOTICE_RETRY_DELAY),
                    notices: 0,
                    reminders: 0,
                };
            }
        }
        if cancelled() {
            return TimerStep {
                wait: None,
                notices: 0,
                reminders: 0,
            };
        }
        let report = match tick_shared(&self.reminders, now, cancel, |notice| {
            self.system.notify(notice)
        }) {
            Ok(report) => report,
            Err(_) => {
                return TimerStep {
                    wait: Some(NOTICE_RETRY_DELAY),
                    notices: 0,
                    reminders: 0,
                }
            }
        };
        if cancelled() {
            return TimerStep {
                wait: None,
                notices: report.notices,
                reminders: report.reminders,
            };
        }
        let (next, search_wait, folder_away_with_reminders) = {
            let mut guard = self
                .reminders
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let next = guard.next_due_moment(now, &settings.times);
            let folder_away = matches!(&next, Ok(None)) && !self.vault.is_dir();
            (next, guard.search_retry_wait(), folder_away)
        };
        let wait = match next {
            Ok(Some(moment)) => {
                if moment <= now {
                    Some(NOTICE_RETRY_DELAY)
                } else {
                    let remaining = moment
                        .signed_duration_since(now)
                        .to_std()
                        .unwrap_or(Duration::ZERO);
                    Some(remaining.min(MAX_WAIT_SLICE))
                }
            }
            Ok(None) if folder_away_with_reminders => Some(MAX_WAIT_SLICE),
            Ok(None) if search_wait.is_some() => search_wait,
            Ok(None) => None,
            Err(_) => Some(NOTICE_RETRY_DELAY),
        };
        TimerStep {
            wait,
            notices: report.notices,
            reminders: report.reminders,
        }
    }
}

pub struct ReminderTimer {
    signal: Arc<TimerSignal>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

struct ActiveGuard;

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        ACTIVE_TIMERS.fetch_sub(1, Ordering::SeqCst);
    }
}

impl ReminderTimer {
    pub fn spawn(engine: TimerEngine, clock: Arc<dyn TimerClock>) -> Self {
        let signal = Arc::new(TimerSignal::new());
        clock.attach(&signal);
        let thread_signal = Arc::clone(&signal);
        ACTIVE_TIMERS.fetch_add(1, Ordering::SeqCst);
        let handle = thread::Builder::new()
            .name("ligpit-reminder-timer".to_string())
            .spawn(move || {
                let _guard = ActiveGuard;
                let mut engine = engine;
                let mut seen = thread_signal.generation();
                loop {
                    if thread_signal.is_stopped() {
                        break;
                    }
                    let now = clock.now();
                    let outcome = engine.step_cancellable(now, Some(thread_signal.stopped_flag()));
                    if thread_signal.is_stopped() {
                        break;
                    }
                    seen = clock.wait(&thread_signal, seen, outcome.wait);
                }
            })
            .expect("reminder timer thread should start");
        Self {
            signal,
            handle: Mutex::new(Some(handle)),
        }
    }

    pub fn wake(&self) {
        self.signal.wake();
    }

    pub fn stop(&self) {
        self.signal.stop();
        let handle = self
            .handle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(handle) = handle {
            let deadline = Instant::now() + Duration::from_millis(500);
            while !handle.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
            // A notice blocked inside the operating system's notifier is left
            // to finish on its own; it sees the stop flag and exits at once.
        }
    }

    pub fn active_timers() -> usize {
        ACTIVE_TIMERS.load(Ordering::SeqCst)
    }
}

impl Drop for ReminderTimer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(debug_assertions)]
pub mod testing {
    use super::{TimerClock, TimerSignal};
    use chrono::{DateTime, FixedOffset};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, Weak};
    use std::time::Duration;

    pub struct FakeTimerClock {
        now: Mutex<DateTime<FixedOffset>>,
        signal: Mutex<Option<Weak<TimerSignal>>>,
        waits: AtomicUsize,
    }

    impl FakeTimerClock {
        pub fn new(now: DateTime<FixedOffset>) -> Arc<Self> {
            Arc::new(Self {
                now: Mutex::new(now),
                signal: Mutex::new(None),
                waits: AtomicUsize::new(0),
            })
        }

        pub fn set_now(&self, now: DateTime<FixedOffset>) {
            *self
                .now
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = now;
            let signal = self
                .signal
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .as_ref()
                .and_then(Weak::upgrade);
            if let Some(signal) = signal {
                signal.wake();
            }
        }

        pub fn waits(&self) -> usize {
            self.waits.load(Ordering::SeqCst)
        }
    }

    impl TimerClock for FakeTimerClock {
        fn now(&self) -> DateTime<FixedOffset> {
            *self
                .now
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        }

        fn attach(&self, signal: &Arc<TimerSignal>) {
            *self
                .signal
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Arc::downgrade(signal));
        }

        fn wait(&self, signal: &TimerSignal, observed: u64, timeout: Option<Duration>) -> u64 {
            self.waits.fetch_add(1, Ordering::SeqCst);
            // Real time timeout is only a hang guard in tests; the test moves
            // the fake clock to wake the timer.
            let guard = timeout.map(|_| Duration::from_millis(50));
            let deadline = std::time::Instant::now() + Duration::from_secs(60);
            let mut generation = signal.wait(observed, guard);
            while generation == observed
                && !signal.is_stopped()
                && std::time::Instant::now() < deadline
            {
                generation = signal.wait(generation, guard);
            }
            generation
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn a_wait_ends_soon_after_a_sleep_carried_the_wall_clock_past_it() {
        let (sender, receiver) = mpsc::channel();
        let signal = Arc::new(TimerSignal::new());
        let thread_signal = Arc::clone(&signal);
        thread::spawn(move || {
            let start = SystemTime::now();
            let reads = AtomicUsize::new(0);
            // The computer slept for two hours during the first slice.
            let wall = || {
                if reads.fetch_add(1, Ordering::SeqCst) < 2 {
                    start
                } else {
                    start + Duration::from_secs(7200)
                }
            };
            let hour = Duration::from_secs(3600);
            wait_by_wall_clock(&thread_signal, 0, hour, Duration::from_millis(50), wall);
            let _ = sender.send(());
        });
        let ended = receiver.recv_timeout(Duration::from_secs(90));
        signal.stop();
        assert!(ended.is_ok(), "the hour was still being slept out");
    }
}
