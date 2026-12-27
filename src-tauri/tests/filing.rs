mod common;

use common::{
    entry_names, make_dir_link, make_file_symlink, partial_names, read_file, synthetic_bytes,
    temp_dir, write_file,
};
#[cfg(debug_assertions)]
use ligpit_lib::fsops::testing::{self, FaultPoint, PublishStrategy};
use ligpit_lib::fsops::{self, FsError};
use ligpit_lib::paths::{self, ShelfKind};
use std::fs;
#[cfg(debug_assertions)]
use std::io::Write;
use std::path::{Path, PathBuf};
#[cfg(debug_assertions)]
use std::sync::{Arc, Barrier, Mutex};
use std::time::{Duration, SystemTime};

#[test]
fn sanitize_component_handles_windows_reserved_names() {
    assert_eq!(paths::sanitize_component("CON"), "_CON");
    assert_eq!(paths::sanitize_component("NUL.txt"), "_NUL.txt");
    assert_eq!(paths::sanitize_component("COM1"), "_COM1");
    assert_eq!(paths::sanitize_component("LPT9"), "_LPT9");
    assert_eq!(paths::sanitize_component("con"), "_con");
    assert_eq!(paths::sanitize_component("prn.pdf"), "_prn.pdf");
    assert_eq!(paths::sanitize_component("AUX"), "_AUX");
    assert_eq!(paths::sanitize_component("com9.log"), "_com9.log");
    assert_eq!(paths::sanitize_component("COM10.txt"), "COM10.txt");
    assert_eq!(paths::sanitize_component("LPT10.txt"), "LPT10.txt");
    assert_eq!(paths::sanitize_component("COM\u{b9}"), "_COM\u{b9}");
    assert_eq!(paths::sanitize_component("COM\u{b2}.txt"), "_COM\u{b2}.txt");
    assert_eq!(paths::sanitize_component("COM\u{b3}"), "_COM\u{b3}");
    assert_eq!(paths::sanitize_component("LPT\u{b9}"), "_LPT\u{b9}");
    assert_eq!(paths::sanitize_component("LPT\u{b2}.log"), "_LPT\u{b2}.log");
    assert_eq!(paths::sanitize_component("lpt\u{b3}"), "_lpt\u{b3}");
    assert_eq!(paths::sanitize_component("CONIN$"), "_CONIN$");
    assert_eq!(paths::sanitize_component("CONOUT$.txt"), "_CONOUT$.txt");
    assert_eq!(paths::sanitize_component("conin$"), "_conin$");
    assert_eq!(paths::sanitize_component("CONINX"), "CONINX");
    assert_eq!(paths::sanitize_component("COM0"), "_COM0");
    assert_eq!(paths::sanitize_component("lpt0.pdf"), "_lpt0.pdf");
}

#[test]
fn sanitize_component_removes_bidi_controls_and_keeps_rtl_text_and_emoji() {
    let bidi = [
        '\u{061c}', '\u{200e}', '\u{200f}', '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}',
        '\u{202e}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
    ];
    for ch in bidi {
        let input = format!("fdp{ch}exe.pdf");
        let sanitized = paths::sanitize_component(&input);
        assert_eq!(sanitized, "fdpexe.pdf", "control U+{:04X}", ch as u32);
        assert!(!sanitized.chars().any(|candidate| bidi.contains(&candidate)));
    }
    assert_eq!(
        paths::sanitize_component("exe\u{202e}fdp.exe"),
        "exefdp.exe"
    );
    assert_eq!(
        paths::sanitize_component("فاتورة ٢٠٢٦.pdf"),
        "فاتورة ٢٠٢٦.pdf"
    );
    assert_eq!(paths::sanitize_component("עברית.pdf"), "עברית.pdf");
    assert_eq!(
        paths::sanitize_component("😀 receipt.pdf"),
        "😀 receipt.pdf"
    );
}

#[test]
fn sanitize_component_strips_forbidden_characters_and_controls() {
    assert_eq!(paths::sanitize_component("a<>:\"/\\|?*b"), "a b");
    assert_eq!(paths::sanitize_component("a\u{0}b\nc\td"), "a b c d");
    assert_eq!(
        paths::sanitize_component("  acme   hardware  "),
        "acme hardware"
    );
    assert_eq!(
        paths::sanitize_component("invoice: #7 / copy"),
        "invoice #7 copy"
    );
}

#[test]
fn sanitize_component_trims_trailing_dots_and_spaces_and_rejects_dot_names() {
    assert_eq!(paths::sanitize_component("report.pdf. . "), "report.pdf");
    assert_eq!(paths::sanitize_component("name... "), "name");
    assert_eq!(paths::sanitize_component(".hidden"), "hidden");
    assert_eq!(paths::sanitize_component(""), paths::FALLBACK_COMPONENT);
    assert_eq!(paths::sanitize_component("."), paths::FALLBACK_COMPONENT);
    assert_eq!(paths::sanitize_component(".."), paths::FALLBACK_COMPONENT);
    assert_eq!(
        paths::sanitize_component(" ... "),
        paths::FALLBACK_COMPONENT
    );
    assert_eq!(paths::sanitize_component("///"), paths::FALLBACK_COMPONENT);
}

#[test]
fn sanitize_component_normalizes_to_nfc() {
    let decomposed = "Cafe\u{301}.pdf";
    let sanitized = paths::sanitize_component(decomposed);
    assert_eq!(sanitized, "Caf\u{e9}.pdf");
    assert_eq!(
        sanitized.chars().collect::<Vec<_>>(),
        "Caf\u{e9}.pdf".chars().collect::<Vec<_>>()
    );
}

#[test]
fn sanitize_component_caps_length_keeps_extension_and_reserves_collision_room() {
    let long = format!("{}.pdf", "a".repeat(200));
    let sanitized = paths::sanitize_component(&long);
    assert!(sanitized.chars().count() <= 120);
    assert!(sanitized.ends_with(".pdf"));
    assert!(sanitized.chars().count() + " (2)".len() <= 120);

    let numbered = paths::numbered_component(&sanitized, 2, 120);
    assert!(numbered.ends_with(" (2).pdf"));
    assert!(numbered.chars().count() <= 120);

    let multibyte = format!("{}.pdf", "\u{e9}".repeat(200));
    let sanitized = paths::sanitize_component(&multibyte);
    assert!(sanitized.chars().count() <= 120);
    assert!(sanitized.ends_with(".pdf"));
    assert!(sanitized
        .strip_suffix(".pdf")
        .expect("extension should be kept")
        .chars()
        .all(|ch| ch == '\u{e9}'));

    let emoji = format!("{}.png", "\u{1f600}".repeat(100));
    let sanitized = paths::sanitize_component(&emoji);
    assert!(sanitized.chars().count() <= 120);
    assert!(sanitized.ends_with(".png"));
    assert!(sanitized
        .strip_suffix(".png")
        .expect("extension should be kept")
        .chars()
        .all(|ch| ch == '\u{1f600}'));

    let huge_extension = format!("name.{}", "x".repeat(300));
    let sanitized = paths::sanitize_component(&huge_extension);
    assert!(!sanitized.is_empty());
    assert!(sanitized.chars().count() <= 120);
}

#[test]
fn shelves_are_ordered_with_keys_one_to_six() {
    let shelves = paths::shelves();
    let names: Vec<&str> = shelves.iter().map(|shelf| shelf.folder_name()).collect();
    assert_eq!(
        names,
        [
            "Receipts",
            "Warranties",
            "Bills",
            "IDs",
            "Medical",
            "Important"
        ]
    );
    for (index, shelf) in shelves.iter().enumerate() {
        assert_eq!(shelf.key(), index as u8 + 1);
        assert_eq!(ShelfKind::from_key(shelf.key()), Some(*shelf));
    }
    assert_eq!(ShelfKind::from_key(0), None);
    assert_eq!(ShelfKind::from_key(7), None);
}

#[test]
fn filing_directories_use_shelf_first_layout() {
    let vault = Path::new("Vault");
    assert_eq!(
        paths::shelf_dir(vault, ShelfKind::Receipts),
        PathBuf::from("Vault").join("Receipts")
    );
    assert_eq!(
        paths::filing_dir(vault, ShelfKind::Bills, 2026),
        PathBuf::from("Vault").join("Bills").join("2026")
    );
    assert_eq!(
        paths::filing_dir(vault, ShelfKind::Ids, 2024),
        PathBuf::from("Vault").join("IDs").join("2024")
    );
    assert_eq!(
        paths::shelf_dir(vault, ShelfKind::Warranties),
        PathBuf::from("Vault").join("Warranties")
    );
    assert_eq!(
        paths::filing_dir(vault, ShelfKind::Important, 2030),
        PathBuf::from("Vault").join("Important").join("2030")
    );
}

#[test]
fn sha256_file_hashes_known_bytes_and_rejects_directories() {
    let temp = temp_dir("ligpit-sha");
    let file = temp.path().join("hello.txt");
    write_file(&file, b"hello");
    assert_eq!(
        fsops::sha256_file(&file).expect("hashing should succeed"),
        "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
    );

    let dir = temp.path().join("folder");
    fs::create_dir_all(&dir).expect("directory should be created");
    let err = fsops::sha256_file(&dir).expect_err("directory hashing should fail");
    assert!(
        matches!(err, FsError::SourceNotRegular { .. }),
        "unexpected {err:?}"
    );
    assert_eq!(err.path(), dir.as_path());
    assert!(err.source_unchanged());
}

#[cfg(debug_assertions)]
#[test]
fn copy_streams_bytes_and_leaves_source_untouched() {
    testing::clear();
    let temp = temp_dir("ligpit-copy");
    let src_dir = temp.path().join("source");
    let dest_dir = temp.path().join("Vault").join("Receipts").join("2026");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let source_bytes = synthetic_bytes(150_000, 7);
    let src = src_dir.join("receipt.pdf");
    write_file(&src, &source_bytes);

    let observed = Arc::new(Mutex::new(Vec::new()));
    let observed_hook = Arc::clone(&observed);
    let hook_dest = dest_dir.clone();
    testing::set_fault(move |point| {
        if point == FaultPoint::BeforePublish {
            *observed_hook.lock().expect("lock") = partial_names(&hook_dest);
        }
        None
    });

    let published = fsops::copy_into_dir(&src, &dest_dir, "2026-03-14_acme_42-10.pdf")
        .expect("copy should succeed");

    assert_eq!(published.path, dest_dir.join("2026-03-14_acme_42-10.pdf"));
    assert_eq!(published.bytes, source_bytes.len() as u64);
    assert_eq!(
        published.sha256,
        "42186c193ac5e677e36988798a52538cc06299f6b945e15780f3e5e5cd668275"
    );
    assert_eq!(read_file(&published.path), source_bytes);
    assert_eq!(read_file(&src), source_bytes);
    assert_eq!(
        fsops::sha256_file(&published.path).expect("hash"),
        published.sha256
    );
    assert_eq!(observed.lock().expect("lock").len(), 1);
    assert!(observed.lock().expect("lock")[0].starts_with('.'));
    assert!(partial_names(&dest_dir).is_empty());
    assert_eq!(entry_names(&dest_dir), vec!["2026-03-14_acme_42-10.pdf"]);
}

#[test]
fn copy_keeps_metadata_timestamps_where_the_platform_allows_it() {
    let temp = temp_dir("ligpit-times");
    let src_dir = temp.path().join("source");
    let dest_dir = temp.path().join("dest");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let src = src_dir.join("dated.pdf");
    write_file(&src, b"synthetic timestamped document");

    let accessed = SystemTime::UNIX_EPOCH + Duration::from_secs(1_650_000_000);
    let modified = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let created = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    set_file_times(&src, accessed, modified, created);

    let published =
        fsops::copy_into_dir(&src, &dest_dir, "dated.pdf").expect("copy should succeed");
    let dest_meta = fs::metadata(&published.path).expect("metadata");
    assert_eq!(dest_meta.modified().expect("modified"), modified);
    assert_eq!(dest_meta.accessed().expect("accessed"), accessed);
    #[cfg(any(target_os = "macos", windows))]
    assert_eq!(dest_meta.created().expect("created"), created);
}

#[cfg(debug_assertions)]
fn set_read_only(path: &Path) {
    let metadata = fs::metadata(path).expect("metadata for read-only edit");
    let mut permissions = metadata.permissions();
    permissions.set_readonly(true);
    fs::set_permissions(path, permissions).expect("make file read-only");
}

#[cfg(all(debug_assertions, unix))]
fn set_writable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let metadata = fs::metadata(path).expect("metadata for writable edit");
    let mut permissions = metadata.permissions();
    permissions.set_mode(permissions.mode() | 0o200);
    fs::set_permissions(path, permissions).expect("make file writable");
}

#[cfg(all(debug_assertions, not(unix)))]
#[allow(clippy::permissions_set_readonly_false)]
fn set_writable(path: &Path) {
    let metadata = fs::metadata(path).expect("metadata for writable edit");
    let mut permissions = metadata.permissions();
    permissions.set_readonly(false);
    fs::set_permissions(path, permissions).expect("make file writable");
}

#[cfg(debug_assertions)]
#[test]
fn copy_keeps_times_for_a_read_only_paper() {
    testing::clear();
    let temp = temp_dir("ligpit-readonly-times");
    let src_dir = temp.path().join("source");
    let dest_dir = temp.path().join("dest");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let src = src_dir.join("dated.pdf");
    write_file(&src, b"synthetic read-only timestamped document");

    let accessed = SystemTime::UNIX_EPOCH + Duration::from_secs(1_650_000_000);
    let modified = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let created = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    set_file_times(&src, accessed, modified, created);
    set_read_only(&src);

    let hook_dest = dest_dir.clone();
    testing::set_fault(move |point| {
        if point == FaultPoint::BeforePublish {
            let partial = partial_names(&hook_dest)
                .into_iter()
                .next()
                .expect("partial should exist before publishing");
            set_read_only(&hook_dest.join(partial));
        }
        None
    });
    let published =
        fsops::copy_into_dir(&src, &dest_dir, "dated.pdf").expect("copy should succeed");
    testing::clear();

    let dest_meta = fs::metadata(&published.path).expect("metadata");
    assert_eq!(dest_meta.modified().expect("modified"), modified);
    assert_eq!(dest_meta.accessed().expect("accessed"), accessed);
    #[cfg(any(target_os = "macos", windows))]
    assert_eq!(dest_meta.created().expect("created"), created);
    assert!(
        dest_meta.permissions().readonly(),
        "setting times must not make the published paper writable"
    );
    set_writable(&published.path);
    set_writable(&src);
}

#[cfg(debug_assertions)]
#[test]
fn cross_volume_copy_keeps_times_for_a_read_only_paper() {
    testing::clear();
    testing::set_publish_strategy(PublishStrategy::ForceReserveFallback);
    let temp = temp_dir("ligpit-readonly-cross-volume");
    let src_dir = temp.path().join("source");
    let dest_dir = temp.path().join("dest");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let src = src_dir.join("dated.pdf");
    write_file(&src, b"synthetic read-only cross-volume document");
    let accessed = SystemTime::UNIX_EPOCH + Duration::from_secs(1_650_000_000);
    let modified = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let created = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    set_file_times(&src, accessed, modified, created);
    set_read_only(&src);

    let published = fsops::copy_into_dir(&src, &dest_dir, "dated.pdf").expect("cross-volume copy");
    testing::clear();
    let dest_meta = fs::metadata(&published.path).expect("metadata");
    assert_eq!(dest_meta.modified().expect("modified"), modified);
    assert_eq!(dest_meta.accessed().expect("accessed"), accessed);
    #[cfg(any(target_os = "macos", windows))]
    assert_eq!(dest_meta.created().expect("created"), created);
    set_writable(&published.path);
    set_writable(&src);
}

#[cfg(debug_assertions)]
#[test]
fn partial_keeps_a_recent_time_while_it_is_still_being_written() {
    testing::clear();
    let temp = temp_dir("ligpit-partial-recent-time");
    let src_dir = temp.path().join("source");
    let dest_dir = temp.path().join("dest");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let src = src_dir.join("old-paper.pdf");
    write_file(&src, b"synthetic old paper");

    let old_accessed = SystemTime::UNIX_EPOCH + Duration::from_secs(1_650_000_000);
    let old_modified = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let old_created = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    set_file_times(&src, old_accessed, old_modified, old_created);

    let partial_age = Arc::new(Mutex::new(None));
    let hook_age = Arc::clone(&partial_age);
    let hook_dest = dest_dir.clone();
    testing::set_fault(move |point| {
        if point == FaultPoint::BeforePublish {
            let partial = partial_names(&hook_dest)
                .into_iter()
                .next()
                .expect("partial should exist before publishing");
            let modified = fs::metadata(hook_dest.join(partial))
                .expect("partial metadata")
                .modified()
                .expect("partial modified time");
            *hook_age.lock().expect("lock") = Some(
                SystemTime::now()
                    .duration_since(modified)
                    .unwrap_or_default(),
            );
        }
        None
    });
    let published =
        fsops::copy_into_dir(&src, &dest_dir, "old-paper.pdf").expect("copy should succeed");
    testing::clear();

    let age = partial_age
        .lock()
        .expect("lock")
        .expect("observed partial before publish");
    assert!(
        age < Duration::from_secs(60 * 60),
        "a partial still being written must not look old: age {age:?}"
    );
    let dest_meta = fs::metadata(&published.path).expect("published metadata");
    assert_eq!(dest_meta.modified().expect("modified"), old_modified);
}

fn set_file_times(path: &Path, accessed: SystemTime, modified: SystemTime, created: SystemTime) {
    let file = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("file should open for timestamp edits");
    #[allow(unused_mut)]
    let mut times = fs::FileTimes::new()
        .set_accessed(accessed)
        .set_modified(modified);
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::FileTimesExt;
        times = times.set_created(created);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTimesExt;
        times = times.set_created(created);
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = created;
    file.set_times(times).expect("times should be set");
}

#[test]
fn existing_file_is_never_overwritten_and_collision_gets_suffix() {
    let temp = temp_dir("ligpit-collide");
    let dest_dir = temp.path().join("dest");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let existing = dest_dir.join("note.pdf");
    write_file(&existing, b"original document");
    write_file(&dest_dir.join("note (2).pdf"), b"second document");
    let src = temp.path().join("source").join("note.pdf");
    write_file(&src, b"new document");

    let published = fsops::copy_into_dir(&src, &dest_dir, "note.pdf").expect("copy should succeed");
    assert_eq!(published.path, dest_dir.join("note (3).pdf"));
    assert_eq!(read_file(&existing), b"original document");
    assert_eq!(
        read_file(&dest_dir.join("note (2).pdf")),
        b"second document"
    );
    assert_eq!(read_file(&published.path), b"new document");
    assert!(partial_names(&dest_dir).is_empty());
}

#[test]
fn collisions_cover_case_and_unicode_normalization_differences() {
    let temp = temp_dir("ligpit-case");
    let dest_dir = temp.path().join("dest");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let existing_report = dest_dir.join("REPORT.PDF");
    write_file(&existing_report, b"upper case original");
    let existing_cafe = dest_dir.join("Caf\u{e9}.pdf");
    write_file(&existing_cafe, b"nfc original");

    let src = temp.path().join("source").join("report.pdf");
    write_file(&src, b"lower case copy");
    let published = fsops::copy_into_dir(&src, &dest_dir, "report.pdf").expect("copy");
    assert_eq!(published.path, dest_dir.join("report (2).pdf"));
    assert_eq!(read_file(&existing_report), b"upper case original");

    let src2 = temp.path().join("source").join("cafe.pdf");
    write_file(&src2, b"decomposed copy");
    let published = fsops::copy_into_dir(&src2, &dest_dir, "cafe\u{301}.pdf").expect("copy");
    assert_eq!(published.path, dest_dir.join("caf\u{e9} (2).pdf"));
    assert_eq!(read_file(&existing_cafe), b"nfc original");
    assert!(partial_names(&dest_dir).is_empty());
}

#[cfg(debug_assertions)]
#[test]
fn two_threads_copying_same_name_both_succeed_with_distinct_paths() {
    testing::clear();
    for strategy in [
        PublishStrategy::Auto,
        PublishStrategy::ForceHardLinkFallback,
        PublishStrategy::ForceReserveFallback,
    ] {
        testing::clear();
        let temp = temp_dir("ligpit-race");
        let dest_dir = temp.path().join("dest");
        fs::create_dir_all(&dest_dir).expect("destination should be created");
        let src = temp.path().join("source").join("same.pdf");
        write_file(&src, b"synthetic racing bytes");

        let barrier = Arc::new(Barrier::new(2));
        let mut handles = Vec::new();
        for _ in 0..2 {
            let src = src.clone();
            let dest_dir = dest_dir.clone();
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                testing::set_publish_strategy(strategy);
                barrier.wait();
                fsops::copy_into_dir(&src, &dest_dir, "same.pdf")
            }));
        }
        let mut paths = Vec::new();
        for handle in handles {
            let published = handle
                .join()
                .expect("thread should finish")
                .expect("copy should succeed");
            assert_eq!(read_file(&published.path), b"synthetic racing bytes");
            paths.push(published.path);
        }
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), 2, "copies must land on distinct paths");
        assert_eq!(entry_names(&dest_dir), vec!["same (2).pdf", "same.pdf"]);
        assert!(partial_names(&dest_dir).is_empty());
        testing::clear();
    }
}

#[cfg(debug_assertions)]
#[test]
fn read_failure_mid_copy_leaves_no_destination_or_partial() {
    testing::clear();
    let temp = temp_dir("ligpit-readfail");
    let src_dir = temp.path().join("source");
    let dest_dir = temp.path().join("dest");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let source_bytes = synthetic_bytes(150_000, 3);
    let src = src_dir.join("receipt.pdf");
    write_file(&src, &source_bytes);

    testing::set_fault(|point| {
        if point == FaultPoint::MidCopyRead {
            Some(std::io::Error::other("injected read failure"))
        } else {
            None
        }
    });
    let err = fsops::copy_into_dir(&src, &dest_dir, "receipt.pdf")
        .expect_err("copy should fail on injected read error");

    assert!(
        matches!(err, FsError::SourceRead { .. }),
        "unexpected {err:?}"
    );
    assert_eq!(err.path(), src.as_path());
    assert!(err.source_unchanged());
    assert!(entry_names(&dest_dir).is_empty());
    assert_eq!(read_file(&src), source_bytes);
}

#[cfg(debug_assertions)]
#[test]
fn corrupt_partial_fails_verification_and_cleans_up() {
    testing::clear();
    let temp = temp_dir("ligpit-verify");
    let src_dir = temp.path().join("source");
    let dest_dir = temp.path().join("dest");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let src = src_dir.join("receipt.pdf");
    write_file(&src, b"synthetic bytes to verify");

    let hook_dest = dest_dir.clone();
    testing::set_fault(move |point| {
        if point == FaultPoint::BeforeVerify {
            let partial = partial_names(&hook_dest)
                .into_iter()
                .next()
                .expect("partial should exist before verification");
            let mut file = fs::OpenOptions::new()
                .append(true)
                .open(hook_dest.join(partial))
                .expect("partial should open");
            file.write_all(b"corruption").expect("write corruption");
        }
        None
    });
    let err =
        fsops::copy_into_dir(&src, &dest_dir, "receipt.pdf").expect_err("verification should fail");

    assert!(matches!(err, FsError::Verify { .. }), "unexpected {err:?}");
    assert!(err
        .path()
        .file_name()
        .is_some_and(|name| name.to_string_lossy().contains(".ligpit-partial-")));
    assert!(err.source_unchanged());
    assert!(entry_names(&dest_dir).is_empty());
    assert_eq!(read_file(&src), b"synthetic bytes to verify");
}

#[cfg(debug_assertions)]
#[test]
fn publish_failure_leaves_source_intact_and_removes_partial() {
    testing::clear();
    let temp = temp_dir("ligpit-publishfail");
    let src_dir = temp.path().join("source");
    let dest_dir = temp.path().join("dest");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let source_bytes = synthetic_bytes(2_000, 9);
    let src = src_dir.join("receipt.pdf");
    write_file(&src, &source_bytes);

    testing::set_fault(|point| {
        if point == FaultPoint::BeforePublish {
            Some(std::io::Error::other("injected publish failure"))
        } else {
            None
        }
    });
    let err = fsops::move_into_dir(&src, &dest_dir, "receipt.pdf")
        .expect_err("move should fail on injected publish error");

    assert!(matches!(err, FsError::Publish { .. }), "unexpected {err:?}");
    assert!(err.path().starts_with(&dest_dir));
    assert!(err.source_unchanged());
    assert!(err.published_path().is_none());
    assert!(entry_names(&dest_dir).is_empty());
    assert_eq!(read_file(&src), source_bytes);
}

#[test]
fn discard_published_file_leaves_changed_bytes_alone() {
    let temp = temp_dir("ligpit-discard-changed");
    let published = temp.path().join("filed.pdf");
    let original = b"original published bytes";
    write_file(&published, original);
    let expected = fsops::sha256_file(&published).expect("original hash");
    let changed = b"changed after publish";
    write_file(&published, changed);

    assert!(!fsops::discard_published_file(&published, &expected).expect("discard check"));
    assert_eq!(read_file(&published), changed);

    write_file(&published, original);
    assert!(fsops::discard_published_file(&published, &expected).expect("discard original"));
    assert!(!published.exists());
}

#[cfg(debug_assertions)]
#[test]
fn reserve_fallback_failure_removes_only_the_file_it_created() {
    testing::clear();
    let temp = temp_dir("ligpit-reservefail");
    let src_dir = temp.path().join("source");
    let dest_dir = temp.path().join("dest");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let existing = dest_dir.join("receipt.pdf");
    write_file(&existing, b"existing document");
    let source_bytes = synthetic_bytes(2_000, 4);
    let src = src_dir.join("receipt.pdf");
    write_file(&src, &source_bytes);

    testing::set_publish_strategy(PublishStrategy::ForceReserveFallback);
    testing::set_fault(|point| {
        if point == FaultPoint::AfterReserveCreate {
            Some(std::io::Error::other("injected reserve write failure"))
        } else {
            None
        }
    });
    let err = fsops::move_into_dir(&src, &dest_dir, "receipt.pdf")
        .expect_err("reserve publish should fail");

    assert!(
        matches!(err, FsError::DestinationWrite { .. }),
        "unexpected {err:?}"
    );
    assert!(err.path().starts_with(&dest_dir));
    assert!(err.source_unchanged());
    assert_eq!(entry_names(&dest_dir), vec!["receipt.pdf"]);
    assert_eq!(read_file(&existing), b"existing document");
    assert_eq!(read_file(&src), source_bytes);
    assert!(partial_names(&dest_dir).is_empty());
}

#[cfg(debug_assertions)]
#[test]
fn fallback_publish_paths_keep_no_clobber_and_content() {
    testing::clear();
    for strategy in [
        PublishStrategy::Auto,
        PublishStrategy::ForceHardLinkFallback,
        PublishStrategy::ForceReserveFallback,
    ] {
        testing::clear();
        let temp = temp_dir("ligpit-fallback");
        let dest_dir = temp.path().join("dest");
        fs::create_dir_all(&dest_dir).expect("destination should be created");
        let existing = dest_dir.join("same.pdf");
        write_file(&existing, b"existing bytes");
        let source_bytes = synthetic_bytes(5_000, 12);
        let src = temp.path().join("source").join("same.pdf");
        write_file(&src, &source_bytes);

        testing::set_publish_strategy(strategy);
        let published = fsops::copy_into_dir(&src, &dest_dir, "same.pdf")
            .unwrap_or_else(|error| panic!("{strategy:?} copy failed: {error:?}"));

        assert_eq!(published.path, dest_dir.join("same (2).pdf"));
        assert_eq!(read_file(&published.path), source_bytes);
        assert_eq!(read_file(&existing), b"existing bytes");
        assert_eq!(
            fsops::sha256_file(&published.path).expect("hash"),
            published.sha256
        );
        assert!(partial_names(&dest_dir).is_empty());
        testing::clear();
    }
}

#[test]
fn rejects_symlink_directory_and_special_sources() {
    let temp = temp_dir("ligpit-sources");
    let src_dir = temp.path().join("source");
    let dest_dir = temp.path().join("dest");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let real = src_dir.join("real.pdf");
    write_file(&real, b"real document");
    let link = src_dir.join("link.pdf");

    match make_file_symlink(&real, &link) {
        Ok(()) => {
            for move_it in [false, true] {
                let err = if move_it {
                    fsops::move_into_dir(&link, &dest_dir, "link.pdf")
                        .expect_err("symlink rejected")
                } else {
                    fsops::copy_into_dir(&link, &dest_dir, "link.pdf")
                        .expect_err("symlink rejected")
                };
                assert!(
                    matches!(err, FsError::SourceSymlink { .. }),
                    "unexpected {err:?}"
                );
                assert_eq!(err.path(), link.as_path());
                assert!(err.source_unchanged());
                assert!(fs::symlink_metadata(&link).is_ok());
                assert_eq!(read_file(&real), b"real document");
                assert!(entry_names(&dest_dir).is_empty());
            }
        }
        Err(error) => {
            #[cfg(not(windows))]
            panic!("could not create symlink fixture: {error}");
            #[cfg(windows)]
            eprintln!("skipping symlink source assertion: {error}");
        }
    }

    let folder = src_dir.join("folder.pdf");
    fs::create_dir_all(&folder).expect("folder should be created");
    let err =
        fsops::copy_into_dir(&folder, &dest_dir, "folder.pdf").expect_err("directory rejected");
    assert!(
        matches!(err, FsError::SourceNotRegular { .. }),
        "unexpected {err:?}"
    );
    assert_eq!(err.path(), folder.as_path());
    assert!(err.source_unchanged());
    assert!(folder.is_dir());

    #[cfg(unix)]
    {
        let special = Path::new("/dev/null");
        let err =
            fsops::copy_into_dir(special, &dest_dir, "null.bin").expect_err("special rejected");
        assert!(
            matches!(err, FsError::SourceNotRegular { .. }),
            "unexpected {err:?}"
        );
        assert_eq!(err.path(), special);
        assert!(err.source_unchanged());
    }

    assert!(entry_names(&dest_dir).is_empty());
    assert!(partial_names(&dest_dir).is_empty());
}

#[test]
fn destination_links_are_never_followed_out_of_the_directory() {
    let temp = temp_dir("ligpit-destlinks");
    let src = temp.path().join("source").join("note.pdf");
    write_file(&src, b"incoming document");
    let dest_dir = temp.path().join("dest");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let outside_dir = temp.path().join("outside");
    fs::create_dir_all(&outside_dir).expect("outside directory should be created");
    let outside_file = outside_dir.join("precious.txt");
    write_file(&outside_file, b"outside document");
    let link = dest_dir.join("note.pdf");

    let created = if make_file_symlink(&outside_file, &link).is_ok() {
        true
    } else {
        make_dir_link(&outside_dir, &link).is_ok()
    };
    if created {
        let published = fsops::copy_into_dir(&src, &dest_dir, "note.pdf")
            .expect("copy should use a safe suffix");
        assert_eq!(published.path, dest_dir.join("note (2).pdf"));
        assert_ne!(published.path, link);
        assert_eq!(read_file(&outside_file), b"outside document");
        assert!(fs::symlink_metadata(&link).is_ok());
        assert_eq!(entry_names(&outside_dir), vec!["precious.txt"]);
        assert_eq!(read_file(&published.path), b"incoming document");
    } else {
        eprintln!("skipping destination entry link assertion: links unavailable");
    }

    let dest_link = temp.path().join("dest-link");
    match make_dir_link(&outside_dir, &dest_link) {
        Ok(()) => {
            let err = fsops::copy_into_dir(&src, &dest_link, "new.pdf")
                .expect_err("linked destination directory rejected");
            assert!(
                matches!(err, FsError::DestinationLink { .. }),
                "unexpected {err:?}"
            );
            assert_eq!(err.path(), dest_link.as_path());
            assert!(err.source_unchanged());
            assert_eq!(entry_names(&outside_dir), vec!["precious.txt"]);
        }
        Err(error) => {
            #[cfg(not(windows))]
            panic!("could not create destination link fixture: {error}");
            #[cfg(windows)]
            eprintln!("skipping linked destination directory assertion: {error}");
        }
    }
    assert!(partial_names(&dest_dir).is_empty());
}

#[test]
fn move_deletes_source_only_after_publish_and_returns_details() {
    let temp = temp_dir("ligpit-move");
    let src_dir = temp.path().join("Vault").join("Inbox");
    let dest_dir = temp.path().join("Vault").join("Receipts").join("2026");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let source_bytes = synthetic_bytes(20_000, 21);
    let src = src_dir.join("drop.pdf");
    write_file(&src, &source_bytes);

    let published =
        fsops::move_into_dir(&src, &dest_dir, "2026-03-14_acme.pdf").expect("move should succeed");
    assert_eq!(published.path, dest_dir.join("2026-03-14_acme.pdf"));
    assert_eq!(published.bytes, source_bytes.len() as u64);
    assert_eq!(
        published.sha256,
        fsops::sha256_file(&published.path).expect("hash")
    );
    assert_eq!(read_file(&published.path), source_bytes);
    assert!(!src.exists());
    assert!(partial_names(&dest_dir).is_empty());
}

#[test]
fn move_into_same_directory_never_overwrites_source_or_existing_files() {
    let temp = temp_dir("ligpit-movesame");
    let dir = temp.path().join("Inbox");
    fs::create_dir_all(&dir).expect("directory should be created");
    let src = dir.join("old-name.pdf");
    write_file(&src, b"moving document");
    let existing = dir.join("new-name.pdf");
    write_file(&existing, b"existing document");

    let published = fsops::move_into_dir(&src, &dir, "new-name.pdf").expect("move should succeed");
    assert_eq!(published.path, dir.join("new-name (2).pdf"));
    assert_eq!(read_file(&existing), b"existing document");
    assert_eq!(read_file(&published.path), b"moving document");
    assert!(!src.exists());
}

#[cfg(debug_assertions)]
#[test]
fn move_keeps_source_and_reports_when_source_changes_after_publish() {
    testing::clear();
    let temp = temp_dir("ligpit-sourcechanged");
    let src_dir = temp.path().join("Vault").join("Inbox");
    let dest_dir = temp.path().join("Vault").join("Receipts").join("2026");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let source_bytes = synthetic_bytes(8_000, 5);
    let src = src_dir.join("drop.pdf");
    write_file(&src, &source_bytes);
    let hook_src = src.clone();

    testing::set_publish_strategy(PublishStrategy::ForceReserveFallback);
    testing::set_fault(move |point| {
        if point == FaultPoint::AfterPublish {
            fs::write(&hook_src, b"edited after copy").expect("source should be editable");
        }
        None
    });
    let err = fsops::move_into_dir(&src, &dest_dir, "filed.pdf")
        .expect_err("changed source should be reported");

    assert!(
        matches!(err, FsError::SourceChanged { .. }),
        "unexpected {err:?}"
    );
    assert_eq!(err.path(), src.as_path());
    assert!(!err.source_unchanged());
    let published = err
        .published_path()
        .expect("published path should be reported")
        .to_path_buf();
    assert_eq!(published, dest_dir.join("filed.pdf"));
    assert_eq!(read_file(&published), source_bytes);
    assert_eq!(read_file(&src), b"edited after copy");
    assert!(partial_names(&dest_dir).is_empty());
}

#[cfg(debug_assertions)]
#[test]
fn move_reports_delete_failure_with_both_copies_present() {
    testing::clear();
    let temp = temp_dir("ligpit-deletefail");
    let src_dir = temp.path().join("Vault").join("Inbox");
    let dest_dir = temp.path().join("Vault").join("Receipts").join("2026");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let source_bytes = synthetic_bytes(4_000, 8);
    let src = src_dir.join("drop.pdf");
    write_file(&src, &source_bytes);

    testing::set_publish_strategy(PublishStrategy::ForceReserveFallback);
    testing::set_fault(|point| {
        if point == FaultPoint::DeleteSource {
            Some(std::io::Error::other("injected delete failure"))
        } else {
            None
        }
    });
    let err = fsops::move_into_dir(&src, &dest_dir, "filed.pdf")
        .expect_err("delete failure should be reported");

    assert!(
        matches!(err, FsError::SourceDelete { .. }),
        "unexpected {err:?}"
    );
    assert_eq!(err.path(), src.as_path());
    assert!(err.source_unchanged());
    let published = err
        .published_path()
        .expect("published path should be reported")
        .to_path_buf();
    assert_eq!(read_file(&published), source_bytes);
    assert_eq!(read_file(&src), source_bytes);
    assert!(partial_names(&dest_dir).is_empty());
}

#[test]
fn long_destination_path_truncates_component_to_keep_total_under_limit() {
    let temp = temp_dir("ligpit-longpath");
    let mut dest_dir = temp.path().join("dest");
    while paths::path_units(&dest_dir) < 190 {
        dest_dir.push("segment0123456789");
    }
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let src = temp.path().join("source").join("long.pdf");
    write_file(&src, b"long path document");
    let preferred = format!("{}.pdf", "a".repeat(100));

    let published =
        fsops::copy_into_dir(&src, &dest_dir, &preferred).expect("copy should fit the path budget");
    assert!(paths::path_units(&published.path) <= 240);
    assert!(published
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with(".pdf")));
    assert_eq!(read_file(&published.path), b"long path document");
}

#[test]
fn destination_without_room_for_a_filename_returns_path_too_long() {
    let temp = temp_dir("ligpit-toolong");
    let mut dest_dir = temp.path().join("d");
    let base_units = paths::path_units(&dest_dir);
    let target_units = 236;
    assert!(base_units < target_units, "temp path unexpectedly long");
    let needed = target_units - base_units - 1;
    dest_dir.push("d".repeat(needed));
    assert_eq!(paths::path_units(&dest_dir), target_units);
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let src = temp.path().join("source").join("note.pdf");
    write_file(&src, b"document");

    let err =
        fsops::copy_into_dir(&src, &dest_dir, "note.pdf").expect_err("path should be too long");
    assert!(
        matches!(err, FsError::PathTooLong { .. }),
        "unexpected {err:?}"
    );
    assert!(err.path().starts_with(&dest_dir));
    assert!(err.source_unchanged());
    assert!(entry_names(&dest_dir).is_empty());
    assert_eq!(read_file(&src), b"document");
}

#[cfg(all(unix, debug_assertions))]
#[test]
fn move_reports_real_delete_failure_with_both_copies_present() {
    use std::os::unix::fs::PermissionsExt;
    testing::clear();
    let temp = temp_dir("ligpit-realdelete");
    let src_dir = temp.path().join("Inbox");
    let dest_dir = temp.path().join("Receipts");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let source_bytes = synthetic_bytes(3_000, 6);
    let src = src_dir.join("drop.pdf");
    write_file(&src, &source_bytes);

    let original = fs::metadata(&src_dir)
        .expect("source directory metadata")
        .permissions();
    let mut read_only = original.clone();
    read_only.set_mode(0o555);
    fs::set_permissions(&src_dir, read_only).expect("directory should become read-only");
    if fs::write(src_dir.join("probe"), b"x").is_ok() {
        fs::set_permissions(&src_dir, original).expect("permissions restored");
        let _ = fs::remove_file(src_dir.join("probe"));
        eprintln!("skipping read-only directory deletion assertion under a privileged user");
        return;
    }

    testing::set_publish_strategy(PublishStrategy::ForceReserveFallback);
    let result = fsops::move_into_dir(&src, &dest_dir, "filed.pdf");
    fs::set_permissions(&src_dir, original).expect("permissions restored");
    testing::clear();
    let err = result.expect_err("deletion should fail in a read-only directory");

    assert!(
        matches!(err, FsError::SourceDelete { .. }),
        "unexpected {err:?}"
    );
    assert_eq!(err.path(), src.as_path());
    assert!(err.source_unchanged());
    let published = err
        .published_path()
        .expect("published path should be reported")
        .to_path_buf();
    assert_eq!(read_file(&published), source_bytes);
    assert_eq!(read_file(&src), source_bytes);
    assert!(partial_names(&dest_dir).is_empty());
}

#[test]
fn missing_or_non_directory_destination_is_rejected() {
    let temp = temp_dir("ligpit-baddest");
    let src = temp.path().join("source").join("note.pdf");
    write_file(&src, b"document");

    let missing = temp.path().join("missing");
    let err = fsops::copy_into_dir(&src, &missing, "note.pdf").expect_err("missing dest rejected");
    assert!(
        matches!(err, FsError::DestinationNotDir { .. }),
        "unexpected {err:?}"
    );
    assert_eq!(err.path(), missing.as_path());
    assert!(err.source_unchanged());

    let file_dest = temp.path().join("a-file.txt");
    write_file(&file_dest, b"not a directory");
    let err = fsops::move_into_dir(&src, &file_dest, "note.pdf").expect_err("file dest rejected");
    assert!(
        matches!(err, FsError::DestinationNotDir { .. }),
        "unexpected {err:?}"
    );
    assert_eq!(err.path(), file_dest.as_path());
    assert!(err.source_unchanged());
    assert_eq!(read_file(&src), b"document");
    assert_eq!(read_file(&file_dest), b"not a directory");
}

#[test]
fn reparse_tags_are_redirects_only_for_name_surrogates() {
    assert_eq!(fsops::IO_REPARSE_TAG_SYMLINK, 0xA000_000C);
    assert_eq!(fsops::IO_REPARSE_TAG_MOUNT_POINT, 0xA000_0003);
    assert!(fsops::is_redirect_reparse_tag(0xA000_000C));
    assert!(fsops::is_redirect_reparse_tag(0xA000_0003));
    assert!(!fsops::is_redirect_reparse_tag(0x9000_001A));
    assert!(!fsops::is_redirect_reparse_tag(0x9000_101A));
    assert!(!fsops::is_redirect_reparse_tag(0x8000_0021));
    assert!(!fsops::is_redirect_reparse_tag(0x8000_001E));
    assert!(!fsops::is_redirect_reparse_tag(0x8000_0015));
    assert!(!fsops::is_redirect_reparse_tag(0));
}

#[test]
fn files_long_japanese_and_emoji_names_on_the_real_filesystem() {
    let temp = temp_dir("ligpit-unicode-names");
    let source_bytes = b"synthetic unicode name document";
    let cases = [
        format!("{}.pdf", "\u{6587}".repeat(112)),
        format!("{}.pdf", "\u{1f600}".repeat(56)),
        format!("{}.pdf", "\u{1f600}".repeat(100)),
    ];
    for (index, preferred) in cases.iter().enumerate() {
        let src = temp.path().join(format!("source-{index}.pdf"));
        write_file(&src, source_bytes);
        let dest_dir = temp.path().join(format!("dest-{index}"));
        fs::create_dir_all(&dest_dir).expect("destination should be created");

        let published = fsops::copy_into_dir(&src, &dest_dir, preferred)
            .unwrap_or_else(|error| panic!("copy {index} failed: {error:?}"));
        assert_eq!(read_file(&published.path), source_bytes);
        let name = published
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .expect("name should be utf8");
        assert!(name.ends_with(".pdf"));
        assert!(name.chars().count() <= paths::MAX_COMPONENT_CHARS);
        #[cfg(unix)]
        assert!(name.len() <= paths::MAX_COMPONENT_BYTES);
        #[cfg(windows)]
        assert!(name.encode_utf16().count() <= paths::MAX_COMPONENT_CHARS);

        let second_src = temp.path().join(format!("source-{index}-b.pdf"));
        write_file(&second_src, source_bytes);
        let second = fsops::copy_into_dir(&second_src, &dest_dir, preferred)
            .expect("collision copy should succeed");
        let second_name = second
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .expect("name should be utf8");
        assert!(second_name.ends_with(" (2).pdf"));
        assert!(second_name.chars().count() <= paths::MAX_COMPONENT_CHARS);
        #[cfg(unix)]
        assert!(second_name.len() <= paths::MAX_COMPONENT_BYTES);
        #[cfg(windows)]
        assert!(second_name.encode_utf16().count() <= paths::MAX_COMPONENT_CHARS);
        assert!(partial_names(&dest_dir).is_empty());
    }
}

#[cfg(unix)]
#[test]
fn same_volume_move_renames_source_directly_and_keeps_inode_and_permissions() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let temp = temp_dir("ligpit-directmove");
    let src_dir = temp.path().join("Inbox");
    let dest_dir = temp.path().join("Receipts").join("2026");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let src = src_dir.join("drop.pdf");
    let bytes = synthetic_bytes(12_000, 17);
    write_file(&src, &bytes);
    fs::set_permissions(&src, fs::Permissions::from_mode(0o640)).expect("source mode set");
    let before = fs::metadata(&src).expect("source metadata");

    let published = fsops::move_into_dir(&src, &dest_dir, "filed.pdf").expect("move");
    let after = fs::metadata(&published.path).expect("published metadata");
    assert_eq!(after.dev(), before.dev());
    assert_eq!(after.ino(), before.ino());
    assert_eq!(after.permissions().mode() & 0o777, 0o640);
    assert_eq!(
        published.sha256,
        fsops::sha256_file(&published.path).unwrap()
    );
    assert_eq!(published.bytes, bytes.len() as u64);
    assert_eq!(read_file(&published.path), bytes);
    assert!(!src.exists());
    assert!(partial_names(&dest_dir).is_empty());
}

#[test]
fn same_volume_move_collision_suffixes_without_overwriting() {
    let temp = temp_dir("ligpit-directcollision");
    let src_dir = temp.path().join("Inbox");
    let dest_dir = temp.path().join("Receipts");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let src = src_dir.join("drop.pdf");
    write_file(&src, b"moving document");
    let existing = dest_dir.join("filed.pdf");
    write_file(&existing, b"existing document");

    let published = fsops::move_into_dir(&src, &dest_dir, "filed.pdf").expect("move");
    assert_eq!(published.path, dest_dir.join("filed (2).pdf"));
    assert_eq!(read_file(&existing), b"existing document");
    assert_eq!(read_file(&published.path), b"moving document");
    assert_eq!(
        published.sha256,
        fsops::sha256_file(&published.path).expect("hash")
    );
    assert!(!src.exists());
    assert!(partial_names(&dest_dir).is_empty());
}

#[cfg(target_os = "macos")]
fn macos_xattr_write(path: &Path, name: &str, value: &str) {
    let status = std::process::Command::new("/usr/bin/xattr")
        .arg("-w")
        .arg(name)
        .arg(value)
        .arg(path)
        .status()
        .expect("xattr should run");
    assert!(status.success(), "xattr write should succeed");
}

#[cfg(target_os = "macos")]
fn macos_xattr_read(path: &Path, name: &str) -> String {
    let output = std::process::Command::new("/usr/bin/xattr")
        .arg("-p")
        .arg(name)
        .arg(path)
        .output()
        .expect("xattr should run");
    assert!(output.status.success(), "xattr read should succeed");
    String::from_utf8(output.stdout)
        .expect("xattr output should be utf8")
        .trim_end_matches('\n')
        .to_string()
}

#[cfg(target_os = "macos")]
#[test]
fn same_volume_move_keeps_macos_extended_attributes_and_finder_tags() {
    let temp = temp_dir("ligpit-mac-tags");
    let src_dir = temp.path().join("Inbox");
    let dest_dir = temp.path().join("Receipts").join("2026");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let src = src_dir.join("drop.pdf");
    write_file(&src, b"tagged document");
    let tags = "<array><string>Red</string></array>";
    macos_xattr_write(&src, "com.apple.metadata:_kMDItemUserTags", tags);
    macos_xattr_write(&src, "com.ligpit.test-tag", "synthetic-tag");

    let published = fsops::move_into_dir(&src, &dest_dir, "filed.pdf").expect("move");
    assert_eq!(
        macos_xattr_read(&published.path, "com.apple.metadata:_kMDItemUserTags"),
        tags
    );
    assert_eq!(
        macos_xattr_read(&published.path, "com.ligpit.test-tag"),
        "synthetic-tag"
    );
    assert_eq!(read_file(&published.path), b"tagged document");
    assert!(!src.exists());
}

#[cfg(windows)]
#[test]
fn same_volume_move_keeps_windows_alternate_data_streams() {
    let temp = temp_dir("ligpit-win-ads");
    let src_dir = temp.path().join("Inbox");
    let dest_dir = temp.path().join("Receipts").join("2026");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let src = src_dir.join("drop.pdf");
    write_file(&src, b"stream document");
    let src_stream = PathBuf::from(format!("{}:ligpit-test", src.display()));
    fs::write(&src_stream, b"stream bytes").expect("alternate stream should be written");

    let published = fsops::move_into_dir(&src, &dest_dir, "filed.pdf").expect("move");
    let dest_stream = PathBuf::from(format!("{}:ligpit-test", published.path.display()));
    assert_eq!(
        fs::read(&dest_stream).expect("alternate stream should survive"),
        b"stream bytes"
    );
    assert_eq!(read_file(&published.path), b"stream document");
    assert!(!src.exists());
}

#[cfg(unix)]
#[test]
fn copies_never_widen_permissions_and_keep_owner_read_write() {
    use std::os::unix::fs::PermissionsExt;
    let temp = temp_dir("ligpit-perms");
    let dest_dir = temp.path().join("dest");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    for (index, source_mode) in [0o600u32, 0o640, 0o644, 0o604, 0o400, 0o444]
        .into_iter()
        .enumerate()
    {
        let src = temp.path().join(format!("source-{index}.pdf"));
        write_file(&src, b"private document");
        fs::set_permissions(&src, fs::Permissions::from_mode(source_mode))
            .expect("source mode should be set");
        let published = fsops::copy_into_dir(&src, &dest_dir, &format!("file-{index}.pdf"))
            .expect("copy should succeed");
        let mode = fs::metadata(&published.path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode & 0o600,
            0o600,
            "owner rw required for source {source_mode:o}, got {mode:o}"
        );
        assert_eq!(
            mode & 0o077,
            source_mode & 0o077,
            "group/other must not widen for source {source_mode:o}, got {mode:o}"
        );
        assert_eq!(mode, source_mode | 0o600);
    }
}

#[cfg(all(unix, debug_assertions))]
#[test]
fn copies_create_private_partials_and_reserve_fallback_keeps_source_mode() {
    use std::os::unix::fs::PermissionsExt;
    testing::clear();
    let temp = temp_dir("ligpit-perms-partial");
    let dest_dir = temp.path().join("dest");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let src = temp.path().join("source.pdf");
    write_file(&src, b"private document");
    fs::set_permissions(&src, fs::Permissions::from_mode(0o640)).expect("source mode set");

    let observed = Arc::new(Mutex::new(None));
    let observed_hook = Arc::clone(&observed);
    let hook_dest = dest_dir.clone();
    testing::set_fault(move |point| {
        if point == FaultPoint::BeforeVerify {
            let partial = partial_names(&hook_dest)
                .into_iter()
                .next()
                .expect("partial should exist before verification");
            let mode = fs::metadata(hook_dest.join(partial))
                .expect("partial metadata")
                .permissions()
                .mode()
                & 0o777;
            *observed_hook.lock().expect("lock") = Some(mode);
        }
        None
    });
    testing::set_publish_strategy(PublishStrategy::ForceReserveFallback);
    let published = fsops::copy_into_dir(&src, &dest_dir, "doc.pdf").expect("copy should succeed");
    testing::clear();
    assert_eq!(observed.lock().expect("lock").to_owned(), Some(0o600));
    let mode = fs::metadata(&published.path)
        .expect("published metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o640);
}

#[cfg(debug_assertions)]
#[test]
fn same_volume_move_hashes_source_and_reports_true_published_hash_when_changed() {
    testing::clear();
    let temp = temp_dir("ligpit-directchanged");
    let src_dir = temp.path().join("Inbox");
    let dest_dir = temp.path().join("Receipts");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let src = src_dir.join("drop.pdf");
    write_file(&src, b"original content");
    let original_hash = fsops::sha256_file(&src).expect("original hash");
    let hook_src = src.clone();
    let hook_dest = dest_dir.clone();
    let observed = Arc::new(Mutex::new(Vec::new()));
    let observed_hook = Arc::clone(&observed);
    testing::set_fault(move |point| {
        if point == FaultPoint::BeforePublish {
            *observed_hook.lock().expect("lock") = entry_names(&hook_dest);
            fs::write(&hook_src, b"changed before rename").expect("source should be editable");
        }
        None
    });

    let published = fsops::move_into_dir(&src, &dest_dir, "filed.pdf").expect("move");
    testing::clear();

    assert!(
        observed.lock().expect("lock").is_empty(),
        "direct rename should not create a partial first"
    );
    assert_eq!(read_file(&published.path), b"changed before rename");
    assert_eq!(
        published.sha256,
        fsops::sha256_file(&published.path).expect("published hash")
    );
    assert_ne!(published.sha256, original_hash);
    assert_eq!(published.bytes, b"changed before rename".len() as u64);
    assert!(!src.exists());
    assert!(partial_names(&dest_dir).is_empty());
}

#[cfg(debug_assertions)]
#[test]
fn move_uses_verified_copy_fallback_when_direct_rename_is_skipped() {
    testing::clear();
    let temp = temp_dir("ligpit-movefallback");
    let src_dir = temp.path().join("Inbox");
    let dest_dir = temp.path().join("Receipts");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let src = src_dir.join("drop.pdf");
    let bytes = synthetic_bytes(5_000, 22);
    write_file(&src, &bytes);
    testing::set_publish_strategy(PublishStrategy::ForceReserveFallback);

    let published = fsops::move_into_dir(&src, &dest_dir, "filed.pdf").expect("fallback move");
    testing::clear();
    assert_eq!(read_file(&published.path), bytes);
    assert_eq!(
        published.sha256,
        fsops::sha256_file(&published.path).expect("hash")
    );
    assert_eq!(published.bytes, bytes.len() as u64);
    assert!(!src.exists());
    assert!(partial_names(&dest_dir).is_empty());
}

#[cfg(debug_assertions)]
#[test]
fn too_long_name_error_is_retried_with_a_shorter_name() {
    testing::clear();
    let temp = temp_dir("ligpit-name-retry");
    let dest_dir = temp.path().join("dest");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let src = temp.path().join("source").join("doc.pdf");
    write_file(&src, b"retry content");
    let preferred = format!("{}.pdf", "a".repeat(100));
    let mut failed_once = false;
    testing::set_fault(move |point| {
        if point == FaultPoint::BeforePublish && !failed_once {
            failed_once = true;
            Some(std::io::Error::new(
                std::io::ErrorKind::InvalidFilename,
                "injected name too long",
            ))
        } else {
            None
        }
    });

    let published = fsops::copy_into_dir(&src, &dest_dir, &preferred)
        .expect("copy should shorten the name and succeed");
    testing::clear();
    let name = published
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .expect("name should be utf8");
    assert!(name.len() < preferred.len(), "name should be shortened");
    assert!(name.ends_with(".pdf"));
    assert_eq!(read_file(&published.path), b"retry content");
    assert_eq!(read_file(&src), b"retry content");
    assert!(partial_names(&dest_dir).is_empty());
}

#[cfg(debug_assertions)]
#[test]
fn a_very_long_name_is_shortened_more_than_once_when_needed() {
    testing::clear();
    let temp = temp_dir("ligpit-name-retry-twice");
    let dest_dir = temp.path().join("dest");
    fs::create_dir_all(&dest_dir).expect("destination should be created");
    let src = temp.path().join("source").join("doc.pdf");
    write_file(&src, b"retry twice content");
    let preferred = format!("{}.pdf", "a".repeat(100));
    let mut failures = 0;
    testing::set_fault(move |point| {
        if point == FaultPoint::BeforePublish && failures < 2 {
            failures += 1;
            Some(std::io::Error::new(
                std::io::ErrorKind::InvalidFilename,
                "injected name too long",
            ))
        } else {
            None
        }
    });

    let published = fsops::copy_into_dir(&src, &dest_dir, &preferred)
        .expect("copy should shorten twice and succeed");
    testing::clear();
    let name = published
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .expect("name should be utf8");
    assert!(
        name.len() < preferred.len() * 3 / 4,
        "name should be shortened twice: {name}"
    );
    assert!(name.ends_with(".pdf"));
    assert_eq!(read_file(&published.path), b"retry twice content");
    assert_eq!(read_file(&src), b"retry twice content");
    assert!(partial_names(&dest_dir).is_empty());
}
