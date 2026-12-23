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
            match fsops::entry_kind_no_follow(&path) {
                Ok(Some(fsops::EntryKind::Dir)) => stack.push((path, rel)),
                Ok(Some(fsops::EntryKind::File)) => {
                    if let Some((kind, writer)) = classify(name) {
                        candidates.push(Candidate {
                            path,
                            rel,
                            kind,
                            writer,
                        });
                    }
                }
                Ok(Some(fsops::EntryKind::Link | fsops::EntryKind::Other)) | Ok(None) => {}
                Err(_) => {}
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
