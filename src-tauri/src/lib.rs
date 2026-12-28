//! Ligpit application library.

pub mod amounts;
pub mod clock;
pub mod commands;
pub mod db;
pub mod decode;
pub mod fsops;
pub mod intake;
pub mod leftovers;
pub mod login_start;
pub mod memory;
pub mod metadata;
pub mod money;
pub mod money_backfill;
pub mod money_csv;
pub mod money_doubles;
pub mod money_sources;
pub mod ocr;
pub mod paths;
pub mod pdf;
pub mod qr;
pub mod qr_detect;
pub mod reminder_settings;
pub mod reminder_timer;
pub mod reminders;
pub mod rules;
pub mod search;
pub mod settings;
pub mod single_instance;
pub mod snap;
pub mod sync;
pub mod trash;
pub mod updates;
pub mod vault;

use crate::reminder_settings::ReminderPermission;
use crate::reminder_timer::{PermissionAsker, ReminderNotificationSystem};
use crate::reminders::{Notice, Notifier};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{Emitter, Manager};
use tauri_plugin_notification::{NotificationExt, PermissionState as PluginPermissionState};

struct DesktopNotifications {
    app: tauri::AppHandle,
}

impl Notifier for DesktopNotifications {
    fn notify(&mut self, notice: &Notice) -> bool {
        self.app
            .notification()
            .builder()
            .title(&notice.title)
            .body(&notice.body)
            .show()
            .is_ok()
    }
}

impl PermissionAsker for DesktopNotifications {
    fn request_permission(&self) -> ReminderPermission {
        match self.app.notification().request_permission() {
            Ok(PluginPermissionState::Granted) => ReminderPermission::Granted,
            Ok(PluginPermissionState::Denied) => ReminderPermission::Denied,
            Ok(PluginPermissionState::Prompt) | Ok(PluginPermissionState::PromptWithRationale) => {
                ReminderPermission::Prompt
            }
            Err(_) => ReminderPermission::Denied,
        }
    }
}

fn hide_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
    if let Some(visibility) = app.try_state::<login_start::WindowVisibility>() {
        visibility.set_shown(false);
    }
    let _ = app.emit(login_start::WINDOW_VISIBILITY_EVENT, false);
}

fn notice_window_visibility<R: tauri::Runtime>(
    window: &tauri::Window<R>,
    notice: login_start::WindowNotice,
) {
    let minimized = window.is_minimized().unwrap_or(false);
    let visible = window.is_visible().unwrap_or(true);
    let Some(shown) = login_start::window_shown_after(notice, minimized, visible) else {
        return;
    };
    let app = window.app_handle();
    let Some(visibility) = app.try_state::<login_start::WindowVisibility>() else {
        return;
    };
    if visibility.is_shown() == shown {
        return;
    }
    visibility.set_shown(shown);
    let _ = app.emit(login_start::WINDOW_VISIBILITY_EVENT, shown);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let start_mode = login_start::StartMode::from_args(std::env::args_os().skip(1));
    let first_page_shown = Arc::new(AtomicBool::new(false));
    let page_flag = Arc::clone(&first_page_shown);
    let app = tauri::Builder::default()
        .plugin(single_instance::plugin())
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_opener::Builder::new()
                .open_js_links_on_click(false)
                .build(),
        )
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .on_page_load(move |webview, payload| {
            if payload.event() == tauri::webview::PageLoadEvent::Finished
                && start_mode.shows_window()
                && webview.label() == "main"
                && !page_flag.swap(true, Ordering::SeqCst)
            {
                single_instance::show_main_window(webview.app_handle());
            }
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            match event {
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    let app = window.app_handle();
                    let Some(login) = app.try_state::<Arc<login_start::LoginStart>>() else {
                        return;
                    };
                    if !login.should_hide_on_close() {
                        return;
                    }
                    api.prevent_close();
                    hide_main_window(app);
                    if let Some(state) = app.try_state::<Arc<commands::AppState>>() {
                        state.first_hide_hint_once();
                    }
                }
                tauri::WindowEvent::Focused(focused) => {
                    notice_window_visibility(window, login_start::WindowNotice::Focused(*focused));
                }
                tauri::WindowEvent::Resized(_) => {
                    notice_window_visibility(window, login_start::WindowNotice::Resized);
                }
                _ => {}
            }
        })
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            app.handle().plugin(
                tauri_plugin_autostart::Builder::new()
                    .app_name("Ligpit")
                    .arg(login_start::HIDDEN_START_ARG)
                    .build(),
            )?;

            let app_data_dir = app.path().app_data_dir()?;
            snap::commands::clear_snap_temp(&app_data_dir.join("snap-tmp"));
            #[cfg(target_os = "macos")]
            {
                intake::start_first_photo_warmup(
                    &app_data_dir,
                    ocr::default_engine(),
                    env!("CARGO_PKG_VERSION"),
                );
            }
            let handle = app.handle().clone();
            let sink: commands::ProgressSink = Arc::new(move |payload| {
                let _ = handle.emit(commands::OCR_PROGRESS_EVENT, payload);
            });
            let handle = app.handle().clone();
            let import_sink: commands::ImportProgressSink = Arc::new(move |payload| {
                let _ = handle.emit(commands::IMPORT_PROGRESS_EVENT, payload);
            });
            let handle = app.handle().clone();
            let pdf_save_sink: commands::PdfSaveProgressSink = Arc::new(move |payload| {
                let _ = handle.emit(commands::PDF_SAVE_PROGRESS_EVENT, payload);
            });
            let reminder_system = ReminderNotificationSystem::new(
                Box::new(DesktopNotifications {
                    app: app.handle().clone(),
                }),
                Box::new(DesktopNotifications {
                    app: app.handle().clone(),
                }),
            );
            let state = commands::AppState::deferred_with_all_sinks_and_reminder_runtime(
                app_data_dir,
                ocr::default_engine(),
                sink,
                import_sink,
                pdf_save_sink,
                reminder_system,
                Arc::new(reminder_timer::SystemTimerClock),
            );
            let _ = app.manage(state);
            let _ = app.manage(commands::updates::UpdateRuntime::default());

            let login = Arc::new(login_start::LoginStart::new(login_start::system(
                app.handle().clone(),
            )));
            if start_mode.shows_window() {
                let _ = login.repair_on_normal_open();
            }
            let login_enabled = login.is_enabled().unwrap_or(false);
            app.manage(Arc::clone(&login));
            app.manage(login_start::WindowVisibility::new(
                start_mode.shows_window(),
            ));
            login_start::sync_windows_tray(app.handle(), login_enabled);

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::placeholder,
            commands::vault::vault_status,
            commands::vault::vault_inspect,
            commands::vault::vault_choose,
            commands::vault::vault_use_existing,
            commands::vault::get_settings,
            commands::vault::set_mute,
            commands::vault::set_text_size,
            commands::files::import_paths,
            snap::commands::snap_start,
            snap::commands::snap_report,
            snap::commands::snap_stop,
            commands::files::list_inbox,
            commands::files::get_file,
            commands::files::suggest_file,
            commands::files::describe_files,
            commands::files::file_file,
            commands::files::move_file,
            commands::files::rename_file,
            commands::money::money_get,
            commands::money::money_set,
            commands::money::money_undo,
            commands::money_book::money_book,
            commands::money_book::money_decide_double,
            commands::money_book::money_save_csv,
            commands::money_book::money_print,
            commands::files::rotate_file,
            commands::files::read_again,
            commands::files::show_in_folder,
            commands::files::undo_filing,
            commands::files::undo_import,
            commands::files::qr_list,
            commands::qr::qr_open,
            commands::qr::qr_image,
            commands::qr::qr_open_link,
            commands::qr::qr_set_labels,
            commands::qr::qr_keep,
            commands::qr::qr_not_code,
            commands::remove::removal_check,
            commands::remove::remove_file,
            commands::remove::restore_removed,
            commands::files::get_preview_text,
            commands::files::get_page_image,
            commands::files::get_page_count,
            commands::pdftools::list_pdfs,
            commands::pdftools::get_pdf_paper_states,
            commands::pdftools::open_pdf,
            commands::pdftools::get_pdf_page_image,
            commands::pdftools::close_pdfs,
            commands::pdf_save::save_pdfs,
            commands::pdf_save::place_pdf_save,
            commands::pdf_save::cancel_pdf_job,
            commands::pdf_save::undo_pdf_save,
            commands::files::shelf_summary,
            commands::files::list_shelf,
            commands::files::recent_filings,
            commands::reminders::coming_up,
            commands::reminders::list_reminders,
            commands::reminders::set_reminder,
            commands::reminders::remove_reminder,
            commands::reminders::snooze_reminder,
            commands::reminders::done_reminder,
            commands::reminders::undo_done,
            commands::reminders::undo_snooze,
            commands::reminders::get_reminder_settings,
            commands::reminders::set_reminder_notices,
            commands::reminders::set_reminder_times,
            commands::reminders::request_notification_permission,
            commands::login_start::login_start_get,
            commands::login_start::login_start_set,
            commands::login_start::window_visibility_get,
            commands::links::open_link,
            commands::search::search,
            commands::updates::update_state,
            commands::updates::update_answer,
            commands::updates::update_set_checking,
            commands::updates::update_mark_asked,
            commands::updates::update_check_daily,
            commands::updates::update_check_now,
            commands::updates::update_download,
            commands::updates::update_stop,
            commands::updates::update_choose_next_open,
            commands::updates::update_clear_next_open,
            commands::updates::update_install,
            commands::updates::update_install_next_open,
            commands::updates::update_ack_installed,
            commands::updates::update_open_download_page,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Ligpit");
    app.run(|app, event| {
        if let tauri::RunEvent::ExitRequested { .. } = event {
            if let Some(login) = app.try_state::<Arc<login_start::LoginStart>>() {
                login.begin_quit();
            }
        }
        if let tauri::RunEvent::Exit = event {
            if let Some(runtime) = app.try_state::<commands::updates::UpdateRuntime>() {
                runtime.stop_current();
            }
            if let Some(state) = app.try_state::<Arc<commands::AppState>>() {
                state.close_for_exit();
                updates::cleanup_partial_saves(&state.app_data_dir);
            }
        }
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen { .. } = event {
            single_instance::show_main_window(app);
        }
    });
}
