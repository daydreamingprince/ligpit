//! Removes Ligpit's own stale working files when a Vault opens.
//!
//! Ligpit writes temporary metadata files, copy partials and writable-probe
//! files under names a person would not normally choose. After a power cut
//! some can stay behind. Only exact Ligpit names that are regular files, more
//! than a day old, and not held by a running writer are removed. A partial
//! that is the only copy of a readable paper is moved back to Inbox instead.

use crate::{fsops, intake, paths};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const STALE_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
const PARTIAL_MARKER: &str = ".ligpit-partial-";

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct CleanupReport {
    pub removed: Vec<String>,
    pub rescued: Vec<String>,
}

enum OwnedKind {
    Temp,
    Inspect,
    Partial { base: String },
}

struct Candidate {
    path: PathBuf,
    rel: String,
    kind: OwnedKind,
    writer: Option<u32>,
}

enum PartialOutcome {
    Kept,
    Removed,
    Rescued(String),
}

/// True for the lower-case hex suffix lengths our partial names use.
fn valid_nonce(text: &str) -> bool {
    (2..=16).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Parses the part after a Ligpit marker. New names include the process id
/// before a dash; older names are just hex and have no known writer.
fn parse_writer(rest: &str) -> Option<Option<u32>> {
    if let Some((pid_text, nonce)) = rest.split_once('-') {
        if pid_text.is_empty()
            || !pid_text.bytes().all(|byte| byte.is_ascii_digit())
            || !valid_nonce(nonce)
        {
            return None;
        }
        let pid = pid_text.parse::<u32>().ok()?;
        Some(Some(pid))
    } else if valid_nonce(rest) {
        Some(None)
    } else {
        None
    }
}

fn classify(name: &str) -> Option<(OwnedKind, Option<u32>)> {
    if let Some(rest) = name.strip_prefix(".ligpit-tmp-") {
        return parse_writer(rest).map(|writer| (OwnedKind::Temp, writer));
    }
    if let Some(rest) = name.strip_prefix(".ligpit-inspect-") {
        return parse_writer(rest).map(|writer| (OwnedKind::Inspect, writer));
    }
    let rest = name.strip_prefix('.')?;
    let index = rest.rfind(PARTIAL_MARKER)?;
    let base = &rest[..index];
    let suffix = &rest[index + PARTIAL_MARKER.len()..];
    if base.is_empty() || base == "." || base == ".." {
        return None;
    }
    parse_writer(suffix).map(|writer| {
        (
            OwnedKind::Partial {
                base: base.to_string(),
            },
            writer,
        )
    })
}

fn writer_is_running(writer: Option<u32>) -> bool {
    match writer {
        Some(pid) => fsops::process_is_alive(pid),
        // Names from older versions do not carry a process id. A copy or
        // metadata write lasts seconds, so a day-old file has no writer.
        None => false,
    }
}

fn is_old_enough(meta: &fs::Metadata) -> bool {
    let Ok(modified) = meta.modified() else {
        return false;
    };
    SystemTime::now()
        .duration_since(modified)
        .is_ok_and(|age| age > STALE_AFTER)
}

fn is_allowed_top_folder(name: &str) -> bool {
    name.eq_ignore_ascii_case(".ligpit")
        || name.eq_ignore_ascii_case("Inbox")
        || paths::shelves()
            .iter()
            .any(|shelf| name.eq_ignore_ascii_case(shelf.folder_name()))
}

fn listed_kind(
    entry: &fs::DirEntry,
    path: &Path,
    kind: fsops::EntryKind,
) -> Option<fsops::EntryKind> {
    #[cfg(windows)]
    if matches!(kind, fsops::EntryKind::File | fsops::EntryKind::Dir) {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if entry
            .metadata()
            .is_ok_and(|meta| meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
        {
            // Ask for the tag so junctions are refused and cloud placeholders
            // keep their file or folder kind, exactly as before.
            return match fsops::entry_kind_no_follow(path) {
                Ok(Some(actual)) => Some(actual),
                _ => None,
            };
        }
    }
    #[cfg(not(windows))]
    let _ = (entry, path);
    Some(kind)
}

fn collect_candidates(root: &Path, candidates: &mut Vec<Candidate>) {
    let mut stack: Vec<(PathBuf, String)> = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel_dir)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let path = entry.path();
            let rel = if rel_dir.is_empty() {
                name.to_string()
            } else {
                format!("{rel_dir}/{name}")
            };
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let kind = if file_type.is_symlink() {
                fsops::EntryKind::Link
            } else if file_type.is_dir() {
                fsops::EntryKind::Dir
            } else if file_type.is_file() {
                fsops::EntryKind::File
            } else {
                fsops::EntryKind::Other
            };
            match listed_kind(&entry, &path, kind) {
                Some(fsops::EntryKind::Dir) => {
                    if !rel_dir.is_empty() || is_allowed_top_folder(name) {
                        stack.push((path, rel));
                    }
                }
                Some(fsops::EntryKind::File) => {
                    if let Some((kind, writer)) = classify(name) {
                        candidates.push(Candidate {
                            path,
                            rel,
                            kind,
                            writer,
                        });
                    }
                }
                Some(fsops::EntryKind::Link | fsops::EntryKind::Other) | None => {}
            }
        }
    }
}

fn inbox_ready(root: &Path) -> Option<PathBuf> {
    let inbox = root.join("Inbox");
    matches!(
        fsops::entry_kind_no_follow(&inbox),
        Ok(Some(fsops::EntryKind::Dir))
    )
    .then_some(inbox)
}

fn handle_partial(root: &Path, path: &Path, rel: &str, base: &str) -> PartialOutcome {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return PartialOutcome::Kept;
    };
    if meta.len() == 0 {
        return if remove_candidate(path) {
            PartialOutcome::Removed
        } else {
            PartialOutcome::Kept
        };
    }
    let Some(ext) = Path::new(base).extension().and_then(|value| value.to_str()) else {
        return if remove_candidate(path) {
            PartialOutcome::Removed
        } else {
            PartialOutcome::Kept
        };
    };
    if !intake::is_accepted_extension(ext) {
        return if remove_candidate(path) {
            PartialOutcome::Removed
        } else {
            PartialOutcome::Kept
        };
    }
    let Ok(sha256) = fsops::sha256_file(path) else {
        return PartialOutcome::Kept;
    };
    if crate::vault::another_file_has_hash(root, rel, meta.len(), &sha256) {
        return if remove_candidate(path) {
            PartialOutcome::Removed
        } else {
            PartialOutcome::Kept
        };
    }
    let Some(inbox) = inbox_ready(root) else {
        return PartialOutcome::Kept;
    };
    let name = paths::sanitize_component(base);
    match fsops::move_into_dir(path, &inbox, &name) {
        Ok(published) => {
            let filename = published
                .path
                .file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or(name);
            PartialOutcome::Rescued(format!("Inbox/{filename}"))
        }
        Err(_) => PartialOutcome::Kept,
    }
}

fn remove_candidate(path: &Path) -> bool {
    matches!(
        fsops::entry_kind_no_follow(path),
        Ok(Some(fsops::EntryKind::File))
    ) && fs::remove_file(path).is_ok()
}

fn is_journal_temp(rel: &str, kind: &OwnedKind) -> bool {
    matches!(kind, OwnedKind::Temp)
        && rel
            .strip_prefix(".ligpit/")
            .is_some_and(|rest| !rest.contains('/'))
}

/// Cleans stale Ligpit work files in a Vault. The caller must hold the
/// storage lock so no file operation is writing under these names.
pub(crate) fn cleanup_vault_work_files(root: &Path) -> CleanupReport {
    let mut report = CleanupReport::default();
    if !matches!(
        fsops::entry_kind_no_follow(root),
        Ok(Some(fsops::EntryKind::Dir))
    ) {
        return report;
    }
    let protection = crate::vault::unfinished_move_protection(root);
    let mut candidates = Vec::new();
    collect_candidates(root, &mut candidates);
    for candidate in candidates {
        if protection
            .paths
            .iter()
            .any(|path| crate::metadata::same_rel_path(path, &candidate.rel))
        {
            continue;
        }
        if protection.keep_journal_temp && is_journal_temp(&candidate.rel, &candidate.kind) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&candidate.path) else {
            continue;
        };
        if !is_old_enough(&meta) || writer_is_running(candidate.writer) {
            continue;
        }
        if let Some(identity) = fsops::identity_token(&candidate.path) {
            if protection.identities.iter().any(|kept| kept == &identity) {
                continue;
            }
        }
        match candidate.kind {
            OwnedKind::Temp | OwnedKind::Inspect => {
                if remove_candidate(&candidate.path) {
                    report.removed.push(candidate.rel);
                }
            }
            OwnedKind::Partial { base } => {
                match handle_partial(root, &candidate.path, &candidate.rel, &base) {
                    PartialOutcome::Kept => {}
                    PartialOutcome::Removed => report.removed.push(candidate.rel),
                    PartialOutcome::Rescued(rel) => report.rescued.push(rel),
                }
            }
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::FileTimes;

    fn old_file(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("parent folder");
        }
        fs::write(path, bytes).expect("test file");
        let when = SystemTime::now() - Duration::from_secs(2 * 24 * 60 * 60);
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .expect("open test file")
            .set_times(FileTimes::new().set_modified(when))
            .expect("age test file");
    }

    #[test]
    fn start_cleans_only_inside_ligpit_folders() {
        let temp = tempfile::tempdir().expect("temp folder");
        let root = temp.path().join("Vault");
        let unrelated_temp = root
            .join("Unrelated")
            .join("deep")
            .join(".ligpit-tmp-deadbeef");
        let unrelated_partial = root
            .join("Unrelated")
            .join("deep")
            .join(".notes.txt.ligpit-partial-deadbeef");
        old_file(&unrelated_temp, b"person's hidden file");
        old_file(&unrelated_partial, b"person's hidden partial");

        let root_temp = root.join(".ligpit-tmp-deadbeef");
        old_file(&root_temp, b"root temp");
        let metadata_temp = root
            .join(".ligpit")
            .join("metadata")
            .join(".ligpit-tmp-deadbeef");
        old_file(&metadata_temp, b"metadata temp");
        let inbox_temp = root
            .join("Inbox")
            .join("nested")
            .join(".ligpit-inspect-deadbeef");
        old_file(&inbox_temp, b"inbox temp");
        let mut drawer_temps = Vec::new();
        for shelf in paths::shelves() {
            let path = root
                .join(shelf.folder_name())
                .join("2026")
                .join(".ligpit-tmp-deadbeef");
            old_file(&path, b"drawer temp");
            drawer_temps.push(path);
        }

        let report = cleanup_vault_work_files(&root);

        assert!(unrelated_temp.is_file(), "unrelated temp is never visited");
        assert_eq!(fs::read(&unrelated_temp).unwrap(), b"person's hidden file");
        assert!(
            unrelated_partial.is_file(),
            "unrelated partial is never visited"
        );
        assert_eq!(
            fs::read(&unrelated_partial).unwrap(),
            b"person's hidden partial"
        );
        assert!(!root_temp.exists(), "root temp is removed");
        assert!(!metadata_temp.exists(), "metadata temp is removed");
        assert!(!inbox_temp.exists(), "inbox temp is removed");
        for path in drawer_temps {
            assert!(!path.exists(), "drawer temp is removed: {}", path.display());
        }
        assert_eq!(report.removed.len(), 1 + 1 + 1 + 6);
        assert!(report.rescued.is_empty());
    }

    #[test]
    fn a_partial_under_a_lowercase_inbox_is_rescued() {
        let temp = tempfile::tempdir().expect("temp folder");
        let root = temp.path().join("Vault");
        let partial = root
            .join("inbox")
            .join(".photo.png.ligpit-partial-deadbeef");
        old_file(&partial, b"invented image bytes");

        let report = cleanup_vault_work_files(&root);

        let rescued = root.join("inbox").join("photo.png");
        assert!(
            rescued.is_file(),
            "partial under lowercase inbox is rescued"
        );
        assert_eq!(fs::read(&rescued).unwrap(), b"invented image bytes");
        assert!(!partial.exists());
        assert_eq!(report.rescued, vec!["Inbox/photo.png".to_string()]);
        assert!(report.removed.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_followed_or_removed() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().expect("temp folder");
        let root = temp.path().join("Vault");
        let outside = temp.path().join("outside");
        old_file(&outside.join(".ligpit-tmp-deadbeef"), b"outside temp");
        fs::create_dir_all(root.join("Inbox")).expect("inbox");
        symlink(&outside, root.join("Inbox").join("linked-dir")).expect("dir link");
        symlink(&outside, root.join(".ligpit-tmp-deadbeef")).expect("file link");

        let report = cleanup_vault_work_files(&root);

        assert!(outside.join(".ligpit-tmp-deadbeef").is_file());
        assert!(root.join(".ligpit-tmp-deadbeef").symlink_metadata().is_ok());
        assert!(report.removed.is_empty());
        assert!(report.rescued.is_empty());
    }

    #[test]
    fn old_work_files_in_lowercase_drawers_are_cleaned() {
        let temp = tempfile::tempdir().expect("temp folder");
        let root = temp.path().join("Vault");
        let temp_file = root
            .join("receipts")
            .join("2026")
            .join(".ligpit-tmp-deadbeef");
        let inspect_file = root.join("medical").join(".ligpit-inspect-deadbeef");
        old_file(&temp_file, b"old temp");
        old_file(&inspect_file, b"old inspect");

        let report = cleanup_vault_work_files(&root);

        assert!(!temp_file.exists(), "lowercase drawer temp is removed");
        assert!(
            !inspect_file.exists(),
            "lowercase drawer inspect is removed"
        );
        assert_eq!(report.removed.len(), 2);
        assert!(report.rescued.is_empty());
    }
}
