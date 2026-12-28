//! Papers that may be one payment, and what the person answered about them.
//!
//! Two papers are asked about when they have the same currency and amount, and
//! either the same reference number, or the same shop no more than 7 days apart.
//! The core only asks. An answer is saved by the papers' contents (SHA-256) in
//! `Vault/.ligpit/money-doubles`, so moving or renaming a paper keeps it.

use crate::metadata::{self, atomic_replace_file};
use crate::money::MoneyDirection;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

const VERSION: u32 = 1;
const MAX_ANSWER_BYTES: u64 = 64 * 1024;
const CLOSE_DAYS: i64 = 7;
/// A larger pile of look-alikes is not one payment, and would cost too much.
const MAX_GROUP: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Same,
    Different,
}

/// One answer. Papers in different `parts` are covered by it, so an answer
/// still stands when one of the papers is gone.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Answer {
    version: u32,
    asked: Vec<String>,
    parts: Vec<Vec<String>>,
    decision: Option<Decision>,
    decided_at_us: i64,
}

fn pair(a: &str, b: &str) -> (String, String) {
    if a <= b {
        (a.to_string(), b.to_string())
    } else {
        (b.to_string(), a.to_string())
    }
}

/// What holds for each pair: the newest answer covering it.
#[derive(Debug, Default)]
pub struct Answers {
    all: Vec<Answer>,
    pairs: HashMap<(String, String), (i64, Option<Decision>)>,
    /// Names of answer files that could not be used.
    pub unusable: Vec<String>,
}

impl Answers {
    fn add(&mut self, answer: Answer) {
        for (at, part) in answer.parts.iter().enumerate() {
            for other in &answer.parts[at + 1..] {
                for a in part {
                    for b in other {
                        let held = self.pairs.entry(pair(a, b)).or_insert((i64::MIN, None));
                        if answer.decided_at_us >= held.0 {
                            *held = (answer.decided_at_us, answer.decision);
                        }
                    }
                }
            }
        }
        self.all.push(answer);
    }

    pub fn get(&self, a: &str, b: &str) -> Option<Decision> {
        self.pairs.get(&pair(a, b)).and_then(|held| held.1)
    }

    /// Every paper said to be one payment with this one, itself included.
    fn same_as(&self, sha: &str) -> BTreeSet<String> {
        let mut found = BTreeSet::from([sha.to_string()]);
        let mut next = vec![sha.to_string()];
        while let Some(from) = next.pop() {
            for ((a, b), (_, decision)) in &self.pairs {
                if *decision != Some(Decision::Same) {
                    continue;
                }
                for (x, y) in [(a, b), (b, a)] {
                    if *x == from && found.insert(y.clone()) {
                        next.push(y.clone());
                    }
                }
            }
        }
        found
    }
}

fn dir(vault: &Path) -> PathBuf {
    vault.join(".ligpit").join("money-doubles")
}

/// The folder, if it is a real one. A link could lead outside the vault.
fn real_dir(vault: &Path) -> io::Result<Option<PathBuf>> {
    let path = dir(vault);
    for part in [vault.join(".ligpit"), path.clone()] {
        match std::fs::symlink_metadata(&part) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(io::Error::other("not a folder")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
    }
    Ok(Some(path))
}

fn read_one(path: &Path) -> Option<Answer> {
    if !std::fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_ANSWER_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_ANSWER_BYTES {
        return None;
    }
    let answer: Answer = serde_json::from_slice(&bytes).ok()?;
    let mut shas = answer.asked.iter().chain(answer.parts.iter().flatten());
    (answer.version == VERSION && shas.all(|sha| metadata::is_valid_sha256(sha))).then_some(answer)
}

/// Reads every answer, conflict copies from a sync too: the newest one holds.
pub fn read(vault: &Path) -> io::Result<Answers> {
    let mut answers = Answers::default();
    let Some(dir) = real_dir(vault)? else {
        return Ok(answers);
    };
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !(name.ends_with(".json") || name.contains("sync-conflict")) {
            continue;
        }
        match read_one(&entry.path()) {
            Some(answer) => answers.add(answer),
            None => answers.unusable.push(name),
        }
    }
    answers.unusable.sort();
    Ok(answers)
}

/// Saves what the person said about these papers. `None` asks again.
pub fn save(
    vault: &Path,
    shas: &[String],
    decision: Option<Decision>,
    now_us: i64,
) -> io::Result<()> {
    let held = read(vault)?;
    let asked: BTreeSet<String> = shas.iter().cloned().collect();
    let asked: Vec<String> = asked.into_iter().collect();
    // Taking an answer back covers exactly the pairs that the answer covered.
    let earlier = decision.is_none().then(|| {
        held.all
            .iter()
            .filter(|answer| answer.asked == asked)
            .max_by_key(|answer| answer.decided_at_us)
    });
    let parts = match earlier.flatten() {
        Some(answer) => answer.parts.clone(),
        None => {
            let mut taken: BTreeSet<String> = asked.iter().cloned().collect();
            asked
                .iter()
                .map(|sha| {
                    let mut part = vec![sha.clone()];
                    for other in held.same_as(sha) {
                        if taken.insert(other.clone()) {
                            part.push(other);
                        }
                    }
                    part
                })
                .collect()
        }
    };
    let newest = held.all.iter().map(|answer| answer.decided_at_us).max();
    let answer = Answer {
        version: VERSION,
        decided_at_us: newest.map_or(now_us, |at| now_us.max(at.saturating_add(1))),
        asked,
        parts,
        decision,
    };
    let name: String = Sha256::digest(answer.asked.join("\n").as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let bytes = serde_json::to_vec_pretty(&answer).map_err(io::Error::other)?;
    if bytes.len() as u64 > MAX_ANSWER_BYTES {
        return Err(io::Error::other("answer too large"));
    }
    if real_dir(vault)?.is_none() {
        std::fs::create_dir_all(dir(vault))?;
    }
    atomic_replace_file(&dir(vault).join(format!("{name}.json")), &bytes).map_err(io::Error::other)
}

/// The reference number printed on a paper, without spaces and hyphens.
/// Account and customer references repeat every month, so they do not count.
pub fn reference_in(text: &str) -> Option<String> {
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let lower = line.to_ascii_lowercase();
        let mut words = lower
            .split(|c: char| c.is_whitespace() || matches!(c, ':' | '.' | '#'))
            .filter(|word| !word.is_empty());
        let mut before = "";
        let labelled = words.by_ref().any(|word| {
            let found = matches!(word, "ref" | "reference" | "refno")
                && !matches!(before, "account" | "customer" | "your");
            before = word;
            found
        });
        if !labelled {
            continue;
        }
        let mut rest: Vec<&str> = words
            .skip_while(|word| matches!(*word, "no" | "number" | "num" | "id"))
            .collect();
        if rest.is_empty() {
            if let Some(next) = lines.peek() {
                rest = next.split_whitespace().collect();
            }
        }
        let mut found = String::new();
        for (at, word) in rest.iter().enumerate() {
            let fits = word.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
            let goes_on = word.chars().all(|c| c.is_ascii_digit());
            if !fits || (at > 0 && !goes_on) {
                break;
            }
            found.extend(word.chars().filter(|c| *c != '-'));
        }
        let digits = found.chars().filter(char::is_ascii_digit).count();
        if digits >= 4 && (6..=40).contains(&found.len()) {
            return Some(found.to_ascii_uppercase());
        }
    }
    None
}

/// Currency, amount, whether the key is a shop, and the shop or reference.
type Shared<'a> = (&'a str, &'a (String, u8), bool, &'a str);

/// What the rules need to know about one paper.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub sha: String,
    pub way: MoneyDirection,
    pub currency: String,
    /// Whole smallest units and decimal places.
    pub amount: Option<(String, u8)>,
    pub shop: Option<String>,
    pub day: Option<NaiveDate>,
    pub reference: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    /// Places in the list of candidates.
    pub members: Vec<usize>,
    pub decision: Option<Decision>,
    pub reason: String,
}

fn comparable(a: &Candidate, b: &Candidate) -> bool {
    a.way == b.way && a.currency == b.currency
}

fn why(a: &Candidate, b: &Candidate) -> Option<String> {
    if !comparable(a, b) || a.amount.is_none() || a.amount != b.amount {
        return None;
    }
    if let (Some(x), Some(y)) = (&a.reference, &b.reference) {
        if x == y {
            return Some(format!("Same amount and reference {x}."));
        }
    }
    let close =
        matches!((a.day, b.day), (Some(x), Some(y)) if (x - y).num_days().abs() <= CLOSE_DAYS);
    (close && a.shop.is_some() && a.shop == b.shop)
        .then(|| "Same shop and amount, dates close together.".to_string())
}

fn root(parent: &mut [usize], mut at: usize) -> usize {
    while parent[at] != at {
        parent[at] = parent[parent[at]];
        at = parent[at];
    }
    at
}

/// Groups to show: those already called one payment, then those still to ask
/// about. A paper already counted with others is asked about through the first.
pub fn groups(papers: &[Candidate], answers: &Answers) -> Vec<Group> {
    let at: HashMap<&str, usize> = papers
        .iter()
        .enumerate()
        .map(|(i, paper)| (paper.sha.as_str(), i))
        .collect();
    let mut parent: Vec<usize> = (0..papers.len()).collect();
    for ((a, b), (_, decision)) in &answers.pairs {
        if let (Some(&a), Some(&b), Some(Decision::Same)) =
            (at.get(a.as_str()), at.get(b.as_str()), decision)
        {
            // An amount changed since the answer ends it, until they match again.
            if comparable(&papers[a], &papers[b]) && papers[a].amount == papers[b].amount {
                let (a, b) = (root(&mut parent, a), root(&mut parent, b));
                parent[a.max(b)] = a.min(b);
            }
        }
    }
    let mut clusters: Vec<Vec<usize>> = vec![Vec::new(); papers.len()];
    for i in 0..papers.len() {
        clusters[root(&mut parent, i)].push(i);
    }

    // Only papers that share an amount and a shop or reference are compared.
    let mut shared: HashMap<Shared, Vec<usize>> = HashMap::new();
    for (i, paper) in papers.iter().enumerate() {
        let Some(amount) = &paper.amount else {
            continue;
        };
        for (is_shop, key) in [(true, &paper.shop), (false, &paper.reference)] {
            if let Some(key) = key {
                shared
                    .entry((&paper.currency, amount, is_shop, key))
                    .or_default()
                    .push(i);
            }
        }
    }
    let mut near: HashMap<usize, BTreeSet<usize>> = HashMap::new();
    for ((_, _, is_shop, _), mut members) in shared {
        members.sort_by_key(|&i| (papers[i].day, i));
        for (n, &a) in members.iter().enumerate() {
            for &b in members[n + 1..].iter().take(MAX_GROUP) {
                if is_shop && why(&papers[a], &papers[b]).is_none() {
                    // In date order, so later ones are no closer.
                    if papers[a].way == papers[b].way {
                        break;
                    }
                    continue;
                }
                let (x, y) = (root(&mut parent, a), root(&mut parent, b));
                if x != y && why(&papers[a], &papers[b]).is_some() {
                    near.entry(x).or_default().insert(y);
                    near.entry(y).or_default().insert(x);
                }
            }
        }
    }

    let apart = |x: usize, y: usize| {
        clusters[x].iter().any(|&a| {
            clusters[y]
                .iter()
                .any(|&b| answers.get(&papers[a].sha, &papers[b].sha) == Some(Decision::Different))
        })
    };
    let mut out = Vec::new();
    for members in clusters.iter().filter(|members| members.len() > 1) {
        let reason = why(&papers[members[0]], &papers[members[1]])
            .unwrap_or_else(|| "You said these are one payment.".to_string());
        out.push(Group {
            members: members.clone(),
            decision: Some(Decision::Same),
            reason,
        });
    }
    let mut used = vec![false; papers.len()];
    for start in 0..papers.len() {
        if used[start] || !near.contains_key(&start) {
            continue;
        }
        let mut group = vec![start];
        let mut reason = None;
        let mut n = 0;
        while n < group.len() {
            let from = group[n];
            for &next in near.get(&from).into_iter().flatten() {
                if group.len() < MAX_GROUP
                    && !used[next]
                    && !group.contains(&next)
                    && !group.iter().any(|&member| apart(member, next))
                {
                    if reason.is_none() {
                        reason = clusters[from].iter().find_map(|&a| {
                            clusters[next]
                                .iter()
                                .find_map(|&b| why(&papers[a], &papers[b]))
                        });
                    }
                    group.push(next);
                }
            }
            n += 1;
        }
        if let Some(reason) = reason {
            for &member in &group {
                used[member] = true;
            }
            out.push(Group {
                members: group,
                decision: None,
                reason,
            });
        }
    }
    out
}
