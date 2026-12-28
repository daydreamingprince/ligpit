//! Atomic, no-clobber file copy and move operations for filing documents.
//!
//! A copy writes `.<name>.ligpit-partial-<random>` beside the destination,
//! hashes while streaming, syncs, verifies by re-reading, then publishes with
//! a no-clobber system call:
//!
//! - macOS: `renamex_np(..., RENAME_EXCL)`; Windows: `MoveFileExW` without
//!   `MOVEFILE_REPLACE_EXISTING`; Linux (dev/test): `renameat2(RENAME_NOREPLACE)`.
//!   All three fail instead of replacing an existing entry.
//! - Where the preferred call reports that the filesystem does not support it
//!   (for example exFAT or some network shares), publishing falls back to a
//!   hard link, which atomically fails if the destination exists, then unlinks
//!   the partial.
//! - Where hard links are also unsupported, publishing reserves the destination
//!   name with `create_new` (`O_CREAT|O_EXCL` / `CREATE_NEW`), which atomically
//!   refuses an existing file, then writes the already verified bytes into that
//!   exclusively created file, flushes and verifies it by re-reading. This
//!   fallback keeps the never-overwrite guarantee, though on those filesystems
//!   the new file becomes visible while it is being written; a crash can leave
//!   a final-named incomplete file (recovery is covered by the later journal
//!   work). If the destination cannot be reserved safely, the operation fails
//!   and the source is left untouched.
//!
//! Same-volume moves rename the source itself with the same exclusive rename
//! and collision loop, after hashing it and confirming it is still the same
//! regular file. The published file is hashed again after the rename, so a
//! file that changed around the rename gets a true published hash or a typed
//! error rather than a stale one. Across volumes, or when the filesystem does
//! not support the exclusive rename, moves fall back to the verified copy path.
//!
//! On the copy path the source is only deleted after the destination entry is
//! flushed and the source is re-confirmed to be the same unchanged file that
//! was copied. On Unix, partials are created with mode 0600 and published
//! copies keep the source mode without widening group/other access while
//! keeping the owner able to read and write. Modified timestamps, access times
//! and (on macOS and Windows) creation times are copied where the OS allows;
//! ACLs, owner, extended attributes, alternate streams and Windows file
//! attributes are not copied (unless a same-volume move preserves them through
//! a direct rename), and creation time is not preserved on platforms without a
//! settable creation time (the shipped platforms are macOS and Windows).
//!
//! Destination entries that are name-surrogate reparse points (symlinks and
//! junctions) are rejected; cloud placeholder tags such as OneDrive's are not
//! links. Source symlinks, directories and special files are rejected.

use crate::{metadata, paths};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use thiserror::Error;

const BUFFER_SIZE: usize = 64 * 1024;
const MAX_PUBLISH_ATTEMPTS: u64 = 10_000;
pub(crate) const MOVE_JOURNAL_VERSION: u32 = 1;

#[cfg(any(windows, test))]
fn windows_extended_path_string(raw: &str) -> String {
    if raw.starts_with(r"\\?\") {
        return raw.to_string();
    }
    let normalized = raw.replace('/', "\\");
    if normalized.starts_with(r"\\?\") {
        return normalized;
    }
    if let Some(rest) = normalized.strip_prefix(r"\\") {
        if !rest.is_empty() {
            return format!(r"\\?\UNC\{rest}");
        }
    }
    let bytes = normalized.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\' {
        return format!(r"\\?\{normalized}");
    }
    normalized
}

/// The extended-length Windows form for native calls, left alone elsewhere.
#[cfg(any(windows, test))]
pub(crate) fn windows_extended_path(path: &Path) -> PathBuf {
    PathBuf::from(windows_extended_path_string(&path.to_string_lossy()))
}

fn move_journal_name() -> String {
    format!("move-{:016x}.json", rand::random::<u64>())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MoveJournal {
    version: u32,
    host: String,
    pid: u32,
    sha256: String,
    source: String,
    destination: String,
    expected_identity: Option<String>,
    complete: bool,
}

#[cfg(unix)]
fn host_name_uncached() -> String {
    use std::os::raw::c_char;
    extern "C" {
        fn gethostname(name: *mut c_char, len: usize) -> i32;
    }
    let mut buffer = [0u8; 256];
    let result = unsafe { gethostname(buffer.as_mut_ptr().cast::<c_char>(), buffer.len()) };
    if result != 0 {
        return "unknown".to_string();
    }
    let end = buffer
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(buffer.len());
    let name = String::from_utf8_lossy(&buffer[..end]).trim().to_string();
    if name.is_empty() {
        "unknown".to_string()
    } else {
        name
    }
}

#[cfg(windows)]
fn host_name_uncached() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

#[cfg(not(any(unix, windows)))]
fn host_name_uncached() -> String {
    "unknown".to_string()
}

pub(crate) fn current_host_name() -> &'static str {
    static HOST: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HOST.get_or_init(host_name_uncached).as_str()
}

#[cfg(unix)]
pub(crate) fn process_is_alive(pid: u32) -> bool {
    use std::os::raw::c_int;
    extern "C" {
        fn kill(pid: c_int, sig: c_int) -> c_int;
    }
    if pid == 0 || pid > i32::MAX as u32 {
        return true;
    }
    let result = unsafe { kill(pid as c_int, 0) };
    if result == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() != Some(3)
}

#[cfg(windows)]
pub(crate) fn process_is_alive(pid: u32) -> bool {
    use std::ffi::c_void;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const ERROR_INVALID_PARAMETER: u32 = 87;
    const STILL_ACTIVE: u32 = 259;
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn GetExitCodeProcess(handle: *mut c_void, code: *mut u32) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn GetLastError() -> u32;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return unsafe { GetLastError() } != ERROR_INVALID_PARAMETER;
    }
    let mut code: u32 = 0;
    let ok = unsafe { GetExitCodeProcess(handle, &mut code) };
    unsafe { CloseHandle(handle) };
    ok == 0 || code == STILL_ACTIVE
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn process_is_alive(_pid: u32) -> bool {
    true
}

struct MoveJournalSource {
    vault_root: PathBuf,
    source_rel: String,
}

struct MoveJournalGuard {
    path: PathBuf,
    journal: MoveJournal,
    root: PathBuf,
}

impl MoveJournalGuard {
    fn create(
        source: &MoveJournalSource,
        destination: &Path,
        sha256: &str,
        expected_identity: Option<String>,
        complete: bool,
    ) -> Result<Self, FsError> {
        let destination_rel =
            vault_relative_string(&source.vault_root, destination).ok_or_else(|| {
                FsError::DestinationWrite {
                    path: destination.to_path_buf(),
                    source: io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "destination outside vault",
                    ),
                }
            })?;
        let journal = MoveJournal {
            version: MOVE_JOURNAL_VERSION,
            host: current_host_name().to_string(),
            pid: std::process::id(),
            sha256: sha256.to_string(),
            source: source.source_rel.clone(),
            destination: destination_rel,
            expected_identity,
            complete,
        };
        let root = source.vault_root.clone();
        let dir = root.join(".ligpit");
        let path = dir.join(move_journal_name());
        let guard = Self {
            path,
            journal,
            root,
        };
        guard.write()?;
        Ok(guard)
    }

    fn write(&self) -> Result<(), FsError> {
        let bytes =
            serde_json::to_vec(&self.journal).map_err(|error| FsError::DestinationWrite {
                path: self.path.clone(),
                source: io::Error::other(error.to_string()),
            })?;
        metadata::atomic_replace_file(&self.path, &bytes).map_err(|error| {
            FsError::DestinationWrite {
                path: self.path.clone(),
                source: io::Error::other(error.to_string()),
            }
        })
    }

    fn set_expected_identity(&mut self, identity: String) -> Result<(), FsError> {
        if self.journal.expected_identity.as_deref() == Some(identity.as_str()) {
            return Ok(());
        }
        self.journal.expected_identity = Some(identity);
        self.write()
    }

    fn set_complete(&mut self, complete: bool) -> Result<(), FsError> {
        if self.journal.complete == complete {
            return Ok(());
        }
        self.journal.complete = complete;
        self.write()
    }
}

impl Drop for MoveJournalGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        let _ = sync_dir(&self.root.join(".ligpit"));
    }
}

fn vault_root_for_move(dest_dir: &Path) -> Option<PathBuf> {
    for ancestor in dest_dir.ancestors() {
        if let Ok(meta) = fs::symlink_metadata(ancestor.join(".ligpit")) {
            if !is_link_metadata(ancestor, &meta) && meta.is_dir() {
                return Some(ancestor.to_path_buf());
            }
        }
    }
    None
}

fn vault_relative_string(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            std::path::Component::Normal(part) => parts.push(part.to_str()?.to_string()),
            std::path::Component::CurDir => {}
            _ => return None,
        }
    }
    if parts.is_empty() || parts[0] == ".ligpit" {
        return None;
    }
    Some(parts.join("/"))
}

#[cfg(unix)]
pub(crate) fn identity_token(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return None;
    }
    Some(format!("unix:{}:{}", meta.dev(), meta.ino()))
}

#[cfg(windows)]
pub(crate) fn identity_token(path: &Path) -> Option<String> {
    let (volume, file_id) = windows_file_identity(path)?;
    let mut token = format!("windows:{volume}:");
    for byte in file_id {
        token.push_str(&format!("{byte:02x}"));
    }
    Some(token)
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn identity_token(_path: &Path) -> Option<String> {
    None
}

/// Windows reparse tag for a symbolic link (`IO_REPARSE_TAG_SYMLINK`).
pub const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;
/// Windows reparse tag for a directory junction / mount point (`IO_REPARSE_TAG_MOUNT_POINT`).
pub const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
/// The name-surrogate bit in Microsoft reparse tags (`IsReparseTagNameSurrogate`).
pub const IO_REPARSE_TAG_NAME_SURROGATE: u32 = 0x2000_0000;

/// Returns true only for name-surrogate reparse tags: symlinks and junctions
/// (and other Windows redirections that stand in for another named entity).
/// Cloud placeholder tags such as `IO_REPARSE_TAG_CLOUD` and
/// `IO_REPARSE_TAG_ONEDRIVE` are not links and return false.
pub fn is_redirect_reparse_tag(tag: u32) -> bool {
    (tag & IO_REPARSE_TAG_NAME_SURROGATE) != 0
}

/// Windows file attribute for data not available immediately (offline files).
pub const WINDOWS_FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
/// Windows file attribute set when opening a placeholder would recall it.
pub const WINDOWS_FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
/// Windows file attribute set when reading a placeholder would recall its data.
pub const WINDOWS_FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
/// macOS `SF_DATALESS` flag for a dataless iCloud placeholder.
pub const MACOS_SF_DATALESS: u32 = 0x4000_0000;

const WINDOWS_CLOUD_PLACEHOLDER_MASK: u32 = WINDOWS_FILE_ATTRIBUTE_OFFLINE
    | WINDOWS_FILE_ATTRIBUTE_RECALL_ON_OPEN
    | WINDOWS_FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;

/// Pure attribute decision for cloud files whose contents are not downloaded.
/// Windows offline and recall attributes and macOS `SF_DATALESS` mark a file
/// that must not be opened during a scan; ordinary cloud-synced folders and
/// cloud placeholder reparse tags are not links.
pub fn is_cloud_placeholder_attributes(
    windows_file_attributes: Option<u32>,
    macos_flags: Option<u32>,
) -> bool {
    let windows_placeholder = windows_file_attributes
        .is_some_and(|attributes| attributes & WINDOWS_CLOUD_PLACEHOLDER_MASK != 0);
    let macos_placeholder = macos_flags.is_some_and(|flags| flags & MACOS_SF_DATALESS != 0);
    windows_placeholder || macos_placeholder
}

/// Decides from metadata already read whether a path is a cloud placeholder.
pub fn is_cloud_placeholder_metadata(path: &Path, meta: &fs::Metadata) -> bool {
    #[cfg(debug_assertions)]
    if testing::is_marked_cloud_placeholder(path) {
        return true;
    }
    #[cfg(not(debug_assertions))]
    let _ = path;
    #[cfg(windows)]
    let windows_attributes = {
        use std::os::windows::fs::MetadataExt;
        Some(meta.file_attributes())
    };
    #[cfg(not(windows))]
    let windows_attributes = None;
    #[cfg(target_os = "macos")]
    let macos_flags = {
        use std::os::macos::fs::MetadataExt;
        Some(meta.st_flags())
    };
    #[cfg(not(target_os = "macos"))]
    let macos_flags = None;
    is_cloud_placeholder_attributes(windows_attributes, macos_flags)
}

/// Reads file attributes without opening the file or following redirects and
/// reports whether it is a cloud placeholder whose bytes are not downloaded.
pub fn is_cloud_placeholder(path: &Path) -> io::Result<bool> {
    let meta = fs::symlink_metadata(path)?;
    Ok(is_cloud_placeholder_metadata(path, &meta))
}

/// Called after a destination placeholder is created and before any bytes are
/// written into it, so the caller can record the placeholder's identity first.
pub(crate) type ReserveObserver<'a> = dyn FnMut(&Path) -> io::Result<()> + 'a;

/// Fault points used by the debug-only testing hooks. Fault injection is
/// compiled out of release builds.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaultPoint {
    MidCopyRead,
    BeforeVerify,
    BeforePublish,
    AfterReserveCreate,
    AfterPublish,
    AfterDirectPublish,
    DeleteSource,
}

/// Publish strategy override used by tests to exercise fallback paths.
/// Compiled out of release behavior (release always uses `Auto`).
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublishStrategy {
    Auto,
    ForceHardLinkFallback,
    ForceReserveFallback,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedFile {
    pub path: PathBuf,
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Debug, Error)]
pub enum FsError {
    #[error("cannot read source {}: {}", path.display(), source)]
    SourceRead {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("source is a symbolic link: {}", path.display())]
    SourceSymlink { path: PathBuf },
    #[error("source is not a regular file: {}", path.display())]
    SourceNotRegular { path: PathBuf },
    #[error("source changed while it was being opened: {}", path.display())]
    SourceUnstable { path: PathBuf },
    #[error("source {} changed after it was copied; kept it and published {}", path.display(), published.display())]
    SourceChanged { path: PathBuf, published: PathBuf },
    #[error("could not confirm source {} after publishing {}: {}", path.display(), published.display(), reason)]
    SourceCheck {
        path: PathBuf,
        published: PathBuf,
        reason: String,
    },
    #[error("source {} was moved to {} but could not be verified: {}", path.display(), published.display(), reason)]
    MovePublished {
        path: PathBuf,
        published: PathBuf,
        reason: String,
    },
    #[error("published {} is no longer the verified copy of {}; kept the source", published.display(), path.display())]
    PublishedChanged { path: PathBuf, published: PathBuf },
    #[error("published {} but could not delete source {}: {}", published.display(), path.display(), source)]
    SourceDelete {
        path: PathBuf,
        published: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot write {}: {}", path.display(), source)]
    DestinationWrite {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot flush {}: {}", path.display(), source)]
    Flush {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("verification failed for {}: {}", path.display(), reason)]
    Verify { path: PathBuf, reason: String },
    #[error("cannot verify {}: {}", path.display(), source)]
    VerifyIo {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot publish {}: {}", path.display(), source)]
    Publish {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("published {} but could not remove partial {}: {}", published.display(), path.display(), source)]
    PartialCleanup {
        path: PathBuf,
        published: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("could not remove newly published copy {}: {}", path.display(), source)]
    Discard {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot rename only the capitals of {} on this file system: {}", path.display(), source)]
    CaseRenameUnsupported {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot sync directory {}: {}", path.display(), source)]
    SyncDirectory {
        path: PathBuf,
        published: Option<PathBuf>,
        #[source]
        source: io::Error,
    },
    #[error("path is too long: {}", path.display())]
    PathTooLong { path: PathBuf },
    #[error("destination is a symbolic link or junction: {}", path.display())]
    DestinationLink { path: PathBuf },
    #[error("destination is not a directory: {}", path.display())]
    DestinationNotDir { path: PathBuf },
    #[error("cannot hash {}: {}", path.display(), source)]
    Hash {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("name is already taken: {}", path.display())]
    NameTaken { path: PathBuf },
    #[error("cancelled: {}", path.display())]
    Cancelled { path: PathBuf },
}

impl FsError {
    /// The path the error is about. For errors after publishing or during a
    /// move it is the source path; use [`Self::published_path`] for the
    /// destination copy when one exists.
    pub fn path(&self) -> &Path {
        match self {
            FsError::SourceRead { path, .. }
            | FsError::SourceSymlink { path }
            | FsError::SourceNotRegular { path }
            | FsError::SourceUnstable { path }
            | FsError::SourceChanged { path, .. }
            | FsError::SourceCheck { path, .. }
            | FsError::SourceDelete { path, .. }
            | FsError::PublishedChanged { path, .. }
            | FsError::MovePublished { path, .. }
            | FsError::DestinationWrite { path, .. }
            | FsError::Flush { path, .. }
            | FsError::Verify { path, .. }
            | FsError::VerifyIo { path, .. }
            | FsError::Publish { path, .. }
            | FsError::PartialCleanup { path, .. }
            | FsError::Discard { path, .. }
            | FsError::CaseRenameUnsupported { path, .. }
            | FsError::SyncDirectory { path, .. }
            | FsError::PathTooLong { path }
            | FsError::DestinationLink { path }
            | FsError::DestinationNotDir { path }
            | FsError::Hash { path, .. }
            | FsError::NameTaken { path }
            | FsError::Cancelled { path } => path,
        }
    }

    /// Whether the source is unchanged from what was copied. Returns false
    /// when the source changed during the operation or could not be confirmed
    /// unchanged; when it is true the source is still present and unmodified
    /// by this operation.
    pub fn source_unchanged(&self) -> bool {
        !matches!(
            self,
            FsError::SourceChanged { .. }
                | FsError::SourceCheck { .. }
                | FsError::SourceUnstable { .. }
                | FsError::MovePublished { .. }
        )
    }

    /// Whether an underlying OS error reported that a filename is too long.
    pub fn is_name_too_long(&self) -> bool {
        match self {
            FsError::SourceRead { source, .. }
            | FsError::DestinationWrite { source, .. }
            | FsError::Flush { source, .. }
            | FsError::Publish { source, .. }
            | FsError::VerifyIo { source, .. }
            | FsError::Hash { source, .. } => io_name_too_long(source),
            _ => false,
        }
    }

    fn io_source(&self) -> Option<&io::Error> {
        match self {
            FsError::SourceRead { source, .. }
            | FsError::SourceDelete { source, .. }
            | FsError::DestinationWrite { source, .. }
            | FsError::Flush { source, .. }
            | FsError::Publish { source, .. }
            | FsError::PartialCleanup { source, .. }
            | FsError::Discard { source, .. }
            | FsError::CaseRenameUnsupported { source, .. }
            | FsError::SyncDirectory { source, .. }
            | FsError::VerifyIo { source, .. }
            | FsError::Hash { source, .. } => Some(source),
            _ => None,
        }
    }

    /// True when the operating system refused the move because another
    /// program holds the file open (Windows sharing or lock violation).
    pub fn is_sharing_violation(&self) -> bool {
        self.io_source()
            .and_then(|error| error.raw_os_error())
            .is_some_and(|code| is_windows_sharing_violation_code(Some(code)))
    }

    /// True when the operating system refused the move for lack of permission,
    /// such as a read-only destination folder.
    pub fn is_permission_denied(&self) -> bool {
        self.io_source().is_some_and(|error| {
            error.kind() == io::ErrorKind::PermissionDenied
                || matches!(error.raw_os_error(), Some(13) | Some(5))
        })
    }

    /// The destination copy that exists despite the error, if any.
    pub fn published_path(&self) -> Option<&Path> {
        match self {
            FsError::SourceChanged { published, .. }
            | FsError::SourceCheck { published, .. }
            | FsError::SourceDelete { published, .. }
            | FsError::PublishedChanged { published, .. }
            | FsError::MovePublished { published, .. }
            | FsError::PartialCleanup { published, .. } => Some(published),
            FsError::SyncDirectory { published, .. } => published.as_deref(),
            _ => None,
        }
    }
}

#[cfg(debug_assertions)]
#[doc(hidden)]
pub mod testing {
    use std::cell::{Cell, RefCell};
    use std::io;
    use std::path::Path;

    pub use super::{FaultPoint, PublishStrategy};

    // Counted per thread, so tests running side by side never count each other's reads.
    thread_local! {
        static HASH_FILE_CALLS: Cell<usize> = const { Cell::new(0) };
    }

    pub(crate) fn record_hash_file() {
        HASH_FILE_CALLS.with(|calls| calls.set(calls.get() + 1));
    }

    pub fn reset_hash_file_calls() {
        HASH_FILE_CALLS.with(|calls| calls.set(0));
    }

    pub fn hash_file_calls() -> usize {
        HASH_FILE_CALLS.with(Cell::get)
    }

    type FaultHook = Box<dyn FnMut(FaultPoint) -> Option<io::Error>>;
    type RemoveFileHook = Box<dyn FnMut(&Path) -> Option<io::Error>>;

    thread_local! {
        static FAULT: RefCell<Option<FaultHook>> = const { RefCell::new(None) };
        static REMOVE_FILE_HOOK: RefCell<Option<RemoveFileHook>> = const { RefCell::new(None) };
        static STRATEGY: RefCell<PublishStrategy> = const { RefCell::new(PublishStrategy::Auto) };
        static FAIL_CASE_ONLY_RENAME: Cell<bool> = const { Cell::new(false) };
    }

    #[cfg(unix)]
    thread_local! {
        static FAIL_PRIVATE_PERMISSIONS: Cell<bool> = const { Cell::new(false) };
    }

    /// Installs a thread-local fault hook used by tests to exercise failure
    /// paths deterministically. Only compiled in debug builds.
    pub fn set_fault<F>(fault: F)
    where
        F: FnMut(FaultPoint) -> Option<io::Error> + 'static,
    {
        FAULT.with(|slot| *slot.borrow_mut() = Some(Box::new(fault)));
    }

    pub fn set_publish_strategy(strategy: PublishStrategy) {
        STRATEGY.with(|slot| *slot.borrow_mut() = strategy);
    }

    pub fn set_remove_file_hook<F>(hook: F)
    where
        F: FnMut(&Path) -> Option<io::Error> + 'static,
    {
        REMOVE_FILE_HOOK.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
    }

    pub fn current_host_name() -> &'static str {
        super::current_host_name()
    }

    pub fn clear() {
        FAULT.with(|slot| *slot.borrow_mut() = None);
        REMOVE_FILE_HOOK.with(|slot| *slot.borrow_mut() = None);
        STRATEGY.with(|slot| *slot.borrow_mut() = PublishStrategy::Auto);
        FAIL_CASE_ONLY_RENAME.with(|flag| flag.set(false));
        #[cfg(unix)]
        FAIL_PRIVATE_PERMISSIONS.with(|flag| flag.set(false));
    }

    /// Makes owner-only permission changes fail on this thread, like a drive
    /// that does not support chmod.
    #[cfg(unix)]
    pub fn set_fail_private_permissions(fail: bool) {
        FAIL_PRIVATE_PERMISSIONS.with(|flag| flag.set(fail));
    }

    #[cfg(unix)]
    pub(crate) fn private_permissions_failed() -> bool {
        FAIL_PRIVATE_PERMISSIONS.with(|flag| flag.get())
    }

    /// Makes the next single-step case-only rename fail on this thread so the
    /// refusal path can be checked without a special file system.
    pub fn fail_next_case_only_rename() {
        FAIL_CASE_ONLY_RENAME.with(|flag| flag.set(true));
    }

    pub(crate) fn take_fail_case_only_rename() -> bool {
        FAIL_CASE_ONLY_RENAME.with(|flag| {
            let value = flag.get();
            flag.set(false);
            value
        })
    }

    fn cloud_placeholders(
    ) -> &'static std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>> {
        static PLACEHOLDERS: std::sync::OnceLock<
            std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>>,
        > = std::sync::OnceLock::new();
        PLACEHOLDERS.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
    }

    pub fn mark_cloud_placeholder_for(path: &Path) {
        cloud_placeholders()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(path.to_path_buf());
    }

    pub fn clear_cloud_placeholder_for(path: &Path) {
        cloud_placeholders()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(path);
    }

    pub(crate) fn is_marked_cloud_placeholder(path: &Path) -> bool {
        cloud_placeholders()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(path)
    }

    pub(crate) fn fault(point: FaultPoint) -> Result<(), io::Error> {
        FAULT.with(|slot| {
            let mut hook = slot.borrow_mut();
            if let Some(hook) = hook.as_mut() {
                if let Some(error) = hook(point) {
                    return Err(error);
                }
            }
            Ok(())
        })
    }

    pub(crate) fn remove_file_error(path: &Path) -> Option<io::Error> {
        REMOVE_FILE_HOOK.with(|slot| {
            let mut hook = slot.borrow_mut();
            hook.as_mut().and_then(|hook| hook(path))
        })
    }

    pub(crate) fn strategy() -> PublishStrategy {
        STRATEGY.with(|slot| *slot.borrow())
    }
}

pub(crate) fn remove_file_checked(path: &Path) -> io::Result<()> {
    #[cfg(debug_assertions)]
    if let Some(error) = testing::remove_file_error(path) {
        return Err(error);
    }
    fs::remove_file(path)
}

#[cfg(debug_assertions)]
fn check_fault(point: FaultPoint) -> Result<(), io::Error> {
    testing::fault(point)
}

#[cfg(not(debug_assertions))]
#[inline(always)]
fn check_fault(_point: FaultPoint) -> Result<(), io::Error> {
    Ok(())
}

#[cfg(debug_assertions)]
fn publish_strategy() -> PublishStrategy {
    testing::strategy()
}

#[cfg(not(debug_assertions))]
#[inline(always)]
fn publish_strategy() -> PublishStrategy {
    PublishStrategy::Auto
}

/// Windows reports an open file held by another program as a sharing
/// violation (32) or lock violation (33). Kept pure so the classification is
/// testable on every platform.
pub fn is_windows_sharing_violation_code(code: Option<i32>) -> bool {
    matches!(code, Some(32) | Some(33))
}

fn io_name_too_long(error: &io::Error) -> bool {
    if error.kind() == io::ErrorKind::InvalidFilename {
        return true;
    }
    io_name_too_long_os(error.raw_os_error())
}

#[cfg(unix)]
fn io_name_too_long_os(code: Option<i32>) -> bool {
    matches!(code, Some(36) | Some(63))
}

#[cfg(windows)]
fn io_name_too_long_os(code: Option<i32>) -> bool {
    code == Some(206)
}

#[cfg(not(any(unix, windows)))]
fn io_name_too_long_os(_code: Option<i32>) -> bool {
    false
}

fn hex_digest(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

struct HashResult {
    sha256: String,
    bytes: u64,
}

enum HashReadError {
    Io(io::Error),
    Cancelled,
}

fn cancel_requested(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::SeqCst))
}

fn cancelled_error(path: &Path) -> FsError {
    FsError::Cancelled {
        path: path.to_path_buf(),
    }
}

fn hash_reader_cancellable(
    reader: &mut impl Read,
    cancel: Option<&AtomicBool>,
) -> Result<HashResult, HashReadError> {
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; BUFFER_SIZE];
    let mut bytes = 0u64;
    loop {
        if cancel_requested(cancel) {
            return Err(HashReadError::Cancelled);
        }
        let read = reader.read(&mut buffer).map_err(HashReadError::Io)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        bytes += read as u64;
    }
    if cancel_requested(cancel) {
        return Err(HashReadError::Cancelled);
    }
    let digest = hasher.finalize();
    Ok(HashResult {
        sha256: hex_digest(digest.as_slice()),
        bytes,
    })
}

#[cfg(unix)]
fn set_private_new_file(file: &File) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    file.set_permissions(fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn set_private_new_file(_file: &File) -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn set_published_permissions(file: &File, source_meta: &Metadata) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let source_mode = source_meta.mode() & 0o777;
    let final_mode = source_mode | 0o600;
    file.set_permissions(fs::Permissions::from_mode(final_mode))
}

#[cfg(not(unix))]
fn set_published_permissions(_file: &File, _source_meta: &Metadata) -> io::Result<()> {
    Ok(())
}

fn create_private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    // Windows reads the file identity through this handle, which needs the
    // read-attributes access that comes with read access.
    #[cfg(windows)]
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    if let Err(error) = set_private_new_file(&file) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(file)
}

#[cfg(debug_assertions)]
pub(crate) fn note_hash_file() {
    testing::record_hash_file();
}

#[cfg(not(debug_assertions))]
pub(crate) fn note_hash_file() {}

pub fn sha256_file(path: &Path) -> Result<String, FsError> {
    sha256_file_cancellable(path, None)
}

pub(crate) fn sha256_file_cancellable(
    path: &Path,
    cancel: Option<&AtomicBool>,
) -> Result<String, FsError> {
    note_hash_file();
    let meta = fs::symlink_metadata(path).map_err(|source| FsError::Hash {
        path: path.to_path_buf(),
        source,
    })?;
    if meta.file_type().is_symlink() {
        return Err(FsError::SourceSymlink {
            path: path.to_path_buf(),
        });
    }
    if !meta.is_file() {
        return Err(FsError::SourceNotRegular {
            path: path.to_path_buf(),
        });
    }
    let mut file = File::open(path).map_err(|source| FsError::Hash {
        path: path.to_path_buf(),
        source,
    })?;
    let handle_meta = file.metadata().map_err(|source| FsError::Hash {
        path: path.to_path_buf(),
        source,
    })?;
    if !handle_meta.is_file() {
        return Err(FsError::SourceNotRegular {
            path: path.to_path_buf(),
        });
    }
    let result = hash_reader_cancellable(&mut file, cancel).map_err(|error| match error {
        HashReadError::Io(source) => FsError::Hash {
            path: path.to_path_buf(),
            source,
        },
        HashReadError::Cancelled => cancelled_error(path),
    })?;
    Ok(result.sha256)
}

#[cfg(unix)]
fn metadata_matches(original: &Metadata, current: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    current.is_file()
        && original.dev() == current.dev()
        && original.ino() == current.ino()
        && original.len() == current.len()
        && original.mtime() == current.mtime()
        && original.mtime_nsec() == current.mtime_nsec()
}

#[cfg(windows)]
fn metadata_matches(original: &Metadata, current: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    current.is_file()
        && original.creation_time() == current.creation_time()
        && original.last_write_time() == current.last_write_time()
        && original.file_size() == current.file_size()
        && original.file_attributes() == current.file_attributes()
}

#[cfg(not(any(unix, windows)))]
fn metadata_matches(original: &Metadata, current: &Metadata) -> bool {
    current.is_file()
        && original.len() == current.len()
        && original.modified().ok() == current.modified().ok()
}

#[derive(Debug, Clone, Copy)]
struct FileId {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(windows)]
    identity: Option<(u64, [u8; 16])>,
    #[cfg(not(any(unix, windows)))]
    len: u64,
}

impl FileId {
    #[cfg(unix)]
    fn from_metadata(meta: &Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
        }
    }

    #[cfg(not(any(unix, windows)))]
    fn from_metadata(meta: &Metadata) -> Self {
        Self { len: meta.len() }
    }

    #[cfg(windows)]
    fn from_open_file(file: &File) -> io::Result<Self> {
        Ok(Self {
            identity: windows_file_identity_of_handle(file),
        })
    }

    #[cfg(not(windows))]
    fn from_open_file(file: &File) -> io::Result<Self> {
        let meta = file.metadata()?;
        Ok(Self::from_metadata(&meta))
    }

    #[cfg(unix)]
    fn matches(&self, _path: &Path, meta: &Metadata) -> bool {
        use std::os::unix::fs::MetadataExt;
        !meta.file_type().is_symlink() && meta.dev() == self.dev && meta.ino() == self.ino
    }

    #[cfg(windows)]
    fn matches(&self, path: &Path, meta: &Metadata) -> bool {
        !meta.file_type().is_symlink()
            && self.identity.is_some()
            && self.identity == windows_file_identity(path)
    }

    #[cfg(not(any(unix, windows)))]
    fn matches(&self, _path: &Path, meta: &Metadata) -> bool {
        !meta.file_type().is_symlink() && meta.len() == self.len
    }
}

/// Removes only a file this operation created, verified by file identity.
struct CreatedGuard {
    path: PathBuf,
    id: FileId,
    armed: bool,
}

impl CreatedGuard {
    fn from_new_file(path: PathBuf, file: &File) -> io::Result<Self> {
        Ok(Self {
            path,
            id: FileId::from_open_file(file)?,
            armed: true,
        })
    }

    fn disarm(&mut self) {
        self.armed = false;
    }

    fn refresh_from_file(&mut self, file: &File) {
        #[cfg(not(windows))]
        if let Ok(id) = FileId::from_open_file(file) {
            self.id = id;
        }
        #[cfg(windows)]
        let _ = file;
    }

    fn remove_now(&mut self) -> io::Result<()> {
        if !self.armed {
            return Ok(());
        }
        match fs::symlink_metadata(&self.path) {
            Ok(meta) => {
                if !self.id.matches(&self.path, &meta) {
                    self.armed = false;
                    return Ok(());
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.armed = false;
                return Ok(());
            }
            Err(error) => return Err(error),
        }
        match remove_file_checked(&self.path) {
            Ok(()) => {
                self.armed = false;
                Ok(())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.armed = false;
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
}

impl Drop for CreatedGuard {
    fn drop(&mut self) {
        let _ = self.remove_now();
    }
}

#[cfg(windows)]
fn windows_file_info_from_handle<T>(
    handle: &impl std::os::windows::io::AsRawHandle,
    class: i32,
) -> Option<T> {
    use std::mem::MaybeUninit;
    use std::os::raw::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        #[allow(non_snake_case)]
        fn GetFileInformationByHandleEx(
            file: *mut c_void,
            class: i32,
            info: *mut c_void,
            size: u32,
        ) -> i32;
    }

    let mut info = MaybeUninit::<T>::zeroed();
    let size = std::mem::size_of::<T>() as u32;
    let ok = unsafe {
        GetFileInformationByHandleEx(
            handle.as_raw_handle(),
            class,
            info.as_mut_ptr().cast::<c_void>(),
            size,
        )
    };
    if ok == 0 {
        return None;
    }
    // SAFETY: the call succeeded and filled the whole class structure.
    Some(unsafe { info.assume_init() })
}

#[cfg(windows)]
fn windows_file_info<T>(path: &Path, class: i32) -> Option<T> {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    const FILE_SHARE_READ_WRITE_DELETE: u32 = 0x1 | 0x2 | 0x4;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

    // Read attributes only, without following a link and while still letting
    // other programs open the file for reading, writing or deleting.
    let handle = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ_WRITE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    windows_file_info_from_handle(&handle, class)
}

#[cfg(windows)]
fn windows_reparse_tag(path: &Path) -> Option<u32> {
    const FILE_ATTRIBUTE_TAG_INFO_CLASS: i32 = 9;

    #[repr(C)]
    #[allow(dead_code)]
    struct FileAttributeTagInfo {
        file_attributes: u32,
        reparse_tag: u32,
    }

    let info: FileAttributeTagInfo = windows_file_info(path, FILE_ATTRIBUTE_TAG_INFO_CLASS)?;
    Some(info.reparse_tag)
}

/// Windows ChangeTime for a path, read without following links or blocking
/// other programs. Returns None when the call fails or the filesystem has no
/// change time (FAT and some network shares report zero).
#[cfg(windows)]
pub(crate) fn windows_change_time(path: &Path) -> Option<u64> {
    const FILE_BASIC_INFO_CLASS: i32 = 0;

    #[repr(C)]
    #[allow(dead_code)]
    struct FileBasicInfo {
        creation_time: i64,
        last_access_time: i64,
        last_write_time: i64,
        change_time: i64,
        file_attributes: u32,
    }

    let info: FileBasicInfo = windows_file_info(path, FILE_BASIC_INFO_CLASS)?;
    u64::try_from(info.change_time)
        .ok()
        .filter(|time| *time != 0)
}

#[cfg(windows)]
fn is_link_metadata(path: &Path, meta: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        return false;
    }
    if let Some(tag) = windows_reparse_tag(path) {
        return is_redirect_reparse_tag(tag);
    }
    // Rust's FileType::is_symlink uses the same name-surrogate tag rule.
    meta.file_type().is_symlink()
}

#[cfg(not(windows))]
fn is_link_metadata(_path: &Path, meta: &Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// Classification of a filesystem entry without following symbolic links or
/// junctions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    Link,
    Other,
}

/// Inspects `path` without following symbolic links or junctions. Returns
/// `Ok(None)` when the path does not exist. Name-surrogate reparse points
/// (symlinks and junctions) are reported as [`EntryKind::Link`]; cloud
/// placeholder tags such as OneDrive's keep their underlying file or
/// directory kind, matching the copy and move rules.
pub fn entry_kind_and_metadata_no_follow(path: &Path) -> io::Result<Option<(EntryKind, Metadata)>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            let kind = if is_link_metadata(path, &meta) {
                EntryKind::Link
            } else if meta.is_dir() {
                EntryKind::Dir
            } else if meta.is_file() {
                EntryKind::File
            } else {
                EntryKind::Other
            };
            Ok(Some((kind, meta)))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn entry_kind_no_follow(path: &Path) -> io::Result<Option<EntryKind>> {
    Ok(entry_kind_and_metadata_no_follow(path)?.map(|(kind, _)| kind))
}

fn validate_dest_dir(dest_dir: &Path) -> Result<(), FsError> {
    let meta = fs::symlink_metadata(dest_dir).map_err(|_| FsError::DestinationNotDir {
        path: dest_dir.to_path_buf(),
    })?;
    if is_link_metadata(dest_dir, &meta) {
        return Err(FsError::DestinationLink {
            path: dest_dir.to_path_buf(),
        });
    }
    if !meta.is_dir() {
        return Err(FsError::DestinationNotDir {
            path: dest_dir.to_path_buf(),
        });
    }
    Ok(())
}

fn open_source(src: &Path) -> Result<(File, Metadata), FsError> {
    let lstat = fs::symlink_metadata(src).map_err(|source| FsError::SourceRead {
        path: src.to_path_buf(),
        source,
    })?;
    if lstat.file_type().is_symlink() {
        return Err(FsError::SourceSymlink {
            path: src.to_path_buf(),
        });
    }
    if !lstat.is_file() {
        return Err(FsError::SourceNotRegular {
            path: src.to_path_buf(),
        });
    }
    let file = File::open(src).map_err(|source| FsError::SourceRead {
        path: src.to_path_buf(),
        source,
    })?;
    let metadata = file.metadata().map_err(|source| FsError::SourceRead {
        path: src.to_path_buf(),
        source,
    })?;
    if !metadata.is_file() {
        return Err(FsError::SourceNotRegular {
            path: src.to_path_buf(),
        });
    }
    if !metadata_matches(&lstat, &metadata) {
        return Err(FsError::SourceUnstable {
            path: src.to_path_buf(),
        });
    }
    Ok((file, metadata))
}

fn component_limits(dest_dir: &Path, base: &str, exact: bool) -> Result<(usize, String), FsError> {
    let dir_units = if dest_dir.is_absolute() {
        paths::path_units(dest_dir)
    } else {
        std::env::current_dir()
            .map(|cwd| paths::path_units(&cwd.join(dest_dir)))
            .unwrap_or_else(|_| paths::path_units(dest_dir))
    };
    let available = paths::MAX_PATH_CHARS
        .checked_sub(dir_units)
        .and_then(|value| value.checked_sub(1))
        .unwrap_or(0);
    let max_component = paths::MAX_COMPONENT_CHARS.min(available);
    if exact {
        if !paths::is_valid_exact_component(base) {
            return Err(FsError::Publish {
                path: dest_dir.join(base),
                source: io::Error::new(io::ErrorKind::InvalidInput, "invalid file name"),
            });
        }
        if max_component == 0 || paths::path_units(Path::new(base)) > max_component {
            return Err(FsError::PathTooLong {
                path: dest_dir.join(base),
            });
        }
        return Ok((max_component, base.to_string()));
    }
    if max_component < paths::COLLISION_RESERVE_CHARS + 1 {
        return Err(FsError::PathTooLong {
            path: dest_dir.join(base),
        });
    }
    let base_budget = max_component - paths::COLLISION_RESERVE_CHARS;
    let base_name = paths::numbered_component(base, 1, base_budget);
    if base_name.is_empty() {
        return Err(FsError::PathTooLong {
            path: dest_dir.join(base),
        });
    }
    Ok((max_component, base_name))
}

fn partial_name(base_name: &str, max_component: usize) -> Option<String> {
    const MARKER: &str = ".ligpit-partial-";
    let nonce: u64 = rand::random();
    let hex = format!("{nonce:016x}");
    let writer = format!("{}-", std::process::id());
    // Leading dot + short name + ".ligpit-partial-" + writer pid + random hex.
    // Shorter random suffixes are used only when the path budget is tight.
    for hex_len in [16usize, 12, 8, 6, 4, 2] {
        let fixed = 1 + MARKER.len() + writer.len() + hex_len;
        let Some(short_budget) = max_component.checked_sub(fixed) else {
            continue;
        };
        if short_budget == 0 {
            continue;
        }
        let short_budget = short_budget.min(48);
        let short = paths::numbered_component(base_name, 1, short_budget);
        let short = if short.is_empty() {
            "_".to_string()
        } else {
            short
        };
        let candidate = format!(".{short}{MARKER}{writer}{}", &hex[..hex_len]);
        if paths::path_units(Path::new(&candidate)) <= max_component
            && candidate.len() <= paths::MAX_COMPONENT_BYTES
        {
            return Some(candidate);
        }
    }
    None
}

fn create_partial(
    dest_dir: &Path,
    base_name: &str,
    max_component: usize,
) -> Result<(File, CreatedGuard, PathBuf), FsError> {
    for _ in 0..32 {
        let Some(name) = partial_name(base_name, max_component) else {
            return Err(FsError::PathTooLong {
                path: dest_dir.join(base_name),
            });
        };
        let path = dest_dir.join(name);
        match create_private_file(&path) {
            Ok(file) => {
                let guard = match CreatedGuard::from_new_file(path.clone(), &file) {
                    Ok(guard) => guard,
                    Err(source) => {
                        drop(file);
                        let _ = fs::remove_file(&path);
                        return Err(FsError::DestinationWrite {
                            path: path.clone(),
                            source,
                        });
                    }
                };
                return Ok((file, guard, path));
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(source) => {
                return Err(FsError::DestinationWrite { path, source });
            }
        }
    }
    Err(FsError::DestinationWrite {
        path: dest_dir.to_path_buf(),
        source: io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate a unique partial name",
        ),
    })
}

fn times_from(meta: &Metadata) -> fs::FileTimes {
    let mut times = fs::FileTimes::new();
    if let Ok(accessed) = meta.accessed() {
        times = times.set_accessed(accessed);
    }
    if let Ok(modified) = meta.modified() {
        times = times.set_modified(modified);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::FileTimesExt;
        if let Ok(created) = meta.created() {
            times = times.set_created(created);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTimesExt;
        if let Ok(created) = meta.created() {
            times = times.set_created(created);
        }
    }
    times
}

fn apply_times(file: &File, meta: &Metadata) {
    let _ = file.set_times(times_from(meta));
}

#[cfg(unix)]
fn apply_times_to_path(path: &Path, meta: &Metadata) {
    // A read-only paper can still have its times set by its owner without
    // opening it for writing, so never make it writable to restore its dates.
    if let Ok(file) = File::open(path) {
        apply_times(&file, meta);
        let _ = file.sync_all();
    }
}

#[cfg(windows)]
fn apply_times_to_path(path: &Path, meta: &Metadata) {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
    const FILE_SHARE_READ_WRITE_DELETE: u32 = 0x1 | 0x2 | 0x4;
    // Setting file times needs only the right to write attributes, which a
    // read-only file still grants; opening for write would be refused.
    if let Ok(file) = OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ_WRITE_DELETE)
        .open(path)
    {
        apply_times(&file, meta);
        let _ = file.sync_all();
    }
}

#[cfg(not(any(unix, windows)))]
fn apply_times_to_path(path: &Path, meta: &Metadata) {
    if let Ok(file) = OpenOptions::new().write(true).open(path) {
        apply_times(&file, meta);
        let _ = file.sync_all();
    }
}

fn copy_stream(
    src: &Path,
    src_file: &mut File,
    partial: &mut File,
    partial_path: &Path,
    cancel: Option<&AtomicBool>,
) -> Result<(String, u64), FsError> {
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; BUFFER_SIZE];
    let mut bytes = 0u64;
    loop {
        if cancel_requested(cancel) {
            return Err(cancelled_error(src));
        }
        let read = src_file
            .read(&mut buffer)
            .map_err(|source| FsError::SourceRead {
                path: src.to_path_buf(),
                source,
            })?;
        if read == 0 {
            break;
        }
        partial
            .write_all(&buffer[..read])
            .map_err(|source| FsError::DestinationWrite {
                path: partial_path.to_path_buf(),
                source,
            })?;
        hasher.update(&buffer[..read]);
        bytes += read as u64;
        check_fault(FaultPoint::MidCopyRead).map_err(|source| FsError::SourceRead {
            path: src.to_path_buf(),
            source,
        })?;
    }
    if cancel_requested(cancel) {
        return Err(cancelled_error(src));
    }
    partial.flush().map_err(|source| FsError::Flush {
        path: partial_path.to_path_buf(),
        source,
    })?;
    partial.sync_all().map_err(|source| FsError::Flush {
        path: partial_path.to_path_buf(),
        source,
    })?;
    let digest = hasher.finalize();
    Ok((hex_digest(digest.as_slice()), bytes))
}

fn verify_file(
    path: &Path,
    expected_sha: &str,
    expected_bytes: u64,
    cancel: Option<&AtomicBool>,
) -> Result<(), FsError> {
    let mut file = File::open(path).map_err(|source| FsError::VerifyIo {
        path: path.to_path_buf(),
        source,
    })?;
    let result = hash_reader_cancellable(&mut file, cancel).map_err(|error| match error {
        HashReadError::Io(source) => FsError::VerifyIo {
            path: path.to_path_buf(),
            source,
        },
        HashReadError::Cancelled => cancelled_error(path),
    })?;
    if result.bytes != expected_bytes || result.sha256 != expected_sha {
        return Err(FsError::Verify {
            path: path.to_path_buf(),
            reason: format!(
                "size or hash mismatch: expected {expected_bytes} bytes {expected_sha}, found {} bytes {}",
                result.bytes, result.sha256
            ),
        });
    }
    Ok(())
}

fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let file = File::open(dir)?;
        match file.sync_all() {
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
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        let result = OpenOptions::new()
            .write(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(dir)
            .and_then(|file| file.sync_all());
        match result {
            Ok(()) => Ok(()),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::PermissionDenied
                        | io::ErrorKind::Unsupported
                        | io::ErrorKind::InvalidInput
                ) || matches!(error.raw_os_error(), Some(1 | 5 | 6 | 50 | 87 | 120)) =>
            {
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = dir;
        Ok(())
    }
}

enum PublishFailure {
    Collision,
    CrossDevice,
    Unsupported,
    Failed(io::Error),
}

fn path_exists_no_follow(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

#[cfg(unix)]
fn classify_unix_rename_error(error: io::Error, to: &Path) -> Result<(), PublishFailure> {
    let code = error.raw_os_error();
    if code == Some(17) || path_exists_no_follow(to) {
        return Err(PublishFailure::Collision);
    }
    if code == Some(18) {
        return Err(PublishFailure::CrossDevice);
    }
    #[cfg(target_os = "macos")]
    if matches!(code, Some(45) | Some(78) | Some(22)) {
        return Err(PublishFailure::Unsupported);
    }
    #[cfg(target_os = "linux")]
    if matches!(code, Some(38) | Some(22) | Some(95)) {
        return Err(PublishFailure::Unsupported);
    }
    Err(PublishFailure::Failed(error))
}

#[cfg(target_os = "macos")]
fn preferred_rename(from: &Path, to: &Path) -> Result<(), PublishFailure> {
    use std::ffi::CString;
    use std::os::raw::{c_char, c_int, c_uint};
    use std::os::unix::ffi::OsStrExt;
    const RENAME_EXCL: c_uint = 0x0000_0004;

    #[link(name = "System")]
    extern "C" {
        fn renamex_np(from: *const c_char, to: *const c_char, flags: c_uint) -> c_int;
    }

    let from_c = CString::new(from.as_os_str().as_bytes()).map_err(|error| {
        PublishFailure::Failed(io::Error::new(io::ErrorKind::InvalidInput, error))
    })?;
    let to_c = CString::new(to.as_os_str().as_bytes()).map_err(|error| {
        PublishFailure::Failed(io::Error::new(io::ErrorKind::InvalidInput, error))
    })?;
    let result = unsafe { renamex_np(from_c.as_ptr(), to_c.as_ptr(), RENAME_EXCL) };
    if result == 0 {
        Ok(())
    } else {
        classify_unix_rename_error(io::Error::last_os_error(), to)
    }
}

#[cfg(target_os = "linux")]
fn preferred_rename(from: &Path, to: &Path) -> Result<(), PublishFailure> {
    use std::ffi::CString;
    use std::os::raw::{c_char, c_int, c_uint};
    use std::os::unix::ffi::OsStrExt;
    const AT_FDCWD: c_int = -100;
    const RENAME_NOREPLACE: c_uint = 1;

    extern "C" {
        fn renameat2(
            olddirfd: c_int,
            oldpath: *const c_char,
            newdirfd: c_int,
            newpath: *const c_char,
            flags: c_uint,
        ) -> c_int;
    }

    let from_c = CString::new(from.as_os_str().as_bytes()).map_err(|error| {
        PublishFailure::Failed(io::Error::new(io::ErrorKind::InvalidInput, error))
    })?;
    let to_c = CString::new(to.as_os_str().as_bytes()).map_err(|error| {
        PublishFailure::Failed(io::Error::new(io::ErrorKind::InvalidInput, error))
    })?;
    let result = unsafe {
        renameat2(
            AT_FDCWD,
            from_c.as_ptr(),
            AT_FDCWD,
            to_c.as_ptr(),
            RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        classify_unix_rename_error(io::Error::last_os_error(), to)
    }
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
fn preferred_rename(_from: &Path, _to: &Path) -> Result<(), PublishFailure> {
    Err(PublishFailure::Unsupported)
}

#[cfg(windows)]
fn preferred_rename(from: &Path, to: &Path) -> Result<(), PublishFailure> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }

    let from = windows_extended_path(from);
    let to = windows_extended_path(to);
    let from_w: Vec<u16> = from
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let to_w: Vec<u16> = to
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let result = unsafe { MoveFileExW(from_w.as_ptr(), to_w.as_ptr(), 0) };
    if result != 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    let code = error.raw_os_error();
    if code == Some(80) || code == Some(183) || path_exists_no_follow(&to) {
        return Err(PublishFailure::Collision);
    }
    if code == Some(17) {
        return Err(PublishFailure::CrossDevice);
    }
    if matches!(code, Some(50) | Some(1) | Some(120)) {
        return Err(PublishFailure::Unsupported);
    }
    Err(PublishFailure::Failed(error))
}

#[cfg(not(any(unix, windows)))]
fn preferred_rename(_from: &Path, _to: &Path) -> Result<(), PublishFailure> {
    Err(PublishFailure::Unsupported)
}

fn try_hard_link(partial: &Path, to: &Path) -> Result<(), PublishFailure> {
    match fs::hard_link(partial, to) {
        Ok(()) => Ok(()),
        Err(error) => {
            if error.kind() == io::ErrorKind::AlreadyExists || path_exists_no_follow(to) {
                Err(PublishFailure::Collision)
            } else {
                Err(PublishFailure::Unsupported)
            }
        }
    }
}

enum ReserveOutcome {
    Published,
    Collision,
}

fn cleanup_reserved(file: File, guard: &mut CreatedGuard) {
    drop(file);
    let _ = guard.remove_now();
}

#[allow(clippy::too_many_arguments)]
fn try_reserve_publish(
    partial: &Path,
    candidate: &Path,
    expected_sha: &str,
    expected_bytes: u64,
    source_meta: &Metadata,
    mut journal: Option<&mut MoveJournalGuard>,
    observer: Option<&mut ReserveObserver<'_>>,
    cancel: Option<&AtomicBool>,
) -> Result<ReserveOutcome, FsError> {
    if cancel_requested(cancel) {
        return Err(cancelled_error(candidate));
    }
    let mut dest_file = match create_private_file(candidate) {
        Ok(file) => file,
        Err(error)
            if error.kind() == io::ErrorKind::AlreadyExists || path_exists_no_follow(candidate) =>
        {
            return Ok(ReserveOutcome::Collision);
        }
        Err(source) => {
            return Err(FsError::Publish {
                path: candidate.to_path_buf(),
                source,
            });
        }
    };
    let mut dest_guard = match CreatedGuard::from_new_file(candidate.to_path_buf(), &dest_file) {
        Ok(guard) => guard,
        Err(source) => {
            drop(dest_file);
            let _ = fs::remove_file(candidate);
            return Err(FsError::DestinationWrite {
                path: candidate.to_path_buf(),
                source,
            });
        }
    };
    if cancel_requested(cancel) {
        cleanup_reserved(dest_file, &mut dest_guard);
        return Err(cancelled_error(candidate));
    }
    if let Some(journal) = journal.as_mut() {
        if let Some(identity) = identity_token(candidate) {
            if let Err(error) = journal.set_expected_identity(identity) {
                cleanup_reserved(dest_file, &mut dest_guard);
                return Err(error);
            }
        }
    }
    if let Some(observer) = observer {
        if let Err(source) = observer(candidate) {
            cleanup_reserved(dest_file, &mut dest_guard);
            return Err(FsError::Publish {
                path: candidate.to_path_buf(),
                source,
            });
        }
    }
    if let Err(source) = check_fault(FaultPoint::AfterReserveCreate) {
        cleanup_reserved(dest_file, &mut dest_guard);
        return Err(FsError::DestinationWrite {
            path: candidate.to_path_buf(),
            source,
        });
    }
    let mut partial_file = match File::open(partial) {
        Ok(file) => file,
        Err(source) => {
            cleanup_reserved(dest_file, &mut dest_guard);
            return Err(FsError::VerifyIo {
                path: partial.to_path_buf(),
                source,
            });
        }
    };
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; BUFFER_SIZE];
    let mut written = 0u64;
    loop {
        if cancel_requested(cancel) {
            cleanup_reserved(dest_file, &mut dest_guard);
            return Err(cancelled_error(candidate));
        }
        let read = match partial_file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(source) => {
                cleanup_reserved(dest_file, &mut dest_guard);
                return Err(FsError::VerifyIo {
                    path: partial.to_path_buf(),
                    source,
                });
            }
        };
        if let Err(source) = dest_file.write_all(&buffer[..read]) {
            cleanup_reserved(dest_file, &mut dest_guard);
            return Err(FsError::DestinationWrite {
                path: candidate.to_path_buf(),
                source,
            });
        }
        hasher.update(&buffer[..read]);
        written += read as u64;
    }
    let digest = hasher.finalize();
    if written != expected_bytes || hex_digest(digest.as_slice()) != expected_sha {
        cleanup_reserved(dest_file, &mut dest_guard);
        return Err(FsError::Verify {
            path: candidate.to_path_buf(),
            reason: "reserved copy did not match the verified partial".to_string(),
        });
    }
    if cancel_requested(cancel) {
        cleanup_reserved(dest_file, &mut dest_guard);
        return Err(cancelled_error(candidate));
    }
    apply_times(&dest_file, source_meta);
    if let Err(source) = set_published_permissions(&dest_file, source_meta) {
        cleanup_reserved(dest_file, &mut dest_guard);
        return Err(FsError::DestinationWrite {
            path: candidate.to_path_buf(),
            source,
        });
    }
    dest_guard.refresh_from_file(&dest_file);
    if let Err(source) = dest_file.flush() {
        cleanup_reserved(dest_file, &mut dest_guard);
        return Err(FsError::Flush {
            path: candidate.to_path_buf(),
            source,
        });
    }
    if let Err(source) = dest_file.sync_all() {
        cleanup_reserved(dest_file, &mut dest_guard);
        return Err(FsError::Flush {
            path: candidate.to_path_buf(),
            source,
        });
    }
    drop(dest_file);
    if cancel_requested(cancel) {
        let _ = dest_guard.remove_now();
        return Err(cancelled_error(candidate));
    }
    if let Err(error) = verify_file(candidate, expected_sha, expected_bytes, cancel) {
        let _ = dest_guard.remove_now();
        return Err(error);
    }
    if cancel_requested(cancel) {
        let _ = dest_guard.remove_now();
        return Err(cancelled_error(candidate));
    }
    apply_times_to_path(candidate, source_meta);
    if cancel_requested(cancel) {
        let _ = dest_guard.remove_now();
        return Err(cancelled_error(candidate));
    }
    // Windows keeps the file id read from the open handle, which still matches
    // after restoring times, so only other platforms refresh here.
    #[cfg(not(windows))]
    if let Ok(file) = File::open(candidate) {
        dest_guard.refresh_from_file(&file);
    }
    if cancel_requested(cancel) {
        let _ = dest_guard.remove_now();
        return Err(cancelled_error(candidate));
    }
    if let Some(journal) = journal.as_mut() {
        if let Err(error) = journal.set_complete(true) {
            let _ = dest_guard.remove_now();
            return Err(error);
        }
    }
    dest_guard.disarm();
    Ok(ReserveOutcome::Published)
}

fn finish_publish(
    dest_dir: &Path,
    published_path: PathBuf,
    partial_guard: &mut CreatedGuard,
) -> Result<PathBuf, FsError> {
    if let Err(source) = partial_guard.remove_now() {
        return Err(FsError::PartialCleanup {
            path: partial_guard.path.clone(),
            published: published_path,
            source,
        });
    }
    partial_guard.disarm();
    if let Err(source) = sync_dir(dest_dir) {
        return Err(FsError::SyncDirectory {
            path: dest_dir.to_path_buf(),
            published: Some(published_path),
            source,
        });
    }
    Ok(published_path)
}

fn collision_candidate(
    dest_dir: &Path,
    base_name: &str,
    sequence: u64,
    max_component: usize,
) -> Result<String, FsError> {
    let candidate = if sequence == 1 {
        base_name.to_string()
    } else {
        paths::numbered_component(base_name, sequence, max_component)
    };
    if candidate.is_empty() {
        return Err(FsError::Publish {
            path: dest_dir.join(base_name),
            source: io::Error::new(
                io::ErrorKind::InvalidInput,
                "no room for a collision suffix",
            ),
        });
    }
    Ok(candidate)
}

/// Returns the first free name in `dest_dir` for a preferred file name, using
/// the same collision numbering as moving a file there. A missing folder
/// means the preferred name is free.
fn directory_has_collision(dest_dir: &Path, candidate: &str) -> Result<bool, FsError> {
    let entries = match fs::read_dir(dest_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(source) => {
            return Err(FsError::DestinationWrite {
                path: dest_dir.to_path_buf(),
                source,
            })
        }
    };
    let key = paths::collision_key(candidate);
    for entry in entries {
        let entry = entry.map_err(|source| FsError::DestinationWrite {
            path: dest_dir.to_path_buf(),
            source,
        })?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if paths::collision_matches(&name, &key) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn next_available_name(
    dest_dir: &Path,
    preferred_name: &str,
) -> Result<String, FsError> {
    let base = paths::sanitize_component(preferred_name);
    let (max_component, base_name) = component_limits(dest_dir, &base, false)?;
    let mut sequence = 1u64;
    while sequence <= MAX_PUBLISH_ATTEMPTS {
        let candidate = collision_candidate(dest_dir, &base_name, sequence, max_component)?;
        if !directory_has_collision(dest_dir, &candidate)? {
            return Ok(candidate);
        }
        sequence += 1;
    }
    Err(FsError::Publish {
        path: dest_dir.join(base_name),
        source: io::Error::new(io::ErrorKind::AlreadyExists, "too many name collisions"),
    })
}

fn existing_collision_keys(dest_dir: &Path) -> Result<HashSet<String>, FsError> {
    existing_collision_keys_except(dest_dir, None)
}

fn existing_collision_keys_except(
    dest_dir: &Path,
    except_name: Option<&std::ffi::OsStr>,
) -> Result<HashSet<String>, FsError> {
    let entries = fs::read_dir(dest_dir).map_err(|source| FsError::DestinationWrite {
        path: dest_dir.to_path_buf(),
        source,
    })?;
    let mut used = HashSet::new();
    for entry in entries {
        let entry = entry.map_err(|source| FsError::DestinationWrite {
            path: dest_dir.to_path_buf(),
            source,
        })?;
        if except_name.is_some_and(|except| entry.file_name() == except) {
            continue;
        }
        used.insert(paths::collision_key(&entry.file_name().to_string_lossy()));
    }
    Ok(used)
}

struct PublishedEntry {
    path: PathBuf,
    journal: Option<MoveJournalGuard>,
}

#[allow(clippy::too_many_arguments)]
fn publish_no_clobber(
    dest_dir: &Path,
    base_name: &str,
    max_component: usize,
    partial: &Path,
    partial_guard: &mut CreatedGuard,
    sha256: &str,
    bytes: u64,
    source_meta: &Metadata,
    journal_source: Option<&MoveJournalSource>,
    exact: bool,
    mut observer: Option<&mut ReserveObserver<'_>>,
    cancel: Option<&AtomicBool>,
) -> Result<PublishedEntry, FsError> {
    let mut used = existing_collision_keys(dest_dir)?;

    let mut sequence = 1u64;
    while sequence <= MAX_PUBLISH_ATTEMPTS {
        if cancel_requested(cancel) {
            return Err(cancelled_error(&dest_dir.join(base_name)));
        }
        if exact && sequence > 1 {
            return Err(FsError::NameTaken {
                path: dest_dir.join(base_name),
            });
        }
        let candidate = collision_candidate(dest_dir, base_name, sequence, max_component)?;
        let key = paths::collision_key(&candidate);
        if used.contains(&key) {
            if exact {
                return Err(FsError::NameTaken {
                    path: dest_dir.join(&candidate),
                });
            }
            sequence += 1;
            continue;
        }
        let candidate_path = dest_dir.join(&candidate);
        if let Err(source) = check_fault(FaultPoint::BeforePublish) {
            return Err(FsError::Publish {
                path: candidate_path,
                source,
            });
        }
        let strategy = publish_strategy();
        let partial_identity = identity_token(partial);
        let mut journal = match journal_source {
            Some(source) => Some(MoveJournalGuard::create(
                source,
                &candidate_path,
                sha256,
                partial_identity,
                !matches!(strategy, PublishStrategy::ForceReserveFallback),
            )?),
            None => None,
        };
        if cancel_requested(cancel) {
            return Err(cancelled_error(&candidate_path));
        }
        let finish = |journal: Option<MoveJournalGuard>,
                      partial_guard: &mut CreatedGuard|
         -> Result<PublishedEntry, FsError> {
            let path = finish_publish(dest_dir, candidate_path.clone(), partial_guard)?;
            Ok(PublishedEntry { path, journal })
        };
        let reserve = match strategy {
            PublishStrategy::ForceReserveFallback => true,
            PublishStrategy::ForceHardLinkFallback => {
                match try_hard_link(partial, &candidate_path) {
                    Ok(()) => {
                        return finish(journal, partial_guard);
                    }
                    Err(PublishFailure::Collision) => {
                        if exact {
                            return Err(FsError::NameTaken {
                                path: candidate_path,
                            });
                        }
                        used.insert(key);
                        sequence += 1;
                        continue;
                    }
                    Err(_) => true,
                }
            }
            PublishStrategy::Auto => match preferred_rename(partial, &candidate_path) {
                Ok(()) => {
                    return finish(journal, partial_guard);
                }
                Err(PublishFailure::Collision) => {
                    if exact {
                        return Err(FsError::NameTaken {
                            path: candidate_path,
                        });
                    }
                    used.insert(key);
                    sequence += 1;
                    continue;
                }
                Err(PublishFailure::Unsupported) | Err(PublishFailure::CrossDevice) => {
                    match try_hard_link(partial, &candidate_path) {
                        Ok(()) => {
                            return finish(journal, partial_guard);
                        }
                        Err(PublishFailure::Collision) => {
                            if exact {
                                return Err(FsError::NameTaken {
                                    path: candidate_path,
                                });
                            }
                            used.insert(key);
                            sequence += 1;
                            continue;
                        }
                        Err(_) => true,
                    }
                }
                Err(PublishFailure::Failed(source)) => {
                    return Err(FsError::Publish {
                        path: candidate_path,
                        source,
                    });
                }
            },
        };
        if reserve {
            if let Some(guard) = journal.as_mut() {
                guard.set_complete(false)?;
            }
            match try_reserve_publish(
                partial,
                &candidate_path,
                sha256,
                bytes,
                source_meta,
                journal.as_mut(),
                observer.as_deref_mut(),
                cancel,
            )? {
                ReserveOutcome::Published => {
                    return finish(journal, partial_guard);
                }
                ReserveOutcome::Collision => {
                    if exact {
                        return Err(FsError::NameTaken {
                            path: candidate_path,
                        });
                    }
                    used.insert(key);
                    sequence += 1;
                    continue;
                }
            }
        }
    }
    Err(FsError::Publish {
        path: dest_dir.join(base_name),
        source: io::Error::new(io::ErrorKind::AlreadyExists, "too many name collisions"),
    })
}

fn hash_regular_file(path: &Path) -> Result<HashResult, FsError> {
    hash_regular_file_cancellable(path, None)
}

fn hash_regular_file_cancellable(
    path: &Path,
    cancel: Option<&AtomicBool>,
) -> Result<HashResult, FsError> {
    let meta = fs::symlink_metadata(path).map_err(|source| FsError::Hash {
        path: path.to_path_buf(),
        source,
    })?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(FsError::SourceNotRegular {
            path: path.to_path_buf(),
        });
    }
    let mut file = File::open(path).map_err(|source| FsError::Hash {
        path: path.to_path_buf(),
        source,
    })?;
    let before = file.metadata().map_err(|source| FsError::Hash {
        path: path.to_path_buf(),
        source,
    })?;
    if !before.is_file() {
        return Err(FsError::SourceNotRegular {
            path: path.to_path_buf(),
        });
    }
    let result = hash_reader_cancellable(&mut file, cancel).map_err(|error| match error {
        HashReadError::Io(source) => FsError::Hash {
            path: path.to_path_buf(),
            source,
        },
        HashReadError::Cancelled => cancelled_error(path),
    })?;
    let after = file.metadata().map_err(|source| FsError::Hash {
        path: path.to_path_buf(),
        source,
    })?;
    if before.len() != result.bytes || !metadata_matches(&before, &after) {
        return Err(FsError::SourceUnstable {
            path: path.to_path_buf(),
        });
    }
    Ok(result)
}

#[cfg(windows)]
const FILE_ID_INFO_CLASS: i32 = 18;

#[cfg(windows)]
#[repr(C)]
struct FileIdInfo {
    volume_serial_number: u64,
    file_id: [u8; 16],
}

#[cfg(windows)]
fn windows_file_identity(path: &Path) -> Option<(u64, [u8; 16])> {
    let info: FileIdInfo = windows_file_info(path, FILE_ID_INFO_CLASS)?;
    Some((info.volume_serial_number, info.file_id))
}

#[cfg(windows)]
fn windows_file_identity_of_handle(file: &File) -> Option<(u64, [u8; 16])> {
    let info: FileIdInfo = windows_file_info_from_handle(file, FILE_ID_INFO_CLASS)?;
    Some((info.volume_serial_number, info.file_id))
}

/// True when both paths refer to the same regular file, compared without
/// following a final symbolic link or junction. Used only to recognise a
/// rename that changes just the capitals of one file's own name.
pub fn same_file_without_follow(left: &Path, right: &Path) -> bool {
    let (Ok(left_meta), Ok(right_meta)) = (fs::symlink_metadata(left), fs::symlink_metadata(right))
    else {
        return false;
    };
    if left_meta.file_type().is_symlink()
        || right_meta.file_type().is_symlink()
        || !left_meta.is_file()
        || !right_meta.is_file()
    {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        left_meta.dev() == right_meta.dev() && left_meta.ino() == right_meta.ino()
    }
    #[cfg(windows)]
    {
        let left_id = windows_file_identity(left);
        let right_id = windows_file_identity(right);
        left_id.is_some() && left_id == right_id
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

fn plain_case_only_rename(src: &Path, candidate: &Path) -> Result<(), FsError> {
    #[cfg(debug_assertions)]
    if testing::take_fail_case_only_rename() {
        return Err(FsError::CaseRenameUnsupported {
            path: candidate.to_path_buf(),
            source: io::Error::other("injected case-only rename failure"),
        });
    }
    fs::rename(src, candidate).map_err(|source| FsError::CaseRenameUnsupported {
        path: candidate.to_path_buf(),
        source,
    })
}

fn try_direct_move(
    src: &Path,
    dest_dir: &Path,
    base_name: &str,
    max_component: usize,
    allow_self: bool,
    exact: bool,
    cancel: Option<&AtomicBool>,
) -> Result<Option<PublishedFile>, FsError> {
    if cancel_requested(cancel) {
        return Err(cancelled_error(src));
    }
    let (mut source_file, source_meta) = open_source(src)?;
    let pre = hash_reader_cancellable(&mut source_file, cancel).map_err(|error| match error {
        HashReadError::Io(source) => FsError::SourceRead {
            path: src.to_path_buf(),
            source,
        },
        HashReadError::Cancelled => cancelled_error(src),
    })?;
    drop(source_file);
    let current = match fs::symlink_metadata(src) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(FsError::SourceUnstable {
                path: src.to_path_buf(),
            });
        }
        Err(source) => {
            return Err(FsError::SourceRead {
                path: src.to_path_buf(),
                source,
            });
        }
    };
    if current.file_type().is_symlink()
        || !current.is_file()
        || !metadata_matches(&source_meta, &current)
    {
        return Err(FsError::SourceUnstable {
            path: src.to_path_buf(),
        });
    }

    let same_parent = allow_self && src.parent().is_some_and(|parent| parent == dest_dir);
    let source_name = src.file_name().map(|name| name.to_os_string());
    let source_key = source_name
        .as_ref()
        .map(|name| paths::collision_key(&name.to_string_lossy()));
    let mut used = existing_collision_keys_except(
        dest_dir,
        if same_parent {
            source_name.as_deref()
        } else {
            None
        },
    )?;
    let mut sequence = 1u64;
    while sequence <= MAX_PUBLISH_ATTEMPTS {
        if exact && sequence > 1 {
            return Err(FsError::NameTaken {
                path: dest_dir.join(base_name),
            });
        }
        let candidate = collision_candidate(dest_dir, base_name, sequence, max_component)?;
        let key = paths::collision_key(&candidate);
        if used.contains(&key) {
            if exact {
                return Err(FsError::NameTaken {
                    path: dest_dir.join(&candidate),
                });
            }
            sequence += 1;
            continue;
        }
        let candidate_path = dest_dir.join(&candidate);
        if same_parent && candidate_path == src {
            return Ok(Some(PublishedFile {
                path: src.to_path_buf(),
                sha256: pre.sha256,
                bytes: pre.bytes,
            }));
        }
        if let Err(source) = check_fault(FaultPoint::BeforePublish) {
            return Err(FsError::Publish {
                path: candidate_path,
                source,
            });
        }
        if cancel_requested(cancel) {
            return Err(cancelled_error(src));
        }
        let case_only = same_parent && Some(&key) == source_key.as_ref();
        let rename_result = if case_only && same_file_without_follow(src, &candidate_path) {
            plain_case_only_rename(src, &candidate_path)?;
            Ok(())
        } else {
            preferred_rename(src, &candidate_path)
        };
        match rename_result {
            Ok(()) => {
                if let Err(source) = check_fault(FaultPoint::AfterDirectPublish) {
                    return Err(FsError::MovePublished {
                        path: src.to_path_buf(),
                        published: candidate_path,
                        reason: format!("injected failure after direct rename: {source}"),
                    });
                }
                let actual = match hash_regular_file(&candidate_path) {
                    Ok(hash) => hash,
                    Err(error) => {
                        return Err(FsError::MovePublished {
                            path: src.to_path_buf(),
                            published: candidate_path,
                            reason: format!("cannot re-read published file: {error}"),
                        });
                    }
                };
                if let Err(source) = sync_dir(dest_dir) {
                    return Err(FsError::MovePublished {
                        path: src.to_path_buf(),
                        published: candidate_path,
                        reason: format!("cannot sync destination directory: {source}"),
                    });
                }
                let (sha256, bytes) = if actual.sha256 == pre.sha256 && actual.bytes == pre.bytes {
                    (pre.sha256, pre.bytes)
                } else {
                    (actual.sha256, actual.bytes)
                };
                return Ok(Some(PublishedFile {
                    path: candidate_path,
                    sha256,
                    bytes,
                }));
            }
            Err(PublishFailure::Collision) => {
                if exact {
                    return Err(FsError::NameTaken {
                        path: candidate_path,
                    });
                }
                used.insert(key);
                sequence += 1;
                continue;
            }
            Err(PublishFailure::CrossDevice) | Err(PublishFailure::Unsupported) => return Ok(None),
            Err(PublishFailure::Failed(source)) => {
                return Err(FsError::Publish {
                    path: candidate_path,
                    source,
                });
            }
        }
    }
    Err(FsError::Publish {
        path: dest_dir.join(base_name),
        source: io::Error::new(io::ErrorKind::AlreadyExists, "too many name collisions"),
    })
}

enum SourceStatus {
    Same,
    Changed,
    Unconfirmed(String),
    Cancelled,
}

fn source_status(
    src: &Path,
    original: &Metadata,
    expected_sha: &str,
    expected_bytes: u64,
    cancel: Option<&AtomicBool>,
) -> SourceStatus {
    if cancel_requested(cancel) {
        return SourceStatus::Cancelled;
    }
    let current = match fs::symlink_metadata(src) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return SourceStatus::Changed,
        Err(error) => return SourceStatus::Unconfirmed(format!("cannot stat source: {error}")),
    };
    if current.file_type().is_symlink()
        || !current.is_file()
        || !metadata_matches(original, &current)
    {
        return SourceStatus::Changed;
    }
    let mut file = match File::open(src) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return SourceStatus::Changed,
        Err(error) => return SourceStatus::Unconfirmed(format!("cannot open source: {error}")),
    };
    let handle_meta = match file.metadata() {
        Ok(meta) => meta,
        Err(error) => {
            return SourceStatus::Unconfirmed(format!("cannot stat source handle: {error}"));
        }
    };
    if !handle_meta.is_file() || !metadata_matches(original, &handle_meta) {
        return SourceStatus::Changed;
    }
    match hash_reader_cancellable(&mut file, cancel) {
        Ok(result) if result.bytes == expected_bytes && result.sha256 == expected_sha => {
            SourceStatus::Same
        }
        Ok(_) => SourceStatus::Changed,
        Err(HashReadError::Io(error)) => {
            SourceStatus::Unconfirmed(format!("cannot re-read source: {error}"))
        }
        Err(HashReadError::Cancelled) => SourceStatus::Cancelled,
    }
}

fn copy_or_move(
    src: &Path,
    dest_dir: &Path,
    preferred_name: &str,
    delete_source: bool,
    exact: bool,
    mut observer: Option<&mut ReserveObserver<'_>>,
    cancel: Option<&AtomicBool>,
) -> Result<PublishedFile, FsError> {
    if cancel_requested(cancel) {
        return Err(cancelled_error(src));
    }
    let base = if exact {
        preferred_name.to_string()
    } else {
        paths::sanitize_component(preferred_name)
    };
    validate_dest_dir(dest_dir)?;
    if exact {
        return copy_or_move_attempt(
            src,
            dest_dir,
            &base,
            delete_source,
            true,
            observer.as_deref_mut(),
            cancel,
        );
    }
    let mut attempt_base = base;
    let mut attempts = 0u8;
    loop {
        if cancel_requested(cancel) {
            return Err(cancelled_error(src));
        }
        match copy_or_move_attempt(
            src,
            dest_dir,
            &attempt_base,
            delete_source,
            false,
            observer.as_deref_mut(),
            cancel,
        ) {
            Ok(published) => return Ok(published),
            Err(error) if error.is_name_too_long() && attempts < 5 => {
                match paths::shorten_component(&attempt_base) {
                    Some(shorter) => {
                        attempt_base = shorter;
                        attempts += 1;
                    }
                    None => return Err(error),
                }
            }
            Err(error) => return Err(error),
        }
    }
}

fn copy_or_move_attempt(
    src: &Path,
    dest_dir: &Path,
    base: &str,
    delete_source: bool,
    exact: bool,
    observer: Option<&mut ReserveObserver<'_>>,
    cancel: Option<&AtomicBool>,
) -> Result<PublishedFile, FsError> {
    if cancel_requested(cancel) {
        return Err(cancelled_error(src));
    }
    let (max_component, base_name) = component_limits(dest_dir, base, exact)?;
    let journal_source = if delete_source {
        vault_root_for_move(dest_dir).and_then(|vault_root| {
            let source_rel = vault_relative_string(&vault_root, src)?;
            Some(MoveJournalSource {
                vault_root,
                source_rel,
            })
        })
    } else {
        None
    };
    if delete_source && matches!(publish_strategy(), PublishStrategy::Auto) {
        if let Some(published) = try_direct_move(
            src,
            dest_dir,
            &base_name,
            max_component,
            delete_source,
            exact,
            cancel,
        )? {
            return Ok(published);
        }
    }
    let (mut src_file, source_meta) = open_source(src)?;
    let (mut partial_file, mut partial_guard, partial_path) =
        create_partial(dest_dir, &base_name, max_component)?;

    let (sha256, bytes) =
        match copy_stream(src, &mut src_file, &mut partial_file, &partial_path, cancel) {
            Ok(result) => result,
            Err(error) => {
                drop(partial_file);
                drop(src_file);
                return Err(error);
            }
        };
    drop(partial_file);
    drop(src_file);

    if let Err(source) = check_fault(FaultPoint::BeforeVerify) {
        return Err(FsError::VerifyIo {
            path: partial_path,
            source,
        });
    }
    verify_file(&partial_path, &sha256, bytes, cancel)?;

    {
        let file = OpenOptions::new()
            .write(true)
            .open(&partial_path)
            .map_err(|source| FsError::DestinationWrite {
                path: partial_path.clone(),
                source,
            })?;
        // Keep the source's old times off the partial until it is published,
        // so a partial still being written never looks stale to another computer.
        set_published_permissions(&file, &source_meta).map_err(|source| {
            FsError::DestinationWrite {
                path: partial_path.clone(),
                source,
            }
        })?;
        partial_guard.refresh_from_file(&file);
        file.sync_all().map_err(|source| FsError::Flush {
            path: partial_path.clone(),
            source,
        })?;
    }

    if !delete_source {
        match source_status(src, &source_meta, &sha256, bytes, cancel) {
            SourceStatus::Same => {}
            SourceStatus::Cancelled => return Err(cancelled_error(src)),
            SourceStatus::Changed | SourceStatus::Unconfirmed(_) => {
                return Err(FsError::SourceUnstable {
                    path: src.to_path_buf(),
                });
            }
        }
    }

    let published_entry = publish_no_clobber(
        dest_dir,
        &base_name,
        max_component,
        &partial_path,
        &mut partial_guard,
        &sha256,
        bytes,
        &source_meta,
        journal_source.as_ref(),
        exact,
        observer,
        cancel,
    )?;
    let published_path = published_entry.path;
    apply_times_to_path(&published_path, &source_meta);
    let published_identity = identity_token(&published_path);
    let _journal = published_entry.journal;

    if delete_source {
        if let Err(source) = check_fault(FaultPoint::AfterPublish) {
            return Err(FsError::SourceCheck {
                path: src.to_path_buf(),
                published: published_path,
                reason: format!("source check aborted: {source}"),
            });
        }
        match source_status(src, &source_meta, &sha256, bytes, None) {
            SourceStatus::Same => {}
            SourceStatus::Changed => {
                return Err(FsError::SourceChanged {
                    path: src.to_path_buf(),
                    published: published_path,
                });
            }
            SourceStatus::Unconfirmed(reason) => {
                return Err(FsError::SourceCheck {
                    path: src.to_path_buf(),
                    published: published_path,
                    reason,
                });
            }
            SourceStatus::Cancelled => {
                return Err(FsError::SourceCheck {
                    path: src.to_path_buf(),
                    published: published_path,
                    reason: "the source check was cancelled".to_string(),
                });
            }
        }
        if let Err(source) = check_fault(FaultPoint::DeleteSource) {
            return Err(FsError::SourceDelete {
                path: src.to_path_buf(),
                published: published_path,
                source,
            });
        }
        let published_ok = match (
            published_identity.as_deref(),
            fs::symlink_metadata(&published_path),
        ) {
            (Some(expected), Ok(meta)) if !meta.file_type().is_symlink() && meta.is_file() => {
                meta.len() == bytes && identity_token(&published_path).as_deref() == Some(expected)
            }
            _ => false,
        };
        if !published_ok {
            return Err(FsError::PublishedChanged {
                path: src.to_path_buf(),
                published: published_path,
            });
        }
        match fs::remove_file(src) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(FsError::SourceChanged {
                    path: src.to_path_buf(),
                    published: published_path,
                });
            }
            Err(source) => {
                return Err(FsError::SourceDelete {
                    path: src.to_path_buf(),
                    published: published_path,
                    source,
                });
            }
        }
        if let Some(parent) = src.parent() {
            let _ = sync_dir(parent);
        }
    }

    Ok(PublishedFile {
        path: published_path,
        sha256,
        bytes,
    })
}

#[cfg(unix)]
fn private_permission_fault() -> io::Result<()> {
    #[cfg(debug_assertions)]
    if testing::private_permissions_failed() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "injected private permission failure",
        ));
    }
    Ok(())
}

/// Narrows a private folder such as Ligpit's app-data directory to its owner
/// on Unix. On other platforms the account profile already limits access.
#[cfg(unix)]
pub fn set_private_dir_permissions(path: &Path) -> io::Result<()> {
    private_permission_fault()?;
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
pub fn set_private_dir_permissions(_path: &Path) -> io::Result<()> {
    Ok(())
}

/// Narrows a file that holds private index or record data to its owner on
/// Unix. On other platforms the account profile already limits access.
#[cfg(unix)]
pub fn set_private_file_permissions(path: &Path) -> io::Result<()> {
    private_permission_fault()?;
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
pub fn set_private_file_permissions(_path: &Path) -> io::Result<()> {
    Ok(())
}

/// Ensures `path` is a real directory, creating it and missing parents when
/// needed. Links and non-directories are refused.
pub fn ensure_dir(path: &Path) -> Result<(), FsError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if is_link_metadata(path, &meta) {
                return Err(FsError::DestinationLink {
                    path: path.to_path_buf(),
                });
            }
            if !meta.is_dir() {
                return Err(FsError::DestinationNotDir {
                    path: path.to_path_buf(),
                });
            }
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(path).map_err(|source| FsError::DestinationWrite {
                path: path.to_path_buf(),
                source,
            })?;
            ensure_dir(path)
        }
        Err(source) => Err(FsError::DestinationWrite {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Ensures the decided shelf-first year folder exists without following links,
/// then returns its path. The shelf folder itself must already be a real folder.
pub fn ensure_filing_dir(
    vault: &Path,
    shelf: paths::ShelfKind,
    year: i32,
) -> Result<PathBuf, FsError> {
    let shelf_dir = paths::shelf_dir(vault, shelf);
    match fs::symlink_metadata(&shelf_dir) {
        Ok(meta) => {
            if is_link_metadata(&shelf_dir, &meta) {
                return Err(FsError::DestinationLink { path: shelf_dir });
            }
            if !meta.is_dir() {
                return Err(FsError::DestinationNotDir { path: shelf_dir });
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir(&shelf_dir).map_err(|source| FsError::DestinationWrite {
                path: shelf_dir.clone(),
                source,
            })?;
        }
        Err(source) => {
            return Err(FsError::DestinationWrite {
                path: shelf_dir,
                source,
            })
        }
    }
    let dir = paths::filing_dir(vault, shelf, year);
    match fs::symlink_metadata(&dir) {
        Ok(meta) => {
            if is_link_metadata(&dir, &meta) {
                return Err(FsError::DestinationLink { path: dir });
            }
            if !meta.is_dir() {
                return Err(FsError::DestinationNotDir { path: dir });
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            match fs::create_dir(&dir) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(source) => return Err(FsError::DestinationWrite { path: dir, source }),
            }
            let meta = fs::symlink_metadata(&dir).map_err(|source| FsError::DestinationWrite {
                path: dir.clone(),
                source,
            })?;
            if is_link_metadata(&dir, &meta) {
                return Err(FsError::DestinationLink { path: dir });
            }
            if !meta.is_dir() {
                return Err(FsError::DestinationNotDir { path: dir });
            }
        }
        Err(source) => return Err(FsError::DestinationWrite { path: dir, source }),
    }
    Ok(dir)
}

pub fn copy_into_dir(
    src: &Path,
    dest_dir: &Path,
    preferred_name: &str,
) -> Result<PublishedFile, FsError> {
    copy_or_move(src, dest_dir, preferred_name, false, false, None, None)
}

pub fn move_into_dir(
    src: &Path,
    dest_dir: &Path,
    preferred_name: &str,
) -> Result<PublishedFile, FsError> {
    copy_or_move(src, dest_dir, preferred_name, true, false, None, None)
}

/// Copies a file to exactly this name without adding a collision suffix. If the
/// name is already taken the source is left untouched and `FsError::NameTaken`
/// is returned.
pub(crate) fn copy_into_dir_exact_cancellable(
    src: &Path,
    dest_dir: &Path,
    name: &str,
    observer: Option<&mut ReserveObserver<'_>>,
    cancel: Option<&AtomicBool>,
) -> Result<PublishedFile, FsError> {
    copy_or_move(src, dest_dir, name, false, true, observer, cancel)
}

/// Moves a file to exactly this name without adding a collision suffix. If the
/// name is already taken the source is left untouched and `FsError::NameTaken`
/// is returned.
pub fn move_into_dir_exact(
    src: &Path,
    dest_dir: &Path,
    name: &str,
) -> Result<PublishedFile, FsError> {
    copy_or_move(src, dest_dir, name, true, true, None, None)
}

/// Removes a copy that a failed move just published at a brand new destination
/// name, after checking it is a regular file with the expected bytes. Used to
/// roll back a failed move so the paper stays only at its old place.
pub fn discard_published_file(path: &Path, expected_sha: &str) -> Result<bool, FsError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(source) => {
            return Err(FsError::Hash {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(FsError::SourceNotRegular {
            path: path.to_path_buf(),
        });
    }
    let actual = sha256_file(path)?;
    if actual != expected_sha {
        return Ok(false);
    }
    match fs::remove_file(path) {
        Ok(()) => {
            if let Some(parent) = path.parent() {
                let _ = sync_dir(parent);
            }
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(FsError::Discard {
            path: path.to_path_buf(),
            source,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_extended_paths_cover_drives_shares_slashes_and_prefixes() {
        assert_eq!(
            windows_extended_path_string(r"C:\Users\Sam\Vault\a.png"),
            r"\\?\C:\Users\Sam\Vault\a.png"
        );
        assert_eq!(
            windows_extended_path_string("C:/Users/Sam/Vault/a.png"),
            r"\\?\C:\Users\Sam\Vault\a.png"
        );
        assert_eq!(
            windows_extended_path_string(r"\\server\share\Vault\a.png"),
            r"\\?\UNC\server\share\Vault\a.png"
        );
        assert_eq!(
            windows_extended_path_string("//server/share/Vault/a.png"),
            r"\\?\UNC\server\share\Vault\a.png"
        );
        assert_eq!(
            windows_extended_path_string(r"\\?\C:\Users\Sam\a.png"),
            r"\\?\C:\Users\Sam\a.png"
        );
        assert_eq!(
            windows_extended_path_string(r"\\?\UNC\server\share\a.png"),
            r"\\?\UNC\server\share\a.png"
        );
        assert_eq!(
            windows_extended_path(Path::new(r"C:\Users\Sam\a.png")),
            PathBuf::from(r"\\?\C:\Users\Sam\a.png")
        );
    }

    #[test]
    fn temporary_names_stay_inside_one_component() {
        for base in [
            format!("{}.png", "a".repeat(251)),
            format!("{}.png", "\u{6f22}".repeat(100)),
            format!("{}.png", "\u{1f600}".repeat(100)),
        ] {
            for max_component in [20usize, 120, 255] {
                if let Some(name) = partial_name(&base, max_component) {
                    assert!(name.len() <= paths::MAX_COMPONENT_BYTES);
                    assert!(paths::path_units(Path::new(&name)) <= max_component);
                    assert!(paths::path_units(Path::new(&name)) <= 255);
                }
            }
        }
        for _ in 0..32 {
            let name = move_journal_name();
            assert!(name.len() <= paths::MAX_COMPONENT_BYTES);
            assert!(paths::path_units(Path::new(&name)) <= 255);
            assert!(name.starts_with("move-") && name.ends_with(".json"));
        }
    }
}
