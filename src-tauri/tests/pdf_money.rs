//! What saving new PDFs made from a bill's pages does to Money today.
//! These tests record current behavior: a new file gets its own money record
//! and can be counted again beside the original. All papers are invented.

mod common;

use common::pdf_clean_fixtures_more::build_text_pages;
use common::{temp_dir, write_file, WAIT_TIMEOUT};
use ligpit_lib::commands::pdftools::{NewPdfFile, NewPdfPage};
use ligpit_lib::commands::{AppState, MoneyBook};
use ligpit_lib::money;
use ligpit_lib::ocr::{OcrEngine, OcrError, OcrOutput};
use std::path::PathBuf;
use std::sync::Arc;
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

fn settle(fx: &Fixture) {
    assert!(
        fx.state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "OCR should finish"
    );
    assert!(
        fx.state.wait_until_money_idle(WAIT_TIMEOUT),
        "money work should finish"
    );
}

fn index(fx: &Fixture) {
    fx.state.rebuild_index().expect("rebuild");
    settle(fx);
}

fn open_pdf(fx: &Fixture, rel: &str) -> String {
    let (folder, name) = rel.rsplit_once('/').expect("folder and name");
    let id = fx
        .state
        .list_pdfs()
        .expect("PDFs")
        .into_iter()
        .find(|paper| paper.name == name && paper.folder == folder)
        .unwrap_or_else(|| panic!("no listed PDF at {rel}"))
        .id;
    let opened = fx.state.open_pdf(&id, None).expect("open PDF");
    assert!(
        opened.pages.iter().all(|page| !page.damaged),
        "all pages readable"
    );
    id
}

fn page(paper: &str, index: usize) -> NewPdfPage {
    NewPdfPage {
        paper: paper.to_string(),
        index,
        turn: 0,
    }
}

fn save(fx: &Fixture, job: &str, files: Vec<NewPdfFile>) -> Vec<String> {
    let names = fx.state.save_pdfs(&files, job).expect("save PDFs");
    settle(fx);
    names
}

fn file(name: &str, folder: &str, pages: Vec<NewPdfPage>) -> NewPdfFile {
    NewPdfFile {
        name: name.to_string(),
        folder: folder.to_string(),
        pages,
    }
}

fn bill_pages() -> Vec<u8> {
    build_text_pages(&[
        "BAYANIHAN ELECTRIC COOPERATIVE",
        "ELECTRICITY BILL",
        "Ref No: 123456",
        "Date: 2026-03-14",
        "TOTAL PHP 1,250.00",
    ])
}

fn bill(fx: &Fixture) -> String {
    write_file(
        &fx.root.join("Bills/2026/electricity-bill.pdf"),
        &bill_pages(),
    );
    index(fx);
    open_pdf(fx, "Bills/2026/electricity-bill.pdf")
}

fn shelf_row(fx: &Fixture, path: &str) -> ligpit_lib::commands::FileView {
    fx.state
        .list_shelf("Bills")
        .expect("Bills shelf")
        .into_iter()
        .find(|row| row.path == path)
        .unwrap_or_else(|| panic!("no filed paper at {path}"))
}

fn amount(fx: &Fixture, path: &str) -> (Option<String>, Option<String>) {
    let row = shelf_row(fx, path);
    let record = money::read(&fx.root, &row.sha256)
        .expect("read money record")
        .unwrap_or_else(|| panic!("no money record for {path}"));
    (record.total_minor, record.currency)
}

fn book(fx: &Fixture) -> MoneyBook {
    let book = fx.state.money_book().expect("money book");
    assert!(book.problems.is_empty(), "problems: {:?}", book.problems);
    book
}

fn total_of(book: &MoneyBook) -> i64 {
    book.papers
        .iter()
        .filter_map(|paper| paper.total_minor.as_deref())
        .map(|value| value.parse::<i64>().expect("whole minor units"))
        .sum()
}

fn assert_one_open_double(book: &MoneyBook, mut ids: Vec<i64>) {
    assert_eq!(book.doubles.len(), 1, "doubles: {:?}", book.doubles);
    let double = &book.doubles[0];
    assert_eq!(double.decision, None, "Money asks about the pair");
    assert!(
        double.reason.contains("123456"),
        "reason: {}",
        double.reason
    );
    ids.sort_unstable();
    let mut got = double.ids.clone();
    got.sort_unstable();
    assert_eq!(got, ids);
    assert!(ids.contains(&double.count_id));
}

#[test]
fn a_copy_of_a_bill_is_counted_again_in_money() {
    let fx = fixture("pdf-money-copy");
    let source = bill(&fx);
    let before = book(&fx);
    assert_eq!(before.papers.len(), 1);
    assert_eq!(total_of(&before), 125_000);
    assert_eq!(
        amount(&fx, "Bills/2026/electricity-bill.pdf"),
        (Some("125000".to_string()), Some("PHP".to_string()))
    );

    let names = save(
        &fx,
        "copy",
        vec![file(
            "electricity-bill_copy",
            "Bills/2026",
            (0..5).map(|index| page(&source, index)).collect(),
        )],
    );
    assert_eq!(names, vec!["electricity-bill_copy.pdf"]);

    let copied = "Bills/2026/electricity-bill_copy.pdf";
    assert_eq!(
        amount(&fx, copied),
        (Some("125000".to_string()), Some("PHP".to_string()))
    );
    let after = book(&fx);
    assert_eq!(
        after.papers.len(),
        2,
        "the original and the copy are both money papers"
    );
    assert_eq!(total_of(&after), 250_000, "the bill is counted twice");
    let ids = vec![
        shelf_row(&fx, "Bills/2026/electricity-bill.pdf").id,
        shelf_row(&fx, copied).id,
    ];
    assert_one_open_double(&after, ids);
}

#[test]
fn a_split_of_a_bill_is_counted_again_in_money() {
    let fx = fixture("pdf-money-split");
    let source = bill(&fx);

    let names = save(
        &fx,
        "split",
        vec![
            file(
                "electricity-bill_part-1",
                "Bills/2026",
                vec![page(&source, 0), page(&source, 1)],
            ),
            file(
                "electricity-bill_part-2",
                "Bills/2026",
                vec![page(&source, 2), page(&source, 3), page(&source, 4)],
            ),
        ],
    );
    assert_eq!(
        names,
        vec!["electricity-bill_part-1.pdf", "electricity-bill_part-2.pdf"]
    );

    assert_eq!(
        amount(&fx, "Bills/2026/electricity-bill_part-1.pdf"),
        (None, None),
        "the part without the total has a record but no amount"
    );
    assert_eq!(
        amount(&fx, "Bills/2026/electricity-bill_part-2.pdf"),
        (Some("125000".to_string()), Some("PHP".to_string()))
    );
    let after = book(&fx);
    assert_eq!(after.papers.len(), 3, "original and both parts");
    assert_eq!(total_of(&after), 250_000, "the amount is counted twice");
    let ids = vec![
        shelf_row(&fx, "Bills/2026/electricity-bill.pdf").id,
        shelf_row(&fx, "Bills/2026/electricity-bill_part-2.pdf").id,
    ];
    assert_one_open_double(&after, ids);
}

#[test]
fn a_joined_pdf_with_a_bill_is_counted_again_in_money() {
    let fx = fixture("pdf-money-join");
    write_file(
        &fx.root.join("Inbox/cover.pdf"),
        &build_text_pages(&["ACCOUNT STATEMENT COVER"]),
    );
    let source = bill(&fx);
    let cover = open_pdf(&fx, "Inbox/cover.pdf");

    let names = save(
        &fx,
        "join",
        vec![file(
            "cover_joined",
            "Bills/2026",
            vec![
                page(&cover, 0),
                page(&source, 0),
                page(&source, 1),
                page(&source, 2),
                page(&source, 3),
                page(&source, 4),
            ],
        )],
    );
    assert_eq!(names, vec!["cover_joined.pdf"]);

    assert_eq!(
        amount(&fx, "Bills/2026/cover_joined.pdf"),
        (Some("125000".to_string()), Some("PHP".to_string()))
    );
    let after = book(&fx);
    assert_eq!(
        after.papers.len(),
        2,
        "the original bill and the joined file"
    );
    assert_eq!(total_of(&after), 250_000, "the amount is counted twice");
    let ids = vec![
        shelf_row(&fx, "Bills/2026/electricity-bill.pdf").id,
        shelf_row(&fx, "Bills/2026/cover_joined.pdf").id,
    ];
    assert_one_open_double(&after, ids);
}
