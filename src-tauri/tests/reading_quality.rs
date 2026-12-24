//! Messy OCR reading fixtures and score guard.
//!
//! Every paper under `tests/fixtures/reading/papers` is invented. The
//! manifest records the expected date, name, drawer, reminder and whether the
//! app should ask before any rule was run on them. Two thirds are the working
//! part used while changing rules; one third is held back. Held-back rows are
//! only ever summarised as scores.

mod common;

use chrono::NaiveDate;
use common::best_cpu_duration;
use ligpit_lib::paths::ShelfKind;
use ligpit_lib::rules::{suggest, DateOrder, SuggestInput, Suggestion};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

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
    Drawer,
    Reminder,
}

impl Field {
    const ALL: [Field; 4] = [Field::Date, Field::Name, Field::Drawer, Field::Reminder];

    fn as_str(self) -> &'static str {
        match self {
            Field::Date => "date",
            Field::Name => "name",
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
    expected_date: NaiveDate,
    expected_store: Option<String>,
    expected_drawer: Option<ShelfKind>,
    expected_reminder: Option<NaiveDate>,
    expected_ask: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RowOutcome {
    date: Outcome,
    name: Outcome,
    drawer: Outcome,
    reminder: Outcome,
    ask: AskOutcome,
}

fn fixtures_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("reading")
}

fn parse_opt(raw: &str) -> Option<String> {
    if raw == "-" {
        None
    } else {
        Some(raw.to_string())
    }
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
            11,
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
            id: id.clone(),
            split,
            country: cols[2].to_string(),
            lang: cols[3].to_string(),
            order,
            filename: cols[5].to_string(),
            text,
            expected_date: NaiveDate::parse_from_str(cols[6], "%Y-%m-%d")
                .unwrap_or_else(|error| panic!("paper {id} bad date: {error}")),
            expected_store: parse_opt(cols[7]),
            expected_drawer: parse_shelf(cols[8]),
            expected_reminder: if cols[9] == "-" {
                None
            } else {
                Some(
                    NaiveDate::parse_from_str(cols[9], "%Y-%m-%d")
                        .unwrap_or_else(|error| panic!("paper {id} bad reminder: {error}")),
                )
            },
            expected_ask: match cols[10] {
                "true" => true,
                "false" => false,
                other => panic!("paper {id} bad ask flag {other}"),
            },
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

fn is_doubtful(got: &Suggestion, field: &str) -> bool {
    got.doubtful_fields.iter().any(|entry| entry == field)
}

fn score(got: &Suggestion, paper: &Paper) -> RowOutcome {
    let date_asked = got.date_needs_check || is_doubtful(got, "date");
    let date = if date_asked {
        Outcome::Asked
    } else if got.date == paper.expected_date {
        Outcome::Right
    } else {
        Outcome::Wrong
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
    working: [Counts; 4],
    heldback: [Counts; 4],
    working_ask: Counts,
    heldback_ask: Counts,
}

fn field_outcome(outcome: &RowOutcome, field: Field) -> Outcome {
    match field {
        Field::Date => outcome.date,
        Field::Name => outcome.name,
        Field::Drawer => outcome.drawer,
        Field::Reminder => outcome.reminder,
    }
}

fn evaluate(papers: &[Paper]) -> (Vec<RowOutcome>, Scores) {
    let outcomes: Vec<RowOutcome> = papers
        .iter()
        .map(|paper| score(&run_paper(paper), paper))
        .collect();
    let mut working = [Counts::default(); 4];
    let mut heldback = [Counts::default(); 4];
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

// Floors are the measured scores. A right count below the floor, or a wrong
// count above the cap, fails the test. Improvements are always allowed.
const WORKING_FLOORS: [(usize, usize); 4] = [(67, 0), (80, 0), (80, 0), (80, 0)];
const HELDBACK_FLOORS: [(usize, usize); 4] = [(31, 0), (40, 0), (40, 0), (40, 0)];
const WORKING_ASK_FLOORS: (usize, usize, usize) = (80, 0, 0);
const HELDBACK_ASK_FLOORS: (usize, usize, usize) = (39, 0, 1);

fn snapshot_path() -> PathBuf {
    fixtures_root().join("snapshot.tsv")
}

fn encode_row(outcome: &RowOutcome) -> String {
    format!(
        "{}\t{}\t{}\t{}\t{}",
        outcome.date.as_str(),
        outcome.name.as_str(),
        outcome.drawer.as_str(),
        outcome.reminder.as_str(),
        outcome.ask.as_str()
    )
}

fn read_snapshot() -> Vec<(String, RowOutcome)> {
    let raw = fs::read_to_string(snapshot_path()).expect("snapshot should exist");
    let mut rows = Vec::new();
    for (index, line) in raw.lines().enumerate() {
        if index == 0 || line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(cols.len(), 7, "snapshot line has wrong columns");
        rows.push((
            cols[0].to_string(),
            RowOutcome {
                date: Outcome::parse(cols[2]),
                name: Outcome::parse(cols[3]),
                drawer: Outcome::parse(cols[4]),
                reminder: Outcome::parse(cols[5]),
                ask: AskOutcome::parse(cols[6]),
            },
        ));
    }
    rows
}

fn write_snapshot(papers: &[Paper], outcomes: &[RowOutcome]) {
    let mut out = String::from("id\tsplit\tdate\tname\tdrawer\treminder\task\n");
    for (paper, outcome) in papers.iter().zip(outcomes.iter()) {
        out.push_str(&format!(
            "{}\t{}\t{}\n",
            paper.id,
            paper.split.as_str(),
            encode_row(outcome)
        ));
    }
    fs::write(snapshot_path(), out).expect("snapshot should be writable");
}

#[test]
fn fixture_set_covers_required_spread() {
    let papers = load_papers();
    assert!(papers.len() >= 120, "need at least 120 papers");
    let working = papers.iter().filter(|p| p.split == Split::Working).count();
    let heldback = papers.iter().filter(|p| p.split == Split::Heldback).count();
    assert_eq!(
        working,
        heldback * 2,
        "split should be two thirds to one third"
    );
    assert!(heldback >= 30, "held-back part should be substantial");
    let ph = papers.iter().filter(|p| p.country == "PH").count();
    assert!(ph >= 40, "need at least 40 Philippine papers, got {ph}");
    let countries: std::collections::BTreeSet<&str> = papers
        .iter()
        .filter(|p| p.country != "PH")
        .map(|p| p.country.as_str())
        .collect();
    assert!(countries.len() >= 8, "need at least 8 other countries");
    let langs: std::collections::BTreeSet<&str> = papers.iter().map(|p| p.lang.as_str()).collect();
    assert!(langs.contains("fil"), "need Filipino papers");
    assert!(langs.contains("mixed"), "need mixed-language papers");
    let orders: std::collections::BTreeSet<String> =
        papers.iter().map(|p| format!("{:?}", p.order)).collect();
    assert!(
        orders.len() == 2,
        "need both day-first and month-first orders"
    );
    let all_text: String = papers
        .iter()
        .map(|p| p.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(all_text.contains("2026-03-14"), "need year-first dates");
    assert!(
        all_text.contains("25/03/2026"),
        "need day-first numeric dates"
    );
    assert!(
        all_text.contains("05/21/2026"),
        "need month-first numeric dates"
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
            count >= 15,
            "{} should have at least 15 papers, got {count}",
            shelf.folder_name()
        );
    }
    let none = papers
        .iter()
        .filter(|p| p.expected_drawer.is_none())
        .count();
    assert!(
        (18..=25).contains(&none),
        "about 20 papers should belong in none, got {none}"
    );
}

#[test]
fn reading_scores_report() {
    let papers = load_papers();
    let (outcomes, scores) = evaluate(&papers);
    print_table(&scores);
    if std::env::var("LIGPIT_READING_WORKING_DETAIL").is_ok() {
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
                    "{} date={} name={} drawer={} reminder={} ask={} | got date={} store={:?} shelf={:?} reminder={} doubtful={:?}",
                    paper.id,
                    outcome.date.as_str(),
                    outcome.name.as_str(),
                    outcome.drawer.as_str(),
                    outcome.reminder.as_str(),
                    outcome.ask.as_str(),
                    got.date,
                    got.store,
                    got.shelf,
                    reminder,
                    got.doubtful_fields,
                );
            }
        }
    }
}

#[test]
fn reading_scores_do_not_drop() {
    let papers = load_papers();
    let (outcomes, scores) = evaluate(&papers);
    let snapshot = read_snapshot();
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
    if regressed {
        failures.push("one or more papers scored worse than the snapshot".to_string());
    }
    if !failures.is_empty() || regressed {
        panic!(
            "reading scores dropped:\n{}\nchanged papers:\n{}",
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
#[ignore]
fn write_reading_snapshot() {
    let papers = load_papers();
    let (outcomes, _) = evaluate(&papers);
    write_snapshot(&papers, &outcomes);
    println!("wrote snapshot for {} papers", papers.len());
}

fn long_receipt_text(target: usize) -> String {
    let mut out = String::new();
    let mut index = 0;
    while out.len() < target {
        index += 1;
        out.push_str(&format!(
            "HARBOR POINT AUTOCARE\nOFFICIAL RECEIPT No. {:05}\nDate: 2O26-03-14\nItem {} Qty 1 Amount 12{:02}.50\nSubtotal 1,2{:02}.50\nTOTAL DUE 1,2{:02}.50\nCash 2,000.00\nChange 7{:02}.50\nTel 0917-555-01{:02}\nTIN 2024-05-12-000\nThank you\n",
            index, index, index % 100, index % 100, index % 100, index % 100, index % 100
        ));
    }
    out.truncate(target);
    out
}

fn hostile_inputs(len: usize) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = Vec::new();

    let mut dates = String::new();
    while dates.len() < len {
        dates.push_str("Date: 13/13/2026 O0O0-//.. ");
    }
    dates.truncate(len);
    out.push(("near_miss_dates", dates));

    let mut proving = String::new();
    while proving.len() < len {
        proving.push_str("Date: 23/05/2026 or 05/06/2026 ");
    }
    proving.truncate(len);
    out.push(("dates_on_one_line", proving));

    let mut labels = String::new();
    while labels.len() < len {
        labels.push_str("due date due date due date due date ");
    }
    labels.truncate(len);
    out.push(("repeated_labels", labels));

    let mut digits = String::new();
    while digits.len() < len {
        digits.push_str("1234567890-/.OoIl ");
    }
    digits.truncate(len);
    out.push(("digit_noise", digits));

    let mut caps = String::new();
    while caps.len() < len {
        caps.push_str("ABCDEFGHIJKLMNOPQRSTUVWXYZ ");
    }
    caps.truncate(len);
    out.push(("long_uppercase", caps));

    let mut long_line = String::from("MARISOL HARDWARE ");
    long_line.push_str(&"A".repeat(len));
    long_line.truncate(len);
    out.push(("one_long_line", long_line));

    let mut warranty = String::new();
    while warranty.len() < len {
        warranty.push_str("warranty 100 years 100 years ");
    }
    warranty.truncate(len);
    out.push(("duration_noise", warranty));

    out
}

#[test]
fn long_and_hostile_inputs_stay_fast() {
    let receipt = long_receipt_text(20_000);
    assert_eq!(receipt.len(), 20_000);
    let elapsed = best_cpu_duration(2, "20k receipt", || {
        let got = suggest(SuggestInput {
            filename: "scan.pdf",
            text: &receipt,
            today: today(),
            date_order: DateOrder::Dmy,
            exif_date: None,
            modified_date: None,
        });
        assert_eq!(
            got.date,
            NaiveDate::from_ymd_opt(2026, 3, 14).expect("date")
        );
    });
    println!("perf 20000-char receipt: {elapsed:?} cpu");
    assert!(
        elapsed < Duration::from_secs(2),
        "20k receipt took too long: {elapsed:?} cpu"
    );

    let small_receipt = long_receipt_text(5_000);
    let small = best_cpu_duration(2, "5k receipt", || {
        let _ = suggest(SuggestInput {
            filename: "scan.pdf",
            text: &small_receipt,
            today: today(),
            date_order: DateOrder::Dmy,
            exif_date: None,
            modified_date: None,
        });
    });
    let ratio = elapsed.as_secs_f64() / small.as_secs_f64().max(1e-9);
    println!("perf 5000-char receipt: {small:?} cpu (20k/5k ratio {ratio:.2}x)");
    assert!(
        ratio < 12.0,
        "20k receipt should scale about linearly: {small:?} -> {elapsed:?}"
    );

    let hostile_small = hostile_inputs(5_000);
    for ((name, text), (_, small_text)) in hostile_inputs(20_000).into_iter().zip(hostile_small) {
        let took = best_cpu_duration(2, name, || {
            let _ = suggest(SuggestInput {
                filename: "hostile.pdf",
                text: &text,
                today: today(),
                date_order: DateOrder::Dmy,
                exif_date: None,
                modified_date: None,
            });
        });
        let took_small = best_cpu_duration(2, name, || {
            let _ = suggest(SuggestInput {
                filename: "hostile.pdf",
                text: &small_text,
                today: today(),
                date_order: DateOrder::Dmy,
                exif_date: None,
                modified_date: None,
            });
        });
        let ratio = took.as_secs_f64() / took_small.as_secs_f64().max(1e-9);
        println!(
            "perf hostile {name}: 5000 chars {took_small:?} cpu, 20000 chars {took:?} cpu ({ratio:.2}x)"
        );
        assert!(
            took < Duration::from_secs(2),
            "hostile input {name} took too long: {took:?} cpu"
        );
        assert!(
            ratio < 12.0,
            "hostile input {name} should stay linear: {took_small:?} -> {took:?} ({ratio:.1}x)"
        );
    }
}

fn alpha_code(mut value: usize) -> String {
    let mut bytes = Vec::new();
    loop {
        bytes.push(b'A' + (value % 26) as u8);
        value /= 26;
        if value == 0 {
            break;
        }
        value -= 1;
    }
    bytes.reverse();
    String::from_utf8(bytes).expect("ascii letters")
}

fn receipt_with_many_item_lines(count: usize, same_item: bool) -> String {
    let mut out =
        String::from("HARBOR POINT AUTOCARE\nOFFICIAL RECEIPT No. 55001\nDate: 14 Mar 2026\n");
    for index in 0..count {
        let name = if same_item {
            "Widget kit".to_string()
        } else {
            format!("Widget kit {}", alpha_code(index))
        };
        out.push_str(&format!("{name} 1 12.50\n"));
    }
    out.push_str(
        "Subtotal 6,250.00\nTOTAL DUE 6,250.00\nCash 7,000.00\nChange 750.00\nThank you\n",
    );
    out
}

#[test]
fn receipt_with_500_item_lines_stays_fast() {
    let distinct = receipt_with_many_item_lines(500, false);
    let elapsed = best_cpu_duration(2, "500 item lines receipt", || {
        let got = suggest(SuggestInput {
            filename: "scan.pdf",
            text: &distinct,
            today: today(),
            date_order: DateOrder::Dmy,
            exif_date: None,
            modified_date: None,
        });
        assert_eq!(got.shelf, Some(ShelfKind::Receipts));
        assert_eq!(got.item, None);
        assert!(
            !got.doubtful_fields.iter().any(|field| field == "item"),
            "item must be omitted, not doubtful: {:?}",
            got.doubtful_fields
        );
    });
    println!(
        "perf 500 distinct item lines ({} bytes): {elapsed:?} cpu",
        distinct.len()
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "500 distinct item lines took too long: {elapsed:?} cpu"
    );

    let same = receipt_with_many_item_lines(500, true);
    let elapsed_same = best_cpu_duration(2, "500 repeated item lines receipt", || {
        let got = suggest(SuggestInput {
            filename: "scan.pdf",
            text: &same,
            today: today(),
            date_order: DateOrder::Dmy,
            exif_date: None,
            modified_date: None,
        });
        assert_eq!(got.shelf, Some(ShelfKind::Receipts));
        assert_eq!(got.item.as_deref(), Some("Widget kit"));
        assert!(!got.doubtful_fields.iter().any(|field| field == "item"));
    });
    println!(
        "perf 500 repeated item lines ({} bytes): {elapsed_same:?} cpu",
        same.len()
    );
    assert!(
        elapsed_same < Duration::from_secs(2),
        "500 repeated item lines took too long: {elapsed_same:?} cpu"
    );
}
