//! Measurement and tests for finding missing reminder papers without hashing on the caller's thread.
//! All fixtures are synthetic.

mod common;

use chrono::TimeZone;
use common::{temp_dir, write_file, WAIT_TIMEOUT};
use image::DynamicImage;
use ligpit_lib::commands::{AppState, VaultState};
use ligpit_lib::db::{self, Db};
use ligpit_lib::fsops;
use ligpit_lib::metadata;
use ligpit_lib::ocr::{OcrEngine, OcrError, OcrOutput};
use ligpit_lib::reminder_settings::ReminderPermission;
use ligpit_lib::reminder_timer::{
    PermissionAsker, ReminderNotificationSystem, TimerEngine, TimerStep,
};
use ligpit_lib::reminders::testing::{
    active_searches, clear_walk_failures, fail_always_hash_open, fail_next_entry_kind,
    fail_next_hash_open, fail_next_hash_read, fail_next_read_dir, fail_next_symlink_metadata,
    pause_next_hash, reset_search_stats, reset_thread_hashes, search_hashes, search_walks,
    thread_hashes,
};
use ligpit_lib::reminders::{Notice, Notifier, Reminders, TickReport};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tempfile::TempDir;

const PAPER_BYTES: u64 = 200_000;

struct QuietEngine;

impl OcrEngine for QuietEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        Err(OcrError::Engine)
    }
}

struct Fixture {
    _temp: TempDir,
    root: PathBuf,
    app_data: PathBuf,
    state: Arc<AppState>,
}

fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn write_sparse_paper(path: &Path, marker: u64, bytes: u64) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("paper dir");
    }
    let mut file = fs::File::create(path).expect("create paper");
    file.write_all(&marker.to_le_bytes()).expect("marker");
    file.set_len(bytes).expect("sparse size");
}

fn date_text(date: chrono::NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

fn today() -> chrono::NaiveDate {
    chrono::Local::now().date_naive()
}

fn due_in(days: i64) -> String {
    let today = today();
    if days >= 0 {
        date_text(today + chrono::Days::new(days as u64))
    } else {
        date_text(today - chrono::Days::new((-days) as u64))
    }
}

fn local_at(
    date: chrono::NaiveDate,
    hour: u32,
    minute: u32,
) -> chrono::DateTime<chrono::FixedOffset> {
    let naive = date.and_hms_opt(hour, minute, 0).expect("local time");
    chrono::Local::now()
        .offset()
        .from_local_datetime(&naive)
        .single()
        .expect("unambiguous local time")
}

fn new_fixture(prefix: &str) -> Fixture {
    let temp = temp_dir(prefix);
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    let state = Arc::new(AppState::new(&app_data, Arc::new(QuietEngine)));
    state.vault_choose(&root).expect("vault chosen");
    Fixture {
        _temp: temp,
        root,
        app_data,
        state,
    }
}

/// Closes the whole app this fixture opened to build the index. Its own
/// reminder timer would otherwise search the same folder beside the test, and
/// on a slow machine find the renamed paper, or send its notice, first.
fn close_app(fixture: &mut Fixture) {
    let unused = fixture._temp.path().join("unused-app-data");
    fixture.state = Arc::new(AppState::new(&unused, Arc::new(QuietEngine)));
}

fn add_paper(fixture: &Fixture, rel: &str, marker: u64, bytes: u64, due: Option<&str>) -> String {
    let path = fixture.root.join(rel);
    write_sparse_paper(&path, marker, bytes);
    let sha = fsops::sha256_file(&path).expect("hash");
    let mut record = metadata::Metadata::new(&sha, rel);
    if let Some(due) = due {
        record.due_date = Some(due.to_string());
        record.state = "pending".to_string();
        // This fixture stands for a reminder created before its lead moment.
        record
            .extra
            .insert("reminderOriginUs".to_string(), serde_json::json!(1));
    }
    metadata::write_metadata(&fixture.root, &record).expect("metadata");
    sha
}

fn rename_paper(fixture: &Fixture, from: &str, to: &str) {
    let target = fixture.root.join(to);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).expect("target dir");
    }
    fs::rename(fixture.root.join(from), target).expect("rename paper");
}

fn metadata_of(fixture: &Fixture, sha: &str) -> metadata::Metadata {
    metadata::read_metadata(&fixture.root, sha)
        .expect("metadata read")
        .expect("metadata present")
}

fn wait_for_search_idle() {
    let started = Instant::now();
    while !(search_walks() > 0 && active_searches() == 0) {
        assert!(
            started.elapsed() < WAIT_TIMEOUT,
            "background search did not settle"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

struct RecordingNotifier {
    notices: Vec<Notice>,
}

impl Notifier for RecordingNotifier {
    fn notify(&mut self, notice: &Notice) -> bool {
        self.notices.push(notice.clone());
        true
    }
}

fn fixture_with_papers(prefix: &str, count: u32, deleted_reminders: u32) -> (Fixture, Vec<String>) {
    let fixture = new_fixture(prefix);
    let due = due_in(5);
    let mut deleted = Vec::new();
    for index in 0..count {
        let rel = format!("Bills/2026/paper-{index:05}.pdf");
        let reminder_due = if index < deleted_reminders {
            Some(due.as_str())
        } else {
            None
        };
        let sha = add_paper(
            &fixture,
            &rel,
            u64::from(index) + 1,
            PAPER_BYTES,
            reminder_due,
        );
        if index < deleted_reminders {
            deleted.push((rel, sha));
        }
    }
    fixture.state.rebuild_index().expect("index rebuild");
    for (rel, _) in &deleted {
        fs::remove_file(fixture.root.join(rel)).expect("delete paper");
    }
    let hashes = deleted.into_iter().map(|(_, sha)| sha).collect();
    (fixture, hashes)
}

#[test]
#[ignore]
fn measure_twenty_missing_papers() {
    let _serial = test_lock();
    let (fixture, hashes) = fixture_with_papers("ligpit-reminders-measure", 3000, 20);
    assert_eq!(hashes.len(), 20);
    let today = date_text(today());
    let started = Instant::now();
    let rows = fixture.state.coming_up(&today).expect("coming up");
    let elapsed = started.elapsed();
    println!(
        "MEASURE coming_up: 3000 papers of {PAPER_BYTES} bytes, 20 deleted; rows {}; elapsed {:?}",
        rows.len(),
        elapsed
    );
    assert!(
        elapsed < Duration::from_secs(300),
        "measurement exceeded hang guard: {elapsed:?}"
    );
}

#[test]
fn lists_and_tick_leave_missing_papers_out_and_do_not_hash_on_the_caller_thread() {
    let _serial = test_lock();
    reset_search_stats();
    reset_thread_hashes();
    let fixture = new_fixture("ligpit-reminders-lists-background");
    let due = due_in(3);
    let keep = add_paper(&fixture, "Bills/2026/keep.pdf", 1, PAPER_BYTES, Some(&due));
    let renamed = add_paper(
        &fixture,
        "Bills/2026/old-renamed.pdf",
        2,
        PAPER_BYTES,
        Some(&due),
    );
    let deleted = add_paper(
        &fixture,
        "Bills/2026/old-deleted.pdf",
        3,
        PAPER_BYTES,
        Some(&due),
    );
    fixture.state.rebuild_index().expect("index");
    rename_paper(
        &fixture,
        "Bills/2026/old-renamed.pdf",
        "Bills/2026/new-renamed.pdf",
    );
    fs::remove_file(fixture.root.join("Bills/2026/old-deleted.pdf")).expect("delete");
    let _ = deleted;

    reset_search_stats();
    reset_thread_hashes();
    let rows = fixture
        .state
        .coming_up(date_text(today()))
        .expect("coming up");
    assert_eq!(rows.len(), 1, "the visible reminder stays");
    assert_eq!(rows[0].sha256, keep);
    assert_eq!(
        thread_hashes(),
        0,
        "opening lists must not hash on the caller's thread"
    );
    wait_for_search_idle();
    let started = Instant::now();
    let rows = loop {
        let rows = fixture
            .state
            .list_reminders(date_text(today()))
            .expect("list");
        if rows.len() == 2 {
            break rows;
        }
        assert!(
            started.elapsed() < WAIT_TIMEOUT,
            "found paper shows on the next call"
        );
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(thread_hashes(), 0);
    let found = rows
        .iter()
        .find(|row| row.sha256 == renamed)
        .expect("renamed reminder");
    assert_eq!(found.path, "Bills/2026/new-renamed.pdf");

    // The timer leaves missing papers out and does not hash on its caller's thread either.
    let timer_fixture = new_fixture("ligpit-reminders-tick-background");
    let overdue = due_in(-1);
    let timer_sha = add_paper(
        &timer_fixture,
        "Bills/2026/old-tick.pdf",
        7,
        PAPER_BYTES,
        Some(&overdue),
    );
    timer_fixture.state.rebuild_index().expect("index");
    rename_paper(
        &timer_fixture,
        "Bills/2026/old-tick.pdf",
        "Bills/2026/new-tick.pdf",
    );
    let db = Arc::new(Db::open_at(db::index_path(&timer_fixture.app_data)).expect("db"));
    let mut reminders = Reminders::with_papers(&timer_fixture.root, db);
    let now = local_at(today(), 9, 5);
    reset_search_stats();
    reset_thread_hashes();
    let mut notifier = RecordingNotifier {
        notices: Vec::new(),
    };
    let report = reminders.tick(now, &mut notifier).expect("tick");
    assert_eq!(
        report.notices, 0,
        "missing paper is left out before it is found"
    );
    assert_eq!(
        thread_hashes(),
        0,
        "tick must not hash on its caller's thread"
    );
    wait_for_search_idle();
    let started = Instant::now();
    let report = loop {
        let report = reminders.tick(now, &mut notifier).expect("tick");
        if report.notices == 1 {
            break report;
        }
        assert_eq!(report.notices, 0, "no notice before the paper is found");
        assert!(
            started.elapsed() < WAIT_TIMEOUT,
            "found paper is announced on the next tick"
        );
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(thread_hashes(), 0);
    assert_eq!(report.notices, 1);
    assert_eq!(notifier.notices.len(), 1);
    assert!(notifier.notices[0]
        .items
        .iter()
        .any(|item| item.sha256 == timer_sha));
}

#[test]
fn background_search_walks_once_for_all_missing_and_compares_size_before_hashing() {
    let _serial = test_lock();
    let fixture = new_fixture("ligpit-reminders-size");
    let due = due_in(4);
    let first = add_paper(
        &fixture,
        "Bills/2026/z-old-1.pdf",
        1,
        PAPER_BYTES,
        Some(&due),
    );
    let second = add_paper(
        &fixture,
        "Bills/2026/z-old-2.pdf",
        2,
        PAPER_BYTES,
        Some(&due),
    );
    let _small = add_paper(&fixture, "Bills/2026/m-small.pdf", 3, 1000, None);
    fixture.state.rebuild_index().expect("index");
    rename_paper(
        &fixture,
        "Bills/2026/z-old-1.pdf",
        "Bills/2026/z-found-1.pdf",
    );
    rename_paper(
        &fixture,
        "Bills/2026/z-old-2.pdf",
        "Bills/2026/z-found-2.pdf",
    );
    for marker in 101..=103 {
        write_sparse_paper(
            &fixture.root.join(format!("Bills/2026/a-same-{marker}.pdf")),
            marker,
            PAPER_BYTES,
        );
    }
    write_sparse_paper(&fixture.root.join("Bills/2026/b-small.pdf"), 104, 100_000);
    write_sparse_paper(&fixture.root.join("Bills/2026/c-large.pdf"), 105, 300_000);

    reset_search_stats();
    let rows = fixture
        .state
        .coming_up(date_text(today()))
        .expect("coming up");
    assert!(rows.is_empty(), "both missing papers are left out");
    wait_for_search_idle();
    assert_eq!(
        search_walks(),
        1,
        "all missing papers are looked for in one walk"
    );
    assert_eq!(
        search_hashes(),
        5,
        "only the two targets and three same-size decoys are hashed; different sizes are skipped"
    );
    let rows = fixture
        .state
        .coming_up(date_text(today()))
        .expect("coming up");
    assert_eq!(rows.len(), 2);
    let paths: Vec<&str> = rows.iter().map(|row| row.path.as_str()).collect();
    assert!(paths.contains(&"Bills/2026/z-found-1.pdf"));
    assert!(paths.contains(&"Bills/2026/z-found-2.pdf"));
    let _ = (first, second);
}

#[test]
fn missing_paper_is_not_searched_again_until_the_folder_changes_or_opens_again_and_found_paper_updates(
) {
    let _serial = test_lock();
    let fixture = new_fixture("ligpit-reminders-negative");
    let due = due_in(5);
    let found = add_paper(
        &fixture,
        "Bills/2026/old-found.pdf",
        1,
        PAPER_BYTES,
        Some(&due),
    );
    let deleted = add_paper(
        &fixture,
        "Bills/2026/old-deleted.pdf",
        2,
        PAPER_BYTES,
        Some(&due),
    );
    fixture.state.rebuild_index().expect("index");
    let deleted_bytes = fs::read(fixture.root.join("Bills/2026/old-deleted.pdf")).expect("read");
    rename_paper(
        &fixture,
        "Bills/2026/old-found.pdf",
        "Bills/2026/new-found.pdf",
    );
    fs::remove_file(fixture.root.join("Bills/2026/old-deleted.pdf")).expect("delete");
    let _ = deleted;

    reset_search_stats();
    let rows = fixture
        .state
        .coming_up(date_text(today()))
        .expect("coming up");
    assert!(rows.is_empty());
    wait_for_search_idle();
    assert_eq!(search_walks(), 1);
    let rows = fixture
        .state
        .coming_up(date_text(today()))
        .expect("coming up");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].sha256, found);
    assert_eq!(rows[0].path, "Bills/2026/new-found.pdf");
    assert_eq!(
        metadata_of(&fixture, &found).last_known_rel_path,
        "Bills/2026/new-found.pdf"
    );
    // The index row was updated too: the next call resolves it without another walk.
    let rows = fixture
        .state
        .list_reminders(date_text(today()))
        .expect("list");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].path, "Bills/2026/new-found.pdf");
    assert_eq!(
        search_walks(),
        1,
        "a paper not found, or already found, is not searched again on the next call"
    );

    // Opening the folder again picks up a paper that came back in the meantime.
    fs::write(fixture.root.join("Bills/2026/restored.pdf"), deleted_bytes).expect("restore paper");
    // The first Ligpit closes before the second opens, as the app itself does.
    let Fixture {
        _temp,
        root,
        app_data,
        state,
    } = fixture;
    assert_eq!(Arc::strong_count(&state), 1, "nothing else keeps it open");
    drop(state);
    let reopened = Arc::new(AppState::new(&app_data, Arc::new(QuietEngine)));
    reopened.vault_use_existing(&root).expect("reopen");
    let rows = reopened.coming_up(date_text(today())).expect("coming up");
    assert_eq!(rows.len(), 2);
    let paths: Vec<&str> = rows.iter().map(|row| row.path.as_str()).collect();
    assert!(paths.contains(&"Bills/2026/new-found.pdf"));
    assert!(paths.contains(&"Bills/2026/restored.pdf"));
    drop(reopened);
}

struct GrantedAsker;

impl PermissionAsker for GrantedAsker {
    fn request_permission(&self) -> ReminderPermission {
        ReminderPermission::Granted
    }
}

struct SharedNotices(Arc<Mutex<Vec<Notice>>>);

impl Notifier for SharedNotices {
    fn notify(&mut self, notice: &Notice) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(notice.clone());
        true
    }
}

fn due_day_settings(app_data: &Path) {
    write_file(
        &app_data.join("reminder-settings.json"),
        br#"{"version":1,"notices":true,"times":{"bills":[{"days":0}],"warranties":[{"days":0}],"ids":[{"days":0}],"passports":[{"days":0}],"medical":[{"days":0}],"important":[{"days":0}]}}"#,
    );
}

struct TimerHarness {
    fixture: Fixture,
    engine: TimerEngine,
    notices: Arc<Mutex<Vec<Notice>>>,
    sha: String,
    now: chrono::DateTime<chrono::FixedOffset>,
    early_notices: usize,
}

fn renamed_timer_harness(prefix: &str, marker: u64) -> TimerHarness {
    let mut fixture = new_fixture(prefix);
    let due = date_text(today());
    let sha = add_paper(
        &fixture,
        "Bills/2026/old-locked.pdf",
        marker,
        PAPER_BYTES,
        Some(&due),
    );
    fixture.state.rebuild_index().expect("index");
    close_app(&mut fixture);
    rename_paper(
        &fixture,
        "Bills/2026/old-locked.pdf",
        "Bills/2026/new-locked.pdf",
    );
    due_day_settings(&fixture.app_data);
    let db = Db::open(&fixture.app_data).expect("open index for reminders");
    let book = Reminders::with_app_data_and_papers(&fixture.root, &fixture.app_data, db);
    let reminders = Arc::new(Mutex::new(book));
    let notices = Arc::new(Mutex::new(Vec::new()));
    let system = ReminderNotificationSystem::new(
        Box::new(SharedNotices(Arc::clone(&notices))),
        Box::new(GrantedAsker),
    );
    let engine = TimerEngine::new(
        fixture.root.clone(),
        fixture.app_data.clone(),
        reminders,
        system,
    );
    TimerHarness {
        fixture,
        engine,
        notices,
        sha,
        now: local_at(today(), 9, 0),
        early_notices: 0,
    }
}

impl TimerHarness {
    fn new_path(&self) -> PathBuf {
        self.fixture.root.join("Bills/2026/new-locked.pdf")
    }

    fn run_to_idle(&mut self) {
        reset_search_stats();
        // The background search can already be done before this step looks for
        // papers, and then the notice comes in this step instead of the next.
        self.early_notices += self.engine.step(self.now).notices;
        wait_for_search_idle();
    }

    /// The next step, with any notice that already came in `run_to_idle`, so a
    /// reminder that comes twice is still counted twice.
    fn next_step(&mut self) -> TimerStep {
        let mut step = self.engine.step(self.now);
        step.notices += std::mem::take(&mut self.early_notices);
        step
    }
}

#[test]
fn timer_keeps_waking_while_a_renamed_reminder_is_being_found() {
    let _serial = test_lock();
    let mut fixture = new_fixture("ligpit-reminders-search-timer");
    let due = date_text(today());
    let sha = add_paper(
        &fixture,
        "Bills/2026/old-search-timer.pdf",
        701,
        PAPER_BYTES,
        Some(&due),
    );
    fixture.state.rebuild_index().expect("index");
    close_app(&mut fixture);
    rename_paper(
        &fixture,
        "Bills/2026/old-search-timer.pdf",
        "Bills/2026/new-search-timer.pdf",
    );
    due_day_settings(&fixture.app_data);
    let db = Db::open(&fixture.app_data).expect("open index for reminders");
    let book = Reminders::with_app_data_and_papers(&fixture.root, &fixture.app_data, db);
    let reminders = Arc::new(Mutex::new(book));
    let notices = Arc::new(Mutex::new(Vec::new()));
    let system = ReminderNotificationSystem::new(
        Box::new(SharedNotices(Arc::clone(&notices))),
        Box::new(GrantedAsker),
    );
    let mut engine = TimerEngine::new(
        fixture.root.clone(),
        fixture.app_data.clone(),
        reminders,
        system,
    );
    let pause = pause_next_hash();
    let now = local_at(today(), 9, 0);
    let step = engine.step(now);
    assert_eq!(step.notices, 0);
    assert!(
        step.wait.is_some(),
        "the timer must not sleep forever while the renamed paper is being searched for"
    );
    let wait = step.wait.expect("search retry wait");
    assert!(
        wait > std::time::Duration::ZERO && wait <= std::time::Duration::from_secs(30),
        "search retry must be short but not a busy spin: {wait:?}"
    );
    assert!(
        pause.wait_started(WAIT_TIMEOUT),
        "background search should reach the paused hash"
    );
    pause.release();
    let deadline = std::time::Instant::now() + WAIT_TIMEOUT;
    while active_searches() > 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(active_searches(), 0, "background search should finish");
    let notice_deadline = std::time::Instant::now() + WAIT_TIMEOUT;
    let mut fired = None;
    while std::time::Instant::now() < notice_deadline {
        let step = engine.step(now);
        if step.notices > 0 {
            fired = Some(step);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let step = fired.expect("once the renamed paper is found, the waiting reminder fires");
    assert_eq!(step.notices, 1);
    assert_eq!(step.reminders, 1);
    let recorded = notices
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].items[0].sha256, sha);
    assert_eq!(
        metadata_of(&fixture, &sha).last_known_rel_path,
        "Bills/2026/new-search-timer.pdf"
    );
    let _ = TickReport::default();
}

#[test]
fn renamed_reminder_comes_when_folder_listing_fails_once() {
    let _serial = test_lock();
    clear_walk_failures();
    let mut h = renamed_timer_harness("ligpit-reminders-fail-read-dir", 711);
    fail_next_read_dir(
        &h.fixture.root.join("Bills").join("2026"),
        std::io::ErrorKind::PermissionDenied,
    );
    h.run_to_idle();
    let step = h.next_step();
    assert_eq!(
        step.notices, 1,
        "a folder that could not be listed once must not mark its paper gone"
    );
    assert_eq!(h.notices.lock().unwrap().len(), 1);
    clear_walk_failures();
}

#[test]
fn renamed_reminder_comes_when_entry_kind_fails_once() {
    let _serial = test_lock();
    clear_walk_failures();
    let mut h = renamed_timer_harness("ligpit-reminders-fail-entry-kind", 712);
    fail_next_entry_kind(&h.new_path(), std::io::ErrorKind::PermissionDenied);
    h.run_to_idle();
    let step = h.next_step();
    assert_eq!(
        step.notices, 1,
        "an entry that could not be inspected once must not mark its paper gone"
    );
    assert_eq!(h.notices.lock().unwrap().len(), 1);
    clear_walk_failures();
}

#[test]
fn renamed_reminder_comes_when_file_metadata_fails_once() {
    let _serial = test_lock();
    clear_walk_failures();
    let mut h = renamed_timer_harness("ligpit-reminders-fail-metadata", 713);
    fail_next_symlink_metadata(&h.new_path(), std::io::ErrorKind::PermissionDenied);
    h.run_to_idle();
    let step = h.next_step();
    assert_eq!(
        step.notices, 1,
        "a file whose details could not be read once must not be marked gone"
    );
    assert_eq!(h.notices.lock().unwrap().len(), 1);
    clear_walk_failures();
}

#[test]
fn renamed_reminder_comes_when_hash_open_fails_once() {
    let _serial = test_lock();
    clear_walk_failures();
    let mut h = renamed_timer_harness("ligpit-reminders-fail-hash-open", 714);
    fail_next_hash_open(&h.new_path(), std::io::ErrorKind::PermissionDenied);
    h.run_to_idle();
    let step = h.next_step();
    assert_eq!(
        step.notices, 1,
        "a file locked for a moment while opening must not be marked gone"
    );
    assert_eq!(h.notices.lock().unwrap().len(), 1);
    clear_walk_failures();
}

#[test]
fn renamed_reminder_comes_when_hash_read_fails_once() {
    let _serial = test_lock();
    clear_walk_failures();
    let mut h = renamed_timer_harness("ligpit-reminders-fail-hash-read", 715);
    fail_next_hash_read(&h.new_path(), std::io::ErrorKind::PermissionDenied);
    h.run_to_idle();
    let step = h.next_step();
    assert_eq!(
        step.notices, 1,
        "a file locked for a moment while reading must not be marked gone"
    );
    assert_eq!(h.notices.lock().unwrap().len(), 1);
    clear_walk_failures();
}

#[test]
fn renamed_reminder_comes_when_found_path_cannot_be_saved_once() {
    let _serial = test_lock();
    clear_walk_failures();
    let mut h = renamed_timer_harness("ligpit-reminders-fail-found-write", 716);
    let target = metadata::metadata_path(&h.fixture.root, &h.sha);
    let attempts = Arc::new(AtomicUsize::new(0));
    let hook_attempts = Arc::clone(&attempts);
    metadata::testing::set_replace_hook(move |path| {
        if path != target {
            return None;
        }
        if hook_attempts.fetch_add(1, Ordering::SeqCst) == 0 {
            Some(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "injected details write failure",
            ))
        } else {
            None
        }
    });
    h.run_to_idle();
    let step = h.next_step();
    metadata::testing::clear_replace_hook();
    assert_eq!(
        step.notices, 1,
        "a found paper whose saved path could not be written once must still fire"
    );
    assert_eq!(h.notices.lock().unwrap().len(), 1);
    assert!(
        attempts.load(Ordering::SeqCst) >= 2,
        "the write was tried again"
    );
    clear_walk_failures();
}

#[test]
fn unreadable_file_does_not_hold_back_another_renamed_reminder() {
    let _serial = test_lock();
    clear_walk_failures();
    let mut h = renamed_timer_harness("ligpit-reminders-unreadable-other", 718);
    let blocker = h.fixture.root.join("Bills/2026/a-unreadable.pdf");
    write_sparse_paper(&blocker, 718, PAPER_BYTES);
    fail_always_hash_open(&blocker, std::io::ErrorKind::PermissionDenied);
    h.run_to_idle();
    let step = h.next_step();
    assert_eq!(
        step.notices, 1,
        "an unrelated unreadable file must not hold back another reminder"
    );
    assert_eq!(h.notices.lock().unwrap().len(), 1);
    clear_walk_failures();
}

#[test]
fn renamed_reminder_comes_when_entry_kind_says_missing_once() {
    let _serial = test_lock();
    clear_walk_failures();
    let mut h = renamed_timer_harness("ligpit-reminders-missing-entry-kind", 719);
    fail_next_entry_kind(&h.new_path(), std::io::ErrorKind::NotFound);
    h.run_to_idle();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut fired = 0;
    while std::time::Instant::now() < deadline {
        let step = h.next_step();
        if step.notices > 0 {
            fired = step.notices;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        fired, 1,
        "an entry that says missing during one walk must not be marked gone"
    );
    assert_eq!(h.notices.lock().unwrap().len(), 1);
    clear_walk_failures();
}

#[test]
fn renamed_reminder_comes_when_file_metadata_says_missing_once() {
    let _serial = test_lock();
    clear_walk_failures();
    let mut h = renamed_timer_harness("ligpit-reminders-missing-metadata", 720);
    fail_next_symlink_metadata(&h.new_path(), std::io::ErrorKind::NotFound);
    h.run_to_idle();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut fired = 0;
    while std::time::Instant::now() < deadline {
        let step = h.next_step();
        if step.notices > 0 {
            fired = step.notices;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        fired, 1,
        "a file whose details say missing during one walk must not be marked gone"
    );
    assert_eq!(h.notices.lock().unwrap().len(), 1);
    clear_walk_failures();
}

#[test]
fn renamed_reminder_comes_when_listed_folder_says_missing_once() {
    let _serial = test_lock();
    clear_walk_failures();
    let mut h = renamed_timer_harness("ligpit-reminders-missing-listed-folder", 721);
    fail_next_read_dir(
        &h.fixture.root.join("Bills").join("2026"),
        std::io::ErrorKind::NotFound,
    );
    h.run_to_idle();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut fired = 0;
    while std::time::Instant::now() < deadline {
        let step = h.next_step();
        if step.notices > 0 {
            fired = step.notices;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        fired, 1,
        "a listed folder that says missing during one walk must not mark its paper gone"
    );
    assert_eq!(h.notices.lock().unwrap().len(), 1);
    clear_walk_failures();
}

#[test]
fn lasting_lock_keeps_search_pending_with_longer_timer_waits() {
    let _serial = test_lock();
    clear_walk_failures();
    let mut h = renamed_timer_harness("ligpit-reminders-lock-backoff", 717);
    fail_always_hash_open(&h.new_path(), std::io::ErrorKind::PermissionDenied);
    let expected_waits = [5, 10, 20, 40, 80, 160, 300, 300];
    for (step_index, seconds) in expected_waits.into_iter().enumerate() {
        reset_search_stats();
        let step = h.engine.step(h.now);
        assert_eq!(step.notices, 0, "locked paper did not fire yet");
        assert_eq!(
            step.wait,
            Some(Duration::from_secs(seconds)),
            "wait after attempt {step_index}"
        );
        wait_for_search_idle();
        assert_eq!(
            search_walks(),
            1,
            "one walk per timer step while the lock lasts"
        );
    }
    clear_walk_failures();
    h.run_to_idle();
    let step = h.next_step();
    assert_eq!(
        step.notices, 1,
        "the waiting reminder fires once the lasting lock clears"
    );
    assert_eq!(h.notices.lock().unwrap().len(), 1);
    assert_eq!(
        metadata_of(&h.fixture, &h.sha).last_known_rel_path,
        "Bills/2026/new-locked.pdf"
    );
    clear_walk_failures();
}

#[test]
fn folder_returning_after_missing_finds_a_renamed_reminder_without_reopening() {
    let _serial = test_lock();
    let fixture = new_fixture("ligpit-reminders-folder-return-search");
    let due = date_text(today());
    let sha = add_paper(
        &fixture,
        "Bills/2026/old-folder-return.pdf",
        702,
        PAPER_BYTES,
        Some(&due),
    );
    fixture.state.rebuild_index().expect("index");
    let detached = fixture.root.with_file_name("Detached Vault");
    fs::rename(&fixture.root, &detached).expect("unplug vault");
    let rows = fixture
        .state
        .coming_up(date_text(today()))
        .expect("coming up while away");
    assert!(rows.is_empty());
    fs::rename(
        detached.join("Bills/2026/old-folder-return.pdf"),
        detached.join("Bills/2026/new-folder-return.pdf"),
    )
    .expect("rename paper while folder is away");
    fs::rename(&detached, &fixture.root).expect("plug vault back");
    let status = fixture.state.vault_status();
    assert_eq!(status.state, VaultState::Ready);
    let deadline = std::time::Instant::now() + WAIT_TIMEOUT;
    let mut found = Vec::new();
    while std::time::Instant::now() < deadline {
        found = fixture
            .state
            .coming_up(date_text(today()))
            .expect("coming up after return");
        if !found.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(
        found.len(),
        1,
        "the reminder should reappear after the folder returns"
    );
    assert_eq!(found[0].sha256, sha);
    assert_eq!(found[0].path, "Bills/2026/new-folder-return.pdf");
}

#[test]
fn one_paper_search_compares_size_first_for_writes() {
    let _serial = test_lock();
    let fixture = new_fixture("ligpit-reminders-one-paper-size");
    let sha = add_paper(&fixture, "Bills/2026/z-target.pdf", 1, PAPER_BYTES, None);
    fixture.state.rebuild_index().expect("index");
    rename_paper(
        &fixture,
        "Bills/2026/z-target.pdf",
        "Bills/2026/z-found.pdf",
    );
    for marker in 201..=202 {
        write_sparse_paper(
            &fixture.root.join(format!("Bills/2026/a-same-{marker}.pdf")),
            marker,
            PAPER_BYTES,
        );
    }
    write_sparse_paper(&fixture.root.join("Bills/2026/b-small.pdf"), 203, 100_000);
    write_sparse_paper(&fixture.root.join("Bills/2026/c-large.pdf"), 204, 300_000);

    reset_search_stats();
    let due = due_in(6);
    fixture
        .state
        .set_reminder(&sha, &due, Some("Keep me"))
        .expect("set reminder finds the renamed paper");
    assert_eq!(search_walks(), 1);
    assert_eq!(
        search_hashes(),
        3,
        "only same-size files are hashed by the one-paper search"
    );
    assert_eq!(
        metadata_of(&fixture, &sha).last_known_rel_path,
        "Bills/2026/z-found.pdf"
    );
    let rows = fixture
        .state
        .list_reminders(date_text(today()))
        .expect("list");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].path, "Bills/2026/z-found.pdf");
}

#[test]
fn one_paper_search_for_each_write_command_keeps_the_found_path() {
    let _serial = test_lock();
    let due = due_in(10);
    let until = due_in(20);
    for op in ["snooze", "done", "undo_done", "undo_snooze"] {
        let fixture = new_fixture(&format!("ligpit-reminders-write-{op}"));
        let old = "Bills/2026/old.pdf";
        let sha = add_paper(&fixture, old, 1, 1000, Some(&due));
        fixture.state.rebuild_index().expect("index");
        if op == "undo_done" {
            fixture.state.done_reminder(&sha).expect("done first");
        } else if op == "undo_snooze" {
            let today_text = date_text(today());
            fixture
                .state
                .snooze_reminder(&sha, &until)
                .expect("snooze first");
            let _ = today_text;
        }
        let new_rel = format!("Bills/2026/new-{op}.pdf");
        rename_paper(&fixture, old, &new_rel);
        reset_search_stats();
        match op {
            "snooze" => fixture.state.snooze_reminder(&sha, &until).expect("snooze"),
            "done" => fixture.state.done_reminder(&sha).expect("done"),
            "undo_done" => fixture.state.undo_done(&sha).expect("undo done"),
            "undo_snooze" => fixture.state.undo_snooze(&sha).expect("undo snooze"),
            _ => unreachable!(),
        }
        assert_eq!(search_walks(), 1, "{op} searches for the one paper");
        assert_eq!(
            metadata_of(&fixture, &sha).last_known_rel_path,
            new_rel,
            "{op} records the found path"
        );
    }
}

#[test]
fn write_search_does_not_hold_the_reminders_lock_while_hashing() {
    let _serial = test_lock();
    let fixture = new_fixture("ligpit-reminders-lock");
    let sha = add_paper(&fixture, "Bills/2026/z-target.pdf", 1, PAPER_BYTES, None);
    fixture.state.rebuild_index().expect("index");
    rename_paper(
        &fixture,
        "Bills/2026/z-target.pdf",
        "Bills/2026/z-found.pdf",
    );
    let pause = pause_next_hash();
    let state = Arc::clone(&fixture.state);
    let sha_thread = sha.clone();
    let due = due_in(7);
    let worker = std::thread::spawn(move || state.set_reminder(&sha_thread, &due, None));
    assert!(
        pause.wait_started(WAIT_TIMEOUT),
        "one-paper search reached the paused hash"
    );
    let list_state = Arc::clone(&fixture.state);
    let today_text = date_text(today());
    let started = Instant::now();
    let rows = list_state
        .coming_up(&today_text)
        .expect("coming up while writing");
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(2),
        "coming up waited for the reminders lock while hashing: {elapsed:?}"
    );
    assert!(rows.is_empty());
    pause.release();
    worker.join().expect("write thread").expect("set reminder");
    wait_for_search_idle();
    assert_eq!(
        metadata_of(&fixture, &sha).last_known_rel_path,
        "Bills/2026/z-found.pdf"
    );
}

#[test]
fn switching_or_closing_the_folder_stops_the_background_search_promptly() {
    let _serial = test_lock();
    let fixture = new_fixture("ligpit-reminders-stop");
    let due = due_in(5);
    let sha = add_paper(&fixture, "Bills/2026/old.pdf", 1, PAPER_BYTES, Some(&due));
    fixture.state.rebuild_index().expect("index");
    rename_paper(&fixture, "Bills/2026/old.pdf", "Bills/2026/new.pdf");
    reset_search_stats();
    let pause = pause_next_hash();
    let rows = fixture
        .state
        .coming_up(date_text(today()))
        .expect("coming up");
    assert!(rows.is_empty());
    assert!(
        pause.wait_started(WAIT_TIMEOUT),
        "background search reached the paused hash"
    );
    let other_root = fixture.root.parent().expect("temp").join("OtherVault");
    let started = Instant::now();
    fixture
        .state
        .vault_choose(&other_root)
        .expect("switch vault");
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(2),
        "switching folders did not stop the search promptly: {elapsed:?}"
    );
    assert_eq!(active_searches(), 0);
    pause.release();
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(
        metadata_of(&fixture, &sha).last_known_rel_path,
        "Bills/2026/old.pdf",
        "a stopped search does not update the closed folder"
    );
    assert_eq!(fixture.state.vault_status().state, VaultState::Ready);
}
