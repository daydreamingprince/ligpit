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
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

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
    let reading = amounts::read_total(text, kind, &context);
    if matches!(doc_kind, RuleDocKind::Unknown) && reading.reason == "unlabeled_amount" {
        return None;
    }
    Some(reading)
}

/// Whether a reading got its sure currency only from the shop's remembered
/// answer, rather than from a code, symbol or clue on the paper.
pub(crate) fn reading_uses_shop_currency(
    text: &str,
    choices: &CurrencyChoices<'_>,
    reading: &AmountReading,
) -> bool {
    if reading.currency.is_none() || reading.currency_is_guess {
        return false;
    }
    let choice = amounts::resolve_currency(text, *choices);
    !choice.is_guess
        && matches!(choice.reason, "shop_guess" | "dollar_shop_guess")
        && choice.currency.as_deref() == reading.currency.as_deref()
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

/// Whether the saved reading is at least as new as the money record. Equal
/// times are checked too, so a fast write on a coarse clock is not missed.
fn saved_reading_is_newer(root: &Path, sha256: &str) -> bool {
    let Ok(reading) = fs::metadata(metadata::ocr_path(root, sha256)) else {
        return false;
    };
    let Ok(money) = fs::metadata(money::record_path(root, sha256)) else {
        return false;
    };
    match (reading.modified(), money.modified()) {
        (Ok(reading_time), Ok(money_time)) => reading_time >= money_time,
        _ => false,
    }
}

enum WorkerMessage {
    ReadingFinished(String),
    ShopAnswer {
        shop_key: String,
        currency: Option<String>,
    },
}

struct WorkerEntry {
    token: u64,
    sender: Sender<WorkerMessage>,
    activity: Arc<WorkerActivity>,
}

struct WorkerActivity {
    state: Mutex<(bool, usize)>,
    changed: Condvar,
}

impl WorkerActivity {
    fn new() -> Self {
        Self {
            // The initial backfill counts as work until the thread finishes it.
            state: Mutex::new((true, 0)),
            changed: Condvar::new(),
        }
    }

    fn set_busy(&self, busy: bool, finished_one: bool) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.0 = busy;
        if finished_one {
            state.1 = state.1.saturating_sub(1);
        }
        self.changed.notify_all();
    }

    fn note_message(&self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.1 += 1;
        self.changed.notify_all();
    }

    fn drop_message(&self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.1 = state.1.saturating_sub(1);
        self.changed.notify_all();
    }

    fn close(&self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.0 = false;
        state.1 = 0;
        self.changed.notify_all();
    }

    fn wait_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        while state.0 || state.1 > 0 {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (next, _) = self
                .changed
                .wait_timeout(state, deadline.saturating_duration_since(now))
                .unwrap_or_else(|p| p.into_inner());
            state = next;
        }
        true
    }
}

static WORKERS: Mutex<Option<HashMap<PathBuf, WorkerEntry>>> = Mutex::new(None);
static NEXT_WORKER: AtomicU64 = AtomicU64::new(1);

/// Starts the one background money thread for a folder. It loads the choice
/// cache, runs the backfill, then stays alive for papers named later.
pub(crate) fn spawn_worker(
    root: PathBuf,
    db: Arc<Db>,
    gates: Arc<Gates>,
    cancel: Arc<AtomicBool>,
) -> Option<(u64, JoinHandle<()>)> {
    let (sender, receiver) = mpsc::channel::<WorkerMessage>();
    let token = NEXT_WORKER.fetch_add(1, Ordering::SeqCst);
    let activity = Arc::new(WorkerActivity::new());
    {
        let mut guard = WORKERS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.get_or_insert_with(HashMap::new).insert(
            root.clone(),
            WorkerEntry {
                token,
                sender,
                activity: Arc::clone(&activity),
            },
        );
    }
    let thread_root = root.clone();
    let thread_token = token;
    let thread_activity = Arc::clone(&activity);
    match std::thread::Builder::new()
        .name("ligpit-money-backfill".to_string())
        .spawn(move || {
            run_worker(
                &thread_root,
                &db,
                &gates,
                &cancel,
                receiver,
                &thread_activity,
            );
            unregister_worker(&thread_root, thread_token);
        }) {
        Ok(handle) => Some((token, handle)),
        Err(_) => {
            unregister_worker(&root, token);
            None
        }
    }
}

/// Waits until the folder's money thread has finished its backfill and any
/// message it was asked to handle. Used by tests that inspect the folder
/// after background work.
pub(crate) fn wait_until_idle(vault: &Path, timeout: Duration) -> bool {
    let activity = {
        let guard = WORKERS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .as_ref()
            .and_then(|map| map.get(vault))
            .map(|entry| Arc::clone(&entry.activity))
    };
    match activity {
        Some(activity) => activity.wait_idle(timeout),
        None => true,
    }
}

pub(crate) fn unregister_worker(vault: &Path, token: u64) {
    let mut guard = WORKERS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(map) = guard.as_mut() else {
        return;
    };
    if map.get(vault).is_some_and(|entry| entry.token == token) {
        if let Some(entry) = map.remove(vault) {
            entry.activity.close();
        }
    }
}

/// Names a paper whose reading just finished to the background money thread.
/// This never waits for a gate, so it is safe on the reading thread.
pub(crate) fn notify_reading_finished(vault: &Path, sha256: &str) {
    let target = {
        let guard = WORKERS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .as_ref()
            .and_then(|map| map.get(vault))
            .map(|entry| (entry.sender.clone(), Arc::clone(&entry.activity)))
    };
    if let Some((sender, activity)) = target {
        activity.note_message();
        if sender
            .send(WorkerMessage::ReadingFinished(sha256.to_string()))
            .is_err()
        {
            activity.drop_message();
        }
    }
}

/// Names a shop answer to the background money thread. Filing sends this
/// instead of scanning or changing other papers on its own thread.
pub(crate) fn notify_shop_answer(vault: &Path, shop: Option<&str>, currency: Option<&str>) {
    let Some(shop_key) = shop.and_then(money::shop_key) else {
        return;
    };
    let target = {
        let guard = WORKERS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .as_ref()
            .and_then(|map| map.get(vault))
            .map(|entry| (entry.sender.clone(), Arc::clone(&entry.activity)))
    };
    if let Some((sender, activity)) = target {
        activity.note_message();
        if sender
            .send(WorkerMessage::ShopAnswer {
                shop_key,
                currency: currency.map(str::to_string),
            })
            .is_err()
        {
            activity.drop_message();
        }
    }
}

fn run_worker(
    root: &Path,
    db: &Arc<Db>,
    gates: &Arc<Gates>,
    cancel: &Arc<AtomicBool>,
    receiver: Receiver<WorkerMessage>,
    activity: &WorkerActivity,
) {
    let _ = money::load_choice_cache(root, Some(cancel));
    if cancel.load(Ordering::SeqCst) {
        activity.close();
        return;
    }
    run_backfill(root, db, gates, cancel);
    crate::money::drop_choice_cache_records(root);
    activity.set_busy(false, false);
    #[cfg(debug_assertions)]
    testing::note_worker_waiting();
    loop {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        match receiver.recv() {
            Ok(WorkerMessage::ReadingFinished(sha256)) => {
                if cancel.load(Ordering::SeqCst) {
                    break;
                }
                activity.set_busy(true, false);
                fill_named(root, db, gates, cancel, &sha256);
                activity.set_busy(false, true);
                #[cfg(debug_assertions)]
                testing::note_fill_done();
            }
            Ok(WorkerMessage::ShopAnswer { shop_key, currency }) => {
                if cancel.load(Ordering::SeqCst) {
                    break;
                }
                activity.set_busy(true, false);
                fill_shop_answer(root, db, gates, cancel, &shop_key, currency.as_deref());
                activity.set_busy(false, true);
                #[cfg(debug_assertions)]
                testing::note_fill_done();
            }
            Err(_) => break,
        }
    }
    activity.close();
}

fn store_for_sha(root: &Path, db: &Db, sha256: &str) -> Option<String> {
    metadata::read_metadata(root, sha256)
        .ok()
        .flatten()
        .and_then(|record| record.store)
        .or_else(|| {
            db.files_by_sha(sha256)
                .ok()
                .and_then(|rows| rows.into_iter().find_map(|row| row.store_text))
        })
}

fn shop_answer_current(root: &Path, shop_key: &str, currency: Option<&str>) -> bool {
    money::remembered_shop_currency_is_known(root, shop_key)
        && money::remembered_shop_currency(root, shop_key).as_deref() == currency
}

/// Fills older untyped papers for one shop answer. Every paper is checked
/// again under its own gates, and the answer, the paper's shop and the
/// record are checked again before writing so Undo, a newer answer, a typed
/// amount, record removal or closing all win.
fn fill_shop_answer(
    root: &Path,
    db: &Arc<Db>,
    gates: &Arc<Gates>,
    cancel: &Arc<AtomicBool>,
    shop_key: &str,
    currency: Option<&str>,
) {
    if !shop_answer_current(root, shop_key, currency) {
        return;
    }
    let Ok(records) = money::list(root) else {
        return;
    };
    for record in records {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        if !shop_answer_current(root, shop_key, currency) {
            break;
        }
        if record.currency_is_typed() {
            continue;
        }
        let marked = record.currency_from == Some(money::CurrencyFrom::Shop);
        if !marked && record.currency.is_some() {
            continue;
        }
        if !marked && currency.is_none() {
            continue;
        }
        let sha256 = record.sha256;
        let matches_shop = || {
            store_for_sha(root, db, &sha256)
                .as_deref()
                .and_then(money::shop_key)
                .as_deref()
                == Some(shop_key)
        };
        if !matches_shop() {
            continue;
        }
        #[cfg(debug_assertions)]
        testing::maybe_pause_before_fill(&sha256, Some(cancel));
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        if !shop_answer_current(root, shop_key, currency) {
            break;
        }
        let Ok(Some(_gates)) = gates.acquire_sha_until(db, &sha256, cancel) else {
            if cancel.load(Ordering::SeqCst) {
                break;
            }
            continue;
        };
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        if !shop_answer_current(root, shop_key, currency) {
            break;
        }
        let Ok(Some(mut current)) = money::read(root, &sha256) else {
            continue;
        };
        if current.currency_is_typed() {
            continue;
        }
        let current_marked = current.currency_from == Some(money::CurrencyFrom::Shop);
        if !current_marked && current.currency.is_some() {
            continue;
        }
        if !current_marked && currency.is_none() {
            continue;
        }
        if !matches_shop() {
            continue;
        }
        if !shop_answer_current(root, shop_key, currency) {
            break;
        }
        let changed = match money::follow_shop_currency(&mut current, currency) {
            Ok(changed) => changed,
            Err(_) => continue,
        };
        if !changed {
            continue;
        }
        if !shop_answer_current(root, shop_key, currency) {
            break;
        }
        let _ = money::write(root, &current);
        drop(_gates);
    }
}

/// Fills or updates a money record for one named paper under the usual
/// gates, reading everything again after taking them. A badly damaged record
/// is left alone.
fn fill_named(
    root: &Path,
    db: &Arc<Db>,
    gates: &Arc<Gates>,
    cancel: &Arc<AtomicBool>,
    sha256: &str,
) {
    if !metadata::is_valid_sha256(sha256) {
        return;
    }
    #[cfg(debug_assertions)]
    testing::maybe_pause_before_fill(sha256, Some(cancel));
    if cancel.load(Ordering::SeqCst) {
        return;
    }
    let Ok(Some(_gates)) = gates.acquire_sha_until(db, sha256, cancel) else {
        return;
    };
    if cancel.load(Ordering::SeqCst) {
        return;
    }
    let Ok(existing) = money::read(root, sha256) else {
        return;
    };
    let Ok(rows) = db.files_by_sha(sha256) else {
        return;
    };
    let row = rows
        .iter()
        .find(|row| row.shelf.is_some() && metadata::is_valid_rel_path(&row.vault_rel_path))
        .cloned()
        .or_else(|| {
            if existing.is_some() {
                rows.into_iter()
                    .find(|row| metadata::is_valid_rel_path(&row.vault_rel_path))
            } else {
                None
            }
        });
    let Some(row) = row else {
        return;
    };
    if matches!(row.ocr_state.as_str(), "queued" | "running") {
        return;
    }
    let Some(text) = read_finished_text(root, sha256) else {
        return;
    };
    let filename = basename(&row.vault_rel_path);
    let suggestion = suggestion_for_parts(filename, &text, row.mtime_ms);
    let auto_allowed = !matches!(suggestion.doc_kind, RuleDocKind::Id | RuleDocKind::Letter);
    let shop = metadata::read_metadata(root, sha256)
        .ok()
        .flatten()
        .and_then(|record| record.store)
        .or_else(|| row.store_text.clone());
    let (shop_currency, usual_currency) = typed_currency_choices(root, shop.as_deref());
    let choices = CurrencyChoices {
        shop_currency: shop_currency.as_deref(),
        usual_currency: usual_currency.as_deref(),
    };
    let reading = if existing.is_none() && !auto_allowed {
        None
    } else {
        read_money_from_text(&text, suggestion.doc_kind, &choices)
    };
    let doc_kind = money_doc_kind(suggestion.doc_kind);
    match existing {
        None => {
            if !auto_allowed {
                return;
            }
            let record = match reading {
                Some(reading) => {
                    let from_shop = reading_uses_shop_currency(&text, &choices, &reading);
                    let mut record =
                        MoneyRecord::from_reading(sha256, &row.vault_rel_path, doc_kind, &reading);
                    if from_shop {
                        record.mark_currency_from_shop();
                    }
                    record
                }
                None => MoneyRecord::new(sha256, &row.vault_rel_path, doc_kind, MoneySource::Read),
            };
            let _ = money::write(root, &record);
        }
        Some(mut record) => {
            let Some(reading) = reading else {
                return;
            };
            let from_shop = reading_uses_shop_currency(&text, &choices, &reading);
            if money::apply_new_reading(
                &mut record,
                &reading,
                doc_kind,
                shop_currency.as_deref(),
                from_shop,
            ) {
                let _ = money::write(root, &record);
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

fn heal_money_paths(
    root: &Path,
    db: &Arc<Db>,
    gates: &Arc<Gates>,
    cancel: &Arc<AtomicBool>,
    rows: &[FileRow],
) {
    let mut paths_by_sha: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for row in rows {
        if metadata::is_valid_sha256(&row.sha256)
            && metadata::is_valid_rel_path(&row.vault_rel_path)
        {
            paths_by_sha
                .entry(row.sha256.as_str())
                .or_default()
                .push(row.vault_rel_path.as_str());
        }
    }
    for (sha256, paths) in paths_by_sha {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        match money::cached_record_path_matches(root, sha256, &paths) {
            Some(false) => {}
            Some(true) | None => continue,
        }
        let Ok(Some(_gates)) = gates.acquire_sha_until(db, sha256, cancel) else {
            continue;
        };
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let Ok(current_rows) = db.files_by_sha(sha256) else {
            continue;
        };
        let mut current_paths: Vec<&str> = current_rows
            .iter()
            .filter(|row| metadata::is_valid_rel_path(&row.vault_rel_path))
            .map(|row| row.vault_rel_path.as_str())
            .collect();
        current_paths.sort_unstable();
        current_paths.dedup();
        if current_paths.is_empty() {
            continue;
        }
        match money::cached_record_path_matches(root, sha256, &current_paths) {
            Some(false) => {}
            Some(true) | None => continue,
        }
        let target = money_heal_target(root, sha256, &current_paths);
        // Read the record again from disk under the gate: another Ligpit or
        // a sync tool may have saved newer values after the session's list.
        let Ok(Some(mut current)) = money::read(root, sha256) else {
            continue;
        };
        if current_paths
            .iter()
            .any(|path| metadata::same_rel_path(path, &current.last_known_rel_path))
        {
            continue;
        }
        if metadata::same_rel_path(&current.last_known_rel_path, target) {
            continue;
        }
        current.last_known_rel_path = target.to_string();
        let _ = money::write(root, &current);
        drop(_gates);
    }
}

fn money_heal_target<'a>(root: &Path, sha256: &str, paths: &[&'a str]) -> &'a str {
    if paths.len() > 1 {
        if let Ok(Some(saved)) = metadata::read_metadata(root, sha256) {
            if let Some(found) = paths
                .iter()
                .copied()
                .find(|path| metadata::same_rel_path(path, &saved.last_known_rel_path))
            {
                return found;
            }
        }
    }
    paths[0]
}

/// The backfill part of the background job. Stops at the next paper when
/// `cancel` is set. Existing read records follow a newer saved reading, and
/// open records use a remembered shop answer; typed values are left alone.
fn run_backfill(root: &Path, db: &Arc<Db>, gates: &Arc<Gates>, cancel: &Arc<AtomicBool>) {
    let Ok(rows) = db.files() else {
        return;
    };
    heal_money_paths(root, db, gates, cancel, &rows);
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
        let existing = match money::cached_record_or_read(root, &row.sha256) {
            Ok(Some(record)) => Some(record),
            Ok(None) => None,
            Err(_) => continue,
        };
        if let Some(record) = existing.as_ref() {
            if !record.has_read_fields() {
                continue;
            }
            let newer_reading = saved_reading_is_newer(root, &row.sha256);
            let needs_shop_answer = if newer_reading || record.currency_is_typed() {
                false
            } else if record.currency_from == Some(money::CurrencyFrom::Shop) {
                let store = store_for_sha(root, db, &row.sha256);
                let answer = typed_currency_choices(root, store.as_deref()).0;
                answer.as_deref() != record.currency.as_deref()
            } else if record.currency.is_none() {
                let store = store_for_sha(root, db, &row.sha256);
                typed_currency_choices(root, store.as_deref()).0.is_some()
            } else {
                false
            };
            if !newer_reading && !needs_shop_answer {
                continue;
            }
        }
        #[cfg(debug_assertions)]
        testing::pause_at(index, cancel);
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let Ok(Some(gates)) = gates.acquire_sha_until(db, &row.sha256, cancel) else {
            continue;
        };
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let existing = match money::read(root, &row.sha256) {
            Ok(Some(record)) => Some(record),
            Ok(None) => None,
            Err(_) => continue,
        };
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
        let store = store_for_sha(root, db, &current.sha256);
        let shop_answer = typed_currency_choices(root, store.as_deref()).0;
        if let Some(mut record) = existing {
            if !record.has_read_fields() {
                continue;
            }
            let filename = basename(&current.vault_rel_path);
            let choices = CurrencyChoices {
                shop_currency: shop_answer.as_deref(),
                usual_currency: None,
            };
            let mut changed = false;
            if saved_reading_is_newer(root, &current.sha256) {
                if let Some(text) = read_finished_text(root, &current.sha256) {
                    let suggestion = suggestion_for_parts(filename, &text, current.mtime_ms);
                    if let Some(reading) =
                        read_money_from_text(&text, suggestion.doc_kind, &choices)
                    {
                        let from_shop = reading_uses_shop_currency(&text, &choices, &reading);
                        changed = money::apply_new_reading(
                            &mut record,
                            &reading,
                            money_doc_kind(suggestion.doc_kind),
                            shop_answer.as_deref(),
                            from_shop,
                        );
                    }
                }
            }
            if !changed && !record.currency_is_typed() {
                let marked = record.currency_from == Some(money::CurrencyFrom::Shop);
                if marked || (record.currency.is_none() && shop_answer.is_some()) {
                    if let Ok(followed) =
                        money::follow_shop_currency(&mut record, shop_answer.as_deref())
                    {
                        changed = followed;
                    }
                }
            }
            if changed {
                let _ = money::write(root, &record);
            }
            drop(gates);
            continue;
        }
        let Some(text) = read_finished_text(root, &current.sha256) else {
            continue;
        };
        let filename = basename(&current.vault_rel_path);
        let suggestion = suggestion_for_parts(filename, &text, current.mtime_ms);
        if amount_kind_for_doc(suggestion.doc_kind).is_none() {
            continue;
        }
        let choices = CurrencyChoices {
            shop_currency: shop_answer.as_deref(),
            usual_currency: None,
        };
        let reading = read_money_from_text(&text, suggestion.doc_kind, &choices);
        let record = match reading {
            Some(reading) => {
                let from_shop = reading_uses_shop_currency(&text, &choices, &reading);
                let mut record = MoneyRecord::from_backfill(
                    &current.sha256,
                    &current.vault_rel_path,
                    money_doc_kind(suggestion.doc_kind),
                    &reading,
                );
                if from_shop {
                    record.mark_currency_from_shop();
                }
                record
            }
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
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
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

        fn enter_and_wait(&self, cancel: Option<&Arc<AtomicBool>>) {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            guard.0 = true;
            self.cv.notify_all();
            while !guard.1 && !cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
                let (next, _) = self
                    .cv
                    .wait_timeout(guard, std::time::Duration::from_millis(10))
                    .unwrap_or_else(|p| p.into_inner());
                guard = next;
            }
        }
    }

    static PAUSE: Mutex<Option<(usize, Arc<Pause>)>> = Mutex::new(None);
    static PAUSE_FILL: Mutex<Vec<(String, Arc<Pause>)>> = Mutex::new(Vec::new());
    static FILLS_DONE: AtomicUsize = AtomicUsize::new(0);
    static WORKER_WAITS: AtomicUsize = AtomicUsize::new(0);
    static WORKER_TIMEOUTS: AtomicUsize = AtomicUsize::new(0);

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
        pause.enter_and_wait(Some(cancel));
    }

    pub fn pause_before_fill(sha256: &str) -> Arc<Pause> {
        let pause = Arc::new(Pause::new());
        PAUSE_FILL
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((sha256.to_string(), Arc::clone(&pause)));
        pause
    }

    pub(crate) fn maybe_pause_before_fill(sha256: &str, cancel: Option<&Arc<AtomicBool>>) {
        let matching = {
            let mut slot = PAUSE_FILL.lock().unwrap_or_else(|p| p.into_inner());
            let Some(index) = slot.iter().position(|(at, _)| at == sha256) else {
                return;
            };
            slot.remove(index).1
        };
        matching.enter_and_wait(cancel);
    }

    pub fn fills_done() -> usize {
        FILLS_DONE.load(Ordering::SeqCst)
    }

    pub fn reset_fills_done() {
        FILLS_DONE.store(0, Ordering::SeqCst);
    }

    pub(crate) fn note_fill_done() {
        FILLS_DONE.fetch_add(1, Ordering::SeqCst);
    }

    pub fn worker_waits() -> usize {
        WORKER_WAITS.load(Ordering::SeqCst)
    }

    pub fn worker_timeouts() -> usize {
        WORKER_TIMEOUTS.load(Ordering::SeqCst)
    }

    pub fn reset_worker_timeouts() {
        WORKER_TIMEOUTS.store(0, Ordering::SeqCst);
    }

    pub(crate) fn note_worker_waiting() {
        WORKER_WAITS.fetch_add(1, Ordering::SeqCst);
    }

    pub fn clear() {
        *PAUSE.lock().unwrap_or_else(|p| p.into_inner()) = None;
        PAUSE_FILL.lock().unwrap_or_else(|p| p.into_inner()).clear();
        FILLS_DONE.store(0, Ordering::SeqCst);
    }
}
