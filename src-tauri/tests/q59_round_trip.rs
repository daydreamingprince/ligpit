//! Regression tests for folders moved between v0.1.0 and a newer app.

mod common;

use common::{temp_dir, write_file};
use image::DynamicImage;
use ligpit_lib::commands::{AppState, OcrState, VaultState};
use ligpit_lib::metadata::{self, Metadata};
use ligpit_lib::money::{self, DocKind, MoneyDirection, MoneyRecord, MoneySource};
use ligpit_lib::ocr::{OcrEngine, OcrOutput};
use ligpit_lib::qr::{self, Marks, QrKind, QrRecord};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

struct QuietEngine;

impl OcrEngine for QuietEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        Ok(OcrOutput {
            text: String::new(),
            lines: Vec::new(),
            engine: "q59".to_string(),
            duration_ms: 0,
        })
    }
}

fn sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn open_existing(root: &Path, app_data: &Path) -> AppState {
    let state = AppState::new(app_data, Arc::new(QuietEngine));
    state.vault_use_existing(root).expect("vault opens");
    assert_eq!(state.vault_status().state, VaultState::Ready);
    state
}

fn moved_paper_fields(metadata: &mut Metadata, sha256: &str, rel_path: &str) {
    metadata.sha256 = sha256.to_string();
    metadata.last_known_rel_path = rel_path.to_string();
}

fn qr_record(sha256: &str, rel_path: &str) -> QrRecord {
    QrRecord {
        version: qr::QR_RECORD_VERSION,
        sha256: sha256.to_string(),
        last_known_rel_path: rel_path.to_string(),
        kind: QrKind::Link,
        person_label: Some("Invented Person".to_string()),
        app_label: Some("Invented App".to_string()),
        masked_details: vec!["invented.example".to_string()],
        marks: Marks {
            fixed_amount: None,
            looks_single_use: false,
            expiry: None,
        },
    }
}

fn seed_migrated_paper(vault: &Path) -> (String, String, String) {
    let rel_path = "Receipts/2026/invented.png";
    let old_bytes = b"old invented bytes";
    let new_bytes = b"new invented bytes";
    let old_sha = sha256(old_bytes);
    let new_sha = sha256(new_bytes);
    write_file(&vault.join(rel_path), new_bytes);

    let mut old_metadata = Metadata::new(&old_sha, rel_path);
    old_metadata.store = Some("Corner Shop".to_string());
    old_metadata.item = Some("Invented Kettle".to_string());
    old_metadata.date = Some("2026-03-14".to_string());
    old_metadata.due_date = Some("2027-04-01".to_string());
    old_metadata.reminder_note = Some("keep this note".to_string());
    old_metadata.state = "pending".to_string();
    old_metadata.extra.insert(
        "reminderOriginUs".to_string(),
        serde_json::json!(1_700_000_000_000_000i64),
    );
    let mut new_metadata = old_metadata.clone();
    moved_paper_fields(&mut new_metadata, &new_sha, rel_path);
    metadata::write_metadata(vault, &old_metadata).expect("old metadata kept by v0.1.0");
    metadata::write_metadata(vault, &new_metadata).expect("new metadata written by v0.1.0");

    let mut money = MoneyRecord::new(&old_sha, rel_path, DocKind::Receipt, MoneySource::Typed);
    money.total_minor = Some("4500".to_string());
    money.places = 0;
    money.currency = Some("JPY".to_string());
    money.money_direction = Some(MoneyDirection::Out);
    money.amount_needs_check = false;
    money::write(vault, &money).expect("old money record");

    let qr = qr_record(&old_sha, rel_path);
    qr::write_record(vault, &qr).expect("old qr record");

    (old_sha, new_sha, rel_path.to_string())
}

#[test]
fn opening_a_v010_moved_paper_recovers_its_money_and_qr_records() {
    let temp = temp_dir("ligpit-q59-migrated-recovery");
    let vault = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    write_file(&vault.join("Inbox/.keep"), b"");
    std::fs::create_dir_all(&app_data).expect("app data dir");
    let (old_sha, new_sha, rel_path) = seed_migrated_paper(&vault);

    let old_money_bytes = common::read_file(&money::record_path(&vault, &old_sha));
    let old_qr_bytes = common::read_file(&qr::record_path(&vault, &old_sha));

    let state = open_existing(&vault, &app_data);
    let _ = state.wait_until_money_idle(std::time::Duration::from_secs(5));

    let recovered_money = money::read(&vault, &new_sha)
        .expect("read recovered money")
        .expect("money follows the moved paper");
    assert_eq!(recovered_money.total_minor.as_deref(), Some("4500"));
    assert_eq!(recovered_money.currency.as_deref(), Some("JPY"));
    assert_eq!(recovered_money.places, 0);
    assert_eq!(recovered_money.source, MoneySource::Typed);
    assert_eq!(recovered_money.last_known_rel_path, rel_path);
    assert!(recovered_money.amount_needs_check);
    assert_eq!(
        common::read_file(&money::record_path(&vault, &old_sha)),
        old_money_bytes
    );

    let recovered_qr = qr::read_record(&vault, &new_sha)
        .expect("read recovered qr")
        .expect("qr follows the moved paper");
    assert_eq!(recovered_qr, qr_record(&new_sha, &rel_path));
    assert_eq!(
        common::read_file(&qr::record_path(&vault, &old_sha)),
        old_qr_bytes
    );

    let metadata = metadata::read_metadata(&vault, &new_sha)
        .expect("read metadata")
        .expect("moved metadata");
    assert_eq!(
        metadata.extra.get("reminderOriginUs"),
        Some(&serde_json::json!(1_700_000_000_000_000i64))
    );
}

#[test]
fn opening_a_twice_moved_paper_recovers_from_the_latest_old_copy() {
    let temp = temp_dir("ligpit-q59-migrated-twice");
    let vault = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    write_file(&vault.join("Inbox/.keep"), b"");
    std::fs::create_dir_all(&app_data).expect("app data dir");
    let rel_path = "Receipts/2026/moved-twice.png";
    let old_one_sha = sha256(b"invented first bytes");
    let old_two_sha = sha256(b"invented second bytes");
    let new_sha = sha256(b"invented third bytes");
    write_file(&vault.join(rel_path), b"invented third bytes");

    let mut metadata = Metadata::new(&old_one_sha, rel_path);
    metadata.store = Some("Corner Shop".to_string());
    metadata.item = Some("Invented Lamp".to_string());
    metadata.date = Some("2026-04-02".to_string());
    metadata.due_date = Some("2027-05-03".to_string());
    metadata.reminder_note = Some("chain note".to_string());
    metadata.state = "pending".to_string();
    metadata.filed_at_us = Some(1_700_000_000_000_000);
    metadata.extra.insert(
        "reminderOriginUs".to_string(),
        serde_json::json!(1_700_000_000_000_000i64),
    );
    metadata.set_rotation_deg(180);
    metadata::write_metadata(&vault, &metadata).expect("first old metadata");
    thread::sleep(Duration::from_millis(20));

    let mut old_two_metadata = metadata.clone();
    moved_paper_fields(&mut old_two_metadata, &old_two_sha, rel_path);
    old_two_metadata.set_rotation_deg(0);
    metadata::write_metadata(&vault, &old_two_metadata).expect("second old metadata");
    thread::sleep(Duration::from_millis(20));

    let mut new_metadata = metadata.clone();
    moved_paper_fields(&mut new_metadata, &new_sha, rel_path);
    new_metadata.set_rotation_deg(0);
    metadata::write_metadata(&vault, &new_metadata).expect("new metadata");

    let mut old_one_money =
        MoneyRecord::new(&old_one_sha, rel_path, DocKind::Receipt, MoneySource::Typed);
    old_one_money.total_minor = Some("500".to_string());
    old_one_money.places = 2;
    old_one_money.currency = Some("USD".to_string());
    old_one_money.money_direction = Some(MoneyDirection::Out);
    money::write(&vault, &old_one_money).expect("first old money");
    thread::sleep(Duration::from_millis(20));

    let mut old_two_money = old_one_money.clone();
    old_two_money.sha256 = old_two_sha.clone();
    old_two_money.total_minor = Some("4500".to_string());
    old_two_money.currency = Some("JPY".to_string());
    old_two_money.places = 0;
    money::write(&vault, &old_two_money).expect("second old money");
    thread::sleep(Duration::from_millis(20));
    let _ = money::read(&vault, &old_one_sha).expect("old one money read");

    let mut old_one_qr = qr_record(&old_one_sha, rel_path);
    old_one_qr.person_label = Some("Old One".to_string());
    qr::write_record(&vault, &old_one_qr).expect("first old qr");
    thread::sleep(Duration::from_millis(20));
    let mut old_two_qr = old_one_qr.clone();
    old_two_qr.sha256 = old_two_sha.clone();
    old_two_qr.person_label = Some("Old Two".to_string());
    qr::write_record(&vault, &old_two_qr).expect("second old qr");

    let old_one_money_bytes = common::read_file(&money::record_path(&vault, &old_one_sha));
    let old_two_money_bytes = common::read_file(&money::record_path(&vault, &old_two_sha));
    let old_one_qr_bytes = common::read_file(&qr::record_path(&vault, &old_one_sha));
    let old_two_qr_bytes = common::read_file(&qr::record_path(&vault, &old_two_sha));

    let state = open_existing(&vault, &app_data);
    let _ = state.wait_until_money_idle(Duration::from_secs(5));

    let recovered_money = money::read(&vault, &new_sha)
        .expect("read recovered money")
        .expect("money follows the twice moved paper");
    assert_eq!(recovered_money.total_minor.as_deref(), Some("4500"));
    assert_eq!(recovered_money.currency.as_deref(), Some("JPY"));
    assert_eq!(recovered_money.source, MoneySource::Typed);
    assert_eq!(
        common::read_file(&money::record_path(&vault, &old_one_sha)),
        old_one_money_bytes
    );
    assert_eq!(
        common::read_file(&money::record_path(&vault, &old_two_sha)),
        old_two_money_bytes
    );

    let recovered_qr = qr::read_record(&vault, &new_sha)
        .expect("read recovered qr")
        .expect("qr follows the twice moved paper");
    assert_eq!(recovered_qr.person_label.as_deref(), Some("Old Two"));
    assert_eq!(
        common::read_file(&qr::record_path(&vault, &old_one_sha)),
        old_one_qr_bytes
    );
    assert_eq!(
        common::read_file(&qr::record_path(&vault, &old_two_sha)),
        old_two_qr_bytes
    );
}

#[test]
fn opening_a_moved_then_edited_paper_follows_the_old_details_path() {
    let temp = temp_dir("ligpit-q59-moved-then-edited");
    let vault = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    write_file(&vault.join("Inbox/.keep"), b"");
    std::fs::create_dir_all(&app_data).expect("app data dir");
    let old_path = "Receipts/2026/invented.png";
    let new_path = "Important/2026/invented-renamed.png";
    let old_sha = sha256(b"invented before move bytes");
    let new_sha = sha256(b"invented after move edit bytes");
    write_file(&vault.join(new_path), b"invented after move edit bytes");

    let mut metadata = Metadata::new(&old_sha, new_path);
    metadata.store = Some("Corner Shop".to_string());
    metadata.item = Some("Invented Fan".to_string());
    metadata.date = Some("2026-05-06".to_string());
    metadata.due_date = Some("2027-06-07".to_string());
    metadata.reminder_note = Some("moved note".to_string());
    metadata.state = "pending".to_string();
    metadata.filed_at_us = Some(1_700_000_000_000_000);
    metadata.extra.insert(
        "reminderOriginUs".to_string(),
        serde_json::json!(1_700_000_000_000_000i64),
    );
    metadata::write_metadata(&vault, &metadata).expect("old metadata at new path");
    let mut new_metadata = metadata.clone();
    moved_paper_fields(&mut new_metadata, &new_sha, new_path);
    metadata::write_metadata(&vault, &new_metadata).expect("new metadata");

    let mut money = MoneyRecord::new(&old_sha, old_path, DocKind::Receipt, MoneySource::Typed);
    money.total_minor = Some("8800".to_string());
    money.places = 2;
    money.currency = Some("PHP".to_string());
    money.money_direction = Some(MoneyDirection::Out);
    money::write(&vault, &money).expect("old money record keeps old path");
    let old_money_bytes = common::read_file(&money::record_path(&vault, &old_sha));

    let qr = qr_record(&old_sha, old_path);
    qr::write_record(&vault, &qr).expect("old qr record keeps old path");
    let old_qr_bytes = common::read_file(&qr::record_path(&vault, &old_sha));

    let state = open_existing(&vault, &app_data);
    let _ = state.wait_until_money_idle(Duration::from_secs(5));

    let recovered_money = money::read(&vault, &new_sha)
        .expect("read recovered money")
        .expect("money follows a moved then edited paper");
    assert_eq!(recovered_money.total_minor.as_deref(), Some("8800"));
    assert_eq!(recovered_money.currency.as_deref(), Some("PHP"));
    assert_eq!(recovered_money.source, MoneySource::Typed);
    assert!(recovered_money.amount_needs_check);
    assert_eq!(recovered_money.last_known_rel_path, new_path);
    assert_eq!(
        common::read_file(&money::record_path(&vault, &old_sha)),
        old_money_bytes,
        "the stale old money record is kept unchanged"
    );

    let recovered_qr = qr::read_record(&vault, &new_sha)
        .expect("read recovered qr")
        .expect("qr follows a moved then edited paper");
    assert_eq!(
        recovered_qr.person_label.as_deref(),
        Some("Invented Person")
    );
    assert_eq!(recovered_qr.last_known_rel_path, new_path);
    assert_eq!(
        common::read_file(&qr::record_path(&vault, &old_sha)),
        old_qr_bytes,
        "the stale old qr record is kept unchanged"
    );
}

#[test]
fn qr_recovery_without_details_refuses_to_guess_between_two_orphans() {
    let temp = temp_dir("ligpit-q59-qr-ambiguous");
    let vault = temp.path();
    let rel_path = "Receipts/2026/shared.png";
    let old_a = qr_record(&sha256(b"qr orphan a"), rel_path);
    let old_b = qr_record(&sha256(b"qr orphan b"), rel_path);
    qr::write_record(vault, &old_a).expect("first orphan qr");
    qr::write_record(vault, &old_b).expect("second orphan qr");
    let a_bytes = common::read_file(&qr::record_path(vault, &old_a.sha256));
    let b_bytes = common::read_file(&qr::record_path(vault, &old_b.sha256));
    let new_sha = sha256(b"qr new paper");
    let recovered = qr::recover_left_behind(vault, &[(&new_sha, rel_path)])
        .expect("ambiguous qr recovery runs");
    assert!(recovered.is_empty());
    assert!(!qr::record_path(vault, &new_sha).exists());
    assert_eq!(
        common::read_file(&qr::record_path(vault, &old_a.sha256)),
        a_bytes
    );
    assert_eq!(
        common::read_file(&qr::record_path(vault, &old_b.sha256)),
        b_bytes
    );
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create copied dir");
    for entry in std::fs::read_dir(from).expect("read fixture dir") {
        let entry = entry.expect("fixture entry");
        let kind = entry.file_type().expect("fixture entry kind");
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).expect("copy fixture file");
        }
    }
}

fn tree_size(path: &Path) -> u64 {
    let mut total = 0;
    for entry in std::fs::read_dir(path).expect("read tree dir") {
        let entry = entry.expect("tree entry");
        let kind = entry.file_type().expect("tree entry kind");
        if kind.is_dir() {
            total += tree_size(&entry.path());
        } else {
            total += entry.metadata().expect("entry metadata").len();
        }
    }
    total
}

fn file_map(root: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut std::collections::BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).expect("read map dir") {
            let entry = entry.expect("map entry");
            let kind = entry.file_type().expect("map kind");
            if kind.is_dir() {
                walk(root, &entry.path(), out);
            } else {
                let rel = entry
                    .path()
                    .strip_prefix(root)
                    .expect("relative path")
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel, common::read_file(&entry.path()));
            }
        }
    }
    let mut out = std::collections::BTreeMap::new();
    walk(root, root, &mut out);
    out
}

#[test]
fn checked_in_v010_folder_opens_with_its_invented_papers_and_details() {
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v010-round-trip/Vault");
    assert!(tree_size(&fixture) < 300 * 1024, "fixture must stay small");
    let temp = temp_dir("ligpit-q59-fixture");
    let vault = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    copy_tree(&fixture, &vault);
    std::fs::create_dir_all(&app_data).expect("app data dir");

    let paper_before: std::collections::BTreeMap<String, Vec<u8>> = file_map(&vault)
        .into_iter()
        .filter(|(rel, _)| !rel.starts_with(".ligpit/"))
        .collect();
    let metadata_before: std::collections::BTreeMap<String, Vec<u8>> = file_map(&vault)
        .into_iter()
        .filter(|(rel, _)| rel.starts_with(".ligpit/metadata/"))
        .collect();
    assert_eq!(paper_before.len(), 6);
    assert_eq!(metadata_before.len(), 5);

    let state = open_existing(&vault, &app_data);
    assert!(state.wait_until_ocr_idle(Duration::from_secs(20)));
    assert!(state.wait_until_money_idle(Duration::from_secs(20)));

    let mut rows = state.list_inbox().expect("list inbox");
    let mut shelf_count = 0;
    for summary in state.shelf_summary().expect("shelf summary") {
        let shelf_rows = state.list_shelf(&summary.shelf).expect("list shelf");
        shelf_count += shelf_rows.len();
        rows.extend(shelf_rows);
    }
    rows.sort_by(|left, right| left.path.cmp(&right.path));
    assert_eq!(rows.len(), 6);
    assert_eq!(shelf_count, 5);
    assert_eq!(state.list_inbox().expect("inbox again").len(), 1);
    assert_eq!(
        rows.iter().map(|row| row.path.as_str()).collect::<Vec<_>>(),
        vec![
            "Bills/2026/kettle.png",
            "Important/2026/letter.png",
            "Inbox/f206.png",
            "Medical/2026/fan.png",
            "Medical/2026/passport-again.png",
            "Warranties/2026/ladder-warranty.png",
        ]
    );
    let expected = [
        (
            "Bills/2026/kettle.png",
            "Corner Shop",
            "Invented Kettle",
            Some("2026-03-01"),
            Some("2027-03-01"),
            Some("Invented reminder A"),
            Some("pending"),
            90,
        ),
        (
            "Important/2026/letter.png",
            "Example Post",
            "Invented Letter",
            Some("2026-07-04"),
            Some("2027-01-05"),
            Some("Invented reminder C"),
            Some("pending"),
            0,
        ),
        ("Inbox/f206.png", "", "", None, None, None, Some("none"), 0),
        (
            "Medical/2026/fan.png",
            "Corner Shop",
            "Invented Fan",
            Some("2026-08-05"),
            None,
            None,
            Some("none"),
            270,
        ),
        (
            "Medical/2026/passport-again.png",
            "Example Office",
            "Invented Passport",
            Some("2026-06-03"),
            Some("2027-02-03"),
            Some("Invented reminder D"),
            Some("pending"),
            0,
        ),
        (
            "Warranties/2026/ladder-warranty.png",
            "Acme Hardware",
            "Invented Ladder",
            Some("2026-04-02"),
            Some("2027-04-15"),
            Some("Invented reminder B"),
            Some("pending"),
            0,
        ),
    ];
    for (row, exp) in rows.iter().zip(expected) {
        assert_eq!(row.path, exp.0);
        assert_eq!(row.store.as_deref().unwrap_or(""), exp.1);
        assert_eq!(row.item.as_deref().unwrap_or(""), exp.2);
        assert_eq!(row.date.as_deref(), exp.3);
        assert_eq!(row.due_date.as_deref(), exp.4);
        assert_eq!(row.reminder_note.as_deref(), exp.5);
        assert_eq!(row.state.as_deref(), exp.6);
        assert_eq!(row.rotated_deg, exp.7);
        assert_eq!(row.ocr_state, OcrState::Done);
        assert_eq!(row.sha256, sha256(&paper_before[&row.path]));
    }

    let paper_after: std::collections::BTreeMap<String, Vec<u8>> = file_map(&vault)
        .into_iter()
        .filter(|(rel, _)| !rel.starts_with(".ligpit/"))
        .collect();
    assert_eq!(paper_after, paper_before, "paper bytes stay unchanged");
    let metadata_after: std::collections::BTreeMap<String, Vec<u8>> = file_map(&vault)
        .into_iter()
        .filter(|(rel, _)| rel.starts_with(".ligpit/metadata/"))
        .collect();
    assert_eq!(
        metadata_after, metadata_before,
        "v0.1.0 metadata records are not rewritten"
    );

    let _ = state;
}
