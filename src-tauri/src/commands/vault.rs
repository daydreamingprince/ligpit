//! Vault selection, startup status and app settings commands.

use super::{AppState, CommandError};
use crate::db::{self, Db};
use crate::fsops::{self, EntryKind};
use crate::settings;
use crate::sync::SyncKind;
use crate::vault as vault_mod;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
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
    let _ = settings::write_settings(app_data_dir, previous);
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

impl AppState {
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
            | Err(settings::SettingsError::TooLarge { .. }) => {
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
                        let mut inner = self
                            .inner
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        inner.session = Some(Arc::new(session));
                        inner.status = status;
                        inner.last_filed = HashMap::new();
                        restored = true;
                    }
                }
            }
            if !restored {
                if let Ok((session, status)) = self.open_session(previous_root, true) {
                    let mut inner = self
                        .inner
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    inner.session = Some(Arc::new(session));
                    inner.status = status;
                    inner.last_filed = HashMap::new();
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
            };
            inner.last_filed = HashMap::new();
        }
    }

    fn activate_vault(
        &self,
        path: &Path,
        require_existing: bool,
    ) -> Result<VaultChoice, CommandError> {
        self.wait_initialized();
        let _maintenance = self.lock_lifecycle();
        let text = path.to_string_lossy();
        if text.trim().is_empty() || !path.is_absolute() {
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
        let root = path.to_path_buf();
        let layout =
            vault_mod::create_vault(&root).map_err(|_| CommandError::vault_unavailable())?;
        let previous_settings = self.read_settings_for_update()?;
        let mut next_settings = previous_settings.clone();
        next_settings.vault_path = Some(root.clone());
        if super::take_fail_next_settings_write()
            || settings::write_settings(&self.app_data_dir, &previous_settings).is_err()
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
        let stage_result: Result<(), CommandError> = (|| {
            let staged_db = Db::open_at(&stage_path)
                .map_err(|_| CommandError::new("indexFailed", "The index couldn't be opened."))?;
            vault_mod::rebuild_index(&layout.root, &staged_db)
                .map_err(|_| CommandError::new("indexFailed", "The index couldn't be rebuilt."))?;
            let _ = staged_db.checkpoint_wal();
            Ok(())
        })();
        if let Err(error) = stage_result {
            remove_index_files(&stage_path);
            restore_settings(&self.app_data_dir, &previous_settings);
            return Err(error);
        }
        if settings::write_settings(&self.app_data_dir, &next_settings).is_err() {
            remove_index_files(&stage_path);
            restore_settings(&self.app_data_dir, &previous_settings);
            return Err(CommandError::new(
                "settingsWriteFailed",
                "Settings couldn't be saved. Try again.",
            ));
        }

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
            self.reopen_previous_session(&live_index, &backup_path, false, &previous_settings);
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
                self.reopen_previous_session(&live_index, &backup_path, false, &previous_settings);
                return Err(CommandError::new(
                    "indexFailed",
                    "The index couldn't be opened.",
                ));
            }
        };
        let (session, status) = match self.attach_session(root.clone(), new_db) {
            Ok(pair) => pair,
            Err(error) => {
                remove_index_files(&live_index);
                if old_index_saved {
                    let _ = move_index_files(&backup_path, &live_index);
                }
                self.reopen_previous_session(&live_index, &backup_path, false, &previous_settings);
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
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            inner.session = Some(Arc::new(session));
            inner.status = status;
            inner.last_filed = HashMap::new();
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
        })
    }

    pub fn set_mute(&self, mute: bool) -> Result<SettingsView, CommandError> {
        self.wait_initialized();
        let _maintenance = self.lock_lifecycle();
        let mut current = self.read_settings_for_update().map_err(|_| {
            CommandError::new(
                "settingsWriteFailed",
                "Settings couldn't be saved. Try again.",
            )
        })?;
        current.mute = mute;
        settings::write_settings(&self.app_data_dir, &current).map_err(|_| {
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
                };
            }
        }
        Ok(SettingsView {
            vault_path: current
                .vault_path
                .map(|path| path.to_string_lossy().into_owned()),
            mute: current.mute,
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
