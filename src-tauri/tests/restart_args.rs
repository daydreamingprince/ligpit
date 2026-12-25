//! The restart after an update must show Ligpit's window, even when the old
//! process started hidden at login. One check guards the updater's call site;
//! the other checks the shared argument helper itself.

use ligpit_lib::login_start::{StartMode, HIDDEN_START_ARG};
use ligpit_lib::updates::restart_arguments;
use std::ffi::OsString;

#[test]
fn the_updater_restart_drops_the_hidden_start_flag() {
    let updater = include_str!("../src/commands/updates.rs");
    let start = updater
        .find("fn schedule_relaunch")
        .expect("schedule_relaunch exists");
    let rest = &updater[start..];
    let end = rest.find("fn run_install").unwrap_or(rest.len());
    let body = &rest[..end];
    assert!(
        body.contains("updates::restart_arguments") || body.contains("visible_start_args"),
        "the update restart must use visible_start_args so a hidden login start opens its window; got:\n{body}"
    );
}

#[test]
fn restart_arguments_drop_only_the_hidden_flag_and_keep_other_arguments_in_order() {
    let args = restart_arguments([
        OsString::from("--some-flag"),
        OsString::from(HIDDEN_START_ARG),
        OsString::from("value"),
        OsString::from("--ligpit-hidden-extra"),
    ]);
    assert_eq!(
        args,
        vec![
            OsString::from("--some-flag"),
            OsString::from("value"),
            OsString::from("--ligpit-hidden-extra"),
        ]
    );
    assert_eq!(StartMode::from_args(&args), StartMode::Window);
    assert_eq!(StartMode::from_args([HIDDEN_START_ARG]), StartMode::Hidden);
}
