//! Ligpit application library.

pub mod commands;
pub mod db;
pub mod decode;
pub mod fsops;
pub mod metadata;
pub mod ocr;
pub mod paths;
pub mod pdf;
pub mod rules;
pub mod search;
pub mod settings;
pub mod sync;
pub mod vault;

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
