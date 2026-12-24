//! Measurement and tests for finding missing reminder papers without hashing on the caller's thread.
//! All fixtures are synthetic.

mod common;

use chrono::TimeZone;
use common::{temp_dir, WAIT_TIMEOUT};
use image::DynamicImage;
use ligpit_lib::commands::{AppState, VaultState};
use ligpit_lib::db::{self, Db};
use ligpit_lib::fsops;
use ligpit_lib::metadata;
use ligpit_lib::ocr::{OcrEngine, OcrError, OcrOutput};
use ligpit_lib::reminders::testing::{
    active_searches, pause_next_hash, reset_search_stats, reset_thread_hashes, search_hashes,
    search_walks, thread_hashes,
};
use ligpit_lib::reminders::{Notice, Notifier, Reminders};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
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
