//! Ligpit application library.

pub mod commands;
pub mod fsops;
pub mod paths;
pub mod pdf;
pub mod sync;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            #[cfg(desktop)]
            app.handle().plugin(tauri_plugin_autostart::init(
                tauri_plugin_autostart::MacosLauncher::LaunchAgent,
                None,
            ))?;

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![commands::placeholder])
        .run(tauri::generate_context!())
        .expect("error while running Ligpit");
}
