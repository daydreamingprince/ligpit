//! The window's narrow update commands. The page can never pass an address,
//! version or file path; every request, check and install uses values the core
//! already holds. Progress uses our own `update-progress` event with counts only.

use super::{AppState, CommandError};
use crate::updates::{
    self, CheckOptions, CheckReason, CheckReply, UpdateError, UpdatePolicy, UpdateProgressPayload,
    UpdateSnapshot,
};
use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};

/// In-memory state for one app run: the release a check found (never supplied
/// by the page) and the cancel switch for a download in progress.
#[derive(Default)]
pub struct UpdateRuntime {
    pending: Mutex<Option<Value>>,
    cancel: Mutex<Option<Arc<AtomicBool>>>,
}

impl UpdateRuntime {
    /// Takes the one download slot. A second press while a download is under
    /// way is refused and never touches the first download's cancel switch.
    fn begin_download(&self) -> Result<Arc<AtomicBool>, UpdateError> {
        let mut slot = self
            .cancel
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot.is_some() {
            return Err(UpdateError::Busy);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        *slot = Some(Arc::clone(&cancel));
        Ok(cancel)
    }

    pub(crate) fn stop_current(&self) {
        if let Some(cancel) = self
            .cancel
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
        {
            cancel.store(true, Ordering::SeqCst);
        }
    }

    /// Saves the package while this download still owns the slot. A Stop
    /// during the save must discard what was written instead of keeping it.
    fn commit_download(
        &self,
        cancel: &Arc<AtomicBool>,
        app_data: &std::path::Path,
        save: impl FnOnce() -> Result<(), UpdateError>,
    ) -> Result<(), UpdateError> {
        {
            let slot = self
                .cancel
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !slot
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, cancel))
                || cancel.load(Ordering::SeqCst)
            {
                return Err(UpdateError::Stopped);
            }
        }
        save()?;
        let slot = self
            .cancel
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !slot
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, cancel))
            || cancel.load(Ordering::SeqCst)
        {
            drop(slot);
            updates::remove_cached(app_data);
            return Err(UpdateError::Stopped);
        }
        Ok(())
    }

    /// Clears the slot only when it still belongs to this download.
    fn end_download(&self, cancel: &Arc<AtomicBool>) {
        let mut slot = self
            .cancel
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, cancel))
        {
            *slot = None;
        }
    }
}

fn today_local() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}

fn now_local() -> String {
    Local::now().to_rfc3339()
}

fn command_error(error: UpdateError) -> CommandError {
    CommandError::new(error.code(), &error.message())
}

fn local_options<'a>(
    pubkey: &'a str,
    endpoint: &'a str,
    policy: &'a UpdatePolicy,
) -> CheckOptions<'a> {
    CheckOptions {
        pubkey,
        endpoint,
        allow_local: cfg!(feature = "update-trial"),
        policy,
        executable_path: None,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NextOpenReply {
    /// `notSet`, `discarded`, `papersBusy`, `cannotReplace` or `installing`.
    pub status: String,
    pub release: Option<updates::ReleaseView>,
}

#[tauri::command]
pub fn update_state(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<UpdateSnapshot, CommandError> {
    let pubkey = updates::configured_public_key(&app);
    Ok(updates::snapshot(
        &app,
        &state.app_data_dir,
        pubkey.as_deref(),
        &today_local(),
        None,
    ))
}

#[tauri::command]
pub fn update_answer(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    yes: bool,
) -> Result<(), CommandError> {
    if updates::configured_public_key(&app).is_none() {
        return Err(command_error(UpdateError::Unavailable));
    }
    updates::save_answer(&state.app_data_dir, yes).map_err(command_error)?;
    Ok(())
}

#[tauri::command]
pub fn update_set_checking(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    on: bool,
) -> Result<(), CommandError> {
    if updates::configured_public_key(&app).is_none() {
        return Err(command_error(UpdateError::Unavailable));
    }
    updates::save_checking(&state.app_data_dir, on).map_err(command_error)?;
    Ok(())
}

#[tauri::command]
pub fn update_mark_asked(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<(), CommandError> {
    if updates::configured_public_key(&app).is_none() {
        return Err(command_error(UpdateError::Unavailable));
    }
    updates::mark_asked(&state.app_data_dir).map_err(command_error)?;
    Ok(())
}

async fn run_check_command(
    app: AppHandle,
    state: &Arc<AppState>,
    runtime: &UpdateRuntime,
    reason: CheckReason,
) -> Result<CheckReply, CommandError> {
    let pubkey = updates::configured_public_key(&app);
    let endpoint = updates::configured_endpoint();
    let policy = UpdatePolicy::default();
    let opts = local_options(pubkey.as_deref().unwrap_or(""), &endpoint, &policy);
    let (reply, raw) = updates::run_check_raw(
        &app,
        &state.app_data_dir,
        reason,
        pubkey.as_deref(),
        &today_local(),
        &now_local(),
        &opts,
    )
    .await;
    let mut pending = runtime
        .pending
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(raw) = raw {
        *pending = Some(raw);
    } else if reply.result == "newest" {
        *pending = None;
    }
    Ok(reply)
}

#[tauri::command]
pub async fn update_check_daily(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    runtime: State<'_, UpdateRuntime>,
) -> Result<CheckReply, CommandError> {
    let state = Arc::clone(&state);
    run_check_command(app, &state, &runtime, CheckReason::Daily).await
}

#[tauri::command]
pub async fn update_check_now(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    runtime: State<'_, UpdateRuntime>,
) -> Result<CheckReply, CommandError> {
    let state = Arc::clone(&state);
    run_check_command(app, &state, &runtime, CheckReason::Now).await
}

#[tauri::command]
pub async fn update_download(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    runtime: State<'_, UpdateRuntime>,
) -> Result<updates::ReleaseView, CommandError> {
    let state = Arc::clone(&state);
    let Some(pubkey) = updates::configured_public_key(&app) else {
        return Err(command_error(UpdateError::Unavailable));
    };
    if !updates::current_replaceable() {
        return Err(command_error(UpdateError::CannotReplace));
    }
    let cancel = runtime.begin_download().map_err(command_error)?;
    let endpoint = updates::configured_endpoint();
    let policy = UpdatePolicy::default();
    let opts = local_options(&pubkey, &endpoint, &policy);
    let result: Result<updates::ReleaseView, UpdateError> = async {
        let raw = {
            let existing = runtime
                .pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            match existing {
                Some(raw) => raw,
                None => {
                    // The kept file may have been thrown away when Ligpit
                    // opened. Pressing Download again looks first if needed.
                    let (reply, raw) = updates::run_check_raw(
                        &app,
                        &state.app_data_dir,
                        CheckReason::Now,
                        Some(&pubkey),
                        &today_local(),
                        &now_local(),
                        &opts,
                    )
                    .await;
                    match raw {
                        Some(raw) => raw,
                        None if reply.result == "failed" => return Err(UpdateError::Offline),
                        None => return Err(UpdateError::NoUpdate),
                    }
                }
            }
        };
        let emit_handle = app.clone();
        let (release, bytes) = updates::download_release(
            &app,
            &opts,
            &raw,
            &today_local(),
            Arc::clone(&cancel),
            |received, total| {
                let _ = emit_handle.emit(
                    updates::UPDATE_PROGRESS_EVENT,
                    UpdateProgressPayload { received, total },
                );
            },
        )
        .await?;
        if cancel.load(Ordering::SeqCst) {
            return Err(UpdateError::Stopped);
        }
        runtime.commit_download(&cancel, &state.app_data_dir, || {
            updates::save_cached(&state.app_data_dir, &release, &bytes, &policy).map(|_| ())
        })?;
        *runtime
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        Ok(release.view())
    }
    .await;
    runtime.end_download(&cancel);
    result.map_err(command_error)
}

#[tauri::command]
pub fn update_stop(runtime: State<'_, UpdateRuntime>) -> Result<(), CommandError> {
    runtime.stop_current();
    Ok(())
}

#[tauri::command]
pub fn update_choose_next_open(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<(), CommandError> {
    if updates::configured_public_key(&app).is_none() {
        return Err(command_error(UpdateError::Unavailable));
    }
    updates::set_next_open(&state.app_data_dir, true).map_err(command_error)
}

#[tauri::command]
pub fn update_clear_next_open(state: State<'_, Arc<AppState>>) -> Result<(), CommandError> {
    updates::set_next_open(&state.app_data_dir, false).map_err(command_error)
}

#[cfg(target_os = "macos")]
fn schedule_relaunch() -> bool {
    use std::process::Stdio;
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let args = updates::restart_arguments(std::env::args_os().skip(1));
    let pid = std::process::id().to_string();
    let script = "while kill -0 \"$1\" 2>/dev/null; do sleep 0.05; done; shift; exec \"$@\"";
    std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .arg("ligpit-update-relaunch")
        .arg(pid)
        .arg(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}

fn run_install(
    app: &AppHandle,
    state: &Arc<AppState>,
    prepared: &updates::PreparedInstall,
    opts: &CheckOptions<'_>,
    at_open: bool,
) -> Result<(), CommandError> {
    let install = |prepared: &updates::PreparedInstall| {
        if super::take_fail_next_update_install() {
            Err(UpdateError::InstallFailed)
        } else {
            updates::install_prepared(app, opts, prepared)
        }
    };
    let come_back = || show_again_after_failed_install(app);
    if at_open {
        run_install_at_open(app, state, prepared, install, come_back)
    } else {
        run_install_with(app, state, prepared, install, come_back)
    }
}

fn run_install_with<R: tauri::Runtime>(
    app: &AppHandle<R>,
    state: &Arc<AppState>,
    prepared: &updates::PreparedInstall,
    install: impl FnOnce(&updates::PreparedInstall) -> Result<(), UpdateError>,
    come_back: impl FnOnce(),
) -> Result<(), CommandError> {
    let result = run_install_with_relaunch(app, state, prepared, install, relaunch_now);
    if result.is_err() {
        come_back();
    }
    result
}

/// The install a person chose "for the next open". A failure here is not tried
/// again by itself: the download stays and the choice is theirs again.
fn run_install_at_open<R: tauri::Runtime>(
    app: &AppHandle<R>,
    state: &Arc<AppState>,
    prepared: &updates::PreparedInstall,
    install: impl FnOnce(&updates::PreparedInstall) -> Result<(), UpdateError>,
    come_back: impl FnOnce(),
) -> Result<(), CommandError> {
    let result = run_install_with(app, state, prepared, install, come_back);
    if result.is_err() {
        let _ = updates::set_next_open(&state.app_data_dir, false);
    }
    result
}

/// On Windows the updater hides every window and removes the notification-area
/// icon before it starts the installer. If the installer then does not start,
/// both have to be put back or Ligpit runs where nobody can see it.
fn show_again_after_failed_install(app: &AppHandle) {
    let was_shown = app
        .try_state::<crate::login_start::WindowVisibility>()
        .is_none_or(|visibility| visibility.is_shown());
    if was_shown {
        crate::single_instance::show_main_window(app);
    }
    if let Some(login) = app.try_state::<Arc<crate::login_start::LoginStart>>() {
        crate::login_start::sync_windows_tray(app, login.is_enabled().unwrap_or(false));
    }
}

fn relaunch_now() -> bool {
    #[cfg(target_os = "macos")]
    {
        schedule_relaunch()
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

fn run_install_with_relaunch<R: tauri::Runtime>(
    app: &AppHandle<R>,
    state: &Arc<AppState>,
    prepared: &updates::PreparedInstall,
    install: impl FnOnce(&updates::PreparedInstall) -> Result<(), UpdateError>,
    relaunch: impl FnOnce() -> bool,
) -> Result<(), CommandError> {
    let today = today_local();
    let root = state.session_opt().map(|session| session.root.clone());
    let restore_next_open = crate::settings::read_settings(&state.app_data_dir)
        .map(|settings| settings.updates_next_open)
        .unwrap_or(false);
    updates::mark_installed(&state.app_data_dir, &prepared.release.version, &today)
        .map_err(command_error)?;
    let _ = updates::note_installer_started(&state.app_data_dir);
    // Everything is saved before the Windows installer starts, and before the
    // bundle is swapped on macOS; close the Vault the same way Quit does.
    state.close_for_exit();
    updates::remove_cached(&state.app_data_dir);
    if let Err(error) = install(prepared) {
        let _ = updates::unmark_installed(&state.app_data_dir, restore_next_open);
        let restored_release = updates::FoundRelease {
            version: prepared.release.version.clone(),
            date: prepared.release.date.clone(),
            notes: prepared.release.notes.clone(),
            raw_json: prepared.release.raw_json.clone(),
        };
        let _ = updates::save_cached(
            &state.app_data_dir,
            &restored_release,
            &prepared.bytes,
            &UpdatePolicy::default(),
        );
        if let Some(root) = root {
            let _ = state.reopen_after_failed_install(&root);
        }
        return Err(command_error(error));
    }
    if !relaunch() {
        if let Some(root) = root {
            let _ = state.reopen_after_failed_install(&root);
        }
        return Err(CommandError::new(
            "openFailed",
            "Ligpit couldn't start itself again. Close and open it again.",
        ));
    }
    app.exit(0);
    Ok(())
}

#[tauri::command]
pub fn update_install(app: AppHandle, state: State<'_, Arc<AppState>>) -> Result<(), CommandError> {
    let state = Arc::clone(&state);
    if state.papers_busy() {
        return Err(command_error(UpdateError::PapersBusy));
    }
    let Some(pubkey) = updates::configured_public_key(&app) else {
        return Err(command_error(UpdateError::Unavailable));
    };
    let endpoint = updates::configured_endpoint();
    let policy = UpdatePolicy::default();
    let opts = local_options(&pubkey, &endpoint, &policy);
    let prepared = updates::prepare_cached_install(&app, &opts, &state.app_data_dir, &policy)
        .map_err(command_error)?;
    if !updates::current_replaceable() {
        return Err(command_error(UpdateError::CannotReplace));
    }
    run_install(&app, &state, &prepared, &opts, false)
}

#[tauri::command]
pub fn update_install_next_open(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<NextOpenReply, CommandError> {
    let state = Arc::clone(&state);
    let Some(pubkey) = updates::configured_public_key(&app) else {
        return Ok(NextOpenReply {
            status: "unavailable".to_string(),
            release: None,
        });
    };
    let endpoint = updates::configured_endpoint();
    let policy = UpdatePolicy::default();
    let opts = local_options(&pubkey, &endpoint, &policy);
    match updates::prepare_next_open(&app, &opts, &state.app_data_dir, &policy) {
        updates::NextOpenPrepared::NotSet => Ok(NextOpenReply {
            status: "notSet".to_string(),
            release: None,
        }),
        updates::NextOpenPrepared::Discarded => Ok(NextOpenReply {
            status: "discarded".to_string(),
            release: None,
        }),
        updates::NextOpenPrepared::Ready(prepared) => {
            let view = Some(prepared.release.view());
            if state.papers_busy() {
                return Ok(NextOpenReply {
                    status: "papersBusy".to_string(),
                    release: view,
                });
            }
            if !updates::current_replaceable() {
                return Ok(NextOpenReply {
                    status: "cannotReplace".to_string(),
                    release: view,
                });
            }
            run_install(&app, &state, &prepared, &opts, true)?;
            Ok(NextOpenReply {
                status: "installing".to_string(),
                release: view,
            })
        }
    }
}

#[tauri::command]
pub fn update_ack_installed(state: State<'_, Arc<AppState>>) -> Result<(), CommandError> {
    let _ = updates::ack_installed(&state.app_data_dir);
    Ok(())
}

#[tauri::command]
pub async fn update_open_download_page(app: AppHandle) -> Result<(), CommandError> {
    use tauri_plugin_opener::OpenerExt;

    updates::open_download_page_with(|url| {
        app.opener().open_url(url, None::<&str>).map_err(|_| {
            CommandError::new(
                "openFailed",
                "Couldn't open your browser. You can copy the address.",
            )
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings;

    fn mock_handle() -> tauri::AppHandle<tauri::test::MockRuntime> {
        let context = tauri::test::mock_context(tauri::test::noop_assets());
        tauri::test::mock_builder()
            .build(context)
            .expect("mock app")
            .handle()
            .clone()
    }

    #[test]
    fn stop_during_the_save_discards_the_just_saved_update() {
        use std::sync::mpsc;
        use std::sync::Condvar;
        use std::time::Duration;
        let runtime = Arc::new(UpdateRuntime::default());
        let cancel = runtime.begin_download().expect("slot");
        let temp = tempfile::tempdir().expect("temp");
        let app_data = temp.path().join("app-data");
        let save_runtime = Arc::clone(&runtime);
        let save_cancel = Arc::clone(&cancel);
        let save_dir = app_data.clone();
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let save_gate = Arc::clone(&gate);
        let (started_tx, started_rx) = mpsc::channel();
        let saver = std::thread::spawn(move || {
            save_runtime.commit_download(&save_cancel, &save_dir, || {
                let _ = started_tx.send(());
                let (lock, wake) = &*save_gate;
                let ready = lock.lock().unwrap_or_else(|p| p.into_inner());
                let (_ready, _) = wake
                    .wait_timeout_while(ready, Duration::from_secs(60), |open| !*open)
                    .unwrap_or_else(|p| p.into_inner());
                std::fs::create_dir_all(updates::updates_dir(&save_dir))
                    .map_err(|_| UpdateError::Storage)?;
                std::fs::write(updates::pending_meta_path(&save_dir), b"meta")
                    .map_err(|_| UpdateError::Storage)?;
                std::fs::write(updates::pending_pkg_path(&save_dir), b"package")
                    .map_err(|_| UpdateError::Storage)?;
                Ok(())
            })
        });
        started_rx
            .recv_timeout(Duration::from_secs(60))
            .expect("save started");
        let stop_runtime = Arc::clone(&runtime);
        let stopper = std::thread::spawn(move || stop_runtime.stop_current());
        for _ in 0..100 {
            if cancel.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        {
            let (lock, wake) = &*gate;
            *lock.lock().unwrap_or_else(|p| p.into_inner()) = true;
            wake.notify_all();
        }
        let result = saver.join().expect("saver joined");
        stopper.join().expect("stopper joined");
        assert!(
            matches!(result, Err(UpdateError::Stopped)),
            "a Stop during the save must stop: {result:?}"
        );
        assert!(!updates::pending_meta_path(&app_data).exists());
        assert!(!updates::pending_pkg_path(&app_data).exists());
        runtime.end_download(&cancel);
    }

    #[test]
    fn only_one_download_runs_and_ending_one_never_clears_another() {
        let runtime = UpdateRuntime::default();
        let first = runtime.begin_download().expect("first download");
        assert!(matches!(runtime.begin_download(), Err(UpdateError::Busy)));
        runtime.stop_current();
        assert!(first.load(Ordering::SeqCst));
        let other = Arc::new(AtomicBool::new(false));
        runtime.end_download(&other);
        {
            let slot = runtime
                .cancel
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let current = slot.as_ref().expect("first still owns the slot");
            assert!(Arc::ptr_eq(current, &first));
        }
        runtime.end_download(&first);
        assert!(runtime
            .cancel
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_none());
        let second = runtime.begin_download().expect("slot free again");
        assert!(!second.load(Ordering::SeqCst));
        runtime.end_download(&second);
    }

    #[test]
    fn failed_install_undoes_marker_keeps_cache_and_reopens_the_desk() {
        for restore_next_open in [false, true] {
            let temp = tempfile::tempdir().expect("temp");
            let vault = temp.path().join("vault");
            std::fs::create_dir_all(&vault).expect("vault folder");
            let app_data = temp.path().join("app-data");
            settings::write_settings(
                &app_data,
                &settings::Settings {
                    vault_path: Some(vault.clone()),
                    updates_checking: false,
                    updates_next_open: restore_next_open,
                    ..Default::default()
                },
            )
            .expect("settings");
            let state = Arc::new(AppState::new(
                &app_data,
                Arc::new(crate::ocr::UnavailableEngine),
            ));
            assert!(state.session_opt().is_some());
            let raw: Value = serde_json::from_str(
                "{\"version\":\"0.2.0\",\"pub_date\":\"2026-12-25T00:00:00Z\",\"notes\":\"Notes.\",\"platforms\":{}}",
            )
            .expect("json");
            let release = updates::CachedUpdate {
                version: "0.2.0".to_string(),
                date: "2026-12-25".to_string(),
                notes: "Notes.".to_string(),
                raw_json: raw.clone(),
            };
            let prepared = updates::PreparedInstall {
                release,
                bytes: b"signed package bytes".to_vec(),
            };
            updates::save_cached(
                &app_data,
                &updates::FoundRelease {
                    version: "0.2.0".to_string(),
                    date: "2026-12-25".to_string(),
                    notes: "Notes.".to_string(),
                    raw_json: raw,
                },
                &prepared.bytes,
                &UpdatePolicy::default(),
            )
            .expect("cache");
            let app = mock_handle();
            let error = run_install_with_relaunch(
                &app,
                &state,
                &prepared,
                |bundle| {
                    // Marker and saved cache are in place before the installer
                    // starts, the same order Windows needs.
                    let saved =
                        settings::read_settings(&app_data).expect("settings during install");
                    assert_eq!(
                        saved
                            .updates_installed
                            .as_ref()
                            .map(|item| item.version.as_str()),
                        Some(bundle.release.version.as_str())
                    );
                    assert!(!saved.updates_next_open);
                    assert!(!updates::pending_pkg_path(&app_data).exists());
                    Err(UpdateError::InstallFailed)
                },
                || panic!("relaunch must not run after an install failure"),
            )
            .expect_err("install fails");
            assert_eq!(error.code, "installFailed");
            let saved = settings::read_settings(&app_data).expect("settings after failure");
            assert_eq!(saved.updates_installed, None);
            assert_eq!(saved.updates_next_open, restore_next_open);
            assert_eq!(saved.vault_path, Some(vault.clone()));
            assert!(updates::pending_meta_path(&app_data).exists());
            assert_eq!(
                std::fs::read(updates::pending_pkg_path(&app_data)).expect("cache restored"),
                prepared.bytes
            );
            let session = state.session_opt().expect("desk reopened");
            assert_eq!(session.root, vault);
            assert_eq!(
                state.vault_status().state,
                crate::commands::VaultState::Ready
            );
        }
    }

    #[test]
    fn open_failed_is_only_returned_after_the_new_version_is_in_place() {
        let temp = tempfile::tempdir().expect("temp");
        let vault = temp.path().join("vault");
        std::fs::create_dir_all(&vault).expect("vault folder");
        let app_data = temp.path().join("app-data");
        settings::write_settings(
            &app_data,
            &settings::Settings {
                vault_path: Some(vault.clone()),
                updates_checking: false,
                updates_next_open: false,
                ..Default::default()
            },
        )
        .expect("settings");
        let state = Arc::new(AppState::new(
            &app_data,
            Arc::new(crate::ocr::UnavailableEngine),
        ));
        assert!(state.session_opt().is_some());
        let raw: Value = serde_json::from_str(
            "{\"version\":\"0.2.0\",\"pub_date\":\"2026-12-25T00:00:00Z\",\"notes\":\"Notes.\",\"platforms\":{}}",
        )
        .expect("json");
        let release = updates::CachedUpdate {
            version: "0.2.0".to_string(),
            date: "2026-12-25".to_string(),
            notes: "Notes.".to_string(),
            raw_json: raw.clone(),
        };
        let prepared = updates::PreparedInstall {
            release,
            bytes: b"signed package bytes".to_vec(),
        };
        updates::save_cached(
            &app_data,
            &updates::FoundRelease {
                version: "0.2.0".to_string(),
                date: "2026-12-25".to_string(),
                notes: "Notes.".to_string(),
                raw_json: raw,
            },
            &prepared.bytes,
            &UpdatePolicy::default(),
        )
        .expect("cache");
        let app = mock_handle();
        let installed = std::cell::Cell::new(false);
        let relaunched = std::cell::Cell::new(false);
        let error = run_install_with_relaunch(
            &app,
            &state,
            &prepared,
            |bundle| {
                assert!(!installed.get());
                assert_eq!(bundle.release.version, "0.2.0");
                let saved = settings::read_settings(&app_data).expect("settings during install");
                assert_eq!(
                    saved
                        .updates_installed
                        .as_ref()
                        .map(|item| item.version.as_str()),
                    Some("0.2.0")
                );
                assert!(!updates::pending_pkg_path(&app_data).exists());
                installed.set(true);
                Ok(())
            },
            || {
                assert!(
                    installed.get(),
                    "relaunch must wait until the installer returns"
                );
                let saved = settings::read_settings(&app_data).expect("settings during relaunch");
                assert_eq!(
                    saved
                        .updates_installed
                        .as_ref()
                        .map(|item| item.version.as_str()),
                    Some("0.2.0")
                );
                relaunched.set(true);
                false
            },
        )
        .expect_err("relaunch fails");
        assert_eq!(error.code, "openFailed");
        assert_eq!(
            error.message,
            "Ligpit couldn't start itself again. Close and open it again."
        );
        assert!(installed.get());
        assert!(relaunched.get());
    }

    #[test]
    fn a_failed_install_brings_the_hidden_window_back() {
        let temp = tempfile::tempdir().expect("temp");
        let app_data = temp.path().join("app-data");
        let state = Arc::new(AppState::new(
            &app_data,
            Arc::new(crate::ocr::UnavailableEngine),
        ));
        let prepared = updates::PreparedInstall {
            release: updates::CachedUpdate {
                version: "0.2.0".to_string(),
                date: "2026-12-25".to_string(),
                notes: "Notes.".to_string(),
                raw_json: serde_json::json!({}),
            },
            bytes: b"signed package bytes".to_vec(),
        };
        let app = mock_handle();
        let came_back = std::cell::Cell::new(false);
        run_install_with(
            &app,
            &state,
            &prepared,
            |_| Err(UpdateError::InstallFailed),
            || came_back.set(true),
        )
        .expect_err("install fails");
        assert!(came_back.get(), "the window must be shown again");
    }

    #[test]
    fn an_install_at_open_that_fails_is_not_chosen_again() {
        let temp = tempfile::tempdir().expect("temp");
        let app_data = temp.path().join("app-data");
        settings::write_settings(
            &app_data,
            &settings::Settings {
                updates_next_open: true,
                ..Default::default()
            },
        )
        .expect("settings");
        let state = Arc::new(AppState::new(
            &app_data,
            Arc::new(crate::ocr::UnavailableEngine),
        ));
        let prepared = updates::PreparedInstall {
            release: updates::CachedUpdate {
                version: "0.3.0".to_string(),
                date: "2026-12-25".to_string(),
                notes: "Notes.".to_string(),
                raw_json: serde_json::json!({}),
            },
            bytes: b"signed package bytes".to_vec(),
        };
        let app = mock_handle();
        run_install_at_open(
            &app,
            &state,
            &prepared,
            |_| Err(UpdateError::InstallFailed),
            || {},
        )
        .expect_err("install fails");
        let saved = settings::read_settings(&app_data).expect("settings");
        assert!(!saved.updates_next_open, "no more tries by itself");
        assert_eq!(saved.updates_installed, None);
        assert!(
            updates::pending_pkg_path(&app_data).exists(),
            "the download stays for the person to choose"
        );
    }

    #[test]
    fn commands_allow_a_local_endpoint_only_in_a_trial_build() {
        let policy = UpdatePolicy::default();
        let opts = local_options("key", "http://127.0.0.1:9/latest.json", &policy);
        assert_eq!(opts.allow_local, cfg!(feature = "update-trial"));
    }
}
