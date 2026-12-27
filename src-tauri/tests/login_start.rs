//! Login start and hidden window behaviour, using only a fake system entry.
//! These tests never read or change the computer's real login items.

mod common;

use ligpit_lib::login_start::{
    entry_is_stale, legacy_agent_enabled, legacy_enable_failure, legacy_status_is_enabled,
    mac_bundle_is_in_applications, plist_program_arguments, run_command_is_stale,
    show_hide_hint_once, visible_start_args, window_shown_after, LoginItemFailure, LoginItemResult,
    LoginItemSystem, LoginStart, StartMode, WindowNotice, WindowVisibility, HIDDEN_START_ARG,
    HIDE_HINT_SENTENCE, HIDE_HINT_TITLE,
};
use ligpit_lib::reminder_settings::ReminderPermission;
use ligpit_lib::reminders::Notice;
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Default)]
struct FakeState {
    enabled: bool,
    stale: bool,
    fail_enable: Option<LoginItemFailure>,
    fail_disable: Option<LoginItemFailure>,
    fail_read: bool,
    enable_does_not_take: bool,
}

type FakeParts = (FakeLogin, Arc<Mutex<FakeState>>, Arc<Mutex<Vec<String>>>);

#[derive(Clone)]
struct FakeLogin {
    state: Arc<Mutex<FakeState>>,
    log: Arc<Mutex<Vec<String>>>,
}

impl FakeLogin {
    fn new(state: FakeState) -> FakeParts {
        let state = Arc::new(Mutex::new(state));
        let log = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                state: Arc::clone(&state),
                log: Arc::clone(&log),
            },
            state,
            log,
        )
    }

    fn record(&self, call: &str) {
        self.log
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(call.to_string());
    }
}

impl LoginItemSystem for FakeLogin {
    fn is_enabled(&self) -> LoginItemResult<bool> {
        self.record("is_enabled");
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.fail_read {
            return Err(LoginItemFailure::Refused);
        }
        Ok(state.enabled)
    }

    fn enable(&self) -> LoginItemResult<()> {
        self.record("enable");
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(failure) = state.fail_enable {
            return Err(failure);
        }
        state.enabled = !state.enable_does_not_take;
        state.stale = false;
        Ok(())
    }

    fn disable(&self) -> LoginItemResult<()> {
        self.record("disable");
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(failure) = state.fail_disable {
            return Err(failure);
        }
        state.enabled = false;
        state.stale = false;
        Ok(())
    }

    fn needs_repair(&self) -> LoginItemResult<bool> {
        self.record("needs_repair");
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(state.stale)
    }
}

fn calls(log: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    log.lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

#[test]
fn login_start_reads_live_state_from_the_system_each_time() {
    let (fake, state, log) = FakeLogin::new(FakeState::default());
    let login = LoginStart::new(Box::new(fake));

    assert!(!login.is_enabled().expect("read off"));
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .enabled = true;
    assert!(login.is_enabled().expect("read on"));
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .enabled = false;
    assert!(!login.is_enabled().expect("read off again"));

    assert_eq!(calls(&log), ["is_enabled", "is_enabled", "is_enabled"]);
}

#[test]
fn login_start_set_enables_or_disables_this_users_entry_and_reports_the_system_state() {
    let (fake, state, log) = FakeLogin::new(FakeState::default());
    let login = LoginStart::new(Box::new(fake));

    assert!(login.set_enabled(true).expect("turned on"));
    assert!(
        state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .enabled
    );
    assert_eq!(calls(&log), ["enable", "is_enabled"]);

    assert!(!login.set_enabled(false).expect("turned off"));
    assert!(
        !state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .enabled
    );
    assert_eq!(
        calls(&log),
        ["enable", "is_enabled", "disable", "is_enabled"]
    );
}

#[test]
fn login_start_refuses_and_keeps_the_real_state_when_the_system_says_no() {
    let (fake, state, log) = FakeLogin::new(FakeState {
        fail_enable: Some(LoginItemFailure::Refused),
        ..FakeState::default()
    });
    let login = LoginStart::new(Box::new(fake.clone()));
    assert_eq!(login.set_enabled(true), Err(LoginItemFailure::Refused));
    assert!(!login.is_enabled().expect("still off"));
    assert!(
        !state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .enabled
    );
    assert_eq!(calls(&log), ["enable", "is_enabled"]);

    let (fake, state, log) = FakeLogin::new(FakeState {
        enabled: true,
        fail_disable: Some(LoginItemFailure::Refused),
        ..FakeState::default()
    });
    let login = LoginStart::new(Box::new(fake));
    assert_eq!(login.set_enabled(false), Err(LoginItemFailure::Refused));
    assert!(login.is_enabled().expect("still on"));
    assert!(
        state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .enabled
    );
    assert_eq!(calls(&log), ["disable", "is_enabled"]);

    let (fake, state, log) = FakeLogin::new(FakeState {
        enable_does_not_take: true,
        ..FakeState::default()
    });
    let login = LoginStart::new(Box::new(fake));
    assert_eq!(
        login.set_enabled(true),
        Err(LoginItemFailure::Refused),
        "an enable that did not take is a refusal"
    );
    assert!(
        !state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .enabled
    );
    assert_eq!(calls(&log), ["enable", "is_enabled"]);
}

#[test]
fn normal_open_repairs_a_missing_or_stale_entry_only_when_switch_is_on() {
    let (fake, state, log) = FakeLogin::new(FakeState {
        enabled: false,
        stale: true,
        ..FakeState::default()
    });
    let login = LoginStart::new(Box::new(fake));
    assert!(!login.repair_on_normal_open().expect("off stays off"));
    assert_eq!(calls(&log), ["is_enabled"]);
    assert!(
        state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .stale
    );

    let (fake, state, log) = FakeLogin::new(FakeState {
        enabled: true,
        stale: false,
        ..FakeState::default()
    });
    let login = LoginStart::new(Box::new(fake));
    assert!(!login.repair_on_normal_open().expect("entry is fine"));
    assert_eq!(calls(&log), ["is_enabled", "needs_repair"]);
    assert!(
        state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .enabled
    );

    let (fake, state, log) = FakeLogin::new(FakeState {
        enabled: true,
        stale: true,
        ..FakeState::default()
    });
    let login = LoginStart::new(Box::new(fake));
    assert!(login.repair_on_normal_open().expect("entry repaired"));
    let state = state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    assert!(state.enabled);
    assert!(!state.stale);
    assert_eq!(
        calls(&log),
        ["is_enabled", "needs_repair", "enable", "is_enabled"]
    );

    let (fake, _state, log) = FakeLogin::new(FakeState {
        enabled: true,
        stale: true,
        fail_enable: Some(LoginItemFailure::Refused),
        ..FakeState::default()
    });
    let login = LoginStart::new(Box::new(fake));
    assert_eq!(
        login.repair_on_normal_open(),
        Err(LoginItemFailure::Refused)
    );
    assert_eq!(calls(&log), ["is_enabled", "needs_repair", "enable"]);
}

#[test]
fn closing_hides_the_window_only_when_start_is_on_and_the_app_is_not_quitting() {
    let (fake, state, log) = FakeLogin::new(FakeState::default());
    let login = LoginStart::new(Box::new(fake));
    assert!(!login.should_hide_on_close());
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .enabled = true;
    assert!(login.should_hide_on_close());
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .enabled = false;
    assert!(!login.should_hide_on_close(), "reads the live state");
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .enabled = true;
    login.begin_quit();
    assert!(login.is_quitting());
    assert!(!login.should_hide_on_close(), "quitting is never held up");
    assert_eq!(calls(&log), ["is_enabled", "is_enabled", "is_enabled"]);
}

#[test]
fn hidden_start_is_selected_by_the_start_argument_and_visibility_starts_hidden() {
    assert_eq!(StartMode::from_args([HIDDEN_START_ARG]), StartMode::Hidden);
    assert!(!StartMode::Hidden.shows_window());
    assert_eq!(
        StartMode::from_args(Vec::<String>::new()),
        StartMode::Window
    );
    assert_eq!(
        StartMode::from_args(["/Applications/Ligpit.app/Contents/MacOS/Ligpit"]),
        StartMode::Window
    );
    assert!(StartMode::Window.shows_window());
    assert_eq!(
        StartMode::from_args(["--other", HIDDEN_START_ARG, "extra"]),
        StartMode::Hidden
    );

    let visibility = WindowVisibility::new(false);
    assert!(!visibility.is_shown());
    visibility.set_shown(true);
    assert!(visibility.is_shown());
    visibility.set_shown(false);
    assert!(!visibility.is_shown());
}

#[test]
fn minimised_or_hidden_windows_are_not_shown_but_losing_focus_does_not_hide() {
    assert_eq!(
        window_shown_after(WindowNotice::Focused(false), true, true),
        Some(false),
        "minimised"
    );
    assert_eq!(
        window_shown_after(WindowNotice::Resized, true, true),
        Some(false),
        "minimised even on a resize"
    );
    assert_eq!(
        window_shown_after(WindowNotice::Focused(false), false, false),
        Some(false),
        "hidden, as by Cmd+H"
    );
    assert_eq!(
        window_shown_after(WindowNotice::Resized, false, false),
        Some(false),
        "hidden even on a resize"
    );
    assert_eq!(
        window_shown_after(WindowNotice::Focused(false), false, true),
        None,
        "another app took the keyboard while the window still shows"
    );
    assert_eq!(
        window_shown_after(WindowNotice::Focused(true), false, true),
        Some(true),
        "brought back"
    );
    assert_eq!(
        window_shown_after(WindowNotice::Resized, false, true),
        Some(true),
        "shown again"
    );
}

#[test]
fn restart_arguments_drop_the_hidden_flag_and_keep_the_others_in_order() {
    use std::ffi::OsString;
    assert_eq!(
        visible_start_args([HIDDEN_START_ARG]),
        Vec::<OsString>::new()
    );
    assert_eq!(
        visible_start_args(Vec::<String>::new()),
        Vec::<OsString>::new()
    );
    let kept = visible_start_args(["--flag", HIDDEN_START_ARG, "value", "--other"]);
    assert_eq!(
        kept,
        vec![
            OsString::from("--flag"),
            OsString::from("value"),
            OsString::from("--other")
        ]
    );
    assert_eq!(
        visible_start_args(["--ligpit-hidden-extra"]),
        vec![OsString::from("--ligpit-hidden-extra")]
    );
    assert_eq!(StartMode::from_args(&kept), StartMode::Window);
    assert_eq!(
        StartMode::from_args(visible_start_args(["--flag", HIDDEN_START_ARG])),
        StartMode::Window
    );
}

#[test]
fn mac_login_item_status_is_off_only_when_system_settings_turns_it_off_or_the_file_is_missing() {
    assert!(legacy_status_is_enabled(1));
    for status in [0, 3, 4, 99, -1] {
        assert!(
            legacy_status_is_enabled(status),
            "status {status} must show the switch on while the plist is there"
        );
    }
    assert!(
        !legacy_status_is_enabled(2),
        "RequiresApproval means the person turned it off in System Settings"
    );
    #[cfg(target_os = "macos")]
    {
        let temp = common::temp_dir("ligpit-mac-login-status-missing");
        let missing = temp.path().join("missing.plist");
        assert_eq!(
            ligpit_lib::login_start::mac_legacy_agent_enabled(&missing),
            Ok(false),
            "a missing plist is off without touching a real login item"
        );
    }
}

#[test]
fn mac_login_item_file_that_exists_is_on_unless_system_settings_turned_it_off() {
    assert!(!legacy_agent_enabled(false, || Some(1)));
    assert!(!legacy_agent_enabled(false, || None));
    assert!(legacy_agent_enabled(true, || Some(0)));
    assert!(legacy_agent_enabled(true, || Some(1)));
    assert!(legacy_agent_enabled(true, || Some(3)));
    assert!(legacy_agent_enabled(true, || Some(4)));
    assert!(!legacy_agent_enabled(true, || Some(2)));
    assert!(
        legacy_agent_enabled(true, || None),
        "a status that cannot be read means on while the file is there"
    );
}

#[test]
fn mac_enable_reports_requires_approval_without_rewriting_a_file_switched_off_in_settings() {
    assert_eq!(legacy_enable_failure(false, Some(2)), None);
    for status in [Some(0), Some(1), Some(3), Some(4), None] {
        assert_eq!(legacy_enable_failure(true, status), None);
    }
    assert_eq!(
        legacy_enable_failure(true, Some(2)),
        Some(LoginItemFailure::NeedsApproval)
    );

    let (fake, _state, log) = FakeLogin::new(FakeState {
        fail_enable: Some(LoginItemFailure::NeedsApproval),
        ..FakeState::default()
    });
    let login = LoginStart::new(Box::new(fake));
    assert_eq!(
        login.set_enabled(true),
        Err(LoginItemFailure::NeedsApproval)
    );
    assert_eq!(calls(&log), ["enable"]);
}

#[test]
fn repair_does_not_rewrite_a_login_file_switched_off_in_system_settings() {
    let (fake, state, log) = FakeLogin::new(FakeState {
        enabled: false,
        stale: true,
        ..FakeState::default()
    });
    let login = LoginStart::new(Box::new(fake));
    assert!(!login.repair_on_normal_open().expect("off stays off"));
    assert_eq!(calls(&log), ["is_enabled"]);
    assert!(
        state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .stale,
        "an entry switched off in System Settings must be left alone"
    );
}

#[test]
fn first_hide_hint_is_shown_once_only_when_notices_are_allowed() {
    let temp = common::temp_dir("ligpit-login-hint");
    let marker = temp.path().join("login-start-hint");
    let mut sent: Vec<Notice> = Vec::new();

    assert!(!show_hide_hint_once(
        false,
        ReminderPermission::Granted,
        &marker,
        |notice| {
            sent.push(notice.clone());
            true
        },
    ));
    assert!(!marker.exists(), "off does not use up the hint");

    assert!(!show_hide_hint_once(
        true,
        ReminderPermission::Denied,
        &marker,
        |notice| {
            sent.push(notice.clone());
            true
        },
    ));
    assert!(!marker.exists(), "denied does not use up the hint");

    let shown = show_hide_hint_once(true, ReminderPermission::Granted, &marker, |notice| {
        sent.push(notice.clone());
        true
    });
    assert!(shown);
    assert!(marker.exists());
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].title, HIDE_HINT_TITLE);
    assert_eq!(sent[0].body, HIDE_HINT_SENTENCE);
    assert!(sent[0].items.is_empty());

    assert!(!show_hide_hint_once(
        true,
        ReminderPermission::Granted,
        &marker,
        |notice| {
            sent.push(notice.clone());
            true
        },
    ));
    assert_eq!(sent.len(), 1, "never shown again");

    let refused_marker = temp.path().join("refused-hint");
    let mut refused_calls = 0;
    assert!(!show_hide_hint_once(
        true,
        ReminderPermission::Granted,
        &refused_marker,
        |_| {
            refused_calls += 1;
            false
        },
    ));
    assert!(!show_hide_hint_once(
        true,
        ReminderPermission::Granted,
        &refused_marker,
        |_| {
            refused_calls += 1;
            true
        },
    ));
    assert_eq!(refused_calls, 1, "a refused notice is not tried again");
}

#[test]
fn only_an_app_copy_in_applications_may_register_on_a_mac() {
    assert!(mac_bundle_is_in_applications(Path::new(
        "/Applications/Ligpit.app/Contents/MacOS/Ligpit"
    )));
    for path in [
        "/Volumes/Ligpit/Ligpit.app/Contents/MacOS/Ligpit",
        "/private/var/folders/ab/cd/T/AppTranslocation/1234/d/Applications/Ligpit.app/Contents/MacOS/Ligpit",
        "/Users/someone/Applications/Ligpit.app/Contents/MacOS/Ligpit",
        "/Applications/Ligpit/Contents/MacOS/Ligpit",
        "/tmp/Ligpit.app/Contents/MacOS/Ligpit",
    ] {
        assert!(
            !mac_bundle_is_in_applications(Path::new(path)),
            "{path} must not register"
        );
    }
}

#[test]
fn stale_login_entries_are_recognized_from_the_saved_launch_path() {
    let plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>Label</key><string>Ligpit</string>
  <key>ProgramArguments</key>
  <array>
    <string>/Applications/Ligpit.app/Contents/MacOS/Ligpit</string>
    <string>--ligpit-hidden</string>
  </array>
</dict></plist>"#;
    let args = plist_program_arguments(plist);
    assert_eq!(
        args,
        vec![
            "/Applications/Ligpit.app/Contents/MacOS/Ligpit".to_string(),
            HIDDEN_START_ARG.to_string(),
        ]
    );
    assert!(!entry_is_stale(&args, HIDDEN_START_ARG, |path| {
        path == "/Applications/Ligpit.app/Contents/MacOS/Ligpit"
    }));
    assert!(entry_is_stale(&args, HIDDEN_START_ARG, |_| false));
    assert!(entry_is_stale(&args[..1], HIDDEN_START_ARG, |_| true));
    assert!(entry_is_stale(&[], HIDDEN_START_ARG, |_| true));

    let escaped = r#"<key>ProgramArguments</key><array><string>/tmp/A &amp; B/Ligpit</string><string>--ligpit-hidden</string></array>"#;
    assert_eq!(
        plist_program_arguments(escaped)[0],
        "/tmp/A & B/Ligpit".to_string()
    );
    assert!(plist_program_arguments("<plist><dict></dict></plist>").is_empty());

    let run = r#""C:\Program Files\Ligpit\Ligpit.exe" --ligpit-hidden"#;
    assert!(!run_command_is_stale(run, HIDDEN_START_ARG, |path| {
        path == r"C:\Program Files\Ligpit\Ligpit.exe"
    }));
    assert!(run_command_is_stale(run, HIDDEN_START_ARG, |_| false));
    assert!(run_command_is_stale(
        r#""C:\Program Files\Ligpit\Ligpit.exe""#,
        HIDDEN_START_ARG,
        |_| true
    ));
    assert!(run_command_is_stale("", HIDDEN_START_ARG, |_| true));
}

#[test]
fn installer_and_docs_remove_the_entry_and_explain_turning_it_off() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let config: serde_json::Value =
        serde_json::from_slice(&common::read_file(&root.join("tauri.conf.json"))).expect("config");
    assert_eq!(config["app"]["windows"][0]["visible"], false);
    assert_eq!(
        config["bundle"]["windows"]["nsis"]["installerHooks"],
        "installer/nsis-hooks.nsh"
    );
    let hooks = String::from_utf8(common::read_file(&root.join("installer/nsis-hooks.nsh")))
        .expect("hooks");
    assert!(hooks.contains("NSIS_HOOK_POSTUNINSTALL"));
    assert!(hooks.contains("DeleteRegValue HKCU"));
    assert!(hooks.contains(r"Software\Microsoft\Windows\CurrentVersion\Run"));
    assert!(hooks.contains("Ligpit"));
    assert!(
        hooks.contains("${If} $UpdateMode <> 1") && hooks.contains("${EndIf}"),
        "updates run the old uninstaller too, so removing the entry must wait for a real removal"
    );
    assert!(
        !hooks.contains("WriteRegStr") && !hooks.contains("NSIS_HOOK_POSTINSTALL"),
        "the installer must never add the login entry by itself"
    );

    let install = String::from_utf8(common::read_file(&root.join("../docs/install.md")))
        .expect("install doc");
    assert!(install.contains("Start when I log in"));
    assert!(install.contains("turn it off before you delete Ligpit"));

    let ipc =
        String::from_utf8(common::read_file(&root.join("../docs/plans/ipc.md"))).expect("ipc doc");
    assert!(ipc.contains("login_start_get"));
    assert!(ipc.contains("login_start_set"));
    assert!(ipc.contains("window_visibility_get"));
    let capability = String::from_utf8(common::read_file(&root.join("capabilities/default.json")))
        .expect("capability");
    assert!(!capability.contains("autostart"));
}

#[test]
fn only_a_released_left_click_on_the_tray_icon_opens_the_window() {
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
    let click = |button, button_state| TrayIconEvent::Click {
        id: "ligpit-tray".into(),
        position: Default::default(),
        rect: Default::default(),
        button,
        button_state,
    };
    let opens = ligpit_lib::login_start::tray_event_opens_window;
    assert!(opens(&click(MouseButton::Left, MouseButtonState::Up)));
    assert!(!opens(&click(MouseButton::Left, MouseButtonState::Down)));
    assert!(!opens(&click(MouseButton::Right, MouseButtonState::Up)));
}
