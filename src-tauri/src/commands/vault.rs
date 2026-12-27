//! Vault selection, startup status and app settings commands.

use super::{AppState, CommandError, VaultSession};
use crate::db::{self, Db};
use crate::fsops::{self, EntryKind};
use crate::paths;
use crate::settings;
use crate::sync::{self, SyncKind};
use crate::vault::{self as vault_mod, VaultIssue};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::State;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VaultState {
    NoVault,
    Ready,
    Missing,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultStatus {
    pub state: VaultState,
    pub vault: Option<String>,
    pub sync_kind: Option<SyncKind>,
    pub code: Option<String>,
    pub message: Option<String>,
    /// Startup findings the window may show as a recovery notice.
    pub recovery: Vec<VaultIssue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultChoice {
    pub vault: String,
    pub sync_kind: Option<SyncKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    pub vault_path: Option<String>,
    pub mute: bool,
    pub text_size: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultInspect {
    pub path: String,
    pub exists: bool,
    pub writable: bool,
    pub has_files: bool,
    pub is_vault: bool,
    pub sync_kind: Option<SyncKind>,
}

fn index_sidecar(path: &Path, suffix: &str) -> PathBuf {
    PathBuf::from(format!("{}{suffix}", path.display()))
}

fn move_index_sidecars(from: &Path, to: &Path) {
    for suffix in ["-wal", "-shm"] {
        let source = index_sidecar(from, suffix);
        if fs::symlink_metadata(&source).is_ok() {
            let target = index_sidecar(to, suffix);
            let _ = fs::rename(&source, &target);
        }
    }
}

fn remove_index_files(path: &Path) {
    let _ = fs::remove_file(path);
    for suffix in ["-wal", "-shm"] {
        let sidecar = index_sidecar(path, suffix);
        if fs::symlink_metadata(&sidecar).is_ok() {
            let _ = fs::remove_file(sidecar);
        }
    }
}

fn move_index_files(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::rename(from, to)?;
    move_index_sidecars(from, to);
    Ok(())
}

fn restore_settings(app_data_dir: &Path, previous: &settings::Settings) {
    let _ = settings::update_settings_or_repair(app_data_dir, |current| {
        current.vault_path = previous.vault_path.clone();
    });
}

/// Removes only leftover staged or previous index files from an interrupted
/// Vault switch. Other files in app data are never touched.
pub(crate) fn cleanup_stale_switch_indexes(app_data_dir: &Path) {
    let Ok(entries) = fs::read_dir(app_data_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !(name.starts_with("index.sqlite3.stage-")
            || name.starts_with("index.sqlite3.previous-"))
        {
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(entry.path()) {
            if meta.is_file() {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

/// The second tries put aside while another folder is opened. A switch that
/// fails early leaves the old session in place, so they start again there.
struct ParkedRetry {
    session: Option<Arc<VaultSession>>,
    targets: Vec<vault_mod::RetryTarget>,
}

impl ParkedRetry {
    fn stop(session: Option<Arc<VaultSession>>) -> Self {
        let targets = session
            .as_ref()
            .map(|session| session.stop_scan_retry())
            .unwrap_or_default();
        Self { session, targets }
    }

    /// The old session is about to close: its tries move on with the caller.
    fn take(&mut self) -> Vec<vault_mod::RetryTarget> {
        self.session = None;
        std::mem::take(&mut self.targets)
    }
}

impl Drop for ParkedRetry {
    fn drop(&mut self) {
        if let Some(session) = self.session.take() {
            session.request_scan_retry(std::mem::take(&mut self.targets));
        }
    }
}

struct ProbeGuard {
    path: PathBuf,
}

impl Drop for ProbeGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn nearest_existing_entry(path: &Path) -> Option<(PathBuf, EntryKind)> {
    let mut current = Some(path);
    while let Some(candidate) = current {
        match fsops::entry_kind_no_follow(candidate) {
            Ok(Some(kind)) => return Some((candidate.to_path_buf(), kind)),
            Ok(None) => {}
            Err(_) => return None,
        }
        current = candidate.parent();
    }
    None
}

fn probe_writable(dir: &Path) -> bool {
    for _ in 0..32 {
        let nonce: u64 = rand::random();
        let candidate = dir.join(format!(
            ".ligpit-inspect-{}-{nonce:016x}",
            std::process::id()
        ));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        match options.open(&candidate) {
            Ok(file) => {
                drop(file);
                let guard = ProbeGuard {
                    path: candidate.clone(),
                };
                let _ = fs::remove_file(&guard.path);
                return true;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return false,
        }
    }
    false
}

fn is_ligpit_root_folder(name: &str) -> bool {
    name.eq_ignore_ascii_case("Inbox")
        || paths::shelves()
            .into_iter()
            .any(|shelf| name.eq_ignore_ascii_case(shelf.folder_name()))
}

fn folder_has_files(path: &Path) -> bool {
    let Ok(entries) = fs::read_dir(path) else {
        return false;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            return true;
        };
        if vault_mod::is_ignored_name(name) {
            continue;
        }
        if is_ligpit_root_folder(name)
            && entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false)
        {
            continue;
        }
        return true;
    }
    false
}

impl AppState {
    /// Looks at a folder before choosing it. Existing files and settings are
    /// left alone; to check writable it creates one hidden temporary file and
    /// removes it at once.
    pub fn vault_inspect(&self, path: impl AsRef<Path>) -> Result<VaultInspect, CommandError> {
        let path = path.as_ref();
        let text = path.to_string_lossy();
        if text.trim().is_empty() || !path.is_absolute() || text.contains('\0') {
            return Err(CommandError::new(
                "invalidPath",
                "Choose a folder for your Vault.",
            ));
        }
        let path_text = text.into_owned();
        let exists = matches!(fsops::entry_kind_no_follow(path), Ok(Some(EntryKind::Dir)));
        let nearest = nearest_existing_entry(path);
        let writable = if exists {
            probe_writable(path)
        } else {
            match nearest.as_ref() {
                Some((nearest_path, EntryKind::Dir)) => probe_writable(nearest_path),
                _ => false,
            }
        };
        let has_files = if exists {
            folder_has_files(path)
        } else {
            false
        };
        let is_vault = exists
            && matches!(
                fsops::entry_kind_no_follow(&path.join(".ligpit")),
                Ok(Some(EntryKind::Dir))
            );
        let sync_base = if exists {
            Some(path.to_path_buf())
        } else {
            nearest.as_ref().and_then(|(nearest_path, kind)| {
                if matches!(kind, EntryKind::Dir) {
                    Some(nearest_path.clone())
                } else {
                    nearest_path.parent().map(Path::to_path_buf)
                }
            })
        };
        let sync_kind = sync_base.as_deref().and_then(sync::detect_synced_root);
        Ok(VaultInspect {
            path: path_text,
            exists,
            writable,
            has_files,
            is_vault,
            sync_kind,
        })
    }

    pub fn vault_choose(&self, path: impl AsRef<Path>) -> Result<VaultChoice, CommandError> {
        self.activate_vault(path.as_ref(), false)
    }

    pub fn vault_use_existing(&self, path: impl AsRef<Path>) -> Result<VaultChoice, CommandError> {
        self.activate_vault(path.as_ref(), true)
    }

    fn read_settings_for_update(&self) -> Result<settings::Settings, CommandError> {
        match settings::read_settings(&self.app_data_dir) {
            Ok(current) => Ok(current),
            Err(settings::SettingsError::Corrupt { .. })
            | Err(settings::SettingsError::TooLarge { .. })
            | Err(settings::SettingsError::Link { .. })
            | Err(settings::SettingsError::NotFile { .. }) => {
                settings::keep_aside_broken_settings(&self.app_data_dir).map_err(|_| {
                    CommandError::new("settingsUnreadable", super::SETTINGS_UNREADABLE_MESSAGE)
                })?;
                Ok(settings::Settings::default())
            }
            Err(_) => Err(CommandError::new(
                "settingsUnreadable",
                super::SETTINGS_UNREADABLE_MESSAGE,
            )),
        }
    }

    fn reopen_previous_session(
        &self,
        live_index: &Path,
        backup_index: &Path,
        restore_backup: bool,
        previous_settings: &settings::Settings,
        waiting: Vec<vault_mod::RetryTarget>,
    ) {
        if restore_backup {
            remove_index_files(live_index);
            let _ = move_index_files(backup_index, live_index);
        }
        restore_settings(&self.app_data_dir, previous_settings);
        if let Some(previous_root) = previous_settings.vault_path.clone() {
            let mut restored = false;
            if live_index.is_file() {
                if let Ok(db) = Db::open_at(live_index) {
                    if let Ok((session, status)) =
                        self.attach_session(previous_root.clone(), Arc::new(db))
                    {
                        // The index is taken as it was, so nothing is scanned
                        // again: what was waiting has to be asked for.
                        session.request_scan_retry(waiting);
                        let session_created_year_dirs =
                            vault_mod::read_created_year_dirs(&session.root);
                        let mut inner = self
                            .inner
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        inner.session = Some(Arc::new(session));
                        inner.status = status;
                        inner.session_created_year_dirs = session_created_year_dirs;
                        restored = true;
                    }
                }
            }
            if !restored {
                if let Ok((session, status)) = self.open_session(previous_root, true) {
                    let session_created_year_dirs =
                        vault_mod::read_created_year_dirs(&session.root);
                    let mut inner = self
                        .inner
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    inner.session = Some(Arc::new(session));
                    inner.status = status;
                    inner.session_created_year_dirs = session_created_year_dirs;
                }
            }
        } else {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            inner.session = None;
            inner.status = VaultStatus {
                state: VaultState::NoVault,
                vault: None,
                sync_kind: None,
                code: None,
                message: None,
                recovery: Vec::new(),
            };
            inner.clear_vault_history();
        }
    }

    fn activate_vault(
        &self,
        path: &Path,
        require_existing: bool,
    ) -> Result<VaultChoice, CommandError> {
        self.wait_initialized();
        let _maintenance = self.lock_lifecycle();
        self.snap_stop();
        let text = path.to_string_lossy();
        if text.trim().is_empty() || !path.is_absolute() || text.contains('\0') {
            return Err(CommandError::new(
                "invalidPath",
                "Choose a folder for your Vault.",
            ));
        }
        if require_existing {
            match fsops::entry_kind_no_follow(path) {
                Ok(Some(EntryKind::Dir)) => {}
                _ => {
                    return Err(CommandError::new(
                        "vaultMissing",
                        "This folder isn't there any more. Choose another folder.",
                    ))
                }
            }
        }
        self.discard_pending_pdf_saves();
        let previous_session = {
            let inner = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            inner.session.clone()
        };
        let mut parked = ParkedRetry::stop(previous_session);
        let root = path.to_path_buf();
        let layout =
            vault_mod::create_vault(&root).map_err(|_| CommandError::vault_unavailable())?;
        {
            let _storage = self.lock_storage();
            vault_mod::recover_move_journals(&layout.root);
            super::pdf_save::recover_pdf_save_journals(&layout.root);
            crate::leftovers::cleanup_vault_work_files(&layout.root);
            let _ = vault_mod::prepare_created_year_dirs(&layout.root);
        }
        let mut previous_settings = self.read_settings_for_update()?;
        if previous_settings.vault_path.is_none() {
            let inner = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let known_vault = inner
                .session
                .as_ref()
                .map(|session| session.root.clone())
                .or_else(|| inner.status.vault.as_deref().map(PathBuf::from));
            previous_settings.vault_path = known_vault;
        }
        let restore_vault_path = previous_settings.vault_path.clone();
        if super::take_fail_next_settings_write()
            || settings::update_settings_or_repair(&self.app_data_dir, |current| {
                if current.vault_path.is_none() {
                    current.vault_path = restore_vault_path;
                }
            })
            .is_err()
        {
            return Err(CommandError::new(
                "settingsWriteFailed",
                "Settings couldn't be saved. Try again.",
            ));
        }

        let nonce: u64 = rand::random();
        let stage_path = self
            .app_data_dir
            .join(format!("index.sqlite3.stage-{nonce:016x}"));
        let mut startup_recovery = Vec::new();
        let mut startup_retry_targets = Vec::new();
        let stage_result: Result<(), CommandError> = (|| {
            let staged_db = Db::open_at(&stage_path)
                .map_err(|_| CommandError::new("indexFailed", "The index couldn't be opened."))?;
            let report = vault_mod::rebuild_index(&layout.root, &staged_db)
                .map_err(|_| CommandError::new("indexFailed", "The index couldn't be rebuilt."))?;
            startup_retry_targets = report.retry_targets().to_vec();
            startup_recovery = report.recovery;
            let _ = staged_db.checkpoint_wal();
            Ok(())
        })();
        if let Err(error) = stage_result {
            remove_index_files(&stage_path);
            restore_settings(&self.app_data_dir, &previous_settings);
            return Err(error);
        }
        if settings::update_settings_or_repair(&self.app_data_dir, |current| {
            current.vault_path = Some(root.clone());
        })
        .is_err()
        {
            remove_index_files(&stage_path);
            restore_settings(&self.app_data_dir, &previous_settings);
            return Err(CommandError::new(
                "settingsWriteFailed",
                "Settings couldn't be saved. Try again.",
            ));
        }
        vault_mod::ensure_ligpit_folder_hidden(&layout.root, &self.app_data_dir);

        let waiting = parked.take();
        drop(parked);
        let old_session = {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            inner.session.take()
        };
        if let Some(old) = old_session.as_ref() {
            old.close();
        }
        drop(old_session);

        let live_index = db::index_path(&self.app_data_dir);
        let backup_path = self
            .app_data_dir
            .join(format!("index.sqlite3.previous-{nonce:016x}"));
        let had_live_index = fs::symlink_metadata(&live_index).is_ok();
        let forced_move_failure = super::take_fail_next_live_index_move();
        let mut old_index_saved = false;
        if had_live_index
            && (forced_move_failure || move_index_files(&live_index, &backup_path).is_err())
        {
            remove_index_files(&stage_path);
            self.reopen_previous_session(
                &live_index,
                &backup_path,
                false,
                &previous_settings,
                waiting,
            );
            return Err(CommandError::new(
                "indexFailed",
                "The index couldn't be replaced.",
            ));
        }
        if had_live_index {
            old_index_saved = true;
        }
        if move_index_files(&stage_path, &live_index).is_err() {
            remove_index_files(&stage_path);
            if !old_index_saved {
                remove_index_files(&live_index);
            }
            self.reopen_previous_session(
                &live_index,
                &backup_path,
                old_index_saved,
                &previous_settings,
                waiting,
            );
            return Err(CommandError::new(
                "indexFailed",
                "The index couldn't be replaced.",
            ));
        }
        let new_db = match Db::open_at(&live_index) {
            Ok(db) => Arc::new(db),
            Err(_) => {
                remove_index_files(&live_index);
                if old_index_saved {
                    let _ = move_index_files(&backup_path, &live_index);
                }
                self.reopen_previous_session(
                    &live_index,
                    &backup_path,
                    false,
                    &previous_settings,
                    waiting,
                );
                return Err(CommandError::new(
                    "indexFailed",
                    "The index couldn't be opened.",
                ));
            }
        };
        let (session, status) = match self.attach_session_full(
            root.clone(),
            new_db,
            startup_recovery,
            startup_retry_targets,
        ) {
            Ok(pair) => pair,
            Err(error) => {
                remove_index_files(&live_index);
                if old_index_saved {
                    let _ = move_index_files(&backup_path, &live_index);
                }
                self.reopen_previous_session(
                    &live_index,
                    &backup_path,
                    false,
                    &previous_settings,
                    waiting,
                );
                return Err(error);
            }
        };
        let choice = VaultChoice {
            vault: status
                .vault
                .clone()
                .unwrap_or_else(|| root.to_string_lossy().into_owned()),
            sync_kind: status.sync_kind,
        };
        {
            let session_created_year_dirs = vault_mod::read_created_year_dirs(&session.root);
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            inner.session = Some(Arc::new(session));
            inner.status = status;
            inner.clear_vault_history();
            inner.session_created_year_dirs = session_created_year_dirs;
        }
        remove_index_files(&backup_path);
        Ok(choice)
    }

    pub fn get_settings(&self) -> Result<SettingsView, CommandError> {
        let settings = settings::read_settings(&self.app_data_dir).map_err(|_| {
            CommandError::new("settingsUnreadable", super::SETTINGS_UNREADABLE_MESSAGE)
        })?;
        Ok(SettingsView {
            vault_path: settings
                .vault_path
                .map(|path| path.to_string_lossy().into_owned()),
            mute: settings.mute,
            text_size: settings.text_size.percent(),
        })
    }

    /// Unlike sound, this never repairs settings that cannot be read: the keys work on the
    /// screen that reports them, and setting them aside there would forget the folder.
    pub fn set_text_size(&self, percent: u64) -> Result<SettingsView, CommandError> {
        self.wait_initialized();
        let _maintenance = self.lock_lifecycle();
        settings::set_text_size(&self.app_data_dir, percent).map_err(|_| {
            CommandError::new(
                "settingsWriteFailed",
                "Settings couldn't be saved. Try again.",
            )
        })?;
        self.get_settings()
    }

    pub fn set_mute(&self, mute: bool) -> Result<SettingsView, CommandError> {
        self.wait_initialized();
        let _maintenance = self.lock_lifecycle();
        let known_vault = {
            let inner = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            inner
                .session
                .as_ref()
                .map(|session| session.root.clone())
                .or_else(|| inner.status.vault.as_deref().map(PathBuf::from))
        };
        let (current, _) = settings::update_settings_or_repair(&self.app_data_dir, |current| {
            if current.vault_path.is_none() {
                current.vault_path = known_vault;
            }
            current.mute = mute;
        })
        .map_err(|_| {
            CommandError::new(
                "settingsWriteFailed",
                "Settings couldn't be saved. Try again.",
            )
        })?;
        {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if inner.session.is_none()
                && inner.status.state == VaultState::Error
                && inner.status.code.as_deref() == Some("settingsUnreadable")
            {
                inner.status = VaultStatus {
                    state: VaultState::NoVault,
                    vault: None,
                    sync_kind: None,
                    code: None,
                    message: None,
                    recovery: Vec::new(),
                };
            }
        }
        Ok(SettingsView {
            vault_path: current
                .vault_path
                .map(|path| path.to_string_lossy().into_owned()),
            mute: current.mute,
            text_size: current.text_size.percent(),
        })
    }
}

fn shared(state: &State<'_, Arc<AppState>>) -> Arc<AppState> {
    Arc::clone(state.inner())
}

#[tauri::command]
pub async fn vault_status(state: State<'_, Arc<AppState>>) -> Result<VaultStatus, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.vault_status())
        .await
        .map_err(|_| CommandError::internal())
}

#[tauri::command]
pub async fn vault_inspect(
    state: State<'_, Arc<AppState>>,
    path: String,
) -> Result<VaultInspect, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.vault_inspect(path))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn vault_choose(
    state: State<'_, Arc<AppState>>,
    path: String,
) -> Result<VaultChoice, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.vault_choose(path))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn vault_use_existing(
    state: State<'_, Arc<AppState>>,
    path: String,
) -> Result<VaultChoice, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.vault_use_existing(path))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn get_settings(state: State<'_, Arc<AppState>>) -> Result<SettingsView, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.get_settings())
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn set_mute(
    state: State<'_, Arc<AppState>>,
    mute: bool,
) -> Result<SettingsView, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.set_mute(mute))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn set_text_size(
    state: State<'_, Arc<AppState>>,
    text_size: u64,
) -> Result<SettingsView, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.set_text_size(text_size))
        .await
        .map_err(|_| CommandError::internal())?
}
