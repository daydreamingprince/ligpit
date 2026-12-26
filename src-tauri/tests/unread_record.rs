//! A record that cannot be read for a moment must not look missing.
//! All fixtures are invented.

mod common;

use common::{read_file, temp_dir, write_file};
use image::DynamicImage;
use ligpit_lib::commands::{AppState, FileEdits};
use ligpit_lib::db::Db;
use ligpit_lib::fsops;
use ligpit_lib::metadata::testing as meta_testing;
use ligpit_lib::metadata::{self, Metadata, OcrRecord};
use ligpit_lib::money::{self, DocKind, MoneyDirection, MoneyRecord, MoneySource};
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use ligpit_lib::qr::{self, Marks, QrKind, QrRecord, QR_RECORD_VERSION};
use ligpit_lib::search;
use ligpit_lib::vault;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

static TEST_LOCK: Mutex<()> = Mutex::new(());

struct ReadHookGuard;

impl Drop for ReadHookGuard {
    fn drop(&mut self) {
        meta_testing::clear_read_hook();
    }
}

fn fail_next_for(path: &Path, times: usize) -> ReadHookGuard {
    let path = path.to_path_buf();
    let seen = AtomicUsize::new(0);
    meta_testing::set_read_hook(move |candidate| {
        if candidate == path && seen.fetch_add(1, Ordering::SeqCst) < times {
            Some(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "invented temporary sharing lock",
            ))
        } else {
            None
        }
    });
    ReadHookGuard
}

fn fail_until_cleared(path: &Path) -> ReadHookGuard {
    let path = path.to_path_buf();
    meta_testing::set_read_hook(move |candidate| {
        if candidate == path {
            Some(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "invented lasting sharing lock",
            ))
        } else {
            None
        }
    });
    ReadHookGuard
}

struct Fixture {
    _temp: tempfile::TempDir,
    vault: PathBuf,
    app_data: PathBuf,
    rel: String,
    sha: String,
    paper_bytes: Vec<u8>,
}

fn fixture(prefix: &str, rel: &str) -> Fixture {
    let temp = temp_dir(prefix);
    let vault = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    vault::create_vault(&vault).expect("vault");
    let paper_bytes = b"invented paper bytes for unread record test".to_vec();
    let path = vault.join(rel);
    write_file(&path, &paper_bytes);
    let sha = fsops::sha256_file(&path).expect("hash paper");
    Fixture {
        _temp: temp,
        vault,
        app_data,
        rel: rel.to_string(),
        sha,
        paper_bytes,
    }
}

fn metadata_for(fx: &Fixture, store: &str, item: &str, due: &str, note: &str) -> Metadata {
    Metadata {
        version: 1,
        sha256: fx.sha.clone(),
        last_known_rel_path: fx.rel.clone(),
        store: Some(store.to_string()),
        item: Some(item.to_string()),
        date: Some("2026-03-14".to_string()),
        due_date: Some(due.to_string()),
        reminder_note: Some(note.to_string()),
        state: "pending".to_string(),
        snoozed_until: None,
        filed_at_us: None,
        rotated_deg: None,
        extra: Default::default(),
    }
}

fn ocr_record(text: &str) -> OcrRecord {
    OcrRecord {
        engine: Some("vision".to_string()),
        state: "done".to_string(),
        text: text.to_string(),
    }
}

fn money_record(fx: &Fixture, total_minor: &str) -> MoneyRecord {
    let mut record = MoneyRecord::new(&fx.sha, &fx.rel, DocKind::Receipt, MoneySource::Typed);
    record.total_minor = Some(total_minor.to_string());
    record.places = 2;
    record.currency = Some("PHP".to_string());
    record.money_direction = Some(MoneyDirection::Out);
    record
}

fn open_db(fx: &Fixture) -> Db {
    Db::open(&fx.app_data).expect("db open")
}

fn single_row(db: &Db) -> ligpit_lib::db::FileRow {
    let rows = db.files().expect("files");
    assert_eq!(rows.len(), 1, "one paper in the index");
    rows.into_iter().next().expect("row")
}

fn tiny_png() -> Vec<u8> {
    let mut bytes = Vec::new();
    DynamicImage::new_rgba8(8, 8)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .expect("tiny png");
    bytes
}

#[test]
fn unread_ocr_record_is_not_deleted_by_undo_import() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-unread-undo-import", "Receipts/2026/invented.pdf");
    let source = fx._temp.path().join("source.png");
    write_file(&source, &tiny_png());
    let state = AppState::new(&fx.app_data, Arc::new(FixedEngine));
    state.vault_use_existing(&fx.vault).expect("vault opens");
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    assert_eq!(imported.len(), 1);
    let id = imported[0].id.expect("imported id");
    let sha = imported[0].sha256.clone().expect("imported sha");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(10)));
    metadata::write_ocr_record(&fx.vault, &sha, &ocr_record("SAVED WORDS"))
        .expect("ocr record for imported paper");
    let ocr_file = metadata::ocr_path(&fx.vault, &sha);
    let before = read_file(&ocr_file);
    let hook = fail_until_cleared(&ocr_file);
    let undone = state.undo_import(vec![id]).expect("undo import");
    assert_eq!(undone.removed, vec![id]);
    assert_eq!(
        read_file(&ocr_file),
        before,
        "undo import must not delete an unread OCR record"
    );
    drop(hook);
    assert_eq!(read_file(&ocr_file), before);
    assert!(metadata::read_ocr_record(&fx.vault, &sha)
        .expect("ocr read after release")
        .is_some());
}

#[test]
fn temporary_metadata_read_failure_is_retried_on_first_open_and_rebuild() {
    for rebuild in [false, true] {
        let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let fx = fixture(
            if rebuild {
                "ligpit-unread-meta-rebuild"
            } else {
                "ligpit-unread-meta-first"
            },
            "Receipts/2026/invented.pdf",
        );
        metadata::write_metadata(
            &fx.vault,
            &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
        )
        .expect("metadata");
        money::write(&fx.vault, &money_record(&fx, "4210")).expect("money");
        metadata::write_ocr_record(&fx.vault, &fx.sha, &ocr_record("HARDWARE SAVED WORDS"))
            .expect("ocr");
        let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
        let before = read_file(&metadata_file);
        let hook = fail_next_for(&metadata_file, 1);
        let db = open_db(&fx);
        let report = if rebuild {
            vault::rebuild_index(&fx.vault, &db).expect("rebuild")
        } else {
            vault::reconcile_index(&fx.vault, &db).expect("reconcile")
        };
        drop(hook);
        assert!(report.complete, "one short failure should be retried");
        let row = single_row(&db);
        assert_eq!(row.shelf.as_deref(), Some("Receipts"));
        assert_eq!(row.year, Some(2026));
        assert_eq!(row.store_text.as_deref(), Some("Acme Hardware"));
        assert_eq!(row.due_date.as_deref(), Some("2026-04-01"));
        assert_eq!(row.reminder_note.as_deref(), Some("Return by"));
        assert_eq!(db.reminders().expect("reminders").len(), 1);
        assert_eq!(search::search(&db, "HARDWARE").expect("search").len(), 1);
        let amount = money::read(&fx.vault, &fx.sha).expect("money read");
        assert_eq!(amount.expect("money").total_minor.as_deref(), Some("4210"));
        assert_eq!(read_file(&metadata_file), before, "record bytes stay");
        assert!(metadata::read_metadata(&fx.vault, &fx.sha)
            .expect("metadata read")
            .is_some());
    }
}

#[test]
fn temporary_metadata_read_failure_is_retried_on_reopen_with_changed_record() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-unread-meta-reopen", "Receipts/2026/invented.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Old Store", "Old Item", "2026-04-01", "Old note"),
    )
    .expect("old metadata");
    money::write(&fx.vault, &money_record(&fx, "4210")).expect("money");
    metadata::write_ocr_record(&fx.vault, &fx.sha, &ocr_record("SAVED WORDS")).expect("ocr");
    let db = open_db(&fx);
    vault::reconcile_index(&fx.vault, &db).expect("initial reconcile");

    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "New Store", "New Item", "2026-09-01", "New note"),
    )
    .expect("changed metadata");
    let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
    let changed = read_file(&metadata_file);
    let hook = fail_next_for(&metadata_file, 1);
    let report = vault::reconcile_index(&fx.vault, &db).expect("reconcile");
    drop(hook);
    assert!(report.complete, "one short failure should be retried");
    let row = single_row(&db);
    assert_eq!(row.store_text.as_deref(), Some("New Store"));
    assert_eq!(row.item_text.as_deref(), Some("New Item"));
    assert_eq!(row.reminder_note.as_deref(), Some("New note"));
    let reminders = db.reminders().expect("reminders");
    assert_eq!(reminders.len(), 1);
    assert_eq!(reminders[0].note.as_deref(), Some("New note"));
    assert_eq!(reminders[0].due_date, "2026-09-01");
    assert_eq!(
        money::read(&fx.vault, &fx.sha)
            .expect("money read")
            .expect("money")
            .total_minor
            .as_deref(),
        Some("4210")
    );
    assert_eq!(search::search(&db, "SAVED").expect("search").len(), 1);
    assert_eq!(read_file(&metadata_file), changed, "record bytes stay");
}

#[test]
fn lasting_metadata_read_failure_keeps_old_details_and_marks_scan_incomplete() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-unread-meta-lasting", "Receipts/2026/invented.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Old Store", "Old Item", "2026-04-01", "Old note"),
    )
    .expect("old metadata");
    money::write(&fx.vault, &money_record(&fx, "4210")).expect("money");
    metadata::write_ocr_record(&fx.vault, &fx.sha, &ocr_record("OLD SAVED WORDS")).expect("ocr");
    let db = open_db(&fx);
    vault::reconcile_index(&fx.vault, &db).expect("initial reconcile");

    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "New Store", "New Item", "2026-09-01", "New note"),
    )
    .expect("changed metadata");
    let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
    let changed = read_file(&metadata_file);
    let money_file = money::record_path(&fx.vault, &fx.sha);
    let money_before = read_file(&money_file);
    let ocr_file = metadata::ocr_path(&fx.vault, &fx.sha);
    let ocr_before = read_file(&ocr_file);

    let hook = fail_until_cleared(&metadata_file);
    let report = vault::reconcile_index(&fx.vault, &db).expect("reconcile while unreadable");
    drop(hook);
    assert!(
        !report.complete,
        "unread metadata must make the scan incomplete"
    );
    let row = single_row(&db);
    assert_eq!(
        row.store_text.as_deref(),
        Some("Old Store"),
        "known details stay visible while the changed record is unreadable"
    );
    assert_eq!(row.reminder_note.as_deref(), Some("Old note"));
    let reminders = db.reminders().expect("reminders");
    assert_eq!(reminders.len(), 1);
    assert_eq!(reminders[0].note.as_deref(), Some("Old note"));
    assert_eq!(read_file(&metadata_file), changed, "record is not replaced");
    assert_eq!(read_file(&money_file), money_before, "money record stays");
    assert_eq!(read_file(&ocr_file), ocr_before, "OCR record stays");
    assert_eq!(read_file(&fx.vault.join(&fx.rel)), fx.paper_bytes);

    let report = vault::reconcile_index(&fx.vault, &db).expect("reconcile after release");
    assert!(report.complete);
    let row = single_row(&db);
    assert_eq!(row.store_text.as_deref(), Some("New Store"));
    assert_eq!(row.reminder_note.as_deref(), Some("New note"));
}

#[test]
fn lasting_metadata_read_failure_on_first_open_marks_incomplete_and_loses_nothing() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture(
        "ligpit-unread-meta-first-lasting",
        "Receipts/2026/invented.pdf",
    );
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
    let before = read_file(&metadata_file);
    let db = open_db(&fx);
    let hook = fail_until_cleared(&metadata_file);
    let report = vault::rebuild_index(&fx.vault, &db).expect("rebuild while unreadable");
    drop(hook);
    assert!(!report.complete);
    let row = single_row(&db);
    assert_eq!(
        row.store_text, None,
        "nothing was read, so nothing is shown"
    );
    assert_eq!(
        read_file(&metadata_file),
        before,
        "record is not deleted or replaced"
    );
    assert_eq!(read_file(&fx.vault.join(&fx.rel)), fx.paper_bytes);

    let report = vault::rebuild_index(&fx.vault, &db).expect("rebuild after release");
    assert!(report.complete);
    assert_eq!(single_row(&db).store_text.as_deref(), Some("Acme Hardware"));
}

#[test]
fn temporary_ocr_read_failure_is_retried_on_first_open_and_rebuild() {
    for rebuild in [false, true] {
        let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let fx = fixture(
            if rebuild {
                "ligpit-unread-ocr-rebuild"
            } else {
                "ligpit-unread-ocr-first"
            },
            "Receipts/2026/invented.pdf",
        );
        metadata::write_metadata(
            &fx.vault,
            &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
        )
        .expect("metadata");
        metadata::write_ocr_record(&fx.vault, &fx.sha, &ocr_record("HARDWARE SAVED WORDS"))
            .expect("ocr");
        let ocr_file = metadata::ocr_path(&fx.vault, &fx.sha);
        let before = read_file(&ocr_file);
        let hook = fail_next_for(&ocr_file, 1);
        let db = open_db(&fx);
        let report = if rebuild {
            vault::rebuild_index(&fx.vault, &db).expect("rebuild")
        } else {
            vault::reconcile_index(&fx.vault, &db).expect("reconcile")
        };
        drop(hook);
        assert!(report.complete, "one short OCR failure should be retried");
        let row = single_row(&db);
        assert_eq!(row.ocr_state, "done");
        assert_eq!(search::search(&db, "SAVED").expect("search").len(), 1);
        assert_eq!(read_file(&ocr_file), before);
    }
}

#[test]
fn temporary_ocr_read_failure_is_retried_on_reopen_with_changed_record() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-unread-ocr-reopen", "Receipts/2026/invented.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    metadata::write_ocr_record(&fx.vault, &fx.sha, &ocr_record("OLD SAVED WORDS"))
        .expect("old ocr");
    let db = open_db(&fx);
    vault::reconcile_index(&fx.vault, &db).expect("initial reconcile");
    metadata::write_ocr_record(&fx.vault, &fx.sha, &ocr_record("NEW SAVED WORDS"))
        .expect("changed ocr");
    let ocr_file = metadata::ocr_path(&fx.vault, &fx.sha);
    let changed = read_file(&ocr_file);
    let hook = fail_next_for(&ocr_file, 1);
    let report = vault::reconcile_index(&fx.vault, &db).expect("reconcile");
    drop(hook);
    assert!(report.complete, "one short failure should be retried");
    assert_eq!(search::search(&db, "NEW").expect("search").len(), 1);
    assert_eq!(search::search(&db, "OLD").expect("search").len(), 0);
    assert_eq!(read_file(&ocr_file), changed, "changed OCR bytes stay");
}

#[test]
fn lasting_ocr_read_failure_keeps_old_words_marks_incomplete_and_refuses_overwrite() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-unread-ocr-lasting", "Receipts/2026/invented.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    metadata::write_ocr_record(&fx.vault, &fx.sha, &ocr_record("OLD SAVED WORDS"))
        .expect("old ocr");
    let db = open_db(&fx);
    vault::reconcile_index(&fx.vault, &db).expect("initial reconcile");
    assert_eq!(search::search(&db, "OLD").expect("search").len(), 1);

    metadata::write_ocr_record(&fx.vault, &fx.sha, &ocr_record("NEW SAVED WORDS"))
        .expect("changed ocr");
    let ocr_file = metadata::ocr_path(&fx.vault, &fx.sha);
    let changed = read_file(&ocr_file);
    let hook = fail_until_cleared(&ocr_file);
    let report = vault::reconcile_index(&fx.vault, &db).expect("reconcile while unreadable");
    assert!(!report.complete, "unread OCR must make the scan incomplete");
    let row = single_row(&db);
    assert_eq!(row.ocr_state, "done");
    assert_eq!(search::search(&db, "OLD").expect("search").len(), 1);
    assert_eq!(search::search(&db, "NEW").expect("search").len(), 0);
    assert_eq!(read_file(&ocr_file), changed);

    let overwrite = metadata::write_ocr_record_checked_with_rotation(
        &fx.vault,
        &fx.sha,
        &ocr_record("REPLACED WHILE UNREADABLE"),
        None,
        Some(metadata::OCR_CODE_CHECK_VERSION),
    );
    assert!(
        overwrite.is_err(),
        "an unreadable OCR record must not be overwritten"
    );
    assert_eq!(read_file(&ocr_file), changed, "unreadable OCR bytes stay");
    drop(hook);

    let report = vault::reconcile_index(&fx.vault, &db).expect("reconcile after release");
    assert!(report.complete);
    assert_eq!(search::search(&db, "NEW").expect("search").len(), 1);
    assert_eq!(search::search(&db, "OLD").expect("search").len(), 0);
}

#[test]
fn lasting_ocr_read_failure_on_first_open_refuses_overwrite() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture(
        "ligpit-unread-ocr-first-lasting",
        "Receipts/2026/invented.pdf",
    );
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    metadata::write_ocr_record(&fx.vault, &fx.sha, &ocr_record("ORIGINAL SAVED WORDS"))
        .expect("ocr");
    let ocr_file = metadata::ocr_path(&fx.vault, &fx.sha);
    let before = read_file(&ocr_file);
    let db = open_db(&fx);
    let hook = fail_until_cleared(&ocr_file);
    let report = vault::rebuild_index(&fx.vault, &db).expect("rebuild while unreadable");
    assert!(!report.complete);
    let overwrite = metadata::write_ocr_record_checked_with_rotation(
        &fx.vault,
        &fx.sha,
        &ocr_record("REPLACED WHILE UNREADABLE"),
        None,
        Some(metadata::OCR_CODE_CHECK_VERSION),
    );
    assert!(overwrite.is_err());
    assert_eq!(read_file(&ocr_file), before);
    drop(hook);
    let report = vault::rebuild_index(&fx.vault, &db).expect("rebuild after release");
    assert!(report.complete);
    assert_eq!(search::search(&db, "ORIGINAL").expect("search").len(), 1);
}

#[test]
fn temporary_money_read_failure_is_retried_for_list_and_read() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture(
        "ligpit-unread-money-temporary",
        "Receipts/2026/invented.pdf",
    );
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    money::write(&fx.vault, &money_record(&fx, "4210")).expect("money");
    let money_file = money::record_path(&fx.vault, &fx.sha);
    let before = read_file(&money_file);

    let hook = fail_next_for(&money_file, 1);
    let records = money::list(&fx.vault).expect("list");
    drop(hook);
    assert_eq!(
        records.len(),
        1,
        "one short money failure should be retried"
    );
    assert_eq!(records[0].total_minor.as_deref(), Some("4210"));
    assert_eq!(read_file(&money_file), before);

    let hook = fail_next_for(&money_file, 1);
    let record = money::read(&fx.vault, &fx.sha).expect("read");
    drop(hook);
    assert_eq!(record.expect("record").total_minor.as_deref(), Some("4210"));
    assert_eq!(read_file(&money_file), before);

    let changed_record = money_record(&fx, "9999");
    money::write(&fx.vault, &changed_record).expect("changed money");
    let changed = read_file(&money_file);
    let hook = fail_next_for(&money_file, 1);
    let record = money::read(&fx.vault, &fx.sha).expect("changed read");
    drop(hook);
    assert_eq!(record.expect("record").total_minor.as_deref(), Some("9999"));
    assert_eq!(read_file(&money_file), changed);
}

#[test]
fn lasting_money_read_failure_is_not_replaced_or_deleted() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-unread-money-lasting", "Receipts/2026/invented.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    money::write(&fx.vault, &money_record(&fx, "4210")).expect("money");
    let money_file = money::record_path(&fx.vault, &fx.sha);
    let before = read_file(&money_file);
    let hook = fail_until_cleared(&money_file);
    let mut changed = money_record(&fx, "9999");
    changed.last_known_rel_path = "Bills/2026/invented.pdf".to_string();
    let write = money::write(&fx.vault, &changed);
    assert!(
        write.is_err(),
        "an unreadable money record must not be replaced"
    );
    assert_eq!(read_file(&money_file), before, "money bytes stay");
    assert!(
        matches!(money::list(&fx.vault), Err(money::MoneyError::Io { .. })),
        "a lasting unreadable amount is not silently left out of the list"
    );
    drop(hook);
    assert_eq!(money::list(&fx.vault).expect("list after release").len(), 1);
    assert_eq!(
        money::read(&fx.vault, &fx.sha)
            .expect("read")
            .expect("record")
            .total_minor
            .as_deref(),
        Some("4210")
    );
}

#[test]
fn temporary_qr_read_failure_is_retried_for_read_and_search() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-unread-qr-temporary", "QR Codes/Link/invented.png");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    let qr_record = QrRecord {
        version: QR_RECORD_VERSION,
        sha256: fx.sha.clone(),
        last_known_rel_path: fx.rel.clone(),
        kind: QrKind::Link,
        person_label: Some("Zebra Contact".to_string()),
        app_label: None,
        masked_details: vec!["invented.example".to_string()],
        marks: Marks::default(),
        contains_sign_in_code: Some(false),
    };
    qr::write_record(&fx.vault, &qr_record).expect("qr record");
    let qr_file = qr::record_path(&fx.vault, &fx.sha);
    let before = read_file(&qr_file);

    let hook = fail_next_for(&qr_file, 1);
    let record = qr::read_record(&fx.vault, &fx.sha).expect("qr read");
    drop(hook);
    assert!(record.is_some(), "one short QR failure should be retried");
    assert_eq!(read_file(&qr_file), before);

    let db = open_db(&fx);
    let hook = fail_next_for(&qr_file, 1);
    let report = vault::rebuild_index(&fx.vault, &db).expect("rebuild");
    drop(hook);
    assert!(report.complete);
    assert!(report.issues.is_empty(), "issues: {:?}", report.issues);

    let hook = fail_next_for(&qr_file, 1);
    search::refresh_qr_search(&fx.vault, &db).expect("refresh qr search");
    drop(hook);
    assert_eq!(
        search::search(&db, "Zebra").expect("search").len(),
        1,
        "QR saved words stay findable after one short failure"
    );
    assert_eq!(read_file(&qr_file), before);
}

#[test]
fn temporary_qr_read_failure_is_retried_on_reopen_with_changed_record() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-unread-qr-reopen", "QR Codes/Link/invented.png");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    let mut qr_record = QrRecord {
        version: QR_RECORD_VERSION,
        sha256: fx.sha.clone(),
        last_known_rel_path: fx.rel.clone(),
        kind: QrKind::Link,
        person_label: Some("Old Contact".to_string()),
        app_label: None,
        masked_details: vec!["invented.example".to_string()],
        marks: Marks::default(),
        contains_sign_in_code: Some(false),
    };
    qr::write_record(&fx.vault, &qr_record).expect("old qr");
    let db = open_db(&fx);
    vault::rebuild_index(&fx.vault, &db).expect("initial rebuild");
    qr_record.person_label = Some("Changed Contact".to_string());
    qr::write_record(&fx.vault, &qr_record).expect("changed qr");
    let qr_file = qr::record_path(&fx.vault, &fx.sha);
    let changed = read_file(&qr_file);
    let hook = fail_next_for(&qr_file, 1);
    let report = vault::reconcile_index(&fx.vault, &db).expect("reconcile");
    drop(hook);
    assert!(report.complete, "one short failure should be retried");
    assert!(report.issues.is_empty(), "issues: {:?}", report.issues);
    search::refresh_qr_search(&fx.vault, &db).expect("refresh qr search");
    assert_eq!(search::search(&db, "Changed").expect("search").len(), 1);
    assert_eq!(search::search(&db, "Old Contact").expect("search").len(), 0);
    assert_eq!(read_file(&qr_file), changed, "changed QR bytes stay");
}

#[test]
fn lasting_qr_read_failure_marks_scan_incomplete_and_keeps_record() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-unread-qr-lasting", "QR Codes/Link/invented.png");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    let qr_record = QrRecord {
        version: QR_RECORD_VERSION,
        sha256: fx.sha.clone(),
        last_known_rel_path: fx.rel.clone(),
        kind: QrKind::Link,
        person_label: Some("Zebra Contact".to_string()),
        app_label: None,
        masked_details: vec!["invented.example".to_string()],
        marks: Marks::default(),
        contains_sign_in_code: Some(false),
    };
    qr::write_record(&fx.vault, &qr_record).expect("qr record");
    let qr_file = qr::record_path(&fx.vault, &fx.sha);
    let before = read_file(&qr_file);
    let db = open_db(&fx);
    let hook = fail_until_cleared(&qr_file);
    let report = vault::rebuild_index(&fx.vault, &db).expect("rebuild while unreadable");
    assert!(
        !report.complete,
        "unread QR picture record must make scan incomplete"
    );
    assert_eq!(read_file(&qr_file), before, "QR record stays");
    let mut changed = qr_record.clone();
    changed.person_label = Some("Replaced While Unreadable".to_string());
    let write = qr::write_record(&fx.vault, &changed);
    assert!(write.is_err(), "unreadable QR record must not be replaced");
    assert_eq!(read_file(&qr_file), before);
    drop(hook);
    let report = vault::rebuild_index(&fx.vault, &db).expect("rebuild after release");
    assert!(report.complete);
    assert_eq!(
        qr::read_record(&fx.vault, &fx.sha)
            .expect("read")
            .expect("record")
            .person_label
            .as_deref(),
        Some("Zebra Contact")
    );
}

#[test]
fn incomplete_rebuild_is_tried_again_without_person_action() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-unread-auto-rebuild", "Receipts/2026/invented.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
    let before = read_file(&metadata_file);
    let state = AppState::new(&fx.app_data, Arc::new(FixedEngine));
    state.vault_use_existing(&fx.vault).expect("vault opens");
    let rows = state.list_shelf("Receipts").expect("shelf");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].store.as_deref(), Some("Acme Hardware"));

    let hook = fail_until_cleared(&metadata_file);
    let report = state.rebuild_index().expect("rebuild");
    assert!(
        !report.complete,
        "unread metadata must make rebuild incomplete"
    );
    let rows = state.list_shelf("Receipts").expect("shelf after rebuild");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].store, None, "the rebuild could not read the record");
    assert_eq!(read_file(&metadata_file), before, "record bytes stay");
    drop(hook);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let rows = state.list_shelf("Receipts").expect("shelf");
        if rows[0].store.as_deref() == Some("Acme Hardware") {
            break;
        }
        if Instant::now() >= deadline {
            panic!("the incomplete rebuild was not tried again on its own");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

struct FixedEngine;

impl OcrEngine for FixedEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        Ok(OcrOutput {
            text: String::new(),
            lines: vec![OcrLine {
                text: String::new(),
                bbox: None,
                confidence: Some(0.9),
            }],
            engine: "mock".to_string(),
            duration_ms: 1,
        })
    }
}

#[test]
fn incomplete_scan_is_tried_again_without_person_action() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-unread-auto-retry", "Receipts/2026/invented.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    metadata::write_ocr_record(&fx.vault, &fx.sha, &ocr_record("HARDWARE SAVED WORDS"))
        .expect("ocr");
    money::write(&fx.vault, &money_record(&fx, "4210")).expect("money");
    let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
    let ocr_file = metadata::ocr_path(&fx.vault, &fx.sha);
    let metadata_before = read_file(&metadata_file);
    let ocr_before = read_file(&ocr_file);

    let hook_paths = [metadata_file.clone(), ocr_file.clone()];
    meta_testing::set_read_hook(move |candidate| {
        if hook_paths.iter().any(|path| path == candidate) {
            Some(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "invented lasting sharing lock",
            ))
        } else {
            None
        }
    });
    let state = AppState::new(&fx.app_data, Arc::new(FixedEngine));
    state.vault_use_existing(&fx.vault).expect("vault opens");
    let rows = state.list_shelf("Receipts").expect("shelf");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].store, None,
        "the first scan could not read the record"
    );
    assert_eq!(
        state.search("HARDWARE").expect("search").len(),
        0,
        "the first scan could not read the saved words"
    );
    meta_testing::clear_read_hook();

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let rows = state.list_shelf("Receipts").expect("shelf");
        let words = state.search("HARDWARE").expect("search");
        if rows[0].store.as_deref() == Some("Acme Hardware") && words.len() == 1 {
            break;
        }
        if Instant::now() >= deadline {
            panic!("the incomplete scan was not tried again on its own");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(read_file(&metadata_file), metadata_before);
    assert_eq!(read_file(&ocr_file), ocr_before);
    assert_eq!(
        money::read(&fx.vault, &fx.sha)
            .expect("money read")
            .expect("money")
            .total_minor
            .as_deref(),
        Some("4210")
    );
}

#[test]
fn unread_metadata_survives_edit_move_rename_and_reminder() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-unread-actions", "Receipts/2026/invented.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    money::write(&fx.vault, &money_record(&fx, "4210")).expect("money");
    metadata::write_ocr_record(&fx.vault, &fx.sha, &ocr_record("SAVED WORDS")).expect("ocr");
    let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
    let metadata_before = read_file(&metadata_file);
    let money_file = money::record_path(&fx.vault, &fx.sha);
    let money_before = read_file(&money_file);
    let ocr_file = metadata::ocr_path(&fx.vault, &fx.sha);
    let ocr_before = read_file(&ocr_file);
    let paper_file = fx.vault.join(&fx.rel);
    let paper_before = read_file(&paper_file);
    let hooked_files = [metadata_file.clone(), money_file.clone()];
    meta_testing::set_read_hook(move |candidate| {
        if hooked_files.iter().any(|path| path == candidate) {
            Some(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "invented lasting sharing lock",
            ))
        } else {
            None
        }
    });
    let hook = ReadHookGuard;

    let state = AppState::new(&fx.app_data, Arc::new(FixedEngine));
    state.vault_use_existing(&fx.vault).expect("vault opens");
    let rows = state.list_shelf("Receipts").expect("shelf");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].store, None);
    let id = rows[0].id;

    let error = state
        .rotate_file(id, true)
        .expect_err("turning a paper must not replace an unreadable record");
    assert_eq!(error.code, "metadataFailed");
    assert_eq!(read_file(&metadata_file), metadata_before);
    assert_eq!(read_file(&paper_file), paper_before);

    let error = state
        .move_file(id, "Bills", Some("2026-05-01"))
        .expect_err("moving must not replace an unreadable record");
    assert_eq!(error.code, "metadataFailed");
    assert_eq!(read_file(&metadata_file), metadata_before);
    assert_eq!(read_file(&paper_file), paper_before);
    assert_eq!(state.list_shelf("Receipts").expect("shelf").len(), 1);
    assert_eq!(state.list_shelf("Bills").expect("shelf").len(), 0);

    let error = state
        .rename_file(id, "changed.pdf")
        .expect_err("renaming must not replace an unreadable record");
    assert_eq!(error.code, "metadataFailed");
    assert_eq!(read_file(&metadata_file), metadata_before);
    assert_eq!(read_file(&paper_file), paper_before);

    let error = state
        .set_reminder(&fx.sha, "2026-10-01", Some("Changed note"))
        .expect_err("setting a reminder must not replace an unreadable record");
    assert_eq!(error.code, "metadataFailed");
    assert_eq!(read_file(&metadata_file), metadata_before);
    assert_eq!(
        state.list_reminders("2026-04-01").expect("reminders").len(),
        0
    );

    let error = state
        .money_set(id, Some("9999"), Some("USD"), Some("out"))
        .expect_err("saving an amount must not replace an unreadable money record");
    assert_eq!(error.code, "moneyFailed");
    assert_eq!(read_file(&money_file), money_before);
    assert_eq!(read_file(&ocr_file), ocr_before);
    assert_eq!(read_file(&metadata_file), metadata_before);
    drop(hook);
    drop(state);
}

#[test]
fn unread_metadata_is_not_replaced_by_filing_from_inbox() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-unread-filing", "Inbox/invented.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    money::write(&fx.vault, &money_record(&fx, "4210")).expect("money");
    let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
    let metadata_before = read_file(&metadata_file);
    let paper_file = fx.vault.join(&fx.rel);
    let paper_before = read_file(&paper_file);
    let money_file = money::record_path(&fx.vault, &fx.sha);
    let money_before = read_file(&money_file);
    let hook = fail_until_cleared(&metadata_file);

    let state = AppState::new(&fx.app_data, Arc::new(FixedEngine));
    state.vault_use_existing(&fx.vault).expect("vault opens");
    let rows = state.list_inbox().expect("inbox");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].store, None);
    let error = state
        .file_file(
            rows[0].id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                store: Some("Changed Store".to_string()),
                item: Some("Changed Item".to_string()),
                ..FileEdits::default()
            },
        )
        .expect_err("filing must not replace an unreadable record");
    assert_eq!(error.code, "metadataFailed");
    assert_eq!(read_file(&metadata_file), metadata_before);
    assert_eq!(read_file(&paper_file), paper_before);
    assert_eq!(read_file(&money_file), money_before);
    assert_eq!(state.list_inbox().expect("inbox").len(), 1);
    assert_eq!(state.list_shelf("Receipts").expect("shelf").len(), 0);
    drop(hook);
    drop(state);
}

#[test]
fn unreadable_orphan_money_record_is_retried_without_replacing_it() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-unread-orphan-money", "Receipts/2026/invented.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    let old_sha = "a".repeat(64);
    let mut old_record = MoneyRecord::new(&old_sha, &fx.rel, DocKind::Receipt, MoneySource::Typed);
    old_record.total_minor = Some("7777".to_string());
    old_record.places = 2;
    old_record.currency = Some("PHP".to_string());
    old_record.money_direction = Some(MoneyDirection::Out);
    money::write(&fx.vault, &old_record).expect("old money");
    let old_money_file = money::record_path(&fx.vault, &old_sha);
    let old_before = read_file(&old_money_file);
    let new_money_file = money::record_path(&fx.vault, &fx.sha);
    assert!(!new_money_file.exists());
    let hook = fail_until_cleared(&old_money_file);
    assert!(
        money::read(&fx.vault, &old_sha).is_err(),
        "hook is active before opening"
    );

    let state = AppState::new(&fx.app_data, Arc::new(FixedEngine));
    state.vault_use_existing(&fx.vault).expect("vault opens");
    assert_eq!(read_file(&old_money_file), old_before);
    meta_testing::clear_read_hook();

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if new_money_file.is_file() {
            break;
        }
        if Instant::now() >= deadline {
            panic!("the unreadable orphan money record was not tried again on its own");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    drop(hook);
    assert_eq!(read_file(&old_money_file), old_before);
    let copied = money::read(&fx.vault, &fx.sha)
        .expect("new money read")
        .expect("copied amount");
    assert_eq!(copied.total_minor.as_deref(), Some("7777"));
    assert_eq!(copied.last_known_rel_path, fx.rel);
    drop(state);
}

#[test]
fn unread_money_record_survives_open_backfill_and_filing() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-unread-money-open", "Inbox/invented.pdf");
    money::write(&fx.vault, &money_record(&fx, "4210")).expect("money");
    let money_file = money::record_path(&fx.vault, &fx.sha);
    let before = read_file(&money_file);
    let hook = fail_until_cleared(&money_file);
    let state = AppState::new(&fx.app_data, Arc::new(FixedEngine));
    state.vault_use_existing(&fx.vault).expect("vault opens");
    assert!(state.wait_until_money_idle(Duration::from_secs(10)));
    assert_eq!(
        read_file(&money_file),
        before,
        "backfill must not replace it"
    );
    let rows = state.list_inbox().expect("inbox");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        state.money_get(rows[0].id).expect_err("unread amount").code,
        "moneyFailed"
    );
    let edits = FileEdits {
        shelf: Some("Receipts".to_string()),
        ..FileEdits::default()
    };
    state
        .file_file(rows[0].id, edits)
        .expect("filing without reading the amount still works");
    assert_eq!(read_file(&money_file), before, "filing must not replace it");
    drop(hook);
    let record = money::read(&fx.vault, &fx.sha)
        .expect("money read after release")
        .expect("record");
    assert_eq!(record.total_minor.as_deref(), Some("4210"));
    assert_eq!(read_file(&money_file), before);
}

#[test]
fn unread_metadata_record_survives_path_repair() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-unread-path-repair", "Receipts/2026/invented.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    let db = open_db(&fx);
    vault::reconcile_index(&fx.vault, &db).expect("initial reconcile");
    let old_paper = fx.vault.join(&fx.rel);
    let new_rel = "Bills/2026/invented.pdf";
    let new_paper = fx.vault.join(new_rel);
    std::fs::create_dir_all(new_paper.parent().expect("parent")).expect("bills year");
    std::fs::rename(&old_paper, &new_paper).expect("move paper on disk");

    let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
    let before = read_file(&metadata_file);
    let hook = fail_until_cleared(&metadata_file);
    let report = vault::reconcile_index(&fx.vault, &db).expect("reconcile while unreadable");
    assert!(
        !report.complete,
        "unread metadata during path repair must make the scan incomplete"
    );
    assert_eq!(read_file(&metadata_file), before, "record is not replaced");
    let row = single_row(&db);
    assert_eq!(row.vault_rel_path, new_rel, "the paper is at its new path");
    drop(hook);

    let report = vault::reconcile_index(&fx.vault, &db).expect("reconcile after release");
    assert!(report.complete);
    let record = metadata::read_metadata(&fx.vault, &fx.sha)
        .expect("metadata read")
        .expect("record");
    assert_eq!(record.last_known_rel_path, new_rel);
}

#[test]
fn unreadable_metadata_is_not_deleted_by_cleanup_or_pending_restore() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-unread-cleanup", "Receipts/2026/invented.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
    let before = read_file(&metadata_file);
    let hook = fail_until_cleared(&metadata_file);
    let error = metadata::remove_metadata(&fx.vault, &fx.sha)
        .expect_err("cleanup must not delete a record it could not read");
    assert!(matches!(error, metadata::MetadataError::Io { .. }));
    assert_eq!(read_file(&metadata_file), before);

    let pending = fx
        .vault
        .join(".ligpit")
        .join("pending-restore")
        .join(format!("{}.json", fx.sha));
    let replaces = fsops::sha256_file(&metadata_file).expect("record hash");
    write_file(
        &pending,
        format!(
            "{{\"version\":1,\"sha256\":\"{}\",\"replaces\":\"{}\",\"metadata\":null}}\n",
            fx.sha, replaces
        )
        .as_bytes(),
    );
    metadata::apply_pending_restores(&fx.vault);
    assert_eq!(read_file(&metadata_file), before);
    assert!(
        pending.is_file(),
        "the pending restore waits for a readable record"
    );

    drop(hook);
    metadata::apply_pending_restores(&fx.vault);
    assert!(
        !pending.exists(),
        "the pending restore finishes once readable"
    );
    assert!(
        !metadata_file.exists(),
        "the old record is removed when readable"
    );
}
