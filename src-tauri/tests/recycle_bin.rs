#![cfg(windows)]
//! Real Windows Recycle Bin tests. Every file and folder is invented and lives in a temp folder.

use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, CommandError, FileEdits, VaultState};
use ligpit_lib::fsops;
use ligpit_lib::metadata;
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use ligpit_lib::trash::{system_trash, Trash, TrashError};
use std::fs;
use std::io::Cursor;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct QuietEngine;

impl OcrEngine for QuietEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        let text = "INVENTED RECYCLE PAPER".to_string();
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

struct RecordingTrash {
    inner: Arc<dyn Trash>,
    recorded: Arc<Mutex<Vec<PathBuf>>>,
}

impl Trash for RecordingTrash {
    fn can_trash(&self, path: &Path) -> bool {
        self.inner.can_trash(path)
    }

    fn trash(&self, path: &Path) -> Result<Option<PathBuf>, TrashError> {
        let result = self.inner.trash(path)?;
        if let Some(path) = &result {
            self.recorded
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(path.clone());
        }
        Ok(result)
    }
}

fn synthetic_png(seed: u8) -> Vec<u8> {
    let image = RgbImage::from_fn(20, 20, |x, y| {
        Rgb([
            seed,
            seed.wrapping_add((x * 5) as u8),
            seed.wrapping_add((y * 7) as u8),
        ])
    });
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("synthetic PNG encodes");
    cursor.into_inner()
}

fn extended_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if text.starts_with(r"\\?\") {
        return path.to_path_buf();
    }
    let bytes = text.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        PathBuf::from(format!(r"\\?\{}", text.replace('/', "\\")))
    } else {
        path.to_path_buf()
    }
}

fn partner_path(recycled: &Path) -> PathBuf {
    let name = recycled
        .file_name()
        .and_then(|name| name.to_str())
        .expect("bin name is text");
    assert!(
        name.starts_with("$R"),
        "recycled name starts with $R: {name}"
    );
    recycled.with_file_name(format!("$I{}", &name[2..]))
}

fn put_back_file(binned: &Path, original: &Path) -> std::io::Result<()> {
    let original_extended = extended_path(original);
    if let Some(parent) = original_extended.parent() {
        fs::create_dir_all(parent)?;
    }
    if let Ok(meta) = fs::symlink_metadata(binned) {
        if meta.permissions().readonly() {
            let mut permissions = meta.permissions();
            // Windows only: this clears the read-only attribute, nothing else.
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            let _ = fs::set_permissions(binned, permissions);
        }
    }
    if fs::symlink_metadata(&original_extended).is_err() {
        fs::rename(binned, &original_extended)?;
    }
    let partner = partner_path(binned);
    if fs::symlink_metadata(&partner).is_ok() {
        let _ = fs::remove_file(&partner);
    }
    Ok(())
}

struct RestoreGuard {
    original: PathBuf,
    binned: Option<PathBuf>,
    restored: bool,
}

impl RestoreGuard {
    fn new(original: PathBuf) -> Self {
        Self {
            original,
            binned: None,
            restored: false,
        }
    }

    fn remember(&mut self, binned: PathBuf) {
        self.binned = Some(binned);
    }

    fn restored(&mut self) {
        self.restored = true;
    }
}

impl Drop for RestoreGuard {
    fn drop(&mut self) {
        if self.restored {
            return;
        }
        if let Some(binned) = self.binned.as_deref() {
            if fs::symlink_metadata(binned).is_ok() {
                if let Err(error) = put_back_file(binned, &self.original) {
                    eprintln!(
                        "WINDOWS CLEANUP: could not take own file out of Recycle Bin {}: {error}",
                        binned.display()
                    );
                }
            }
        }
    }
}

struct SubstGuard {
    letter: Option<char>,
}

impl Drop for SubstGuard {
    fn drop(&mut self) {
        if let Some(letter) = self.letter.take() {
            let _ = Command::new("subst")
                .arg(format!("{letter}:"))
                .arg("/D")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

fn app_fixture(
    prefix: &str,
) -> (
    tempfile::TempDir,
    PathBuf,
    Arc<AppState>,
    Arc<Mutex<Vec<PathBuf>>>,
) {
    let temp = tempfile::tempdir().expect("temp folder");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let trash: Arc<dyn Trash> = Arc::new(RecordingTrash {
        inner: system_trash(),
        recorded: Arc::clone(&recorded),
    });
    let state = Arc::new(AppState::new_with_trash(
        &app_data,
        Arc::new(QuietEngine) as Arc<dyn OcrEngine + Send + Sync>,
        trash,
    ));
    state.vault_choose(&root).expect("choose temp vault");
    assert_eq!(
        state.vault_status().state,
        VaultState::Ready,
        "{prefix}: temp vault should open"
    );
    (temp, root, state, recorded)
}

fn import_png(state: &AppState, temp: &Path, name: &str, seed: u8) -> (i64, String, String) {
    let source_dir = temp.join("sources").join(format!("source-{seed}"));
    fs::create_dir_all(&source_dir).expect("source folder");
    let source = source_dir.join(name);
    fs::write(&source, synthetic_png(seed)).expect("write source PNG");
    let results = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import answers");
    assert_eq!(results.len(), 1);
    assert_eq!(
        results[0].status,
        ligpit_lib::intake::ImportStatus::Imported,
        "{:?}",
        results[0]
    );
    let id = results[0].id.expect("import id");
    let rel = results[0].path.clone().expect("import path");
    let sha = results[0].sha256.clone().expect("import hash");
    assert!(
        state.wait_until_ocr_idle(Duration::from_secs(20)),
        "OCR should finish"
    );
    (id, rel, sha)
}

fn assert_code(error: CommandError, code: &str) {
    assert_eq!(error.code, code, "{error:?}");
}

#[test]
fn recycle_bin_remove_restore_keeps_bytes_and_removes_its_metadata_partner() {
    let (temp, root, state, recorded) = app_fixture("ligpit-q81-recycle-remove");
    let (id, rel, sha) = import_png(&state, temp.path(), "invented-receipt.png", 41);
    let original = root.join(&rel);
    let bytes = fs::read(&original).expect("read original");
    assert_eq!(fsops::sha256_file(&original).expect("hash"), sha);

    let trash = system_trash();
    let _ = trash.can_trash(&original);
    let started = Instant::now();
    let quick = trash.can_trash(&original);
    let elapsed = started.elapsed();
    eprintln!(
        "WINDOWS ANSWER can_trash={quick} elapsed={:?} original={}",
        elapsed,
        original.display()
    );
    assert!(
        quick,
        "a temp file on a fixed NTFS drive should have a working Recycle Bin"
    );
    assert!(
        elapsed < Duration::from_millis(50),
        "can_trash took too long: {elapsed:?}"
    );

    let check = state.removal_check(id).expect("removal check");
    assert!(check.can_trash, "removal check should see the Recycle Bin");
    state.remove_file(id).expect("remove file to Recycle Bin");
    assert!(fs::symlink_metadata(&original).is_err(), "paper left Inbox");
    let binned = recorded
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .last()
        .cloned()
        .expect("trash should report the bin path");
    let partner = partner_path(&binned);
    let binned_readonly = fs::metadata(&binned).is_ok_and(|meta| meta.permissions().readonly());
    eprintln!(
        "WINDOWS ANSWER remove: binned={} partner={} partner_exists={} readonly={}",
        binned.display(),
        partner.display(),
        fs::symlink_metadata(&partner).is_ok(),
        binned_readonly
    );
    assert!(
        binned
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("$R")),
        "bin path should be a $R file: {}",
        binned.display()
    );
    assert_eq!(fs::read(&binned).expect("read binned bytes"), bytes);
    assert!(
        fs::symlink_metadata(&partner).is_ok(),
        "bin should keep its $I partner: {}",
        partner.display()
    );

    let mut guard = RestoreGuard::new(original.clone());
    guard.remember(binned.clone());
    let restored = state.restore_removed(id).expect("restore from Recycle Bin");
    assert_eq!(restored.file.id, id);
    assert_eq!(restored.file.path, rel);
    assert_eq!(fs::read(&original).expect("restored bytes"), bytes);
    assert_eq!(fsops::sha256_file(&original).expect("restored hash"), sha);
    assert!(
        fs::symlink_metadata(&binned).is_err(),
        "bin copy was moved back"
    );
    assert!(
        fs::symlink_metadata(&partner).is_err(),
        "only its own $I partner should be gone from the bin"
    );
    guard.restored();
    eprintln!(
        "WINDOWS ANSWER restore: original={} hash={sha}",
        original.display()
    );
}

#[test]
fn removed_paper_stays_gone_after_restart_and_its_kept_records_remain() {
    let (temp, root, state, recorded) = app_fixture("ligpit-q81-recycle-restart");
    let (id, _rel, sha) = import_png(&state, temp.path(), "invented-filed.png", 42);
    let filed = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Invented Corner Shop".to_string()),
                item: Some("Invented Lamp".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file before remove");
    let original = root.join(&filed.file.path);
    let bytes = fs::read(&original).expect("read filed bytes");
    let metadata_file = metadata::metadata_path(&root, &sha);
    let ocr_file = metadata::ocr_path(&root, &sha);
    let metadata_before = fs::read(&metadata_file).expect("read metadata");
    let ocr_before = fs::read(&ocr_file).expect("read OCR");

    state.remove_file(id).expect("remove filed paper");
    let binned = recorded
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .last()
        .cloned()
        .expect("bin path");
    let partner = partner_path(&binned);
    let mut guard = RestoreGuard::new(original.clone());
    guard.remember(binned.clone());
    eprintln!(
        "WINDOWS ANSWER restart remove: binned={} partner_exists={}",
        binned.display(),
        fs::symlink_metadata(&partner).is_ok()
    );

    let app_data = temp.path().join("app-data");
    drop(state);
    let reopened = AppState::new_with_trash(
        &app_data,
        Arc::new(QuietEngine) as Arc<dyn OcrEngine + Send + Sync>,
        Arc::new(RecordingTrash {
            inner: system_trash(),
            recorded: Arc::new(Mutex::new(Vec::new())),
        }),
    );
    assert_eq!(reopened.vault_status().state, VaultState::Ready);
    assert!(reopened.list_inbox().expect("inbox").is_empty());
    assert!(reopened.list_shelf("Receipts").expect("shelf").is_empty());
    assert_code(
        reopened.get_file(id).expect_err("removed paper stays gone"),
        "notFound",
    );
    assert_code(
        reopened
            .restore_removed(id)
            .expect_err("Undo history is gone after restart"),
        "undoUnavailable",
    );
    assert_eq!(
        fs::read(&metadata_file).expect("metadata kept"),
        metadata_before
    );
    assert_eq!(fs::read(&ocr_file).expect("OCR kept"), ocr_before);
    assert_eq!(fs::read(&binned).expect("bin bytes kept"), bytes);
    assert!(
        fs::symlink_metadata(&partner).is_ok(),
        "bin metadata kept across restart: {}",
        partner.display()
    );
    drop(reopened);
    put_back_file(&binned, &original).expect("take own file out of Recycle Bin");
    guard.restored();
    assert_eq!(fs::read(&original).expect("paper put back"), bytes);
    assert!(fs::symlink_metadata(&partner).is_err());
}

#[test]
fn two_files_with_the_same_name_keep_their_own_bytes_and_partners() {
    let (temp, root, state, recorded) = app_fixture("ligpit-q81-recycle-same-name");
    let (first_id, _, _) = import_png(&state, temp.path(), "same.png", 43);
    let (second_id, _, _) = import_png(&state, temp.path(), "same.png", 44);
    let first = state
        .file_file(
            first_id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                filename: Some("same-name.png".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file first same-name paper");
    let second = state
        .file_file(
            second_id,
            FileEdits {
                shelf: Some("Bills".to_string()),
                date: Some("2026-03-15".to_string()),
                filename: Some("same-name.png".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file second same-name paper");
    assert_eq!(first.file.filename, "same-name.png");
    assert_eq!(second.file.filename, "same-name.png");
    let first_path = root.join(&first.file.path);
    let second_path = root.join(&second.file.path);
    let first_bytes = fs::read(&first_path).expect("first bytes");
    let second_bytes = fs::read(&second_path).expect("second bytes");
    assert_ne!(first_bytes, second_bytes);

    state.remove_file(first_id).expect("remove first");
    state.remove_file(second_id).expect("remove second");
    let binned = recorded.lock().unwrap_or_else(|p| p.into_inner()).clone();
    assert_eq!(binned.len(), 2, "both files should be in the bin");
    assert_ne!(
        binned[0], binned[1],
        "same names must get different $R names"
    );
    for path in &binned {
        let partner = partner_path(path);
        assert!(
            fs::symlink_metadata(&partner).is_ok(),
            "missing partner {partner:?}"
        );
        eprintln!(
            "WINDOWS ANSWER same-name: binned={} partner={}",
            path.display(),
            partner.display()
        );
    }
    assert!(binned
        .iter()
        .any(|path| fs::read(path).ok().as_deref() == Some(first_bytes.as_slice())));
    assert!(binned
        .iter()
        .any(|path| fs::read(path).ok().as_deref() == Some(second_bytes.as_slice())));
    let mut guards: Vec<RestoreGuard> = binned
        .iter()
        .map(|path| {
            let original = if fs::read(path).ok().as_deref() == Some(first_bytes.as_slice()) {
                first_path.clone()
            } else {
                second_path.clone()
            };
            let mut guard = RestoreGuard::new(original);
            guard.remember(path.clone());
            guard
        })
        .collect();
    state.restore_removed(first_id).expect("restore first");
    state.restore_removed(second_id).expect("restore second");
    assert_eq!(fs::read(&first_path).expect("first back"), first_bytes);
    assert_eq!(fs::read(&second_path).expect("second back"), second_bytes);
    for path in &binned {
        assert!(
            fs::symlink_metadata(path).is_err(),
            "bin file should be gone"
        );
        assert!(
            fs::symlink_metadata(partner_path(path)).is_err(),
            "partner should be gone"
        );
    }
    for guard in &mut guards {
        guard.restored();
    }
}

#[test]
fn read_only_file_is_recycled_and_restored_with_its_bytes() {
    let (temp, root, state, recorded) = app_fixture("ligpit-q81-recycle-readonly");
    let (id, rel, sha) = import_png(&state, temp.path(), "invented-read-only.png", 45);
    let original = root.join(&rel);
    let bytes = fs::read(&original).expect("read original");
    let mut permissions = fs::metadata(&original).expect("metadata").permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&original, permissions).expect("make read-only");
    assert!(fs::metadata(&original)
        .expect("metadata")
        .permissions()
        .readonly());

    state.remove_file(id).expect("remove read-only paper");
    let binned = recorded
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .last()
        .cloned()
        .expect("bin path");
    let partner = partner_path(&binned);
    let mut guard = RestoreGuard::new(original.clone());
    guard.remember(binned.clone());
    eprintln!(
        "WINDOWS ANSWER read-only remove: binned={} bytes_match={} bin_readonly={}",
        binned.display(),
        fs::read(&binned).ok().as_deref() == Some(bytes.as_slice()),
        fs::metadata(&binned).is_ok_and(|m| m.permissions().readonly())
    );
    assert_eq!(fs::read(&binned).expect("binned bytes"), bytes);
    assert!(fs::symlink_metadata(&partner).is_ok());

    state.restore_removed(id).expect("restore read-only paper");
    assert_eq!(fs::read(&original).expect("restored bytes"), bytes);
    assert_eq!(fsops::sha256_file(&original).expect("restored hash"), sha);
    assert!(
        fs::metadata(&original)
            .expect("restored metadata")
            .permissions()
            .readonly(),
        "restored read-only paper should stay read-only"
    );
    assert!(fs::symlink_metadata(&binned).is_err());
    assert!(fs::symlink_metadata(&partner).is_err());
    guard.restored();
}

#[test]
fn held_open_file_returns_in_use_and_stays_unchanged() {
    let temp = tempfile::tempdir().expect("temp folder");
    let file = temp.path().join("invented-held.txt");
    let bytes = b"invented bytes held open by another program";
    fs::write(&file, bytes).expect("write held file");
    let held = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .open(&file)
        .expect("hold file without sharing");
    let trash = system_trash();
    let can = trash.can_trash(&file);
    let result = trash.trash(&file);
    eprintln!("WINDOWS ANSWER held open: can_trash={can} result={result:?}");
    assert!(
        matches!(result, Err(TrashError::InUse)),
        "held open file should be InUse: {result:?}"
    );
    assert_eq!(fs::read(&file).expect("held file unchanged"), bytes);
    drop(held);
    fs::remove_file(&file).expect("clean temp file");
}

#[test]
fn long_path_file_is_recycled_and_restored() {
    let temp = tempfile::tempdir().expect("temp folder");
    let mut folder = temp.path().to_path_buf();
    for _ in 0..6 {
        folder.push(format!("long-folder-{}", "a".repeat(35)));
    }
    let file = folder.join("invented-long-paper.txt");
    assert!(
        file.to_string_lossy().len() > 260,
        "invented path should exceed 260: {}",
        file.display()
    );
    fs::create_dir_all(extended_path(&folder)).expect("create long folders");
    let bytes = b"invented long path bytes";
    fs::write(extended_path(&file), bytes).expect("write long path file");
    let trash = system_trash();
    let can = trash.can_trash(&file);
    let mut guard = RestoreGuard::new(file.clone());
    let result = trash.trash(&file);
    if let Ok(Some(path)) = &result {
        guard.remember(path.clone());
    }
    eprintln!(
        "WINDOWS ANSWER long path ({} chars): can_trash={can} result={result:?}",
        file.to_string_lossy().len()
    );
    assert!(
        can,
        "long path on a fixed NTFS drive should have a Recycle Bin"
    );
    let binned = match &result {
        Ok(Some(path)) => path.clone(),
        other => panic!("long path should be recycled: {other:?}"),
    };
    assert_eq!(fs::read(&binned).expect("binned long bytes"), bytes);
    assert!(fs::symlink_metadata(partner_path(&binned)).is_ok());
    put_back_file(&binned, &file).expect("put long path file back");
    guard.restored();
    assert_eq!(
        fs::read(extended_path(&file)).expect("long path restored"),
        bytes
    );
    assert!(fs::symlink_metadata(partner_path(&binned)).is_err());
}

#[test]
fn name_in_another_script_is_recycled_and_restored() {
    let temp = tempfile::tempdir().expect("temp folder");
    let name = "invented-收据-δοκιμή-квитанция-évidence.txt";
    let file = temp.path().join(name);
    let bytes = b"invented other script bytes";
    fs::write(&file, bytes).expect("write other script file");
    let trash = system_trash();
    let can = trash.can_trash(&file);
    let mut guard = RestoreGuard::new(file.clone());
    let result = trash.trash(&file);
    if let Ok(Some(path)) = &result {
        guard.remember(path.clone());
    }
    eprintln!("WINDOWS ANSWER other script name: can_trash={can} result={result:?}");
    assert!(can);
    let binned = match &result {
        Ok(Some(path)) => path.clone(),
        other => panic!("other script file should be recycled: {other:?}"),
    };
    assert_eq!(fs::read(&binned).expect("binned bytes"), bytes);
    let partner = partner_path(&binned);
    assert!(fs::symlink_metadata(&partner).is_ok());
    put_back_file(&binned, &file).expect("put other script file back");
    guard.restored();
    assert_eq!(fs::read(&file).expect("restored bytes"), bytes);
    assert!(fs::symlink_metadata(&partner).is_err());
}

#[test]
fn extended_path_prefix_is_recycled_and_restored() {
    let temp = tempfile::tempdir().expect("temp folder");
    let file = temp.path().join("invented-extended-path.txt");
    let bytes = b"invented extended prefix bytes";
    fs::write(&file, bytes).expect("write file");
    let extended = extended_path(&file);
    assert!(extended.to_string_lossy().starts_with(r"\\?\"));
    let trash = system_trash();
    let can = trash.can_trash(&extended);
    let mut guard = RestoreGuard::new(file.clone());
    let result = trash.trash(&extended);
    if let Ok(Some(path)) = &result {
        guard.remember(path.clone());
    }
    eprintln!("WINDOWS ANSWER extended path: can_trash={can} result={result:?}");
    assert!(can, "extended local drive path should have a Recycle Bin");
    let binned = match &result {
        Ok(Some(path)) => path.clone(),
        other => panic!("extended path file should be recycled: {other:?}"),
    };
    assert_eq!(fs::read(&binned).expect("binned bytes"), bytes);
    put_back_file(&binned, &file).expect("put extended path file back");
    guard.restored();
    assert_eq!(fs::read(&file).expect("restored bytes"), bytes);
}

#[test]
fn subst_and_unc_paths_are_refused_and_stay_in_place() {
    let temp = tempfile::tempdir().expect("temp folder");
    let local = temp.path().join("invented-stay-put.txt");
    let bytes = b"invented file that must stay";
    fs::write(&local, bytes).expect("write local file");
    let trash = system_trash();
    let local_text = local.to_string_lossy().replace('/', "\\");
    assert!(local_text.len() >= 3 && local_text.as_bytes()[1] == b':');
    let unc = format!(r"\\localhost\{}$\{}", &local_text[..1], &local_text[3..]);
    let unc_path = PathBuf::from(&unc);
    let unc_can = trash.can_trash(&unc_path);
    let unc_result = trash.trash(&unc_path);
    eprintln!("WINDOWS ANSWER UNC: path=\"{unc}\" can_trash={unc_can} result={unc_result:?}");
    assert!(!unc_can, "UNC path must not offer removal");
    assert!(
        matches!(unc_result, Err(TrashError::Unavailable)),
        "UNC must be refused: {unc_result:?}"
    );
    assert_eq!(fs::read(&local).expect("local file still there"), bytes);

    let mut subst = SubstGuard { letter: None };
    for letter in ['Z', 'Y', 'X', 'W', 'V', 'U', 'T', 'S', 'R', 'Q'] {
        let status = Command::new("subst")
            .arg(format!("{letter}:"))
            .arg(temp.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if status.is_ok_and(|status| status.success()) {
            subst.letter = Some(letter);
            break;
        }
    }
    let letter = subst.letter.expect("a free drive letter for subst");
    let subst_path = PathBuf::from(format!("{letter}:\\invented-stay-put.txt"));
    let subst_can = trash.can_trash(&subst_path);
    let subst_result = trash.trash(&subst_path);
    eprintln!(
        "WINDOWS ANSWER subst: path=\"{}\" can_trash={subst_can} result={subst_result:?}",
        subst_path.display()
    );
    assert!(!subst_can, "subst drive must not offer removal");
    assert!(
        matches!(subst_result, Err(TrashError::Unavailable)),
        "subst drive must be refused: {subst_result:?}"
    );
    assert_eq!(
        fs::read(&local).expect("local file still there after subst refusal"),
        bytes
    );
    drop(subst);
    assert_eq!(
        fs::read(&local).expect("local file still there after subst removed"),
        bytes
    );
}
