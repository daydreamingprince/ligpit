//! App-data settings stored as JSON outside the Vault.

use crate::fsops::{self, EntryKind};
use crate::metadata;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use thiserror::Error;

pub const MAX_SETTINGS_BYTES: u64 = 64 * 1024;

/// One lock for every read-change-write of `settings.json` in this process.
/// It is never held over a network wait.
static SETTINGS_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

fn lock_settings() -> std::sync::MutexGuard<'static, ()> {
    SETTINGS_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Settings {
    #[serde(default)]
    pub vault_path: Option<PathBuf>,
    #[serde(default)]
    pub mute: bool,
    #[serde(default)]
    pub text_size: TextSize,
    /// The update switch. Off until the person says yes.
    #[serde(default)]
    pub updates_checking: bool,
    /// The one question was shown, so it is never asked again.
    #[serde(default)]
    pub updates_asked: bool,
    /// When the last answer came, as an RFC 3339 date and time.
    #[serde(default)]
    pub updates_last_checked: Option<String>,
    /// The local day a look was last tried, so looks happen at most once a day.
    #[serde(default)]
    pub updates_last_attempt_day: Option<String>,
    /// The local day Ligpit was first opened; the question waits for a later day.
    #[serde(default)]
    pub updates_first_opened_day: Option<String>,
    /// Install the downloaded file when Ligpit next opens.
    #[serde(default)]
    pub updates_next_open: bool,
    /// Written just before an install; shown once after the new version opens.
    #[serde(default)]
    pub updates_installed: Option<InstalledUpdate>,
    /// When the installer for that update was started, in seconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updates_install_started: Option<i64>,
    /// Vault folders for which Ligpit has already handled the hidden
    /// `.ligpit` folder on Windows. Left empty and omitted on other systems.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden_ligpit_folders: Vec<PathBuf>,
    /// Fields written by a newer Ligpit that this version does not know.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledUpdate {
    pub version: String,
    pub date: String,
}

/// The size of the words on screen, in percent. Always one of the steps the window offers:
/// anything else, including a damaged value in the file, is 100.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct TextSize(u16);

impl TextSize {
    const STEPS: [u16; 6] = [100, 115, 130, 150, 175, 200];

    pub fn new(percent: u64) -> Self {
        Self::STEPS
            .into_iter()
            .find(|&step| u64::from(step) == percent)
            .map_or_else(Self::default, Self)
    }

    pub fn percent(self) -> u16 {
        self.0
    }
}

impl Default for TextSize {
    fn default() -> Self {
        Self(100)
    }
}

impl<'de> Deserialize<'de> for TextSize {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        Ok(value.as_u64().map_or_else(Self::default, Self::new))
    }
}

#[derive(Debug, Error)]
pub enum SettingsError {
    #[error("cannot access settings {}: {}", path.display(), source)]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("refusing symbolic link or junction: {}", path.display())]
    Link { path: PathBuf },
    #[error("settings path is not a file: {}", path.display())]
    NotFile { path: PathBuf },
    #[error("settings are too large: {}", path.display())]
    TooLarge { path: PathBuf },
    #[error("corrupt settings {}: {}", path.display(), reason)]
    Corrupt { path: PathBuf, reason: String },
}

pub fn settings_path(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join("settings.json")
}

fn kind_of(path: &Path) -> Result<Option<EntryKind>, SettingsError> {
    fsops::entry_kind_no_follow(path).map_err(|source| SettingsError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn parse_settings(path: &Path, bytes: &[u8]) -> Result<Settings, SettingsError> {
    serde_json::from_slice(bytes).map_err(|error| SettingsError::Corrupt {
        path: path.to_path_buf(),
        reason: error.to_string(),
    })
}

pub fn read_settings(app_data_dir: &Path) -> Result<Settings, SettingsError> {
    match kind_of(app_data_dir)? {
        None => return Ok(Settings::default()),
        Some(EntryKind::Dir) => {}
        Some(EntryKind::Link) => {
            return Err(SettingsError::Link {
                path: app_data_dir.to_path_buf(),
            })
        }
        Some(_) => {
            return Err(SettingsError::NotFile {
                path: app_data_dir.to_path_buf(),
            })
        }
    }
    let path = settings_path(app_data_dir);
    match kind_of(&path)? {
        None => return Ok(Settings::default()),
        Some(EntryKind::File) => {}
        Some(EntryKind::Link) => return Err(SettingsError::Link { path }),
        Some(_) => return Err(SettingsError::NotFile { path }),
    }
    let meta = fs::symlink_metadata(&path).map_err(|source| SettingsError::Io {
        path: path.clone(),
        source,
    })?;
    if meta.len() > MAX_SETTINGS_BYTES {
        return Err(SettingsError::TooLarge { path });
    }
    let file = File::open(&path).map_err(|source| SettingsError::Io {
        path: path.clone(),
        source,
    })?;
    let mut bytes = Vec::new();
    file.take(MAX_SETTINGS_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| SettingsError::Io {
            path: path.clone(),
            source,
        })?;
    if bytes.len() as u64 > MAX_SETTINGS_BYTES {
        return Err(SettingsError::TooLarge { path });
    }
    parse_settings(&path, &bytes)
}

pub fn write_settings(app_data_dir: &Path, settings: &Settings) -> Result<(), SettingsError> {
    let _guard = lock_settings();
    write_settings_unlocked(app_data_dir, settings)
}

/// Reads the settings, lets `change` edit them, and writes them while one
/// shared lock is held, so two changes can never write over each other.
/// Returns the saved settings and whatever `change` returned.
pub fn update_settings<R>(
    app_data_dir: &Path,
    change: impl FnOnce(&mut Settings) -> R,
) -> Result<(Settings, R), SettingsError> {
    let _guard = lock_settings();
    let mut settings = read_settings(app_data_dir)?;
    let changed = change(&mut settings);
    write_settings_unlocked(app_data_dir, &settings)?;
    Ok((settings, changed))
}

/// Like [`update_settings`], but a corrupt or oversized file is set aside
/// first, the same way startup repairs it.
pub fn update_settings_or_repair<R>(
    app_data_dir: &Path,
    change: impl FnOnce(&mut Settings) -> R,
) -> Result<(Settings, R), SettingsError> {
    let _guard = lock_settings();
    let mut settings = match read_settings(app_data_dir) {
        Ok(settings) => settings,
        Err(SettingsError::Corrupt { .. })
        | Err(SettingsError::TooLarge { .. })
        | Err(SettingsError::Link { .. })
        | Err(SettingsError::NotFile { .. }) => {
            keep_aside_broken_settings(app_data_dir)?;
            Settings::default()
        }
        Err(error) => return Err(error),
    };
    let changed = change(&mut settings);
    write_settings_unlocked(app_data_dir, &settings)?;
    Ok((settings, changed))
}

fn write_settings_unlocked(app_data_dir: &Path, settings: &Settings) -> Result<(), SettingsError> {
    match kind_of(app_data_dir)? {
        Some(EntryKind::Dir) => {}
        Some(EntryKind::Link) => {
            return Err(SettingsError::Link {
                path: app_data_dir.to_path_buf(),
            })
        }
        Some(_) => {
            return Err(SettingsError::NotFile {
                path: app_data_dir.to_path_buf(),
            })
        }
        None => {
            fs::create_dir_all(app_data_dir).map_err(|source| SettingsError::Io {
                path: app_data_dir.to_path_buf(),
                source,
            })?;
        }
    }
    let _ = fsops::set_private_dir_permissions(app_data_dir);
    let path = settings_path(app_data_dir);
    match kind_of(&path)? {
        None => {}
        Some(EntryKind::File) => {
            // Keep a corrupt settings file and report it instead of replacing it.
            let _ = read_settings(app_data_dir)?;
        }
        Some(EntryKind::Link) => return Err(SettingsError::Link { path }),
        Some(_) => return Err(SettingsError::NotFile { path }),
    }
    let mut bytes =
        serde_json::to_vec_pretty(settings).map_err(|error| SettingsError::Corrupt {
            path: path.clone(),
            reason: error.to_string(),
        })?;
    bytes.push(b'\n');
    metadata::atomic_replace_file(&path, &bytes).map_err(|error| match error {
        metadata::MetadataError::Io { path, source } => SettingsError::Io { path, source },
        metadata::MetadataError::Link { path } => SettingsError::Link { path },
        other => SettingsError::Corrupt {
            path: path.clone(),
            reason: other.to_string(),
        },
    })
}

fn next_broken_settings_path(app_data_dir: &Path) -> PathBuf {
    for attempt in 0..64u32 {
        let nonce: u64 = rand::random();
        let name = if attempt == 0 {
            format!("settings.json.broken-{nonce:016x}")
        } else {
            format!("settings.json.broken-{nonce:016x}-{attempt}")
        };
        let candidate = app_data_dir.join(name);
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    app_data_dir.join("settings.json.broken")
}

/// Moves a corrupt or oversized settings file aside under a new name without
/// deleting its bytes. Returns the new path when a file was moved.
pub fn keep_aside_broken_settings(app_data_dir: &Path) -> Result<Option<PathBuf>, SettingsError> {
    let path = settings_path(app_data_dir);
    match kind_of(&path)? {
        None => return Ok(None),
        Some(EntryKind::File) => match read_settings(app_data_dir) {
            Ok(_) => return Ok(None),
            Err(SettingsError::Corrupt { .. }) | Err(SettingsError::TooLarge { .. }) => {}
            Err(error) => return Err(error),
        },
        Some(EntryKind::Link) | Some(_) => {}
    }
    let target = next_broken_settings_path(app_data_dir);
    fs::rename(&path, &target).map_err(|source| SettingsError::Io {
        path: path.clone(),
        source,
    })?;
    Ok(Some(target))
}

pub fn set_mute(app_data_dir: &Path, mute: bool) -> Result<Settings, SettingsError> {
    let (settings, ()) = update_settings(app_data_dir, |settings| settings.mute = mute)?;
    Ok(settings)
}

pub fn set_text_size(app_data_dir: &Path, percent: u64) -> Result<Settings, SettingsError> {
    let (settings, ()) = update_settings(app_data_dir, |settings| {
        settings.text_size = TextSize::new(percent)
    })?;
    Ok(settings)
}
