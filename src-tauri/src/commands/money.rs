//! Reading and changing the money on a filed paper, and taking a change back.

use super::files::{
    ensure_row_path_inside_vault, filed_shelf_kind, map_money_read_error, resolve_row,
    write_money_record, MoneyView,
};
use super::{AppState, CommandError, MoneySetUndoRecord, VaultSession};
use crate::amounts::{self, AmountReading};
use crate::db::FileRow;
use crate::money::{self, DocKind as MoneyDocKind, MoneyDirection, MoneyRecord, MoneySource};
use serde::{Deserialize, Serialize};
use tauri::State;

/// The money of one paper, as its sentence shows it. Returned by `money_get`,
/// `money_set` and `money_undo` so the page does not need another call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneyPaperView {
    pub doc_kind: String,
    pub money: Option<MoneyView>,
    /// The remembered direction saved for this paper's name, when it applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction_saved: Option<DirectionSavedView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectionSavedView {
    pub direction: MoneyDirection,
    pub name: String,
}

fn invalid_amount() -> CommandError {
    CommandError::new("invalidAmount", "That amount isn't valid.")
}

fn invalid_currency() -> CommandError {
    CommandError::new("invalidAmount", "That currency isn't valid.")
}

fn invalid_direction() -> CommandError {
    CommandError::new("invalidAmount", "That money direction isn't valid.")
}

fn map_write_error(_error: money::MoneyError) -> CommandError {
    CommandError::new("moneyFailed", "This paper's amount couldn't be saved.")
}

fn file_changed() -> CommandError {
    CommandError::new("fileChanged", "This file changed, so nothing was changed.")
}

#[derive(Default)]
struct MoneySetEdits {
    total_minor: Option<Option<String>>,
    currency: Option<String>,
    money_direction: Option<MoneyDirection>,
}

impl MoneySetEdits {
    fn has_answer(&self) -> bool {
        self.total_minor.is_some() || self.currency.is_some() || self.money_direction.is_some()
    }
}

fn prepare_money_set(
    total_minor: Option<&str>,
    currency: Option<&str>,
    money_direction: Option<&str>,
) -> Result<MoneySetEdits, CommandError> {
    let total_minor = match total_minor {
        None => None,
        Some("") => Some(None),
        Some(raw) => {
            let Some(value) = money::parse_total_minor_text(raw) else {
                return Err(invalid_amount());
            };
            Some(Some(value.to_string()))
        }
    };
    let currency = match currency {
        None => None,
        Some(raw) => {
            if raw.len() != 3 || !raw.bytes().all(|byte| byte.is_ascii_alphabetic()) {
                return Err(invalid_currency());
            }
            let code = raw.to_ascii_uppercase();
            if amounts::decimal_places(&code).is_none() {
                return Err(invalid_currency());
            }
            Some(code)
        }
    };
    let money_direction = match money_direction {
        None => None,
        Some("out") => Some(MoneyDirection::Out),
        Some("in") => Some(MoneyDirection::In),
        Some("notPayment") | Some("not_payment") => Some(MoneyDirection::NotPayment),
        Some(_) => return Err(invalid_direction()),
    };
    Ok(MoneySetEdits {
        total_minor,
        currency,
        money_direction,
    })
}

fn apply_money_set(record: &mut MoneyRecord, edits: &MoneySetEdits) -> Result<(), CommandError> {
    if !edits.has_answer() {
        return Ok(());
    }
    let old_total_typed = record.total_is_typed();
    let old_currency_typed = record.currency_is_typed();
    record.source = MoneySource::Typed;
    record.total_typed = Some(old_total_typed || edits.total_minor.is_some());
    record.currency_typed = Some(old_currency_typed || edits.currency.is_some());
    if edits.currency.is_some() {
        record.currency_from = None;
    }
    let total_edited = edits.total_minor.is_some();
    if let Some(currency) = edits.currency.as_deref() {
        if total_edited {
            let places = amounts::decimal_places(currency).ok_or_else(invalid_currency)?;
            record.currency = Some(currency.to_string());
            record.places = places;
        } else {
            money::set_currency(record, Some(currency)).map_err(|error| match error {
                money::MoneyError::InvalidCurrency => invalid_currency(),
                _ => invalid_amount(),
            })?;
        }
    }
    if let Some(total) = &edits.total_minor {
        match total {
            Some(value) => {
                record.total_minor = Some(value.clone());
                record.amount_needs_check = false;
                if edits.currency.is_none() {
                    record.places = record
                        .currency
                        .as_deref()
                        .and_then(amounts::decimal_places)
                        .unwrap_or(2);
                }
            }
            None => {
                record.total_minor = None;
                record.amount_needs_check = false;
            }
        }
    }
    if let Some(direction) = edits.money_direction {
        record.money_direction = Some(direction);
    }
    Ok(())
}

fn money_kind_for(doc_kind: &str) -> MoneyDocKind {
    match doc_kind {
        "bill" => MoneyDocKind::Bill,
        "receipt" | "warranty" | "medical" => MoneyDocKind::Receipt,
        _ => MoneyDocKind::Other,
    }
}

fn reading_from_view(view: &MoneyView) -> AmountReading {
    AmountReading {
        total_minor: view
            .total_minor
            .as_deref()
            .and_then(money::parse_total_minor_text),
        // A guess is already in hundredths and is never saved: passing it on
        // would rescale the total a second time.
        currency: view.currency.clone().filter(|_| !view.currency_is_guess),
        money_direction: view.money_direction.map(Into::into),
        amount_needs_check: view.amount_needs_check,
        currency_is_guess: view.currency_is_guess,
        reason: "money_set",
    }
}

impl AppState {
    fn money_result(&self, id: i64) -> Result<MoneyPaperView, CommandError> {
        let suggestion = self.suggest_file(id)?;
        Ok(MoneyPaperView {
            doc_kind: suggestion.doc_kind,
            money: suggestion.money,
            direction_saved: None,
        })
    }

    /// Reads a paper's money without writing anything. A damaged or newer
    /// record is refused instead of being hidden by a fresh reading.
    pub fn money_get(&self, id: i64) -> Result<MoneyPaperView, CommandError> {
        let session = self.session()?;
        let row = resolve_row(&session, id)?;
        ensure_row_path_inside_vault(&session, &row)?;
        money::read(&session.root, &row.sha256).map_err(map_money_read_error)?;
        self.money_result(id)
    }

    /// Changes the amount, currency or direction of a paper by hand.
    /// Only fields that are `Some` are changed; an empty amount clears it.
    /// A record is never created or changed without at least one answer.
    pub fn money_set(
        &self,
        id: i64,
        total_minor: Option<&str>,
        currency: Option<&str>,
        money_direction: Option<&str>,
    ) -> Result<MoneyPaperView, CommandError> {
        let session = self.session()?;
        let initial = resolve_row(&session, id)?;
        ensure_row_path_inside_vault(&session, &initial)?;
        let _gates = self
            .acquire_sha_gates(&session.db, &initial.sha256)
            .map_err(|error| CommandError::from_db(error, "The index couldn't be read."))?;
        let row = resolve_row(&session, id)?;
        ensure_row_path_inside_vault(&session, &row)?;
        if row.sha256 != initial.sha256 {
            return Err(file_changed());
        }
        let mut direction_saved = None;
        {
            let _storage = self.lock_storage();
            self.ensure_session_current(&session)?;
            let existing = money::read(&session.root, &row.sha256).map_err(map_money_read_error)?;
            let edits = prepare_money_set(total_minor, currency, money_direction)?;
            let has_answer = edits.has_answer();
            if existing.is_none() {
                if filed_shelf_kind(&row).is_none() && row.shelf.is_none() {
                    return Err(CommandError::new(
                        "notFiled",
                        "File this paper first, then change its amount.",
                    ));
                }
                if !has_answer {
                    return self.money_result(id);
                }
            }
            if has_answer {
                let before = existing;
                let direction_edit = edits.money_direction.filter(|direction| {
                    matches!(direction, MoneyDirection::In | MoneyDirection::Out)
                });
                let shop = self.shop_for_money_change(&session, &row);
                let shop_key = shop.as_deref().and_then(money::shop_key);
                let direction_before = shop_key
                    .as_deref()
                    .and_then(|key| money::remembered_shop_direction(&session.root, key));
                let direction_remembered = match direction_edit {
                    Some(_) => {
                        let doc_kind = self.suggest_file(id)?.doc_kind;
                        let text = crate::money_backfill::read_text(&session.root, &row.sha256);
                        shop_key.is_some() && money::direction_answer_remembered(&doc_kind, &text)
                    }
                    None => false,
                };
                let mut record = match before.clone() {
                    Some(record) => record,
                    None => self.money_record_to_change(&row, id)?,
                };
                apply_money_set(&mut record, &edits)?;
                let chose_currency = edits.currency.is_some() && record.currency.is_some();
                let answer_at =
                    (chose_currency || direction_remembered).then(|| self.next_filed_at_us());
                if chose_currency {
                    money::mark_typed_answer(&mut record, answer_at.expect("answer time"));
                }
                if direction_remembered {
                    if let (Some(direction), Some(at)) = (direction_edit, answer_at) {
                        money::mark_direction_answer(&mut record, direction, at);
                    }
                }
                if let Some(direction) = direction_edit.filter(|_| direction_remembered) {
                    let name = shop
                        .as_deref()
                        .map(str::trim)
                        .unwrap_or_default()
                        .to_string();
                    if !name.is_empty()
                        && (direction == MoneyDirection::In
                            || direction_before == Some(MoneyDirection::In))
                    {
                        direction_saved = Some(DirectionSavedView { direction, name });
                    }
                }
                if before.as_ref() != Some(&record) {
                    let answer_before = shop_key
                        .as_deref()
                        .and_then(|key| money::remembered_shop_currency(&session.root, key));
                    write_money_record(&session.root, &record)?;
                    {
                        let mut inner = self
                            .inner
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        inner.money_set_undo.insert(
                            id,
                            MoneySetUndoRecord {
                                vault_root: session.root.clone(),
                                id,
                                sha256: row.sha256.clone(),
                                previous: before,
                                written: record.clone(),
                            },
                        );
                    }
                    if let Some(key) = shop_key.as_deref() {
                        let answer_after = money::remembered_shop_currency(&session.root, key);
                        if chose_currency || answer_before != answer_after {
                            let current = answer_after.as_deref().or_else(|| {
                                chose_currency
                                    .then_some(record.currency.as_deref())
                                    .flatten()
                            });
                            crate::money_backfill::notify_shop_answer(
                                &session.root,
                                shop.as_deref(),
                                current,
                            );
                        }
                    }
                }
            }
        }
        let mut view = self.money_result(id)?;
        view.direction_saved = direction_saved;
        Ok(view)
    }

    /// Takes back the last `money_set` on this paper exactly. Refuses when
    /// the record changed since, or when there is nothing to undo.
    pub fn money_undo(&self, id: i64) -> Result<MoneyPaperView, CommandError> {
        let session = self.session()?;
        let initial = resolve_row(&session, id)?;
        ensure_row_path_inside_vault(&session, &initial)?;
        let _gates = self
            .acquire_sha_gates(&session.db, &initial.sha256)
            .map_err(|error| CommandError::from_db(error, "The index couldn't be read."))?;
        let row = resolve_row(&session, id)?;
        ensure_row_path_inside_vault(&session, &row)?;
        if row.sha256 != initial.sha256 {
            return Err(file_changed());
        }
        {
            let _storage = self.lock_storage();
            let snapshot = {
                let inner = self
                    .inner
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                inner
                    .money_set_undo
                    .get(&id)
                    .filter(|record| {
                        record.id == id
                            && record.vault_root == session.root
                            && record.sha256 == row.sha256
                    })
                    .cloned()
            };
            let Some(snapshot) = snapshot else {
                return Err(CommandError::new(
                    "nothingToUndo",
                    "There's nothing to undo.",
                ));
            };
            let current = money::read(&session.root, &row.sha256).map_err(map_money_read_error)?;
            if current.as_ref() != Some(&snapshot.written) {
                return Err(file_changed());
            }
            let shop = self.shop_for_money_change(&session, &row);
            let shop_key = shop.as_deref().and_then(money::shop_key);
            let answer_before = shop_key
                .as_deref()
                .and_then(|key| money::remembered_shop_currency(&session.root, key));
            match snapshot.previous.as_ref() {
                Some(previous) => {
                    money::restore(&session.root, previous).map_err(map_write_error)?
                }
                None => money::remove(&session.root, &row.sha256)
                    .map(|_| ())
                    .map_err(map_write_error)?,
            }
            {
                let mut inner = self
                    .inner
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                inner.money_set_undo.remove(&id);
            }
            if let Some(key) = shop_key.as_deref() {
                let answer_after = money::remembered_shop_currency(&session.root, key);
                if answer_before != answer_after {
                    crate::money_backfill::notify_shop_answer(
                        &session.root,
                        shop.as_deref(),
                        answer_after.as_deref(),
                    );
                }
            }
        }
        self.money_result(id)
    }

    fn money_record_to_change(&self, row: &FileRow, id: i64) -> Result<MoneyRecord, CommandError> {
        let suggestion = self.suggest_file(id)?;
        let doc_kind = money_kind_for(&suggestion.doc_kind);
        match suggestion.money.as_ref() {
            Some(view) => Ok(MoneyRecord::from_reading(
                row.sha256.clone(),
                row.vault_rel_path.clone(),
                doc_kind,
                &reading_from_view(view),
            )),
            None => Ok(MoneyRecord::new(
                row.sha256.clone(),
                row.vault_rel_path.clone(),
                doc_kind,
                MoneySource::Read,
            )),
        }
    }

    fn shop_for_money_change(&self, session: &VaultSession, row: &FileRow) -> Option<String> {
        crate::metadata::read_metadata(&session.root, &row.sha256)
            .ok()
            .flatten()
            .and_then(|record| record.store)
            .or_else(|| row.store_text.clone())
    }
}

#[tauri::command]
pub async fn money_get(
    state: State<'_, std::sync::Arc<AppState>>,
    id: i64,
) -> Result<MoneyPaperView, CommandError> {
    let state = std::sync::Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || state.money_get(id))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn money_set(
    state: State<'_, std::sync::Arc<AppState>>,
    id: i64,
    total_minor: Option<String>,
    currency: Option<String>,
    money_direction: Option<String>,
) -> Result<MoneyPaperView, CommandError> {
    let state = std::sync::Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || {
        state.money_set(
            id,
            total_minor.as_deref(),
            currency.as_deref(),
            money_direction.as_deref(),
        )
    })
    .await
    .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn money_undo(
    state: State<'_, std::sync::Arc<AppState>>,
    id: i64,
) -> Result<MoneyPaperView, CommandError> {
    let state = std::sync::Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || state.money_undo(id))
        .await
        .map_err(|_| CommandError::internal())?
}
