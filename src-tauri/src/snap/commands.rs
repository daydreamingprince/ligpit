//! Commands for starting, checking and stopping Phone Snap.

use crate::commands::{AppState, CommandError};
use crate::snap::addresses::{choose_address, AddressFinder, SystemAddressFinder};
use crate::snap::protocol::SESSION_TTL;
use crate::snap::server::{self, RunningServer, ServerConfig};
use crate::snap::session::{Session, SnapReport};
use crate::snap::{PhotoImporter, SessionOptions, SnapError, SnapState, UploadedSnap};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapSession {
    pub url: String,
    pub qr_svg: String,
    pub lan_address: String,
    pub addresses: Vec<String>,
    pub port: u16,
    pub expires_at: u64,
}

impl fmt::Debug for SnapSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SnapSession")
            .field("url", &"<redacted>")
            .field("qr_svg", &"<redacted>")
            .field("lan_address", &self.lan_address)
            .field("addresses", &self.addresses)
            .field("port", &self.port)
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

pub(crate) struct SnapRuntime {
    server: RunningServer,
    session: Arc<Mutex<Session>>,
}

/// How long quitting waits for a photo import already started by Phone Snap.
const EXIT_STOP_LIMIT: Duration = Duration::from_secs(3);

impl SnapRuntime {
    fn stop(self) {
        self.stop_until(None);
    }

    fn stop_within(self, limit: Duration) {
        self.stop_until(Some(Instant::now() + limit));
    }

    fn stop_until(self, deadline: Option<Instant>) {
        {
            let mut guard = self
                .session
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.stop();
            let done = guard.pending_condvar();
            while guard.has_pending_uploads() {
                let Some(deadline) = deadline else {
                    guard = done
                        .wait(guard)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    continue;
                };
                let now = Instant::now();
                if now >= deadline {
                    guard.abandon_pending();
                    break;
                }
                let (next, _) = done
                    .wait_timeout(guard, deadline - now)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard = next;
                if guard.has_pending_uploads() && Instant::now() >= deadline {
                    guard.abandon_pending();
                    break;
                }
            }
        }
        drop(self.server);
    }

    fn uploads(&self) -> u32 {
        self.session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .completed_photos() as u32
    }

    fn active(&self) -> bool {
        self.session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_active()
    }

    fn paired(&self) -> bool {
        self.session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_paired()
    }
}

fn no_network_error() -> CommandError {
    CommandError::new(
        "noNetwork",
        "Ligpit can't find a home network. Connect to Wi-Fi and try again, or send the photo with AirDrop, a USB cable or Nearby Share.",
    )
}

pub fn clear_snap_temp(temp_dir: &Path) {
    let Ok(meta) = std::fs::symlink_metadata(temp_dir) else {
        return;
    };
    if !meta.file_type().is_dir() || meta.file_type().is_symlink() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(temp_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if kind.file_type().is_dir() && !kind.file_type().is_symlink() {
            let _ = std::fs::remove_dir_all(&path);
        } else {
            let _ = std::fs::remove_file(&path);
        }
    }
}

fn qr_svg_for(url: &str) -> Result<String, CommandError> {
    let code = qrcode::QrCode::with_error_correction_level(url.as_bytes(), qrcode::EcLevel::M)
        .map_err(|_| CommandError::new("qrFailed", "The pairing code couldn't be drawn."))?;
    let colors = code.to_colors();
    let width = code.width();
    let mut path = String::new();
    for (index, color) in colors.iter().enumerate() {
        if *color == qrcode::types::Color::Dark {
            let x = index % width;
            let y = index / width;
            path.push_str(&format!("M{x} {y}h1v1h-1z"));
        }
    }
    Ok(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {width} {width}\" shape-rendering=\"crispEdges\" role=\"img\" aria-label=\"QR code to open Phone Snap\"><rect width=\"{width}\" height=\"{width}\" fill=\"#ffffff\"/><path d=\"{path}\" fill=\"#000000\"/></svg>"
    ))
}

impl AppState {
    pub fn snap_status(&self) -> SnapState {
        let ended = {
            let mut slot = self
                .snap
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(runtime) = slot.as_ref().filter(|runtime| runtime.active()) {
                return SnapState {
                    uploads: runtime.uploads(),
                    active: true,
                    paired: runtime.paired(),
                };
            }
            slot.take()
        };
        if let Some(runtime) = ended {
            runtime.stop();
        }
        SnapState {
            uploads: 0,
            active: false,
            paired: false,
        }
    }

    /// What the window shows. With no session it reads as ended.
    pub fn snap_report(&self) -> SnapReport {
        let session = self
            .snap
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .map(|runtime| runtime.session.clone());
        match session {
            Some(session) => session
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .report(),
            None => SnapReport {
                active: false,
                paired: false,
                receiving: None,
                refused: None,
                names: Vec::new(),
            },
        }
    }

    fn take_snap_for_stop(&self) -> Option<SnapRuntime> {
        let mut slot = self
            .snap
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.snap_epoch.fetch_add(1, Ordering::SeqCst);
        slot.take()
    }

    pub fn snap_stop(&self) {
        let runtime = self.take_snap_for_stop();
        if let Some(runtime) = runtime {
            runtime.stop();
        }
    }

    pub(crate) fn snap_stop_for_exit(&self) {
        let runtime = self.take_snap_for_stop();
        if let Some(runtime) = runtime {
            runtime.stop_within(EXIT_STOP_LIMIT);
        }
    }

    /// Starts a session on one chosen private address (or the first address
    /// the finder reports), serving and importing through the given importer.
    pub async fn snap_start_core(
        &self,
        finder: &dyn AddressFinder,
        importer: Arc<dyn PhotoImporter>,
        chosen: Option<Ipv4Addr>,
    ) -> Result<SnapSession, CommandError> {
        let epoch = {
            let _slot = self
                .snap
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            self.snap_epoch.load(Ordering::SeqCst)
        };
        let vault = self.session()?;
        let found: Vec<Ipv4Addr> = finder
            .lan_ipv4()
            .into_iter()
            .filter(|ip| server::is_private_bind_address(*ip))
            .collect();
        let ip = match chosen {
            Some(ip) => {
                if !server::is_private_bind_address(ip) {
                    return Err(CommandError::new(
                        "badAddress",
                        "Phone Snap needs a private network address.",
                    ));
                }
                ip
            }
            None => choose_address(finder).ok_or_else(no_network_error)?,
        };

        let inbox_dir = vault.root.join("Inbox");
        crate::fsops::ensure_dir(&inbox_dir)
            .map_err(|_| CommandError::new("snapFailed", "Phone Snap couldn't start."))?;
        let temp_dir = self.app_data_dir.join("snap-tmp");
        crate::fsops::ensure_dir(&temp_dir)
            .map_err(|_| CommandError::new("snapFailed", "Phone Snap couldn't start."))?;
        let _ = crate::fsops::set_private_dir_permissions(&temp_dir);

        let mut options = SessionOptions::new(inbox_dir, temp_dir);
        options.importer = Some(importer);
        let session = Session::with_options(options)
            .map_err(|_| CommandError::new("snapFailed", "Phone Snap couldn't start."))?;
        let session = Arc::new(Mutex::new(session));
        let running = server::bind(session.clone(), ip, ServerConfig::default())
            .await
            .map_err(|_| CommandError::new("snapFailed", "Phone Snap couldn't start."))?;
        let port = running.port();
        let url = session
            .lock()
            .map(|guard| guard.pairing_url(IpAddr::V4(ip), port))
            .map_err(|_| CommandError::new("snapFailed", "Phone Snap couldn't start."))?;
        let qr_svg = qr_svg_for(&url)?;
        let mut addresses: Vec<String> = found.iter().map(|address| address.to_string()).collect();
        if !addresses.iter().any(|existing| existing == &ip.to_string()) {
            addresses.insert(0, ip.to_string());
        }
        let expires_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0)
            + SESSION_TTL.as_secs();
        let info = SnapSession {
            url,
            qr_svg,
            lan_address: ip.to_string(),
            addresses,
            port,
            expires_at,
        };
        let runtime = SnapRuntime {
            server: running,
            session,
        };
        let old = {
            let _lifecycle = self.lock_lifecycle();
            let current = self.session()?;
            if !Arc::ptr_eq(&vault, &current) {
                return Err(CommandError::new(
                    "snapFailed",
                    "Phone Snap couldn't start.",
                ));
            }
            let mut slot = self
                .snap
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if self.snap_epoch.load(Ordering::SeqCst) != epoch {
                return Err(CommandError::new(
                    "snapFailed",
                    "Phone Snap couldn't start.",
                ));
            }
            slot.replace(runtime)
        };
        if let Some(old) = old {
            let _ = tokio::task::spawn_blocking(move || old.stop()).await;
        }
        Ok(info)
    }
}

struct AppImporter {
    app: tauri::AppHandle,
}

impl PhotoImporter for AppImporter {
    fn import(&self, source: &Path) -> Result<UploadedSnap, SnapError> {
        use tauri::Manager;
        let state = self.app.state::<Arc<AppState>>();
        let mut results = state
            .import_paths(vec![source.to_path_buf()])
            .map_err(|_| SnapError::ImportFailed)?;
        let result = results.pop().ok_or(SnapError::ImportFailed)?;
        match result.status {
            crate::intake::ImportStatus::Imported
            | crate::intake::ImportStatus::Duplicate
            | crate::intake::ImportStatus::AlreadyInVault => {
                let filename = result
                    .path
                    .as_deref()
                    .and_then(|path| Path::new(path).file_name())
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| result.source_name.clone());
                let bytes = result
                    .bytes
                    .or_else(|| std::fs::metadata(source).ok().map(|meta| meta.len()))
                    .unwrap_or(0);
                Ok(UploadedSnap {
                    filename,
                    bytes,
                    reply: Vec::new(),
                })
            }
            crate::intake::ImportStatus::NotAdded => Err(SnapError::ImportFailed),
        }
    }
}

/// Starts Phone Snap on the first private home-network address found.
#[tauri::command]
pub async fn snap_start(
    app: tauri::AppHandle,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<SnapSession, CommandError> {
    let importer = Arc::new(AppImporter { app });
    state
        .snap_start_core(&SystemAddressFinder, importer, None)
        .await
}

/// Starts Phone Snap on one chosen private address.
#[tauri::command]
pub async fn snap_start_on(
    app: tauri::AppHandle,
    state: tauri::State<'_, Arc<AppState>>,
    address: String,
) -> Result<SnapSession, CommandError> {
    let ip: Ipv4Addr = address.trim().parse().map_err(|_| {
        CommandError::new("badAddress", "Phone Snap needs a private network address.")
    })?;
    let importer = Arc::new(AppImporter { app });
    state
        .snap_start_core(&SystemAddressFinder, importer, Some(ip))
        .await
}

#[tauri::command]
pub fn snap_status(state: tauri::State<'_, Arc<AppState>>) -> SnapState {
    state.snap_status()
}

// Both wait for a photo being added, so neither runs on the window's thread.
#[tauri::command]
pub async fn snap_report(
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<SnapReport, CommandError> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || state.snap_report())
        .await
        .map_err(|_| CommandError::internal())
}

#[tauri::command]
pub async fn snap_stop(state: tauri::State<'_, Arc<AppState>>) -> Result<(), CommandError> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || state.snap_stop())
        .await
        .map_err(|_| CommandError::internal())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snap::addresses::AddressFinder;
    use std::time::Duration;

    struct LoopbackFinder;

    impl AddressFinder for LoopbackFinder {
        fn lan_ipv4(&self) -> Vec<Ipv4Addr> {
            vec![Ipv4Addr::LOCALHOST]
        }
    }

    #[test]
    fn stop_cancels_a_start_that_has_not_installed_its_session() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let dir = tempfile::tempdir().unwrap();
            let vault = dir.path().join("Vault");
            let app_data = dir.path().join("app-data");
            std::fs::create_dir_all(&app_data).unwrap();
            crate::vault::create_vault(&vault).unwrap();
            let state = Arc::new(AppState::new(
                &app_data,
                Arc::new(crate::ocr::UnavailableEngine),
            ));
            state.vault_use_existing(&vault).unwrap();
            let importer = Arc::new(crate::snap::InboxImporter {
                inbox_dir: vault.join("Inbox"),
            });
            struct SignalingFinder(std::sync::Arc<std::sync::atomic::AtomicBool>);
            impl AddressFinder for SignalingFinder {
                fn lan_ipv4(&self) -> Vec<Ipv4Addr> {
                    self.0.store(true, std::sync::atomic::Ordering::SeqCst);
                    vec![Ipv4Addr::LOCALHOST]
                }
            }
            let seen = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let finder = SignalingFinder(std::sync::Arc::clone(&seen));
            let (locked_tx, locked_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
            let holder = {
                let state = Arc::clone(&state);
                std::thread::spawn(move || {
                    let _lifecycle = state.lock_lifecycle();
                    locked_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                })
            };
            locked_rx.recv().unwrap();
            let starting = {
                let state = Arc::clone(&state);
                tokio::spawn(async move {
                    state
                        .snap_start_core(&finder, importer, Some(Ipv4Addr::LOCALHOST))
                        .await
                })
            };
            let wait = Instant::now();
            while !seen.load(std::sync::atomic::Ordering::SeqCst) {
                assert!(wait.elapsed() < Duration::from_secs(2), "start never began");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert!(!starting.is_finished(), "start waits to install");
            state.snap_stop();
            release_tx.send(()).unwrap();
            holder.join().unwrap();
            let result = tokio::time::timeout(Duration::from_secs(5), starting)
                .await
                .expect("start finishes")
                .unwrap();
            assert!(
                result.is_err(),
                "a stop after start began cancels the install"
            );
            assert!(!state.snap_status().active);
        });
    }

    #[test]
    fn start_waits_for_the_vault_lifecycle_before_installing_a_session() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let dir = tempfile::tempdir().unwrap();
            let vault = dir.path().join("Vault");
            let app_data = dir.path().join("app-data");
            std::fs::create_dir_all(&app_data).unwrap();
            crate::vault::create_vault(&vault).unwrap();
            let state = Arc::new(AppState::new(
                &app_data,
                Arc::new(crate::ocr::UnavailableEngine),
            ));
            state.vault_use_existing(&vault).unwrap();
            let importer = Arc::new(crate::snap::InboxImporter {
                inbox_dir: vault.join("Inbox"),
            });
            let (locked_tx, locked_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
            let holder = {
                let state = Arc::clone(&state);
                std::thread::spawn(move || {
                    let _lifecycle = state.lock_lifecycle();
                    locked_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                })
            };
            locked_rx.recv().unwrap();
            let starting = {
                let state = Arc::clone(&state);
                tokio::spawn(async move {
                    state
                        .snap_start_core(&LoopbackFinder, importer, Some(Ipv4Addr::LOCALHOST))
                        .await
                })
            };
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert!(
                !starting.is_finished(),
                "start waits for the vault lifecycle before installing its session"
            );
            assert!(!state.snap_status().active);
            release_tx.send(()).unwrap();
            holder.join().unwrap();
            let result = tokio::time::timeout(Duration::from_secs(5), starting)
                .await
                .expect("start finishes")
                .unwrap();
            assert!(
                result.is_ok(),
                "start succeeds once the lifecycle lock opens"
            );
            assert!(state.snap_status().active);
            state.snap_stop();
        });
    }
}
