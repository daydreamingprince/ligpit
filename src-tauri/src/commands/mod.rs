//! Tauri commands exposed to the frontend.

/// Placeholder command used while the app shell is being built.
#[tauri::command]
pub fn placeholder() -> &'static str {
    "ok"
}
