//! Reminder commands: Coming Up, the full open list and reminder edits.

use super::{AppState, CommandError, VaultSession, NOT_FOUND_MESSAGE};
use crate::fsops::{self, EntryKind};
use crate::metadata::{self, MetadataError};
use crate::reminder_settings::{
    load_settings, validate_leads, write_settings, Lead, ReminderKind, ReminderPermission,
    ReminderSettingsError, ReminderTimes,
};
use crate::reminders::{ReminderError, Reminders};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::sync::Arc;
use tauri::State;

const NEWER_LIGPIT_MESSAGE: &str =
    "A newer Ligpit saved this paper's details. Update Ligpit to change it.";
const DAMAGED_DETAILS_MESSAGE: &str =
    "This paper's saved details are damaged, so its reminder can't be changed.";

/// Reminder settings returned to the screen. Permission is kept in memory
/// for this run; it is asked for only by `request_notification_permission`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReminderSettings {
    pub notices: bool,
    pub permission: ReminderPermission,
    pub times: ReminderTimes,
}

/// One open reminder as returned by `coming_up` and `list_reminders`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReminderRow {
    pub sha256: String,
    pub path: String,
    pub title: String,
    pub shelf: Option<String>,
    pub due_date: String,
    pub state: String,
    pub note: Option<String>,
}

fn parse_date_arg(value: &str) -> Result<NaiveDate, CommandError> {
    let trimmed = value.trim();
    if !metadata::is_valid_date(trimmed) {
        return Err(CommandError::new(
            "invalidDate",
            "Enter a date as YYYY-MM-DD.",
        ));
    }
    NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
        .map_err(|_| CommandError::new("invalidDate", "Enter a date as YYYY-MM-DD."))
}

fn invalid_sha() -> CommandError {
    CommandError::new("invalidSha", "That paper's number isn't valid.")
}

fn validate_sha(value: &str) -> Result<&str, CommandError> {
    let trimmed = value.trim();
    if metadata::is_valid_sha256(trimmed) {
        Ok(trimmed)
    } else {
        Err(invalid_sha())
    }
}

fn format_date(date: NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

fn map_metadata_error(error: MetadataError) -> CommandError {
    match error {
        MetadataError::UnsupportedVersion { .. } => {
            CommandError::new("newerLigpit", NEWER_LIGPIT_MESSAGE)
        }
        MetadataError::InvalidHash => invalid_sha(),
        MetadataError::Corrupt { .. }
        | MetadataError::TooLarge { .. }
        | MetadataError::InvalidPath { .. }
        | MetadataError::InvalidDate { .. }
        | MetadataError::InvalidState { .. }
        | MetadataError::InvalidField { .. }
        | MetadataError::HashMismatch { .. }
        | MetadataError::NotFound { .. }
        | MetadataError::AlreadyExists { .. } => {
            CommandError::new("metadataFailed", DAMAGED_DETAILS_MESSAGE)
        }
        MetadataError::Io { .. }
        | MetadataError::Link { .. }
        | MetadataError::NotDirectory { .. }
        | MetadataError::NotFile { .. } => CommandError::new(
            "metadataFailed",
            "This paper's saved details couldn't be read.",
        ),
    }
}

fn map_reminder_error(error: ReminderError) -> CommandError {
    match error {
        ReminderError::Metadata(error) => map_metadata_error(error),
        ReminderError::Vault(_) => CommandError::vault_unavailable(),
        ReminderError::NoReminder => CommandError::new("noReminder", "This paper has no reminder."),
        ReminderError::PaperNotFound => CommandError::new("notFound", NOT_FOUND_MESSAGE),
        ReminderError::NothingToUndo => {
            CommandError::new("nothingToUndo", "There's nothing to undo.")
        }
        ReminderError::InvalidSnoozeDate => {
            CommandError::new("invalidDate", "Choose a date after today.")
        }
        ReminderError::NoticeStore(_) => CommandError::new(
            "metadataFailed",
            "This paper's saved details couldn't be saved.",
        ),
    }
}

fn map_settings_error(error: ReminderSettingsError) -> CommandError {
    match error {
        ReminderSettingsError::InvalidTimes(_) => {
            CommandError::new("invalidTimes", "Choose a supported time before the date.")
        }
        ReminderSettingsError::Io
        | ReminderSettingsError::Link
        | ReminderSettingsError::NotWritable => CommandError::new(
            "settingsFailed",
            "Reminder settings couldn't be saved. They were left as they were.",
        ),
    }
}

fn row_view(row: crate::reminders::ReminderRow) -> ReminderRow {
    ReminderRow {
        sha256: row.sha256,
        path: row.path,
        title: row.title,
        shelf: row.shelf,
        due_date: format_date(row.due_date),
        state: row.state,
        note: row.note,
    }
}

fn lock_reminders(session: &VaultSession) -> std::sync::MutexGuard<'_, Reminders> {
    session
        .reminders
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn update_index(session: &VaultSession, sha256: &str) -> Result<(), CommandError> {
    let record = metadata::read_metadata(&session.root, sha256)
        .map_err(map_metadata_error)?
        .ok_or_else(|| {
            CommandError::new(
                "metadataFailed",
                "This paper's saved details couldn't be read.",
            )
        })?;
    session
        .db
        .update_shared_metadata_fields(sha256, 0, &record)
        .map_err(|error| {
            CommandError::from_db(error, "This paper's reminder couldn't be listed.")
        })?;
    Ok(())
}

fn is_regular_file(path: &std::path::Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_file())
        .unwrap_or(false)
}

/// Finds the live path for a write command. It never runs while the reminders
/// lock is held, so a long hash does not block lists or other reminder commands.
fn locate_paper_for_write(
    session: &VaultSession,
    sha256: &str,
) -> Result<Option<String>, CommandError> {
    let rows = session
        .db
        .files_by_sha(sha256)
        .map_err(|error| CommandError::from_db(error, "The index couldn't be read."))?;
    if rows.is_empty() {
        return Ok(None);
    }
    let has_at = |rel_path: &str| {
        session
            .db
            .ocr_row_by_path(rel_path)
            .ok()
            .flatten()
            .is_some_and(|row| row.sha256 == sha256)
            && is_regular_file(&session.root.join(rel_path))
    };
    for row in &rows {
        if has_at(&row.vault_rel_path) {
            return Ok(Some(row.vault_rel_path.clone()));
        }
    }
    let record = metadata::read_metadata(&session.root, sha256).map_err(map_metadata_error)?;
    let metadata_path = record
        .as_ref()
        .map(|record| record.last_known_rel_path.clone());
    if let Some(path) = metadata_path.as_deref() {
        if has_at(path) {
            return Ok(Some(path.to_string()));
        }
    }
    let search = {
        let reminders = lock_reminders(session);
        reminders.search_handle()
    };
    let Some(search) = search else {
        return Ok(None);
    };
    let mut sizes = BTreeSet::new();
    for row in &rows {
        if let Ok(bytes) = u64::try_from(row.bytes) {
            sizes.insert(bytes);
        }
    }
    if sizes.is_empty() {
        return Ok(None);
    }
    let mut old_paths: Vec<String> = rows.iter().map(|row| row.vault_rel_path.clone()).collect();
    if let Some(path) = metadata_path {
        if !old_paths.iter().any(|old| old == &path) {
            old_paths.push(path);
        }
    }
    Ok(search.locate_one(sha256, sizes, old_paths))
}

impl AppState {
    pub fn coming_up(&self, today: impl AsRef<str>) -> Result<Vec<ReminderRow>, CommandError> {
        let today = parse_date_arg(today.as_ref())?;
        let session = self.session()?;
        let reminders = lock_reminders(&session);
        let rows = reminders.coming_up(today).map_err(map_reminder_error)?;
        Ok(rows.into_iter().map(row_view).collect())
    }

    pub fn list_reminders(&self, today: impl AsRef<str>) -> Result<Vec<ReminderRow>, CommandError> {
        let today = parse_date_arg(today.as_ref())?;
        let session = self.session()?;
        let reminders = lock_reminders(&session);
        let rows = reminders
            .list_reminders(today)
            .map_err(map_reminder_error)?;
        Ok(rows.into_iter().map(row_view).collect())
    }

    pub fn set_reminder(
        &self,
        sha256: impl AsRef<str>,
        due_date: impl AsRef<str>,
        note: Option<&str>,
    ) -> Result<(), CommandError> {
        let sha256 = validate_sha(sha256.as_ref())?;
        let due_date = parse_date_arg(due_date.as_ref())?;
        let note = note.map(str::trim).filter(|text| !text.is_empty());
        if let Some(text) = note {
            if text.len() > metadata::MAX_FIELD_BYTES || text.contains('\0') {
                return Err(CommandError::new(
                    "invalidNote",
                    "That note is too long or has an unsupported character.",
                ));
            }
        }
        let now = self.reminder_clock.now();
        self.write_reminder(sha256, true, true, |reminders| {
            reminders.set_reminder_at(sha256, due_date, note, now)
        })
    }

    pub fn remove_reminder(&self, sha256: impl AsRef<str>) -> Result<(), CommandError> {
        let sha256 = validate_sha(sha256.as_ref())?;
        self.write_reminder(sha256, false, false, |reminders| {
            reminders.remove_reminder(sha256)
        })
    }

    pub fn snooze_reminder(
        &self,
        sha256: impl AsRef<str>,
        until: impl AsRef<str>,
    ) -> Result<(), CommandError> {
        let sha256 = validate_sha(sha256.as_ref())?;
        let until = parse_date_arg(until.as_ref())?;
        let today = self.reminder_clock.now().date_naive();
        self.write_reminder(sha256, true, false, |reminders| {
            reminders.snooze_reminder(sha256, today, until)
        })
    }

    pub fn done_reminder(&self, sha256: impl AsRef<str>) -> Result<(), CommandError> {
        let sha256 = validate_sha(sha256.as_ref())?;
        self.write_reminder(sha256, true, false, |reminders| {
            reminders.done_reminder(sha256)
        })
    }

    pub fn undo_done(&self, sha256: impl AsRef<str>) -> Result<(), CommandError> {
        let sha256 = validate_sha(sha256.as_ref())?;
        let now = self.reminder_clock.now();
        self.write_reminder(sha256, true, false, |reminders| {
            reminders.undo_done_at(sha256, now)
        })
    }

    pub fn undo_snooze(&self, sha256: impl AsRef<str>) -> Result<(), CommandError> {
        let sha256 = validate_sha(sha256.as_ref())?;
        let now = self.reminder_clock.now();
        self.write_reminder(sha256, true, false, |reminders| {
            reminders.undo_snooze_at(sha256, now)
        })
    }

    pub fn get_reminder_settings(&self) -> Result<ReminderSettings, CommandError> {
        let loaded = load_settings(&self.app_data_dir);
        Ok(ReminderSettings {
            notices: loaded.settings.notices,
            permission: self.reminder_system.permission(),
            times: loaded.settings.times,
        })
    }

    pub fn set_reminder_notices(&self, notices: bool) -> Result<ReminderSettings, CommandError> {
        let _lock = self
            .reminder_settings_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let loaded = load_settings(&self.app_data_dir);
        if !loaded.can_save() {
            return Err(map_settings_error(ReminderSettingsError::NotWritable));
        }
        let mut data = loaded.settings;
        let turning_off = !notices && data.notices;
        let turning_on = notices && !data.notices;
        data.notices = notices;
        write_settings(&self.app_data_dir, &data).map_err(map_settings_error)?;
        if let Some(session) = self.session_opt() {
            if turning_on {
                let now = self.reminder_clock.now();
                let backfilled = {
                    let mut guard = lock_reminders(&session);
                    guard.notices_turned_on(now)
                };
                backfilled.map_err(map_reminder_error)?;
            } else if turning_off {
                let mut guard = lock_reminders(&session);
                guard.notices_turned_off();
            }
            session.wake_reminder_timer();
        }
        self.get_reminder_settings()
    }

    /// Shows the one-time reminder that Ligpit keeps running after the window is hidden.
    /// Returns true only when the notice was shown now.
    pub fn first_hide_hint_once(&self) -> bool {
        let loaded = load_settings(&self.app_data_dir);
        let marker = self
            .app_data_dir
            .join(crate::login_start::HIDE_HINT_MARKER_FILE);
        crate::login_start::show_hide_hint_once(
            loaded.settings.notices,
            self.reminder_system.permission(),
            &marker,
            |notice| self.reminder_system.notify(notice),
        )
    }

    pub fn set_reminder_times(
        &self,
        kind: impl AsRef<str>,
        before: Vec<Lead>,
    ) -> Result<ReminderSettings, CommandError> {
        let Some(kind) = ReminderKind::parse(kind.as_ref()) else {
            return Err(CommandError::new("invalidTimes", "Choose a reminder type."));
        };
        validate_leads(kind, &before).map_err(map_settings_error)?;
        let _lock = self
            .reminder_settings_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let loaded = load_settings(&self.app_data_dir);
        if !loaded.can_save() {
            return Err(map_settings_error(ReminderSettingsError::NotWritable));
        }
        let mut data = loaded.settings;
        *data.times.for_kind_mut(kind) = before;
        data.times.validate().map_err(map_settings_error)?;
        write_settings(&self.app_data_dir, &data).map_err(map_settings_error)?;
        if let Some(session) = self.session_opt() {
            session.wake_reminder_timer();
        }
        self.get_reminder_settings()
    }

    pub fn request_notification_permission(&self) -> Result<ReminderPermission, CommandError> {
        let permission = self.reminder_system.request_permission();
        if let Some(session) = self.session_opt() {
            session.wake_reminder_timer();
        }
        Ok(permission)
    }

    fn write_reminder(
        &self,
        sha256: &str,
        locate: bool,
        require_found: bool,
        op: impl FnOnce(&mut Reminders) -> Result<(), ReminderError>,
    ) -> Result<(), CommandError> {
        let session = self.session()?;
        match fsops::entry_kind_no_follow(&session.root) {
            Ok(Some(EntryKind::Dir)) => {}
            Ok(Some(EntryKind::Link)) => return Err(CommandError::outside_vault()),
            _ => return Err(CommandError::vault_missing()),
        }
        if locate {
            let found = locate_paper_for_write(&session, sha256)?;
            if found.is_none() && require_found {
                return Err(CommandError::new("notFound", NOT_FOUND_MESSAGE));
            }
        }
        let _gates = self
            .acquire_sha_gates(&session.db, sha256)
            .map_err(|error| CommandError::from_db(error, "The index couldn't be read."))?;
        self.ensure_session_current(&session)?;
        let mut reminders = lock_reminders(&session);
        op(&mut reminders).map_err(map_reminder_error)?;
        drop(reminders);
        update_index(&session, sha256)?;
        session.wake_reminder_timer();
        Ok(())
    }
}

fn shared(state: &State<'_, Arc<AppState>>) -> Arc<AppState> {
    Arc::clone(state.inner())
}

#[tauri::command]
pub async fn coming_up(
    state: State<'_, Arc<AppState>>,
    today: String,
) -> Result<Vec<ReminderRow>, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.coming_up(today))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn list_reminders(
    state: State<'_, Arc<AppState>>,
    today: String,
) -> Result<Vec<ReminderRow>, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.list_reminders(today))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn set_reminder(
    state: State<'_, Arc<AppState>>,
    sha256: String,
    due_date: String,
    note: Option<String>,
) -> Result<(), CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || {
        state.set_reminder(sha256, due_date, note.as_deref())
    })
    .await
    .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn remove_reminder(
    state: State<'_, Arc<AppState>>,
    sha256: String,
) -> Result<(), CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.remove_reminder(sha256))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn snooze_reminder(
    state: State<'_, Arc<AppState>>,
    sha256: String,
    until: String,
) -> Result<(), CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.snooze_reminder(sha256, until))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn done_reminder(
    state: State<'_, Arc<AppState>>,
    sha256: String,
) -> Result<(), CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.done_reminder(sha256))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn undo_done(
    state: State<'_, Arc<AppState>>,
    sha256: String,
) -> Result<(), CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.undo_done(sha256))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn undo_snooze(
    state: State<'_, Arc<AppState>>,
    sha256: String,
) -> Result<(), CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.undo_snooze(sha256))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn get_reminder_settings(
    state: State<'_, Arc<AppState>>,
) -> Result<ReminderSettings, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.get_reminder_settings())
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn set_reminder_notices(
    state: State<'_, Arc<AppState>>,
    notices: bool,
) -> Result<ReminderSettings, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.set_reminder_notices(notices))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn set_reminder_times(
    state: State<'_, Arc<AppState>>,
    kind: String,
    before: Vec<Lead>,
) -> Result<ReminderSettings, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.set_reminder_times(kind, before))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn request_notification_permission(
    state: State<'_, Arc<AppState>>,
) -> Result<ReminderPermission, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.request_notification_permission())
        .await
        .map_err(|_| CommandError::internal())?
}
