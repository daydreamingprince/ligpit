//! Search command over the rebuildable index.

use super::{AppState, CommandError};
use crate::paths;
use crate::search::{self, MatchSource, SearchQuery};
use serde::{Deserialize, Serialize};
use std::ops::Deref;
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
    pub reading_state: String,
    pub missing: bool,
}

/// A close word tried instead of the literal words because they found nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchCorrection {
    pub typed: String,
    pub used: String,
}

/// The true number of matching papers in each part of the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchGroups {
    pub dated: usize,
    pub names: usize,
    pub words: usize,
}

/// The date range the typed words stand for, added to the words search.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypedDateRange {
    pub from: String,
    pub to: String,
}

/// What one search question returns: the true total, the requested page and
/// whether a close word was used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchAnswer {
    pub total: usize,
    pub groups: SearchGroups,
    pub results: Vec<SearchResult>,
    pub correction: Option<SearchCorrection>,
}

impl Deref for SearchAnswer {
    type Target = [SearchResult];

    fn deref(&self) -> &[SearchResult] {
        &self.results
    }
}

fn map_error(error: crate::db::DbError) -> CommandError {
    if matches!(error, crate::db::DbError::Closed) {
        CommandError::vault_changed()
    } else {
        CommandError::new("searchFailed", "Search isn't available right now.")
    }
}

fn result_from_hit(hit: search::SearchHit) -> SearchResult {
    SearchResult {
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
        reading_state: hit.reading_state.as_str().to_string(),
        missing: hit.missing,
    }
}

impl AppState {
    pub fn search(&self, query: impl AsRef<str>) -> Result<SearchAnswer, CommandError> {
        self.search_page(query, search::DEFAULT_LIMIT, 0)
    }

    pub fn search_page(
        &self,
        query: impl AsRef<str>,
        limit: usize,
        offset: usize,
    ) -> Result<SearchAnswer, CommandError> {
        self.search_range(query, None, None, limit, offset)
    }

    pub fn search_range(
        &self,
        query: impl AsRef<str>,
        from: Option<&str>,
        to: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<SearchAnswer, CommandError> {
        self.search_range_and_date(query, from, to, None, limit, offset)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn search_range_and_date(
        &self,
        query: impl AsRef<str>,
        from: Option<&str>,
        to: Option<&str>,
        typed_date: Option<&TypedDateRange>,
        limit: usize,
        offset: usize,
    ) -> Result<SearchAnswer, CommandError> {
        let session = self.session()?;
        let _ = search::refresh_qr_search(&session.root, &session.db);
        let answer = search::search_page(
            &session.db,
            SearchQuery::new(query.as_ref())
                .dates(from, to)
                .typed_dates(
                    typed_date.map(|date| date.from.as_str()),
                    typed_date.map(|date| date.to.as_str()),
                )
                .page(limit, offset),
        )
        .map_err(map_error)?;
        Ok(SearchAnswer {
            total: answer.total,
            groups: SearchGroups {
                dated: answer.groups.dated,
                names: answer.groups.names,
                words: answer.groups.words,
            },
            results: answer.hits.into_iter().map(result_from_hit).collect(),
            correction: answer.correction.map(|correction| SearchCorrection {
                typed: correction.typed,
                used: correction.used,
            }),
        })
    }
}

#[tauri::command]
pub async fn search(
    state: State<'_, Arc<AppState>>,
    query: String,
    from: Option<String>,
    to: Option<String>,
    typed_date: Option<TypedDateRange>,
    limit: Option<usize>,
    offset: Option<usize>,
) -> Result<SearchAnswer, CommandError> {
    let state = Arc::clone(state.inner());
    let limit = limit.unwrap_or(search::DEFAULT_LIMIT);
    let offset = offset.unwrap_or(0);
    tauri::async_runtime::spawn_blocking(move || {
        state.search_range_and_date(
            &query,
            from.as_deref(),
            to.as_deref(),
            typed_date.as_ref(),
            limit,
            offset,
        )
    })
    .await
    .map_err(|_| CommandError::internal())?
}
