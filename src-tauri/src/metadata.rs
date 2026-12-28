//! Vault metadata and readable OCR text stored under `Vault/.ligpit`.
//!
//! Everything in `.ligpit` is treated as untrusted input that may arrive from
//! a synced folder: hashes, relative paths, dates, states and sizes are
//! validated before use. Metadata writes are atomic and durable, replacing
//! only our own record files and never a document.

use crate::fsops::{self, EntryKind};
use crate::paths::is_windows_reserved;
use chrono::NaiveDate;
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use std::cell::Cell;
use std::collections::hash_map::DefaultHasher;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::hash::{Hash, Hasher};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use thiserror::Error;
use unicode_normalization::UnicodeNormalization;

pub const METADATA_VERSION: u32 = 1;
pub const MAX_METADATA_BYTES: u64 = 64 * 1024;
pub const MAX_OCR_BYTES: u64 = 8 * 1024 * 1024;
/// Version of the page code check recorded in an OCR record header.
/// Older records with a missing or smaller version are checked again before
/// their text is used. Version 1 worded readings and found codes stay
/// current; version 1 wordless records without a found code are read again
/// once because an unsure scan used to erase their words.
pub const OCR_CODE_CHECK_VERSION: u32 = 2;
pub const MAX_FIELD_BYTES: usize = 8 * 1024;
pub const REMINDER_STATES: [&str; 4] = ["none", "pending", "snoozed", "done"];
pub const OCR_STATES: [&str; 7] = [
    "queued",
    "running",
    "done",
    "partial",
    "no_text",
    "needs_password",
    "failed",
];

fn default_state() -> String {
    "none".to_string()
}

/// User-entered metadata stored in `Vault/.ligpit/metadata/<sha256>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Metadata {
    pub version: u32,
    pub sha256: String,
    pub last_known_rel_path: String,
    pub store: Option<String>,
    pub item: Option<String>,
    pub date: Option<String>,
    pub due_date: Option<String>,
    pub reminder_note: Option<String>,
    #[serde(default = "default_state")]
    pub state: String,
    pub snoozed_until: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_filed_at"
    )]
    pub filed_at_us: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotated_deg: Option<i32>,
    /// Fields written by a newer Ligpit that this version does not know.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

const MAX_FUTURE_SKEW_US: i64 = 24 * 60 * 60 * 1_000_000;

static ROTATION_GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Short lock that orders a saved turn against a reading finishing at the
/// same time. It is only held for the metadata write or OCR record commit,
/// never for the slow text recognition itself.
pub fn lock_rotation_gate() -> std::sync::MutexGuard<'static, ()> {
    ROTATION_GATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn now_us() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_micros().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
        .max(1)
}

/// Values outside a positive, near-present range are treated as unknown so a
/// damaged or far-future number never stops filing or keeps a paper on top.
fn sanitize_filed_at_us(value: Option<i64>) -> Option<i64> {
    let value = value?;
    if value <= 0 || value > now_us().saturating_add(MAX_FUTURE_SKEW_US) {
        return None;
    }
    Some(value)
}

fn deserialize_filed_at<'de, D>(deserializer: D) -> Result<Option<i64>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_i64()
        .and_then(|raw| sanitize_filed_at_us(Some(raw))))
}

impl Metadata {
    pub fn new(sha256: impl Into<String>, last_known_rel_path: impl Into<String>) -> Self {
        Self {
            version: METADATA_VERSION,
            sha256: sha256.into(),
            last_known_rel_path: last_known_rel_path.into(),
            store: None,
            item: None,
            date: None,
            due_date: None,
            reminder_note: None,
            state: default_state(),
            snoozed_until: None,
            filed_at_us: None,
            rotated_deg: None,
            extra: Default::default(),
        }
    }

    /// The saved turn in degrees clockwise; old records without the field are
    /// upright.
    pub fn rotation_deg(&self) -> i32 {
        self.rotated_deg.unwrap_or(0).rem_euclid(360)
    }

    pub fn set_rotation_deg(&mut self, degrees: i32) {
        self.rotated_deg = Some(degrees.rem_euclid(360));
    }

    /// Whether this record holds anything the person entered or changed.
    pub fn has_user_values(&self) -> bool {
        self.has_filed_details() || self.rotated_deg.is_some()
    }

    /// Whether this record holds details saved by filing, not just a turn.
    pub fn has_filed_details(&self) -> bool {
        self.store.is_some()
            || self.item.is_some()
            || self.date.is_some()
            || self.due_date.is_some()
            || self.reminder_note.is_some()
            || self.snoozed_until.is_some()
            || self.state != "none"
            || self.filed_at_us.is_some()
    }
}

/// Readable OCR text plus its engine and state header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrRecord {
    pub engine: Option<String>,
    pub state: String,
    pub text: String,
}

pub type OcrRecordFull = (OcrRecord, Option<i32>, Option<u32>);

/// Treats an old `done` record with no words as `no_text` without touching
/// the file it was read from.
pub fn normalize_ocr_record(record: &mut OcrRecord) {
    if record.state == "done" && crate::ocr::alnum_count(&record.text) == 0 {
        record.state = "no_text".to_string();
        record.text.clear();
    }
}

/// Whether a saved reading was checked for codes by this version of the check.
pub fn code_check_is_current(version: Option<u32>) -> bool {
    version.is_some_and(|version| version >= OCR_CODE_CHECK_VERSION)
}

/// Whether a saved reading is already current enough to use without reading
/// or checking it again. Version 1 records with words, or with a found code,
/// keep their answer; only version 1 records that lost their words to an
/// unsure scan are read again once.
pub fn code_check_is_current_for(
    version: Option<u32>,
    has_words: bool,
    has_code: Option<bool>,
) -> bool {
    version.is_some_and(|version| {
        version >= OCR_CODE_CHECK_VERSION || (version == 1 && (has_words || has_code == Some(true)))
    })
}

/// Checks a saved record's effective code-check state. Only a version 1
/// wordless record needs its header read for the `has-code` line; a read
/// error keeps it not current so it is read again.
pub fn saved_code_check_is_current(
    vault: &Path,
    sha256: &str,
    version: Option<u32>,
    has_words: bool,
) -> bool {
    if has_words || version != Some(1) {
        return code_check_is_current_for(version, has_words, None);
    }
    let has_code = read_ocr_has_code(vault, sha256).ok().flatten();
    code_check_is_current_for(version, false, has_code)
}

#[derive(Debug, Error)]
pub enum MetadataError {
    #[error("cannot access {}: {}", path.display(), source)]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("refusing symbolic link or junction: {}", path.display())]
    Link { path: PathBuf },
    #[error("expected a directory: {}", path.display())]
    NotDirectory { path: PathBuf },
    #[error("expected a regular file: {}", path.display())]
    NotFile { path: PathBuf },
    #[error("file is too large (limit {} bytes): {}", limit, path.display())]
    TooLarge { path: PathBuf, limit: u64 },
    #[error("corrupt metadata or OCR file {}: {}", path.display(), reason)]
    Corrupt { path: PathBuf, reason: String },
    #[error("unsupported version {} in {}", version, path.display())]
    UnsupportedVersion { path: PathBuf, version: u32 },
    #[error("invalid content hash")]
    InvalidHash,
    #[error("invalid relative path: {reason}")]
    InvalidPath { reason: String },
    #[error("invalid date in {field}")]
    InvalidDate { field: &'static str },
    #[error("invalid state: {state}")]
    InvalidState { state: String },
    #[error("invalid field {field}: {reason}")]
    InvalidField { field: &'static str, reason: String },
    #[error("content hash does not match file name: {}", path.display())]
    HashMismatch { path: PathBuf },
    #[error("metadata not found for {}", path.display())]
    NotFound { path: PathBuf },
    #[error("record already exists: {}", path.display())]
    AlreadyExists { path: PathBuf },
}

#[cfg(debug_assertions)]
fn note_metadata_read() {
    testing::record_metadata_read();
}

#[cfg(debug_assertions)]
fn note_ocr_mark_read() {
    testing::record_ocr_mark_read();
}

#[cfg(not(debug_assertions))]
fn note_ocr_mark_read() {}

#[cfg(not(debug_assertions))]
fn note_metadata_read() {}

#[cfg(debug_assertions)]
#[doc(hidden)]
pub mod testing {
    use std::cell::Cell;
    use std::io;
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};

    type ReplaceHook = Arc<dyn Fn(&Path) -> Option<io::Error> + Send + Sync>;

    thread_local! {
        static METADATA_READS: Cell<usize> = const { Cell::new(0) };
    }
    static OCR_MARK_READS: AtomicUsize = AtomicUsize::new(0);
    static OCR_FULL_READS: AtomicUsize = AtomicUsize::new(0);

    pub(crate) fn note_ocr_full_read() {
        OCR_FULL_READS.fetch_add(1, Ordering::SeqCst);
    }

    pub fn reset_ocr_full_reads() {
        OCR_FULL_READS.store(0, Ordering::SeqCst);
    }

    pub fn ocr_full_reads() -> usize {
        OCR_FULL_READS.load(Ordering::SeqCst)
    }

    pub fn reset_ocr_mark_reads() {
        OCR_MARK_READS.store(0, Ordering::SeqCst);
    }

    pub fn ocr_mark_reads() -> usize {
        OCR_MARK_READS.load(Ordering::SeqCst)
    }

    pub(crate) fn record_ocr_mark_read() {
        OCR_MARK_READS.fetch_add(1, Ordering::SeqCst);
    }

    pub fn reset_reads() {
        METADATA_READS.with(|calls| calls.set(0));
    }

    pub fn read_count() -> usize {
        METADATA_READS.with(|calls| calls.get())
    }

    pub(crate) fn record_metadata_read() {
        METADATA_READS.with(|calls| calls.set(calls.get() + 1));
    }

    fn replace_hook_slot() -> &'static Mutex<Option<ReplaceHook>> {
        static REPLACE_HOOK: OnceLock<Mutex<Option<ReplaceHook>>> = OnceLock::new();
        REPLACE_HOOK.get_or_init(|| Mutex::new(None))
    }

    /// Installs a hook that runs before each record replace, so a test can
    /// refuse a replace with a Windows in-use error or watch overlapping calls.
    pub fn set_replace_hook<F>(hook: F)
    where
        F: Fn(&Path) -> Option<io::Error> + Send + Sync + 'static,
    {
        *replace_hook_slot()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Arc::new(hook));
    }

    pub fn clear_replace_hook() {
        *replace_hook_slot()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    pub(crate) fn replace_fault(path: &Path) -> io::Result<()> {
        let hook = replace_hook_slot()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(hook) = hook {
            if let Some(error) = hook(path) {
                return Err(error);
            }
        }
        Ok(())
    }

    type ReadHook = Arc<dyn Fn(&Path) -> Option<io::Error> + Send + Sync>;

    fn read_hook_slot() -> &'static Mutex<Option<ReadHook>> {
        static READ_HOOK: OnceLock<Mutex<Option<ReadHook>>> = OnceLock::new();
        READ_HOOK.get_or_init(|| Mutex::new(None))
    }

    /// Installs a hook that runs before each saved record read, so a test can
    /// refuse a read for a moment or until the test clears the hook.
    pub fn set_read_hook<F>(hook: F)
    where
        F: Fn(&Path) -> Option<io::Error> + Send + Sync + 'static,
    {
        *read_hook_slot()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Arc::new(hook));
    }

    pub fn clear_read_hook() {
        *read_hook_slot()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    pub(crate) fn read_fault(path: &Path) -> io::Result<()> {
        let hook = read_hook_slot()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(hook) = hook {
            if let Some(error) = hook(path) {
                return Err(error);
            }
        }
        Ok(())
    }
}

#[cfg(debug_assertions)]
fn replace_fault(path: &Path) -> io::Result<()> {
    testing::replace_fault(path)
}

#[cfg(not(debug_assertions))]
fn replace_fault(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(debug_assertions)]
pub(crate) fn record_read_fault(path: &Path) -> io::Result<()> {
    testing::read_fault(path)
}

#[cfg(not(debug_assertions))]
pub(crate) fn record_read_fault(_path: &Path) -> io::Result<()> {
    Ok(())
}

/// A JSON value that refuses repeated keys in any object, so two readers can
/// never see different values in one saved record.
pub(crate) struct UniqueJsonValue(pub(crate) serde_json::Value);

impl<'de> Deserialize<'de> for UniqueJsonValue {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct UniqueValueVisitor;

        impl<'de> Visitor<'de> for UniqueValueVisitor {
            type Value = UniqueJsonValue;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a JSON value with no repeated object fields")
            }

            fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E> {
                Ok(UniqueJsonValue(serde_json::Value::Bool(value)))
            }

            fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
                Ok(UniqueJsonValue(serde_json::Value::Number(value.into())))
            }

            fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
                Ok(UniqueJsonValue(serde_json::Value::Number(value.into())))
            }

            fn visit_f64<E>(self, value: f64) -> Result<Self::Value, E> {
                Ok(UniqueJsonValue(serde_json::Number::from_f64(value).map_or(
                    serde_json::Value::Null,
                    serde_json::Value::Number,
                )))
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
                Ok(UniqueJsonValue(serde_json::Value::String(
                    value.to_string(),
                )))
            }

            fn visit_string<E>(self, value: String) -> Result<Self::Value, E> {
                Ok(UniqueJsonValue(serde_json::Value::String(value)))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(UniqueJsonValue(serde_json::Value::Null))
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(UniqueJsonValue(serde_json::Value::Null))
            }

            fn visit_seq<A>(self, mut access: A) -> Result<Self::Value, A::Error>
            where
                A: SeqAccess<'de>,
            {
                let mut values = Vec::new();
                while let Some(element) = access.next_element::<UniqueJsonValue>()? {
                    values.push(element.0);
                }
                Ok(UniqueJsonValue(serde_json::Value::Array(values)))
            }

            fn visit_map<A>(self, mut access: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut map = serde_json::Map::new();
                while let Some((key, value)) = access.next_entry::<String, UniqueJsonValue>()? {
                    if map.contains_key(&key) {
                        return Err(de::Error::custom("repeated JSON field"));
                    }
                    map.insert(key, value.0);
                }
                Ok(UniqueJsonValue(serde_json::Value::Object(map)))
            }
        }

        deserializer.deserialize_any(UniqueValueVisitor)
    }
}

pub fn metadata_dir(vault: &Path) -> PathBuf {
    vault.join(".ligpit").join("metadata")
}

pub fn ocr_dir(vault: &Path) -> PathBuf {
    vault.join(".ligpit").join("ocr")
}

pub fn metadata_path(vault: &Path, sha256: &str) -> PathBuf {
    metadata_dir(vault).join(format!("{sha256}.json"))
}

pub fn ocr_path(vault: &Path, sha256: &str) -> PathBuf {
    ocr_dir(vault).join(format!("{sha256}.txt"))
}

pub fn is_valid_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

pub fn is_valid_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !bytes[..4].iter().all(u8::is_ascii_digit)
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || !bytes[8..].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    match NaiveDate::parse_from_str(value, "%Y-%m-%d") {
        Ok(date) => date.format("%Y-%m-%d").to_string() == value,
        Err(_) => false,
    }
}

/// Changed time in nanoseconds and size in bytes for one regular file, without
/// following a symbolic link. None when the path is missing, linked or not a file.
pub(crate) fn file_fingerprint(path: &Path) -> Option<(i64, i64)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return None;
    }
    let modified = meta.modified().ok()?;
    let duration = modified.duration_since(UNIX_EPOCH).ok()?;
    Some((
        duration.as_nanos().min(i64::MAX as u128) as i64,
        meta.len() as i64,
    ))
}

pub fn normalize_rel_path(value: &str) -> String {
    value.nfc().collect()
}

/// Compares two Vault-relative paths after Unicode NFC normalization.
pub fn same_rel_path(left: &str, right: &str) -> bool {
    if left == right {
        return true;
    }
    left.nfc().eq(right.nfc())
}

/// The filesystem rules used for Vault-relative paths. The same rules are
/// tested for both systems on every platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathSystem {
    Unix,
    Windows,
}

impl PathSystem {
    pub fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Unix
        }
    }
}

/// Accepts real file names on the given system while rejecting paths that
/// could escape the Vault or point into its hidden store. Absolute paths,
/// `.` and `..`, and the `.ligpit` folder are refused everywhere. Windows also
/// refuses drive and stream colons, names ending in a space or dot (Win32
/// strips those, so `.. ` acts like `..` and `.ligpit.` acts like `.ligpit`),
/// and reserved device names; on Unix those are real file names. Direction
/// controls and line breaks are real file name characters and are accepted
/// everywhere; display code uses [`crate::paths::display_safe`] instead.
pub fn is_valid_rel_path_for(value: &str, system: PathSystem) -> bool {
    let normalized = normalize_rel_path(value);
    if normalized.contains('\0') {
        return false;
    }
    if normalized.starts_with('/') || normalized.starts_with('\\') {
        return false;
    }
    let parts: Vec<&str> = normalized.split(['/', '\\']).collect();
    for part in parts {
        if part.is_empty() || part == "." || part == ".." {
            return false;
        }
        if part.to_lowercase() == ".ligpit" {
            return false;
        }
        if system == PathSystem::Windows
            && (part.contains(':') || part.ends_with([' ', '.']) || is_windows_reserved(part))
        {
            return false;
        }
    }
    true
}

/// Validates a Vault-relative path for the running system.
pub fn is_valid_rel_path(value: &str) -> bool {
    is_valid_rel_path_for(value, PathSystem::current())
}

fn validate_optional_text(field: &'static str, value: Option<&str>) -> Result<(), MetadataError> {
    if let Some(text) = value {
        if text.len() > MAX_FIELD_BYTES || text.contains('\0') {
            return Err(MetadataError::InvalidField {
                field,
                reason: "too long or contains NUL".to_string(),
            });
        }
    }
    Ok(())
}

/// Any state a newer Ligpit saved fits this shape; this version keeps it as
/// written and only sets the four in [`REMINDER_STATES`] itself.
fn is_valid_state(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 32
        && bytes[0].is_ascii_lowercase()
        && bytes[1..]
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || *byte == b'_')
}

fn validate_metadata_fields(metadata: &Metadata) -> Result<(), MetadataError> {
    if metadata.version != METADATA_VERSION {
        return Err(MetadataError::UnsupportedVersion {
            path: PathBuf::new(),
            version: metadata.version,
        });
    }
    if !is_valid_sha256(&metadata.sha256) {
        return Err(MetadataError::InvalidHash);
    }
    if !is_valid_rel_path(&metadata.last_known_rel_path) {
        return Err(MetadataError::InvalidPath {
            reason: "expected a safe relative Vault path".to_string(),
        });
    }
    for (field, value) in [
        ("store", metadata.store.as_deref()),
        ("item", metadata.item.as_deref()),
        ("reminder_note", metadata.reminder_note.as_deref()),
    ] {
        validate_optional_text(field, value)?;
    }
    if let Some(date) = metadata.date.as_deref() {
        if !is_valid_date(date) {
            return Err(MetadataError::InvalidDate { field: "date" });
        }
    }
    if let Some(date) = metadata.due_date.as_deref() {
        if !is_valid_date(date) {
            return Err(MetadataError::InvalidDate { field: "due_date" });
        }
    }
    if let Some(date) = metadata.snoozed_until.as_deref() {
        if !is_valid_date(date) {
            return Err(MetadataError::InvalidDate {
                field: "snoozed_until",
            });
        }
    }
    if !is_valid_state(&metadata.state) {
        return Err(MetadataError::InvalidState {
            state: metadata.state.clone(),
        });
    }
    if let Some(degrees) = metadata.rotated_deg {
        if !matches!(degrees, 0 | 90 | 180 | 270) {
            return Err(MetadataError::InvalidField {
                field: "rotated_deg",
                reason: "expected 0, 90, 180 or 270".to_string(),
            });
        }
    }
    Ok(())
}

fn kind_of(path: &Path) -> Result<Option<EntryKind>, MetadataError> {
    fsops::entry_kind_no_follow(path).map_err(|source| MetadataError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn ensure_real_dir(path: &Path, create: bool) -> Result<bool, MetadataError> {
    match kind_of(path)? {
        Some(EntryKind::Dir) => Ok(true),
        Some(EntryKind::Link) => Err(MetadataError::Link {
            path: path.to_path_buf(),
        }),
        Some(_) => Err(MetadataError::NotDirectory {
            path: path.to_path_buf(),
        }),
        None => {
            if !create {
                return Ok(false);
            }
            match fs::create_dir(path) {
                Ok(()) => Ok(true),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    match kind_of(path)? {
                        Some(EntryKind::Dir) => Ok(true),
                        Some(EntryKind::Link) => Err(MetadataError::Link {
                            path: path.to_path_buf(),
                        }),
                        _ => Err(MetadataError::NotDirectory {
                            path: path.to_path_buf(),
                        }),
                    }
                }
                Err(source) => Err(MetadataError::Io {
                    path: path.to_path_buf(),
                    source,
                }),
            }
        }
    }
}

fn check_ligpit_subdir(
    vault: &Path,
    subdir: &str,
    create: bool,
) -> Result<Option<PathBuf>, MetadataError> {
    match ensure_real_dir(vault, false) {
        Ok(true) => {}
        Ok(false) => return Ok(None),
        Err(error) => return Err(error),
    }
    let ligpit = vault.join(".ligpit");
    if !ensure_real_dir(&ligpit, create)? {
        return Ok(None);
    }
    let dir = ligpit.join(subdir);
    if !ensure_real_dir(&dir, create)? {
        return Ok(None);
    }
    Ok(Some(dir))
}

const RECORD_READ_RETRY_DELAYS: [Duration; 3] = [
    Duration::from_millis(20),
    Duration::from_millis(40),
    Duration::from_millis(80),
];

thread_local! {
    static RECORD_READ_BUDGET_END: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// How long one whole scan may keep waiting for saved records that will not
/// read right now. After that, failures are recorded at once.
pub(crate) const SCAN_RECORD_READ_BUDGET: Duration = Duration::from_millis(500);

pub(crate) struct RecordReadBudgetGuard {
    previous: Option<Instant>,
}

impl Drop for RecordReadBudgetGuard {
    fn drop(&mut self) {
        RECORD_READ_BUDGET_END.with(|slot| slot.set(self.previous));
    }
}

/// Shares one waiting allowance across every record read in a scan. Once the
/// allowance is spent, a failed read returns at once instead of waiting again.
pub(crate) fn start_record_read_budget(budget: Duration) -> RecordReadBudgetGuard {
    let end = Instant::now() + budget;
    let previous = RECORD_READ_BUDGET_END.with(|slot| slot.replace(Some(end)));
    RecordReadBudgetGuard { previous }
}

fn wait_for_retry(delay: Duration) -> bool {
    let mut left = delay;
    while !left.is_zero() {
        if crate::vault::scan_cancelled() {
            return false;
        }
        let step = left.min(Duration::from_millis(5));
        std::thread::sleep(step);
        left -= step;
    }
    !crate::vault::scan_cancelled()
}

fn within_record_read_budget(delay: Duration) -> bool {
    RECORD_READ_BUDGET_END.with(|slot| match slot.get() {
        None => true,
        Some(end) => Instant::now()
            .checked_add(delay)
            .is_some_and(|wake| wake <= end),
    })
}

/// Runs one saved-record read, retrying a short I/O failure a few times like
/// the reminder search does. Errors that prove damage are returned at once.
pub(crate) fn retry_record_read<T, E>(
    mut read: impl FnMut() -> Result<T, E>,
    mut is_io: impl FnMut(&E) -> bool,
) -> Result<T, E> {
    let mut attempt = 0usize;
    loop {
        match read() {
            Ok(value) => return Ok(value),
            Err(error) if attempt < RECORD_READ_RETRY_DELAYS.len() && is_io(&error) => {
                let delay = RECORD_READ_RETRY_DELAYS[attempt];
                if !within_record_read_budget(delay) || !wait_for_retry(delay) {
                    return Err(error);
                }
                attempt += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

fn read_capped(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, MetadataError> {
    retry_record_read(
        || read_capped_once(path, limit),
        |error| matches!(error, MetadataError::Io { .. }),
    )
}

fn read_capped_once(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, MetadataError> {
    record_read_fault(path).map_err(|source| MetadataError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let meta = match fsops::entry_kind_and_metadata_no_follow(path).map_err(|source| {
        MetadataError::Io {
            path: path.to_path_buf(),
            source,
        }
    })? {
        None => return Ok(None),
        Some((EntryKind::Link, _)) => {
            return Err(MetadataError::Link {
                path: path.to_path_buf(),
            })
        }
        Some((EntryKind::File, meta)) => meta,
        Some((_kind, _)) => {
            return Err(MetadataError::NotFile {
                path: path.to_path_buf(),
            })
        }
    };
    if meta.len() > limit {
        return Err(MetadataError::TooLarge {
            path: path.to_path_buf(),
            limit,
        });
    }
    let file = retry_windows_in_use(|| File::open(path)).map_err(|source| MetadataError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| MetadataError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    if bytes.len() as u64 > limit {
        return Err(MetadataError::TooLarge {
            path: path.to_path_buf(),
            limit,
        });
    }
    Ok(Some(bytes))
}

#[cfg(all(test, unix))]
thread_local! {
    static FOLDER_FLUSHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn sync_parent_dir(parent: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        #[cfg(test)]
        FOLDER_FLUSHES.set(FOLDER_FLUSHES.get() + 1);
        let dir = File::open(parent)?;
        match dir.sync_all() {
            Ok(()) => Ok(()),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
                ) || error.raw_os_error() == Some(9) =>
            {
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = parent;
        Ok(())
    }
}

fn temp_sibling(path: &Path) -> PathBuf {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let nonce: u64 = rand::random();
    parent.join(format!(".ligpit-tmp-{}-{nonce:016x}", std::process::id()))
}

const RECORD_LOCK_STRIPES: usize = 64;
const WINDOWS_IN_USE_RETRIES: usize = 4;
const WINDOWS_IN_USE_RETRY_DELAY: Duration = Duration::from_millis(20);

/// One writer at a time for one record path within this app. A bounded stripe
/// table keeps this independent of how many records a long session writes.
fn record_lock(path: &Path) -> MutexGuard<'static, ()> {
    static RECORD_LOCKS: OnceLock<Vec<Mutex<()>>> = OnceLock::new();
    let locks =
        RECORD_LOCKS.get_or_init(|| (0..RECORD_LOCK_STRIPES).map(|_| Mutex::new(())).collect());
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    let index = (hasher.finish() as usize) % RECORD_LOCK_STRIPES;
    locks[index]
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Windows reports another program briefly holding a file as a sharing or
/// lock violation (32 or 33). These codes are not errors `rename` returns on
/// Unix, so tests can inject them on a Mac to check the retry path too.
/// Replacing or opening a file another handle still holds can also answer
/// "access denied" (5). A real refusal only waits out the short retry.
fn windows_in_use(error: &io::Error) -> bool {
    let code = error.raw_os_error();
    fsops::is_windows_sharing_violation_code(code) || (cfg!(windows) && code == Some(5))
}

fn retry_windows_in_use<T>(mut action: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut retries = 0usize;
    loop {
        match action() {
            Ok(value) => return Ok(value),
            Err(error) if retries < WINDOWS_IN_USE_RETRIES && windows_in_use(&error) => {
                retries += 1;
                if !wait_for_retry(WINDOWS_IN_USE_RETRY_DELAY) {
                    return Err(error);
                }
            }
            Err(error) => return Err(error),
        }
    }
}

fn replace_file(temp: &Path, dest: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
        const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
        #[link(name = "kernel32")]
        extern "system" {
            fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
        }
        let from = fsops::windows_extended_path(temp);
        let to = fsops::windows_extended_path(dest);
        let from: Vec<u16> = from
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let to: Vec<u16> = to
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let result = unsafe {
            MoveFileExW(
                from.as_ptr(),
                to.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        fs::rename(temp, dest)
    }
}

/// Writes `bytes` to `path` through a synced hidden temp file and an atomic
/// replacement. Callers must validate any existing file at `path` first.
pub(crate) fn atomic_replace_file(path: &Path, bytes: &[u8]) -> Result<(), MetadataError> {
    let _lock = record_lock(path);
    atomic_replace_file_locked(path, bytes)
}

/// Replaces `path` with `bytes` only when the bytes on disk are still exactly
/// `expected` just before the rename. Writes and syncs the new file first so
/// the check is immediately followed by the replace.
pub(crate) fn atomic_replace_file_if_unchanged(
    path: &Path,
    expected: &[u8],
    bytes: &[u8],
) -> Result<bool, MetadataError> {
    let _lock = record_lock(path);
    let parent = path.parent().ok_or_else(|| MetadataError::Io {
        path: path.to_path_buf(),
        source: io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"),
    })?;
    let mut last_error = None;
    for _ in 0..32 {
        let temp = temp_sibling(path);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = match options.open(&temp) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(source) => return Err(MetadataError::Io { path: temp, source }),
        };
        let write_result = (|| -> io::Result<bool> {
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            match fs::read(path) {
                Ok(current) if current == expected => {}
                Ok(_) => return Ok(false),
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
                Err(error) => return Err(error),
            }
            retry_windows_in_use(|| {
                replace_fault(path)?;
                replace_file(&temp, path)
            })?;
            sync_parent_dir(parent)?;
            Ok(true)
        })();
        match write_result {
            Ok(replaced) => {
                if !replaced {
                    let _ = fs::remove_file(&temp);
                }
                return Ok(replaced);
            }
            Err(source) => {
                let _ = fs::remove_file(&temp);
                last_error = Some(source);
                break;
            }
        }
    }
    Err(MetadataError::Io {
        path: path.to_path_buf(),
        source: last_error
            .unwrap_or_else(|| io::Error::new(io::ErrorKind::AlreadyExists, "no temp file name")),
    })
}

fn atomic_replace_file_locked(path: &Path, bytes: &[u8]) -> Result<(), MetadataError> {
    replace_file_locked(path, bytes, true)
}

/// The new file is always flushed before it takes the old one's place, so a
/// power cut leaves one whole file or the other. Without `flush_folder` it may
/// leave the old one: only for a change that is simply made again.
fn replace_file_locked(path: &Path, bytes: &[u8], flush_folder: bool) -> Result<(), MetadataError> {
    let parent = path.parent().ok_or_else(|| MetadataError::Io {
        path: path.to_path_buf(),
        source: io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"),
    })?;
    let mut last_error = None;
    for _ in 0..32 {
        let temp = temp_sibling(path);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = match options.open(&temp) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(source) => return Err(MetadataError::Io { path: temp, source }),
        };
        let write_result = (|| -> io::Result<()> {
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            retry_windows_in_use(|| {
                replace_fault(path)?;
                replace_file(&temp, path)
            })?;
            if flush_folder {
                sync_parent_dir(parent)?;
            }
            Ok(())
        })();
        match write_result {
            Ok(()) => return Ok(()),
            Err(source) => {
                let _ = fs::remove_file(&temp);
                last_error = Some(source);
                break;
            }
        }
    }
    Err(MetadataError::Io {
        path: path.to_path_buf(),
        source: last_error
            .unwrap_or_else(|| io::Error::new(io::ErrorKind::AlreadyExists, "no temp file name")),
    })
}

fn validate_metadata_for_vault(metadata: &Metadata) -> Result<(), MetadataError> {
    validate_metadata_fields(metadata).map_err(|error| match error {
        MetadataError::UnsupportedVersion { version, .. } => MetadataError::UnsupportedVersion {
            path: PathBuf::new(),
            version,
        },
        other => other,
    })
}

pub fn write_metadata(vault: &Path, metadata: &Metadata) -> Result<(), MetadataError> {
    let mut normalized = metadata.clone();
    normalized.filed_at_us = sanitize_filed_at_us(metadata.filed_at_us);
    validate_metadata_for_vault(&normalized)?;
    if normalized.version != METADATA_VERSION {
        return Err(MetadataError::UnsupportedVersion {
            path: PathBuf::new(),
            version: normalized.version,
        });
    }
    let path = metadata_path(vault, &normalized.sha256);
    let _lock = record_lock(&path);
    check_ligpit_subdir(vault, "metadata", true)?;
    match kind_of(&path)? {
        None => {}
        Some(EntryKind::File) => {
            // Never overwrite a corrupt or newer-version record.
            read_metadata(vault, &normalized.sha256)?;
        }
        Some(EntryKind::Link) => return Err(MetadataError::Link { path: path.clone() }),
        Some(_) => return Err(MetadataError::NotFile { path: path.clone() }),
    }
    let mut bytes =
        serde_json::to_vec_pretty(&normalized).map_err(|error| MetadataError::Corrupt {
            path: path.clone(),
            reason: error.to_string(),
        })?;
    bytes.push(b'\n');
    if bytes.len() as u64 > MAX_METADATA_BYTES {
        return Err(MetadataError::TooLarge {
            path,
            limit: MAX_METADATA_BYTES,
        });
    }
    atomic_replace_file_locked(&path, &bytes)
}

const PENDING_RESTORE_DIR: &str = "pending-restore";
const MAX_PENDING_RESTORE_BYTES: u64 = 2 * MAX_METADATA_BYTES;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PendingRestore {
    version: u32,
    sha256: String,
    /// The saved details this restore replaces. Anything else is newer.
    replaces: Option<String>,
    metadata: Option<Metadata>,
}

/// The hash of the details file now, or None when there is no such file.
fn details_hash(vault: &Path, sha256: &str) -> Result<Option<String>, ()> {
    let path = metadata_path(vault, sha256);
    match fs::symlink_metadata(&path) {
        Ok(_) => fsops::sha256_file(&path).map(Some).map_err(|_| ()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

/// Saves the undo restore that a failed metadata write could not finish.
/// Returns false when it could not be saved, so the caller can avoid asking
/// the person to restart for a repair that will not happen.
pub(crate) fn write_pending_restore(
    vault: &Path,
    sha256: &str,
    metadata: Option<&Metadata>,
) -> bool {
    if !is_valid_sha256(sha256) {
        return false;
    }
    let Some(dir) = (match check_ligpit_subdir(vault, PENDING_RESTORE_DIR, true) {
        Ok(dir) => dir,
        Err(_) => return false,
    }) else {
        return false;
    };
    let Ok(replaces) = details_hash(vault, sha256) else {
        return false;
    };
    let record = PendingRestore {
        version: METADATA_VERSION,
        sha256: sha256.to_string(),
        replaces,
        metadata: metadata.cloned(),
    };
    if let Some(metadata) = &record.metadata {
        if metadata.version != METADATA_VERSION
            || metadata.sha256 != sha256
            || validate_metadata_fields(metadata).is_err()
        {
            return false;
        }
    }
    let Ok(mut bytes) = serde_json::to_vec_pretty(&record) else {
        return false;
    };
    bytes.push(b'\n');
    if bytes.len() as u64 > MAX_PENDING_RESTORE_BYTES {
        return false;
    }
    let target = dir.join(format!("{sha256}.json"));
    match kind_of(&target) {
        Ok(None) => {}
        Ok(Some(EntryKind::File)) => {
            if !valid_pending_restore_record(&target, sha256)
                && keep_aside_broken_record(&target).is_err()
            {
                return false;
            }
        }
        Ok(Some(_)) => {
            if keep_aside_broken_record(&target).is_err() {
                return false;
            }
        }
        Err(_) => return false,
    }
    atomic_replace_file(&target, &bytes).is_ok()
}

fn valid_pending_restore_record(path: &Path, sha256: &str) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.file_type().is_file() || meta.len() > MAX_PENDING_RESTORE_BYTES {
        return false;
    }
    let Ok(Some(bytes)) = read_capped(path, MAX_PENDING_RESTORE_BYTES) else {
        return false;
    };
    let Ok(record) = serde_json::from_slice::<PendingRestore>(&bytes) else {
        return false;
    };
    if record.version != METADATA_VERSION || record.sha256 != sha256 {
        return false;
    }
    if record
        .replaces
        .as_deref()
        .is_some_and(|replaces| !is_valid_sha256(replaces))
    {
        return false;
    }
    if let Some(metadata) = &record.metadata {
        if metadata.version != METADATA_VERSION
            || metadata.sha256 != sha256
            || validate_metadata_fields(metadata).is_err()
        {
            return false;
        }
    }
    true
}

/// Finishes restore records left by an Undo whose details write failed.
/// Malformed or unusable records are left untouched; a valid newer record at
/// the same hash is never overwritten because write_metadata refuses it.
pub fn apply_pending_restores(vault: &Path) {
    let dir = match check_ligpit_subdir(vault, PENDING_RESTORE_DIR, false) {
        Ok(Some(dir)) => dir,
        _ => return,
    };
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(stem) = name.strip_suffix(".json") else {
            continue;
        };
        if !is_valid_sha256(stem) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let Ok(Some(bytes)) = read_capped(&path, MAX_PENDING_RESTORE_BYTES) else {
            continue;
        };
        let Ok(record) = serde_json::from_slice::<PendingRestore>(&bytes) else {
            continue;
        };
        if record.version != METADATA_VERSION || record.sha256 != stem {
            continue;
        }
        let Ok(now) = details_hash(vault, stem) else {
            continue;
        };
        if now != record.replaces {
            // The person filed or changed this paper after the undo.
            let _ = fs::remove_file(&path);
            continue;
        }
        let applied = match &record.metadata {
            Some(metadata) => {
                metadata.version == METADATA_VERSION
                    && metadata.sha256 == stem
                    && validate_metadata_fields(metadata).is_ok()
                    && write_metadata(vault, metadata).is_ok()
            }
            None => remove_metadata(vault, stem).is_ok(),
        };
        if applied {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Removes one metadata record written for a filing. Returns whether a file
/// was removed. Links and non-files are refused like the read and write paths.
pub fn remove_metadata(vault: &Path, sha256: &str) -> Result<bool, MetadataError> {
    if !is_valid_sha256(sha256) {
        return Err(MetadataError::InvalidHash);
    }
    let path = metadata_path(vault, sha256);
    let _lock = record_lock(&path);
    if check_ligpit_subdir(vault, "metadata", false)?.is_none() {
        return Ok(false);
    }
    match kind_of(&path)? {
        None => Ok(false),
        Some(EntryKind::File) => {
            // Never delete a record that cannot be read right now. A damaged
            // or newer record is still removed the way it always was.
            if let Err(error @ MetadataError::Io { .. }) = read_metadata(vault, sha256) {
                return Err(error);
            }
            match retry_windows_in_use(|| fs::remove_file(&path)) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
                Err(source) => {
                    return Err(MetadataError::Io {
                        path: path.clone(),
                        source,
                    })
                }
            }
            if let Some(parent) = path.parent() {
                let _ = sync_parent_dir(parent);
            }
            Ok(true)
        }
        Some(EntryKind::Link) => Err(MetadataError::Link { path }),
        Some(_) => Err(MetadataError::NotFile { path }),
    }
}

/// Removes one saved OCR record for a cleanup path. A record that cannot be
/// read right now is kept; damaged and newer records are removed as before.
pub(crate) fn remove_ocr_record(vault: &Path, sha256: &str) -> Result<bool, MetadataError> {
    if !is_valid_sha256(sha256) {
        return Err(MetadataError::InvalidHash);
    }
    let path = ocr_path(vault, sha256);
    let _lock = record_lock(&path);
    if check_ligpit_subdir(vault, "ocr", false)?.is_none() {
        return Ok(false);
    }
    match kind_of(&path)? {
        None => Ok(false),
        Some(EntryKind::File) => {
            if let Err(error @ MetadataError::Io { .. }) = read_capped(&path, MAX_OCR_BYTES) {
                return Err(error);
            }
            match retry_windows_in_use(|| fs::remove_file(&path)) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
                Err(source) => {
                    return Err(MetadataError::Io {
                        path: path.clone(),
                        source,
                    })
                }
            }
            if let Some(parent) = path.parent() {
                let _ = sync_parent_dir(parent);
            }
            Ok(true)
        }
        Some(EntryKind::Link) => Err(MetadataError::Link { path }),
        Some(_) => Err(MetadataError::NotFile { path }),
    }
}

/// True when a saved record for another content hash still claims this path.
/// Used when a move or rename must wait for an earlier matching pass.
pub fn has_record_for_path(
    vault: &Path,
    rel_path: &str,
    except_sha256: &str,
) -> Result<bool, MetadataError> {
    if check_ligpit_subdir(vault, "metadata", false)?.is_none() {
        return Ok(false);
    }
    let dir = metadata_dir(vault);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(source) => return Err(MetadataError::Io { path: dir, source }),
    };
    let target = normalize_rel_path(rel_path);
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(stem) = name.strip_suffix(".json") else {
            continue;
        };
        if stem == except_sha256 || !is_valid_sha256(stem) {
            continue;
        }
        if let Ok(Some(record)) = read_metadata(vault, stem) {
            if normalize_rel_path(&record.last_known_rel_path) == target {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub fn read_metadata(vault: &Path, sha256: &str) -> Result<Option<Metadata>, MetadataError> {
    note_metadata_read();
    if !is_valid_sha256(sha256) {
        return Err(MetadataError::InvalidHash);
    }
    if check_ligpit_subdir(vault, "metadata", false)?.is_none() {
        return Ok(None);
    }
    let path = metadata_path(vault, sha256);
    let bytes = match read_capped(&path, MAX_METADATA_BYTES)? {
        None => return Ok(None),
        Some(bytes) => bytes,
    };
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|error| MetadataError::Corrupt {
            path: path.clone(),
            reason: error.to_string(),
        })?;
    if let Some(version) = value.get("version").and_then(serde_json::Value::as_u64) {
        if version != u64::from(METADATA_VERSION) {
            return Err(MetadataError::UnsupportedVersion {
                path: path.clone(),
                version: u32::try_from(version).unwrap_or(u32::MAX),
            });
        }
    }
    let metadata: Metadata =
        serde_json::from_value(value).map_err(|error| MetadataError::Corrupt {
            path: path.clone(),
            reason: error.to_string(),
        })?;
    if metadata.version != METADATA_VERSION {
        return Err(MetadataError::UnsupportedVersion {
            path: path.clone(),
            version: metadata.version,
        });
    }
    validate_metadata_fields(&metadata).map_err(|error| match error {
        MetadataError::UnsupportedVersion { version, .. } => MetadataError::UnsupportedVersion {
            path: path.clone(),
            version,
        },
        other => other,
    })?;
    if metadata.sha256 != sha256 {
        return Err(MetadataError::HashMismatch { path });
    }
    let metadata = Metadata {
        filed_at_us: sanitize_filed_at_us(metadata.filed_at_us),
        ..metadata
    };
    Ok(Some(metadata))
}

pub fn migrate_metadata(
    vault: &Path,
    old_sha256: &str,
    new_sha256: &str,
    new_rel_path: &str,
) -> Result<Metadata, MetadataError> {
    if !is_valid_sha256(old_sha256) || !is_valid_sha256(new_sha256) {
        return Err(MetadataError::InvalidHash);
    }
    if !is_valid_rel_path(new_rel_path) {
        return Err(MetadataError::InvalidPath {
            reason: "expected a safe relative Vault path".to_string(),
        });
    }
    let old_path = metadata_path(vault, old_sha256);
    let old = read_metadata(vault, old_sha256)?.ok_or_else(|| MetadataError::NotFound {
        path: old_path.clone(),
    })?;
    if old_sha256 == new_sha256 {
        let mut updated = old;
        updated.last_known_rel_path = new_rel_path.to_string();
        write_metadata(vault, &updated)?;
        return Ok(updated);
    }
    let existing = read_metadata(vault, new_sha256)?;
    if existing.as_ref().is_some_and(Metadata::has_filed_details) {
        return Err(MetadataError::AlreadyExists {
            path: metadata_path(vault, new_sha256),
        });
    }
    let mut migrated = old;
    migrated.sha256 = new_sha256.to_string();
    migrated.last_known_rel_path = new_rel_path.to_string();
    if let Some(existing) = existing {
        if let Some(rotation) = existing.rotated_deg {
            migrated.rotated_deg = Some(rotation);
        }
        for (key, value) in existing.extra {
            migrated.extra.entry(key).or_insert(value);
        }
    }
    write_metadata(vault, &migrated)?;
    // Keep the earlier record so putting the earlier paper back restores its details.
    Ok(migrated)
}

fn validate_engine(engine: Option<&str>) -> Result<Option<String>, MetadataError> {
    match engine {
        None => Ok(None),
        Some(value) => {
            let trimmed = value.trim();
            if trimmed.is_empty() || trimmed == "none" {
                return Ok(None);
            }
            if trimmed.len() > 128
                || trimmed
                    .chars()
                    .any(|ch| ch.is_control() || ch.is_whitespace())
            {
                return Err(MetadataError::InvalidField {
                    field: "engine",
                    reason: "expected a short identifier".to_string(),
                });
            }
            Ok(Some(trimmed.to_string()))
        }
    }
}

/// Removes the old shared code-check cache file. The mark now lives in each
/// OCR record header, so this derived file is no longer written or read.
pub fn remove_legacy_code_check_cache(vault: &Path) {
    let path = ocr_dir(vault).join(".code-checks");
    if matches!(kind_of(&path), Ok(Some(EntryKind::File))) {
        let _ = fs::remove_file(path);
    }
}

const OCR_HEADER_READ_BYTES: usize = 512;

/// The code-check state read from the first bytes of an OCR record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OcrRecordMark {
    /// No record file is present.
    Missing,
    /// The record exists but has no code-check mark.
    Unmarked,
    /// The record header carries this code-check version.
    Checked(u32),
}

/// Reads only the code-check mark from the first bytes of an OCR record.
/// The rest of the record is never read here.
pub fn read_ocr_record_mark(vault: &Path, sha256: &str) -> Result<OcrRecordMark, MetadataError> {
    retry_record_read(
        || read_ocr_record_mark_once(vault, sha256),
        |error| matches!(error, MetadataError::Io { .. }),
    )
}

fn read_ocr_record_mark_once(vault: &Path, sha256: &str) -> Result<OcrRecordMark, MetadataError> {
    if !is_valid_sha256(sha256) {
        return Err(MetadataError::InvalidHash);
    }
    if check_ligpit_subdir(vault, "ocr", false)?.is_none() {
        return Ok(OcrRecordMark::Missing);
    }
    let path = ocr_path(vault, sha256);
    match kind_of(&path)? {
        None => return Ok(OcrRecordMark::Missing),
        Some(EntryKind::File) => {}
        Some(EntryKind::Link) => return Err(MetadataError::Link { path }),
        Some(_) => return Err(MetadataError::NotFile { path }),
    }
    read_ocr_record_mark_file(&path)
}

fn read_ocr_record_mark_file(path: &Path) -> Result<OcrRecordMark, MetadataError> {
    note_ocr_mark_read();
    record_read_fault(path).map_err(|source| MetadataError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut file = File::open(path).map_err(|source| MetadataError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut buffer = [0u8; OCR_HEADER_READ_BYTES];
    let mut len = 0usize;
    while len < buffer.len() {
        match file.read(&mut buffer[len..]) {
            Ok(0) => break,
            Ok(read) => len += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(source) => {
                return Err(MetadataError::Io {
                    path: path.to_path_buf(),
                    source,
                })
            }
        }
    }
    let bytes = &buffer[..len];
    let Some(blank) = bytes
        .windows(2)
        .position(|window| window == b"\n\n")
        .or_else(|| bytes.windows(4).position(|window| window == b"\r\n\r\n"))
    else {
        if len == OCR_HEADER_READ_BYTES && bytes.starts_with(b"engine:") {
            return Err(MetadataError::Corrupt {
                path: path.to_path_buf(),
                reason: "OCR header is too long".to_string(),
            });
        }
        // A record without a header is a legacy plain-text record with no mark.
        return Ok(OcrRecordMark::Unmarked);
    };
    let header = std::str::from_utf8(&bytes[..blank]).map_err(|_| MetadataError::Corrupt {
        path: path.to_path_buf(),
        reason: "OCR header is not valid UTF-8".to_string(),
    })?;
    let mut lines = header
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line));
    let Some(engine_line) = lines.next() else {
        return Ok(OcrRecordMark::Unmarked);
    };
    if engine_line.strip_prefix("engine:").is_none() {
        return Ok(OcrRecordMark::Unmarked);
    }
    let Some(state_line) = lines.next() else {
        return Err(MetadataError::InvalidField {
            field: "state",
            reason: "header is missing a state line".to_string(),
        });
    };
    let Some(value) = state_line.strip_prefix("state:") else {
        return Err(MetadataError::InvalidField {
            field: "state",
            reason: "header is missing a state line".to_string(),
        });
    };
    if !OCR_STATES.contains(&value.trim()) {
        return Err(MetadataError::InvalidState {
            state: value.trim().to_string(),
        });
    }
    let mut next = lines.next();
    if let Some(line) = next {
        if let Some(value) = line.strip_prefix("rotation:") {
            let parsed = value.trim().parse::<i32>().ok();
            if !matches!(parsed, Some(0 | 90 | 180 | 270)) {
                return Err(MetadataError::InvalidField {
                    field: "rotation",
                    reason: "expected 0, 90, 180 or 270".to_string(),
                });
            }
            next = lines.next();
        }
    }
    let Some(line) = next else {
        return Ok(OcrRecordMark::Unmarked);
    };
    let Some(value) = line.strip_prefix("code-check:") else {
        return Ok(OcrRecordMark::Unmarked);
    };
    let parsed = value.trim().parse::<u32>().ok();
    let Some(parsed) = parsed else {
        return Err(MetadataError::InvalidField {
            field: "code-check",
            reason: "expected a check version".to_string(),
        });
    };
    Ok(OcrRecordMark::Checked(parsed))
}

/// Returns the code-check version from the record header, or `None` when no
/// record is present or the record is unmarked.
pub fn read_ocr_code_check(vault: &Path, sha256: &str) -> Result<Option<u32>, MetadataError> {
    Ok(match read_ocr_record_mark(vault, sha256)? {
        OcrRecordMark::Checked(version) => Some(version),
        OcrRecordMark::Missing | OcrRecordMark::Unmarked => None,
    })
}

/// Whether the page code check found at least one readable code. Reads only
/// the first header bytes. Older records without the line return `None`.
pub fn read_ocr_has_code(vault: &Path, sha256: &str) -> Result<Option<bool>, MetadataError> {
    retry_record_read(
        || read_ocr_has_code_once(vault, sha256),
        |error| matches!(error, MetadataError::Io { .. }),
    )
}

fn read_ocr_has_code_once(vault: &Path, sha256: &str) -> Result<Option<bool>, MetadataError> {
    if !is_valid_sha256(sha256) {
        return Err(MetadataError::InvalidHash);
    }
    if matches!(
        read_ocr_record_mark_once(vault, sha256)?,
        OcrRecordMark::Missing | OcrRecordMark::Unmarked
    ) {
        return Ok(None);
    }
    let path = ocr_path(vault, sha256);
    record_read_fault(&path).map_err(|source| MetadataError::Io {
        path: path.clone(),
        source,
    })?;
    let mut file = File::open(&path).map_err(|source| MetadataError::Io {
        path: path.clone(),
        source,
    })?;
    let mut buffer = [0u8; OCR_HEADER_READ_BYTES];
    let mut len = 0usize;
    while len < buffer.len() {
        match file.read(&mut buffer[len..]) {
            Ok(0) => break,
            Ok(read) => len += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(source) => return Err(MetadataError::Io { path, source }),
        }
    }
    let bytes = &buffer[..len];
    let Some(blank) = bytes
        .windows(2)
        .position(|window| window == b"\n\n")
        .or_else(|| bytes.windows(4).position(|window| window == b"\r\n\r\n"))
    else {
        return Ok(None);
    };
    let header = std::str::from_utf8(&bytes[..blank]).map_err(|_| MetadataError::Corrupt {
        path: path.clone(),
        reason: "OCR header is not valid UTF-8".to_string(),
    })?;
    for line in header
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
    {
        if let Some(value) = line.strip_prefix("has-code:") {
            return match value.trim() {
                "yes" => Ok(Some(true)),
                "no" => Ok(Some(false)),
                _ => Err(MetadataError::InvalidField {
                    field: "has-code",
                    reason: "expected yes or no".to_string(),
                }),
            };
        }
    }
    Ok(None)
}

pub fn write_ocr_record(
    vault: &Path,
    sha256: &str,
    record: &OcrRecord,
) -> Result<(), MetadataError> {
    write_ocr_record_with_rotation(vault, sha256, record, None)
}

/// Moves a damaged record to a hidden sibling before a fresh one is written.
/// Hidden names are ignored by the record scans, so the copy stays available
/// for recovery without being mistaken for a live record.
fn keep_aside_broken_record(path: &Path) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "record name is not UTF-8"))?;
    for attempt in 0..64u32 {
        let nonce: u64 = rand::random();
        let name = if attempt == 0 {
            format!(".broken-{file_name}-{nonce:016x}")
        } else {
            format!(".broken-{file_name}-{nonce:016x}-{attempt}")
        };
        let target = parent.join(name);
        if fs::symlink_metadata(&target).is_ok() {
            continue;
        }
        match retry_windows_in_use(|| fs::rename(path, &target)) {
            Ok(()) => {
                let _ = sync_parent_dir(parent);
                return Ok(());
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(source) => return Err(source),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no backup name",
    ))
}

pub fn write_ocr_record_with_rotation(
    vault: &Path,
    sha256: &str,
    record: &OcrRecord,
    rotation: Option<i32>,
) -> Result<(), MetadataError> {
    write_ocr_record_full(vault, sha256, record, rotation, None, None, true)
}

/// Writes an OCR record together with the version of the page code check
/// that cleared its text. The header holds only that version, never a code or
/// a count of secrets.
pub fn write_ocr_record_checked_with_rotation(
    vault: &Path,
    sha256: &str,
    record: &OcrRecord,
    rotation: Option<i32>,
    code_check: Option<u32>,
) -> Result<(), MetadataError> {
    write_ocr_record_full(vault, sha256, record, rotation, code_check, None, true)
}

/// Writes an OCR record with its code-check version and whether a readable
/// code was found. The header holds only yes/no, never a code or its content.
pub fn write_ocr_record_checked_with_qr(
    vault: &Path,
    sha256: &str,
    record: &OcrRecord,
    rotation: Option<i32>,
    code_check: Option<u32>,
    has_code: Option<bool>,
) -> Result<(), MetadataError> {
    write_ocr_record_full(vault, sha256, record, rotation, code_check, has_code, true)
}

/// Saves a reading whose words did not change, only to note that it was
/// checked for codes. If a power cut loses this, the check runs again.
pub(crate) fn write_ocr_record_check_mark(
    vault: &Path,
    sha256: &str,
    record: &OcrRecord,
    rotation: Option<i32>,
    code_check: Option<u32>,
    has_code: Option<bool>,
) -> Result<(), MetadataError> {
    write_ocr_record_full(vault, sha256, record, rotation, code_check, has_code, false)
}

fn write_ocr_record_full(
    vault: &Path,
    sha256: &str,
    record: &OcrRecord,
    rotation: Option<i32>,
    code_check: Option<u32>,
    has_code: Option<bool>,
    flush_folder: bool,
) -> Result<(), MetadataError> {
    if !is_valid_sha256(sha256) {
        return Err(MetadataError::InvalidHash);
    }
    if let Some(degrees) = rotation {
        if !matches!(degrees, 0 | 90 | 180 | 270) {
            return Err(MetadataError::InvalidField {
                field: "rotation",
                reason: "expected 0, 90, 180 or 270".to_string(),
            });
        }
    }
    if !OCR_STATES.contains(&record.state.as_str()) {
        return Err(MetadataError::InvalidState {
            state: record.state.clone(),
        });
    }
    let engine = validate_engine(record.engine.as_deref())?;
    if record.text.len() as u64 > MAX_OCR_BYTES {
        return Err(MetadataError::TooLarge {
            path: ocr_path(vault, sha256),
            limit: MAX_OCR_BYTES,
        });
    }
    let path = ocr_path(vault, sha256);
    let _lock = record_lock(&path);
    check_ligpit_subdir(vault, "ocr", true)?;
    match kind_of(&path)? {
        None => {}
        Some(EntryKind::File) => {
            // Never replace a saved reading that cannot be read right now.
            if let Err(error) = read_capped(&path, MAX_OCR_BYTES) {
                if matches!(error, MetadataError::Io { .. }) {
                    return Err(error);
                }
            }
        }
        Some(EntryKind::Link) => return Err(MetadataError::Link { path: path.clone() }),
        Some(_) => return Err(MetadataError::NotFile { path: path.clone() }),
    }
    let mut out = String::new();
    out.push_str("engine: ");
    out.push_str(engine.as_deref().unwrap_or("none"));
    out.push('\n');
    out.push_str("state: ");
    out.push_str(&record.state);
    out.push('\n');
    if let Some(degrees) = rotation {
        out.push_str("rotation: ");
        out.push_str(&degrees.to_string());
        out.push('\n');
    }
    if let Some(version) = code_check {
        out.push_str("code-check: ");
        out.push_str(&version.to_string());
        out.push('\n');
    }
    if let Some(found) = has_code {
        out.push_str("has-code: ");
        out.push_str(if found { "yes" } else { "no" });
        out.push('\n');
    }
    out.push('\n');
    out.push_str(&record.text);
    if out.len() as u64 > MAX_OCR_BYTES {
        return Err(MetadataError::TooLarge {
            path,
            limit: MAX_OCR_BYTES,
        });
    }
    replace_file_locked(&path, out.as_bytes(), flush_folder)
}

pub fn write_ocr_text(vault: &Path, sha256: &str, text: &str) -> Result<(), MetadataError> {
    write_ocr_text_with_engine(vault, sha256, "", text)
}

pub fn write_ocr_text_with_engine(
    vault: &Path,
    sha256: &str,
    engine: &str,
    text: &str,
) -> Result<(), MetadataError> {
    let state = if text.trim().is_empty() {
        "no_text"
    } else {
        "done"
    };
    write_ocr_record_checked_with_rotation(
        vault,
        sha256,
        &OcrRecord {
            engine: if engine.is_empty() {
                None
            } else {
                Some(engine.to_string())
            },
            state: state.to_string(),
            text: text.to_string(),
        },
        None,
        Some(OCR_CODE_CHECK_VERSION),
    )
}

pub fn write_ocr_state(
    vault: &Path,
    sha256: &str,
    state: &str,
    engine: Option<&str>,
    text: &str,
) -> Result<(), MetadataError> {
    write_ocr_record(
        vault,
        sha256,
        &OcrRecord {
            engine: engine.map(str::to_string),
            state: state.to_string(),
            text: text.to_string(),
        },
    )
}

fn split_header_line(raw: &str) -> Option<(&str, &str)> {
    let index = raw.find('\n')?;
    let line = raw[..index].strip_suffix('\r').unwrap_or(&raw[..index]);
    Some((line, &raw[index + 1..]))
}

/// Leaves out header lines a newer Ligpit may add, so they are never shown as
/// the paper's words. They count only when the blank line that ends every
/// header follows them; otherwise all of it is text.
fn skip_newer_header_lines(rest: &str) -> &str {
    let mut after = rest;
    while let Some((line, next)) = split_header_line(after) {
        if line.is_empty() {
            return after;
        }
        let is_field = line.split_once(": ").is_some_and(|(key, _)| {
            (1..=32).contains(&key.len())
                && key
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'-')
        });
        if !is_field {
            break;
        }
        after = next;
    }
    rest
}

pub fn read_ocr_record(vault: &Path, sha256: &str) -> Result<Option<OcrRecord>, MetadataError> {
    let Some((mut record, _rotation, code_check)) = read_ocr_record_full(vault, sha256)? else {
        return Ok(None);
    };
    if !saved_code_check_is_current(vault, sha256, code_check, !record.text.is_empty())
        && !record.text.is_empty()
        && crate::qr::mentions_secret_sign(&record.text)
    {
        record.engine = None;
        record.state = "queued".to_string();
        record.text.clear();
    }
    Ok(Some(record))
}

pub fn read_ocr_record_with_rotation(
    vault: &Path,
    sha256: &str,
) -> Result<Option<(OcrRecord, Option<i32>)>, MetadataError> {
    Ok(read_ocr_record_full(vault, sha256)?
        .map(|(record, rotation, _code_check)| (record, rotation)))
}

/// Reads an OCR record with its saved turn and code-check version, if any.
#[cfg(debug_assertions)]
fn note_ocr_full_read() {
    testing::note_ocr_full_read();
}

#[cfg(not(debug_assertions))]
fn note_ocr_full_read() {}

pub fn read_ocr_record_full(
    vault: &Path,
    sha256: &str,
) -> Result<Option<OcrRecordFull>, MetadataError> {
    #[cfg(debug_assertions)]
    note_ocr_full_read();
    if !is_valid_sha256(sha256) {
        return Err(MetadataError::InvalidHash);
    }
    if check_ligpit_subdir(vault, "ocr", false)?.is_none() {
        return Ok(None);
    }
    let path = ocr_path(vault, sha256);
    let bytes = match read_capped(&path, MAX_OCR_BYTES)? {
        None => return Ok(None),
        Some(bytes) => bytes,
    };
    let raw = String::from_utf8(bytes).map_err(|_| MetadataError::Corrupt {
        path: path.clone(),
        reason: "OCR text is not valid UTF-8".to_string(),
    })?;
    let mut rest = raw.as_str();
    let mut engine: Option<String> = None;
    let mut state: Option<String> = None;
    let mut rotation: Option<i32> = None;
    let mut code_check: Option<u32> = None;
    let mut saw_header = false;
    if let Some((line, after)) = split_header_line(rest) {
        if let Some(value) = line.strip_prefix("engine:") {
            engine = validate_engine(Some(value))?;
            rest = after;
            saw_header = true;
            let Some((line2, after2)) = split_header_line(rest) else {
                return Err(MetadataError::InvalidField {
                    field: "state",
                    reason: "header is missing a state line".to_string(),
                });
            };
            let Some(value) = line2.strip_prefix("state:") else {
                return Err(MetadataError::InvalidField {
                    field: "state",
                    reason: "header is missing a state line".to_string(),
                });
            };
            let trimmed = value.trim();
            if !OCR_STATES.contains(&trimmed) {
                return Err(MetadataError::InvalidState {
                    state: trimmed.to_string(),
                });
            }
            state = Some(trimmed.to_string());
            rest = after2;
            if let Some((line3, after3)) = split_header_line(rest) {
                if let Some(value) = line3.strip_prefix("rotation:") {
                    let parsed = value.trim().parse::<i32>().ok();
                    if !matches!(parsed, Some(0 | 90 | 180 | 270)) {
                        return Err(MetadataError::InvalidField {
                            field: "rotation",
                            reason: "expected 0, 90, 180 or 270".to_string(),
                        });
                    }
                    rotation = parsed;
                    rest = after3;
                }
            }
            if let Some((line4, after4)) = split_header_line(rest) {
                if let Some(value) = line4.strip_prefix("code-check:") {
                    let parsed = value.trim().parse::<u32>().ok();
                    let Some(parsed) = parsed else {
                        return Err(MetadataError::InvalidField {
                            field: "code-check",
                            reason: "expected a check version".to_string(),
                        });
                    };
                    code_check = Some(parsed);
                    rest = after4;
                }
            }
        }
    }
    if saw_header {
        rest = skip_newer_header_lines(rest);
        if let Some(stripped) = rest.strip_prefix("\r\n") {
            rest = stripped;
        } else if let Some(stripped) = rest.strip_prefix('\n') {
            rest = stripped;
        }
    }
    let state = match state {
        Some(state) => state,
        None if rest.trim().is_empty() => "no_text".to_string(),
        None => "done".to_string(),
    };
    let mut record = OcrRecord {
        engine,
        state,
        text: rest.to_string(),
    };
    normalize_ocr_record(&mut record);
    Ok(Some((record, rotation, code_check)))
}

pub fn read_ocr_text(vault: &Path, sha256: &str) -> Result<Option<String>, MetadataError> {
    Ok(read_ocr_record(vault, sha256)?.map(|record| record.text))
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn a_check_mark_save_flushes_the_file_and_not_the_folder() {
        use super::*;
        let dir = tempfile::tempdir().expect("temp");
        let vault = dir.path();
        std::fs::create_dir_all(vault.join(".ligpit")).expect("folder");
        let hash = "a".repeat(64);
        let record = OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: "Invented line".to_string(),
        };
        let start = FOLDER_FLUSHES.get();
        write_ocr_record(vault, &hash, &record).expect("first save");
        assert_eq!(FOLDER_FLUSHES.get(), start + 1);
        write_ocr_record_check_mark(vault, &hash, &record, None, Some(1), Some(false))
            .expect("mark save");
        assert_eq!(FOLDER_FLUSHES.get(), start + 1);
        let (saved, _, mark) = read_ocr_record_full(vault, &hash)
            .expect("read")
            .expect("record");
        assert_eq!((saved.text.as_str(), mark), ("Invented line", Some(1)));
    }

    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier, Mutex, MutexGuard};
    use std::thread;
    use std::time::{Duration, Instant};

    static HOOK_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn lock_hook_tests() -> MutexGuard<'static, ()> {
        HOOK_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    struct ReplaceHookGuard;

    impl Drop for ReplaceHookGuard {
        fn drop(&mut self) {
            testing::clear_replace_hook();
        }
    }

    fn install_replace_hook<F>(hook: F) -> ReplaceHookGuard
    where
        F: Fn(&Path) -> Option<io::Error> + Send + Sync + 'static,
    {
        testing::set_replace_hook(hook);
        ReplaceHookGuard
    }

    #[test]
    fn a_waiting_undo_never_replaces_details_saved_after_it() {
        let temp = tempfile::tempdir().expect("temp folder");
        let vault = temp.path();
        let sha = "a".repeat(64);
        let mut filed = Metadata::new(&sha, "Receipts/2026/lamp.pdf");
        filed.store = Some("Copper Kettle".to_string());
        let mut newer = filed.clone();
        newer.store = Some("Typed after the undo".to_string());

        for undone in [Some(Metadata::new(&sha, "Inbox/lamp.pdf")), None] {
            write_metadata(vault, &filed).expect("filed details");
            assert!(write_pending_restore(vault, &sha, undone.as_ref()));
            write_metadata(vault, &newer).expect("newer details");

            apply_pending_restores(vault);

            let kept = read_metadata(vault, &sha).expect("read").expect("record");
            assert_eq!(kept.store.as_deref(), Some("Typed after the undo"));
            // The old note is gone, so it cannot come back later either.
            write_metadata(vault, &filed).expect("filed details again");
            apply_pending_restores(vault);
            assert_eq!(
                read_metadata(vault, &sha).unwrap().unwrap().store,
                filed.store
            );
        }
    }

    #[test]
    fn a_waiting_undo_is_finished_when_nothing_changed() {
        let temp = tempfile::tempdir().expect("temp folder");
        let vault = temp.path();
        let sha = "b".repeat(64);
        write_metadata(vault, &Metadata::new(&sha, "Receipts/2026/lamp.pdf")).expect("filed");
        assert!(write_pending_restore(vault, &sha, None));

        apply_pending_restores(vault);

        assert!(read_metadata(vault, &sha).expect("read").is_none());
    }

    #[test]
    fn temporary_sibling_names_fit_one_component() {
        let long = Path::new("Vault/.ligpit/metadata").join(format!("{}.json", "a".repeat(251)));
        for _ in 0..32 {
            let temp = temp_sibling(&long);
            assert_eq!(temp.parent(), long.parent());
            let name = temp.file_name().expect("temporary name").to_string_lossy();
            assert!(name.len() <= 255);
            assert!(name.encode_utf16().count() <= 255);
            assert!(name.starts_with(".ligpit-tmp-"));
        }
    }

    #[test]
    fn record_write_retries_a_brief_windows_in_use_refusal() {
        let _serial = lock_hook_tests();
        let dir = tempfile::tempdir().expect("temp dir");
        let vault = dir.path();
        let sha = "a".repeat(64);
        let mut record = Metadata::new(&sha, "Inbox/paper.png");
        record.store = Some("Old Store".to_string());
        write_metadata(vault, &record).expect("seed record");
        let target = metadata_path(vault, &sha);
        let attempts = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&attempts);
        let hooked = target.clone();
        let _guard = install_replace_hook(move |path| {
            if path != hooked {
                return None;
            }
            if seen.fetch_add(1, Ordering::SeqCst) == 0 {
                Some(io::Error::from_raw_os_error(32))
            } else {
                None
            }
        });
        record.store = Some("New Store".to_string());
        write_metadata(vault, &record).expect("brief refusal is retried");
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        let saved = read_metadata(vault, &sha)
            .expect("read saved record")
            .expect("record exists");
        assert_eq!(saved.store.as_deref(), Some("New Store"));
    }

    #[test]
    fn ocr_record_write_retries_a_brief_windows_in_use_refusal() {
        let _serial = lock_hook_tests();
        let dir = tempfile::tempdir().expect("temp dir");
        let vault = dir.path();
        let sha = "b".repeat(64);
        let record = OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: "FIRST".to_string(),
        };
        write_ocr_record(vault, &sha, &record).expect("seed ocr record");
        let target = ocr_path(vault, &sha);
        let attempts = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&attempts);
        let hooked = target.clone();
        let _guard = install_replace_hook(move |path| {
            if path != hooked {
                return None;
            }
            if seen.fetch_add(1, Ordering::SeqCst) == 0 {
                Some(io::Error::from_raw_os_error(33))
            } else {
                None
            }
        });
        let updated = OcrRecord {
            text: "SECOND".to_string(),
            ..record
        };
        write_ocr_record(vault, &sha, &updated).expect("brief refusal is retried");
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        assert_eq!(
            read_ocr_record(vault, &sha)
                .expect("read ocr record")
                .expect("record exists")
                .text,
            "SECOND"
        );
    }

    #[test]
    fn lasting_windows_in_use_refusal_is_reported_and_keeps_the_old_record() {
        let _serial = lock_hook_tests();
        let dir = tempfile::tempdir().expect("temp dir");
        let vault = dir.path();
        let sha = "c".repeat(64);
        let mut record = Metadata::new(&sha, "Inbox/paper.png");
        record.store = Some("Old Store".to_string());
        write_metadata(vault, &record).expect("seed record");
        let target = metadata_path(vault, &sha);
        let attempts = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&attempts);
        let hooked = target.clone();
        let _guard = install_replace_hook(move |path| {
            if path != hooked {
                return None;
            }
            seen.fetch_add(1, Ordering::SeqCst);
            Some(io::Error::from_raw_os_error(32))
        });
        record.store = Some("New Store".to_string());
        let started = Instant::now();
        let error = write_metadata(vault, &record).expect_err("lasting refusal is reported");
        let elapsed = started.elapsed();
        match error {
            MetadataError::Io { source, .. } => {
                assert_eq!(source.raw_os_error(), Some(32));
            }
            other => panic!("expected io error, got {other}"),
        }
        assert_eq!(attempts.load(Ordering::SeqCst), 5);
        assert!(elapsed >= Duration::from_millis(80));
        assert!(elapsed < Duration::from_secs(1), "retry must stay short");
        let saved = read_metadata(vault, &sha)
            .expect("read saved record")
            .expect("record exists");
        assert_eq!(saved.store.as_deref(), Some("Old Store"));
        let leftovers: Vec<_> = fs::read_dir(metadata_dir(vault))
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
    fn other_replace_errors_are_not_retried() {
        let _serial = lock_hook_tests();
        let dir = tempfile::tempdir().expect("temp dir");
        let vault = dir.path();
        let sha = "d".repeat(64);
        let mut record = Metadata::new(&sha, "Inbox/paper.png");
        record.store = Some("Old Store".to_string());
        write_metadata(vault, &record).expect("seed record");
        let target = metadata_path(vault, &sha);
        let attempts = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&attempts);
        let hooked = target.clone();
        let _guard = install_replace_hook(move |path| {
            if path != hooked {
                return None;
            }
            seen.fetch_add(1, Ordering::SeqCst);
            Some(io::Error::from_raw_os_error(13))
        });
        record.store = Some("New Store".to_string());
        write_metadata(vault, &record).expect_err("permission error is reported");
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        let saved = read_metadata(vault, &sha)
            .expect("read saved record")
            .expect("record exists");
        assert_eq!(saved.store.as_deref(), Some("Old Store"));
    }

    #[test]
    fn one_writer_at_a_time_for_one_record() {
        let _serial = lock_hook_tests();
        let dir = tempfile::tempdir().expect("temp dir");
        let vault = dir.path().to_path_buf();
        let sha = "e".repeat(64);
        let target = metadata_path(&vault, &sha);
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let hook_active = Arc::clone(&active);
        let hook_max = Arc::clone(&max_active);
        let hooked = target.clone();
        let _guard = install_replace_hook(move |path| {
            if path != hooked {
                return None;
            }
            let now = hook_active.fetch_add(1, Ordering::SeqCst) + 1;
            hook_max.fetch_max(now, Ordering::SeqCst);
            thread::sleep(Duration::from_millis(30));
            hook_active.fetch_sub(1, Ordering::SeqCst);
            None
        });
        let barrier = Arc::new(Barrier::new(4));
        let mut handles = Vec::new();
        for index in 0..4 {
            let vault = vault.clone();
            let sha = sha.clone();
            let barrier = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                barrier.wait();
                let mut record = Metadata::new(&sha, format!("Inbox/{index}.png"));
                record.store = Some(format!("Store {index}"));
                write_metadata(&vault, &record).expect("concurrent write succeeds");
            }));
        }
        for handle in handles {
            handle.join().expect("writer thread");
        }
        assert_eq!(max_active.load(Ordering::SeqCst), 1);
        let saved = read_metadata(&vault, &sha)
            .expect("read final record")
            .expect("record exists");
        assert!(saved
            .store
            .as_deref()
            .is_some_and(|store| store.starts_with("Store ")));
    }
}
