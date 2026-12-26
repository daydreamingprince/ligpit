//! Repair papers for the q91e reading faults.
//! All papers are invented; see tests/fixtures/q91e/README.md.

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

const FILES: [&str; 3] = [
    include_str!("fixtures/q91e/01-card-balance.json"),
    include_str!("fixtures/q91e/02-patient-share.json"),
    include_str!("fixtures/q91e/03-points-voucher.json"),
];

const RULES: [&str; 3] = ["card_balance", "patient_share", "points_voucher"];

fn held_from(rule: &str) -> u32 {
    match rule {
        "card_balance" | "patient_share" => 8,
        "points_voucher" => 7,
        other => panic!("unknown q91e rule {other}"),
    }
}

fn load_all() -> Vec<Paper> {
    let mut papers = Vec::new();
    for raw in FILES {
        let mut chunk: Vec<Paper> = serde_json::from_str(raw).expect("q91e fixture JSON");
        papers.append(&mut chunk);
    }
    papers
}

fn doc_kind(kind: &str) -> DocumentKind {
    match kind {
        "receipt" => DocumentKind::Receipt,
        "bill" => DocumentKind::Bill,
        "invoice" => DocumentKind::Invoice,
        other => panic!("unknown q91e kind {other}"),
    }
}

fn paper_number(paper: &Paper) -> u32 {
    paper
        .id
        .rsplit('-')
        .next()
        .and_then(|s| s.parse().ok())
        .expect("q91e paper number")
}

fn rule_papers<'a>(papers: &'a [Paper], rule: &str) -> Vec<&'a Paper> {
    papers.iter().filter(|paper| paper.rule == rule).collect()
}

fn working<'a>(papers: &'a [Paper], rule: &str) -> Vec<&'a Paper> {
    rule_papers(papers, rule)
        .into_iter()
        .filter(|paper| paper_number(paper) < held_from(rule))
        .collect()
}

fn heldback<'a>(papers: &'a [Paper], rule: &str) -> Vec<&'a Paper> {
    rule_papers(papers, rule)
        .into_iter()
        .filter(|paper| paper_number(paper) >= held_from(rule))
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
fn q91e_fixture_split_and_shape() {
    let papers = load_all();
    assert_eq!(papers.len(), 30);
    let ids: HashSet<&str> = papers.iter().map(|paper| paper.id.as_str()).collect();
    assert_eq!(ids.len(), 30);
    let mut working_total = 0usize;
    let mut held_total = 0usize;
    for (rule, expected_working, expected_held, expected_working_ordinary) in [
        ("card_balance", 7usize, 3usize, 4usize),
        ("patient_share", 7, 3, 4),
        ("points_voucher", 6, 4, 3),
    ] {
        let all = rule_papers(&papers, rule);
        assert_eq!(all.len(), 10, "rule {rule}");
        let working_papers = working(&papers, rule);
        let held_papers = heldback(&papers, rule);
        assert_eq!(working_papers.len(), expected_working, "working {rule}");
        assert_eq!(held_papers.len(), expected_held, "heldback {rule}");
        working_total += working_papers.len();
        held_total += held_papers.len();
        let ordinary = all.iter().filter(|paper| !paper.expected.asks).count();
        assert_eq!(ordinary, 5, "{rule} ordinary papers {ordinary}");
        let working_ordinary = working_papers
            .iter()
            .filter(|paper| !paper.expected.asks)
            .count();
        assert_eq!(
            working_ordinary, expected_working_ordinary,
            "{rule} working ordinary papers {working_ordinary}"
        );
        let held_ordinary = held_papers
            .iter()
            .filter(|paper| !paper.expected.asks)
            .count();
        assert_eq!(
            held_ordinary,
            5 - expected_working_ordinary,
            "{rule} heldback ordinary papers {held_ordinary}"
        );
        for paper in all {
            assert!(!paper.text.trim().is_empty(), "{} text", paper.id);
            assert!(!paper.expected.why.trim().is_empty(), "{} why", paper.id);
            assert!(
                !paper.expected.currency.trim().is_empty(),
                "{} currency",
                paper.id
            );
            assert!(!paper.language.is_empty(), "{} language", paper.id);
            assert!(!paper.country.is_empty(), "{} country", paper.id);
            let _ = doc_kind(&paper.kind);
            if !paper.expected.asks {
                assert!(
                    paper.expected.amount_minor.is_some(),
                    "{} ordinary answer",
                    paper.id
                );
            } else {
                assert_eq!(
                    paper.expected.amount_minor, None,
                    "{} ask answer",
                    paper.id
                );
            }
            let _ = paper.expected.first_total_minor;
        }
    }
    assert_eq!(working_total, 20);
    assert_eq!(held_total, 10);
}

#[test]
fn q91e_card_balance_after_paid_is_not_the_amount() {
    check_working_rule("card_balance");
}

#[test]
fn q91e_patient_or_customer_share_when_sums_prove() {
    check_working_rule("patient_share");
}

#[test]
fn q91e_points_or_vouchers_after_total() {
    check_working_rule("points_voucher");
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
fn q91e_working_report() {
    let mut totals = (0, 0, 0, 0, 0);
    let papers = load_all();
    for rule in RULES {
        let row = five_way(rule, false);
        println!(
            "Q91E WORKING {rule}: right_sure={} right_marked={} empty={} wrong_marked={} wrong_sure={}",
            row.0, row.1, row.2, row.3, row.4
        );
        for paper in working(&papers, rule) {
            let got = read(paper);
            println!(
                "Q91E WORKING DETAIL {} expected amount={:?} asks={} got amount={:?} check={} currency={:?} reason={}",
                paper.id,
                paper.expected.amount_minor,
                paper.expected.asks,
                got.total_minor,
                got.amount_needs_check,
                got.currency,
                got.reason
            );
        }
        totals = (
            totals.0 + row.0,
            totals.1 + row.1,
            totals.2 + row.2,
            totals.3 + row.3,
            totals.4 + row.4,
        );
    }
    println!(
        "Q91E WORKING TOTAL: right_sure={} right_marked={} empty={} wrong_marked={} wrong_sure={}",
        totals.0, totals.1, totals.2, totals.3, totals.4
    );
    assert_eq!(totals.0 + totals.1 + totals.2 + totals.3 + totals.4, 20);
    assert_eq!(totals.4, 0, "working papers have wrong-sure answers");
}

#[test]
fn q91e_working_speed() {
    let papers = load_all();
    let selected: Vec<&Paper> = RULES
        .iter()
        .flat_map(|rule| working(&papers, rule))
        .collect();
    let elapsed = common::best_cpu_duration(5, "q91e working 20 papers", || {
        for paper in &selected {
            let _ = read(paper);
        }
    });
    let per_paper = elapsed / selected.len() as u32;
    println!("Q91E WORKING speed: 20 papers {elapsed:?}, per paper {per_paper:?}");
    assert!(per_paper < Duration::from_secs(1));
}

#[test]
#[ignore]
fn q91e_heldout_report_once() {
    let mut totals = (0, 0, 0, 0, 0);
    let papers = load_all();
    for rule in RULES {
        let row = five_way(rule, true);
        println!(
            "Q91E HELDBACK {rule}: right_sure={} right_marked={} empty={} wrong_marked={} wrong_sure={}",
            row.0, row.1, row.2, row.3, row.4
        );
        for paper in heldback(&papers, rule) {
            let got = read(paper);
            println!(
                "Q91E HELDBACK DETAIL {} expected amount={:?} asks={} got amount={:?} check={} currency={:?} reason={}",
                paper.id,
                paper.expected.amount_minor,
                paper.expected.asks,
                got.total_minor,
                got.amount_needs_check,
                got.currency,
                got.reason
            );
        }
        totals = (
            totals.0 + row.0,
            totals.1 + row.1,
            totals.2 + row.2,
            totals.3 + row.3,
            totals.4 + row.4,
        );
    }
    println!(
        "Q91E HELDBACK TOTAL: right_sure={} right_marked={} empty={} wrong_marked={} wrong_sure={}",
        totals.0, totals.1, totals.2, totals.3, totals.4
    );
    assert_eq!(totals.0 + totals.1 + totals.2 + totals.3 + totals.4, 10);
    assert_eq!(totals.4, 0, "heldback papers have wrong-sure answers");
}
