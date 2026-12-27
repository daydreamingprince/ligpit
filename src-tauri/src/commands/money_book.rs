//! The Money page: every paper about money, the possible doubles and the CSV.

use super::files::{filed_shelf_kind, resolve_row};
use super::{AppState, CommandError};
use crate::money::{self, DocKind, MoneyDirection, MoneyError, MoneySource};
use crate::money_doubles::{self, Candidate, Decision};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use tauri::State;
use tauri_plugin_dialog::DialogExt;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BookPaper {
    pub id: i64,
    pub date: Option<String>,
    pub store: Option<String>,
    pub item: Option<String>,
    #[serde(rename = "type")]
    pub kind_type: Option<String>,
    pub doc_kind: String,
    /// Whole smallest units as text, or none when the paper has no amount.
    pub total_minor: Option<String>,
    pub currency: Option<String>,
    /// Decimal places of `total_minor`, as saved.
    pub places: u8,
    pub money_direction: Option<MoneyDirection>,
    pub amount_needs_check: bool,
    pub drawer: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PossibleDouble {
    pub ids: Vec<i64>,
    pub count_id: i64,
    pub reason: String,
    pub decision: Option<String>,
}

/// A record that could not be used. Its paper is in no total.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookProblem {
    /// None for a saved answer about doubles.
    pub id: Option<i64>,
    pub name: String,
    /// `damaged`, `newer` or `unread`.
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoneyBook {
    pub today: String,
    pub papers: Vec<BookPaper>,
    pub doubles: Vec<PossibleDouble>,
    pub problems: Vec<BookProblem>,
}

fn answer_failed() -> CommandError {
    CommandError::new("moneyFailed", "That answer couldn’t be saved. Try again.")
}

/// The saved kind, in the page's words.
fn page_kind(kind: DocKind) -> &'static str {
    match kind {
        DocKind::Receipt | DocKind::PaymentScreenshot => "receipt",
        DocKind::Bill | DocKind::Invoice => "bill",
        DocKind::Payslip | DocKind::Refund | DocKind::Quotation | DocKind::Other => "unknown",
    }
}

impl AppState {
    /// Reads only. Amounts come from the money records beside the papers;
    /// names, dates and drawers from the index of the records beside them.
    pub fn money_book(&self) -> Result<MoneyBook, CommandError> {
        let session = self.session()?;
        let index_failed = |error| CommandError::from_db(error, "The index couldn't be read.");
        let rows = session.db.files().map_err(index_failed)?;
        let texts = session.db.fts_ocr_by_id().map_err(index_failed)?;
        let mut seen = HashSet::new();
        let mut papers = Vec::new();
        let mut candidates = Vec::new();
        // Which paper each candidate is.
        let mut candidate_of = Vec::new();
        let mut problems = Vec::new();
        for row in &rows {
            if (row.shelf.is_none() && filed_shelf_kind(row).is_none()) || !seen.insert(&row.sha256)
            {
                // Waiting to be filed, or a second copy of the same paper.
                continue;
            }
            let record = match money::read(&session.root, &row.sha256) {
                Ok(Some(record)) => record,
                Ok(None) => continue,
                Err(error) => {
                    let name = row.vault_rel_path.rsplit('/').next().unwrap_or_default();
                    let reason = match error {
                        MoneyError::UnsupportedVersion { .. } => "newer",
                        MoneyError::Io { .. } => "unread",
                        _ => "damaged",
                    };
                    problems.push(BookProblem {
                        id: Some(row.id),
                        name: name.to_string(),
                        reason: reason.to_string(),
                    });
                    continue;
                }
            };
            let nothing = record.doc_kind == DocKind::Other
                && record.total_minor.is_none()
                && record.source != MoneySource::Typed;
            if nothing || record.money_direction == Some(MoneyDirection::NotPayment) {
                continue;
            }
            if let (Some(way), Some(currency)) = (record.money_direction, &record.currency) {
                candidate_of.push(papers.len());
                candidates.push(Candidate {
                    sha: row.sha256.clone(),
                    way,
                    currency: currency.clone(),
                    amount: record
                        .total_minor
                        .clone()
                        .map(|total| (total, record.places)),
                    shop: row.store_text.as_deref().and_then(money::shop_key),
                    day: row.date_text.as_deref().and_then(|date| date.parse().ok()),
                    reference: texts
                        .get(&row.id)
                        .and_then(|text| money_doubles::reference_in(text)),
                });
            }
            papers.push(BookPaper {
                id: row.id,
                date: row.date_text.clone(),
                store: row.store_text.clone(),
                item: row.item_text.clone(),
                kind_type: record.kind_type,
                doc_kind: page_kind(record.doc_kind).to_string(),
                total_minor: record.total_minor,
                currency: record.currency,
                places: record.places,
                money_direction: record.money_direction,
                amount_needs_check: record.amount_needs_check,
                drawer: filed_shelf_kind(row).map(|shelf| shelf.folder_name().to_string()),
            });
        }

        let answers = money_doubles::read(&session.root).map_err(|_| {
            CommandError::new("moneyFailed", "Your answers couldn’t be read. Try again.")
        })?;
        problems.extend(answers.unusable.iter().map(|name| BookProblem {
            id: None,
            name: name.clone(),
            reason: "damaged".to_string(),
        }));
        problems.sort_by(|a, b| a.name.cmp(&b.name));
        let doubles = money_doubles::groups(&candidates, &answers)
            .into_iter()
            .map(|group| {
                let members: Vec<&BookPaper> = group
                    .members
                    .iter()
                    .map(|&i| &papers[candidate_of[i]])
                    .collect();
                // The paper that can be counted stands for the group, a
                // receipt or payment before a bill.
                let count_id = members
                    .iter()
                    .min_by_key(|paper| {
                        (
                            paper.total_minor.is_none()
                                || paper.amount_needs_check
                                || paper.date.is_none(),
                            paper.doc_kind == "bill",
                        )
                    })
                    .map_or(0, |paper| paper.id);
                PossibleDouble {
                    ids: members.iter().map(|paper| paper.id).collect(),
                    count_id,
                    reason: group.reason,
                    decision: group.decision.map(|_| "same".to_string()),
                }
            })
            .collect();
        Ok(MoneyBook {
            today: chrono::Local::now()
                .date_naive()
                .format("%Y-%m-%d")
                .to_string(),
            papers,
            doubles,
            problems,
        })
    }

    /// `same`, `different`, or none to ask again.
    pub fn money_decide_double(
        &self,
        ids: &[i64],
        decision: Option<&str>,
    ) -> Result<(), CommandError> {
        let decision = match decision {
            None => None,
            Some("same") => Some(Decision::Same),
            Some("different") => Some(Decision::Different),
            Some(_) => return Err(answer_failed()),
        };
        let session = self.session()?;
        let mut shas = HashMap::new();
        for &id in ids {
            shas.insert(resolve_row(&session, id)?.sha256, id);
        }
        if !(2..=50).contains(&shas.len()) {
            return Err(answer_failed());
        }
        let shas: Vec<String> = shas.into_keys().collect();
        let _storage = self.lock_storage();
        self.ensure_session_current(&session)?;
        money_doubles::save(&session.root, &shas, decision, self.next_filed_at_us())
            .map_err(|_| answer_failed())
    }
}

#[tauri::command]
pub async fn money_book(
    state: State<'_, std::sync::Arc<AppState>>,
) -> Result<MoneyBook, CommandError> {
    let state = std::sync::Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || state.money_book())
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn money_decide_double(
    state: State<'_, std::sync::Arc<AppState>>,
    ids: Vec<i64>,
    decision: Option<String>,
) -> Result<(), CommandError> {
    let state = std::sync::Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || {
        state.money_decide_double(&ids, decision.as_deref())
    })
    .await
    .map_err(|_| CommandError::internal())?
}

fn write_csv(path: &Path, rows: &[Vec<String>]) -> Result<(), CommandError> {
    std::fs::write(path, crate::money_csv::csv(rows)).map_err(|_| {
        CommandError::new(
            "saveFailed",
            "The CSV couldn’t be saved. Try another folder.",
        )
    })
}

/// Opens the system print dialog for the window. The page's print stylesheet prints only the receipt.
#[tauri::command]
pub fn money_print(window: tauri::WebviewWindow) -> Result<(), CommandError> {
    window.print().map_err(|_| {
        CommandError::new("printFailed", "The receipt couldn’t be printed. Try again.")
    })
}

/// Asks where to save, then writes the rows. Returns none when cancelled.
#[tauri::command]
pub async fn money_save_csv(
    app: tauri::AppHandle,
    suggested_name: String,
    rows: Vec<Vec<String>>,
) -> Result<Option<String>, CommandError> {
    tauri::async_runtime::spawn_blocking(move || {
        let name = crate::paths::sanitize_full_component(&suggested_name);
        let Some(chosen) = app
            .dialog()
            .file()
            .set_file_name(name)
            .add_filter("CSV", &["csv"])
            .blocking_save_file()
        else {
            return Ok(None);
        };
        let path = chosen.into_path().map_err(|_| CommandError::internal())?;
        write_csv(&path, &rows)?;
        Ok(Some(path.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|_| CommandError::internal())?
}
