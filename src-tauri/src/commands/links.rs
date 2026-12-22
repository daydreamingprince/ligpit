//! The only two addresses Ligpit can open in the default browser.

use super::CommandError;

pub const SUPPORT_URL: &str = "https://github.com/sponsors/daydreamingprince";
pub const SOURCE_URL: &str = "https://github.com/daydreamingprince/ligpit";
const INVALID_LINK_MESSAGE: &str = "That link isn't available.";
const OPEN_FAILED_MESSAGE: &str = "Couldn't open your browser. You can copy the address.";

/// Maps the window's names to the two fixed addresses. Unknown names and
/// addresses are refused so the window can never ask for anything else.
pub fn link_url(link: &str) -> Option<&'static str> {
    match link {
        "support" => Some(SUPPORT_URL),
        "source" => Some(SOURCE_URL),
        _ => None,
    }
}

/// Opens one named link through the supplied opener. Kept separate from the
/// Tauri command so tests can check the exact addresses without a browser.
pub fn open_named_link<E>(
    link: &str,
    open: impl FnOnce(&str) -> Result<(), E>,
) -> Result<(), CommandError> {
    let url =
        link_url(link).ok_or_else(|| CommandError::new("invalidLink", INVALID_LINK_MESSAGE))?;
    open(url).map_err(|_| CommandError::new("openFailed", OPEN_FAILED_MESSAGE))
}

#[tauri::command]
pub async fn open_link(app: tauri::AppHandle, link: String) -> Result<(), CommandError> {
    use tauri_plugin_opener::OpenerExt;

    open_named_link(&link, |url| {
        app.opener().open_url(url, None::<&str>).map_err(|_| ())
    })
}
