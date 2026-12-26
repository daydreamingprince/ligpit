//! Reminder settings, lead times, per-computer marks and the notice timer.
//! All fixtures are invented and every clock and notifier here is a fake.

mod common;

use chrono::{DateTime, FixedOffset, NaiveDate, TimeZone};
use common::{read_file, temp_dir, write_file, WAIT_TIMEOUT};
use image::DynamicImage;
use ligpit_lib::commands::{AppState, FileEdits};
use ligpit_lib::fsops;
use ligpit_lib::metadata;
use ligpit_lib::ocr::{OcrEngine, OcrError, OcrOutput};
use ligpit_lib::reminder_settings::{
    load_settings, subtract_months, Lead, ReminderPermission, ReminderTimes,
};
use ligpit_lib::reminder_timer::testing::FakeTimerClock;
use ligpit_lib::reminder_timer::{
    PermissionAsker, ReminderNotificationSystem, ReminderTimer, TimerClock, TimerEngine,
    MAX_WAIT_SLICE,
};
use ligpit_lib::reminders::{Notice, Notifier, Reminders, TickReport};
use ligpit_lib::vault;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct QuietEngine;

impl OcrEngine for QuietEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        Err(OcrError::Engine)
    }
}

fn local(
    offset_hours: i32,
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
) -> DateTime<FixedOffset> {
    let offset = FixedOffset::east_opt(offset_hours * 3600).expect("offset");
    offset
        .with_ymd_and_hms(year, month, day, hour, minute, 0)
        .single()
        .expect("local time")
}

fn date(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).expect("date")
}

fn date_text(date: NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

struct NotifierPause {
    started: Mutex<bool>,
    cv: Condvar,
    released: Mutex<bool>,
    release_cv: Condvar,
}

impl NotifierPause {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            started: Mutex::new(false),
            cv: Condvar::new(),
            released: Mutex::new(false),
            release_cv: Condvar::new(),
        })
    }

    fn wait_started(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut started = self.started.lock().unwrap_or_else(|p| p.into_inner());
        while !*started {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let (next, _) = self
                .cv
                .wait_timeout(started, remaining)
                .unwrap_or_else(|p| p.into_inner());
            started = next;
        }
        true
    }

    fn release(&self) {
        *self.released.lock().unwrap_or_else(|p| p.into_inner()) = true;
        self.release_cv.notify_all();
    }

    fn wait_release(&self) {
        let mut released = self.released.lock().unwrap_or_else(|p| p.into_inner());
        while !*released {
            released = self
                .release_cv
                .wait(released)
                .unwrap_or_else(|p| p.into_inner());
        }
    }
}

type NoticeCallback = Arc<dyn Fn(&Notice) + Send + Sync>;

struct SharedNotifier {
    notices: Arc<Mutex<Vec<Notice>>>,
    allow: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
    pause: Option<Arc<NotifierPause>>,
    callback: Option<NoticeCallback>,
}

impl Notifier for SharedNotifier {
    fn notify(&mut self, notice: &Notice) -> bool {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(pause) = &self.pause {
            *pause.started.lock().unwrap_or_else(|p| p.into_inner()) = true;
            pause.cv.notify_all();
            pause.wait_release();
        }
        if let Some(callback) = &self.callback {
            callback(notice);
        }
        if self.allow.load(Ordering::SeqCst) {
            self.notices
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(notice.clone());
            true
        } else {
            false
        }
    }
}

fn recorded(notices: &Arc<Mutex<Vec<Notice>>>) -> Vec<Notice> {
    notices.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

fn recording_notifier() -> (SharedNotifier, Arc<Mutex<Vec<Notice>>>, Arc<AtomicUsize>) {
    let notices = Arc::new(Mutex::new(Vec::new()));
    let calls = Arc::new(AtomicUsize::new(0));
    let notifier = SharedNotifier {
        notices: Arc::clone(&notices),
        allow: Arc::new(AtomicBool::new(true)),
        calls: Arc::clone(&calls),
        pause: None,
        callback: None,
    };
    (notifier, notices, calls)
}

struct TestAsker {
    answer: Mutex<ReminderPermission>,
    calls: Arc<AtomicUsize>,
}

impl TestAsker {
    fn new(answer: ReminderPermission, calls: Arc<AtomicUsize>) -> Self {
        Self {
            answer: Mutex::new(answer),
            calls,
        }
    }
}

impl PermissionAsker for TestAsker {
    fn request_permission(&self) -> ReminderPermission {
        self.calls.fetch_add(1, Ordering::SeqCst);
        *self.answer.lock().unwrap_or_else(|p| p.into_inner())
    }
}

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    app_data: PathBuf,
    state: Arc<AppState>,
    clock: Arc<FakeTimerClock>,
    calls: Arc<AtomicUsize>,
    permission_calls: Arc<AtomicUsize>,
    notices: Arc<Mutex<Vec<Notice>>>,
}

fn new_fixture(prefix: &str) -> Fixture {
    new_fixture_at(
        prefix,
        local(0, 2026, 3, 14, 8, 0),
        ReminderPermission::Granted,
    )
}

fn new_fixture_at(
    prefix: &str,
    now: DateTime<FixedOffset>,
    permission: ReminderPermission,
) -> Fixture {
    let temp = temp_dir(prefix);
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    let clock = FakeTimerClock::new(now);
    let calls = Arc::new(AtomicUsize::new(0));
    let allow = Arc::new(AtomicBool::new(true));
    let notices = Arc::new(Mutex::new(Vec::new()));
    let permission_calls = Arc::new(AtomicUsize::new(0));
    let notifier = SharedNotifier {
        notices: Arc::clone(&notices),
        allow: Arc::clone(&allow),
        calls: Arc::clone(&calls),
        pause: None,
        callback: None,
    };
    let asker = TestAsker::new(permission, Arc::clone(&permission_calls));
    let system = ReminderNotificationSystem::new(Box::new(notifier), Box::new(asker));
    let state = Arc::new(AppState::new_with_reminder_runtime(
        &app_data,
        Arc::new(QuietEngine),
        system,
        clock.clone() as Arc<dyn TimerClock>,
    ));
    state.vault_choose(&root).expect("vault chosen");
    Fixture {
        _temp: temp,
        root,
        app_data,
        state,
        clock,
        calls,
        permission_calls,
        notices,
    }
}

fn seed_paper(root: &Path, rel: &str, bytes: &[u8]) -> String {
    let path = root.join(rel);
    write_file(&path, bytes);
    let sha = fsops::sha256_file(&path).expect("hash");
    let mut record = metadata::Metadata::new(&sha, rel);
    record.state = "none".to_string();
    metadata::write_metadata(root, &record).expect("metadata");
    sha
}

fn set_reminder(state: &AppState, sha: &str, due: NaiveDate) {
    state
        .set_reminder(sha, date_text(due), None)
        .expect("set reminder");
}

fn ledger_json(app_data: &Path) -> serde_json::Value {
    let path = app_data.join("reminders-notices.json");
    serde_json::from_slice(&fs::read(&path).expect("ledger read")).expect("ledger json")
}

fn ledger_announced(app_data: &Path) -> serde_json::Map<String, serde_json::Value> {
    let value = ledger_json(app_data);
    let folders = value["folders"].as_object().expect("folders");
    let folder = folders.values().next().expect("folder entry");
    folder["announced"].as_object().cloned().unwrap_or_default()
}

fn wait_for<F: Fn() -> bool>(label: &str, condition: F) {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    while Instant::now() < deadline {
        if condition() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {label}");
}

fn open_book(vault: &Path, app_data: &Path) -> Reminders {
    Reminders::with_app_data(vault, app_data)
}

fn standalone_book(prefix: &str) -> (tempfile::TempDir, PathBuf, PathBuf, Reminders) {
    let temp = temp_dir(prefix);
    let vault = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    fs::create_dir_all(vault.join(".ligpit/metadata")).expect("metadata dir");
    fs::create_dir_all(vault.join("Bills/2026")).expect("bills dir");
    fs::create_dir_all(vault.join("IDs/2026")).expect("ids dir");
    fs::create_dir_all(vault.join("Warranties/2026")).expect("warranties dir");
    fs::create_dir_all(vault.join("Medical/2026")).expect("medical dir");
    fs::create_dir_all(vault.join("Important/2026")).expect("important dir");
    fs::create_dir_all(&app_data).expect("app data");
    let book = open_book(&vault, &app_data);
    (temp, vault, app_data, book)
}

fn add_paper(vault: &Path, rel: &str, bytes: &[u8], item: Option<&str>) -> String {
    if let Some(parent) = vault.join(rel).parent() {
        fs::create_dir_all(parent).expect("paper dir");
    }
    write_file(&vault.join(rel), bytes);
    let sha = fsops::sha256_file(&vault.join(rel)).expect("hash");
    let mut record = metadata::Metadata::new(&sha, rel);
    record.state = "none".to_string();
    record.item = item.map(str::to_string);
    metadata::write_metadata(vault, &record).expect("metadata");
    sha
}

#[test]
fn settings_defaults_are_off_with_the_proposed_times_and_a_separate_file() {
    let _guard = test_lock();
    let fixture = new_fixture("ligpit-notices-defaults");
    write_file(
        &fixture.app_data.join("settings.json"),
        br#"{"vaultPath":null,"mute":false,"text_size":100,"unknown":42}"#,
    );
    let settings = fixture.state.get_reminder_settings().expect("settings");
    assert!(!settings.notices);
    assert_eq!(settings.permission, ReminderPermission::Prompt);
    assert_eq!(settings.times, ReminderTimes::default());
    assert_eq!(settings.times.bills, vec![Lead::Days(3), Lead::Days(0)]);
    assert_eq!(settings.times.warranties, vec![Lead::Days(30)]);
    assert_eq!(settings.times.ids, vec![Lead::Days(90)]);
    assert_eq!(settings.times.passports, vec![Lead::Months(6)]);
    assert_eq!(settings.times.medical, vec![Lead::Days(7)]);
    assert_eq!(settings.times.important, vec![Lead::Days(7)]);
    assert!(!load_settings(&fixture.app_data).settings.notices);
    assert!(
        !fixture.app_data.join("reminder-settings.json").exists(),
        "reading defaults must not create the reminder settings file"
    );
    assert_eq!(
        read_file(&fixture.app_data.join("settings.json")),
        br#"{"vaultPath":null,"mute":false,"text_size":100,"unknown":42}"#
    );
}

#[test]
fn damaged_or_newer_reminder_settings_are_left_alone_and_notices_stay_off() {
    let _guard = test_lock();
    for (name, bytes) in [
        ("damaged", b"{ not json".as_slice()),
        (
            "newer",
            br#"{"version": 2, "notices": true, "times": {}}"#.as_slice(),
        ),
    ] {
        let fixture = new_fixture(&format!("ligpit-notices-{name}"));
        let path = fixture.app_data.join("reminder-settings.json");
        fs::write(&path, bytes).expect("write settings");
        let settings = fixture.state.get_reminder_settings().expect("settings");
        assert!(!settings.notices, "{name}");
        assert_eq!(settings.times, ReminderTimes::default(), "{name}");
        assert_eq!(read_file(&path), bytes, "{name} must stay untouched");
        assert!(
            fixture.state.set_reminder_notices(true).is_err(),
            "{name} must not be overwritten"
        );
        assert_eq!(
            read_file(&path),
            bytes,
            "{name} must stay untouched after set"
        );
    }
}

#[test]
fn settings_commands_save_notices_and_one_kind_and_ask_permission_only_on_request() {
    let _guard = test_lock();
    let fixture = new_fixture("ligpit-notices-save");
    let settings = fixture
        .state
        .set_reminder_times("warranties", vec![Lead::Days(7)])
        .expect("set times");
    assert_eq!(settings.times.warranties, vec![Lead::Days(7)]);
    assert!(!settings.notices);
    assert_eq!(fixture.permission_calls.load(Ordering::SeqCst), 0);
    let settings = fixture
        .state
        .set_reminder_notices(true)
        .expect("set notices");
    assert!(settings.notices);
    assert_eq!(fixture.permission_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        fixture
            .state
            .get_reminder_settings()
            .expect("get")
            .permission,
        ReminderPermission::Prompt
    );
    assert_eq!(fixture.permission_calls.load(Ordering::SeqCst), 0);
    let permission = fixture
        .state
        .request_notification_permission()
        .expect("request");
    assert_eq!(permission, ReminderPermission::Granted);
    assert_eq!(fixture.permission_calls.load(Ordering::SeqCst), 1);
    assert!(fixture
        .state
        .set_reminder_times("unknown", vec![Lead::Days(1)])
        .is_err());
    assert!(fixture
        .state
        .set_reminder_times("bills", vec![Lead::Days(1), Lead::Days(1)])
        .is_err());
    assert!(fixture
        .state
        .set_reminder_times("bills", vec![Lead::Months(0)])
        .is_err());
    let saved: serde_json::Value =
        serde_json::from_slice(&read_file(&fixture.app_data.join("reminder-settings.json")))
            .expect("settings json");
    assert_eq!(saved["version"], 1);
    assert_eq!(saved["notices"], true);
    assert_eq!(
        saved["times"]["warranties"],
        serde_json::json!([{"days":7}])
    );
    if fixture.app_data.join("settings.json").exists() {
        let value: serde_json::Value =
            serde_json::from_slice(&read_file(&fixture.app_data.join("settings.json")))
                .expect("settings json");
        let object = value.as_object().expect("settings object");
        assert!(!object.contains_key("notices"));
        assert!(!object.contains_key("times"));
        assert!(!object.contains_key("reminderSettings"));
    }
}

#[test]
fn calendar_month_leads_use_the_last_day_when_the_day_is_missing() {
    assert_eq!(subtract_months(date(2026, 8, 31), 6), date(2026, 2, 28));
    assert_eq!(subtract_months(date(2028, 8, 31), 6), date(2028, 2, 29));
    assert_eq!(subtract_months(date(2026, 3, 31), 1), date(2026, 2, 28));
    assert_eq!(subtract_months(date(2026, 1, 15), 6), date(2025, 7, 15));
}

#[test]
fn passport_is_told_from_other_ids_by_item_text_and_uses_six_months() {
    let _guard = test_lock();
    let (_temp, vault, app_data, mut book) = standalone_book("ligpit-notices-passport");
    let passport = add_paper(
        &vault,
        "IDs/2026/passport-scan.pdf",
        b"invented passport paper",
        Some("Passport renewal"),
    );
    let licence = add_paper(
        &vault,
        "IDs/2026/licence-scan.pdf",
        b"invented licence paper",
        Some("Driver licence"),
    );
    book.set_reminder(&passport, date(2026, 9, 1), None)
        .expect("passport reminder");
    book.set_reminder(&licence, date(2026, 9, 1), None)
        .expect("id reminder");
    let mut notifier = recording_notifier().0;
    // A passport due 1 Sep is wanted six months earlier, 1 Mar, not 90 days earlier.
    let early = book
        .tick(local(0, 2026, 3, 1, 9, 0), &mut notifier)
        .expect("passport early tick");
    assert_eq!(early.notices, 1);
    let got = recorded(&notifier.notices);
    assert_eq!(got.len(), 1);
    assert!(got[0].body.contains("Passport renewal"));
    // The licence is not due its 90-day lead until 3 Jun.
    let licence_tick = book
        .tick(local(0, 2026, 6, 3, 9, 0), &mut notifier)
        .expect("id tick");
    assert_eq!(licence_tick.notices, 1);
    let got = recorded(&notifier.notices);
    assert_eq!(got.len(), 2);
    assert!(got[1].body.contains("Driver licence"));
    // Repeating the passport day does not repeat the passport notice.
    let repeat = book
        .tick(local(0, 2026, 6, 3, 9, 5), &mut notifier)
        .expect("repeat tick");
    assert_eq!(repeat.notices, 0);
    let _ = app_data;
}

#[test]
fn default_leads_fire_at_the_right_day_and_not_before() {
    let _guard = test_lock();
    let (_temp, vault, app_data, mut book) = standalone_book("ligpit-notices-leads");
    let bill = add_paper(
        &vault,
        "Bills/2026/power.pdf",
        b"invented power bill",
        Some("Power bill"),
    );
    let warranty = add_paper(
        &vault,
        "Warranties/2026/pump.pdf",
        b"invented pump warranty",
        Some("Pump warranty"),
    );
    let medical = add_paper(
        &vault,
        "Medical/2026/check.pdf",
        b"invented medical paper",
        Some("Check-up"),
    );
    book.set_reminder(&bill, date(2026, 3, 14), None)
        .expect("bill");
    book.set_reminder(&warranty, date(2026, 4, 30), None)
        .expect("warranty");
    book.set_reminder(&medical, date(2026, 4, 30), None)
        .expect("medical");
    let mut notifier = recording_notifier().0;

    // Bills: 3 days before, then on the day. Warranty: 30 days before.
    let report = book
        .tick(local(0, 2026, 3, 11, 8, 59), &mut notifier)
        .expect("before bill lead");
    assert_eq!(report.notices, 0);
    let report = book
        .tick(local(0, 2026, 3, 11, 9, 0), &mut notifier)
        .expect("bill lead");
    assert_eq!(report.notices, 1);
    assert!(recorded(&notifier.notices)[0].body.contains("14 Mar"));
    let report = book
        .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("bill due day");
    assert_eq!(report.notices, 1);
    // Warranty 30 days before 30 Apr is 31 Mar.
    let report = book
        .tick(local(0, 2026, 3, 31, 9, 0), &mut notifier)
        .expect("warranty lead");
    assert_eq!(report.notices, 1);
    // Medical 7 days before 30 Apr is 23 Apr.
    let report = book
        .tick(local(0, 2026, 4, 23, 9, 0), &mut notifier)
        .expect("medical lead");
    assert_eq!(report.notices, 1);
    let _ = app_data;
}

#[test]
fn six_month_passport_lead_uses_the_last_day_of_a_short_month() {
    let _guard = test_lock();
    let (_temp, vault, app_data, mut book) = standalone_book("ligpit-notices-feb");
    let passport = add_paper(
        &vault,
        "IDs/2026/passport-feb.pdf",
        b"invented february passport",
        Some("Passport"),
    );
    book.set_reminder(&passport, date(2026, 8, 31), None)
        .expect("reminder");
    let mut notifier = recording_notifier().0;
    // Six calendar months before 31 Aug 2026 is 28 Feb 2026.
    let early = book
        .tick(local(0, 2026, 2, 27, 9, 0), &mut notifier)
        .expect("day before");
    assert_eq!(early.notices, 0);
    let report = book
        .tick(local(0, 2026, 2, 28, 9, 0), &mut notifier)
        .expect("last day");
    assert_eq!(report.notices, 1);
    assert_eq!(recorded(&notifier.notices).len(), 1);
    assert!(!lock_bool(app_data.join("reminders-notices.json")));
}

fn lock_bool(path: PathBuf) -> bool {
    fs::read(path).is_err()
}

#[test]
fn marks_carry_the_lead_so_three_days_does_not_silence_the_day_and_old_marks_do_not_repeat() {
    let _guard = test_lock();
    let (_temp, vault, app_data, mut book) = standalone_book("ligpit-notices-marks");
    let bill = add_paper(&vault, "Bills/2026/water.pdf", b"invented water bill", None);
    book.set_reminder(&bill, date(2026, 3, 14), None)
        .expect("reminder");
    let mut notifier = recording_notifier().0;
    assert_eq!(
        book.tick(local(0, 2026, 3, 11, 9, 0), &mut notifier)
            .expect("lead tick")
            .notices,
        1
    );
    // Same lead same day does not repeat.
    assert_eq!(
        book.tick(local(0, 2026, 3, 11, 10, 0), &mut notifier)
            .expect("same day")
            .notices,
        0
    );
    // Restart between the two leads, then the due day gets its own notice.
    let mut restarted = open_book(&vault, &app_data);
    assert_eq!(
        restarted
            .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("due tick")
            .notices,
        1
    );
    let value = ledger_json(&app_data);
    assert_eq!(value["version"], 2);
    let announced = ledger_announced(&app_data);
    let mark = &announced[&bill];
    assert!(
        mark["announced_leads"]
            .as_array()
            .expect("leads")
            .iter()
            .any(|lead| lead["days"] == 3 || lead == "days:3" || lead == "3d")
            || mark["announced_leads"]
                .as_object()
                .map(|o| o.len() == 2)
                .unwrap_or(false)
    );
    // A third restart on the same day does not repeat either lead.
    let mut third = open_book(&vault, &app_data);
    assert_eq!(
        third
            .tick(local(0, 2026, 3, 14, 10, 0), &mut notifier)
            .expect("third")
            .notices,
        0
    );

    // Old version 1 mark without a lead is read safely and never causes a second notice same day.
    let (_temp2, vault2, app_data2, _book2) = standalone_book("ligpit-notices-oldmark");
    let old = add_paper(&vault2, "Bills/2026/old.pdf", b"invented old mark", None);
    let mut old_book = open_book(&vault2, &app_data2);
    old_book
        .set_reminder(&old, date(2026, 3, 14), None)
        .expect("reminder");
    write_file(
        &app_data2.join("reminders-notices.json"),
        serde_json::to_string(&serde_json::json!({
            "version": 1,
            "announced": { old.clone(): {"due_date": "2026-03-14", "due_announced": true} }
        }))
        .expect("json")
        .as_bytes(),
    );
    let mut fresh = open_book(&vault2, &app_data2);
    assert_eq!(
        fresh
            .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("old mark tick")
            .notices,
        0
    );
    let mut fresh_notifier = recording_notifier().0;
    let mut another = open_book(&vault2, &app_data2);
    assert_eq!(
        another
            .tick(local(0, 2026, 3, 14, 10, 0), &mut fresh_notifier)
            .expect("old mark restart tick")
            .notices,
        0
    );
}

#[test]
fn two_computers_with_separate_app_data_each_get_their_own_notice_and_folder_path_is_hashed() {
    let _guard = test_lock();
    let (_temp, vault, app_data, mut book) = standalone_book("ligpit-notices-computers");
    let bill = add_paper(&vault, "Bills/2026/shared.pdf", b"shared vault paper", None);
    book.set_reminder(&bill, date(2026, 3, 14), None)
        .expect("reminder");
    let app_data_two = _temp.path().join("other-app-data");
    fs::create_dir_all(&app_data_two).expect("app data two");
    let mut other_book = open_book(&vault, &app_data_two);
    let mut first = recording_notifier().0;
    let mut second = recording_notifier().0;
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 0), &mut first)
            .expect("first computer")
            .notices,
        1
    );
    assert_eq!(
        other_book
            .tick(local(0, 2026, 3, 14, 9, 0), &mut second)
            .expect("second computer")
            .notices,
        1
    );
    let changed: Vec<String> = fs::read_dir(vault.join(".ligpit"))
        .expect("ligpit dir")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert!(
        !changed
            .iter()
            .any(|name| name.contains("notice") || name.contains("reminder")),
        "notice ledger must not live in the synced vault: {changed:?}"
    );
    for folder in [&app_data, &app_data_two] {
        for entry in fs::read_dir(folder).expect("app data dir") {
            let path = entry.expect("entry").path();
            if path.is_file() {
                let bytes = fs::read(&path).expect("read");
                let text = String::from_utf8_lossy(&bytes);
                assert!(
                    !text.contains(&vault.to_string_lossy().to_string()),
                    "folder path must not be plain text in {}",
                    path.display()
                );
                assert!(
                    !text.contains("ligpit-notices-computers"),
                    "folder name must not be plain text in {}",
                    path.display()
                );
            }
        }
    }
    assert!(app_data.join("reminders-notices.json").exists());
}

#[test]
fn notice_text_contains_only_title_and_date_not_note_amount_qr_or_path() {
    let _guard = test_lock();
    let (_temp, vault, app_data, mut book) = standalone_book("ligpit-notices-text");
    let sha = add_paper(
        &vault,
        "Bills/2026/private-path-SWISH-998877.pdf",
        b"invented notice text paper",
        Some("Water bill"),
    );
    let mut record = metadata::read_metadata(&vault, &sha)
        .expect("read")
        .expect("record");
    record.store = Some("Northlight".to_string());
    record.reminder_note = Some("Pay PHP 1,250.00, ref SWISH-998877".to_string());
    metadata::write_metadata(&vault, &record).expect("metadata");
    book.set_reminder(
        &sha,
        date(2026, 3, 14),
        Some("Pay PHP 1,250.00, ref SWISH-998877"),
    )
    .expect("reminder");
    let mut notifier = recording_notifier().0;
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("tick")
            .notices,
        1
    );
    let got = recorded(&notifier.notices);
    let body = &got[0].body;
    assert!(
        body.contains("Water bill") || body.contains("private-path"),
        "{body}"
    );
    assert!(
        body.contains("due today") || body.contains("14 Mar"),
        "{body}"
    );
    for forbidden in [
        "1,250.00",
        "SWISH-998877",
        "secret-note",
        "Bills/2026",
        "private-path-SWISH-998877.pdf",
    ] {
        assert!(!body.contains(forbidden), "{body} leaked {forbidden}");
    }
    let _ = app_data;
}

#[test]
fn first_turn_on_marks_passed_papers_without_notice_and_they_stay_in_coming_up() {
    let _guard = test_lock();
    let fixture = new_fixture_at(
        "ligpit-notices-backfill",
        local(0, 2026, 3, 10, 8, 0),
        ReminderPermission::Granted,
    );
    let old = seed_paper(&fixture.root, "Bills/2026/old.pdf", b"old invented bill");
    let new = seed_paper(&fixture.root, "Bills/2026/new.pdf", b"new invented bill");
    fixture.state.rebuild_index().expect("rebuild");
    fixture
        .state
        .set_reminder(&old, "2025-01-01", None)
        .expect("old reminder");
    fixture
        .state
        .set_reminder(&new, "2026-03-14", None)
        .expect("new reminder");
    assert_eq!(fixture.permission_calls.load(Ordering::SeqCst), 0);
    let _settings = fixture
        .state
        .set_reminder_notices(true)
        .expect("notices on");
    assert_eq!(fixture.permission_calls.load(Ordering::SeqCst), 0);
    let _permission = fixture
        .state
        .request_notification_permission()
        .expect("permission");
    wait_for("timer settled", || fixture.clock.waits() > 0);
    assert!(
        fixture.calls.load(Ordering::SeqCst) == 0,
        "old papers must be marked without a notice"
    );
    let rows = fixture.state.coming_up("2025-01-01").expect("coming up");
    assert!(rows.iter().any(|row| row.sha256 == old));
    let announced = ledger_announced(&fixture.app_data);
    assert!(announced.contains_key(&old));
    // The new reminder due 14 Mar is not due its 3-days-before lead until 11 Mar.
    fixture.clock.set_now(local(0, 2026, 3, 11, 9, 0));
    wait_for("new paper notice", || {
        fixture.calls.load(Ordering::SeqCst) > 0
    });
    let notices = fixture
        .notices
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    assert!(notices
        .iter()
        .all(|notice| !notice.body.contains("old.pdf")));
    let _ = new;
}

#[test]
fn idle_day_timer_wakes_only_at_the_hour_and_does_nothing_while_notices_are_off() {
    let _guard = test_lock();
    let (_temp, vault, app_data, mut book) = standalone_book("ligpit-notices-idle");
    let bill = add_paper(&vault, "Bills/2026/far.pdf", b"far future bill", None);
    book.set_reminder(&bill, date(2026, 4, 14), None)
        .expect("reminder");
    let system = ReminderNotificationSystem::new(
        Box::new(recording_notifier().0),
        Box::new(TestAsker::new(
            ReminderPermission::Granted,
            Arc::new(AtomicUsize::new(0)),
        )),
    );
    let reminders = Arc::new(Mutex::new(book));
    let mut engine = TimerEngine::new(vault.clone(), app_data.clone(), reminders, system);
    // notices off -> engine waits indefinitely and never notifies even after the due date.
    let step = engine.step(local(0, 2026, 3, 14, 8, 0));
    assert_eq!(step.notices, 0);
    assert!(
        step.wait.is_none(),
        "notices off should not poll: {:?}",
        step.wait
    );
    let step = engine.step(local(0, 2026, 4, 14, 9, 0));
    assert_eq!(step.notices, 0);
    assert!(step.wait.is_none());
    // Turn notices on through the file, then count wakes over one idle day.
    write_file(
        &app_data.join("reminder-settings.json"),
        br#"{"version":1,"notices":true,"times":{"bills":[{"days":3},{"days":0}],"warranties":[{"days":30}],"ids":[{"days":90}],"passports":[{"months":6}],"medical":[{"days":7}],"important":[{"days":7}]}}"#,
    );
    // First step backfills old leads silently at 14 Mar 08:00.
    let mut now = local(0, 2026, 3, 14, 8, 0);
    let step = engine.step(now);
    assert_eq!(step.notices, 0);
    assert!(step.wait.is_some());
    let mut wakes = 0usize;
    let idle_start = now;
    let idle_end = now + chrono::Duration::days(1);
    while now < idle_end {
        let wait = step.wait.expect("notices on with a future lead has a wait");
        wakes += 1;
        now += chrono::Duration::from_std(wait).expect("wait");
        let _ = engine.step(now);
    }
    assert!(
        wakes <= 25,
        "an idle day should wake about hourly, not every second or minute; woke {wakes} times"
    );
    assert!(
        wakes >= 23,
        "the timer should wake at least hourly to notice clock and sleep changes; woke {wakes} times"
    );
    println!("idle-day timer wakes: {wakes}");
    let _ = idle_start;
    let _ = idle_end;
}

#[test]
fn missing_vault_keeps_retrying_hourly_without_notices_and_recovers_when_back() {
    let _guard = test_lock();
    let (_temp, vault, app_data, mut book) = standalone_book("ligpit-notices-missing-vault-timer");
    due_day_only_book(&app_data);
    let bill = add_paper(&vault, "Bills/2026/away.pdf", b"invented away bill", None);
    book.set_reminder(&bill, date(2026, 3, 14), None)
        .expect("reminder");
    let record_before = fs::read(metadata::metadata_path(&vault, &bill)).expect("metadata before");
    let notices = Arc::new(Mutex::new(Vec::new()));
    let calls = Arc::new(AtomicUsize::new(0));
    let system = ReminderNotificationSystem::new(
        Box::new(SharedNotifier {
            notices: Arc::clone(&notices),
            allow: Arc::new(AtomicBool::new(true)),
            calls: Arc::clone(&calls),
            pause: None,
            callback: None,
        }),
        Box::new(TestAsker::new(
            ReminderPermission::Granted,
            Arc::new(AtomicUsize::new(0)),
        )),
    );
    let reminders = Arc::new(Mutex::new(book));
    let mut engine = TimerEngine::new(vault.clone(), app_data.clone(), reminders, system);
    let before = engine.step(local(0, 2026, 3, 14, 8, 0));
    assert_eq!(before.notices, 0);
    assert!(before.wait.is_some());

    let detached = vault.with_file_name("Detached Vault");
    fs::rename(&vault, &detached).expect("unplug vault");
    let step = engine.step(local(0, 2026, 3, 14, 9, 0));
    assert_eq!(step.notices, 0, "a missing folder must not send a notice");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        step.wait,
        Some(MAX_WAIT_SLICE),
        "while the folder is away the timer must keep checking once an hour, not sleep forever or spin"
    );
    let step = engine.step(local(0, 2026, 3, 14, 9, 5));
    assert_eq!(step.notices, 0);
    assert_eq!(step.wait, Some(MAX_WAIT_SLICE));
    assert_eq!(
        fs::read(metadata::metadata_path(&detached, &bill)).expect("metadata while away"),
        record_before,
        "a missing folder must not change or lose the paper's reminder record"
    );

    fs::rename(&detached, &vault).expect("plug vault back");
    let step = engine.step(local(0, 2026, 3, 14, 9, 10));
    assert_eq!(
        step.notices, 1,
        "the reminder fires once when the folder returns"
    );
    assert_eq!(step.reminders, 1);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(recorded(&notices).len(), 1);
    assert_eq!(recorded(&notices)[0].items[0].sha256, bill);
    assert_eq!(engine.step(local(0, 2026, 3, 14, 9, 15)).notices, 0);
    assert_eq!(
        fs::read(metadata::metadata_path(&vault, &bill)).expect("metadata after return"),
        record_before
    );
}

#[test]
fn hidden_start_with_missing_vault_resumes_notices_when_folder_returns() {
    let _guard = test_lock();
    let temp = temp_dir("ligpit-notices-missing-start");
    let vault = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    let notices = Arc::new(Mutex::new(Vec::new()));
    let calls = Arc::new(AtomicUsize::new(0));
    let make_system = || {
        ReminderNotificationSystem::new(
            Box::new(SharedNotifier {
                notices: Arc::clone(&notices),
                allow: Arc::new(AtomicBool::new(true)),
                calls: Arc::clone(&calls),
                pause: None,
                callback: None,
            }),
            Box::new(TestAsker::new(
                ReminderPermission::Granted,
                Arc::new(AtomicUsize::new(0)),
            )),
        )
    };
    let clock = FakeTimerClock::new(local(0, 2026, 3, 14, 8, 0));
    let first = Arc::new(AppState::new_with_reminder_runtime(
        &app_data,
        Arc::new(QuietEngine),
        make_system(),
        clock.clone() as Arc<dyn TimerClock>,
    ));
    first.vault_choose(&vault).expect("vault chosen");
    let bill = seed_paper(
        &vault,
        "Bills/2026/away.pdf",
        b"invented away bill before hidden start",
    );
    first.rebuild_index().expect("index");
    set_reminder(&first, &bill, date(2026, 3, 14));
    assert_eq!(
        first.request_notification_permission().expect("permission"),
        ReminderPermission::Granted
    );
    first.set_reminder_notices(true).expect("notices on");
    wait_for("first folder timer settled", || clock.waits() > 0);
    drop(first);
    wait_for("first timers stopped", || {
        ReminderTimer::active_timers() == 0
    });

    let detached = vault.with_file_name("Detached Vault");
    fs::rename(&vault, &detached).expect("unplug vault");
    let hidden_clock = FakeTimerClock::new(local(0, 2026, 3, 14, 8, 30));
    let hidden = Arc::new(AppState::new_with_reminder_runtime(
        &app_data,
        Arc::new(QuietEngine),
        make_system(),
        hidden_clock.clone() as Arc<dyn TimerClock>,
    ));
    assert_eq!(
        hidden.vault_status().state,
        ligpit_lib::commands::VaultState::Missing
    );
    hidden_clock.set_now(local(0, 2026, 3, 14, 9, 5));
    std::thread::sleep(Duration::from_millis(120));
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    fs::rename(&detached, &vault).expect("plug vault back");
    hidden_clock.set_now(local(0, 2026, 3, 14, 9, 10));
    wait_for("due notice after folder returns while hidden", || {
        calls.load(Ordering::SeqCst) == 1
    });
    let got = recorded(&notices);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].items[0].sha256, bill);
    drop(hidden);
    wait_for("away timer stopped", || ReminderTimer::active_timers() == 0);
}

#[test]
fn timer_sleeps_until_nine_wakes_on_sleep_or_clock_change_and_handles_dst_and_year_change() {
    let _guard = test_lock();
    let (_temp, vault, app_data, mut book) = standalone_book("ligpit-notices-clock");
    let bill = add_paper(&vault, "Bills/2026/clock.pdf", b"invented clock bill", None);
    book.set_reminder(&bill, date(2026, 3, 14), None)
        .expect("reminder");
    let notices = Arc::new(Mutex::new(Vec::new()));
    let notifier = SharedNotifier {
        notices: Arc::clone(&notices),
        allow: Arc::new(AtomicBool::new(true)),
        calls: Arc::new(AtomicUsize::new(0)),
        pause: None,
        callback: None,
    };
    let system = ReminderNotificationSystem::new(
        Box::new(notifier),
        Box::new(TestAsker::new(
            ReminderPermission::Granted,
            Arc::new(AtomicUsize::new(0)),
        )),
    );
    let reminders = Arc::new(Mutex::new(book));
    let mut engine = TimerEngine::new(vault.clone(), app_data.clone(), reminders, system);
    write_file(
        &app_data.join("reminder-settings.json"),
        br#"{"version":1,"notices":true,"times":{"bills":[{"days":3},{"days":0}],"warranties":[{"days":30}],"ids":[{"days":90}],"passports":[{"months":6}],"medical":[{"days":7}],"important":[{"days":7}]}}"#,
    );
    // First step at 11 Mar 08:00 backfills nothing past; next 3-day lead is at 09:00.
    let step = engine.step(local(0, 2026, 3, 11, 8, 0));
    assert_eq!(step.notices, 0);
    assert_eq!(step.wait, Some(Duration::from_secs(3600)));
    let step = engine.step(local(0, 2026, 3, 11, 9, 0));
    assert_eq!(step.notices, 1);
    // Jump over the due day (sleep/clock change) and catch up once.
    let step = engine.step(local(0, 2026, 3, 14, 15, 0));
    assert_eq!(step.notices, 1);
    // DST spring forward day: on the due day local 09:00 is at a new offset.
    let (_temp2, vault2, app_data2, mut book2) = standalone_book("ligpit-notices-dst");
    let dst_bill = add_paper(&vault2, "Bills/2026/dst.pdf", b"invented dst bill", None);
    book2
        .set_reminder(&dst_bill, date(2026, 3, 10), None)
        .expect("dst reminder");
    let dst_notices = Arc::new(Mutex::new(Vec::new()));
    let dst_system = ReminderNotificationSystem::new(
        Box::new(SharedNotifier {
            notices: Arc::clone(&dst_notices),
            allow: Arc::new(AtomicBool::new(true)),
            calls: Arc::new(AtomicUsize::new(0)),
            pause: None,
            callback: None,
        }),
        Box::new(TestAsker::new(
            ReminderPermission::Granted,
            Arc::new(AtomicUsize::new(0)),
        )),
    );
    let mut dst_engine = TimerEngine::new(
        vault2.clone(),
        app_data2.clone(),
        Arc::new(Mutex::new(book2)),
        dst_system,
    );
    write_file(
        &app_data2.join("reminder-settings.json"),
        br#"{"version":1,"notices":true,"times":{"bills":[{"days":3},{"days":0}],"warranties":[{"days":30}],"ids":[{"days":90}],"passports":[{"months":6}],"medical":[{"days":7}],"important":[{"days":7}]}}"#,
    );
    // 7 Mar 09:00 at -5 still announces the 3-day lead; 10 Mar 09:00 at -4 announces the day.
    let step = dst_engine.step(local(-5, 2026, 3, 7, 8, 59));
    assert_eq!(step.notices, 0);
    let step = dst_engine.step(local(-5, 2026, 3, 7, 9, 0));
    assert_eq!(step.notices, 1);
    let step = dst_engine.step(local(-4, 2026, 3, 10, 8, 59));
    assert_eq!(step.notices, 0);
    let step = dst_engine.step(local(-4, 2026, 3, 10, 9, 0));
    assert_eq!(step.notices, 1);
    assert_eq!(
        dst_notices.lock().unwrap_or_else(|p| p.into_inner()).len(),
        2
    );
    // Clock set a year ahead then back: no repeat on return for the same lead.
    let (_temp3, vault3, app_data3, mut book3) = standalone_book("ligpit-notices-year");
    let y = add_paper(&vault3, "Bills/2026/year.pdf", b"invented year bill", None);
    book3
        .set_reminder(&y, date(2026, 3, 14), None)
        .expect("reminder");
    let y_notices = Arc::new(Mutex::new(Vec::new()));
    let mut y_engine = TimerEngine::new(
        vault3.clone(),
        app_data3.clone(),
        Arc::new(Mutex::new(book3)),
        ReminderNotificationSystem::new(
            Box::new(SharedNotifier {
                notices: Arc::clone(&y_notices),
                allow: Arc::new(AtomicBool::new(true)),
                calls: Arc::new(AtomicUsize::new(0)),
                pause: None,
                callback: None,
            }),
            Box::new(TestAsker::new(
                ReminderPermission::Granted,
                Arc::new(AtomicUsize::new(0)),
            )),
        ),
    );
    write_file(
        &app_data3.join("reminder-settings.json"),
        br#"{"version":1,"notices":true,"times":{"bills":[{"days":3},{"days":0}],"warranties":[{"days":30}],"ids":[{"days":90}],"passports":[{"months":6}],"medical":[{"days":7}],"important":[{"days":7}]}}"#,
    );
    let step = y_engine.step(local(0, 2026, 3, 1, 8, 0));
    assert_eq!(step.notices, 0);
    let step = y_engine.step(local(0, 2027, 3, 11, 9, 0));
    assert_eq!(step.notices, 1, "ahead year catches up once");
    let step = y_engine.step(local(0, 2026, 3, 11, 9, 0));
    assert_eq!(
        step.notices, 1,
        "wrong clock cycle restarts once when corrected"
    );
    let step = y_engine.step(local(0, 2026, 3, 11, 9, 5));
    assert_eq!(step.notices, 0, "clock back must not repeat the same lead");
    let step = y_engine.step(local(0, 2026, 3, 14, 9, 0));
    assert_eq!(step.notices, 1, "due day still gets its own lead");
    let _ = (app_data, &notices);
}

#[test]
fn refused_permission_stops_notices_until_allowed_again() {
    let _guard = test_lock();
    let fixture = new_fixture_at(
        "ligpit-notices-refused",
        local(0, 2026, 3, 14, 8, 0),
        ReminderPermission::Denied,
    );
    let bill = seed_paper(
        &fixture.root,
        "Bills/2026/no.pdf",
        b"refused permission bill",
    );
    fixture.state.rebuild_index().expect("rebuild");
    set_reminder(&fixture.state, &bill, date(2026, 3, 14));
    fixture
        .state
        .set_reminder_notices(true)
        .expect("notices on");
    let permission = fixture
        .state
        .request_notification_permission()
        .expect("request");
    assert_eq!(permission, ReminderPermission::Denied);
    fixture.clock.set_now(local(0, 2026, 3, 14, 9, 0));
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 0);
    // Refusing notices does not remove the reminder from Coming Up.
    let rows = fixture.state.coming_up("2026-03-14").expect("coming up");
    assert_eq!(rows.len(), 1);
}

#[test]
fn long_break_gives_one_summary_notice_and_folder_switch_during_a_notice_stops_old_timer() {
    let _guard = test_lock();
    let (_temp, vault, app_data, mut book) = standalone_book("ligpit-notices-switch");
    let first = add_paper(&vault, "Bills/2026/one.pdf", b"switch one", None);
    let second = add_paper(&vault, "Bills/2026/two.pdf", b"switch two", None);
    let third = add_paper(&vault, "Bills/2026/three.pdf", b"switch three", None);
    for (sha, due) in [
        (&first, date(2026, 3, 14)),
        (&second, date(2026, 3, 14)),
        (&third, date(2026, 3, 14)),
    ] {
        book.set_reminder(sha, due, None).expect("reminder");
    }
    let pause = NotifierPause::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let notices = Arc::new(Mutex::new(Vec::new()));
    let notifier = SharedNotifier {
        notices: Arc::clone(&notices),
        allow: Arc::new(AtomicBool::new(true)),
        calls: Arc::clone(&calls),
        pause: Some(Arc::clone(&pause)),
        callback: None,
    };
    let system = ReminderNotificationSystem::new(
        Box::new(notifier),
        Box::new(TestAsker::new(
            ReminderPermission::Granted,
            Arc::new(AtomicUsize::new(0)),
        )),
    );
    let clock = FakeTimerClock::new(local(0, 2026, 3, 14, 8, 0));
    let reminders = Arc::new(Mutex::new(book));
    let engine = TimerEngine::new(vault.clone(), app_data.clone(), reminders, system);
    write_file(
        &app_data.join("reminder-settings.json"),
        br#"{"version":1,"notices":true,"times":{"bills":[{"days":3},{"days":0}],"warranties":[{"days":30}],"ids":[{"days":90}],"passports":[{"months":6}],"medical":[{"days":7}],"important":[{"days":7}]}}"#,
    );
    let timer = ReminderTimer::spawn(engine, clock.clone() as Arc<dyn TimerClock>);
    wait_for("timer idle", || clock.waits() > 0);
    clock.set_now(local(0, 2026, 3, 14, 9, 0));
    assert!(
        pause.wait_started(WAIT_TIMEOUT),
        "timer should deliver a notice"
    );
    // Folder switch/close while a notice is in flight must return promptly and stop the old timer.
    let started = Instant::now();
    timer.stop();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "stopping during a blocked notice took {:?}",
        started.elapsed()
    );
    pause.release();
    wait_for("old timer finished", || ReminderTimer::active_timers() == 0);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn snoozed_paper_waits_for_snooze_end_and_timer_announces_it_once() {
    let _guard = test_lock();
    let (_temp, vault, app_data, mut book) = standalone_book("ligpit-notices-snooze-timer");
    due_day_only_book(&app_data);
    let bill = add_paper(
        &vault,
        "Bills/2026/snooze.pdf",
        b"invented snooze bill",
        None,
    );
    book.set_reminder(&bill, date(2026, 3, 14), None)
        .expect("reminder");
    book.snooze_reminder(&bill, date(2026, 3, 14), date(2026, 3, 16))
        .expect("snooze");
    let notices = Arc::new(Mutex::new(Vec::new()));
    let calls = Arc::new(AtomicUsize::new(0));
    let system = ReminderNotificationSystem::new(
        Box::new(SharedNotifier {
            notices: Arc::clone(&notices),
            allow: Arc::new(AtomicBool::new(true)),
            calls: Arc::clone(&calls),
            pause: None,
            callback: None,
        }),
        Box::new(TestAsker::new(
            ReminderPermission::Granted,
            Arc::new(AtomicUsize::new(0)),
        )),
    );
    let mut engine = TimerEngine::new(
        vault.clone(),
        app_data.clone(),
        Arc::new(Mutex::new(book)),
        system,
    );
    let step = engine.step(local(0, 2026, 3, 14, 8, 0));
    assert_eq!(step.notices, 0);
    assert_eq!(engine.step(local(0, 2026, 3, 14, 9, 0)).notices, 0);
    assert_eq!(engine.step(local(0, 2026, 3, 15, 9, 0)).notices, 0);
    assert_eq!(engine.step(local(0, 2026, 3, 16, 8, 59)).notices, 0);
    let step = engine.step(local(0, 2026, 3, 16, 9, 0));
    assert_eq!(step.notices, 1);
    assert_eq!(step.reminders, 1);
    assert_eq!(engine.step(local(0, 2026, 3, 16, 9, 5)).notices, 0);
    assert_eq!(recorded(&notices).len(), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    // A restart after the snooze-end notice does not repeat it.
    let restarted_book = open_book(&vault, &app_data);
    let restart_notices = Arc::new(Mutex::new(Vec::new()));
    let restart_calls = Arc::new(AtomicUsize::new(0));
    let restart_system = ReminderNotificationSystem::new(
        Box::new(SharedNotifier {
            notices: Arc::clone(&restart_notices),
            allow: Arc::new(AtomicBool::new(true)),
            calls: Arc::clone(&restart_calls),
            pause: None,
            callback: None,
        }),
        Box::new(TestAsker::new(
            ReminderPermission::Granted,
            Arc::new(AtomicUsize::new(0)),
        )),
    );
    let mut restarted = TimerEngine::new(
        vault.clone(),
        app_data.clone(),
        Arc::new(Mutex::new(restarted_book)),
        restart_system,
    );
    assert_eq!(restarted.step(local(0, 2026, 3, 16, 10, 0)).notices, 0);
    assert_eq!(restart_calls.load(Ordering::SeqCst), 0);
}

fn due_day_only_book(app_data: &Path) {
    write_file(
        &app_data.join("reminder-settings.json"),
        br#"{"version":1,"notices":true,"times":{"bills":[{"days":0}],"warranties":[{"days":0}],"ids":[{"days":0}],"passports":[{"days":0}],"medical":[{"days":0}],"important":[{"days":0}]}}"#,
    );
}

#[test]
fn removing_or_refiling_a_paper_during_a_notice_skips_the_stale_notice() {
    let _guard = test_lock();
    for mode in ["removed", "refiled"] {
        let (_temp, vault, app_data, mut book) =
            standalone_book(&format!("ligpit-notices-during-{mode}"));
        due_day_only_book(&app_data);
        let first = add_paper(
            &vault,
            "Bills/2026/first-during.pdf",
            format!("invented first during {mode}").as_bytes(),
            None,
        );
        let second = add_paper(
            &vault,
            "Bills/2026/second-during.pdf",
            format!("invented second during {mode}").as_bytes(),
            None,
        );
        book.set_reminder(&first, date(2026, 3, 14), None)
            .expect("first");
        book.set_reminder(&second, date(2026, 3, 14), None)
            .expect("second");
        let once = Arc::new(AtomicBool::new(false));
        let callback_vault = vault.clone();
        let callback_first = first.clone();
        let callback_second = second.clone();
        let callback_mode = mode.to_string();
        let callback = Arc::new(move |notice: &Notice| {
            if once.swap(true, Ordering::SeqCst) {
                return;
            }
            let shown = notice.items[0].sha256.as_str();
            let other = if shown == callback_first {
                &callback_second
            } else {
                &callback_first
            };
            let mut record = metadata::read_metadata(&callback_vault, other)
                .expect("read other")
                .expect("other metadata");
            if callback_mode == "removed" {
                record.state = "none".to_string();
                record.due_date = None;
                record.snoozed_until = None;
            } else {
                record.due_date = Some("2026-03-20".to_string());
            }
            metadata::write_metadata(&callback_vault, &record).expect("write changed metadata");
        });
        let notices = Arc::new(Mutex::new(Vec::new()));
        let calls = Arc::new(AtomicUsize::new(0));
        let system = ReminderNotificationSystem::new(
            Box::new(SharedNotifier {
                notices: Arc::clone(&notices),
                allow: Arc::new(AtomicBool::new(true)),
                calls: Arc::clone(&calls),
                pause: None,
                callback: Some(callback),
            }),
            Box::new(TestAsker::new(
                ReminderPermission::Granted,
                Arc::new(AtomicUsize::new(0)),
            )),
        );
        let mut engine = TimerEngine::new(
            vault.clone(),
            app_data.clone(),
            Arc::new(Mutex::new(book)),
            system,
        );
        // First tick at 08:59 starts notices without reaching the day lead.
        assert_eq!(engine.step(local(0, 2026, 3, 14, 8, 59)).notices, 0);
        let step = engine.step(local(0, 2026, 3, 14, 9, 0));
        assert_eq!(step.notices, 1, "{mode}: first paper only");
        assert_eq!(step.reminders, 1, "{mode}: first paper only");
        assert_eq!(calls.load(Ordering::SeqCst), 1, "{mode}: second not sent");
        assert_eq!(recorded(&notices).len(), 1);
        let announced = ledger_announced(&app_data);
        assert_eq!(announced.len(), 1, "{mode}: no mark for stale paper");
        if mode == "refiled" {
            let step = engine.step(local(0, 2026, 3, 20, 9, 0));
            assert_eq!(step.notices, 1, "new date gets its own notice");
            assert_eq!(step.reminders, 1);
            assert_eq!(calls.load(Ordering::SeqCst), 2);
            assert_eq!(engine.step(local(0, 2026, 3, 20, 9, 5)).notices, 0);
        }
    }
}

#[test]
fn long_break_with_timer_gives_one_summary_notice() {
    let _guard = test_lock();
    let (_temp, vault, app_data, mut book) = standalone_book("ligpit-notices-summary-timer");
    due_day_only_book(&app_data);
    let one = add_paper(
        &vault,
        "Bills/2026/long-one.pdf",
        b"invented long one",
        None,
    );
    let two = add_paper(
        &vault,
        "Bills/2026/long-two.pdf",
        b"invented long two",
        None,
    );
    book.set_reminder(&one, date(2026, 3, 14), None)
        .expect("one");
    book.set_reminder(&two, date(2026, 3, 15), None)
        .expect("two");
    let notices = Arc::new(Mutex::new(Vec::new()));
    let calls = Arc::new(AtomicUsize::new(0));
    let system = ReminderNotificationSystem::new(
        Box::new(SharedNotifier {
            notices: Arc::clone(&notices),
            allow: Arc::new(AtomicBool::new(true)),
            calls: Arc::clone(&calls),
            pause: None,
            callback: None,
        }),
        Box::new(TestAsker::new(
            ReminderPermission::Granted,
            Arc::new(AtomicUsize::new(0)),
        )),
    );
    let mut engine = TimerEngine::new(
        vault.clone(),
        app_data.clone(),
        Arc::new(Mutex::new(book)),
        system,
    );
    // First tick on 1 March marks notices as started and records a recent tick.
    assert_eq!(engine.step(local(0, 2026, 3, 1, 8, 0)).notices, 0);
    // The timer slept through the due dates until 15 March.
    let step = engine.step(local(0, 2026, 3, 15, 11, 0));
    assert_eq!(step.notices, 1);
    assert_eq!(step.reminders, 2);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let got = recorded(&notices);
    assert_eq!(got.len(), 1);
    assert!(got[0].items.len() == 2);
    assert!(got[0].body.contains("2 reminders"), "{}", got[0].body);
    assert_eq!(engine.step(local(0, 2026, 3, 15, 11, 5)).notices, 0);
}

#[test]
fn system_refusing_a_notice_retries_once_allowed_and_does_not_double_mark() {
    let _guard = test_lock();
    let (_temp, vault, app_data, mut book) = standalone_book("ligpit-notices-refuse-show");
    due_day_only_book(&app_data);
    let bill = add_paper(
        &vault,
        "Bills/2026/refuse.pdf",
        b"invented refuse bill",
        None,
    );
    book.set_reminder(&bill, date(2026, 3, 14), None)
        .expect("reminder");
    let allow = Arc::new(AtomicBool::new(false));
    let notices = Arc::new(Mutex::new(Vec::new()));
    let calls = Arc::new(AtomicUsize::new(0));
    let system = ReminderNotificationSystem::new(
        Box::new(SharedNotifier {
            notices: Arc::clone(&notices),
            allow: Arc::clone(&allow),
            calls: Arc::clone(&calls),
            pause: None,
            callback: None,
        }),
        Box::new(TestAsker::new(
            ReminderPermission::Granted,
            Arc::new(AtomicUsize::new(0)),
        )),
    );
    let mut engine = TimerEngine::new(
        vault.clone(),
        app_data.clone(),
        Arc::new(Mutex::new(book)),
        system,
    );
    assert_eq!(engine.step(local(0, 2026, 3, 13, 8, 0)).notices, 0);
    let step = engine.step(local(0, 2026, 3, 14, 9, 0));
    assert_eq!(step.notices, 0, "refused notice is not counted");
    assert_eq!(step.wait, Some(Duration::from_secs(15 * 60)));
    let step = engine.step(local(0, 2026, 3, 14, 9, 15));
    assert_eq!(step.notices, 0);
    assert_eq!(step.wait, Some(Duration::from_secs(15 * 60)));
    allow.store(true, Ordering::SeqCst);
    let step = engine.step(local(0, 2026, 3, 14, 9, 30));
    assert_eq!(step.notices, 1);
    assert_eq!(step.reminders, 1);
    assert_eq!(recorded(&notices).len(), 1);
    assert_eq!(engine.step(local(0, 2026, 3, 14, 9, 35)).notices, 0);
    // A restart on the same day does not repeat it.
    let restarted_book = open_book(&vault, &app_data);
    let restart_notices = Arc::new(Mutex::new(Vec::new()));
    let restart_calls = Arc::new(AtomicUsize::new(0));
    let restart_system = ReminderNotificationSystem::new(
        Box::new(SharedNotifier {
            notices: Arc::clone(&restart_notices),
            allow: Arc::new(AtomicBool::new(true)),
            calls: Arc::clone(&restart_calls),
            pause: None,
            callback: None,
        }),
        Box::new(TestAsker::new(
            ReminderPermission::Granted,
            Arc::new(AtomicUsize::new(0)),
        )),
    );
    let mut restarted = TimerEngine::new(
        vault.clone(),
        app_data.clone(),
        Arc::new(Mutex::new(restarted_book)),
        restart_system,
    );
    assert_eq!(restarted.step(local(0, 2026, 3, 14, 10, 0)).notices, 0);
    assert_eq!(restart_calls.load(Ordering::SeqCst), 0);
    let _ = calls;
}

#[test]
fn turning_notices_off_clears_every_folder_started_flag_across_restarts() {
    let _guard = test_lock();
    let temp = temp_dir("ligpit-notices-three-folders-off");
    let app_data = temp.path().join("app-data");
    let roots = [
        temp.path().join("VaultA"),
        temp.path().join("VaultB"),
        temp.path().join("VaultC"),
    ];
    for root in &roots {
        vault::create_vault(root).expect("vault");
    }
    let shas: Vec<String> = roots
        .iter()
        .enumerate()
        .map(|(index, root)| {
            seed_paper(
                root,
                &format!("Bills/2026/folder-{index}.pdf"),
                format!("invented bill for folder {index}").as_bytes(),
            )
        })
        .collect();
    let clock = FakeTimerClock::new(local(0, 2026, 3, 1, 8, 0));
    let calls = Arc::new(AtomicUsize::new(0));
    let notices = Arc::new(Mutex::new(Vec::new()));
    let build_state = || {
        let system = ReminderNotificationSystem::new(
            Box::new(SharedNotifier {
                notices: Arc::clone(&notices),
                allow: Arc::new(AtomicBool::new(true)),
                calls: Arc::clone(&calls),
                pause: None,
                callback: None,
            }),
            Box::new(TestAsker::new(
                ReminderPermission::Granted,
                Arc::new(AtomicUsize::new(0)),
            )),
        );
        Arc::new(AppState::new_with_reminder_runtime(
            &app_data,
            Arc::new(QuietEngine),
            system,
            clock.clone() as Arc<dyn TimerClock>,
        ))
    };
    let point_settings = |root: &Path| {
        fs::create_dir_all(&app_data).expect("app data");
        let saved = serde_json::json!({
            "vault_path": root,
            "mute": false,
            "text_size": 100
        });
        write_file(
            &app_data.join("settings.json"),
            &serde_json::to_vec(&saved).expect("settings json"),
        );
    };
    let ledger_path = app_data.join("reminders-notices.json");
    let folder_started = || -> Vec<bool> {
        let value: serde_json::Value =
            serde_json::from_slice(&fs::read(&ledger_path).expect("ledger")).expect("json");
        value["folders"]
            .as_object()
            .expect("folders")
            .values()
            .map(|folder| folder["notices_started"].as_bool().expect("started flag"))
            .collect()
    };

    // Start notices for all three folders, switching folders in one app run.
    let state = build_state();
    for (index, root) in roots.iter().enumerate() {
        let waits = clock.waits();
        state.vault_choose(root).expect("choose folder");
        if index == 0 {
            assert_eq!(
                state.request_notification_permission().expect("permission"),
                ReminderPermission::Granted
            );
        }
        state.rebuild_index().expect("index");
        set_reminder(&state, &shas[index], date(2026, 4, 10));
        if index == 0 {
            state.set_reminder_notices(true).expect("notices on");
        }
        wait_for("folder timer settled", || clock.waits() > waits);
    }
    assert!(
        folder_started().iter().all(|started| *started),
        "every opened folder should have started while notices were on"
    );

    // Open folder A and turn notices off. Every folder must stop counting as
    // started, not only A.
    let waits = clock.waits();
    state.vault_choose(&roots[0]).expect("open A");
    wait_for("A timer settled", || clock.waits() > waits);
    state.set_reminder_notices(false).expect("notices off");
    drop(state);
    wait_for("timers stopped", || ReminderTimer::active_timers() == 0);
    let started = folder_started();
    assert_eq!(started.len(), 3);
    assert!(
        started.iter().all(|started| !*started),
        "turning notices off must clear every folder: {started:?}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // Days pass while notices are off. A restarted app opens A and turns them
    // back on; the passed three-day lead stays silent.
    clock.set_now(local(0, 2026, 4, 8, 8, 0));
    point_settings(&roots[0]);
    let waits = clock.waits();
    let state = build_state();
    let status = state.vault_status();
    assert_eq!(
        status.state,
        ligpit_lib::commands::VaultState::Ready,
        "{status:?}"
    );
    wait_for("restart A timer settled", || clock.waits() > waits);
    let waits = clock.waits();
    state.set_reminder_notices(true).expect("notices on again");
    wait_for("turned on timer settled", || clock.waits() > waits);
    drop(state);
    wait_for("timers stopped", || ReminderTimer::active_timers() == 0);
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // Fresh app runs open B and C. Neither may burst out the lead that passed
    // while notices were off.
    for (index, root) in roots.iter().enumerate().skip(1) {
        point_settings(root);
        let waits = clock.waits();
        let state = build_state();
        state.vault_status();
        wait_for("opened folder settled", || clock.waits() > waits);
        drop(state);
        wait_for("timers stopped", || ReminderTimer::active_timers() == 0);
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "folder {index} announced a moment that passed while notices were off"
        );
    }

    // Later moments still arrive, once per folder, across restarts.
    clock.set_now(local(0, 2026, 4, 10, 9, 0));
    for (index, root) in roots.iter().enumerate() {
        point_settings(root);
        let waits = clock.waits();
        let state = build_state();
        state.vault_status();
        wait_for("due notice", || calls.load(Ordering::SeqCst) == index + 1);
        assert_eq!(
            recorded(&notices).last().expect("notice").items[0].sha256,
            shas[index],
            "folder {index} due notice"
        );
        wait_for("due folder timer settled", || clock.waits() > waits);
        drop(state);
        wait_for("timers stopped", || ReminderTimer::active_timers() == 0);

        let waits = clock.waits();
        let state = build_state();
        state.vault_status();
        wait_for("reopened due folder settled", || clock.waits() > waits);
        drop(state);
        wait_for("timers stopped", || ReminderTimer::active_timers() == 0);
        assert_eq!(calls.load(Ordering::SeqCst), index + 1);
    }
    assert_eq!(recorded(&notices).len(), 3);
}

#[test]
fn folder_switch_during_a_notice_stops_the_old_timer_and_starts_the_new_folder() {
    let _guard = test_lock();
    let temp = temp_dir("ligpit-notices-app-switch");
    let vault_one = temp.path().join("VaultOne");
    let vault_two = temp.path().join("VaultTwo");
    let app_data = temp.path().join("app-data");
    vault::create_vault(&vault_one).expect("vault one");
    vault::create_vault(&vault_two).expect("vault two");
    let clock = FakeTimerClock::new(local(0, 2026, 3, 14, 8, 0));
    let calls = Arc::new(AtomicUsize::new(0));
    let notices = Arc::new(Mutex::new(Vec::new()));
    let pause = NotifierPause::new();
    let system = ReminderNotificationSystem::new(
        Box::new(SharedNotifier {
            notices: Arc::clone(&notices),
            allow: Arc::new(AtomicBool::new(true)),
            calls: Arc::clone(&calls),
            pause: Some(Arc::clone(&pause)),
            callback: None,
        }),
        Box::new(TestAsker::new(
            ReminderPermission::Granted,
            Arc::new(AtomicUsize::new(0)),
        )),
    );
    let state = Arc::new(AppState::new_with_reminder_runtime(
        &app_data,
        Arc::new(QuietEngine),
        system,
        clock.clone() as Arc<dyn TimerClock>,
    ));
    state.vault_choose(&vault_one).expect("choose one");
    let first = seed_paper(
        &vault_one,
        "Bills/2026/switch-one.pdf",
        b"invented switch one",
    );
    state.rebuild_index().expect("rebuild one");
    set_reminder(&state, &first, date(2026, 3, 14));
    state.set_reminder_notices(true).expect("notices on");
    assert_eq!(
        state.request_notification_permission().expect("permission"),
        ReminderPermission::Granted
    );
    wait_for("old timer waiting", || clock.waits() > 0);
    clock.set_now(local(0, 2026, 3, 14, 9, 0));
    assert!(pause.wait_started(WAIT_TIMEOUT), "old notice starts");
    let switched = Instant::now();
    state.vault_choose(&vault_two).expect("switch folder");
    assert!(
        switched.elapsed() < Duration::from_secs(2),
        "folder switch waited for the blocked notice: {:?}",
        switched.elapsed()
    );
    pause.release();
    wait_for("old timer gone and new timer active", || {
        ReminderTimer::active_timers() == 1
    });
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let second = seed_paper(
        &vault_two,
        "Bills/2026/switch-two.pdf",
        b"invented switch two",
    );
    state.rebuild_index().expect("rebuild two");
    set_reminder(&state, &second, date(2026, 3, 14));
    clock.set_now(local(0, 2026, 3, 14, 9, 5));
    wait_for("new folder notice", || calls.load(Ordering::SeqCst) >= 2);
    let got = recorded(&notices);
    assert_eq!(got.len(), 2);
    assert!(got[1].body.contains("switch-two.pdf"), "{}", got[1].body);
    assert!(got
        .iter()
        .all(|notice| !notice.body.contains("switch-two.pdf") || notice.items[0].sha256 == second));
    drop(state);
    wait_for("timers stopped", || ReminderTimer::active_timers() == 0);
}

#[test]
fn old_mark_without_a_lead_in_folder_ledger_does_not_repeat_a_notice() {
    let _guard = test_lock();
    let (_temp, vault, app_data, mut book) = standalone_book("ligpit-notices-old-folder-mark");
    let bill = add_paper(
        &vault,
        "Bills/2026/old-folder.pdf",
        b"invented old folder bill",
        None,
    );
    book.set_reminder(&bill, date(2026, 3, 14), None)
        .expect("reminder");
    let mut notifier = recording_notifier().0;
    assert_eq!(
        book.tick(local(0, 2026, 3, 11, 9, 0), &mut notifier)
            .expect("lead tick")
            .notices,
        1
    );
    // Remove the lead list, leaving an old-style mark in the folder ledger.
    let path = app_data.join("reminders-notices.json");
    let mut value: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).expect("ledger")).expect("ledger json");
    let folders = value["folders"].as_object_mut().expect("folders");
    let folder = folders.values_mut().next().expect("folder");
    let mark = folder["announced"]
        .as_object_mut()
        .expect("announced")
        .get_mut(&bill)
        .expect("mark");
    let object = mark.as_object_mut().expect("mark object");
    object.remove("announced_leads");
    write_file(&path, &serde_json::to_vec_pretty(&value).expect("json"));
    let mut fresh = open_book(&vault, &app_data);
    let mut fresh_notifier = recording_notifier().0;
    assert_eq!(
        fresh
            .tick(local(0, 2026, 3, 14, 9, 0), &mut fresh_notifier)
            .expect("due tick")
            .notices,
        0
    );
    assert_eq!(
        fresh
            .tick(local(0, 2026, 3, 14, 10, 0), &mut fresh_notifier)
            .expect("later tick")
            .notices,
        0
    );
}

fn file_due(state: &AppState, id: i64, filename: &str, due: &str) {
    state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Bills".to_string()),
                date: Some("2026-03-14".to_string()),
                due_date: Some(due.to_string()),
                filename: Some(filename.to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file bill");
}

fn inbox_id(state: &AppState, sha: &str) -> i64 {
    state
        .list_inbox()
        .expect("inbox")
        .into_iter()
        .find(|row| row.sha256 == sha)
        .expect("inbox row")
        .id
}

struct RefusingFixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    app_data: PathBuf,
    state: Arc<AppState>,
    clock: Arc<FakeTimerClock>,
}

fn refusing_fixture(prefix: &str, now: DateTime<FixedOffset>) -> RefusingFixture {
    let temp = temp_dir(prefix);
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    let clock = FakeTimerClock::new(now);
    let permission_calls = Arc::new(AtomicUsize::new(0));
    let system = ReminderNotificationSystem::new(
        Box::new(RefusingNotifier),
        Box::new(TestAsker::new(
            ReminderPermission::Granted,
            permission_calls,
        )),
    );
    let state = Arc::new(AppState::new_with_reminder_runtime(
        &app_data,
        Arc::new(QuietEngine),
        system,
        clock.clone() as Arc<dyn TimerClock>,
    ));
    state.vault_choose(&root).expect("vault chosen");
    RefusingFixture {
        _temp: temp,
        root,
        app_data,
        state,
        clock,
    }
}

#[test]
fn two_hundred_old_bills_filed_in_a_row_with_notices_on_stay_silent() {
    let _guard = test_lock();
    let fixture = refusing_fixture("ligpit-notices-old-bills", local(0, 2026, 3, 14, 10, 0));
    fixture
        .state
        .set_reminder_notices(true)
        .expect("notices on");

    let mut seeded = Vec::new();
    for index in 0..200 {
        let rel = format!("Inbox/old-bill-{index:03}.pdf");
        let bytes = format!("invented old bill number {index}");
        let sha = seed_paper(&fixture.root, &rel, bytes.as_bytes());
        seeded.push((index, sha));
    }
    fixture.state.rebuild_index().expect("initial index");
    let ids: Vec<i64> = seeded
        .iter()
        .map(|(_, sha)| inbox_id(&fixture.state, sha))
        .collect();
    for (index, id) in ids.into_iter().enumerate() {
        let due = if index % 2 == 0 {
            "2024-03-14"
        } else {
            "2024-02-29"
        };
        file_due(&fixture.state, id, &format!("old-bill-{index:03}.pdf"), due);
    }
    let rows = fixture.state.coming_up("2026-03-14").expect("coming up");
    assert_eq!(rows.len(), 200, "old bills still appear in Coming Up");

    let mut notifier = recording_notifier().0;
    let report = Reminders::with_app_data(&fixture.root, &fixture.app_data)
        .tick(local(0, 2026, 3, 14, 10, 5), &mut notifier)
        .expect("tick after filing old bills");
    assert_eq!(report, TickReport::default());

    fixture.state.rebuild_index().expect("rebuild index");
    let mut after_rebuild = recording_notifier().0;
    let report = Reminders::with_app_data(&fixture.root, &fixture.app_data)
        .tick(local(0, 2026, 3, 14, 10, 10), &mut after_rebuild)
        .expect("tick after rebuild");
    assert_eq!(report, TickReport::default());

    let other_temp = temp_dir("ligpit-notices-old-bills-other-computer");
    let other_app_data = other_temp.path().join("app-data");
    fs::create_dir_all(&other_app_data).expect("other app data");
    let mut other = recording_notifier().0;
    let report = Reminders::with_app_data(&fixture.root, &other_app_data)
        .tick(local(0, 2026, 3, 14, 10, 15), &mut other)
        .expect("tick on another computer with the same folder");
    assert_eq!(report, TickReport::default());
}

#[test]
fn bill_due_tomorrow_filed_today_skips_the_passed_lead_but_announces_on_the_day() {
    let _guard = test_lock();
    let fixture = refusing_fixture("ligpit-notices-bill-tomorrow", local(0, 2026, 3, 14, 10, 0));
    fixture
        .state
        .set_reminder_notices(true)
        .expect("notices on");
    let sha = seed_paper(
        &fixture.root,
        "Inbox/tomorrow-bill.pdf",
        b"invented bill due tomorrow",
    );
    fixture.state.rebuild_index().expect("index");
    let id = inbox_id(&fixture.state, &sha);
    file_due(&fixture.state, id, "tomorrow-bill.pdf", "2026-03-15");
    assert_eq!(
        fixture
            .state
            .coming_up("2026-03-14")
            .expect("coming up")
            .len(),
        1
    );

    let (mut notifier, notices, _) = recording_notifier();
    let mut book = open_book(&fixture.root, &fixture.app_data);
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 10, 5), &mut notifier)
            .expect("three day lead already passed before filing"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 15, 8, 59), &mut notifier)
            .expect("before nine on the due day"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 15, 9, 0), &mut notifier)
            .expect("on the day notice"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    let got = recorded(&notices);
    assert_eq!(got.len(), 1);
    assert!(got[0].body.contains("is due today"), "{}", got[0].body);
}

#[test]
fn bill_due_two_years_ago_filed_today_stays_silent_even_with_notices_on() {
    let _guard = test_lock();
    let fixture = refusing_fixture("ligpit-notices-two-years-old", local(0, 2026, 3, 14, 10, 0));
    fixture
        .state
        .set_reminder_notices(true)
        .expect("notices on");
    let sha = seed_paper(
        &fixture.root,
        "Inbox/two-years-old.pdf",
        b"invented two year old bill",
    );
    fixture.state.rebuild_index().expect("index");
    let id = inbox_id(&fixture.state, &sha);
    file_due(&fixture.state, id, "two-years-old.pdf", "2024-03-14");
    assert_eq!(
        fixture
            .state
            .coming_up("2026-03-14")
            .expect("coming up")
            .len(),
        1
    );
    let mut notifier = recording_notifier().0;
    let report = Reminders::with_app_data(&fixture.root, &fixture.app_data)
        .tick(local(0, 2026, 3, 14, 10, 5), &mut notifier)
        .expect("tick");
    assert_eq!(report, TickReport::default());
}

fn seed_pending_paper(root: &Path, rel: &str, bytes: &[u8], due: &str) -> String {
    let sha = seed_paper(root, rel, bytes);
    let mut record = metadata::read_metadata(root, &sha)
        .expect("metadata read")
        .expect("metadata");
    record.state = "pending".to_string();
    record.due_date = Some(due.to_string());
    metadata::write_metadata(root, &record).expect("metadata write");
    sha
}

#[test]
fn papers_without_a_saved_time_appearing_after_notices_are_on_stay_quiet() {
    let _guard = test_lock();
    let fixture = refusing_fixture(
        "ligpit-notices-legacy-missing-time",
        local(0, 2026, 3, 14, 8, 0),
    );
    fixture
        .state
        .set_reminder_notices(true)
        .expect("notices on");
    for index in 0..20 {
        let rel = format!("Bills/2026/legacy-old-{index:02}.pdf");
        seed_pending_paper(
            &fixture.root,
            &rel,
            format!("invented legacy old bill {index}").as_bytes(),
            "2024-03-14",
        );
    }
    let future = seed_pending_paper(
        &fixture.root,
        "Bills/2026/legacy-future.pdf",
        b"invented legacy future bill",
        "2026-03-15",
    );
    fixture.state.rebuild_index().expect("index");

    let (mut notifier, notices, _) = recording_notifier();
    let mut book = open_book(&fixture.root, &fixture.app_data);
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 10, 0), &mut notifier)
            .expect("legacy papers do not storm"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 15, 9, 0), &mut notifier)
            .expect("future lead still announces"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    let got = recorded(&notices);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].items[0].sha256, future);
    assert!(got[0].body.contains("legacy-future.pdf"), "{}", got[0].body);
}

struct RefusingNotifier;

impl Notifier for RefusingNotifier {
    fn notify(&mut self, _notice: &Notice) -> bool {
        false
    }
}

#[test]
fn notices_off_then_on_after_weeks_stays_silent_for_moments_that_passed() {
    let _guard = test_lock();
    let temp = temp_dir("ligpit-notices-off-on-weeks");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    let clock = FakeTimerClock::new(local(0, 2026, 3, 1, 8, 0));
    let permission_calls = Arc::new(AtomicUsize::new(0));
    let system = ReminderNotificationSystem::new(
        Box::new(RefusingNotifier),
        Box::new(TestAsker::new(
            ReminderPermission::Granted,
            Arc::clone(&permission_calls),
        )),
    );
    let state = Arc::new(AppState::new_with_reminder_runtime(
        &app_data,
        Arc::new(QuietEngine),
        system,
        clock.clone() as Arc<dyn TimerClock>,
    ));
    state.vault_choose(&root).expect("vault chosen");
    state.set_reminder_notices(true).expect("notices on");

    let old = seed_paper(&root, "Bills/2026/off-old.pdf", b"invented off old bill");
    let future = seed_paper(
        &root,
        "Bills/2026/off-future.pdf",
        b"invented off future bill",
    );
    state.rebuild_index().expect("index");
    set_reminder(&state, &old, date(2026, 3, 15));
    set_reminder(&state, &future, date(2026, 4, 10));

    clock.set_now(local(0, 2026, 3, 1, 8, 5));
    state.set_reminder_notices(false).expect("notices off");
    clock.set_now(local(0, 2026, 4, 1, 10, 0));
    state
        .set_reminder_notices(true)
        .expect("notices on after weeks");

    let (mut notifier, notices, _) = recording_notifier();
    let mut book = open_book(&root, &app_data);
    assert_eq!(
        book.tick(local(0, 2026, 4, 1, 10, 5), &mut notifier)
            .expect("old moments stay silent after weeks off"),
        TickReport::default()
    );
    let mut fresh = open_book(&root, &app_data);
    let mut fresh_notifier = recording_notifier().0;
    assert_eq!(
        fresh
            .tick(local(0, 2026, 4, 1, 10, 10), &mut fresh_notifier)
            .expect("silence survives restart"),
        TickReport::default()
    );
    let mut restored = open_book(&root, &app_data);
    let (mut restored_notifier, restored_notices, _) = recording_notifier();
    assert_eq!(
        restored
            .tick(local(0, 2026, 4, 7, 9, 0), &mut restored_notifier)
            .expect("future lead after weeks off still announces"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    let got = recorded(&restored_notices);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].items[0].sha256, future);
    assert!(got[0].body.contains("off-future.pdf"), "{}", got[0].body);
    assert!(
        recorded(&notices).is_empty(),
        "old reminders must not use the recording notifier"
    );
    drop(state);
    wait_for("timer stopped", || ReminderTimer::active_timers() == 0);
}

#[test]
fn changing_a_reminder_to_a_date_whose_lead_already_passed_stays_silent() {
    let _guard = test_lock();
    let fixture = refusing_fixture(
        "ligpit-notices-change-date-silent",
        local(0, 2026, 3, 14, 10, 0),
    );
    fixture
        .state
        .set_reminder_notices(true)
        .expect("notices on");
    let sha = seed_paper(
        &fixture.root,
        "Bills/2026/change-date.pdf",
        b"invented change date bill",
    );
    fixture.state.rebuild_index().expect("index");
    set_reminder(&fixture.state, &sha, date(2026, 3, 20));
    fixture.clock.set_now(local(0, 2026, 3, 14, 10, 5));
    fixture
        .state
        .set_reminder(&sha, "2026-03-14", None)
        .expect("change due date to today after nine");

    let mut notifier = recording_notifier().0;
    let report = Reminders::with_app_data(&fixture.root, &fixture.app_data)
        .tick(local(0, 2026, 3, 14, 10, 10), &mut notifier)
        .expect("tick after date change");
    assert_eq!(report, TickReport::default());
}

#[test]
fn undo_filing_a_reminder_whose_lead_already_passed_stays_silent() {
    let _guard = test_lock();
    let fixture = refusing_fixture(
        "ligpit-notices-undo-filing-silent",
        local(0, 2026, 3, 14, 8, 0),
    );
    fixture
        .state
        .set_reminder_notices(true)
        .expect("notices on");
    let sha = seed_paper(
        &fixture.root,
        "Inbox/undo-filing.pdf",
        b"invented undo filing reminder",
    );
    fixture.state.rebuild_index().expect("index");
    set_reminder(&fixture.state, &sha, date(2026, 3, 14));
    let id = inbox_id(&fixture.state, &sha);
    fixture.clock.set_now(local(0, 2026, 3, 14, 8, 5));
    fixture
        .state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Bills".to_string()),
                date: Some("2026-03-14".to_string()),
                due_date: Some("2026-03-14".to_string()),
                filename: Some("undo-filing.pdf".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file reminder paper");
    fixture.clock.set_now(local(0, 2026, 3, 14, 10, 0));
    fixture.state.undo_filing(id).expect("undo filing");
    let mut notifier = recording_notifier().0;
    let report = Reminders::with_app_data(&fixture.root, &fixture.app_data)
        .tick(local(0, 2026, 3, 14, 10, 5), &mut notifier)
        .expect("tick after undo filing");
    assert_eq!(report, TickReport::default());
}

#[test]
fn reminder_moments_passing_while_the_app_was_off_are_announced_after_restart() {
    let _guard = test_lock();
    let fixture = refusing_fixture(
        "ligpit-notices-offline-catchup",
        local(0, 2026, 3, 10, 8, 0),
    );
    fixture
        .state
        .set_reminder_notices(true)
        .expect("notices on");
    let sha = seed_paper(
        &fixture.root,
        "Bills/2026/offline.pdf",
        b"invented offline bill",
    );
    fixture.state.rebuild_index().expect("index");
    set_reminder(&fixture.state, &sha, date(2026, 3, 14));
    // The computer was off on 11 March and wakes on 14 March after nine.
    let mut notifier = recording_notifier().0;
    let report = Reminders::with_app_data(&fixture.root, &fixture.app_data)
        .tick(local(0, 2026, 3, 14, 10, 0), &mut notifier)
        .expect("tick after restart");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    let report = Reminders::with_app_data(&fixture.root, &fixture.app_data)
        .tick(local(0, 2026, 3, 14, 10, 5), &mut notifier)
        .expect("once only");
    assert_eq!(report, TickReport::default());
}

#[test]
fn first_hide_hint_uses_reminders_permission_and_shows_once() {
    let _guard = test_lock();
    let fixture = new_fixture_at(
        "ligpit-notices-first-hide-hint",
        local(0, 2026, 3, 14, 8, 0),
        ReminderPermission::Granted,
    );
    assert_eq!(
        fixture
            .state
            .request_notification_permission()
            .expect("permission"),
        ReminderPermission::Granted
    );
    assert!(!fixture.state.first_hide_hint_once());
    assert!(!fixture.app_data.join("login-start-hint").exists());
    fixture
        .state
        .set_reminder_notices(true)
        .expect("notices on");
    let before = fixture.calls.load(Ordering::SeqCst);
    assert!(fixture.state.first_hide_hint_once());
    let notices = recorded(&fixture.notices);
    let hint = notices
        .iter()
        .find(|notice| notice.body == "Ligpit is still running so notices can reach you.")
        .expect("hint shown");
    assert_eq!(hint.title, "Ligpit");
    assert!(fixture.app_data.join("login-start-hint").exists());
    assert!(fixture.calls.load(Ordering::SeqCst) > before);
    let after_first = fixture.calls.load(Ordering::SeqCst);
    assert!(!fixture.state.first_hide_hint_once());
    assert_eq!(fixture.calls.load(Ordering::SeqCst), after_first);

    let denied = new_fixture_at(
        "ligpit-notices-first-hide-denied",
        local(0, 2026, 3, 14, 8, 0),
        ReminderPermission::Denied,
    );
    assert_eq!(
        denied
            .state
            .request_notification_permission()
            .expect("permission"),
        ReminderPermission::Denied
    );
    denied.state.set_reminder_notices(true).expect("notices on");
    assert!(!denied.state.first_hide_hint_once());
    assert!(!denied.app_data.join("login-start-hint").exists());
}
