//! A record that cannot be read for a moment must not look missing.
//! All fixtures are invented.

mod common;

use common::{read_file, temp_dir, write_file};
use image::DynamicImage;
use ligpit_lib::commands::{AppState, FileEdits, OcrProgressPayload};
use ligpit_lib::db::Db;
use ligpit_lib::fsops;
use ligpit_lib::metadata::testing as meta_testing;
use ligpit_lib::metadata::{self, Metadata, OcrRecord};
use ligpit_lib::money::{self, DocKind, MoneyDirection, MoneyRecord, MoneySource};
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use ligpit_lib::qr::{self, Marks, QrKind, QrRecord, QR_RECORD_VERSION};
use ligpit_lib::search;
use ligpit_lib::trash::{Trash, TrashError};
use ligpit_lib::vault;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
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
    let partial = money::list(&fx.vault).expect("partial list keeps other records");
    assert!(
        partial.is_empty() && partial.unread == 1,
        "a lasting unreadable amount is reported, not silently left out"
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
fn a_rebuild_forgets_that_an_unread_record_was_read_before() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    for (name, words_unread) in [("no-words", false), ("both-unread", true)] {
        let fx = fixture(
            &format!("ligpit-rebuild-stamp-{name}"),
            "Receipts/2026/invented.pdf",
        );
        metadata::write_metadata(
            &fx.vault,
            &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
        )
        .expect("metadata");
        let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
        let ocr_file = metadata::ocr_path(&fx.vault, &fx.sha);
        if words_unread {
            metadata::write_ocr_record(&fx.vault, &fx.sha, &ocr_record("HARDWARE SAVED WORDS"))
                .expect("ocr");
        }
        let db = Db::open(&fx.app_data).expect("index");
        assert!(
            vault::rebuild_index(&fx.vault, &db)
                .expect("first")
                .complete
        );

        let blocked = [metadata_file, ocr_file];
        meta_testing::set_read_hook(move |candidate| {
            blocked
                .iter()
                .any(|path| path == candidate)
                .then(|| io::Error::new(io::ErrorKind::PermissionDenied, "invented lock"))
        });
        let hook = ReadHookGuard;
        let report = vault::rebuild_index(&fx.vault, &db).expect("rebuild while locked");
        assert!(!report.complete, "{name}");
        assert_eq!(db.files().expect("rows")[0].store_text, None, "{name}");
        drop(hook);

        assert!(
            vault::reconcile_index(&fx.vault, &db)
                .expect("next look")
                .complete,
            "{name}"
        );
        let rows = db.files().expect("rows");
        assert_eq!(
            rows[0].store_text.as_deref(),
            Some("Acme Hardware"),
            "{name}: the details must come back once they can be read"
        );
    }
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
    let deadline = Instant::now() + Duration::from_secs(30);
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

    let deadline = Instant::now() + Duration::from_secs(30);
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

    let deadline = Instant::now() + Duration::from_secs(30);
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

#[test]
fn hidden_ocr_reading_comes_back_after_mark_read_lock_clears() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-unread-hidden-ocr", "Receipts/2026/invented.pdf");
    metadata::write_ocr_record_checked_with_rotation(
        &fx.vault,
        &fx.sha,
        &ocr_record("password: invented-secret-words"),
        None,
        Some(metadata::OCR_CODE_CHECK_VERSION),
    )
    .expect("checked ocr record");
    let ocr_file = metadata::ocr_path(&fx.vault, &fx.sha);
    let db = open_db(&fx);
    let first = vault::rebuild_index(&fx.vault, &db).expect("first rebuild");
    assert!(first.complete);
    assert_eq!(
        search::search(&db, "invented-secret-words")
            .expect("search")
            .len(),
        1,
        "checked words show at first"
    );

    let hook = fail_until_cleared(&ocr_file);
    let locked = vault::reconcile_index(&fx.vault, &db).expect("locked reconcile");
    assert!(!locked.complete, "unread mark makes the scan incomplete");
    assert!(
        search::search(&db, "invented-secret-words")
            .expect("search locked")
            .is_empty(),
        "no secret words while the mark could not be read"
    );
    assert_eq!(single_row(&db).ocr_state, "queued");
    drop(hook);

    let reopened = vault::reconcile_index(&fx.vault, &db).expect("ordinary reopening");
    assert!(reopened.complete, "ordinary reopening completes");
    assert_eq!(
        search::search(&db, "invented-secret-words")
            .expect("search reopened")
            .len(),
        1,
        "words come back after the lock clears"
    );
    assert_eq!(single_row(&db).ocr_state, "done");
}

fn many_unread_metadata_fixture(
    prefix: &str,
    count: usize,
) -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
    let temp = temp_dir(prefix);
    let vault = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    vault::create_vault(&vault).expect("vault");
    for index in 0..count {
        let rel = format!("Receipts/2026/paper-{index:04}.pdf");
        let path = vault.join(&rel);
        write_file(&path, format!("invented bytes {index}").as_bytes());
        let sha = fsops::sha256_file(&path).expect("hash");
        metadata::write_metadata(
            &vault,
            &Metadata {
                version: 1,
                sha256: sha.clone(),
                last_known_rel_path: rel,
                store: Some("Acme Hardware".to_string()),
                item: Some("Receipt".to_string()),
                date: Some("2026-03-14".to_string()),
                due_date: Some("2026-04-01".to_string()),
                reminder_note: Some("Return by".to_string()),
                state: "pending".to_string(),
                snoozed_until: None,
                filed_at_us: None,
                rotated_deg: None,
                extra: Default::default(),
            },
        )
        .expect("metadata");
    }
    let metadata_dir = metadata::metadata_dir(&vault);
    (temp, vault, app_data, metadata_dir)
}

#[test]
fn many_unread_records_do_not_freeze_opening() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (_temp, vault, app_data, metadata_dir) =
        many_unread_metadata_fixture("ligpit-unread-many", 20);
    meta_testing::set_read_hook(move |candidate| {
        if candidate.starts_with(&metadata_dir) {
            Some(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "invented lasting sharing lock",
            ))
        } else {
            None
        }
    });
    let _hook = ReadHookGuard;
    let state = AppState::new(&app_data, Arc::new(FixedEngine));
    let started = Instant::now();
    state.vault_use_existing(&vault).expect("vault opens");
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(1500),
        "opening with 20 unread records waited {elapsed:?}"
    );
    assert_eq!(state.list_shelf("Receipts").expect("shelf").len(), 20);
    drop(state);
}

#[test]
#[ignore]
fn measure_many_unread_records_open() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let count: usize = std::env::var("UNREAD_COUNT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(200);
    let (_temp, vault, app_data, metadata_dir) =
        many_unread_metadata_fixture("ligpit-unread-measure", count);
    meta_testing::set_read_hook(move |candidate| {
        if candidate.starts_with(&metadata_dir) {
            Some(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "invented lasting sharing lock",
            ))
        } else {
            None
        }
    });
    let _hook = ReadHookGuard;
    let state = AppState::new(&app_data, Arc::new(FixedEngine));
    let started = Instant::now();
    state.vault_use_existing(&vault).expect("vault opens");
    let elapsed = started.elapsed();
    println!(
        "MEASURE unread_records_open count={} ms={:.2}",
        count,
        elapsed.as_secs_f64() * 1000.0
    );
    assert_eq!(state.list_shelf("Receipts").expect("shelf").len(), count);
    drop(state);
}

fn add_paper(vault: &Path, rel: &str, bytes: &[u8]) -> (String, PathBuf) {
    let path = vault.join(rel);
    write_file(&path, bytes);
    let sha = fsops::sha256_file(&path).expect("hash paper");
    (sha, path)
}

#[test]
fn one_unread_money_record_does_not_stop_other_amounts_or_shop_currency() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-unread-money-many", "Receipts/2026/good.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("good metadata");
    let mut good_money = money_record(&fx, "10000");
    good_money.currency = Some("USD".to_string());
    let typed_at_us = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("time")
        .as_micros() as i64;
    good_money
        .extra
        .insert("typed_at_us".to_string(), serde_json::json!(typed_at_us));
    money::write(&fx.vault, &good_money).expect("good money");

    let (bad_sha, _) = add_paper(
        &fx.vault,
        "Receipts/2026/unread.pdf",
        b"invented unread money paper",
    );
    metadata::write_metadata(
        &fx.vault,
        &Metadata {
            version: 1,
            sha256: bad_sha.clone(),
            last_known_rel_path: "Receipts/2026/unread.pdf".to_string(),
            store: Some("Other Shop".to_string()),
            item: Some("Receipt".to_string()),
            date: Some("2026-03-14".to_string()),
            due_date: None,
            reminder_note: None,
            state: "none".to_string(),
            snoozed_until: None,
            filed_at_us: None,
            rotated_deg: None,
            extra: Default::default(),
        },
    )
    .expect("bad metadata");
    let mut bad_money = MoneyRecord::new(
        &bad_sha,
        "Receipts/2026/unread.pdf",
        DocKind::Receipt,
        MoneySource::Typed,
    );
    bad_money.total_minor = Some("7777".to_string());
    bad_money.places = 2;
    bad_money.currency = Some("PHP".to_string());
    bad_money.money_direction = Some(MoneyDirection::Out);
    money::write(&fx.vault, &bad_money).expect("bad money");
    let bad_money_file = money::record_path(&fx.vault, &bad_sha);
    let hook = fail_until_cleared(&bad_money_file);

    let listed = money::list(&fx.vault).expect("list keeps good records");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed.unread, 1);
    assert_eq!(listed[0].total_minor.as_deref(), Some("10000"));

    // A third paper for a suggestion whose shop has a readable saved answer.
    let (new_sha, _) = add_paper(
        &fx.vault,
        "Inbox/receipt.pdf",
        b"invented new paper for suggestion",
    );
    metadata::write_metadata(
        &fx.vault,
        &Metadata {
            version: 1,
            sha256: new_sha.clone(),
            last_known_rel_path: "Inbox/receipt.pdf".to_string(),
            store: Some("Acme Hardware".to_string()),
            item: Some("Receipt".to_string()),
            date: Some("2026-03-14".to_string()),
            due_date: None,
            reminder_note: None,
            state: "none".to_string(),
            snoozed_until: None,
            filed_at_us: None,
            rotated_deg: None,
            extra: Default::default(),
        },
    )
    .expect("new metadata");
    metadata::write_ocr_record(
        &fx.vault,
        &new_sha,
        &ocr_record("ACME HARDWARE\nRECEIPT\nTOTAL 12.34"),
    )
    .expect("new ocr");

    let state = AppState::new(&fx.app_data, Arc::new(FixedEngine));
    state.vault_use_existing(&fx.vault).expect("vault opens");
    let rows = state.list_shelf("Receipts").expect("shelf");
    let good_id = rows
        .iter()
        .find(|row| row.sha256 == fx.sha)
        .expect("good row")
        .id;
    let good_view = state.money_get(good_id).expect("good amount still shown");
    let good_total = good_view
        .money
        .as_ref()
        .and_then(|money| money.total_minor.as_deref());
    assert_eq!(good_total, Some("10000"));

    assert!(
        state.wait_until_money_idle(Duration::from_secs(10)),
        "money backfill and list settle"
    );
    let inbox = state.list_inbox().expect("inbox");
    assert_eq!(inbox.len(), 1);
    let suggestion = state.suggest_file(inbox[0].id).expect("suggestion");
    let guessed_currency = suggestion
        .money
        .as_ref()
        .and_then(|money| money.currency.as_deref());
    assert_eq!(
        guessed_currency,
        Some("USD"),
        "the readable shop's remembered currency still works"
    );
    drop(hook);
    drop(state);
}

#[test]
fn one_unread_orphan_money_record_does_not_stop_other_carry_over() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-unread-orphan-many", "Receipts/2026/good.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("good metadata");
    let (bad_sha, _) = add_paper(
        &fx.vault,
        "Bills/2026/unread.pdf",
        b"invented unread orphan paper",
    );
    metadata::write_metadata(
        &fx.vault,
        &Metadata {
            version: 1,
            sha256: bad_sha.clone(),
            last_known_rel_path: "Bills/2026/unread.pdf".to_string(),
            store: Some("Other Shop".to_string()),
            item: Some("Bill".to_string()),
            date: Some("2026-03-14".to_string()),
            due_date: None,
            reminder_note: None,
            state: "none".to_string(),
            snoozed_until: None,
            filed_at_us: None,
            rotated_deg: None,
            extra: Default::default(),
        },
    )
    .expect("bad metadata");

    let good_old = "b".repeat(64);
    let mut good_orphan =
        MoneyRecord::new(&good_old, &fx.rel, DocKind::Receipt, MoneySource::Typed);
    good_orphan.total_minor = Some("1234".to_string());
    good_orphan.places = 2;
    good_orphan.currency = Some("USD".to_string());
    good_orphan.money_direction = Some(MoneyDirection::Out);
    money::write(&fx.vault, &good_orphan).expect("good orphan");
    let good_new_file = money::record_path(&fx.vault, &fx.sha);
    assert!(!good_new_file.exists());

    let bad_old = "c".repeat(64);
    let mut bad_orphan = MoneyRecord::new(
        &bad_old,
        "Bills/2026/unread.pdf",
        DocKind::Bill,
        MoneySource::Typed,
    );
    bad_orphan.total_minor = Some("7777".to_string());
    bad_orphan.places = 2;
    bad_orphan.currency = Some("PHP".to_string());
    bad_orphan.money_direction = Some(MoneyDirection::Out);
    money::write(&fx.vault, &bad_orphan).expect("bad orphan");
    let bad_money_file = money::record_path(&fx.vault, &bad_old);
    let bad_before = read_file(&bad_money_file);
    let hook = fail_until_cleared(&bad_money_file);

    let state = AppState::new(&fx.app_data, Arc::new(FixedEngine));
    state.vault_use_existing(&fx.vault).expect("vault opens");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !good_new_file.is_file() {
        if Instant::now() >= deadline {
            panic!("the good orphan money record was not carried over");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let recovered = money::read(&fx.vault, &fx.sha)
        .expect("read carried")
        .expect("carried record");
    assert_eq!(recovered.total_minor.as_deref(), Some("1234"));
    assert!(!money::record_path(&fx.vault, &bad_sha).exists());
    assert_eq!(read_file(&bad_money_file), bad_before);
    drop(hook);

    let bad_new_file = money::record_path(&fx.vault, &bad_sha);
    let deadline = Instant::now() + Duration::from_secs(30);
    while !bad_new_file.is_file() {
        if Instant::now() >= deadline {
            panic!("the unread orphan record was not retried");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    drop(state);
}

#[test]
fn retry_paused_between_scan_and_write_does_not_undo_a_filed_paper() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-q100b-pause-file", "Inbox/paper.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
    let state = AppState::new(&fx.app_data, Arc::new(FixedEngine));
    state.vault_use_existing(&fx.vault).expect("vault opens");
    let hook = fail_until_cleared(&metadata_file);
    let pause = vault::testing::pause_next_reconcile_between_scan_and_write();
    let report = state.rebuild_index().expect("rebuild schedules retry");
    assert!(!report.complete);
    drop(hook);
    assert!(
        pause.wait_reached(Duration::from_secs(30)),
        "retry did not reach the pause before the index write"
    );
    let rows = state.list_inbox().expect("inbox");
    assert_eq!(rows.len(), 1);
    state
        .file_file(
            rows[0].id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("person files the paper while the retry waits");
    pause.release();
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(
        state.list_inbox().expect("inbox").len(),
        0,
        "the person's filing must not be undone by the waiting retry"
    );
    assert_eq!(
        state.list_shelf("Receipts").expect("shelf").len(),
        1,
        "the filed paper stays in its drawer"
    );
    drop(state);
}

struct MovingTrash {
    root: PathBuf,
}

impl Trash for MovingTrash {
    fn can_trash(&self, _path: &Path) -> bool {
        true
    }

    fn trash(&self, path: &Path) -> Result<Option<PathBuf>, TrashError> {
        let name = path
            .file_name()
            .map(|name| name.to_os_string())
            .unwrap_or_else(|| "paper".into());
        let destination = self.root.join(name);
        std::fs::create_dir_all(&self.root).map_err(|_| TrashError::Failed)?;
        std::fs::rename(path, &destination).map_err(|_| TrashError::Failed)?;
        Ok(Some(destination))
    }
}

#[test]
fn retry_paused_between_scan_and_write_does_not_undo_a_removed_paper() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-q100b-pause-remove", "Receipts/2026/paper.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
    let trash_root = fx._temp.path().join("TestTrash");
    let state = AppState::new_with_trash(
        &fx.app_data,
        Arc::new(FixedEngine),
        Arc::new(MovingTrash {
            root: trash_root.clone(),
        }),
    );
    state.vault_use_existing(&fx.vault).expect("vault opens");
    let hook = fail_until_cleared(&metadata_file);
    let pause = vault::testing::pause_next_reconcile_between_scan_and_write();
    let report = state.rebuild_index().expect("rebuild schedules retry");
    assert!(!report.complete);
    drop(hook);
    assert!(
        pause.wait_reached(Duration::from_secs(30)),
        "retry did not reach the pause before the index write"
    );
    let rows = state.list_shelf("Receipts").expect("shelf");
    assert_eq!(rows.len(), 1);
    state.remove_file(rows[0].id).expect("person removes paper");
    pause.release();
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(
        state.list_shelf("Receipts").expect("shelf").len(),
        0,
        "the removed paper must not come back into the index"
    );
    assert!(!fx.vault.join(&fx.rel).exists());
    assert!(trash_root.is_dir());
    drop(state);
}

#[test]
fn retry_paused_between_scan_and_write_does_not_undo_an_imported_paper() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-q100b-pause-import", "Receipts/2026/paper.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
    let state = AppState::new(&fx.app_data, Arc::new(FixedEngine));
    state.vault_use_existing(&fx.vault).expect("vault opens");
    let hook = fail_until_cleared(&metadata_file);
    let pause = vault::testing::pause_next_reconcile_between_scan_and_write();
    let report = state.rebuild_index().expect("rebuild schedules retry");
    assert!(!report.complete);
    drop(hook);
    assert!(
        pause.wait_reached(Duration::from_secs(30)),
        "retry did not reach the pause before the index write"
    );
    let source = fx._temp.path().join("source.png");
    write_file(&source, &tiny_png());
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("person imports a paper while the retry waits");
    assert_eq!(imported.len(), 1);
    let imported_sha = imported[0].sha256.clone().expect("imported sha");
    pause.release();
    std::thread::sleep(Duration::from_millis(1200));
    let inbox = state.list_inbox().expect("inbox");
    assert!(
        inbox.iter().any(|row| row.sha256 == imported_sha),
        "the imported paper must not be dropped by the waiting retry"
    );
    drop(state);
}

fn fixture_with_papers(
    prefix: &str,
    count: usize,
) -> (tempfile::TempDir, PathBuf, PathBuf, Vec<(String, PathBuf)>) {
    let temp = temp_dir(prefix);
    let vault = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    vault::create_vault(&vault).expect("vault");
    let mut records = Vec::new();
    for index in 0..count {
        let rel = format!("Receipts/2026/paper-{index:04}.pdf");
        let path = vault.join(&rel);
        write_file(&path, format!("invented retry bytes {index}").as_bytes());
        let sha = fsops::sha256_file(&path).expect("hash");
        metadata::write_metadata(
            &vault,
            &Metadata {
                version: 1,
                sha256: sha.clone(),
                last_known_rel_path: rel,
                store: Some("Acme Hardware".to_string()),
                item: Some("Receipt".to_string()),
                date: Some("2026-03-14".to_string()),
                due_date: Some("2026-04-01".to_string()),
                reminder_note: Some("Return by".to_string()),
                state: "pending".to_string(),
                snoozed_until: None,
                filed_at_us: None,
                rotated_deg: None,
                extra: Default::default(),
            },
        )
        .expect("metadata");
        records.push((sha.clone(), metadata::metadata_path(&vault, &sha)));
    }
    (temp, vault, app_data, records)
}

#[test]
fn lasting_record_failure_retries_only_the_failed_record_not_the_folder() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (_temp, vault, app_data, records) = fixture_with_papers("ligpit-q100b-targeted-retry", 3);
    let failed_file = records[0].1.clone();
    let failed_reads = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&failed_reads);
    let hook_path = failed_file.clone();
    meta_testing::set_read_hook(move |candidate| {
        if candidate == hook_path {
            counted.fetch_add(1, Ordering::SeqCst);
            Some(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "invented lasting sharing lock",
            ))
        } else {
            None
        }
    });
    let hook = ReadHookGuard;
    vault::testing::reset_retry_probes();
    let state = AppState::new(&app_data, Arc::new(FixedEngine));
    state.vault_use_existing(&vault).expect("vault opens");
    assert_eq!(state.list_shelf("Receipts").expect("shelf").len(), 3);
    vault::testing::reset_reconcile_scans();
    // The waits double, so count from the opening: a slow computer can start
    // looking in the middle of a long wait.
    let deadline = Instant::now() + Duration::from_secs(30);
    while vault::testing::retry_probes() < 2 {
        assert!(
            Instant::now() < deadline,
            "the failed record was not tried again, got {}",
            vault::testing::retry_probes()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    failed_reads.store(0, Ordering::SeqCst);
    let before = vault::testing::retry_probes();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(
        vault::testing::reconcile_scans(),
        0,
        "trying the unread record again must not rescan the whole folder"
    );
    let probes = vault::testing::retry_probes() - before;
    assert!(
        probes <= 3,
        "the failed record should be tried once per backoff step, got {probes} more"
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    while failed_reads.load(Ordering::SeqCst) == 0 {
        assert!(
            Instant::now() < deadline,
            "the failed record itself was not read again"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(vault::testing::reconcile_scans(), 0);
    drop(hook);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let rows = state.list_shelf("Receipts").expect("shelf");
        let recovered = rows
            .iter()
            .filter(|row| row.store.as_deref() == Some("Acme Hardware"))
            .count();
        if recovered == 3 {
            break;
        }
        if Instant::now() >= deadline {
            panic!("the unread record was not recovered after the lock cleared");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    drop(state);
}

#[test]
fn permanent_incomplete_scan_is_not_retried_on_its_own() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-q100b-permanent", "Bills/2026/paper.pdf");
    write_file(
        &fx.vault.join("Receipts").join("2026"),
        b"invented file where a year folder belongs",
    );
    let state = AppState::new(&fx.app_data, Arc::new(FixedEngine));
    let pause = vault::testing::pause_next_reconcile_between_scan_and_write();
    state.vault_use_existing(&fx.vault).expect("vault opens");
    assert!(
        !pause.wait_reached(Duration::from_millis(800)),
        "a permanent reason for an incomplete scan must not be retried forever"
    );
    pause.release();
    let report = state.rebuild_index().expect("rebuild");
    assert!(!report.complete);
    let pause = vault::testing::pause_next_reconcile_between_scan_and_write();
    std::thread::sleep(Duration::from_millis(800));
    assert!(
        !pause.wait_reached(Duration::from_millis(1)),
        "a rebuild with only permanent causes must not schedule a retry thread"
    );
    pause.release();
    drop(state);
}

#[test]
fn retry_success_sends_existing_progress_event_for_the_recovered_paper() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-q100b-event", "Receipts/2026/paper.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
    let events: Arc<Mutex<Vec<OcrProgressPayload>>> = Arc::new(Mutex::new(Vec::new()));
    let heard = Arc::clone(&events);
    let sink = Arc::new(move |payload: OcrProgressPayload| {
        heard
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(payload);
    });
    let state = AppState::new_with_sink(&fx.app_data, Arc::new(FixedEngine), sink);
    state.vault_use_existing(&fx.vault).expect("vault opens");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(10)));
    events.lock().unwrap_or_else(|p| p.into_inner()).clear();
    let hook = fail_until_cleared(&metadata_file);
    let report = state.rebuild_index().expect("rebuild schedules retry");
    assert!(!report.complete);
    events.lock().unwrap_or_else(|p| p.into_inner()).clear();
    drop(hook);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let recovered = state
            .list_shelf("Receipts")
            .expect("shelf")
            .first()
            .and_then(|row| row.store.clone());
        let seen = events
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .any(|payload| payload.files.iter().any(|file| file.rel_path == fx.rel));
        if recovered.as_deref() == Some("Acme Hardware") && seen {
            break;
        }
        if Instant::now() >= deadline {
            panic!("retry success did not recover the paper and send the existing progress event");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let rows = state.list_shelf("Receipts").expect("shelf");
    assert_eq!(rows[0].store.as_deref(), Some("Acme Hardware"));
    drop(state);
}

#[test]
fn rebuilding_while_a_retry_waits_does_not_start_a_second_retry_thread() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-q100b-single-retry", "Receipts/2026/paper.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
    let state = AppState::new(&fx.app_data, Arc::new(FixedEngine));
    state.vault_use_existing(&fx.vault).expect("vault opens");
    ligpit_lib::commands::testing::reset_scan_retry_threads();
    let hook = fail_until_cleared(&metadata_file);
    let pause = vault::testing::pause_next_reconcile_between_scan_and_write();
    let report = state
        .rebuild_index()
        .expect("first rebuild schedules retry");
    assert!(!report.complete);
    drop(hook);
    assert!(
        pause.wait_reached(Duration::from_secs(30)),
        "retry did not reach the pause"
    );
    let hook = fail_until_cleared(&metadata_file);
    let second = state
        .rebuild_index()
        .expect("second rebuild while retry waits");
    assert!(!second.complete);
    drop(hook);
    assert_eq!(
        ligpit_lib::commands::testing::scan_retry_threads(),
        1,
        "a rebuild during a waiting retry must not start a second retry thread"
    );
    pause.release();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let rows = state.list_shelf("Receipts").expect("shelf");
        if rows
            .first()
            .is_some_and(|row| row.store.as_deref() == Some("Acme Hardware"))
        {
            break;
        }
        if Instant::now() >= deadline {
            panic!("the single retry thread did not recover the paper");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(ligpit_lib::commands::testing::scan_retry_threads(), 1);
    drop(state);
}

#[test]
fn switching_folders_stops_a_paused_retry_and_never_touches_the_new_folder() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-q100b-folder-switch", "Receipts/2026/paper.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    let other_vault = fx._temp.path().join("OtherVault");
    vault::create_vault(&other_vault).expect("other vault");
    let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
    let state = AppState::new(&fx.app_data, Arc::new(FixedEngine));
    state.vault_use_existing(&fx.vault).expect("vault opens");
    let hook = fail_until_cleared(&metadata_file);
    let pause = vault::testing::pause_next_reconcile_between_scan_and_write();
    let report = state.rebuild_index().expect("rebuild schedules retry");
    assert!(!report.complete);
    drop(hook);
    assert!(
        pause.wait_reached(Duration::from_secs(30)),
        "retry did not reach the pause"
    );
    vault::testing::reset_reconcile_scans();
    vault::testing::reset_retry_probes();
    state
        .vault_choose(&other_vault)
        .expect("person switches folders while the retry waits");
    pause.release();
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(
        vault::testing::reconcile_scans(),
        0,
        "the old folder's retry must stop when the person switches folders"
    );
    assert_eq!(
        vault::testing::retry_probes(),
        0,
        "the old folder's retry must not keep probing after the switch"
    );
    assert_eq!(
        state.vault_status().vault.as_deref(),
        Some(other_vault.to_string_lossy().as_ref())
    );
    drop(state);
}

#[test]
fn closing_the_app_stops_a_paused_retry_at_once() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-q100b-app-close", "Receipts/2026/paper.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
    let state = AppState::new(&fx.app_data, Arc::new(FixedEngine));
    state.vault_use_existing(&fx.vault).expect("vault opens");
    let hook = fail_until_cleared(&metadata_file);
    let pause = vault::testing::pause_next_reconcile_between_scan_and_write();
    let report = state.rebuild_index().expect("rebuild schedules retry");
    assert!(!report.complete);
    drop(hook);
    assert!(
        pause.wait_reached(Duration::from_secs(30)),
        "retry did not reach the pause"
    );
    let started = Instant::now();
    drop(state);
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(500),
        "closing the app took {elapsed:?} to stop the waiting retry"
    );
    pause.release();
}

#[test]
fn retry_paused_between_scan_and_write_keeps_a_person_rotation() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-q100b-pause-rotate", "Receipts/2026/invented.txt");
    let initial = metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by");
    metadata::write_metadata(&fx.vault, &initial).expect("metadata");
    let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
    let state = AppState::new(&fx.app_data, Arc::new(FixedEngine));
    state.vault_use_existing(&fx.vault).expect("vault opens");
    let row = state
        .list_shelf("Receipts")
        .expect("shelf")
        .into_iter()
        .next()
        .expect("row");
    let mut stale = initial;
    stale.extra.insert(
        "invented".to_string(),
        serde_json::Value::String("fresh read".to_string()),
    );
    metadata::write_metadata(&fx.vault, &stale).expect("metadata rewritten");
    let hook = fail_until_cleared(&metadata_file);
    let pause = vault::testing::pause_next_reconcile_between_scan_and_write();
    let report = state.rebuild_index().expect("rebuild schedules retry");
    assert!(!report.complete);
    drop(hook);
    if !pause.wait_reached(Duration::from_secs(30)) {
        pause.release();
        panic!("retry did not reach the pause before the index write");
    }
    let turned = state
        .rotate_file(row.id, true)
        .expect("person rotates while retry waits");
    assert_eq!(turned.rotated_deg, 90);
    pause.release();
    std::thread::sleep(Duration::from_millis(1200));
    let rows = state.list_shelf("Receipts").expect("shelf");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].rotated_deg, 90,
        "the person's rotation must not be undone by the waiting retry"
    );
    let saved = metadata::read_metadata(&fx.vault, &fx.sha)
        .expect("metadata read")
        .expect("record");
    assert_eq!(
        saved.rotated_deg,
        Some(90),
        "the saved rotation must not be overwritten by the waiting retry"
    );
    drop(state);
}

#[test]
fn retry_paused_between_scan_and_write_keeps_a_person_reminder() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-q100b-pause-reminder", "Receipts/2026/invented.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
    let state = AppState::new(&fx.app_data, Arc::new(FixedEngine));
    state.vault_use_existing(&fx.vault).expect("vault opens");
    let hook = fail_until_cleared(&metadata_file);
    let pause = vault::testing::pause_next_reconcile_between_scan_and_write();
    let report = state.rebuild_index().expect("rebuild schedules retry");
    assert!(!report.complete);
    drop(hook);
    if !pause.wait_reached(Duration::from_secs(30)) {
        pause.release();
        panic!("retry did not reach the pause before the index write");
    }
    state
        .set_reminder(&fx.sha, "2026-10-01", Some("Changed note"))
        .expect("person changes the reminder while retry waits");
    pause.release();
    std::thread::sleep(Duration::from_millis(1200));
    let rows = state.list_shelf("Receipts").expect("shelf");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].due_date.as_deref(),
        Some("2026-10-01"),
        "the person's reminder date must not be undone by the waiting retry"
    );
    assert_eq!(
        rows[0].reminder_note.as_deref(),
        Some("Changed note"),
        "the person's reminder note must not be undone by the waiting retry"
    );
    let saved = metadata::read_metadata(&fx.vault, &fx.sha)
        .expect("metadata read")
        .expect("record");
    assert_eq!(saved.due_date.as_deref(), Some("2026-10-01"));
    assert_eq!(saved.reminder_note.as_deref(), Some("Changed note"));
    drop(state);
}

#[test]
fn retry_paused_before_apply_lock_keeps_a_person_rotation() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture(
        "ligpit-q100b-pause-before-lock",
        "Receipts/2026/invented.txt",
    );
    let initial = metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by");
    metadata::write_metadata(&fx.vault, &initial).expect("metadata");
    let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
    let state = AppState::new(&fx.app_data, Arc::new(FixedEngine));
    state.vault_use_existing(&fx.vault).expect("vault opens");
    let row = state
        .list_shelf("Receipts")
        .expect("shelf")
        .into_iter()
        .next()
        .expect("row");
    let mut stale = initial;
    stale.extra.insert(
        "invented".to_string(),
        serde_json::Value::String("fresh read".to_string()),
    );
    metadata::write_metadata(&fx.vault, &stale).expect("metadata rewritten");
    let hook = fail_until_cleared(&metadata_file);
    let pause = vault::testing::pause_next_reconcile_before_apply_lock();
    let report = state.rebuild_index().expect("rebuild schedules retry");
    assert!(!report.complete);
    drop(hook);
    if !pause.wait_reached(Duration::from_secs(30)) {
        pause.release();
        panic!("retry did not reach the pause before the index write lock");
    }
    let turned = state
        .rotate_file(row.id, true)
        .expect("person rotates while retry waits for the index write lock");
    assert_eq!(turned.rotated_deg, 90);
    pause.release();
    std::thread::sleep(Duration::from_millis(1200));
    let rows = state.list_shelf("Receipts").expect("shelf");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].rotated_deg, 90,
        "the person's rotation must not be undone after the retry passed its first check"
    );
    let saved = metadata::read_metadata(&fx.vault, &fx.sha)
        .expect("metadata read")
        .expect("record");
    assert_eq!(saved.rotated_deg, Some(90));
    drop(state);
}

fn path_mismatch_fixture(prefix: &str) -> (Fixture, PathBuf) {
    let fx = fixture(prefix, "Receipts/2026/invented.pdf");
    let mut record = metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by");
    record.last_known_rel_path = "Inbox/invented.pdf".to_string();
    metadata::write_metadata(&fx.vault, &record).expect("metadata");
    let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
    (fx, metadata_file)
}

#[test]
fn switching_folders_during_a_retry_scan_stops_it_before_it_touches_metadata() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (fx, metadata_file) = path_mismatch_fixture("ligpit-q100b-scan-switch");
    let before = read_file(&metadata_file);
    let other_vault = fx._temp.path().join("OtherVault");
    vault::create_vault(&other_vault).expect("other vault");
    let hook = fail_until_cleared(&metadata_file);
    let pause = vault::testing::pause_next_reconcile_during_scan();
    let state = Arc::new(AppState::new(&fx.app_data, Arc::new(FixedEngine)));
    state.vault_use_existing(&fx.vault).expect("vault opens");
    drop(hook);
    if !pause.wait_reached(Duration::from_secs(30)) {
        pause.release();
        panic!("retry did not pause during its scan");
    }
    assert_eq!(read_file(&metadata_file), before);
    let (tx, rx) = std::sync::mpsc::channel();
    let choosing = Arc::clone(&state);
    let other = other_vault.clone();
    let chooser = std::thread::spawn(move || {
        let result = choosing.vault_choose(&other);
        let _ = tx.send(result.is_ok());
    });
    let switched = rx.recv_timeout(Duration::from_millis(700)).unwrap_or(false);
    pause.release();
    chooser.join().expect("switch thread finished");
    assert!(
        switched,
        "switching folders must not wait for the paused retry scan"
    );
    assert_eq!(
        state.vault_status().vault.as_deref(),
        Some(other_vault.to_string_lossy().as_ref())
    );
    assert_eq!(
        read_file(&metadata_file),
        before,
        "a retry scan cancelled by a folder switch must not repair metadata afterwards"
    );
}

#[test]
fn closing_the_app_during_a_retry_scan_stops_it_without_touching_metadata() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (fx, metadata_file) = path_mismatch_fixture("ligpit-q100b-scan-close");
    let before = read_file(&metadata_file);
    let hook = fail_until_cleared(&metadata_file);
    let pause = vault::testing::pause_next_reconcile_during_scan();
    let state = AppState::new(&fx.app_data, Arc::new(FixedEngine));
    state.vault_use_existing(&fx.vault).expect("vault opens");
    drop(hook);
    if !pause.wait_reached(Duration::from_secs(30)) {
        pause.release();
        panic!("retry did not pause during its scan");
    }
    assert_eq!(read_file(&metadata_file), before);
    let (tx, rx) = std::sync::mpsc::channel();
    let closer = std::thread::spawn(move || {
        drop(state);
        let _ = tx.send(());
    });
    let closed_in_time = rx.recv_timeout(Duration::from_millis(500)).is_ok();
    pause.release();
    closer.join().expect("close thread finished");
    assert!(
        closed_in_time,
        "closing the app must not wait for a paused retry scan"
    );
    assert_eq!(
        read_file(&metadata_file),
        before,
        "a retry scan cancelled by app close must not repair metadata afterwards"
    );
}

#[test]
#[ignore]
fn measure_lasting_record_failure_work_5000() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let count: usize = std::env::var("Q100B_PAPERS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(5000);
    let seconds: u64 = std::env::var("Q100B_SECONDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(62);
    let temp = temp_dir("ligpit-q100b-measure-lasting");
    let vault = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    vault::create_vault(&vault).expect("vault");
    let setup = Instant::now();
    let mut first_file = None;
    for index in 0..count {
        let rel = format!("Receipts/2026/paper-{index:04}.txt");
        let path = vault.join(&rel);
        write_file(&path, format!("invented lasting bytes {index}").as_bytes());
        let sha = fsops::sha256_file(&path).expect("hash");
        metadata::write_metadata(
            &vault,
            &Metadata {
                version: 1,
                sha256: sha.clone(),
                last_known_rel_path: rel,
                store: Some("Acme Hardware".to_string()),
                item: Some("Receipt".to_string()),
                date: Some("2026-03-14".to_string()),
                due_date: Some("2026-04-01".to_string()),
                reminder_note: Some("Return by".to_string()),
                state: "pending".to_string(),
                snoozed_until: None,
                filed_at_us: None,
                rotated_deg: None,
                extra: Default::default(),
            },
        )
        .expect("metadata");
        if index == 0 {
            first_file = Some(metadata::metadata_path(&vault, &sha));
        }
    }
    let setup_ms = setup.elapsed().as_secs_f64() * 1000.0;
    let failed_file = first_file.expect("first record");
    let state = AppState::new(&app_data, Arc::new(FixedEngine));
    let opened = Instant::now();
    state.vault_use_existing(&vault).expect("vault opens");
    let open_ms = opened.elapsed().as_secs_f64() * 1000.0;
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
    let reads = Arc::new(AtomicUsize::new(0));
    let times: Arc<Mutex<Vec<Duration>>> = Arc::new(Mutex::new(Vec::new()));
    let started = Instant::now();
    let counted = Arc::clone(&reads);
    let stamped = Arc::clone(&times);
    let hook_path = failed_file.clone();
    meta_testing::set_read_hook(move |candidate| {
        if candidate == hook_path {
            counted.fetch_add(1, Ordering::SeqCst);
            stamped
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(started.elapsed());
            Some(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "invented lasting sharing lock",
            ))
        } else {
            None
        }
    });
    let _hook = ReadHookGuard;
    let rebuild = Instant::now();
    let report = state.rebuild_index().expect("rebuild schedules retry");
    assert!(!report.complete);
    let rebuild_ms = rebuild.elapsed().as_secs_f64() * 1000.0;
    vault::testing::reset_reconcile_scans();
    vault::testing::reset_retry_probes();
    reads.store(0, Ordering::SeqCst);
    times.lock().unwrap_or_else(|p| p.into_inner()).clear();
    let measured = Instant::now();
    std::thread::sleep(Duration::from_secs(seconds));
    let probe_times = times.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let first_minute = probe_times
        .iter()
        .filter(|at| at.as_secs_f64() <= 60.0)
        .count();
    let after_minute = probe_times.len().saturating_sub(first_minute);
    println!(
        "MEASURE lasting_failure papers={} setup_ms={:.2} open_ms={:.2} rebuild_ms={:.2} window_s={} meta_reads={} retry_probes={} reconcile_scans={} first_minute_probes={} after_minute_probes={} hourly_probes_steady={} probe_times_ms={:?}",
        count,
        setup_ms,
        open_ms,
        rebuild_ms,
        seconds,
        reads.load(Ordering::SeqCst),
        vault::testing::retry_probes(),
        vault::testing::reconcile_scans(),
        first_minute,
        after_minute,
        12,
        probe_times
            .iter()
            .map(|at| (at.as_secs_f64() * 1000.0).round() as u64)
            .collect::<Vec<_>>()
    );
    assert_eq!(vault::testing::reconcile_scans(), 0);
    assert!(measured.elapsed() >= Duration::from_secs(seconds));
    drop(state);
}

#[test]
fn recovered_record_shows_and_wakes_when_another_issue_is_permanent() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture("ligpit-q100b-mixed", "Bills/2026/paper.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Bill", "2026-04-01", "Pay by"),
    )
    .expect("metadata");
    write_file(
        &fx.vault.join("Receipts").join("2026"),
        b"invented file where a year folder belongs",
    );
    let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
    let events: Arc<Mutex<Vec<OcrProgressPayload>>> = Arc::new(Mutex::new(Vec::new()));
    let heard = Arc::clone(&events);
    let sink = Arc::new(move |payload: OcrProgressPayload| {
        heard
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(payload);
    });
    let hook = fail_until_cleared(&metadata_file);
    let state = AppState::new_with_sink(&fx.app_data, Arc::new(FixedEngine), sink);
    state.vault_use_existing(&fx.vault).expect("vault opens");
    drop(hook);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let recovered = state
            .list_shelf("Bills")
            .expect("shelf")
            .first()
            .and_then(|row| row.store.clone());
        let seen = events
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .any(|payload| payload.files.iter().any(|file| file.rel_path == fx.rel));
        if recovered.as_deref() == Some("Acme Hardware") && seen {
            break;
        }
        if Instant::now() >= deadline {
            panic!(
                "a recovered record must still show and send the event beside a permanent issue"
            );
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    drop(state);
}

#[test]
fn one_ready_record_recovers_while_another_stays_locked() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (_temp, vault, app_data, records) = fixture_with_papers("ligpit-q100b-partial-recover", 2);
    let first_file = records[0].1.clone();
    let second_file = records[1].1.clone();
    let first_sha = records[0].0.clone();
    let second_sha = records[1].0.clone();
    let second_rel = "Receipts/2026/paper-0001.pdf".to_string();
    let fail_second = Arc::new(AtomicBool::new(true));
    let flag_second = Arc::clone(&fail_second);
    let hook_first = first_file.clone();
    let hook_second = second_file.clone();
    meta_testing::set_read_hook(move |candidate| {
        if candidate == hook_first {
            Some(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "invented lasting sharing lock",
            ))
        } else if candidate == hook_second && flag_second.load(Ordering::SeqCst) {
            Some(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "invented temporary sharing lock",
            ))
        } else {
            None
        }
    });
    let _hook = ReadHookGuard;
    let events: Arc<Mutex<Vec<OcrProgressPayload>>> = Arc::new(Mutex::new(Vec::new()));
    let heard = Arc::clone(&events);
    let sink = Arc::new(move |payload: OcrProgressPayload| {
        heard
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(payload);
    });
    let state = AppState::new_with_sink(&app_data, Arc::new(FixedEngine), sink);
    state.vault_use_existing(&vault).expect("vault opens");
    assert_eq!(state.list_shelf("Receipts").expect("shelf").len(), 2);
    fail_second.store(false, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let rows = state.list_shelf("Receipts").expect("shelf");
        let recovered_second = rows
            .iter()
            .find(|row| row.sha256 == second_sha)
            .and_then(|row| row.store.clone());
        let first_still_unread = rows
            .iter()
            .find(|row| row.sha256 == first_sha)
            .and_then(|row| row.store.clone())
            .is_none();
        let event_seen = events
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .any(|payload| payload.files.iter().any(|file| file.rel_path == second_rel));
        if recovered_second.as_deref() == Some("Acme Hardware") && first_still_unread && event_seen
        {
            break;
        }
        if Instant::now() >= deadline {
            panic!("the ready record did not recover while the other stayed locked");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let state_after = state.list_shelf("Receipts").expect("shelf");
    assert_eq!(
        state_after
            .iter()
            .find(|row| row.sha256 == first_sha)
            .and_then(|row| row.store.clone()),
        None,
        "the still-locked record stays unread"
    );
    drop(state);
}

/// Schedules a second try that cannot succeed yet, fails a folder switch, then
/// lets the file be read: the paper must still come back without a restart.
fn a_waiting_retry_outlives_a_failed_switch(prefix: &str, fail: impl FnOnce(&Fixture, &AppState)) {
    let fx = fixture(prefix, "Receipts/2026/paper.pdf");
    metadata::write_metadata(
        &fx.vault,
        &metadata_for(&fx, "Acme Hardware", "Receipt", "2026-04-01", "Return by"),
    )
    .expect("metadata");
    let metadata_file = metadata::metadata_path(&fx.vault, &fx.sha);
    let state = AppState::new(&fx.app_data, Arc::new(FixedEngine));
    state.vault_use_existing(&fx.vault).expect("vault opens");
    let hook = fail_until_cleared(&metadata_file);
    let report = state.rebuild_index().expect("rebuild schedules retry");
    assert!(!report.complete);
    fail(&fx, &state);
    drop(hook);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let rows = state.list_shelf("Receipts").expect("shelf");
        if rows
            .first()
            .is_some_and(|row| row.store.as_deref() == Some("Acme Hardware"))
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the second try was forgotten after the failed switch"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn a_folder_that_cannot_be_made_keeps_the_waiting_retry() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    a_waiting_retry_outlives_a_failed_switch("ligpit-switch-early", |fx, state| {
        let not_a_folder = fx._temp.path().join("a-file");
        std::fs::write(&not_a_folder, b"plain file").expect("file");
        state
            .vault_choose(&not_a_folder)
            .expect_err("a file is no folder");
    });
}

#[test]
fn an_index_that_cannot_be_replaced_keeps_the_waiting_retry() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    a_waiting_retry_outlives_a_failed_switch("ligpit-switch-late", |fx, state| {
        ligpit_lib::commands::testing::fail_next_live_index_move();
        let error = state
            .vault_choose(fx._temp.path().join("OtherVault"))
            .expect_err("the switch fails");
        assert_eq!(error.code, "indexFailed");
    });
}
