//! Keeps Ligpit to one running window per user account.
//!
//! On Windows the Tauri single-instance plugin owns a session-local mutex and
//! forwards the second start to the first process. On macOS Launch Services
//! already sends a reopen event for the normal way of opening the app, and a
//! small per-user Unix socket covers starting the binary directly. The socket
//! name includes the user id so two logged-in accounts never see each other's
//! instance.

#[cfg(any(target_os = "macos", test))]
use std::path::PathBuf;
use tauri::{AppHandle, Emitter, Manager, Runtime};

/// Shows the main window of the running app and brings it to the front.
pub(crate) fn show_main_window<R: Runtime>(app: &AppHandle<R>) {
    #[cfg(target_os = "macos")]
    {
        let _ = app.show();
    }
    if let Some(window) = app.get_webview_window("main") {
        bring_to_front(&window);
    }
    if let Some(visibility) = app.try_state::<crate::login_start::WindowVisibility>() {
        visibility.set_shown(true);
    }
    let _ = app.emit(crate::login_start::WINDOW_VISIBILITY_EVENT, true);
}

/// Restores a hidden or minimised window and gives it the keyboard.
pub(crate) fn bring_to_front<W: FocusableWindow>(window: &W) {
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
}

pub(crate) trait FocusableWindow {
    fn unminimize(&self) -> tauri::Result<()>;
    fn show(&self) -> tauri::Result<()>;
    fn set_focus(&self) -> tauri::Result<()>;
}

impl<R: Runtime> FocusableWindow for tauri::WebviewWindow<R> {
    fn unminimize(&self) -> tauri::Result<()> {
        tauri::WebviewWindow::unminimize(self)
    }

    fn show(&self) -> tauri::Result<()> {
        tauri::WebviewWindow::show(self)
    }

    fn set_focus(&self) -> tauri::Result<()> {
        tauri::WebviewWindow::set_focus(self)
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn socket_path_for(user: u32) -> PathBuf {
    std::env::temp_dir().join(format!("ligpit-{user}-si.sock"))
}

#[cfg(target_os = "macos")]
const MAX_SOCKET_PATH_BYTES: usize = 103;

#[cfg(target_os = "macos")]
fn socket_path_fits(path: &std::path::Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes().len() <= MAX_SOCKET_PATH_BYTES
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SocketKind {
    Missing,
    Trusted,
    Odd,
}

#[cfg(target_os = "macos")]
fn inspect_socket(path: &std::path::Path, user: u32) -> SocketKind {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => SocketKind::Missing,
        Err(_) => SocketKind::Odd,
        Ok(meta) => {
            if meta.file_type().is_socket() && meta.uid() == user {
                SocketKind::Trusted
            } else {
                SocketKind::Odd
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn current_user() -> u32 {
    unsafe extern "C" {
        fn getuid() -> u32;
    }
    unsafe { getuid() }
}

#[cfg(target_os = "macos")]
fn listen_on_socket<R: Runtime>(app: &tauri::AppHandle<R>, socket: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;

    let Ok(listener) = UnixListener::bind(socket) else {
        return false;
    };
    if std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600)).is_err() {
        let _ = std::fs::remove_file(socket);
        return false;
    }
    let handle = app.app_handle().clone();
    let _ = std::thread::Builder::new()
        .name("ligpit-single-instance".to_string())
        .spawn(move || {
            for stream in listener.incoming() {
                if stream.is_ok() {
                    show_main_window(&handle);
                }
            }
        });
    true
}

#[cfg(target_os = "macos")]
struct SocketLock(std::path::PathBuf);

#[cfg(target_os = "macos")]
impl Drop for SocketLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(target_os = "macos")]
fn leave_second_start(lock: SocketLock, cleanup: impl FnOnce(), exit: impl FnOnce()) {
    cleanup();
    drop(lock);
    exit();
}

#[cfg(target_os = "macos")]
fn acquire_socket_lock(socket: &std::path::Path) -> Option<SocketLock> {
    use std::io::Write;
    use std::time::{Duration, Instant};

    let lock_path = socket.with_extension("lock");
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(mut file) => {
                let _ = write!(file, "{}", std::process::id());
                return Some(SocketLock(lock_path));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let stale = std::fs::read_to_string(&lock_path)
                    .ok()
                    .and_then(|pid| pid.trim().parse::<u32>().ok())
                    .is_some_and(|pid| !crate::fsops::process_is_alive(pid));
                if stale {
                    let _ = std::fs::remove_file(&lock_path);
                    continue;
                }
                if Instant::now() >= deadline {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => return None,
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn init<R: Runtime>() -> tauri::plugin::TauriPlugin<R> {
    use std::io::ErrorKind;
    use std::os::unix::net::UnixStream;

    tauri::plugin::Builder::new("single-instance")
        .setup(|app, _api| {
            let user = current_user();
            let socket = socket_path_for(user);
            if !socket_path_fits(&socket) {
                return Ok(());
            }
            let Some(lock) = acquire_socket_lock(&socket) else {
                return Ok(());
            };
            match inspect_socket(&socket, user) {
                SocketKind::Missing => {
                    let _ = listen_on_socket(app, &socket);
                }
                SocketKind::Trusted => match UnixStream::connect(&socket) {
                    Ok(_) => leave_second_start(
                        lock,
                        || app.cleanup_before_exit(),
                        || std::process::exit(0),
                    ),
                    Err(error) if error.kind() == ErrorKind::ConnectionRefused => {
                        if std::fs::remove_file(&socket).is_ok() {
                            let _ = listen_on_socket(app, &socket);
                        }
                    }
                    Err(_) => {}
                },
                SocketKind::Odd => {}
            }
            Ok(())
        })
        .build()
}

/// The single-instance plugin for this platform.
pub(crate) fn plugin<R: Runtime>() -> tauri::plugin::TauriPlugin<R> {
    #[cfg(target_os = "macos")]
    {
        init()
    }
    #[cfg(target_os = "windows")]
    {
        tauri_plugin_single_instance::init(|app, _args, _cwd| show_main_window(app))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        tauri::plugin::Builder::new("single-instance").build()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct FakeWindow(RefCell<(bool, bool, bool)>);

    impl FocusableWindow for FakeWindow {
        fn unminimize(&self) -> tauri::Result<()> {
            self.0.borrow_mut().1 = false;
            Ok(())
        }

        fn show(&self) -> tauri::Result<()> {
            self.0.borrow_mut().0 = true;
            Ok(())
        }

        fn set_focus(&self) -> tauri::Result<()> {
            self.0.borrow_mut().2 = true;
            Ok(())
        }
    }

    #[test]
    fn brings_a_hidden_and_minimized_window_back_to_the_front() {
        let window = FakeWindow(RefCell::new((false, true, false)));
        bring_to_front(&window);
        assert_eq!(*window.0.borrow(), (true, false, true));
    }

    #[test]
    fn each_user_account_has_its_own_socket() {
        let first = socket_path_for(501);
        let second = socket_path_for(502);
        assert_ne!(first, second);
        assert!(first.starts_with(std::env::temp_dir()));
        assert!(second.starts_with(std::env::temp_dir()));
        assert!(first.to_string_lossy().contains("501"));
        assert!(second.to_string_lossy().contains("502"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn socket_path_must_fit_the_unix_socket_limit() {
        assert!(socket_path_fits(&std::env::temp_dir().join("short.sock")));
        let long = std::env::temp_dir().join("x".repeat(MAX_SOCKET_PATH_BYTES + 1));
        assert!(!socket_path_fits(&long));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn socket_lock_holds_other_starts_then_releases() {
        let dir = tempfile::tempdir().expect("temp dir");
        let socket = dir.path().join("si.sock");
        let lock = acquire_socket_lock(&socket).expect("first lock");
        let waiter = socket.clone();
        let handle = std::thread::spawn(move || acquire_socket_lock(&waiter).is_some());
        drop(lock);
        assert!(handle.join().expect("lock waiter"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn second_start_releases_the_socket_lock_before_exit() {
        let dir = tempfile::tempdir().expect("temp dir");
        let socket = dir.path().join("si.sock");
        let lock = acquire_socket_lock(&socket).expect("first lock");
        let lock_path = socket.with_extension("lock");
        assert!(lock_path.is_file());
        let released_before_exit = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = std::sync::Arc::clone(&released_before_exit);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            leave_second_start(
                lock,
                || assert!(lock_path.is_file(), "cleanup runs while the lock is held"),
                || {
                    seen.store(!lock_path.exists(), std::sync::atomic::Ordering::SeqCst);
                    panic!("stopped before the real process exit");
                },
            );
        }));
        assert!(outcome.is_err());
        assert!(
            released_before_exit.load(std::sync::atomic::Ordering::SeqCst),
            "the socket lock is removed before the process leaves"
        );
        assert!(!lock_path.exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn only_a_socket_owned_by_this_user_is_trusted() {
        use std::os::unix::net::UnixListener;
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("si.sock");
        let user = current_user();
        assert_eq!(inspect_socket(&path, user), SocketKind::Missing);
        std::fs::write(&path, b"not a socket").expect("file");
        assert_eq!(inspect_socket(&path, user), SocketKind::Odd);
        std::fs::remove_file(&path).expect("remove");
        let _listener = UnixListener::bind(&path).expect("bind");
        assert_eq!(inspect_socket(&path, user), SocketKind::Trusted);
        assert_eq!(inspect_socket(&path, user.wrapping_add(1)), SocketKind::Odd);
    }
}
