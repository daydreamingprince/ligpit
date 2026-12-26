//! Blind reading exam from many countries (q91).
//! Papers are invented; see tests/fixtures/q91/README.md.

mod common;

use chrono::NaiveDate;
use ligpit_lib::amounts::{
    read_total, resolve_currency, CurrencyChoices, DocumentKind, MoneyDirection, ReadContext,
};
use ligpit_lib::rules::{suggest, DateOrder, SuggestInput};
use serde::Deserialize;
use std::collections::HashSet;
use std::time::Duration;

#[derive(Debug, Deserialize)]
struct Paper {
    id: String,
    country: String,
    kind: String,
    group: String,
    faults: Vec<String>,
    date_order: String,
    text: String,
    #[serde(default)]
    choices: Choices,
    expected: Expected,
}

#[derive(Debug, Default, Deserialize)]
struct Choices {
    shop_currency: Option<String>,
    usual_currency: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Expected {
    amount_minor: Option<i64>,
    currency: Option<String>,
    direction: String,
    needs_check: bool,
    currency_is_guess: bool,
    why: String,
    expected_date: Option<String>,
    date_asks: bool,
    expected_end_date: Option<String>,
}

const FILES: [&str; 8] = [
    include_str!("fixtures/q91/01-shop-europe.json"),
    include_str!("fixtures/q91/02-shop-world.json"),
    include_str!("fixtures/q91/03-food-transport.json"),
    include_str!("fixtures/q91/04-household-bills.json"),
    include_str!("fixtures/q91/05-warranty-official.json"),
    include_str!("fixtures/q91/06-shop-world.json"),
    include_str!("fixtures/q91/07-food-bills.json"),
    include_str!("fixtures/q91/08-warranty-official.json"),
];

fn load_all() -> Vec<Paper> {
    let mut papers = Vec::new();
    for raw in FILES {
        let mut chunk: Vec<Paper> = serde_json::from_str(raw).expect("q91 fixture JSON");
        assert_eq!(chunk.len(), 10);
        papers.append(&mut chunk);
    }
    papers
}

fn split(papers: &[Paper]) -> (Vec<Paper>, Vec<Paper>) {
    let mut working = Vec::new();
    let mut heldback = Vec::new();
    for paper in papers {
        let number: u32 = paper
            .id
            .strip_prefix("q91-")
            .and_then(|s| s.parse().ok())
            .expect("q91 id");
        if number <= 50 {
            working.push(clone_paper(paper));
        } else {
            heldback.push(clone_paper(paper));
        }
    }
    (working, heldback)
}

fn clone_paper(paper: &Paper) -> Paper {
    Paper {
        id: paper.id.clone(),
        country: paper.country.clone(),
        kind: paper.kind.clone(),
        group: paper.group.clone(),
        faults: paper.faults.clone(),
        date_order: paper.date_order.clone(),
        text: paper.text.clone(),
        choices: Choices {
            shop_currency: paper.choices.shop_currency.clone(),
            usual_currency: paper.choices.usual_currency.clone(),
        },
        expected: Expected {
            amount_minor: paper.expected.amount_minor,
            currency: paper.expected.currency.clone(),
            direction: paper.expected.direction.clone(),
            needs_check: paper.expected.needs_check,
            currency_is_guess: paper.expected.currency_is_guess,
            why: paper.expected.why.clone(),
            expected_date: paper.expected.expected_date.clone(),
            date_asks: paper.expected.date_asks,
            expected_end_date: paper.expected.expected_end_date.clone(),
        },
    }
}

fn doc_kind(kind: &str) -> DocumentKind {
    match kind {
        "receipt" => DocumentKind::Receipt,
        "bill" => DocumentKind::Bill,
        "invoice" => DocumentKind::Invoice,
        "payment_screenshot" => DocumentKind::PaymentScreenshot,
        "payslip" => DocumentKind::Payslip,
        "refund" => DocumentKind::Refund,
        "quotation" => DocumentKind::Quotation,
        "other" => DocumentKind::Other,
        other => panic!("unknown q91 kind {other}"),
    }
}

fn direction(value: &str) -> MoneyDirection {
    match value {
        "out" => MoneyDirection::Out,
        "in" => MoneyDirection::In,
        "not_payment" => MoneyDirection::NotPayment,
        other => panic!("unknown q91 direction {other}"),
    }
}

fn choices(paper: &Paper) -> CurrencyChoices<'_> {
    CurrencyChoices {
        shop_currency: paper.choices.shop_currency.as_deref(),
        usual_currency: paper.choices.usual_currency.as_deref(),
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct FiveWay {
    right_sure: usize,
    right_marked: usize,
    empty: usize,
    wrong_marked: usize,
    wrong_sure: usize,
    empty_flagged: usize,
}

impl FiveWay {
    fn record(&mut self, value_right: bool, actual_flagged: bool, actual_none: bool) {
        if actual_none {
            self.empty += 1;
            if actual_flagged {
                self.empty_flagged += 1;
            }
        } else if value_right {
            if actual_flagged {
                self.right_marked += 1;
            } else {
                self.right_sure += 1;
            }
        } else if actual_flagged {
            self.wrong_marked += 1;
        } else {
            self.wrong_sure += 1;
        }
    }
    fn total(&self) -> usize {
        self.right_sure + self.right_marked + self.empty + self.wrong_marked + self.wrong_sure
    }
    fn line(&self) -> String {
        format!(
            "right_sure={} right_marked={} empty={} (flagged={}) wrong_marked={} wrong_sure={}",
            self.right_sure,
            self.right_marked,
            self.empty,
            self.empty_flagged,
            self.wrong_marked,
            self.wrong_sure
        )
    }
}

struct Row {
    amount: FiveWay,
    currency: FiveWay,
    direction: FiveWay,
    date: FiveWay,
    end_date: FiveWay,
    details: Vec<String>,
}

struct ReadingResult {
    total: Option<i64>,
    amount_flag: bool,
    currency: Option<String>,
    currency_guess: bool,
    choice_check: bool,
    dir: Option<MoneyDirection>,
    date: NaiveDate,
    date_flag: bool,
    reminder_date: Option<NaiveDate>,
    reminder_flag: bool,
    doubtful: Vec<String>,
}

fn run_paper(paper: &Paper) -> ReadingResult {
    let choice = resolve_currency(&paper.text, choices(paper));
    let context = ReadContext {
        currency: None,
        choices: choices(paper),
    };
    let reading = read_total(&paper.text, doc_kind(&paper.kind), &context);
    let order = match paper.date_order.as_str() {
        "dmy" | "ymd" => DateOrder::Dmy,
        "mdy" => DateOrder::Mdy,
        other => panic!("unknown date order {other}"),
    };
    let today = NaiveDate::from_ymd_opt(2025, 6, 1).expect("valid today");
    let suggestion = suggest(SuggestInput {
        filename: "scan.jpg",
        text: &paper.text,
        today,
        date_order: order,
        exif_date: None,
        modified_date: None,
    });
    let date_flagged = suggestion.date_needs_check
        || suggestion
            .doubtful_fields
            .iter()
            .any(|field| field == "date");
    let reminder_date = suggestion.reminder.as_ref().map(|entry| entry.date);
    let reminder_flagged = date_flagged
        || suggestion
            .doubtful_fields
            .iter()
            .any(|field| field == "reminder");
    ReadingResult {
        total: reading.total_minor,
        amount_flag: reading.amount_needs_check,
        currency: reading.currency,
        currency_guess: reading.currency_is_guess,
        choice_check: choice.needs_check,
        dir: reading.money_direction,
        date: suggestion.date,
        date_flag: date_flagged,
        reminder_date,
        reminder_flag: reminder_flagged,
        doubtful: suggestion.doubtful_fields,
    }
}

fn evaluate(papers: &[Paper], print_details: bool) -> Row {
    let mut row = Row {
        amount: FiveWay::default(),
        currency: FiveWay::default(),
        direction: FiveWay::default(),
        date: FiveWay::default(),
        end_date: FiveWay::default(),
        details: Vec::new(),
    };
    for paper in papers {
        let ReadingResult {
            total,
            amount_flag,
            currency,
            currency_guess,
            choice_check,
            dir,
            date,
            date_flag,
            reminder_date,
            reminder_flag,
            doubtful,
        } = run_paper(paper);
        let expected_amount = paper.expected.amount_minor;
        let expected_check = paper.expected.needs_check;
        let amount_value_right = total == expected_amount;
        row.amount
            .record(amount_value_right, amount_flag, total.is_none());

        let currency_value_right = currency.as_deref() == paper.expected.currency.as_deref();
        let currency_flagged = currency_guess || choice_check;
        let currency_none = currency.is_none();
        let currency_expected_guess = paper.expected.currency_is_guess;
        if currency_value_right && currency_expected_guess && !currency_flagged && !currency_none {
            row.currency.wrong_sure += 1;
        } else {
            row.currency
                .record(currency_value_right, currency_flagged, currency_none);
        }

        let dir_right = dir == Some(direction(&paper.expected.direction));
        row.direction.record(dir_right, amount_flag, dir.is_none());

        let expected_date = paper
            .expected
            .expected_date
            .as_deref()
            .map(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").expect("expected date"));
        if paper.expected.date_asks {
            if date_flag {
                row.date.right_marked += 1;
            } else {
                row.date.wrong_sure += 1;
            }
        } else {
            let date_right = Some(date) == expected_date;
            row.date.record(date_right, date_flag, false);
        }

        let expected_end = paper
            .expected
            .expected_end_date
            .as_deref()
            .map(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").expect("expected end date"));
        let score_end = matches!(paper.group.as_str(), "official" | "warranty_repair");
        if score_end {
            match expected_end {
                Some(want) => {
                    let right = reminder_date == Some(want);
                    row.end_date
                        .record(right, reminder_flag, reminder_date.is_none());
                }
                None => match reminder_date {
                    None => row.end_date.right_sure += 1,
                    Some(_) => {
                        if reminder_flag {
                            row.end_date.wrong_marked += 1;
                        } else {
                            row.end_date.wrong_sure += 1;
                        }
                    }
                },
            }
        }

        if print_details {
            let mut notes = Vec::new();
            if !amount_value_right || (total.is_some() && amount_flag != expected_check) {
                notes.push(format!(
                    "amount expected {:?}/check={} got {:?}/check={}",
                    expected_amount, expected_check, total, amount_flag
                ));
            }
            if !currency_value_right
                || (currency_flagged != currency_expected_guess && !currency_none)
            {
                notes.push(format!(
                    "currency expected {:?}/guess={} got {:?}/guess={}/check={}",
                    paper.expected.currency,
                    paper.expected.currency_is_guess,
                    currency,
                    currency_guess,
                    choice_check
                ));
            }
            if !dir_right {
                notes.push(format!(
                    "direction expected {} got {:?}",
                    paper.expected.direction, dir
                ));
            }
            let date_bad = if paper.expected.date_asks {
                !date_flag
            } else {
                Some(date) != expected_date || date_flag
            };
            if date_bad {
                notes.push(format!(
                    "date expected {:?} asks={} got {} flagged={} doubtful={:?}",
                    paper.expected.expected_date,
                    paper.expected.date_asks,
                    date,
                    date_flag,
                    doubtful
                ));
            }
            if score_end && reminder_date != expected_end {
                notes.push(format!(
                    "end date expected {:?} got {:?} flagged={}",
                    paper.expected.expected_end_date, reminder_date, reminder_flag
                ));
            }
            if !notes.is_empty() {
                row.details.push(format!(
                    "{} {} [{}] faults={:?}: {}",
                    paper.id,
                    paper.country,
                    paper.kind,
                    paper.faults,
                    notes.join("; ")
                ));
            }
        }
    }
    row
}

fn print_line(label: &str, row: &Row) {
    println!("{label} amount:   {}", row.amount.line());
    println!("{label} currency: {}", row.currency.line());
    println!("{label} direction:{}", row.direction.line());
    println!("{label} date:     {}", row.date.line());
    println!("{label} end date: {}", row.end_date.line());
}

#[test]
fn q91_fixture_is_complete_and_split_by_file() {
    let papers = load_all();
    assert_eq!(papers.len(), 80);
    let (working, heldback) = split(&papers);
    assert_eq!(working.len(), 50);
    assert_eq!(heldback.len(), 30);
    let countries: HashSet<&str> = papers.iter().map(|p| p.country.as_str()).collect();
    assert!(countries.len() >= 16, "countries {}", countries.len());
    let groups: HashSet<&str> = papers.iter().map(|p| p.group.as_str()).collect();
    assert_eq!(groups.len(), 5);
    let with_faults = papers.iter().filter(|p| !p.faults.is_empty()).count();
    assert!(with_faults >= 40, "fault papers {}", with_faults);
    for paper in &papers {
        assert!(!paper.text.trim().is_empty());
        assert!(!paper.expected.why.trim().is_empty());
        let _ = doc_kind(&paper.kind);
        let _ = direction(&paper.expected.direction);
    }
    for required in [
        "1.234,56",
        "1 234,56",
        "1'234.56",
        "1,23,456.00",
        "2568",
        "令和",
        "15/07/23",
        "12/22/24",
        "1446",
    ] {
        assert!(
            papers.iter().any(|p| p.text.contains(required)),
            "exam should include {required}"
        );
    }
    let all_text: String = papers.iter().map(|p| p.text.as_str()).collect();
    assert!(all_text.contains("USD"));
    assert!(all_text.contains("EUR"));
    assert!(papers.iter().any(|p| p.expected.amount_minor.is_none()));
    let fault_names: HashSet<&str> = papers
        .iter()
        .flat_map(|p| p.faults.iter().map(String::as_str))
        .collect();
    for fault in [
        "broken_lines",
        "amount_next_line",
        "o_for_zero",
        "lost_decimal",
        "two_columns",
        "cut_edge",
    ] {
        assert!(fault_names.contains(fault), "missing fault {fault}");
    }
}

#[test]
fn q91_working_report() {
    let papers = load_all();
    let (working, _) = split(&papers);
    let row = evaluate(&working, true);
    print_line("Q91 WORKING", &row);
    for detail in &row.details {
        println!("Q91 WORKING DETAIL {detail}");
    }
    assert_eq!(row.amount.total(), working.len());
    assert_eq!(row.currency.total(), working.len());
    assert_eq!(row.direction.total(), working.len());
    assert_eq!(row.date.total(), working.len());
    assert_eq!(row.end_date.total(), 10);
}

#[test]
fn q91_working_speed_report() {
    let papers = load_all();
    let (working, _) = split(&papers);
    let elapsed = common::best_cpu_duration(5, "q91 working 50 papers", || {
        for paper in &working {
            let _ = run_paper(paper);
        }
    });
    let per_paper = elapsed / working.len() as u32;
    println!("Q91 WORKING speed: 50 papers {elapsed:?}, per paper {per_paper:?}");
    assert!(per_paper < Duration::from_secs(1));
}

#[test]
#[ignore]
fn q91_heldout_report_once() {
    let papers = load_all();
    let (_, heldback) = split(&papers);
    let row = evaluate(&heldback, false);
    print_line("Q91 HELDBACK", &row);
    assert_eq!(row.amount.total(), heldback.len());
    assert_eq!(row.currency.total(), heldback.len());
    assert_eq!(row.direction.total(), heldback.len());
    assert_eq!(row.date.total(), heldback.len());
    assert_eq!(row.end_date.total(), 9);
}
