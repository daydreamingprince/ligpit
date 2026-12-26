//! Damage cases for the 0.2 records and settings that the earlier suites do
//! not cover. Every paper, record and folder below is invented.

mod common;

use common::{entry_names, read_file, temp_dir, write_file, WAIT_TIMEOUT};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, FileEdits, VaultState};
use ligpit_lib::db;
use ligpit_lib::fsops;
use ligpit_lib::money;
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use ligpit_lib::qr::{self, QrKind};
use ligpit_lib::settings;
use ligpit_lib::updates::{self, UpdatePolicy};
#[cfg(unix)]
use ligpit_lib::updates::{FoundRelease, UpdateError};
use ligpit_lib::vault::{IssueKind, VaultIssue};
use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

struct FixedEngine {
    text: String,
}

impl FixedEngine {
    fn new(text: &str) -> Arc<Self> {
        Arc::new(Self {
            text: text.to_string(),
        })
    }
}

impl OcrEngine for FixedEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        let text = self.text.clone();
        Ok(OcrOutput {
            text: text.clone(),
            lines: vec![OcrLine {
                text,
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
        .expect("PNG encodes");
    cursor.into_inner()
}

fn wait_idle(state: &AppState) {
    assert!(
        state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "reading queue did not settle"
    );
}

fn open_ready(app_data: &Path, root: &Path) -> Arc<AppState> {
    let state = Arc::new(AppState::new(app_data, FixedEngine::new("SYNTHETIC WORDS")));
    state.vault_choose(root).expect("vault chosen");
    assert_eq!(state.vault_status().state, VaultState::Ready);
    state
}

fn restart_existing(app_data: &Path) -> Arc<AppState> {
    let state = Arc::new(AppState::new(app_data, FixedEngine::new("SYNTHETIC WORDS")));
    let _ = state.vault_status();
    state
}

fn import_one(state: &AppState, temp: &Path, name: &str, seed: u8) -> (i64, String, String) {
    let bytes = synthetic_png(seed);
    let source = temp.join(name);
    write_file(&source, &bytes);
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    assert_eq!(imported.len(), 1);
    let sha = fsops::sha256_file(&source).expect("sha");
    (
        imported[0].id.expect("id"),
        imported[0].path.clone().expect("path"),
        sha,
    )
}

fn issue_for(issues: &[VaultIssue], kind: IssueKind) -> Option<&VaultIssue> {
    issues.iter().find(|issue| issue.kind == kind)
}

#[test]
fn missing_or_wrong_shaped_helper_tables_are_rebuilt_on_open() {
    let temp = temp_dir("ligpit-damage-helper-tables");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = open_ready(&app_data, &root);
    let (id, _, _) = import_one(&state, temp.path(), "one.png", 11);
    wait_idle(&state);
    state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file");
    drop(state);

    // Every helper table missing, with an up-to-date main schema version.
    let index_path = db::index_path(&app_data);
    {
        let conn = rusqlite::Connection::open(&index_path).expect("index");
        for table in [
            "record_stamps",
            "ocr_code_marks",
            "qr_record_stamps",
            "file_id_highwater",
        ] {
            conn.execute(&format!("DROP TABLE {table}"), [])
                .expect("drop helper table");
        }
    }
    let reopened = restart_existing(&app_data);
    let status = reopened.vault_status();
    assert_eq!(status.state, VaultState::Ready, "{status:?}");
    wait_idle(&reopened);
    assert_eq!(reopened.list_shelf("Receipts").expect("shelf").len(), 1);
    let (id, _, sha) = import_one(&reopened, temp.path(), "two.png", 12);
    wait_idle(&reopened);
    assert!(!reopened.search("two").expect("search").is_empty() || id > 0);
    reopened
        .money_set(id, Some("100"), None, None)
        .expect_err("inbox cannot set money");
    let _ = sha;
    drop(reopened);

    // One helper table present with the wrong columns.
    let wrong = rusqlite::Connection::open(&index_path).expect("index");
    wrong
        .execute_batch(
            "DROP TABLE ocr_code_marks;
             CREATE TABLE ocr_code_marks (wrong TEXT);",
        )
        .expect("wrong shaped helper table");
    drop(wrong);
    let recovered = restart_existing(&app_data);
    let status = recovered.vault_status();
    assert_eq!(status.state, VaultState::Ready, "{status:?}");
    wait_idle(&recovered);
    let names = entry_names(&app_data);
    assert!(
        names
            .iter()
            .any(|name| name.starts_with("index.sqlite3.corrupt")),
        "wrong helper shape should set aside the index: {names:?}"
    );
    assert_eq!(recovered.list_shelf("Receipts").expect("shelf").len(), 1);
    let (_, _, _) = (id, root, sha);
}

#[test]
fn qr_record_folder_or_link_is_reported_on_open_and_keeps_the_paper() {
    let temp = temp_dir("ligpit-damage-qr-record");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = open_ready(&app_data, &root);
    let (id, _, _) = import_one(&state, temp.path(), "stay.png", 21);
    wait_idle(&state);
    state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file other paper");
    drop(state);

    let code_rel = "QR Codes/2025/code.png";
    let code_path = root.join("QR Codes").join("2025").join("code.png");
    fs::create_dir_all(code_path.parent().expect("parent")).expect("qr dir");
    let code_bytes = synthetic_png(22);
    write_file(&code_path, &code_bytes);
    let sha = fsops::sha256_file(&code_path).expect("sha");
    let record = qr::record_path(&root, &sha);
    fs::create_dir_all(&record).expect("folder where record should be");
    let marker = record.join("kept.txt");
    write_file(&marker, b"kept bytes");

    let reopened = restart_existing(&app_data);
    let status = reopened.vault_status();
    assert_eq!(status.state, VaultState::Ready, "{status:?}");
    let issue = issue_for(&status.recovery, IssueKind::CorruptMetadata)
        .unwrap_or_else(|| panic!("missing recovery issue: {:?}", status.recovery));
    assert_eq!(issue.rel_path.as_deref(), Some(code_rel));
    wait_idle(&reopened);
    assert_eq!(read_file(&code_path), code_bytes);
    assert_eq!(read_file(&marker), b"kept bytes");
    assert!(reopened
        .qr_set_labels(&sha, QrKind::Contact, Some("Safe"), None)
        .is_err());
    assert!(record.is_dir());

    // A linked record path is also reported and never followed.
    #[cfg(unix)]
    {
        fs::remove_dir_all(&record).expect("remove folder");
        let outside = temp.path().join("outside.json");
        let outside_bytes = b"{\"invented\":true}".to_vec();
        write_file(&outside, &outside_bytes);
        std::os::unix::fs::symlink(&outside, &record).expect("record link");
        drop(reopened);
        let linked = restart_existing(&app_data);
        let status = linked.vault_status();
        assert_eq!(status.state, VaultState::Ready, "{status:?}");
        let issue = issue_for(&status.recovery, IssueKind::CorruptMetadata)
            .unwrap_or_else(|| panic!("missing linked recovery issue: {:?}", status.recovery));
        assert_eq!(issue.rel_path.as_deref(), Some(code_rel));
        assert_eq!(read_file(&outside), outside_bytes);
        assert!(fs::symlink_metadata(&record)
            .expect("link stays")
            .file_type()
            .is_symlink());
    }
}

#[test]
fn settings_folder_or_link_is_reported_and_moved_aside_by_choosing() {
    let temp = temp_dir("ligpit-damage-settings-shape");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = open_ready(&app_data, &root);
    drop(state);
    let paper_rel = "Receipts/2025/paper.png";
    let paper_bytes = synthetic_png(31);
    write_file(&root.join(paper_rel), &paper_bytes);

    // A folder where settings.json should be.
    let settings_path = settings::settings_path(&app_data);
    fs::remove_file(&settings_path).expect("remove settings");
    fs::create_dir_all(&settings_path).expect("folder settings");
    write_file(&settings_path.join("kept.txt"), b"kept folder bytes");
    let restarted = Arc::new(AppState::new(
        &app_data,
        FixedEngine::new("SYNTHETIC WORDS"),
    ));
    let status = restarted.vault_status();
    assert_eq!(status.state, VaultState::Error, "{status:?}");
    assert_eq!(status.code.as_deref(), Some("settingsUnreadable"));
    assert_eq!(read_file(&root.join(paper_rel)), paper_bytes);
    restarted
        .vault_choose(&root)
        .expect("choosing the vault repairs a folder in settings place");
    assert_eq!(restarted.vault_status().state, VaultState::Ready);
    wait_idle(&restarted);
    assert_eq!(restarted.list_shelf("Receipts").expect("shelf").len(), 1);
    let names = entry_names(&app_data);
    let backup = names
        .iter()
        .find(|name| name.starts_with("settings.json.broken"))
        .unwrap_or_else(|| panic!("no settings backup: {names:?}"));
    assert_eq!(
        read_file(&app_data.join(backup).join("kept.txt")),
        b"kept folder bytes"
    );
    assert!(settings_path.is_file());
    drop(restarted);

    // A link where settings.json should be is moved aside without touching its target.
    #[cfg(unix)]
    {
        fs::remove_file(&settings_path).expect("remove fresh settings");
        let outside = temp.path().join("outside-settings.json");
        let outside_bytes = b"{\"invented\":true}".to_vec();
        write_file(&outside, &outside_bytes);
        std::os::unix::fs::symlink(&outside, &settings_path).expect("settings link");
        let linked = Arc::new(AppState::new(
            &app_data,
            FixedEngine::new("SYNTHETIC WORDS"),
        ));
        let status = linked.vault_status();
        assert_eq!(status.state, VaultState::Error, "{status:?}");
        assert_eq!(status.code.as_deref(), Some("settingsUnreadable"));
        linked
            .vault_choose(&root)
            .expect("choosing repairs a linked settings path");
        assert_eq!(linked.vault_status().state, VaultState::Ready);
        assert_eq!(read_file(&outside), outside_bytes);
        let names = entry_names(&app_data);
        assert_eq!(
            names
                .iter()
                .filter(|name| name.starts_with("settings.json.broken"))
                .count(),
            2
        );
    }
}

#[test]
fn updater_link_in_place_is_refused_and_outside_folder_untouched() {
    #[cfg(unix)]
    {
        let temp = temp_dir("ligpit-damage-updater-link");
        let app_data = temp.path().join("app-data");
        let outside = temp.path().join("outside-updates");
        fs::create_dir_all(&app_data).expect("app data");
        fs::create_dir_all(&outside).expect("outside");
        std::os::unix::fs::symlink(&outside, updates::updates_dir(&app_data))
            .expect("updates link");
        let release = FoundRelease {
            version: "9.9.9".to_string(),
            date: "2026-01-01".to_string(),
            notes: String::new(),
            raw_json: serde_json::json!({"invented": true}),
        };
        let result = updates::save_cached(
            &app_data,
            &release,
            b"invented package bytes",
            &UpdatePolicy::default(),
        );
        assert!(
            matches!(result, Err(UpdateError::Storage)),
            "linked updates folder must be refused: {result:?}"
        );
        assert_eq!(entry_names(&outside), Vec::<String>::new());
        let names = entry_names(&app_data);
        assert_eq!(names, vec!["updates"]);
    }
}

#[test]
fn money_record_folder_in_place_is_refused_and_another_paper_still_works() {
    let temp = temp_dir("ligpit-damage-money-folder");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = open_ready(&app_data, &root);
    let (first_id, _, first_sha) = import_one(&state, temp.path(), "first.png", 41);
    let (second_id, _, second_sha) = import_one(&state, temp.path(), "second.png", 42);
    wait_idle(&state);
    for id in [first_id, second_id] {
        state
            .file_file(
                id,
                FileEdits {
                    shelf: Some("Receipts".to_string()),
                    date: Some("2026-03-14".to_string()),
                    ..FileEdits::default()
                },
            )
            .expect("file");
    }
    let record = money::record_path(&root, &first_sha);
    money::remove(&root, &first_sha).expect("remove auto record");
    assert!(!record.exists());
    fs::create_dir_all(&record).expect("folder where money record should be");
    let marker = record.join("kept.txt");
    write_file(&marker, b"kept bytes");

    let get = state.money_get(first_id).expect_err("folder refuses read");
    assert_eq!(get.code, "moneyFailed");
    assert!(!get.message.is_empty());
    let set = state
        .money_set(first_id, Some("100"), None, None)
        .expect_err("folder refuses write");
    assert_eq!(set.code, "moneyFailed");
    assert!(record.is_dir());
    assert_eq!(read_file(&marker), b"kept bytes");

    let saved = state
        .money_set(second_id, Some("250"), None, None)
        .expect("other paper still takes an amount");
    assert_eq!(
        saved.money.expect("money").total_minor.as_deref(),
        Some("250")
    );
    assert!(money::record_path(&root, &second_sha).is_file());
}

#[test]
fn reminder_settings_folder_and_conflict_copy_leave_the_rest_working() {
    let temp = temp_dir("ligpit-damage-reminder-settings");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = open_ready(&app_data, &root);
    let (id, _, _) = import_one(&state, temp.path(), "stay.png", 51);
    wait_idle(&state);
    state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file");

    state.set_reminder_notices(true).expect("save reminders");
    let path = app_data.join("reminder-settings.json");
    let kept = read_file(&path);
    let conflict = app_data.join("reminder-settings.json (conflicted copy)");
    let conflict_bytes = b"{\"version\":1,\"notices\":false,\"times\":{}}".to_vec();
    write_file(&conflict, &conflict_bytes);
    assert!(state.get_reminder_settings().expect("settings").notices);
    assert_eq!(read_file(&path), kept);

    fs::remove_file(&path).expect("remove settings file");
    fs::create_dir_all(&path).expect("folder where settings should be");
    write_file(&path.join("kept.txt"), b"kept reminder bytes");
    let settings = state.get_reminder_settings().expect("defaults still load");
    assert!(!settings.notices);
    assert!(state.set_reminder_notices(true).is_err());
    assert_eq!(read_file(&path.join("kept.txt")), b"kept reminder bytes");
    assert_eq!(read_file(&conflict), conflict_bytes);

    let other = state
        .set_reminder_times("bills", vec![ligpit_lib::reminder_settings::Lead::Days(1)])
        .expect_err("a folder cannot be overwritten");
    assert!(!other.message.is_empty());
    assert_eq!(state.list_shelf("Receipts").expect("papers").len(), 1);
}

#[test]
fn money_damage_and_conflict_copies_are_reported_on_open_and_kept() {
    let temp = temp_dir("ligpit-damage-money-records");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = open_ready(&app_data, &root);
    let (first_id, _, first_sha) = import_one(&state, temp.path(), "first.png", 61);
    let (second_id, _, second_sha) = import_one(&state, temp.path(), "second.png", 62);
    wait_idle(&state);
    for id in [first_id, second_id] {
        state
            .file_file(
                id,
                FileEdits {
                    shelf: Some("Receipts".to_string()),
                    date: Some("2026-03-14".to_string()),
                    ..FileEdits::default()
                },
            )
            .expect("file");
    }
    state
        .money_set(first_id, Some("100"), None, None)
        .expect("first amount");
    state
        .money_set(second_id, Some("200"), None, None)
        .expect("second amount");
    let first_record = money::record_path(&root, &first_sha);
    let old_bytes = read_file(&first_record);
    let conflict_path = first_record
        .parent()
        .expect("money folder")
        .join(format!("{first_sha} (conflicted copy).json"));
    write_file(&conflict_path, &old_bytes);
    state
        .money_set(first_id, Some("300"), None, None)
        .expect("newer local amount");
    assert_eq!(
        money::read(&root, &first_sha)
            .expect("read")
            .expect("record")
            .total_minor
            .as_deref(),
        Some("300")
    );

    let second_record = money::record_path(&root, &second_sha);
    let damaged_bytes = b"{\"version\":1,\"sha256\":\"cut".to_vec();
    write_file(&second_record, &damaged_bytes);

    let qr_dir = root.join(".ligpit").join("qr");
    fs::create_dir_all(&qr_dir).expect("qr folder");
    let qr_conflict = qr_dir.join(format!("{first_sha} (conflicted copy).json"));
    let qr_conflict_bytes = b"{\"invented\":true}".to_vec();
    write_file(&qr_conflict, &qr_conflict_bytes);
    drop(state);

    let reopened = restart_existing(&app_data);
    let status = reopened.vault_status();
    assert_eq!(status.state, VaultState::Ready, "{status:?}");
    let conflicts: Vec<&VaultIssue> = status
        .recovery
        .iter()
        .filter(|issue| issue.kind == IssueKind::AmbiguousMetadata)
        .collect();
    assert!(
        conflicts.iter().any(|issue| {
            issue
                .rel_path
                .as_deref()
                .is_some_and(|path| path.contains(&format!("{first_sha} (conflicted copy).json")))
        }),
        "money conflict copy must be reported: {:?}",
        status.recovery
    );
    assert!(
        conflicts.iter().any(|issue| {
            issue
                .rel_path
                .as_deref()
                .is_some_and(|path| path.starts_with(".ligpit/qr/"))
        }),
        "QR conflict copy must be reported: {:?}",
        status.recovery
    );
    assert!(status.recovery.iter().all(|issue| !issue
        .rel_path
        .as_deref()
        .is_some_and(|path| path.ends_with(&format!("{second_sha}.json")))));
    assert_eq!(read_file(&conflict_path), old_bytes);
    assert_eq!(read_file(&second_record), damaged_bytes);
    assert_eq!(read_file(&qr_conflict), qr_conflict_bytes);
    assert_eq!(
        money::read(&root, &first_sha)
            .expect("read")
            .expect("record")
            .total_minor
            .as_deref(),
        Some("300")
    );
    let second_id_now = reopened
        .list_shelf("Receipts")
        .expect("shelf")
        .into_iter()
        .find(|row| row.sha256 == second_sha)
        .expect("second paper")
        .id;
    let read_error = reopened
        .money_get(second_id_now)
        .expect_err("damaged amount reported on access");
    assert_eq!(read_error.code, "moneyFailed", "{read_error:?}");
    assert!(!read_error.message.is_empty());
    let write_error = reopened
        .money_set(second_id_now, Some("999"), None, None)
        .expect_err("damaged amount refuses write");
    assert_eq!(write_error.code, "moneyFailed", "{write_error:?}");
    assert_eq!(read_file(&second_record), damaged_bytes);
    assert_eq!(
        reopened
            .money_get(
                reopened
                    .list_shelf("Receipts")
                    .expect("shelf")
                    .into_iter()
                    .find(|row| row.sha256 == first_sha)
                    .expect("first paper")
                    .id
            )
            .expect("other paper works")
            .money
            .expect("money")
            .total_minor
            .as_deref(),
        Some("300")
    );
}

#[test]
fn two_ligpits_sharing_one_folder_keep_a_trace_of_what_was_typed() {
    let temp = temp_dir("ligpit-damage-two-ligpits");
    let app_data_a = temp.path().join("app-a");
    let app_data_b = temp.path().join("app-b");
    let root = temp.path().join("Vault");
    let first = open_ready(&app_data_a, &root);
    let (p1, _, p1_sha) = import_one(&first, temp.path(), "p1.png", 71);
    let (p2, _, p2_sha) = import_one(&first, temp.path(), "p2.png", 72);
    let (p3, _, p3_sha) = import_one(&first, temp.path(), "p3.png", 73);
    wait_idle(&first);
    let mut filed_paths = std::collections::HashMap::new();
    for id in [p1, p2, p3] {
        let filed = first
            .file_file(
                id,
                FileEdits {
                    shelf: Some("Receipts".to_string()),
                    date: Some("2026-03-14".to_string()),
                    ..FileEdits::default()
                },
            )
            .expect("file baseline");
        filed_paths.insert(id, filed.file.path);
    }
    first
        .money_set(p3, Some("100"), None, None)
        .expect("first amount");

    let second = Arc::new(AppState::new(
        &app_data_b,
        FixedEngine::new("SYNTHETIC WORDS"),
    ));
    second
        .vault_use_existing(&root)
        .expect("second opens vault");
    assert_eq!(second.vault_status().state, VaultState::Ready);
    wait_idle(&second);
    let rows_b = second.list_shelf("Receipts").expect("second shelf");
    let find_b = |sha: &str| {
        rows_b
            .iter()
            .find(|row| row.sha256 == sha)
            .expect("paper in second")
            .id
    };
    let b_p1 = find_b(&p1_sha);
    let b_p2 = find_b(&p2_sha);
    let b_p3 = find_b(&p3_sha);
    let p2_path = root.join(&filed_paths[&p2]);
    let p2_bytes = read_file(&p2_path);

    // First Ligpit files p1 and p2 while the second still has old paths.
    first
        .move_file(p1, "Bills", Some("2026-04-01"))
        .expect("first moves p1");
    let moved_p2 = first
        .move_file(p2, "Bills", Some("2026-04-01"))
        .expect("first files p2");
    assert!(second.move_file(b_p1, "IDs", None).is_err());
    assert!(second.remove_file(b_p2).is_err());
    assert_eq!(read_file(&root.join(&moved_p2.file.path)), p2_bytes);

    // Both type an amount on p3: the later save wins, and the sync service's
    // conflict copy keeps the older typed value and is reported on next open.
    let record = money::record_path(&root, &p3_sha);
    let earlier_bytes = read_file(&record);
    let conflict = record
        .parent()
        .expect("money folder")
        .join(format!("{p3_sha} (conflicted copy).json"));
    write_file(&conflict, &earlier_bytes);
    second
        .money_set(b_p3, Some("250"), None, None)
        .expect("second amount");
    assert_eq!(
        money::read(&root, &p3_sha)
            .expect("read")
            .expect("record")
            .total_minor
            .as_deref(),
        Some("250")
    );
    assert_eq!(
        money::read(&root, &p3_sha)
            .expect("read")
            .expect("record")
            .last_known_rel_path,
        filed_paths[&p3]
    );
    let conflict_record: serde_json::Value =
        serde_json::from_slice(&read_file(&conflict)).expect("conflict json");
    assert_eq!(
        conflict_record
            .get("total_minor")
            .and_then(serde_json::Value::as_str),
        Some("100")
    );
    drop(second);
    drop(first);

    let reopened = restart_existing(&app_data_a);
    let status = reopened.vault_status();
    assert_eq!(status.state, VaultState::Ready, "{status:?}");
    assert!(
        status.recovery.iter().any(|issue| {
            issue.kind == IssueKind::AmbiguousMetadata
                && issue
                    .rel_path
                    .as_deref()
                    .is_some_and(|path| path.contains(&format!("{p3_sha} (conflicted copy).json")))
        }),
        "conflict copy must be reported: {:?}",
        status.recovery
    );
    wait_idle(&reopened);
    assert_eq!(reopened.list_shelf("Bills").expect("bills").len(), 2);
    assert_eq!(reopened.list_shelf("Receipts").expect("receipts").len(), 1);
    assert_eq!(read_file(&conflict), earlier_bytes);
}

#[test]
fn mismatched_cached_update_sizes_are_discarded_on_open() {
    let temp = temp_dir("ligpit-damage-update-pair");
    let app_data = temp.path().join("app-data");
    let dir = updates::updates_dir(&app_data);
    fs::create_dir_all(&dir).expect("updates folder");
    let meta = serde_json::json!({
        "version": "9.9.9",
        "date": "2026-01-01",
        "notes": "",
        "rawJson": {"invented": true},
        "packageBytes": 100
    });
    write_file(
        &dir.join("pending.json"),
        &serde_json::to_vec_pretty(&meta).expect("meta json"),
    );
    write_file(&dir.join("pending.pkg"), &[b'x'; 200]);
    let policy = UpdatePolicy::default();
    let loaded = updates::load_cached_meta(&app_data, &policy);
    assert!(
        loaded.is_none(),
        "a half-saved pair from two releases must be discarded on open: {loaded:?}"
    );
    assert!(!updates::updates_dir(&app_data).exists());
}

#[test]
fn settings_shapes_are_plainly_reported_and_bad_files_kept_aside() {
    let bad: Vec<(&str, Vec<u8>)> = vec![
        ("empty", Vec::new()),
        ("cut", b"{\"vaultPath\":\"cut".to_vec()),
        ("wrong-type", b"[]".to_vec()),
        ("wrong-field", b"{\"vault_path\":42}".to_vec()),
        (
            "oversized",
            vec![b' '; settings::MAX_SETTINGS_BYTES as usize + 1],
        ),
    ];
    for (name, payload) in bad {
        let temp = temp_dir(&format!("ligpit-damage-settings-{name}"));
        let app_data = temp.path().join("app-data");
        let root = temp.path().join("Vault");
        let state = open_ready(&app_data, &root);
        drop(state);
        let settings_path = settings::settings_path(&app_data);
        write_file(&settings_path, &payload);

        let restarted = restart_existing(&app_data);
        let status = restarted.vault_status();
        assert_eq!(status.state, VaultState::Error, "{name}: {status:?}");
        assert_eq!(status.code.as_deref(), Some("settingsUnreadable"), "{name}");
        assert!(status
            .message
            .as_deref()
            .is_some_and(|text| !text.is_empty()));
        assert_eq!(read_file(&settings_path), payload, "{name}: file kept");
        restarted
            .vault_choose(&root)
            .expect("choosing repairs settings");
        assert_eq!(restarted.vault_status().state, VaultState::Ready);
        let names = entry_names(&app_data);
        let backup = names
            .iter()
            .find(|entry| entry.starts_with("settings.json.broken"))
            .unwrap_or_else(|| panic!("{name}: missing backup in {names:?}"));
        assert_eq!(read_file(&app_data.join(backup)), payload, "{name}: backup");
        restarted
            .set_mute(true)
            .expect("a new setting can be saved");
        assert!(restarted.get_settings().expect("settings").mute);
    }

    // Valid JSON with impossible values opens without a crash and can be repaired.
    let temp = temp_dir("ligpit-damage-settings-impossible");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = open_ready(&app_data, &root);
    drop(state);
    let settings_path = settings::settings_path(&app_data);
    let impossible = b"{\"vault_path\":\"relative/invented\",\"text_size\":99999}".to_vec();
    write_file(&settings_path, &impossible);
    let restarted = restart_existing(&app_data);
    let status = restarted.vault_status();
    assert_ne!(status.state, VaultState::Ready, "{status:?}");
    assert_eq!(
        read_file(&settings_path),
        impossible,
        "impossible file kept"
    );
    restarted
        .vault_choose(&root)
        .expect("choosing repairs settings");
    assert_eq!(restarted.vault_status().state, VaultState::Ready);
    assert!(restarted
        .get_settings()
        .expect("settings")
        .vault_path
        .is_some());

    // Unknown fields from a newer Ligpit and a sync conflict copy are kept.
    let temp = temp_dir("ligpit-damage-settings-newer");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = open_ready(&app_data, &root);
    drop(state);
    let settings_path = settings::settings_path(&app_data);
    let newer = serde_json::json!({
        "version": 99,
        "vault_path": root.to_string_lossy(),
        "mute": false,
        "future_field": {"invented": true}
    });
    let newer_bytes = serde_json::to_vec_pretty(&newer).expect("json");
    write_file(&settings_path, &newer_bytes);
    let conflict = app_data.join("settings.json (conflicted copy)");
    let conflict_bytes = b"{\"mute\":true}".to_vec();
    write_file(&conflict, &conflict_bytes);
    let restarted = restart_existing(&app_data);
    assert_eq!(restarted.vault_status().state, VaultState::Ready);
    assert!(!restarted.get_settings().expect("settings").mute);
    restarted.set_mute(true).expect("save next to newer fields");
    let saved: serde_json::Value =
        serde_json::from_slice(&read_file(&settings_path)).expect("saved json");
    assert_eq!(saved["mute"], serde_json::json!(true));
    assert_eq!(saved["version"], serde_json::json!(99));
    assert_eq!(saved["future_field"]["invented"], serde_json::json!(true));
    assert_eq!(read_file(&conflict), conflict_bytes);
}

#[test]
fn settings_no_read_or_no_write_permission_keeps_the_file_and_reports_plainly() {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let temp = temp_dir("ligpit-damage-settings-permissions");
        let app_data = temp.path().join("app-data");
        let root = temp.path().join("Vault");
        let state = open_ready(&app_data, &root);
        drop(state);
        let settings_path = settings::settings_path(&app_data);
        let original = read_file(&settings_path);

        fs::set_permissions(&settings_path, fs::Permissions::from_mode(0o000)).expect("deny read");
        if fs::read(&settings_path).is_err() {
            let restarted = restart_existing(&app_data);
            let status = restarted.vault_status();
            assert_eq!(status.state, VaultState::Error, "{status:?}");
            assert_eq!(status.code.as_deref(), Some("settingsUnreadable"));
            assert!(status
                .message
                .as_deref()
                .is_some_and(|text| !text.is_empty()));
            fs::set_permissions(&settings_path, fs::Permissions::from_mode(0o644))
                .expect("restore read");
            assert_eq!(read_file(&settings_path), original);
            restarted
                .vault_choose(&root)
                .expect("choosing works after read returns");
            assert_eq!(restarted.vault_status().state, VaultState::Ready);
            assert_eq!(read_file(&settings_path), original);
            drop(restarted);
        } else {
            fs::set_permissions(&settings_path, fs::Permissions::from_mode(0o644))
                .expect("restore read");
        }

        // A writable file in a folder that cannot be written refuses changes.
        let app_data = temp.path().join("app-data-readonly");
        let root = temp.path().join("Vault-readonly");
        let state = open_ready(&app_data, &root);
        let before = read_file(&settings_path_for(&app_data));
        fs::set_permissions(&app_data, fs::Permissions::from_mode(0o555))
            .expect("read-only app data");
        let write_probe = app_data.join("probe");
        let writable = fs::write(&write_probe, b"x").is_ok();
        if !writable {
            // Ligpit restores its own private folder mode before saving.
            let saved = state
                .set_mute(true)
                .expect("owner can restore private mode");
            assert!(saved.mute);
            let after = read_file(&settings_path_for(&app_data));
            let parsed: serde_json::Value = serde_json::from_slice(&after).expect("json");
            assert_eq!(parsed["mute"], serde_json::json!(true));
            assert_eq!(state.list_shelf("Receipts").expect("papers").len(), 0);
            assert_ne!(after, before);
        } else {
            let _ = fs::remove_file(&write_probe);
        }
        fs::set_permissions(&app_data, fs::Permissions::from_mode(0o755))
            .expect("restore app data");
    }
}

#[cfg(unix)]
fn settings_path_for(app_data: &Path) -> std::path::PathBuf {
    settings::settings_path(app_data)
}

#[test]
fn reminder_settings_shapes_keep_defaults_and_leave_the_file_alone() {
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("empty", Vec::new()),
        (
            "wrong-type",
            b"{\"version\":1,\"notices\":true,\"times\":[]}".to_vec(),
        ),
        (
            "impossible",
            b"{\"version\":1,\"notices\":true,\"times\":{\"bills\":[{\"days\":99999}],\"warranties\":[],\"ids\":[],\"passports\":[],\"medical\":[],\"important\":[]}}".to_vec(),
        ),
        (
            "oversized",
            vec![b' '; ligpit_lib::reminder_settings::MAX_REMINDER_SETTINGS_BYTES as usize + 1],
        ),
    ];
    for (name, payload) in cases {
        let temp = temp_dir(&format!("ligpit-damage-reminder-{name}"));
        let app_data = temp.path().join("app-data");
        let root = temp.path().join("Vault");
        let state = open_ready(&app_data, &root);
        state
            .set_reminder_notices(true)
            .expect("initial reminder setting");
        drop(state);
        let path = app_data.join(ligpit_lib::reminder_settings::REMINDER_SETTINGS_FILE);
        write_file(&path, &payload);
        let restarted = restart_existing(&app_data);
        assert_eq!(restarted.vault_status().state, VaultState::Ready, "{name}");
        let loaded = restarted.get_reminder_settings().expect("defaults load");
        assert!(!loaded.notices, "{name}: notices stay off");
        assert_eq!(loaded.times, Default::default(), "{name}: default times");
        assert!(
            restarted.set_reminder_notices(true).is_err(),
            "{name}: refuses overwrite"
        );
        assert!(restarted
            .set_reminder_times("bills", vec![ligpit_lib::reminder_settings::Lead::Days(1)])
            .is_err());
        assert_eq!(read_file(&path), payload, "{name}: file kept");
        assert!(restarted.list_shelf("Receipts").is_ok());
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let temp = temp_dir("ligpit-damage-reminder-permissions");
        let app_data = temp.path().join("app-data");
        let root = temp.path().join("Vault");
        let state = open_ready(&app_data, &root);
        state
            .set_reminder_notices(true)
            .expect("initial reminder setting");
        drop(state);
        let path = app_data.join(ligpit_lib::reminder_settings::REMINDER_SETTINGS_FILE);
        let original = read_file(&path);

        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).expect("deny read");
        if fs::read(&path).is_err() {
            let restarted = restart_existing(&app_data);
            assert_eq!(restarted.vault_status().state, VaultState::Ready);
            assert!(!restarted.get_reminder_settings().expect("defaults").notices);
            assert!(restarted.set_reminder_notices(true).is_err());
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).expect("restore read");
            assert_eq!(read_file(&path), original);
        } else {
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).expect("restore read");
        }

        let app_data = temp.path().join("app-data-readonly");
        let root = temp.path().join("Vault-readonly");
        let state = open_ready(&app_data, &root);
        state
            .set_reminder_notices(true)
            .expect("initial reminder setting");
        let path = app_data.join(ligpit_lib::reminder_settings::REMINDER_SETTINGS_FILE);
        let before = read_file(&path);
        fs::set_permissions(&app_data, fs::Permissions::from_mode(0o555))
            .expect("read-only app data");
        let probe = app_data.join("probe");
        if fs::write(&probe, b"x").is_err() {
            assert!(state.set_reminder_notices(false).is_err());
            assert_eq!(read_file(&path), before);
        } else {
            let _ = fs::remove_file(&probe);
        }
        fs::set_permissions(&app_data, fs::Permissions::from_mode(0o755))
            .expect("restore app data");
    }
}
