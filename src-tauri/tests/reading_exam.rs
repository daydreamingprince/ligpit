//! Reading exam of 120 invented papers from many countries.
//!
//! The exam file holds the raw text and the first-line answer for every
//! paper. The country table picks the day-first or month-first order for
//! ambiguous numeric dates. Scores are compared with the recorded baseline:
//! no field may get worse, and no paper-field may become sure-wrong when it
//! was not sure-wrong before.

mod common;

use chrono::NaiveDate;
use common::best_cpu_duration;
use ligpit_lib::paths::ShelfKind;
use ligpit_lib::rules::{date_order_for_region, suggest, DateOrder, SuggestInput, Suggestion};
use regex::Regex;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, 23).expect("today should be valid")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Drawer,
    Date,
    Shop,
    Item,
    Reminder,
}

impl Field {
    const ALL: [Field; 5] = [
        Field::Drawer,
        Field::Date,
        Field::Shop,
        Field::Item,
        Field::Reminder,
    ];

    fn as_str(self) -> &'static str {
        match self {
            Field::Drawer => "drawer",
            Field::Date => "date",
            Field::Shop => "shop",
            Field::Item => "item",
            Field::Reminder => "reminder",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Right,
    Blank,
    Asked,
    WrongSure,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Outcome::Right => "right",
            Outcome::Blank => "blank",
            Outcome::Asked => "asked",
            Outcome::WrongSure => "wrong",
        }
    }

    fn parse(raw: &str) -> Outcome {
        match raw {
            "right" => Outcome::Right,
            "blank" => Outcome::Blank,
            "asked" => Outcome::Asked,
            "wrong" => Outcome::WrongSure,
            other => panic!("bad exam outcome: {other}"),
        }
    }

    fn rank(self) -> u8 {
        match self {
            Outcome::Right => 2,
            Outcome::Blank | Outcome::Asked => 1,
            Outcome::WrongSure => 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RowOutcome {
    drawer: Outcome,
    date: Outcome,
    shop: Outcome,
    item: Outcome,
    reminder: Outcome,
}

impl RowOutcome {
    fn field(&self, field: Field) -> Outcome {
        match field {
            Field::Drawer => self.drawer,
            Field::Date => self.date,
            Field::Shop => self.shop,
            Field::Item => self.item,
            Field::Reminder => self.reminder,
        }
    }

    fn encode(&self) -> String {
        format!(
            "{}\t{}\t{}\t{}\t{}",
            self.drawer.as_str(),
            self.date.as_str(),
            self.shop.as_str(),
            self.item.as_str(),
            self.reminder.as_str()
        )
    }
}

struct Expect {
    drawer_options: Vec<Option<ShelfKind>>,
    date_dates: Vec<NaiveDate>,
    date_allows_ask: bool,
    date_allows_blank: bool,
    shop_options: Vec<Option<String>>,
    shop_allows_any: bool,
    item_options: Vec<String>,
    item_allows_blank: bool,
    reminder_dates: Vec<NaiveDate>,
    reminder_allows_none: bool,
}

struct ExamPaper {
    id: String,
    country: String,
    order: DateOrder,
    text: String,
    expect: Expect,
}

fn fixtures_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("reading-exam")
}

fn month_number(raw: &str) -> Option<u32> {
    match raw.to_ascii_lowercase().as_str() {
        "jan" | "january" => Some(1),
        "feb" | "february" => Some(2),
        "mar" | "march" => Some(3),
        "apr" | "april" => Some(4),
        "may" => Some(5),
        "jun" | "june" => Some(6),
        "jul" | "july" => Some(7),
        "aug" | "august" => Some(8),
        "sep" | "sept" | "september" => Some(9),
        "oct" | "october" => Some(10),
        "nov" | "november" => Some(11),
        "dec" | "december" => Some(12),
        _ => None,
    }
}

fn parse_dates(expr: &str) -> Vec<NaiveDate> {
    let re = Regex::new(
        r"(?i)(\d{1,2})(?:\s+or\s+(\d{1,2}))?\s+(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*\s+(\d{4})",
    )
    .expect("date regex should compile");
    let mut out = Vec::new();
    for caps in re.captures_iter(expr) {
        let month = month_number(&caps[3]).expect("month should parse");
        let year: i32 = caps[4].parse().expect("year should parse");
        let first: u32 = caps[1].parse().expect("day should parse");
        if let Some(date) = NaiveDate::from_ymd_opt(year, month, first) {
            out.push(date);
        }
        if let Some(second) = caps.get(2) {
            let second: u32 = second.as_str().parse().expect("second day should parse");
            if let Some(date) = NaiveDate::from_ymd_opt(year, month, second) {
                out.push(date);
            }
        }
    }
    out
}

fn parse_shelf(raw: &str) -> Option<ShelfKind> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "receipts" => Some(ShelfKind::Receipts),
        "warranties" => Some(ShelfKind::Warranties),
        "bills" => Some(ShelfKind::Bills),
        "ids" => Some(ShelfKind::Ids),
        "medical" => Some(ShelfKind::Medical),
        "important" => Some(ShelfKind::Important),
        "no drawer" => None,
        other => panic!("unknown drawer in exam answer: {other}"),
    }
}

fn parse_expect(first_line: &str) -> Expect {
    let (_, rest) = first_line
        .split_once(' ')
        .expect("answer line should have an id");
    let segments: Vec<&str> = rest.split(';').map(str::trim).collect();
    let drawer_expr = segments.first().expect("answer line should have a drawer");
    let drawer_options = drawer_expr
        .split(" or ")
        .map(parse_shelf)
        .collect::<Vec<_>>();

    let mut date_expr = "";
    let mut shop_expr = "";
    let mut item_expr = "";
    let mut reminder_parts: Vec<&str> = Vec::new();
    for segment in segments.iter().skip(1) {
        if let Some(value) = segment.strip_prefix("date ") {
            date_expr = value.trim();
        } else if let Some(value) = segment.strip_prefix("shop ") {
            shop_expr = value.trim();
        } else if let Some(value) = segment.strip_prefix("item ") {
            item_expr = value.trim();
        } else {
            reminder_parts.push(segment);
        }
    }

    let date_lower = date_expr.to_ascii_lowercase();
    let date_dates = parse_dates(date_expr);
    let date_allows_ask = date_lower.split_whitespace().any(|word| word == "ask");
    let date_allows_blank = date_lower.split_whitespace().any(|word| word == "blank");

    let mut shop_options: Vec<Option<String>> = Vec::new();
    let mut shop_allows_any = false;
    for option in shop_expr.split(" or ").map(str::trim) {
        if option.eq_ignore_ascii_case("blank") {
            shop_options.push(None);
        } else if option.eq_ignore_ascii_case("the issuing board") {
            shop_allows_any = true;
            shop_options.push(Some(option.to_string()));
        } else {
            shop_options.push(Some(option.to_string()));
        }
    }

    let mut item_options: Vec<String> = Vec::new();
    let mut item_allows_blank = false;
    for option in item_expr.split(" or ").map(str::trim) {
        if option.eq_ignore_ascii_case("blank") {
            item_allows_blank = true;
        } else {
            item_options.push(option.to_string());
        }
    }

    let reminder_expr = reminder_parts.join("; ");
    let reminder_lower = reminder_expr.to_ascii_lowercase();
    let reminder_dates = parse_dates(&reminder_expr);
    let reminder_allows_none = reminder_lower.contains("no reminder")
        || reminder_lower.split_whitespace().any(|word| word == "ask")
        || reminder_lower.contains("blank");

    Expect {
        drawer_options,
        date_dates,
        date_allows_ask,
        date_allows_blank,
        shop_options,
        shop_allows_any,
        item_options,
        item_allows_blank,
        reminder_dates,
        reminder_allows_none,
    }
}

fn load_papers() -> Vec<ExamPaper> {
    let root = fixtures_root();
    let exam = fs::read_to_string(root.join("exam-1223.txt")).expect("exam should be readable");
    let countries_raw =
        fs::read_to_string(root.join("countries.tsv")).expect("countries should be readable");
    let mut countries: BTreeMap<String, String> = BTreeMap::new();
    for line in countries_raw.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let mut cols = line.split('\t');
        let id = cols.next().expect("country id").to_string();
        let country = cols.next().expect("country code").to_string();
        countries.insert(id, country);
    }

    let mut papers = Vec::new();
    for chunk in exam.split("\n=====\n") {
        let chunk = chunk.trim_end_matches('\n');
        let (first_line, body) = chunk
            .split_once('\n')
            .expect("exam paper should have an answer line and body");
        let id = first_line
            .split_whitespace()
            .next()
            .expect("answer line should start with an id")
            .to_string();
        let country = countries
            .get(&id)
            .unwrap_or_else(|| panic!("missing country for {id}"))
            .clone();
        let order = date_order_for_region(Some(&country));
        papers.push(ExamPaper {
            id,
            country,
            order,
            text: body.to_string(),
            expect: parse_expect(first_line),
        });
    }
    assert_eq!(papers.len(), 265, "exam should hold 265 papers");
    papers
}

fn run_paper(paper: &ExamPaper) -> Suggestion {
    run_paper_with_order(paper, paper.order)
}

fn run_paper_with_order(paper: &ExamPaper, date_order: DateOrder) -> Suggestion {
    suggest(SuggestInput {
        filename: "scan.pdf",
        text: &paper.text,
        today: today(),
        date_order,
        exif_date: None,
        modified_date: None,
    })
}

fn is_doubtful(got: &Suggestion, field: &str) -> bool {
    got.doubtful_fields.iter().any(|entry| entry == field)
}

fn normalize_tokens(value: &str) -> Vec<String> {
    value
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(|token| token.to_ascii_lowercase())
        .collect()
}

fn strip_shop_suffix(tokens: &mut Vec<String>) {
    const SUFFIXES: &[&str] = &[
        "llc",
        "ltd",
        "co",
        "corp",
        "corporation",
        "inc",
        "incorporated",
        "company",
        "limited",
        "pty",
        "gmbh",
        "sa",
        "srl",
        "branch",
    ];
    while let Some(last) = tokens.last() {
        if SUFFIXES.contains(&last.as_str()) || last.chars().all(|ch| ch.is_ascii_digit()) {
            tokens.pop();
        } else {
            break;
        }
    }
}

fn shop_matches(got: &str, expected: &str) -> bool {
    let mut got_tokens = normalize_tokens(got);
    let mut expected_tokens = normalize_tokens(expected);
    strip_shop_suffix(&mut got_tokens);
    strip_shop_suffix(&mut expected_tokens);
    if got_tokens == expected_tokens {
        return true;
    }
    got_tokens.concat() == expected_tokens.concat()
}

fn normalize_item(value: &str) -> Vec<String> {
    let lowered = value.replace('&', " and ").to_ascii_lowercase();
    lowered
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(|token| token.to_string())
        .collect()
}

fn item_matches(got: &str, expected: &str) -> bool {
    let got_tokens = normalize_item(got);
    let expected_tokens = normalize_item(expected);
    if expected_tokens.is_empty() || got_tokens.is_empty() {
        return got_tokens == expected_tokens;
    }
    if got_tokens
        .first()
        .is_some_and(|token| token.chars().all(|ch| ch.is_ascii_digit()))
        && !expected_tokens
            .first()
            .is_some_and(|token| token.chars().all(|ch| ch.is_ascii_digit()))
    {
        return false;
    }
    if got_tokens == expected_tokens {
        return true;
    }
    expected_tokens
        .iter()
        .all(|token| got_tokens.iter().any(|got_token| got_token == token))
}

fn acceptable_blank_item(got: &str) -> bool {
    let normalized = normalize_item(got).join(" ");
    matches!(
        normalized.as_str(),
        "electricity"
            | "water"
            | "internet"
            | "gas"
            | "broadband"
            | "insurance premium"
            | "medical certificate"
            | "passport"
            | "driver s license"
            | "driver license"
            | "id"
            | "prc id"
            | "lease agreement"
            | "lab result"
            | "vaccination record"
            | "prescription"
    )
}

fn score(got: &Suggestion, expect: &Expect) -> RowOutcome {
    let drawer = if expect.drawer_options.contains(&got.shelf) {
        Outcome::Right
    } else if got.shelf.is_none() {
        Outcome::Blank
    } else if is_doubtful(got, "shelf") {
        Outcome::Asked
    } else {
        Outcome::WrongSure
    };

    let date_asked = got.date_needs_check || is_doubtful(got, "date");
    let date = if expect.date_dates.contains(&got.date)
        || ((expect.date_allows_ask || expect.date_allows_blank) && date_asked)
    {
        Outcome::Right
    } else if date_asked {
        Outcome::Asked
    } else {
        Outcome::WrongSure
    };

    let shop = match got.store.as_deref() {
        None => {
            if expect.shop_options.iter().any(Option::is_none) {
                Outcome::Right
            } else {
                Outcome::Blank
            }
        }
        Some(actual) => {
            if expect.shop_allows_any
                || expect
                    .shop_options
                    .iter()
                    .flatten()
                    .any(|expected| shop_matches(actual, expected))
            {
                Outcome::Right
            } else if is_doubtful(got, "store") {
                Outcome::Asked
            } else {
                Outcome::WrongSure
            }
        }
    };

    let item = match got.item.as_deref() {
        None => {
            if expect.item_allows_blank {
                Outcome::Right
            } else {
                Outcome::Blank
            }
        }
        Some(actual) => {
            if expect
                .item_options
                .iter()
                .any(|expected| item_matches(actual, expected))
                || (expect.item_allows_blank && acceptable_blank_item(actual))
            {
                Outcome::Right
            } else if is_doubtful(got, "item") {
                Outcome::Asked
            } else {
                Outcome::WrongSure
            }
        }
    };

    let actual_reminder = got.reminder.as_ref().map(|entry| entry.date);
    let reminder = match actual_reminder {
        None => {
            if expect.reminder_allows_none {
                Outcome::Right
            } else {
                Outcome::Blank
            }
        }
        Some(date) => {
            if expect.reminder_dates.contains(&date) {
                Outcome::Right
            } else {
                Outcome::WrongSure
            }
        }
    };

    RowOutcome {
        drawer,
        date,
        shop,
        item,
        reminder,
    }
}

struct Scores {
    counts: [[usize; 4]; 5],
}

impl Scores {
    fn from_outcomes(outcomes: &[RowOutcome]) -> Scores {
        let mut counts = [[0usize; 4]; 5];
        for outcome in outcomes {
            for (index, field) in Field::ALL.iter().enumerate() {
                let slot = match outcome.field(*field) {
                    Outcome::Right => 0,
                    Outcome::Blank => 1,
                    Outcome::Asked => 2,
                    Outcome::WrongSure => 3,
                };
                counts[index][slot] += 1;
            }
        }
        Scores { counts }
    }

    fn row(&self, field: Field) -> [usize; 4] {
        let index = Field::ALL
            .iter()
            .position(|entry| *entry == field)
            .expect("field is in ALL");
        self.counts[index]
    }
}

fn print_table(scores: &Scores) {
    println!("| field | right | blank | asks | wrong and sure |");
    println!("| --- | --- | --- | --- | --- |");
    for field in Field::ALL {
        let [right, blank, asked, wrong] = scores.row(field);
        println!(
            "| {} | {} | {} | {} | {} |",
            field.as_str(),
            right,
            blank,
            asked,
            wrong
        );
    }
}

fn snapshot_path() -> PathBuf {
    fixtures_root().join("baseline.tsv")
}

fn read_snapshot() -> Vec<(String, RowOutcome)> {
    let raw = fs::read_to_string(snapshot_path()).expect("baseline snapshot should exist");
    let mut rows = Vec::new();
    for (index, line) in raw.lines().enumerate() {
        if index == 0 || line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(cols.len(), 6, "baseline line should have six columns");
        rows.push((
            cols[0].to_string(),
            RowOutcome {
                drawer: Outcome::parse(cols[1]),
                date: Outcome::parse(cols[2]),
                shop: Outcome::parse(cols[3]),
                item: Outcome::parse(cols[4]),
                reminder: Outcome::parse(cols[5]),
            },
        ));
    }
    rows
}

fn write_snapshot(papers: &[ExamPaper], outcomes: &[RowOutcome]) {
    let mut out = String::from("id\tdrawer\tdate\tshop\titem\treminder\n");
    for (paper, outcome) in papers.iter().zip(outcomes.iter()) {
        out.push_str(&format!("{}\t{}\n", paper.id, outcome.encode()));
    }
    fs::write(snapshot_path(), out).expect("baseline snapshot should be writable");
}

fn evaluate(papers: &[ExamPaper]) -> Vec<RowOutcome> {
    papers
        .iter()
        .map(|paper| score(&run_paper(paper), &paper.expect))
        .collect()
}

fn paper<'a>(papers: &'a [ExamPaper], id: &str) -> &'a ExamPaper {
    papers
        .iter()
        .find(|paper| paper.id == id)
        .unwrap_or_else(|| panic!("missing exam paper {id}"))
}

fn assert_exam_fields(papers: &[ExamPaper], checks: &[(&str, Field, Outcome)]) {
    for (id, field, expected) in checks {
        let paper = paper(papers, id);
        let got = run_paper(paper);
        let actual = score(&got, &paper.expect).field(*field);
        assert_eq!(
            actual, *expected,
            "{id} {} should be {}, got {} (date={} store={:?} item={:?} shelf={:?} reminder={:?} doubtful={:?})",
            field.as_str(),
            expected.as_str(),
            actual.as_str(),
            got.date,
            got.store,
            got.item,
            got.shelf,
            got.reminder.as_ref().map(|entry| entry.date),
            got.doubtful_fields
        );
    }
}

#[test]
fn exam_scores_report() {
    let papers = load_papers();
    let outcomes = evaluate(&papers);
    let scores = Scores::from_outcomes(&outcomes);
    print_table(&scores);
    if std::env::var("LIGPIT_EXAM_DETAIL").is_ok() {
        for (paper, outcome) in papers.iter().zip(outcomes.iter()) {
            let got = run_paper(paper);
            let reminder = got
                .reminder
                .as_ref()
                .map(|entry| entry.date.to_string())
                .unwrap_or_else(|| "none".to_string());
            println!(
                "{} {} date={} shop={:?} item={:?} drawer={:?} reminder={} doubtful={:?} | {}",
                paper.id,
                paper.country,
                got.date,
                got.store,
                got.item,
                got.shelf,
                reminder,
                got.doubtful_fields,
                outcome.encode()
            );
        }
    }
}

#[test]
fn exam_scores_do_not_drop() {
    let papers = load_papers();
    let outcomes = evaluate(&papers);
    let scores = Scores::from_outcomes(&outcomes);
    print_table(&scores);
    let snapshot = read_snapshot();
    assert_eq!(
        snapshot.len(),
        papers.len(),
        "baseline should cover every paper"
    );
    let mut failures = Vec::new();
    for ((paper, outcome), (old_id, old)) in papers.iter().zip(outcomes.iter()).zip(snapshot.iter())
    {
        assert_eq!(&paper.id, old_id, "baseline order should match exam");
        for field in Field::ALL {
            let now = outcome.field(field);
            let before = old.field(field);
            if now.rank() < before.rank() {
                failures.push(format!(
                    "{} {} got worse: {} -> {}",
                    paper.id,
                    field.as_str(),
                    before.as_str(),
                    now.as_str()
                ));
            }
        }
    }
    if !failures.is_empty() {
        panic!("exam scores dropped:\n{}", failures.join("\n"));
    }
}

#[test]
#[ignore]
fn write_exam_baseline() {
    let papers = load_papers();
    let outcomes = evaluate(&papers);
    write_snapshot(&papers, &outcomes);
    println!("wrote baseline for {} papers", papers.len());
}

#[test]
fn cause7_bilingual_birth_label_is_birth_date() {
    let papers = load_papers();
    assert_exam_fields(
        &papers,
        &[
            ("E102", Field::Date, Outcome::Right),
            ("E14", Field::Date, Outcome::Right),
        ],
    );
    let e102 = paper(&papers, "E102");
    let got = run_paper(e102);
    assert_ne!(
        got.date,
        NaiveDate::from_ymd_opt(1999, 1, 10).expect("valid date"),
        "a birth date must not become the paper date"
    );
    let e14 = paper(&papers, "E14");
    let got = run_paper(e14);
    assert_eq!(
        got.date,
        NaiveDate::from_ymd_opt(2024, 3, 4).expect("valid date"),
        "an issue date must still beat the birth date on a passport"
    );
}

#[test]
fn cause4_printed_validity_boilerplate_is_not_a_reminder() {
    let papers = load_papers();
    assert_exam_fields(
        &papers,
        &[
            ("E9", Field::Reminder, Outcome::Right),
            ("E12", Field::Reminder, Outcome::Right),
            ("E21", Field::Reminder, Outcome::Right),
            ("E83", Field::Reminder, Outcome::Right),
            ("E15", Field::Reminder, Outcome::Right),
        ],
    );
    assert_eq!(
        run_paper(paper(&papers, "E9")).reminder,
        None,
        "ATP validity must not become a reminder"
    );
    assert_eq!(
        run_paper(paper(&papers, "E12")).reminder,
        None,
        "PTR validity must not become a reminder"
    );
    assert_eq!(
        run_paper(paper(&papers, "E21")).reminder,
        None,
        "a bill due line on a paid receipt must not become a reminder"
    );
}

#[test]
fn exam_longest_paper_stays_fast() {
    let papers = load_papers();
    let longest = papers
        .iter()
        .max_by_key(|paper| paper.text.len())
        .expect("papers exist");
    let elapsed = best_cpu_duration(3, "longest exam paper", || {
        let _ = run_paper(longest);
    });
    println!(
        "perf longest exam paper {} ({} bytes): {elapsed:?}",
        longest.id,
        longest.text.len()
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "longest exam paper took too long: {elapsed:?}"
    );
}

#[test]
fn cause2_titles_and_boilerplate_are_not_shop_names() {
    let papers = load_papers();
    assert_exam_fields(
        &papers,
        &[
            ("E25", Field::Shop, Outcome::Right),
            ("E35", Field::Shop, Outcome::Right),
            ("E31", Field::Shop, Outcome::Right),
            ("E42", Field::Shop, Outcome::Right),
            ("E43", Field::Shop, Outcome::Right),
            ("E50", Field::Shop, Outcome::Right),
            ("E57", Field::Shop, Outcome::Right),
            ("E72", Field::Shop, Outcome::Right),
            ("E79", Field::Shop, Outcome::Right),
            ("E94", Field::Shop, Outcome::Right),
            ("E112", Field::Shop, Outcome::Right),
            ("E100", Field::Shop, Outcome::Right),
            ("E96", Field::Shop, Outcome::Right),
            ("E14", Field::Shop, Outcome::Right),
            ("E15", Field::Shop, Outcome::Right),
            ("E37", Field::Shop, Outcome::Right),
            ("E73", Field::Shop, Outcome::Right),
            ("E40", Field::Shop, Outcome::Right),
            ("E5", Field::Shop, Outcome::Right),
            ("E86", Field::Shop, Outcome::Right),
        ],
    );
    for id in ["E96", "E14", "E15", "E37", "E73"] {
        assert_eq!(
            run_paper(paper(&papers, id)).store,
            None,
            "{id} has no shop name to file under"
        );
    }
    assert_eq!(
        run_paper(paper(&papers, "E100")).store.as_deref(),
        Some("Paws & Whiskers Vet")
    );
    assert_eq!(
        run_paper(paper(&papers, "E57")).store.as_deref(),
        Some("Merlion Town Council")
    );
    assert_eq!(
        run_paper(paper(&papers, "E112")).store.as_deref(),
        Some("Vista Optical")
    );
    assert_eq!(
        run_paper(paper(&papers, "E94")).store.as_deref(),
        Some("Golden Carp Restaurant")
    );
}

#[test]
fn cause8_claim_travel_and_visit_dates_do_not_take_over() {
    let papers = load_papers();
    assert_exam_fields(
        &papers,
        &[
            ("E112", Field::Date, Outcome::Right),
            ("E103", Field::Date, Outcome::Right),
            ("E99", Field::Date, Outcome::Right),
            ("E99", Field::Reminder, Outcome::Right),
            ("E11", Field::Date, Outcome::Right),
            ("E11", Field::Reminder, Outcome::Right),
            ("E100", Field::Reminder, Outcome::Right),
        ],
    );
    assert_eq!(
        run_paper(paper(&papers, "E112")).date,
        NaiveDate::from_ymd_opt(2026, 12, 22).expect("valid date"),
        "the claim date must not beat the receipt date"
    );
    assert_eq!(
        run_paper(paper(&papers, "E103")).date,
        NaiveDate::from_ymd_opt(2026, 12, 12).expect("valid date"),
        "the travel date must not beat the issue date"
    );
    let e99 = run_paper(paper(&papers, "E99"));
    assert_eq!(
        e99.date,
        NaiveDate::from_ymd_opt(2026, 12, 16).expect("valid date"),
        "the visit date is the document date"
    );
    assert_ne!(
        e99.reminder.as_ref().map(|reminder| reminder.date),
        Some(NaiveDate::from_ymd_opt(2026, 12, 16).expect("valid date")),
        "the visit date must not become a reminder"
    );
}

#[test]
fn cause1_everyday_till_slips_get_a_drawer() {
    let papers = load_papers();
    assert_exam_fields(
        &papers,
        &[
            ("E28", Field::Drawer, Outcome::Right),
            ("E48", Field::Drawer, Outcome::Right),
            ("E48", Field::Shop, Outcome::Right),
            ("E53", Field::Drawer, Outcome::Right),
            ("E53", Field::Shop, Outcome::Right),
            ("E56", Field::Drawer, Outcome::Right),
            ("E56", Field::Shop, Outcome::Right),
            ("E56", Field::Item, Outcome::Right),
            ("E74", Field::Drawer, Outcome::Right),
            ("E76", Field::Drawer, Outcome::Right),
            ("E81", Field::Drawer, Outcome::Right),
            ("E90", Field::Drawer, Outcome::Right),
            ("E90", Field::Shop, Outcome::Right),
            ("E90", Field::Item, Outcome::Right),
            ("E103", Field::Drawer, Outcome::Right),
            ("E103", Field::Shop, Outcome::Right),
            ("E104", Field::Drawer, Outcome::Right),
            ("E104", Field::Shop, Outcome::Right),
            ("E109", Field::Drawer, Outcome::Right),
            ("E109", Field::Shop, Outcome::Right),
            ("E111", Field::Drawer, Outcome::Right),
            ("E111", Field::Shop, Outcome::Right),
            ("E111", Field::Item, Outcome::Right),
            ("E120", Field::Drawer, Outcome::Right),
            ("E120", Field::Item, Outcome::Right),
            ("E110", Field::Drawer, Outcome::Right),
            ("E24", Field::Drawer, Outcome::Right),
        ],
    );
    assert_eq!(
        run_paper(paper(&papers, "E110")).shelf,
        None,
        "a menu with prices is not a receipt"
    );
    assert_eq!(
        run_paper(paper(&papers, "E24")).shelf,
        None,
        "a quotation is not a receipt"
    );
    assert_eq!(
        run_paper(paper(&papers, "E120")).store,
        None,
        "an email address must not be filed as the shop"
    );
}

#[test]
fn cause5_due_by_and_settle_by_bills_keep_their_drawer() {
    let papers = load_papers();
    assert_exam_fields(
        &papers,
        &[
            ("E20", Field::Drawer, Outcome::Right),
            ("E34", Field::Drawer, Outcome::Right),
            ("E41", Field::Drawer, Outcome::Right),
            ("E47", Field::Drawer, Outcome::Right),
            ("E108", Field::Drawer, Outcome::Right),
            ("E21", Field::Reminder, Outcome::Right),
            ("E97", Field::Reminder, Outcome::Right),
        ],
    );
    assert_ne!(
        run_paper(paper(&papers, "E21")).shelf,
        Some(ShelfKind::Bills),
        "a paid acknowledgement is not a bill"
    );
    assert_ne!(
        run_paper(paper(&papers, "E97")).shelf,
        Some(ShelfKind::Bills),
        "a rent receipt with a next due date is not a bill"
    );
}

#[test]
fn cause6_receipt_titles_and_id_titles_win_ties() {
    let papers = load_papers();
    assert_exam_fields(
        &papers,
        &[
            ("E21", Field::Drawer, Outcome::Right),
            ("E97", Field::Drawer, Outcome::Right),
            ("E86", Field::Drawer, Outcome::Right),
            ("E4", Field::Drawer, Outcome::Right),
            ("E96", Field::Drawer, Outcome::Right),
            ("E97", Field::Reminder, Outcome::Right),
        ],
    );
    assert_eq!(
        run_paper(paper(&papers, "E4")).shelf,
        Some(ShelfKind::Bills),
        "an electric statement with no receipt title stays a bill"
    );
    assert_eq!(
        run_paper(paper(&papers, "E96")).shelf,
        Some(ShelfKind::Important),
        "a lease contract stays important"
    );
}

#[test]
fn cause3_ordinary_till_receipts_use_their_first_priced_item() {
    let papers = load_papers();
    assert_exam_fields(
        &papers,
        &[
            ("E1", Field::Item, Outcome::Right),
            ("E29", Field::Item, Outcome::Right),
            ("E32", Field::Item, Outcome::Right),
            ("E43", Field::Item, Outcome::Right),
            ("E46", Field::Item, Outcome::Right),
            ("E51", Field::Item, Outcome::Right),
            ("E55", Field::Item, Outcome::Right),
            ("E78", Field::Item, Outcome::Right),
            ("E89", Field::Item, Outcome::Right),
            ("E94", Field::Item, Outcome::Right),
            ("E116", Field::Item, Outcome::Right),
            ("E79", Field::Item, Outcome::Right),
        ],
    );
    assert_eq!(
        run_paper(paper(&papers, "E79")).item,
        None,
        "a totals-only slip has no item"
    );
}

#[test]
fn cause10_tagalog_due_wording_is_read() {
    let papers = load_papers();
    assert_exam_fields(
        &papers,
        &[
            ("E5", Field::Reminder, Outcome::Right),
            ("E27", Field::Drawer, Outcome::Right),
            ("E27", Field::Reminder, Outcome::Right),
            ("E2", Field::Drawer, Outcome::Right),
            ("E2", Field::Reminder, Outcome::Right),
        ],
    );
    assert_eq!(
        run_paper(paper(&papers, "E5")).reminder.map(|r| r.date),
        Some(NaiveDate::from_ymd_opt(2026, 12, 20).unwrap())
    );
    assert_eq!(
        run_paper(paper(&papers, "E27")).reminder.map(|r| r.date),
        Some(NaiveDate::from_ymd_opt(2027, 1, 15).unwrap())
    );
}

#[test]
fn cause9_common_date_and_term_forms_are_read() {
    let papers = load_papers();
    assert_exam_fields(
        &papers,
        &[
            ("E7", Field::Date, Outcome::Right),
            ("E7", Field::Reminder, Outcome::Right),
            ("E22", Field::Date, Outcome::Right),
            ("E22", Field::Reminder, Outcome::Right),
            ("E37", Field::Reminder, Outcome::Right),
            ("E52", Field::Reminder, Outcome::Right),
            ("E51", Field::Reminder, Outcome::Right),
            ("E96", Field::Reminder, Outcome::Right),
            ("E42", Field::Reminder, Outcome::Right),
            ("E19", Field::Date, Outcome::Right),
            ("E75", Field::Date, Outcome::Right),
        ],
    );
    let e7 = run_paper(paper(&papers, "E7"));
    assert_eq!(e7.date, NaiveDate::from_ymd_opt(2026, 12, 2).unwrap());
    assert_eq!(
        e7.reminder.map(|r| r.date),
        Some(NaiveDate::from_ymd_opt(2026, 12, 17).unwrap())
    );
    let e22 = run_paper(paper(&papers, "E22"));
    assert_eq!(e22.date, NaiveDate::from_ymd_opt(2026, 12, 18).unwrap());
    assert_eq!(
        e22.reminder, None,
        "EXP on a medicine lot is not a reminder"
    );
    assert_eq!(
        run_paper(paper(&papers, "E52")).reminder.map(|r| r.date),
        Some(NaiveDate::from_ymd_opt(2029, 9, 30).unwrap())
    );
    assert_eq!(
        run_paper(paper(&papers, "E75")).date,
        NaiveDate::from_ymd_opt(2026, 12, 20).unwrap()
    );
}

#[test]
fn cause11_heading_words_set_warranty_medical_and_insurance_shelves() {
    let papers = load_papers();
    assert_exam_fields(
        &papers,
        &[
            ("E13", Field::Drawer, Outcome::Right),
            ("E45", Field::Drawer, Outcome::Right),
            ("E70", Field::Drawer, Outcome::Right),
            ("E114", Field::Drawer, Outcome::Right),
            ("E99", Field::Drawer, Outcome::Right),
            ("E83", Field::Drawer, Outcome::Right),
            ("E17", Field::Drawer, Outcome::Right),
            ("E17", Field::Reminder, Outcome::Right),
        ],
    );
    assert_eq!(
        run_paper(paper(&papers, "E17")).shelf,
        Some(ShelfKind::Receipts),
        "a warranty footnote on a sale stays a receipt"
    );
    assert_eq!(
        run_paper(paper(&papers, "E83")).shelf,
        Some(ShelfKind::Important),
        "an insurance certificate is important"
    );
}

#[test]
fn cause12_pro_forma_and_balance_statements_are_not_money_documents() {
    let papers = load_papers();
    assert_exam_fields(
        &papers,
        &[
            ("E91", Field::Drawer, Outcome::Right),
            ("E91", Field::Item, Outcome::Right),
            ("E106", Field::Drawer, Outcome::Right),
            ("E106", Field::Shop, Outcome::Right),
            ("E105", Field::Drawer, Outcome::Right),
            ("E105", Field::Reminder, Outcome::Right),
        ],
    );
    assert_eq!(run_paper(paper(&papers, "E91")).shelf, None);
    assert_eq!(run_paper(paper(&papers, "E106")).shelf, None);
}

#[test]
fn cause13_small_item_faults_are_cleaned() {
    let papers = load_papers();
    assert_exam_fields(
        &papers,
        &[
            ("E2", Field::Item, Outcome::Right),
            ("E10", Field::Item, Outcome::Right),
            ("E17", Field::Item, Outcome::Right),
            ("E26", Field::Item, Outcome::Right),
            ("E57", Field::Item, Outcome::Right),
            ("E118", Field::Item, Outcome::Right),
            ("E11", Field::Item, Outcome::Right),
        ],
    );
}

#[test]
fn q35_exam_runs_once_day_first_and_once_month_first() {
    let papers = load_papers();
    let mut failures = Vec::new();
    for (label, order) in [
        ("day-first", DateOrder::Dmy),
        ("month-first", DateOrder::Mdy),
    ] {
        let mut outcomes = Vec::new();
        for paper in &papers {
            let got = run_paper_with_order(paper, order);
            let outcome = score(&got, &paper.expect);
            if outcome.date == Outcome::WrongSure {
                failures.push(format!(
                    "{label} {} date {} is surely wrong",
                    paper.id, got.date
                ));
            }
            if !paper.expect.date_dates.is_empty()
                && !paper.expect.date_dates.contains(&got.date)
                && !got.date_needs_check
                && !is_doubtful(&got, "date")
            {
                failures.push(format!(
                    "{label} {} date {} differs without a check",
                    paper.id, got.date
                ));
            }
            outcomes.push(outcome);
        }
        let scores = Scores::from_outcomes(&outcomes);
        println!("{label} pass:");
        print_table(&scores);
    }

    for order in [DateOrder::Dmy, DateOrder::Mdy] {
        for (id, want_date, want_reminder, want_check) in [
            (
                "E176",
                NaiveDate::from_ymd_opt(2026, 3, 5).expect("valid date"),
                NaiveDate::from_ymd_opt(2029, 3, 4).expect("valid date"),
                true,
            ),
            (
                "E183",
                NaiveDate::from_ymd_opt(2026, 3, 2).expect("valid date"),
                NaiveDate::from_ymd_opt(2026, 3, 22).expect("valid date"),
                false,
            ),
        ] {
            let got = run_paper_with_order(paper(&papers, id), order);
            if got.date != want_date
                || got.date_needs_check != want_check
                || got.reminder.as_ref().map(|entry| entry.date) != Some(want_reminder)
            {
                failures.push(format!(
                    "{id} under {order:?}: date={} check={} reminder={:?}, want {want_date} {want_reminder} check={want_check}",
                    got.date,
                    got.date_needs_check,
                    got.reminder.as_ref().map(|entry| entry.date)
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "q35 both order exam runs:\n{}",
        failures.join("\n")
    );
}

#[test]
#[ignore = "measures this computer's speed; run by hand"]
fn q35b_thousand_suggest_calls_stay_close_to_main() {
    let papers = load_papers();
    let longest = papers
        .iter()
        .max_by_key(|paper| paper.text.len())
        .expect("papers exist");
    let elapsed = best_cpu_duration(3, "1000 suggest calls", || {
        for _ in 0..1000 {
            let _ = run_paper(longest);
        }
    });
    let per_call = elapsed / 1000;
    println!(
        "perf 1000 calls {} ({} bytes): {:?} total {:?} per call",
        longest.id,
        longest.text.len(),
        elapsed,
        per_call
    );
    assert!(
        per_call <= Duration::from_micros(1541),
        "1000 suggest calls took {per_call:?} per call, over 20% slower than main's 1.285ms"
    );
}
