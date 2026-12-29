//! Tests for reading totals and currencies from invented papers and hostile text.

use ligpit_lib::amounts::{
    decimal_places, parse_minor, read_total, resolve_currency, AmountError, AmountReading,
    CurrencyChoice, CurrencyChoices, DocumentKind, MoneyDirection, ParsedAmount, ReadContext,
    MAX_TEXT_BYTES,
};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

#[derive(Debug, Deserialize)]
struct Paper {
    id: String,
    country: String,
    kind: String,
    text: String,
    #[serde(default)]
    choices: ChoicesFixture,
    expected: Expected,
}

#[derive(Debug, Default, Deserialize)]
struct ChoicesFixture {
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
}

const DEV_JSON: &str = include_str!("fixtures/amounts/dev.json");
const DEV2_JSON: &str = include_str!("fixtures/amounts/dev2.json");
const HELDOUT_JSON: &str = include_str!("fixtures/amounts/heldout.json");
const MONEY_EXAM_JSON: &str = include_str!("fixtures/amounts/money_exam.json");
const TWO_TOTALS_JSON: &str = include_str!("fixtures/amounts/two_totals.json");

fn papers(json: &str) -> Vec<Paper> {
    serde_json::from_str(json).expect("amount fixtures should be valid JSON")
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
        other => panic!("unknown fixture kind {other}"),
    }
}

fn direction(value: &str) -> MoneyDirection {
    match value {
        "out" => MoneyDirection::Out,
        "in" => MoneyDirection::In,
        "not_payment" => MoneyDirection::NotPayment,
        other => panic!("unknown fixture direction {other}"),
    }
}

fn choices(paper: &Paper) -> CurrencyChoices<'_> {
    CurrencyChoices {
        shop_currency: paper.choices.shop_currency.as_deref(),
        usual_currency: paper.choices.usual_currency.as_deref(),
    }
}

fn read_paper(paper: &Paper) -> (AmountReading, CurrencyChoice) {
    let choice = resolve_currency(&paper.text, choices(paper));
    let context = ReadContext {
        currency: None,
        choices: choices(paper),
    };
    let reading = read_total(&paper.text, doc_kind(&paper.kind), &context);
    (reading, choice)
}

#[test]
fn fixture_set_has_enough_invented_papers() {
    let dev = papers(DEV_JSON);
    let heldout = papers(HELDOUT_JSON);
    let all: Vec<&Paper> = dev.iter().chain(heldout.iter()).collect();
    assert!(
        all.len() >= 100,
        "need at least 100 papers, got {}",
        all.len()
    );
    assert!(
        heldout.len() * 3 >= all.len(),
        "held-out set should be about a third: {} of {}",
        heldout.len(),
        all.len()
    );
    let ph = all.iter().filter(|paper| paper.country == "PH").count();
    assert!(ph >= 35, "need at least 35 Philippine papers, got {ph}");
    let countries: HashSet<&str> = all.iter().map(|paper| paper.country.as_str()).collect();
    assert!(
        countries.len() >= 11,
        "need Philippines plus at least ten countries, got {countries:?}"
    );
    let kinds: HashSet<&str> = all.iter().map(|paper| paper.kind.as_str()).collect();
    for kind in [
        "receipt",
        "bill",
        "invoice",
        "payment_screenshot",
        "payslip",
        "refund",
        "quotation",
        "other",
    ] {
        assert!(kinds.contains(kind), "missing paper kind {kind}");
    }
    let ids: HashSet<&str> = all.iter().map(|paper| paper.id.as_str()).collect();
    assert_eq!(ids.len(), all.len(), "fixture ids should be unique");
    for paper in &all {
        assert!(
            !paper.expected.why.trim().is_empty(),
            "{} must have a written reason",
            paper.id
        );
    }
    assert_eq!(dev.len() + heldout.len(), all.len());
}

#[test]
fn dev_papers_match_written_answers() {
    let dev = papers(DEV_JSON);
    let mut failures = Vec::new();
    for paper in &dev {
        let (reading, choice) = read_paper(paper);
        let expected_direction = direction(&paper.expected.direction);
        let mut problems = Vec::new();
        if reading.total_minor != paper.expected.amount_minor {
            problems.push(format!(
                "amount got {:?} want {:?}",
                reading.total_minor, paper.expected.amount_minor
            ));
        }
        if reading.currency != paper.expected.currency {
            problems.push(format!(
                "currency got {:?} want {:?}",
                reading.currency, paper.expected.currency
            ));
        }
        if reading.money_direction != Some(expected_direction) {
            problems.push(format!(
                "direction got {:?} want {:?}",
                reading.money_direction, expected_direction
            ));
        }
        if reading.amount_needs_check != paper.expected.needs_check {
            problems.push(format!(
                "needs_check got {} want {}",
                reading.amount_needs_check, paper.expected.needs_check
            ));
        }
        if reading.currency_is_guess != paper.expected.currency_is_guess {
            problems.push(format!(
                "currency_is_guess got {} want {}",
                reading.currency_is_guess, paper.expected.currency_is_guess
            ));
        }
        if reading.reason.trim().is_empty() || reading.reason.contains(char::is_whitespace) {
            problems.push(format!(
                "reason should be a short code, got {:?}",
                reading.reason
            ));
        }
        if choice.currency != paper.expected.currency {
            problems.push(format!(
                "resolved currency got {:?} want {:?}",
                choice.currency, paper.expected.currency
            ));
        }
        if choice.is_guess != paper.expected.currency_is_guess {
            problems.push(format!(
                "resolved guess got {} want {}",
                choice.is_guess, paper.expected.currency_is_guess
            ));
        }
        if !problems.is_empty() {
            failures.push(format!(
                "{} ({}): {} — expected: {}",
                paper.id,
                paper.country,
                problems.join("; "),
                paper.expected.why
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} dev papers differed:\n{}",
        failures.len(),
        dev.len(),
        failures.join("\n")
    );
}

#[test]
fn dev2_fixture_is_complete() {
    let dev2 = papers(DEV2_JSON);
    assert_eq!(dev2.len(), 120, "dev2 should contain 120 invented papers");
    let ids: HashSet<&str> = dev2.iter().map(|paper| paper.id.as_str()).collect();
    assert_eq!(ids.len(), dev2.len(), "dev2 ids should be unique");
    let ph = dev2.iter().filter(|paper| paper.country == "PH").count();
    assert!(
        ph >= 40,
        "dev2 should cover the Philippines first, got {ph}"
    );
    let countries: HashSet<&str> = dev2.iter().map(|paper| paper.country.as_str()).collect();
    assert!(
        countries.len() >= 20,
        "dev2 should span many countries, got {}",
        countries.len()
    );
    let kinds: HashSet<&str> = dev2.iter().map(|paper| paper.kind.as_str()).collect();
    for kind in [
        "receipt",
        "bill",
        "invoice",
        "payment_screenshot",
        "payslip",
        "refund",
        "quotation",
        "other",
    ] {
        assert!(kinds.contains(kind), "dev2 missing paper kind {kind}");
    }
    for paper in &dev2 {
        assert!(
            !paper.expected.why.trim().is_empty(),
            "{} needs a why",
            paper.id
        );
        assert!(!paper.text.trim().is_empty(), "{} needs text", paper.id);
        assert!(
            !paper.expected.why.chars().any(|c| c.is_ascii_digit())
                || paper.expected.why.len() > 10,
            "{} should have a written reason",
            paper.id
        );
    }
}

#[test]
fn dev2_papers_match_written_answers() {
    let dev2 = papers(DEV2_JSON);
    let mut failures = Vec::new();
    for paper in &dev2 {
        let (reading, choice) = read_paper(paper);
        let expected_direction = direction(&paper.expected.direction);
        let mut problems = Vec::new();
        if reading.total_minor != paper.expected.amount_minor {
            problems.push(format!(
                "amount got {:?} want {:?}",
                reading.total_minor, paper.expected.amount_minor
            ));
        }
        if reading.currency != paper.expected.currency {
            problems.push(format!(
                "currency got {:?} want {:?}",
                reading.currency, paper.expected.currency
            ));
        }
        if reading.money_direction != Some(expected_direction) {
            problems.push(format!(
                "direction got {:?} want {:?}",
                reading.money_direction, expected_direction
            ));
        }
        if reading.amount_needs_check != paper.expected.needs_check {
            problems.push(format!(
                "needs_check got {} want {}",
                reading.amount_needs_check, paper.expected.needs_check
            ));
        }
        if reading.currency_is_guess != paper.expected.currency_is_guess {
            problems.push(format!(
                "currency_is_guess got {} want {}",
                reading.currency_is_guess, paper.expected.currency_is_guess
            ));
        }
        if reading.reason.trim().is_empty() || reading.reason.contains(char::is_whitespace) {
            problems.push(format!(
                "reason should be a short code, got {:?}",
                reading.reason
            ));
        }
        if choice.currency != paper.expected.currency {
            problems.push(format!(
                "resolved currency got {:?} want {:?}",
                choice.currency, paper.expected.currency
            ));
        }
        if choice.is_guess != paper.expected.currency_is_guess {
            problems.push(format!(
                "resolved guess got {} want {}",
                choice.is_guess, paper.expected.currency_is_guess
            ));
        }
        if !problems.is_empty() {
            failures.push(format!(
                "{} ({}): {} — expected: {}",
                paper.id,
                paper.country,
                problems.join("; "),
                paper.expected.why
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} dev2 papers differed:\n{}",
        failures.len(),
        dev2.len(),
        failures.join("\n")
    );
}

#[test]
fn two_totals_fixture_is_complete() {
    let two = papers(TWO_TOTALS_JSON);
    let ids: HashSet<&str> = two.iter().map(|paper| paper.id.as_str()).collect();
    assert_eq!(ids.len(), two.len(), "two totals ids should be unique");
    let early = two
        .iter()
        .filter(|paper| paper.id.starts_with("q73-early-"))
        .count();
    let tip = two
        .iter()
        .filter(|paper| paper.id.starts_with("q73-tip-"))
        .count();
    let traps = two
        .iter()
        .filter(|paper| paper.id.starts_with("q73-trap-"))
        .count();
    assert!(
        early >= 12,
        "need at least 12 early/late papers, got {early}"
    );
    assert!(
        tip >= 12,
        "need at least 12 tip/grand total papers, got {tip}"
    );
    assert!(traps >= 8, "need at least 8 trap papers, got {traps}");
    let q77 = two
        .iter()
        .filter(|paper| paper.id.starts_with("q77-"))
        .count();
    assert!(
        q77 >= 15,
        "need at least 15 q77 time/year/tax papers, got {q77}"
    );
    let countries: HashSet<&str> = two.iter().map(|paper| paper.country.as_str()).collect();
    assert!(
        countries.len() >= 6,
        "need at least 6 countries, got {countries:?}"
    );
    assert!(
        two.iter().any(|paper| paper.text.contains("2,145.60")),
        "need a comma-group dot-decimal number style"
    );
    assert!(
        two.iter().any(|paper| paper.text.contains("1.234,50")),
        "need a dot-group comma-decimal number style"
    );
    for paper in &two {
        assert!(!paper.text.trim().is_empty(), "{} needs text", paper.id);
        assert!(
            !paper.expected.why.trim().is_empty(),
            "{} needs a why",
            paper.id
        );
        assert!(
            !paper.text.contains("http://") && !paper.text.contains("https://"),
            "{} should be an invented local paper",
            paper.id
        );
        if paper.id.starts_with("q73-early-") || paper.id.starts_with("q73-tip-") {
            assert!(
                paper.expected.amount_minor.is_some(),
                "{} should have a written amount",
                paper.id
            );
            assert!(!paper.expected.needs_check, "{} is sure", paper.id);
        }
    }
}

#[test]
fn two_totals_papers_match_written_answers() {
    let two = papers(TWO_TOTALS_JSON);
    let mut failures = Vec::new();
    for paper in &two {
        let (reading, choice) = read_paper(paper);
        let expected_direction = direction(&paper.expected.direction);
        let mut problems = Vec::new();
        if reading.total_minor != paper.expected.amount_minor {
            problems.push(format!(
                "amount got {:?} want {:?}",
                reading.total_minor, paper.expected.amount_minor
            ));
        }
        if reading.currency != paper.expected.currency {
            problems.push(format!(
                "currency got {:?} want {:?}",
                reading.currency, paper.expected.currency
            ));
        }
        if reading.money_direction != Some(expected_direction) {
            problems.push(format!(
                "direction got {:?} want {:?}",
                reading.money_direction, expected_direction
            ));
        }
        if reading.amount_needs_check != paper.expected.needs_check {
            problems.push(format!(
                "needs_check got {} want {}",
                reading.amount_needs_check, paper.expected.needs_check
            ));
        }
        if reading.currency_is_guess != paper.expected.currency_is_guess {
            problems.push(format!(
                "currency_is_guess got {} want {}",
                reading.currency_is_guess, paper.expected.currency_is_guess
            ));
        }
        if reading.reason.trim().is_empty() || reading.reason.contains(char::is_whitespace) {
            problems.push(format!(
                "reason should be a short code, got {:?}",
                reading.reason
            ));
        }
        if choice.currency != paper.expected.currency {
            problems.push(format!(
                "resolved currency got {:?} want {:?}",
                choice.currency, paper.expected.currency
            ));
        }
        if choice.is_guess != paper.expected.currency_is_guess {
            problems.push(format!(
                "resolved guess got {} want {}",
                choice.is_guess, paper.expected.currency_is_guess
            ));
        }
        if !problems.is_empty() {
            failures.push(format!(
                "{} ({}): {} — expected: {}",
                paper.id,
                paper.country,
                problems.join("; "),
                paper.expected.why
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} two-totals papers differed:\n{}",
        failures.len(),
        two.len(),
        failures.join("\n")
    );
}

#[derive(Debug, Default, Clone, Copy)]
struct Scores {
    right: usize,
    asked: usize,
    empty: usize,
    wrong_confident: usize,
}

impl Scores {
    fn record(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Right => self.right += 1,
            Outcome::Asked => self.asked += 1,
            Outcome::Empty => self.empty += 1,
            Outcome::WrongConfident => self.wrong_confident += 1,
        }
    }
    fn total(&self) -> usize {
        self.right + self.asked + self.empty + self.wrong_confident
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Right,
    Asked,
    Empty,
    WrongConfident,
}

fn score_amount(
    actual_minor: Option<i64>,
    actual_check: bool,
    expected_minor: Option<i64>,
    expected_check: bool,
) -> Outcome {
    let values_match = actual_minor == expected_minor;
    if values_match && actual_check == expected_check {
        return Outcome::Right;
    }
    if values_match {
        return if actual_check {
            Outcome::Asked
        } else {
            Outcome::WrongConfident
        };
    }
    if actual_minor.is_some() {
        if actual_check {
            Outcome::Asked
        } else {
            Outcome::WrongConfident
        }
    } else if actual_check {
        Outcome::Asked
    } else {
        Outcome::Empty
    }
}

fn score_currency(
    actual: Option<&str>,
    actual_guess: bool,
    actual_check: bool,
    expected: Option<&str>,
    expected_guess: bool,
) -> Outcome {
    if actual == expected && actual_guess == expected_guess {
        return Outcome::Right;
    }
    if actual == expected {
        return if actual_guess {
            Outcome::Asked
        } else {
            Outcome::WrongConfident
        };
    }
    match actual {
        Some(_) => {
            if actual_guess || actual_check {
                Outcome::Asked
            } else {
                Outcome::WrongConfident
            }
        }
        None => {
            if actual_check {
                Outcome::Asked
            } else {
                Outcome::Empty
            }
        }
    }
}

#[test]
fn dev_scores_are_reported_as_totals() {
    let dev = papers(DEV_JSON);
    let mut amount_scores = Scores::default();
    let mut currency_scores = Scores::default();
    let mut direction_matches = 0usize;
    for paper in &dev {
        let (reading, choice) = read_paper(paper);
        amount_scores.record(score_amount(
            reading.total_minor,
            reading.amount_needs_check,
            paper.expected.amount_minor,
            paper.expected.needs_check,
        ));
        currency_scores.record(score_currency(
            reading.currency.as_deref(),
            reading.currency_is_guess,
            choice.needs_check,
            paper.expected.currency.as_deref(),
            paper.expected.currency_is_guess,
        ));
        if reading.money_direction == Some(direction(&paper.expected.direction)) {
            direction_matches += 1;
        }
    }
    println!(
        "DEV amount: right={} asked={} empty={} wrong_confident={}",
        amount_scores.right,
        amount_scores.asked,
        amount_scores.empty,
        amount_scores.wrong_confident
    );
    println!(
        "DEV currency: right={} asked={} empty={} wrong_confident={}",
        currency_scores.right,
        currency_scores.asked,
        currency_scores.empty,
        currency_scores.wrong_confident
    );
    println!("DEV direction matched {}/{}", direction_matches, dev.len());
    assert_eq!(amount_scores.total(), dev.len());
    assert_eq!(currency_scores.total(), dev.len());
}

#[derive(Debug, Default, Clone, Copy)]
struct FiveWay {
    right_sure: usize,
    right_marked: usize,
    empty: usize,
    wrong_marked: usize,
    wrong_sure: usize,
}

impl FiveWay {
    fn record_amount(
        &mut self,
        actual: Option<i64>,
        actual_check: bool,
        expected: Option<i64>,
        expected_check: bool,
    ) {
        let Some(value) = actual else {
            self.empty += 1;
            return;
        };
        if Some(value) == expected {
            if !actual_check && !expected_check {
                self.right_sure += 1;
            } else if actual_check {
                self.right_marked += 1;
            } else {
                self.wrong_sure += 1;
            }
        } else if actual_check {
            self.wrong_marked += 1;
        } else {
            self.wrong_sure += 1;
        }
    }
    fn record_currency(
        &mut self,
        actual: Option<&str>,
        actual_guess: bool,
        actual_check: bool,
        expected: Option<&str>,
    ) {
        if actual == expected {
            if actual_guess || actual_check {
                self.right_marked += 1;
            } else {
                self.right_sure += 1;
            }
        } else if actual.is_none() {
            self.empty += 1;
        } else if actual_guess || actual_check {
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
            "right_sure={} right_marked={} empty={} wrong_marked={} wrong_sure={}",
            self.right_sure, self.right_marked, self.empty, self.wrong_marked, self.wrong_sure
        )
    }
}

#[test]
fn tuning_fixtures_report_five_way_certainty_totals() {
    for (name, json) in [
        ("DEV", DEV_JSON),
        ("DEV2", DEV2_JSON),
        ("MONEY_EXAM", MONEY_EXAM_JSON),
    ] {
        let fixture = papers(json);
        let mut amounts = FiveWay::default();
        let mut currencies = FiveWay::default();
        let mut direction_right = 0usize;
        let mut direction_wrong = 0usize;
        let mut direction_empty = 0usize;
        for paper in &fixture {
            let (reading, choice) = read_paper(paper);
            amounts.record_amount(
                reading.total_minor,
                reading.amount_needs_check,
                paper.expected.amount_minor,
                paper.expected.needs_check,
            );
            currencies.record_currency(
                reading.currency.as_deref(),
                reading.currency_is_guess,
                choice.needs_check,
                paper.expected.currency.as_deref(),
            );
            match reading.money_direction {
                Some(dir) if dir == direction(&paper.expected.direction) => direction_right += 1,
                Some(_) => direction_wrong += 1,
                None => direction_empty += 1,
            }
        }
        assert_eq!(amounts.total(), fixture.len());
        assert_eq!(currencies.total(), fixture.len());
        println!("{name} amount 5-way: {}", amounts.line());
        println!("{name} currency 5-way: {}", currencies.line());
        println!(
            "{name} direction: right={} wrong={} empty={}",
            direction_right, direction_wrong, direction_empty
        );
    }
}

#[test]
fn heldout_scores_are_reported_only_as_totals() {
    // This test never prints per-paper held-out details and does not assert a
    // target score, so the held-out set cannot be used to tune the rules.
    let heldout = papers(HELDOUT_JSON);
    let mut amount_scores = Scores::default();
    let mut currency_scores = Scores::default();
    let mut direction_matches = 0usize;
    for paper in &heldout {
        let (reading, choice) = read_paper(paper);
        amount_scores.record(score_amount(
            reading.total_minor,
            reading.amount_needs_check,
            paper.expected.amount_minor,
            paper.expected.needs_check,
        ));
        currency_scores.record(score_currency(
            reading.currency.as_deref(),
            reading.currency_is_guess,
            choice.needs_check,
            paper.expected.currency.as_deref(),
            paper.expected.currency_is_guess,
        ));
        if reading.money_direction == Some(direction(&paper.expected.direction)) {
            direction_matches += 1;
        }
    }
    assert_eq!(amount_scores.total(), heldout.len());
    assert_eq!(currency_scores.total(), heldout.len());
    println!(
        "HELDOUT amount: right={} asked={} empty={} wrong_confident={}",
        amount_scores.right,
        amount_scores.asked,
        amount_scores.empty,
        amount_scores.wrong_confident
    );
    println!(
        "HELDOUT currency: right={} asked={} empty={} wrong_confident={}",
        currency_scores.right,
        currency_scores.asked,
        currency_scores.empty,
        currency_scores.wrong_confident
    );
    println!(
        "HELDOUT direction matched {}/{}",
        direction_matches,
        heldout.len()
    );
}

#[test]
fn iso_table_covers_common_and_exotic_currencies() {
    for (code, places) in [
        ("PHP", 2),
        ("USD", 2),
        ("EUR", 2),
        ("SGD", 2),
        ("INR", 2),
        ("GBP", 2),
        ("CAD", 2),
        ("AUD", 2),
        ("CHF", 2),
        ("MXN", 2),
        ("AED", 2),
        ("SAR", 2),
        ("THB", 2),
        ("JPY", 0),
        ("KRW", 0),
        ("VND", 0),
        ("XOF", 0),
        ("KWD", 3),
        ("BHD", 3),
        ("JOD", 3),
        ("OMR", 3),
        ("TND", 3),
        ("CLF", 4),
        ("UYW", 4),
    ] {
        assert_eq!(
            decimal_places(code),
            Some(places),
            "wrong places for {code}"
        );
        assert_eq!(
            decimal_places(&code.to_lowercase()),
            Some(places),
            "codes should be case-insensitive"
        );
    }
    assert_eq!(decimal_places("ZZZ"), None);
    assert_eq!(decimal_places(""), None);
    // A sample of the rest of the active ISO 4217 list, not just the headline few.
    for code in [
        "AFN", "ALL", "AMD", "ANG", "AOA", "ARS", "AWG", "AZN", "BAM", "BBD", "BDT", "BGN", "BIF",
        "BMD", "BND", "BOB", "BRL", "BSD", "BTN", "BWP", "BYN", "BZD", "CDF", "CNY", "COP", "CRC",
        "CUP", "CVE", "CZK", "DJF", "DKK", "DOP", "DZD", "EGP", "ETB", "FJD", "FKP", "GEL", "GHS",
        "GIP", "GMD", "GNF", "GTQ", "GYD", "HKD", "HNL", "HTG", "HUF", "IDR", "ILS", "IQD", "IRR",
        "ISK", "JMD", "KES", "KGS", "KHR", "KMF", "KPW", "KYD", "KZT", "LAK", "LBP", "LKR", "LRD",
        "LSL", "LYD", "MAD", "MDL", "MGA", "MKD", "MMK", "MNT", "MOP", "MRU", "MUR", "MVR", "MWK",
        "MYR", "MZN", "NAD", "NGN", "NIO", "NOK", "NPR", "NZD", "PAB", "PEN", "PGK", "PKR", "PLN",
        "PYG", "QAR", "RON", "RSD", "RUB", "RWF", "SBD", "SCR", "SDG", "SEK", "SHP", "SLE", "SOS",
        "SRD", "SSP", "STN", "SVC", "SYP", "SZL", "TJS", "TMT", "TOP", "TRY", "TTD", "TWD", "TZS",
        "UAH", "UGX", "UYU", "UZS", "VES", "VUV", "WST", "XAF", "XCD", "XPF", "YER", "ZAR", "ZMW",
    ] {
        assert!(
            decimal_places(code).is_some(),
            "missing active currency {code}"
        );
    }
}

#[test]
fn parse_minor_reads_grouping_and_decimal_styles() {
    let cases = [
        ("1,234.50", "PHP", 123450, false),
        ("1.234,50", "PHP", 123450, false),
        ("1,234.50", "USD", 123450, false),
        ("1.234,50", "EUR", 123450, false),
        ("1 234.50", "PHP", 123450, false),
        ("1\u{00a0}234.50", "PHP", 123450, false),
        ("1'234.50", "CHF", 123450, false),
        ("1\u{2019}234.50", "CHF", 123450, false),
        ("1,23,456.78", "INR", 12345678, false),
        ("12,34,567.89", "INR", 123456789, false),
        ("1,234", "JPY", 1234, false),
        ("1.234", "KWD", 1234, false),
        ("12.345", "KWD", 12345, false),
        ("1,234.567", "BHD", 1234567, false),
        ("590.5", "USD", 59050, true),
        ("590.50", "USD", 59050, false),
        ("0.5", "EUR", 50, true),
        ("0", "JPY", 0, false),
        ("42", "JPY", 42, false),
        ("42", "KWD", 42000, false),
        ("12.5", "KWD", 12500, true),
        ("1.2", "CLF", 12000, true),
        ("1,2O5.5O", "PHP", 120550, false),
        ("l,250.00", "PHP", 125000, false),
        ("-1,234.50", "PHP", -123450, false),
        ("(1,234.50)", "USD", -123450, false),
    ];
    for (text, currency, minor, check) in cases {
        let got = parse_minor(text, currency)
            .unwrap_or_else(|err| panic!("parse_minor({text:?}, {currency:?}) failed: {err:?}"));
        assert_eq!(
            got,
            ParsedAmount {
                minor_units: minor,
                needs_check: check
            },
            "case {text:?} {currency}"
        );
    }
}

#[test]
fn parse_minor_rejects_ambiguity_overflow_and_junk() {
    assert_eq!(
        parse_minor("1.234", "PHP"),
        Err(AmountError::AmbiguousSeparator)
    );
    assert_eq!(
        parse_minor("1,234", "PHP"),
        Err(AmountError::AmbiguousSeparator)
    );
    assert_eq!(
        parse_minor("1.234", "EUR"),
        Err(AmountError::AmbiguousSeparator)
    );
    assert_eq!(
        parse_minor("1,234", "KWD"),
        Err(AmountError::AmbiguousSeparator)
    );
    assert_eq!(parse_minor("", "PHP"), Err(AmountError::Empty));
    assert_eq!(parse_minor("   ", "PHP"), Err(AmountError::Empty));
    assert_eq!(parse_minor("abc", "PHP"), Err(AmountError::Invalid));
    assert_eq!(parse_minor("12.34.56", "PHP"), Err(AmountError::Invalid));
    assert_eq!(parse_minor("1,234,56", "PHP"), Err(AmountError::Invalid));
    assert_eq!(
        parse_minor("1,234.50", "ZZZ"),
        Err(AmountError::UnknownCurrency)
    );
    assert_eq!(parse_minor("12.34", "JPY"), Err(AmountError::Invalid));
    let huge = "9".repeat(100);
    assert_eq!(parse_minor(&huge, "USD"), Err(AmountError::Overflow));
    let huge_decimal = format!("{}.99", "9".repeat(30));
    assert_eq!(
        parse_minor(&huge_decimal, "USD"),
        Err(AmountError::Overflow)
    );
    let negative_overflow = format!("-{}", "9".repeat(100));
    assert_eq!(
        parse_minor(&negative_overflow, "USD"),
        Err(AmountError::Overflow)
    );
}

#[test]
fn resolve_currency_prefers_code_and_clear_symbols() {
    let none = CurrencyChoices::default();
    for (text, want) in [
        ("Invoice Total PHP 1,200.00", "PHP"),
        ("TOTAL USD 12.00", "USD"),
        ("Total EUR 4.500,00", "EUR"),
        ("TOTAL KWD 12.345", "KWD"),
        ("TOTAL ₱185.00", "PHP"),
        ("TOTAL €12,50", "EUR"),
        ("TOTAL ₹1,23,456.78", "INR"),
        ("TOTAL ฿250.00", "THB"),
        ("TOTAL S$1,250.00", "SGD"),
        ("TOTAL HK$88.00", "HKD"),
        ("TOTAL US$25.00", "USD"),
        ("Quezon City, Philippines\nTOTAL P 899.50", "PHP"),
        ("TOTAL P 100.00", "PHP"), // no Philippine clue: should not decide; see below override
    ] {
        let got = resolve_currency(text, none);
        if text == "TOTAL P 100.00" {
            assert_eq!(got.currency, None, "bare P needs a Philippine clue");
            continue;
        }
        assert_eq!(got.currency.as_deref(), Some(want), "text {text:?}");
        assert!(!got.is_guess, "clear clue should not be a guess: {text:?}");
    }
    let yen_jp = resolve_currency("Tokyo, Japan\nTOTAL ¥1,280", none);
    assert_eq!(yen_jp.currency.as_deref(), Some("JPY"));
    let yen_cn = resolve_currency("Shanghai, China\nTOTAL ¥1,280", none);
    assert_eq!(yen_cn.currency.as_deref(), Some("CNY"));
    let yen_unknown = resolve_currency("TOTAL ¥1,280", none);
    assert_eq!(yen_unknown.currency, None);
    assert!(yen_unknown.needs_check);
    let pound_uk = resolve_currency("Leeds, United Kingdom\nTOTAL £12.40", none);
    assert_eq!(pound_uk.currency.as_deref(), Some("GBP"));
    let pound_eg = resolve_currency("Cairo, Egypt\nTOTAL £320.00", none);
    assert_eq!(pound_eg.currency.as_deref(), Some("EGP"));
    let pound_unknown = resolve_currency("TOTAL £12.40", none);
    assert_eq!(pound_unknown.currency, None);
    assert!(pound_unknown.needs_check);
    let won_kr = resolve_currency("Seoul, South Korea\nTOTAL ₩15,000", none);
    assert_eq!(won_kr.currency.as_deref(), Some("KRW"));
    let won_unknown = resolve_currency("TOTAL ₩15,000", none);
    assert_eq!(won_unknown.currency, None);
    assert!(won_unknown.needs_check);
}

#[test]
fn resolve_currency_handles_dollar_clues_and_guesses() {
    let none = CurrencyChoices::default();
    for (text, want) in [
        ("Portland, OR 97201\nSales Tax\nTOTAL $8.75", "USD"),
        ("Toronto, ON\nHST included\nTOTAL $14.99", "CAD"),
        ("Sydney NSW\nABN 00 000 000 000\nTOTAL $23.50", "AUD"),
        ("Auckland, New Zealand\nGST included\nTOTAL $32.00", "NZD"),
        ("Singapore\nGST Reg No: M00000000X\nTOTAL $18.50", "SGD"),
        (
            "Ciudad de Mexico\nRFC: XAXX000000000\nIVA incluido\nTOTAL $450.00",
            "MXN",
        ),
        ("Hong Kong\nTOTAL $88.00", "HKD"),
    ] {
        let got = resolve_currency(text, none);
        assert_eq!(got.currency.as_deref(), Some(want), "text {text:?}");
        assert!(!got.is_guess, "clue resolution is not a guess: {text:?}");
    }
    let shop = resolve_currency(
        "CORNER SHOP\nTOTAL $18.00",
        CurrencyChoices {
            shop_currency: Some("SGD"),
            usual_currency: Some("USD"),
        },
    );
    assert_eq!(shop.currency.as_deref(), Some("SGD"));
    assert!(
        !shop.is_guess,
        "a remembered shop answer settles without a guess mark"
    );
    let usual = resolve_currency(
        "CORNER SHOP\nTOTAL $18.00",
        CurrencyChoices {
            shop_currency: None,
            usual_currency: Some("AUD"),
        },
    );
    assert_eq!(usual.currency.as_deref(), Some("AUD"));
    assert!(usual.is_guess);
    let unknown = resolve_currency("CORNER SHOP\nTOTAL $18.00", none);
    assert_eq!(unknown.currency, None);
    assert!(unknown.needs_check);
    let no_symbol = resolve_currency(
        "CORNER SHOP\nTOTAL 18.00",
        CurrencyChoices {
            shop_currency: None,
            usual_currency: Some("USD"),
        },
    );
    assert_eq!(no_symbol.currency.as_deref(), Some("USD"));
    assert!(no_symbol.is_guess);
    let country_without_symbol =
        resolve_currency("Singapore\nGST Reg No: M00000000X\nTOTAL 18.00", none);
    assert_eq!(country_without_symbol.currency.as_deref(), Some("SGD"));
    assert!(country_without_symbol.is_guess);
}

#[test]
fn shared_sign_alone_returns_amount_in_hundredths_and_asks_currency() {
    let ctx = ReadContext::default();
    for (signed, plain) in [
        ("TOTAL $12.50", "TOTAL 12.50"),
        ("TOTAL £86.75", "TOTAL 86.75"),
        ("TOTAL ¥ 980", "TOTAL 980"),
        ("TOTAL ₩39,900.00", "TOTAL 39,900.00"),
        ("TOTAL Rs. 480", "TOTAL 480"),
        ("TOTAL ₨ 480", "TOTAL 480"),
    ] {
        let signed_text = format!("SAMPLE SHOP\n{signed}");
        let plain_text = format!("SAMPLE SHOP\n{plain}");
        let got = read_total(&signed_text, DocumentKind::Receipt, &ctx);
        let unsigned = read_total(&plain_text, DocumentKind::Receipt, &ctx);
        assert_eq!(got.total_minor, unsigned.total_minor, "amount for {signed}");
        assert!(
            got.total_minor.is_some(),
            "amount should be read for {signed}"
        );
        assert_eq!(got.currency, None, "sign alone never guesses for {signed}");
        assert_eq!(
            got.amount_needs_check, unsigned.amount_needs_check,
            "check {signed}"
        );
        assert_eq!(
            got.money_direction, unsigned.money_direction,
            "direction {signed}"
        );
        assert_eq!(got.reason, unsigned.reason, "reason {signed}");
    }
    let dollars = read_total("SAMPLE SHOP\nTOTAL $12.50", DocumentKind::Receipt, &ctx);
    assert_eq!(dollars.total_minor, Some(1250));
    let yen = read_total("SAMPLE SHOP\nTOTAL ¥ 980", DocumentKind::Receipt, &ctx);
    assert_eq!(yen.total_minor, Some(98000));
    let won = read_total("SAMPLE SHOP\nTOTAL ₩39,900.00", DocumentKind::Receipt, &ctx);
    assert_eq!(won.total_minor, Some(3990000));
}

#[test]
fn two_shared_signs_or_an_instalment_contract_still_stays_empty() {
    let ctx = ReadContext::default();
    let two_signs = read_total(
        "SAMPLE SHOP\nTOTAL $12.50\nTOTAL £86.75",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(two_signs.total_minor, None);
    assert_eq!(two_signs.currency, None);
    assert!(two_signs.amount_needs_check);
    assert_eq!(two_signs.reason, "currency_unknown");

    let plan = read_total(
        "SAMPLE SHOP\nInstalment plan\nContract price $1,200.00\nInstalments 12",
        DocumentKind::Bill,
        &ctx,
    );
    assert_eq!(plan.total_minor, None);
    assert_eq!(plan.currency, None);
    assert!(plan.amount_needs_check);
    assert_eq!(plan.reason, "instalment_contract");

    let no_amount = read_total(
        "SAMPLE SHOP\nTOTAL $\nThank you",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(no_amount.total_minor, None);
    assert_eq!(no_amount.currency, None);
    assert_eq!(no_amount.reason, "no_amount");
}

#[test]
fn unknown_currency_stays_in_hundredths_for_japanese_and_korean_papers() {
    let ctx = ReadContext::default();
    let japanese = read_total(
        "みほん店\nお茶 482\n合計 1,080\n内税 80",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(japanese.total_minor, Some(108000));
    assert_eq!(japanese.currency, None);
    let yen = read_total(
        "文具\nノート ¥1,500\n合計 ¥3,278",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(yen.total_minor, Some(327800));
    assert_eq!(yen.currency, None);
    let korean = read_total(
        "예시마트\n운동화 ₩39,900\n결제금액 ₩39,900",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(korean.total_minor, Some(3990000));
    assert_eq!(korean.currency, None);
    let three_decimals = read_total(
        "SAKURA MART\nTOTAL ¥ 12.345\nCash ¥ 20.000",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(
        three_decimals.total_minor, None,
        "three decimals cannot be kept in hundredths without a currency"
    );
    assert_eq!(three_decimals.currency, None);
    assert!(three_decimals.amount_needs_check);
    let dinars = read_total(
        "KUWAIT SAMPLE SHOP\nTOTAL KWD 12.750\nCash KWD 20.000",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(dinars.total_minor, Some(12750));
    assert_eq!(dinars.currency.as_deref(), Some("KWD"));
    assert!(!dinars.amount_needs_check);
    let too_large = read_total(
        "SAKURA MART\nTOTAL ¥ 999999999999999999999999",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(too_large.total_minor, None);
    assert_eq!(too_large.currency, None);
    assert!(too_large.amount_needs_check);
}

#[test]
fn read_total_returns_internal_reason_codes() {
    let none = ReadContext::default();
    let cases = [
        (
            "KUBO COFFEE\nTOTAL ₱185.00\nCash ₱200.00",
            DocumentKind::Receipt,
            Some(18500),
            Some("PHP"),
            Some(MoneyDirection::Out),
            false,
            "total_label",
        ),
        (
            "ILAW ELECTRIC\nTotal Amount Due ₱2,800.00\nMinimum Due ₱500.00",
            DocumentKind::Bill,
            Some(280000),
            Some("PHP"),
            Some(MoneyDirection::Out),
            false,
            "amount_due",
        ),
        (
            "MALAYA TRADING\nAmount Paid ₱1,875.25",
            DocumentKind::Receipt,
            Some(187525),
            Some("PHP"),
            Some(MoneyDirection::Out),
            false,
            "amount_paid",
        ),
        (
            "HARBORLINE BANK\nStatement Balance ₱3,400.00\nMinimum Payment Due ₱340.00",
            DocumentKind::Bill,
            Some(340000),
            Some("PHP"),
            Some(MoneyDirection::Out),
            false,
            "statement_balance",
        ),
        (
            "MALAYA TRADING\nGross Pay ₱32,000.00\nTotal Deductions ₱3,549.25\nNet Pay ₱28,450.75",
            DocumentKind::Payslip,
            Some(2845075),
            Some("PHP"),
            Some(MoneyDirection::In),
            false,
            "net_pay",
        ),
        (
            "SAMPAGUITA CORNER STORE\nCREDIT NOTE\nAmount ₱500.00",
            DocumentKind::Receipt,
            None,
            Some("PHP"),
            Some(MoneyDirection::In),
            true,
            "credit_note",
        ),
        (
            "SAMPAGUITA CORNER STORE\nTOTAL ₱-250.00",
            DocumentKind::Receipt,
            None,
            Some("PHP"),
            Some(MoneyDirection::In),
            true,
            "negative_amount",
        ),
        (
            "SAMPAGUITA CORNER STORE\nTOTAL 1.234\n₱",
            DocumentKind::Receipt,
            None,
            Some("PHP"),
            Some(MoneyDirection::Out),
            true,
            "ambiguous_separator",
        ),
        (
            "SAMPAGUITA CORNER STORE\nTOTAL ¥ 980",
            DocumentKind::Receipt,
            Some(98000),
            None,
            Some(MoneyDirection::Out),
            false,
            "total_label",
        ),
        (
            "WARRANTY CARD\nProduct: Lamp\nValid for 12 months",
            DocumentKind::Other,
            None,
            None,
            Some(MoneyDirection::NotPayment),
            false,
            "no_amount",
        ),
        (
            "MALAYA TRADING\nQUOTATION - NOT AN INVOICE\nTotal Quote ₱5,000.00",
            DocumentKind::Quotation,
            None,
            Some("PHP"),
            Some(MoneyDirection::NotPayment),
            false,
            "not_payment",
        ),
        (
            "GCash\nPayment request ₱400.00\nNot yet paid",
            DocumentKind::PaymentScreenshot,
            None,
            Some("PHP"),
            Some(MoneyDirection::NotPayment),
            true,
            "not_payment_pending",
        ),
    ];
    for (text, kind, amount, currency, dir, check, reason) in cases {
        let got = read_total(text, kind, &none);
        assert_eq!(got.total_minor, amount, "amount for {text:?}");
        assert_eq!(got.currency.as_deref(), currency, "currency for {text:?}");
        assert_eq!(got.money_direction, dir, "direction for {text:?}");
        assert_eq!(got.amount_needs_check, check, "check for {text:?}");
        assert_eq!(got.reason, reason, "reason for {text:?}");
    }
}

#[test]
fn read_total_marks_equally_good_candidates_and_never_invents() {
    let ctx = ReadContext {
        currency: None,
        choices: CurrencyChoices {
            shop_currency: None,
            usual_currency: Some("PHP"),
        },
    };
    let tied = read_total(
        "SAMPAGUITA CORNER STORE\nTOTAL ₱500.00\nTOTAL ₱700.00",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(tied.total_minor, None);
    assert!(tied.amount_needs_check);
    assert_eq!(tied.reason, "ambiguous_candidates");

    let serials = read_total(
        "WARRANTY CARD\nModel: EF-2026\nSerial: 000000\nDate: 2026-03-14\nPhone: 000-000-0000",
        DocumentKind::Other,
        &ReadContext::default(),
    );
    assert_eq!(serials.total_minor, None);
    assert_eq!(serials.money_direction, Some(MoneyDirection::NotPayment));

    let zero_noise = read_total(
        "SAMPAGUITA CORNER STORE\nRef No. 000123\nDate: 2026-03-14\nTIME 10:30",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(zero_noise.total_minor, None);
    assert_eq!(zero_noise.reason, "no_amount");
}

#[test]
fn read_total_never_uses_points_minimum_only_or_balance_after_payment() {
    let ctx = ReadContext::default();
    let with_points = read_total(
        "SAMPAGUITA CORNER STORE\nTOTAL ₱500.00\nPoints 250\nRewards 50",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(with_points.total_minor, Some(50000));
    assert_eq!(with_points.reason, "total_label");

    let minimum_only = read_total(
        "HARBORLINE BANK\nMinimum Amount Due ₱500.00\nPayment Due Date: 2026-04-15",
        DocumentKind::Bill,
        &ctx,
    );
    assert_eq!(minimum_only.total_minor, None);
    assert_ne!(minimum_only.reason, "amount_due");

    let balance_after_only = read_total(
        "HARBORLINE BANK\nBalance After Payment ₱0.00\nPrevious Balance ₱500.00\nAvailable Credit ₱10,000.00",
        DocumentKind::Bill,
        &ctx,
    );
    assert_eq!(balance_after_only.total_minor, None);

    let discount_only = read_total(
        "SAMPAGUITA CORNER STORE\nDiscount ₱100.00",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(discount_only.total_minor, None);
}

#[test]
fn read_total_honors_an_explicit_context_currency() {
    let ctx = ReadContext {
        currency: Some("php"),
        choices: CurrencyChoices {
            shop_currency: None,
            usual_currency: Some("USD"),
        },
    };
    let got = read_total("CORNER SHOP\nTOTAL $10.00", DocumentKind::Receipt, &ctx);
    assert_eq!(got.total_minor, Some(1000));
    assert_eq!(got.currency.as_deref(), Some("PHP"));
    assert!(!got.currency_is_guess);
}

#[test]
fn read_total_handles_filipino_mixed_ocr_and_columns() {
    let ctx = ReadContext::default();
    let cases = [
        ("TINDAHAN NI ATE ROSA\nKABUUANG HALAGA ₱650.00\nBayad na ₱650.00", 65000, "PHP", "total_label"),
        ("ALON GROCERY\nQuezon City, Philippines\nSUBTOTAL\nVAT\nTOTAL\n900.00\n108.00\n1,008.00", 100800, "PHP", "total_label"),
        ("SAMPAGUITA CORNER STORE\nManila, Philippines\nTOTAL          CASH\n₱750.00         ₱1,000.00\nCHANGE          ₱250.00", 75000, "PHP", "total_label"),
        ("KUBO COFFEE\nT0TAL ₱1,2O5.50\nCash ₱1,500.00", 120550, "PHP", "total_label"),
        ("ILAW HARDWARE\nQuezon City, Philippines\nTOTAL P l,250.00", 125000, "PHP", "total_label"),
        ("KUBO COFFEE\nTOTAL ₱590.5", 59050, "PHP", "total_label"),
    ];
    for (text, amount, currency, reason) in cases {
        let got = read_total(text, DocumentKind::Receipt, &ctx);
        assert_eq!(got.total_minor, Some(amount), "amount for {text:?}");
        assert_eq!(
            got.currency.as_deref(),
            Some(currency),
            "currency for {text:?}"
        );
        assert_eq!(got.reason, reason, "reason for {text:?}");
    }
    let short = read_total("KUBO COFFEE\nTOTAL ₱590.5", DocumentKind::Receipt, &ctx);
    assert!(short.amount_needs_check);
}

#[test]
fn read_total_keeps_refunds_and_negative_amounts_empty() {
    let none = ReadContext::default();
    for (text, kind, currency, guess) in [
        (
            "KUBO COFFEE\nREFUND RECEIPT\nRefund Amount ₱320.00",
            DocumentKind::Refund,
            "PHP",
            false,
        ),
        (
            "MAPLE CORNER MARKET\nCREDIT MEMO\nRefund Amount $80.00",
            DocumentKind::Refund,
            "USD",
            true,
        ),
        (
            "SAMPAGUITA CORNER STORE\nTOTAL ₱-250.00",
            DocumentKind::Receipt,
            "PHP",
            false,
        ),
    ] {
        let ctx = ReadContext {
            currency: None,
            choices: CurrencyChoices {
                shop_currency: None,
                usual_currency: Some("USD"),
            },
        };
        let got = read_total(text, kind, &ctx);
        assert_eq!(got.total_minor, None, "refund must be empty: {text:?}");
        assert_eq!(
            got.money_direction,
            Some(MoneyDirection::In),
            "direction for {text:?}"
        );
        assert_eq!(
            got.currency.as_deref(),
            Some(currency),
            "currency for {text:?}"
        );
        assert_eq!(got.currency_is_guess, guess, "guess for {text:?}");
        assert!(got.amount_needs_check, "refund must be marked: {text:?}");
        let _ = none;
    }
}

fn lcg_next(state: &mut u64) -> u32 {
    *state = state
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    (*state >> 32) as u32
}

#[test]
fn random_and_hostile_text_never_panics_or_runs_away() {
    let alphabet: Vec<&str> = vec![
        "TOTAL",
        "total",
        "SUB",
        "TAX",
        "VAT",
        "CASH",
        "CHANGE",
        "MINIMUM",
        "DUE",
        "NET",
        "PAY",
        "Kabuuang",
        "Halaga",
        "Sukli",
        "Kaltas",
        "₱",
        "PHP",
        "$",
        "USD",
        "€",
        "EUR",
        "¥",
        "JPY",
        "£",
        "₹",
        "KWD",
        "BHD",
        "1",
        "0",
        "O",
        "l",
        "9",
        "1,234.50",
        "1.234,50",
        "590.5",
        "1.234",
        "1,23,456.78",
        "T0TAL",
        "-",
        "+",
        "(",
        ")",
        ".",
        ",",
        "'",
        " ",
        "\t",
        "\n",
        "\r\n",
        "%",
        "é",
        "ñ",
        "—",
        "😀",
        "\0",
        "\u{FFFD}",
        "99999999999999999999999999",
    ];
    let mut state = 0x1234_5678_9abc_def0u64;
    let currencies = ["PHP", "USD", "EUR", "JPY", "KWD", "BHD", "INR", "ZZZ", ""];
    let kinds = [
        DocumentKind::Receipt,
        DocumentKind::Bill,
        DocumentKind::Invoice,
        DocumentKind::PaymentScreenshot,
        DocumentKind::Payslip,
        DocumentKind::Refund,
        DocumentKind::Quotation,
        DocumentKind::Other,
    ];
    for _ in 0..250 {
        let mut text = String::new();
        let pieces = 20 + (lcg_next(&mut state) % 80) as usize;
        for _ in 0..pieces {
            text.push_str(alphabet[(lcg_next(&mut state) as usize) % alphabet.len()]);
        }
        let currency = currencies[(lcg_next(&mut state) as usize) % currencies.len()];
        let _ = parse_minor(&text, currency);
        let kind = kinds[(lcg_next(&mut state) as usize) % kinds.len()];
        let ctx = ReadContext {
            currency: None,
            choices: CurrencyChoices {
                shop_currency: Some(currency),
                usual_currency: Some("PHP"),
            },
        };
        let _ = read_total(&text, kind, &ctx);
        let _ = resolve_currency(&text, ctx.choices);
    }

    let start = Instant::now();
    let huge_digits = "9".repeat(200_000);
    assert!(matches!(
        parse_minor(&huge_digits, "USD"),
        Err(AmountError::Overflow)
    ));
    let huge_text = format!(
        "{}{}",
        "TOTAL 1,234.50\n".repeat(MAX_TEXT_BYTES / 8),
        "9".repeat(500_000)
    );
    let ctx = ReadContext::default();
    for kind in kinds {
        let _ = read_total(&huge_text, kind, &ctx);
        let _ = resolve_currency(&huge_text, CurrencyChoices::default());
    }
    let separators = "1,".repeat(200_000);
    let _ = parse_minor(&separators, "PHP");
    let _ = read_total(&separators, DocumentKind::Receipt, &ctx);
    let overflow_text = format!("TOTAL ₱{}.99", "9".repeat(10_000));
    let overflow = read_total(&overflow_text, DocumentKind::Receipt, &ctx);
    assert_eq!(overflow.total_minor, None);
    assert!(overflow.amount_needs_check);
    let weird = "TOTAL ₱1.2.3,4,5\n".repeat(20_000);
    let _ = read_total(&weird, DocumentKind::Bill, &ctx);
    let elapsed = start.elapsed();
    // About 1.2 s on a desk Mac and over 5 s on a busy shared one. Growth with
    // longer text has its own test.
    assert!(
        elapsed < Duration::from_secs(15),
        "hostile input took too long: {elapsed:?}"
    );
}

#[test]
fn ordinary_words_that_are_codes_need_currency_placement() {
    let none = CurrencyChoices::default();
    for (text, want, guess) in [
        (
            "SARI STORE Manila\nTRY OUR NEW ENSAYMADA\nHALO HALO 85.00\nAMOUNT DUE 85.00",
            "PHP",
            true,
        ),
        (
            "CUP & SAUCER CAFE\nPortland, OR 97201\nLARGE CUP 4.50\nTOTAL $4.50",
            "USD",
            false,
        ),
        (
            "TOP UP SHOP\nQuezon City\nTOP UP 30.00\nTOTAL 30.00",
            "PHP",
            true,
        ),
        (
            "ALL NIGHT DINER\nAustin, TX 78701\nALL SALES FINAL\nEGGS 6.00\nTOTAL $6.00",
            "USD",
            false,
        ),
    ] {
        let got = resolve_currency(text, none);
        assert_eq!(got.currency.as_deref(), Some(want), "text {text:?}");
        assert_eq!(got.is_guess, guess, "text {text:?}");
    }
    let code_inside_word =
        resolve_currency("SARI STORE\nCebu City\nRICE 25.00\nTOTAL P 25.00", none);
    assert_eq!(code_inside_word.currency.as_deref(), Some("PHP"));
    assert!(!code_inside_word.needs_check);
}

#[test]
fn currency_on_the_total_line_decides() {
    let none = CurrencyChoices::default();
    let hotel = resolve_currency(
        "HOTEL SAMPAGUITA Manila\nRoom USD 100.00\nRate 1 USD = 56.20 PHP\nTOTAL PHP 5,620.00",
        none,
    );
    assert_eq!(hotel.currency.as_deref(), Some("PHP"));
    assert_eq!(hotel.reason, "near_money_code");
    assert!(!hotel.is_guess);
    let item = resolve_currency(
        "IMPORT GOODS\nCebu City\nItem USD 50.00\nTOTAL 2,800.00",
        none,
    );
    assert_eq!(item.currency.as_deref(), Some("PHP"));
    assert_eq!(item.reason, "address_clue");
    assert!(item.is_guess);
}

#[test]
fn currency_reason_codes_name_the_clue() {
    let none = CurrencyChoices::default();
    let code = resolve_currency("TOTAL PHP 100.00", none);
    assert_eq!(code.reason, "near_money_code");
    let symbol = resolve_currency("TOTAL €10,00", none);
    assert_eq!(symbol.reason, "near_money_symbol");
    let country = resolve_currency("Philippines\nTOTAL 100.00", none);
    assert_eq!(country.currency.as_deref(), Some("PHP"));
    assert_eq!(country.reason, "country_clue");
    let address = resolve_currency("Quezon City\nTOTAL 100.00", none);
    assert_eq!(address.currency.as_deref(), Some("PHP"));
    assert_eq!(address.reason, "address_clue");
    let tax = resolve_currency("GSTIN 00AAAAA0000A0Z0\nTOTAL 1,000.00", none);
    assert_eq!(tax.currency.as_deref(), Some("INR"));
    assert_eq!(tax.reason, "tax_clue");

    let usual = resolve_currency(
        "SHOP\nTOTAL 10.00",
        CurrencyChoices {
            shop_currency: None,
            usual_currency: Some("USD"),
        },
    );
    assert_eq!(usual.currency.as_deref(), Some("USD"));
    assert!(usual.is_guess);
    assert_eq!(usual.reason, "usual_guess");
    let settled = resolve_currency(
        "Paris\nTOTAL 12,50",
        CurrencyChoices {
            shop_currency: None,
            usual_currency: Some("USD"),
        },
    );
    assert_eq!(settled.currency.as_deref(), Some("USD"));
    assert!(settled.is_guess);
    assert_eq!(settled.reason, "usual_guess");
    let clue_alone = resolve_currency("Paris\nTOTAL 12,50", none);
    assert_eq!(clue_alone.currency.as_deref(), Some("EUR"));
    assert!(clue_alone.is_guess);
    assert_eq!(clue_alone.reason, "address_clue");
    let non_dollar_country = resolve_currency(
        "Zurich\nTOTAL $15.00",
        CurrencyChoices {
            shop_currency: None,
            usual_currency: Some("USD"),
        },
    );
    assert_eq!(non_dollar_country.currency.as_deref(), Some("USD"));
    assert!(non_dollar_country.is_guess);
    assert_eq!(non_dollar_country.reason, "dollar_usual_guess");
}

#[test]
fn cut_off_totals_stay_empty_and_phone_lines_ask() {
    let ctx = ReadContext::default();
    let cut = read_total(
        "PINE MART Makati City\nRICE 275.00\nTOTAL",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(cut.total_minor, None);
    assert!(cut.amount_needs_check);
    let cut_subtotal = read_total(
        "PINE MART Makati City\nRICE 275.00\nSUBTOTAL 320.50\nCASH 500.00\nCHANGE 179.50",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(cut_subtotal.total_minor, None);
    assert!(cut_subtotal.amount_needs_check);
    let phone = read_total(
        "TINDAHAN Pasig City\nKABUUAN\n0917 555 0101\n1,250.00\nSUKLI 0.00",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(phone.total_minor, Some(125000));
    assert!(phone.amount_needs_check);
    assert_eq!(phone.currency.as_deref(), Some("PHP"));
    let german = read_total(
        "Bäckerei Muster\nBerlin\nBrot 3,20\nSumme EUR 1.203,20\nGegeben EUR 1.300,00\nRückgeld EUR 96,80",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(german.total_minor, Some(120320));
    assert_eq!(german.currency.as_deref(), Some("EUR"));
}

#[test]
fn currency_aliases_near_money_are_read() {
    let none = CurrencyChoices::default();
    for (text, want, reason) in [
        ("TOTAL Rp 25.000,00", "IDR", "near_money_symbol"),
        ("TOTAL RM 5.00", "MYR", "near_money_symbol"),
        ("TOTAL 300円", "JPY", "near_money_symbol"),
        ("TOTAL 12 euros", "EUR", "near_money_word"),
    ] {
        let got = resolve_currency(text, none);
        assert_eq!(got.currency.as_deref(), Some(want), "text {text:?}");
        assert_eq!(got.reason, reason, "text {text:?}");
        assert!(!got.is_guess);
    }
    let rs = read_total(
        "SAMPLE TRADERS\nPune, India\nGrand Total Rs.1,25,000.00",
        DocumentKind::Invoice,
        &ReadContext::default(),
    );
    assert_eq!(rs.total_minor, Some(12500000));
    assert_eq!(rs.currency.as_deref(), Some("INR"));
    let yen = read_total(
        "SAKURA MART\n小計 150\n合計300円\n現金500円",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(yen.total_minor, Some(300));
    assert_eq!(yen.currency.as_deref(), Some("JPY"));
}

#[test]
fn shared_rupee_word_uses_country_shop_or_usual() {
    let none = CurrencyChoices::default();
    let pk = resolve_currency(
        "LAHORE BOOKS\nLahore, Pakistan\nReceipt\nNotebook 1,250.00\nTotal Rs 1,250.00",
        none,
    );
    assert_eq!(pk.currency.as_deref(), Some("PKR"));
    assert!(!pk.is_guess);
    let lk = resolve_currency("COLOMBO TEA\nColombo, Sri Lanka\nTotal Rs. 900.00", none);
    assert_eq!(lk.currency.as_deref(), Some("LKR"));
    assert!(!lk.is_guess);
    let bare = resolve_currency("STATIONERS\nTotal Rs 480", none);
    assert_eq!(bare.currency, None);
    assert!(bare.needs_check);
    assert!(!bare.is_guess);
    let guessed = resolve_currency(
        "STATIONERS\nTotal Rs 480",
        CurrencyChoices {
            shop_currency: None,
            usual_currency: Some("INR"),
        },
    );
    assert_eq!(guessed.currency.as_deref(), Some("INR"));
    assert!(guessed.is_guess);
    let read = read_total(
        "STATIONERS\nTotal Rs 480",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(read.total_minor, Some(48000));
    assert_eq!(read.currency, None);
    assert!(!read.amount_needs_check);
}

#[test]
fn shared_pound_and_won_signs_need_country_clues() {
    let none = CurrencyChoices::default();
    let eg = resolve_currency("ALEXANDRIA SHOP\nAlexandria, Egypt\nTotal 320 pounds", none);
    assert_eq!(eg.currency.as_deref(), Some("EGP"));
    assert!(!eg.is_guess);
    let uk = resolve_currency(
        "MANCHESTER SHOP\nManchester, United Kingdom\nTotal £15.20",
        none,
    );
    assert_eq!(uk.currency.as_deref(), Some("GBP"));
    assert!(!uk.is_guess);
    let bare_pound = resolve_currency("SHOP\nTOTAL £15.20", none);
    assert_eq!(bare_pound.currency, None);
    assert!(bare_pound.needs_check);
    let kr = resolve_currency("SEOUL SHOP\nSeoul, South Korea\nTotal ₩15,000", none);
    assert_eq!(kr.currency.as_deref(), Some("KRW"));
    assert!(!kr.is_guess);
    let bare_won_sign = resolve_currency("SHOP\nTOTAL ₩15,000", none);
    assert_eq!(bare_won_sign.currency, None);
    assert!(bare_won_sign.needs_check);
}

#[test]
fn shared_money_words_resolve_by_place_or_ask() {
    let none = CurrencyChoices::default();
    for (text, want) in [
        ("TOTAL 100 pesos\nMexico City, Mexico", "MXN"),
        ("TOTAL 100 dinars\nKuwait City", "KWD"),
        ("TOTAL 100 dirhams\nDubai, United Arab Emirates", "AED"),
        ("TOTAL 100 riyals\nRiyadh, Saudi Arabia", "SAR"),
        ("TOTAL 100 francs\nGeneva, Switzerland", "CHF"),
        ("TOTAL 100 shillings\nNairobi, Kenya", "KES"),
        ("TOTAL 100 won\nSeoul, South Korea", "KRW"),
        ("TOTAL 100 yuan\nShanghai, China", "CNY"),
    ] {
        let got = resolve_currency(text, none);
        assert_eq!(got.currency.as_deref(), Some(want), "text {text:?}");
        assert!(!got.is_guess, "place clue is not a guess: {text:?}");
    }
    for text in [
        "TOTAL 100 pesos",
        "TOTAL 100 dinars",
        "TOTAL 100 dirhams",
        "TOTAL 100 riyals",
        "TOTAL 100 francs",
        "TOTAL 100 shillings",
        "TOTAL 100 won",
        "TOTAL 100 yuan",
        "TOTAL 100 yen",
        "TOTAL 100 kr",
    ] {
        let got = resolve_currency(text, none);
        assert_eq!(got.currency, None, "bare shared word should ask: {text:?}");
        assert!(got.needs_check, "bare shared word must be marked: {text:?}");
        assert!(!got.is_guess, "bare shared word must not guess: {text:?}");
    }
}

#[test]
fn foreign_total_words_are_recognized_without_subtotal_or_tax_words() {
    let ctx = ReadContext::default();
    let se = read_total(
        "NORDIC STORE\nUppsala, Sweden\nKvitto\nTotalt 249,00 kr",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(se.total_minor, Some(24900));
    assert_eq!(se.currency.as_deref(), Some("SEK"));
    assert_eq!(se.reason, "total_label");
    let no = read_total(
        "FJORD SHOP\nOslo, Norway\nKvittering\nTotalt kr 89,00",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(no.total_minor, Some(8900));
    assert_eq!(no.currency.as_deref(), Some("NOK"));
    let de = read_total(
        "BLUMEN LADEN\nFrankfurt, Germany\nRechnung\nGesamtbetrag 1.234,56 EUR",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(de.total_minor, Some(123456));
    assert_eq!(de.currency.as_deref(), Some("EUR"));
    let de_lines = read_total(
        "BLUMEN LADEN\nFrankfurt, Germany\nGesamtbetrag 100,00 EUR\nZwischensumme 80,00 EUR\nMwSt 10,00 EUR\nBAR 150,00 EUR",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(de_lines.total_minor, Some(10000));
}

#[test]
fn missing_amount_is_marked_for_check() {
    let ctx = ReadContext::default();
    let no_total = read_total(
        "KAFE\nOslo, Norway\nKvittering\nTakk",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(no_total.total_minor, None);
    assert!(no_total.amount_needs_check);
    let no_total_de = read_total(
        "LADEN\nBerlin, Germany\nRechnung\nKein Betrag",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(no_total_de.total_minor, None);
    assert!(no_total_de.amount_needs_check);
    let cut = read_total(
        "HARDWARE\nDavao City\nOfficial Receipt\nNails 45.00\nHammer 320.00\nTOTA",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(cut.total_minor, None);
    assert!(cut.amount_needs_check);
}

#[test]
fn a1_netto_does_not_beat_summe_outside_a_payslip() {
    let got = read_total(
        "Netto 10,00\nMwSt 19% 1,90\nSumme 11,90 €",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(got.total_minor, Some(1190));
    assert_eq!(got.currency.as_deref(), Some("EUR"));
    assert!(!got.amount_needs_check);
}

#[test]
fn a1_german_payslip_netto_still_wins_and_is_money_in() {
    let got = read_total(
        "MUSTER GMBH\nNetto 2.100,00 €\nBrutto 2.800,00 €",
        DocumentKind::Payslip,
        &ReadContext::default(),
    );
    assert_eq!(got.total_minor, Some(210000));
    assert_eq!(got.money_direction, Some(MoneyDirection::In));
}

#[test]
fn a2_bracketed_and_incl_tails_and_total_purchase_still_label_the_total() {
    let ctx = ReadContext {
        currency: Some("PHP"),
        choices: CurrencyChoices::default(),
    };
    for text in [
        "COFFEE 100.00\nVAT 12.00\nTOTAL (VAT INC) 112.00",
        "COFFEE 100.00\nVAT 12.00\nTOTAL incl. VAT 112.00",
        "COFFEE 100.00\nVAT 12.00\nTOTAL PURCHASE 112.00",
        "COFFEE 100.00\nVAT 12.00\nTOTAL PURCHASES 112.00",
    ] {
        let got = read_total(text, DocumentKind::Receipt, &ctx);
        assert_eq!(got.total_minor, Some(11200), "text {text:?}");
        assert!(!got.amount_needs_check, "text {text:?}");
        assert_eq!(got.money_direction, Some(MoneyDirection::Out));
    }
}

#[test]
fn a3_space_does_not_join_a_count_and_a_dot_decimal_price() {
    let ctx = ReadContext {
        currency: Some("PHP"),
        choices: CurrencyChoices::default(),
    };
    let ambiguous = read_total("TOTAL 3 150.00", DocumentKind::Receipt, &ctx);
    assert_eq!(ambiguous.total_minor, None);
    assert!(ambiguous.amount_needs_check);
}

#[test]
fn a3_comma_decimal_space_grouping_still_joins() {
    let got = read_total(
        "TOTAL 1 250,00 €",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(got.total_minor, Some(125000));
    assert_eq!(got.currency.as_deref(), Some("EUR"));
    assert!(!got.amount_needs_check);
}

#[test]
fn a4_a_bare_count_before_items_is_not_the_total() {
    let ctx = ReadContext {
        currency: Some("PHP"),
        choices: CurrencyChoices::default(),
    };
    let got = read_total("TOTAL 2 ITEMS 350.00", DocumentKind::Receipt, &ctx);
    assert_eq!(got.total_minor, Some(35000));
    assert!(!got.amount_needs_check);
    assert_eq!(got.money_direction, Some(MoneyDirection::Out));
}

#[test]
fn a5_a_bracket_is_negative_only_when_it_closes_around_the_figure() {
    let ctx = ReadContext {
        currency: Some("PHP"),
        choices: CurrencyChoices::default(),
    };
    let got = read_total("TOTAL (3 ITEMS) 350.00", DocumentKind::Receipt, &ctx);
    assert_eq!(got.total_minor, Some(35000));
    assert!(!got.amount_needs_check);
    assert_eq!(got.money_direction, Some(MoneyDirection::Out));
}

#[test]
fn a6_reversed_tax_and_discount_total_pairs_are_excluded() {
    let ctx = ReadContext {
        currency: Some("PHP"),
        choices: CurrencyChoices::default(),
    };
    for text in [
        "TAX TOTAL 1.20\nAMOUNT PAID 11.20",
        "VAT TOTAL 1.20\nAMOUNT PAID 11.20",
        "DISCOUNT TOTAL 1.20\nAMOUNT PAID 11.20",
    ] {
        let got = read_total(text, DocumentKind::Receipt, &ctx);
        assert_eq!(got.total_minor, Some(1120), "text {text:?}");
        assert!(!got.amount_needs_check, "text {text:?}");
    }
}

#[test]
fn a6_total_tax_in_the_usual_order_is_still_excluded() {
    let ctx = ReadContext {
        currency: Some("PHP"),
        choices: CurrencyChoices::default(),
    };
    let got = read_total("TOTAL TAX 1.20", DocumentKind::Receipt, &ctx);
    assert_eq!(got.total_minor, None);
    assert!(got.amount_needs_check);
}

#[test]
fn a7_instalment_paper_with_a_larger_contract_price_stays_empty_and_marked() {
    let ctx = ReadContext {
        currency: Some("PHP"),
        choices: CurrencyChoices::default(),
    };
    for text in [
        "TOTAL CONTRACT PRICE 60,000.00\nINSTALLMENT PAYMENT 5,000.00",
        "TOTAL PRICE 60,000.00\nINSTALMENT PAYMENT 5,000.00",
    ] {
        let got = read_total(text, DocumentKind::Receipt, &ctx);
        assert_eq!(got.total_minor, None, "text {text:?}");
        assert!(got.amount_needs_check, "text {text:?}");
        assert_eq!(got.money_direction, Some(MoneyDirection::Out));
    }
}

#[test]
fn a8_quote_inside_a_sentence_is_not_a_quotation_heading() {
    let ctx = ReadContext {
        currency: Some("PHP"),
        choices: CurrencyChoices::default(),
    };
    let got = read_total(
        "AMOUNT DUE 1,200.00\nPlease quote your account number",
        DocumentKind::Bill,
        &ctx,
    );
    assert_eq!(got.total_minor, Some(120000));
    assert_eq!(got.money_direction, Some(MoneyDirection::Out));
    assert!(got.amount_needs_check);
}

#[test]
fn a8_quotation_heading_still_means_not_a_payment() {
    let ctx = ReadContext {
        currency: Some("PHP"),
        choices: CurrencyChoices::default(),
    };
    for text in [
        "QUOTATION No. 14\nTOTAL 1,200.00",
        "ESTIMATE #SAMPLE-88\nTOTAL 1,200.00",
        "QUOTE - paint two rooms\nTOTAL 1,200.00",
    ] {
        let got = read_total(text, DocumentKind::Bill, &ctx);
        assert_eq!(got.total_minor, None, "text {text:?}");
        assert_eq!(
            got.money_direction,
            Some(MoneyDirection::NotPayment),
            "text {text:?}"
        );
        assert!(!got.amount_needs_check, "text {text:?}");
    }
}

#[test]
fn a9_cr_after_the_chosen_figure_is_money_in_and_marked() {
    let ctx = ReadContext {
        currency: Some("PHP"),
        choices: CurrencyChoices::default(),
    };
    let got = read_total("AMOUNT DUE 120.00 CR", DocumentKind::Bill, &ctx);
    assert_eq!(got.total_minor, Some(12000));
    assert_eq!(got.money_direction, Some(MoneyDirection::In));
    assert!(got.amount_needs_check);
}

#[test]
fn a10_refund_heading_counts_as_a_credit() {
    let ctx = ReadContext {
        currency: Some("PHP"),
        choices: CurrencyChoices::default(),
    };
    let got = read_total("REFUND\nTOTAL 500.00", DocumentKind::Receipt, &ctx);
    assert_eq!(got.total_minor, None);
    assert_eq!(got.money_direction, Some(MoneyDirection::In));
    assert!(got.amount_needs_check);
    assert_eq!(got.reason, "credit_note");
}

#[test]
fn a11_received_on_a_receipt_or_bill_stays_money_out() {
    let ctx = ReadContext::default();
    for kind in [DocumentKind::Receipt, DocumentKind::Bill] {
        let got = read_total("AMOUNT RECEIVED PHP 1,500.00", kind, &ctx);
        assert_eq!(got.total_minor, Some(150000));
        assert_eq!(got.currency.as_deref(), Some("PHP"));
        assert_eq!(got.money_direction, Some(MoneyDirection::Out));
        assert!(!got.amount_needs_check);
    }
}

#[test]
fn a12_dollar_sign_never_guesses_a_non_dollar_usual_currency() {
    let choices = CurrencyChoices {
        shop_currency: None,
        usual_currency: Some("PHP"),
    };
    let got = resolve_currency("TOTAL $45.00", choices);
    assert_eq!(got.currency, None);
    assert!(got.needs_check);
    assert!(!got.is_guess);
    let read = read_total(
        "TOTAL $45.00",
        DocumentKind::Receipt,
        &ReadContext {
            currency: None,
            choices,
        },
    );
    assert_eq!(read.total_minor, Some(4500));
    assert_eq!(read.currency, None);
    assert!(!read.amount_needs_check);
}

#[test]
fn a12_dollar_sign_still_guesses_a_dollar_usual_or_shop_currency() {
    let usual_usd = resolve_currency(
        "TOTAL $45.00",
        CurrencyChoices {
            shop_currency: None,
            usual_currency: Some("USD"),
        },
    );
    assert_eq!(usual_usd.currency.as_deref(), Some("USD"));
    assert!(usual_usd.is_guess);
    let shop_php_usual_usd = resolve_currency(
        "TOTAL $45.00",
        CurrencyChoices {
            shop_currency: Some("PHP"),
            usual_currency: Some("USD"),
        },
    );
    assert_eq!(shop_php_usual_usd.currency.as_deref(), Some("USD"));
    assert!(shop_php_usual_usd.is_guess);
}

#[test]
fn a13_colon_before_p_plus_digits_splits_the_label_and_figure() {
    let ctx = ReadContext {
        currency: Some("PHP"),
        choices: CurrencyChoices::default(),
    };
    let got = read_total("COFFEE P100.00\nTOTAL:P150.00", DocumentKind::Receipt, &ctx);
    assert_eq!(got.total_minor, Some(15000));
    assert_eq!(got.money_direction, Some(MoneyDirection::Out));
    assert!(!got.amount_needs_check);
}

#[test]
fn smaller_rp_three_digit_grouping_is_read_as_idr() {
    for (text, minor) in [
        ("TOTAL Rp 50.000", 5_000_000),
        ("TOTAL Rp150.000", 15_000_000),
    ] {
        let got = read_total(text, DocumentKind::Receipt, &ReadContext::default());
        assert_eq!(got.total_minor, Some(minor), "text {text:?}");
        assert_eq!(got.currency.as_deref(), Some("IDR"), "text {text:?}");
        assert!(!got.amount_needs_check, "text {text:?}");
    }
    assert_eq!(
        parse_minor("50.000", "IDR"),
        Ok(ParsedAmount {
            minor_units: 5_000_000,
            needs_check: false,
        })
    );
    assert_eq!(
        parse_minor("1.234", "PHP"),
        Err(AmountError::AmbiguousSeparator)
    );
}

#[test]
fn smaller_dash_zero_fill_and_trailing_dash_amounts_are_read() {
    let euro = read_total(
        "TOTAL 12,- €",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(euro.total_minor, Some(1200));
    assert_eq!(euro.currency.as_deref(), Some("EUR"));
    assert!(!euro.amount_needs_check);

    let php_ctx = ReadContext {
        currency: Some("PHP"),
        choices: CurrencyChoices::default(),
    };
    let trailing = read_total("TOTAL 120.00-", DocumentKind::Receipt, &php_ctx);
    assert_eq!(trailing.total_minor, Some(12000));
    assert!(trailing.amount_needs_check);
}

#[test]
fn smaller_total_ht_is_excluded_and_total_ttc_is_the_total() {
    let got = read_total(
        "3 menus 86,40\nTotal HT 72,00\nTVA 20% 14,40\nTOTAL TTC 86,40 €",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(got.total_minor, Some(8640));
    assert_eq!(got.currency.as_deref(), Some("EUR"));
    assert!(!got.amount_needs_check);
}

#[test]
fn next3_two_currency_markers_on_the_total_line_mark_the_reading() {
    let got = read_total(
        "TOTAL US$10.00\nTOTAL S$10.00",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(got.total_minor, Some(1000));
    assert_eq!(got.currency.as_deref(), Some("USD"));
    assert!(got.amount_needs_check);
}

#[test]
fn next2_short_tax_codes_are_guesses_and_co_dot_is_not_a_state() {
    let usual_php = CurrencyChoices {
        shop_currency: None,
        usual_currency: Some("PHP"),
    };
    for text in [
        "SHOP\nTRN: 000451\nTOTAL 50.00",
        "ABC TRADING, CO.\nTOTAL 9.99",
        "SHOP\nCIF 000\nTOTAL 10.00",
        "SHOP\nUST 000\nTOTAL 10.00",
        "SHOP\nUEN 000\nTOTAL 10.00",
        "SHOP\nBTW 000\nTOTAL 10.00",
    ] {
        let got = resolve_currency(text, usual_php);
        assert_eq!(got.currency.as_deref(), Some("PHP"), "text {text:?}");
        assert!(got.is_guess, "usual choice stays a guess: {text:?}");
    }
    let short_trn = resolve_currency("SHOP\nTRN: 000451\nTOTAL 50.00", CurrencyChoices::default());
    assert_eq!(short_trn.currency, None);
    assert!(short_trn.needs_check);
    let valid_trn = resolve_currency(
        "SHOP\nTRN: 000000000000000\nTOTAL 50.00",
        CurrencyChoices::default(),
    );
    assert_eq!(valid_trn.currency.as_deref(), Some("AED"));
    assert!(valid_trn.is_guess);
}

#[test]
fn next1_country_words_alone_are_guesses_and_do_not_beat_usual_choice() {
    let usual_php = CurrencyChoices {
        shop_currency: None,
        usual_currency: Some("PHP"),
    };
    for text in [
        "DELI CORNER\nTURKEY SANDWICH 180.00\nTOTAL 180.00",
        "SERVED BY: JORDAN\nTOTAL 180.00",
        "China Bowl\nTOTAL 180.00",
        "Paris Bakery\nTOTAL 180.00",
        "DELI CORNER\nCHAD 180.00\nTOTAL 180.00",
        "DELI CORNER\nMALI 180.00\nTOTAL 180.00",
    ] {
        let got = resolve_currency(text, usual_php);
        assert_eq!(got.currency.as_deref(), Some("PHP"), "text {text:?}");
        assert!(got.is_guess, "usual choice stays a guess: {text:?}");
    }
    let turkey_alone = resolve_currency(
        "DELI CORNER\nTURKEY SANDWICH 180.00\nTOTAL 180.00",
        CurrencyChoices::default(),
    );
    assert_eq!(turkey_alone.currency.as_deref(), Some("TRY"));
    assert!(turkey_alone.is_guess);
    let address = resolve_currency(
        "123 MAIN ST, AUSTIN, TX 78701\nTOTAL 180.00",
        CurrencyChoices::default(),
    );
    assert_eq!(address.currency.as_deref(), Some("USD"));
    assert!(address.is_guess);
}

#[test]
fn spanish_payslip_takes_liquido_a_percibir_as_net_pay() {
    let ctx = ReadContext {
        currency: Some("EUR"),
        choices: CurrencyChoices::default(),
    };
    let got = read_total(
        "NÓMINA  Muestra S.L.  Madrid\nTotal devengado        2.600,00\nIRPF                    -364,00\nSeg. Social              -90,20\nLÍQUIDO A PERCIBIR     2.145,80 €",
        DocumentKind::Payslip,
        &ctx,
    );
    assert_eq!(got.total_minor, Some(214580));
    assert_eq!(got.currency.as_deref(), Some("EUR"));
    assert_eq!(got.money_direction, Some(MoneyDirection::In));
    assert!(!got.amount_needs_check);
}

fn php_ctx() -> ReadContext<'static> {
    ReadContext {
        currency: Some("PHP"),
        choices: CurrencyChoices::default(),
    }
}

#[test]
fn bare_unknown_currency_still_keeps_a_clear_total() {
    let got = read_total(
        "MORNING TEA STALL\nTOTAL 185.50\nCASH 200.00\nCHANGE 14.50",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(got.total_minor, Some(18550));
    assert_eq!(got.currency, None);
    assert_eq!(got.money_direction, Some(MoneyDirection::Out));
    assert!(!got.amount_needs_check);
    let choice = resolve_currency(
        "MORNING TEA STALL\nTOTAL 185.50\nCASH 200.00\nCHANGE 14.50",
        CurrencyChoices::default(),
    );
    assert_eq!(choice.currency, None);
    assert!(choice.needs_check);

    let p_marker = read_total(
        "RICE BOWL\nTOTAL DUE P 1,179.28\nCASH 1,200.00\nCHANGE 20.72",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(p_marker.total_minor, Some(117928));
    assert_eq!(p_marker.currency, None);
    assert!(!p_marker.amount_needs_check);

    let cut = read_total(
        "MORNING TEA STALL\nTOTAL\nCASH 200.00",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(cut.total_minor, None);
    assert!(cut.amount_needs_check);
}

#[test]
fn joined_label_and_figure_split_on_the_same_line() {
    let got = read_total(
        "CANTEEN\nTOTAL360.00\nCASH500.00\nSUKLI140.00",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(36000));
    assert!(!got.amount_needs_check);
    assert_eq!(got.money_direction, Some(MoneyDirection::Out));
}

#[test]
fn fee_corroborates_total_over_earlier_amount_due() {
    let got = read_total(
        "BAYAD KIOSK\nBill payment\nAmount due 100.00\nService fee 5.00\nTOTAL₱105.00\nReference 000-1234",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(got.total_minor, Some(10500));
    assert_eq!(got.currency.as_deref(), Some("PHP"));
    assert!(!got.amount_needs_check);
    assert_eq!(got.reason, "total_label");
}

#[test]
fn eligible_discounts_and_vat_lines_are_excluded() {
    let got = read_total(
        "BARBER SHOP\nCut 300.00\nSenior discount 60.00\nVAT 24.00\nTOTAL DUE 240.00\nCASH 300.00\nCHANGE 60.00",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(24000));
    assert!(!got.amount_needs_check);
    assert_eq!(got.reason, "amount_due");
}

#[test]
fn pwd_id_line_does_not_shift_split_columns() {
    let got = read_total(
        "BARBER\nPWD ID: SAMPLE-0001\nGross\nLess VAT\nLess PWD 20%\nTOTAL DUE\nCASH\nCHANGE\n1,250.00\n133.93\n223.21\n892.86\n1,000.00\n107.14",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(89286));
    assert!(!got.amount_needs_check);
    assert_eq!(got.reason, "amount_due");
}

#[test]
fn split_columns_pair_equal_rows_including_exclusions() {
    let got = read_total(
        "KIRANA\nSUBTOTAL\nCGST 6%\nSGST 6%\nTOTAL\nCASH\nCHANGE\n1,000.00\n60.00\n60.00\n1,120.00\n2,000.00\n880.00",
        DocumentKind::Receipt,
        &ReadContext {
            currency: Some("INR"),
            choices: CurrencyChoices::default(),
        },
    );
    assert_eq!(got.total_minor, Some(112000));
    assert!(!got.amount_needs_check);
    assert_eq!(got.reason, "total_label");
}

#[test]
fn split_columns_with_missing_last_figure_mark_and_align() {
    let got = read_total(
        "SUPERMARKET\nSUBTOTAL\nVAT\nTOTAL\nCASH\nCHANGE\n500.00\n60.00\n560.00\n600.00",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(56000));
    assert!(got.amount_needs_check);
    assert_eq!(got.reason, "total_label");
}

#[test]
fn split_columns_with_extra_leading_header_rows() {
    let got = read_total(
        "GAS BAR\nSalt Lake City, UT\nGALLONS\nPRICE PER GAL\nTOTAL\n10.250\n3.299\n33.81",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(got.total_minor, Some(3381));
    assert_eq!(got.currency.as_deref(), Some("USD"));
    assert!(!got.amount_needs_check);
}

#[test]
fn split_columns_two_label_lines_above_one_figure_are_sure() {
    let got = read_total(
        "SHOP\nPayment successful\nYou paid with Wallet\nPHP 1,299.00\nBalance after PHP 9,000.00",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(got.total_minor, Some(129900));
    assert_eq!(got.currency.as_deref(), Some("PHP"));
    assert!(!got.amount_needs_check);
    assert_eq!(got.reason, "amount_paid");
}

#[test]
fn split_total_label_with_two_total_lines_is_marked() {
    let got = read_total(
        "SHOP\nTOTAL\nAMOUNT DUE\n₱75.00\nCASH ₱100.00",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(got.total_minor, Some(7500));
    assert!(got.amount_needs_check);
    assert_eq!(got.currency.as_deref(), Some("PHP"));
}

#[test]
fn extra_figures_after_total_do_not_hide_first_total() {
    let got = read_total(
        "LAB\nTOTAL\n₱550.00\nHMO 300.00\nBalance after HMO 250.00",
        DocumentKind::Bill,
        &ReadContext::default(),
    );
    assert_eq!(got.total_minor, Some(55000));
    assert!(!got.amount_needs_check);
    assert_eq!(got.currency.as_deref(), Some("PHP"));
}

#[test]
fn leading_excluded_line_and_one_figure_is_marked() {
    let got = read_total(
        "SCHOOL\nGSTIN 00AAAAA0000A0Z0\nFEE RECEIPT\nReceived Rupees One Lakh only\nRs. 1,50,000/-",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(got.total_minor, Some(15000000));
    assert_eq!(got.currency.as_deref(), Some("INR"));
    assert!(got.amount_needs_check);
}

#[test]
fn single_currency_amount_without_label_is_marked() {
    let got = read_total(
        "FARMERS\nP6,500.00\nSalamat",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(got.total_minor, Some(650000));
    assert_eq!(got.currency.as_deref(), Some("PHP"));
    assert!(got.amount_needs_check);

    let usd = read_total(
        "BOOKS\nYou pay $17.82\nYou saved $1.98",
        DocumentKind::Receipt,
        &ReadContext {
            currency: Some("USD"),
            choices: CurrencyChoices::default(),
        },
    );
    assert_eq!(usd.total_minor, Some(1782));
    assert!(usd.amount_needs_check);
}

#[test]
fn currency_code_on_the_label_line_above_the_figure_resolves() {
    let got = read_total(
        "PAPIERHAUS\nGraz\nKalender 19,90\nNetto 16,58 USt 20% 3,32\nGesamt EUR\n19,90",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(got.total_minor, Some(1990));
    assert_eq!(got.currency.as_deref(), Some("EUR"));
    assert!(!got.currency_is_guess);
    assert!(!got.amount_needs_check);
}

#[test]
fn clear_currency_on_a_footer_line_resolves() {
    let got = read_total(
        "BOARD\nNet bill amount 1,847.00\nPayable after due date 1,900.00\nAmounts in ₹",
        DocumentKind::Bill,
        &ReadContext::default(),
    );
    assert_eq!(got.total_minor, Some(184700));
    assert_eq!(got.currency.as_deref(), Some("INR"));
    assert!(!got.currency_is_guess);
    assert!(!got.amount_needs_check);
}

#[test]
fn finnish_bill_total_and_exclusions() {
    let got = read_total(
        "LASKU\nVeroton 100,00\nALV 24% 24,00\nMaksettava 124,00 EUR",
        DocumentKind::Bill,
        &ReadContext::default(),
    );
    assert_eq!(got.total_minor, Some(12400));
    assert_eq!(got.currency.as_deref(), Some("EUR"));
    assert!(!got.amount_needs_check);
}

#[test]
fn korean_total_tax_and_won_suffix() {
    let with_tax_word = read_total(
        "분식\n김밥 4,500\n과세물품가액 7,143\n부가세 857\n합계 8,000",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(with_tax_word.total_minor, Some(8000));
    assert_eq!(with_tax_word.currency.as_deref(), Some("KRW"));
    assert!(!with_tax_word.amount_needs_check);

    let with_won = read_total(
        "상점\n과세물품가액 6,250\n부가세 750\n합계 7,000원",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(with_won.total_minor, Some(7000));
    assert_eq!(with_won.currency.as_deref(), Some("KRW"));
    assert!(!with_won.amount_needs_check);
}

#[test]
fn japanese_requested_total_and_honorific_receipt() {
    let bill = read_total(
        "見本ストア\nノート 500円\n消費税 50円\nご請求金額 550円",
        DocumentKind::Bill,
        &ReadContext::default(),
    );
    assert_eq!(bill.total_minor, Some(550));
    assert_eq!(bill.currency.as_deref(), Some("JPY"));
    assert!(!bill.amount_needs_check);

    let receipt = read_total(
        "領収書\n金 45,800円也\n内消費税 4,163円",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(receipt.total_minor, Some(45800));
    assert_eq!(receipt.currency.as_deref(), Some("JPY"));
    assert!(!receipt.amount_needs_check);
}

#[test]
fn renminbi_and_suffix_currencies_are_read() {
    let cny = read_total(
        "お店\n合計 人民币 ¥128.00",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(cny.total_minor, Some(12800));
    assert_eq!(cny.currency.as_deref(), Some("CNY"));
    assert!(!cny.amount_needs_check);

    let vnd = read_total(
        "QUÁN\nTỔNG CỘNG 245.000 đ",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(vnd.total_minor, Some(245000));
    assert_eq!(vnd.currency.as_deref(), Some("VND"));
    assert!(!vnd.amount_needs_check);

    let czk = read_total(
        "RESTAURACE\nCelkem k úhradě 890,00 Kč",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(czk.total_minor, Some(89000));
    assert_eq!(czk.currency.as_deref(), Some("CZK"));
    assert!(!czk.amount_needs_check);

    let zar = read_total(
        "BRAAI\nTOTAL R450.00",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(zar.total_minor, Some(45000));
    assert_eq!(zar.currency.as_deref(), Some("ZAR"));
    assert!(!zar.amount_needs_check);
}

#[test]
fn japanese_bare_total_stays_unmarked_while_currency_asks() {
    let bare = read_total(
        "みほん店\nお茶 482\n合計 1,080\n内税 80",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(bare.total_minor, Some(108000));
    assert_eq!(bare.currency, None);
    assert!(!bare.amount_needs_check);

    let yen = read_total(
        "文具\nノート ¥1,500\n合計 ¥3,278",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(yen.total_minor, Some(327800));
    assert_eq!(yen.currency, None);
    assert!(!yen.amount_needs_check);
}

#[test]
fn modifier_lines_carry_figures_when_columns_are_torn() {
    let ph = read_total(
        "STORE\nMilk 1,200.25\nBread 1,250.50\nTOTAL\n₱2,450.75\nDebit Card **** **** **** 4821\nAPPR CODE 004512",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(ph.total_minor, Some(245075));
    assert_eq!(ph.currency.as_deref(), Some("PHP"));
    assert!(!ph.amount_needs_check);

    let us = read_total(
        "DINER\nBurger 14.50\nFries 4.00\nSUB\nTAX\nTOTAL\nTIP\nTOTAL CHARGED\n18.50\n1.53\n20.03\n4.00\n24.O3",
        DocumentKind::Receipt,
        &ReadContext {
            currency: Some("USD"),
            choices: CurrencyChoices::default(),
        },
    );
    assert_eq!(us.total_minor, Some(2403));
    assert!(!us.amount_needs_check);
    assert_eq!(us.reason, "total_charged");
}

#[test]
fn count_annotation_in_parentheses_after_total_ignored() {
    let got = read_total(
        "BAKERY\nTOTAL (2) 180.00",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(18000));
    assert!(!got.amount_needs_check);
}

#[test]
fn missing_decimal_total_reconstructed_from_cash_and_change() {
    for (text, want) in [
        (
            "KIOSK\nCider 3@3.25 9.75\nTOTAL 975\nCASH 10.00\nCHANGE 0.25",
            975,
        ),
        ("CANTEEN\nTOTAL 425\nCASH 5.00\nCHANGE 0.75", 425),
        ("SHOP\nTOTAL 125000\nCASH 1,500.00\nCHANGE 250.00", 125000),
    ] {
        let got = read_total(text, DocumentKind::Receipt, &php_ctx());
        assert_eq!(got.total_minor, Some(want), "text {text:?}");
        assert!(got.amount_needs_check, "text {text:?}");
    }
}

#[test]
fn received_parenthesized_amount_is_not_negative() {
    let got = read_total(
        "SCHOOL\nOFFICIAL RECEIPT\nReceived the sum of FIVE HUNDRED PESOS ONLY\n(₱500.00)\nas 1st of 4 tuition instalments\nTotal school fee 5,000.00",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(got.total_minor, Some(50000));
    assert_eq!(got.currency.as_deref(), Some("PHP"));
    assert_eq!(got.money_direction, Some(MoneyDirection::Out));
    assert!(!got.amount_needs_check);
}

#[test]
fn cash_deposit_slip_total_is_not_payment() {
    let got = read_total(
        "BANK\nCASH DEPOSIT SLIP\nAccount name: C. Sample (own savings)\nTOTAL DEPOSIT PHP 8,000.00",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(got.total_minor, Some(800000));
    assert_eq!(got.currency.as_deref(), Some("PHP"));
    assert_eq!(got.money_direction, Some(MoneyDirection::NotPayment));
    assert!(!got.amount_needs_check);
}

#[test]
fn zero_total_and_no_payment_words_are_not_payments() {
    let bill = read_total(
        "PHONE PLAN\nMonthly plan 999.00\nRebate -999.00\nTOTAL AMOUNT DUE PHP 0.00\nNo payment needed",
        DocumentKind::Bill,
        &ReadContext::default(),
    );
    assert_eq!(bill.total_minor, Some(0));
    assert_eq!(bill.money_direction, Some(MoneyDirection::NotPayment));
    assert!(!bill.amount_needs_check);

    let free = read_total(
        "SCOOPS\nSundae 25.00\nFree birthday -25.00\nTOTAL 0.00",
        DocumentKind::Receipt,
        &ReadContext {
            currency: Some("USD"),
            choices: CurrencyChoices::default(),
        },
    );
    assert_eq!(free.total_minor, Some(0));
    assert_eq!(free.money_direction, Some(MoneyDirection::NotPayment));
    assert!(!free.amount_needs_check);
}

#[test]
fn other_documents_ask_currency_and_ignore_menus() {
    let menu = read_total(
        "MENU\nBarako ₱85\nLatte ₱140",
        DocumentKind::Other,
        &ReadContext::default(),
    );
    assert_eq!(menu.total_minor, None);
    assert_eq!(menu.currency, None);
    assert_eq!(menu.money_direction, Some(MoneyDirection::NotPayment));
    assert!(!menu.amount_needs_check);

    let credit = read_total(
        "SHOP\nSTORE CREDIT ISSUED\nCredit amount $24.99",
        DocumentKind::Other,
        &ReadContext::default(),
    );
    assert_eq!(credit.total_minor, Some(2499));
    assert_eq!(credit.currency, None);
    assert_eq!(credit.money_direction, Some(MoneyDirection::NotPayment));
    assert!(!credit.amount_needs_check);
}

#[test]
fn duplicate_label_lines_mark_split_columns() {
    let got = read_total(
        "KOPI\nSUBTOTAL\nVAT\nTOTAL\nCASH\nCHANGE\nCHANGE\n90.00\n10.00\n100.00\n150.00\n50.00\n0.00",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(10000));
    assert!(got.amount_needs_check);
}

#[test]
fn split_columns_without_enough_header_lines_mark_alignment() {
    let got = read_total(
        "WARUNG\nSUBTOTAL\nVAT\nTOTAL\nCASH\n500.00\n60.00\n560.00\n600.00\n40.00",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(60000));
    assert!(got.amount_needs_check);
}

#[test]
fn payment_amount_beside_change_is_marked() {
    let got = read_total(
        "SHOP\nPayment 800.00\nChange 50.00",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(80000));
    assert!(got.amount_needs_check);
}

#[test]
fn standalone_amount_label_is_marked() {
    let got = read_total(
        "PAY APP\nAmount 40.00\nRef 0000",
        DocumentKind::PaymentScreenshot,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(4000));
    assert!(got.amount_needs_check);
}

#[test]
fn statement_balance_with_after_due_amount_is_marked() {
    let got = read_total(
        "CARD\nStatement Balance 200.00\nAmount After Due Date 215.00",
        DocumentKind::Bill,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(20000));
    assert!(got.amount_needs_check);
}

#[test]
fn paid_to_date_on_invoice_is_marked() {
    let got = read_total(
        "INVOICE\nPaid to date 70.00",
        DocumentKind::Invoice,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(7000));
    assert!(got.amount_needs_check);
}

#[test]
fn netto_on_receipt_is_not_net_pay() {
    let got = read_total(
        "STORE\nNetto 16.58\nTax 3.32\n19.90",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(1990));
    assert!(got.amount_needs_check);
}

#[test]
fn total_with_deposit_is_marked() {
    let got = read_total(
        "SHOP\nTotal 120.00\nDeposit paid 20.00",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(12000));
    assert!(got.amount_needs_check);
}

#[test]
fn bare_integer_total_without_matching_decimal_is_marked() {
    let got = read_total(
        "SHOP\nJuice 2@1.60 3.20\nTOTAL 320\nCHANGE 0.20",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(32000));
    assert!(got.amount_needs_check);
}

#[test]
fn unexplained_amount_due_and_total_mismatch_is_marked() {
    let got = read_total(
        "SHOP\nAmount due 100.00\nTOTAL 125.00",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(10000));
    assert!(got.amount_needs_check);
}

#[test]
fn deposit_explains_total_and_amount_due_difference() {
    let got = read_total(
        "SHOP\nTotal 125.00\nDeposit paid 25.00\nAmount due 100.00",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(10000));
    assert!(!got.amount_needs_check);
}

#[test]
fn service_charge_above_total_due_with_matching_base_is_certain() {
    let got = read_total(
        "SAMPAGUITA KITCHEN AND GRILL\nOFFICIAL RECEIPT\nOR No. 2047 Date: 07 Nov 2026\n\
         Sinigang na Hipon 420.00\nLechon Kawali 380.00\nGarlic Rice x3 120.00\nHalo-Halo x2 250.00\n\
         GROSS SALES 1,170.00\nSENIOR CITIZEN DISCOUNT (20%) -234.00\nNET SALES 936.00\n\
         SERVICE CHARGE (10%) 93.60\nTOTAL DUE PHP 1,029.60\nCASH PHP 1,100.00\nCHANGE PHP 70.40",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(102960));
    assert_eq!(got.currency.as_deref(), Some("PHP"));
    assert!(!got.amount_needs_check);
}

#[test]
fn service_charge_above_total_due_without_matching_base_is_marked() {
    let got = read_total(
        "SHOP\nService fee 10.00\nNET SALES 80.00\nTOTAL DUE 100.00",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(10000));
    assert!(got.amount_needs_check);
}

#[test]
fn service_charge_before_amount_due_without_matching_base_is_marked() {
    let got = read_total(
        "SHOP\nService fee 10.00\nAmount due 100.00",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(10000));
    assert!(got.amount_needs_check);
}

#[test]
fn amount_due_with_fee_and_no_total_is_marked() {
    let got = read_total(
        "SHOP\nAmount due 100.00\nService fee 10.00",
        DocumentKind::Bill,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(10000));
    assert!(got.amount_needs_check);
}

#[test]
fn inline_net_pay_after_label_column_is_marked() {
    let got = read_total(
        "PAYSLIP\nGROSS PAY\nDEDUCTIONS\nNET PAY 700.00\n900.00",
        DocumentKind::Payslip,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(70000));
    assert!(got.amount_needs_check);
}

#[test]
fn leftover_figure_rows_mark_split_blocks() {
    let got = read_total(
        "STORE\nSUBTOTAL\nTOTAL\n100.00\n110.00\nNote\n500.00",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(11000));
    assert!(got.amount_needs_check);
}

#[test]
fn two_split_column_blocks_mark_ambiguity() {
    let got = read_total(
        "SHOP\nSUBTOTAL\n10.00\nVISIT\nVAT\n2.00\nNOTE\nTOTAL\n90.00",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(9000));
    assert!(got.amount_needs_check);
}

#[test]
fn repeated_figure_on_total_row_is_marked() {
    let got = read_total(
        "STORE\nSUBTOTAL\nVAT\nTOTAL\nCASH\n100.00\n10.00\n110.00\n110.00",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(11000));
    assert!(got.amount_needs_check);
}

#[test]
fn extra_words_on_split_label_line_are_marked() {
    let got = read_total(
        "SHOP\nKOTA CITY SUBTOTAL\nVAT\nTOTAL\nCASH\nCHANGE\n100.00\n10.00\n110.00\n200.00\n90.00",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(11000));
    assert!(got.amount_needs_check);
}

#[test]
fn joined_total_and_tax_label_line_is_marked() {
    let got = read_total(
        "SHOP\nSUBTOTAL\nVAT 10% TOTAL\nCASH\n100.00\n10.00\n110.00",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(got.total_minor, Some(1000));
    assert!(got.amount_needs_check);
}

#[test]
fn money_exam_fixture_keeps_corrected_answers() {
    let exam = papers(MONEY_EXAM_JSON);
    assert_eq!(exam.len(), 130);
    let ids: HashSet<&str> = exam.iter().map(|paper| paper.id.as_str()).collect();
    assert_eq!(ids.len(), exam.len(), "money exam ids should be unique");
    for number in 1..=130 {
        let id = format!("M{number}");
        assert!(ids.contains(id.as_str()), "missing money exam paper {id}");
    }
    for paper in &exam {
        assert!(!paper.text.trim().is_empty(), "{} has no text", paper.id);
        assert!(
            !paper.expected.why.trim().is_empty(),
            "{} has no reason",
            paper.id
        );
        let _ = doc_kind(&paper.kind);
        let _ = direction(&paper.expected.direction);
        assert!(
            !paper.text.contains("http://") && !paper.text.contains("https://"),
            "{} should be an invented local paper",
            paper.id
        );
    }
    let by_id: HashMap<&str, &Paper> = exam
        .iter()
        .map(|paper| (paper.id.as_str(), paper))
        .collect();
    for id in [
        "M3", "M5", "M10", "M11", "M12", "M14", "M15", "M16", "M29", "M33", "M34", "M80", "M87",
        "M88", "M92", "M101", "M102",
    ] {
        assert_eq!(
            by_id[id].expected.currency, None,
            "{id} should ask for the currency and not guess it"
        );
    }
    for id in ["M36", "M38", "M43", "M96", "M105", "M112"] {
        assert!(
            by_id[id].expected.currency.is_some(),
            "{id} has a shared sign with paper proof and is sure"
        );
        assert!(
            !by_id[id].expected.currency_is_guess,
            "{id} is sure, not a guess"
        );
    }
    for id in ["M32", "M37", "M39", "M40", "M42", "M50", "M75", "M83"] {
        assert!(
            by_id[id].expected.currency.is_some() && by_id[id].expected.currency_is_guess,
            "{id} is a marked place-name guess"
        );
    }
    assert_eq!(by_id["M19"].expected.currency.as_deref(), Some("PHP"));
    assert!(!by_id["M19"].expected.currency_is_guess);
    assert_eq!(by_id["M35"].expected.currency.as_deref(), Some("PHP"));
    assert_eq!(by_id["M67"].expected.currency.as_deref(), Some("EUR"));
    assert_eq!(by_id["M77"].expected.currency.as_deref(), Some("EUR"));
    assert_eq!(by_id["M89"].expected.currency.as_deref(), Some("JPY"));
    assert_eq!(by_id["M91"].expected.currency.as_deref(), Some("KRW"));
    assert_eq!(by_id["M95"].expected.currency.as_deref(), Some("INR"));
    assert_eq!(by_id["M122"].expected.currency.as_deref(), Some("IDR"));
}

#[test]
fn money_exam_scores_are_reported_as_totals() {
    let exam = papers(MONEY_EXAM_JSON);
    let mut amount_scores = Scores::default();
    let mut currency_scores = Scores::default();
    let mut direction_matches = 0usize;
    for paper in &exam {
        let (reading, choice) = read_paper(paper);
        amount_scores.record(score_amount(
            reading.total_minor,
            reading.amount_needs_check,
            paper.expected.amount_minor,
            paper.expected.needs_check,
        ));
        if paper.expected.amount_minor.is_none() && paper.expected.direction == "not_payment" {
            // A menu, price list or gift receipt with no payable amount should not
            // be required to ask for a currency.
        } else {
            currency_scores.record(score_currency(
                reading.currency.as_deref(),
                reading.currency_is_guess,
                choice.needs_check,
                paper.expected.currency.as_deref(),
                paper.expected.currency_is_guess,
            ));
        }
        if reading.money_direction == Some(direction(&paper.expected.direction)) {
            direction_matches += 1;
        }
    }
    println!(
        "MONEY amount: right={} asked={} empty={} wrong_confident={}",
        amount_scores.right,
        amount_scores.asked,
        amount_scores.empty,
        amount_scores.wrong_confident
    );
    println!(
        "MONEY currency: right={} asked={} empty={} wrong_confident={} (of {} scored)",
        currency_scores.right,
        currency_scores.asked,
        currency_scores.empty,
        currency_scores.wrong_confident,
        currency_scores.total()
    );
    println!(
        "MONEY direction matched {}/{}",
        direction_matches,
        exam.len()
    );
    assert_eq!(amount_scores.total(), exam.len());
    assert_eq!(direction_matches, 130);
    assert_eq!(currency_scores.total(), 124);
}

fn read_mutated_text(paper: &Paper, text: &str) -> AmountReading {
    let context = ReadContext {
        currency: None,
        choices: choices(paper),
    };
    read_total(text, doc_kind(&paper.kind), &context)
}

fn change_one_digit_group(line: &str) -> Option<String> {
    let bytes = line.as_bytes();
    for index in 1..bytes.len().saturating_sub(1) {
        if matches!(bytes[index], b',' | b'.')
            && bytes[index - 1].is_ascii_digit()
            && bytes[index + 1].is_ascii_digit()
        {
            let mut out = line.to_string();
            out.remove(index);
            return Some(out);
        }
    }
    None
}

fn line_is_total_like(line: &str) -> bool {
    let lower = line.to_lowercase();
    if lower.contains("subtotal")
        || lower.contains("sub total")
        || lower.contains("sub-total")
        || lower.contains("sub_total")
    {
        return false;
    }
    if lower.chars().any(|ch| ch.is_ascii_digit()) {
        return true;
    }
    [
        "total",
        "amount due",
        "amount paid",
        "amount payable",
        "grand total",
        "summe",
        "gesamt",
        "totaal",
        "totalt",
        "att betala",
        "合計",
        "合计",
        "합계",
        "celkem",
        "maksettava",
        "kabuuang",
    ]
    .iter()
    .any(|word| lower.contains(word))
}

fn mutate_random_day(
    state: &mut u64,
    paper: &Paper,
    max_operations: u32,
) -> (String, bool, bool, bool) {
    let mut lines: Vec<String> = paper.text.lines().map(str::to_string).collect();
    let mut digits_changed = false;
    let mut dropped_line = false;
    let mut other_structural = false;
    let mut removals = 0usize;
    let operations = 1 + lcg_next(state) % max_operations;
    for _ in 0..operations {
        if lines.is_empty() {
            break;
        }
        match lcg_next(state) % 5 {
            0 => {
                other_structural = true;
                let mut order: Vec<usize> = (0..lines.len()).collect();
                for index in (1..order.len()).rev() {
                    let swap = (lcg_next(state) as usize) % (index + 1);
                    order.swap(index, swap);
                }
                lines = order
                    .into_iter()
                    .map(|index| std::mem::take(&mut lines[index]))
                    .collect();
            }
            1 => {
                let remove = (lcg_next(state) as usize) % lines.len();
                if line_is_total_like(&lines[remove]) {
                    dropped_line = true;
                } else {
                    other_structural = true;
                }
                removals += 1;
                lines.remove(remove);
            }
            2 if lines.len() >= 2 => {
                other_structural = true;
                let join = (lcg_next(state) as usize) % (lines.len() - 1);
                let next = lines.remove(join + 1);
                lines[join] = format!("{} {}", lines[join], next);
            }
            3 => {
                other_structural = true;
                let duplicate = (lcg_next(state) as usize) % lines.len();
                let line = lines[duplicate].clone();
                lines.insert(duplicate + 1, line);
            }
            _ => {
                let mut changed = false;
                if !lines.is_empty() {
                    let start = (lcg_next(state) as usize) % lines.len();
                    for offset in 0..lines.len() {
                        let index = (start + offset) % lines.len();
                        if let Some(next) = change_one_digit_group(&lines[index]) {
                            lines[index] = next;
                            changed = true;
                            break;
                        }
                    }
                }
                if changed {
                    digits_changed = true;
                }
            }
        }
    }
    let clean_total_drop = dropped_line && !other_structural && removals == 1 && !digits_changed;
    (
        lines.join("\n"),
        digits_changed,
        dropped_line,
        clean_total_drop,
    )
}

fn hunt_random_days(seed: u64, days: usize, check_exhaustive_drops: bool) {
    let bases = papers(DEV2_JSON);
    if check_exhaustive_drops {
        for paper in &bases {
            if paper.expected.amount_minor.is_none() {
                continue;
            }
            let lines: Vec<&str> = paper.text.lines().collect();
            for skip in 0..lines.len() {
                if !line_is_total_like(lines[skip]) {
                    continue;
                }
                let text = lines
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| *index != skip)
                    .map(|(_, line)| *line)
                    .collect::<Vec<_>>()
                    .join("\n");
                let reading = read_mutated_text(paper, &text);
                assert!(
                    !(reading.total_minor.is_some()
                        && !reading.amount_needs_check
                        && reading.total_minor != paper.expected.amount_minor),
                    "dropping line {skip} of {} returned sure wrong total {:?} (wanted {:?}) reason={}",
                    paper.id,
                    reading.total_minor,
                    paper.expected.amount_minor,
                    reading.reason
                );
            }
        }
    }
    let mut state = seed;
    let mut digit_days = 0usize;
    let mut drop_days = 0usize;
    for _ in 0..days {
        let paper = &bases[(lcg_next(&mut state) as usize) % bases.len()];
        let (text, digits_changed, dropped_line, clean_total_drop) =
            mutate_random_day(&mut state, paper, 5);
        if digits_changed {
            digit_days += 1;
        }
        if dropped_line {
            drop_days += 1;
        }
        let reading = read_mutated_text(paper, &text);
        if clean_total_drop && paper.expected.amount_minor.is_some() {
            assert!(
                !(reading.total_minor.is_some()
                    && !reading.amount_needs_check
                    && reading.total_minor != paper.expected.amount_minor),
                "mutated {} became sure and wrong after dropping a total line: got {:?} wanted {:?} reason={}\ntext:\n{}",
                paper.id,
                reading.total_minor,
                paper.expected.amount_minor,
                reading.reason,
                text
            );
        }
        assert!(
            !reading.reason.is_empty() && !reading.reason.contains(char::is_whitespace),
            "{} produced invalid reason {:?}",
            paper.id,
            reading.reason
        );
    }
    assert!(drop_days > 0, "random days should drop total lines");
    assert!(digit_days > 0, "random days should change digit groups");
}

#[test]
fn random_days_of_text_never_become_sure_and_wrong_when_a_line_is_dropped() {
    hunt_random_days(0x5eed_1234_abcd_9876, 60, true);
}

#[test]
#[ignore = "long manual text hunt; run explicitly with --ignored"]
fn long_manual_random_days_hunt() {
    hunt_random_days(0x0bad_f00d_1357_2468, 5_000, false);
}

fn text_of_length(unit: &str, target: usize) -> String {
    let mut out = String::new();
    while out.len() < target {
        out.push_str(unit);
    }
    let mut cut = target.min(out.len());
    while cut > 0 && !out.is_char_boundary(cut) {
        cut -= 1;
    }
    out.truncate(cut);
    while out.len() < target {
        out.push(' ');
    }
    out
}

fn long_amount_receipt(target: usize) -> String {
    let mut out = String::new();
    let mut index = 0usize;
    while out.len() < target {
        index += 1;
        out.push_str(&format!(
            "HARBOR POINT AUTOCARE\nRECEIPT No. {:05}\nItem {} 12{:02}.50\nSubtotal 1,2{:02}.50\nTOTAL DUE 1,2{:02}.50\nCash 2,000.00\nChange 7{:02}.50\nTel 0917-555-01{:02}\n",
            index,
            index,
            index % 100,
            index % 100,
            index % 100,
            index % 100,
            index % 100
        ));
    }
    out.truncate(target);
    out
}

fn best_cpu_duration(runs: usize, f: impl Fn()) -> Duration {
    let mut best = Duration::MAX;
    for _ in 0..runs {
        let start = Instant::now();
        f();
        best = best.min(start.elapsed());
    }
    best
}

#[test]
fn long_and_hostile_amount_texts_grow_linearly() {
    let ctx = ReadContext::default();
    let receipt_20k = long_amount_receipt(20_000);
    assert_eq!(receipt_20k.len(), 20_000);
    let receipt_5k = long_amount_receipt(5_000);
    assert_eq!(receipt_5k.len(), 5_000);
    let big = best_cpu_duration(2, || {
        let _ = read_total(&receipt_20k, DocumentKind::Receipt, &ctx);
    });
    let small = best_cpu_duration(2, || {
        let _ = read_total(&receipt_5k, DocumentKind::Receipt, &ctx);
    });
    let ratio = big.as_secs_f64() / small.as_secs_f64().max(1e-9);
    println!(
        "perf amounts 20000-char receipt: {big:?} cpu, 5000-char: {small:?} cpu (ratio {ratio:.2}x)"
    );
    assert!(
        big < Duration::from_secs(2),
        "20k amount receipt took too long: {big:?}"
    );
    assert!(
        ratio < 12.0,
        "20k amount receipt should scale about linearly: {small:?} -> {big:?}"
    );

    let hostile: [(&str, &str); 5] = [
        ("one_line_figures", "1,234.50 "),
        ("one_line_peso_figures", "₱1,234.50 "),
        (
            "one_line_labels",
            "TOTAL SUBTOTAL CASH CHANGE TAX DISCOUNT ",
        ),
        (
            "one_line_mixed",
            "TOTAL ₱1,234.50 CASH ₱2,000.00 CHANGE ₱765.50 ",
        ),
        ("one_line_signs", "$ ₱ € £ ¥ ₩ ₹ Rs. kr 円 "),
    ];
    for (name, unit) in hostile {
        let large = text_of_length(unit, 20_000);
        let compact = text_of_length(unit, 5_000);
        let big = best_cpu_duration(2, || {
            let _ = read_total(&large, DocumentKind::Receipt, &ctx);
        });
        let small = best_cpu_duration(2, || {
            let _ = read_total(&compact, DocumentKind::Receipt, &ctx);
        });
        let ratio = big.as_secs_f64() / small.as_secs_f64().max(1e-9);
        println!(
            "perf amounts hostile {name}: 5000 chars {small:?} cpu, 20000 chars {big:?} cpu (ratio {ratio:.2}x)"
        );
        assert!(
            big < Duration::from_secs(2),
            "hostile amount input {name} took too long: {big:?}"
        );
        assert!(
            ratio < 12.0,
            "hostile amount input {name} should stay linear: {small:?} -> {big:?} ({ratio:.1}x)"
        );
    }
}

#[test]
fn country_clues_are_guesses_and_shared_signs_still_let_a_clue_settle() {
    let none = CurrencyChoices::default();
    for (text, want) in [
        ("Quezon City\nTOTAL 100.00", "PHP"),
        ("Philippines\nTOTAL 100.00", "PHP"),
        ("GSTIN 00AAAAA0000A0Z0\nTOTAL 1,000.00", "INR"),
    ] {
        let got = resolve_currency(text, none);
        assert_eq!(got.currency.as_deref(), Some(want), "text {text:?}");
        assert!(got.is_guess, "a clue alone must be confirmed: {text:?}");
    }
    for (text, want) in [
        ("Toronto, ON\nHST included\nTOTAL $14.99", "CAD"),
        ("Seoul, South Korea\nTOTAL ₩15,000", "KRW"),
        ("Cairo, Egypt\nTOTAL £320.00", "EGP"),
    ] {
        let got = resolve_currency(text, none);
        assert_eq!(got.currency.as_deref(), Some(want), "text {text:?}");
        assert!(
            !got.is_guess,
            "a shared sign with a clue still settles: {text:?}"
        );
    }
    let remembered_wins = resolve_currency(
        "Quezon City\nTOTAL 100.00",
        CurrencyChoices {
            shop_currency: Some("USD"),
            usual_currency: None,
        },
    );
    assert_eq!(remembered_wins.currency.as_deref(), Some("USD"));
    assert!(
        !remembered_wins.is_guess,
        "a remembered shop answer is sure"
    );
    let remembered_dollar = resolve_currency(
        "CORNER SHOP\nTOTAL $18.00",
        CurrencyChoices {
            shop_currency: Some("SGD"),
            usual_currency: Some("USD"),
        },
    );
    assert_eq!(remembered_dollar.currency.as_deref(), Some("SGD"));
    assert!(
        !remembered_dollar.is_guess,
        "a remembered shop answer is not a guess"
    );
}

#[test]
fn early_and_late_amount_prefers_amount_on_or_before_due_date() {
    let ctx = ReadContext::default();
    for (text, want_minor, want_currency) in [
        (
            "ALBAY WATERWORKS\nAmount due on or before Jan 10: ₱2,145.60\nAmount due after Jan 10: ₱2,252.88",
            214560,
            "PHP",
        ),
        (
            "RIVERTON UTILITY\nAmount due if paid by Jan 10: US$184.50\nAmount due if paid after Jan 10: US$193.70",
            18450,
            "USD",
        ),
        (
            "NORTHFIELD COUNCIL\nTotal if paid on or before Jan 10: GBP 96.20\nTotal if paid after Jan 10: GBP 101.01",
            9620,
            "GBP",
        ),
        (
            "RIVERPORT BILL\nPaid by Jan 10: US$184.50\nPaid after Jan 10: US$193.70",
            18450,
            "USD",
        ),
        (
            "MERIDIAN POWER\nAmount due on or before Jan 10:\nP2,145.60\nAmount due after Jan 10:\nP2,252.88",
            214560,
            "PHP",
        ),
        (
            "STADTWERKE BEISPIEL\nAmount due until 10 Jan 2027: 1.234,50 EUR\nAmount due after 10 Jan 2027: 1.296,23 EUR",
            123450,
            "EUR",
        ),
        (
            "GENOSSENSCHAFT BEISPIEL\nAmount due on or before Jan 10:\nCHF 1'234.50\nAmount due after Jan 10:\nCHF 1'296.23",
            123450,
            "CHF",
        ),
    ] {
        let got = read_total(text, DocumentKind::Bill, &ctx);
        assert_eq!(got.total_minor, Some(want_minor), "text {text:?}");
        assert!(!got.amount_needs_check, "text {text:?}");
        assert_eq!(got.currency.as_deref(), Some(want_currency), "text {text:?}");
    }
}

#[test]
fn early_and_late_amount_with_unclear_or_only_late_stays_empty() {
    let ctx = ReadContext::default();
    for text in [
        "SAMPLE BILL\nAmount due Jan 10: ₱100.00\nAmount due Jan 15: ₱110.00",
        "SAMPLE BILL\nAmount due on or before Jan 10: US$100.00\nAmount due on or before Jan 12: US$110.00",
        "SAMPLE BILL\nAmount due after Jan 10: ₱110.00",
        "SAMPLE BILL\nAmount due with surcharge: US$110.00",
        "SAMPLE BILL\nAmount due incl. surcharge: ₱110.00",
        "SAMPLE BILL\nAmount due if paid late: ₱110.00",
        "SAMPLE BILL\nAmount due after Jan 10:\nP2,252.88",
    ] {
        let got = read_total(text, DocumentKind::Bill, &ctx);
        assert_eq!(got.total_minor, None, "text {text:?}");
        assert!(got.amount_needs_check, "text {text:?}");
    }
}

#[test]
fn receipt_with_total_tip_and_agreeing_grand_total_reads_grand_total() {
    let ctx = ReadContext::default();
    for (text, want_minor, want_currency) in [
        (
            "HARBORVIEW DINER\nSubtotal 42.00\nTax 3.36\nTotal US$45.36\nTip US$9.00\nGrand Total US$54.36",
            5436,
            "USD",
        ),
        (
            "CAFE BEISPIEL\nZwischensumme 1.000,00 EUR\nMwSt 80,00 EUR\nSumme 1.080,00 EUR\nTip 162,00 EUR\nGrand Total 1.242,00 EUR",
            124200,
            "EUR",
        ),
        (
            "THAMES STREET GRILL\nSubtotal GBP 40.00\nVAT GBP 8.00\nTotal GBP 48.00\nService Charge GBP 4.80\nGrand Total GBP 52.80",
            5280,
            "GBP",
        ),
        (
            "MIDTOWN CAFE\nSubtotal US$42.00\nTax US$3.36\nTotal US$45.36\nTip US$9.00\nService Charge US$5.00\nGrand Total US$59.36",
            5936,
            "USD",
        ),
    ] {
        let got = read_total(text, DocumentKind::Receipt, &ctx);
        assert_eq!(got.total_minor, Some(want_minor), "text {text:?}");
        assert!(!got.amount_needs_check, "text {text:?}");
        assert_eq!(got.currency.as_deref(), Some(want_currency), "text {text:?}");
    }
}

#[test]
fn receipt_tip_list_blank_or_mismatch_never_changes_amount() {
    let ctx = ReadContext::default();
    for text in [
        "MIDTOWN CAFE\nSubtotal US$42.00\nTax US$3.36\nTotal US$45.36\nTip [handwritten] US$9.00",
        "SARI RESTO\nSubtotal ₱42.00\nTax ₱3.36\nTotal ₱45.36\nTip ______",
        "MIDTOWN CAFE\nSubtotal US$42.00\nTax US$3.36\nTotal US$45.36\nSuggested tips:\n15% US$6.80\n18% US$8.16\n20% US$9.07",
    ] {
        let got = read_total(text, DocumentKind::Receipt, &ctx);
        assert_eq!(got.total_minor, Some(4536), "text {text:?}");
        assert!(!got.amount_needs_check, "text {text:?}");
    }
    for text in [
        "MIDTOWN CAFE\nSubtotal US$42.00\nTax US$3.36\nTotal US$45.36\nTip ______\nGrand Total US$54.36",
        "MIDTOWN CAFE\nSubtotal US$42.00\nTax US$3.36\nTotal US$45.36\nSuggested tips:\n15% US$6.80\n18% US$8.16\nGrand Total US$53.52",
        "MIDTOWN CAFE\nSubtotal US$42.00\nTax US$3.36\nTotal US$45.36\nTips\n15% US$6.80\n18% US$8.16\nGrand Total US$53.52",
        "MIDTOWN CAFE\nSubtotal US$42.00\nTax US$3.36\nTotal US$45.36\nTip options: 18% US$8.16\nGrand Total US$53.52",
        "MIDTOWN CAFE\nSubtotal US$42.00\nTax US$3.36\nTotal US$45.36\nTip US$8.00\nGrand Total US$54.36",
        "MIDTOWN CAFE\nSubtotal US$42.00\nTax US$3.36\nTotal US$45.36\nTip US$9.00\nGrand Total US$54.35",
    ] {
        let got = read_total(text, DocumentKind::Receipt, &ctx);
        assert_eq!(got.total_minor, None, "text {text:?}");
        assert!(got.amount_needs_check, "text {text:?}");
    }
}

#[test]
fn whole_numbers_beside_months_stay_amounts_unless_a_real_date_or_bare_year() {
    let ctx = ReadContext::default();
    for (text, want_minor, want_currency) in [
        ("ALBAY RENTAL\nPHP\nTotal rent January 8500", 850000, "PHP"),
        ("CEBU RENTAL\nPHP\nAmount due March 12500", 1250000, "PHP"),
        (
            "DAVAO RENTAL\nPHP\nAmount due 12500 March rent",
            1250000,
            "PHP",
        ),
        ("ILOILO RENTAL\nPHP\nTotal due May 5000", 500000, "PHP"),
        ("BAGUIO STORE\nTotal January PHP 2000", 200000, "PHP"),
        ("Total rent May ₱2026", 202600, "PHP"),
        (
            "LAGUNA BILL\nPHP\nAmount due: 7500 December 2026",
            750000,
            "PHP",
        ),
        ("Total January 2000 PHP", 200000, "PHP"),
        ("CAFE MARS\nTotal Mars 2026 PHP", 202600, "PHP"),
        ("Total may be PHP 2000", 200000, "PHP"),
        ("Amount due may include 5000 PHP", 500000, "PHP"),
        ("Invoice date January 15\nTotal PHP 8500", 850000, "PHP"),
        (
            "Billing date 2026 January 10\nAmount due PHP 4250",
            425000,
            "PHP",
        ),
    ] {
        let got = read_total(text, DocumentKind::Bill, &ctx);
        assert_eq!(got.total_minor, Some(want_minor), "text {text:?}");
        assert!(!got.amount_needs_check, "text {text:?}");
        assert_eq!(
            got.currency.as_deref(),
            Some(want_currency),
            "text {text:?}"
        );
    }
    let day_currency = read_total("Total January PHP 15", DocumentKind::Receipt, &ctx);
    assert_eq!(day_currency.total_minor, Some(1500));
    assert!(!day_currency.amount_needs_check);
    let unlabeled_rent = read_total("Rent May ₱2026", DocumentKind::Bill, &ctx);
    assert_eq!(unlabeled_rent.total_minor, Some(202600));
    let bare_year = read_total(
        "SAMPLE BILL\nAmount due December 2000",
        DocumentKind::Bill,
        &ctx,
    );
    assert_eq!(bare_year.total_minor, None);
    assert!(bare_year.amount_needs_check);
}

#[test]
fn receipt_total_including_surcharge_is_read_while_bill_surcharge_stays_empty() {
    let ctx = ReadContext::default();
    for (text, want_minor, want_currency) in [
        (
            "HARBOR CAFE\nSubtotal AUD 18.45\nTotal incl. surcharge AUD 20.30",
            2030,
            "AUD",
        ),
        ("KIOSK\nTotal including surcharge NZD 45.60", 4560, "NZD"),
    ] {
        let got = read_total(text, DocumentKind::Receipt, &ctx);
        assert_eq!(got.total_minor, Some(want_minor), "text {text:?}");
        assert!(!got.amount_needs_check, "text {text:?}");
        assert_eq!(
            got.currency.as_deref(),
            Some(want_currency),
            "text {text:?}"
        );
    }
    for text in [
        "SAMPLE BILL\nAmount due with surcharge: PHP 110.00",
        "SAMPLE BILL\nAmount due incl. surcharge: PHP 110.00",
    ] {
        let got = read_total(text, DocumentKind::Bill, &ctx);
        assert_eq!(got.total_minor, None, "text {text:?}");
        assert!(got.amount_needs_check, "text {text:?}");
    }
}

#[test]
fn part_payment_beside_a_bigger_balance_or_total_is_never_sure() {
    let ctx = ReadContext::default();
    for (text, part_minor) in [
        (
            "SAMPLE SCHOOL\nPay by Jan 15: PHP 10,000.00\nBalance PHP 30,000.00",
            1000000,
        ),
        (
            "SAMPLE SCHOOL\nTotal tuition PHP 40,000.00\nPay by Jan 15: PHP 10,000.00\nPay by Mar 15: PHP 10,000.00",
            1000000,
        ),
        (
            "NORTHFIELD COLLEGE\nTotal fees GBP 12,000.00\nPay by 15 Jan: GBP 3,000.00\nBalance GBP 9,000.00",
            300000,
        ),
        (
            "LAKESIDE SCHOOL\nFall tuition USD 8,000.00\nPay by Jan 15: USD 2,000.00\nBalance USD 6,000.00",
            200000,
        ),
    ] {
        let got = read_total(text, DocumentKind::Bill, &ctx);
        match got.total_minor {
            None => assert!(got.amount_needs_check, "text {text:?}"),
            Some(value) => {
                assert_eq!(value, part_minor, "text {text:?}");
                assert!(got.amount_needs_check, "text {text:?}");
            }
        }
    }
}

#[test]
fn total_after_discount_reads_payable_total() {
    let ctx = ReadContext::default();
    for (text, want_minor, want_currency) in [
        (
            "HARBOR SHOP\nSubtotal US$50.00\nDiscount US$5.00\nTotal after discount US$45.00",
            4500,
            "USD",
        ),
        (
            "TIENDA DEL SOL\nSubtotal MXN 500.00\nDiscount MXN 50.00\nTotal after discount MXN 450.00",
            45000,
            "MXN",
        ),
    ] {
        let got = read_total(text, DocumentKind::Receipt, &ctx);
        assert_eq!(got.total_minor, Some(want_minor), "text {text:?}");
        assert!(!got.amount_needs_check, "text {text:?}");
        assert_eq!(
            got.currency.as_deref(),
            Some(want_currency),
            "text {text:?}"
        );
    }
}

#[test]
fn times_of_day_are_never_amounts_or_reasons_to_doubt_another_amount() {
    let ctx = ReadContext::default();
    for (text, want_minor, want_currency) in [
        ("PARKING\nPaid until 14:30\nTotal GBP 3.20", 320, "GBP"),
        (
            "PARKING GARAGE\nPaid until 2:05 PM\nTotal USD 12.50",
            1250,
            "USD",
        ),
        (
            "PRAXIS AM MARKT\nAmount due at 09.30 Uhr\nTotal EUR 45,00",
            4500,
            "EUR",
        ),
        ("CINEMA LUMIERE\nSeance 14h30\nTotal EUR 9,50", 950, "EUR"),
        (
            "CINEMA NORTH\nPaid until 23:59:59\nTotal CAD 8.50",
            850,
            "CAD",
        ),
        (
            "REGIONAL BUS\nAmount due at 10 am\nTotal AUD 4.50",
            450,
            "AUD",
        ),
        (
            "CLINIC NORTH\nAmount due at 2:05 PM on Jan 15\nTotal GBP 60.00",
            6000,
            "GBP",
        ),
        (
            "CLINIC EAST\nAmount due at 09.30 Uhr on Jan 15\nTotal EUR 60,00",
            6000,
            "EUR",
        ),
    ] {
        let got = read_total(text, DocumentKind::Receipt, &ctx);
        assert_eq!(got.total_minor, Some(want_minor), "text {text:?}");
        assert!(!got.amount_needs_check, "text {text:?}");
        assert_eq!(
            got.currency.as_deref(),
            Some(want_currency),
            "text {text:?}"
        );
    }
    let bare_dot = read_total("TUCK SHOP\nTotal PHP 09.30", DocumentKind::Receipt, &ctx);
    assert_eq!(bare_dot.total_minor, Some(930));
    assert_eq!(bare_dot.currency.as_deref(), Some("PHP"));
    assert!(!bare_dot.amount_needs_check);
}

#[test]
fn bare_year_or_day_is_skipped_only_when_another_figure_has_currency_or_cents() {
    let ctx = ReadContext::default();
    for (text, want_minor, want_currency) in [
        ("LEASE CO\nTotal rent 2026 PHP 96,000.00", 9600000, "PHP"),
        (
            "NORTHFIELD SCHOOL\nTotal fees 2026 AUD 1,250.50",
            125050,
            "AUD",
        ),
        ("RENT\nTotal rent 15 CAD 2,400.00", 240000, "CAD"),
        ("ECOLE\nTotal scolarite 2026 EUR 1.234,50", 123450, "EUR"),
        ("SCHOOL\nTotal fees 2026 INR 1,25,000.00", 12500000, "INR"),
        ("LEASE CO\nTotal rent 2026 PHP 96000", 9600000, "PHP"),
        ("CLINIC\nAmount due 15 PHP 1,250.00", 125000, "PHP"),
    ] {
        let got = read_total(text, DocumentKind::Bill, &ctx);
        assert_eq!(got.total_minor, Some(want_minor), "text {text:?}");
        assert_eq!(
            got.currency.as_deref(),
            Some(want_currency),
            "text {text:?}"
        );
        assert!(!got.amount_needs_check, "text {text:?}");
    }
    let cents_only = read_total("RENT\nTotal rent 2026 96,000.00", DocumentKind::Bill, &ctx);
    assert_eq!(cents_only.total_minor, Some(9600000));
    assert_eq!(cents_only.currency, None);
    assert_eq!(cents_only.money_direction, Some(MoneyDirection::Out));
    assert!(!cents_only.amount_needs_check);
    let day_cents_only = read_total("RENT\nTotal rent 15 2,400.00", DocumentKind::Bill, &ctx);
    assert_eq!(day_cents_only.total_minor, Some(240000));
    assert_eq!(day_cents_only.currency, None);
    assert!(!day_cents_only.amount_needs_check);
    let neither = read_total("LEASE CO\nTotal rent 2026 96,000", DocumentKind::Bill, &ctx);
    assert_eq!(neither.total_minor, None);
    assert!(neither.amount_needs_check);
}

#[test]
fn total_after_tax_reads_the_final_total_and_before_tax_never_wins() {
    let ctx = ReadContext::default();
    for (text, want_minor, want_currency) in [
        (
            "SHOP\nSubtotal CAD 20.00\nHST CAD 2.60\nTotal after tax CAD 22.60",
            2260,
            "CAD",
        ),
        (
            "SHOP\nTotal before tax GBP 20.00\nVAT GBP 4.00\nTotal after VAT GBP 24.00",
            2400,
            "GBP",
        ),
        (
            "CAFE\nSubtotal AUD 18.00\nGST AUD 1.80\nTotal after GST AUD 19.80",
            1980,
            "AUD",
        ),
        (
            "TIENDA\nSubtotal MXN 100.00\nIVA MXN 16.00\nTotal after IVA MXN 116.00",
            11600,
            "MXN",
        ),
        (
            "BOUTIQUE\nSubtotal EUR 50,00\nTVA EUR 10,00\nTotal after TVA EUR 60,00",
            6000,
            "EUR",
        ),
        (
            "LADEN\nSubtotal EUR 30,00\nMwSt EUR 5,70\nTotal after MwSt EUR 35,70",
            3570,
            "EUR",
        ),
        (
            "SHOP\nTotal before sales tax NZD 50.00\nSales tax NZD 7.50\nTotal after sales tax NZD 57.50",
            5750,
            "NZD",
        ),
        (
            "STORE\nTotal before VAT PHP 100.00\nVAT PHP 12.00\nTotal after VAT PHP 112.00",
            11200,
            "PHP",
        ),
        (
            "WINKEL\nSubtotal EUR 20,00\nBTW EUR 4,20\nTotal after BTW EUR 24,20",
            2420,
            "EUR",
        ),
        (
            "BUTIK\nSubtotal EUR 200,00\nMOMS EUR 50,00\nTotal after MOMS EUR 250,00",
            25000,
            "EUR",
        ),
    ] {
        let got = read_total(text, DocumentKind::Receipt, &ctx);
        assert_eq!(got.total_minor, Some(want_minor), "text {text:?}");
        assert!(!got.amount_needs_check, "text {text:?}");
        assert_eq!(
            got.currency.as_deref(),
            Some(want_currency),
            "text {text:?}"
        );
    }
}

#[test]
fn times_and_years_together_do_not_hide_a_clean_total() {
    let ctx = ReadContext::default();
    for (text, want_minor, want_currency) in [
        (
            "LEASE CO\nPaid until 14:30\nTotal rent 2026 PHP 96,000.00\nOpen 09.30 Uhr",
            9600000,
            "PHP",
        ),
        (
            "CLINIC\nAmount due at 2:05 PM Jan 15 2026\nTotal USD 75.00",
            7500,
            "USD",
        ),
        (
            "PRAXIS\nAmount due at 09.30 Uhr on Jan 15 2026\nTotal EUR 60,00",
            6000,
            "EUR",
        ),
    ] {
        let got = read_total(text, DocumentKind::Bill, &ctx);
        assert_eq!(got.total_minor, Some(want_minor), "text {text:?}");
        assert!(!got.amount_needs_check, "text {text:?}");
        assert_eq!(
            got.currency.as_deref(),
            Some(want_currency),
            "text {text:?}"
        );
    }
}

#[test]
fn broken_label_lines_keep_split_totals_and_currency_sure() {
    let ctx = ReadContext::default();
    let italian = read_total(
        "FERRAMENTA BELLINI\nTOTA\nLE 89,30 EUR\nContanti 100,00\nResto 10,70",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(italian.total_minor, Some(8930), "split TOTALE total");
    assert_eq!(italian.currency.as_deref(), Some("EUR"));
    assert!(!italian.amount_needs_check, "split TOTALE should be sure");

    let french = read_total(
        "ELECTRO SERVICE\nTotal HT 105,00 EUR\nTVA 20% 21,00 EUR\nTotal TTC 126,00 EUR\n\
         Depôt de garantie -30,00 EUR\nSolde à\npayer 96,00 EUR",
        DocumentKind::Invoice,
        &ctx,
    );
    assert_eq!(french.total_minor, Some(9600), "split Solde à payer");
    assert!(!french.amount_needs_check, "deposit explains the balance");

    let indian = read_total(
        "VIDARBHA POWER\nCurrent charges ₹2,356.00\nElectricity duty ₹117.80\n\
         Amou\nnt due\n₹2,473.80",
        DocumentKind::Bill,
        &ctx,
    );
    assert_eq!(indian.total_minor, Some(247380), "split Amount due");
    assert_eq!(indian.currency.as_deref(), Some("INR"));
    assert!(
        !indian.amount_needs_check,
        "split Amount due should be sure"
    );

    let japanese = read_total(
        "東京日本語学校\n請求書\n令和5年1月1日\n授業料 ¥120,000\n教材費 ¥8,000\n合\n計 ¥158,000",
        DocumentKind::Invoice,
        &ctx,
    );
    assert_eq!(japanese.total_minor, Some(158000), "split 合計");
    assert_eq!(japanese.currency.as_deref(), Some("JPY"));
    assert!(!japanese.amount_needs_check, "split 合計 should be sure");

    let next_line = read_total(
        "SRI BALAJI ELECTRONICS\nLED Television ₹1,23,456.00\nCGST 9% ₹11,111.04\n\
         SGST 9% ₹11,111.04\nTo\ntal invoice\n₹1,45,678.08\nPaid by UPI ₹1,45,678.08",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(next_line.total_minor, Some(14567808), "split Total invoice");
    assert_eq!(next_line.currency.as_deref(), Some("INR"));
    assert!(
        !next_line.amount_needs_check,
        "split label before figure is sure"
    );
}

#[test]
fn japanese_era_papers_read_zero_decimal_yen_without_guessing_unknown_yen() {
    let none = CurrencyChoices::default();
    let script_clue = resolve_currency("ドラッグストア\n令和7年8月22日\n合計 ¥3,480", none);
    assert_eq!(script_clue.currency.as_deref(), Some("JPY"));
    assert!(!script_clue.is_guess, "a Japanese era date settles yen");
    let unknown = resolve_currency("文具\nノート ¥1,500\n合計 ¥3,278", none);
    assert_eq!(unknown.currency, None, "plain Japanese still asks");
    assert!(unknown.needs_check);

    let ctx = ReadContext::default();
    let receipt = read_total(
        "ドラッグストア さくら\n令和7年8月22日 11:20\nのど飴 ¥620\nビタミン剤 ¥2,860\n\
         合計 ¥3,480\n内消費税等 ¥316\nお預り ¥5,000\nお釣り ¥1,520",
        DocumentKind::Receipt,
        &ctx,
    );
    assert_eq!(receipt.total_minor, Some(3480));
    assert_eq!(receipt.currency.as_deref(), Some("JPY"));
    assert!(!receipt.amount_needs_check);

    let payment = read_total(
        "令和7年度 住民税 納付書\n発行日 令和7年8月22日\n納期限 令和7年9月8日\n\
         納付金額 ¥32,500\n第4期分",
        DocumentKind::Bill,
        &ctx,
    );
    assert_eq!(payment.total_minor, Some(32500));
    assert_eq!(payment.currency.as_deref(), Some("JPY"));
    assert!(!payment.amount_needs_check);
}

#[test]
fn polish_turkish_thai_and_arabic_totals_are_read_with_their_currency() {
    let none = CurrencyChoices::default();
    let polish = read_total(
        "SKLEP SPOŻYWCZY\nChleb 4,50\nMleko 3,20\nRazem 25,00\nPTU 5% wliczony\n\
         DO ZAPŁATY\n25,00 zł\nGotówka 50,00\nReszta 25,00",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(polish.total_minor, Some(2500));
    assert_eq!(polish.currency.as_deref(), Some("PLN"));
    assert!(!polish.amount_needs_check);
    let polish_choice =
        resolve_currency("SKLEP SPOŻYWCZY\nRazem 25,00\nDO ZAPŁATY\n25,00 zł", none);
    assert_eq!(polish_choice.currency.as_deref(), Some("PLN"));
    assert!(!polish_choice.is_guess);

    let turkish = read_total(
        "İSTANBUL TAKSİ\nAçılış ücreti 45,00 TL\nMesafe 86,50 TL\nToplam 13150 TL\n\
         KDV dahil\nNakit 200,00 TL\nPara üstü 68,50 TL",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(turkish.total_minor, Some(13150));
    assert!(turkish.amount_needs_check, "lost decimal stays marked");
    assert_eq!(turkish.currency.as_deref(), Some("TRY"));

    let thai = read_total(
        "ร้านก๋วยเตี๋ยว\nก๋วยเตี๋ยว 145.00\nน้ำดื่ม 40.00\nรวมทั้งสิ้น 185.0O บาท\n\
         ภาษีมูลค่าเพิ่ม 7% รวมแล้ว 12.10\nรับเงิน 500.00 บาท\nทอน 315.00 บาท",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(thai.total_minor, Some(18500));
    assert_eq!(thai.currency.as_deref(), Some("THB"));
    assert!(!thai.amount_needs_check);

    let arabic = read_total(
        "مطعم الأصيل\nالرياض\nالتاريخ 08/02/2025\nكبسة 95.00\nسلطة 15.00\nمشروب 5.00\n\
         المجموع 115.00\nضريبة القيمة المضافة 15% مشمولة 15.00\nالإجمالي 115.00 ريال\n\
         نقداً 150.00\nالباقي 35.00",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(arabic.total_minor, Some(11500));
    assert_eq!(arabic.currency.as_deref(), Some("SAR"));
    assert!(!arabic.amount_needs_check);
    let arabic_choice = resolve_currency("مطعم الأصيل\nالرياض\nالإجمالي 115.00 ريال", none);
    assert_eq!(arabic_choice.currency.as_deref(), Some("SAR"));
    assert!(!arabic_choice.is_guess);
}

#[test]
fn transport_fare_and_restbetrag_deposit_are_not_marked_or_overridden() {
    let fare = read_total(
        "RIFT VALLEY SHUTTLE\nFare KSh 150.00\nPaid KSh 200.00\nChange KSh 50.00",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(fare.total_minor, Some(15000));
    assert_eq!(fare.currency.as_deref(), Some("KES"));
    assert!(!fare.amount_needs_check, "fare is the amount due");

    let rest = read_total(
        "KFZ-WERKSTATT\nRechnungsbetrag 300,00 EUR\nAnzahlung erhalten -100,00 EUR\n\
         Restbetrag zu zahlen\n200,00 EUR\nGewährleistung 24 Monate",
        DocumentKind::Invoice,
        &ReadContext::default(),
    );
    assert_eq!(rest.total_minor, Some(20000));
    assert_eq!(rest.currency.as_deref(), Some("EUR"));
    assert!(!rest.amount_needs_check, "deposit explains the rest");

    let chinese = read_total(
        "永康超市\n大米 39.90\n鸡蛋 12.80\n青菜 8.50\n总计\nCNY 61.20\n\
         其中增值税已包含 7.04\n微信支付 61.20",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(chinese.total_minor, Some(6120));
    assert_eq!(chinese.currency.as_deref(), Some("CNY"));
    assert!(!chinese.amount_needs_check);

    let french = read_total(
        "MARCHÉ RIVOLI\nTotal articles 10,50\nRemise fidélité -0,50\nSOUS-TOTAL 10,00\n\
         TVA 5,5 % incluse 0,52\nTOTAL TTC\n10,00 EUR\nEspèces 20,00\nRendu 10,00",
        DocumentKind::Receipt,
        &ReadContext::default(),
    );
    assert_eq!(french.total_minor, Some(1000));
    assert_eq!(french.currency.as_deref(), Some("EUR"));
    assert!(!french.amount_needs_check);
}

fn read_receipt(text: &str) -> AmountReading {
    read_total(text, DocumentKind::Receipt, &ReadContext::default())
}

#[test]
fn a_balance_beside_a_different_amount_is_never_taken_as_the_total() {
    for text in [
        "Amount PHP 5,000.00\nFee PHP 15.00\nBalance PHP 20,000.00",
        "Amount 5,000.00\nBalance 20,000.00",
        "Amount PHP 150.00\nRemaining Balance PHP 900.00",
        "WITHDRAWAL PHP 2,000.00\nBALANCE PHP 8,000.00",
    ] {
        let reading = read_receipt(text);
        assert_eq!(reading.total_minor, None, "{text}");
        assert!(reading.amount_needs_check, "{text}");
    }
    let alone = read_receipt("Balance PHP 900.00");
    assert_eq!(alone.total_minor, Some(90000));
}

#[test]
fn weights_and_litres_are_not_money() {
    let fuel = read_receipt("Fuel Stop\nTOTAL LITERS 32.50\nAMOUNT PHP 1,950.00");
    assert_eq!(fuel.total_minor, Some(195000));
    let parcel = read_receipt("TOTAL WEIGHT 2.50 kg\nTOTAL 300.00");
    assert_eq!(parcel.total_minor, Some(30000));
    let litres = read_receipt("Total Litres 40.00\nTotal Amount 2,400.00");
    assert_eq!(litres.total_minor, Some(240000));
}

#[test]
fn refund_headings_in_other_languages_are_not_payments() {
    for heading in [
        "STORNO",
        "REMBOURSEMENT",
        "DEVOLUCIÓN",
        "RESO MERCE",
        "REEMBOLSO",
        "返品",
    ] {
        let reading = read_receipt(&format!("Shop\n{heading}\nTOTAL EUR 12.00"));
        assert_eq!(reading.total_minor, None, "{heading}");
        assert_eq!(
            reading.money_direction,
            Some(MoneyDirection::In),
            "{heading}"
        );
        assert!(reading.amount_needs_check, "{heading}");
    }
}

#[test]
fn a_void_or_declined_slip_is_marked_to_check() {
    for stamp in [
        "*** VOID ***",
        "VOIDED",
        "TRANSACTION CANCELLED",
        "CARD DECLINED",
        "DECLINED",
        "Payment Failed",
    ] {
        let reading = read_receipt(&format!("Shop\nTOTAL PHP 45.00\n{stamp}"));
        assert!(reading.amount_needs_check, "{stamp}");
    }
    let small_print = read_receipt("Shop\nTOTAL PHP 45.00\nVOID WHERE PROHIBITED");
    assert!(!small_print.amount_needs_check);
}

#[test]
fn an_international_phone_number_is_not_an_amount() {
    for number in ["+63 917 555 1234", "+44 20 7946 0958", "+1 202 555 0147"] {
        let reading = read_receipt(&format!("Shop\nTOTAL\n{number}"));
        assert_eq!(reading.total_minor, None, "{number}");
    }
}

#[test]
fn absurdly_long_figures_never_overflow_the_sums() {
    let lines = "Discount 90000000000000000.00\nDeposit 90000000000000000.00\n".repeat(200);
    for text in [
        format!("TOTAL 5.00\n{lines}"),
        format!("TOTAL 500.00\n{lines}BALANCE 5.00"),
    ] {
        read_total(&text, DocumentKind::Bill, &ReadContext::default());
        read_receipt(&text);
    }
}

#[test]
fn a_day_count_in_a_footer_about_transfers_does_not_hide_the_balance() {
    for text in [
        "Payment by bank transfer within 7 days\nBalance PHP 450.00",
        "Balance PHP 450.00\nBank transfer accepted 24 7",
    ] {
        assert_eq!(read_receipt(text).total_minor, Some(45000), "{text}");
    }
}

#[test]
fn a_total_in_money_is_still_read_when_its_line_also_names_a_unit() {
    let laundry = read_receipt("Laundry\nTOTAL KG 5 PHP 250.00");
    assert_eq!(laundry.total_minor, Some(25000));
    let power = read_receipt("TOTAL KWH CHARGES PHP 2,500.00");
    assert_eq!(power.total_minor, Some(250000));
}

const EXAMPLE_A: &str = "\
OFFICIAL RECEIPT
GARDEN CARE, DESIGN & MAINTENANCE
PAYMENT CONFIRMED
PAID IN FULL
RECEIVED FROM
Sample Hills Homeowners Assoc., Inc.
ISSUED BY
Dalisay M. Halimbawa
Lead Gardener
Receipt no.
OR-SH-20261013
Billing period
October 2026
Payment method
GCash
Date paid
OCTOBER-13-2026
Ref: 1000 200 300400
DESCRIPTION RATE STATUS AMOUNT
Lawn Design & Updates
Standard No Charge ₱0.00
Tools & Storage
Garden Plan Included ₱0.00
Monthly Garden Care
Monthly Paid ₱2,500.00
Total Amount Paid: ₱2,500.00
Balance Due: ₱0.00
AUTHORIZED SIGNATURE
Dalisay M. Halimbawa
Lead Gardener";

#[test]
fn example_a_receipt_with_zero_balance_is_still_a_payment() {
    let reading = read_total(EXAMPLE_A, DocumentKind::Receipt, &ReadContext::default());
    assert_eq!(reading.total_minor, Some(250000));
    assert_eq!(reading.currency.as_deref(), Some("PHP"));
    assert_eq!(reading.money_direction, Some(MoneyDirection::Out));
    assert!(!reading.amount_needs_check);
}

#[test]
fn positive_totals_are_payments_beside_zero_balances_and_zero_lines() {
    let cases = [
        (
            DocumentKind::Receipt,
            "OFFICIAL RECEIPT\nGARDEN SHOP\n\
             DESCRIPTION AMOUNT STATUS RATE\n\
             Lawn Design & Updates ₱2,500.00 Monthly Paid\n\
             Tools & Storage ₱0.00 Garden Plan Included\n\
             Trim & Clean ₱0.00 Standard No Charge\n\
             balance due: php 0.00\n\
             total amount paid: php 2,500.00",
            250000,
        ),
        (
            DocumentKind::Receipt,
            "CERTIFICATE OF WARRANTY\nSAMPLE LAMP\n\
             Product: Desk Lamp Model DL-26\n\
             TOTAL AMOUNT PAID: PHP 2,500.00\n\
             BALANCE DUE: PHP 0.00\n\
             No Charge PHP 0.00\nWaived PHP 0.00\nIncluded PHP 0.00",
            250000,
        ),
        (
            DocumentKind::Bill,
            "SERVICE BILL\nSAMPLE OFFICE\n\
             Monthly Garden Care PHP 1,200.00\n\
             Waived PHP 0.00\nIncluded PHP 0.00\n\
             Total: PHP 1,200.00\n\
             Balance due: PHP 0.00\nPAID",
            120000,
        ),
        (
            DocumentKind::Invoice,
            "INVOICE\nSAMPLE TRADING\n\
             TOTAL AMOUNT DUE: PHP 0.00\n\
             TOTAL AMOUNT PAID: PHP 2,500.00\n\
             Standard No Charge PHP 0.00",
            250000,
        ),
    ];
    for (kind, text, want) in cases {
        let got = read_total(text, kind, &php_ctx());
        assert_eq!(got.total_minor, Some(want), "text {text:?}");
        assert_eq!(got.currency.as_deref(), Some("PHP"), "text {text:?}");
        assert_eq!(
            got.money_direction,
            Some(MoneyDirection::Out),
            "text {text:?}"
        );
        assert!(!got.amount_needs_check, "text {text:?} got {got:?}");
    }
}

#[test]
fn conflicting_positive_totals_beside_zero_balance_keep_an_amount_and_ask() {
    let got = read_total(
        "OFFICIAL RECEIPT\nSAMPLE SHOP\n\
         Total Charges: PHP 1,500.00\n\
         Total Amount Paid: PHP 1,200.00\n\
         Balance Due: PHP 0.00",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert!(
        matches!(got.total_minor, Some(value) if value == 120000 || value == 150000),
        "got {got:?}"
    );
    assert_eq!(got.money_direction, Some(MoneyDirection::Out));
    assert!(got.amount_needs_check);
}

#[test]
fn free_quoted_and_unpaid_papers_keep_their_not_payment_answer() {
    let discounted = read_total(
        "SAMPLE CLINIC\nConsultation 500.00\n100% Discount -500.00\nTOTAL PHP 0.00",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(discounted.total_minor, Some(0));
    assert_eq!(discounted.money_direction, Some(MoneyDirection::NotPayment));

    let quote = read_total(
        "MALAYA TRADING\nQUOTATION - NOT AN INVOICE\nTotal Quote PHP 5,000.00\nBalance Due PHP 0.00",
        DocumentKind::Receipt,
        &php_ctx(),
    );
    assert_eq!(quote.total_minor, None);
    assert_eq!(quote.money_direction, Some(MoneyDirection::NotPayment));

    let pending = read_total(
        "SAMPLE SHOP\nINVOICE\nTotal Amount Paid: PHP 2,500.00\nBalance Due: PHP 0.00\nNot yet paid",
        DocumentKind::Invoice,
        &php_ctx(),
    );
    assert_eq!(pending.total_minor, None);
    assert_eq!(pending.money_direction, Some(MoneyDirection::NotPayment));
}

#[test]
fn bank_transfer_with_equal_amount_and_total_does_not_need_check() {
    let cases = [
        "Transfer Receipt\nFrom: Sample Sender\nTo: Dalisay M. Halimbawa\n\
         Amount PHP 4,000.00\nTotal Amount PHP 4,000.00\n13 Oct 2026\nRef No. 123456\n",
        "Bank Transfer\nFrom Sample Sender\nTo Dalisay M. Halimbawa\n\
         Amount PHP 4,000.00\nTotal Amount Sent PHP 4,000.00\n13 Oct 2026\nRef No. 123456\n",
        "Fund Transfer\nTotal Amount PHP 4,000.00\nAmount PHP 4,000.00\n13 Oct 2026\n",
    ];
    for text in cases {
        let got = read_total(text, DocumentKind::PaymentScreenshot, &php_ctx());
        assert_eq!(got.total_minor, Some(400000), "text {text:?}");
        assert_eq!(got.currency.as_deref(), Some("PHP"), "text {text:?}");
        assert_eq!(
            got.money_direction,
            Some(MoneyDirection::Out),
            "text {text:?}"
        );
        assert!(!got.amount_needs_check, "text {text:?} got {got:?}");
    }
}

#[test]
fn sent_bank_page_with_masked_account_and_equal_amounts_does_not_need_check() {
    let text = "Back to Notifications\nSent!\nCreated on\nMar 02, 2026 09:15 AM\n\
                Reference no.\nXX-20260302-00000000\nInvoice no.\n000000\nFavorite\n\
                To DALISAY HALIMBAWA\nSampaguita Bank Corporation\n000000000000\n\
                From NARRA SAVINGS ACCOUNT\n........0000\nAmount PHP 4,000.00\n\
                Send Money via\nTotal Amount PHP 4,000.00\nPrint\nOK\n";
    for kind in [
        DocumentKind::PaymentScreenshot,
        DocumentKind::Receipt,
        DocumentKind::Invoice,
    ] {
        let got = read_total(text, kind, &php_ctx());
        assert_eq!(got.total_minor, Some(400000), "kind {kind:?} got {got:?}");
        assert_eq!(got.currency.as_deref(), Some("PHP"), "kind {kind:?}");
        assert_eq!(
            got.money_direction,
            Some(MoneyDirection::Out),
            "kind {kind:?} got {got:?}"
        );
        assert!(!got.amount_needs_check, "kind {kind:?} got {got:?}");
    }
}

#[test]
fn sent_bank_page_with_a_fee_keeps_the_check_and_todays_reading() {
    let text = "Back to Notifications\nSent!\nCreated on\nMar 02, 2026 09:15 AM\n\
                Reference no.\nXX-20260302-00000000\nInvoice no.\n000000\nFavorite\n\
                To DALISAY HALIMBAWA\nSampaguita Bank Corporation\n000000000000\n\
                From NARRA SAVINGS ACCOUNT\n........0000\nAmount PHP 4,000.00\n\
                Fee PHP 50.00\nTotal Amount PHP 4,050.00\nPrint\nOK\n";
    let got = read_total(text, DocumentKind::PaymentScreenshot, &php_ctx());
    assert_eq!(got.total_minor, Some(405000), "got {got:?}");
    assert_eq!(got.currency.as_deref(), Some("PHP"), "got {got:?}");
    assert_eq!(got.money_direction, Some(MoneyDirection::Out));
    assert!(
        got.amount_needs_check,
        "fee difference keeps check: {got:?}"
    );
}
