//! Hard reading exam for the first-guess rules.
//!
//! The papers under `tests/fixtures/reading-hard/papers` are invented. The
//! manifest records the expected date, sender, item, drawer, reminder, and
//! whether the app should ask. Sixty papers are the working part used while
//! changing rules; forty are held back and only summarised as scores.

mod common;

use chrono::NaiveDate;
use common::best_duration;
use ligpit_lib::paths::ShelfKind;
use ligpit_lib::rules::{suggest, DateOrder, SuggestInput, Suggestion};
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, 22).expect("today should be valid")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Split {
    Working,
    Heldback,
}

impl Split {
    fn as_str(self) -> &'static str {
        match self {
            Split::Working => "working",
            Split::Heldback => "heldback",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Date,
    Name,
    Item,
    Drawer,
    Reminder,
}

impl Field {
    const ALL: [Field; 5] = [
        Field::Date,
        Field::Name,
        Field::Item,
        Field::Drawer,
        Field::Reminder,
    ];

    fn as_str(self) -> &'static str {
        match self {
            Field::Date => "date",
            Field::Name => "name",
            Field::Item => "item",
            Field::Drawer => "drawer",
            Field::Reminder => "reminder",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Right,
    Asked,
    Wrong,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Outcome::Right => "right",
            Outcome::Asked => "asked",
            Outcome::Wrong => "wrong",
        }
    }

    fn rank(self) -> u8 {
        match self {
            Outcome::Right => 2,
            Outcome::Asked => 1,
            Outcome::Wrong => 0,
        }
    }

    fn parse(raw: &str) -> Outcome {
        match raw {
            "right" => Outcome::Right,
            "asked" => Outcome::Asked,
            "wrong" => Outcome::Wrong,
            other => panic!("bad outcome in snapshot: {other}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AskOutcome {
    Ok,
    Over,
    Under,
}

impl AskOutcome {
    fn as_str(self) -> &'static str {
        match self {
            AskOutcome::Ok => "ok",
            AskOutcome::Over => "over",
            AskOutcome::Under => "under",
        }
    }

    fn parse(raw: &str) -> AskOutcome {
        match raw {
            "ok" => AskOutcome::Ok,
            "over" => AskOutcome::Over,
            "under" => AskOutcome::Under,
            other => panic!("bad ask outcome in snapshot: {other}"),
        }
    }
}

struct Paper {
    id: String,
    split: Split,
    country: String,
    lang: String,
    order: DateOrder,
    filename: String,
    text: String,
    expected_date: Option<NaiveDate>,
    expected_store: Option<String>,
    expected_item: Option<String>,
    expected_drawer: Option<ShelfKind>,
    expected_reminder: Option<NaiveDate>,
    expected_ask: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RowOutcome {
    date: Outcome,
    name: Outcome,
    item: Outcome,
    drawer: Outcome,
    reminder: Outcome,
    ask: AskOutcome,
}

fn fixtures_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("reading-hard")
}

fn parse_opt(raw: &str) -> Option<String> {
    if raw == "-" {
        None
    } else {
        Some(raw.to_string())
    }
}

fn parse_opt_date(raw: &str, paper_id: &str) -> Option<NaiveDate> {
    if raw == "-" {
        return None;
    }
    Some(
        NaiveDate::parse_from_str(raw, "%Y-%m-%d")
            .unwrap_or_else(|error| panic!("paper {paper_id} bad date {raw}: {error}")),
    )
}

fn parse_shelf(raw: &str) -> Option<ShelfKind> {
    if raw == "-" {
        return None;
    }
    for shelf in [
        ShelfKind::Receipts,
        ShelfKind::Warranties,
        ShelfKind::Bills,
        ShelfKind::Ids,
        ShelfKind::Medical,
        ShelfKind::Important,
    ] {
        if shelf.folder_name() == raw {
            return Some(shelf);
        }
    }
    panic!("unknown shelf in manifest: {raw}");
}

fn load_papers() -> Vec<Paper> {
    let root = fixtures_root();
    let manifest =
        fs::read_to_string(root.join("manifest.tsv")).expect("manifest should be readable");
    let mut papers = Vec::new();
    for (line_index, line) in manifest.lines().enumerate() {
        if line_index == 0 || line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(
            cols.len(),
            12,
            "manifest line {} has wrong columns",
            line_index + 1
        );
        let id = cols[0].to_string();
        let split = match cols[1] {
            "working" => Split::Working,
            "heldback" => Split::Heldback,
            other => panic!("bad split {other}"),
        };
        let order = match cols[4] {
            "Dmy" => DateOrder::Dmy,
            "Mdy" => DateOrder::Mdy,
            other => panic!("bad date order {other}"),
        };
        let text = fs::read_to_string(root.join("papers").join(format!("{id}.txt")))
            .unwrap_or_else(|error| panic!("paper {id} should be readable: {error}"));
        papers.push(Paper {
            expected_date: parse_opt_date(cols[6], &id),
            expected_store: parse_opt(cols[7]),
            expected_item: parse_opt(cols[8]),
            expected_drawer: parse_shelf(cols[9]),
            expected_reminder: parse_opt_date(cols[10], &id),
            expected_ask: match cols[11] {
                "true" => true,
                "false" => false,
                other => panic!("paper {id} bad ask flag {other}"),
            },
            id,
            split,
            country: cols[2].to_string(),
            lang: cols[3].to_string(),
            order,
            filename: cols[5].to_string(),
            text,
        });
    }
    papers
}

fn normalize_name(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn item_words(value: &str) -> BTreeSet<String> {
    value
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| word.len() >= 4 || word.chars().all(|ch| ch.is_ascii_digit()))
        .map(|word| word.to_ascii_lowercase())
        .collect()
}

fn item_matches(expected: &str, actual: &str) -> bool {
    if normalize_name(expected) == normalize_name(actual) {
        return true;
    }
    let expected_words = item_words(expected);
    let actual_words = item_words(actual);
    !expected_words.is_empty() && !expected_words.is_disjoint(&actual_words)
}

fn is_doubtful(got: &Suggestion, field: &str) -> bool {
    got.doubtful_fields.iter().any(|entry| entry == field)
}

fn score(got: &Suggestion, paper: &Paper) -> RowOutcome {
    let date_asked = got.date_needs_check || is_doubtful(got, "date");
    let date = if date_asked {
        Outcome::Asked
    } else {
        match paper.expected_date {
            Some(expected) if got.date == expected => Outcome::Right,
            Some(_) => Outcome::Wrong,
            None => Outcome::Wrong,
        }
    };

    let name_asked = is_doubtful(got, "store");
    let name = if name_asked {
        Outcome::Asked
    } else {
        let expected = paper
            .expected_store
            .as_deref()
            .map(normalize_name)
            .unwrap_or_default();
        let actual = got.store.as_deref().map(normalize_name).unwrap_or_default();
        if expected == actual {
            Outcome::Right
        } else {
            Outcome::Wrong
        }
    };

    let item_asked = is_doubtful(got, "item");
    let item = if item_asked {
        Outcome::Asked
    } else {
        match (paper.expected_item.as_deref(), got.item.as_deref()) {
            (None, None) => Outcome::Right,
            (Some(expected), Some(actual)) if item_matches(expected, actual) => Outcome::Right,
            _ => Outcome::Wrong,
        }
    };

    let drawer = match paper.expected_drawer {
        None => {
            if got.shelf.is_none() {
                Outcome::Right
            } else {
                Outcome::Wrong
            }
        }
        Some(expected) => {
            if got.shelf.is_none() || is_doubtful(got, "shelf") {
                Outcome::Asked
            } else if got.shelf == Some(expected) {
                Outcome::Right
            } else {
                Outcome::Wrong
            }
        }
    };

    let actual_reminder = got.reminder.as_ref().map(|entry| entry.date);
    let reminder = if actual_reminder == paper.expected_reminder {
        Outcome::Right
    } else if date_asked {
        Outcome::Asked
    } else {
        Outcome::Wrong
    };

    let actual_ask = got.date_needs_check || got.shelf.is_none() || !got.doubtful_fields.is_empty();
    let ask = match (paper.expected_ask, actual_ask) {
        (true, true) | (false, false) => AskOutcome::Ok,
        (false, true) => AskOutcome::Over,
        (true, false) => AskOutcome::Under,
    };

    RowOutcome {
        date,
        name,
        item,
        drawer,
        reminder,
        ask,
    }
}

fn run_paper(paper: &Paper) -> Suggestion {
    suggest(SuggestInput {
        filename: &paper.filename,
        text: &paper.text,
        today: today(),
        date_order: paper.order,
        exif_date: None,
        modified_date: None,
    })
}

#[derive(Default, Clone, Copy)]
struct Counts {
    right: usize,
    asked: usize,
    wrong: usize,
    ask_ok: usize,
    ask_over: usize,
    ask_under: usize,
}

impl Counts {
    fn add_field(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Right => self.right += 1,
            Outcome::Asked => self.asked += 1,
            Outcome::Wrong => self.wrong += 1,
        }
    }

    fn add_ask(&mut self, outcome: AskOutcome) {
        match outcome {
            AskOutcome::Ok => self.ask_ok += 1,
            AskOutcome::Over => self.ask_over += 1,
            AskOutcome::Under => self.ask_under += 1,
        }
    }

    fn total(&self) -> usize {
        self.right + self.asked + self.wrong
    }
}

struct Scores {
    working: [Counts; 5],
    heldback: [Counts; 5],
    working_ask: Counts,
    heldback_ask: Counts,
}

fn field_outcome(outcome: &RowOutcome, field: Field) -> Outcome {
    match field {
        Field::Date => outcome.date,
        Field::Name => outcome.name,
        Field::Item => outcome.item,
        Field::Drawer => outcome.drawer,
        Field::Reminder => outcome.reminder,
    }
}

fn evaluate(papers: &[Paper]) -> (Vec<RowOutcome>, Scores) {
    let outcomes: Vec<RowOutcome> = papers
        .iter()
        .map(|paper| score(&run_paper(paper), paper))
        .collect();
    let mut working = [Counts::default(); 5];
    let mut heldback = [Counts::default(); 5];
    let mut working_ask = Counts::default();
    let mut heldback_ask = Counts::default();
    for (paper, outcome) in papers.iter().zip(outcomes.iter()) {
        let (slots, ask_slot) = match paper.split {
            Split::Working => (&mut working, &mut working_ask),
            Split::Heldback => (&mut heldback, &mut heldback_ask),
        };
        for (slot, field) in slots.iter_mut().zip(Field::ALL.iter()) {
            slot.add_field(field_outcome(outcome, *field));
        }
        ask_slot.add_ask(outcome.ask);
    }
    (
        outcomes,
        Scores {
            working,
            heldback,
            working_ask,
            heldback_ask,
        },
    )
}

fn print_table(scores: &Scores) {
    for (label, counts, ask) in [
        ("working", &scores.working, &scores.working_ask),
        ("heldback", &scores.heldback, &scores.heldback_ask),
    ] {
        println!("{label} ({} papers)", counts[0].total());
        println!("| field | right | asked | wrong |");
        println!("| --- | --- | --- | --- |");
        for (field, count) in Field::ALL.iter().zip(counts.iter()) {
            println!(
                "| {} | {} | {} | {} |",
                field.as_str(),
                count.right,
                count.asked,
                count.wrong
            );
        }
        println!(
            "| ask | ok={} | over={} | under={} |",
            ask.ask_ok, ask.ask_over, ask.ask_under
        );
    }
}

// Floors are the final measured scores. A right count below the floor, or a
// wrong count above the cap, fails the test. Improvements are always allowed.
const WORKING_FLOORS: [(usize, usize); 5] = [(47, 0), (59, 1), (57, 3), (60, 0), (60, 0)];
const HELDBACK_FLOORS: [(usize, usize); 5] = [(26, 1), (36, 4), (33, 7), (36, 1), (39, 0)];
const WORKING_ASK_FLOORS: (usize, usize, usize) = (59, 1, 0);
const HELDBACK_ASK_FLOORS: (usize, usize, usize) = (33, 7, 0);

fn snapshot_path() -> PathBuf {
    fixtures_root().join("snapshot.tsv")
}

fn read_snapshot(path: &PathBuf) -> Vec<(String, RowOutcome)> {
    let raw = fs::read_to_string(path).expect("snapshot should exist");
    let mut rows = Vec::new();
    for (index, line) in raw.lines().enumerate() {
        if index == 0 || line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(cols.len(), 8, "snapshot line has wrong columns");
        rows.push((
            cols[0].to_string(),
            RowOutcome {
                date: Outcome::parse(cols[2]),
                name: Outcome::parse(cols[3]),
                item: Outcome::parse(cols[4]),
                drawer: Outcome::parse(cols[5]),
                reminder: Outcome::parse(cols[6]),
                ask: AskOutcome::parse(cols[7]),
            },
        ));
    }
    rows
}

fn write_snapshot(path: &PathBuf, papers: &[Paper], outcomes: &[RowOutcome]) {
    let mut out = String::from("id\tsplit\tdate\tname\titem\tdrawer\treminder\task\n");
    for (paper, outcome) in papers.iter().zip(outcomes.iter()) {
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            paper.id,
            paper.split.as_str(),
            outcome.date.as_str(),
            outcome.name.as_str(),
            outcome.item.as_str(),
            outcome.drawer.as_str(),
            outcome.reminder.as_str(),
            outcome.ask.as_str()
        ));
    }
    fs::write(path, out).expect("snapshot should be writable");
}

#[test]
fn fixture_set_covers_required_spread() {
    let papers = load_papers();
    assert_eq!(papers.len(), 100, "need 100 papers");
    let working = papers.iter().filter(|p| p.split == Split::Working).count();
    let heldback = papers.iter().filter(|p| p.split == Split::Heldback).count();
    assert_eq!(working, 60, "working part should have 60 papers");
    assert_eq!(heldback, 40, "held-back part should have 40 papers");
    let ph = papers.iter().filter(|p| p.country == "PH").count();
    assert_eq!(ph, 34, "need 34 Philippine papers, got {ph}");
    let countries: BTreeSet<&str> = papers
        .iter()
        .filter(|p| p.country != "PH")
        .map(|p| p.country.as_str())
        .collect();
    assert!(
        countries.len() >= 10,
        "need at least 10 other countries, got {}",
        countries.len()
    );
    let langs: BTreeSet<&str> = papers.iter().map(|p| p.lang.as_str()).collect();
    assert!(langs.contains("fil"), "need Filipino papers");
    assert!(langs.contains("mixed"), "need mixed-language papers");
    let orders: BTreeSet<String> = papers.iter().map(|p| format!("{:?}", p.order)).collect();
    assert_eq!(
        orders.len(),
        2,
        "need both day-first and month-first orders"
    );
    for shelf in [
        ShelfKind::Receipts,
        ShelfKind::Warranties,
        ShelfKind::Bills,
        ShelfKind::Ids,
        ShelfKind::Medical,
        ShelfKind::Important,
    ] {
        let count = papers
            .iter()
            .filter(|p| p.expected_drawer == Some(shelf))
            .count();
        assert!(
            count >= 10,
            "{} should have at least 10 papers, got {count}",
            shelf.folder_name()
        );
    }
    let none = papers
        .iter()
        .filter(|p| p.expected_drawer.is_none())
        .count();
    assert_eq!(none, 20, "20 papers should belong in none, got {none}");
    for paper in &papers {
        let line_count = paper.text.lines().count();
        assert!(
            (25..=120).contains(&line_count),
            "paper {} has {line_count} lines",
            paper.id
        );
    }
}

#[test]
fn reading_hard_scores_report() {
    let papers = load_papers();
    let (outcomes, scores) = evaluate(&papers);
    print_table(&scores);
    if std::env::var("LIGPIT_READING_HARD_WORKING_DETAIL").is_ok() {
        println!("working details");
        for (paper, outcome) in papers.iter().zip(outcomes.iter()) {
            if paper.split == Split::Working {
                let got = run_paper(paper);
                let reminder = got
                    .reminder
                    .as_ref()
                    .map(|entry| entry.date.to_string())
                    .unwrap_or_else(|| "none".to_string());
                println!(
                    "{} date={} name={} item={} drawer={} reminder={} ask={} | got date={} store={:?} item={:?} shelf={:?} reminder={} doubtful={:?} expected=({:?},{:?},{:?},{:?},{:?})",
                    paper.id,
                    outcome.date.as_str(),
                    outcome.name.as_str(),
                    outcome.item.as_str(),
                    outcome.drawer.as_str(),
                    outcome.reminder.as_str(),
                    outcome.ask.as_str(),
                    got.date,
                    got.store,
                    got.item,
                    got.shelf,
                    reminder,
                    got.doubtful_fields,
                    paper.expected_date,
                    paper.expected_store,
                    paper.expected_item,
                    paper.expected_drawer,
                    paper.expected_reminder,
                );
            }
        }
    }
}

#[test]
fn reading_hard_scores_do_not_drop() {
    let papers = load_papers();
    let (outcomes, scores) = evaluate(&papers);
    let snapshot = read_snapshot(&snapshot_path());
    assert_eq!(
        snapshot.len(),
        papers.len(),
        "snapshot should cover every paper"
    );
    let mut failures: Vec<String> = Vec::new();

    for (label, counts, ask, floors, ask_floors) in [
        (
            "working",
            &scores.working,
            &scores.working_ask,
            WORKING_FLOORS,
            WORKING_ASK_FLOORS,
        ),
        (
            "heldback",
            &scores.heldback,
            &scores.heldback_ask,
            HELDBACK_FLOORS,
            HELDBACK_ASK_FLOORS,
        ),
    ] {
        for ((field, count), (min_right, max_wrong)) in
            Field::ALL.iter().zip(counts.iter()).zip(floors.iter())
        {
            if count.right < *min_right {
                failures.push(format!(
                    "{label} {} right {} below floor {}",
                    field.as_str(),
                    count.right,
                    min_right
                ));
            }
            if count.wrong > *max_wrong {
                failures.push(format!(
                    "{label} {} wrong {} above cap {}",
                    field.as_str(),
                    count.wrong,
                    max_wrong
                ));
            }
        }
        if ask.ask_ok < ask_floors.0 {
            failures.push(format!(
                "{label} ask ok {} below floor {}",
                ask.ask_ok, ask_floors.0
            ));
        }
        if ask.ask_over > ask_floors.1 {
            failures.push(format!(
                "{label} ask over {} above cap {}",
                ask.ask_over, ask_floors.1
            ));
        }
        if ask.ask_under > ask_floors.2 {
            failures.push(format!(
                "{label} ask under {} above cap {}",
                ask.ask_under, ask_floors.2
            ));
        }
    }

    let mut changed: Vec<String> = Vec::new();
    let mut regressed = false;
    for ((paper, outcome), (old_id, old)) in papers.iter().zip(outcomes.iter()).zip(snapshot.iter())
    {
        assert_eq!(
            &paper.id, old_id,
            "snapshot rows should match manifest order"
        );
        for field in Field::ALL {
            let now = field_outcome(outcome, field);
            let before = field_outcome(old, field);
            if now != before {
                changed.push(format!(
                    "{} {} {}: {} -> {}",
                    paper.id,
                    paper.split.as_str(),
                    field.as_str(),
                    before.as_str(),
                    now.as_str()
                ));
                if now.rank() < before.rank() {
                    regressed = true;
                }
            }
        }
        if outcome.ask != old.ask {
            changed.push(format!(
                "{} {} ask: {} -> {}",
                paper.id,
                paper.split.as_str(),
                old.ask.as_str(),
                outcome.ask.as_str()
            ));
            if old.ask == AskOutcome::Ok && outcome.ask != AskOutcome::Ok {
                regressed = true;
            }
        }
    }
    println!("changed papers:\n{}", changed.join("\n"));
    if !failures.is_empty() || regressed {
        panic!(
            "reading hard scores dropped:\n{}\nchanged papers:\n{}",
            failures.join("\n"),
            if changed.is_empty() {
                "none".to_string()
            } else {
                changed.join("\n")
            }
        );
    }
}

#[test]
fn reading_hard_names_papers_that_changed() {
    let papers = load_papers();
    let (outcomes, _) = evaluate(&papers);
    let snapshot = read_snapshot(&snapshot_path());
    assert_eq!(
        snapshot.len(),
        papers.len(),
        "snapshot should cover every paper"
    );
    let mut changed: Vec<String> = Vec::new();
    for ((paper, outcome), (old_id, old)) in papers.iter().zip(outcomes.iter()).zip(snapshot.iter())
    {
        assert_eq!(
            &paper.id, old_id,
            "snapshot rows should match manifest order"
        );
        for field in Field::ALL {
            let now = field_outcome(outcome, field);
            let before = field_outcome(old, field);
            if now != before {
                changed.push(format!(
                    "{} {} {}: {} -> {}",
                    paper.id,
                    paper.split.as_str(),
                    field.as_str(),
                    before.as_str(),
                    now.as_str()
                ));
            }
        }
        if outcome.ask != old.ask {
            changed.push(format!(
                "{} {} ask: {} -> {}",
                paper.id,
                paper.split.as_str(),
                old.ask.as_str(),
                outcome.ask.as_str()
            ));
        }
    }
    if !changed.is_empty() {
        panic!(
            "papers that changed since the snapshot:\n{}",
            changed.join("\n")
        );
    }
}

#[test]
#[ignore]
fn write_reading_hard_snapshot() {
    let papers = load_papers();
    let (outcomes, _) = evaluate(&papers);
    write_snapshot(&snapshot_path(), &papers, &outcomes);
    println!("wrote snapshot for {} papers", papers.len());
}

#[test]
fn hard_papers_stay_fast() {
    let papers = load_papers();
    let longest = papers
        .iter()
        .max_by_key(|paper| paper.text.len())
        .expect("papers exist");
    let elapsed = best_duration(5, "longest hard paper", || {
        let started = Instant::now();
        let _ = run_paper(longest);
        started.elapsed()
    });
    println!(
        "perf longest hard paper ({} bytes): {elapsed:?}",
        longest.text.len()
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "longest hard paper took too long: {elapsed:?}"
    );
}
