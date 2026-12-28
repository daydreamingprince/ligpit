//! The Money page: every paper about money, the possible doubles and the CSV.

use super::files::{filed_shelf_kind, resolve_row};
use super::{AppState, CommandError};
use crate::money::{self, DocKind, MoneyDirection, MoneyError, MoneySource};
use crate::money_doubles::{self, Answers, Candidate, Decision};
use crate::money_sources::{self, SourceError};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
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

/// A paper that can appear in a total as it stands.
fn countable(paper: &BookPaper) -> bool {
    matches!(
        paper.money_direction,
        Some(MoneyDirection::Out | MoneyDirection::In)
    ) && paper.total_minor.is_some()
        && paper.currency.is_some()
        && !paper.amount_needs_check
        && paper.date.is_some()
}

fn same_money(a: &BookPaper, b: &BookPaper) -> bool {
    a.money_direction.is_some()
        && a.money_direction == b.money_direction
        && a.currency.is_some()
        && a.currency == b.currency
        && a.total_minor.is_some()
        && a.total_minor == b.total_minor
}

#[derive(Debug, Clone, Copy)]
enum Direct {
    Alone,
    Suppress,
    Open(usize),
}

fn find_cycle(edges: &HashMap<usize, usize>) -> Option<Vec<usize>> {
    let mut done = HashSet::new();
    let mut keys: Vec<usize> = edges.keys().copied().collect();
    keys.sort_unstable();
    for start in keys {
        if done.contains(&start) {
            continue;
        }
        let mut path = Vec::new();
        let mut seen = HashMap::new();
        let mut at = start;
        loop {
            if let Some(&position) = seen.get(&at) {
                return Some(path[position..].to_vec());
            }
            if done.contains(&at) {
                break;
            }
            seen.insert(at, path.len());
            path.push(at);
            let Some(&next) = edges.get(&at) else {
                break;
            };
            at = next;
        }
        done.extend(path);
    }
    None
}

fn resolve_root(
    at: usize,
    edges: &HashMap<usize, usize>,
    memo: &mut HashMap<usize, usize>,
) -> usize {
    if let Some(&root) = memo.get(&at) {
        return root;
    }
    let root = match edges.get(&at) {
        Some(&next) if next != at => resolve_root(next, edges, memo),
        _ => at,
    };
    memo.insert(at, root);
    root
}

/// Folds copies, splits and joins into the paper that still counts. A made
/// paper never counts beside a source that is present and countable, and the
/// person's answer about a pair always comes first.
fn plan_doubles(
    papers: &[BookPaper],
    shas: &[String],
    sources: &[Option<Vec<String>>],
    answers: &Answers,
) -> (
    Vec<PossibleDouble>,
    BTreeMap<usize, Vec<usize>>,
    HashSet<usize>,
) {
    let by_sha: HashMap<&str, usize> = shas
        .iter()
        .enumerate()
        .map(|(index, sha)| (sha.as_str(), index))
        .collect();
    let mut direct: Vec<Option<Direct>> = vec![None; papers.len()];
    let mut folds: HashMap<usize, usize> = HashMap::new();

    for (made, record) in sources.iter().enumerate() {
        let Some(record) = record else {
            continue;
        };
        let effective: Vec<&str> = record
            .iter()
            .filter(|source| answers.get(&shas[made], source) != Some(Decision::Different))
            .map(String::as_str)
            .collect();
        if effective.is_empty() {
            direct[made] = Some(Direct::Alone);
            continue;
        }
        let mut countable_sources = Vec::new();
        let mut all_countable = true;
        for &source in &effective {
            match by_sha.get(source).copied() {
                Some(index) if countable(&papers[index]) => countable_sources.push(index),
                _ => all_countable = false,
            }
        }
        if all_countable {
            let chosen = *countable_sources
                .iter()
                .min()
                .expect("non-empty effective sources");
            direct[made] = Some(Direct::Suppress);
            folds.insert(made, chosen);
        } else if countable_sources.is_empty() {
            direct[made] = Some(Direct::Alone);
        } else if papers[made].total_minor.is_none() {
            // A paper with no amount of its own adds nothing beside a source
            // that counts, so it folds quietly and asks nothing.
            let chosen = *countable_sources
                .iter()
                .min()
                .expect("non-empty countable sources");
            direct[made] = Some(Direct::Suppress);
            folds.insert(made, chosen);
        } else {
            let same = countable_sources.iter().copied().find(|&source| {
                answers.get(&shas[made], &shas[source]) == Some(Decision::Same)
                    || same_money(&papers[made], &papers[source])
            });
            if let Some(chosen) = same {
                direct[made] = Some(Direct::Suppress);
                folds.insert(made, chosen);
            } else {
                let representative = *countable_sources
                    .iter()
                    .min()
                    .expect("non-empty countable sources");
                direct[made] = Some(Direct::Open(representative));
            }
        }
    }

    // Countable copies of the same missing paper count once together.
    let mut used_siblings = HashSet::new();
    for made in 0..papers.len() {
        if used_siblings.contains(&made)
            || !matches!(direct[made], Some(Direct::Alone))
            || !countable(&papers[made])
        {
            continue;
        }
        let Some(record) = sources[made].as_ref() else {
            continue;
        };
        if record.iter().any(|source| {
            by_sha
                .get(source.as_str())
                .is_some_and(|&index| countable(&papers[index]))
        }) {
            continue;
        }
        let mut group = vec![made];
        let mut common: HashSet<&str> = record.iter().map(String::as_str).collect();
        for other in (made + 1)..papers.len() {
            if used_siblings.contains(&other)
                || !matches!(direct[other], Some(Direct::Alone))
                || !countable(&papers[other])
                || !same_money(&papers[made], &papers[other])
            {
                continue;
            }
            let Some(other_record) = sources[other].as_ref() else {
                continue;
            };
            if !other_record
                .iter()
                .any(|source| common.contains(source.as_str()))
            {
                continue;
            }
            let apart = group.iter().any(|&member| {
                answers.get(&shas[member], &shas[other]) == Some(Decision::Different)
            });
            if apart {
                continue;
            }
            common.retain(|source| other_record.iter().any(|other| other.as_str() == *source));
            group.push(other);
        }
        if group.len() > 1 {
            used_siblings.extend(group.iter().copied());
            let root = group[0];
            for &member in &group[1..] {
                folds.insert(member, root);
            }
        }
    }

    // Follow each fold to the paper that still counts. A cycle ends at its
    // smallest paper number, and the person's "different" always wins.
    loop {
        let Some(cycle) = find_cycle(&folds) else {
            break;
        };
        let root = *cycle.iter().min().expect("non-empty cycle");
        folds.remove(&root);
    }
    let mut memo = HashMap::new();
    let mut made_nodes: Vec<usize> = folds.keys().copied().collect();
    made_nodes.sort_unstable();
    let mut resolved = Vec::new();
    for made in made_nodes {
        let root = resolve_root(made, &folds, &mut memo);
        if root != made {
            resolved.push((made, root));
        }
    }

    let mut by_root: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut excluded = HashSet::new();
    for (made, root) in resolved {
        if answers.get(&shas[made], &shas[root]) == Some(Decision::Different) {
            continue;
        }
        by_root.entry(root).or_default().push(made);
        excluded.insert(made);
    }
    for members in by_root.values_mut() {
        members.sort_unstable();
    }

    let mut doubles = Vec::new();
    for made in 0..papers.len() {
        let Some(Direct::Open(source)) = direct[made] else {
            continue;
        };
        let root = resolve_root(source, &folds, &mut memo);
        if root == made || answers.get(&shas[made], &shas[root]) == Some(Decision::Different) {
            continue;
        }
        doubles.push(PossibleDouble {
            ids: vec![papers[made].id, papers[root].id],
            count_id: papers[made].id,
            reason: "Made from the same paper, but the amount is different.".to_string(),
            decision: None,
        });
    }

    (doubles, by_root, excluded)
}

/// A paper that can count, and among those a receipt or payment before a bill.
fn pick_count(papers: &[BookPaper], indices: &[usize]) -> i64 {
    indices
        .iter()
        .copied()
        .min_by_key(|&index| {
            let paper = &papers[index];
            (
                !countable(paper),
                paper.total_minor.is_none(),
                paper.amount_needs_check,
                paper.date.is_none(),
                paper.doc_kind == "bill",
                paper.id,
            )
        })
        .map_or(0, |index| papers[index].id)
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
        let mut paper_shas = Vec::new();
        let mut paper_sources = Vec::new();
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
            let source_record = match money_sources::read(&session.root, &row.sha256) {
                Ok(record) => record,
                Err(error) => {
                    let name = row.vault_rel_path.rsplit('/').next().unwrap_or_default();
                    let reason = match error {
                        SourceError::UnsupportedVersion { .. } => "newer",
                        SourceError::Io { .. } => "unread",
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
            paper_shas.push(row.sha256.clone());
            paper_sources.push(source_record.map(|record| record.sources));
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
        let (mut doubles, made_groups, excluded) =
            plan_doubles(&papers, &paper_shas, &paper_sources, &answers);
        let (normal_candidates, normal_of): (Vec<Candidate>, Vec<usize>) = candidates
            .into_iter()
            .zip(candidate_of)
            .filter(|(_, paper)| !excluded.contains(paper))
            .unzip();
        let normal = money_doubles::groups(&normal_candidates, &answers);
        let mut merged_roots = HashSet::new();
        let mut normal_doubles = Vec::with_capacity(normal.len());
        for group in normal {
            let members: Vec<usize> = group.members.iter().map(|&i| normal_of[i]).collect();
            if group.decision == Some(Decision::Same) {
                let mut all = Vec::new();
                for &member in &members {
                    all.push(member);
                    if let Some(made) = made_groups.get(&member) {
                        merged_roots.insert(member);
                        all.extend(made.iter().copied());
                    }
                }
                normal_doubles.push(PossibleDouble {
                    count_id: pick_count(&papers, &all),
                    ids: all.iter().map(|&i| papers[i].id).collect(),
                    reason: group.reason,
                    decision: Some("same".to_string()),
                });
            } else {
                normal_doubles.push(PossibleDouble {
                    count_id: pick_count(&papers, &members),
                    ids: members.iter().map(|&i| papers[i].id).collect(),
                    reason: group.reason,
                    decision: None,
                });
            }
        }
        let mut made_doubles = Vec::new();
        for (root, members) in &made_groups {
            if merged_roots.contains(root) {
                continue;
            }
            let mut ids = vec![papers[*root].id];
            ids.extend(members.iter().map(|&i| papers[i].id));
            made_doubles.push(PossibleDouble {
                ids,
                count_id: papers[*root].id,
                reason: "Made from the same paper.".to_string(),
                decision: Some("same".to_string()),
            });
        }
        made_doubles.extend(doubles);
        doubles = made_doubles;
        doubles.extend(normal_doubles);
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
