//! Vault folders, scanning, metadata matching and index rebuilds.

use crate::db::{self, Db};
use crate::fsops::{self, EntryKind, FsError};
use crate::metadata::{self, Metadata, MetadataError, OcrRecord};
use crate::paths::{self, ShelfKind};
use crate::search;
use rusqlite::{params, Connection, Transaction};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsafePathKind {
    Link,
    NotDirectory,
}

#[derive(Debug, Error)]
pub enum VaultError {
    #[error("refusing unsafe Vault path: {}", path.display())]
    UnsafePath { path: PathBuf, kind: UnsafePathKind },
    #[error("cannot access {}: {}", path.display(), source)]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(transparent)]
    Metadata(#[from] MetadataError),
    #[error(transparent)]
    Db(#[from] db::DbError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultLayout {
    pub root: PathBuf,
    pub inbox: PathBuf,
    pub ligpit: PathBuf,
    pub shelves: Vec<PathBuf>,
}

impl VaultLayout {
    pub fn shelf_dir(&self, shelf: ShelfKind) -> PathBuf {
        paths::shelf_dir(&self.root, shelf)
    }

    pub fn filing_dir(&self, shelf: ShelfKind, year: i32) -> PathBuf {
        paths::filing_dir(&self.root, shelf, year)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IssueKind {
    Unreadable,
    Unavailable,
    Vanished,
    SkippedLink,
    UnsupportedEntry,
    DirectoryUnreadable,
    InvalidMetadataName,
    CorruptMetadata,
    NewerMetadata,
    InvalidMetadata,
    OversizedMetadata,
    CorruptOcr,
    InvalidOcr,
    OversizedOcr,
    AmbiguousMetadata,
    MigrationDeferred,
    MigrationFailed,
    MetadataWriteFailed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultIssue {
    pub kind: IssueKind,
    pub rel_path: Option<String>,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Migration {
    pub old_sha256: String,
    pub new_sha256: String,
    pub rel_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedFile {
    pub rel_path: String,
    pub sha256: String,
    pub bytes: u64,
    pub mtime_ms: i64,
    pub ext: String,
    pub shelf: Option<String>,
    pub year: Option<i32>,
    pub metadata: Option<Metadata>,
    pub ocr_state: String,
    pub ocr_engine: Option<String>,
    pub ocr_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultScan {
    pub root: PathBuf,
    pub files: Vec<ScannedFile>,
    pub placeholders: Vec<ScannedFile>,
    pub reminder_metadata: Vec<Metadata>,
    pub listed_dirs: BTreeMap<String, HashSet<String>>,
    pub issues: Vec<VaultIssue>,
    pub recovery: Vec<VaultIssue>,
    pub migrations: Vec<Migration>,
    pub complete: bool,
    pub migration_complete: bool,
    pub requeued_ocr: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebuildReport {
    pub files_indexed: usize,
    pub reminders: usize,
    pub requeued_ocr: usize,
    pub complete: bool,
    pub issues: Vec<VaultIssue>,
    pub recovery: Vec<VaultIssue>,
    pub migrations: Vec<Migration>,
}

#[cfg(debug_assertions)]
#[doc(hidden)]
pub mod testing {
    use std::cell::{Cell, RefCell};
    #[cfg(unix)]
    use std::ffi::OsString;
    use std::io;
    use std::path::{Path, PathBuf};

    thread_local! {
        static HASH_CALLS: Cell<usize> = const { Cell::new(0) };
        static HASH_FAILURES: RefCell<Vec<(PathBuf, io::ErrorKind)>> =
            const { RefCell::new(Vec::new()) };
        static CLOUD_PATHS: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
        static DIR_FAILURES: RefCell<Vec<(PathBuf, io::ErrorKind)>> =
            const { RefCell::new(Vec::new()) };
        static SCAN_CALLS: Cell<usize> = const { Cell::new(0) };
        #[cfg(unix)]
        static NON_UTF8_NAMES: RefCell<Vec<(PathBuf, Vec<u8>)>> =
            const { RefCell::new(Vec::new()) };
    }

    pub fn fail_hash_for(path: &Path, kind: io::ErrorKind) {
        HASH_FAILURES.with(|failures| {
            failures.borrow_mut().push((path.to_path_buf(), kind));
        });
    }

    pub fn mark_cloud_placeholder_for(path: &Path) {
        CLOUD_PATHS.with(|paths| paths.borrow_mut().push(path.to_path_buf()));
    }

    pub fn fail_read_dir_for(path: &Path, kind: io::ErrorKind) {
        DIR_FAILURES.with(|failures| {
            failures.borrow_mut().push((path.to_path_buf(), kind));
        });
    }

    #[cfg(unix)]
    pub fn inject_non_utf8_name_for(dir: &Path, bytes: &[u8]) {
        NON_UTF8_NAMES.with(|entries| {
            entries
                .borrow_mut()
                .push((dir.to_path_buf(), bytes.to_vec()));
        });
    }

    pub fn reset_hash_calls() {
        HASH_CALLS.with(|calls| calls.set(0));
    }

    pub fn hash_calls() -> usize {
        HASH_CALLS.with(|calls| calls.get())
    }

    pub fn reset_scan_calls() {
        SCAN_CALLS.with(|calls| calls.set(0));
    }

    pub fn scan_calls() -> usize {
        SCAN_CALLS.with(|calls| calls.get())
    }

    pub(crate) fn record_scan_call() {
        SCAN_CALLS.with(|calls| calls.set(calls.get() + 1));
    }

    pub(crate) fn record_hash_call() {
        HASH_CALLS.with(|calls| calls.set(calls.get() + 1));
    }

    pub fn clear() {
        HASH_FAILURES.with(|failures| failures.borrow_mut().clear());
        CLOUD_PATHS.with(|paths| paths.borrow_mut().clear());
        DIR_FAILURES.with(|failures| failures.borrow_mut().clear());
        #[cfg(unix)]
        NON_UTF8_NAMES.with(|entries| entries.borrow_mut().clear());
    }

    pub(crate) fn take_hash_failure(path: &Path) -> Option<io::ErrorKind> {
        HASH_FAILURES.with(|failures| {
            failures
                .borrow()
                .iter()
                .find(|(candidate, _)| candidate == path)
                .map(|(_, kind)| *kind)
        })
    }

    pub(crate) fn is_marked_cloud_placeholder(path: &Path) -> bool {
        CLOUD_PATHS.with(|paths| paths.borrow().iter().any(|candidate| candidate == path))
    }

    pub(crate) fn take_read_dir_failure(dir: &Path) -> Option<io::ErrorKind> {
        DIR_FAILURES.with(|failures| {
            failures
                .borrow()
                .iter()
                .find(|(candidate, _)| candidate == dir)
                .map(|(_, kind)| *kind)
        })
    }

    #[cfg(unix)]
    pub(crate) fn injected_non_utf8_entries(dir: &Path) -> Vec<OsString> {
        use std::os::unix::ffi::OsStringExt;
        NON_UTF8_NAMES.with(|entries| {
            entries
                .borrow()
                .iter()
                .filter(|(candidate, _)| candidate == dir)
                .map(|(_, bytes)| OsString::from_vec(bytes.clone()))
                .collect()
        })
    }
}

#[cfg(not(debug_assertions))]
fn take_hash_failure(_path: &Path) -> Option<io::ErrorKind> {
    None
}

#[cfg(debug_assertions)]
fn take_hash_failure(path: &Path) -> Option<io::ErrorKind> {
    testing::take_hash_failure(path)
}

#[cfg(not(debug_assertions))]
fn is_marked_cloud_placeholder(_path: &Path) -> bool {
    false
}

#[cfg(debug_assertions)]
fn is_marked_cloud_placeholder(path: &Path) -> bool {
    testing::is_marked_cloud_placeholder(path)
}

#[cfg(not(debug_assertions))]
fn take_read_dir_failure(_dir: &Path) -> Option<io::ErrorKind> {
    None
}

#[cfg(debug_assertions)]
fn take_read_dir_failure(dir: &Path) -> Option<io::ErrorKind> {
    testing::take_read_dir_failure(dir)
}

fn kind_of(path: &Path) -> Result<Option<EntryKind>, VaultError> {
    fsops::entry_kind_no_follow(path).map_err(|source| VaultError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn require_dir_if_exists(path: &Path) -> Result<bool, VaultError> {
    match kind_of(path)? {
        None => Ok(false),
        Some(EntryKind::Dir) => Ok(true),
        Some(EntryKind::Link) => Err(VaultError::UnsafePath {
            path: path.to_path_buf(),
            kind: UnsafePathKind::Link,
        }),
        Some(_) => Err(VaultError::UnsafePath {
            path: path.to_path_buf(),
            kind: UnsafePathKind::NotDirectory,
        }),
    }
}

fn ensure_real_dir(path: &Path) -> Result<(), VaultError> {
    match kind_of(path)? {
        Some(EntryKind::Dir) => Ok(()),
        Some(EntryKind::Link) => Err(VaultError::UnsafePath {
            path: path.to_path_buf(),
            kind: UnsafePathKind::Link,
        }),
        Some(_) => Err(VaultError::UnsafePath {
            path: path.to_path_buf(),
            kind: UnsafePathKind::NotDirectory,
        }),
        None => match fs::create_dir(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => match kind_of(path)? {
                Some(EntryKind::Dir) => Ok(()),
                Some(EntryKind::Link) => Err(VaultError::UnsafePath {
                    path: path.to_path_buf(),
                    kind: UnsafePathKind::Link,
                }),
                _ => Err(VaultError::UnsafePath {
                    path: path.to_path_buf(),
                    kind: UnsafePathKind::NotDirectory,
                }),
            },
            Err(source) => Err(VaultError::Io {
                path: path.to_path_buf(),
                source,
            }),
        },
    }
}

fn year_name(name: &str) -> Option<i32> {
    if name.len() == 4 && name.bytes().all(|byte| byte.is_ascii_digit()) {
        name.parse::<i32>().ok()
    } else {
        None
    }
}

pub fn create_vault(root: impl AsRef<Path>) -> Result<VaultLayout, VaultError> {
    let root = root.as_ref().to_path_buf();
    match kind_of(&root)? {
        Some(EntryKind::Dir) => {}
        Some(EntryKind::Link) => {
            return Err(VaultError::UnsafePath {
                path: root,
                kind: UnsafePathKind::Link,
            })
        }
        Some(_) => {
            return Err(VaultError::UnsafePath {
                path: root,
                kind: UnsafePathKind::NotDirectory,
            })
        }
        None => {
            fs::create_dir_all(&root).map_err(|source| VaultError::Io {
                path: root.clone(),
                source,
            })?;
            match kind_of(&root)? {
                Some(EntryKind::Dir) => {}
                Some(EntryKind::Link) => {
                    return Err(VaultError::UnsafePath {
                        path: root,
                        kind: UnsafePathKind::Link,
                    })
                }
                _ => {
                    return Err(VaultError::UnsafePath {
                        path: root,
                        kind: UnsafePathKind::NotDirectory,
                    })
                }
            }
        }
    }

    let inbox = root.join("Inbox");
    let ligpit = root.join(".ligpit");
    let metadata_dir = ligpit.join("metadata");
    let ocr_dir = ligpit.join("ocr");
    let shelf_paths: Vec<PathBuf> = paths::shelves()
        .into_iter()
        .map(|shelf| paths::shelf_dir(&root, shelf))
        .collect();

    // Preflight structural folders before creating anything so a linked or
    // file-shaped Vault root, .ligpit, Inbox or shelf leaves it untouched.
    for path in [&ligpit, &metadata_dir, &ocr_dir, &inbox]
        .into_iter()
        .chain(shelf_paths.iter())
    {
        let _ = require_dir_if_exists(path)?;
    }

    ensure_real_dir(&ligpit)?;
    ensure_real_dir(&metadata_dir)?;
    ensure_real_dir(&ocr_dir)?;
    ensure_real_dir(&inbox)?;
    for path in &shelf_paths {
        ensure_real_dir(path)?;
    }

    Ok(VaultLayout {
        root,
        inbox,
        ligpit,
        shelves: shelf_paths,
    })
}

pub(crate) fn is_ignored_name(name: &str) -> bool {
    if name.starts_with('.') || name.contains(".ligpit-partial-") {
        return true;
    }
    matches!(
        name.to_lowercase().as_str(),
        "desktop.ini" | "thumbs.db" | "ehthumbs.db" | "icon\r"
    )
}

fn issue_kind_for_io(kind: io::ErrorKind) -> IssueKind {
    match kind {
        io::ErrorKind::NotFound => IssueKind::Vanished,
        io::ErrorKind::PermissionDenied => IssueKind::Unreadable,
        _ => IssueKind::Unavailable,
    }
}

fn fs_error_issue(error: &FsError) -> (IssueKind, String) {
    match error {
        FsError::SourceRead { source, .. } | FsError::Hash { source, .. } => (
            issue_kind_for_io(source.kind()),
            format!("{:?}", source.kind()),
        ),
        FsError::SourceSymlink { .. } => (IssueKind::SkippedLink, "symbolic link".to_string()),
        FsError::SourceNotRegular { .. } => (
            IssueKind::UnsupportedEntry,
            "not a regular file".to_string(),
        ),
        _ => (IssueKind::Unreadable, "could not read file".to_string()),
    }
}

fn mtime_ms(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn path_is_cloud_placeholder(path: &Path) -> bool {
    if is_marked_cloud_placeholder(path) {
        return true;
    }
    fsops::is_cloud_placeholder(path).unwrap_or(false)
}

fn file_stat_without_open(path: &Path) -> (u64, i64) {
    match fs::symlink_metadata(path) {
        Ok(meta) => (meta.len(), mtime_ms(&meta)),
        Err(_) => (0, 0),
    }
}

fn hash_candidate(path: &Path) -> Result<(String, u64, i64), (IssueKind, String)> {
    #[cfg(debug_assertions)]
    testing::record_hash_call();
    if path_is_cloud_placeholder(path) {
        return Err((
            IssueKind::Unavailable,
            "cloud file is not downloaded".to_string(),
        ));
    }
    if let Some(kind) = take_hash_failure(path) {
        return Err((issue_kind_for_io(kind), format!("{kind:?}")));
    }
    let sha256 = fsops::sha256_file(path).map_err(|error| fs_error_issue(&error))?;
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err((IssueKind::Vanished, "file vanished during scan".to_string()))
        }
        Err(error) => {
            return Err((
                issue_kind_for_io(error.kind()),
                format!("{:?}", error.kind()),
            ))
        }
    };
    if !meta.is_file() {
        return Err((
            IssueKind::UnsupportedEntry,
            "not a regular file".to_string(),
        ));
    }
    Ok((sha256, meta.len(), mtime_ms(&meta)))
}

#[derive(Clone)]
struct KnownFile {
    sha256: String,
    bytes: u64,
    mtime_ms: i64,
}

struct WalkState {
    files: Vec<ScannedFile>,
    listed_dirs: BTreeMap<String, HashSet<String>>,
    issues: Vec<VaultIssue>,
    complete: bool,
    known: Option<HashMap<String, KnownFile>>,
}

fn listed_names(entries: &[(OsString, PathBuf)]) -> HashSet<String> {
    entries
        .iter()
        .filter_map(|(name, _)| name.to_str())
        .map(metadata::normalize_rel_path)
        .collect()
}

fn push_issue(
    issues: &mut Vec<VaultIssue>,
    kind: IssueKind,
    rel_path: Option<String>,
    detail: String,
) {
    issues.push(VaultIssue {
        kind,
        rel_path,
        detail,
    });
}

fn extension_for_path(rel_path: &str) -> String {
    Path::new(rel_path)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_lowercase()
}

fn shelf_and_year_for_path(rel_path: &str) -> (Option<String>, Option<i32>) {
    let parts: Vec<&str> = rel_path.split('/').collect();
    if parts.len() >= 2 {
        let first = parts[0];
        let first_key = paths::collision_key(first);
        for shelf in paths::shelves() {
            if first_key == paths::collision_key(shelf.folder_name()) {
                return (Some(shelf.folder_name().to_string()), year_name(parts[1]));
            }
        }
    }
    (None, None)
}

fn push_scanned_regular(
    state: &mut WalkState,
    rel_path: String,
    sha256: String,
    bytes: u64,
    mtime_ms_value: i64,
    shelf: Option<&str>,
    year: Option<i32>,
) {
    let ext = extension_for_path(&rel_path);
    state.files.push(ScannedFile {
        rel_path,
        sha256,
        bytes,
        mtime_ms: mtime_ms_value,
        ext,
        shelf: shelf.map(str::to_string),
        year,
        metadata: None,
        ocr_state: "queued".to_string(),
        ocr_engine: None,
        ocr_text: None,
    });
}

fn scan_regular_file(
    state: &mut WalkState,
    path: &Path,
    rel_path: String,
    shelf: Option<&str>,
    year: Option<i32>,
) {
    let normalized = metadata::normalize_rel_path(&rel_path);
    if let Some(known) = state
        .known
        .as_ref()
        .and_then(|cache| cache.get(&normalized))
        .cloned()
    {
        if path_is_cloud_placeholder(path) {
            push_scanned_regular(
                state,
                rel_path,
                known.sha256,
                known.bytes,
                known.mtime_ms,
                shelf,
                year,
            );
            return;
        }
        if let Ok(meta) = fs::symlink_metadata(path) {
            let bytes = meta.len();
            let mtime = mtime_ms(&meta);
            if bytes == known.bytes && mtime == known.mtime_ms {
                push_scanned_regular(state, rel_path, known.sha256, bytes, mtime, shelf, year);
                return;
            }
        }
    }
    match hash_candidate(path) {
        Ok((sha256, bytes, mtime)) => {
            let ext = extension_for_path(&rel_path);
            state.files.push(ScannedFile {
                rel_path,
                sha256,
                bytes,
                mtime_ms: mtime,
                ext,
                shelf: shelf.map(str::to_string),
                year,
                metadata: None,
                ocr_state: "queued".to_string(),
                ocr_engine: None,
                ocr_text: None,
            });
        }
        Err((kind, detail)) => {
            state.complete = false;
            push_issue(&mut state.issues, kind, Some(rel_path), detail);
        }
    }
}

fn sorted_entries(dir: &Path) -> Result<Vec<(OsString, PathBuf)>, io::Error> {
    if let Some(kind) = take_read_dir_failure(dir) {
        return Err(io::Error::new(kind, "injected directory failure"));
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        entries.push((entry.file_name(), entry.path()));
    }
    #[cfg(all(unix, debug_assertions))]
    for name in testing::injected_non_utf8_entries(dir) {
        entries.push((name.clone(), dir.join(name)));
    }
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(entries)
}

fn walk_tree(
    dir: &Path,
    rel_prefix: &str,
    shelf: Option<&str>,
    year: Option<i32>,
    state: &mut WalkState,
) {
    let entries = match sorted_entries(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            state.complete = false;
            push_issue(
                &mut state.issues,
                IssueKind::Vanished,
                Some(rel_prefix.to_string()),
                "folder vanished during scan".to_string(),
            );
            return;
        }
        Err(error) => {
            state.complete = false;
            push_issue(
                &mut state.issues,
                IssueKind::DirectoryUnreadable,
                Some(rel_prefix.to_string()),
                format!("{:?}", error.kind()),
            );
            return;
        }
    };
    state.listed_dirs.insert(
        metadata::normalize_rel_path(rel_prefix),
        listed_names(&entries),
    );
    for (os_name, path) in entries {
        let Some(name) = os_name.to_str() else {
            state.complete = false;
            push_issue(
                &mut state.issues,
                IssueKind::UnsupportedEntry,
                Some(format!("{rel_prefix}/{}", os_name.to_string_lossy())),
                "name is not valid UTF-8".to_string(),
            );
            continue;
        };
        if is_ignored_name(name) {
            continue;
        }
        let rel_path = format!("{rel_prefix}/{name}");
        if !metadata::is_valid_rel_path(&rel_path) {
            state.complete = false;
            push_issue(
                &mut state.issues,
                IssueKind::UnsupportedEntry,
                Some(rel_path),
                "unsupported name on this system".to_string(),
            );
            continue;
        }
        let kind = match kind_of(&path) {
            Ok(kind) => kind,
            Err(VaultError::Io { source, .. }) => {
                state.complete = false;
                push_issue(
                    &mut state.issues,
                    issue_kind_for_io(source.kind()),
                    Some(rel_path),
                    format!("{:?}", source.kind()),
                );
                continue;
            }
            Err(_) => {
                state.complete = false;
                push_issue(
                    &mut state.issues,
                    IssueKind::Unavailable,
                    Some(rel_path),
                    "cannot inspect entry".to_string(),
                );
                continue;
            }
        };
        match kind {
            Some(EntryKind::Dir) => {
                walk_tree(&path, &rel_path, shelf, year, state);
            }
            Some(EntryKind::File) => {
                scan_regular_file(state, &path, rel_path, shelf, year);
            }
            Some(EntryKind::Link) => {
                state.complete = false;
                push_issue(
                    &mut state.issues,
                    IssueKind::SkippedLink,
                    Some(rel_path),
                    "symbolic link or junction not followed".to_string(),
                );
            }
            Some(EntryKind::Other) => {
                state.complete = false;
                push_issue(
                    &mut state.issues,
                    IssueKind::UnsupportedEntry,
                    Some(rel_path),
                    "unsupported entry type".to_string(),
                );
            }
            None => {
                state.complete = false;
                push_issue(
                    &mut state.issues,
                    IssueKind::Vanished,
                    Some(rel_path),
                    "entry vanished during scan".to_string(),
                );
            }
        }
    }
}

fn walk_shelf(root: &Path, shelf: ShelfKind, state: &mut WalkState) -> Result<(), VaultError> {
    let shelf_path = paths::shelf_dir(root, shelf);
    if !require_dir_if_exists(&shelf_path)? {
        return Ok(());
    }
    let shelf_name = shelf.folder_name();
    let entries = match sorted_entries(&shelf_path) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            state.complete = false;
            push_issue(
                &mut state.issues,
                IssueKind::Vanished,
                Some(shelf_name.to_string()),
                "shelf vanished during scan".to_string(),
            );
            return Ok(());
        }
        Err(error) => {
            state.complete = false;
            push_issue(
                &mut state.issues,
                IssueKind::DirectoryUnreadable,
                Some(shelf_name.to_string()),
                format!("{:?}", error.kind()),
            );
            return Ok(());
        }
    };
    state.listed_dirs.insert(
        metadata::normalize_rel_path(shelf_name),
        listed_names(&entries),
    );
    for (os_name, path) in entries {
        let Some(name) = os_name.to_str() else {
            state.complete = false;
            push_issue(
                &mut state.issues,
                IssueKind::UnsupportedEntry,
                Some(format!("{shelf_name}/{}", os_name.to_string_lossy())),
                "name is not valid UTF-8".to_string(),
            );
            continue;
        };
        if is_ignored_name(name) {
            continue;
        }
        let rel_path = format!("{shelf_name}/{name}");
        if !metadata::is_valid_rel_path(&rel_path) {
            state.complete = false;
            push_issue(
                &mut state.issues,
                IssueKind::UnsupportedEntry,
                Some(rel_path),
                "unsupported name on this system".to_string(),
            );
            continue;
        }
        let kind = match kind_of(&path) {
            Ok(kind) => kind,
            Err(VaultError::Io { source, .. }) => {
                state.complete = false;
                push_issue(
                    &mut state.issues,
                    issue_kind_for_io(source.kind()),
                    Some(rel_path),
                    format!("{:?}", source.kind()),
                );
                continue;
            }
            Err(error) => return Err(error),
        };
        match kind {
            Some(EntryKind::Link) => {
                state.complete = false;
                push_issue(
                    &mut state.issues,
                    IssueKind::SkippedLink,
                    Some(rel_path),
                    "symbolic link or junction not followed".to_string(),
                );
            }
            Some(EntryKind::Dir) => {
                let parsed_year = year_name(name);
                walk_tree(&path, &rel_path, Some(shelf_name), parsed_year, state);
            }
            Some(EntryKind::File) => {
                if year_name(name).is_some() {
                    state.complete = false;
                    push_issue(
                        &mut state.issues,
                        IssueKind::UnsupportedEntry,
                        Some(rel_path),
                        "year folder is not a directory".to_string(),
                    );
                    continue;
                }
                scan_regular_file(state, &path, rel_path, Some(shelf_name), None);
            }
            Some(EntryKind::Other) | None => {
                state.complete = false;
                let issue_kind = if kind.is_none() {
                    IssueKind::Vanished
                } else {
                    IssueKind::UnsupportedEntry
                };
                push_issue(
                    &mut state.issues,
                    issue_kind,
                    Some(rel_path),
                    "unsupported shelf entry".to_string(),
                );
            }
        }
    }
    Ok(())
}

fn metadata_error_issue_kind(error: &MetadataError, for_ocr: bool) -> IssueKind {
    match error {
        MetadataError::Corrupt { .. } => {
            if for_ocr {
                IssueKind::CorruptOcr
            } else {
                IssueKind::CorruptMetadata
            }
        }
        MetadataError::UnsupportedVersion { .. } => IssueKind::NewerMetadata,
        MetadataError::TooLarge { .. } => {
            if for_ocr {
                IssueKind::OversizedOcr
            } else {
                IssueKind::OversizedMetadata
            }
        }
        MetadataError::Link { .. } => IssueKind::SkippedLink,
        _ => {
            if for_ocr {
                IssueKind::InvalidOcr
            } else {
                IssueKind::InvalidMetadata
            }
        }
    }
}

fn load_metadata_records(
    vault: &Path,
    issues: &mut Vec<VaultIssue>,
    recovery: &mut Vec<VaultIssue>,
    complete: &mut bool,
) -> BTreeMap<String, Metadata> {
    let mut records = BTreeMap::new();
    let dir = metadata::metadata_dir(vault);
    match kind_of(&dir) {
        Ok(Some(EntryKind::Dir)) => {}
        Ok(Some(EntryKind::Link)) => {
            *complete = false;
            let issue = VaultIssue {
                kind: IssueKind::SkippedLink,
                rel_path: Some(".ligpit/metadata".to_string()),
                detail: "metadata folder is a link; skipped".to_string(),
            };
            issues.push(issue.clone());
            recovery.push(issue);
            return records;
        }
        Ok(Some(_)) => {
            *complete = false;
            let issue = VaultIssue {
                kind: IssueKind::DirectoryUnreadable,
                rel_path: Some(".ligpit/metadata".to_string()),
                detail: "metadata path is not a folder".to_string(),
            };
            issues.push(issue.clone());
            recovery.push(issue);
            return records;
        }
        Ok(None) => return records,
        Err(_) => {
            *complete = false;
            return records;
        }
    }
    let entries = match sorted_entries(&dir) {
        Ok(entries) => entries,
        Err(error) => {
            *complete = false;
            let issue = VaultIssue {
                kind: IssueKind::DirectoryUnreadable,
                rel_path: Some(".ligpit/metadata".to_string()),
                detail: format!("{:?}", error.kind()),
            };
            issues.push(issue.clone());
            recovery.push(issue);
            return records;
        }
    };
    for (os_name, _) in entries {
        let Some(name) = os_name.to_str() else {
            *complete = false;
            let issue = VaultIssue {
                kind: IssueKind::InvalidMetadataName,
                rel_path: Some(format!(".ligpit/metadata/{}", os_name.to_string_lossy())),
                detail: "metadata file name is not valid UTF-8".to_string(),
            };
            issues.push(issue.clone());
            recovery.push(issue);
            continue;
        };
        if is_ignored_name(name) {
            continue;
        }
        let Some(stem) = name.strip_suffix(".json") else {
            let issue = VaultIssue {
                kind: IssueKind::InvalidMetadataName,
                rel_path: Some(format!(".ligpit/metadata/{name}")),
                detail: "metadata file name is not a content hash".to_string(),
            };
            issues.push(issue.clone());
            recovery.push(issue);
            continue;
        };
        if !metadata::is_valid_sha256(stem) {
            let issue = VaultIssue {
                kind: IssueKind::InvalidMetadataName,
                rel_path: Some(format!(".ligpit/metadata/{name}")),
                detail: "metadata file name is not a content hash".to_string(),
            };
            issues.push(issue.clone());
            recovery.push(issue);
            continue;
        }
        match metadata::read_metadata(vault, stem) {
            Ok(Some(record)) => {
                records.insert(record.sha256.clone(), record);
            }
            Ok(None) => {}
            Err(error) => {
                let kind = metadata_error_issue_kind(&error, false);
                let issue = VaultIssue {
                    kind,
                    rel_path: Some(format!(".ligpit/metadata/{name}")),
                    detail: error.to_string(),
                };
                issues.push(issue.clone());
                recovery.push(issue);
            }
        }
    }
    records
}

fn load_ocr_records(
    vault: &Path,
    issues: &mut Vec<VaultIssue>,
    complete: &mut bool,
) -> BTreeMap<String, OcrRecord> {
    let mut records = BTreeMap::new();
    let dir = metadata::ocr_dir(vault);
    match kind_of(&dir) {
        Ok(Some(EntryKind::Dir)) => {}
        Ok(Some(EntryKind::Link)) => {
            *complete = false;
            push_issue(
                issues,
                IssueKind::SkippedLink,
                Some(".ligpit/ocr".to_string()),
                "OCR folder is a link; skipped".to_string(),
            );
            return records;
        }
        Ok(Some(_)) => {
            *complete = false;
            push_issue(
                issues,
                IssueKind::DirectoryUnreadable,
                Some(".ligpit/ocr".to_string()),
                "OCR path is not a folder".to_string(),
            );
            return records;
        }
        Ok(None) => return records,
        Err(_) => {
            *complete = false;
            return records;
        }
    }
    let entries = match sorted_entries(&dir) {
        Ok(entries) => entries,
        Err(error) => {
            *complete = false;
            push_issue(
                issues,
                IssueKind::DirectoryUnreadable,
                Some(".ligpit/ocr".to_string()),
                format!("{:?}", error.kind()),
            );
            return records;
        }
    };
    for (os_name, _) in entries {
        let Some(name) = os_name.to_str() else {
            *complete = false;
            push_issue(
                issues,
                IssueKind::InvalidOcr,
                Some(format!(".ligpit/ocr/{}", os_name.to_string_lossy())),
                "OCR file name is not valid UTF-8".to_string(),
            );
            continue;
        };
        if is_ignored_name(name) {
            continue;
        }
        let Some(stem) = name.strip_suffix(".txt") else {
            push_issue(
                issues,
                IssueKind::InvalidOcr,
                Some(format!(".ligpit/ocr/{name}")),
                "OCR file name is not a content hash".to_string(),
            );
            continue;
        };
        if !metadata::is_valid_sha256(stem) {
            push_issue(
                issues,
                IssueKind::InvalidOcr,
                Some(format!(".ligpit/ocr/{name}")),
                "OCR file name is not a content hash".to_string(),
            );
            continue;
        }
        match metadata::read_ocr_record(vault, stem) {
            Ok(Some(record)) => {
                records.insert(stem.to_string(), record);
            }
            Ok(None) => {}
            Err(error) => {
                let kind = metadata_error_issue_kind(&error, true);
                push_issue(
                    issues,
                    kind,
                    Some(format!(".ligpit/ocr/{name}")),
                    error.to_string(),
                );
            }
        }
    }
    records
}

fn validate_scan_structure(root: &Path) -> Result<(), VaultError> {
    let root_exists = require_dir_if_exists(root)?;
    if !root_exists {
        return Err(VaultError::Io {
            path: root.to_path_buf(),
            source: io::Error::new(io::ErrorKind::NotFound, "vault folder does not exist"),
        });
    }
    let _ = require_dir_if_exists(&root.join(".ligpit"))?;
    let _ = require_dir_if_exists(&root.join("Inbox"))?;
    for shelf in paths::shelves() {
        let _ = require_dir_if_exists(&paths::shelf_dir(root, shelf))?;
    }
    Ok(())
}

fn path_may_exist(root: &Path, rel_path: &str) -> bool {
    match fs::symlink_metadata(root.join(rel_path)) {
        Ok(_) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(_) => true,
    }
}

fn listed_path_proved_gone(
    listed_dirs: &BTreeMap<String, HashSet<String>>,
    rel_path: &str,
) -> bool {
    let normalized = metadata::normalize_rel_path(rel_path);
    let components: Vec<&str> = normalized.split('/').collect();
    for depth in (0..components.len()).rev() {
        let ancestor = components[..depth].join("/");
        let next = components[depth];
        if let Some(names) = listed_dirs.get(&ancestor) {
            return !names.contains(next);
        }
    }
    false
}

fn migration_deferred(
    issues: &mut Vec<VaultIssue>,
    recovery: &mut Vec<VaultIssue>,
    rel_path: &str,
    reason: &str,
) {
    let issue = VaultIssue {
        kind: IssueKind::MigrationDeferred,
        rel_path: Some(rel_path.to_string()),
        detail: format!("metadata migration held: {reason}"),
    };
    issues.push(issue.clone());
    recovery.push(issue);
}

pub fn scan_vault(root: impl AsRef<Path>) -> Result<VaultScan, VaultError> {
    scan_vault_with_known(root, None)
}

fn scan_vault_with_known(
    root: impl AsRef<Path>,
    known: Option<HashMap<String, KnownFile>>,
) -> Result<VaultScan, VaultError> {
    #[cfg(debug_assertions)]
    testing::record_scan_call();
    let root = root.as_ref().to_path_buf();
    validate_scan_structure(&root)?;

    let mut issues = Vec::new();
    let mut recovery = Vec::new();
    let mut initial_complete = true;

    let known_root_keys: Vec<String> = paths::shelves()
        .into_iter()
        .map(|shelf| paths::collision_key(shelf.folder_name()))
        .chain(std::iter::once(paths::collision_key("Inbox")))
        .collect();
    let mut migration_possible_old_hash = false;
    for shelf in paths::shelves() {
        if !require_dir_if_exists(&paths::shelf_dir(&root, shelf))? {
            migration_possible_old_hash = true;
        }
    }
    if !require_dir_if_exists(&root.join("Inbox"))? {
        migration_possible_old_hash = true;
    }
    let root_entries = sorted_entries(&root).map_err(|source| VaultError::Io {
        path: root.clone(),
        source,
    })?;
    let mut listed_dirs: BTreeMap<String, HashSet<String>> = BTreeMap::new();
    listed_dirs.insert(String::new(), listed_names(&root_entries));
    for (os_name, _) in root_entries {
        let Some(name) = os_name.to_str() else {
            initial_complete = false;
            push_issue(
                &mut issues,
                IssueKind::UnsupportedEntry,
                None,
                "root entry name is not valid UTF-8".to_string(),
            );
            continue;
        };
        if is_ignored_name(name) {
            continue;
        }
        if !known_root_keys.contains(&paths::collision_key(name)) {
            migration_possible_old_hash = true;
        }
    }

    let mut metadata_records =
        load_metadata_records(&root, &mut issues, &mut recovery, &mut initial_complete);
    let ocr_records = load_ocr_records(&root, &mut issues, &mut initial_complete);

    let mut walk = WalkState {
        files: Vec::new(),
        listed_dirs,
        issues: Vec::new(),
        complete: initial_complete,
        known,
    };
    let inbox = root.join("Inbox");
    if matches!(kind_of(&inbox)?, Some(EntryKind::Dir)) {
        walk_tree(&inbox, "Inbox", None, None, &mut walk);
    }
    for shelf in paths::shelves() {
        walk_shelf(&root, shelf, &mut walk)?;
    }
    issues.extend(walk.issues);
    let listed_dirs = walk.listed_dirs;
    let mut files = walk.files;
    files.sort_by(|left, right| left.rel_path.cmp(&right.rel_path));
    let scan_complete = walk.complete;
    let migration_complete = scan_complete && !migration_possible_old_hash;
    let present_hashes: HashSet<String> = files.iter().map(|file| file.sha256.clone()).collect();

    let mut migrations = Vec::new();
    let mut processed_paths: HashSet<(String, String)> = HashSet::new();
    for file in &files {
        let key = (
            file.sha256.clone(),
            metadata::normalize_rel_path(&file.rel_path),
        );
        if !processed_paths.insert(key) {
            continue;
        }
        let current = metadata_records.get(&file.sha256).cloned();
        if current.as_ref().is_some_and(Metadata::has_user_values) {
            continue;
        }
        let candidates: Vec<Metadata> = metadata_records
            .values()
            .filter(|record| {
                record.sha256 != file.sha256
                    && metadata::same_rel_path(&record.last_known_rel_path, &file.rel_path)
            })
            .cloned()
            .collect();
        if candidates.len() > 1 {
            let issue = VaultIssue {
                kind: IssueKind::AmbiguousMetadata,
                rel_path: Some(file.rel_path.clone()),
                detail: "multiple metadata records match this path".to_string(),
            };
            issues.push(issue.clone());
            recovery.push(issue);
        } else if let Some(old) = candidates.into_iter().next() {
            if present_hashes.contains(&old.sha256) {
                migration_deferred(
                    &mut issues,
                    &mut recovery,
                    &file.rel_path,
                    "the earlier file is still in the Vault",
                );
            } else if !migration_complete {
                let reason = if !scan_complete {
                    "the scan is incomplete"
                } else {
                    "some Vault folders were not scanned"
                };
                migration_deferred(&mut issues, &mut recovery, &file.rel_path, reason);
            } else {
                match metadata::migrate_metadata(&root, &old.sha256, &file.sha256, &file.rel_path) {
                    Ok(migrated) => {
                        metadata_records.remove(&old.sha256);
                        metadata_records.insert(file.sha256.clone(), migrated);
                        migrations.push(Migration {
                            old_sha256: old.sha256,
                            new_sha256: file.sha256.clone(),
                            rel_path: file.rel_path.clone(),
                        });
                    }
                    Err(error) => {
                        let issue = VaultIssue {
                            kind: IssueKind::MigrationFailed,
                            rel_path: Some(file.rel_path.clone()),
                            detail: error.to_string(),
                        };
                        issues.push(issue.clone());
                        recovery.push(issue);
                    }
                }
            }
        }
    }

    let mut paths_by_sha: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for file in &files {
        paths_by_sha
            .entry(file.sha256.clone())
            .or_default()
            .push(file.rel_path.clone());
    }
    for (sha256, paths) in &paths_by_sha {
        let Some(record) = metadata_records.get(sha256).cloned() else {
            continue;
        };
        let recorded_path_still_present = paths
            .iter()
            .any(|path| metadata::same_rel_path(path, &record.last_known_rel_path));
        if recorded_path_still_present {
            continue;
        }
        let Some(new_path) = paths.first() else {
            continue;
        };
        let mut updated = record;
        updated.last_known_rel_path = new_path.clone();
        match metadata::write_metadata(&root, &updated) {
            Ok(()) => {
                metadata_records.insert(sha256.clone(), updated);
            }
            Err(error) => push_issue(
                &mut issues,
                IssueKind::MetadataWriteFailed,
                Some(new_path.clone()),
                error.to_string(),
            ),
        }
    }

    let mut requeued_ocr = 0usize;
    let mut readable_hashes = HashSet::new();
    let mut readable_paths = HashSet::new();
    for file in &mut files {
        file.metadata = metadata_records.get(&file.sha256).cloned();
        readable_hashes.insert(file.sha256.clone());
        readable_paths.insert(metadata::normalize_rel_path(&file.rel_path));
        if !crate::intake::is_accepted_extension(&file.ext) {
            file.ocr_state = "unsupported".to_string();
            file.ocr_engine = None;
            file.ocr_text = None;
            continue;
        }
        match ocr_records.get(&file.sha256) {
            Some(record) => {
                file.ocr_state = record.state.clone();
                file.ocr_engine = record.engine.clone();
                file.ocr_text = if record.text.is_empty() {
                    None
                } else {
                    Some(record.text.clone())
                };
                if record.state == "queued" {
                    requeued_ocr += 1;
                }
            }
            None => {
                file.ocr_state = "queued".to_string();
                file.ocr_engine = None;
                file.ocr_text = None;
                requeued_ocr += 1;
            }
        }
    }

    let mut reminder_metadata: Vec<Metadata> = metadata_records
        .values()
        .filter(|record| {
            let content_found = readable_hashes.contains(&record.sha256);
            let path_gone = listed_path_proved_gone(&listed_dirs, &record.last_known_rel_path);
            !(!content_found && path_gone && migration_complete)
        })
        .cloned()
        .collect();
    reminder_metadata.sort_by(|left, right| left.sha256.cmp(&right.sha256));

    let mut eligible_by_path: BTreeMap<String, Vec<Metadata>> = BTreeMap::new();
    for record in &reminder_metadata {
        if readable_hashes.contains(&record.sha256)
            || listed_path_proved_gone(&listed_dirs, &record.last_known_rel_path)
        {
            continue;
        }
        eligible_by_path
            .entry(metadata::normalize_rel_path(&record.last_known_rel_path))
            .or_default()
            .push(record.clone());
    }
    let mut placeholders = Vec::new();
    for (normalized_path, records) in eligible_by_path {
        if readable_paths.contains(&normalized_path) || records.len() != 1 {
            continue;
        }
        let Some(record) = records.into_iter().next() else {
            continue;
        };
        let rel_path = record.last_known_rel_path.clone();
        let (shelf, year) = shelf_and_year_for_path(&rel_path);
        let ext = extension_for_path(&rel_path);
        let (bytes, mtime) = file_stat_without_open(&root.join(&rel_path));
        let (ocr_state, ocr_engine, ocr_text) = match ocr_records.get(&record.sha256) {
            Some(ocr) => (
                ocr.state.clone(),
                ocr.engine.clone(),
                if ocr.text.is_empty() {
                    None
                } else {
                    Some(ocr.text.clone())
                },
            ),
            None => {
                requeued_ocr += 1;
                ("queued".to_string(), None, None)
            }
        };
        placeholders.push(ScannedFile {
            rel_path,
            sha256: record.sha256.clone(),
            bytes,
            mtime_ms: mtime,
            ext,
            shelf,
            year,
            metadata: Some(record),
            ocr_state,
            ocr_engine,
            ocr_text,
        });
    }
    placeholders.sort_by(|left, right| left.rel_path.cmp(&right.rel_path));

    Ok(VaultScan {
        root,
        files,
        placeholders,
        reminder_metadata,
        listed_dirs,
        issues,
        recovery,
        migrations,
        complete: scan_complete,
        migration_complete,
        requeued_ocr,
    })
}

fn basename(rel_path: &str) -> &str {
    rel_path.rsplit('/').next().unwrap_or(rel_path)
}

struct PreviousRow {
    row: db::FileRow,
    fts_name: Option<String>,
    fts_ocr: Option<String>,
}

fn previous_rows_sql() -> String {
    format!(
        "SELECT {}, fts.name, fts.ocr_text
         FROM files f
         LEFT JOIN files_fts fts ON fts.rowid = f.id
         ORDER BY f.vault_rel_path",
        db::FILE_ROW_COLUMNS
    )
}

fn load_previous_rows(conn: &Connection) -> Result<Vec<PreviousRow>, db::DbError> {
    let sql = previous_rows_sql();
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |row| {
        Ok(PreviousRow {
            row: db::file_row_from_row(row)?,
            fts_name: row.get(19)?,
            fts_ocr: row.get(20)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn insert_scanned_file(tx: &Transaction<'_>, file: &ScannedFile) -> Result<(), rusqlite::Error> {
    let metadata = file.metadata.as_ref();
    let date = metadata.and_then(|record| record.date.clone());
    let store = metadata.and_then(|record| record.store.clone());
    let item = metadata.and_then(|record| record.item.clone());
    let due_date = metadata.and_then(|record| record.due_date.clone());
    let reminder_note = metadata.and_then(|record| record.reminder_note.clone());
    let state = metadata
        .map(|record| record.state.clone())
        .unwrap_or_else(|| "none".to_string());
    let snoozed_until = metadata.and_then(|record| record.snoozed_until.clone());
    let filed_at_us = metadata.and_then(|record| record.filed_at_us);
    let rotated_deg = metadata.and_then(|record| record.rotated_deg).unwrap_or(0);
    tx.execute(
        "INSERT INTO files (
            vault_rel_path, sha256, bytes, mtime_ms, ext, shelf, year,
            date_text, store_text, item_text, due_date, reminder_note,
            state, snoozed_until, ocr_state, ocr_engine, rotated_deg, filed_at_us
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
        params![
            file.rel_path,
            file.sha256,
            file.bytes as i64,
            file.mtime_ms,
            file.ext,
            file.shelf,
            file.year,
            date,
            store,
            item,
            due_date,
            reminder_note,
            state,
            snoozed_until,
            file.ocr_state,
            file.ocr_engine,
            rotated_deg,
            filed_at_us,
        ],
    )?;
    let file_id = tx.last_insert_rowid();
    let name = search::index_text(basename(&file.rel_path));
    let ocr_text = search::index_text(file.ocr_text.as_deref().unwrap_or(""));
    tx.execute(
        "INSERT INTO files_fts (rowid, file_id, name, ocr_text) VALUES (?1, ?1, ?2, ?3)",
        params![file_id, name, ocr_text],
    )?;
    Ok(())
}

fn insert_previous_row(
    tx: &Transaction<'_>,
    previous: &PreviousRow,
) -> Result<(), rusqlite::Error> {
    let row = &previous.row;
    tx.execute(
        "INSERT INTO files (
            vault_rel_path, sha256, bytes, mtime_ms, ext, shelf, year,
            date_text, store_text, item_text, due_date, reminder_note,
            state, snoozed_until, ocr_state, ocr_engine, rotated_deg, filed_at_us
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
        params![
            row.vault_rel_path,
            row.sha256,
            row.bytes,
            row.mtime_ms,
            row.ext,
            row.shelf,
            row.year,
            row.date_text,
            row.store_text,
            row.item_text,
            row.due_date,
            row.reminder_note,
            row.state,
            row.snoozed_until,
            row.ocr_state,
            row.ocr_engine,
            row.rotated_deg,
            row.filed_at_us,
        ],
    )?;
    let file_id = tx.last_insert_rowid();
    let fallback_name = search::index_text(basename(&row.vault_rel_path));
    let name = previous
        .fts_name
        .as_deref()
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or(fallback_name);
    let ocr_text = previous.fts_ocr.clone().unwrap_or_default();
    tx.execute(
        "INSERT INTO files_fts (rowid, file_id, name, ocr_text) VALUES (?1, ?1, ?2, ?3)",
        params![file_id, name, ocr_text],
    )?;
    Ok(())
}

fn path_proved_gone(
    scan: &VaultScan,
    read_paths_by_sha: &BTreeMap<String, Vec<String>>,
    root: &Path,
    previous_path: &str,
    sha256: &str,
) -> bool {
    let normalized = metadata::normalize_rel_path(previous_path);
    if listed_path_proved_gone(&scan.listed_dirs, previous_path) {
        return true;
    }
    let read_elsewhere = read_paths_by_sha
        .get(sha256)
        .is_some_and(|paths| paths.iter().any(|path| path != &normalized));
    read_elsewhere && !path_may_exist(root, previous_path)
}

pub fn rebuild_index(root: impl AsRef<Path>, db: &Db) -> Result<RebuildReport, VaultError> {
    let mut scan = scan_vault(root)?;
    let root = scan.root.clone();
    let conn = db.lock_conn()?;
    let result: Result<(usize, usize), db::DbError> = (|| {
        let previous = load_previous_rows(&conn)?;
        let previous_locked: HashSet<String> = previous
            .iter()
            .filter(|entry| entry.row.ocr_state == "needs_password")
            .map(|entry| entry.row.sha256.clone())
            .collect();
        for file in &mut scan.files {
            if file.ocr_state == "queued" && previous_locked.contains(&file.sha256) {
                file.ocr_state = "needs_password".to_string();
                if scan.requeued_ocr > 0 {
                    scan.requeued_ocr -= 1;
                }
            }
        }
        let readable_paths: HashSet<String> = scan
            .files
            .iter()
            .map(|file| metadata::normalize_rel_path(&file.rel_path))
            .collect();
        let mut read_paths_by_sha: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for file in &scan.files {
            read_paths_by_sha
                .entry(file.sha256.clone())
                .or_default()
                .push(metadata::normalize_rel_path(&file.rel_path));
        }
        // File ids belong to one index build; every rebuild assigns fresh ids.
        // Nothing outside the current index should rely on an old id.
        let tx = conn.unchecked_transaction()?;
        tx.execute("DELETE FROM files", [])?;
        tx.execute("DELETE FROM reminders", [])?;
        tx.execute("DELETE FROM files_fts", [])?;
        let mut inserted_paths: HashSet<String> = HashSet::new();
        let mut files_indexed = 0usize;
        for file in &scan.files {
            insert_scanned_file(&tx, file)?;
            inserted_paths.insert(metadata::normalize_rel_path(&file.rel_path));
            files_indexed += 1;
        }
        for previous_row in &previous {
            let normalized = metadata::normalize_rel_path(&previous_row.row.vault_rel_path);
            if readable_paths.contains(&normalized) || inserted_paths.contains(&normalized) {
                continue;
            }
            if path_proved_gone(
                &scan,
                &read_paths_by_sha,
                &root,
                &previous_row.row.vault_rel_path,
                &previous_row.row.sha256,
            ) {
                continue;
            }
            insert_previous_row(&tx, previous_row)?;
            inserted_paths.insert(normalized);
            files_indexed += 1;
        }
        for placeholder in &scan.placeholders {
            let normalized = metadata::normalize_rel_path(&placeholder.rel_path);
            if readable_paths.contains(&normalized) || inserted_paths.contains(&normalized) {
                continue;
            }
            insert_scanned_file(&tx, placeholder)?;
            inserted_paths.insert(normalized);
            files_indexed += 1;
        }
        for record in &scan.reminder_metadata {
            if let Some(due_date) = record.due_date.as_deref() {
                tx.execute(
                    "INSERT OR IGNORE INTO reminders (sha256, due_date, note, state, snoozed_until)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        record.sha256,
                        due_date,
                        record.reminder_note,
                        record.state,
                        record.snoozed_until,
                    ],
                )?;
            }
        }
        let reminders: i64 =
            tx.query_row("SELECT COUNT(*) FROM reminders", [], |row| row.get(0))?;
        tx.commit()?;
        Ok((files_indexed, reminders as usize))
    })();
    let (files_indexed, reminders) = result?;
    Ok(RebuildReport {
        files_indexed,
        reminders,
        requeued_ocr: scan.requeued_ocr,
        complete: scan.complete,
        issues: scan.issues,
        recovery: scan.recovery,
        migrations: scan.migrations,
    })
}

struct ScannedMetadataFields {
    date: Option<String>,
    store: Option<String>,
    item: Option<String>,
    due_date: Option<String>,
    reminder_note: Option<String>,
    state: String,
    snoozed_until: Option<String>,
    filed_at_us: Option<i64>,
    rotated_deg: i32,
}

fn scanned_metadata_fields(file: &ScannedFile) -> ScannedMetadataFields {
    let record = file.metadata.as_ref();
    ScannedMetadataFields {
        date: record.and_then(|metadata| metadata.date.clone()),
        store: record.and_then(|metadata| metadata.store.clone()),
        item: record.and_then(|metadata| metadata.item.clone()),
        due_date: record.and_then(|metadata| metadata.due_date.clone()),
        reminder_note: record.and_then(|metadata| metadata.reminder_note.clone()),
        state: record
            .map(|metadata| metadata.state.clone())
            .unwrap_or_else(|| "none".to_string()),
        snoozed_until: record.and_then(|metadata| metadata.snoozed_until.clone()),
        filed_at_us: record.and_then(|metadata| metadata.filed_at_us),
        rotated_deg: record
            .and_then(|metadata| metadata.rotated_deg)
            .unwrap_or(0),
    }
}

fn insert_reconciled_row(tx: &Transaction<'_>, file: &ScannedFile) -> Result<i64, rusqlite::Error> {
    let fields = scanned_metadata_fields(file);
    tx.execute(
        "INSERT INTO files (
            vault_rel_path, sha256, bytes, mtime_ms, ext, shelf, year,
            date_text, store_text, item_text, due_date, reminder_note,
            state, snoozed_until, ocr_state, ocr_engine, rotated_deg, filed_at_us
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
        params![
            file.rel_path,
            file.sha256,
            file.bytes as i64,
            file.mtime_ms,
            file.ext,
            file.shelf,
            file.year,
            fields.date,
            fields.store,
            fields.item,
            fields.due_date,
            fields.reminder_note,
            fields.state,
            fields.snoozed_until,
            file.ocr_state,
            file.ocr_engine,
            fields.rotated_deg,
            fields.filed_at_us,
        ],
    )?;
    let id = tx.last_insert_rowid();
    let name = search::index_text(basename(&file.rel_path));
    let ocr_text = search::index_text(file.ocr_text.as_deref().unwrap_or(""));
    tx.execute(
        "INSERT INTO files_fts (rowid, file_id, name, ocr_text) VALUES (?1, ?1, ?2, ?3)",
        params![id, name, ocr_text],
    )?;
    Ok(id)
}

fn replace_fts_row(
    tx: &Transaction<'_>,
    id: i64,
    name: &str,
    ocr_text: &str,
) -> Result<(), rusqlite::Error> {
    tx.execute("DELETE FROM files_fts WHERE rowid = ?1", [id])?;
    tx.execute(
        "INSERT INTO files_fts (rowid, file_id, name, ocr_text) VALUES (?1, ?1, ?2, ?3)",
        params![id, search::index_text(name), ocr_text],
    )?;
    Ok(())
}

struct ReconciledUpdate {
    id: i64,
    row: db::FileRow,
    rename: bool,
    fts_ocr: Option<String>,
    replace_fts: bool,
}

/// Reconciles the index with the Vault on every start. Unchanged files are
/// matched by path, size and modified time without being opened; only new or
/// changed files are hashed. Renames keep their row id when the content hash
/// matches a row whose old path is gone, and rows for deleted files are removed.
pub fn reconcile_index(root: impl AsRef<Path>, db: &Db) -> Result<RebuildReport, VaultError> {
    let root = root.as_ref().to_path_buf();
    let previous_rows = db.files()?;
    let known: HashMap<String, KnownFile> = previous_rows
        .iter()
        .map(|row| {
            (
                metadata::normalize_rel_path(&row.vault_rel_path),
                KnownFile {
                    sha256: row.sha256.clone(),
                    bytes: row.bytes.max(0) as u64,
                    mtime_ms: row.mtime_ms,
                },
            )
        })
        .collect();
    let scan = scan_vault_with_known(&root, Some(known))?;
    let result: Result<(usize, usize), db::DbError> = (|| {
        let conn = db.lock_conn()?;
        let tx = conn.unchecked_transaction()?;
        let mut fts_ocr_by_id: HashMap<i64, String> = HashMap::new();
        {
            let mut stmt = tx.prepare("SELECT rowid, ocr_text FROM files_fts")?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (id, text) = row?;
                fts_ocr_by_id.insert(id, text);
            }
        }

        let mut rows_by_path: BTreeMap<String, db::FileRow> = BTreeMap::new();
        let mut rename_candidates: BTreeMap<String, Vec<db::FileRow>> = BTreeMap::new();
        for row in &previous_rows {
            rows_by_path.insert(
                metadata::normalize_rel_path(&row.vault_rel_path),
                row.clone(),
            );
            rename_candidates
                .entry(row.sha256.clone())
                .or_default()
                .push(row.clone());
        }
        let scan_paths: HashSet<String> = scan
            .files
            .iter()
            .map(|file| metadata::normalize_rel_path(&file.rel_path))
            .collect();
        let mut matched_ids: HashSet<i64> = HashSet::new();
        let mut updates: Vec<ReconciledUpdate> = Vec::new();
        let mut inserts: Vec<&ScannedFile> = Vec::new();

        for file in &scan.files {
            let key = metadata::normalize_rel_path(&file.rel_path);
            let fields = scanned_metadata_fields(file);
            let expected_ocr_state = file.ocr_state.clone();
            let expected_ocr_engine = file.ocr_engine.clone();
            let expected_ocr_text = search::index_text(file.ocr_text.as_deref().unwrap_or(""));
            if let Some(existing) = rows_by_path.get(&key).cloned() {
                matched_ids.insert(existing.id);
                let stat_changed =
                    existing.bytes != file.bytes as i64 || existing.mtime_ms != file.mtime_ms;
                let sha_changed = existing.sha256 != file.sha256;
                let metadata_changed = existing.date_text != fields.date
                    || existing.store_text != fields.store
                    || existing.item_text != fields.item
                    || existing.due_date != fields.due_date
                    || existing.reminder_note != fields.reminder_note
                    || existing.state.as_deref().unwrap_or("none") != fields.state
                    || existing.snoozed_until != fields.snoozed_until
                    || existing.filed_at_us != fields.filed_at_us
                    || existing.rotated_deg != fields.rotated_deg;
                let ocr_row_changed = existing.ocr_state != expected_ocr_state
                    || existing.ocr_engine != expected_ocr_engine;
                let existing_ocr_text =
                    fts_ocr_by_id.get(&existing.id).cloned().unwrap_or_default();
                let ocr_text_changed = existing_ocr_text != expected_ocr_text;
                let path_changed = existing.vault_rel_path != file.rel_path;
                if !stat_changed
                    && !sha_changed
                    && !metadata_changed
                    && !ocr_row_changed
                    && !ocr_text_changed
                    && !path_changed
                {
                    continue;
                }
                let mut updated = existing.clone();
                updated.vault_rel_path = file.rel_path.clone();
                updated.bytes = file.bytes as i64;
                updated.mtime_ms = file.mtime_ms;
                updated.ext = file.ext.clone();
                updated.shelf = file.shelf.clone();
                updated.year = file.year;
                if sha_changed {
                    updated.sha256 = file.sha256.clone();
                }
                if sha_changed || metadata_changed {
                    updated.date_text = fields.date;
                    updated.store_text = fields.store;
                    updated.item_text = fields.item;
                    updated.due_date = fields.due_date;
                    updated.reminder_note = fields.reminder_note;
                    updated.state = Some(fields.state);
                    updated.snoozed_until = fields.snoozed_until;
                    updated.filed_at_us = fields.filed_at_us;
                    updated.rotated_deg = fields.rotated_deg;
                }
                if sha_changed || ocr_row_changed {
                    updated.ocr_state = expected_ocr_state;
                    updated.ocr_engine = expected_ocr_engine;
                }
                let replace_fts = sha_changed || ocr_text_changed || path_changed;
                let fts_ocr = if replace_fts {
                    Some(expected_ocr_text)
                } else {
                    None
                };
                updates.push(ReconciledUpdate {
                    id: existing.id,
                    row: updated,
                    rename: false,
                    fts_ocr,
                    replace_fts,
                });
                continue;
            }

            let rename = rename_candidates.get(&file.sha256).and_then(|list| {
                list.iter()
                    .find(|row| {
                        !matched_ids.contains(&row.id)
                            && !scan_paths
                                .contains(&metadata::normalize_rel_path(&row.vault_rel_path))
                    })
                    .cloned()
            });
            if let Some(existing) = rename {
                matched_ids.insert(existing.id);
                let mut updated = existing.clone();
                updated.vault_rel_path = file.rel_path.clone();
                updated.bytes = file.bytes as i64;
                updated.mtime_ms = file.mtime_ms;
                updated.ext = file.ext.clone();
                updated.shelf = file.shelf.clone();
                updated.year = file.year;
                updated.date_text = fields.date;
                updated.store_text = fields.store;
                updated.item_text = fields.item;
                updated.due_date = fields.due_date;
                updated.reminder_note = fields.reminder_note;
                updated.state = Some(fields.state);
                updated.snoozed_until = fields.snoozed_until;
                updated.filed_at_us = fields.filed_at_us;
                updated.rotated_deg = fields.rotated_deg;
                updated.ocr_state = expected_ocr_state;
                updated.ocr_engine = expected_ocr_engine;
                updates.push(ReconciledUpdate {
                    id: existing.id,
                    row: updated,
                    rename: true,
                    fts_ocr: Some(expected_ocr_text),
                    replace_fts: true,
                });
            } else {
                inserts.push(file);
            }
        }

        let mut removed: Vec<&db::FileRow> = Vec::new();
        for row in &previous_rows {
            if !matched_ids.contains(&row.id)
                && (scan.complete
                    || listed_path_proved_gone(&scan.listed_dirs, &row.vault_rel_path))
            {
                removed.push(row);
            }
        }
        for row in &removed {
            tx.execute("DELETE FROM files_fts WHERE rowid = ?1", [row.id])?;
            tx.execute("DELETE FROM files WHERE id = ?1", [row.id])?;
        }
        for update in updates.iter().filter(|update| update.rename) {
            tx.execute(
                "UPDATE files SET vault_rel_path = ?2 WHERE id = ?1",
                params![update.id, format!("\u{0}reconcile-{}", update.id)],
            )?;
        }
        for update in updates.iter().filter(|update| !update.rename) {
            let row = &update.row;
            tx.execute(
                "UPDATE files SET
                    vault_rel_path = ?2, sha256 = ?3, bytes = ?4, mtime_ms = ?5,
                    ext = ?6, shelf = ?7, year = ?8, date_text = ?9,
                    store_text = ?10, item_text = ?11, due_date = ?12,
                    reminder_note = ?13, state = ?14, snoozed_until = ?15,
                    ocr_state = ?16, ocr_engine = ?17, filed_at_us = ?18,
                    rotated_deg = ?19
                 WHERE id = ?1",
                params![
                    update.id,
                    row.vault_rel_path,
                    row.sha256,
                    row.bytes,
                    row.mtime_ms,
                    row.ext,
                    row.shelf,
                    row.year,
                    row.date_text,
                    row.store_text,
                    row.item_text,
                    row.due_date,
                    row.reminder_note,
                    row.state,
                    row.snoozed_until,
                    row.ocr_state,
                    row.ocr_engine,
                    row.filed_at_us,
                    row.rotated_deg,
                ],
            )?;
            if update.replace_fts {
                replace_fts_row(
                    &tx,
                    update.id,
                    basename(&row.vault_rel_path),
                    update.fts_ocr.as_deref().unwrap_or(""),
                )?;
            }
        }
        for update in updates.iter().filter(|update| update.rename) {
            let row = &update.row;
            tx.execute(
                "UPDATE files SET
                    vault_rel_path = ?2, sha256 = ?3, bytes = ?4, mtime_ms = ?5,
                    ext = ?6, shelf = ?7, year = ?8, date_text = ?9,
                    store_text = ?10, item_text = ?11, due_date = ?12,
                    reminder_note = ?13, state = ?14, snoozed_until = ?15,
                    ocr_state = ?16, ocr_engine = ?17, filed_at_us = ?18,
                    rotated_deg = ?19
                 WHERE id = ?1",
                params![
                    update.id,
                    row.vault_rel_path,
                    row.sha256,
                    row.bytes,
                    row.mtime_ms,
                    row.ext,
                    row.shelf,
                    row.year,
                    row.date_text,
                    row.store_text,
                    row.item_text,
                    row.due_date,
                    row.reminder_note,
                    row.state,
                    row.snoozed_until,
                    row.ocr_state,
                    row.ocr_engine,
                    row.filed_at_us,
                    row.rotated_deg,
                ],
            )?;
            replace_fts_row(
                &tx,
                update.id,
                basename(&row.vault_rel_path),
                update.fts_ocr.as_deref().unwrap_or(""),
            )?;
        }
        for file in &inserts {
            insert_reconciled_row(&tx, file)?;
        }
        tx.execute("DELETE FROM reminders", [])?;
        for record in &scan.reminder_metadata {
            if let Some(due_date) = record.due_date.as_deref() {
                tx.execute(
                    "INSERT OR IGNORE INTO reminders (sha256, due_date, note, state, snoozed_until)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        record.sha256,
                        due_date,
                        record.reminder_note,
                        record.state,
                        record.snoozed_until,
                    ],
                )?;
            }
        }
        let reminders: i64 =
            tx.query_row("SELECT COUNT(*) FROM reminders", [], |row| row.get(0))?;
        tx.commit()?;
        let removed_ids: HashSet<i64> = removed.iter().map(|row| row.id).collect();
        let kept_previous = previous_rows
            .iter()
            .filter(|row| !matched_ids.contains(&row.id) && !removed_ids.contains(&row.id))
            .count();
        Ok((scan.files.len() + kept_previous, reminders as usize))
    })();
    let (files_indexed, reminders) = result?;
    Ok(RebuildReport {
        files_indexed,
        reminders,
        requeued_ocr: scan.requeued_ocr,
        complete: scan.complete,
        issues: scan.issues,
        recovery: scan.recovery,
        migrations: scan.migrations,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignored_names_cover_dotfiles_partials_and_os_clutter() {
        assert!(is_ignored_name(".DS_Store"));
        assert!(is_ignored_name(".hidden.pdf"));
        assert!(is_ignored_name("desktop.ini"));
        assert!(is_ignored_name("Desktop.INI"));
        assert!(is_ignored_name("Thumbs.db"));
        assert!(is_ignored_name(".doc.ligpit-partial-1234"));
        assert!(is_ignored_name("doc.ligpit-partial-1234"));
        assert!(!is_ignored_name("receipt.pdf"));
    }

    #[test]
    fn previous_rows_query_uses_fts_rowid_index() {
        let conn = Connection::open_in_memory().expect("memory db");
        conn.execute_batch(db::SCHEMA_SQL).expect("schema");
        let sql = format!("EXPLAIN QUERY PLAN {}", previous_rows_sql());
        let mut stmt = conn.prepare(&sql).expect("plan query");
        let plan: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(3))
            .expect("plan rows")
            .map(|row| row.expect("plan row"))
            .collect();
        let plan = plan.join("\n");
        assert!(
            plan.contains("INDEX 0:= LEFT-JOIN"),
            "expected FTS rowid lookup plan, got:\n{plan}"
        );
    }
}
