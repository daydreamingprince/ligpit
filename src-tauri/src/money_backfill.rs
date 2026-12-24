//! Fills in money records for papers filed before version 0.2, using only
//! saved text. Records already present are never replaced and the work can
//! stop and continue on a later start.

use crate::amounts::{self, AmountReading, CurrencyChoices, DocumentKind, ReadContext};
use crate::commands::Gates;
use crate::db::{Db, FileRow};
use crate::metadata;
use crate::money::{self, DocKind, MoneyRecord, MoneySource};
use crate::rules::{self, DocKind as RuleDocKind, SuggestInput};
use chrono::{Local, NaiveDate};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Maps the rules' paper kinds to the amount reader's kinds. A guessed
/// receipt keeps its amount only when labels clearly said it is a payment.
pub(crate) fn amount_kind_for_doc(doc_kind: RuleDocKind) -> Option<DocumentKind> {
    match doc_kind {
        RuleDocKind::Receipt | RuleDocKind::Warranty | RuleDocKind::Medical => {
            Some(DocumentKind::Receipt)
        }
        RuleDocKind::Bill => Some(DocumentKind::Bill),
        RuleDocKind::Unknown => Some(DocumentKind::Other),
        RuleDocKind::Letter | RuleDocKind::Id => None,
    }
}

pub(crate) fn money_doc_kind(doc_kind: RuleDocKind) -> DocKind {
    match doc_kind {
        RuleDocKind::Receipt | RuleDocKind::Warranty | RuleDocKind::Medical => DocKind::Receipt,
        RuleDocKind::Bill => DocKind::Bill,
        RuleDocKind::Id => DocKind::Other,
        RuleDocKind::Letter | RuleDocKind::Unknown => DocKind::Other,
    }
}

/// Reads an amount from saved text. When no currency can be known, the
/// amount is still returned in hundredths and marked to be checked, so a
/// later currency choice can rescale it.
pub(crate) fn read_money_from_text(
    text: &str,
    doc_kind: RuleDocKind,
    choices: &CurrencyChoices<'_>,
) -> Option<AmountReading> {
    if matches!(doc_kind, RuleDocKind::Id | RuleDocKind::Letter) {
        return None;
    }
    let kind = amount_kind_for_doc(doc_kind)?;
    let context = ReadContext {
        currency: None,
        choices: *choices,
    };
    let mut reading = amounts::read_total(text, kind, &context);
    if matches!(doc_kind, RuleDocKind::Unknown) && reading.reason == "unlabeled_amount" {
        return None;
    }
    if reading.total_minor.is_none() && reading.currency.is_none() {
        let fallback = amounts::read_total(
            text,
            kind,
            &ReadContext {
                currency: Some("USD"),
                choices: *choices,
            },
        );
        if fallback.total_minor.is_some() {
            reading.total_minor = fallback.total_minor;
            reading.currency = None;
            reading.currency_is_guess = false;
            reading.amount_needs_check = true;
            if reading.money_direction.is_none() {
                reading.money_direction = fallback.money_direction;
            }
            reading.reason = "currency_unknown";
        }
    }
    Some(reading)
}

/// The currency chosen most often for this shop and the most recent usual
/// currency, taken only from typed records. Newest typed records win.
pub(crate) fn typed_currency_choices(
    root: &Path,
    shop: Option<&str>,
) -> (Option<String>, Option<String>) {
    money::typed_currency_choices(root, shop)
}

fn basename(path: &str) -> &str {
    path.rsplit_once('/').map(|(_, name)| name).unwrap_or(path)
}

fn modified_date_from_ms(mtime_ms: i64) -> Option<NaiveDate> {
    if mtime_ms <= 0 {
        return None;
    }
    use chrono::TimeZone;
    Local
        .timestamp_millis_opt(mtime_ms)
        .single()
        .map(|time| time.date_naive())
}

pub(crate) fn read_ocr_text_for_money(vault: &Path, sha256: &str) -> (String, bool) {
    match metadata::read_ocr_record(vault, sha256) {
        Ok(Some(record)) => {
            let finished = matches!(record.state.as_str(), "done" | "partial" | "no_text");
            let text = record.text.replace("\r\n", "\n").replace('\r', "\n");
            (text, finished)
        }
        _ => (String::new(), false),
    }
}

pub(crate) fn read_finished_text(vault: &Path, sha256: &str) -> Option<String> {
    let (text, finished) = read_ocr_text_for_money(vault, sha256);
    finished.then_some(text)
}

pub(crate) fn read_text(vault: &Path, sha256: &str) -> String {
    read_ocr_text_for_money(vault, sha256).0
}

/// Fills the money record when a reading finishes for a paper that is already
/// filed. A badly damaged record is left byte-for-byte alone.
pub(crate) fn fill_after_finished_reading(
    vault: &Path,
    rows: &[FileRow],
    text: &str,
    ocr_state: &str,
) {
    if !matches!(ocr_state, "done" | "partial" | "no_text") {
        return;
    }
    let Some(row) = rows.iter().find(|row| {
        row.shelf.is_some()
            && metadata::is_valid_sha256(&row.sha256)
            && metadata::is_valid_rel_path(&row.vault_rel_path)
    }) else {
        return;
    };
    let Ok(existing) = money::read(vault, &row.sha256) else {
        return;
    };
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let filename = basename(&row.vault_rel_path);
    let suggestion = suggestion_for_parts(filename, &normalized, row.mtime_ms);
    let auto_allowed = !matches!(suggestion.doc_kind, RuleDocKind::Id | RuleDocKind::Letter);
    let shop = metadata::read_metadata(vault, &row.sha256)
        .ok()
        .flatten()
        .and_then(|record| record.store)
        .or_else(|| row.store_text.clone());
    let (shop_currency, usual_currency) = typed_currency_choices(vault, shop.as_deref());
    let choices = CurrencyChoices {
        shop_currency: shop_currency.as_deref(),
        usual_currency: usual_currency.as_deref(),
    };
    let reading = if existing.is_none() && !auto_allowed {
        None
    } else {
        read_money_from_text(&normalized, suggestion.doc_kind, &choices)
    };
    let doc_kind = money_doc_kind(suggestion.doc_kind);
    match existing {
        None => {
            if !auto_allowed {
                return;
            }
            let record = match reading {
                Some(reading) => {
                    MoneyRecord::from_reading(&row.sha256, &row.vault_rel_path, doc_kind, &reading)
                }
                None => MoneyRecord::new(
                    &row.sha256,
                    &row.vault_rel_path,
                    doc_kind,
                    MoneySource::Read,
                ),
            };
            let _ = money::write(vault, &record);
        }
        Some(mut record) => {
            if record.total_minor.is_some() {
                return;
            }
            let Some(reading) = reading else {
                return;
            };
            if money::fill_missing_amount(&mut record, &reading, doc_kind) {
                let _ = money::write(vault, &record);
            }
        }
    }
}

pub(crate) fn suggestion_for_parts(filename: &str, text: &str, mtime_ms: i64) -> rules::Suggestion {
    rules::suggest(SuggestInput {
        filename,
        text,
        today: Local::now().date_naive(),
        date_order: rules::system_date_order(),
        exif_date: None,
        modified_date: modified_date_from_ms(mtime_ms),
    })
}

/// The background job. Stops at the next paper when `cancel` is set.
pub(crate) fn run(root: &Path, db: &Arc<Db>, gates: &Arc<Gates>, cancel: &Arc<AtomicBool>) {
    let Ok(rows) = db.files() else {
        return;
    };
    let mut rows: Vec<FileRow> = rows
        .into_iter()
        .filter(|row| row.shelf.is_some() && metadata::is_valid_sha256(&row.sha256))
        .collect();
    rows.sort_by_key(|row| row.id);
    for (index, row) in rows.into_iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        if matches!(row.ocr_state.as_str(), "queued" | "running") {
            continue;
        }
        match money::read(root, &row.sha256) {
            Ok(Some(_)) | Err(_) => continue,
            Ok(None) => {}
        }
        #[cfg(debug_assertions)]
        testing::pause_at(index, cancel);
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let Ok(gates) = gates.acquire_sha(db, &row.sha256) else {
            continue;
        };
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        match money::read(root, &row.sha256) {
            Ok(Some(_)) | Err(_) => continue,
            Ok(None) => {}
        }
        let Ok(Some(current)) = db.file_by_id(row.id) else {
            continue;
        };
        if current.sha256 != row.sha256 || current.shelf.is_none() {
            continue;
        }
        if matches!(current.ocr_state.as_str(), "queued" | "running") {
            continue;
        }
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let Some(text) = read_finished_text(root, &current.sha256) else {
            continue;
        };
        let filename = basename(&current.vault_rel_path);
        let suggestion = suggestion_for_parts(filename, &text, current.mtime_ms);
        if amount_kind_for_doc(suggestion.doc_kind).is_none() {
            continue;
        }
        let shop = metadata::read_metadata(root, &current.sha256)
            .ok()
            .flatten()
            .and_then(|record| record.store)
            .or_else(|| current.store_text.clone());
        let (shop_currency, usual_currency) = typed_currency_choices(root, shop.as_deref());
        let choices = CurrencyChoices {
            shop_currency: shop_currency.as_deref(),
            usual_currency: usual_currency.as_deref(),
        };
        let reading = read_money_from_text(&text, suggestion.doc_kind, &choices);
        let record = match reading {
            Some(reading) => MoneyRecord::from_backfill(
                &current.sha256,
                &current.vault_rel_path,
                money_doc_kind(suggestion.doc_kind),
                &reading,
            ),
            None => MoneyRecord::new(
                &current.sha256,
                &current.vault_rel_path,
                money_doc_kind(suggestion.doc_kind),
                MoneySource::Backfill,
            ),
        };
        let _ = money::write(root, &record);
        drop(gates);
    }
}

/// Test-only pause control for stopping the background job partway through.
#[cfg(debug_assertions)]
pub mod testing {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex};

    pub struct Pause {
        state: Mutex<(bool, bool)>,
        cv: Condvar,
    }

    impl Pause {
        fn new() -> Self {
            Self {
                state: Mutex::new((false, false)),
                cv: Condvar::new(),
            }
        }

        pub fn wait_reached(&self, timeout: std::time::Duration) -> bool {
            let deadline = std::time::Instant::now() + timeout;
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            while !guard.0 {
                let now = std::time::Instant::now();
                if now >= deadline {
                    return false;
                }
                let (next, _) = self
                    .cv
                    .wait_timeout(guard, deadline - now)
                    .unwrap_or_else(|p| p.into_inner());
                guard = next;
            }
            true
        }

        pub fn release(&self) {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            guard.1 = true;
            self.cv.notify_all();
        }
    }

    static PAUSE: Mutex<Option<(usize, Arc<Pause>)>> = Mutex::new(None);

    pub fn pause_at_index(index: usize) -> Arc<Pause> {
        let pause = Arc::new(Pause::new());
        *PAUSE.lock().unwrap_or_else(|p| p.into_inner()) = Some((index, Arc::clone(&pause)));
        pause
    }

    pub(crate) fn pause_at(index: usize, cancel: &Arc<AtomicBool>) {
        let matching = {
            let mut slot = PAUSE.lock().unwrap_or_else(|p| p.into_inner());
            if slot.as_ref().is_some_and(|(at, _)| *at == index) {
                slot.take().map(|(_, pause)| pause)
            } else {
                None
            }
        };
        let Some(pause) = matching else {
            return;
        };
        let mut guard = pause.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.0 = true;
        pause.cv.notify_all();
        while !guard.1 && !cancel.load(Ordering::SeqCst) {
            let (next, _) = pause
                .cv
                .wait_timeout(guard, std::time::Duration::from_millis(10))
                .unwrap_or_else(|p| p.into_inner());
            guard = next;
        }
    }

    pub fn clear() {
        *PAUSE.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
}
