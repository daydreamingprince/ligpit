//! The window's own login start commands and hidden-window visibility.
//!
//! The frontend never calls the autostart plugin directly: these commands keep
//! the plugin's JavaScript surface closed and enforce the Mac Applications rule.

use super::CommandError;
use crate::login_start::{
    LoginItemFailure, LoginStart, WindowVisibility, LOGIN_START_NEEDS_APPROVAL_MESSAGE,
    LOGIN_START_REFUSED_MESSAGE, LOGIN_START_UNAVAILABLE_MESSAGE, NOT_IN_APPLICATIONS_MESSAGE,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::State;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginStartState {
    pub enabled: bool,
}

fn map_set_failure(failure: LoginItemFailure) -> CommandError {
    match failure {
        LoginItemFailure::NotInApplications => {
            CommandError::new("notInApplications", NOT_IN_APPLICATIONS_MESSAGE)
        }
        LoginItemFailure::Refused => {
            CommandError::new("loginStartRefused", LOGIN_START_REFUSED_MESSAGE)
        }
        LoginItemFailure::NeedsApproval => CommandError::new(
            "loginStartNeedsApproval",
            LOGIN_START_NEEDS_APPROVAL_MESSAGE,
        ),
    }
}

fn map_read_failure(_failure: LoginItemFailure) -> CommandError {
    CommandError::new("loginStartUnavailable", LOGIN_START_UNAVAILABLE_MESSAGE)
}

#[tauri::command]
pub fn login_start_get(state: State<'_, Arc<LoginStart>>) -> Result<LoginStartState, CommandError> {
    state
        .is_enabled()
        .map(|enabled| LoginStartState { enabled })
        .map_err(map_read_failure)
}

#[tauri::command]
pub fn login_start_set(
    app: tauri::AppHandle,
    state: State<'_, Arc<LoginStart>>,
    enabled: bool,
) -> Result<LoginStartState, CommandError> {
    let result = state.set_enabled(enabled);
    let actual = match &result {
        Ok(actual) => Some(*actual),
        Err(_) => state.is_enabled().ok(),
    };
    if let Some(actual) = actual {
        crate::login_start::sync_windows_tray(&app, actual);
    }
    result
        .map(|enabled| LoginStartState { enabled })
        .map_err(map_set_failure)
}

#[tauri::command]
pub fn window_visibility_get(state: State<'_, WindowVisibility>) -> bool {
    state.is_shown()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_refusal_says_where_to_go() {
        let error = map_set_failure(LoginItemFailure::NeedsApproval);
        assert_eq!(error.code, "loginStartNeedsApproval");
        assert_eq!(
            error.message,
            "Ligpit is turned off in System Settings. Turn it on under General → Login Items."
        );
    }
}
