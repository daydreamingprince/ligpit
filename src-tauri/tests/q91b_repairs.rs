//! Repair papers for the q91 reading faults (q91b).
//! All papers are invented; see tests/fixtures/q91b/README.md.

use ligpit_lib::amounts::{read_total, DocumentKind, ReadContext};
use serde::Deserialize;
use std::collections::HashSet;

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
    include_str!("fixtures/q91b/01-fare.json"),
    include_str!("fixtures/q91b/02-deposit.json"),
    include_str!("fixtures/q91b/03-total-inside-label.json"),
    include_str!("fixtures/q91b/04-after-discount.json"),
    include_str!("fixtures/q91b/05-broken-lines.json"),
];

fn load_all() -> Vec<Paper> {
    let mut papers = Vec::new();
    for raw in FILES {
        let mut chunk: Vec<Paper> = serde_json::from_str(raw).expect("q91b fixture JSON");
        papers.append(&mut chunk);
    }
    papers
}

fn doc_kind(kind: &str) -> DocumentKind {
    match kind {
        "receipt" => DocumentKind::Receipt,
        "bill" => DocumentKind::Bill,
        "invoice" => DocumentKind::Invoice,
        other => panic!("unknown q91b kind {other}"),
    }
}

fn paper_number(paper: &Paper) -> u32 {
    paper
        .id
        .rsplit('-')
        .next()
        .and_then(|s| s.parse().ok())
        .expect("q91b paper number")
}

fn rule_papers<'a>(papers: &'a [Paper], rule: &str) -> Vec<&'a Paper> {
    papers
        .iter()
        .filter(|paper| paper.rule == rule)
        .collect()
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
    read_total(
        &paper.text,
        doc_kind(&paper.kind),
        &ReadContext::default(),
    )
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
fn q91b_fixture_split_and_shape() {
    let papers = load_all();
    assert_eq!(papers.len(), 60);
    let ids: HashSet<&str> = papers.iter().map(|paper| paper.id.as_str()).collect();
    assert_eq!(ids.len(), 60);
    let rules = [
        "fare",
        "deposit",
        "total_inside_label",
        "after_discount",
        "broken_lines",
    ];
    for rule in rules {
        let all = rule_papers(&papers, rule);
        assert_eq!(all.len(), 12, "rule {rule}");
        assert_eq!(working(&papers, rule).len(), 8, "working {rule}");
        assert_eq!(heldback(&papers, rule).len(), 4, "heldback {rule}");
        let languages: HashSet<&str> = all.iter().map(|paper| paper.language.as_str()).collect();
        assert!(languages.len() >= 3, "{rule} languages {}", languages.len());
        let special = all
            .iter()
            .filter(|paper| {
                paper.expected.asks
                    || paper.expected.amount_minor != paper.expected.first_total_minor
            })
            .count();
        assert!(special >= 6, "{rule} special papers {special}");
        let working_special = working(&papers, rule)
            .iter()
            .filter(|paper| {
                paper.expected.asks
                    || paper.expected.amount_minor != paper.expected.first_total_minor
            })
            .count();
        assert!(
            working_special >= 4,
            "{rule} working special papers {working_special}"
        );
        for paper in all {
            assert!(!paper.text.trim().is_empty(), "{} text", paper.id);
            assert!(!paper.expected.why.trim().is_empty(), "{} why", paper.id);
            let _ = doc_kind(&paper.kind);
            assert!(!paper.country.is_empty(), "{} country", paper.id);
        }
    }
}

#[test]
fn q91b_fare_is_only_part_of_price() {
    check_working_rule("fare");
}

#[test]
fn q91b_deposit_before_total_asks_unless_sums_prove() {
    check_working_rule("deposit");
}

#[test]
fn q91b_total_word_inside_other_labels_is_not_total() {
    check_working_rule("total_inside_label");
    let ctx = ReadContext::default();
    let cases: [(&str, i64); 15] = [
        (
            "SHOP\nTotal Discount USD 10.00\nTotal USD 100.00\n",
            10000,
        ),
        ("SHOP\nTotal Tax USD 13.00\nTotal USD 113.00\n", 11300),
        ("SHOP\nTotal Items 3\nTotal USD 50.00\n", 5000),
        ("SHOP\nNet Total USD 90.00\nTotal USD 100.00\n", 10000),
        ("SHOP\nTotal Points 20\nTotal USD 80.00\n", 8000),
        ("LADEN\nGesamt Rabatt EUR 5,00\nGesamt EUR 50,00\n", 5000),
        (
            "LADEN\nGesamtsteuer EUR 5,00\nGesamt EUR 55,00\n",
            5500,
        ),
        (
            "NEGOZIO\nTotale sconto EUR 5,00\nTotale EUR 50,00\n",
            5000,
        ),
        (
            "WINKEL\nTotaal korting EUR 5,00\nTotaal EUR 50,00\n",
            5000,
        ),
        (
            "TOKO\nJumlah diskon USD 5.00\nJumlah USD 50.00\n",
            5000,
        ),
        (
            "TIENDA\nTotal descuento EUR 5,00\nTotal EUR 50,00\n",
            5000,
        ),
        (
            "SKLEP\nRazem rabaty PLN 10,00\nRazem PLN 100,00\n",
            10000,
        ),
        ("超市\n合计折扣 CNY 10.00\n合计 CNY 90.00\n", 9000),
        (
            "スーパー\n令和7年5月1日\n消費税等合計 ¥100\n合計 ¥1,100\n",
            1100,
        ),
        (
            "ร้านค้า\nรวมส่วนลด THB 20.00\nรวม THB 100.00\n",
            10000,
        ),
    ];
    for (text, want) in cases {
        let got = read_total(text, DocumentKind::Receipt, &ctx);
        assert_eq!(got.total_minor, Some(want), "text {text:?}");
        assert!(!got.amount_needs_check, "text {text:?}");
    }
    let asks = [
        "SHOP\nTotal Discount USD 10.00\n",
        "超市\n合计折扣 CNY 10.00\n",
        "LADEN\nGesamt Rabatt EUR 5,00\n",
        "店\n令和7年5月1日\n合計点数 3\n",
        "ร้านค้า\nรวมส่วนลด THB 20.00\n",
    ];
    for text in asks {
        let got = read_total(text, DocumentKind::Receipt, &ctx);
        assert!(got.amount_needs_check, "should ask: {text:?}");
    }
}

#[test]
fn q91b_discount_or_payment_after_total() {
    check_working_rule("after_discount");
}

#[test]
fn q91b_broken_label_join_keeps_joined_meaning() {
    check_working_rule("broken_lines");
    let ctx = ReadContext::default();
    for first in [
        "Sub",
        "Tax",
        "Taxes",
        "VAT",
        "GST",
        "HST",
        "IVA",
        "TVA",
        "MwSt",
        "BTW",
        "Discount",
        "Cash",
        "Change",
        "Tip",
        "Service",
        "Fee",
        "Fees",
        "Surcharge",
        "Points",
        "Savings",
        "Refund",
        "Deposit",
        "Net",
        "Previous",
        "Gross",
        "Minimum",
        "Late",
        "Purchase",
    ] {
        let text = format!("SHOP\n{first}\nTotal USD 10.00\nTotal USD 100.00\n");
        let got = read_total(&text, DocumentKind::Receipt, &ctx);
        assert_eq!(got.total_minor, Some(10000), "first half {first}");
        assert!(!got.amount_needs_check, "first half {first} check");
    }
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
    (
        right_sure,
        right_marked,
        empty,
        wrong_marked,
        wrong_sure,
    )
}

#[test]
fn q91b_working_report() {
    let rules = [
        "fare",
        "deposit",
        "total_inside_label",
        "after_discount",
        "broken_lines",
    ];
    let mut totals = (0, 0, 0, 0, 0);
    for rule in rules {
        let row = five_way(rule, false);
        println!(
            "Q91B WORKING {rule}: right_sure={} right_marked={} empty={} wrong_marked={} wrong_sure={}",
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
        "Q91B WORKING TOTAL: right_sure={} right_marked={} empty={} wrong_marked={} wrong_sure={}",
        totals.0, totals.1, totals.2, totals.3, totals.4
    );
    assert_eq!(totals.0 + totals.1 + totals.2 + totals.3 + totals.4, 40);
    assert_eq!(totals.4, 0, "working papers have wrong-sure answers");
}

#[test]
#[ignore]
fn q91b_heldout_report_once() {
    let rules = [
        "fare",
        "deposit",
        "total_inside_label",
        "after_discount",
        "broken_lines",
    ];
    let mut totals = (0, 0, 0, 0, 0);
    for rule in rules {
        let row = five_way(rule, true);
        println!(
            "Q91B HELDBACK {rule}: right_sure={} right_marked={} empty={} wrong_marked={} wrong_sure={}",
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
                "Q91B HELDBACK DETAIL {} expected amount={:?} asks={} got amount={:?} check={} currency={:?}",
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
        "Q91B HELDBACK TOTAL: right_sure={} right_marked={} empty={} wrong_marked={} wrong_sure={}",
        totals.0, totals.1, totals.2, totals.3, totals.4
    );
    assert_eq!(totals.0 + totals.1 + totals.2 + totals.3 + totals.4, 20);
}
