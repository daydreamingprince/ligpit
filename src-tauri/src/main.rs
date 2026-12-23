#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    #[cfg(target_os = "macos")]
    ligpit_lib::ocr::helper::run_helper_if_requested();
    ligpit_lib::pdf::worker::run_if_requested();
    ligpit_lib::pdf::self_check::run_if_requested();
    ligpit_lib::run();
}
