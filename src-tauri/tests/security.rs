//! Cross-cutting security checks: path validation, limits and private storage.

mod common;

#[cfg(unix)]
use common::{read_file, WAIT_TIMEOUT};
use common::{temp_dir, write_file};
use image::{DynamicImage, Rgb, RgbImage};
#[cfg(unix)]
use ligpit_lib::commands::OcrState;
use ligpit_lib::commands::{AppState, FileEdits, VaultState};
use ligpit_lib::db::{Db, FileRow};
use ligpit_lib::metadata::{self, PathSystem};
#[cfg(unix)]
use ligpit_lib::metadata::{Metadata, OcrRecord};
use ligpit_lib::ocr::UnavailableEngine;
#[cfg(unix)]
use ligpit_lib::paths;
#[cfg(unix)]
use ligpit_lib::settings::{self, Settings};
use ligpit_lib::vault;
#[cfg(unix)]
use lopdf::{dictionary, Document, Object, Stream};
use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

#[cfg(all(unix, debug_assertions))]
use ligpit_lib::fsops::testing as fsops_testing;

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

#[cfg(unix)]
fn text_only_pdf(text: &str) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let escaped = text
        .replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)");
    let content = format!("BT /F1 14 Tf 72 720 Td ({escaped}) Tj ET\n");
    let content_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "MediaBox" => vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(612),
            Object::Integer(792),
        ],
        "Resources" => dictionary! {
            "Font" => dictionary! { "F1" => font_id },
        },
        "Contents" => content_id,
    });
    let pages_id = doc.add_object(dictionary! {
        "Type" => "Pages",
        "Kids" => vec![Object::Reference(page_id)],
        "Count" => 1,
    });
    doc.get_object_mut(page_id)
        .expect("page object")
        .as_dict_mut()
        .expect("page dictionary")
        .set("Parent", pages_id);
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("PDF should save");
    bytes
}

fn file_row(rel_path: &str, ext: &str, sha: &str) -> FileRow {
    FileRow {
        id: 0,
        vault_rel_path: rel_path.to_string(),
        sha256: sha.to_string(),
        bytes: 0,
        mtime_ms: 0,
        ext: ext.to_string(),
        shelf: None,
        year: None,
        date_text: None,
        store_text: None,
        item_text: None,
        due_date: None,
        reminder_note: None,
        state: Some("none".to_string()),
        snoozed_until: None,
        ocr_state: "done".to_string(),
        ocr_engine: None,
        rotated_deg: 0,
        filed_at_us: None,
    }
}

#[test]
fn rel_path_validation_matches_unix_and_windows_rules() {
    let cases = [
        ("Inbox/photo.png", true, true),
        ("Receipts/2026/2026-03-14_Acme_receipt.pdf", true, true),
        ("Receipts/Caf\u{e9}.pdf", true, true),
        ("Inbox/Bill?.pdf", true, true),
        ("Receipts/2026/angle<tag>|pipe*.pdf", true, true),
        ("Inbox/..hidden.pdf", true, true),
        ("Inbox/note .pdf", true, true),
        ("Inbox/Bill 12:05.pdf", true, false),
        ("Inbox/a:b.pdf", true, false),
        ("Inbox/trailing.", true, false),
        ("Inbox/trailing ", true, false),
        ("Inbox/.. /outside.pdf", true, false),
        ("Receipts/2026/.. /.. /.. /outside.pdf", true, false),
        ("Inbox/.ligpit./metadata/x.json", true, false),
        ("Inbox/CON.pdf", true, false),
        ("Inbox/COM\u{b9}.pdf", true, false),
        ("Inbox/NUL.txt", true, false),
        ("Inbox/CONIN$.pdf", true, false),
        ("Inbox/COM0.pdf", true, false),
        ("Inbox/LPT0", true, false),
        ("C:/doc.pdf", true, false),
        ("C:\\doc.pdf", true, false),
        ("C:", true, false),
        ("C:doc.pdf", true, false),
        ("Inbox/line\nbreak.pdf", true, true),
        (
            "Inbox/\u{5d7}\u{5e9}\u{5d1}\u{5d5}\u{5df}\u{202e}\u{5d7}\u{5e9}\u{5de}\u{5dc}.pdf",
            true,
            true,
        ),
        ("/absolute.pdf", false, false),
        ("\\absolute.pdf", false, false),
        ("//server/share/doc.pdf", false, false),
        ("\\\\server\\share\\doc.pdf", false, false),
        ("../outside.pdf", false, false),
        ("Receipts/../Inbox/doc.pdf", false, false),
        ("Receipts/./doc.pdf", false, false),
        ("Receipts//2026/doc.pdf", false, false),
        ("Receipts/2026/", false, false),
        (".ligpit/metadata/doc.json", false, false),
        ("Inbox/.ligpit/doc.json", false, false),
        ("Inbox/.LIGPIT/doc.json", false, false),
        ("Receipts\\..\\doc.pdf", false, false),
        ("Receipts/2026/bad\u{0}name.pdf", false, false),
        (".", false, false),
        ("..", false, false),
        ("", false, false),
    ];
    for (path, unix_ok, windows_ok) in cases {
        assert_eq!(
            metadata::is_valid_rel_path_for(path, PathSystem::Unix),
            unix_ok,
            "Unix rule for {path:?}"
        );
        assert_eq!(
            metadata::is_valid_rel_path_for(path, PathSystem::Windows),
            windows_ok,
            "Windows rule for {path:?}"
        );
        let current_ok = match PathSystem::current() {
            PathSystem::Unix => unix_ok,
            PathSystem::Windows => windows_ok,
        };
        assert_eq!(
            metadata::is_valid_rel_path(path),
            current_ok,
            "current rule for {path:?}"
        );
    }
}

#[test]
fn forged_metadata_with_unsafe_paths_is_not_read_or_indexed() {
    let temp = temp_dir("ligpit-security-forged");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let sha = "a".repeat(64);
    let path = metadata::metadata_path(&root, &sha);
    for bad in [
        "../outside.pdf",
        "Inbox/.ligpit/doc.json",
        "/absolute.pdf",
        "\\absolute.pdf",
        "Receipts/../Inbox/doc.pdf",
        "Receipts\\..\\doc.pdf",
        "Receipts/2026/bad\u{0}name.pdf",
    ] {
        let raw = serde_json::json!({
            "version": 1,
            "sha256": sha,
            "last_known_rel_path": bad,
            "store": null,
            "item": null,
            "date": null,
            "due_date": null,
            "reminder_note": null,
            "state": "none",
            "snoozed_until": null
        });
        write_file(&path, serde_json::to_vec(&raw).expect("json").as_slice());
        assert!(
            metadata::read_metadata(&root, &sha).is_err(),
            "{bad:?} must be refused"
        );
        let scan = vault::scan_vault(&root).expect("scan");
        assert!(
            scan.placeholders.iter().all(|file| file.sha256 != sha),
            "{bad:?} must not become a placeholder"
        );
    }
}

#[cfg(unix)]
#[test]
fn real_mac_file_names_are_listed_opened_filed_and_undone() {
    let temp = temp_dir("ligpit-security-real-names");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let names = [
        ("Inbox/Bill 12:05.pdf", "COLONTOKEN11"),
        ("Inbox/CON.pdf", "CONTOKEN22"),
        ("Inbox/note .pdf", "NOTETOKEN33"),
        ("Inbox/ends with dot.", "DOTTOKEN44"),
        ("Inbox/ends with space ", "SPACETOKEN55"),
        (
            "Inbox/\u{5d7}\u{5e9}\u{5d1}\u{5d5}\u{5df}\u{202e}\u{5d7}\u{5e9}\u{5de}\u{5dc}.pdf",
            "HEBREWTOKEN66",
        ),
        ("Inbox/two\nlines.pdf", "LINETOKEN77"),
    ];
    for (rel, token) in names {
        write_file(&vault_root.join(rel), &text_only_pdf(token));
    }
    let state = AppState::new(&app_data, Arc::new(UnavailableEngine));
    state
        .vault_choose(&vault_root)
        .expect("choose existing vault");
    assert!(
        state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "reading should finish for the test files"
    );
    let scan = vault::scan_vault(&vault_root).expect("scan");
    assert!(
        scan.issues.is_empty(),
        "no real file name should be skipped: {:?}",
        scan.issues
    );
    let inbox = state.list_inbox().expect("inbox");
    let listed_paths: Vec<&str> = inbox.iter().map(|file| file.path.as_str()).collect();
    for (rel, token) in names {
        let file = inbox
            .iter()
            .find(|file| file.path == rel)
            .unwrap_or_else(|| panic!("missing {rel:?} from {listed_paths:?}"));
        let shown_name = paths::display_safe(rel.rsplit('/').next().expect("name"));
        assert_eq!(file.filename, shown_name);
        assert_eq!(
            paths::display_safe(&file.filename),
            file.filename,
            "shown name should already be safe"
        );
        let opened = state.get_file(file.id).expect("open file row");
        assert_eq!(opened.path, rel);
        let suggestion = state.suggest_file(file.id).expect("suggest");
        assert_eq!(
            paths::display_safe(&suggestion.filename),
            suggestion.filename
        );
        if rel.ends_with(".pdf") {
            assert_eq!(state.get_page_count(file.id).expect("page count"), 1);
            let image = state.get_page_image(file.id, 0, 64).expect("page image");
            assert!(image.width > 0 && image.height > 0);
            let text = state.get_preview_text(file.id).expect("preview");
            assert_eq!(text.state, OcrState::Done);
            assert!(
                text.text.contains(token),
                "expected {token} in {:?}",
                text.text
            );
            let hits = state.search(token).expect("search");
            assert_eq!(hits.len(), 1, "search for {token}");
            assert_eq!(hits[0].path, rel, "search keeps the real path");
            assert_eq!(paths::display_safe(&hits[0].filename), hits[0].filename);
        } else {
            assert_eq!(
                state.get_preview_text(file.id).expect("preview").state,
                OcrState::Unsupported
            );
        }
        let bytes = read_file(&vault_root.join(rel));
        let filed = state
            .file_file(
                file.id,
                FileEdits {
                    shelf: Some("Receipts".to_string()),
                    date: Some("2026-03-14".to_string()),
                    ..FileEdits::default()
                },
            )
            .expect("file");
        assert!(filed.file.path.starts_with("Receipts/2026/"));
        assert!(
            metadata::is_valid_rel_path_for(&filed.file.path, PathSystem::Windows),
            "filed name should be safe on Windows too: {:?}",
            filed.file.path
        );
        assert_eq!(
            paths::display_safe(&filed.file.filename),
            filed.file.filename
        );
        assert_eq!(read_file(&vault_root.join(&filed.file.path)), bytes);
        let undone = state.undo_filing(file.id).expect("undo");
        assert_eq!(undone.file.shelf, None);
        assert!(undone.file.path.starts_with("Inbox/"));
        assert_eq!(read_file(&vault_root.join(&undone.file.path)), bytes);
    }
}

#[cfg(unix)]
#[test]
fn skipped_names_are_reported_as_issues() {
    let temp = temp_dir("ligpit-security-skipped-name");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let rel = "Inbox/bad\\..\\name.pdf";
    write_file(&root.join("Inbox").join("bad\\..\\name.pdf"), b"x");
    let scan = vault::scan_vault(&root).expect("scan");
    assert!(
        scan.issues.iter().any(|issue| {
            issue.kind == vault::IssueKind::UnsupportedEntry
                && issue.rel_path.as_deref() == Some(rel)
        }),
        "expected an unsupported-entry issue: {:?}",
        scan.issues
    );
    assert!(scan.files.iter().all(|file| file.rel_path != rel));
    assert!(!scan.complete);
}

#[test]
fn dates_must_be_plain_four_digit_calendar_dates() {
    assert!(metadata::is_valid_date("2026-03-14"));
    assert!(metadata::is_valid_date("2024-02-29"));
    for bad in [
        "+10000-01-01",
        "-0001-01-01",
        "10000-01-01",
        "2026-3-4",
        "2026-02-30",
        "2026-03-14T00:00",
        "",
    ] {
        assert!(!metadata::is_valid_date(bad), "{bad:?} should be rejected");
    }
}

#[test]
fn file_file_refuses_an_out_of_range_year_and_leaves_the_paper_in_inbox() {
    let temp = temp_dir("ligpit-security-date");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, Arc::new(UnavailableEngine));
    state.vault_choose(&vault_root).expect("choose vault");
    let source = temp.path().join("photo.png");
    write_file(&source, &synthetic_png(7));
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    let before = imported[0].path.clone().expect("path");
    let result = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("+10000-01-01".to_string()),
                ..FileEdits::default()
            },
        )
        .expect_err("year out of range must be refused");
    assert_eq!(result.code, "invalidDate");
    let file = state.get_file(id).expect("file");
    assert_eq!(file.path, before);
    assert!(!vault_root.join("Receipts").join("10000").exists());
}

#[test]
fn page_commands_reject_a_pdf_larger_than_the_input_limit() {
    let temp = temp_dir("ligpit-security-pdf-size");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, Arc::new(UnavailableEngine));
    state.vault_choose(&vault_root).expect("choose vault");
    let rel = "Inbox/huge.pdf";
    let path = vault_root.join("Inbox").join("huge.pdf");
    let file = fs::File::create(&path).expect("create huge file");
    file.set_len(ligpit_lib::ocr::MAX_INPUT_BYTES + 1)
        .expect("sparse size");
    drop(file);
    let sha = "b".repeat(64);
    let other_db = Db::open(&app_data).expect("second db");
    let id = other_db
        .insert_file_row(&file_row(rel, "pdf", &sha))
        .expect("insert row");
    drop(other_db);

    let image = state
        .get_page_image(id, 0, 64)
        .expect_err("oversized pdf image");
    assert_eq!(image.code, "tooLarge");
    let count = state.get_page_count(id).expect_err("oversized pdf count");
    assert_eq!(count.code, "tooLarge");
}

#[test]
fn vault_choose_rejects_a_path_with_a_nul_byte() {
    let temp = temp_dir("ligpit-security-nul");
    let app_data = temp.path().join("app-data");
    let state = AppState::new(&app_data, Arc::new(UnavailableEngine));
    let bad = format!("{}/Vault\0ignored", temp.path().display());
    let error = state
        .vault_choose(bad)
        .expect_err("NUL path must be refused");
    assert_eq!(error.code, "invalidPath");
    assert!(!temp.path().join("Vault").exists());
    assert_eq!(state.vault_status().state, VaultState::NoVault);
}

#[test]
fn rename_keeps_hostile_names_inside_the_drawer() {
    let temp = temp_dir("ligpit-security-rename");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, Arc::new(UnavailableEngine));
    state.vault_choose(&vault_root).expect("choose vault");
    let source = temp.path().join("photo.png");
    write_file(&source, &synthetic_png(9));
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    let filed = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                filename: Some("paper.png".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file");
    assert_eq!(filed.file.path, "Receipts/2026/paper.png");

    let renamed = state.rename_file(id, "../../outside").expect("rename");
    assert_eq!(renamed.file.path, "Receipts/2026/outside.png");
    let reserved = state.rename_file(id, "CON").expect("reserved rename");
    assert_eq!(reserved.file.path, "Receipts/2026/_CON.png");
    let bidi = state
        .rename_file(id, "receipt\u{202e}fdp")
        .expect("bidi rename");
    assert_eq!(bidi.file.path, "Receipts/2026/receiptfdp.png");
    assert!(!temp.path().join("outside.png").exists());
}

#[cfg(unix)]
#[test]
fn private_app_data_index_settings_and_vault_records_are_owner_only() {
    let temp = temp_dir("ligpit-security-perms");
    let app_data = temp.path().join("app-data");
    let db = Db::open(&app_data).expect("open db");
    db.insert_file_row(&file_row("Inbox/one.png", "png", &"d".repeat(64)))
        .expect("insert row");
    let dir_mode = fs::metadata(&app_data)
        .expect("dir meta")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(dir_mode, 0o700, "app data folder must be owner-only");
    for entry in fs::read_dir(&app_data).expect("app data entries") {
        let entry = entry.expect("entry");
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("index.sqlite3") {
            let mode = entry
                .metadata()
                .expect("index file meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "{name} must be owner read/write only");
        }
    }
    drop(db);

    let settings_data = temp.path().join("settings-data");
    settings::write_settings(
        &settings_data,
        &Settings {
            vault_path: Some(temp.path().join("Vault")),
            mute: false,
            ..Default::default()
        },
    )
    .expect("settings");
    assert_eq!(
        fs::metadata(&settings_data)
            .expect("settings dir")
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(settings::settings_path(&settings_data))
            .expect("settings file")
            .permissions()
            .mode()
            & 0o777,
        0o600
    );

    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let sha = "c".repeat(64);
    metadata::write_metadata(&root, &Metadata::new(&sha, "Receipts/2026/doc.pdf"))
        .expect("metadata");
    metadata::write_ocr_record(
        &root,
        &sha,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: "synthetic text".to_string(),
        },
    )
    .expect("ocr");
    assert_eq!(
        fs::metadata(metadata::metadata_path(&root, &sha))
            .expect("metadata file")
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert_eq!(
        fs::metadata(metadata::ocr_path(&root, &sha))
            .expect("ocr file")
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
}

#[cfg(all(unix, debug_assertions))]
#[test]
fn chmod_failures_do_not_block_opening_saving_or_staging() {
    let temp = temp_dir("ligpit-security-chmod-fail");
    let app_data = temp.path().join("app-data");
    let settings_data = temp.path().join("settings-data");
    fsops_testing::set_fail_private_permissions(true);
    let db = Db::open(&app_data).expect("index opens when chmod fails");
    db.insert_file_row(&file_row("Inbox/one.png", "png", &"e".repeat(64)))
        .expect("insert row");
    drop(db);
    settings::write_settings(
        &settings_data,
        &Settings {
            vault_path: Some(temp.path().join("Vault")),
            mute: false,
            ..Default::default()
        },
    )
    .expect("settings save when chmod fails");
    let stage = temp.path().join("new-stage").join("index.sqlite3");
    let staged = Db::open_at(&stage).expect("staged index opens when chmod fails");
    drop(staged);
    fsops_testing::set_fail_private_permissions(false);
}

#[cfg(unix)]
#[test]
fn open_at_leaves_an_existing_parent_folder_permissions_alone() {
    let temp = temp_dir("ligpit-security-open-at");
    let parent = temp.path().join("shared-parent");
    fs::create_dir(&parent).expect("parent");
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).expect("parent mode");
    let db = Db::open_at(parent.join("index.sqlite3")).expect("open at");
    drop(db);
    let mode = fs::metadata(&parent)
        .expect("parent metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(
        mode, 0o755,
        "open_at must not change an existing parent folder"
    );
}

#[test]
fn workflows_are_read_only_and_pin_every_action() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root");
    for name in ["ci.yml", "licenses.yml"] {
        let text = fs::read_to_string(repo.join(".github/workflows").join(name))
            .expect("workflow should be readable");
        assert!(
            text.contains("permissions:\n  contents: read"),
            "{name} should declare read-only permissions"
        );
        assert!(
            !text.contains("write-all")
                && !text.contains("contents: write")
                && !text.contains("pull_request_target"),
            "{name} should not grant write access or use pull_request_target"
        );
        let mut checkouts = 0;
        for line in text.lines() {
            let trimmed = line.trim_start().trim_start_matches("- ");
            if let Some(value) = trimmed.strip_prefix("uses:") {
                let value = value.split('#').next().unwrap_or_default().trim();
                let (_, pin) = value
                    .rsplit_once('@')
                    .unwrap_or_else(|| panic!("{name}: action without a pin: {value}"));
                assert_eq!(
                    pin.len(),
                    40,
                    "{name}: action should be pinned to a full commit SHA: {value}"
                );
                assert!(
                    pin.bytes().all(|byte| byte.is_ascii_hexdigit()),
                    "{name}: action pin should be hexadecimal: {value}"
                );
                if value.starts_with("actions/checkout@") {
                    checkouts += 1;
                }
            }
        }
        assert!(checkouts > 0, "{name} should run checkout");
        assert!(
            text.matches("persist-credentials: false").count() >= checkouts,
            "{name} should not persist checkout credentials"
        );
    }
}

#[test]
fn advisories_are_checked_on_push_and_weekly_with_a_reviewed_exception() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root");
    let workflow = fs::read_to_string(repo.join(".github/workflows/licenses.yml"))
        .expect("licenses workflow should be readable");
    assert!(
        workflow.contains("schedule:"),
        "licenses workflow should have a weekly schedule"
    );
    let cron = workflow
        .lines()
        .find_map(|line| line.trim().strip_prefix("- cron:"))
        .expect("schedule should have a cron line")
        .trim()
        .trim_matches(['\'', '"']);
    let fields: Vec<&str> = cron.split_whitespace().collect();
    assert_eq!(fields.len(), 5, "cron should have five fields: {cron}");
    assert_ne!(fields[4], "*", "the schedule should be weekly, not daily");
    assert!(
        workflow.contains("\npush:\n") || workflow.contains("\n  push:\n"),
        "licenses workflow should run on push"
    );
    // A pattern for every branch leaves out only tags, whose commit was checked on its branch.
    let every_branch = "    branches:\n      - \"**\"\n";
    assert!(
        !workflow.replacen(every_branch, "", 1).contains("branches"),
        "advisory checks should run on every push, not only selected branches"
    );
    assert!(
        workflow.contains("check advisories"),
        "cargo deny should check advisories"
    );
    assert!(workflow.contains("permissions:\n  contents: read"));
    let deny = fs::read_to_string(repo.join("deny.toml")).expect("deny.toml should be readable");
    assert!(
        deny.contains("[advisories]"),
        "deny.toml should configure advisories"
    );
    let advisory_line = deny
        .lines()
        .find(|line| line.contains("RUSTSEC-2026-0543"))
        .expect("the unmaintained chrono advisory should be recorded");
    assert!(
        advisory_line.contains("reason") && deny.contains("2027-06-23"),
        "an ignored advisory needs a reason and the date to look again: {advisory_line}"
    );
}

#[test]
fn unused_direct_dependencies_are_removed_and_test_only_ones_are_dev_dependencies() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root");
    let cargo = fs::read_to_string(repo.join("src-tauri/Cargo.toml")).expect("Cargo.toml");
    let deps_section = cargo
        .split("\n[dependencies]\n")
        .nth(1)
        .expect("dependencies section")
        .split("\n[dev-dependencies]\n")
        .next()
        .expect("end of dependencies section")
        .split("\n[target.")
        .next()
        .expect("end of dependencies section");
    for name in ["axum", "tokio", "qrcode", "tracing", "walkdir"] {
        assert!(
            !deps_section
                .lines()
                .any(|line| line.starts_with(&format!("{name} "))
                    || line.starts_with(&format!("{name}="))),
            "{name} is not used by the app and should not be a direct dependency"
        );
    }
    assert!(
        !deps_section
            .lines()
            .any(|line| line.starts_with("tempfile ")),
        "tempfile is only used by tests and belongs in dev-dependencies"
    );
    assert!(
        cargo.contains("\n[dev-dependencies]\ntempfile ="),
        "tempfile should remain available to tests as a dev-dependency"
    );
    let package = fs::read_to_string(repo.join("package.json")).expect("package.json");
    for name in [
        "@tauri-apps/plugin-autostart",
        "@tauri-apps/plugin-notification",
        "@tauri-apps/plugin-opener",
    ] {
        assert!(
            !package.contains(name),
            "{name} has no JavaScript caller in the app"
        );
    }
}
