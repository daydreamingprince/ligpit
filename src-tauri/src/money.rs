//! Saved money records under `Vault/.ligpit/money`.
//!
//! Each record is a small, untrusted JSON file named by the paper's content
//! hash. Reads and writes use the same strict checks as metadata and QR
//! records: no links, a fixed size limit, atomic replacement, and no error
//! that repeats what was saved in a damaged or newer record.

use crate::amounts::{self, AmountReading};
use crate::fsops::{self, EntryKind};
use crate::metadata;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use thiserror::Error;

/// Version stored in `Vault/.ligpit/money/<sha256>.json`.
pub const MONEY_RECORD_VERSION: u32 = 1;
/// Largest money record that will be read or written.
pub const MAX_MONEY_RECORD_BYTES: u64 = 64 * 1024;
/// Largest saved optional text field.
pub const MAX_FIELD_BYTES: usize = 8 * 1024;
/// Largest number of decimal places a stored amount may use.
pub const MAX_PLACES: u8 = 4;

const WINDOWS_IN_USE_RETRIES: usize = 4;
const WINDOWS_IN_USE_RETRY_DELAY: Duration = Duration::from_millis(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocKind {
    Receipt,
    Bill,
    Invoice,
    PaymentScreenshot,
    Payslip,
    Refund,
    Quotation,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MoneyDirection {
    #[serde(rename = "out")]
    Out,
    #[serde(rename = "in")]
    In,
    #[serde(rename = "notPayment", alias = "not_payment")]
    NotPayment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoneySource {
    Read,
    Typed,
    Backfill,
}

/// Where a saved currency came from, when that matters for later answers.
/// Missing means the currency was read from the paper or typed by a person;
/// both stay fixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CurrencyFrom {
    #[serde(rename = "shop")]
    Shop,
}

/// One saved money record in `Vault/.ligpit/money/<sha256>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoneyRecord {
    pub version: u32,
    pub sha256: String,
    pub last_known_rel_path: String,
    pub doc_kind: DocKind,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind_type: Option<String>,
    #[serde(default)]
    pub total_minor: Option<String>,
    pub places: u8,
    #[serde(default)]
    pub currency: Option<String>,
    /// Set when the currency came only from the shop's remembered answer.
    /// Missing means paper-read or typed, and older records stay valid.
    #[serde(
        rename = "currencyFrom",
        alias = "currency_from",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub currency_from: Option<CurrencyFrom>,
    #[serde(default)]
    pub money_direction: Option<MoneyDirection>,
    pub amount_needs_check: bool,
    pub source: MoneySource,
    /// Whether the amount is fixed by hand. Missing means "yes" for an old
    /// typed record and "no" for a read or backfill record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_typed: Option<bool>,
    /// Whether the currency was chosen by hand. Missing is read the same way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency_typed: Option<bool>,
    /// Fields written by a newer Ligpit that this version does not know.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// Rescales an amount between decimal scales with checked arithmetic. A
/// downward change that drops digits or an upward overflow returns the value
/// only when exact and safe; the caller marks anything lossy for checking.
pub(crate) fn rescaled_total(total: i64, from_places: u8, to_places: u8) -> (Option<String>, bool) {
    if from_places >= to_places {
        let mut divisor = 1i64;
        for _ in 0..from_places.saturating_sub(to_places) {
            let Some(next) = divisor.checked_mul(10) else {
                return (None, true);
            };
            divisor = next;
        }
        let value = total / divisor;
        let lossy = total % divisor != 0;
        (Some(value.to_string()), lossy)
    } else {
        let mut factor = 1i64;
        for _ in 0..to_places.saturating_sub(from_places) {
            let Some(next) = factor.checked_mul(10) else {
                return (None, true);
            };
            factor = next;
        }
        match total.checked_mul(factor) {
            Some(value) => (Some(value.to_string()), false),
            None => (None, true),
        }
    }
}

impl MoneyRecord {
    pub fn new(
        sha256: impl Into<String>,
        last_known_rel_path: impl Into<String>,
        doc_kind: DocKind,
        source: MoneySource,
    ) -> Self {
        Self {
            version: MONEY_RECORD_VERSION,
            sha256: sha256.into(),
            last_known_rel_path: last_known_rel_path.into(),
            doc_kind,
            kind_type: None,
            total_minor: None,
            places: 2,
            currency: None,
            currency_from: None,
            money_direction: None,
            amount_needs_check: false,
            source,
            total_typed: None,
            currency_typed: None,
            extra: Default::default(),
        }
    }

    /// Builds a read record from an amount reading. A guessed or missing
    /// currency is stored in hundredths, and loss or overflow from another
    /// scale adds a check mark.
    pub fn from_reading(
        sha256: impl Into<String>,
        last_known_rel_path: impl Into<String>,
        doc_kind: DocKind,
        reading: &AmountReading,
    ) -> Self {
        Self::from_reading_source(
            sha256,
            last_known_rel_path,
            doc_kind,
            reading,
            MoneySource::Read,
        )
    }

    /// Builds a backfill record with the same rules as [`Self::from_reading`].
    pub fn from_backfill(
        sha256: impl Into<String>,
        last_known_rel_path: impl Into<String>,
        doc_kind: DocKind,
        reading: &AmountReading,
    ) -> Self {
        Self::from_reading_source(
            sha256,
            last_known_rel_path,
            doc_kind,
            reading,
            MoneySource::Backfill,
        )
    }

    fn from_reading_source(
        sha256: impl Into<String>,
        last_known_rel_path: impl Into<String>,
        doc_kind: DocKind,
        reading: &AmountReading,
        source: MoneySource,
    ) -> Self {
        let known_currency = reading.currency.as_deref().and_then(|raw| {
            let trimmed = raw.trim();
            amounts::decimal_places(trimmed).map(|places| (trimmed.to_ascii_uppercase(), places))
        });
        let reading_places = known_currency.as_ref().map_or(2, |(_, places)| *places);
        let currency = if reading.currency_is_guess {
            None
        } else {
            known_currency.as_ref().map(|(code, _)| code.clone())
        };
        let places = if reading.currency_is_guess || known_currency.is_none() {
            2
        } else {
            reading_places
        };
        let (total_minor, scale_changed) = match reading.total_minor {
            Some(value) if places != reading_places => {
                rescaled_total(value, reading_places, places)
            }
            Some(value) => (Some(value.to_string()), false),
            None => (None, false),
        };
        let amount_needs_check = reading.amount_needs_check
            || scale_changed
            || (source == MoneySource::Backfill && currency.is_none());
        Self {
            version: MONEY_RECORD_VERSION,
            sha256: sha256.into(),
            last_known_rel_path: last_known_rel_path.into(),
            doc_kind,
            kind_type: None,
            total_minor,
            places,
            currency,
            currency_from: None,
            money_direction: reading.money_direction.map(MoneyDirection::from),
            amount_needs_check,
            source,
            total_typed: None,
            currency_typed: None,
            extra: Default::default(),
        }
    }

    /// Whether the saved amount was typed or confirmed by a person. Old
    /// typed records without the newer markers count as fixed.
    pub(crate) fn total_is_typed(&self) -> bool {
        self.total_typed
            .unwrap_or(self.source == MoneySource::Typed)
    }

    /// Whether the saved currency was chosen by a person. Old typed records
    /// without the newer markers count as fixed.
    pub(crate) fn currency_is_typed(&self) -> bool {
        self.currency_typed
            .unwrap_or(self.source == MoneySource::Typed)
    }

    /// Whether a newer reading may replace the saved amount or currency.
    pub(crate) fn has_read_fields(&self) -> bool {
        !self.total_is_typed() || !self.currency_is_typed()
    }

    pub fn set_currency(&mut self, currency: Option<&str>) -> Result<(), MoneyError> {
        set_currency(self, currency)
    }

    /// Marks a currency that came only from a shop's remembered answer.
    pub(crate) fn mark_currency_from_shop(&mut self) {
        if self.currency.is_some() && !self.currency_is_typed() {
            self.currency_from = Some(CurrencyFrom::Shop);
        }
    }
}

impl From<amounts::DocumentKind> for DocKind {
    fn from(kind: amounts::DocumentKind) -> Self {
        match kind {
            amounts::DocumentKind::Receipt => Self::Receipt,
            amounts::DocumentKind::Bill => Self::Bill,
            amounts::DocumentKind::Invoice => Self::Invoice,
            amounts::DocumentKind::PaymentScreenshot => Self::PaymentScreenshot,
            amounts::DocumentKind::Payslip => Self::Payslip,
            amounts::DocumentKind::Refund => Self::Refund,
            amounts::DocumentKind::Quotation => Self::Quotation,
            amounts::DocumentKind::Other => Self::Other,
        }
    }
}

impl From<DocKind> for amounts::DocumentKind {
    fn from(kind: DocKind) -> Self {
        match kind {
            DocKind::Receipt => Self::Receipt,
            DocKind::Bill => Self::Bill,
            DocKind::Invoice => Self::Invoice,
            DocKind::PaymentScreenshot => Self::PaymentScreenshot,
            DocKind::Payslip => Self::Payslip,
            DocKind::Refund => Self::Refund,
            DocKind::Quotation => Self::Quotation,
            DocKind::Other => Self::Other,
        }
    }
}

impl From<amounts::MoneyDirection> for MoneyDirection {
    fn from(direction: amounts::MoneyDirection) -> Self {
        match direction {
            amounts::MoneyDirection::Out => Self::Out,
            amounts::MoneyDirection::In => Self::In,
            amounts::MoneyDirection::NotPayment => Self::NotPayment,
        }
    }
}

impl From<MoneyDirection> for amounts::MoneyDirection {
    fn from(direction: MoneyDirection) -> Self {
        match direction {
            MoneyDirection::Out => Self::Out,
            MoneyDirection::In => Self::In,
            MoneyDirection::NotPayment => Self::NotPayment,
        }
    }
}

#[derive(Debug, Error)]
pub enum MoneyError {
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
    #[error("corrupt money record {}: {}", path.display(), reason)]
    Corrupt { path: PathBuf, reason: String },
    #[error("unsupported money record version {} in {}", version, path.display())]
    UnsupportedVersion { path: PathBuf, version: u32 },
    #[error("invalid content hash")]
    InvalidHash,
    #[error("invalid relative path: {reason}")]
    InvalidPath { reason: String },
    #[error("invalid money record field {field}: {reason}")]
    InvalidField { field: &'static str, reason: String },
    #[error("content hash does not match file name: {}", path.display())]
    HashMismatch { path: PathBuf },
    #[error("a typed money record is already saved")]
    WouldReplaceTyped,
    #[error("invalid currency")]
    InvalidCurrency,
    #[error("amount is too large to convert")]
    Overflow,
    #[error("cannot write {}: {source}", path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: metadata::MetadataError,
    },
    #[error("scan was cancelled")]
    Cancelled,
}

/// Older name used by tests and callers that follow the QR store naming.
pub type MoneyStoreError = MoneyError;

pub fn money_dir(vault: &Path) -> PathBuf {
    vault.join(".ligpit").join("money")
}

pub fn record_path(vault: &Path, sha256: &str) -> PathBuf {
    money_dir(vault).join(format!("{sha256}.json"))
}

fn kind_of(path: &Path) -> Result<Option<EntryKind>, MoneyError> {
    fsops::entry_kind_no_follow(path).map_err(|source| MoneyError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn ensure_real_dir(path: &Path, create: bool) -> Result<bool, MoneyError> {
    match kind_of(path)? {
        Some(EntryKind::Dir) => Ok(true),
        Some(EntryKind::Link) => Err(MoneyError::Link {
            path: path.to_path_buf(),
        }),
        Some(_) => Err(MoneyError::NotDirectory {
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
                        Some(EntryKind::Link) => Err(MoneyError::Link {
                            path: path.to_path_buf(),
                        }),
                        _ => Err(MoneyError::NotDirectory {
                            path: path.to_path_buf(),
                        }),
                    }
                }
                Err(source) => Err(MoneyError::Io {
                    path: path.to_path_buf(),
                    source,
                }),
            }
        }
    }
}

fn check_money_subdir(vault: &Path, create: bool) -> Result<Option<PathBuf>, MoneyError> {
    if !ensure_real_dir(vault, false)? {
        return if create {
            Err(MoneyError::NotDirectory {
                path: vault.to_path_buf(),
            })
        } else {
            Ok(None)
        };
    }
    let ligpit = vault.join(".ligpit");
    if !ensure_real_dir(&ligpit, create)? {
        return Ok(None);
    }
    let dir = ligpit.join("money");
    if !ensure_real_dir(&dir, create)? {
        return Ok(None);
    }
    Ok(Some(dir))
}

fn read_capped(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, MoneyError> {
    metadata::retry_record_read(
        || read_capped_once(path, limit),
        |error| matches!(error, MoneyError::Io { .. }),
    )
}

fn read_capped_once(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, MoneyError> {
    metadata::record_read_fault(path).map_err(|source| MoneyError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let meta =
        match fsops::entry_kind_and_metadata_no_follow(path).map_err(|source| MoneyError::Io {
            path: path.to_path_buf(),
            source,
        })? {
            None => return Ok(None),
            Some((EntryKind::Link, _)) => {
                return Err(MoneyError::Link {
                    path: path.to_path_buf(),
                })
            }
            Some((EntryKind::File, meta)) => meta,
            Some((_kind, _)) => {
                return Err(MoneyError::NotFile {
                    path: path.to_path_buf(),
                })
            }
        };
    if meta.len() > limit {
        return Err(MoneyError::TooLarge {
            path: path.to_path_buf(),
            limit,
        });
    }
    let file = File::open(path).map_err(|source| MoneyError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| MoneyError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    if bytes.len() as u64 > limit {
        return Err(MoneyError::TooLarge {
            path: path.to_path_buf(),
            limit,
        });
    }
    Ok(Some(bytes))
}

fn canonical_i64(value: &str) -> Option<i64> {
    let bytes = value.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let negative = bytes[0] == b'-';
    let digits = if negative { &bytes[1..] } else { bytes };
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    if digits.len() > 1 && digits[0] == b'0' {
        return None;
    }
    if negative && digits.len() == 1 && digits[0] == b'0' {
        return None;
    }
    value.parse::<i64>().ok()
}

fn validate_record_fields(record: &MoneyRecord, path: &Path) -> Result<(), MoneyError> {
    if !metadata::is_valid_sha256(&record.sha256) {
        return Err(MoneyError::InvalidHash);
    }
    if record.version != MONEY_RECORD_VERSION {
        return Err(MoneyError::UnsupportedVersion {
            path: path.to_path_buf(),
            version: record.version,
        });
    }
    if !metadata::is_valid_rel_path(&record.last_known_rel_path) {
        return Err(MoneyError::InvalidPath {
            reason: "expected a safe relative Vault path".to_string(),
        });
    }
    let named_fields = [
        "version",
        "sha256",
        "last_known_rel_path",
        "doc_kind",
        "type",
        "total_minor",
        "places",
        "currency",
        "currencyFrom",
        "currency_from",
        "money_direction",
        "amount_needs_check",
        "source",
        "total_typed",
        "currency_typed",
    ];
    if record
        .extra
        .keys()
        .any(|key| named_fields.contains(&key.as_str()))
    {
        return Err(MoneyError::InvalidField {
            field: "extra",
            reason: "unknown fields cannot repeat a named field".to_string(),
        });
    }
    let bad_type = record.kind_type.as_deref().is_some_and(|kind_type| {
        kind_type.is_empty() || kind_type.len() > MAX_FIELD_BYTES || kind_type.contains('\0')
    });
    if bad_type {
        return Err(MoneyError::InvalidField {
            field: "type",
            reason: "expected short text".to_string(),
        });
    }
    let bad_total = record
        .total_minor
        .as_deref()
        .is_some_and(|total| canonical_i64(total).is_none());
    if bad_total {
        return Err(MoneyError::InvalidField {
            field: "total_minor",
            reason: "expected a whole number as text".to_string(),
        });
    }
    if record.places > MAX_PLACES {
        return Err(MoneyError::InvalidField {
            field: "places",
            reason: "expected 0 to 4 decimal places".to_string(),
        });
    }
    let bad_currency_code = record.currency.as_deref().is_some_and(|currency| {
        currency.len() != 3 || !currency.bytes().all(|byte| byte.is_ascii_uppercase())
    });
    if bad_currency_code {
        return Err(MoneyError::InvalidField {
            field: "currency",
            reason: "expected a three-letter uppercase currency code".to_string(),
        });
    }
    if record.currency_from.is_some() && record.currency.is_none() {
        return Err(MoneyError::InvalidField {
            field: "currencyFrom",
            reason: "expected a saved currency".to_string(),
        });
    }
    if let Some(currency) = &record.currency {
        let Some(places) = crate::amounts::decimal_places(currency) else {
            return Err(MoneyError::InvalidField {
                field: "currency",
                reason: "expected a known currency code".to_string(),
            });
        };
        if !record.amount_needs_check && places != record.places {
            return Err(MoneyError::InvalidField {
                field: "places",
                reason: "expected to match the currency".to_string(),
            });
        }
    }
    Ok(())
}

/// Writes a money record atomically. A damaged, newer or typed record is never
/// replaced by a read or backfill record.
pub fn write(vault: &Path, record: &MoneyRecord) -> Result<(), MoneyError> {
    write_record(vault, record, false)
}

/// Puts a previous record back exactly as it was, for Undo and failed filings.
/// This may replace a typed record because the caller is restoring an older
/// answer, not reading or filling in an amount.
pub(crate) fn restore(vault: &Path, record: &MoneyRecord) -> Result<(), MoneyError> {
    write_record(vault, record, true)
}

pub(crate) fn parse_total_minor_text(raw: &str) -> Option<i64> {
    canonical_i64(raw)
}

fn write_record(
    vault: &Path,
    record: &MoneyRecord,
    allow_replace_typed: bool,
) -> Result<(), MoneyError> {
    let path = record_path(vault, &record.sha256);
    validate_record_fields(record, &path)?;
    let Some(_dir) = check_money_subdir(vault, true)? else {
        return Err(MoneyError::NotDirectory {
            path: vault.to_path_buf(),
        });
    };
    match kind_of(&path)? {
        None => {}
        Some(EntryKind::File) => {
            let existing = read(vault, &record.sha256)?;
            let replaces_typed = existing
                .as_ref()
                .is_some_and(|existing| existing.source == MoneySource::Typed)
                && record.source != MoneySource::Typed;
            if replaces_typed && !allow_replace_typed {
                return Err(MoneyError::WouldReplaceTyped);
            }
        }
        Some(EntryKind::Link) => return Err(MoneyError::Link { path }),
        Some(_) => return Err(MoneyError::NotFile { path }),
    }
    let mut bytes = serde_json::to_vec_pretty(record).map_err(|_| MoneyError::Corrupt {
        path: path.clone(),
        reason: "record could not be saved".to_string(),
    })?;
    bytes.push(b'\n');
    if bytes.len() as u64 > MAX_MONEY_RECORD_BYTES {
        return Err(MoneyError::TooLarge {
            path,
            limit: MAX_MONEY_RECORD_BYTES,
        });
    }
    #[cfg(debug_assertions)]
    if testing::take_write_failure(vault, &record.sha256) {
        return Err(MoneyError::Write {
            path: path.clone(),
            source: metadata::MetadataError::Io {
                path,
                source: io::Error::other("invented money write failure"),
            },
        });
    }
    metadata::atomic_replace_file(&path, &bytes).map_err(|source| MoneyError::Write {
        path: path.clone(),
        source,
    })?;
    cache_put_record(vault, record);
    Ok(())
}

/// Reads a money record strictly. Missing files return `None`; damaged files,
/// newer versions, repeated keys and links are errors and never used.
pub fn read(vault: &Path, sha256: &str) -> Result<Option<MoneyRecord>, MoneyError> {
    note_money_read();
    if !metadata::is_valid_sha256(sha256) {
        return Err(MoneyError::InvalidHash);
    }
    if check_money_subdir(vault, false)?.is_none() {
        return Ok(None);
    }
    read_record_file(&record_path(vault, sha256), sha256)
}

fn read_record_file(path: &Path, sha256: &str) -> Result<Option<MoneyRecord>, MoneyError> {
    let bytes = match read_capped(path, MAX_MONEY_RECORD_BYTES)? {
        None => return Ok(None),
        Some(bytes) => bytes,
    };
    let metadata::UniqueJsonValue(value) =
        serde_json::from_slice(&bytes).map_err(|_| MoneyError::Corrupt {
            path: path.to_path_buf(),
            reason: "expected valid JSON with no repeated fields".to_string(),
        })?;
    let Some(object) = value.as_object() else {
        return Err(MoneyError::Corrupt {
            path: path.to_path_buf(),
            reason: "expected a JSON object".to_string(),
        });
    };
    let version = object
        .get("version")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| MoneyError::Corrupt {
            path: path.to_path_buf(),
            reason: "missing or invalid version".to_string(),
        })?;
    if version != u64::from(MONEY_RECORD_VERSION) {
        return Err(MoneyError::UnsupportedVersion {
            path: path.to_path_buf(),
            version: u32::try_from(version).unwrap_or(u32::MAX),
        });
    }
    let record: MoneyRecord = serde_json::from_value(value).map_err(|_| MoneyError::Corrupt {
        path: path.to_path_buf(),
        reason: "record fields do not match version 1".to_string(),
    })?;
    validate_record_fields(&record, path)?;
    if record.sha256 != sha256 {
        return Err(MoneyError::HashMismatch {
            path: path.to_path_buf(),
        });
    }
    Ok(Some(record))
}

fn conflict_copy_hash(name: &str) -> Option<&str> {
    if let Some((base, _)) = name.split_once(".json.sync-conflict-") {
        if metadata::is_valid_sha256(base) {
            return Some(base);
        }
    }
    let stem = name.strip_suffix(".json")?;
    if stem.len() <= 64 {
        return None;
    }
    let hash = stem.get(..64)?;
    if !metadata::is_valid_sha256(hash) {
        return None;
    }
    let rest = &stem[64..];
    let lower = rest.to_ascii_lowercase();
    let is_conflict_copy = lower.contains("conflict")
        || lower.starts_with(" (")
        || lower.starts_with(" -")
        || lower.starts_with('-')
        || lower.starts_with(".sync-conflict");
    if is_conflict_copy {
        Some(hash)
    } else {
        None
    }
}

/// Readable money records plus how many could not be read right now.
/// Damaged records, newer versions and sync conflict copies stay skipped as
/// before; a record that could not be read is counted so callers know the
/// list is partial instead of treating it as missing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MoneyList {
    pub records: Vec<MoneyRecord>,
    pub unread: usize,
    unread_shas: Vec<String>,
}

impl MoneyList {
    fn new(records: Vec<MoneyRecord>, unread_shas: Vec<String>) -> Self {
        let unread = unread_shas.len();
        Self {
            records,
            unread,
            unread_shas,
        }
    }

    pub fn as_slice(&self) -> &[MoneyRecord] {
        &self.records
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub fn is_partial(&self) -> bool {
        self.unread > 0
    }

    pub fn unread_shas(&self) -> &[String] {
        &self.unread_shas
    }

    pub fn into_records(self) -> Vec<MoneyRecord> {
        self.records
    }
}

impl Deref for MoneyList {
    type Target = [MoneyRecord];
    fn deref(&self) -> &Self::Target {
        &self.records
    }
}

impl DerefMut for MoneyList {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.records
    }
}

impl PartialEq<Vec<MoneyRecord>> for MoneyList {
    fn eq(&self, other: &Vec<MoneyRecord>) -> bool {
        self.unread == 0 && self.records == *other
    }
}

impl PartialEq<MoneyList> for Vec<MoneyRecord> {
    fn eq(&self, other: &MoneyList) -> bool {
        other == self
    }
}

impl IntoIterator for MoneyList {
    type Item = MoneyRecord;
    type IntoIter = std::vec::IntoIter<MoneyRecord>;
    fn into_iter(self) -> Self::IntoIter {
        self.records.into_iter()
    }
}

/// Lists every readable money record in hash order, keeping the good ones
/// when another record cannot be read for a moment. Damaged records, newer
/// versions and sync conflict copies are left untouched and skipped so the
/// rest still load.
pub fn list(vault: &Path) -> Result<MoneyList, MoneyError> {
    let Some(dir) = check_money_subdir(vault, false)? else {
        return Ok(MoneyList::new(Vec::new(), Vec::new()));
    };
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(MoneyList::new(Vec::new(), Vec::new()))
        }
        Err(source) => return Err(MoneyError::Io { path: dir, source }),
    };
    let mut records = Vec::new();
    let mut unread_shas = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with('.') || conflict_copy_hash(name).is_some() {
            continue;
        }
        let Some(stem) = name.strip_suffix(".json") else {
            continue;
        };
        if !metadata::is_valid_sha256(stem) {
            continue;
        }
        note_money_read();
        match read_record_file(&dir.join(name), stem) {
            Ok(Some(record)) => records.push(record),
            Ok(None) => {}
            Err(MoneyError::Io { .. }) => unread_shas.push(stem.to_string()),
            Err(_) => {}
        }
    }
    records.sort_by(|left, right| left.sha256.cmp(&right.sha256));
    unread_shas.sort();
    Ok(MoneyList::new(records, unread_shas))
}

const TYPED_ANSWER_AT_FIELD: &str = "typed_at_us";
const DIRECTION_ANSWER_AT_FIELD: &str = "direction_at_us";
const DIRECTION_ANSWER_WAY_FIELD: &str = "direction_way";

#[derive(Clone, PartialEq, Eq)]
struct ChoiceEntry {
    sha256: String,
    currency: String,
    kind_type: Option<String>,
    filed_at_us: Option<i64>,
    typed_at_us: Option<i64>,
    store: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
struct DirectionEntry {
    sha256: String,
    direction: MoneyDirection,
    at_us: i64,
    kind_type: Option<String>,
    store: Option<String>,
}

fn fold_shop_char(ch: char) -> &'static str {
    match ch {
        'a' | 'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => "a",
        'c' | 'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
        'd' | 'ď' | 'đ' => "d",
        'e' | 'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
        'g' | 'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
        'h' | 'ĥ' | 'ħ' => "h",
        'i' | 'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
        'j' | 'ĵ' => "j",
        'k' | 'ķ' => "k",
        'l' | 'ĺ' | 'ļ' | 'ľ' | 'ł' => "l",
        'n' | 'ñ' | 'ń' | 'ņ' | 'ň' => "n",
        'o' | 'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => "o",
        'r' | 'ŕ' | 'ŗ' | 'ř' => "r",
        's' | 'ś' | 'ŝ' | 'ş' | 'š' => "s",
        't' | 'ţ' | 'ť' => "t",
        'u' | 'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
        'w' | 'ŵ' => "w",
        'y' | 'ý' | 'ÿ' | 'ŷ' => "y",
        'z' | 'ź' | 'ż' | 'ž' => "z",
        'ß' => "ss",
        'æ' => "ae",
        'œ' => "oe",
        _ => "",
    }
}

const SHOP_KINDS: &[&str] = &[
    "pharmacy",
    "pharmacies",
    "drugstore",
    "drugstores",
    "chemist",
    "chemists",
    "apothecary",
    "botica",
    "farmacia",
    "bakery",
    "bakeries",
    "bakeshop",
    "patisserie",
    "cafe",
    "cafes",
    "cafeteria",
    "coffee",
    "coffeeshop",
    "espresso",
    "tea",
    "teahouse",
    "restaurant",
    "restaurants",
    "eatery",
    "eateries",
    "diner",
    "diners",
    "bistro",
    "grill",
    "kitchen",
    "carinderia",
    "karinderya",
    "clinic",
    "clinics",
    "medical",
    "hospital",
    "hospitals",
    "dental",
    "dentist",
    "dentists",
    "orthodontist",
    "doctor",
    "doctors",
    "health",
    "healthcare",
    "lab",
    "labs",
    "laboratory",
    "diagnostic",
    "diagnostics",
    "therapy",
    "rehab",
    "veterinary",
    "vet",
    "animal",
    "hardware",
    "hardwares",
    "tools",
    "lumber",
    "construction",
    "builder",
    "builders",
    "optical",
    "optics",
    "optician",
    "optometry",
    "eyewear",
    "eyeglasses",
    "vision",
    "salon",
    "salons",
    "barber",
    "barbershop",
    "spa",
    "spas",
    "nails",
    "beauty",
    "hotel",
    "hotels",
    "motel",
    "inn",
    "hostel",
    "resort",
    "lodge",
    "apartment",
    "apartments",
    "condo",
    "condominium",
    "market",
    "markets",
    "supermarket",
    "minimart",
    "grocery",
    "groceries",
    "mart",
    "shop",
    "shops",
    "store",
    "stores",
    "boutique",
    "boutiques",
    "mall",
    "outlet",
    "outlets",
    "laundry",
    "laundromat",
    "laundries",
    "dryclean",
    "drycleaning",
    "tailor",
    "tailors",
    "tailoring",
    "butcher",
    "butchers",
    "meat",
    "fish",
    "seafood",
    "fruit",
    "fruits",
    "vegetable",
    "vegetables",
    "produce",
    "florist",
    "flowers",
    "flower",
    "bookstore",
    "bookshop",
    "books",
    "stationery",
    "school",
    "schools",
    "academy",
    "tutorial",
    "learning",
    "daycare",
    "electronics",
    "electronic",
    "appliance",
    "appliances",
    "furniture",
    "computer",
    "computers",
    "mobile",
    "phones",
    "phone",
    "auto",
    "automotive",
    "car",
    "cars",
    "motor",
    "motorcycle",
    "garage",
    "tire",
    "tires",
    "towing",
    "carwash",
    "repair",
    "repairs",
    "service",
    "services",
    "center",
    "centre",
    "care",
    "bank",
    "banking",
    "insurance",
    "pawnshop",
    "remittance",
    "gas",
    "gasoline",
    "fuel",
    "petrol",
    "station",
    "gym",
    "fitness",
    "studio",
    "church",
];

fn is_dash_char(ch: char) -> bool {
    matches!(
        ch,
        '-' | '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}'
    )
}

fn is_shop_kind_word(word: &str) -> bool {
    SHOP_KINDS.contains(&word)
}

fn has_shop_kind(words: &[String]) -> bool {
    words.iter().any(|word| is_shop_kind_word(word))
}

fn shop_words(text: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    let mut current = String::new();
    for ch in text.chars().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() {
            let folded = fold_shop_char(ch);
            if folded.is_empty() {
                for lower in ch.to_string().chars().flat_map(char::to_lowercase) {
                    if lower.is_alphanumeric() {
                        current.push(lower);
                    }
                }
            } else {
                current.push_str(folded);
            }
        } else if !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

/// Normalises a shop name so ordinary spelling differences match while
/// genuinely different shops stay apart. Returns `None` when no name remains.
pub(crate) fn shop_key(shop: &str) -> Option<String> {
    let mut text = shop.trim();
    if text.is_empty() {
        return None;
    }
    loop {
        let trimmed = text.trim_end();
        let last = trimmed.chars().last()?;
        let open = match last {
            ')' => '(',
            ']' => '[',
            _ => break,
        };
        let Some(index) = trimmed.rfind(open) else {
            break;
        };
        let before = trimmed[..index].trim_end();
        if before.is_empty() {
            break;
        }
        let inner = &trimmed[index + open.len_utf8()..trimmed.len() - last.len_utf8()];
        if has_shop_kind(&shop_words(inner)) {
            break;
        }
        text = before;
    }
    let mut cut = None;
    for (index, ch) in text.char_indices() {
        if !is_dash_char(ch) {
            continue;
        }
        let before = &text[..index];
        let after = &text[index + ch.len_utf8()..];
        if before.trim().is_empty() || after.trim().is_empty() {
            continue;
        }
        let spaced = before.chars().last().is_some_and(char::is_whitespace)
            || after.chars().next().is_some_and(char::is_whitespace);
        if !spaced || has_shop_kind(&shop_words(after)) {
            continue;
        }
        cut = Some(index);
        break;
    }
    if let Some(index) = cut {
        text = text[..index].trim_end();
    }
    let mut words = shop_words(text);
    while matches!(
        words.last().map(String::as_str),
        Some("inc" | "corp" | "store")
    ) {
        words.pop();
    }
    if words.is_empty() {
        None
    } else {
        Some(words.join(" "))
    }
}

#[derive(Default)]
struct ChoiceCacheState {
    loaded: bool,
    records: HashMap<String, MoneyRecord>,
    entries: HashMap<String, ChoiceEntry>,
    direction_entries: HashMap<String, DirectionEntry>,
    usual_currency: Option<String>,
    shop_currencies: HashMap<String, String>,
    shop_directions: HashMap<String, MoneyDirection>,
    unread_shas: Vec<String>,
    unread_unknown_shop: bool,
    unread_shops: HashSet<String>,
}

impl ChoiceCacheState {
    fn shop_answer_uncertain(&self, shop_key: &str) -> bool {
        self.unread_unknown_shop || self.unread_shops.contains(shop_key)
    }
}

impl ChoiceCacheState {
    fn rebuild_summary(&mut self) {
        let mut ordered: Vec<&ChoiceEntry> = self.entries.values().collect();
        ordered.sort_by(|left, right| {
            let left_at = left.typed_at_us.or(left.filed_at_us);
            let right_at = right.typed_at_us.or(right.filed_at_us);
            right_at
                .cmp(&left_at)
                .then_with(|| right.currency.cmp(&left.currency))
                .then_with(|| right.sha256.cmp(&left.sha256))
        });
        self.usual_currency = ordered.first().map(|entry| entry.currency.clone());
        self.shop_currencies.clear();
        for entry in ordered {
            let Some(shop) = entry.store.as_deref().and_then(shop_key) else {
                continue;
            };
            self.shop_currencies
                .entry(shop)
                .or_insert_with(|| entry.currency.clone());
        }
        let mut ordered_directions: Vec<&DirectionEntry> =
            self.direction_entries.values().collect();
        ordered_directions.sort_by(|left, right| {
            right
                .at_us
                .cmp(&left.at_us)
                .then_with(|| left.sha256.cmp(&right.sha256))
        });
        self.shop_directions.clear();
        for entry in ordered_directions {
            let Some(shop) = entry.store.as_deref().and_then(shop_key) else {
                continue;
            };
            self.shop_directions.entry(shop).or_insert(entry.direction);
        }
    }

    fn put(
        &mut self,
        sha256: &str,
        record: Option<MoneyRecord>,
        entry: Option<ChoiceEntry>,
        direction_entry: Option<DirectionEntry>,
    ) {
        match record {
            Some(record) => {
                if self.records.get(sha256) != Some(&record) {
                    self.records.insert(sha256.to_string(), record);
                }
            }
            None => {
                self.records.remove(sha256);
            }
        }
        let typed_changed = match entry {
            Some(entry) => {
                if self.entries.get(sha256) == Some(&entry) {
                    false
                } else {
                    self.entries.insert(sha256.to_string(), entry);
                    true
                }
            }
            None => self.entries.remove(sha256).is_some(),
        };
        let direction_changed = match direction_entry {
            Some(entry) => {
                if self.direction_entries.get(sha256) == Some(&entry) {
                    false
                } else {
                    self.direction_entries.insert(sha256.to_string(), entry);
                    true
                }
            }
            None => self.direction_entries.remove(sha256).is_some(),
        };
        if typed_changed || direction_changed {
            self.rebuild_summary();
        }
    }
}

pub(crate) struct ChoiceCache {
    root: PathBuf,
    state: Mutex<ChoiceCacheState>,
    changes: AtomicU64,
}

impl ChoiceCache {
    pub(crate) fn empty(root: &Path) -> Arc<Self> {
        Arc::new(Self {
            root: root.to_path_buf(),
            state: Mutex::new(ChoiceCacheState::default()),
            changes: AtomicU64::new(0),
        })
    }

    fn build_state(&self, records: Vec<MoneyRecord>, unread_shas: Vec<String>) -> ChoiceCacheState {
        let mut state = ChoiceCacheState {
            loaded: true,
            ..ChoiceCacheState::default()
        };
        for record in records {
            if let Some(entry) = choice_entry(&self.root, &record) {
                state.entries.insert(record.sha256.clone(), entry);
            }
            if let Some(entry) = direction_entry(&self.root, &record) {
                state.direction_entries.insert(record.sha256.clone(), entry);
            }
            state.records.insert(record.sha256.clone(), record);
        }
        state.rebuild_summary();
        state.unread_shas = unread_shas;
        for sha256 in &state.unread_shas {
            match metadata::read_metadata(&self.root, sha256) {
                Ok(Some(record)) => match record.store.as_deref().and_then(shop_key) {
                    Some(shop) => {
                        state.unread_shops.insert(shop);
                    }
                    None => state.unread_unknown_shop = true,
                },
                _ => state.unread_unknown_shop = true,
            }
        }
        state
    }

    pub(crate) fn clear(&self) {
        self.changes.fetch_add(1, Ordering::SeqCst);
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *state = ChoiceCacheState::default();
    }

    pub(crate) fn load(&self, cancel: Option<&AtomicBool>) -> bool {
        loop {
            if cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
                return false;
            }
            let before = self.changes.load(Ordering::SeqCst);
            let Ok(list) = list(&self.root) else {
                return false;
            };
            let next = self.build_state(list.records, list.unread_shas);
            #[cfg(debug_assertions)]
            testing::pause_choice_cache_load(&self.root, cancel);
            if cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
                return false;
            }
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.loaded {
                return true;
            }
            if self.changes.load(Ordering::SeqCst) != before {
                drop(state);
                continue;
            }
            *state = next;
            return true;
        }
    }

    fn is_loaded(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .loaded
    }

    fn cached_record(&self, sha256: &str) -> Option<MoneyRecord> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !state.loaded {
            return None;
        }
        state.records.get(sha256).cloned()
    }

    pub(crate) fn drop_records(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.loaded {
            state.records.clear();
            state.records.shrink_to_fit();
        }
    }

    fn put_record_cache(
        &self,
        sha256: &str,
        record: Option<MoneyRecord>,
        entry: Option<ChoiceEntry>,
        direction_entry: Option<DirectionEntry>,
    ) {
        self.changes.fetch_add(1, Ordering::SeqCst);
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.loaded {
            state.put(sha256, record, entry, direction_entry);
        }
    }

    fn note_metadata(&self, sha256: &str, filed_at_us: Option<i64>, store: Option<String>) {
        self.changes.fetch_add(1, Ordering::SeqCst);
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !state.loaded {
            return;
        }
        let mut changed = false;
        if let Some(entry) = state.entries.get_mut(sha256) {
            let next_store = store.clone().or_else(|| entry.kind_type.clone());
            if entry.filed_at_us != filed_at_us || entry.store != next_store {
                entry.filed_at_us = filed_at_us;
                entry.store = next_store;
                changed = true;
            }
        }
        if let Some(entry) = state.direction_entries.get_mut(sha256) {
            let next_store = store.or_else(|| entry.kind_type.clone());
            if entry.store != next_store {
                entry.store = next_store;
                changed = true;
            }
        }
        if changed {
            state.rebuild_summary();
        }
    }

    fn refresh(&self, vault: &Path, sha256: &str) {
        if !self.is_loaded() {
            self.changes.fetch_add(1, Ordering::SeqCst);
            return;
        }
        let record = match read(vault, sha256) {
            Ok(Some(record)) => Some(record),
            _ => None,
        };
        let entry = record
            .as_ref()
            .and_then(|record| choice_entry(vault, record));
        let direction_entry = record
            .as_ref()
            .and_then(|record| direction_entry(vault, record));
        self.put_record_cache(sha256, record, entry, direction_entry);
    }

    fn choices(&self, shop: Option<&str>) -> (Option<String>, Option<String>) {
        let wanted_shop = shop.and_then(shop_key);
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !state.loaded {
            return (None, None);
        }
        // An unread record could be a newer usual answer, so that guess waits;
        // a shop it cannot belong to (by its saved details) keeps its answer.
        let usual_currency = if state.unread_shas.is_empty() {
            state.usual_currency.clone()
        } else {
            None
        };
        let shop_currency = wanted_shop.and_then(|wanted| {
            if state.shop_answer_uncertain(&wanted) {
                None
            } else {
                state.shop_currencies.get(&wanted).cloned()
            }
        });
        (shop_currency, usual_currency)
    }

    fn shop_currency_for_key(&self, shop_key: &str) -> Option<String> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !state.loaded || state.shop_answer_uncertain(shop_key) {
            return None;
        }
        state.shop_currencies.get(shop_key).cloned()
    }

    fn shop_currency_is_known(&self, shop_key: &str) -> bool {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.loaded && !state.shop_answer_uncertain(shop_key)
    }

    fn direction_for_key(&self, shop_key: &str) -> Option<MoneyDirection> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !state.loaded || state.shop_answer_uncertain(shop_key) {
            return None;
        }
        state.shop_directions.get(shop_key).copied()
    }
}

static CHOICE_CACHES: Mutex<Option<HashMap<PathBuf, Weak<ChoiceCache>>>> = Mutex::new(None);

pub(crate) fn register_choice_cache(vault: &Path, cache: &Arc<ChoiceCache>) {
    let mut guard = CHOICE_CACHES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard
        .get_or_insert_with(HashMap::new)
        .insert(vault.to_path_buf(), Arc::downgrade(cache));
}

pub(crate) fn unregister_choice_cache(vault: &Path, cache: &Arc<ChoiceCache>) {
    let mut guard = CHOICE_CACHES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(map) = guard.as_mut() else {
        return;
    };
    let same = map
        .get(vault)
        .and_then(Weak::upgrade)
        .is_some_and(|current| Arc::ptr_eq(&current, cache));
    if same {
        map.remove(vault);
    }
}

fn active_choice_cache(vault: &Path) -> Option<Arc<ChoiceCache>> {
    let guard = CHOICE_CACHES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.as_ref()?.get(vault)?.upgrade()
}

pub(crate) fn load_choice_cache(vault: &Path, cancel: Option<&AtomicBool>) -> bool {
    active_choice_cache(vault).is_some_and(|cache| cache.load(cancel))
}

fn choice_entry(root: &Path, record: &MoneyRecord) -> Option<ChoiceEntry> {
    if record.source != MoneySource::Typed {
        return None;
    }
    let currency = record.currency.as_deref()?;
    amounts::decimal_places(currency)?;
    let typed_at_us = typed_answer_time(record)?;
    let metadata = metadata::read_metadata(root, &record.sha256).ok().flatten();
    let filed_at_us = metadata.as_ref().and_then(|value| value.filed_at_us);
    let store = metadata
        .as_ref()
        .and_then(|value| value.store.clone())
        .or_else(|| record.kind_type.clone());
    Some(ChoiceEntry {
        sha256: record.sha256.clone(),
        currency: currency.to_string(),
        kind_type: record.kind_type.clone(),
        filed_at_us,
        typed_at_us: Some(typed_at_us),
        store,
    })
}

pub(crate) fn mark_direction_answer(
    record: &mut MoneyRecord,
    direction: MoneyDirection,
    at_us: i64,
) {
    let way = match direction {
        MoneyDirection::In => "in",
        MoneyDirection::Out => "out",
        MoneyDirection::NotPayment => return,
    };
    record.extra.insert(
        DIRECTION_ANSWER_AT_FIELD.to_string(),
        serde_json::json!(at_us),
    );
    record.extra.insert(
        DIRECTION_ANSWER_WAY_FIELD.to_string(),
        serde_json::json!(way),
    );
}

fn direction_answer(record: &MoneyRecord) -> Option<(MoneyDirection, i64)> {
    let at_us = record.extra.get(DIRECTION_ANSWER_AT_FIELD)?.as_i64()?;
    let direction = match record
        .extra
        .get(DIRECTION_ANSWER_WAY_FIELD)
        .and_then(serde_json::Value::as_str)
    {
        Some("in") => MoneyDirection::In,
        Some("out") => MoneyDirection::Out,
        Some(_) => return None,
        None => match record.money_direction {
            Some(MoneyDirection::In) => MoneyDirection::In,
            Some(MoneyDirection::Out) => MoneyDirection::Out,
            _ => return None,
        },
    };
    Some((direction, at_us))
}

fn direction_entry(root: &Path, record: &MoneyRecord) -> Option<DirectionEntry> {
    if record.source != MoneySource::Typed {
        return None;
    }
    let (direction, at_us) = direction_answer(record)?;
    let metadata = metadata::read_metadata(root, &record.sha256).ok().flatten();
    let store = metadata
        .as_ref()
        .and_then(|value| value.store.clone())
        .or_else(|| record.kind_type.clone());
    Some(DirectionEntry {
        sha256: record.sha256.clone(),
        direction,
        at_us,
        kind_type: record.kind_type.clone(),
        store,
    })
}

pub(crate) fn mark_typed_answer(record: &mut MoneyRecord, at_us: i64) {
    record
        .extra
        .insert(TYPED_ANSWER_AT_FIELD.to_string(), serde_json::json!(at_us));
}

pub(crate) fn clear_typed_answer(record: &mut MoneyRecord) {
    record.extra.remove(TYPED_ANSWER_AT_FIELD);
}

fn typed_answer_time(record: &MoneyRecord) -> Option<i64> {
    record
        .extra
        .get(TYPED_ANSWER_AT_FIELD)
        .and_then(serde_json::Value::as_i64)
}

/// Returns a valid record already loaded for this session, falling back to
/// reading it when the list is absent, has no record, or could not read it.
/// Backfill uses this only for its first cheap skip check and reads the record
/// again under the paper's gates before writing.
pub(crate) fn cached_record_or_read(
    vault: &Path,
    sha256: &str,
) -> Result<Option<MoneyRecord>, MoneyError> {
    if let Some(record) = active_choice_cache(vault).and_then(|cache| cache.cached_record(sha256)) {
        return Ok(Some(record));
    }
    read(vault, sha256)
}

/// Checks a loaded record's path without cloning the whole record.
/// None means the list is absent or has no record for this hash.
pub(crate) fn cached_record_path_matches(
    vault: &Path,
    sha256: &str,
    paths: &[&str],
) -> Option<bool> {
    let cache = active_choice_cache(vault)?;
    let state = cache
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !state.loaded {
        return None;
    }
    let record = state.records.get(sha256)?;
    Some(
        paths
            .iter()
            .any(|path| metadata::same_rel_path(path, &record.last_known_rel_path)),
    )
}

/// Frees the full record copies kept by the choice cache after the startup
/// backfill. Suggestions and later work read the one record they need.
pub(crate) fn drop_choice_cache_records(vault: &Path) {
    if let Some(cache) = active_choice_cache(vault) {
        cache.drop_records();
    }
}

/// The saved record for suggestions, taken from the list read once per
/// session. A scan or folder change clears the list.
pub(crate) fn suggestion_record(vault: &Path, sha256: &str) -> Option<MoneyRecord> {
    let Some(cache) = active_choice_cache(vault) else {
        return read(vault, sha256).ok().flatten();
    };
    match cache.cached_record(sha256) {
        Some(record) => Some(record),
        None => read(vault, sha256).ok().flatten(),
    }
}

/// Drops the saved list of typed currency choices and reloads it when this
/// folder is still open. Called when a scan or a folder change means the list
/// may not match what is on disk.
pub(crate) fn clear_choice_cache(vault: &Path) {
    let Some(cache) = active_choice_cache(vault) else {
        return;
    };
    cache.clear();
    let _ = cache.load(None);
}

fn cache_put_record(vault: &Path, record: &MoneyRecord) {
    let Some(cache) = active_choice_cache(vault) else {
        return;
    };
    let entry = choice_entry(vault, record);
    let direction_entry = direction_entry(vault, record);
    cache.put_record_cache(&record.sha256, Some(record.clone()), entry, direction_entry);
}

fn cache_forget_sha(vault: &Path, sha256: &str) {
    let Some(cache) = active_choice_cache(vault) else {
        return;
    };
    cache.put_record_cache(sha256, None, None, None);
}

/// Updates the shop and filing time kept for a typed record when its paper's
/// saved details change.
pub(crate) fn note_paper_metadata(
    vault: &Path,
    sha256: &str,
    filed_at_us: Option<i64>,
    store: Option<String>,
) {
    let Some(cache) = active_choice_cache(vault) else {
        return;
    };
    cache.note_metadata(sha256, filed_at_us, store);
}

/// Re-reads one paper after Undo or a changed paper moved its details.
pub(crate) fn refresh_cached_choices(vault: &Path, sha256: &str) {
    let Some(cache) = active_choice_cache(vault) else {
        return;
    };
    cache.refresh(vault, sha256);
}

/// The currency chosen most often for this shop and the most recent usual
/// currency, taken only from typed records. Newest typed records win. The
/// list of records is read once per session and kept up to date in memory.
pub(crate) fn typed_currency_choices(
    vault: &Path,
    shop: Option<&str>,
) -> (Option<String>, Option<String>) {
    let Some(cache) = active_choice_cache(vault) else {
        return (None, None);
    };
    cache.choices(shop)
}

/// The remembered answer for a normalized shop key, or `None` when that shop
/// has not been answered or the answer was undone.
pub(crate) fn remembered_shop_currency(vault: &Path, shop_key: &str) -> Option<String> {
    if shop_key.is_empty() {
        return None;
    }
    active_choice_cache(vault).and_then(|cache| cache.shop_currency_for_key(shop_key))
}

/// The newest direction a person gave for a shop, or `None` when no answer
/// was given (or an unread record might belong to this shop).
pub(crate) fn remembered_shop_direction(vault: &Path, shop_key: &str) -> Option<MoneyDirection> {
    if shop_key.is_empty() {
        return None;
    }
    active_choice_cache(vault).and_then(|cache| cache.direction_for_key(shop_key))
}

/// Whether a direction answer on this kind of paper with these words is
/// remembered for the shop. Only receipts, bills and warranties count, and a
/// refund, return, credit note, cash back or reversal stays with its paper.
pub(crate) fn direction_answer_remembered(doc_kind: &str, text: &str) -> bool {
    matches!(doc_kind, "receipt" | "bill" | "warranty")
        && !amounts::names_refund_return_or_reversal(text)
}

/// Makes a reading follow a shop's remembered Money in answer only where the
/// paper itself only has the default money out direction.
pub(crate) fn apply_remembered_direction(
    reading: &mut AmountReading,
    text: &str,
    remembered: Option<MoneyDirection>,
) -> bool {
    if remembered != Some(MoneyDirection::In)
        || reading.money_direction != Some(amounts::MoneyDirection::Out)
        || amounts::has_failed_payment_stamp(text)
    {
        return false;
    }
    reading.money_direction = Some(amounts::MoneyDirection::In);
    true
}

/// False when an unread amount record might belong to this shop, so callers
/// can hold back a decision that relies on knowing its remembered answer.
pub(crate) fn remembered_shop_currency_is_known(vault: &Path, shop_key: &str) -> bool {
    if shop_key.is_empty() {
        return true;
    }
    active_choice_cache(vault).is_none_or(|cache| cache.shop_currency_is_known(shop_key))
}

/// Whether `after` differs from `before` only in values a newer reading may
/// replace. Used so Undo treats an automatic reading refresh as no later
/// hand edit and restores what was there before filing.
pub(crate) fn automatic_reading_change_only(before: &MoneyRecord, after: &MoneyRecord) -> bool {
    if before.source != after.source || !before.has_read_fields() {
        return false;
    }
    if before.total_is_typed() != after.total_is_typed()
        || before.currency_is_typed() != after.currency_is_typed()
    {
        return false;
    }
    if before.total_is_typed() && before.total_minor != after.total_minor {
        return false;
    }
    if before.currency_is_typed() && before.currency != after.currency {
        return false;
    }
    before.version == after.version
        && before.sha256 == after.sha256
        && before.kind_type == after.kind_type
        && before.extra == after.extra
}

/// Applies the newest finished reading to a record that is not wholly typed.
/// Read amounts and currencies are replaced together with the doubt mark;
/// typed values stay fixed, and a chosen paper or shop currency wins.
pub(crate) fn apply_new_reading(
    record: &mut MoneyRecord,
    reading: &AmountReading,
    doc_kind: DocKind,
    shop_currency: Option<&str>,
    reading_from_shop: bool,
) -> bool {
    let total_fixed = record.total_is_typed();
    let currency_fixed = record.currency_is_typed();
    if total_fixed && currency_fixed {
        return false;
    }
    let source = record.source;
    let reading_source = if source == MoneySource::Typed {
        MoneySource::Read
    } else {
        source
    };
    let record_shop_marked = record.currency_from == Some(CurrencyFrom::Shop);
    let mut fresh = MoneyRecord::from_reading_source(
        record.sha256.clone(),
        record.last_known_rel_path.clone(),
        doc_kind,
        reading,
        reading_source,
    );
    fresh.source = source;
    let keep_currency = currency_fixed
        || shop_currency.is_some_and(|code| record.currency.as_deref() == Some(code));
    let mut next_from = if reading_from_shop && fresh.currency.is_some() {
        Some(CurrencyFrom::Shop)
    } else {
        None
    };
    if keep_currency {
        if set_currency(&mut fresh, record.currency.as_deref()).is_err() {
            return false;
        }
        next_from = if record_shop_marked {
            Some(CurrencyFrom::Shop)
        } else {
            None
        };
    }
    if total_fixed {
        let old_places = record.places;
        let new_places = fresh.places;
        if let Some(total) = record.total_minor.as_deref() {
            let Some(value) = canonical_i64(total) else {
                return false;
            };
            if new_places > old_places {
                let Some(factor) = 10i64.checked_pow(u32::from(new_places - old_places)) else {
                    return false;
                };
                let Some(scaled) = value.checked_mul(factor) else {
                    if !record.amount_needs_check {
                        record.amount_needs_check = true;
                        return true;
                    }
                    return false;
                };
                fresh.total_minor = Some(scaled.to_string());
            } else if new_places < old_places {
                let Some(divisor) = 10i64.checked_pow(u32::from(old_places - new_places)) else {
                    return false;
                };
                if value % divisor != 0 {
                    if !record.amount_needs_check {
                        record.amount_needs_check = true;
                        return true;
                    }
                    return false;
                }
                fresh.total_minor = Some((value / divisor).to_string());
            } else {
                fresh.total_minor = Some(value.to_string());
            }
            fresh.places = new_places;
        } else {
            fresh.total_minor = None;
            fresh.places = new_places;
        }
        fresh.amount_needs_check = record.amount_needs_check;
    }
    if source == MoneySource::Typed || fresh.money_direction.is_none() {
        fresh.money_direction = record.money_direction;
    }
    fresh.kind_type = record.kind_type.clone();
    fresh.extra = record.extra.clone();
    fresh.total_typed = record.total_typed;
    fresh.currency_typed = record.currency_typed;
    fresh.currency_from = next_from;
    fresh.source = source;
    if fresh == *record {
        false
    } else {
        *record = fresh;
        true
    }
}

fn windows_in_use(error: &io::Error) -> bool {
    let code = error.raw_os_error();
    fsops::is_windows_sharing_violation_code(code) || (cfg!(windows) && code == Some(5))
}

fn remove_file_retry(path: &Path) -> io::Result<()> {
    let mut retries = 0usize;
    loop {
        match fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(error) if retries < WINDOWS_IN_USE_RETRIES && windows_in_use(&error) => {
                retries += 1;
                std::thread::sleep(WINDOWS_IN_USE_RETRY_DELAY);
            }
            Err(error) => return Err(error),
        }
    }
}

/// Removes a valid money record. Damaged, newer, linked and non-file entries
/// are refused and left exactly as they were.
pub fn remove(vault: &Path, sha256: &str) -> Result<bool, MoneyError> {
    if !metadata::is_valid_sha256(sha256) {
        return Err(MoneyError::InvalidHash);
    }
    if check_money_subdir(vault, false)?.is_none() {
        cache_forget_sha(vault, sha256);
        return Ok(false);
    }
    let path = record_path(vault, sha256);
    match kind_of(&path)? {
        None => {
            cache_forget_sha(vault, sha256);
            Ok(false)
        }
        Some(EntryKind::Link) => Err(MoneyError::Link { path }),
        Some(EntryKind::File) => {
            if read(vault, sha256)?.is_none() {
                cache_forget_sha(vault, sha256);
                return Ok(false);
            }
            match remove_file_retry(&path) {
                Ok(()) => {
                    cache_forget_sha(vault, sha256);
                    Ok(true)
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    cache_forget_sha(vault, sha256);
                    Ok(false)
                }
                Err(source) => Err(MoneyError::Io { path, source }),
            }
        }
        Some(_) => Err(MoneyError::NotFile { path }),
    }
}

/// Removes a record because the last copy of its paper left the Vault,
/// returning the exact bytes so Undo can put the same file back. Unlike
/// [`remove`], damaged and newer records are taken too, while links and
/// non-file entries are refused and left alone.
pub(crate) fn take_for_trash(vault: &Path, sha256: &str) -> Result<Option<Vec<u8>>, MoneyError> {
    if !metadata::is_valid_sha256(sha256) {
        return Err(MoneyError::InvalidHash);
    }
    if check_money_subdir(vault, false)?.is_none() {
        cache_forget_sha(vault, sha256);
        return Ok(None);
    }
    let path = record_path(vault, sha256);
    match kind_of(&path)? {
        None => {
            cache_forget_sha(vault, sha256);
            Ok(None)
        }
        Some(EntryKind::Link) => Err(MoneyError::Link { path }),
        Some(EntryKind::File) => {
            let bytes = fs::read(&path).map_err(|source| MoneyError::Io {
                path: path.clone(),
                source,
            })?;
            match remove_file_retry(&path) {
                Ok(()) => {
                    cache_forget_sha(vault, sha256);
                    Ok(Some(bytes))
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    cache_forget_sha(vault, sha256);
                    Ok(None)
                }
                Err(source) => Err(MoneyError::Io { path, source }),
            }
        }
        Some(_) => Err(MoneyError::NotFile { path }),
    }
}

/// Puts back the exact bytes taken by [`take_for_trash`]. The choice list is
/// updated from the restored file, or forgets the hash if it is damaged.
pub(crate) fn restore_trashed_bytes(
    vault: &Path,
    sha256: &str,
    bytes: &[u8],
) -> Result<(), MoneyError> {
    if !metadata::is_valid_sha256(sha256) {
        return Err(MoneyError::InvalidHash);
    }
    let Some(_dir) = check_money_subdir(vault, true)? else {
        return Err(MoneyError::NotDirectory {
            path: vault.to_path_buf(),
        });
    };
    let path = record_path(vault, sha256);
    match kind_of(&path)? {
        None | Some(EntryKind::File) => {}
        Some(EntryKind::Link) => return Err(MoneyError::Link { path }),
        Some(_) => return Err(MoneyError::NotFile { path }),
    }
    metadata::atomic_replace_file(&path, bytes).map_err(|source| MoneyError::Write {
        path: path.clone(),
        source,
    })?;
    match read_record_file(&path, sha256) {
        Ok(Some(record)) => cache_put_record(vault, &record),
        _ => cache_forget_sha(vault, sha256),
    }
    Ok(())
}

/// Changes a record's currency, rescaling the number with whole-number maths.
///
/// Currencies with 0, 2 or 3 decimal places are exact both ways when the
/// digits fit. If changing to a smaller scale would lose digits, the old
/// number and its old scale are kept, the chosen currency is saved, and the
/// amount is marked to be checked. Any overflow refuses the whole change.
pub fn set_currency(record: &mut MoneyRecord, currency: Option<&str>) -> Result<(), MoneyError> {
    set_currency_impl(record, currency, true)
}

/// Rescales a backfill record to a chosen currency without making it look
/// Makes a shop-filled record follow the shop's current answer. A marked paper
/// or an open unmarked one gets the answer; a paper-read or typed currency is
/// left alone. An amount that would lose digits stays as it is and is marked
/// to be checked. Returns whether the record changed.
pub(crate) fn follow_shop_currency(
    record: &mut MoneyRecord,
    currency: Option<&str>,
) -> Result<bool, MoneyError> {
    if record.currency_is_typed() {
        return Ok(false);
    }
    let before = record.clone();
    match currency {
        Some(raw) => {
            if raw.len() != 3 || !raw.bytes().all(|byte| byte.is_ascii_alphabetic()) {
                return Err(MoneyError::InvalidCurrency);
            }
            let code = raw.to_ascii_uppercase();
            let Some(new_places) = amounts::decimal_places(&code) else {
                return Err(MoneyError::InvalidCurrency);
            };
            if new_places > MAX_PLACES {
                return Err(MoneyError::InvalidCurrency);
            }
            if record.currency_from != Some(CurrencyFrom::Shop) && record.currency.is_some() {
                return Ok(false);
            }
            if record.places > MAX_PLACES {
                return Err(MoneyError::InvalidField {
                    field: "places",
                    reason: "expected 0 to 4 decimal places".to_string(),
                });
            }
            if let Some(total) = record.total_minor.as_deref() {
                let Some(value) = canonical_i64(total) else {
                    return Err(MoneyError::InvalidField {
                        field: "total_minor",
                        reason: "expected a whole number as text".to_string(),
                    });
                };
                let old_places = record.places;
                if new_places > old_places {
                    let Some(factor) = 10i64.checked_pow(u32::from(new_places - old_places)) else {
                        return Err(MoneyError::Overflow);
                    };
                    let Some(scaled) = value.checked_mul(factor) else {
                        return Err(MoneyError::Overflow);
                    };
                    record.total_minor = Some(scaled.to_string());
                } else if new_places < old_places {
                    let Some(divisor) = 10i64.checked_pow(u32::from(old_places - new_places))
                    else {
                        return Err(MoneyError::Overflow);
                    };
                    if value % divisor != 0 {
                        record.amount_needs_check = true;
                        return Ok(*record != before);
                    }
                    record.total_minor = Some((value / divisor).to_string());
                }
                record.places = new_places;
            } else {
                record.places = new_places;
            }
            record.currency = Some(code);
            record.currency_from = Some(CurrencyFrom::Shop);
            if record.currency_typed.is_none() && record.source == MoneySource::Typed {
                record.currency_typed = Some(false);
            }
        }
        None => {
            if record.currency_from != Some(CurrencyFrom::Shop) {
                return Ok(false);
            }
            if record.places > MAX_PLACES {
                return Err(MoneyError::InvalidField {
                    field: "places",
                    reason: "expected 0 to 4 decimal places".to_string(),
                });
            }
            if let Some(total) = record.total_minor.as_deref() {
                let Some(value) = canonical_i64(total) else {
                    return Err(MoneyError::InvalidField {
                        field: "total_minor",
                        reason: "expected a whole number as text".to_string(),
                    });
                };
                let old_places = record.places;
                if old_places > 2 {
                    let Some(divisor) = 10i64.checked_pow(u32::from(old_places - 2)) else {
                        return Err(MoneyError::Overflow);
                    };
                    if value % divisor != 0 {
                        record.amount_needs_check = true;
                        return Ok(*record != before);
                    }
                    record.total_minor = Some((value / divisor).to_string());
                } else if old_places < 2 {
                    let Some(factor) = 10i64.checked_pow(u32::from(2 - old_places)) else {
                        return Err(MoneyError::Overflow);
                    };
                    let Some(scaled) = value.checked_mul(factor) else {
                        return Err(MoneyError::Overflow);
                    };
                    record.total_minor = Some(scaled.to_string());
                }
            }
            record.currency = None;
            record.places = 2;
            record.currency_from = None;
            if record.currency_typed.is_none() && record.source == MoneySource::Typed {
                record.currency_typed = Some(false);
            }
        }
    }
    Ok(*record != before)
}

fn set_currency_impl(
    record: &mut MoneyRecord,
    currency: Option<&str>,
    mark_source_typed: bool,
) -> Result<(), MoneyError> {
    let mut working = record.clone();
    set_currency_inner(&mut working, currency, mark_source_typed)?;
    *record = working;
    Ok(())
}

fn set_currency_inner(
    record: &mut MoneyRecord,
    currency: Option<&str>,
    mark_source_typed: bool,
) -> Result<(), MoneyError> {
    let was_source_typed = record.source == MoneySource::Typed;
    let (new_currency, new_places) = match currency {
        None => (None, 2u8),
        Some(raw) => {
            if raw.len() != 3 || !raw.bytes().all(|byte| byte.is_ascii_alphabetic()) {
                return Err(MoneyError::InvalidCurrency);
            }
            let code = raw.to_ascii_uppercase();
            let Some(places) = amounts::decimal_places(&code) else {
                return Err(MoneyError::InvalidCurrency);
            };
            (Some(code), places)
        }
    };
    if new_places > MAX_PLACES {
        return Err(MoneyError::InvalidCurrency);
    }
    if new_currency.is_none() {
        clear_typed_answer(record);
        if was_source_typed {
            record.currency_typed = Some(false);
        }
    }
    if record.places > MAX_PLACES {
        return Err(MoneyError::InvalidField {
            field: "places",
            reason: "expected 0 to 4 decimal places".to_string(),
        });
    }
    let mark_typed = mark_source_typed && new_currency.is_some();
    if mark_source_typed {
        record.currency_from = None;
    }
    if mark_typed {
        if !was_source_typed && record.total_typed.is_none() {
            record.total_typed = Some(false);
        }
        record.currency_typed = Some(true);
    }
    let Some(total) = record.total_minor.as_deref() else {
        record.currency = new_currency;
        record.places = new_places;
        if mark_typed {
            record.source = MoneySource::Typed;
        }
        return Ok(());
    };
    let Some(value) = canonical_i64(total) else {
        return Err(MoneyError::InvalidField {
            field: "total_minor",
            reason: "expected a whole number as text".to_string(),
        });
    };
    let old_places = record.places;
    if new_places > old_places {
        let Some(factor) = 10i64.checked_pow(u32::from(new_places - old_places)) else {
            return Err(MoneyError::Overflow);
        };
        let Some(scaled) = value.checked_mul(factor) else {
            return Err(MoneyError::Overflow);
        };
        record.total_minor = Some(scaled.to_string());
        record.places = new_places;
        record.currency = new_currency;
        if mark_typed {
            record.source = MoneySource::Typed;
        }
        return Ok(());
    }
    if new_places < old_places {
        let Some(divisor) = 10i64.checked_pow(u32::from(old_places - new_places)) else {
            return Err(MoneyError::Overflow);
        };
        if value % divisor != 0 {
            record.currency = new_currency;
            record.amount_needs_check = true;
            if mark_typed {
                record.source = MoneySource::Typed;
            }
            return Ok(());
        }
        record.total_minor = Some((value / divisor).to_string());
        record.places = new_places;
        record.currency = new_currency;
        if mark_typed {
            record.source = MoneySource::Typed;
        }
        return Ok(());
    }
    record.places = new_places;
    record.currency = new_currency;
    if mark_typed {
        record.source = MoneySource::Typed;
    }
    Ok(())
}

/// Reads, rescales and atomically saves an existing money record.
pub fn set_saved_currency(
    vault: &Path,
    sha256: &str,
    currency: Option<&str>,
) -> Result<Option<MoneyRecord>, MoneyError> {
    let Some(mut record) = read(vault, sha256)? else {
        return Ok(None);
    };
    set_currency(&mut record, currency)?;
    write(vault, &record)?;
    Ok(Some(record))
}

/// Carries a typed money record over when a paper's content changes to a new
/// hash and rel path. The old record is always kept. A read or backfill record
/// is not copied, because it is worked out again from the new paper.
pub fn carry_over(
    vault: &Path,
    old_sha256: &str,
    new_sha256: &str,
    new_rel_path: &str,
) -> Result<Option<MoneyRecord>, MoneyError> {
    carry_over_record(vault, old_sha256, new_sha256, new_rel_path, false)
}

fn carry_over_record(
    vault: &Path,
    old_sha256: &str,
    new_sha256: &str,
    new_rel_path: &str,
    mark_for_check: bool,
) -> Result<Option<MoneyRecord>, MoneyError> {
    if !metadata::is_valid_sha256(old_sha256) || !metadata::is_valid_sha256(new_sha256) {
        return Err(MoneyError::InvalidHash);
    }
    if !metadata::is_valid_rel_path(new_rel_path) {
        return Err(MoneyError::InvalidPath {
            reason: "expected a safe relative Vault path".to_string(),
        });
    }
    let Some(old) = read(vault, old_sha256)? else {
        return Ok(None);
    };
    if old_sha256 == new_sha256 {
        let mut updated = old;
        let mut changed = false;
        if updated.last_known_rel_path != new_rel_path {
            updated.last_known_rel_path = new_rel_path.to_string();
            changed = true;
        }
        if mark_for_check && !updated.amount_needs_check {
            updated.amount_needs_check = true;
            changed = true;
        }
        if changed {
            if crate::vault::scan_cancelled() {
                return Err(MoneyError::Cancelled);
            }
            write(vault, &updated)?;
        }
        return Ok(Some(updated));
    }
    if old.source != MoneySource::Typed {
        return Ok(None);
    }
    let existing = read(vault, new_sha256)?;
    if existing
        .as_ref()
        .is_some_and(|existing| existing.source == MoneySource::Typed)
    {
        return Ok(None);
    }
    let mut copied = old;
    copied.sha256 = new_sha256.to_string();
    copied.last_known_rel_path = new_rel_path.to_string();
    if mark_for_check {
        copied.amount_needs_check = true;
    }
    if crate::vault::scan_cancelled() {
        return Err(MoneyError::Cancelled);
    }
    write(vault, &copied)?;
    Ok(Some(copied))
}

/// Whether two metadata records are the same paper history apart from the
/// content hash and current path. An older Ligpit leaves the earlier record
/// beside the new one after an outside content change.
fn metadata_is_earlier_copy(old: &metadata::Metadata, new: &metadata::Metadata) -> bool {
    let mut old = old.clone();
    let mut new = new.clone();
    old.sha256.clear();
    new.sha256.clear();
    old.last_known_rel_path.clear();
    new.last_known_rel_path.clear();
    old == new
}

/// Conservative check used by recovery: a valid metadata record for another
/// hash whose path matches, or any record that cannot be read safely, means
/// metadata cannot prove who owns the path, so nothing is carried over.
fn metadata_other_owner_blocks_path(
    vault: &Path,
    normalized_rel_path: &str,
    new_sha256: &str,
    new_metadata: &metadata::Metadata,
    known: Option<&HashMap<String, Vec<&metadata::Metadata>>>,
) -> bool {
    if let Some(known) = known {
        let Some(records) = known.get(normalized_rel_path) else {
            return false;
        };
        for record in records {
            if record.sha256 == new_sha256 {
                continue;
            }
            let same_history = metadata_is_earlier_copy(record, new_metadata)
                || (record.filed_at_us.is_some() && record.filed_at_us == new_metadata.filed_at_us);
            if !same_history {
                return true;
            }
        }
        return false;
    }
    let dir = metadata::metadata_dir(vault);
    match fs::symlink_metadata(&dir) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
        Ok(_) => return true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return false,
        Err(_) => return true,
    }
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(_) => return true,
    };
    for entry in entries {
        if crate::vault::scan_cancelled() {
            return true;
        }
        let Ok(entry) = entry else {
            return true;
        };
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(stem) = name.strip_suffix(".json") else {
            continue;
        };
        if stem == new_sha256 || !metadata::is_valid_sha256(stem) {
            continue;
        }
        match metadata::read_metadata(vault, stem) {
            Ok(Some(record)) => {
                let same_history = metadata_is_earlier_copy(&record, new_metadata)
                    || (record.filed_at_us.is_some()
                        && record.filed_at_us == new_metadata.filed_at_us);
                if metadata::normalize_rel_path(&record.last_known_rel_path) == normalized_rel_path
                    && !same_history
                {
                    return true;
                }
            }
            Ok(None) => {}
            Err(_) => return true,
        }
    }
    false
}

/// Reads only money records whose hash is not held by a paper in the Vault.
/// A stable Vault with no orphans opens the money folder to list names but
/// reads no JSON records at all.
fn orphan_money_records(
    vault: &Path,
    present_hashes: &HashSet<&str>,
) -> Result<MoneyList, MoneyError> {
    let Some(dir) = check_money_subdir(vault, false)? else {
        return Ok(MoneyList::new(Vec::new(), Vec::new()));
    };
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(MoneyList::new(Vec::new(), Vec::new()))
        }
        Err(source) => return Err(MoneyError::Io { path: dir, source }),
    };
    let mut records = Vec::new();
    let mut unread_shas = Vec::new();
    for entry in entries.flatten() {
        if crate::vault::scan_cancelled() {
            return Err(MoneyError::Cancelled);
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with('.') || conflict_copy_hash(name).is_some() {
            continue;
        }
        let Some(stem) = name.strip_suffix(".json") else {
            continue;
        };
        if !metadata::is_valid_sha256(stem) || present_hashes.contains(stem) {
            continue;
        }
        note_money_read();
        match read_record_file(&dir.join(name), stem) {
            Ok(Some(record)) => records.push(record),
            Ok(None) => {}
            Err(MoneyError::Io { .. }) => unread_shas.push(stem.to_string()),
            Err(_) => {}
        }
    }
    records.sort_by(|left, right| left.sha256.cmp(&right.sha256));
    unread_shas.sort();
    Ok(MoneyList::new(records, unread_shas))
}

/// Finds money records left behind when an older Ligpit moved details to a
/// new hash but did not move the money record.
///
/// `papers` lists the papers now in the Vault as `(sha256, rel_path)`. A
/// unique typed orphan whose hash is held by no paper and whose path matches
/// exactly one present paper is copied with [`carry_over`]. If two records or
/// two papers could claim the same path, nothing is guessed or changed.
///
/// QR records are deliberately not recovered here. A changed picture at the
/// same path may hold a different code, so moving an old label or details to
/// the new picture could show one person's name on someone else's code. A
/// changed code picture is read afresh and the old record stays untouched;
/// the old label or details is lost, which is the safer loss.
pub fn recover_left_behind(vault: &Path, papers: &[(&str, &str)]) -> Result<MoneyList, MoneyError> {
    recover_left_behind_with_known(vault, papers, None)
}

/// Same recovery with the already loaded metadata records, so opening a
/// large Vault never reads every metadata file again to check one old path.
pub(crate) fn recover_left_behind_with_known(
    vault: &Path,
    papers: &[(&str, &str)],
    known_metadata: Option<&BTreeMap<String, metadata::Metadata>>,
) -> Result<MoneyList, MoneyError> {
    recover_left_behind_inner(vault, papers, known_metadata)
}

fn recover_left_behind_inner(
    vault: &Path,
    papers: &[(&str, &str)],
    known_metadata: Option<&BTreeMap<String, metadata::Metadata>>,
) -> Result<MoneyList, MoneyError> {
    let retry_scan = crate::vault::scan_retry_active();
    let check_cancel = || -> Result<(), MoneyError> {
        if retry_scan && crate::vault::scan_cancelled() {
            Err(MoneyError::Cancelled)
        } else {
            Ok(())
        }
    };
    check_cancel()?;
    let mut present_hashes: HashSet<&str> = HashSet::new();
    for &(sha256, rel_path) in papers {
        if !metadata::is_valid_sha256(sha256) || !metadata::is_valid_rel_path(rel_path) {
            continue;
        }
        present_hashes.insert(sha256);
    }
    let orphaned = orphan_money_records(vault, &present_hashes)?;
    check_cancel()?;
    let unread_shas = orphaned.unread_shas.clone();
    let records = orphaned.records;
    if records.is_empty() {
        return Ok(MoneyList::new(Vec::new(), unread_shas));
    }
    let load_metadata = |sha256: &str| -> Option<metadata::Metadata> {
        if retry_scan {
            metadata::read_metadata(vault, sha256).ok().flatten()
        } else {
            match known_metadata {
                Some(known) => known.get(sha256).cloned(),
                None => metadata::read_metadata(vault, sha256).ok().flatten(),
            }
        }
    };
    let mut unread_paths: HashSet<String> = HashSet::new();
    for sha256 in &unread_shas {
        if let Some(old_metadata) = load_metadata(sha256) {
            unread_paths.insert(metadata::normalize_rel_path(
                &old_metadata.last_known_rel_path,
            ));
        }
    }
    let mut wanted_paths: HashSet<String> = records
        .iter()
        .map(|record| metadata::normalize_rel_path(&record.last_known_rel_path))
        .collect();
    wanted_paths.extend(unread_paths.iter().cloned());
    for record in &records {
        if let Some(old_metadata) = load_metadata(&record.sha256) {
            wanted_paths.insert(metadata::normalize_rel_path(
                &old_metadata.last_known_rel_path,
            ));
        }
    }
    let mut papers_by_path: HashMap<String, Vec<(&str, &str)>> = HashMap::new();
    for &(sha256, rel_path) in papers {
        if !metadata::is_valid_sha256(sha256) || !metadata::is_valid_rel_path(rel_path) {
            continue;
        }
        let key = if wanted_paths.contains(rel_path) {
            rel_path.to_string()
        } else if rel_path.is_ascii() {
            continue;
        } else {
            let normalized = metadata::normalize_rel_path(rel_path);
            if !wanted_paths.contains(&normalized) {
                continue;
            }
            normalized
        };
        let owners = papers_by_path.entry(key).or_default();
        if !owners
            .iter()
            .any(|(existing_sha, _)| *existing_sha == sha256)
        {
            owners.push((sha256, rel_path));
        }
    }
    let mut candidates: BTreeMap<String, Vec<&MoneyRecord>> = BTreeMap::new();
    for record in &records {
        if present_hashes.contains(record.sha256.as_str()) {
            continue;
        }
        let record_key = metadata::normalize_rel_path(&record.last_known_rel_path);
        let key = match papers_by_path.get(&record_key) {
            Some(owners) if owners.len() == 1 => record_key,
            Some(_) => continue,
            None => {
                // v0.1 moves and renames update details but leave money and QR
                // record paths pointing at the old place. Follow the old
                // details record for this same hash when the old path is empty.
                let Some(old_metadata) = load_metadata(&record.sha256) else {
                    continue;
                };
                if !metadata::is_valid_rel_path(&old_metadata.last_known_rel_path) {
                    continue;
                }
                let metadata_key = metadata::normalize_rel_path(&old_metadata.last_known_rel_path);
                if metadata_key == record_key {
                    continue;
                }
                match papers_by_path.get(&metadata_key) {
                    Some(owners) if owners.len() == 1 => metadata_key,
                    _ => continue,
                }
            }
        };
        candidates.entry(key).or_default().push(record);
    }
    let metadata_by_path: Option<HashMap<String, Vec<&metadata::Metadata>>> =
        if retry_scan || candidates.is_empty() {
            None
        } else {
            known_metadata.map(|known| {
                let wanted: HashSet<&str> = candidates.keys().map(String::as_str).collect();
                let mut map: HashMap<String, Vec<&metadata::Metadata>> = HashMap::new();
                for record in known.values() {
                    let normalized = metadata::normalize_rel_path(&record.last_known_rel_path);
                    if wanted.contains(normalized.as_str()) {
                        map.entry(normalized).or_default().push(record);
                    }
                }
                map
            })
        };
    let mut copied = Vec::new();
    for (key, candidates_for_path) in candidates {
        check_cancel()?;
        // An unread record saved for this same path might be the answer to
        // carry over, so hold back only that path until it can be read.
        if unread_paths.contains(&key) {
            continue;
        }
        let Some(owners) = papers_by_path.get(&key) else {
            continue;
        };
        if owners.len() != 1 {
            continue;
        }
        let (new_sha256, new_rel_path) = owners[0];
        let Some(new_metadata) = load_metadata(new_sha256) else {
            continue;
        };
        if metadata::normalize_rel_path(&new_metadata.last_known_rel_path) != key {
            continue;
        }
        let mut compatible: Vec<(&MoneyRecord, Option<std::time::SystemTime>)> = Vec::new();
        for record in candidates_for_path {
            if record.source != MoneySource::Typed {
                continue;
            }
            let old_metadata = if retry_scan {
                match metadata::read_metadata(vault, &record.sha256) {
                    Ok(metadata) => metadata,
                    Err(_) => {
                        check_cancel()?;
                        continue;
                    }
                }
            } else {
                match known_metadata {
                    Some(known) => known.get(&record.sha256).cloned(),
                    None => match metadata::read_metadata(vault, &record.sha256) {
                        Ok(metadata) => metadata,
                        Err(_) => continue,
                    },
                }
            };
            let modified = if let Some(old_metadata) = &old_metadata {
                if metadata::normalize_rel_path(&old_metadata.last_known_rel_path) != key
                    || !metadata_is_earlier_copy(old_metadata, &new_metadata)
                {
                    continue;
                }
                fs::metadata(metadata::metadata_path(vault, &record.sha256))
                    .and_then(|meta| meta.modified())
                    .ok()
            } else {
                None
            };
            compatible.push((record, modified));
        }
        let record = match compatible.len() {
            0 => continue,
            1 => compatible[0].0,
            _ => {
                let mut newest: Option<std::time::SystemTime> = None;
                let mut newest_record = None;
                let mut tied = false;
                for (candidate, modified) in &compatible {
                    let Some(modified) = modified else {
                        tied = true;
                        break;
                    };
                    match newest {
                        None => {
                            newest = Some(*modified);
                            newest_record = Some(*candidate);
                        }
                        Some(current) if *modified > current => {
                            newest = Some(*modified);
                            newest_record = Some(*candidate);
                            tied = false;
                        }
                        Some(current) if *modified == current => tied = true,
                        _ => {}
                    }
                }
                if tied {
                    continue;
                }
                let Some(record) = newest_record else {
                    continue;
                };
                record
            }
        };
        if metadata_other_owner_blocks_path(
            vault,
            &key,
            new_sha256,
            &new_metadata,
            metadata_by_path.as_ref(),
        ) {
            continue;
        }
        if retry_scan {
            let _gates = match crate::vault::acquire_retry_content_gates(&[
                record.sha256.as_str(),
                new_sha256,
            ]) {
                Ok(gates) => gates,
                Err(_) => return Err(MoneyError::Cancelled),
            };
            check_cancel()?;
            let fresh_new = match metadata::read_metadata(vault, new_sha256) {
                Ok(Some(metadata)) => metadata,
                Ok(None) => continue,
                Err(_) => {
                    check_cancel()?;
                    continue;
                }
            };
            if metadata::normalize_rel_path(&fresh_new.last_known_rel_path) != key {
                continue;
            }
            match metadata::read_metadata(vault, &record.sha256) {
                Ok(Some(fresh_old)) => {
                    if metadata::normalize_rel_path(&fresh_old.last_known_rel_path) != key
                        || !metadata_is_earlier_copy(&fresh_old, &fresh_new)
                    {
                        continue;
                    }
                }
                Ok(None) => {}
                Err(_) => {
                    check_cancel()?;
                    continue;
                }
            }
            check_cancel()?;
            match carry_over_record(vault, &record.sha256, new_sha256, new_rel_path, true) {
                Ok(Some(new_record)) => copied.push(new_record),
                Ok(None) => {}
                Err(MoneyError::Cancelled) => return Err(MoneyError::Cancelled),
                Err(error) => {
                    check_cancel()?;
                    return Err(error);
                }
            }
        } else if let Some(new_record) =
            carry_over_record(vault, &record.sha256, new_sha256, new_rel_path, true)?
        {
            copied.push(new_record);
        }
    }
    check_cancel()?;
    copied.sort_by(|left, right| left.sha256.cmp(&right.sha256));
    Ok(MoneyList::new(copied, unread_shas))
}

#[cfg(debug_assertions)]
fn note_money_read() {
    testing::record_money_read();
}

#[cfg(not(debug_assertions))]
fn note_money_read() {}

#[cfg(debug_assertions)]
#[doc(hidden)]
pub mod testing {
    use std::cell::Cell;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    thread_local! {
        static MONEY_READS: Cell<usize> = const { Cell::new(0) };
    }

    pub fn reset_reads() {
        MONEY_READS.with(|count| count.set(0));
    }

    pub fn read_count() -> usize {
        MONEY_READS.with(|count| count.get())
    }

    pub(crate) fn record_money_read() {
        MONEY_READS.with(|count| count.set(count.get() + 1));
    }

    pub struct Pause {
        state: Mutex<(bool, bool)>,
        cv: Condvar,
    }

    impl Pause {
        fn new() -> Self {
            Self {
                state: Mutex::new((false, false)),
                cv: Condvar::new(),
            }
        }

        pub fn wait_reached(&self, timeout: Duration) -> bool {
            let deadline = Instant::now() + timeout;
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            while !guard.0 {
                let now = Instant::now();
                if now >= deadline {
                    return false;
                }
                let (next, _) = self
                    .cv
                    .wait_timeout(guard, deadline - now)
                    .unwrap_or_else(|p| p.into_inner());
                guard = next;
            }
            true
        }

        pub fn release(&self) {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            guard.1 = true;
            self.cv.notify_all();
        }

        fn enter_and_wait(&self, cancel: Option<&AtomicBool>) {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            guard.0 = true;
            self.cv.notify_all();
            while !guard.1 && !cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
                let (next, _) = self
                    .cv
                    .wait_timeout(guard, Duration::from_millis(10))
                    .unwrap_or_else(|p| p.into_inner());
                guard = next;
            }
        }
    }

    static LOAD_PAUSE: Mutex<Option<(Arc<Pause>, Option<std::path::PathBuf>)>> = Mutex::new(None);

    static WRITE_FAILURES: Mutex<Vec<(std::path::PathBuf, String)>> = Mutex::new(Vec::new());

    /// Test hook: the next money write for this Vault and hash fails once,
    /// like a record held open or a full disk, to prove a retry can heal later.
    pub fn fail_next_write_for(vault: &std::path::Path, sha256: &str) {
        WRITE_FAILURES
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((vault.to_path_buf(), sha256.to_string()));
    }

    pub fn clear_write_failures() {
        WRITE_FAILURES
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }

    pub(crate) fn take_write_failure(vault: &std::path::Path, sha256: &str) -> bool {
        let mut failures = WRITE_FAILURES.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(index) = failures
            .iter()
            .position(|(path, sha)| path == vault && sha == sha256)
        {
            failures.remove(index);
            true
        } else {
            false
        }
    }

    pub fn pause_next_choice_cache_load() -> Arc<Pause> {
        let pause = Arc::new(Pause::new());
        *LOAD_PAUSE.lock().unwrap_or_else(|p| p.into_inner()) = Some((Arc::clone(&pause), None));
        pause
    }

    /// Pauses the next choice-list load for this Vault only, so another
    /// Vault opening in parallel cannot take the pause.
    pub fn pause_next_choice_cache_load_for(vault: &std::path::Path) -> Arc<Pause> {
        let pause = Arc::new(Pause::new());
        *LOAD_PAUSE.lock().unwrap_or_else(|p| p.into_inner()) =
            Some((Arc::clone(&pause), Some(vault.to_path_buf())));
        pause
    }

    pub(crate) fn pause_choice_cache_load(vault: &std::path::Path, cancel: Option<&AtomicBool>) {
        let pause = {
            let mut slot = LOAD_PAUSE.lock().unwrap_or_else(|p| p.into_inner());
            let matches = slot
                .as_ref()
                .is_some_and(|(_, wanted)| wanted.as_deref().is_none_or(|wanted| wanted == vault));
            if matches {
                slot.take().map(|(pause, _)| pause)
            } else {
                None
            }
        };
        if let Some(pause) = pause {
            pause.enter_and_wait(cancel);
        }
    }

    pub fn clear_choice_cache_load_pause() {
        *LOAD_PAUSE.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    pub fn choice_cache_ready(vault: &std::path::Path) -> bool {
        super::active_choice_cache(vault).is_some_and(|cache| cache.is_loaded())
    }
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn shop_names_are_normalized_without_mixing_neighbours() {
        let base = shop_key("Pine Mart").expect("shop key");
        for variant in [
            "PINE MART",
            "  Pine   Mart ",
            "Pine Mart Inc.",
            "Pine Mart Corp.",
            "Pine Mart Store",
            "Pine Mart (Makati)",
            "Pine Mart - Makati",
            "Pine Mart — Makati",
        ] {
            assert_eq!(
                shop_key(variant),
                Some(base.clone()),
                "variant {variant:?} should match Pine Mart"
            );
        }
        assert_eq!(
            shop_key("Café Pine"),
            shop_key("CAFE PINE"),
            "accents are ignored"
        );
        assert_ne!(
            shop_key("Pine Mart"),
            shop_key("Pine Mart Pharmacy"),
            "a pharmacy is a different shop"
        );
        assert_eq!(shop_key(""), None);
        assert_eq!(shop_key("   "), None);
        assert_eq!(shop_key("Store"), None);
        assert_eq!(
            shop_key("Pine Mart Pharmacy (Makati)"),
            shop_key("Pine Mart Pharmacy")
        );
    }

    #[test]
    fn shop_key_cuts_only_at_spaced_branch_dashes_not_shop_kinds() {
        let base = shop_key("Pine Mart").expect("base key");
        assert_eq!(
            shop_key("Pine Mart-Pharmacy"),
            shop_key("Pine Mart Pharmacy"),
            "a dash without a space is part of the name, not a branch separator"
        );
        assert_ne!(shop_key("Pine Mart-Pharmacy"), Some(base.clone()));
        for kind in [
            "Pharmacy",
            "Bakery",
            "Cafe",
            "Clinic",
            "Hardware",
            "Optical",
            "Restaurant",
            "Hotel",
        ] {
            assert_eq!(
                shop_key(&format!("Pine Mart - {kind}")),
                shop_key(&format!("Pine Mart {kind}")),
                "a dash before the shop kind {kind:?} is not a branch separator"
            );
            assert_ne!(
                shop_key(&format!("Pine Mart - {kind}")),
                Some(base.clone()),
                "{kind:?} is a different shop"
            );
        }
        for variant in [
            "Pine Mart - Makati",
            "Pine Mart- Makati",
            "Pine Mart -Makati",
        ] {
            assert_eq!(shop_key(variant), Some(base.clone()), "branch {variant:?}");
        }
        assert_ne!(shop_key("Pine Mart - Makati Pharmacy"), Some(base.clone()));
        assert_ne!(
            shop_key("Pine Mart (Pharmacy)"),
            Some(base.clone()),
            "a bracket naming a shop kind is not a branch"
        );

        assert_eq!(
            shop_key("ΠΑΝΤΟΠΩΛΕΙΟ"),
            shop_key("παντοπωλειο"),
            "Greek letters form a case-insensitive key"
        );
        assert_eq!(
            shop_key("ПЯТЁРОЧКА"),
            shop_key("пятёрочка"),
            "Cyrillic letters form a case-insensitive key"
        );
        assert_eq!(
            shop_key("日本語商店"),
            Some("日本語商店".to_string()),
            "Japanese letters form a key"
        );
    }

    #[test]
    fn only_records_with_a_currency_answer_time_are_remembered() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path().join("Vault");
        std::fs::create_dir_all(&root).expect("vault dir");
        let sha = "b".repeat(64);
        let mut meta = metadata::Metadata::new(&sha, "Receipts/2026/b.png");
        meta.store = Some("Shop B".to_string());
        meta.filed_at_us = Some(1_700_000_000_000_000);
        metadata::write_metadata(&root, &meta).expect("metadata");
        let mut record = MoneyRecord::new(
            &sha,
            "Receipts/2026/b.png",
            DocKind::Receipt,
            MoneySource::Typed,
        );
        record.total_minor = Some("100".to_string());
        record.currency = Some("PHP".to_string());
        record.places = 2;
        write(&root, &record).expect("write legacy typed record");

        let legacy = ChoiceCache::empty(&root);
        legacy.load(None);
        assert_eq!(
            legacy.choices(Some("Shop B")),
            (None, None),
            "a typed record from before typed_at_us was never an answer"
        );

        mark_typed_answer(&mut record, 1_700_000_000_000_001);
        write(&root, &record).expect("write answer record");
        let answered = ChoiceCache::empty(&root);
        answered.load(None);
        assert_eq!(
            answered.choices(Some("Shop B")),
            (Some("PHP".to_string()), Some("PHP".to_string()))
        );

        set_currency(&mut record, None).expect("clear currency");
        assert!(
            record.extra.get(TYPED_ANSWER_AT_FIELD).is_none(),
            "clearing the currency also ends its answer"
        );
    }

    #[test]
    fn refresh_marks_the_list_changed_while_it_is_still_loading() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path().join("Vault");
        std::fs::create_dir_all(&root).expect("vault dir");
        let sha = "a".repeat(64);
        let mut meta = metadata::Metadata::new(&sha, "Receipts/2026/a.png");
        meta.store = Some("Shop A".to_string());
        meta.filed_at_us = Some(1_700_000_000_000_000);
        metadata::write_metadata(&root, &meta).expect("metadata");
        let mut record = MoneyRecord::new(
            &sha,
            "Receipts/2026/a.png",
            DocKind::Receipt,
            MoneySource::Typed,
        );
        record.total_minor = Some("100".to_string());
        record.currency = Some("PHP".to_string());
        record.places = 2;
        mark_typed_answer(&mut record, 1_700_000_000_000_000);
        write(&root, &record).expect("write record");

        let cache = ChoiceCache::empty(&root);
        let pause = testing::pause_next_choice_cache_load();
        let loading = {
            let cache = Arc::clone(&cache);
            std::thread::spawn(move || cache.load(None))
        };
        assert!(
            pause.wait_reached(Duration::from_secs(5)),
            "the first list read reaches the pause"
        );
        let changed = {
            let mut changed = read(&root, &sha).expect("read").expect("record");
            set_currency(&mut changed, Some("JPY")).expect("change currency");
            changed
        };
        let bytes = serde_json::to_vec_pretty(&changed).expect("serialize");
        std::fs::write(record_path(&root, &sha), bytes).expect("save changed record");
        cache.refresh(&root, &sha);
        pause.release();
        assert!(loading.join().expect("join"));
        assert_eq!(
            cache.choices(Some("Shop A")).0.as_deref(),
            Some("JPY"),
            "a record refreshed while the list was loading is not missed"
        );
    }

    fn write_direction_record(
        root: &Path,
        sha: &str,
        store: &str,
        direction: MoneyDirection,
        at_us: Option<i64>,
    ) {
        let rel = format!("Receipts/2026/{sha}.png");
        let mut meta = metadata::Metadata::new(sha, &rel);
        meta.store = Some(store.to_string());
        meta.filed_at_us = Some(1_700_000_000_000_000);
        metadata::write_metadata(root, &meta).expect("metadata");
        let mut record = MoneyRecord::new(sha, &rel, DocKind::Receipt, MoneySource::Typed);
        record.total_minor = Some("100".to_string());
        record.currency = Some("PHP".to_string());
        record.places = 2;
        record.money_direction = Some(direction);
        if let Some(at_us) = at_us {
            mark_direction_answer(&mut record, direction, at_us);
        }
        write(root, &record).expect("write record");
    }

    #[test]
    fn remembered_direction_takes_newest_typed_answer_for_shop_shapes() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path().join("Vault");
        std::fs::create_dir_all(&root).expect("vault dir");
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let key = shop_key("Pine Mart").expect("shop key");
        write_direction_record(&root, &a, "Pine Mart", MoneyDirection::In, Some(100));
        let cache = ChoiceCache::empty(&root);
        cache.load(None);
        assert_eq!(
            cache.direction_for_key(&key),
            Some(MoneyDirection::In),
            "an in answer is remembered"
        );

        write_direction_record(&root, &b, "PINE MART CORP.", MoneyDirection::Out, Some(200));
        let cache = ChoiceCache::empty(&root);
        cache.load(None);
        assert_eq!(
            cache.direction_for_key(&key),
            Some(MoneyDirection::Out),
            "the newest answer wins and a shop shape matches"
        );

        let mut in_again = read(&root, &b).expect("read").expect("record");
        in_again.money_direction = Some(MoneyDirection::In);
        mark_direction_answer(&mut in_again, MoneyDirection::In, 300);
        write(&root, &in_again).expect("write newer answer");
        let cache = ChoiceCache::empty(&root);
        cache.load(None);
        assert_eq!(
            cache.direction_for_key(&key),
            Some(MoneyDirection::In),
            "a newer in answer starts again"
        );
        assert_eq!(
            cache.direction_for_key(&shop_key("Pine Mart Pharmacy").expect("neighbour key")),
            None,
            "a neighbouring shop keeps its own memory"
        );
    }

    #[test]
    fn remembered_direction_ignores_guesses_missing_time_placeholders_and_not_payment() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path().join("Vault");
        std::fs::create_dir_all(&root).expect("vault dir");
        let guessed = "c".repeat(64);
        let old = "d".repeat(64);
        let placeholder = "e".repeat(64);
        let marked = "f".repeat(64);
        write_direction_record(&root, &guessed, "Pine Mart", MoneyDirection::In, None);
        let rel = format!("Receipts/2026/{old}.png");
        let mut guessed_meta = metadata::Metadata::new(&old, &rel);
        guessed_meta.store = Some("Pine Mart".to_string());
        guessed_meta.filed_at_us = Some(1_800_000_000_000_000);
        metadata::write_metadata(&root, &guessed_meta).expect("metadata");
        let mut guessed_record = MoneyRecord::new(&old, &rel, DocKind::Receipt, MoneySource::Read);
        guessed_record.total_minor = Some("100".to_string());
        guessed_record.places = 2;
        guessed_record.money_direction = Some(MoneyDirection::In);
        write(&root, &guessed_record).expect("write guessed record");
        write_direction_record(&root, &placeholder, "Store", MoneyDirection::In, Some(50));
        let cache = ChoiceCache::empty(&root);
        cache.load(None);
        let key = shop_key("Pine Mart").expect("shop key");
        assert_eq!(
            cache.direction_for_key(&key),
            None,
            "old records without an answer time and guesses are not answers"
        );
        assert_eq!(remembered_shop_direction(&root, ""), None);
        assert_eq!(
            shop_key("Store"),
            None,
            "a placeholder name has no shop key to remember"
        );
        assert_eq!(cache.direction_for_key("store"), None);

        write_direction_record(&root, &marked, "Pine Mart", MoneyDirection::In, Some(100));
        let cache = ChoiceCache::empty(&root);
        cache.load(None);
        assert_eq!(
            cache.direction_for_key(&key),
            Some(MoneyDirection::In),
            "a typed record with an answer time counts"
        );

        let mut not_payment = read(&root, &marked).expect("read").expect("record");
        not_payment.money_direction = Some(MoneyDirection::NotPayment);
        write(&root, &not_payment).expect("write not payment");
        let cache = ChoiceCache::empty(&root);
        cache.load(None);
        assert_eq!(
            cache.direction_for_key(&key),
            Some(MoneyDirection::In),
            "not a payment neither is remembered nor changes what is remembered"
        );
    }

    #[test]
    fn removing_or_undoing_a_direction_answer_falls_back_to_the_earlier_one() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path().join("Vault");
        std::fs::create_dir_all(&root).expect("vault dir");
        let a = "1".repeat(64);
        let b = "2".repeat(64);
        let key = shop_key("Pine Mart").expect("shop key");
        write_direction_record(&root, &a, "Pine Mart", MoneyDirection::In, Some(100));
        write_direction_record(&root, &b, "Pine Mart", MoneyDirection::Out, Some(200));
        let cache = ChoiceCache::empty(&root);
        cache.load(None);
        assert_eq!(cache.direction_for_key(&key), Some(MoneyDirection::Out));
        remove(&root, &b).expect("remove answer paper");
        let cache = ChoiceCache::empty(&root);
        cache.load(None);
        assert_eq!(
            cache.direction_for_key(&key),
            Some(MoneyDirection::In),
            "removing the newest answer falls back to the earlier one"
        );
        write_direction_record(&root, &b, "Pine Mart", MoneyDirection::Out, Some(200));
        let cache = ChoiceCache::empty(&root);
        cache.load(None);
        assert_eq!(cache.direction_for_key(&key), Some(MoneyDirection::Out));
        let mut restored = read(&root, &b).expect("read").expect("record");
        restored.money_direction = Some(MoneyDirection::In);
        mark_direction_answer(&mut restored, MoneyDirection::In, 200);
        write(&root, &restored).expect("write");
        remove(&root, &b).expect("remove");
        let cache = ChoiceCache::empty(&root);
        cache.load(None);
        assert_eq!(cache.direction_for_key(&key), Some(MoneyDirection::In));
    }

    fn reading_with(direction: amounts::MoneyDirection) -> AmountReading {
        AmountReading {
            total_minor: Some(4500),
            currency: Some("PHP".to_string()),
            money_direction: Some(direction),
            amount_needs_check: false,
            currency_is_guess: false,
            reason: "invented",
        }
    }

    #[test]
    fn remembered_direction_only_replaces_default_out_and_leaves_clear_pages() {
        let plain = "Pine Mart\nTOTAL PHP 45.00\nThank you";
        let mut out = reading_with(amounts::MoneyDirection::Out);
        assert!(apply_remembered_direction(
            &mut out,
            plain,
            Some(MoneyDirection::In)
        ));
        assert_eq!(out.money_direction, Some(amounts::MoneyDirection::In));

        for clear in [
            amounts::MoneyDirection::In,
            amounts::MoneyDirection::NotPayment,
        ] {
            let mut reading = reading_with(clear);
            assert!(!apply_remembered_direction(
                &mut reading,
                plain,
                Some(MoneyDirection::In)
            ));
            assert_eq!(reading.money_direction, Some(clear));
        }

        for remembered in [None, Some(MoneyDirection::Out)] {
            let mut reading = reading_with(amounts::MoneyDirection::Out);
            assert!(!apply_remembered_direction(&mut reading, plain, remembered));
            assert_eq!(reading.money_direction, Some(amounts::MoneyDirection::Out));
        }

        let mut voided = reading_with(amounts::MoneyDirection::Out);
        assert!(!apply_remembered_direction(
            &mut voided,
            "Pine Mart\nTOTAL PHP 45.00\nVOIDED",
            Some(MoneyDirection::In)
        ));
        assert_eq!(
            voided.money_direction,
            Some(amounts::MoneyDirection::Out),
            "a voided paper keeps what the page says"
        );
    }

    #[test]
    fn only_payment_papers_without_refund_words_remember_a_direction_answer() {
        let plain = "Pine Mart\nTOTAL PHP 45.00\nThank you";
        for kind in ["receipt", "bill", "warranty"] {
            assert!(direction_answer_remembered(kind, plain), "{kind}");
        }
        for kind in ["id", "medical", "letter", "unknown"] {
            assert!(!direction_answer_remembered(kind, plain), "{kind}");
        }
        for words in [
            "REFUND RECEIPT",
            "Return slip",
            "CREDIT NOTE",
            "CASH BACK",
            "REVERSAL",
            "Refunded in full",
        ] {
            let text = format!("Pine Mart\n{words}\nTOTAL PHP 45.00");
            assert!(
                !direction_answer_remembered("receipt", &text),
                "{words} must stay for that paper only"
            );
        }
        let accepted = "Pine Mart\nreturns accepted\nTOTAL PHP 45.00";
        assert!(
            direction_answer_remembered("receipt", accepted),
            "returns accepted is shop terms, not a refund"
        );
    }

    #[test]
    fn shop_terms_words_do_not_stop_remembering_a_direction_answer() {
        for line in [
            "No refund, no return",
            "No refunds",
            "Non-refundable deposit",
            "Returns accepted within 7 days with receipt",
            "Goods sold are not returnable",
            "Return policy: 30 days",
            "Refunds are processed in 14 days",
            "Please return this slip with your payment",
            "Bawal ang refund",
        ] {
            for kind in ["receipt", "bill", "warranty"] {
                let text = format!("Pine Mart\n{line}\nTOTAL PHP 45.00");
                assert!(
                    direction_answer_remembered(kind, &text),
                    "{line} on {kind} is shop terms, not a refund"
                );
            }
            let after = format!("Pine Mart\nTOTAL PHP 45.00\n{line}");
            assert!(
                direction_answer_remembered("receipt", &after),
                "{line} after the total is shop terms, not a refund"
            );
        }
        let terms_only = "Pine Mart\nNo refunds\nThank you";
        assert!(direction_answer_remembered("receipt", terms_only));
    }

    #[test]
    fn refund_papers_and_refund_readings_keep_the_direction_answer_on_that_paper() {
        for line in [
            "Refund",
            "Refund receipt",
            "Return slip",
            "Credit note",
            "Credit memo",
            "Cash back",
            "Reversal",
            "Total refund 45.00",
            "Refund due",
            "Amount refunded",
            "Refunded in full",
            "Payment reversed",
        ] {
            let text = format!("Pine Mart\n{line}\nTOTAL PHP 45.00");
            assert!(
                !direction_answer_remembered("receipt", &text),
                "{line} must stay for that paper only"
            );
        }
        for text in [
            "Pine Mart\nTOTAL PHP -45.00",
            "SAMPAGUITA CORNER STORE\nTOTAL ₱-250.00",
            "Pine Mart\nTOTAL PHP 45.00 CR",
        ] {
            assert!(
                !direction_answer_remembered("receipt", text),
                "a refund reading must stay for that paper only: {text:?}"
            );
        }
    }
}
