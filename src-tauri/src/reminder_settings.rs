//! Reminder settings kept in their own versioned file in the app data folder.
//!
//! These settings never live in `settings.json`: older Ligpit versions rewrite
//! that file and drop fields they do not know. Damaged or newer files are left
//! exactly as they are and defaults with notices off are used.

use crate::fsops;
use crate::metadata;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub const REMINDER_SETTINGS_FILE: &str = "reminder-settings.json";
pub const REMINDER_SETTINGS_VERSION: u32 = 1;
pub const MAX_REMINDER_SETTINGS_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReminderKind {
    Bills,
    Warranties,
    Ids,
    Passports,
    Medical,
    Important,
}

impl ReminderKind {
    pub fn key(self) -> &'static str {
        match self {
            Self::Bills => "bills",
            Self::Warranties => "warranties",
            Self::Ids => "ids",
            Self::Passports => "passports",
            Self::Medical => "medical",
            Self::Important => "important",
        }
    }

    pub fn parse(key: &str) -> Option<Self> {
        match key {
            "bills" => Some(Self::Bills),
            "warranties" => Some(Self::Warranties),
            "ids" => Some(Self::Ids),
            "passports" => Some(Self::Passports),
            "medical" => Some(Self::Medical),
            "important" => Some(Self::Important),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReminderPermission {
    Granted,
    Denied,
    Prompt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lead {
    Days(u32),
    Months(u32),
}

impl Lead {
    pub fn days(self) -> Option<u32> {
        match self {
            Self::Days(days) => Some(days),
            Self::Months(_) => None,
        }
    }

    pub fn months(self) -> Option<u32> {
        match self {
            Self::Months(months) => Some(months),
            Self::Days(_) => None,
        }
    }

    pub fn is_valid(self) -> bool {
        match self {
            Self::Days(days) => days <= 3650,
            Self::Months(months) => (1..=120).contains(&months),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReminderTimes {
    pub bills: Vec<Lead>,
    pub warranties: Vec<Lead>,
    pub ids: Vec<Lead>,
    pub passports: Vec<Lead>,
    pub medical: Vec<Lead>,
    pub important: Vec<Lead>,
}

impl Default for ReminderTimes {
    fn default() -> Self {
        Self {
            bills: vec![Lead::Days(3), Lead::Days(0)],
            warranties: vec![Lead::Days(30)],
            ids: vec![Lead::Days(90)],
            passports: vec![Lead::Months(6)],
            medical: vec![Lead::Days(7)],
            important: vec![Lead::Days(7)],
        }
    }
}

impl ReminderTimes {
    pub fn for_kind(&self, kind: ReminderKind) -> &[Lead] {
        match kind {
            ReminderKind::Bills => &self.bills,
            ReminderKind::Warranties => &self.warranties,
            ReminderKind::Ids => &self.ids,
            ReminderKind::Passports => &self.passports,
            ReminderKind::Medical => &self.medical,
            ReminderKind::Important => &self.important,
        }
    }

    pub fn for_kind_mut(&mut self, kind: ReminderKind) -> &mut Vec<Lead> {
        match kind {
            ReminderKind::Bills => &mut self.bills,
            ReminderKind::Warranties => &mut self.warranties,
            ReminderKind::Ids => &mut self.ids,
            ReminderKind::Passports => &mut self.passports,
            ReminderKind::Medical => &mut self.medical,
            ReminderKind::Important => &mut self.important,
        }
    }

    pub fn validate(&self) -> Result<(), ReminderSettingsError> {
        for (kind, leads) in [
            (ReminderKind::Bills, &self.bills),
            (ReminderKind::Warranties, &self.warranties),
            (ReminderKind::Ids, &self.ids),
            (ReminderKind::Passports, &self.passports),
            (ReminderKind::Medical, &self.medical),
            (ReminderKind::Important, &self.important),
        ] {
            validate_leads(kind, leads)?;
        }
        Ok(())
    }

    /// The greatest number of days any configured lead can reach back,
    /// used only to bound how far ahead a timer needs to look.
    pub fn widest_days(&self) -> i64 {
        let mut widest = 0i64;
        for kind in [
            ReminderKind::Bills,
            ReminderKind::Warranties,
            ReminderKind::Ids,
            ReminderKind::Passports,
            ReminderKind::Medical,
            ReminderKind::Important,
        ] {
            for lead in self.for_kind(kind) {
                let days = match lead {
                    Lead::Days(days) => i64::from(*days),
                    Lead::Months(months) => i64::from(*months) * 31,
                };
                widest = widest.max(days);
            }
        }
        widest
    }
}

pub fn validate_leads(kind: ReminderKind, leads: &[Lead]) -> Result<(), ReminderSettingsError> {
    if leads.len() > 16 {
        return Err(ReminderSettingsError::InvalidTimes(format!(
            "{} has too many times",
            kind.key()
        )));
    }
    let mut seen = std::collections::BTreeSet::new();
    for lead in leads {
        if !lead.is_valid() {
            return Err(ReminderSettingsError::InvalidTimes(format!(
                "{} has an unsupported time",
                kind.key()
            )));
        }
        if !seen.insert(*lead) {
            return Err(ReminderSettingsError::InvalidTimes(format!(
                "{} repeats a time",
                kind.key()
            )));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReminderSettingsData {
    pub notices: bool,
    pub times: ReminderTimes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsFileState {
    Missing,
    Valid,
    Damaged,
    Newer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedReminderSettings {
    pub settings: ReminderSettingsData,
    pub state: SettingsFileState,
}

impl LoadedReminderSettings {
    pub fn can_save(&self) -> bool {
        matches!(
            self.state,
            SettingsFileState::Missing | SettingsFileState::Valid
        )
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ReminderSettingsError {
    #[error("Reminder settings could not be saved.")]
    Io,
    #[error("Reminder settings could not be saved because that place is not a plain file.")]
    Link,
    #[error("{0}")]
    InvalidTimes(String),
    #[error(
        "Reminder settings were saved by a newer Ligpit or are damaged, so they were left alone."
    )]
    NotWritable,
}

pub fn settings_path(app_data: &Path) -> PathBuf {
    app_data.join(REMINDER_SETTINGS_FILE)
}

#[derive(Serialize, Deserialize)]
struct SettingsFile {
    version: u32,
    notices: bool,
    times: ReminderTimes,
}

pub fn load_settings(app_data: &Path) -> LoadedReminderSettings {
    let defaults = LoadedReminderSettings {
        settings: ReminderSettingsData::default(),
        state: SettingsFileState::Missing,
    };
    let path = settings_path(app_data);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return defaults,
        Err(_) => {
            return LoadedReminderSettings {
                settings: ReminderSettingsData::default(),
                state: SettingsFileState::Damaged,
            }
        }
    };
    if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
        return LoadedReminderSettings {
            settings: ReminderSettingsData::default(),
            state: SettingsFileState::Damaged,
        };
    }
    if metadata.len() > MAX_REMINDER_SETTINGS_BYTES {
        return LoadedReminderSettings {
            settings: ReminderSettingsData::default(),
            state: SettingsFileState::Damaged,
        };
    }
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(_) => {
            return LoadedReminderSettings {
                settings: ReminderSettingsData::default(),
                state: SettingsFileState::Damaged,
            }
        }
    };
    let value: serde_json::Value = match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        Err(_) => {
            return LoadedReminderSettings {
                settings: ReminderSettingsData::default(),
                state: SettingsFileState::Damaged,
            }
        }
    };
    let version = value.get("version").and_then(serde_json::Value::as_u64);
    match version {
        Some(version) if version > u64::from(REMINDER_SETTINGS_VERSION) => LoadedReminderSettings {
            settings: ReminderSettingsData::default(),
            state: SettingsFileState::Newer,
        },
        Some(version) if version == u64::from(REMINDER_SETTINGS_VERSION) => {
            match serde_json::from_value::<SettingsFile>(value) {
                Ok(file) if file.times.validate().is_ok() => LoadedReminderSettings {
                    settings: ReminderSettingsData {
                        notices: file.notices,
                        times: file.times,
                    },
                    state: SettingsFileState::Valid,
                },
                _ => LoadedReminderSettings {
                    settings: ReminderSettingsData::default(),
                    state: SettingsFileState::Damaged,
                },
            }
        }
        _ => LoadedReminderSettings {
            settings: ReminderSettingsData::default(),
            state: SettingsFileState::Damaged,
        },
    }
}

pub fn write_settings(
    app_data: &Path,
    settings: &ReminderSettingsData,
) -> Result<(), ReminderSettingsError> {
    settings.times.validate()?;
    let loaded = load_settings(app_data);
    if !loaded.can_save() {
        return Err(ReminderSettingsError::NotWritable);
    }
    let parent_kind = fs::symlink_metadata(app_data).ok();
    if let Some(metadata) = parent_kind {
        if !metadata.file_type().is_dir() || metadata.file_type().is_symlink() {
            return Err(ReminderSettingsError::Link);
        }
    } else {
        fsops::ensure_dir(app_data).map_err(|_| ReminderSettingsError::Io)?;
    }
    let file = SettingsFile {
        version: REMINDER_SETTINGS_VERSION,
        notices: settings.notices,
        times: settings.times.clone(),
    };
    let bytes = serde_json::to_vec_pretty(&file).map_err(|_| ReminderSettingsError::Io)?;
    let path = settings_path(app_data);
    if let Ok(metadata) = fs::symlink_metadata(&path) {
        if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
            return Err(ReminderSettingsError::Link);
        }
    }
    metadata::atomic_replace_file(&path, &bytes).map_err(|_| ReminderSettingsError::Io)
}

/// Subtract calendar months, using the last day of the target month when the
/// day does not exist there.
pub fn subtract_months(date: chrono::NaiveDate, months: u32) -> chrono::NaiveDate {
    use chrono::{Datelike, Months, NaiveDate};
    if months == 0 {
        return date;
    }
    if let Some(earlier) = date.checked_sub_months(Months::new(months)) {
        return earlier;
    }
    let year = date.year() as i64 * 12 + i64::from(date.month0()) - i64::from(months);
    let target_year = year.div_euclid(12) as i32;
    let target_month = year.rem_euclid(12) as u32 + 1;
    let last_day = days_in_month(target_year, target_month);
    NaiveDate::from_ymd_opt(target_year, target_month, date.day().min(last_day))
        .unwrap_or_else(|| NaiveDate::from_ymd_opt(1970, 1, 1).expect("epoch"))
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    chrono::NaiveDate::from_ymd_opt(next_year, next_month, 1)
        .and_then(|next| next.pred_opt())
        .map(|last| chrono::Datelike::day(&last))
        .unwrap_or(28)
}

pub fn lead_date(due: chrono::NaiveDate, lead: Lead) -> chrono::NaiveDate {
    match lead {
        Lead::Days(days) => due - chrono::Days::new(u64::from(days)),
        Lead::Months(months) => subtract_months(due, months),
    }
}
