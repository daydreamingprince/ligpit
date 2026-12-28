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
use ligpit_lib::trash::{Trash, TrashError};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

static TEST_LOCK: Mutex<()> = Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    TEST_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct NoEngine;

impl OcrEngine for NoEngine {
    fn ocr_image(&self, _image: &image::DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        Err(OcrError::Engine)
    }
}

struct FakeTrash {
    root: PathBuf,
}

impl FakeTrash {
    fn new(root: PathBuf) -> Arc<Self> {
        fs::create_dir_all(&root).expect("fake Trash folder");
        Arc::new(Self { root })
    }
}

impl Trash for FakeTrash {
    fn can_trash(&self, _path: &Path) -> bool {
        true
    }

    fn trash(&self, path: &Path) -> Result<Option<PathBuf>, TrashError> {
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or(TrashError::Unavailable)?;
        let mut number = 1usize;
        loop {
            let candidate = if number == 1 {
                self.root.join(name)
            } else {
                self.root.join(format!("{number}-{name}"))
            };
            if fs::symlink_metadata(&candidate).is_err() {
                fs::rename(path, &candidate).map_err(|_| TrashError::Failed)?;
                return Ok(Some(candidate));
            }
            number += 1;
        }
    }
}

struct Fixture {
    _temp: TempDir,
    root: PathBuf,
    app_data: PathBuf,
    state: Arc<AppState>,
}

fn fixture(name: &str) -> Fixture {
    let temp = temp_dir(name);
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    let trash = FakeTrash::new(temp.path().join("TestTrash"));
    let state = Arc::new(AppState::new_with_trash(
        &app_data,
        Arc::new(NoEngine),
        trash,
    ));
    state.vault_choose(&root).expect("vault");
    Fixture {
        _temp: temp,
        root,
        app_data,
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
    let _serial = serial();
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
    let _serial = serial();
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
    let _serial = serial();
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

fn source_record_path(fx: &Fixture, rel: &str) -> PathBuf {
    let sha = ligpit_lib::fsops::sha256_file(&fx.root.join(rel)).expect("hash saved file");
    fx.root
        .join(".ligpit")
        .join("money-sources")
        .join(format!("{sha}.json"))
}

fn source_record_files(fx: &Fixture) -> Vec<PathBuf> {
    let dir = fx.root.join(".ligpit").join("money-sources");
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    files
}

#[test]
fn saving_a_copy_writes_the_source_record_and_undo_removes_it() {
    let _serial = serial();
    let fx = fixture("pdf-money-source-undo");
    let source = bill(&fx);
    let source_sha = shelf_row(&fx, "Bills/2026/electricity-bill.pdf").sha256;
    let names = save(
        &fx,
        "source-undo",
        vec![file(
            "electricity-bill_copy",
            "Bills/2026",
            (0..5).map(|index| page(&source, index)).collect(),
        )],
    );
    assert_eq!(names, vec!["electricity-bill_copy.pdf"]);
    let copied = "Bills/2026/electricity-bill_copy.pdf";
    let copy_sha = shelf_row(&fx, copied).sha256;
    let record_path = source_record_path(&fx, copied);
    let saved = fs::read(&record_path).expect("source record was written");
    let value: serde_json::Value = serde_json::from_slice(&saved).expect("source record JSON");
    assert_eq!(value["version"], 1);
    assert_eq!(value["sha256"], copy_sha);
    assert_eq!(value["sources"], serde_json::json!([source_sha]));

    let undone = fx.state.undo_pdf_save("source-undo").expect("undo save");
    assert_eq!(undone, vec!["electricity-bill_copy.pdf"]);
    settle(&fx);
    assert!(!fx.root.join(copied).exists());
    assert!(
        !record_path.exists(),
        "undoing the save removes its source record"
    );
    assert!(source_record_files(&fx).is_empty());

    // Saving it again writes a fresh record, so the result is repeatable.
    let names = save(
        &fx,
        "source-redo",
        vec![file(
            "electricity-bill_copy",
            "Bills/2026",
            (0..5).map(|index| page(&source, index)).collect(),
        )],
    );
    assert_eq!(names, vec!["electricity-bill_copy.pdf"]);
    assert!(record_path.exists(), "saving again writes the record again");
}

#[test]
fn cancelled_or_failed_saves_write_no_source_record() {
    use ligpit_lib::commands::testing::{
        clear_fail_next_pdf_save_index_insert, clear_pdf_save_stages, fail_next_pdf_save_index_insert,
        pause_next_pdf_save_at, PdfSaveStage,
    };

    struct Cleanup {
        marker: &'static str,
    }
    impl Drop for Cleanup {
        fn drop(&mut self) {
            clear_pdf_save_stages(self.marker);
            clear_fail_next_pdf_save_index_insert();
        }
    }

    let _serial = serial();
    let fx = fixture("pdf-money-source-cancel");
    let source = bill(&fx);
    let job = "source-cancel";
    let _cleanup = Cleanup { marker: job };
    let gate = pause_next_pdf_save_at(job, PdfSaveStage::Finishing);
    let helper_gate = Arc::clone(&gate);
    let helper_state = Arc::clone(&fx.state);
    let helper = std::thread::spawn(move || {
        assert!(
            helper_gate.wait_started(WAIT_TIMEOUT),
            "save never reached finishing"
        );
        helper_state.cancel_pdf_job(job);
        helper_gate.release();
    });
    let files = vec![file(
        "cancelled_copy",
        "Bills/2026",
        (0..5).map(|index| page(&source, index)).collect(),
    )];
    let result = fx.state.save_pdfs(&files, job);
    helper.join().expect("cancel helper");
    assert_eq!(result.expect_err("cancelled").code, "cancelled");
    assert!(!fx.root.join("Bills/2026/cancelled_copy.pdf").exists());
    assert!(source_record_files(&fx).is_empty());

    fail_next_pdf_save_index_insert();
    let files = vec![file(
        "failed_copy",
        "Bills/2026",
        (0..5).map(|index| page(&source, index)).collect(),
    )];
    let result = fx.state.save_pdfs(&files, "source-failed");
    assert_eq!(result.expect_err("failed").code, "saveFailed");
    assert!(!fx.root.join("Bills/2026/failed_copy.pdf").exists());
    assert!(source_record_files(&fx).is_empty());
}

#[test]
fn a_failed_source_record_write_keeps_the_saved_pdf() {
    struct HookCleanup;
    impl Drop for HookCleanup {
        fn drop(&mut self) {
            ligpit_lib::metadata::testing::clear_replace_hook();
        }
    }

    let _serial = serial();
    let fx = fixture("pdf-money-source-write-fails");
    let source = bill(&fx);
    let _cleanup = HookCleanup;
    ligpit_lib::metadata::testing::set_replace_hook(|path| {
        path.components()
            .any(|part| part.as_os_str() == "money-sources")
            .then(|| std::io::Error::other("invented source record failure"))
    });
    let names = save(
        &fx,
        "source-write-fails",
        vec![file(
            "electricity-bill_copy",
            "Bills/2026",
            (0..5).map(|index| page(&source, index)).collect(),
        )],
    );
    assert_eq!(names, vec!["electricity-bill_copy.pdf"]);
    let copied = "Bills/2026/electricity-bill_copy.pdf";
    assert!(fx.root.join(copied).is_file(), "the PDF must survive");
    assert!(!source_record_path(&fx, copied).exists());
    assert_eq!(
        amount(&fx, copied),
        (Some("125000".to_string()), Some("PHP".to_string()))
    );
}

#[test]
fn trashing_the_last_copy_takes_the_source_record_and_restoring_puts_it_back() {
    let _serial = serial();
    let fx = fixture("pdf-money-source-trash");
    let source = bill(&fx);
    save(
        &fx,
        "source-trash",
        vec![file(
            "electricity-bill_copy",
            "Bills/2026",
            (0..5).map(|index| page(&source, index)).collect(),
        )],
    );
    let copied = "Bills/2026/electricity-bill_copy.pdf";
    let record_path = source_record_path(&fx, copied);
    let saved = fs::read(&record_path).expect("source record");
    let copy_id = shelf_row(&fx, copied).id;

    fx.state.remove_file(copy_id).expect("remove copy");
    assert!(!fx.root.join(copied).exists());
    assert!(!record_path.exists(), "the last copy takes its record");
    assert!(source_record_files(&fx).is_empty());

    fx.state.restore_removed(copy_id).expect("restore copy");
    settle(&fx);
    assert_eq!(
        fs::read(&record_path).expect("source record restored"),
        saved
    );
    assert_eq!(shelf_row(&fx, copied).id, copy_id);
}

#[test]
fn identical_copies_keep_the_source_record_until_the_last_one_is_removed() {
    let _serial = serial();
    let fx = fixture("pdf-money-source-identical");
    let source = bill(&fx);
    save(
        &fx,
        "source-identical",
        vec![file(
            "electricity-bill_copy",
            "Bills/2026",
            (0..5).map(|index| page(&source, index)).collect(),
        )],
    );
    let copied = "Bills/2026/electricity-bill_copy.pdf";
    let again = "Bills/2026/electricity-bill_copy-again.pdf";
    fs::copy(fx.root.join(copied), fx.root.join(again)).unwrap();
    index(&fx);
    let record_path = source_record_path(&fx, copied);
    let saved = fs::read(&record_path).expect("source record");
    let first_id = shelf_row(&fx, copied).id;
    let second_id = shelf_row(&fx, again).id;

    fx.state.remove_file(first_id).expect("remove first copy");
    assert!(
        record_path.exists(),
        "another identical copy still needs the record"
    );
    fx.state.remove_file(second_id).expect("remove last copy");
    assert!(!record_path.exists(), "the last copy takes the record");

    fx.state.restore_removed(second_id).expect("restore last copy");
    settle(&fx);
    assert_eq!(
        fs::read(&record_path).expect("record restored"),
        saved
    );
    fx.state.restore_removed(first_id).expect("restore first copy");
    settle(&fx);
    assert_eq!(
        fs::read(&record_path).expect("record kept"),
        saved
    );
}
