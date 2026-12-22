//! Search command over the rebuildable index.

use super::{AppState, CommandError};
use crate::paths;
use crate::search::{self, MatchSource};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::State;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub id: i64,
    pub path: String,
    pub filename: String,
    pub shelf: Option<String>,
    pub year: Option<i32>,
    pub date: Option<String>,
    pub snippet: String,
    pub matched_in: String,
    pub name_match: bool,
}

impl AppState {
    pub fn search(&self, query: impl AsRef<str>) -> Result<Vec<SearchResult>, CommandError> {
        let session = self.session()?;
        let hits = search::search(&session.db, query.as_ref()).map_err(|error| {
            if matches!(error, crate::db::DbError::Closed) {
                CommandError::vault_changed()
            } else {
                CommandError::new("searchFailed", "Search isn't available right now.")
            }
        })?;
        Ok(hits
            .into_iter()
            .map(|hit| SearchResult {
                id: hit.file_id,
                path: hit.vault_rel_path,
                filename: paths::display_safe(&hit.filename),
                shelf: hit.shelf,
                year: hit.year,
                date: hit.date,
                snippet: hit.snippet,
                matched_in: match hit.matched_in {
                    MatchSource::Name => "name",
                    MatchSource::Text => "text",
                    MatchSource::NameAndText => "nameAndText",
                }
                .to_string(),
                name_match: hit.name_match,
            })
            .collect())
    }
}

#[tauri::command]
pub async fn search(
    state: State<'_, Arc<AppState>>,
    query: String,
) -> Result<Vec<SearchResult>, CommandError> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || state.search(&query))
        .await
        .map_err(|_| CommandError::internal())?
}
