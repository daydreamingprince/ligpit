//! In-app updates: the single fixed update address, the setting that is off
//! until the person says yes, the one-a-day check, a bounded verified download
//! kept in the app's own folder, and the restart or next-open install.
//!
//! The page may only call the narrow commands in `commands::updates`. It never
//! gives an address, version or file path to the core. The updater plugin is
//! used for choosing the right platform entry, checking the signature against
//! the key built into the app, and the platform install (including its passive
//! NSIS installer and macOS bundle swap).

use crate::fsops;
use crate::settings::{self, InstalledUpdate, Settings};
use reqwest::redirect::Policy as RedirectPolicy;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Runtime, Url};
use tauri_plugin_updater::{Update, UpdaterExt};

/// Only compiled into a trial build (used by scripts/try-update.sh to refuse
/// an accidental release-mode binary). Released builds never contain it.
#[cfg(feature = "update-trial")]
const TRIAL_BUILD_MARKER: &str = "LIGPIT_UPDATE_TRIAL_BUILD";

/// The only address Ligpit asks for new versions in a released app.
pub const UPDATE_ENDPOINT: &str =
    "https://github.com/daydreamingprince/ligpit/releases/latest/download/latest.json";
/// The fixed page opened when Ligpit cannot replace itself here.
pub const DOWNLOAD_PAGE: &str = "https://github.com/daydreamingprince/ligpit/releases/latest";
/// The repository whose releases may provide the downloaded package.
const RELEASES_PREFIX: &str = "/daydreamingprince/ligpit/releases/download/";
const RELEASE_PAGE_PREFIX: &str = "/daydreamingprince/ligpit/releases/";
/// The one place in the Tauri settings that holds the update public key.
pub const PUBLIC_KEY_PLACEHOLDER: &str = "LIGPIT_UPDATE_PUBLIC_KEY_NOT_SET";
/// A plain client name; nothing about the person, their machine or their papers.
pub const CLIENT_NAME: &str = "Ligpit";
/// Our own progress event for a download, with byte counts only.
pub const UPDATE_PROGRESS_EVENT: &str = "update-progress";

/// The arguments for a restart after an update: everything the old process
/// had, except the hidden-at-login flag, so the restarted app shows its window.
pub fn restart_arguments<I, S>(args: I) -> Vec<std::ffi::OsString>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    crate::login_start::visible_start_args(args)
}
/// The largest update manifest Ligpit will read from the network.
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
/// The largest release notes shown in What's new.
pub const MAX_NOTES_BYTES: usize = 20_000;
/// The largest update package Ligpit will download and verify.
pub const MAX_UPDATE_BYTES: u64 = 300 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct UpdatePolicy {
    pub connect_timeout: Duration,
    pub manifest_timeout: Duration,
    pub download_timeout: Duration,
    pub max_manifest_bytes: usize,
    pub max_update_bytes: u64,
    pub max_notes_bytes: usize,
}

impl Default for UpdatePolicy {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(10),
            manifest_timeout: Duration::from_secs(20),
            // Longest silence allowed while connecting or between two body
            // chunks; an active download has no whole-file time limit.
            download_timeout: Duration::from_secs(30),
            max_manifest_bytes: MAX_MANIFEST_BYTES,
            max_update_bytes: MAX_UPDATE_BYTES,
            max_notes_bytes: MAX_NOTES_BYTES,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateError {
    Unavailable,
    Offline,
    Stopped,
    BadFile(String),
    DiskFull,
    Storage,
    Busy,
    InstallFailed,
    CannotReplace,
    PapersBusy,
    NoUpdate,
}

impl UpdateError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unavailable => "unavailable",
            Self::Offline => "offline",
            Self::Stopped => "stopped",
            Self::BadFile(_) => "badFile",
            Self::DiskFull => "diskFull",
            Self::Storage => "storage",
            Self::Busy => "busy",
            Self::InstallFailed => "installFailed",
            Self::CannotReplace => "cannotReplace",
            Self::PapersBusy => "papersBusy",
            Self::NoUpdate => "noUpdate",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::Unavailable => "Updates aren't available in this copy of Ligpit.".to_string(),
            Self::Offline => "No internet, so Ligpit couldn't look.".to_string(),
            Self::Stopped => "The download stopped half way.".to_string(),
            Self::BadFile(reason) => format!("The file did not pass its check: {reason}."),
            Self::DiskFull => "The disk is full. Free some space first.".to_string(),
            Self::Storage => "Ligpit couldn't save the update in its folder.".to_string(),
            Self::Busy => "Ligpit is already downloading the update.".to_string(),
            Self::InstallFailed => {
                "Ligpit couldn't put the update in place. It is still working with your papers."
                    .to_string()
            }
            Self::CannotReplace => "Ligpit can't replace itself here.".to_string(),
            Self::PapersBusy => "Ligpit waits for your papers first.".to_string(),
            Self::NoUpdate => "There is no update ready to use.".to_string(),
        }
    }
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message())
    }
}

impl std::error::Error for UpdateError {}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseView {
    pub version: String,
    pub date: String,
    pub notes: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FoundRelease {
    pub version: String,
    pub date: String,
    pub notes: String,
    pub raw_json: Value,
}

impl FoundRelease {
    pub fn view(&self) -> ReleaseView {
        ReleaseView {
            version: self.version.clone(),
            date: self.date.clone(),
            notes: self.notes.clone(),
        }
    }
}

pub struct CheckOptions<'a> {
    pub pubkey: &'a str,
    pub endpoint: &'a str,
    pub allow_local: bool,
    pub policy: &'a UpdatePolicy,
    pub executable_path: Option<&'a Path>,
}

pub enum CheckOutcome {
    Newest,
    Found(FoundRelease),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CheckReply {
    pub attempted: bool,
    /// `skipped`, `found`, `newest`, `failed` or `unavailable`.
    pub result: String,
    pub release: Option<ReleaseView>,
    pub at: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckReason {
    Daily,
    Now,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgressPayload {
    pub received: u64,
    pub total: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedUpdate {
    pub version: String,
    pub date: String,
    pub notes: String,
    pub raw_json: Value,
}

impl CachedUpdate {
    pub fn view(&self) -> ReleaseView {
        ReleaseView {
            version: self.version.clone(),
            date: self.date.clone(),
            notes: self.notes.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedInstall {
    pub release: CachedUpdate,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CachedView {
    pub version: String,
    pub date: String,
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSnapshot {
    pub checking: bool,
    pub asked: bool,
    pub last_checked: Option<String>,
    pub last_attempt_day: Option<String>,
    pub first_opened_day: Option<String>,
    pub installed: Option<InstalledUpdate>,
    /// An update that was being installed while this copy is still older: it
    /// did not finish. Told until `ack_installed`.
    pub unfinished: Option<InstalledUpdate>,
    pub cached: Option<CachedView>,
    pub next_open: bool,
    pub current_version: String,
    pub platform: String,
    pub available: bool,
    pub can_replace: bool,
}

/// The fixed address used by a released app. A trial build built with the
/// `update-trial` feature may point at a loopback server only for the manual
/// two-app trial; no released build has that code or honours the variable.
pub fn configured_endpoint() -> String {
    #[cfg(feature = "update-trial")]
    std::hint::black_box(TRIAL_BUILD_MARKER);
    #[cfg(feature = "update-trial")]
    if let Ok(value) = std::env::var("LIGPIT_UPDATE_TRIAL_ENDPOINT") {
        if let Ok(url) = Url::parse(&value) {
            if is_loopback_url(&url) {
                return value;
            }
        }
    }
    UPDATE_ENDPOINT.to_string()
}

/// The public key in `plugins.updater.pubkey`. Placeholder or empty means
/// updates are not available and there is never a request or a question.
pub fn resolve_public_key(config_value: Option<&str>) -> Option<String> {
    #[cfg(feature = "update-trial")]
    if let Ok(value) = std::env::var("LIGPIT_UPDATE_TRIAL_PUBLIC_KEY") {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let value = config_value?.trim();
    if value.is_empty() || value == PUBLIC_KEY_PLACEHOLDER {
        None
    } else {
        Some(value.to_string())
    }
}

pub fn configured_public_key<R: Runtime>(app: &AppHandle<R>) -> Option<String> {
    let value = app
        .config()
        .plugins
        .0
        .get("updater")
        .and_then(|config| config.get("pubkey"))
        .and_then(Value::as_str);
    resolve_public_key(value)
}

fn is_loopback_url(url: &Url) -> bool {
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }
    matches!(
        url.host_str(),
        Some("127.0.0.1") | Some("::1") | Some("localhost")
    )
}

fn check_endpoint_allowed(url: &Url, allow_local: bool) -> bool {
    if allow_local && is_loopback_url(url) {
        return true;
    }
    url.as_str() == UPDATE_ENDPOINT
}

fn path_is_release_download(path: &str) -> bool {
    let Some(rest) = path.strip_prefix(RELEASES_PREFIX) else {
        return false;
    };
    !rest.is_empty()
        && rest
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn redirect_allowed(url: &Url, allow_local: bool) -> bool {
    if url.scheme() != "https"
        || url.port().is_some_and(|port| port != 443)
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    if allow_local {
        // The manual local server never redirects; refusing local redirects
        // keeps the redirect rules identical in trial and released builds.
        return false;
    }
    if host == "github.com" {
        return url.path().starts_with(RELEASE_PAGE_PREFIX);
    }
    matches!(
        host,
        "objects.githubusercontent.com"
            | "release-assets.githubusercontent.com"
            | "github-releases.githubusercontent.com"
    )
}

fn validate_download_url(url: &Url, allow_local: bool) -> Result<(), UpdateError> {
    if allow_local && is_loopback_url(url) {
        return Ok(());
    }
    if url.scheme() != "https"
        || url.port().is_some_and(|port| port != 443)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(UpdateError::BadFile(
            "the download address is not safe".to_string(),
        ));
    }
    if url.host_str() != Some("github.com") || !path_is_release_download(url.path()) {
        return Err(UpdateError::BadFile(
            "the download is not from this repository's releases".to_string(),
        ));
    }
    Ok(())
}

fn redirect_policy(allow_local: bool) -> RedirectPolicy {
    RedirectPolicy::custom(move |attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.error("too many redirects");
        }
        if redirect_allowed(attempt.url(), allow_local) {
            attempt.follow()
        } else {
            attempt.error("redirect refused")
        }
    })
}

fn is_storage_full(error: &std::io::Error) -> bool {
    if matches!(error.kind(), std::io::ErrorKind::StorageFull) {
        return true;
    }
    matches!(error.raw_os_error(), Some(28) | Some(112))
}

/// A full disk gets the plain "disk is full" words; every other file error
/// gets an honest "couldn't save" sentence instead of pretending the disk is full.
fn file_error(error: &std::io::Error) -> UpdateError {
    if is_storage_full(error) {
        UpdateError::DiskFull
    } else {
        UpdateError::Storage
    }
}

fn settings_error(error: settings::SettingsError) -> UpdateError {
    if let settings::SettingsError::Io { source, .. } = &error {
        if is_storage_full(source) {
            return UpdateError::DiskFull;
        }
    }
    UpdateError::Storage
}

fn is_newer_version(candidate: &str, current: &str) -> bool {
    match (
        semver::Version::parse(candidate),
        semver::Version::parse(current),
    ) {
        (Ok(candidate), Ok(current)) => candidate > current,
        _ => false,
    }
}

#[allow(deprecated)]
fn install_rustls_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}

fn manifest_client(
    policy: &UpdatePolicy,
    allow_local: bool,
) -> Result<reqwest::Client, UpdateError> {
    install_rustls_provider();
    reqwest::Client::builder()
        .no_proxy()
        .redirect(redirect_policy(allow_local))
        .user_agent(CLIENT_NAME)
        .connect_timeout(policy.connect_timeout)
        .timeout(policy.manifest_timeout)
        .build()
        .map_err(|_| UpdateError::Offline)
}

fn download_client(
    policy: &UpdatePolicy,
    allow_local: bool,
) -> Result<reqwest::Client, UpdateError> {
    install_rustls_provider();
    reqwest::Client::builder()
        .no_proxy()
        .redirect(redirect_policy(allow_local))
        .user_agent(CLIENT_NAME)
        .connect_timeout(policy.connect_timeout)
        .read_timeout(policy.download_timeout)
        .build()
        .map_err(|_| UpdateError::Offline)
}

fn network_error(error: &reqwest::Error) -> UpdateError {
    let text = format!("{error:?} {error}");
    if text.contains("redirect refused") || text.contains("too many redirects") {
        UpdateError::BadFile("the server sent Ligpit somewhere else".to_string())
    } else {
        UpdateError::Offline
    }
}

async fn fetch_manifest(
    url: &Url,
    policy: &UpdatePolicy,
    allow_local: bool,
) -> Result<Option<String>, UpdateError> {
    if !check_endpoint_allowed(url, allow_local) {
        return Err(UpdateError::Unavailable);
    }
    let client = manifest_client(policy, allow_local)?;
    let mut response = client
        .get(url.clone())
        .header("accept", "application/json")
        .send()
        .await
        .map_err(|error| network_error(&error))?;
    if response.status() == reqwest::StatusCode::NO_CONTENT {
        return Ok(None);
    }
    if !response.status().is_success() {
        return Err(UpdateError::Offline);
    }
    if let Some(length) = response.content_length() {
        if length > policy.max_manifest_bytes as u64 {
            return Err(UpdateError::BadFile(
                "the update list is too large".to_string(),
            ));
        }
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| network_error(&error))?
    {
        if bytes.len().saturating_add(chunk.len()) > policy.max_manifest_bytes {
            return Err(UpdateError::BadFile(
                "the update list is too large".to_string(),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| UpdateError::BadFile("the update list is not readable".to_string()))
}

fn update_builder<R: Runtime>(
    app: &AppHandle<R>,
    opts: &CheckOptions<'_>,
) -> Result<tauri_plugin_updater::Updater, UpdateError> {
    let endpoint = Url::parse(opts.endpoint).map_err(|_| UpdateError::Unavailable)?;
    if !check_endpoint_allowed(&endpoint, opts.allow_local) {
        return Err(UpdateError::Unavailable);
    }
    let mut builder = app
        .updater_builder()
        .pubkey(opts.pubkey.to_string())
        .endpoints(vec![endpoint])
        .map_err(|_| UpdateError::Unavailable)?
        .no_proxy()
        // Only the Windows installer reads this. It goes after the arguments
        // the new Ligpit is started with.
        .installer_args([crate::login_start::SHOWN_START_ARG]);
    if let Some(path) = opts.executable_path {
        builder = builder.executable_path(path);
    }
    builder.build().map_err(|_| UpdateError::Unavailable)
}

fn date_from_manifest(value: &Value, fallback: &str) -> String {
    value
        .get("pub_date")
        .and_then(Value::as_str)
        .and_then(|text| text.get(..10))
        .filter(|date| {
            date.len() == 10
                && date.as_bytes()[4] == b'-'
                && date.as_bytes()[7] == b'-'
                && date.bytes().enumerate().all(|(index, byte)| {
                    if index == 4 || index == 7 {
                        byte == b'-'
                    } else {
                        byte.is_ascii_digit()
                    }
                })
        })
        .map(str::to_string)
        .unwrap_or_else(|| fallback.to_string())
}

fn release_from_raw<R: Runtime>(
    app: &AppHandle<R>,
    opts: &CheckOptions<'_>,
    raw_json: Value,
    fallback_date: &str,
) -> Result<Option<FoundRelease>, UpdateError> {
    if let Some(notes) = raw_json.get("notes").and_then(Value::as_str) {
        if notes.len() > opts.policy.max_notes_bytes {
            return Err(UpdateError::BadFile("the notes are too long".to_string()));
        }
    }
    let updater = update_builder(app, opts)?;
    let update = updater
        .restore_update(raw_json.clone())
        .map_err(|error| UpdateError::BadFile(error.to_string()))?;
    let Some(update) = update else {
        return Ok(None);
    };
    validate_download_url(&update.download_url, opts.allow_local)?;
    let date = date_from_manifest(&raw_json, fallback_date);
    let notes = update.body.clone().unwrap_or_default();
    if notes.len() > opts.policy.max_notes_bytes {
        return Err(UpdateError::BadFile("the notes are too long".to_string()));
    }
    Ok(Some(FoundRelease {
        version: update.version.clone(),
        date,
        notes,
        raw_json,
    }))
}

/// Fetches the fixed manifest with a size and time limit and asks the updater
/// plugin to select the platform entry for this app version. A broken, huge or
/// redirected manifest is refused; an equal or older version is `Newest`.
pub async fn check_for_update<R: Runtime>(
    app: &AppHandle<R>,
    opts: &CheckOptions<'_>,
    today: &str,
) -> Result<CheckOutcome, UpdateError> {
    let url = Url::parse(opts.endpoint).map_err(|_| UpdateError::Unavailable)?;
    let Some(text) = fetch_manifest(&url, opts.policy, opts.allow_local).await? else {
        return Ok(CheckOutcome::Newest);
    };
    let raw_json: Value = serde_json::from_str(&text)
        .map_err(|_| UpdateError::BadFile("the update list is not valid JSON".to_string()))?;
    match release_from_raw(app, opts, raw_json, today)? {
        Some(release) => Ok(CheckOutcome::Found(release)),
        None => Ok(CheckOutcome::Newest),
    }
}

fn check_reply(result: &str, release: Option<FoundRelease>, at: Option<String>) -> CheckReply {
    CheckReply {
        attempted: result != "skipped" && result != "unavailable",
        result: result.to_string(),
        release: release.map(|release| release.view()),
        at,
    }
}

/// The lowest gate before any update request. Daily checks read the saved
/// setting first; a missing, damaged or unreadable setting and an unset key
/// mean off, so no request can leave. An explicit Check now is allowed while
/// the switch is off, but not while the key is unset.
pub async fn run_check<R: Runtime>(
    app: &AppHandle<R>,
    app_data: &Path,
    reason: CheckReason,
    pubkey: Option<&str>,
    today: &str,
    now_iso: &str,
    opts: &CheckOptions<'_>,
) -> CheckReply {
    run_check_raw(app, app_data, reason, pubkey, today, now_iso, opts)
        .await
        .0
}

/// Runs the gated check and also returns the raw verified manifest value so
/// the command can remember which release a later download may use.
pub async fn run_check_raw<R: Runtime>(
    app: &AppHandle<R>,
    app_data: &Path,
    reason: CheckReason,
    pubkey: Option<&str>,
    today: &str,
    now_iso: &str,
    opts: &CheckOptions<'_>,
) -> (CheckReply, Option<Value>) {
    let Some(pubkey) = pubkey else {
        return (
            check_reply(
                if reason == CheckReason::Daily {
                    "skipped"
                } else {
                    "unavailable"
                },
                None,
                None,
            ),
            None,
        );
    };
    match reason {
        CheckReason::Daily => {
            match settings::read_settings(app_data) {
                Ok(saved) if saved.updates_checking => {}
                _ => return (check_reply("skipped", None, None), None),
            }
            let allowed = settings::update_settings(app_data, |saved| {
                if !saved.updates_checking {
                    return false;
                }
                match saved.updates_last_attempt_day.as_deref() {
                    Some(last) if today == last => false,
                    Some(last) if today < last => {
                        // The clock was turned back past a saved day. Write
                        // today's day and try again tomorrow, not today.
                        saved.updates_last_attempt_day = Some(today.to_string());
                        false
                    }
                    _ => {
                        saved.updates_last_attempt_day = Some(today.to_string());
                        true
                    }
                }
            });
            if !matches!(allowed, Ok((_, true))) {
                return (check_reply("skipped", None, None), None);
            }
        }
        CheckReason::Now => {
            let _ = settings::update_settings(app_data, |saved| {
                saved.updates_last_attempt_day = Some(today.to_string());
            });
        }
    }
    let opts = CheckOptions {
        pubkey,
        endpoint: opts.endpoint,
        allow_local: opts.allow_local,
        policy: opts.policy,
        executable_path: opts.executable_path,
    };
    let outcome = check_for_update(app, &opts, today).await;
    if reason == CheckReason::Daily {
        let still_on = settings::read_settings(app_data)
            .map(|saved| saved.updates_checking)
            .unwrap_or(false);
        if !still_on {
            // The switch was turned off while the look was out. No slip.
            return (check_reply("skipped", None, None), None);
        }
    }
    match outcome {
        Ok(CheckOutcome::Found(release)) => {
            let _ = settings::update_settings(app_data, |saved| {
                saved.updates_last_checked = Some(now_iso.to_string());
            });
            let raw = release.raw_json.clone();
            (
                check_reply("found", Some(release), Some(now_iso.to_string())),
                Some(raw),
            )
        }
        Ok(CheckOutcome::Newest) => {
            let _ = settings::update_settings(app_data, |saved| {
                saved.updates_last_checked = Some(now_iso.to_string());
            });
            (check_reply("newest", None, Some(now_iso.to_string())), None)
        }
        Err(error) => {
            #[cfg(feature = "update-trial")]
            eprintln!("update trial: look failed: {error}");
            #[cfg(not(feature = "update-trial"))]
            let _ = &error;
            (check_reply("failed", None, None), None)
        }
    }
}

/// Wakes a pending future every 100 ms without needing a direct runtime
/// timer dependency, and stops at once when dropped.
struct PollTicker {
    state: Arc<TickerState>,
    handle: Option<std::thread::JoinHandle<()>>,
}

struct TickerState {
    stop: std::sync::Mutex<bool>,
    changed: std::sync::Condvar,
    waker: std::sync::Mutex<Option<Waker>>,
}

impl PollTicker {
    fn start() -> Self {
        let state = Arc::new(TickerState {
            stop: std::sync::Mutex::new(false),
            changed: std::sync::Condvar::new(),
            waker: std::sync::Mutex::new(None),
        });
        let thread_state = Arc::clone(&state);
        let handle = std::thread::Builder::new()
            .name("ligpit-update-poll".to_string())
            .spawn(move || loop {
                let stopped = {
                    let guard = thread_state
                        .stop
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if *guard {
                        break;
                    }
                    let (guard, _) = thread_state
                        .changed
                        .wait_timeout(guard, Duration::from_millis(100))
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    *guard
                };
                if stopped {
                    break;
                }
                let waker = thread_state
                    .waker
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take();
                if let Some(waker) = waker {
                    waker.wake();
                }
            })
            .ok();
        Self { state, handle }
    }

    fn watch(&self, context: &mut Context<'_>) {
        *self
            .state
            .waker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(context.waker().clone());
    }
}

impl Drop for PollTicker {
    fn drop(&mut self) {
        *self
            .state
            .stop
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = true;
        self.state.changed.notify_all();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

async fn poll_with_ticks<F: std::future::Future>(
    future: F,
    ticker: &PollTicker,
    mut on_tick: impl FnMut() -> Result<(), UpdateError>,
) -> Result<F::Output, UpdateError> {
    let mut future = std::pin::pin!(future);
    std::future::poll_fn(|context| {
        ticker.watch(context);
        if let Poll::Ready(value) = future.as_mut().poll(context) {
            return Poll::Ready(Ok(value));
        }
        match on_tick() {
            Ok(()) => Poll::Pending,
            Err(error) => Poll::Ready(Err(error)),
        }
    })
    .await
}

/// Downloads and checks the package for a release already chosen by the core.
/// Nothing is written to the app folder here; the caller atomically stores the
/// verified bytes. The signature and signed version are checked with the
/// plugin before returning any bytes.
pub async fn download_release<R: Runtime>(
    app: &AppHandle<R>,
    opts: &CheckOptions<'_>,
    raw_json: &Value,
    today: &str,
    cancel: Arc<AtomicBool>,
    mut on_progress: impl FnMut(u64, Option<u64>),
) -> Result<(FoundRelease, Vec<u8>), UpdateError> {
    let release =
        release_from_raw(app, opts, raw_json.clone(), today)?.ok_or(UpdateError::NoUpdate)?;
    let updater = update_builder(app, opts)?;
    let update: Update = updater
        .restore_update(raw_json.clone())
        .map_err(|error| UpdateError::BadFile(error.to_string()))?
        .ok_or(UpdateError::NoUpdate)?;
    validate_download_url(&update.download_url, opts.allow_local)?;
    let client = download_client(opts.policy, opts.allow_local)?;
    let silence = opts.policy.download_timeout;
    let waiting_started = Instant::now();
    let ticker = PollTicker::start();
    let send_result = poll_with_ticks(
        client
            .get(update.download_url.clone())
            .header("accept", "application/octet-stream")
            .send(),
        &ticker,
        || {
            if cancel.load(Ordering::SeqCst) {
                Err(UpdateError::Stopped)
            } else if waiting_started.elapsed() >= silence {
                Err(UpdateError::Offline)
            } else {
                Ok(())
            }
        },
    )
    .await?;
    let mut response = send_result.map_err(|error| network_error(&error))?;
    if !response.status().is_success() {
        return Err(UpdateError::Offline);
    }
    let total = response.content_length();
    if let Some(length) = total {
        if length > opts.policy.max_update_bytes {
            return Err(UpdateError::BadFile(
                "the download is too large".to_string(),
            ));
        }
    }
    let mut bytes: Vec<u8> = Vec::new();
    let mut received: u64 = 0;
    let mut last_byte = Instant::now();
    loop {
        let next_result = poll_with_ticks(response.chunk(), &ticker, || {
            if cancel.load(Ordering::SeqCst) {
                Err(UpdateError::Stopped)
            } else if last_byte.elapsed() >= silence {
                Err(UpdateError::Offline)
            } else {
                Ok(())
            }
        })
        .await?;
        let Some(chunk) = next_result.map_err(|error| network_error(&error))? else {
            break;
        };
        if cancel.load(Ordering::SeqCst) {
            return Err(UpdateError::Stopped);
        }
        last_byte = Instant::now();
        received = received.saturating_add(chunk.len() as u64);
        if received > opts.policy.max_update_bytes {
            return Err(UpdateError::BadFile(
                "the download is too large".to_string(),
            ));
        }
        bytes.extend_from_slice(&chunk);
        on_progress(received, total);
    }
    if cancel.load(Ordering::SeqCst) {
        return Err(UpdateError::Stopped);
    }
    update
        .verify(&bytes)
        .map_err(|_| UpdateError::BadFile("the signature is not right".to_string()))?;
    Ok((release, bytes))
}

pub fn updates_dir(app_data: &Path) -> PathBuf {
    app_data.join("updates")
}

pub fn pending_meta_path(app_data: &Path) -> PathBuf {
    updates_dir(app_data).join("pending.json")
}

pub fn pending_pkg_path(app_data: &Path) -> PathBuf {
    updates_dir(app_data).join("pending.pkg")
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PendingMeta {
    version: String,
    date: String,
    notes: String,
    raw_json: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    package_bytes: Option<u64>,
}

fn prepare_updates_dir(app_data: &Path) -> Result<(), UpdateError> {
    let dir = updates_dir(app_data);
    match fsops::entry_kind_no_follow(&dir) {
        Ok(Some(fsops::EntryKind::Dir)) => {}
        Ok(Some(fsops::EntryKind::Link)) | Ok(Some(_)) => return Err(UpdateError::Storage),
        Ok(None) => {
            fs::create_dir_all(&dir).map_err(|error| file_error(&error))?;
        }
        Err(error) => return Err(file_error(&error)),
    }
    let _ = fsops::set_private_dir_permissions(&dir);
    Ok(())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), UpdateError> {
    let parent = path.parent().ok_or(UpdateError::Storage)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("pending");
    let temp = parent.join(format!(
        ".{name}.part-{}-{:016x}",
        std::process::id(),
        rand::random::<u64>()
    ));
    let result = (|| -> Result<(), UpdateError> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|error| file_error(&error))?;
        file.write_all(bytes).map_err(|error| file_error(&error))?;
        file.sync_all().map_err(|error| file_error(&error))?;
        drop(file);
        fs::rename(&temp, path).map_err(|error| file_error(&error))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Saves a verified package and its safe metadata in the app's own folder.
pub fn save_cached(
    app_data: &Path,
    release: &FoundRelease,
    bytes: &[u8],
    policy: &UpdatePolicy,
) -> Result<CachedUpdate, UpdateError> {
    if bytes.len() as u64 > policy.max_update_bytes || release.notes.len() > policy.max_notes_bytes
    {
        return Err(UpdateError::BadFile("the update is too large".to_string()));
    }
    prepare_updates_dir(app_data)?;
    let meta = PendingMeta {
        version: release.version.clone(),
        date: release.date.clone(),
        notes: release.notes.clone(),
        raw_json: release.raw_json.clone(),
        package_bytes: Some(bytes.len() as u64),
    };
    let meta_bytes = serde_json::to_vec_pretty(&meta)
        .map_err(|_| UpdateError::BadFile("the update details are not valid".to_string()))?;
    let package_path = pending_pkg_path(app_data);
    let meta_path = pending_meta_path(app_data);
    let previous_pkg = match fsops::entry_kind_no_follow(&package_path) {
        Ok(Some(fsops::EntryKind::File)) => fs::read(&package_path).ok(),
        _ => None,
    };
    write_atomic(&package_path, bytes)?;
    if let Err(error) = write_atomic(&meta_path, &meta_bytes) {
        match previous_pkg {
            Some(previous) => {
                let _ = write_atomic(&package_path, &previous);
            }
            None => {
                let _ = fs::remove_file(&package_path);
            }
        }
        return Err(error);
    }
    Ok(CachedUpdate {
        version: release.version.clone(),
        date: release.date.clone(),
        notes: release.notes.clone(),
        raw_json: release.raw_json.clone(),
    })
}

/// Reads the saved update details. Damaged, too-large or incomplete cached
/// updates are thrown away.
pub fn load_cached_meta(app_data: &Path, policy: &UpdatePolicy) -> Option<CachedUpdate> {
    let meta_path = pending_meta_path(app_data);
    let pkg_path = pending_pkg_path(app_data);
    match fsops::entry_kind_no_follow(&meta_path) {
        Ok(Some(fsops::EntryKind::File)) => {}
        Ok(None) => return None,
        _ => {
            remove_cached(app_data);
            return None;
        }
    }
    let meta_bytes = fs::read(&meta_path).ok()?;
    if meta_bytes.len() > policy.max_manifest_bytes.saturating_add(4096) {
        remove_cached(app_data);
        return None;
    }
    let meta: PendingMeta = match serde_json::from_slice(&meta_bytes) {
        Ok(meta) => meta,
        Err(_) => {
            remove_cached(app_data);
            return None;
        }
    };
    if !matches!(
        fsops::entry_kind_no_follow(&pkg_path),
        Ok(Some(fsops::EntryKind::File))
    ) {
        remove_cached(app_data);
        return None;
    }
    let pkg_meta = match fs::symlink_metadata(&pkg_path) {
        Ok(meta) => meta,
        Err(_) => {
            remove_cached(app_data);
            return None;
        }
    };
    if !pkg_meta.is_file() || pkg_meta.len() == 0 || pkg_meta.len() > policy.max_update_bytes {
        remove_cached(app_data);
        return None;
    }
    if meta
        .package_bytes
        .is_some_and(|expected| expected != pkg_meta.len())
    {
        remove_cached(app_data);
        return None;
    }
    if meta.notes.len() > policy.max_notes_bytes {
        remove_cached(app_data);
        return None;
    }
    Some(CachedUpdate {
        version: meta.version,
        date: meta.date,
        notes: meta.notes,
        raw_json: meta.raw_json,
    })
}

pub fn remove_cached(app_data: &Path) {
    let dir = updates_dir(app_data);
    if !matches!(
        fsops::entry_kind_no_follow(&dir),
        Ok(Some(fsops::EntryKind::Dir))
    ) {
        return;
    }
    let _ = fs::remove_file(pending_meta_path(app_data));
    let _ = fs::remove_file(pending_pkg_path(app_data));
    // Only succeeds when the folder is empty, so a kept partial file stays.
    let _ = fs::remove_dir(&dir);
}

/// Removes temporary files left by a save that was interrupted when Ligpit
/// closed, and drops a half-saved pair when only one of the two files exists.
/// A complete kept package and its details are left alone.
pub fn cleanup_partial_saves(app_data: &Path) {
    let dir = updates_dir(app_data);
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(".pending.") && name.contains(".part-") {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    let pkg = pending_pkg_path(app_data);
    let meta = pending_meta_path(app_data);
    let is_file = |path: &Path| {
        matches!(
            fsops::entry_kind_no_follow(path),
            Ok(Some(fsops::EntryKind::File))
        )
    };
    if is_file(&pkg) != is_file(&meta) {
        let _ = fs::remove_file(&pkg);
        let _ = fs::remove_file(&meta);
    }
}

fn clear_next_open_setting(app_data: &Path) {
    if settings::read_settings(app_data)
        .ok()
        .is_some_and(|settings| settings.updates_next_open)
    {
        let _ = settings::update_settings(app_data, |settings| {
            settings.updates_next_open = false;
        });
    }
}

pub fn discard_cached(app_data: &Path) {
    remove_cached(app_data);
    clear_next_open_setting(app_data);
}

/// Verifies a saved update again with the built-in public key. Any missing,
/// incomplete or changed file returns an error and is thrown away.
pub fn prepare_cached_install<R: Runtime>(
    app: &AppHandle<R>,
    opts: &CheckOptions<'_>,
    app_data: &Path,
    policy: &UpdatePolicy,
) -> Result<PreparedInstall, UpdateError> {
    let Some(cached) = load_cached_meta(app_data, policy) else {
        remove_cached(app_data);
        return Err(UpdateError::BadFile(
            "the saved update is incomplete".to_string(),
        ));
    };
    let bytes = fs::read(pending_pkg_path(app_data)).map_err(|_| {
        remove_cached(app_data);
        UpdateError::BadFile("the saved update is incomplete".to_string())
    })?;
    if bytes.len() as u64 > policy.max_update_bytes {
        discard_cached(app_data);
        return Err(UpdateError::BadFile("the update is too large".to_string()));
    }
    let updater = update_builder(app, opts)?;
    let update = match updater.restore_update(cached.raw_json.clone()) {
        Ok(Some(update)) => update,
        _ => {
            discard_cached(app_data);
            return Err(UpdateError::BadFile(
                "the saved update is not valid".to_string(),
            ));
        }
    };
    validate_download_url(&update.download_url, opts.allow_local).map_err(|_| {
        discard_cached(app_data);
        UpdateError::BadFile("the saved update address is not safe".to_string())
    })?;
    if update.verify(&bytes).is_err() {
        discard_cached(app_data);
        return Err(UpdateError::BadFile(
            "the saved update signature is not right".to_string(),
        ));
    }
    Ok(PreparedInstall {
        release: cached,
        bytes,
    })
}

pub fn mark_installed(app_data: &Path, version: &str, date: &str) -> Result<(), UpdateError> {
    settings::update_settings(app_data, |settings| {
        settings.updates_installed = Some(InstalledUpdate {
            version: version.to_string(),
            date: date.to_string(),
        });
        settings.updates_install_started = None;
        settings.updates_next_open = false;
    })
    .map(|_| ())
    .map_err(settings_error)
}

/// Longest an installer is taken to be still at work once it was started.
const INSTALLER_AT_WORK_SECS: u64 = 180;

fn unix_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_secs() as i64)
        .unwrap_or(0)
}

/// Saves when the installer was started, so that an old copy opened meanwhile
/// does not call the update unfinished.
pub fn note_installer_started(app_data: &Path) -> Result<(), UpdateError> {
    settings::update_settings(app_data, |settings| {
        settings.updates_install_started = Some(unix_seconds());
    })
    .map(|_| ())
    .map_err(settings_error)
}

/// Only on Windows does the installer go on after Ligpit has closed, where an
/// old copy can be opened beside it. On macOS the install is Ligpit's own work.
fn installer_may_run(started: Option<i64>, now: i64, windows: bool) -> bool {
    windows && started.is_some_and(|started| now.abs_diff(started) < INSTALLER_AT_WORK_SECS)
}

/// Removes the marker and puts the next-open choice back after an installer
/// could not start. The app keeps its folder and papers.
pub fn unmark_installed(app_data: &Path, restore_next_open: bool) -> Result<(), UpdateError> {
    settings::update_settings(app_data, |settings| {
        settings.updates_installed = None;
        settings.updates_install_started = None;
        if restore_next_open {
            settings.updates_next_open = true;
        }
    })
    .map(|_| ())
    .map_err(settings_error)
}

pub fn ack_installed(app_data: &Path) -> Result<(), UpdateError> {
    if settings::read_settings(app_data)
        .ok()
        .is_none_or(|settings| settings.updates_installed.is_none())
    {
        return Ok(());
    }
    settings::update_settings(app_data, |settings| {
        settings.updates_installed = None;
        settings.updates_install_started = None;
    })
    .map(|_| ())
    .map_err(settings_error)
}

#[cfg(target_os = "macos")]
fn writable_probe(dir: &Path) -> bool {
    for _ in 0..16 {
        let name = format!(
            ".ligpit-update-probe-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        );
        let path = dir.join(name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => {
                drop(file);
                let _ = fs::remove_file(&path);
                return true;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return false,
        }
    }
    false
}

/// Pure path and permission decision behind the macOS replace check, so the
/// four cases (not Applications, disk image, translocation, not writable) can
/// each be tested without a real install.
pub fn mac_path_rules(
    exe: &Path,
    trial: bool,
    is_real_dir: bool,
    is_symlink: bool,
    writable: bool,
) -> bool {
    if !is_real_dir || is_symlink {
        return false;
    }
    let Some(contents) = exe.parent() else {
        return false;
    };
    if contents.file_name().and_then(|name| name.to_str()) != Some("MacOS") {
        return false;
    }
    let Some(contents_dir) = contents.parent() else {
        return false;
    };
    if contents_dir.file_name().and_then(|name| name.to_str()) != Some("Contents") {
        return false;
    }
    let Some(bundle) = contents_dir.parent() else {
        return false;
    };
    if bundle.extension().and_then(|ext| ext.to_str()) != Some("app") {
        return false;
    }
    let text = bundle.to_string_lossy();
    if text.contains("AppTranslocation") || text.starts_with("/Volumes/") {
        return false;
    }
    let Some(parent) = bundle.parent() else {
        return false;
    };
    if !trial && (parent != Path::new("/Applications") || !text.starts_with("/Applications/")) {
        return false;
    }
    writable
}

pub fn mac_replaceable_with(exe: &Path, trial: bool, writable: impl FnOnce(&Path) -> bool) -> bool {
    let Some(contents) = exe.parent() else {
        return false;
    };
    let Some(contents_dir) = contents.parent() else {
        return false;
    };
    let Some(bundle) = contents_dir.parent() else {
        return false;
    };
    let meta = match fs::symlink_metadata(bundle) {
        Ok(meta) => meta,
        Err(_) => return false,
    };
    let parent = match bundle.parent() {
        Some(parent) => parent,
        None => return false,
    };
    mac_path_rules(
        exe,
        trial,
        meta.is_dir(),
        meta.file_type().is_symlink(),
        writable(parent),
    )
}

pub fn replaceable_here(exe: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        mac_replaceable_with(exe, cfg!(feature = "update-trial"), writable_probe)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = exe;
        true
    }
}

pub fn current_replaceable() -> bool {
    match std::env::current_exe() {
        Ok(exe) => replaceable_here(&exe),
        Err(_) => false,
    }
}

/// An install mark that says nothing any more: neither this copy nor a newer one.
fn is_stale_mark(installed: &InstalledUpdate, current_version: &str) -> bool {
    installed.version != current_version && !is_newer_version(&installed.version, current_version)
}

pub fn snapshot<R: Runtime>(
    app: &AppHandle<R>,
    app_data: &Path,
    pubkey: Option<&str>,
    today: &str,
    exe_override: Option<&Path>,
) -> UpdateSnapshot {
    cleanup_partial_saves(app_data);
    let current_version = app.package_info().version.to_string();
    let platform = if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "other"
    }
    .to_string();
    let can_replace = match exe_override {
        Some(exe) => replaceable_here(exe),
        None => current_replaceable(),
    };
    let available = pubkey.is_some();
    let mut settings = match settings::read_settings(app_data) {
        Ok(settings) => settings,
        Err(_) => {
            return UpdateSnapshot {
                checking: false,
                asked: false,
                last_checked: None,
                last_attempt_day: None,
                first_opened_day: None,
                installed: None,
                unfinished: None,
                cached: None,
                next_open: false,
                current_version,
                platform,
                available,
                can_replace,
            }
        }
    };
    let needs_settings_write = settings.updates_first_opened_day.is_none()
        || settings
            .updates_first_opened_day
            .as_deref()
            .is_some_and(|day| day > today)
        || settings
            .updates_last_attempt_day
            .as_deref()
            .is_some_and(|day| day > today)
        || settings
            .updates_installed
            .as_ref()
            .is_some_and(|installed| is_stale_mark(installed, &current_version));
    if needs_settings_write {
        if let Ok((saved, _)) = settings::update_settings(app_data, |saved| {
            let mut changed = false;
            match saved.updates_first_opened_day.as_deref() {
                None => {
                    saved.updates_first_opened_day = Some(today.to_string());
                    changed = true;
                }
                Some(day) if day > today => {
                    saved.updates_first_opened_day = Some(today.to_string());
                    changed = true;
                }
                _ => {}
            }
            if saved
                .updates_last_attempt_day
                .as_deref()
                .is_some_and(|day| day > today)
            {
                saved.updates_last_attempt_day = Some(today.to_string());
                changed = true;
            }
            if saved
                .updates_installed
                .as_ref()
                .is_some_and(|installed| is_stale_mark(installed, &current_version))
            {
                saved.updates_installed = None;
                changed = true;
            }
            changed
        }) {
            settings = saved;
        }
    }
    let had_cached_files =
        pending_meta_path(app_data).is_file() || pending_pkg_path(app_data).is_file();
    let cached = load_cached_meta(app_data, &UpdatePolicy::default())
        .filter(|cached| is_newer_version(&cached.version, &current_version));
    if cached.is_none() && (had_cached_files || settings.updates_next_open) {
        discard_cached(app_data);
        settings.updates_next_open = false;
    }
    let next_open = settings.updates_next_open && cached.is_some();
    let installer_at_work = installer_may_run(
        settings.updates_install_started,
        unix_seconds(),
        cfg!(windows),
    );
    UpdateSnapshot {
        checking: settings.updates_checking && available,
        asked: settings.updates_asked,
        last_checked: settings.updates_last_checked,
        last_attempt_day: settings.updates_last_attempt_day,
        first_opened_day: settings.updates_first_opened_day,
        unfinished: settings.updates_installed.clone().filter(|installed| {
            !installer_at_work && is_newer_version(&installed.version, &current_version)
        }),
        installed: settings
            .updates_installed
            .filter(|installed| installed.version == current_version),
        cached: cached.map(|cached| CachedView {
            version: cached.version,
            date: cached.date,
            notes: cached.notes,
        }),
        next_open,
        current_version,
        platform,
        available,
        can_replace,
    }
}

/// Saves the one-question answer. A damaged or unreadable settings file is
/// left alone and the update stays off.
pub fn save_answer(app_data: &Path, yes: bool) -> Result<Settings, UpdateError> {
    let (settings, _) = settings::update_settings(app_data, |settings| {
        settings.updates_asked = true;
        settings.updates_checking = yes;
    })
    .map_err(settings_error)?;
    Ok(settings)
}

pub fn save_checking(app_data: &Path, on: bool) -> Result<Settings, UpdateError> {
    let (settings, _) = settings::update_settings(app_data, |settings| {
        settings.updates_asked = true;
        settings.updates_checking = on;
    })
    .map_err(settings_error)?;
    Ok(settings)
}

pub fn mark_asked(app_data: &Path) -> Result<Settings, UpdateError> {
    let settings = settings::read_settings(app_data).map_err(settings_error)?;
    if settings.updates_asked {
        return Ok(settings);
    }
    let (settings, _) = settings::update_settings(app_data, |settings| {
        settings.updates_asked = true;
    })
    .map_err(settings_error)?;
    Ok(settings)
}

pub fn set_next_open(app_data: &Path, next_open: bool) -> Result<(), UpdateError> {
    if next_open && load_cached_meta(app_data, &UpdatePolicy::default()).is_none() {
        return Err(UpdateError::NoUpdate);
    }
    settings::update_settings(app_data, |settings| {
        settings.updates_next_open = next_open;
    })
    .map(|_| ())
    .map_err(settings_error)
}

pub enum NextOpenPrepared {
    NotSet,
    Discarded,
    Ready(PreparedInstall),
}

pub fn prepare_next_open<R: Runtime>(
    app: &AppHandle<R>,
    opts: &CheckOptions<'_>,
    app_data: &Path,
    policy: &UpdatePolicy,
) -> NextOpenPrepared {
    let settings = match settings::read_settings(app_data) {
        Ok(settings) => settings,
        Err(_) => return NextOpenPrepared::NotSet,
    };
    if !settings.updates_next_open {
        return NextOpenPrepared::NotSet;
    }
    let current_version = app.package_info().version.to_string();
    match load_cached_meta(app_data, policy) {
        None => {
            discard_cached(app_data);
            return NextOpenPrepared::Discarded;
        }
        Some(cached) if !is_newer_version(&cached.version, &current_version) => {
            // Ligpit was updated by hand to this version or a newer one; the
            // kept file is old news and is dropped without a word.
            discard_cached(app_data);
            return NextOpenPrepared::NotSet;
        }
        Some(_) => {}
    }
    match prepare_cached_install(app, opts, app_data, policy) {
        Ok(prepared) => NextOpenPrepared::Ready(prepared),
        Err(_) => {
            discard_cached(app_data);
            NextOpenPrepared::Discarded
        }
    }
}

/// Runs the plugin's platform install after the caller has saved the marker
/// and closed the app state. Kept separate so a test can prove that a wrong
/// signature never reaches this step.
pub fn install_prepared<R: Runtime>(
    app: &AppHandle<R>,
    opts: &CheckOptions<'_>,
    prepared: &PreparedInstall,
) -> Result<(), UpdateError> {
    let updater = update_builder(app, opts)?;
    let update = updater
        .restore_update(prepared.release.raw_json.clone())
        .map_err(|error| UpdateError::BadFile(error.to_string()))?
        .ok_or(UpdateError::NoUpdate)?;
    update
        .verify(&prepared.bytes)
        .map_err(|_| UpdateError::BadFile("the signature is not right".to_string()))?;
    update
        .install(&prepared.bytes)
        .map_err(|_| UpdateError::InstallFailed)
}

pub fn open_download_page_with<E>(open: impl FnOnce(&str) -> Result<(), E>) -> Result<(), E> {
    open(DOWNLOAD_PAGE)
}

#[cfg(test)]
mod q83_policy_tests {
    use super::*;

    fn parsed(value: &str) -> Url {
        Url::parse(value).expect("invented test address")
    }

    #[test]
    fn redirects_may_only_go_to_https_this_repo_standard_port_and_no_user_name() {
        let allowed = [
            "https://github.com/daydreamingprince/ligpit/releases/download/v1/Ligpit.tar.gz",
            "https://github.com/daydreamingprince/ligpit/releases/latest",
            "https://objects.githubusercontent.com/signed-path?token=invented",
            "https://release-assets.githubusercontent.com/path",
            "https://github-releases.githubusercontent.com/path",
        ];
        for address in allowed {
            assert!(
                redirect_allowed(&parsed(address), false),
                "should allow {address}"
            );
        }
        let refused = [
            "http://github.com/daydreamingprince/ligpit/releases/download/v1/pkg",
            "https://github.com:444/daydreamingprince/ligpit/releases/download/v1/pkg",
            "https://objects.githubusercontent.com:8443/path",
            "https://example.invalid/daydreamingprince/ligpit/releases/download/v1/pkg",
            "https://someone@github.com/daydreamingprince/ligpit/releases/download/v1/pkg",
            "https://someone:pass@github.com/daydreamingprince/ligpit/releases/download/v1/pkg",
            "https://github.com/daydreamingprince/other/releases/download/v1/pkg",
            "https://github.com/",
            "https://127.0.0.1:444/latest.json",
        ];
        for address in refused {
            assert!(
                !redirect_allowed(&parsed(address), false),
                "should refuse {address}"
            );
        }
        // The manual local trial never follows redirects at all.
        assert!(!redirect_allowed(
            &parsed("http://127.0.0.1:444/latest.json"),
            true
        ));
        assert!(!redirect_allowed(
            &parsed("https://github.com/daydreamingprince/ligpit/releases/latest"),
            true
        ));
    }

    #[test]
    fn download_page_is_only_the_fixed_repository_releases_page() {
        let mut opened = Vec::new();
        open_download_page_with(|url| {
            opened.push(url.to_string());
            Ok::<(), ()>(())
        })
        .expect("fixed address opens");
        assert_eq!(opened, vec![DOWNLOAD_PAGE]);
        assert_eq!(
            DOWNLOAD_PAGE,
            "https://github.com/daydreamingprince/ligpit/releases/latest"
        );
    }

    #[test]
    fn download_addresses_refuse_other_ports_and_user_names_but_allow_the_standard_port() {
        assert!(validate_download_url(
            &parsed("https://github.com/daydreamingprince/ligpit/releases/download/v1/pkg"),
            false
        )
        .is_ok());
        assert!(validate_download_url(
            &parsed("https://github.com:443/daydreamingprince/ligpit/releases/download/v1/pkg"),
            false
        )
        .is_ok());
        for address in [
            "https://github.com:444/daydreamingprince/ligpit/releases/download/v1/pkg",
            "https://github.com:8443/daydreamingprince/ligpit/releases/download/v1/pkg",
            "http://github.com/daydreamingprince/ligpit/releases/download/v1/pkg",
            "https://someone@github.com/daydreamingprince/ligpit/releases/download/v1/pkg",
            "https://example.invalid/daydreamingprince/ligpit/releases/download/v1/pkg",
        ] {
            assert!(
                validate_download_url(&parsed(address), false).is_err(),
                "should refuse {address}"
            );
        }
    }
}

#[cfg(test)]
mod installer_tests {
    use super::installer_may_run;

    #[test]
    fn an_installer_just_started_may_still_be_running_on_windows() {
        let now = 1_000_000;
        assert!(installer_may_run(Some(now), now, true));
        assert!(installer_may_run(Some(now - 179), now, true));
        // Long over, a clock set far back, or no start saved: it is not.
        assert!(!installer_may_run(Some(now - 180), now, true));
        assert!(!installer_may_run(Some(now + 3600), now, true));
        assert!(!installer_may_run(None, now, true));
        assert!(!installer_may_run(Some(now), now, false));
    }
}
