//! Shared helpers for filesystem integration tests. All data is synthetic.
#![allow(dead_code)]

pub mod pdf_clean_break_search;
pub mod pdf_clean_fixtures;
pub mod pdf_clean_fixtures_more;
pub mod pdf_clean_fixtures_ui;
pub mod pdf_clean_fonts;
pub mod pdf_clean_random_long_support;
pub mod pdf_clean_random_support;
pub mod pdf_clean_support;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Upper bound for waits that only guard against a hang. It returns as soon
/// as the work is done and is not a performance limit.
pub const WAIT_TIMEOUT: Duration = Duration::from_secs(60);

#[cfg(target_os = "macos")]
fn thread_cpu_time() -> Duration {
    #[repr(C)]
    struct Timespec {
        tv_sec: i64,
        tv_nsec: i64,
    }
    extern "C" {
        fn clock_gettime(clk_id: i32, tp: *mut Timespec) -> i32;
    }
    let mut now = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let ok = unsafe { clock_gettime(16, &mut now) } == 0;
    if ok && now.tv_sec >= 0 && now.tv_nsec >= 0 {
        Duration::new(now.tv_sec as u64, now.tv_nsec as u32)
    } else {
        Duration::ZERO
    }
}

#[cfg(target_os = "linux")]
fn thread_cpu_time() -> Duration {
    #[repr(C)]
    struct Timespec {
        tv_sec: i64,
        tv_nsec: i64,
    }
    extern "C" {
        fn clock_gettime(clk_id: i32, tp: *mut Timespec) -> i32;
    }
    let mut now = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let ok = unsafe { clock_gettime(3, &mut now) } == 0;
    if ok && now.tv_sec >= 0 && now.tv_nsec >= 0 {
        Duration::new(now.tv_sec as u64, now.tv_nsec as u32)
    } else {
        Duration::ZERO
    }
}

#[cfg(windows)]
fn thread_cpu_time() -> Duration {
    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThread() -> *mut std::ffi::c_void;
        fn GetThreadTimes(
            thread: *mut std::ffi::c_void,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
    }
    let mut creation = FileTime { low: 0, high: 0 };
    let mut exit = FileTime { low: 0, high: 0 };
    let mut kernel = FileTime { low: 0, high: 0 };
    let mut user = FileTime { low: 0, high: 0 };
    let ok = unsafe {
        GetThreadTimes(
            GetCurrentThread(),
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    } != 0;
    if !ok {
        return Duration::ZERO;
    }
    let ticks = |time: &FileTime| (u64::from(time.high) << 32) | u64::from(time.low);
    let total = ticks(&kernel).saturating_add(ticks(&user));
    Duration::from_nanos(total.saturating_mul(100))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn thread_cpu_time() -> Duration {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed()
}

/// Work measured with a coarse CPU clock (Windows moves in 15.625 ms steps)
/// must span at least this many clock steps so the quantization error is
/// small and never reads as zero.
const MIN_CLOCK_STEPS: u32 = 10;

/// Finds a clock's real smallest positive step by watching it advance while
/// the thread does a little busy work. No system name is involved.
#[doc(hidden)]
pub fn detect_clock_step_with_clock(mut now: impl FnMut() -> Duration) -> Duration {
    let started = Instant::now();
    let mut previous = now();
    let mut smallest = Duration::MAX;
    let mut positives = 0u32;
    while positives < 6 && started.elapsed() < Duration::from_secs(2) {
        let mut spin = 0u64;
        for _ in 0..256 {
            spin = std::hint::black_box(spin.wrapping_mul(6364136223846793005).wrapping_add(1));
        }
        let current = now();
        if current > previous {
            let delta = current - previous;
            if delta < smallest {
                smallest = delta;
            }
            positives += 1;
            previous = current;
        }
    }
    if smallest == Duration::MAX || smallest.is_zero() {
        Duration::from_nanos(1)
    } else {
        smallest
    }
}

fn clock_step() -> Duration {
    static STEP: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
    *STEP.get_or_init(|| detect_clock_step_with_clock(thread_cpu_time))
}

/// The least CPU time a measurement should span on this machine's clock.
pub fn min_cpu_span() -> Duration {
    clock_step().saturating_mul(MIN_CLOCK_STEPS)
}

/// Runs `measure` as a repeatable operation until the thread CPU clock has
/// advanced by at least [`MIN_CLOCK_STEPS`] clock steps, then returns the last
/// value, the average CPU time per run, and the number of runs. The injected
/// clock exists so the coarse-clock behaviour can be tested without Windows.
#[doc(hidden)]
pub fn measure_with_clock<T>(
    label: &str,
    step: Duration,
    mut now: impl FnMut() -> Duration,
    mut measure: impl FnMut() -> T,
) -> (T, Duration, usize) {
    let target = step.saturating_mul(MIN_CLOCK_STEPS);
    let wall_started = Instant::now();
    let cpu_started = now();
    let mut last = measure();
    let mut runs = 1usize;
    loop {
        let cpu_elapsed = now().saturating_sub(cpu_started);
        let wall = wall_started.elapsed();
        assert!(
            wall < WAIT_TIMEOUT && cpu_elapsed < WAIT_TIMEOUT,
            "{label} exceeded the {WAIT_TIMEOUT:?} hang guard: wall {wall:?}, cpu {cpu_elapsed:?}"
        );
        if cpu_elapsed >= target {
            let divisor = u32::try_from(runs).expect("measurement runs fit in u32");
            return (last, cpu_elapsed / divisor, runs);
        }
        last = measure();
        runs += 1;
    }
}

/// Measures one state-changing operation without repeating it. On a coarse
/// clock a short reading is only a lower bound; callers that need an honest
/// short measurement must combine independent operations until the total
/// spans at least [`min_cpu_span`] and divide by their count.
pub fn cpu_duration_once<T>(label: &str, measure: impl FnOnce() -> T) -> (T, Duration) {
    let wall_started = Instant::now();
    let cpu_started = thread_cpu_time();
    let value = measure();
    let cpu_elapsed = thread_cpu_time().saturating_sub(cpu_started);
    let wall = wall_started.elapsed();
    assert!(
        wall < WAIT_TIMEOUT && cpu_elapsed < WAIT_TIMEOUT,
        "{label} exceeded the {WAIT_TIMEOUT:?} hang guard: wall {wall:?}, cpu {cpu_elapsed:?}"
    );
    (value, cpu_elapsed)
}

/// Runs a repeatable operation until its CPU time spans enough clock steps,
/// returning its last value and its average CPU time per run.
pub fn cpu_duration<T>(label: &str, measure: impl FnMut() -> T) -> (T, Duration) {
    let (value, average, _runs) = measure_with_clock(label, clock_step(), thread_cpu_time, measure);
    (value, average)
}

/// Runs `measure` `runs` times and returns the least average thread CPU time
/// it took. CPU time does not grow when the computer is busy with other work,
/// and short work is repeated until it spans enough clock steps. The wall
/// clock is only a hang guard.
pub fn best_cpu_duration(runs: usize, label: &str, mut measure: impl FnMut()) -> Duration {
    assert!(runs > 0, "best_cpu_duration needs at least one run");
    let step = clock_step();
    let mut best = Duration::MAX;
    for _ in 0..runs {
        let ((), average, _repeats) =
            measure_with_clock(label, step, thread_cpu_time, &mut measure);
        if average < best {
            best = average;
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

/// Windows refuses to read a file while another handle has part of it locked,
/// which the index does for a moment while it writes. Such a read is tried
/// again for up to ten seconds, and still fails when the lock stays.
pub fn read_file(path: &Path) -> Vec<u8> {
    let started = std::time::Instant::now();
    loop {
        match fs::read(path) {
            Err(error)
                if cfg!(windows)
                    && matches!(error.raw_os_error(), Some(32 | 33))
                    && started.elapsed() < Duration::from_secs(10) =>
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            result => return result.expect("file should be readable"),
        }
    }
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

/// Removes a folder link or junction. On Windows a folder symlink or junction
/// is refused by `remove_file`, so try both ways.
pub fn remove_dir_link(path: &Path) {
    if fs::symlink_metadata(path).is_ok() {
        let _ = fs::remove_file(path);
        let _ = fs::remove_dir(path);
    }
    assert!(
        fs::symlink_metadata(path).is_err(),
        "folder link should be gone: {}",
        path.display()
    );
}

/// Holds a file so Ligpit cannot read it: no read permission on Unix, or an
/// open handle with no sharing on Windows. Dropping it restores access.
pub struct UnreadableFile {
    #[cfg(unix)]
    path: PathBuf,
    #[cfg(unix)]
    permissions: fs::Permissions,
    #[cfg(windows)]
    _open: fs::File,
}

#[cfg(unix)]
pub fn hold_unreadable(path: &Path) -> UnreadableFile {
    use std::os::unix::fs::PermissionsExt;
    let permissions = fs::metadata(path).expect("metadata").permissions();
    fs::set_permissions(path, fs::Permissions::from_mode(0o000)).expect("make unreadable");
    UnreadableFile {
        path: path.to_path_buf(),
        permissions,
    }
}

#[cfg(windows)]
pub fn hold_unreadable(path: &Path) -> UnreadableFile {
    use std::os::windows::fs::OpenOptionsExt;
    let open = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(path)
        .expect("open with no sharing");
    UnreadableFile { _open: open }
}

impl Drop for UnreadableFile {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            let _ = fs::set_permissions(&self.path, self.permissions.clone());
        }
    }
}

/// Rewrites a file with different bytes of the same length and puts back the
/// old modified time, like sync tools and restores can.
pub fn rewrite_same_size_and_time(path: &Path, bytes: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let before = fs::metadata(path).expect("metadata before change");
    let modified = before.modified().expect("modified time");
    let mut changed = bytes.to_vec();
    changed[0] ^= 0xff;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open for rewrite");
    file.write_all(&changed).expect("rewrite");
    file.set_modified(modified).expect("restore modified time");
    file.sync_all().expect("sync");
    changed
}

/// Holds a folder so it cannot be listed: no permission on Unix. Windows has
/// no simple portable folder deny here, so tests using it are Unix-only.
#[cfg(unix)]
pub struct UnreadableDir {
    path: PathBuf,
    permissions: fs::Permissions,
}

#[cfg(unix)]
pub fn hold_unreadable_dir(path: &Path) -> UnreadableDir {
    use std::os::unix::fs::PermissionsExt;
    let permissions = fs::metadata(path).expect("folder metadata").permissions();
    fs::set_permissions(path, fs::Permissions::from_mode(0o000)).expect("lock folder");
    UnreadableDir {
        path: path.to_path_buf(),
        permissions,
    }
}

#[cfg(unix)]
impl Drop for UnreadableDir {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.path, self.permissions.clone());
    }
}
