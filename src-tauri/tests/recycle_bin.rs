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
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::Storage::FileSystem::GetVolumeNameForVolumeMountPointW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW,
    RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD,
    REG_OPEN_CREATE_OPTIONS, RRF_RT_REG_DWORD,
};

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

#[cfg(debug_assertions)]
fn hresult_text(value: Option<i32>) -> String {
    match value {
        Some(raw) => format!("0x{:08x} ({raw})", raw as u32),
        None => "none".to_string(),
    }
}

#[cfg(debug_assertions)]
fn bin_answer_details() -> String {
    let Some(answer) = ligpit_lib::trash::testing::last_bin_answer() else {
        return " operation_hr=none post_delete_hr=none".to_string();
    };
    let flags =
        |value: Option<u32>| value.map_or_else(|| "none".to_string(), |raw| format!("0x{raw:08x}"));
    format!(
        " operation_hr={} post_delete_hr={} pre_flags={} post_flags={} pre_seen={} refused={} post_seen={} new_item={:?}",
        hresult_text(answer.operation_hr),
        hresult_text(answer.hr_delete),
        flags(answer.pre_flags),
        flags(answer.post_flags),
        answer.pre_seen,
        answer.refused,
        answer.post_seen,
        answer.new_item,
    )
}

#[cfg(not(debug_assertions))]
fn bin_answer_details() -> String {
    String::new()
}

static BIN_TEST_LOCK: Mutex<()> = Mutex::new(());

fn bin_test_lock() -> std::sync::MutexGuard<'static, ()> {
    BIN_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn settings_tests_enabled() -> bool {
    if std::env::var("LIGPIT_BIN_SETTINGS_TEST").as_deref() == Ok("1") {
        return true;
    }
    eprintln!(
        "WINDOWS SKIP: set LIGPIT_BIN_SETTINGS_TEST=1 to change bin settings for these tests"
    );
    false
}

const POLICY_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer";
const POLICY_VALUE: &str = "NoRecycleFiles";

fn test_wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn test_drive_root(path: &Path) -> String {
    let text = path.to_string_lossy().replace('/', "\\");
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    assert!(
        text.len() >= 2 && text.as_bytes()[1] == b':',
        "temp path should start with a drive letter: {text}"
    );
    format!("{}:\\", &text[..1])
}

fn volume_registry_key(path: &Path) -> String {
    let root = test_drive_root(path);
    let root_wide = test_wide(&root);
    let mut volume = [0u16; 128];
    unsafe {
        GetVolumeNameForVolumeMountPointW(PCWSTR(root_wide.as_ptr()), &mut volume)
            .expect("volume name for temp drive")
    };
    let end = volume
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(volume.len());
    let text = String::from_utf16_lossy(&volume[..end]);
    let guid = text
        .strip_prefix(r"\\?\Volume")
        .expect("volume path prefix")
        .trim_end_matches('\\');
    format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\{guid}")
}

fn reg_key_exists(key: &str) -> Result<bool, String> {
    let key_wide = test_wide(key);
    let mut handle = HKEY::default();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key_wide.as_ptr()),
            Some(0),
            KEY_QUERY_VALUE,
            &mut handle,
        )
    };
    if status == ERROR_SUCCESS {
        unsafe {
            let _ = RegCloseKey(handle);
        }
        return Ok(true);
    }
    if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        return Ok(false);
    }
    Err(format!("RegOpenKeyExW({key}) failed with {status:?}"))
}

fn read_reg_dword(key: &str, value: &str) -> Result<Option<u32>, String> {
    let key_wide = test_wide(key);
    let value_wide = test_wide(value);
    let mut data = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key_wide.as_ptr()),
            PCWSTR(value_wide.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut std::ffi::c_void),
            Some(&mut size),
        )
    };
    if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        return Ok(None);
    }
    if status == ERROR_SUCCESS && size == std::mem::size_of::<u32>() as u32 {
        return Ok(Some(data));
    }
    Err(format!(
        "RegGetValueW({key}\\{value}) failed with {status:?}"
    ))
}

fn create_reg_key_path(key: &str) -> Result<HKEY, String> {
    let parts: Vec<&str> = key.split('\\').filter(|part| !part.is_empty()).collect();
    let mut current = HKEY_CURRENT_USER;
    let mut owned = false;
    for (index, part) in parts.iter().enumerate() {
        let name_wide = test_wide(part);
        let mut next = HKEY::default();
        let status = unsafe {
            RegCreateKeyExW(
                current,
                PCWSTR(name_wide.as_ptr()),
                Some(0),
                PCWSTR::null(),
                REG_OPEN_CREATE_OPTIONS(0),
                KEY_QUERY_VALUE | KEY_SET_VALUE,
                None,
                &mut next,
                None,
            )
        };
        if owned {
            unsafe {
                let _ = RegCloseKey(current);
            }
        }
        if status != ERROR_SUCCESS {
            return Err(format!(
                "RegCreateKeyExW({key}, part {index} = {part}) failed with {status:?}"
            ));
        }
        current = next;
        owned = true;
    }
    if owned {
        Ok(current)
    } else {
        Err(format!("empty registry key path: {key}"))
    }
}

fn write_reg_dword(key: &str, value: &str, data: Option<u32>) -> Result<(), String> {
    let key_wide = test_wide(key);
    let value_wide = test_wide(value);
    let mut handle = HKEY::default();
    let mut status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key_wide.as_ptr()),
            Some(0),
            KEY_QUERY_VALUE | KEY_SET_VALUE,
            &mut handle,
        )
    };
    if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        if data.is_none() {
            return Ok(());
        }
        handle = create_reg_key_path(key)?;
        status = ERROR_SUCCESS;
    }
    if status != ERROR_SUCCESS {
        return Err(format!("open key for write ({key}) failed with {status:?}"));
    }
    let result = match data {
        Some(value) => {
            let bytes = value.to_ne_bytes();
            let status = unsafe {
                RegSetValueExW(
                    handle,
                    PCWSTR(value_wide.as_ptr()),
                    Some(0),
                    REG_DWORD,
                    Some(&bytes[..]),
                )
            };
            if status == ERROR_SUCCESS {
                Ok(())
            } else {
                Err(format!(
                    "RegSetValueExW({key}\\{value}) failed with {status:?}"
                ))
            }
        }
        None => {
            let status = unsafe { RegDeleteValueW(handle, PCWSTR(value_wide.as_ptr())) };
            if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(format!(
                    "RegDeleteValueW({key}\\{value}) failed with {status:?}"
                ))
            }
        }
    };
    unsafe {
        let _ = RegCloseKey(handle);
    }
    result
}

fn delete_reg_key_if_created(key: &str) {
    let key_wide = test_wide(key);
    unsafe {
        let _ = RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(key_wide.as_ptr()));
    }
}

struct BinSettingsGuard {
    volume_key: String,
    volume_key_existed: bool,
    old_nuke: Option<u32>,
    old_max: Option<u32>,
    policy_key_existed: bool,
    old_policy: Option<u32>,
    policy_touched: bool,
}

impl BinSettingsGuard {
    fn new(path: &Path) -> Self {
        let volume_key = volume_registry_key(path);
        let volume_key_existed = reg_key_exists(&volume_key).expect("check volume key");
        let old_nuke = read_reg_dword(&volume_key, "NukeOnDelete").expect("read NukeOnDelete");
        let old_max = read_reg_dword(&volume_key, "MaxCapacity").expect("read MaxCapacity");
        let policy_key_existed = reg_key_exists(POLICY_KEY).expect("check policy key");
        let old_policy = read_reg_dword(POLICY_KEY, POLICY_VALUE).expect("read NoRecycleFiles");
        Self {
            volume_key,
            volume_key_existed,
            old_nuke,
            old_max,
            policy_key_existed,
            old_policy,
            policy_touched: false,
        }
    }

    fn set_nuke(&mut self, value: Option<u32>) {
        write_reg_dword(&self.volume_key, "NukeOnDelete", value).expect("set NukeOnDelete");
    }

    fn set_max(&mut self, value: Option<u32>) {
        write_reg_dword(&self.volume_key, "MaxCapacity", value).expect("set MaxCapacity");
    }

    fn set_policy(&mut self, value: Option<u32>) {
        self.policy_touched = true;
        write_reg_dword(POLICY_KEY, POLICY_VALUE, value).expect("set NoRecycleFiles");
    }
}

impl Drop for BinSettingsGuard {
    fn drop(&mut self) {
        if let Err(error) = write_reg_dword(&self.volume_key, "NukeOnDelete", self.old_nuke) {
            eprintln!("WINDOWS CLEANUP: could not restore NukeOnDelete: {error}");
        }
        if let Err(error) = write_reg_dword(&self.volume_key, "MaxCapacity", self.old_max) {
            eprintln!("WINDOWS CLEANUP: could not restore MaxCapacity: {error}");
        }
        if !self.volume_key_existed {
            delete_reg_key_if_created(&self.volume_key);
        }
        if self.policy_touched {
            if let Err(error) = write_reg_dword(POLICY_KEY, POLICY_VALUE, self.old_policy) {
                eprintln!("WINDOWS CLEANUP: could not restore NoRecycleFiles: {error}");
            }
            if !self.policy_key_existed {
                delete_reg_key_if_created(POLICY_KEY);
            }
        }
    }
}

#[cfg(debug_assertions)]
struct SkipBinSettingsCheckGuard;

#[cfg(debug_assertions)]
impl SkipBinSettingsCheckGuard {
    fn new() -> Self {
        ligpit_lib::trash::testing::skip_bin_settings_check(true);
        Self
    }
}

#[cfg(debug_assertions)]
impl Drop for SkipBinSettingsCheckGuard {
    fn drop(&mut self) {
        ligpit_lib::trash::testing::skip_bin_settings_check(false);
    }
}

#[test]
fn recycle_bin_remove_restore_keeps_bytes_and_removes_its_metadata_partner() {
    let _lock = bin_test_lock();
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
        "WINDOWS ANSWER remove: binned={} partner={} partner_exists={} readonly={}{}",
        binned.display(),
        partner.display(),
        fs::symlink_metadata(&partner).is_ok(),
        binned_readonly,
        bin_answer_details()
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
        "WINDOWS ANSWER restore: original={} hash={sha}{}",
        original.display(),
        bin_answer_details()
    );
}

#[test]
fn removed_paper_stays_gone_after_restart_and_its_kept_records_remain() {
    let _lock = bin_test_lock();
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
        "WINDOWS ANSWER restart remove: binned={} partner_exists={}{}",
        binned.display(),
        fs::symlink_metadata(&partner).is_ok(),
        bin_answer_details()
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
    let _lock = bin_test_lock();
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
            "WINDOWS ANSWER same-name: binned={} partner={}{}",
            path.display(),
            partner.display(),
            bin_answer_details()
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
    let _lock = bin_test_lock();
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
        "WINDOWS ANSWER read-only remove: binned={} bytes_match={} bin_readonly={}{}",
        binned.display(),
        fs::read(&binned).ok().as_deref() == Some(bytes.as_slice()),
        fs::metadata(&binned).is_ok_and(|m| m.permissions().readonly()),
        bin_answer_details()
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
    let _lock = bin_test_lock();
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
    eprintln!(
        "WINDOWS ANSWER held open: can_trash={can} result={result:?}{}",
        bin_answer_details()
    );
    assert!(
        matches!(result, Err(TrashError::InUse)),
        "held open file should be InUse: {result:?}"
    );
    drop(held); // nothing else can read it while it is held without sharing
    assert_eq!(fs::read(&file).expect("held file unchanged"), bytes);
    fs::remove_file(&file).expect("clean temp file");
}

#[test]
fn long_path_file_is_recycled_and_restored() {
    let _lock = bin_test_lock();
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
        "WINDOWS ANSWER long path ({} chars): can_trash={can} result={result:?}{}",
        file.to_string_lossy().len(),
        bin_answer_details()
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
    let _lock = bin_test_lock();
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
    eprintln!(
        "WINDOWS ANSWER other script name: can_trash={can} result={result:?}{}",
        bin_answer_details()
    );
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
    let _lock = bin_test_lock();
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
    eprintln!(
        "WINDOWS ANSWER extended path: can_trash={can} result={result:?}{}",
        bin_answer_details()
    );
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
    let _lock = bin_test_lock();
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
    eprintln!(
        "WINDOWS ANSWER UNC: path=\"{unc}\" can_trash={unc_can} result={unc_result:?}{}",
        bin_answer_details()
    );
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
        "WINDOWS ANSWER subst: path=\"{}\" can_trash={subst_can} result={subst_result:?}{}",
        subst_path.display(),
        bin_answer_details()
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

#[test]
fn bin_switched_off_by_nuke_on_delete_refuses_and_leaves_bytes() {
    let _lock = bin_test_lock();
    if !settings_tests_enabled() {
        return;
    }
    let temp = tempfile::tempdir().expect("temp folder");
    let file = temp.path().join("invented-nuke-on-delete.txt");
    let bytes = b"invented bytes for nuke on delete";
    fs::write(&file, bytes).expect("write test file");
    let mut settings = BinSettingsGuard::new(&file);
    settings.set_nuke(Some(1));
    let trash = system_trash();
    let can = trash.can_trash(&file);
    let result = trash.trash(&file);
    let survives = file.exists();
    eprintln!(
        "WINDOWS ANSWER NukeOnDelete=1: can_trash={can} result={result:?} survives={survives}{}",
        bin_answer_details()
    );
    assert!(!can, "bin switched off must not offer removal");
    assert!(
        matches!(result, Err(TrashError::Unavailable)),
        "bin switched off must answer Unavailable: {result:?}"
    );
    assert!(survives, "switched-off bin must leave the file in place");
    assert_eq!(fs::read(&file).expect("file bytes unchanged"), bytes);
}

#[test]
fn paper_larger_than_max_capacity_refuses_and_leaves_bytes() {
    let _lock = bin_test_lock();
    if !settings_tests_enabled() {
        return;
    }
    let temp = tempfile::tempdir().expect("temp folder");
    let file = temp.path().join("invented-too-large.bin");
    let bytes = vec![0x5a; 2 * 1024 * 1024];
    fs::write(&file, &bytes).expect("write 2 MB test file");
    let mut settings = BinSettingsGuard::new(&file);
    settings.set_nuke(Some(0));
    settings.set_max(Some(1));
    let trash = system_trash();
    let can = trash.can_trash(&file);
    let result = trash.trash(&file);
    let survives = file.exists();
    eprintln!(
        "WINDOWS ANSWER MaxCapacity=1 file_bytes={}: can_trash={can} result={result:?} survives={survives}{}",
        bytes.len(),
        bin_answer_details()
    );
    assert!(
        !can,
        "paper larger than the whole bin must not offer removal"
    );
    assert!(
        matches!(result, Err(TrashError::Unavailable)),
        "paper larger than the whole bin must answer Unavailable: {result:?}"
    );
    assert!(survives, "paper larger than the bin must stay in place");
    assert_eq!(fs::read(&file).expect("file bytes unchanged"), bytes);
}

#[cfg(debug_assertions)]
fn print_second_guard_answer(
    label: &str,
    result: &Result<Option<PathBuf>, TrashError>,
    survives: bool,
) {
    let answer = ligpit_lib::trash::testing::last_bin_answer();
    let flags =
        |value: Option<u32>| value.map_or_else(|| "none".to_string(), |raw| format!("0x{raw:08x}"));
    eprintln!(
        "WINDOWS ANSWER second guard {label}: pre_flags={} post_flags={} pre_seen={} refused={} post_seen={} operation_hr={} post_delete_hr={} new_item={:?} result={result:?} survives={survives}",
        flags(answer.as_ref().and_then(|item| item.pre_flags)),
        flags(answer.as_ref().and_then(|item| item.post_flags)),
        answer.as_ref().is_some_and(|item| item.pre_seen),
        answer.as_ref().is_some_and(|item| item.refused),
        answer.as_ref().is_some_and(|item| item.post_seen),
        hresult_text(answer.as_ref().and_then(|item| item.operation_hr)),
        hresult_text(answer.as_ref().and_then(|item| item.hr_delete)),
        answer.as_ref().and_then(|item| item.new_item.as_deref()),
    );
    if !survives {
        eprintln!(
            "WINDOWS ANSWER second guard {label}: the PreDeleteItem guard alone did not save the file; the bin settings check is the only protection"
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn second_guard_alone_reports_whether_pre_delete_flags_save_a_bin_switched_off_file() {
    let _lock = bin_test_lock();
    if !settings_tests_enabled() {
        return;
    }
    let temp = tempfile::tempdir().expect("temp folder");
    let file = temp.path().join("invented-second-guard-nuke.txt");
    let bytes = b"invented bytes for second guard nuke test";
    fs::write(&file, bytes).expect("write test file");
    let mut settings = BinSettingsGuard::new(&file);
    settings.set_nuke(Some(1));
    let _skip = SkipBinSettingsCheckGuard::new();
    let trash = system_trash();
    let result = trash.trash(&file);
    let survives = file.exists();
    print_second_guard_answer("NukeOnDelete=1", &result, survives);
    if survives {
        assert_eq!(fs::read(&file).expect("file bytes"), bytes);
        assert!(
            result.is_err(),
            "a file left in place should not be reported as removed: {result:?}"
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn second_guard_alone_reports_whether_pre_delete_flags_save_a_paper_larger_than_the_bin() {
    let _lock = bin_test_lock();
    if !settings_tests_enabled() {
        return;
    }
    let temp = tempfile::tempdir().expect("temp folder");
    let file = temp.path().join("invented-second-guard-large.bin");
    let bytes = vec![0x3c; 2 * 1024 * 1024];
    fs::write(&file, &bytes).expect("write 2 MB test file");
    let mut settings = BinSettingsGuard::new(&file);
    settings.set_nuke(Some(0));
    settings.set_max(Some(1));
    let _skip = SkipBinSettingsCheckGuard::new();
    let trash = system_trash();
    let result = trash.trash(&file);
    let survives = file.exists();
    print_second_guard_answer("MaxCapacity=1 2MB file", &result, survives);
    if survives {
        assert_eq!(fs::read(&file).expect("file bytes"), bytes);
        assert!(
            result.is_err(),
            "a file left in place should not be reported as removed: {result:?}"
        );
    }
}

#[test]
fn no_recycle_files_policy_for_current_user_refuses_and_leaves_bytes() {
    let _lock = bin_test_lock();
    if !settings_tests_enabled() {
        return;
    }
    let temp = tempfile::tempdir().expect("temp folder");
    let file = temp.path().join("invented-policy.txt");
    let bytes = b"invented bytes for policy test";
    fs::write(&file, bytes).expect("write test file");
    let mut settings = BinSettingsGuard::new(&file);
    settings.set_nuke(Some(0));
    settings.set_policy(Some(1));
    let trash = system_trash();
    let can = trash.can_trash(&file);
    let result = trash.trash(&file);
    let survives = file.exists();
    eprintln!(
        "WINDOWS ANSWER NoRecycleFiles=1: can_trash={can} result={result:?} survives={survives}{}",
        bin_answer_details()
    );
    assert!(!can, "NoRecycleFiles policy must not offer removal");
    assert!(
        matches!(result, Err(TrashError::Unavailable)),
        "NoRecycleFiles policy must answer Unavailable: {result:?}"
    );
    assert!(
        survives,
        "NoRecycleFiles policy must leave the file in place"
    );
    assert_eq!(fs::read(&file).expect("file bytes unchanged"), bytes);
}

#[test]
fn full_bin_makes_room_and_recycles_newest_paper_with_bytes() {
    let _lock = bin_test_lock();
    if !settings_tests_enabled() {
        return;
    }
    let temp = tempfile::tempdir().expect("temp folder");
    let trash = system_trash();
    let first = temp.path().join("invented-full-bin-0.bin");
    fs::write(&first, vec![0u8; 1024 * 1024]).expect("write first 1 MB file");
    let mut settings = BinSettingsGuard::new(&first);
    settings.set_nuke(Some(0));
    settings.set_max(Some(3));
    let mut guards = Vec::new();
    let mut binned_paths = Vec::new();
    let mut newest_bytes = Vec::new();
    for index in 0..4u8 {
        let path = temp.path().join(format!("invented-full-bin-{index}.bin"));
        let bytes = vec![index.wrapping_add(1); 1024 * 1024];
        fs::write(&path, &bytes).expect("write 1 MB file");
        let can = trash.can_trash(&path);
        let result = trash.trash(&path);
        eprintln!(
            "WINDOWS ANSWER full bin file {index} (1 MB): can_trash={can} result={result:?} original_exists={}{}",
            path.exists(),
            bin_answer_details()
        );
        assert!(can, "full bin must still offer removal for file {index}");
        let binned = match result {
            Ok(Some(path)) => path,
            other => panic!("full bin should recycle newest paper {index}: {other:?}"),
        };
        assert_eq!(fs::read(&binned).expect("newest bytes in bin"), bytes);
        let mut guard = RestoreGuard::new(path.clone());
        guard.remember(binned.clone());
        guards.push(guard);
        binned_paths.push(binned);
        if index == 3 {
            newest_bytes = bytes;
        }
    }
    let newest = &binned_paths[3];
    assert!(
        fs::symlink_metadata(newest).is_ok(),
        "newest paper should be in the Recycle Bin"
    );
    assert_eq!(fs::read(newest).expect("newest paper bytes"), newest_bytes);
    assert!(
        fs::symlink_metadata(partner_path(newest)).is_ok(),
        "newest paper should have its $I partner"
    );
    let surviving = binned_paths
        .iter()
        .filter(|path| fs::symlink_metadata(path).is_ok())
        .count();
    eprintln!(
        "WINDOWS ANSWER full bin: newest={} surviving_own={surviving} of 4{}",
        newest.display(),
        bin_answer_details()
    );
    drop(guards);
}
