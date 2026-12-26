//! Everyday repair papers for the q91d reading faults.
//! All papers are invented; see tests/fixtures/q91d/README.md.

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

const FILES: [&str; 6] = [
    include_str!("fixtures/q91d/01-sc-pwd-discount.json"),
    include_str!("fixtures/q91d/02-one-amount-ticket.json"),
    include_str!("fixtures/q91d/03-total-fare-parts.json"),
    include_str!("fixtures/q91d/04-statement-minimum.json"),
    include_str!("fixtures/q91d/05-bill-balance.json"),
    include_str!("fixtures/q91d/06-vat-subtotal-tail.json"),
];

const RULES: [&str; 6] = [
    "sc_pwd_discount",
    "one_amount_ticket",
    "total_fare_parts",
    "statement_minimum",
    "bill_balance",
    "vat_subtotal_tail",
];

fn load_all() -> Vec<Paper> {
    let mut papers = Vec::new();
    for raw in FILES {
        let mut chunk: Vec<Paper> = serde_json::from_str(raw).expect("q91d fixture JSON");
        papers.append(&mut chunk);
    }
    papers
}

fn doc_kind(kind: &str) -> DocumentKind {
    match kind {
        "receipt" => DocumentKind::Receipt,
        "bill" => DocumentKind::Bill,
        "invoice" => DocumentKind::Invoice,
        other => panic!("unknown q91d kind {other}"),
    }
}

fn paper_number(paper: &Paper) -> u32 {
    paper
        .id
        .rsplit('-')
        .next()
        .and_then(|s| s.parse().ok())
        .expect("q91d paper number")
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
fn q91d_fixture_split_and_shape() {
    let papers = load_all();
    assert_eq!(papers.len(), 72);
    let ids: HashSet<&str> = papers.iter().map(|paper| paper.id.as_str()).collect();
    assert_eq!(ids.len(), 72);
    for rule in RULES {
        let all = rule_papers(&papers, rule);
        assert_eq!(all.len(), 12, "rule {rule}");
        assert_eq!(working(&papers, rule).len(), 8, "working {rule}");
        assert_eq!(heldback(&papers, rule).len(), 4, "heldback {rule}");
        let ordinary = all.iter().filter(|paper| !paper.expected.asks).count();
        assert_eq!(ordinary, 9, "{rule} ordinary papers {ordinary}");
        let working_ordinary = working(&papers, rule)
            .iter()
            .filter(|paper| !paper.expected.asks)
            .count();
        assert_eq!(
            working_ordinary, 6,
            "{rule} working ordinary papers {working_ordinary}"
        );
        let heldback_ordinary = heldback(&papers, rule)
            .iter()
            .filter(|paper| !paper.expected.asks)
            .count();
        assert_eq!(
            heldback_ordinary, 3,
            "{rule} heldback ordinary papers {heldback_ordinary}"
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
            }
            let _ = paper.expected.first_total_minor;
        }
    }
}

#[test]
fn q91d_sc_pwd_discount_after_total() {
    check_working_rule("sc_pwd_discount");
}

#[test]
fn q91d_one_amount_ticket_ignores_non_money_numbers() {
    check_working_rule("one_amount_ticket");
}

#[test]
fn q91d_total_fare_parts_add_up() {
    check_working_rule("total_fare_parts");
}

#[test]
fn q91d_statement_balance_beside_minimum_due() {
    check_working_rule("statement_minimum");
}

#[test]
fn q91d_bill_balance_after_payments_coverages() {
    check_working_rule("bill_balance");
}

#[test]
fn q91d_turkish_thai_vat_subtotal_total() {
    check_working_rule("vat_subtotal_tail");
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
fn q91d_working_report() {
    let mut totals = (0, 0, 0, 0, 0);
    let papers = load_all();
    for rule in RULES {
        let row = five_way(rule, false);
        println!(
            "Q91D WORKING {rule}: right_sure={} right_marked={} empty={} wrong_marked={} wrong_sure={}",
            row.0, row.1, row.2, row.3, row.4
        );
        for paper in working(&papers, rule) {
            let got = read(paper);
            println!(
                "Q91D WORKING DETAIL {} expected amount={:?} asks={} got amount={:?} check={} currency={:?} reason={}",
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
        "Q91D WORKING TOTAL: right_sure={} right_marked={} empty={} wrong_marked={} wrong_sure={}",
        totals.0, totals.1, totals.2, totals.3, totals.4
    );
    assert_eq!(totals.0 + totals.1 + totals.2 + totals.3 + totals.4, 48);
    assert_eq!(totals.4, 0, "working papers have wrong-sure answers");
}

#[test]
fn q91d_working_speed() {
    let papers = load_all();
    let selected: Vec<&Paper> = RULES
        .iter()
        .flat_map(|rule| working(&papers, rule))
        .collect();
    let elapsed = common::best_cpu_duration(5, "q91d working 48 papers", || {
        for paper in &selected {
            let _ = read(paper);
        }
    });
    let per_paper = elapsed / selected.len() as u32;
    println!("Q91D WORKING speed: 48 papers {elapsed:?}, per paper {per_paper:?}");
    assert!(per_paper < Duration::from_secs(1));
}

#[test]
#[ignore]
fn q91d_heldout_report_once() {
    let mut totals = (0, 0, 0, 0, 0);
    let papers = load_all();
    for rule in RULES {
        let row = five_way(rule, true);
        println!(
            "Q91D HELDBACK {rule}: right_sure={} right_marked={} empty={} wrong_marked={} wrong_sure={}",
            row.0, row.1, row.2, row.3, row.4
        );
        for paper in heldback(&papers, rule) {
            let got = read(paper);
            println!(
                "Q91D HELDBACK DETAIL {} expected amount={:?} asks={} got amount={:?} check={} currency={:?}",
                paper.id,
                paper.expected.amount_minor,
                paper.expected.asks,
                got.total_minor,
                got.amount_needs_check,
                got.currency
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
        "Q91D HELDBACK TOTAL: right_sure={} right_marked={} empty={} wrong_marked={} wrong_sure={}",
        totals.0, totals.1, totals.2, totals.3, totals.4
    );
    assert_eq!(totals.0 + totals.1 + totals.2 + totals.3 + totals.4, 24);
}
