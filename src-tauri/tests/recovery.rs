//! Unfinished-move cleanup, metadata cache writes and changed Inbox filing.
//! All fixtures are invented.

mod common;

use common::{read_file, temp_dir, write_file};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, FileEdits, OcrState, VaultState};
use ligpit_lib::db::Db;
use ligpit_lib::fsops;
use ligpit_lib::metadata::{self, Metadata};
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use ligpit_lib::vault;
#[cfg(unix)]
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
#[cfg(unix)]
use std::time::SystemTime;

static METADATA_HOOK_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct FixedEngine {
    text: String,
    calls: AtomicUsize,
}

impl FixedEngine {
    fn new(text: &str) -> Arc<Self> {
        Arc::new(Self {
            text: text.to_string(),
            calls: AtomicUsize::new(0),
        })
    }
}

impl OcrEngine for FixedEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(OcrOutput {
            text: self.text.clone(),
            lines: vec![OcrLine {
                text: self.text.clone(),
                bbox: None,
                confidence: Some(0.9),
            }],
            engine: "mock".to_string(),
            duration_ms: 1,
        })
    }
}

fn synthetic_png(seed: u8) -> Vec<u8> {
    let image = RgbImage::from_fn(16, 16, |x, y| {
        Rgb([
            seed,
            seed.wrapping_add((x * 3) as u8),
            seed.wrapping_add((y * 5) as u8),
        ])
    });
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("synthetic PNG encodes");
    cursor.into_inner()
}

fn vault_path(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(root.to_path_buf(), |path, part| path.join(part))
}

fn choose_vault(state: &AppState, root: &Path) {
    state.vault_choose(root).expect("vault should be chosen");
}

fn open_existing(app_data: &Path, root: &Path, engine: Arc<FixedEngine>) -> AppState {
    let state = AppState::new(app_data, engine);
    state.vault_use_existing(root).expect("vault opens");
    assert_eq!(state.vault_status().state, VaultState::Ready);
    state
}

#[cfg(unix)]
fn test_host_name() -> String {
    let output = std::process::Command::new("hostname")
        .output()
        .expect("hostname runs");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

#[cfg(unix)]
fn age_file(path: &Path, age: Duration) {
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("file should open for times");
    let when = SystemTime::now()
        .checked_sub(age)
        .expect("age should be representable");
    file.set_times(std::fs::FileTimes::new().set_modified(when))
        .expect("file times should be set");
}

#[cfg(unix)]
fn dead_pid() -> u32 {
    let mut child = std::process::Command::new("/usr/bin/true")
        .spawn()
        .expect("true starts");
    let pid = child.id();
    child.wait().expect("true ends");
    pid
}

#[cfg(unix)]
fn identity_token(path: &Path) -> String {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::symlink_metadata(path).expect("metadata");
    format!("unix:{}:{}", meta.dev(), meta.ino())
}

#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
fn write_journal(
    root: &Path,
    name: &str,
    sha256: &str,
    source: &str,
    destination: &str,
    expected_identity: Option<String>,
    complete: bool,
    host: &str,
    pid: u32,
) -> PathBuf {
    let value = serde_json::json!({
        "version": 1,
        "host": host,
        "pid": pid,
        "sha256": sha256,
        "source": source,
        "destination": destination,
        "expected_identity": expected_identity,
        "complete": complete
    });
    let path = root.join(".ligpit").join(name);
    write_file(&path, &serde_json::to_vec(&value).expect("journal json"));
    path
}

#[cfg(unix)]
fn shelf_count(state: &AppState, shelves: &[&str]) -> usize {
    shelves
        .iter()
        .map(|shelf| state.list_shelf(shelf).expect("shelf list").len())
        .sum()
}

#[cfg(unix)]
#[test]
fn scan_vault_never_tidies_an_unfinished_move() {
    let temp = temp_dir("ligpit-recovery-scan-race");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let bytes = synthetic_png(1);
    let source_rel = "Receipts/2026/paper.png";
    let destination_rel = "Bills/2026/paper.png";
    let source = vault_path(&root, source_rel);
    let destination = vault_path(&root, destination_rel);
    write_file(&source, &bytes);
    write_file(&destination, &bytes);
    let sha = fsops::sha256_file(&destination).expect("hash");
    let identity = identity_token(&destination);
    let journal = write_journal(
        &root,
        "move-0000000000000001.json",
        &sha,
        source_rel,
        destination_rel,
        Some(identity),
        true,
        &test_host_name(),
        std::process::id(),
    );
    let report = vault::scan_vault(&root).expect("scan");
    assert!(
        report.files.iter().any(|file| file.rel_path == source_rel),
        "source was removed by scan"
    );
    assert!(
        report
            .files
            .iter()
            .any(|file| file.rel_path == destination_rel),
        "a scan during a move must not remove the new copy"
    );
    assert!(source.is_file() && destination.is_file());
    assert!(journal.is_file(), "scan must leave the move journal alone");
}

#[cfg(unix)]
#[test]
fn open_leaves_active_or_foreign_move_journals_and_both_copies() {
    let temp = temp_dir("ligpit-recovery-open-owner");
    let cases = [
        ("active", test_host_name(), std::process::id()),
        (
            "foreign",
            "another-computer".to_string(),
            std::process::id(),
        ),
    ];
    for (label, host, pid) in cases {
        let root = temp.path().join(format!("Vault-{label}"));
        let app_data = temp.path().join(format!("app-{label}"));
        vault::create_vault(&root).expect("vault");
        let bytes = synthetic_png(2);
        let source_rel = "Receipts/2026/paper.png";
        let destination_rel = "Bills/2026/paper.png";
        let source = vault_path(&root, source_rel);
        let destination = vault_path(&root, destination_rel);
        write_file(&source, &bytes);
        write_file(&destination, &bytes);
        let sha = fsops::sha256_file(&destination).expect("hash");
        let journal = write_journal(
            &root,
            "move-0000000000000002.json",
            &sha,
            source_rel,
            destination_rel,
            Some(identity_token(&destination)),
            true,
            &host,
            pid,
        );
        let state = open_existing(&app_data, &root, FixedEngine::new("OWNER TOKEN 1111"));
        assert!(source.is_file(), "{label}: source must stay");
        assert!(destination.is_file(), "{label}: destination must stay");
        assert!(journal.is_file(), "{label}: journal must stay");
        assert_eq!(
            shelf_count(&state, &["Receipts", "Bills"]),
            2,
            "{label}: person should still see both copies"
        );
    }

    // A journal from an ended process on this computer is safe to tidy.
    let root = temp.path().join("Vault-dead");
    let app_data = temp.path().join("app-dead");
    vault::create_vault(&root).expect("vault");
    let bytes = synthetic_png(3);
    let source_rel = "Receipts/2026/paper.png";
    let destination_rel = "Bills/2026/paper.png";
    let source = vault_path(&root, source_rel);
    let destination = vault_path(&root, destination_rel);
    write_file(&source, &bytes);
    write_file(&destination, &bytes);
    let sha = fsops::sha256_file(&destination).expect("hash");
    let journal = write_journal(
        &root,
        "move-0000000000000003.json",
        &sha,
        source_rel,
        destination_rel,
        Some(identity_token(&destination)),
        true,
        &test_host_name(),
        dead_pid(),
    );
    let state = open_existing(&app_data, &root, FixedEngine::new("OWNER TOKEN 2222"));
    assert!(source.is_file(), "surviving source stays");
    assert!(!destination.exists(), "proven finished copy is tidied");
    assert!(!journal.exists(), "handled journal is removed");
    assert_eq!(shelf_count(&state, &["Receipts", "Bills"]), 1);
}

#[cfg(unix)]
#[test]
fn same_file_under_two_names_is_never_deleted() {
    let temp = temp_dir("ligpit-recovery-same-identity");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app");
    vault::create_vault(&root).expect("vault");
    let bytes = synthetic_png(4);
    let source_rel = "Receipts/2026/paper.png";
    let destination_rel = "Bills/2026/paper.png";
    let source = vault_path(&root, source_rel);
    let destination = vault_path(&root, destination_rel);
    write_file(&source, &bytes);
    fs::create_dir_all(destination.parent().expect("parent")).expect("destination dir");
    fs::hard_link(&source, &destination).expect("hard link");
    let sha = fsops::sha256_file(&source).expect("hash");
    let journal = write_journal(
        &root,
        "move-0000000000000004.json",
        &sha,
        source_rel,
        destination_rel,
        Some(identity_token(&destination)),
        true,
        &test_host_name(),
        dead_pid(),
    );
    let state = open_existing(&app_data, &root, FixedEngine::new("SAME FILE TOKEN 3333"));
    assert!(source.is_file());
    assert!(
        destination.is_file(),
        "two names for one file must not be treated as two copies"
    );
    assert!(journal.is_file());
    assert_eq!(shelf_count(&state, &["Receipts", "Bills"]), 2);
}

#[cfg(unix)]
#[test]
fn incomplete_journal_keeps_both_when_the_source_was_edited() {
    let temp = temp_dir("ligpit-recovery-edited-source");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app");
    vault::create_vault(&root).expect("vault");
    let old_bytes = synthetic_png(5);
    let edited_bytes = synthetic_png(6);
    let source_rel = "Receipts/2026/paper.png";
    let destination_rel = "Bills/2026/paper.png";
    let source = vault_path(&root, source_rel);
    let destination = vault_path(&root, destination_rel);
    write_file(&source, &edited_bytes);
    write_file(&destination, &synthetic_png(7));
    let old_sha = fsops::sha256_file(&destination).expect("hash");
    // The destination is still the journal's unfinished copy, but the source
    // no longer has the old bytes.  Neither may be deleted.
    let destination_identity = identity_token(&destination);
    let journal = write_journal(
        &root,
        "move-0000000000000005.json",
        &old_sha,
        source_rel,
        destination_rel,
        Some(destination_identity),
        false,
        &test_host_name(),
        dead_pid(),
    );
    let _ = old_bytes;
    let state = open_existing(&app_data, &root, FixedEngine::new("EDITED SOURCE 4444"));
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    assert!(source.is_file(), "edited source stays");
    assert_eq!(read_file(&source), edited_bytes);
    assert!(
        destination.is_file(),
        "destination stays when source changed"
    );
    assert!(journal.is_file());
    assert_eq!(shelf_count(&state, &["Receipts", "Bills"]), 2);
}

#[cfg(unix)]
#[test]
fn journals_are_capped_and_reject_unknown_fields_versions_and_linked_paths() {
    let temp = temp_dir("ligpit-recovery-bad-journals");
    let host = test_host_name();
    let cases = [
        "oversized",
        "unknown-field",
        "unknown-version",
        "linked-path",
    ];
    for (index, case) in cases.iter().enumerate() {
        let root = temp.path().join(format!("Vault-{case}"));
        let app_data = temp.path().join(format!("app-{case}"));
        vault::create_vault(&root).expect("vault");
        let bytes = synthetic_png(10 + index as u8);
        let source_rel = "Receipts/2026/paper.png";
        let destination_rel = "Bills/2026/paper.png";
        let source = vault_path(&root, source_rel);
        let destination = vault_path(&root, destination_rel);
        write_file(&source, &bytes);
        write_file(&destination, &bytes);
        let sha = fsops::sha256_file(&destination).expect("hash");
        let identity = identity_token(&destination);
        let journal_path = root.join(".ligpit").join("move-bad.json");
        let mut value = serde_json::json!({
            "version": 1,
            "host": host,
            "pid": dead_pid(),
            "sha256": sha,
            "source": source_rel,
            "destination": destination_rel,
            "expected_identity": identity,
            "complete": true
        });
        match *case {
            "oversized" => {
                value["padding"] = serde_json::Value::String("x".repeat(70 * 1024));
            }
            "unknown-field" => {
                value["surprise"] = serde_json::Value::Bool(true);
            }
            "unknown-version" => {
                value["version"] = serde_json::json!(2);
            }
            "linked-path" => {
                let _ = fs::remove_file(&source);
                let real_dir = root.join("Receipts").join("real");
                fs::create_dir_all(&real_dir).expect("real dir");
                let real_file = real_dir.join("paper.png");
                fs::write(&real_file, &bytes).expect("real file");
                let link = root.join("Receipts").join("linked");
                common::make_dir_link(&real_dir, &link).expect("linked dir");
                value["source"] = serde_json::json!("Receipts/linked/paper.png");
            }
            _ => unreachable!(),
        }
        write_file(
            &journal_path,
            &serde_json::to_vec(&value).expect("journal json"),
        );
        let state = open_existing(&app_data, &root, FixedEngine::new("BAD JOURNAL 5555"));
        assert!(destination.is_file(), "{case}: destination must stay");
        if *case != "linked-path" {
            assert!(source.is_file(), "{case}: source must stay");
        }
        assert!(
            journal_path.is_file(),
            "{case}: refused journal stays untouched"
        );
        assert_eq!(
            shelf_count(&state, &["Receipts", "Bills"]),
            2,
            "{case}: both copies stay visible"
        );
    }
}

#[cfg(unix)]
#[test]
fn damaged_journal_leaves_both_copies_visible() {
    let temp = temp_dir("ligpit-recovery-damaged");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app");
    vault::create_vault(&root).expect("vault");
    let bytes = synthetic_png(20);
    write_file(&vault_path(&root, "Receipts/2026/paper.png"), &bytes);
    write_file(&vault_path(&root, "Bills/2026/paper.png"), &bytes);
    let journal = root.join(".ligpit").join("move-damaged.json");
    write_file(&journal, b"{cut journal");
    let state = open_existing(&app_data, &root, FixedEngine::new("DAMAGED JOURNAL 6666"));
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    assert!(vault_path(&root, "Receipts/2026/paper.png").is_file());
    assert!(vault_path(&root, "Bills/2026/paper.png").is_file());
    assert_eq!(shelf_count(&state, &["Receipts", "Bills"]), 2);
}

#[cfg(all(unix, debug_assertions))]
#[test]
fn a_path_change_writes_the_real_metadata_record_not_the_cache_copy() {
    let temp = temp_dir("ligpit-recovery-metadata-write");
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let old_rel = "Receipts/2026/old.png";
    let new_rel = "Receipts/2026/new.png";
    let file = vault_path(&root, old_rel);
    let bytes = synthetic_png(21);
    write_file(&file, &bytes);
    let sha = fsops::sha256_file(&file).expect("hash");
    let mut record = Metadata::new(&sha, old_rel);
    record.store = Some("Acme Hardware".to_string());
    record.item = Some("Claw Hammer".to_string());
    record.date = Some("2026-03-14".to_string());
    record.due_date = Some("2028-03-04".to_string());
    record.reminder_note = Some("Keep the receipt".to_string());
    metadata::write_metadata(&root, &record).expect("metadata written");
    let state = AppState::new(&app_data, FixedEngine::new("METADATA TOKEN 7777"));
    choose_vault(&state, &root);
    drop(state);

    fs::rename(&file, vault_path(&root, new_rel)).expect("file renamed outside");
    metadata::testing::reset_reads();
    let restarted = AppState::new(&app_data, FixedEngine::new("METADATA TOKEN 7777"));
    assert!(
        metadata::testing::read_count() >= 2,
        "updating the saved path must read the real metadata file and let write validation read it"
    );
    let stored = metadata::read_metadata(&root, &sha)
        .expect("metadata read")
        .expect("metadata exists");
    assert_eq!(stored.last_known_rel_path, new_rel);
    assert_eq!(stored.store.as_deref(), Some("Acme Hardware"));
    assert_eq!(stored.item.as_deref(), Some("Claw Hammer"));
    assert_eq!(stored.due_date.as_deref(), Some("2028-03-04"));
    assert_eq!(stored.reminder_note.as_deref(), Some("Keep the receipt"));
    assert_eq!(restarted.list_shelf("Receipts").expect("shelf").len(), 1);
}

#[test]
fn metadata_fields_are_explicitly_listed_when_cache_records_are_written() {
    let Metadata {
        version,
        sha256,
        last_known_rel_path,
        store,
        item,
        date,
        due_date,
        reminder_note,
        state,
        snoozed_until,
        filed_at_us,
        rotated_deg,
        extra,
    } = Metadata::new("0".repeat(64), "Inbox/paper.png");
    let _ = (
        version,
        sha256,
        last_known_rel_path,
        store,
        item,
        date,
        due_date,
        reminder_note,
        state,
        snoozed_until,
        filed_at_us,
        rotated_deg,
        extra,
    );
}

#[test]
fn filing_a_changed_inbox_paper_takes_it_in_so_the_next_press_works() {
    let temp = temp_dir("ligpit-recovery-changed-filing");
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    let engine = FixedEngine::new("FRESH READ TOKEN 8888");
    let engine_dyn: Arc<dyn OcrEngine + Send + Sync> = engine.clone();
    let state = AppState::new(&app_data, engine_dyn);
    choose_vault(&state, &root);
    let source = temp.path().join("photo.png");
    write_file(&source, &synthetic_png(30));
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    let old_sha = imported[0].sha256.clone().expect("old sha");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    let calls_before = engine.calls.load(Ordering::SeqCst);
    let inbox_file = vault_path(&root, "Inbox/photo.png");
    state.rotate_file(id, true).expect("turn before edit");

    let new_bytes = synthetic_png(31);
    write_file(&inbox_file, &new_bytes);
    let new_sha = fsops::sha256_file(&inbox_file).expect("new hash");
    assert_ne!(new_sha, old_sha);
    let edits = FileEdits {
        shelf: Some("Receipts".to_string()),
        date: Some("2026-03-14".to_string()),
        store: Some("Acme Hardware".to_string()),
        item: Some("Claw Hammer".to_string()),
        filename: Some("filed.png".to_string()),
        due_date: Some("2028-03-04".to_string()),
        reminder_note: Some("Keep the receipt".to_string()),
        total_minor: None,
        currency: None,
        money_direction: None,
    };
    let first = state.file_file(id, edits.clone());
    let error = first.expect_err("the changed file is taken in first");
    assert_eq!(error.code, "fileChanged");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    let row = state.get_file(id).expect("row after taking in change");
    assert_eq!(row.path, "Inbox/photo.png");
    assert_eq!(row.sha256, new_sha);
    assert_eq!(row.bytes, new_bytes.len() as u64);
    assert_eq!(row.ocr_state, OcrState::Done);
    assert!(
        engine.calls.load(Ordering::SeqCst) > calls_before,
        "the changed file was read again"
    );
    assert!(
        metadata::read_ocr_record(&root, &new_sha)
            .expect("ocr read")
            .is_some(),
        "a new OCR record was saved under the new hash"
    );
    let kept = metadata::read_metadata(&root, &new_sha)
        .expect("metadata read")
        .expect("metadata moved to new hash");
    assert_eq!(kept.store.as_deref(), Some("Acme Hardware"));
    assert_eq!(kept.item.as_deref(), Some("Claw Hammer"));
    assert_eq!(kept.date.as_deref(), Some("2026-03-14"));
    assert_eq!(kept.due_date.as_deref(), Some("2028-03-04"));
    assert_eq!(kept.reminder_note.as_deref(), Some("Keep the receipt"));
    assert_eq!(kept.rotation_deg(), 90);
    assert!(
        metadata::read_metadata(&root, &old_sha)
            .expect("old metadata read")
            .is_none(),
        "the old record is moved, not duplicated"
    );

    let second = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("the next press works");
    assert_eq!(second.file.sha256, new_sha);
    assert_eq!(second.file.store.as_deref(), Some("Acme Hardware"));
    assert_eq!(second.file.item.as_deref(), Some("Claw Hammer"));
    assert_eq!(second.file.due_date.as_deref(), Some("2028-03-04"));
    assert_eq!(
        second.file.reminder_note.as_deref(),
        Some("Keep the receipt")
    );
    assert_eq!(second.file.rotated_deg, 90);
    assert_eq!(read_file(&vault_path(&root, &second.file.path)), new_bytes);
    assert_eq!(state.list_inbox().expect("inbox").len(), 0);
}
#[cfg(all(unix, debug_assertions))]
#[test]
fn move_keeps_the_source_when_the_published_copy_changes_before_delete() {
    use ligpit_lib::fsops::testing as fsops_testing;
    for case in ["deleted", "replaced", "truncated"] {
        let temp = temp_dir("ligpit-recovery-published-changed");
        let root = temp.path().join("Vault");
        vault::create_vault(&root).expect("vault");
        let bytes = synthetic_png(40);
        let source = vault_path(&root, "Inbox/paper.png");
        write_file(&source, &bytes);
        let destination_dir = vault_path(&root, "Receipts/2026");
        fs::create_dir_all(&destination_dir).expect("year dir");
        let published = destination_dir.join("paper.png");
        let published_for_fault = published.clone();
        fsops_testing::clear();
        fsops_testing::set_publish_strategy(fsops_testing::PublishStrategy::ForceHardLinkFallback);
        fsops_testing::set_fault(move |point| {
            if point == fsops_testing::FaultPoint::DeleteSource {
                match case {
                    "deleted" => {
                        let _ = fs::remove_file(&published_for_fault);
                    }
                    "replaced" => {
                        let replacement = synthetic_png(41);
                        let _ = fs::remove_file(&published_for_fault);
                        let _ = fs::write(&published_for_fault, replacement);
                    }
                    "truncated" => {
                        let _ = fs::write(&published_for_fault, b"x");
                    }
                    _ => unreachable!(),
                }
            }
            None
        });
        let error = fsops::move_into_dir(&source, &destination_dir, "paper.png")
            .expect_err("changed published copy stops the move");
        fsops_testing::clear();
        assert!(
            matches!(error, fsops::FsError::PublishedChanged { .. }),
            "{case}: expected PublishedChanged, got {error:?}"
        );
        assert!(source.is_file(), "{case}: source must stay");
        assert_eq!(read_file(&source), bytes, "{case}: source bytes must stay");
    }
}
#[allow(clippy::too_many_arguments)]
fn write_detailed_metadata(
    root: &Path,
    sha: &str,
    rel: &str,
    store: &str,
    item: &str,
    date: &str,
    due: &str,
    note: &str,
    rotation: i32,
) {
    let mut record = Metadata::new(sha, rel);
    record.store = Some(store.to_string());
    record.item = Some(item.to_string());
    record.date = Some(date.to_string());
    record.due_date = Some(due.to_string());
    record.reminder_note = Some(note.to_string());
    record.state = "pending".to_string();
    record.set_rotation_deg(rotation);
    metadata::write_metadata(root, &record).expect("detailed metadata written");
}

#[test]
fn changed_inbox_paper_keeps_an_identical_filed_twins_details() {
    let temp = temp_dir("ligpit-recovery-twin-details");
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let old_bytes = synthetic_png(50);
    let edited_bytes = synthetic_png(51);
    let inbox_file = vault_path(&root, "Inbox/edited.png");
    let twin_file = vault_path(&root, "Receipts/2026/twin.png");
    write_file(&inbox_file, &old_bytes);
    write_file(&twin_file, &old_bytes);
    let old_sha = fsops::sha256_file(&inbox_file).expect("old hash");
    write_detailed_metadata(
        &root,
        &old_sha,
        "Inbox/edited.png",
        "Shared Store",
        "Shared Item",
        "2026-01-02",
        "2028-03-04",
        "Keep both",
        90,
    );
    let state = open_existing(&app_data, &root, FixedEngine::new("TWIN TOKEN 1100"));
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    let inbox_id = state.list_inbox().expect("inbox")[0].id;
    let twin_id = state.list_shelf("Receipts").expect("shelf")[0].id;

    write_file(&inbox_file, &edited_bytes);
    let new_sha = fsops::sha256_file(&inbox_file).expect("new hash");
    let edits = FileEdits {
        shelf: Some("Bills".to_string()),
        date: Some("2026-03-15".to_string()),
        store: Some("Edited Store".to_string()),
        item: Some("Edited Item".to_string()),
        filename: Some("edited.png".to_string()),
        due_date: Some("2029-04-05".to_string()),
        reminder_note: Some("Edited note".to_string()),
        total_minor: None,
        currency: None,
        money_direction: None,
    };
    let error = state
        .file_file(inbox_id, edits)
        .expect_err("the changed paper is taken in first");
    assert_eq!(error.code, "fileChanged");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));

    let old_meta = metadata::read_metadata(&root, &old_sha)
        .expect("old metadata read")
        .expect("twin's old record stays");
    assert_eq!(old_meta.store.as_deref(), Some("Shared Store"));
    assert_eq!(old_meta.item.as_deref(), Some("Shared Item"));
    assert_eq!(old_meta.date.as_deref(), Some("2026-01-02"));
    assert_eq!(old_meta.due_date.as_deref(), Some("2028-03-04"));
    assert_eq!(old_meta.reminder_note.as_deref(), Some("Keep both"));
    assert_eq!(old_meta.rotation_deg(), 90);
    let new_meta = metadata::read_metadata(&root, &new_sha)
        .expect("new metadata read")
        .expect("edited paper's record is copied");
    assert_eq!(new_meta.store.as_deref(), Some("Edited Store"));
    assert_eq!(new_meta.item.as_deref(), Some("Edited Item"));
    assert_eq!(new_meta.date.as_deref(), Some("2026-03-15"));
    assert_eq!(new_meta.due_date.as_deref(), Some("2029-04-05"));
    assert_eq!(new_meta.reminder_note.as_deref(), Some("Edited note"));
    assert_eq!(new_meta.rotation_deg(), 90);
    let twin_row = state.get_file(twin_id).expect("twin row");
    assert_eq!(twin_row.store.as_deref(), Some("Shared Store"));
    assert_eq!(twin_row.due_date.as_deref(), Some("2028-03-04"));
    assert_eq!(twin_row.rotated_deg, 90);
    let edited_row = state.get_file(inbox_id).expect("edited row");
    assert_eq!(edited_row.sha256, new_sha);
    assert_eq!(edited_row.store.as_deref(), Some("Edited Store"));
    assert_eq!(edited_row.reminder_note.as_deref(), Some("Edited note"));
    {
        let db = Db::open(&app_data).expect("db");
        let reminders = db.reminders().expect("reminders");
        assert!(reminders.iter().any(|row| row.sha256 == old_sha
            && row.due_date == "2028-03-04"
            && row.note.as_deref() == Some("Keep both")));
        assert!(reminders.iter().any(|row| row.sha256 == new_sha
            && row.due_date == "2029-04-05"
            && row.note.as_deref() == Some("Edited note")));
    }
    drop(state);

    let restarted = AppState::new(&app_data, FixedEngine::new("TWIN TOKEN 1100"));
    let twin_row = restarted.get_file(twin_id).expect("twin after restart");
    assert_eq!(twin_row.store.as_deref(), Some("Shared Store"));
    assert_eq!(twin_row.item.as_deref(), Some("Shared Item"));
    assert_eq!(twin_row.date.as_deref(), Some("2026-01-02"));
    assert_eq!(twin_row.due_date.as_deref(), Some("2028-03-04"));
    assert_eq!(twin_row.reminder_note.as_deref(), Some("Keep both"));
    assert_eq!(twin_row.rotated_deg, 90);
    let edited_row = restarted.get_file(inbox_id).expect("edited after restart");
    assert_eq!(edited_row.sha256, new_sha);
    assert_eq!(edited_row.store.as_deref(), Some("Edited Store"));
    assert_eq!(edited_row.due_date.as_deref(), Some("2029-04-05"));
    assert_eq!(edited_row.reminder_note.as_deref(), Some("Edited note"));
    assert_eq!(edited_row.rotated_deg, 90);
    {
        let db = Db::open(&app_data).expect("db after restart");
        let reminders = db.reminders().expect("reminders after restart");
        assert!(reminders.iter().any(|row| row.sha256 == old_sha
            && row.due_date == "2028-03-04"
            && row.note.as_deref() == Some("Keep both")));
        assert!(reminders.iter().any(|row| row.sha256 == new_sha
            && row.due_date == "2029-04-05"
            && row.note.as_deref() == Some("Edited note")));
    }
}

#[test]
fn changed_inbox_paper_matching_another_papers_bytes_shares_typed_details_for_both() {
    let temp = temp_dir("ligpit-recovery-same-bytes-fileable");
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let other_bytes = synthetic_png(60);
    let old_bytes = synthetic_png(61);
    let other_file = vault_path(&root, "Receipts/2026/other.png");
    let inbox_file = vault_path(&root, "Inbox/edited.png");
    write_file(&other_file, &other_bytes);
    write_file(&inbox_file, &old_bytes);
    let other_sha = fsops::sha256_file(&other_file).expect("other hash");
    let old_sha = fsops::sha256_file(&inbox_file).expect("old hash");
    write_detailed_metadata(
        &root,
        &other_sha,
        "Receipts/2026/other.png",
        "Other Store",
        "Other Item",
        "2026-02-03",
        "2027-05-06",
        "Other note",
        180,
    );
    write_detailed_metadata(
        &root,
        &old_sha,
        "Inbox/edited.png",
        "Old Store",
        "Old Item",
        "2026-01-02",
        "2028-03-04",
        "Old note",
        90,
    );
    let state = open_existing(&app_data, &root, FixedEngine::new("MATCH TOKEN 1200"));
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    let inbox_id = state.list_inbox().expect("inbox")[0].id;
    let other_id = state.list_shelf("Receipts").expect("shelf")[0].id;

    write_file(&inbox_file, &other_bytes);
    let edits = FileEdits {
        shelf: Some("Bills".to_string()),
        date: Some("2026-03-15".to_string()),
        store: Some("Inbox Store".to_string()),
        item: Some("Inbox Item".to_string()),
        filename: Some("edited.png".to_string()),
        due_date: Some("2030-01-01".to_string()),
        reminder_note: Some("Inbox note".to_string()),
        total_minor: None,
        currency: None,
        money_direction: None,
    };
    let first = state.file_file(inbox_id, edits.clone());
    let error = first.expect_err("the changed paper is taken in first");
    assert_eq!(error.code, "fileChanged");
    assert!(error.message.contains("saved for both papers"));
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    let row = state.get_file(inbox_id).expect("row after change");
    assert_eq!(row.sha256, other_sha);
    assert_eq!(row.store.as_deref(), Some("Inbox Store"));
    assert_eq!(row.item.as_deref(), Some("Inbox Item"));
    assert_eq!(row.date.as_deref(), Some("2026-03-15"));
    assert_eq!(row.due_date.as_deref(), Some("2030-01-01"));
    assert_eq!(row.reminder_note.as_deref(), Some("Inbox note"));
    assert_eq!(row.rotated_deg, 180);
    let other_meta = metadata::read_metadata(&root, &other_sha)
        .expect("other metadata read")
        .expect("other metadata remains");
    assert_eq!(other_meta.store.as_deref(), Some("Inbox Store"));
    assert_eq!(other_meta.item.as_deref(), Some("Inbox Item"));
    assert_eq!(other_meta.date.as_deref(), Some("2026-03-15"));
    assert_eq!(other_meta.due_date.as_deref(), Some("2030-01-01"));
    assert_eq!(other_meta.reminder_note.as_deref(), Some("Inbox note"));
    assert_eq!(other_meta.rotation_deg(), 180);
    let other_row = state.get_file(other_id).expect("other row after change");
    assert_eq!(other_row.store.as_deref(), Some("Inbox Store"));
    assert_eq!(other_row.due_date.as_deref(), Some("2030-01-01"));
    assert_eq!(other_row.rotated_deg, 180);
    assert!(metadata::read_metadata(&root, &old_sha)
        .expect("old metadata read")
        .is_none());

    let second = state
        .file_file(inbox_id, edits)
        .expect("the next press files the paper");
    assert_eq!(second.file.sha256, other_sha);
    assert_eq!(second.file.store.as_deref(), Some("Inbox Store"));
    assert_eq!(second.file.due_date.as_deref(), Some("2030-01-01"));
    let other_meta = metadata::read_metadata(&root, &other_sha)
        .expect("other metadata read after filing")
        .expect("other metadata still remains");
    assert_eq!(other_meta.store.as_deref(), Some("Inbox Store"));
    assert_eq!(other_meta.item.as_deref(), Some("Inbox Item"));
    assert_eq!(other_meta.date.as_deref(), Some("2026-03-15"));
    assert_eq!(other_meta.due_date.as_deref(), Some("2030-01-01"));
    assert_eq!(other_meta.reminder_note.as_deref(), Some("Inbox note"));
    assert_eq!(other_meta.rotation_deg(), 180);
    let other_row = state.get_file(other_id).expect("other row");
    assert_eq!(other_row.store.as_deref(), Some("Inbox Store"));
    assert_eq!(other_row.due_date.as_deref(), Some("2030-01-01"));
    assert_eq!(other_row.rotated_deg, 180);
    assert_eq!(state.list_inbox().expect("inbox").len(), 0);
    assert_eq!(
        read_file(&vault_path(&root, &second.file.path)),
        other_bytes
    );
    drop(state);
    let restarted = AppState::new(&app_data, FixedEngine::new("MATCH TOKEN 1200"));
    let other_row = restarted.get_file(other_id).expect("other after restart");
    assert_eq!(other_row.store.as_deref(), Some("Inbox Store"));
    assert_eq!(other_row.reminder_note.as_deref(), Some("Inbox note"));
    assert_eq!(other_row.rotated_deg, 180);
    let filed_row = restarted.get_file(inbox_id).expect("filed after restart");
    assert_eq!(filed_row.sha256, other_sha);
    assert_eq!(filed_row.store.as_deref(), Some("Inbox Store"));
    assert_eq!(filed_row.due_date.as_deref(), Some("2030-01-01"));
}

#[test]
fn clearing_a_due_date_on_a_changed_inbox_file_stays_cleared() {
    let temp = temp_dir("ligpit-recovery-cleared-due-changed");
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let inbox_file = vault_path(&root, "Inbox/paper.png");
    write_file(&inbox_file, &synthetic_png(120));
    let old_sha = fsops::sha256_file(&inbox_file).expect("old hash");
    write_detailed_metadata(
        &root,
        &old_sha,
        "Inbox/paper.png",
        "Old Store",
        "Old Item",
        "2026-01-02",
        "2028-03-04",
        "Old note",
        0,
    );
    let state = open_existing(&app_data, &root, FixedEngine::new("CLEAR DUE 1313"));
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    let inbox_id = state.list_inbox().expect("inbox")[0].id;
    write_file(&inbox_file, &synthetic_png(121));
    let new_sha = fsops::sha256_file(&inbox_file).expect("new hash");
    let error = state
        .file_file(
            inbox_id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                due_date: Some(String::new()),
                ..FileEdits::default()
            },
        )
        .expect_err("a changed file is taken in first");
    assert_eq!(error.code, "fileChanged");
    let meta = metadata::read_metadata(&root, &new_sha)
        .expect("metadata read")
        .expect("carried details for the changed bytes");
    assert_eq!(meta.store.as_deref(), Some("Old Store"));
    assert_eq!(meta.due_date, None, "cleared due date stays cleared");
    assert_eq!(meta.state, "none");
}

#[test]
fn an_invalid_edit_date_leaves_metadata_and_files_untouched() {
    for edits in [
        FileEdits {
            shelf: Some("Receipts".to_string()),
            date: Some("not-a-date".to_string()),
            ..FileEdits::default()
        },
        FileEdits {
            shelf: Some("Receipts".to_string()),
            date: Some("2026-03-14".to_string()),
            due_date: Some("2026-02-30".to_string()),
            ..FileEdits::default()
        },
    ] {
        let temp = temp_dir("ligpit-recovery-invalid-edit-date");
        let app_data = temp.path().join("app");
        let root = temp.path().join("Vault");
        vault::create_vault(&root).expect("vault");
        let old_bytes = synthetic_png(70);
        let new_bytes = synthetic_png(71);
        let inbox_file = vault_path(&root, "Inbox/edited.png");
        write_file(&inbox_file, &old_bytes);
        let old_sha = fsops::sha256_file(&inbox_file).expect("old hash");
        write_detailed_metadata(
            &root,
            &old_sha,
            "Inbox/edited.png",
            "Old Store",
            "Old Item",
            "2026-01-02",
            "2028-03-04",
            "Old note",
            90,
        );
        let state = open_existing(&app_data, &root, FixedEngine::new("INVALID DATE 1300"));
        assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
        let inbox_id = state.list_inbox().expect("inbox")[0].id;
        write_file(&inbox_file, &new_bytes);
        let new_sha = fsops::sha256_file(&inbox_file).expect("new hash");
        let error = state
            .file_file(inbox_id, edits)
            .expect_err("invalid date is refused");
        assert!(
            matches!(error.code.as_str(), "invalidDate"),
            "unexpected error: {error:?}"
        );
        let old_meta = metadata::read_metadata(&root, &old_sha)
            .expect("old metadata read")
            .expect("old metadata was not deleted");
        assert_eq!(old_meta.store.as_deref(), Some("Old Store"));
        assert_eq!(old_meta.due_date.as_deref(), Some("2028-03-04"));
        assert_eq!(old_meta.reminder_note.as_deref(), Some("Old note"));
        assert_eq!(old_meta.rotation_deg(), 90);
        assert!(metadata::read_metadata(&root, &new_sha)
            .expect("new metadata read")
            .is_none());
        let row = state.get_file(inbox_id).expect("row still old");
        assert_eq!(row.sha256, old_sha);
        assert_eq!(read_file(&inbox_file), new_bytes);
    }
}

#[cfg(unix)]
#[test]
fn incomplete_journal_deletes_only_a_prefix_and_keeps_other_content() {
    for (label, destination_bytes, should_tidy) in [
        ("prefix", synthetic_png(80)[..40].to_vec(), true),
        ("different", synthetic_png(81), false),
    ] {
        let temp = temp_dir("ligpit-recovery-incomplete-content");
        let app_data = temp.path().join(format!("app-{label}"));
        let root = temp.path().join(format!("Vault-{label}"));
        vault::create_vault(&root).expect("vault");
        let source_bytes = synthetic_png(80);
        let source_rel = "Receipts/2026/paper.png";
        let destination_rel = "Bills/2026/paper.png";
        let source = vault_path(&root, source_rel);
        let destination = vault_path(&root, destination_rel);
        write_file(&source, &source_bytes);
        write_file(&destination, &destination_bytes);
        let sha = fsops::sha256_file(&source).expect("hash");
        let journal = write_journal(
            &root,
            "move-0000000000000080.json",
            &sha,
            source_rel,
            destination_rel,
            Some(identity_token(&destination)),
            false,
            &test_host_name(),
            dead_pid(),
        );
        let state = open_existing(&app_data, &root, FixedEngine::new("PREFIX TOKEN 1400"));
        assert!(source.is_file(), "{label}: source stays");
        assert_eq!(read_file(&source), source_bytes);
        if should_tidy {
            assert!(
                !destination.exists(),
                "{label}: incomplete prefix is tidied"
            );
            assert!(!journal.exists(), "{label}: journal is removed");
        } else {
            assert!(
                destination.is_file(),
                "{label}: non-prefix destination stays"
            );
            assert_eq!(read_file(&destination), destination_bytes);
            assert!(journal.is_file(), "{label}: journal stays");
        }
        let _ = state;
    }
}
fn shared_copy_fixture(temp: &Path, app_data: &Path) -> (PathBuf, AppState, i64, i64, String) {
    let root = temp.join("Vault");
    vault::create_vault(&root).expect("vault");
    let bytes = synthetic_png(90);
    let first_file = vault_path(&root, "Inbox/a.png");
    let second_file = vault_path(&root, "Inbox/b.png");
    write_file(&first_file, &bytes);
    write_file(&second_file, &bytes);
    let sha = fsops::sha256_file(&first_file).expect("hash");
    let receipt_text = "ACME HARDWARE\nOFFICIAL RECEIPT\nReceipt No. 2026-00123\nDate: 2026-03-14\nItem: Claw Hammer\nTotal: \u{20b1}1,250.00\nCashier: Ana\nSalamat po!\n";
    metadata::write_ocr_record(
        &root,
        &sha,
        &metadata::OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: receipt_text.to_string(),
        },
    )
    .expect("ocr");
    let state = open_existing(app_data, &root, FixedEngine::new(receipt_text));
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    let inbox = state.list_inbox().expect("inbox");
    let first_id = inbox
        .iter()
        .find(|file| file.path == "Inbox/a.png")
        .expect("first id")
        .id;
    let second_id = inbox
        .iter()
        .find(|file| file.path == "Inbox/b.png")
        .expect("second id")
        .id;
    state
        .rotate_file(first_id, true)
        .expect("turn shared record");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    let filed = state
        .file_file(
            first_id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("First Store".to_string()),
                item: Some("First Item".to_string()),
                filename: Some("first.png".to_string()),
                due_date: Some("2028-03-04".to_string()),
                reminder_note: Some("First note".to_string()),
                total_minor: None,
                currency: None,
                money_direction: None,
            },
        )
        .expect("first copy files");
    assert_eq!(filed.file.path, "Receipts/2026/first.png");
    assert_eq!(filed.file.rotated_deg, 90);
    (root, state, first_id, second_id, sha)
}

#[allow(clippy::too_many_arguments)]
fn assert_shared_fields(
    row: &ligpit_lib::commands::FileView,
    store: Option<&str>,
    item: Option<&str>,
    date: Option<&str>,
    due: Option<&str>,
    note: Option<&str>,
    state: Option<&str>,
    rotation: i32,
) {
    assert_eq!(row.store.as_deref(), store);
    assert_eq!(row.item.as_deref(), item);
    assert_eq!(row.date.as_deref(), date);
    assert_eq!(row.due_date.as_deref(), due);
    assert_eq!(row.reminder_note.as_deref(), note);
    assert_eq!(row.state.as_deref(), state);
    assert_eq!(row.rotated_deg, rotation);
}

#[test]
fn shared_filing_rule_edits_keep_values_and_undo_restores_before_each_restart() {
    let cases = ["typed_due", "typed_store", "nothing", "emptied_due"];
    for case in cases {
        let temp = temp_dir(&format!("ligpit-shared-rule-{case}"));
        let app_data = temp.path().join("app");
        let (root, state, first_id, second_id, sha) = shared_copy_fixture(temp.path(), &app_data);
        let before = metadata::read_metadata(&root, &sha)
            .expect("metadata read")
            .expect("shared record");
        assert_eq!(before.store.as_deref(), Some("First Store"));
        assert_eq!(before.item.as_deref(), Some("First Item"));
        assert_eq!(before.date.as_deref(), Some("2026-03-14"));
        assert_eq!(before.due_date.as_deref(), Some("2028-03-04"));
        assert_eq!(before.reminder_note.as_deref(), Some("First note"));
        assert_eq!(before.state, "pending");
        assert_eq!(before.rotation_deg(), 90);

        let edits = match case {
            "typed_due" => FileEdits {
                shelf: Some("Bills".to_string()),
                due_date: Some("2029-05-06".to_string()),
                ..FileEdits::default()
            },
            "typed_store" => FileEdits {
                shelf: Some("Bills".to_string()),
                store: Some("Second Store".to_string()),
                ..FileEdits::default()
            },
            "nothing" => FileEdits {
                shelf: Some("Bills".to_string()),
                ..FileEdits::default()
            },
            "emptied_due" => FileEdits {
                shelf: Some("Bills".to_string()),
                due_date: Some(String::new()),
                ..FileEdits::default()
            },
            _ => unreachable!(),
        };
        let second = state
            .file_file(second_id, edits.clone())
            .expect("second copy files");
        let expected_store = if case == "typed_store" {
            Some("Second Store")
        } else {
            Some("First Store")
        };
        let expected_due = match case {
            "typed_due" => Some("2029-05-06"),
            "emptied_due" => None,
            _ => Some("2028-03-04"),
        };
        let expected_state = if case == "emptied_due" {
            Some("none")
        } else {
            Some("pending")
        };
        assert!(
            second.file.path.starts_with("Bills/2026/"),
            "{case}: path should use saved year 2026: {}",
            second.file.path
        );
        assert!(
            second.file.filename.starts_with("2026-03-14_"),
            "{case}: filename should use saved date: {}",
            second.file.filename
        );
        let lower_name = second.file.filename.to_lowercase();
        if case == "typed_store" {
            assert!(
                lower_name.contains("second-store"),
                "{case}: filename should use the new store: {}",
                second.file.filename
            );
        } else {
            assert!(
                lower_name.contains("first-store") && !lower_name.contains("acme"),
                "{case}: filename should use the saved store, not the reader suggestion: {}",
                second.file.filename
            );
        }
        assert_shared_fields(
            &second.file,
            expected_store,
            Some("First Item"),
            Some("2026-03-14"),
            expected_due,
            Some("First note"),
            expected_state,
            90,
        );
        let after = metadata::read_metadata(&root, &sha)
            .expect("metadata read after filing")
            .expect("shared record after filing");
        assert_eq!(after.store.as_deref(), expected_store);
        assert_eq!(after.item.as_deref(), Some("First Item"));
        assert_eq!(after.date.as_deref(), Some("2026-03-14"));
        assert_eq!(after.due_date.as_deref(), expected_due);
        assert_eq!(after.reminder_note.as_deref(), Some("First note"));
        assert_eq!(after.state, expected_state.expect("state"));
        assert_eq!(after.rotation_deg(), 90);
        let other = state.get_file(first_id).expect("other row after filing");
        assert_shared_fields(
            &other,
            expected_store,
            Some("First Item"),
            Some("2026-03-14"),
            expected_due,
            Some("First note"),
            expected_state,
            90,
        );

        let undone = state.undo_filing(second_id).expect("undo second filing");
        assert_eq!(undone.file.path, "Inbox/b.png");
        assert_eq!(
            metadata::read_metadata(&root, &sha)
                .expect("metadata read after undo")
                .expect("shared record after undo"),
            before,
            "{case}: undo must restore the shared record exactly"
        );
        let restored_other = state.get_file(first_id).expect("other row after undo");
        assert_shared_fields(
            &restored_other,
            Some("First Store"),
            Some("First Item"),
            Some("2026-03-14"),
            Some("2028-03-04"),
            Some("First note"),
            Some("pending"),
            90,
        );
        let restored_second = state.get_file(second_id).expect("second row after undo");
        assert_shared_fields(
            &restored_second,
            Some("First Store"),
            Some("First Item"),
            Some("2026-03-14"),
            Some("2028-03-04"),
            Some("First note"),
            Some("pending"),
            90,
        );
        drop(state);

        let restarted = AppState::new(&app_data, FixedEngine::new("unused"));
        assert!(restarted.wait_until_ocr_idle(Duration::from_secs(30)));
        assert_eq!(
            metadata::read_metadata(&root, &sha)
                .expect("metadata read after undo restart")
                .expect("shared record after undo restart"),
            before,
            "{case}: undo record must survive restart exactly"
        );
        let rows = restarted.list_inbox().expect("inbox after undo restart");
        let second_row = rows
            .iter()
            .find(|row| row.path == "Inbox/b.png")
            .expect("second back in inbox");
        assert_shared_fields(
            second_row,
            Some("First Store"),
            Some("First Item"),
            Some("2026-03-14"),
            Some("2028-03-04"),
            Some("First note"),
            Some("pending"),
            90,
        );
        let other = restarted.get_file(first_id).expect("other after restart");
        assert_shared_fields(
            &other,
            Some("First Store"),
            Some("First Item"),
            Some("2026-03-14"),
            Some("2028-03-04"),
            Some("First note"),
            Some("pending"),
            90,
        );

        // File the second copy again and restart to check the final shared state.
        restarted
            .file_file(second_id, edits)
            .expect("second copy files again after restart");
        drop(restarted);
        let last = AppState::new(&app_data, FixedEngine::new("unused"));
        assert!(last.wait_until_ocr_idle(Duration::from_secs(30)));
        let final_meta = metadata::read_metadata(&root, &sha)
            .expect("final metadata read")
            .expect("final shared record");
        assert_eq!(final_meta.store.as_deref(), expected_store);
        assert_eq!(final_meta.due_date.as_deref(), expected_due);
        assert_eq!(final_meta.rotation_deg(), 90);
        let final_second = last
            .list_shelf("Bills")
            .expect("bills")
            .into_iter()
            .find(|row| row.sha256 == sha)
            .expect("second in bills");
        assert_shared_fields(
            &final_second,
            expected_store,
            Some("First Item"),
            Some("2026-03-14"),
            expected_due,
            Some("First note"),
            expected_state,
            90,
        );
        let final_other = last.get_file(first_id).expect("final other row");
        assert_shared_fields(
            &final_other,
            expected_store,
            Some("First Item"),
            Some("2026-03-14"),
            expected_due,
            Some("First note"),
            expected_state,
            90,
        );
    }
}

#[test]
fn undo_of_first_shared_filing_clears_both_rows_and_reminders() {
    let temp = temp_dir("ligpit-shared-first-undo");
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let bytes = synthetic_png(91);
    let first_file = vault_path(&root, "Inbox/a.png");
    let second_file = vault_path(&root, "Inbox/b.png");
    write_file(&first_file, &bytes);
    write_file(&second_file, &bytes);
    let sha = fsops::sha256_file(&first_file).expect("hash");
    metadata::write_ocr_record(
        &root,
        &sha,
        &metadata::OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: "UNDO TOKEN 1400".to_string(),
        },
    )
    .expect("ocr");
    let state = open_existing(&app_data, &root, FixedEngine::new("UNDO TOKEN 1400"));
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    let inbox = state.list_inbox().expect("inbox");
    let first_id = inbox
        .iter()
        .find(|file| file.path == "Inbox/a.png")
        .expect("first id")
        .id;
    let second_id = inbox
        .iter()
        .find(|file| file.path == "Inbox/b.png")
        .expect("second id")
        .id;
    let filed = state
        .file_file(
            first_id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("First Store".to_string()),
                item: Some("First Item".to_string()),
                due_date: Some("2028-03-04".to_string()),
                reminder_note: Some("First note".to_string()),
                filename: Some("first.png".to_string()),
                total_minor: None,
                currency: None,
                money_direction: None,
            },
        )
        .expect("file first copy");
    assert_eq!(filed.file.path, "Receipts/2026/first.png");
    let twin = state.get_file(second_id).expect("twin shares details");
    assert_eq!(twin.store.as_deref(), Some("First Store"));
    assert_eq!(twin.due_date.as_deref(), Some("2028-03-04"));
    assert_eq!(twin.state.as_deref(), Some("pending"));

    let undone = state.undo_filing(first_id).expect("undo first filing");
    assert_eq!(undone.file.path, "Inbox/a.png");
    assert!(metadata::read_metadata(&root, &sha)
        .expect("metadata read")
        .is_none());
    for id in [first_id, second_id] {
        let row = state.get_file(id).expect("row after undo");
        assert_eq!(
            row.path,
            if id == first_id {
                "Inbox/a.png"
            } else {
                "Inbox/b.png"
            }
        );
        assert_eq!(row.store, None);
        assert_eq!(row.item, None);
        assert_eq!(row.date, None);
        assert_eq!(row.due_date, None);
        assert_eq!(row.reminder_note, None);
        assert_eq!(row.state.as_deref(), Some("none"));
    }
    let db = Db::open(&app_data).expect("db");
    assert!(db.reminders().expect("reminders").is_empty());
    assert!(db
        .files()
        .expect("rows")
        .iter()
        .all(|row| row.filed_at_us.is_none()));
    drop(db);
    drop(state);

    let restarted = AppState::new(&app_data, FixedEngine::new("UNDO TOKEN 1400"));
    assert!(restarted.wait_until_ocr_idle(Duration::from_secs(30)));
    assert!(metadata::read_metadata(&root, &sha)
        .expect("metadata read after restart")
        .is_none());
    for id in [first_id, second_id] {
        let row = restarted.get_file(id).expect("row after restart");
        assert_eq!(
            row.path,
            if id == first_id {
                "Inbox/a.png"
            } else {
                "Inbox/b.png"
            }
        );
        assert_eq!(row.store, None);
        assert_eq!(row.due_date, None);
        assert_eq!(row.state.as_deref(), Some("none"));
    }
}

const TWIN_RECEIPT: &str = "ACME HARDWARE\nOFFICIAL RECEIPT\nReceipt No. 2026-00123\nDate: 2026-03-14\nItem: Claw Hammer\nTotal: 1,250.00\nCashier: Ana\n";
const TWIN_WARRANTY: &str = "ACME HARDWARE\nWARRANTY CARD\nProduct: Claw Hammer\nPurchased: 2026-03-14\nWarranty: 2 years\n";

fn inbox_copies(
    temp: &Path,
    app_data: &Path,
    text: &str,
    names: &[&str],
) -> (PathBuf, AppState, Vec<i64>, String) {
    let root = temp.join("Vault");
    vault::create_vault(&root).expect("vault");
    let bytes = synthetic_png(93);
    for name in names {
        write_file(&vault_path(&root, &format!("Inbox/{name}")), &bytes);
    }
    let sha = fsops::sha256_file(&vault_path(&root, &format!("Inbox/{}", names[0]))).expect("hash");
    metadata::write_ocr_record(
        &root,
        &sha,
        &metadata::OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: text.to_string(),
        },
    )
    .expect("ocr");
    let state = open_existing(app_data, &root, FixedEngine::new(text));
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    let inbox = state.list_inbox().expect("inbox");
    let ids = names
        .iter()
        .map(|name| {
            inbox
                .iter()
                .find(|file| file.path == format!("Inbox/{name}"))
                .expect("inbox row")
                .id
        })
        .collect();
    (root, state, ids, sha)
}

fn shelf_only(shelf: &str) -> FileEdits {
    FileEdits {
        shelf: Some(shelf.to_string()),
        ..FileEdits::default()
    }
}

#[test]
fn turned_paper_keeps_suggestion_for_shop_item_date_due_and_name() {
    for turned in [false, true] {
        let temp = temp_dir(&format!("ligpit-turned-suggestion-{turned}"));
        let app_data = temp.path().join("app");
        let (root, state, ids, _) = inbox_copies(temp.path(), &app_data, TWIN_WARRANTY, &["a.png"]);
        let id = ids[0];
        let suggestion = state.suggest_file(id).expect("suggestion");
        assert_eq!(suggestion.date, "2026-03-14");
        assert!(suggestion.store.is_some(), "suggestion store");
        assert!(suggestion.item.is_some(), "suggestion item");
        let due = suggestion
            .reminder
            .as_ref()
            .expect("suggestion reminder")
            .date
            .clone();
        if turned {
            state.rotate_file(id, true).expect("turn");
            assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
        }
        let filed = state
            .file_file(id, shelf_only("Receipts"))
            .expect("filing works")
            .file;
        assert_eq!(filed.store, suggestion.store, "turned={turned}");
        assert_eq!(filed.item, suggestion.item, "turned={turned}");
        assert_eq!(filed.date.as_deref(), Some(suggestion.date.as_str()));
        assert_eq!(filed.due_date.as_deref(), Some(due.as_str()));
        assert_eq!(filed.filename, suggestion.filename, "turned={turned}");
        assert_eq!(filed.state.as_deref(), Some("pending"));
        assert_eq!(filed.rotated_deg, if turned { 90 } else { 0 });
        drop(state);
        let restarted = AppState::new(&app_data, FixedEngine::new(TWIN_WARRANTY));
        assert!(restarted.wait_until_ocr_idle(Duration::from_secs(30)));
        let row = restarted.get_file(id).expect("after restart");
        assert_eq!(row.store.as_deref(), suggestion.store.as_deref());
        assert_eq!(row.item.as_deref(), suggestion.item.as_deref());
        assert_eq!(row.due_date.as_deref(), Some(due.as_str()));
        assert_eq!(row.filename, suggestion.filename);
        assert!(metadata::read_metadata(&root, &row.sha256)
            .expect("metadata")
            .is_some());
    }
}

#[test]
fn changed_file_matching_turned_twin_keeps_saved_details_or_uses_suggestion() {
    for old_details in [true, false] {
        let temp = temp_dir(&format!("ligpit-changed-turned-{old_details}"));
        let app_data = temp.path().join("app");
        let root = temp.path().join("Vault");
        vault::create_vault(&root).expect("vault");
        let new_bytes = synthetic_png(101);
        let old_bytes = synthetic_png(102);
        let twin_rel = "Inbox/twin.png";
        let changed_rel = "Inbox/changed.png";
        let twin_file = vault_path(&root, twin_rel);
        let changed_file = vault_path(&root, changed_rel);
        write_file(&twin_file, &new_bytes);
        write_file(&changed_file, &old_bytes);
        let new_sha = fsops::sha256_file(&twin_file).expect("new hash");
        let old_sha = fsops::sha256_file(&changed_file).expect("old hash");
        metadata::write_ocr_record(
            &root,
            &new_sha,
            &metadata::OcrRecord {
                engine: Some("mock".to_string()),
                state: "done".to_string(),
                text: TWIN_WARRANTY.to_string(),
            },
        )
        .expect("ocr");
        if old_details {
            write_detailed_metadata(
                &root,
                &old_sha,
                changed_rel,
                "Old Store",
                "Old Item",
                "2026-01-02",
                "2028-03-04",
                "Old note",
                90,
            );
        }
        let state = open_existing(&app_data, &root, FixedEngine::new(TWIN_WARRANTY));
        assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
        let inbox = state.list_inbox().expect("inbox");
        let twin_id = inbox
            .iter()
            .find(|file| file.path == twin_rel)
            .expect("twin")
            .id;
        let changed_id = inbox
            .iter()
            .find(|file| file.path == changed_rel)
            .expect("changed")
            .id;
        state.rotate_file(twin_id, true).expect("turn twin");
        state.rotate_file(twin_id, true).expect("turn twin again");
        assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
        write_file(&changed_file, &new_bytes);
        let error = state
            .file_file(changed_id, shelf_only("Receipts"))
            .expect_err("change is taken in first");
        assert_eq!(error.code, "fileChanged");
        assert!(
            !error.message.contains("saved details"),
            "a turn is not saved filing details: {}",
            error.message
        );
        assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
        let row = state.get_file(changed_id).expect("row after change");
        assert_eq!(row.sha256, new_sha);
        assert_eq!(row.rotated_deg, 180);
        if old_details {
            assert_eq!(row.store.as_deref(), Some("Old Store"));
            assert_eq!(row.item.as_deref(), Some("Old Item"));
            assert_eq!(row.date.as_deref(), Some("2026-01-02"));
            assert_eq!(row.due_date.as_deref(), Some("2028-03-04"));
            assert_eq!(row.reminder_note.as_deref(), Some("Old note"));
            let twin = state.get_file(twin_id).expect("twin shares saved details");
            assert_eq!(twin.store.as_deref(), Some("Old Store"));
            assert_eq!(twin.rotated_deg, 180);
            let filed = state
                .file_file(changed_id, shelf_only("Receipts"))
                .expect("second press files")
                .file;
            assert_eq!(filed.store.as_deref(), Some("Old Store"));
            assert_eq!(filed.due_date.as_deref(), Some("2028-03-04"));
            assert!(filed.path.starts_with("Receipts/2026/"));
        } else {
            assert_eq!(row.store, None);
            assert_eq!(row.item, None);
            assert_eq!(row.due_date, None);
            let suggestion = state.suggest_file(changed_id).expect("suggestion");
            let due = suggestion
                .reminder
                .as_ref()
                .expect("reminder suggestion")
                .date
                .clone();
            let filed = state
                .file_file(changed_id, shelf_only("Receipts"))
                .expect("second press files")
                .file;
            assert_eq!(filed.store, suggestion.store);
            assert_eq!(filed.item, suggestion.item);
            assert_eq!(filed.date.as_deref(), Some(suggestion.date.as_str()));
            assert_eq!(filed.due_date.as_deref(), Some(due.as_str()));
            assert_eq!(filed.filename, suggestion.filename);
            assert_eq!(filed.rotated_deg, 180);
        }
    }
}

#[test]
fn undo_of_one_copy_keeps_shared_record_changed_by_the_other_file() {
    let temp = temp_dir("ligpit-undo-keep-newer");
    let app_data = temp.path().join("app");
    let (root, state, ids, sha) =
        inbox_copies(temp.path(), &app_data, TWIN_RECEIPT, &["a.png", "b.png"]);
    let (a_id, b_id) = (ids[0], ids[1]);
    state
        .file_file(a_id, shelf_only("Receipts"))
        .expect("file a");
    let mut b_edits = shelf_only("Bills");
    b_edits.store = Some("Typed Shop".to_string());
    b_edits.due_date = Some("2029-05-06".to_string());
    let b = state.file_file(b_id, b_edits).expect("file b").file;
    assert_eq!(b.store.as_deref(), Some("Typed Shop"));
    let b_path = b.path.clone();
    let written = metadata::read_metadata(&root, &sha)
        .expect("metadata")
        .expect("shared record");
    let undone = state.undo_filing(a_id).expect("undo a");
    assert_eq!(undone.file.path, "Inbox/a.png");
    assert_eq!(
        metadata::read_metadata(&root, &sha)
            .expect("metadata")
            .expect("record kept"),
        written
    );
    for (id, path) in [(b_id, b_path.as_str()), (a_id, "Inbox/a.png")] {
        let row = state.get_file(id).expect("row after undo");
        assert_eq!(row.path, path);
        assert_eq!(row.store.as_deref(), Some("Typed Shop"));
        assert_eq!(row.due_date.as_deref(), Some("2029-05-06"));
        assert_eq!(row.state.as_deref(), Some("pending"));
    }
    drop(state);
    let restarted = AppState::new(&app_data, FixedEngine::new(TWIN_RECEIPT));
    assert!(restarted.wait_until_ocr_idle(Duration::from_secs(30)));
    assert_eq!(
        metadata::read_metadata(&root, &sha)
            .expect("metadata after restart")
            .expect("record kept after restart"),
        written
    );
    let b_row = restarted.get_file(b_id).expect("b after restart");
    assert_eq!(b_row.path, b_path);
    assert_eq!(b_row.store.as_deref(), Some("Typed Shop"));
    assert_eq!(b_row.due_date.as_deref(), Some("2029-05-06"));
    assert_eq!(b_row.state.as_deref(), Some("pending"));
    let a_row = restarted.get_file(a_id).expect("a after restart");
    assert_eq!(a_row.path, "Inbox/a.png");
    assert_eq!(a_row.store.as_deref(), Some("Typed Shop"));
    assert_eq!(a_row.due_date.as_deref(), Some("2029-05-06"));
}

#[test]
fn undo_of_both_copies_in_reverse_order_restores_each_saved_record() {
    let temp = temp_dir("ligpit-undo-both-orders");
    let app_data = temp.path().join("app");
    let (root, state, ids, sha) =
        inbox_copies(temp.path(), &app_data, TWIN_RECEIPT, &["a.png", "b.png"]);
    let (a_id, b_id) = (ids[0], ids[1]);
    let a = state
        .file_file(a_id, shelf_only("Receipts"))
        .expect("file a")
        .file;
    let record_a = metadata::read_metadata(&root, &sha)
        .expect("metadata")
        .expect("record after a");
    let mut b_edits = shelf_only("Bills");
    b_edits.store = Some("Typed Shop".to_string());
    b_edits.due_date = Some("2029-05-06".to_string());
    state.file_file(b_id, b_edits).expect("file b");
    let undone_b = state.undo_filing(b_id).expect("undo b");
    assert_eq!(undone_b.file.path, "Inbox/b.png");
    assert_eq!(
        metadata::read_metadata(&root, &sha)
            .expect("metadata")
            .expect("record after undo b"),
        record_a
    );
    let row_a = state.get_file(a_id).expect("a after undo b");
    assert_eq!(row_a.path, a.path);
    assert_eq!(row_a.store, record_a.store);
    assert_eq!(row_a.item, record_a.item);
    let row_b = state.get_file(b_id).expect("b after undo b");
    assert_eq!(row_b.path, "Inbox/b.png");
    assert_eq!(row_b.store, record_a.store);
    assert_eq!(row_b.due_date, record_a.due_date);
    {
        let db = Db::open(&app_data).expect("db");
        let rows = db.files().expect("rows");
        assert_eq!(
            rows.iter()
                .find(|row| row.vault_rel_path == "Inbox/b.png")
                .expect("waiting b")
                .filed_at_us,
            None,
            "a copy back in Inbox has no filed time"
        );
        assert_eq!(
            rows.iter()
                .find(|row| row.id == a_id)
                .expect("filed a")
                .filed_at_us,
            record_a.filed_at_us
        );
    }
    let undone_a = state.undo_filing(a_id).expect("undo a");
    assert_eq!(undone_a.file.path, "Inbox/a.png");
    assert!(metadata::read_metadata(&root, &sha)
        .expect("metadata after undo a")
        .is_none());
    for id in [a_id, b_id] {
        let row = state.get_file(id).expect("row after undo a");
        assert_eq!(row.store, None);
        assert_eq!(row.item, None);
        assert_eq!(row.date, None);
        assert_eq!(row.due_date, None);
        assert_eq!(row.state.as_deref(), Some("none"));
    }
    drop(state);
    let restarted = AppState::new(&app_data, FixedEngine::new(TWIN_RECEIPT));
    assert!(restarted.wait_until_ocr_idle(Duration::from_secs(30)));
    assert!(metadata::read_metadata(&root, &sha)
        .expect("metadata after restart")
        .is_none());
    for id in [a_id, b_id] {
        let row = restarted.get_file(id).expect("row after restart");
        assert_eq!(row.store, None);
        assert_eq!(row.due_date, None);
        assert_eq!(row.rotated_deg, 0);
    }
}

#[test]
fn undo_of_a_rename_after_the_other_copy_moved_keeps_the_metadata_path_valid() {
    let temp = temp_dir("ligpit-undo-rename-shared-moved");
    let app_data = temp.path().join("app");
    let (root, state, ids, sha) =
        inbox_copies(temp.path(), &app_data, TWIN_RECEIPT, &["a.png", "b.png"]);
    let (a_id, b_id) = (ids[0], ids[1]);
    let a_filed = state
        .file_file(a_id, shelf_only("Receipts"))
        .expect("file a")
        .file;
    state.file_file(b_id, shelf_only("Bills")).expect("file b");
    let a_renamed = state
        .rename_file(a_id, "renamed.png")
        .expect("rename a")
        .file;
    let b_moved = state
        .move_file(b_id, "Important", None)
        .expect("move b")
        .file;
    state.rotate_file(a_id, true).expect("turn a");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));

    let undone = state.undo_filing(a_id).expect("undo the rename");
    assert_eq!(undone.file.path, a_filed.path);
    assert_ne!(a_filed.path, a_renamed.path);
    let stored = metadata::read_metadata(&root, &sha)
        .expect("metadata read")
        .expect("shared record");
    let a_after = state.get_file(a_id).expect("a row");
    let b_after = state.get_file(b_id).expect("b row");
    assert_eq!(b_after.path, b_moved.path);
    assert!(
        metadata::same_rel_path(&stored.last_known_rel_path, &a_after.path)
            || metadata::same_rel_path(&stored.last_known_rel_path, &b_after.path),
        "metadata path {} should be one of {} or {}",
        stored.last_known_rel_path,
        a_after.path,
        b_after.path
    );
    assert_eq!(stored.rotation_deg(), 90, "the later turn stays");
}

#[test]
fn undo_of_a_date_change_restores_details_after_another_copy_is_turned() {
    let temp = temp_dir("ligpit-undo-shared-turn-details");
    let app_data = temp.path().join("app");
    let (root, state, ids, sha) =
        inbox_copies(temp.path(), &app_data, TWIN_RECEIPT, &["a.png", "b.png"]);
    let (a_id, b_id) = (ids[0], ids[1]);
    let shared_details = |shelf: &str| FileEdits {
        shelf: Some(shelf.to_string()),
        date: Some("2026-12-21".to_string()),
        store: Some("Shop 45".to_string()),
        item: Some("Item 45".to_string()),
        ..FileEdits::default()
    };
    state
        .file_file(a_id, shared_details("Receipts"))
        .expect("file a");
    let b_filed = state
        .file_file(b_id, shared_details("Bills"))
        .expect("file b")
        .file;
    let moved = state
        .move_file(b_id, "Bills", Some("2024-10-11"))
        .expect("change b date");
    assert_eq!(moved.file.date.as_deref(), Some("2024-10-11"));
    let turned = state.rotate_file(a_id, true).expect("turn other copy");
    assert_eq!(turned.rotated_deg, 90);
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));

    let undone = state.undo_filing(b_id).expect("undo the date change");
    assert_eq!(undone.file.path, b_filed.path);
    assert_eq!(
        undone.file.date.as_deref(),
        Some("2026-12-21"),
        "date should return to the value before the move"
    );
    assert_eq!(undone.file.store.as_deref(), Some("Shop 45"));
    assert_eq!(undone.file.item.as_deref(), Some("Item 45"));
    assert_eq!(undone.file.rotated_deg, 90, "the later turn stays");
    let stored = metadata::read_metadata(&root, &sha)
        .expect("metadata read")
        .expect("shared record");
    assert_eq!(stored.date.as_deref(), Some("2026-12-21"));
    assert_eq!(stored.store.as_deref(), Some("Shop 45"));
    assert_eq!(stored.item.as_deref(), Some("Item 45"));
    assert_eq!(stored.rotation_deg(), 90);
    let a_row = state.get_file(a_id).expect("other copy row");
    assert_eq!(a_row.date.as_deref(), Some("2026-12-21"));
    assert_eq!(a_row.store.as_deref(), Some("Shop 45"));
    assert_eq!(a_row.rotated_deg, 90);
}

#[test]
fn undo_of_one_copy_keeps_shared_record_changed_by_edit_or_turn() {
    for case in ["move", "turn"] {
        let temp = temp_dir(&format!("ligpit-undo-keep-{case}"));
        let app_data = temp.path().join("app");
        let (root, state, ids, sha) =
            inbox_copies(temp.path(), &app_data, TWIN_RECEIPT, &["a.png", "b.png"]);
        let (a_id, b_id) = (ids[0], ids[1]);
        state
            .file_file(a_id, shelf_only("Receipts"))
            .expect("file a");
        let mut b_edits = shelf_only("Bills");
        b_edits.store = Some("Typed Shop".to_string());
        b_edits.due_date = Some("2029-05-06".to_string());
        state.file_file(b_id, b_edits).expect("file b");
        match case {
            "move" => {
                state
                    .move_file(b_id, "Important", Some("2026-04-01"))
                    .expect("edit b date and drawer");
            }
            "turn" => {
                state.rotate_file(b_id, true).expect("turn b");
                assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
            }
            _ => unreachable!(),
        }
        let written = metadata::read_metadata(&root, &sha)
            .expect("metadata")
            .expect("shared record");
        let b_before = state.get_file(b_id).expect("b before undo");
        let undone = state.undo_filing(a_id).expect("undo a");
        assert_eq!(undone.file.path, "Inbox/a.png", "{case}");
        assert_eq!(
            metadata::read_metadata(&root, &sha)
                .expect("metadata after undo")
                .expect("record kept"),
            written,
            "{case}"
        );
        let b_after = state.get_file(b_id).expect("b after undo");
        assert_eq!(b_after.path, b_before.path, "{case}");
        assert_eq!(b_after.store.as_deref(), Some("Typed Shop"), "{case}");
        assert_eq!(b_after.due_date.as_deref(), Some("2029-05-06"), "{case}");
        assert_eq!(b_after.state.as_deref(), Some("pending"), "{case}");
        assert_eq!(b_after.rotated_deg, b_before.rotated_deg, "{case}");
        let a_after = state.get_file(a_id).expect("a after undo");
        assert_eq!(a_after.path, "Inbox/a.png", "{case}");
        assert_eq!(a_after.store.as_deref(), Some("Typed Shop"), "{case}");
        assert_eq!(a_after.due_date.as_deref(), Some("2029-05-06"), "{case}");
        assert_eq!(a_after.date, written.date, "{case}");
        assert_eq!(a_after.rotated_deg, b_before.rotated_deg, "{case}");
        drop(state);
        let restarted = AppState::new(&app_data, FixedEngine::new(TWIN_RECEIPT));
        assert!(restarted.wait_until_ocr_idle(Duration::from_secs(30)));
        assert_eq!(
            metadata::read_metadata(&root, &sha)
                .expect("metadata after restart")
                .expect("record kept after restart"),
            written,
            "{case}"
        );
        let b_row = restarted.get_file(b_id).expect("b after restart");
        assert_eq!(b_row.path, b_before.path, "{case}");
        assert_eq!(b_row.store.as_deref(), Some("Typed Shop"), "{case}");
        assert_eq!(b_row.due_date.as_deref(), Some("2029-05-06"), "{case}");
        assert_eq!(b_row.rotated_deg, b_before.rotated_deg, "{case}");
    }
}

#[test]
fn undo_never_restores_through_a_linked_parent_folder() {
    let temp = temp_dir("ligpit-undo-linked-parent");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let outside = temp.path().join("outside");
    std::fs::create_dir_all(&outside).expect("outside folder");
    vault::create_vault(&root).expect("vault");
    write_file(
        &vault_path(&root, "Inbox/sub/paper.png"),
        &synthetic_png(71),
    );
    let state = open_existing(&app_data, &root, FixedEngine::new("UNDO LINK TOKEN"));
    assert!(state.wait_until_ocr_idle(common::WAIT_TIMEOUT));
    let id = state.list_inbox().expect("inbox")[0].id;
    let filed = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("filed");
    let filed_path = vault_path(&root, &filed.file.path);

    std::fs::rename(root.join("Inbox"), temp.path().join("inbox-aside")).expect("move Inbox");
    common::make_dir_link(&outside, &root.join("Inbox")).expect("link Inbox outside");

    assert!(
        state.undo_filing(id).is_err(),
        "Undo must refuse a linked parent"
    );
    assert!(filed_path.is_file(), "the paper stays where it was filed");
    assert!(
        common::entry_names(&outside).is_empty(),
        "nothing is created or moved outside the Vault"
    );
}

#[test]
fn undo_after_restart_between_filings_restores_the_earlier_record() {
    let temp = temp_dir("ligpit-undo-restart-between");
    let app_data = temp.path().join("app");
    let (root, state, ids, sha) =
        inbox_copies(temp.path(), &app_data, TWIN_RECEIPT, &["a.png", "b.png"]);
    let (a_id, b_id) = (ids[0], ids[1]);
    let a = state
        .file_file(a_id, shelf_only("Receipts"))
        .expect("file a")
        .file;
    let record_a = metadata::read_metadata(&root, &sha)
        .expect("metadata")
        .expect("record after a");
    drop(state);
    let restarted = AppState::new(&app_data, FixedEngine::new(TWIN_RECEIPT));
    assert!(restarted.wait_until_ocr_idle(Duration::from_secs(30)));
    let mut b_edits = shelf_only("Bills");
    b_edits.store = Some("Typed Shop".to_string());
    b_edits.due_date = Some("2029-05-06".to_string());
    restarted.file_file(b_id, b_edits).expect("file b");
    let undone = restarted.undo_filing(b_id).expect("undo b");
    assert_eq!(undone.file.path, "Inbox/b.png");
    assert_eq!(
        metadata::read_metadata(&root, &sha)
            .expect("metadata")
            .expect("earlier record restored"),
        record_a
    );
    let row_a = restarted.get_file(a_id).expect("a after undo");
    assert_eq!(row_a.path, a.path);
    assert_eq!(row_a.store, record_a.store);
    assert_eq!(row_a.item, record_a.item);
    let row_b = restarted.get_file(b_id).expect("b after undo");
    assert_eq!(row_b.path, "Inbox/b.png");
    assert_eq!(row_b.store, record_a.store);
    assert_eq!(row_b.due_date, record_a.due_date);
    drop(restarted);
    let last = AppState::new(&app_data, FixedEngine::new(TWIN_RECEIPT));
    assert!(last.wait_until_ocr_idle(Duration::from_secs(30)));
    assert_eq!(
        metadata::read_metadata(&root, &sha)
            .expect("metadata after restart")
            .expect("earlier record persisted"),
        record_a
    );
    assert_eq!(
        last.get_file(a_id).expect("a after restart").store,
        record_a.store
    );
    assert_eq!(
        last.get_file(b_id).expect("b after restart").store,
        record_a.store
    );
}

#[test]
fn a_filing_whose_last_details_write_failed_is_still_recent_after_restart() {
    let temp = temp_dir("ligpit-filed-time-failed");
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    write_file(&vault_path(&root, "Inbox/a.png"), &synthetic_png(10));
    write_file(&vault_path(&root, "Inbox/b.png"), &synthetic_png(11));
    let state = open_existing(&app_data, &root, FixedEngine::new(TWIN_RECEIPT));
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    let inbox = state.list_inbox().expect("inbox");
    let id_for = |rel: &str| {
        inbox
            .iter()
            .find(|file| file.path == rel)
            .expect("inbox row")
            .id
    };
    let a_id = id_for("Inbox/a.png");
    let b_id = id_for("Inbox/b.png");
    let edits = |name: &str| FileEdits {
        shelf: Some("Receipts".to_string()),
        date: Some("2026-03-14".to_string()),
        filename: Some(name.to_string()),
        ..FileEdits::default()
    };
    let b = state.file_file(b_id, edits("b.png")).expect("file b");

    ligpit_lib::commands::testing::fail_next_post_move_metadata_write();
    let error = state
        .file_file(a_id, edits("a.png"))
        .expect_err("a last details write fails");
    assert_eq!(error.code, "moveFailed");
    assert!(
        error.message.contains("couldn't save all its details"),
        "message: {}",
        error.message
    );
    let a = state.get_file(a_id).expect("a row");
    let order = |state: &AppState| -> Vec<String> {
        state
            .recent_filings(10)
            .expect("recent")
            .into_iter()
            .map(|file| file.path)
            .collect()
    };
    assert_eq!(order(&state), vec![a.path.clone(), b.file.path.clone()]);
    let before_filed_at = {
        let db = Db::open(&app_data).expect("db");
        db.files()
            .expect("rows")
            .into_iter()
            .find(|row| row.id == a_id)
            .expect("a row")
            .filed_at_us
    };
    assert!(before_filed_at.is_some(), "filed time is on the row");
    drop(state);

    let restarted = open_existing(&app_data, &root, FixedEngine::new(TWIN_RECEIPT));
    assert!(restarted.wait_until_ocr_idle(Duration::from_secs(30)));
    assert_eq!(
        order(&restarted),
        vec![a.path.clone(), b.file.path.clone()],
        "a failed last write keeps the paper's recent place after restart"
    );
    let after_filed_at = {
        let db = Db::open(&app_data).expect("db");
        db.files()
            .expect("rows")
            .into_iter()
            .find(|row| row.id == a_id)
            .expect("a row")
            .filed_at_us
    };
    assert_eq!(after_filed_at, before_filed_at);
}

#[test]
fn waiting_copy_is_not_marked_as_filed_or_listed_recently() {
    let temp = temp_dir("ligpit-waiting-not-recent");
    let app_data = temp.path().join("app");
    let (_root, state, ids, _sha) =
        inbox_copies(temp.path(), &app_data, TWIN_RECEIPT, &["a.png", "b.png"]);
    let filed = state
        .file_file(ids[0], shelf_only("Receipts"))
        .expect("file a")
        .file;
    let recent = state.recent_filings(10).expect("recent");
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].path, filed.path);
    assert!(recent.iter().all(|row| row.path != "Inbox/b.png"));
    {
        let db = Db::open(&app_data).expect("db");
        let rows = db.files().expect("rows");
        let waiting = rows
            .iter()
            .find(|row| row.vault_rel_path == "Inbox/b.png")
            .expect("waiting row");
        assert_eq!(waiting.filed_at_us, None, "waiting copy has no filed time");
    }
    drop(state);
    let restarted = AppState::new(&app_data, FixedEngine::new(TWIN_RECEIPT));
    assert!(restarted.wait_until_ocr_idle(Duration::from_secs(30)));
    let recent = restarted.recent_filings(10).expect("recent after restart");
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].path, filed.path);
    {
        let db = Db::open(&app_data).expect("db after restart");
        let rows = db.files().expect("rows after restart");
        let waiting = rows
            .iter()
            .find(|row| row.vault_rel_path == "Inbox/b.png")
            .expect("waiting row after restart");
        assert_eq!(
            waiting.filed_at_us, None,
            "waiting copy stays without filed time"
        );
    }
}

#[test]
fn migration_keeps_saved_details_when_new_hash_has_only_a_turn() {
    let temp = temp_dir("ligpit-migrate-turned-record");
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let old_rel = "Inbox/edited.png";
    let new_rel = "Receipts/2026/twin.png";
    let old_file = vault_path(&root, old_rel);
    let new_file = vault_path(&root, new_rel);
    let new_bytes = synthetic_png(103);
    let old_bytes = synthetic_png(104);
    write_file(&old_file, &old_bytes);
    write_file(&new_file, &new_bytes);
    let old_sha = fsops::sha256_file(&old_file).expect("old hash");
    let new_sha = fsops::sha256_file(&new_file).expect("new hash");
    write_detailed_metadata(
        &root,
        &old_sha,
        old_rel,
        "Old Store",
        "Old Item",
        "2026-01-02",
        "2028-03-04",
        "Old note",
        90,
    );
    let mut turned = Metadata::new(&new_sha, new_rel);
    turned.set_rotation_deg(180);
    metadata::write_metadata(&root, &turned).expect("turned record");
    write_file(&old_file, &new_bytes);

    let state = open_existing(&app_data, &root, FixedEngine::new("MIGRATE TOKEN 1500"));
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    let migrated = metadata::read_metadata(&root, &new_sha)
        .expect("metadata read")
        .expect("details migrated to new hash");
    assert_eq!(migrated.store.as_deref(), Some("Old Store"));
    assert_eq!(migrated.item.as_deref(), Some("Old Item"));
    assert_eq!(migrated.date.as_deref(), Some("2026-01-02"));
    assert_eq!(migrated.due_date.as_deref(), Some("2028-03-04"));
    assert_eq!(migrated.reminder_note.as_deref(), Some("Old note"));
    assert_eq!(migrated.rotation_deg(), 180);
    assert!(metadata::read_metadata(&root, &old_sha)
        .expect("old metadata read")
        .is_some());
    let new_row = state
        .get_file(state.list_shelf("Receipts").expect("shelf")[0].id)
        .expect("twin row");
    assert_eq!(new_row.store.as_deref(), Some("Old Store"));
    assert_eq!(new_row.due_date.as_deref(), Some("2028-03-04"));
    assert_eq!(new_row.rotated_deg, 180);
    let edited_row = state
        .get_file(state.list_inbox().expect("inbox")[0].id)
        .expect("edited row");
    assert_eq!(edited_row.store.as_deref(), Some("Old Store"));
    assert_eq!(edited_row.rotated_deg, 180);
}

fn file_empty_edits_matches_suggestion(
    state: &AppState,
    id: i64,
    shelf: &str,
) -> ligpit_lib::commands::FileView {
    let suggestion = state.suggest_file(id).expect("suggestion before filing");
    let filed = state
        .file_file(id, shelf_only(shelf))
        .expect("filing with empty edits")
        .file;
    assert_eq!(filed.filename, suggestion.filename, "saved name");
    assert_eq!(
        filed.date.as_deref(),
        Some(suggestion.date.as_str()),
        "saved date"
    );
    assert_eq!(filed.store, suggestion.store, "saved store");
    assert_eq!(filed.item, suggestion.item, "saved item");
    assert_eq!(
        filed.due_date,
        suggestion
            .reminder
            .as_ref()
            .map(|reminder| reminder.date.clone()),
        "saved due date"
    );
    let expected_state = if suggestion.reminder.is_some() {
        "pending"
    } else {
        "none"
    };
    assert_eq!(filed.state.as_deref(), Some(expected_state), "saved state");
    filed
}

#[test]
fn suggest_file_shows_typed_twin_details_before_empty_edit_filing() {
    let temp = temp_dir("ligpit-suggest-typed-twin");
    let app_data = temp.path().join("app");
    let (_root, state, ids, _sha) =
        inbox_copies(temp.path(), &app_data, TWIN_RECEIPT, &["a.png", "b.png"]);
    let mut typed = shelf_only("Receipts");
    typed.store = Some("Tindahan".to_string());
    typed.item = Some("Rice".to_string());
    typed.due_date = Some("2029-05-06".to_string());
    typed.reminder_note = Some("Keep this".to_string());
    let filed_a = state.file_file(ids[0], typed).expect("file a").file;
    let suggestion = state.suggest_file(ids[1]).expect("suggestion b");
    assert_eq!(suggestion.store.as_deref(), Some("Tindahan"));
    assert_eq!(suggestion.item.as_deref(), Some("Rice"));
    assert_eq!(suggestion.date, "2026-03-14");
    assert_eq!(
        suggestion.reminder.as_ref().map(|r| r.date.as_str()),
        Some("2029-05-06")
    );
    assert_eq!(
        suggestion.filename,
        filed_a.filename.replace(".png", " (2).png"),
        "the second copy shows the taken drawer name with a suffix"
    );
    let filed_b = file_empty_edits_matches_suggestion(&state, ids[1], "Receipts");
    assert_eq!(filed_b.store.as_deref(), Some("Tindahan"));
    assert_eq!(filed_b.reminder_note.as_deref(), Some("Keep this"));
}

#[test]
fn suggest_file_shows_a_taken_drawer_name_with_its_suffix_and_files_under_it() {
    let temp = temp_dir("ligpit-suggest-collision");
    let app_data = temp.path().join("app");
    let (_root, state, ids, _sha) =
        inbox_copies(temp.path(), &app_data, TWIN_RECEIPT, &["a.png", "b.png"]);
    let mut typed = shelf_only("Receipts");
    typed.store = Some("Tindahan".to_string());
    typed.item = Some("Groceries".to_string());
    let filed_a = state.file_file(ids[0], typed).expect("file a").file;
    assert!(!filed_a.filename.contains(" (2)"));
    let suggestion = state.suggest_file(ids[1]).expect("suggestion b");
    let stem = filed_a.filename.trim_end_matches(".png");
    assert_eq!(suggestion.filename, format!("{stem} (2).png"));
    let filed_b = file_empty_edits_matches_suggestion(&state, ids[1], "Receipts");
    assert_eq!(filed_b.filename, suggestion.filename);
    let saved_path = vault_path(&_root, &filed_b.path);
    assert!(saved_path.is_file());
}

#[test]
fn a_name_taken_while_waiting_is_not_saved_silently_under_another_name() {
    let temp = temp_dir("ligpit-suggest-taken-while-waiting");
    let app_data = temp.path().join("app");
    let (root, state, ids, _sha) =
        inbox_copies(temp.path(), &app_data, TWIN_RECEIPT, &["a.png", "b.png"]);
    let suggestion = state.suggest_file(ids[0]).expect("suggestion a");
    let expected_path = vault_path(&root, &format!("Receipts/2026/{}", suggestion.filename));
    write_file(&expected_path, b"another paper took this name");
    let error = state
        .file_file(ids[0], shelf_only("Receipts"))
        .expect_err("a stale shown name must not save under a different name");
    assert_eq!(error.code, "filenameTaken");
    let refreshed = state.suggest_file(ids[0]).expect("refreshed suggestion");
    let stem = suggestion.filename.trim_end_matches(".png");
    assert_eq!(refreshed.filename, format!("{stem} (2).png"));
    let filed = state
        .file_file(ids[0], shelf_only("Receipts"))
        .expect("filing after the screen refreshes");
    assert_eq!(filed.file.filename, refreshed.filename);
    assert_eq!(
        read_file(&vault_path(&root, &filed.file.path)),
        synthetic_png(93)
    );
    let _ = ids;
}

#[test]
fn suggestion_with_edited_words_resolves_collision_in_the_chosen_drawer() {
    let temp = temp_dir("ligpit-suggest-edited-collision");
    let app_data = temp.path().join("app");
    let (root, state, ids, _sha) = inbox_copies(temp.path(), &app_data, TWIN_RECEIPT, &["a.png"]);
    let conflict_dir = vault_path(&root, "Receipts/2026");
    write_file(
        &conflict_dir.join("2026-03-14_Tindahan_rice-receipt.png"),
        b"taken",
    );
    let edits = FileEdits {
        shelf: Some("Receipts".to_string()),
        date: Some("2026-03-14".to_string()),
        store: Some("Tindahan".to_string()),
        item: Some("Rice".to_string()),
        ..FileEdits::default()
    };
    let preview = state
        .suggest_file_with_edits(ids[0], &edits)
        .expect("preview edited words");
    assert_eq!(preview.filename, "2026-03-14_Tindahan_rice-receipt (2).png");
    let filed = state
        .file_file(ids[0], edits)
        .expect("file under the previewed name")
        .file;
    assert_eq!(filed.filename, preview.filename);
    assert!(vault_path(&root, &filed.path).is_file());
}

#[test]
fn twins_asked_ahead_file_quickly_with_next_numbers_and_no_refusal() {
    let temp = temp_dir("ligpit-twins-file-quickly");
    let app_data = temp.path().join("app");
    let (root, state, ids, _sha) = inbox_copies(
        temp.path(),
        &app_data,
        TWIN_RECEIPT,
        &["a.png", "b.png", "c.png"],
    );
    let first_suggestion = state.suggest_file(ids[0]).expect("suggest a");
    let second_suggestion = state.suggest_file(ids[1]).expect("suggest b");
    let third_suggestion = state.suggest_file(ids[2]).expect("suggest c");
    assert_eq!(second_suggestion.filename, first_suggestion.filename);
    assert_eq!(third_suggestion.filename, first_suggestion.filename);
    let base = first_suggestion.filename.clone();
    let stem = base.trim_end_matches(".png");
    let first = state
        .file_file(ids[0], shelf_only("Receipts"))
        .expect("file a")
        .file;
    assert_eq!(first.filename, base);
    let second = state
        .file_file(ids[1], shelf_only("Receipts"))
        .expect("file b without refusal")
        .file;
    assert_eq!(second.filename, format!("{stem} (2).png"));
    let third = state
        .file_file(ids[2], shelf_only("Receipts"))
        .expect("file c without refusal")
        .file;
    assert_eq!(third.filename, format!("{stem} (3).png"));
    for name in [&first.filename, &second.filename, &third.filename] {
        assert!(vault_path(&root, &format!("Receipts/2026/{name}")).is_file());
    }
}

#[test]
fn twins_filing_at_the_same_moment_all_succeed_with_distinct_names() {
    let temp = temp_dir("ligpit-twins-concurrent");
    let app_data = temp.path().join("app");
    let (root, state, ids, _sha) = inbox_copies(
        temp.path(),
        &app_data,
        TWIN_RECEIPT,
        &["a.png", "b.png", "c.png"],
    );
    let base = state.suggest_file(ids[0]).expect("suggest a").filename;
    for id in &ids[1..] {
        assert_eq!(
            state.suggest_file(*id).expect("suggest twin").filename,
            base
        );
    }
    let state = Arc::new(state);
    let mut threads = Vec::new();
    for id in ids {
        let state = Arc::clone(&state);
        threads.push(std::thread::spawn(move || {
            state
                .file_file(id, shelf_only("Receipts"))
                .expect("twin filing succeeds")
                .file
        }));
    }
    let mut names: Vec<String> = threads
        .into_iter()
        .map(|thread| thread.join().expect("thread").filename)
        .collect();
    names.sort();
    let stem = base.trim_end_matches(".png");
    assert_eq!(
        names,
        vec![
            format!("{stem} (2).png"),
            format!("{stem} (3).png"),
            base.clone(),
        ]
    );
    for name in names {
        let path = vault_path(&root, &format!("Receipts/2026/{name}"));
        assert!(path.is_file());
    }
}

#[test]
fn filing_retries_brief_windows_in_use_refusals_for_details_and_journal() {
    let _serial = METADATA_HOOK_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let temp = temp_dir("ligpit-twins-in-use-retry");
    let app_data = temp.path().join("app");
    let (root, state, ids, sha) = inbox_copies(temp.path(), &app_data, TWIN_RECEIPT, &["a.png"]);
    let failed = Arc::new(std::sync::Mutex::new(Vec::<&'static str>::new()));
    let hook_failed = Arc::clone(&failed);
    let hook_root = root.clone();
    metadata::testing::set_replace_hook(move |path| {
        if !path.starts_with(&hook_root) {
            return None;
        }
        let parent = path
            .parent()
            .and_then(|parent| parent.file_name())
            .and_then(|name| name.to_str());
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        let kind = if parent == Some("metadata") {
            Some("metadata")
        } else if parent == Some(".ligpit") && name.starts_with("move-") {
            Some("journal")
        } else {
            None
        };
        let kind = kind?;
        let mut failed = hook_failed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if failed.contains(&kind) {
            None
        } else {
            failed.push(kind);
            Some(std::io::Error::from_raw_os_error(32))
        }
    });
    struct ClearHook;
    impl Drop for ClearHook {
        fn drop(&mut self) {
            metadata::testing::clear_replace_hook();
            fsops::testing::clear();
        }
    }
    let _clear = ClearHook;
    fsops::testing::set_publish_strategy(fsops::testing::PublishStrategy::ForceHardLinkFallback);

    let filed = state
        .file_file(ids[0], shelf_only("Receipts"))
        .expect("brief refusals are retried for the details and the journal")
        .file;
    assert!(vault_path(&root, &filed.path).is_file());
    assert_eq!(
        metadata::read_metadata(&root, &sha)
            .expect("read metadata")
            .expect("metadata exists")
            .last_known_rel_path,
        filed.path
    );
    let failed = failed
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    assert!(failed.contains(&"metadata"));
    assert!(failed.contains(&"journal"));
    assert_eq!(failed.len(), 2);
    drop(failed);
    let journals: Vec<_> = std::fs::read_dir(root.join(".ligpit"))
        .expect(".ligpit folder")
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("move-"))
        .collect();
    assert!(journals.is_empty(), "journal is removed after filing");
}

#[test]
fn lasting_windows_in_use_refusal_reports_and_leaves_the_paper_and_details_as_they_were() {
    let _serial = METADATA_HOOK_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let temp = temp_dir("ligpit-twins-in-use-lasting");
    let app_data = temp.path().join("app");
    let (root, state, ids, sha) = inbox_copies(temp.path(), &app_data, TWIN_RECEIPT, &["a.png"]);
    let mut old = Metadata::new(&sha, "Inbox/a.png");
    old.store = Some("Old Store".to_string());
    old.item = Some("Old Item".to_string());
    old.date = Some("2026-03-14".to_string());
    metadata::write_metadata(&root, &old).expect("seed old details");
    let target = metadata::metadata_path(&root, &sha);
    let attempts = Arc::new(AtomicUsize::new(0));
    let hook_attempts = Arc::clone(&attempts);
    metadata::testing::set_replace_hook(move |path| {
        if path != target {
            return None;
        }
        hook_attempts.fetch_add(1, Ordering::SeqCst);
        Some(std::io::Error::from_raw_os_error(32))
    });
    struct ClearHook;
    impl Drop for ClearHook {
        fn drop(&mut self) {
            metadata::testing::clear_replace_hook();
        }
    }
    let _clear = ClearHook;

    let started = std::time::Instant::now();
    let error = state
        .file_file(
            ids[0],
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("New Store".to_string()),
                item: Some("New Item".to_string()),
                filename: Some("filed.png".to_string()),
                ..FileEdits::default()
            },
        )
        .expect_err("lasting refusal is reported");
    let elapsed = started.elapsed();
    assert_eq!(error.code, "metadataFailed");
    assert_eq!(error.message, "This file's details couldn't be saved.");
    assert!(attempts.load(Ordering::SeqCst) > 1);
    assert!(elapsed < Duration::from_secs(1), "retry must stay short");
    assert!(vault_path(&root, "Inbox/a.png").is_file());
    assert!(!vault_path(&root, "Receipts/2026/filed.png").exists());
    let row = state.get_file(ids[0]).expect("row still readable");
    assert_eq!(row.path, "Inbox/a.png");
    assert_eq!(row.shelf, None);
    assert_eq!(row.store, None);
    let stored = metadata::read_metadata(&root, &sha)
        .expect("read metadata")
        .expect("old metadata exists");
    assert_eq!(stored.store.as_deref(), Some("Old Store"));
    assert_eq!(stored.item.as_deref(), Some("Old Item"));
    assert_eq!(stored.last_known_rel_path, "Inbox/a.png");
    let leftovers: Vec<_> = std::fs::read_dir(metadata::metadata_dir(&root))
        .expect("metadata dir")
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".ligpit-tmp-")
        })
        .collect();
    assert!(leftovers.is_empty(), "temporary files must be removed");
}

#[test]
fn undo_first_twin_while_second_files_keeps_both_right() {
    let temp = temp_dir("ligpit-twins-undo-while-moving");
    let app_data = temp.path().join("app");
    let (root, state, ids, _sha) =
        inbox_copies(temp.path(), &app_data, TWIN_RECEIPT, &["a.png", "b.png"]);
    let base = state.suggest_file(ids[0]).expect("suggest a").filename;
    let stem = base.trim_end_matches(".png");
    state
        .file_file(ids[0], shelf_only("Receipts"))
        .expect("file a");
    let second_shown = state.suggest_file(ids[1]).expect("suggest b").filename;
    assert_eq!(second_shown, format!("{stem} (2).png"));
    let undo_id = ids[0];
    let state_arc = std::sync::Arc::new(state);
    let thread_state = std::sync::Arc::clone(&state_arc);
    let second = std::thread::spawn(move || {
        let state_arc = thread_state;
        state_arc
            .file_file(ids[1], shelf_only("Receipts"))
            .expect("file b")
            .file
    });
    let undone = state_arc
        .undo_filing(undo_id)
        .expect("undo first twin while second moves");
    assert_eq!(undone.file.path, "Inbox/a.png");
    let second = second.join().expect("second filing thread");
    assert_eq!(second.filename, second_shown);
    assert!(vault_path(&root, "Inbox/a.png").is_file());
    assert!(vault_path(&root, &format!("Receipts/2026/{}", second.filename)).is_file());
    assert!(!vault_path(&root, &format!("Receipts/2026/{base}")).exists());
}

#[test]
fn a_taken_long_name_keeps_the_numbered_name_that_was_shown() {
    let temp = temp_dir("ligpit-long-taken-name");
    let app_data = temp.path().join("app");
    let (_root, state, ids, _sha) = inbox_copies(temp.path(), &app_data, TWIN_RECEIPT, &["a.png"]);
    let stem = "a".repeat(112);
    let base = format!("{stem}.png");
    assert_eq!(base.encode_utf16().count(), 116);
    let year_dir = vault_path(&temp.path().join("Vault"), "Receipts/2026");
    write_file(&year_dir.join(&base), b"already here");
    let preview_edits = FileEdits {
        shelf: Some("Receipts".to_string()),
        date: Some("2026-03-14".to_string()),
        filename: Some(base.clone()),
        ..FileEdits::default()
    };
    let preview = state
        .suggest_file_with_edits(ids[0], &preview_edits)
        .expect("preview long name");
    assert_eq!(preview.filename.encode_utf16().count(), 120);
    assert!(preview.filename.ends_with(" (2).png"));
    let filed = state
        .file_file(
            ids[0],
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                filename: Some(preview.filename.clone()),
                ..FileEdits::default()
            },
        )
        .expect("file under the long shown name");
    assert_eq!(filed.file.filename, preview.filename);
    assert!(vault_path(&_root, &filed.file.path).is_file());
}

#[test]
fn suggest_file_shows_typed_details_after_restart_turn_and_reading() {
    let temp = temp_dir("ligpit-suggest-after-restart");
    let app_data = temp.path().join("app");
    let (root, state, ids, sha) =
        inbox_copies(temp.path(), &app_data, TWIN_RECEIPT, &["a.png", "b.png"]);
    let mut typed = shelf_only("Receipts");
    typed.store = Some("Tindahan".to_string());
    typed.item = Some("Rice".to_string());
    typed.due_date = Some("2029-05-06".to_string());
    let filed_a = state.file_file(ids[0], typed).expect("file a").file;
    drop(state);
    let restarted = AppState::new(&app_data, FixedEngine::new(TWIN_RECEIPT));
    assert!(restarted.wait_until_ocr_idle(Duration::from_secs(30)));
    restarted
        .rotate_file(ids[1], true)
        .expect("turn waiting twin");
    assert!(restarted.wait_until_ocr_idle(Duration::from_secs(30)));
    restarted
        .read_again(ids[1])
        .expect("read waiting twin again");
    assert!(restarted.wait_until_ocr_idle(Duration::from_secs(30)));
    let suggestion = restarted.suggest_file(ids[1]).expect("suggestion b");
    assert_eq!(suggestion.store.as_deref(), Some("Tindahan"));
    assert_eq!(suggestion.item.as_deref(), Some("Rice"));
    assert_eq!(suggestion.date, "2026-03-14");
    assert_eq!(
        suggestion.reminder.as_ref().map(|r| r.date.as_str()),
        Some("2029-05-06")
    );
    assert_eq!(
        suggestion.filename,
        filed_a.filename.replace(".png", " (2).png"),
        "the second copy shows the taken drawer name with a suffix"
    );
    let filed_b = file_empty_edits_matches_suggestion(&restarted, ids[1], "Receipts");
    assert_eq!(filed_b.rotated_deg, 90);
    assert_eq!(filed_b.store.as_deref(), Some("Tindahan"));
    assert!(metadata::read_metadata(&root, &sha)
        .expect("metadata")
        .is_some());
}

#[test]
fn suggest_file_shows_typed_details_after_undo_when_other_copy_keeps_record() {
    let temp = temp_dir("ligpit-suggest-after-undo");
    let app_data = temp.path().join("app");
    let (_root, state, ids, _sha) =
        inbox_copies(temp.path(), &app_data, TWIN_RECEIPT, &["a.png", "b.png"]);
    let mut typed = shelf_only("Receipts");
    typed.store = Some("Tindahan".to_string());
    typed.item = Some("Rice".to_string());
    typed.due_date = Some("2029-05-06".to_string());
    let filed_a = state.file_file(ids[0], typed).expect("file a").file;
    state
        .file_file(ids[1], shelf_only("Bills"))
        .expect("file b with empty edits");
    let undone = state.undo_filing(ids[0]).expect("undo a");
    assert_eq!(undone.file.path, "Inbox/a.png");
    let suggestion = state.suggest_file(ids[0]).expect("suggestion a after undo");
    assert_eq!(suggestion.store.as_deref(), Some("Tindahan"));
    assert_eq!(suggestion.item.as_deref(), Some("Rice"));
    assert_eq!(suggestion.filename, filed_a.filename);
    let filed_again = file_empty_edits_matches_suggestion(&state, ids[0], "Important");
    assert_eq!(filed_again.store.as_deref(), Some("Tindahan"));
    assert_eq!(filed_again.due_date.as_deref(), Some("2029-05-06"));
}

#[test]
fn suggest_file_keeps_cleared_details_cleared_before_empty_edit_filing() {
    let temp = temp_dir("ligpit-suggest-cleared");
    let app_data = temp.path().join("app");
    let (_root, state, ids, _sha) = inbox_copies(
        temp.path(),
        &app_data,
        TWIN_WARRANTY,
        &["a.png", "b.png", "c.png"],
    );
    let mut typed = shelf_only("Receipts");
    typed.store = Some("Tindahan".to_string());
    typed.item = Some("Rice".to_string());
    typed.due_date = Some("2029-05-06".to_string());
    typed.reminder_note = Some("Keep this".to_string());
    state.file_file(ids[0], typed).expect("file a");
    let mut cleared = shelf_only("Bills");
    cleared.store = Some(String::new());
    cleared.due_date = Some(String::new());
    state.file_file(ids[1], cleared).expect("file b");
    let suggestion = state.suggest_file(ids[2]).expect("suggestion c");
    assert_eq!(suggestion.store, None, "cleared shop stays cleared");
    assert_eq!(suggestion.item.as_deref(), Some("Rice"));
    assert_eq!(suggestion.reminder, None, "cleared due date stays cleared");
    assert_eq!(suggestion.date, "2026-03-14");
    let filed_c = file_empty_edits_matches_suggestion(&state, ids[2], "Important");
    assert_eq!(filed_c.store, None);
    assert_eq!(filed_c.item.as_deref(), Some("Rice"));
    assert_eq!(filed_c.due_date, None);
    assert_eq!(filed_c.state.as_deref(), Some("none"));
}

#[cfg(unix)]
#[test]
fn move_recovery_finishes_before_stale_partial_cleanup() {
    let temp = temp_dir("ligpit-recovery-before-cleanup");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app");
    vault::create_vault(&root).expect("vault");
    let old = Duration::from_secs(2 * 24 * 60 * 60);
    let dead = dead_pid();
    let source_bytes = synthetic_png(90);
    let source_rel = "Inbox/paper.png";
    let destination_rel = format!(".paper.png.ligpit-partial-{dead}-deadbeef");
    let destination_rel = format!("Receipts/2026/{destination_rel}");
    let source = vault_path(&root, source_rel);
    let destination = vault_path(&root, &destination_rel);
    write_file(&source, &source_bytes);
    write_file(&destination, &source_bytes[..source_bytes.len() / 2]);
    age_file(&destination, old);
    let sha = fsops::sha256_file(&source).expect("source hash");
    let journal = write_journal(
        &root,
        "move-0000000000000090.json",
        &sha,
        source_rel,
        &destination_rel,
        Some(identity_token(&destination)),
        false,
        &test_host_name(),
        dead,
    );
    age_file(&journal, old);
    write_file(
        &root.join(".ligpit").join("created-year-folders.json"),
        br#"{"version":1,"dirs":["Receipts/2026"]}"#,
    );

    let state = open_existing(&app_data, &root, FixedEngine::new("AFTER RECOVERY 9090"));
    assert!(source.is_file(), "the source stays");
    assert_eq!(read_file(&source), source_bytes);
    assert!(
        !destination.exists(),
        "move recovery tidies the prefix destination before cleanup runs"
    );
    assert!(!journal.exists(), "the handled journal is removed");
    let inbox = state.list_inbox().expect("inbox");
    assert_eq!(
        inbox.iter().filter(|file| file.path == source_rel).count(),
        1,
        "the partial must not be rescued as a second paper: {inbox:?}"
    );
    assert!(
        !vault_path(&root, "Inbox/paper (2).png").exists(),
        "cleanup must not rescue a file the unfinished move recovery handled"
    );
    assert!(
        !vault_path(&root, "Receipts/2026").exists(),
        "empty-year cleanup runs only after move recovery finishes"
    );
}

#[cfg(unix)]
#[test]
fn unfinished_move_journal_protects_its_partial_and_journal_temp_from_cleanup() {
    let temp = temp_dir("ligpit-recovery-protects-partial");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app");
    vault::create_vault(&root).expect("vault");
    let old = Duration::from_secs(2 * 24 * 60 * 60);
    let dead = dead_pid();
    let source_rel = "Inbox/source.png";
    let source = vault_path(&root, source_rel);
    write_file(&source, &synthetic_png(91));
    let sha = fsops::sha256_file(&source).expect("source hash");

    let partial_rel = format!("Receipts/2026/.kept.png.ligpit-partial-{dead}-deadbeef");
    let partial = vault_path(&root, &partial_rel);
    write_file(&partial, &synthetic_png(92));
    age_file(&partial, old);

    let journal = write_journal(
        &root,
        "move-0000000000000091.json",
        &sha,
        source_rel,
        "Bills/2025/final.png",
        Some(identity_token(&partial)),
        false,
        "another-computer",
        dead,
    );
    age_file(&journal, old);

    let journal_temp = root
        .join(".ligpit")
        .join(format!(".ligpit-tmp-{dead}-deadbeef"));
    write_file(&journal_temp, b"half written journal");
    age_file(&journal_temp, old);

    let state = open_existing(&app_data, &root, FixedEngine::new("PROTECTED 9191"));
    assert!(source.is_file());
    assert!(journal.is_file(), "the unfinished journal stays");
    assert!(
        partial.is_file(),
        "cleanup must not touch a file an unfinished journal names"
    );
    assert_eq!(read_file(&partial), synthetic_png(92));
    assert!(
        journal_temp.is_file(),
        "the journal's own temporary file stays while the journal needs it"
    );
    assert!(
        !vault_path(&root, "Inbox/kept.png").exists(),
        "the protected partial must not be rescued to Inbox"
    );
    let inbox = state.list_inbox().expect("inbox");
    assert_eq!(
        inbox.len(),
        1,
        "only the real source is in Inbox: {inbox:?}"
    );
}

// ---------------------------------------------------------------------------
// Doubt keeps old details when a changed Inbox paper is taken in.
// ---------------------------------------------------------------------------

struct OldHolderCase {
    _temp: tempfile::TempDir,
    root: PathBuf,
    inbox_file: PathBuf,
    state: AppState,
    inbox_id: i64,
    old_sha: String,
}

fn setup_old_holder_case(
    prefix: &str,
    seed: u8,
    twin_rels: &[&str],
) -> (OldHolderCase, Vec<PathBuf>) {
    let temp = temp_dir(prefix);
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let old_bytes = synthetic_png(seed);
    let inbox_rel = "Inbox/edited.png";
    let inbox_file = vault_path(&root, inbox_rel);
    write_file(&inbox_file, &old_bytes);
    let mut twin_paths = Vec::new();
    for rel in twin_rels {
        let path = vault_path(&root, rel);
        write_file(&path, &old_bytes);
        twin_paths.push(path);
    }
    let old_sha = fsops::sha256_file(&inbox_file).expect("old hash");
    write_detailed_metadata(
        &root,
        &old_sha,
        inbox_rel,
        "Old Store",
        "Old Item",
        "2026-01-02",
        "2028-03-04",
        "Old note",
        90,
    );
    let state = open_existing(&app_data, &root, FixedEngine::new("OLD HOLDER TOKEN 7100"));
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    let inbox_id = state
        .list_inbox()
        .expect("inbox")
        .into_iter()
        .find(|view| view.path == inbox_rel)
        .expect("inbox row")
        .id;
    (
        OldHolderCase {
            _temp: temp,
            root,
            inbox_file,
            state,
            inbox_id,
            old_sha,
        },
        twin_paths,
    )
}

fn trigger_changed_inbox_take_in(case: &OldHolderCase) -> String {
    write_file(&case.inbox_file, &synthetic_png(91));
    let new_sha = fsops::sha256_file(&case.inbox_file).expect("new hash");
    assert_ne!(new_sha, case.old_sha);
    let edits = FileEdits {
        shelf: Some("Bills".to_string()),
        date: Some("2026-03-15".to_string()),
        store: Some("New Store".to_string()),
        item: Some("New Item".to_string()),
        ..FileEdits::default()
    };
    let error = case
        .state
        .file_file(case.inbox_id, edits)
        .expect_err("changed paper is taken in first");
    assert_eq!(error.code, "fileChanged");
    assert!(case.state.wait_until_ocr_idle(Duration::from_secs(30)));
    new_sha
}

fn assert_old_holder_result(case: &OldHolderCase, new_sha: &str, kept: bool) {
    let old_meta = metadata::read_metadata(&case.root, &case.old_sha).expect("old metadata read");
    let new_meta = metadata::read_metadata(&case.root, new_sha)
        .expect("new metadata read")
        .expect("new metadata written");
    assert_eq!(new_meta.store.as_deref(), Some("New Store"));
    assert_eq!(new_meta.item.as_deref(), Some("New Item"));
    if kept {
        let old_meta = old_meta.expect("doubt keeps the old details");
        assert_eq!(old_meta.store.as_deref(), Some("Old Store"));
        assert_eq!(old_meta.item.as_deref(), Some("Old Item"));
        assert_eq!(old_meta.due_date.as_deref(), Some("2028-03-04"));
        assert_eq!(old_meta.reminder_note.as_deref(), Some("Old note"));
    } else {
        assert!(
            old_meta.is_none(),
            "proved no other old copy needs them, so old details go"
        );
    }
}

#[test]
fn changed_inbox_keeps_old_details_when_old_copy_is_unreadable() {
    let (case, twins) = setup_old_holder_case(
        "ligpit-old-holder-unreadable",
        71,
        &["Receipts/2026/unreadable-twin.png"],
    );
    let guard = common::hold_unreadable(&twins[0]);
    if fs::read(&twins[0]).is_ok() {
        eprintln!("skipping unreadable assertion under a privileged user");
        return;
    }
    let new_sha = trigger_changed_inbox_take_in(&case);
    assert_old_holder_result(&case, &new_sha, true);
    drop(guard);
}

#[test]
fn changed_inbox_removes_old_details_when_copy_content_changed_but_index_row_is_old() {
    let (case, twins) = setup_old_holder_case(
        "ligpit-old-holder-changed",
        72,
        &["Receipts/2026/changed-twin.png"],
    );
    let old_bytes = synthetic_png(72);
    let _changed = common::rewrite_same_size_and_time(&twins[0], &old_bytes);
    let new_sha = trigger_changed_inbox_take_in(&case);
    assert_old_holder_result(&case, &new_sha, false);
}

#[test]
fn changed_inbox_removes_old_details_when_indexed_copy_is_really_gone() {
    let (case, twins) = setup_old_holder_case(
        "ligpit-old-holder-gone",
        73,
        &["Receipts/2026/gone-twin.png"],
    );
    fs::remove_file(&twins[0]).expect("old copy really gone");
    let new_sha = trigger_changed_inbox_take_in(&case);
    assert_old_holder_result(&case, &new_sha, false);
}

#[test]
fn changed_inbox_keeps_old_details_with_one_unreadable_and_one_proved_copy() {
    let (case, twins) = setup_old_holder_case(
        "ligpit-old-holder-mixed",
        74,
        &[
            "Receipts/2026/mixed-unreadable.png",
            "Receipts/2026/mixed-proved.png",
        ],
    );
    let guard = common::hold_unreadable(&twins[0]);
    if fs::read(&twins[0]).is_ok() {
        eprintln!("skipping unreadable assertion under a privileged user");
        return;
    }
    let new_sha = trigger_changed_inbox_take_in(&case);
    assert_old_holder_result(&case, &new_sha, true);
    drop(guard);
}

#[test]
fn changed_inbox_leftover_old_details_after_wrong_doubt_are_harmless_and_found_again() {
    let (case, _twins) = setup_old_holder_case("ligpit-old-holder-harmless", 75, &[]);
    let old_bytes = synthetic_png(75);
    let twin = vault_path(&case.root, "Receipts/2026/not-indexed-unreadable.png");
    write_file(&twin, &old_bytes);
    let guard = common::hold_unreadable(&twin);
    if fs::read(&twin).is_ok() {
        eprintln!("skipping unreadable assertion under a privileged user");
        return;
    }
    let new_sha = trigger_changed_inbox_take_in(&case);
    drop(guard);
    let _changed = common::rewrite_same_size_and_time(&twin, &old_bytes);

    let old_meta = metadata::read_metadata(&case.root, &case.old_sha)
        .expect("old metadata read")
        .expect("old details kept by doubt");
    assert_eq!(old_meta.store.as_deref(), Some("Old Store"));
    let new_row = case.state.get_file(case.inbox_id).expect("changed row");
    assert_eq!(new_row.sha256, new_sha);
    assert_eq!(new_row.store.as_deref(), Some("New Store"));
    let db = Db::open(case._temp.path().join("app")).expect("open index");
    assert!(db.files_by_sha(&case.old_sha).expect("old rows").is_empty());
    drop(db);
    assert!(case
        .state
        .search("Old Store")
        .expect("search")
        .results
        .iter()
        .all(|hit| hit.path != "Inbox/edited.png"));

    write_file(&case.inbox_file, &old_bytes);
    let returned = case.state.read_again(case.inbox_id).expect("paper returns");
    assert!(case.state.wait_until_ocr_idle(Duration::from_secs(30)));
    assert_eq!(returned.sha256, case.old_sha);
    let found = case.state.get_file(case.inbox_id).expect("returned row");
    assert_eq!(found.store.as_deref(), Some("Old Store"));
    assert_eq!(found.item.as_deref(), Some("Old Item"));
    assert_eq!(found.reminder_note.as_deref(), Some("Old note"));
}
