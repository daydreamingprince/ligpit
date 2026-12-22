//! Shared helpers for filesystem integration tests. All data is synthetic.
#![allow(dead_code)]

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Upper bound for waits that only guard against a hang. It returns as soon
/// as the work is done and is not a performance limit.
pub const WAIT_TIMEOUT: Duration = Duration::from_secs(60);

/// Runs `measure` `runs` times and returns the fastest run. Every run must
/// finish inside the shared hang guard.
pub fn best_duration(runs: usize, label: &str, mut measure: impl FnMut() -> Duration) -> Duration {
    assert!(runs > 0, "best_duration needs at least one run");
    let mut best = Duration::MAX;
    for _ in 0..runs {
        let elapsed = measure();
        assert!(
            elapsed < WAIT_TIMEOUT,
            "{label} exceeded the {WAIT_TIMEOUT:?} hang guard: {elapsed:?}"
        );
        if elapsed < best {
            best = elapsed;
        }
    }
    best
}

pub fn temp_dir(prefix: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir()
        .expect("temp dir should be created")
}

pub fn write_file(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("parent directory should be created");
    }
    fs::write(path, bytes).expect("file should be written");
}

pub fn read_file(path: &Path) -> Vec<u8> {
    fs::read(path).expect("file should be readable")
}

pub fn entry_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("directory should be readable")
        .map(|entry| {
            entry
                .expect("directory entry should be readable")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

pub fn partial_names(dir: &Path) -> Vec<String> {
    entry_names(dir)
        .into_iter()
        .filter(|name| name.contains(".ligpit-partial-"))
        .collect()
}

pub fn synthetic_bytes(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|index| {
            let value = (index as u32)
                .wrapping_mul(37)
                .wrapping_add(u32::from(seed) * 11);
            (value % 251) as u8
        })
        .collect()
}

pub fn sorted_tree(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if !dir.exists() {
            continue;
        }
        let mut entries: Vec<PathBuf> = fs::read_dir(&dir)
            .expect("directory should be readable")
            .map(|entry| entry.expect("entry should be readable").path())
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                stack.push(path.clone());
            }
            out.push(path);
        }
    }
    out.sort();
    out
}

#[cfg(unix)]
pub fn make_file_symlink(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
pub fn make_file_symlink(target: &Path, link: &Path) -> io::Result<()> {
    std::os::windows::fs::symlink_file(target, link)
}

#[cfg(unix)]
pub fn make_dir_link(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
pub fn make_dir_link(target: &Path, link: &Path) -> io::Result<()> {
    if let Ok(()) = std::os::windows::fs::symlink_dir(target, link) {
        return Ok(());
    }
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other("could not create directory junction"))
    }
}

#[cfg(not(any(unix, windows)))]
pub fn make_file_symlink(_target: &Path, _link: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "symlinks unsupported",
    ))
}

#[cfg(not(any(unix, windows)))]
pub fn make_dir_link(_target: &Path, _link: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "links unsupported",
    ))
}
