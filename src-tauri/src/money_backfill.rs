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
    let Ok(records) = money::list(root) else {
        return (None, None);
    };
    let mut typed: Vec<(Option<i64>, String, String, Option<String>)> = Vec::new();
    for record in records {
        if record.source != MoneySource::Typed {
            continue;
        }
        let Some(currency) = record.currency.as_deref() else {
            continue;
        };
        if amounts::decimal_places(currency).is_none() {
            continue;
        }
        let metadata = metadata::read_metadata(root, &record.sha256).ok().flatten();
        let filed_at = metadata.as_ref().and_then(|value| value.filed_at_us);
        let store = metadata
            .as_ref()
            .and_then(|value| value.store.clone())
            .or_else(|| record.kind_type.clone());
        typed.push((filed_at, currency.to_string(), record.sha256, store));
    }
    typed.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| right.1.cmp(&left.1))
            .then_with(|| right.2.cmp(&left.2))
    });
    let usual_currency = typed.first().map(|(_, currency, _, _)| currency.clone());
    let wanted_shop = shop.map(str::trim).filter(|value| !value.is_empty());
    let shop_currency = wanted_shop.and_then(|wanted| {
        typed
            .iter()
            .find(|(_, _, _, store)| {
                store
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|store| store.eq_ignore_ascii_case(wanted))
            })
            .map(|(_, currency, _, _)| currency.clone())
    });
    (shop_currency, usual_currency)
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

pub(crate) fn read_text(vault: &Path, sha256: &str) -> String {
    metadata::read_ocr_record(vault, sha256)
        .ok()
        .flatten()
        .map(|record| record.text.replace("\r\n", "\n").replace('\r', "\n"))
        .unwrap_or_default()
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
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let text = read_text(root, &current.sha256);
        let filename = basename(&current.vault_rel_path);
        let suggestion = suggestion_for_parts(filename, &text, current.mtime_ms);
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
        if amount_kind_for_doc(suggestion.doc_kind).is_none() {
            continue;
        }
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
