//! Start Ligpit at login and keep it out of the way when its window is closed.
//!
//! The truth is the computer's own per-user startup entry. The app keeps no
//! saved copy of the switch. Tests use a fake system through `LoginItemSystem`
//! and never read or change a real login item.

use crate::reminder_settings::ReminderPermission;
use crate::reminders::Notice;
use std::ffi::{OsStr, OsString};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// The argument the system starts us with at login, so the window stays out of sight.
pub const HIDDEN_START_ARG: &str = "--ligpit-hidden";
/// Added by the Windows update restart, which repeats the old arguments: the
/// window shows even though the hidden one is still there.
pub const SHOWN_START_ARG: &str = "--ligpit-shown";
/// Event sent to the window when it is hidden or shown again.
pub const WINDOW_VISIBILITY_EVENT: &str = "window-visibility";
/// The one refusal the switch can show to a person.
pub const LOGIN_START_REFUSED_MESSAGE: &str = "Your computer didn't allow that change.";
/// A Mac login file switched off in System Settings can only be allowed there.
pub const LOGIN_START_NEEDS_APPROVAL_MESSAGE: &str =
    "Ligpit is turned off in System Settings. Turn it on under General → Login Items.";
/// A Mac app opened from a disk image or a translocated folder must be moved first.
pub const NOT_IN_APPLICATIONS_MESSAGE: &str = "Ligpit must be in Applications first.";
/// Shown when the system's login setting could not be read.
pub const LOGIN_START_UNAVAILABLE_MESSAGE: &str = "Ligpit couldn't read that setting.";
/// Title of the one-time notice shown when the window is first hidden.
pub const HIDE_HINT_TITLE: &str = "Ligpit";
/// Body of the one-time notice shown when the window is first hidden.
pub const HIDE_HINT_SENTENCE: &str = "Ligpit is still running so notices can reach you.";
/// Marker file in app data that remembers the one-time notice was used.
pub const HIDE_HINT_MARKER_FILE: &str = "login-start-hint";

/// Why the system refused to change the login entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginItemFailure {
    NotInApplications,
    Refused,
    NeedsApproval,
}

pub type LoginItemResult<T> = Result<T, LoginItemFailure>;

/// The computer's per-user startup entry. A fake is used in every test.
pub trait LoginItemSystem: Send + Sync {
    fn is_enabled(&self) -> LoginItemResult<bool>;
    fn enable(&self) -> LoginItemResult<()>;
    fn disable(&self) -> LoginItemResult<()>;
    /// True when the entry exists but points at a missing file or lacks the hidden flag.
    fn needs_repair(&self) -> LoginItemResult<bool>;
}

/// The login start switch, backed by the live startup entry.
pub struct LoginStart {
    system: Box<dyn LoginItemSystem>,
    quitting: AtomicBool,
}

impl LoginStart {
    pub fn new(system: Box<dyn LoginItemSystem>) -> Self {
        Self {
            system,
            quitting: AtomicBool::new(false),
        }
    }

    pub fn is_enabled(&self) -> LoginItemResult<bool> {
        self.system.is_enabled()
    }

    /// Changes the system entry, then reports what the system actually has.
    pub fn set_enabled(&self, enabled: bool) -> LoginItemResult<bool> {
        if enabled {
            self.system.enable()?;
        } else {
            self.system.disable()?;
        }
        let actual = self.system.is_enabled()?;
        if actual != enabled {
            return Err(LoginItemFailure::Refused);
        }
        Ok(actual)
    }

    /// On a normal open, repairs an entry whose app moved or changed, only when it is on.
    pub fn repair_on_normal_open(&self) -> LoginItemResult<bool> {
        if !self.system.is_enabled()? {
            return Ok(false);
        }
        if !self.system.needs_repair()? {
            return Ok(false);
        }
        self.system.enable()?;
        self.system.is_enabled()?;
        Ok(true)
    }

    /// Marks that the app is quitting so closing the window never holds it up.
    pub fn begin_quit(&self) {
        self.quitting.store(true, Ordering::SeqCst);
    }

    pub fn is_quitting(&self) -> bool {
        self.quitting.load(Ordering::SeqCst)
    }

    /// Closing hides the window only when the live switch is on and we are not quitting.
    pub fn should_hide_on_close(&self) -> bool {
        !self.is_quitting() && self.system.is_enabled().unwrap_or(false)
    }
}

/// Whether the normal window or only the hidden background should start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartMode {
    Window,
    Hidden,
}

impl StartMode {
    pub fn from_args<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut mode = Self::Window;
        for arg in args {
            if arg.as_ref() == OsStr::new(SHOWN_START_ARG) {
                return Self::Window;
            }
            if arg.as_ref() == OsStr::new(HIDDEN_START_ARG) {
                mode = Self::Hidden;
            }
        }
        mode
    }

    pub fn shows_window(self) -> bool {
        matches!(self, Self::Window)
    }
}

/// Returns these arguments in order without `--ligpit-hidden`, so a restarted
/// process shows its window even when the old one started hidden.
pub fn visible_start_args<I, S>(args: I) -> Vec<OsString>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    args.into_iter()
        .filter(|arg| arg.as_ref() != OsStr::new(HIDDEN_START_ARG))
        .map(|arg| arg.as_ref().to_os_string())
        .collect()
}

/// Maps the macOS 13+ `SMAppServiceStatus` answer to the switch while the
/// plist file exists. Only `RequiresApproval` (2, turned off in System
/// Settings) means off; `NotRegistered` (0), `Enabled` (1), `NotFound` (3)
/// and any unknown number mean on.
pub fn legacy_status_is_enabled(status: isize) -> bool {
    status != 2
}

/// Whether an existing macOS login file is enabled, reading its system status
/// lazily. A missing file is off; a status that cannot be read means on while
/// the file exists, because only System Settings turning it off says otherwise.
pub fn legacy_agent_enabled(
    plist_exists: bool,
    read_status: impl FnOnce() -> Option<isize>,
) -> bool {
    if !plist_exists {
        return false;
    }
    match read_status() {
        Some(status) => legacy_status_is_enabled(status),
        None => true,
    }
}

/// Why a Mac enable must stop without writing the file again: only System
/// Settings can allow a login file turned off there.
pub fn legacy_enable_failure(
    plist_exists: bool,
    status: Option<isize>,
) -> Option<LoginItemFailure> {
    if plist_exists && status == Some(2) {
        Some(LoginItemFailure::NeedsApproval)
    } else {
        None
    }
}

// Links the framework that holds SMAppService; the status call is read-only
// and needs no extra permission.
#[cfg(target_os = "macos")]
#[link(name = "ServiceManagement", kind = "framework")]
extern "C" {}

/// Reads the macOS login-item status for the legacy LaunchAgent plist, or
/// `None` when the system cannot answer. Read-only; needs no extra permission.
#[cfg(target_os = "macos")]
fn mac_legacy_agent_status(plist: &Path) -> Option<isize> {
    use objc2::msg_send;
    use objc2::runtime::AnyClass;
    use objc2_foundation::{NSString, NSURL};
    let text = plist.to_str()?;
    let class = AnyClass::get(c"SMAppService")?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(text));
    Some(unsafe { msg_send![class, statusForLegacyURL: &*url] })
}

/// Reads the real macOS login-item state for the legacy LaunchAgent plist.
/// A missing file is off; while it exists only a status of 2 is off.
#[cfg(target_os = "macos")]
pub fn mac_legacy_agent_enabled(plist: &Path) -> LoginItemResult<bool> {
    Ok(legacy_agent_enabled(plist.is_file(), || {
        mac_legacy_agent_status(plist)
    }))
}

/// What the window system just told us about the main window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowNotice {
    Focused(bool),
    Resized,
}

/// Whether Phone Snap should listen after a window event, if the answer changed.
/// A minimised or hidden window is not shown; losing the keyboard while the
/// window still shows leaves the answer alone.
pub fn window_shown_after(notice: WindowNotice, minimized: bool, visible: bool) -> Option<bool> {
    if minimized || !visible {
        return Some(false);
    }
    match notice {
        WindowNotice::Focused(false) => None,
        WindowNotice::Focused(true) | WindowNotice::Resized => Some(true),
    }
}

/// Live visibility of the main window, shared with the window and the tray.
pub struct WindowVisibility {
    shown: AtomicBool,
}

impl WindowVisibility {
    pub fn new(shown: bool) -> Self {
        Self {
            shown: AtomicBool::new(shown),
        }
    }

    pub fn is_shown(&self) -> bool {
        self.shown.load(Ordering::SeqCst)
    }

    pub fn set_shown(&self, shown: bool) {
        self.shown.store(shown, Ordering::SeqCst);
    }
}

/// Shows the one-time hide notice only when notices are allowed and only once.
pub fn show_hide_hint_once(
    notices: bool,
    permission: ReminderPermission,
    marker: &Path,
    mut notify: impl FnMut(&Notice) -> bool,
) -> bool {
    if !notices || permission != ReminderPermission::Granted {
        return false;
    }
    match OpenOptions::new().write(true).create_new(true).open(marker) {
        Ok(mut file) => {
            let _ = file.write_all(b"1\n");
        }
        Err(_) => return false,
    }
    let notice = Notice {
        title: HIDE_HINT_TITLE.to_string(),
        body: HIDE_HINT_SENTENCE.to_string(),
        items: Vec::new(),
    };
    notify(&notice)
}

/// A Mac app registers only when its bundle lives in /Applications.
/// Apps opened from a disk image or an App Translocation folder do not.
pub fn mac_bundle_is_in_applications(exe: &Path) -> bool {
    exe.ancestors().any(|ancestor| {
        ancestor
            .extension()
            .is_some_and(|extension| extension == "app")
            && ancestor
                .parent()
                .is_some_and(|parent| parent == Path::new("/Applications"))
    })
}

/// Reads the first ProgramArguments strings from a Launch Agent plist.
pub fn plist_program_arguments(plist: &str) -> Vec<String> {
    let Some(key) = plist.find("<key>ProgramArguments</key>") else {
        return Vec::new();
    };
    let rest = &plist[key..];
    let Some(array_start) = rest.find("<array>") else {
        return Vec::new();
    };
    let after_start = &rest[array_start + "<array>".len()..];
    let Some(array_end) = after_start.find("</array>") else {
        return Vec::new();
    };
    let body = &after_start[..array_end];
    let mut arguments = Vec::new();
    let mut remaining = body;
    while let Some(start) = remaining.find("<string>") {
        let value_start = start + "<string>".len();
        let Some(end) = remaining[value_start..].find("</string>") else {
            break;
        };
        let value = &remaining[value_start..value_start + end];
        arguments.push(unescape_xml(value));
        remaining = &remaining[value_start + end + "</string>".len()..];
    }
    arguments
}

fn unescape_xml(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// True when a saved entry is missing its app path, points at a missing file, or lost the hidden flag.
pub fn entry_is_stale(args: &[String], hidden_arg: &str, exists: impl Fn(&str) -> bool) -> bool {
    let Some(program) = args.first() else {
        return true;
    };
    !exists(program) || !args.iter().any(|arg| arg == hidden_arg)
}

/// Splits a Windows Run value into its executable and arguments.
pub fn run_command_words(value: &str) -> Vec<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut words = Vec::new();
    if let Some(after_quote) = trimmed.strip_prefix('"') {
        let Some(end) = after_quote.find('"') else {
            return Vec::new();
        };
        words.push(after_quote[..end].to_string());
        words.extend(
            after_quote[end + 1..]
                .split_whitespace()
                .map(str::to_string),
        );
    } else {
        words.extend(trimmed.split_whitespace().map(str::to_string));
    }
    words
}

/// True when a Windows Run value points at a missing executable or lacks the hidden flag.
pub fn run_command_is_stale(value: &str, hidden_arg: &str, exists: impl Fn(&str) -> bool) -> bool {
    entry_is_stale(&run_command_words(value), hidden_arg, exists)
}

/// Makes the real system entry for this computer. Tests never call this path.
#[cfg(target_os = "macos")]
pub fn system(app: tauri::AppHandle) -> Box<dyn LoginItemSystem> {
    Box::new(MacLoginItem { app })
}

#[cfg(target_os = "windows")]
pub fn system(_app: tauri::AppHandle) -> Box<dyn LoginItemSystem> {
    Box::new(WindowsLoginItem)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn system(_app: tauri::AppHandle) -> Box<dyn LoginItemSystem> {
    Box::new(UnsupportedLoginItem)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
struct UnsupportedLoginItem;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
impl LoginItemSystem for UnsupportedLoginItem {
    fn is_enabled(&self) -> LoginItemResult<bool> {
        Ok(false)
    }
    fn enable(&self) -> LoginItemResult<()> {
        Err(LoginItemFailure::Refused)
    }
    fn disable(&self) -> LoginItemResult<()> {
        Ok(())
    }
    fn needs_repair(&self) -> LoginItemResult<bool> {
        Ok(false)
    }
}

#[cfg(target_os = "macos")]
struct MacLoginItem {
    app: tauri::AppHandle,
}

#[cfg(target_os = "macos")]
impl LoginItemSystem for MacLoginItem {
    fn is_enabled(&self) -> LoginItemResult<bool> {
        let plist = self.plist_path()?;
        if !plist.is_file() {
            return Ok(false);
        }
        mac_legacy_agent_enabled(&plist)
    }

    fn enable(&self) -> LoginItemResult<()> {
        let executable = std::env::current_exe().map_err(|_| LoginItemFailure::Refused)?;
        if !mac_bundle_is_in_applications(&executable) {
            return Err(LoginItemFailure::NotInApplications);
        }
        let plist = self.plist_path()?;
        let current = || {
            if plist.is_file() {
                mac_legacy_agent_status(&plist)
            } else {
                None
            }
        };
        if let Some(failure) = legacy_enable_failure(plist.is_file(), current()) {
            return Err(failure);
        }
        use tauri_plugin_autostart::ManagerExt;
        self.app
            .autolaunch()
            .enable()
            .map_err(|_| LoginItemFailure::Refused)?;
        if let Some(failure) = legacy_enable_failure(plist.is_file(), current()) {
            return Err(failure);
        }
        Ok(())
    }

    fn disable(&self) -> LoginItemResult<()> {
        use tauri_plugin_autostart::ManagerExt;
        self.app
            .autolaunch()
            .disable()
            .map_err(|_| LoginItemFailure::Refused)
    }

    fn needs_repair(&self) -> LoginItemResult<bool> {
        if !self.is_enabled()? {
            return Ok(false);
        }
        let plist = self.plist_path()?;
        let contents = std::fs::read_to_string(plist).unwrap_or_default();
        let args = plist_program_arguments(&contents);
        Ok(entry_is_stale(&args, HIDDEN_START_ARG, |path| {
            Path::new(path).exists()
        }))
    }
}

#[cfg(target_os = "macos")]
impl MacLoginItem {
    fn plist_path(&self) -> LoginItemResult<std::path::PathBuf> {
        use tauri::Manager;
        let home = self
            .app
            .path()
            .home_dir()
            .map_err(|_| LoginItemFailure::Refused)?;
        Ok(home
            .join("Library")
            .join("LaunchAgents")
            .join("Ligpit.plist"))
    }
}

#[cfg(target_os = "windows")]
struct WindowsLoginItem;

#[cfg(target_os = "windows")]
mod windows_entry {
    use super::*;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
        RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_BINARY,
        REG_OPEN_CREATE_OPTIONS, REG_SZ, REG_VALUE_TYPE,
    };

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const APPROVED_KEY: &str =
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    const APP_VALUE: &str = "Ligpit";
    const ENABLED_VALUE: [u8; 12] = [0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn bytes_from_wide(text: &str) -> Vec<u8> {
        wide(text)
            .iter()
            .flat_map(|unit| unit.to_ne_bytes())
            .collect()
    }

    fn value_missing(error: windows::Win32::Foundation::WIN32_ERROR) -> bool {
        error == ERROR_FILE_NOT_FOUND
    }

    fn read_bytes(key: &str, value: &str) -> Result<Option<Vec<u8>>, ()> {
        let key_wide = wide(key);
        let mut handle = HKEY::default();
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(key_wide.as_ptr()),
                Some(0),
                KEY_QUERY_VALUE,
                &mut handle,
            )
        };
        if value_missing(status) {
            return Ok(None);
        }
        if status != ERROR_SUCCESS {
            return Err(());
        }
        let value_wide = wide(value);
        let mut size = 0u32;
        let status = unsafe {
            RegQueryValueExW(
                handle,
                PCWSTR(value_wide.as_ptr()),
                None,
                None,
                None,
                Some(&mut size),
            )
        };
        if value_missing(status) {
            unsafe {
                let _ = RegCloseKey(handle);
            }
            return Ok(None);
        }
        if status != ERROR_SUCCESS {
            unsafe {
                let _ = RegCloseKey(handle);
            }
            return Err(());
        }
        let mut buffer = vec![0u8; size as usize];
        let status = unsafe {
            RegQueryValueExW(
                handle,
                PCWSTR(value_wide.as_ptr()),
                None,
                None,
                Some(buffer.as_mut_ptr()),
                Some(&mut size),
            )
        };
        unsafe {
            let _ = RegCloseKey(handle);
        }
        if status != ERROR_SUCCESS {
            return Err(());
        }
        buffer.truncate(size as usize);
        Ok(Some(buffer))
    }

    fn read_string(key: &str, value: &str) -> Result<Option<String>, ()> {
        let Some(bytes) = read_bytes(key, value)? else {
            return Ok(None);
        };
        if bytes.len() % 2 != 0 {
            return Ok(Some(String::new()));
        }
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_ne_bytes([pair[0], pair[1]]))
            .collect();
        let text = String::from_utf16_lossy(&units);
        Ok(Some(text.trim_end_matches('\0').to_string()))
    }

    fn create_key(key: &str) -> Result<HKEY, ()> {
        let key_wide = wide(key);
        let mut handle = HKEY::default();
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(key_wide.as_ptr()),
                Some(0),
                PCWSTR::null(),
                REG_OPEN_CREATE_OPTIONS(0),
                KEY_SET_VALUE,
                None,
                &mut handle,
                None,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(());
        }
        Ok(handle)
    }

    fn set_value(key: &str, value: &str, kind: REG_VALUE_TYPE, data: &[u8]) -> Result<(), ()> {
        let handle = create_key(key)?;
        let value_wide = wide(value);
        let status = unsafe {
            RegSetValueExW(
                handle,
                PCWSTR(value_wide.as_ptr()),
                Some(0),
                kind,
                Some(data),
            )
        };
        unsafe {
            let _ = RegCloseKey(handle);
        }
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(())
        }
    }

    fn set_approved_if_present() -> Result<(), ()> {
        let key_wide = wide(APPROVED_KEY);
        let mut handle = HKEY::default();
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(key_wide.as_ptr()),
                Some(0),
                KEY_SET_VALUE,
                &mut handle,
            )
        };
        if value_missing(status) {
            return Ok(());
        }
        if status != ERROR_SUCCESS {
            return Err(());
        }
        let value_wide = wide(APP_VALUE);
        let status = unsafe {
            RegSetValueExW(
                handle,
                PCWSTR(value_wide.as_ptr()),
                Some(0),
                REG_BINARY,
                Some(&ENABLED_VALUE),
            )
        };
        unsafe {
            let _ = RegCloseKey(handle);
        }
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(())
        }
    }

    fn delete_value(key: &str, value: &str) -> Result<(), ()> {
        let key_wide = wide(key);
        let mut handle = HKEY::default();
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(key_wide.as_ptr()),
                Some(0),
                KEY_SET_VALUE,
                &mut handle,
            )
        };
        if value_missing(status) {
            return Ok(());
        }
        if status != ERROR_SUCCESS {
            return Err(());
        }
        let value_wide = wide(value);
        let status = unsafe { RegDeleteValueW(handle, PCWSTR(value_wide.as_ptr())) };
        unsafe {
            let _ = RegCloseKey(handle);
        }
        if status == ERROR_SUCCESS || value_missing(status) {
            Ok(())
        } else {
            Err(())
        }
    }

    pub(super) fn is_enabled() -> LoginItemResult<bool> {
        if read_string(RUN_KEY, APP_VALUE)
            .map_err(|_| LoginItemFailure::Refused)?
            .is_none()
        {
            return Ok(false);
        }
        match read_bytes(APPROVED_KEY, APP_VALUE).map_err(|_| LoginItemFailure::Refused)? {
            None => Ok(true),
            Some(bytes) => Ok(bytes.len() >= 8 && bytes[bytes.len() - 8..].iter().all(|b| *b == 0)),
        }
    }

    pub(super) fn enable() -> LoginItemResult<()> {
        let executable = std::env::current_exe().map_err(|_| LoginItemFailure::Refused)?;
        let executable = executable
            .to_str()
            .ok_or(LoginItemFailure::Refused)?
            .to_string();
        if executable.contains('"') || executable.contains('\0') {
            return Err(LoginItemFailure::Refused);
        }
        let command = format!("\"{}\" {}", executable, HIDDEN_START_ARG);
        let command_bytes = bytes_from_wide(&command);
        set_value(RUN_KEY, APP_VALUE, REG_SZ, &command_bytes)
            .map_err(|_| LoginItemFailure::Refused)?;
        set_approved_if_present().map_err(|_| LoginItemFailure::Refused)?;
        Ok(())
    }

    pub(super) fn disable() -> LoginItemResult<()> {
        delete_value(RUN_KEY, APP_VALUE).map_err(|_| LoginItemFailure::Refused)?;
        delete_value(APPROVED_KEY, APP_VALUE).map_err(|_| LoginItemFailure::Refused)?;
        Ok(())
    }

    pub(super) fn needs_repair() -> LoginItemResult<bool> {
        match read_string(RUN_KEY, APP_VALUE).map_err(|_| LoginItemFailure::Refused)? {
            None => Ok(false),
            Some(value) => Ok(run_command_is_stale(&value, HIDDEN_START_ARG, |path| {
                Path::new(path).exists()
            })),
        }
    }
}

#[cfg(target_os = "windows")]
impl LoginItemSystem for WindowsLoginItem {
    fn is_enabled(&self) -> LoginItemResult<bool> {
        windows_entry::is_enabled()
    }
    fn enable(&self) -> LoginItemResult<()> {
        windows_entry::enable()
    }
    fn disable(&self) -> LoginItemResult<()> {
        windows_entry::disable()
    }
    fn needs_repair(&self) -> LoginItemResult<bool> {
        windows_entry::needs_repair()
    }
}

/// A left click on the notification-area icon opens Ligpit, as people expect on
/// Windows. The menu stays on the right button.
pub fn tray_event_opens_window(event: &tauri::tray::TrayIconEvent) -> bool {
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
    matches!(
        event,
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        }
    )
}

/// Keeps the Windows notification-area icon in step with the switch.
/// On other systems the Dock and menu handle the app, so this does nothing.
#[cfg(target_os = "windows")]
pub fn sync_windows_tray(app: &tauri::AppHandle, enabled: bool) {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::TrayIconBuilder;
    use tauri::Manager;

    const TRAY_ID: &str = "ligpit-tray";
    if !enabled {
        let _ = app.remove_tray_by_id(TRAY_ID);
        return;
    }
    if app.tray_by_id(TRAY_ID).is_some() {
        return;
    }
    let Ok(open) = MenuItem::with_id(app, "ligpit-open", "Open Ligpit", true, None::<&str>) else {
        return;
    };
    let Ok(quit) = MenuItem::with_id(app, "ligpit-quit", "Quit Ligpit", true, None::<&str>) else {
        return;
    };
    let Ok(menu) = Menu::with_items(app, &[&open, &quit]) else {
        return;
    };
    let Some(icon) = app.default_window_icon().cloned() else {
        return;
    };
    let _ = TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if tray_event_opens_window(&event) {
                crate::single_instance::show_main_window(tray.app_handle());
            }
        })
        .on_menu_event(|app, event| match event.id().0.as_str() {
            "ligpit-open" => crate::single_instance::show_main_window(app),
            "ligpit-quit" => {
                if let Some(login) = app.try_state::<std::sync::Arc<LoginStart>>() {
                    login.begin_quit();
                }
                app.exit(0);
            }
            _ => {}
        })
        .build(app);
}

#[cfg(not(target_os = "windows"))]
pub fn sync_windows_tray(_app: &tauri::AppHandle, _enabled: bool) {}
