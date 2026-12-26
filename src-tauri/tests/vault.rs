mod common;

use common::{entry_names, make_dir_link, make_file_symlink, read_file, temp_dir, write_file};
use ligpit_lib::fsops::{self, FsError};
use ligpit_lib::metadata::{
    self, Metadata, OcrRecord, PathSystem, MAX_METADATA_BYTES, MAX_OCR_BYTES,
};
use ligpit_lib::paths;
use ligpit_lib::settings;
use ligpit_lib::vault::{self, UnsafePathKind, VaultError};
use std::fs;
use std::path::Path;

fn sha(byte: char) -> String {
    std::iter::repeat_n(byte, 64).collect()
}

fn valid_metadata(hash: &str, rel_path: &str) -> Metadata {
    Metadata {
        version: 1,
        sha256: hash.to_string(),
        last_known_rel_path: rel_path.to_string(),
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
    }
}

fn link_ok(result: std::io::Result<()>) -> bool {
    result.is_ok()
}

#[test]
fn create_vault_builds_decided_layout_without_touching_existing_files() {
    let temp = temp_dir("ligpit-vault-layout");
    let root = temp.path().join("Ligpit Vault");
    fs::create_dir_all(root.join("Receipts").join("2025")).expect("fixture dir");
    write_file(&root.join("notes.txt"), b"unrelated notes");
    write_file(
        &root.join("Receipts").join("2025").join("existing.pdf"),
        b"existing receipt",
    );

    let layout = vault::create_vault(&root).expect("vault creation should succeed");

    assert_eq!(layout.root, root);
    assert_eq!(layout.inbox, root.join("Inbox"));
    assert_eq!(layout.ligpit, root.join(".ligpit"));
    assert_eq!(
        layout.shelves,
        paths::shelves()
            .into_iter()
            .map(|shelf| paths::shelf_dir(&root, shelf))
            .collect::<Vec<_>>()
    );

    let root_names = entry_names(&root);
    for expected in [
        ".ligpit",
        "Bills",
        "IDs",
        "Important",
        "Inbox",
        "Medical",
        "Receipts",
        "Warranties",
    ] {
        assert!(
            root_names.iter().any(|name| name == expected),
            "missing {expected} in {root_names:?}"
        );
    }
    assert!(root.join(".ligpit").is_dir());
    assert!(root.join(".ligpit").join("metadata").is_dir());
    assert!(root.join(".ligpit").join("ocr").is_dir());
    for shelf in paths::shelves() {
        assert!(paths::shelf_dir(&root, shelf).is_dir());
    }
    assert_eq!(read_file(&root.join("notes.txt")), b"unrelated notes");
    assert_eq!(
        read_file(&root.join("Receipts").join("2025").join("existing.pdf")),
        b"existing receipt"
    );
    assert_eq!(
        root_names.len(),
        9,
        "no extra entries created: {root_names:?}"
    );
}

#[cfg(windows)]
#[test]
fn create_vault_hides_only_the_ligpit_folder_on_windows() {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;

    let temp = temp_dir("ligpit-vault-hidden-create");
    let root = temp.path().join("Vault");
    fs::create_dir_all(root.join("QR Codes")).expect("QR Codes folder");
    vault::create_vault(&root).expect("vault");
    let hidden = |path: &Path| {
        fs::symlink_metadata(path)
            .expect("metadata")
            .file_attributes()
            & FILE_ATTRIBUTE_HIDDEN
            != 0
    };

    assert!(hidden(&root.join(".ligpit")), ".ligpit should be hidden");
    assert!(!hidden(&root), "the chosen folder stays visible");
    assert!(!hidden(&root.join("Inbox")), "Inbox stays visible");
    assert!(!hidden(&root.join("QR Codes")), "QR Codes stays visible");
    for shelf in paths::shelves() {
        assert!(
            !hidden(&paths::shelf_dir(&root, shelf)),
            "{}",
            shelf.folder_name()
        );
    }
    assert!(!hidden(&root.join(".ligpit").join("metadata")));
    assert!(!hidden(&root.join(".ligpit").join("ocr")));
    let child = root.join(".ligpit").join("metadata").join("sample.json");
    write_file(&child, b"{}\n");
    assert!(!hidden(&child), "files inside .ligpit stay visible");
}

#[test]
fn create_vault_refuses_structural_links_and_files_with_typed_errors() {
    let temp = temp_dir("ligpit-vault-unsafe");

    // Inbox is a regular file.
    let root_file = temp.path().join("inbox-file");
    fs::create_dir_all(&root_file).expect("root");
    write_file(&root_file.join("Inbox"), b"not a folder");
    let err = vault::create_vault(&root_file).expect_err("Inbox file must be refused");
    assert!(
        matches!(
            err,
            VaultError::UnsafePath {
                kind: UnsafePathKind::NotDirectory,
                ..
            }
        ),
        "unexpected {err:?}"
    );
    assert_eq!(read_file(&root_file.join("Inbox")), b"not a folder");
    assert!(!root_file.join(".ligpit").exists());

    // A shelf is a link to somewhere else.
    let root_link = temp.path().join("shelf-link");
    fs::create_dir_all(&root_link).expect("root");
    let outside = temp.path().join("outside");
    fs::create_dir_all(&outside).expect("outside");
    write_file(&outside.join("precious.txt"), b"outside bytes");
    if link_ok(make_dir_link(&outside, &root_link.join("Receipts"))) {
        let err = vault::create_vault(&root_link).expect_err("linked shelf must be refused");
        assert!(
            matches!(
                err,
                VaultError::UnsafePath {
                    kind: UnsafePathKind::Link,
                    ..
                }
            ),
            "unexpected {err:?}"
        );
        assert_eq!(read_file(&outside.join("precious.txt")), b"outside bytes");
        assert_eq!(entry_names(&outside), vec!["precious.txt"]);
        assert!(!root_link.join("Inbox").exists());
    } else {
        eprintln!("skipping linked shelf assertion: directory links unavailable");
    }

    // .ligpit is a file.
    let root_meta = temp.path().join("ligpit-file");
    fs::create_dir_all(&root_meta).expect("root");
    write_file(&root_meta.join(".ligpit"), b"not our hidden folder");
    let err = vault::create_vault(&root_meta).expect_err(".ligpit file must be refused");
    assert!(
        matches!(
            err,
            VaultError::UnsafePath {
                kind: UnsafePathKind::NotDirectory,
                ..
            }
        ),
        "unexpected {err:?}"
    );
    assert_eq!(
        read_file(&root_meta.join(".ligpit")),
        b"not our hidden folder"
    );
}

#[test]
fn create_vault_case_only_collision_never_rewrites_the_existing_entry() {
    let temp = temp_dir("ligpit-vault-case");
    let root = temp.path().join("Vault");
    fs::create_dir_all(&root).expect("root");
    write_file(&root.join("receipts"), b"lower case file");
    let case_insensitive = fs::symlink_metadata(root.join("Receipts")).is_ok();

    let result = vault::create_vault(&root);
    assert_eq!(read_file(&root.join("receipts")), b"lower case file");
    if case_insensitive {
        let err = result.expect_err("case-only collision with a file must be refused");
        assert!(
            matches!(
                err,
                VaultError::UnsafePath {
                    kind: UnsafePathKind::NotDirectory,
                    ..
                }
            ),
            "unexpected {err:?}"
        );
    } else {
        result.expect("distinct lowercase file is left alone on a case-sensitive filesystem");
        assert!(root.join("Receipts").is_dir());
    }
}

#[test]
fn inner_links_are_skipped_and_reported_while_other_files_index() {
    let temp = temp_dir("ligpit-vault-scan-link");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    write_file(
        &root.join("Receipts").join("2025").join("inside.pdf"),
        b"inside document",
    );
    let outside = temp.path().join("outside");
    fs::create_dir_all(&outside).expect("outside");
    write_file(&outside.join("doc.pdf"), b"outside document");
    if link_ok(make_dir_link(&outside, &root.join("Receipts").join("2026"))) {
        let scan = vault::scan_vault(&root).expect("inner link must not fail the scan");
        assert!(!scan.complete);
        assert!(scan
            .issues
            .iter()
            .any(|issue| issue.kind == vault::IssueKind::SkippedLink
                && issue.rel_path.as_deref() == Some("Receipts/2026")));
        let paths: Vec<&str> = scan
            .files
            .iter()
            .map(|file| file.rel_path.as_str())
            .collect();
        assert_eq!(paths, vec!["Receipts/2025/inside.pdf"]);
        assert_eq!(read_file(&outside.join("doc.pdf")), b"outside document");

        vault::create_vault(&root).expect("create_vault must skip an existing inner link");

        let src = temp.path().join("source").join("new.pdf");
        write_file(&src, b"new document");
        let err = fsops::copy_into_dir(&src, &root.join("Receipts").join("2026"), "new.pdf")
            .expect_err("filing into a linked year folder must stay refused");
        assert!(
            matches!(err, FsError::DestinationLink { .. }),
            "unexpected {err:?}"
        );
        assert_eq!(read_file(&outside.join("doc.pdf")), b"outside document");
    } else {
        eprintln!("skipping linked year scan assertion: directory links unavailable");
    }
}

#[test]
fn an_empty_year_folder_behind_a_linked_drawer_is_never_removed() {
    let temp = temp_dir("ligpit-linked-drawer-year");
    let root = temp.path().join("Vault");
    let outside = temp.path().join("outside");
    fs::create_dir_all(&root).expect("vault folder");
    fs::create_dir_all(outside.join("2026")).expect("outside year");
    write_file(&outside.join("2026").join(".DS_Store"), b"x");
    make_dir_link(&outside, &root.join("Receipts")).expect("linked drawer");

    assert!(!vault::remove_created_year_dir_if_empty(
        &root,
        "Receipts/2026"
    ));

    assert!(outside.join("2026").join(".DS_Store").is_file());
}

#[test]
fn a_file_shaped_year_entry_is_skipped_and_reported() {
    let temp = temp_dir("ligpit-vault-year-file");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    write_file(&root.join("Receipts").join("2027"), b"not a folder");
    write_file(
        &root.join("Receipts").join("2025").join("ok.pdf"),
        b"ok document",
    );

    let scan = vault::scan_vault(&root).expect("scan");
    assert!(!scan.complete);
    assert!(scan.issues.iter().any(|issue| {
        issue.kind == vault::IssueKind::UnsupportedEntry
            && issue.rel_path.as_deref() == Some("Receipts/2027")
    }));
    let paths: Vec<&str> = scan
        .files
        .iter()
        .map(|file| file.rel_path.as_str())
        .collect();
    assert_eq!(paths, vec!["Receipts/2025/ok.pdf"]);
    assert_eq!(
        read_file(&root.join("Receipts").join("2027")),
        b"not a folder"
    );
}

#[test]
fn metadata_roundtrip_json_fields_and_atomic_replacement() {
    let temp = temp_dir("ligpit-metadata");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let hash = sha('a');
    let meta = valid_metadata(&hash, "Receipts/2026/2026-03-14_acme.pdf");

    metadata::write_metadata(&root, &meta).expect("metadata should write");
    let read = metadata::read_metadata(&root, &hash)
        .expect("metadata should read")
        .expect("metadata should exist");
    assert_eq!(read, meta);

    let path = root
        .join(".ligpit")
        .join("metadata")
        .join(format!("{hash}.json"));
    let raw: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).expect("json should exist")).expect("valid json");
    let object = raw.as_object().expect("metadata object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "date",
            "due_date",
            "item",
            "last_known_rel_path",
            "reminder_note",
            "sha256",
            "snoozed_until",
            "state",
            "store",
            "version"
        ]
    );
    assert_eq!(object["store"], "Acme Hardware");
    assert_eq!(object["due_date"], "2026-04-01");
    assert_eq!(object["state"], "pending");

    let mut updated = meta.clone();
    updated.store = Some("Updated Store".to_string());
    updated.state = "snoozed".to_string();
    updated.snoozed_until = Some("2026-03-20".to_string());
    metadata::write_metadata(&root, &updated).expect("replacing our own record is allowed");
    assert_eq!(
        metadata::read_metadata(&root, &hash)
            .expect("read")
            .expect("exists"),
        updated
    );
    assert_eq!(
        entry_names(&root.join(".ligpit").join("metadata")),
        vec![format!("{hash}.json")],
        "no temporary files should be left behind"
    );
}

#[test]
fn metadata_rejects_invalid_hashes_paths_dates_states_and_sizes() {
    let temp = temp_dir("ligpit-metadata-invalid");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let good_hash = sha('b');
    let good = valid_metadata(&good_hash, "Receipts/2026/doc.pdf");
    metadata::write_metadata(&root, &good).expect("good metadata");
    let path = metadata::metadata_path(&root, &good_hash);
    let original = read_file(&path);

    let mut bad_hash = good.clone();
    bad_hash.sha256 = "not-a-hash".to_string();
    assert!(metadata::write_metadata(&root, &bad_hash).is_err());
    assert_eq!(read_file(&path), original);

    assert!(metadata::is_valid_sha256(&good_hash));
    assert!(!metadata::is_valid_sha256(&good_hash.to_ascii_uppercase()));
    let mut upper_hash = good.clone();
    upper_hash.sha256 = good_hash.to_ascii_uppercase();
    assert!(metadata::write_metadata(&root, &upper_hash).is_err());
    assert_eq!(read_file(&path), original);

    let path_cases = [
        ("Inbox/photo.png", true, true),
        ("Inbox/Bill?.pdf", true, true),
        ("Inbox/a:b.pdf", true, false),
        ("Inbox/Bill 12:05.pdf", true, false),
        ("Inbox/notes .pdf", true, true),
        ("Inbox/note .pdf", true, true),
        ("Inbox/trailing.", true, false),
        ("Inbox/trailing ", true, false),
        ("Inbox/CON.pdf", true, false),
        ("Inbox/COM\u{b9}.pdf", true, false),
        ("Inbox/NUL.txt", true, false),
        ("Inbox/CONIN$.pdf", true, false),
        ("Inbox/.. /outside.pdf", true, false),
        ("Receipts/2026/.. /.. /.. /outside.pdf", true, false),
        ("Inbox/.ligpit./metadata/doc.json", true, false),
        ("C:/doc.pdf", true, false),
        ("C:\\doc.pdf", true, false),
        ("C:", true, false),
        ("C:doc.pdf", true, false),
        ("Receipts/2026/angle<tag>|pipe*.pdf", true, true),
        ("Inbox/..hidden.pdf", true, true),
        ("Inbox/line\nbreak.pdf", true, true),
        (
            "Inbox/\u{5d7}\u{5e9}\u{5d1}\u{5d5}\u{5df}\u{202e}.pdf",
            true,
            true,
        ),
        ("", false, false),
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
    ];
    for (path_value, unix_ok, windows_ok) in path_cases {
        assert_eq!(
            metadata::is_valid_rel_path_for(path_value, PathSystem::Unix),
            unix_ok,
            "Unix path {path_value:?}"
        );
        assert_eq!(
            metadata::is_valid_rel_path_for(path_value, PathSystem::Windows),
            windows_ok,
            "Windows path {path_value:?}"
        );
        let current_ok = match PathSystem::current() {
            PathSystem::Unix => unix_ok,
            PathSystem::Windows => windows_ok,
        };
        let mut meta = good.clone();
        meta.last_known_rel_path = path_value.to_string();
        if current_ok {
            metadata::write_metadata(&root, &meta)
                .unwrap_or_else(|error| panic!("path {path_value:?} should be accepted: {error}"));
            let read = metadata::read_metadata(&root, &good_hash)
                .expect("read")
                .expect("exists");
            assert_eq!(read.last_known_rel_path, path_value);
            metadata::write_metadata(&root, &good).expect("restore good path");
        } else {
            assert!(
                metadata::write_metadata(&root, &meta).is_err(),
                "path {path_value:?} should be rejected"
            );
            assert_eq!(read_file(&path), original);
        }
    }
    assert!(metadata::same_rel_path(
        "Receipts/Caf\u{e9}.pdf",
        "Receipts/Cafe\u{301}.pdf"
    ));
    assert!(!metadata::same_rel_path("Receipts/a.pdf", "Receipts/b.pdf"));

    for field in ["date", "due_date", "snoozed_until"] {
        for value in ["2026-13-40", "2026-02-30", "tomorrow", "2026-3-4", ""] {
            let mut meta = good.clone();
            match field {
                "date" => meta.date = Some(value.to_string()),
                "due_date" => meta.due_date = Some(value.to_string()),
                _ => meta.snoozed_until = Some(value.to_string()),
            }
            assert!(
                metadata::write_metadata(&root, &meta).is_err(),
                "{field}={value:?} should be rejected"
            );
            assert_eq!(read_file(&path), original);
        }
    }

    for state in [
        "".to_string(),
        "a b".to_string(),
        "Done".to_string(),
        "PENDING".to_string(),
        "a".repeat(33),
    ] {
        let mut meta = good.clone();
        meta.state = state.clone();
        assert!(
            metadata::write_metadata(&root, &meta).is_err(),
            "state {state:?} should be rejected"
        );
        assert_eq!(read_file(&path), original);
    }

    let mut newer = good.clone();
    newer.version = 2;
    assert!(metadata::write_metadata(&root, &newer).is_err());
    assert_eq!(read_file(&path), original);

    let corrupt_hash = sha('c');
    let corrupt_path = metadata::metadata_path(&root, &corrupt_hash);
    write_file(&corrupt_path, b"{this is not json");
    let err = metadata::read_metadata(&root, &corrupt_hash).expect_err("corrupt json must report");
    assert!(
        matches!(err, metadata::MetadataError::Corrupt { .. }),
        "unexpected {err:?}"
    );
    assert_eq!(read_file(&corrupt_path), b"{this is not json");
    let mut corrupt_write = valid_metadata(&corrupt_hash, "Receipts/2026/doc.pdf");
    corrupt_write.store = Some("must not replace".to_string());
    assert!(metadata::write_metadata(&root, &corrupt_write).is_err());
    assert_eq!(read_file(&corrupt_path), b"{this is not json");

    let newer_hash = sha('d');
    let newer_path = metadata::metadata_path(&root, &newer_hash);
    let newer_json = serde_json::to_vec(&serde_json::json!({
        "version": 99,
        "sha256": newer_hash,
        "last_known_rel_path": "Receipts/2026/doc.pdf",
        "store": null,
        "item": null,
        "date": null,
        "due_date": null,
        "reminder_note": null,
        "state": "none",
        "snoozed_until": null
    }))
    .expect("json");
    write_file(&newer_path, &newer_json);
    let err = metadata::read_metadata(&root, &newer_hash).expect_err("newer version must report");
    assert!(
        matches!(err, metadata::MetadataError::UnsupportedVersion { .. }),
        "unexpected {err:?}"
    );
    let mut newer_write = valid_metadata(&newer_hash, "Receipts/2026/doc.pdf");
    newer_write.version = 1;
    assert!(metadata::write_metadata(&root, &newer_write).is_err());
    assert_eq!(read_file(&newer_path), newer_json);

    let mismatch_hash = sha('e');
    let mismatch_path = metadata::metadata_path(&root, &mismatch_hash);
    write_file(&mismatch_path, original.as_slice());
    assert!(metadata::read_metadata(&root, &mismatch_hash).is_err());
    assert_eq!(read_file(&mismatch_path), original);

    let big_hash = sha('f');
    let big_path = metadata::metadata_path(&root, &big_hash);
    let big = vec![b' '; (MAX_METADATA_BYTES as usize) + 1];
    write_file(&big_path, &big);
    let err = metadata::read_metadata(&root, &big_hash).expect_err("oversized metadata must fail");
    assert!(
        matches!(err, metadata::MetadataError::TooLarge { .. }),
        "unexpected {err:?}"
    );
    assert_eq!(read_file(&big_path), big);
}

#[test]
fn metadata_does_not_follow_links() {
    let temp = temp_dir("ligpit-metadata-link");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let outside = temp.path().join("outside.json");
    let hash = sha('9');
    let meta = valid_metadata(&hash, "Receipts/2026/doc.pdf");
    write_file(&outside, &serde_json::to_vec(&meta).expect("json"));
    let link_path = metadata::metadata_path(&root, &hash);
    if make_file_symlink(&outside, &link_path).is_ok() {
        let err = metadata::read_metadata(&root, &hash).expect_err("linked metadata must fail");
        assert!(
            matches!(err, metadata::MetadataError::Link { .. }),
            "unexpected {err:?}"
        );
        assert!(metadata::write_metadata(&root, &meta).is_err());
        assert!(fs::symlink_metadata(&outside).is_ok());
    } else {
        eprintln!("skipping metadata symlink assertion: symlinks unavailable");
    }
}

#[test]
fn metadata_does_not_follow_folder_links() {
    let temp = temp_dir("ligpit-metadata-folder-link");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let outside = temp.path().join("outside-metadata");
    fs::create_dir_all(&outside).expect("outside folder");
    let metadata_dir = root.join(".ligpit").join("metadata");
    if fs::symlink_metadata(&metadata_dir).is_ok() {
        fs::remove_dir(&metadata_dir).expect("empty metadata folder");
    }
    if make_dir_link(&outside, &metadata_dir).is_err() {
        eprintln!("skipping metadata folder link assertion: links unavailable");
        return;
    }
    let hash = sha('7');
    let meta = valid_metadata(&hash, "Receipts/2026/doc.pdf");
    let err = metadata::write_metadata(&root, &meta).expect_err("linked folder must refuse writes");
    assert!(
        matches!(err, metadata::MetadataError::Link { .. }),
        "unexpected {err:?}"
    );
    assert_eq!(entry_names(&outside), Vec::<String>::new());
    write_file(
        &outside.join(format!("{hash}.json")),
        &serde_json::to_vec(&meta).expect("json"),
    );
    let err = metadata::read_metadata(&root, &hash).expect_err("linked folder must refuse reads");
    assert!(
        matches!(err, metadata::MetadataError::Link { .. }),
        "unexpected {err:?}"
    );
}

#[test]
fn metadata_migration_does_not_replace_filed_details() {
    let temp = temp_dir("ligpit-migrate-keeps-existing-details");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let old_hash = sha('6');
    let new_hash = sha('7');
    let old = valid_metadata(&old_hash, "Inbox/old.pdf");
    metadata::write_metadata(&root, &old).expect("old metadata");
    let mut newer = valid_metadata(&new_hash, "Receipts/2026/new.pdf");
    newer.store = Some("Typed here".to_string());
    newer.item = Some("Keep me".to_string());
    metadata::write_metadata(&root, &newer).expect("newer metadata");
    let err = metadata::migrate_metadata(&root, &old_hash, &new_hash, "Receipts/2026/new.pdf")
        .expect_err("migration must not replace typed details");
    assert!(
        matches!(err, metadata::MetadataError::AlreadyExists { .. }),
        "unexpected {err:?}"
    );
    assert_eq!(
        metadata::read_metadata(&root, &new_hash)
            .expect("read")
            .expect("exists"),
        newer
    );
}

#[test]
fn header_lines_from_a_newer_ligpit_are_not_shown_as_the_papers_words() {
    let temp = temp_dir("ligpit-newer-header");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let hash = sha('c');
    let path = metadata::ocr_path(&root, &hash);
    let read = |raw: &str| {
        write_file(&path, raw.as_bytes());
        metadata::read_ocr_record_with_rotation(&root, &hash)
            .expect("readable")
            .expect("present")
    };

    let (record, rotation) = read(
        "engine: vision\nstate: done\nrotation: 90\ncode-check: 1\nnext-one: a b\n\nBody text",
    );
    assert_eq!((record.text.as_str(), rotation), ("Body text", Some(90)));
    let (record, _) = read("engine: vision\r\nstate: done\r\ncode-check: 1\r\n\r\nBody text");
    assert_eq!(record.text, "Body text");

    // Words of the paper stay, also when they look like a header.
    let (record, _) = read("engine: vision\nstate: done\n\ntotal: 120\n\nThank you");
    assert_eq!(record.text, "total: 120\n\nThank you");
    let (record, _) = read("engine: vision\nstate: done\ntotal: 120\nThank you");
    assert_eq!(record.text, "total: 120\nThank you");
}

#[test]
fn ocr_record_rejects_unsupported_rotation() {
    let temp = temp_dir("ligpit-ocr-rotation");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let hash = sha('4');
    let record = OcrRecord {
        engine: Some("vision".to_string()),
        state: "done".to_string(),
        text: "Body text".to_string(),
    };
    let err = metadata::write_ocr_record_with_rotation(&root, &hash, &record, Some(45))
        .expect_err("unsupported rotation must not be written");
    assert!(
        matches!(err, metadata::MetadataError::InvalidField { .. }),
        "unexpected {err:?}"
    );
    assert!(!metadata::ocr_path(&root, &hash).exists());

    let bad_hash = sha('5');
    let bad_path = metadata::ocr_path(&root, &bad_hash);
    let raw = b"engine: vision\nstate: done\nrotation: 45\n\nBody text";
    write_file(&bad_path, raw);
    let err = metadata::read_ocr_record_with_rotation(&root, &bad_hash)
        .expect_err("unsupported rotation on disk must not be read");
    assert!(
        matches!(err, metadata::MetadataError::InvalidField { .. }),
        "unexpected {err:?}"
    );
    assert_eq!(read_file(&bad_path), raw);
}

#[test]
fn ocr_text_roundtrip_states_and_validation() {
    let temp = temp_dir("ligpit-ocr");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let hash = sha('1');

    metadata::write_ocr_text_with_engine(&root, &hash, "vision", "Total 42.10\nThank you")
        .expect("ocr write");
    assert_eq!(
        metadata::read_ocr_text(&root, &hash)
            .expect("read")
            .expect("exists"),
        "Total 42.10\nThank you"
    );
    let record = metadata::read_ocr_record(&root, &hash)
        .expect("read")
        .expect("exists");
    assert_eq!(
        record,
        OcrRecord {
            engine: Some("vision".to_string()),
            state: "done".to_string(),
            text: "Total 42.10\nThank you".to_string(),
        }
    );
    let raw = fs::read_to_string(root.join(".ligpit").join("ocr").join(format!("{hash}.txt")))
        .expect("ocr file");
    assert!(raw.starts_with("engine: vision\n"));

    metadata::write_ocr_state(&root, &hash, "needs_password", None, "").expect("needs_password");
    assert_eq!(
        metadata::read_ocr_record(&root, &hash)
            .expect("read")
            .expect("exists")
            .state,
        "needs_password"
    );
    assert_eq!(
        metadata::read_ocr_text(&root, &hash)
            .expect("read")
            .expect("exists"),
        ""
    );

    metadata::write_ocr_state(&root, &hash, "no_text", Some("windows"), "   ").expect("no_text");
    let no_text = metadata::read_ocr_record(&root, &hash)
        .expect("read")
        .expect("exists");
    assert_eq!(no_text.state, "no_text");
    assert_eq!(no_text.engine.as_deref(), Some("windows"));

    metadata::write_ocr_text_with_engine(&root, &hash, "needs_password", "Body text")
        .expect("engine id is not a state");
    let record = metadata::read_ocr_record(&root, &hash)
        .expect("read")
        .expect("exists");
    assert_eq!(record.engine.as_deref(), Some("needs_password"));
    assert_eq!(record.state, "done");
    assert_eq!(record.text, "Body text");

    assert!(metadata::write_ocr_state(&root, &hash, "mystery", None, "").is_err());
    assert!(metadata::write_ocr_text(&root, "bad", "text").is_err());

    let big_hash = sha('2');
    let big = vec![b'x'; (MAX_OCR_BYTES as usize) + 1];
    let big_path = metadata::ocr_path(&root, &big_hash);
    write_file(&big_path, &big);
    let err = metadata::read_ocr_record(&root, &big_hash).expect_err("oversized ocr must fail");
    assert!(
        matches!(err, metadata::MetadataError::TooLarge { .. }),
        "unexpected {err:?}"
    );
    assert_eq!(read_file(&big_path), big);

    let bad_hash = sha('3');
    let bad_path = metadata::ocr_path(&root, &bad_hash);
    write_file(&bad_path, b"engine: vision\nstate: nonsense\n");
    assert!(metadata::read_ocr_record(&root, &bad_hash).is_err());
    assert_eq!(read_file(&bad_path), b"engine: vision\nstate: nonsense\n");
}

#[test]
fn cloud_placeholder_attribute_decision_is_pure() {
    assert!(!fsops::is_cloud_placeholder_attributes(None, None));
    assert!(!fsops::is_cloud_placeholder_attributes(Some(0), Some(0)));
    assert!(!fsops::is_cloud_placeholder_attributes(
        Some(0x20),
        Some(0x1)
    ));
    assert!(fsops::is_cloud_placeholder_attributes(
        Some(fsops::WINDOWS_FILE_ATTRIBUTE_OFFLINE),
        None
    ));
    assert!(fsops::is_cloud_placeholder_attributes(
        Some(fsops::WINDOWS_FILE_ATTRIBUTE_RECALL_ON_OPEN),
        None
    ));
    assert!(fsops::is_cloud_placeholder_attributes(
        Some(fsops::WINDOWS_FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS),
        None
    ));
    assert!(fsops::is_cloud_placeholder_attributes(
        Some(fsops::WINDOWS_FILE_ATTRIBUTE_OFFLINE | 0x20),
        None
    ));
    assert!(fsops::is_cloud_placeholder_attributes(
        None,
        Some(fsops::MACOS_SF_DATALESS)
    ));
    assert!(fsops::is_cloud_placeholder_attributes(
        Some(0),
        Some(fsops::MACOS_SF_DATALESS | 0x1)
    ));
    assert!(fsops::is_cloud_placeholder_attributes(
        Some(fsops::WINDOWS_FILE_ATTRIBUTE_OFFLINE),
        Some(0)
    ));
    assert!(!fsops::is_cloud_placeholder_attributes(
        None,
        Some(fsops::MACOS_SF_DATALESS - 1)
    ));
}

#[test]
fn settings_text_size_is_100_in_old_and_damaged_files() {
    let temp = temp_dir("ligpit-settings-text-size");
    let app_data = temp.path().join("app-data");
    fs::create_dir_all(&app_data).expect("app data");
    let path = settings::settings_path(&app_data);
    let size = || {
        let read = settings::read_settings(&app_data).expect("settings still load");
        assert!(read.mute, "the other settings are kept");
        read.text_size.percent()
    };

    assert_eq!(
        settings::Settings::default().text_size.percent(),
        100,
        "a new file starts at 100%"
    );
    fs::write(&path, br#"{"vault_path":null,"mute":true}"#).expect("old settings");
    assert_eq!(size(), 100);
    for damaged in [
        r#""big""#, "-5", "0", "90", "1000", "150.5", "null", "[150]", "1e30",
    ] {
        let json = format!(r#"{{"mute":true,"text_size":{damaged}}}"#);
        fs::write(&path, json).expect("damaged value");
        assert_eq!(size(), 100, "{damaged}");
    }

    settings::set_text_size(&app_data, 150).expect("set text size");
    assert_eq!(size(), 150);
    settings::set_text_size(&app_data, 151).expect("an unknown step");
    assert_eq!(size(), 100);
}

#[test]
fn settings_mute_defaults_false_and_persists() {
    let temp = temp_dir("ligpit-settings");
    let app_data = temp.path().join("app-data");

    let defaults = settings::read_settings(&app_data).expect("defaults");
    assert!(!defaults.mute);
    assert_eq!(defaults.vault_path, None);

    let updated = settings::Settings {
        vault_path: Some(Path::new("/synthetic/vault").to_path_buf()),
        mute: true,
        ..Default::default()
    };
    settings::write_settings(&app_data, &updated).expect("settings write");
    let read = settings::read_settings(&app_data).expect("settings read");
    assert_eq!(read, updated);

    let muted = settings::set_mute(&app_data, false).expect("set mute");
    assert!(!muted.mute);
    assert_eq!(muted.vault_path, updated.vault_path);
    assert!(!settings::read_settings(&app_data).expect("read").mute);

    let path = settings::settings_path(&app_data);
    assert!(path.ends_with("settings.json"));
    assert_eq!(entry_names(&app_data), vec!["settings.json"]);

    fs::write(&path, b"{corrupt").expect("corrupt settings fixture");
    assert!(settings::read_settings(&app_data).is_err());
    assert!(settings::write_settings(&app_data, &updated).is_err());
    assert_eq!(read_file(&path), b"{corrupt");
}

#[test]
fn settings_remember_handled_ligpit_folders_without_changing_old_files() {
    let temp = temp_dir("ligpit-settings-hidden-folders");
    let app_data = temp.path().join("app-data");
    fs::create_dir_all(&app_data).expect("app data");
    let path = settings::settings_path(&app_data);

    fs::write(&path, br#"{"vault_path":null,"mute":true}"#).expect("old settings");
    let old = settings::read_settings(&app_data).expect("old settings still load");
    assert!(old.hidden_ligpit_folders.is_empty());

    let marked = settings::Settings {
        hidden_ligpit_folders: vec![Path::new("/synthetic/vault-a").to_path_buf()],
        ..Default::default()
    };
    settings::write_settings(&app_data, &marked).expect("settings write");
    let read = settings::read_settings(&app_data).expect("settings read");
    assert_eq!(read, marked);
    let text = String::from_utf8(read_file(&path)).expect("settings text");
    assert!(text.contains("hidden_ligpit_folders"));
}

#[test]
fn settings_with_no_handled_ligpit_folders_do_not_add_the_field() {
    let temp = temp_dir("ligpit-settings-hidden-folders-empty");
    let app_data = temp.path().join("app-data");
    settings::write_settings(&app_data, &settings::Settings::default()).expect("settings write");
    let text = String::from_utf8(read_file(&settings::settings_path(&app_data))).expect("text");
    assert!(!text.contains("hidden_ligpit_folders"));
}

#[test]
fn scan_ignores_partials_dotfiles_and_os_clutter() {
    let temp = temp_dir("ligpit-vault-ignore");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    write_file(&root.join("Inbox").join("visible.pdf"), b"visible inbox");
    write_file(&root.join("Inbox").join(".hidden.pdf"), b"hidden");
    write_file(&root.join("Inbox").join(".DS_Store"), b"clutter");
    write_file(&root.join("Inbox").join("desktop.ini"), b"clutter");
    write_file(&root.join("Inbox").join("Desktop.INI"), b"clutter");
    write_file(&root.join("Inbox").join("Thumbs.db"), b"clutter");
    write_file(
        &root
            .join("Inbox")
            .join(".visible.pdf.ligpit-partial-abcdef12"),
        b"partial",
    );
    write_file(
        &root.join("Inbox").join("visible.ligpit-partial-abcd"),
        b"partial",
    );
    write_file(&root.join("Inbox").join(".ligpit-tmp-1234"), b"temp");
    write_file(
        &root
            .join(".ligpit")
            .join("metadata")
            .join(".ligpit-tmp-deadbeef"),
        b"temp metadata",
    );
    write_file(
        &root.join(".ligpit").join("ocr").join(".DS_Store"),
        b"clutter",
    );
    write_file(
        &root.join("Receipts").join("2026").join("real.pdf"),
        b"real receipt",
    );
    write_file(
        &root.join("Receipts").join("2026").join(".DS_Store"),
        b"clutter",
    );
    write_file(
        &root.join("Receipts").join("2026").join("desktop.ini"),
        b"clutter",
    );

    let scan = vault::scan_vault(&root).expect("scan");
    let mut paths: Vec<&str> = scan
        .files
        .iter()
        .map(|file| file.rel_path.as_str())
        .collect();
    paths.sort_unstable();
    assert_eq!(paths, vec!["Inbox/visible.pdf", "Receipts/2026/real.pdf"]);
    assert!(scan.complete);
    assert!(scan.issues.is_empty());
}
