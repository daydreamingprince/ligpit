//! Repair papers for the q91 reading faults (q91c).
//! All papers are invented; see tests/fixtures/q91c/README.md.

mod common;

use ligpit_lib::amounts::{read_total, DocumentKind, ReadContext};
use serde::Deserialize;
use std::collections::HashSet;
use std::time::Duration;

#[derive(Debug, Deserialize)]
struct Paper {
    id: String,
    rule: String,
    language: String,
    country: String,
    kind: String,
    text: String,
    expected: Expected,
}

#[derive(Debug, Deserialize)]
struct Expected {
    amount_minor: Option<i64>,
    asks: bool,
    currency: String,
    first_total_minor: Option<i64>,
    why: String,
}

const FILES: [&str; 5] = [
    include_str!("fixtures/q91c/01-travel.json"),
    include_str!("fixtures/q91c/02-fare-change.json"),
    include_str!("fixtures/q91c/03-yearly-due.json"),
    include_str!("fixtures/q91c/04-card-statement.json"),
    include_str!("fixtures/q91c/05-refund-after.json"),
];

const RULES: [&str; 5] = [
    "travel",
    "fare_change",
    "yearly_due",
    "card_statement",
    "refund_after",
];

fn load_all() -> Vec<Paper> {
    let mut papers = Vec::new();
    for raw in FILES {
        let mut chunk: Vec<Paper> = serde_json::from_str(raw).expect("q91c fixture JSON");
        papers.append(&mut chunk);
    }
    papers
}

fn doc_kind(kind: &str) -> DocumentKind {
    match kind {
        "receipt" => DocumentKind::Receipt,
        "bill" => DocumentKind::Bill,
        "invoice" => DocumentKind::Invoice,
        other => panic!("unknown q91c kind {other}"),
    }
}

fn paper_number(paper: &Paper) -> u32 {
    paper
        .id
        .rsplit('-')
        .next()
        .and_then(|s| s.parse().ok())
        .expect("q91c paper number")
}

fn rule_papers<'a>(papers: &'a [Paper], rule: &str) -> Vec<&'a Paper> {
    papers.iter().filter(|paper| paper.rule == rule).collect()
}

fn working<'a>(papers: &'a [Paper], rule: &str) -> Vec<&'a Paper> {
    rule_papers(papers, rule)
        .into_iter()
        .filter(|paper| paper_number(paper) <= 8)
        .collect()
}

fn heldback<'a>(papers: &'a [Paper], rule: &str) -> Vec<&'a Paper> {
    rule_papers(papers, rule)
        .into_iter()
        .filter(|paper| paper_number(paper) >= 9)
        .collect()
}

fn read(paper: &Paper) -> ligpit_lib::amounts::AmountReading {
    read_total(&paper.text, doc_kind(&paper.kind), &ReadContext::default())
}

fn check_working_rule(rule: &str) {
    let papers = load_all();
    let selected = working(&papers, rule);
    assert!(!selected.is_empty(), "no working papers for {rule}");
    for paper in selected {
        let got = read(paper);
        assert_eq!(
            got.currency.as_deref(),
            Some(paper.expected.currency.as_str()),
            "{} currency",
            paper.id
        );
        if paper.expected.asks {
            assert!(
                got.amount_needs_check,
                "{} should ask: got {:?} check={} ({})",
                paper.id, got.total_minor, got.amount_needs_check, paper.expected.why
            );
        } else {
            assert_eq!(
                got.total_minor, paper.expected.amount_minor,
                "{} amount check={} ({})",
                paper.id, got.amount_needs_check, paper.expected.why
            );
            assert!(
                !got.amount_needs_check,
                "{} should be sure: got {:?} check={} ({})",
                paper.id, got.total_minor, got.amount_needs_check, paper.expected.why
            );
        }
    }
}

#[test]
fn q91c_fixture_split_and_shape() {
    let papers = load_all();
    assert_eq!(papers.len(), 60);
    let ids: HashSet<&str> = papers.iter().map(|paper| paper.id.as_str()).collect();
    assert_eq!(ids.len(), 60);
    for rule in RULES {
        let all = rule_papers(&papers, rule);
        assert_eq!(all.len(), 12, "rule {rule}");
        assert_eq!(working(&papers, rule).len(), 8, "working {rule}");
        assert_eq!(heldback(&papers, rule).len(), 4, "heldback {rule}");
        let languages: HashSet<&str> = all.iter().map(|paper| paper.language.as_str()).collect();
        assert!(languages.len() >= 3, "{rule} languages {}", languages.len());
        let ordinary = all.iter().filter(|paper| !paper.expected.asks).count();
        assert!(ordinary >= 6, "{rule} ordinary papers {ordinary}");
        let working_ordinary = working(&papers, rule)
            .iter()
            .filter(|paper| !paper.expected.asks)
            .count();
        assert!(
            working_ordinary >= 4,
            "{rule} working ordinary papers {working_ordinary}"
        );
        for paper in all {
            assert!(!paper.text.trim().is_empty(), "{} text", paper.id);
            assert!(!paper.expected.why.trim().is_empty(), "{} why", paper.id);
            assert!(
                !paper.expected.currency.trim().is_empty(),
                "{} currency",
                paper.id
            );
            let _ = doc_kind(&paper.kind);
            assert!(!paper.country.is_empty(), "{} country", paper.id);
            if !paper.expected.asks {
                assert!(
                    paper.expected.amount_minor.is_some(),
                    "{} ordinary answer",
                    paper.id
                );
            }
            let _ = paper.expected.first_total_minor;
        }
    }
}

#[test]
fn q91c_travel_parts_sum_to_total_or_paid() {
    check_working_rule("travel");
}

#[test]
fn q91c_fare_difference_and_change_fee_are_costs() {
    check_working_rule("fare_change");
}

#[test]
fn q91c_due_now_beats_yearly_total() {
    check_working_rule("yearly_due");
}

#[test]
fn q91c_card_new_balance_beside_minimum_asks() {
    check_working_rule("card_statement");
}

#[test]
fn q91c_refund_below_total_asks() {
    check_working_rule("refund_after");
}

fn five_way(rule: &str, held: bool) -> (usize, usize, usize, usize, usize) {
    let papers = load_all();
    let selected = if held {
        heldback(&papers, rule)
    } else {
        working(&papers, rule)
    };
    let mut right_sure = 0;
    let mut right_marked = 0;
    let mut empty = 0;
    let mut wrong_marked = 0;
    let mut wrong_sure = 0;
    for paper in selected {
        let got = read(paper);
        if paper.expected.asks {
            if !got.amount_needs_check {
                wrong_sure += 1;
            } else if got.total_minor.is_some() {
                right_marked += 1;
            } else {
                empty += 1;
            }
        } else {
            let value_right = got.total_minor == paper.expected.amount_minor;
            if got.total_minor.is_none() {
                empty += 1;
            } else if value_right && got.amount_needs_check {
                right_marked += 1;
            } else if value_right {
                right_sure += 1;
            } else if got.amount_needs_check {
                wrong_marked += 1;
            } else {
                wrong_sure += 1;
            }
        }
    }
    (right_sure, right_marked, empty, wrong_marked, wrong_sure)
}

#[test]
fn q91c_working_report() {
    let mut totals = (0, 0, 0, 0, 0);
    for rule in RULES {
        let row = five_way(rule, false);
        println!(
            "Q91C WORKING {rule}: right_sure={} right_marked={} empty={} wrong_marked={} wrong_sure={}",
            row.0, row.1, row.2, row.3, row.4
        );
        totals = (
            totals.0 + row.0,
            totals.1 + row.1,
            totals.2 + row.2,
            totals.3 + row.3,
            totals.4 + row.4,
        );
    }
    println!(
        "Q91C WORKING TOTAL: right_sure={} right_marked={} empty={} wrong_marked={} wrong_sure={}",
        totals.0, totals.1, totals.2, totals.3, totals.4
    );
    assert_eq!(totals.0 + totals.1 + totals.2 + totals.3 + totals.4, 40);
    assert_eq!(totals.4, 0, "working papers have wrong-sure answers");
}

#[test]
fn q91c_working_speed() {
    let papers = load_all();
    let selected: Vec<&Paper> = RULES
        .iter()
        .flat_map(|rule| working(&papers, rule))
        .collect();
    let elapsed = common::best_cpu_duration(5, "q91c working 40 papers", || {
        for paper in &selected {
            let _ = read(paper);
        }
    });
    let per_paper = elapsed / selected.len() as u32;
    println!("Q91C WORKING speed: 40 papers {elapsed:?}, per paper {per_paper:?}");
    assert!(per_paper < Duration::from_secs(1));
}

#[test]
#[ignore]
fn q91c_heldout_report_once() {
    let mut totals = (0, 0, 0, 0, 0);
    for rule in RULES {
        let row = five_way(rule, true);
        println!(
            "Q91C HELDBACK {rule}: right_sure={} right_marked={} empty={} wrong_marked={} wrong_sure={}",
            row.0, row.1, row.2, row.3, row.4
        );
        totals = (
            totals.0 + row.0,
            totals.1 + row.1,
            totals.2 + row.2,
            totals.3 + row.3,
            totals.4 + row.4,
        );
        let papers = load_all();
        for paper in heldback(&papers, rule) {
            let got = read(paper);
            println!(
                "Q91C HELDBACK DETAIL {} expected amount={:?} asks={} got amount={:?} check={} currency={:?}",
                paper.id,
                paper.expected.amount_minor,
                paper.expected.asks,
                got.total_minor,
                got.amount_needs_check,
                got.currency
            );
        }
    }
    println!(
        "Q91C HELDBACK TOTAL: right_sure={} right_marked={} empty={} wrong_marked={} wrong_sure={}",
        totals.0, totals.1, totals.2, totals.3, totals.4
    );
    assert_eq!(totals.0 + totals.1 + totals.2 + totals.3 + totals.4, 20);
}
