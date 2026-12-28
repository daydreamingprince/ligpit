//! Which papers a made PDF came from, under `Vault/.ligpit/money-sources`.
//!
//! Each small JSON file is named by the made file's content hash and lists
//! the paper hashes it was made from, including earlier copies' sources.
//! Records are content-addressed, strict, size-limited and replaced
//! atomically. Damaged and newer records are reported, never guessed at.

use crate::fsops::{self, EntryKind};
use crate::metadata;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Version stored in `Vault/.ligpit/money-sources/<sha256>.json`.
pub const SOURCE_RECORD_VERSION: u32 = 1;
/// Largest source record that will be read or written.
pub const MAX_SOURCE_RECORD_BYTES: u64 = 64 * 1024;

/// A record listing every paper a made file came from, directly or through
/// earlier copies and joins. Hashes only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceRecord {
    pub version: u32,
    pub sha256: String,
    pub sources: Vec<String>,
}

#[derive(Debug, Error)]
pub enum SourceError {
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
    #[error("corrupt source record {}: {}", path.display(), reason)]
    Corrupt { path: PathBuf, reason: String },
    #[error("unsupported source record version {} in {}", version, path.display())]
    UnsupportedVersion { path: PathBuf, version: u32 },
    #[error("invalid content hash")]
    InvalidHash,
    #[error("invalid source record field {field}: {reason}")]
    InvalidField { field: &'static str, reason: String },
    #[error("content hash does not match file name: {}", path.display())]
    HashMismatch { path: PathBuf },
    #[error("cannot write {}: {source}", path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: metadata::MetadataError,
    },
}

pub fn sources_dir(vault: &Path) -> PathBuf {
    vault.join(".ligpit").join("money-sources")
}

pub fn record_path(vault: &Path, sha256: &str) -> PathBuf {
    sources_dir(vault).join(format!("{sha256}.json"))
}

fn kind_of(path: &Path) -> Result<Option<EntryKind>, SourceError> {
    fsops::entry_kind_no_follow(path).map_err(|source| SourceError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn ensure_real_dir(path: &Path, create: bool) -> Result<bool, SourceError> {
    match kind_of(path)? {
        Some(EntryKind::Dir) => Ok(true),
        Some(EntryKind::Link) => Err(SourceError::Link {
            path: path.to_path_buf(),
        }),
        Some(_) => Err(SourceError::NotDirectory {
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
                        Some(EntryKind::Link) => Err(SourceError::Link {
                            path: path.to_path_buf(),
                        }),
                        _ => Err(SourceError::NotDirectory {
                            path: path.to_path_buf(),
                        }),
                    }
                }
                Err(source) => Err(SourceError::Io {
                    path: path.to_path_buf(),
                    source,
                }),
            }
        }
    }
}

fn check_sources_subdir(vault: &Path, create: bool) -> Result<Option<PathBuf>, SourceError> {
    if !ensure_real_dir(vault, false)? {
        return if create {
            Err(SourceError::NotDirectory {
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
    let dir = ligpit.join("money-sources");
    if !ensure_real_dir(&dir, create)? {
        return Ok(None);
    }
    Ok(Some(dir))
}

fn read_capped(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, SourceError> {
    metadata::retry_record_read(
        || read_capped_once(path, limit),
        |error| matches!(error, SourceError::Io { .. }),
    )
}

fn read_capped_once(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, SourceError> {
    metadata::record_read_fault(path).map_err(|source| SourceError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let meta =
        match fsops::entry_kind_and_metadata_no_follow(path).map_err(|source| SourceError::Io {
            path: path.to_path_buf(),
            source,
        })? {
            None => return Ok(None),
            Some((EntryKind::Link, _)) => {
                return Err(SourceError::Link {
                    path: path.to_path_buf(),
                })
            }
            Some((EntryKind::File, meta)) => meta,
            Some((_kind, _)) => {
                return Err(SourceError::NotFile {
                    path: path.to_path_buf(),
                })
            }
        };
    if meta.len() > limit {
        return Err(SourceError::TooLarge {
            path: path.to_path_buf(),
            limit,
        });
    }
    let file = File::open(path).map_err(|source| SourceError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| SourceError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    if bytes.len() as u64 > limit {
        return Err(SourceError::TooLarge {
            path: path.to_path_buf(),
            limit,
        });
    }
    Ok(Some(bytes))
}

fn validate_sources(record: &SourceRecord, path: &Path) -> Result<(), SourceError> {
    if !metadata::is_valid_sha256(&record.sha256) {
        return Err(SourceError::InvalidHash);
    }
    if record.version != SOURCE_RECORD_VERSION {
        return Err(SourceError::UnsupportedVersion {
            path: path.to_path_buf(),
            version: record.version,
        });
    }
    if record.sources.is_empty() {
        return Err(SourceError::Corrupt {
            path: path.to_path_buf(),
            reason: "expected at least one source".to_string(),
        });
    }
    let mut seen = HashSet::with_capacity(record.sources.len());
    for source in &record.sources {
        if !metadata::is_valid_sha256(source)
            || source == &record.sha256
            || !seen.insert(source.as_str())
        {
            return Err(SourceError::Corrupt {
                path: path.to_path_buf(),
                reason: "expected unique source hashes other than the paper itself".to_string(),
            });
        }
    }
    Ok(())
}

fn read_record_file(path: &Path, sha256: &str) -> Result<Option<SourceRecord>, SourceError> {
    let bytes = match read_capped(path, MAX_SOURCE_RECORD_BYTES)? {
        None => return Ok(None),
        Some(bytes) => bytes,
    };
    let metadata::UniqueJsonValue(value) =
        serde_json::from_slice(&bytes).map_err(|_| SourceError::Corrupt {
            path: path.to_path_buf(),
            reason: "expected valid JSON with no repeated fields".to_string(),
        })?;
    let Some(object) = value.as_object() else {
        return Err(SourceError::Corrupt {
            path: path.to_path_buf(),
            reason: "expected a JSON object".to_string(),
        });
    };
    let version = object
        .get("version")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| SourceError::Corrupt {
            path: path.to_path_buf(),
            reason: "missing or invalid version".to_string(),
        })?;
    if version != u64::from(SOURCE_RECORD_VERSION) {
        return Err(SourceError::UnsupportedVersion {
            path: path.to_path_buf(),
            version: u32::try_from(version).unwrap_or(u32::MAX),
        });
    }
    let record: SourceRecord = serde_json::from_value(value).map_err(|_| SourceError::Corrupt {
        path: path.to_path_buf(),
        reason: "record fields do not match version 1".to_string(),
    })?;
    validate_sources(&record, path)?;
    if record.sha256 != sha256 {
        return Err(SourceError::HashMismatch {
            path: path.to_path_buf(),
        });
    }
    Ok(Some(record))
}

/// Reads a source record strictly. Missing files return `None`; damaged files,
/// newer versions, repeated keys and links are errors and never used.
pub fn read(vault: &Path, sha256: &str) -> Result<Option<SourceRecord>, SourceError> {
    if !metadata::is_valid_sha256(sha256) {
        return Err(SourceError::InvalidHash);
    }
    if check_sources_subdir(vault, false)?.is_none() {
        return Ok(None);
    }
    read_record_file(&record_path(vault, sha256), sha256)
}

/// Writes a source record atomically, listing the direct sources and every
/// source their own records name. Source hashes are sorted and stored once.
pub fn write(vault: &Path, made_sha: &str, direct_sources: &[String]) -> Result<(), SourceError> {
    if !metadata::is_valid_sha256(made_sha) {
        return Err(SourceError::InvalidHash);
    }
    let path = record_path(vault, made_sha);
    let mut direct = BTreeSet::new();
    for source in direct_sources {
        if !metadata::is_valid_sha256(source) {
            return Err(SourceError::InvalidHash);
        }
        if source == made_sha {
            return Err(SourceError::InvalidField {
                field: "sources",
                reason: "a paper cannot be its own source".to_string(),
            });
        }
        direct.insert(source.clone());
    }
    if direct.is_empty() {
        return Err(SourceError::InvalidField {
            field: "sources",
            reason: "expected at least one source".to_string(),
        });
    }

    let mut all = BTreeSet::new();
    let mut visited = HashSet::new();
    visited.insert(made_sha.to_string());
    let mut stack: Vec<String> = direct.into_iter().rev().collect();
    while let Some(source) = stack.pop() {
        if source == made_sha || !visited.insert(source.clone()) {
            continue;
        }
        all.insert(source.clone());
        if all.len() > 4096 {
            return Err(SourceError::TooLarge {
                path,
                limit: MAX_SOURCE_RECORD_BYTES,
            });
        }
        if let Ok(Some(earlier)) = read(vault, &source) {
            for parent in earlier.sources.into_iter().rev() {
                if parent != made_sha && !visited.contains(&parent) {
                    stack.push(parent);
                }
            }
        }
    }
    if all.is_empty() {
        return Err(SourceError::InvalidField {
            field: "sources",
            reason: "expected at least one source".to_string(),
        });
    }
    let record = SourceRecord {
        version: SOURCE_RECORD_VERSION,
        sha256: made_sha.to_string(),
        sources: all.into_iter().collect(),
    };
    let mut bytes = serde_json::to_vec_pretty(&record).map_err(|_| SourceError::Corrupt {
        path: path.clone(),
        reason: "record could not be saved".to_string(),
    })?;
    bytes.push(b'\n');
    if bytes.len() as u64 > MAX_SOURCE_RECORD_BYTES {
        return Err(SourceError::TooLarge {
            path,
            limit: MAX_SOURCE_RECORD_BYTES,
        });
    }
    if check_sources_subdir(vault, true)?.is_none() {
        return Err(SourceError::NotDirectory {
            path: vault.to_path_buf(),
        });
    }
    match kind_of(&path)? {
        None | Some(EntryKind::File) => {}
        Some(EntryKind::Link) => return Err(SourceError::Link { path }),
        Some(_) => return Err(SourceError::NotFile { path }),
    }
    metadata::atomic_replace_file(&path, &bytes).map_err(|source| SourceError::Write {
        path: path.clone(),
        source,
    })?;
    Ok(())
}

/// Removes a valid source record. Damaged, newer, linked and non-file entries
/// are refused and left exactly as they were.
pub fn remove(vault: &Path, sha256: &str) -> Result<bool, SourceError> {
    if !metadata::is_valid_sha256(sha256) {
        return Err(SourceError::InvalidHash);
    }
    if check_sources_subdir(vault, false)?.is_none() {
        return Ok(false);
    }
    let path = record_path(vault, sha256);
    match kind_of(&path)? {
        None => Ok(false),
        Some(EntryKind::Link) => Err(SourceError::Link { path }),
        Some(EntryKind::File) => {
            if read(vault, sha256)?.is_none() {
                return Ok(false);
            }
            match fs::remove_file(&path) {
                Ok(()) => Ok(true),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
                Err(source) => Err(SourceError::Io { path, source }),
            }
        }
        Some(_) => Err(SourceError::NotFile { path }),
    }
}

/// Takes a record because the last copy of its made file left the Vault,
/// returning the exact bytes so Undo can put the same file back. Unlike
/// [`remove`], damaged and newer records are taken too, while links and
/// non-file entries are refused and left alone.
pub fn take_for_trash(vault: &Path, sha256: &str) -> Result<Option<Vec<u8>>, SourceError> {
    if !metadata::is_valid_sha256(sha256) {
        return Err(SourceError::InvalidHash);
    }
    if check_sources_subdir(vault, false)?.is_none() {
        return Ok(None);
    }
    let path = record_path(vault, sha256);
    match kind_of(&path)? {
        None => Ok(None),
        Some(EntryKind::Link) => Err(SourceError::Link { path }),
        Some(EntryKind::File) => {
            let bytes = fs::read(&path).map_err(|source| SourceError::Io {
                path: path.clone(),
                source,
            })?;
            match fs::remove_file(&path) {
                Ok(()) => Ok(Some(bytes)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(source) => Err(SourceError::Io { path, source }),
            }
        }
        Some(_) => Err(SourceError::NotFile { path }),
    }
}

/// Puts back the exact bytes taken by [`take_for_trash`].
pub fn restore_trashed_bytes(vault: &Path, sha256: &str, bytes: &[u8]) -> Result<(), SourceError> {
    if !metadata::is_valid_sha256(sha256) {
        return Err(SourceError::InvalidHash);
    }
    if check_sources_subdir(vault, true)?.is_none() {
        return Err(SourceError::NotDirectory {
            path: vault.to_path_buf(),
        });
    }
    let path = record_path(vault, sha256);
    match kind_of(&path)? {
        None | Some(EntryKind::File) => {}
        Some(EntryKind::Link) => return Err(SourceError::Link { path }),
        Some(_) => return Err(SourceError::NotFile { path }),
    }
    metadata::atomic_replace_file(&path, bytes).map_err(|source| SourceError::Write {
        path: path.clone(),
        source,
    })?;
    Ok(())
}
