//! The Money page's core: the book, possible doubles and the CSV. All papers are invented.

mod common;

use common::temp_dir;
use ligpit_lib::commands::{AppState, MoneyBook};
use ligpit_lib::metadata::{self, Metadata};
use ligpit_lib::money::{self, DocKind, MoneyDirection, MoneyRecord, MoneySource};
use ligpit_lib::money_csv::csv;
use ligpit_lib::money_doubles::reference_in;
use ligpit_lib::ocr::{OcrEngine, OcrError, OcrOutput};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use tempfile::TempDir;

struct NoEngine;

impl OcrEngine for NoEngine {
    fn ocr_image(&self, _image: &image::DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        Err(OcrError::Engine)
    }
}

struct Fixture {
    _temp: TempDir,
    root: PathBuf,
    state: Arc<AppState>,
}

fn fixture(name: &str) -> Fixture {
    let temp = temp_dir(name);
    let root = temp.path().join("Vault");
    let state = Arc::new(AppState::new(
        temp.path().join("app-data"),
        Arc::new(NoEngine),
    ));
    state.vault_choose(&root).expect("vault");
    Fixture {
        _temp: temp,
        root,
        state,
    }
}

/// One invented filed paper with its records beside it. Returns its hash.
fn paper(root: &Path, rel: &str, shop: &str, date: &str, money: Option<(&str, &str)>) -> String {
    let bytes = format!("invented paper {rel}");
    let sha: String = Sha256::digest(bytes.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, bytes).unwrap();
    let mut details = Metadata::new(sha.clone(), rel.to_string());
    details.store = Some(shop.to_string());
    details.date = Some(date.to_string());
    metadata::write_metadata(root, &details).unwrap();
    if let Some((total, currency)) = money {
        let mut record = MoneyRecord::new(
            sha.clone(),
            rel.to_string(),
            DocKind::Receipt,
            MoneySource::Read,
        );
        record.total_minor = Some(total.to_string());
        record.currency = Some(currency.to_string());
        record.places = if currency == "KWD" { 3 } else { 2 };
        record.money_direction = Some(MoneyDirection::Out);
        money::write(root, &record).unwrap();
    }
    sha
}

fn book(fx: &Fixture) -> MoneyBook {
    fx.state.rebuild_index().expect("index");
    fx.state.money_book().expect("book")
}

fn id_of(book: &MoneyBook, shop: &str) -> i64 {
    book.papers
        .iter()
        .find(|paper| paper.store.as_deref() == Some(shop))
        .expect("paper")
        .id
}

#[test]
fn the_book_holds_each_money_paper_as_saved() {
    let fx = fixture("book-saved");
    paper(
        &fx.root,
        "Bills/a.png",
        "Kopi Alon",
        "2026-12-02",
        Some(("-1234567", "KWD")),
    );
    paper(
        &fx.root,
        "Receipts/b.png",
        "Lantern Books",
        "2026-12-03",
        None,
    );
    let empty = paper(
        &fx.root,
        "Receipts/c.png",
        "Corner Shop",
        "2026-12-04",
        None,
    );
    let mut record = MoneyRecord::new(empty, "Receipts/c.png", DocKind::Receipt, MoneySource::Read);
    record.money_direction = Some(MoneyDirection::Out);
    record.amount_needs_check = true;
    money::write(&fx.root, &record).unwrap();

    let book = book(&fx);
    assert_eq!(book.today.len(), 10);
    assert_eq!(book.papers.len(), 2, "a paper with no record is not money");
    let first = &book.papers[0];
    assert_eq!(first.total_minor.as_deref(), Some("-1234567"));
    assert_eq!(first.currency.as_deref(), Some("KWD"));
    assert_eq!(first.places, 3);
    assert_eq!(first.drawer.as_deref(), Some("Bills"));
    assert_eq!(first.date.as_deref(), Some("2026-12-02"));
    let second = &book.papers[1];
    assert_eq!(second.total_minor, None);
    assert_eq!(second.currency, None);
    assert!(second.amount_needs_check);
    assert!(book.problems.is_empty());
}

#[test]
fn a_damaged_or_newer_record_is_counted_and_named() {
    let fx = fixture("book-damaged");
    let a = paper(
        &fx.root,
        "Receipts/torn.png",
        "Kopi Alon",
        "2026-12-02",
        None,
    );
    let b = paper(
        &fx.root,
        "Receipts/newer.png",
        "Kopi Alon",
        "2026-12-02",
        None,
    );
    std::fs::create_dir_all(money::money_dir(&fx.root)).unwrap();
    std::fs::write(money::record_path(&fx.root, &a), "{").unwrap();
    std::fs::write(money::record_path(&fx.root, &b), "{\"version\":9}").unwrap();

    let book = book(&fx);
    assert!(book.papers.is_empty());
    let named: Vec<(&str, &str)> = book
        .problems
        .iter()
        .map(|problem| (problem.name.as_str(), problem.reason.as_str()))
        .collect();
    assert_eq!(named, [("newer.png", "newer"), ("torn.png", "damaged")]);
}

fn two_alike(name: &str) -> (Fixture, String, String) {
    let fx = fixture(name);
    let a = paper(
        &fx.root,
        "Bills/a.png",
        "Hilltop Power",
        "2026-12-02",
        Some(("184000", "PHP")),
    );
    let b = paper(
        &fx.root,
        "Receipts/b.png",
        "Hilltop Power",
        "2026-12-05",
        Some(("184000", "PHP")),
    );
    (fx, a, b)
}

#[test]
fn doubles_need_one_currency_and_one_amount_close_in_date() {
    let (fx, _, _) = two_alike("doubles-rules");
    for (rel, date, total, currency) in [
        ("Receipts/usd.png", "2026-12-02", "184000", "USD"),
        ("Receipts/late.png", "2026-12-20", "184000", "PHP"),
        ("Receipts/other.png", "2026-12-02", "184001", "PHP"),
    ] {
        paper(
            &fx.root,
            rel,
            "Hilltop Power",
            date,
            Some((total, currency)),
        );
    }
    let book = book(&fx);
    assert_eq!(book.doubles.len(), 1);
    let double = &book.doubles[0];
    assert_eq!(double.ids.len(), 2);
    assert!(double.ids.contains(&double.count_id));
    assert_eq!(double.decision, None);
    assert_eq!(double.reason, "Same shop and amount, dates close together.");
}

#[test]
fn an_answer_survives_rebuild_move_and_rename_and_can_be_taken_back() {
    let (fx, _, _) = two_alike("doubles-answer");
    let first = book(&fx);
    let ids = first.doubles[0].ids.clone();
    fx.state.money_decide_double(&ids, Some("same")).unwrap();
    fx.state.rename_file(ids[0], "renamed").unwrap();
    fx.state.move_file(ids[1], "Important", None).unwrap();
    let after = book(&fx);
    assert_eq!(after.doubles.len(), 1);
    assert_eq!(after.doubles[0].decision.as_deref(), Some("same"));

    let ids = after.doubles[0].ids.clone();
    fx.state.money_decide_double(&ids, None).unwrap();
    assert_eq!(book(&fx).doubles[0].decision, None);

    let ids = book(&fx).doubles[0].ids.clone();
    fx.state
        .money_decide_double(&ids, Some("different"))
        .unwrap();
    assert!(book(&fx).doubles.is_empty());
    fx.state.money_decide_double(&ids, None).unwrap();
    assert_eq!(book(&fx).doubles.len(), 1);
}

#[test]
fn a_changed_amount_ends_one_payment() {
    let (fx, _, b) = two_alike("doubles-changed-amount");
    let first = book(&fx);
    let ids = first.doubles[0].ids.clone();
    fx.state
        .money_decide_double(&ids, Some("same"))
        .expect("answer");

    let mut record = money::read(&fx.root, &b).unwrap().expect("record");
    record.total_minor = Some("99900".to_string());
    money::write(&fx.root, &record).unwrap();

    assert!(book(&fx).doubles.is_empty(), "both amounts must be counted");
}

#[test]
fn an_answer_about_three_papers_outlives_one_of_them_and_reaches_another_computer() {
    let (fx, _, b) = two_alike("doubles-three");
    paper(
        &fx.root,
        "Receipts/c.png",
        "Hilltop Power",
        "2026-12-06",
        Some(("184000", "PHP")),
    );
    let ids = book(&fx).doubles[0].ids.clone();
    assert_eq!(ids.len(), 3);
    fx.state.money_decide_double(&ids, Some("same")).unwrap();

    // Another computer: only the files travel.
    let other = fixture("doubles-synced");
    copy_tree(&fx.root, &other.root);
    std::fs::remove_file(other.root.join("Receipts/b.png")).unwrap();
    money::remove(&other.root, &b).unwrap();
    let synced = book(&other);
    assert_eq!(synced.doubles.len(), 1);
    assert_eq!(synced.doubles[0].ids.len(), 2);
    assert_eq!(synced.doubles[0].decision.as_deref(), Some("same"));
}

#[test]
fn a_new_paper_is_asked_about_without_undoing_an_answer() {
    let (fx, _, _) = two_alike("doubles-new");
    let ids = book(&fx).doubles[0].ids.clone();
    fx.state.money_decide_double(&ids, Some("same")).unwrap();
    paper(
        &fx.root,
        "Receipts/c.png",
        "Hilltop Power",
        "2026-12-06",
        Some(("184000", "PHP")),
    );
    let next = book(&fx);
    assert_eq!(next.doubles.len(), 2);
    let asked = next.doubles.iter().find(|d| d.decision.is_none()).unwrap();
    assert_eq!(asked.ids.len(), 2);
    fx.state
        .money_decide_double(&asked.ids, Some("different"))
        .unwrap();
    let last = book(&fx);
    assert_eq!(last.doubles.len(), 1);
    assert_eq!(last.doubles[0].decision.as_deref(), Some("same"));
    assert!(id_of(&last, "Hilltop Power") > 0);
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

#[test]
fn a_reference_number_is_found_but_an_account_one_is_not() {
    assert_eq!(
        reference_in("Paid\nRef. No: 9012 345 678901").as_deref(),
        Some("9012345678901")
    );
    assert_eq!(
        reference_in("REFERENCE NUMBER\nHP-4471-22").as_deref(),
        Some("HP447122")
    );
    assert_eq!(reference_in("Account reference no. 00123456"), None);
    assert_eq!(reference_in("For your reference only"), None);
}

#[test]
fn csv_keeps_names_whole_and_runs_no_formula() {
    let rows: Vec<Vec<String>> = [
        ["Shop", "Amount"],
        ["Aling Nena's, \"Corner\"", "₱1,200.00"],
        ["=HYPERLINK(\"x\")", "-12.50"],
        [" @cmd", "+1+1"],
        ["\tTab", "-2+3"],
    ]
    .iter()
    .map(|row| row.iter().map(|cell| cell.to_string()).collect())
    .collect();
    assert_eq!(
        csv(&rows),
        "\u{feff}Shop,Amount\r\n\
         \"Aling Nena's, \"\"Corner\"\"\",\"₱1,200.00\"\r\n\
         \"'=HYPERLINK(\"\"x\"\")\",-12.50\r\n\
         ' @cmd,'+1+1\r\n\
         '\tTab,'-2+3\r\n"
    );
}

/// Run alone for the number: `cargo test --test money_book -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn five_thousand_papers() {
    let fx = fixture("book-5000");
    for i in 0..5000 {
        paper(
            &fx.root,
            &format!("Receipts/{i}.png"),
            ["Kopi Alon", "Lantern Books", "Quay Hardware"][i % 3],
            &format!("2026-{:02}-{:02}", i % 12 + 1, i % 28 + 1),
            Some((&format!("{}", 1000 + i % 400), "PHP")),
        );
    }
    fx.state.rebuild_index().expect("index");
    for _ in 0..3 {
        let start = Instant::now();
        let book = fx.state.money_book().expect("book");
        println!(
            "money_book: {} papers, {} groups, {:?}",
            book.papers.len(),
            book.doubles.len(),
            start.elapsed()
        );
    }
}
