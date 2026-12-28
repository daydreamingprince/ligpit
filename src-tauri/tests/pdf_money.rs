//! What saving new PDFs made from a bill's pages does to Money.
//! A copy, split or join counts once while any paper it came from counts,
//! and the person's answer can always keep one separately. All papers are invented.

mod common;

use common::pdf_clean_fixtures_more::build_text_pages;
use common::{temp_dir, write_file, WAIT_TIMEOUT};
use ligpit_lib::commands::pdftools::{NewPdfFile, NewPdfPage};
use ligpit_lib::commands::{AppState, BookPaper, MoneyBook, PossibleDouble};
use ligpit_lib::metadata::{self, Metadata};
use ligpit_lib::money::{self, MoneyDirection};
use ligpit_lib::money_sources;
use ligpit_lib::ocr::{OcrEngine, OcrError, OcrOutput};
use ligpit_lib::trash::{Trash, TrashError};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

static TEST_LOCK: Mutex<()> = Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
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

fn settle_state(state: &AppState) {
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT), "OCR should finish");
    assert!(
        state.wait_until_money_idle(WAIT_TIMEOUT),
        "money work should finish"
    );
}

fn settle(fx: &Fixture) {
    settle_state(&fx.state);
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

fn seed_paper_metadata(fx: &Fixture, rel: &str, date: &str, store: &str) {
    let path = fx.root.join(rel);
    let sha = ligpit_lib::fsops::sha256_file(&path).expect("hash paper");
    let mut details = Metadata::new(sha, rel.to_string());
    details.date = Some(date.to_string());
    details.store = Some(store.to_string());
    metadata::write_metadata(&fx.root, &details).expect("paper metadata");
}

fn give_dates(fx: &Fixture, rels: &[&str]) {
    for rel in rels {
        seed_paper_metadata(fx, rel, "2026-03-14", "Saved paper");
    }
    index(fx);
}

fn write_bill(
    fx: &Fixture,
    rel: &str,
    title: &str,
    reference: &str,
    date: &str,
    total: &str,
) -> String {
    let ref_line = format!("Ref No: {reference}");
    let date_line = format!("Date: {date}");
    let total_line = format!("TOTAL PHP {total}");
    write_file(
        &fx.root.join(rel),
        &build_text_pages(&[
            title,
            "ELECTRICITY BILL",
            &ref_line,
            &date_line,
            &total_line,
        ]),
    );
    seed_paper_metadata(fx, rel, date, title);
    index(fx);
    open_pdf(fx, rel)
}

fn bill(fx: &Fixture) -> String {
    write_bill(
        fx,
        "Bills/2026/electricity-bill.pdf",
        "BAYANIHAN ELECTRIC COOPERATIVE",
        "123456",
        "2026-03-14",
        "1,250.00",
    )
}

fn water_bill(fx: &Fixture) -> String {
    write_bill(
        fx,
        "Bills/2026/water-bill.pdf",
        "MAKILING WATER DISTRICT",
        "654321",
        "2026-03-15",
        "900.00",
    )
}

fn shelf_row(fx: &Fixture, path: &str) -> ligpit_lib::commands::FileView {
    let shelf = path.split('/').next().unwrap_or("Bills");
    fx.state
        .list_shelf(shelf)
        .expect("shelf")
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

fn countable(paper: &BookPaper) -> bool {
    matches!(
        paper.money_direction,
        Some(MoneyDirection::Out | MoneyDirection::In)
    ) && paper.total_minor.is_some()
        && paper.currency.is_some()
        && !paper.amount_needs_check
        && paper.date.is_some()
}

/// Mirrors how the Money page folds papers once an answer is "same".
fn counted_papers(book: &MoneyBook) -> Vec<&BookPaper> {
    let by_id: HashMap<i64, &BookPaper> = book.papers.iter().map(|p| (p.id, p)).collect();
    let mut folded = HashSet::new();
    for double in &book.doubles {
        if double.decision.as_deref() != Some("same") {
            continue;
        }
        let group: Vec<&BookPaper> = double
            .ids
            .iter()
            .filter_map(|id| by_id.get(id).copied())
            .collect();
        let chosen = group
            .iter()
            .find(|p| p.id == double.count_id && countable(p))
            .copied()
            .or_else(|| group.iter().find(|p| countable(p)).copied());
        if let Some(chosen) = chosen {
            for paper in group {
                if paper.id != chosen.id {
                    folded.insert(paper.id);
                }
            }
        }
    }
    book.papers
        .iter()
        .filter(|p| !folded.contains(&p.id) && countable(p))
        .collect()
}

fn total_of(book: &MoneyBook) -> i64 {
    counted_papers(book)
        .iter()
        .filter_map(|paper| paper.total_minor.as_deref())
        .map(|value| value.parse::<i64>().expect("whole minor units"))
        .sum()
}

fn sorted(mut ids: Vec<i64>) -> Vec<i64> {
    ids.sort_unstable();
    ids
}

fn assert_same_double(book: &MoneyBook, ids: &[i64], reason: &str) -> i64 {
    let want = sorted(ids.to_vec());
    let found: Vec<&PossibleDouble> = book
        .doubles
        .iter()
        .filter(|double| sorted(double.ids.clone()) == want)
        .collect();
    assert_eq!(
        found.len(),
        1,
        "expected one same double for {want:?}; doubles: {:?}",
        book.doubles
    );
    let double = found[0];
    assert_eq!(double.decision.as_deref(), Some("same"));
    assert_eq!(double.reason, reason);
    assert!(want.contains(&double.count_id));
    double.count_id
}

fn assert_made_open(book: &MoneyBook, made_id: i64, source_id: i64) {
    let want = sorted(vec![made_id, source_id]);
    let found: Vec<&PossibleDouble> = book
        .doubles
        .iter()
        .filter(|double| double.decision.is_none() && sorted(double.ids.clone()) == want)
        .collect();
    assert_eq!(
        found.len(),
        1,
        "expected one open made-from double for {want:?}; doubles: {:?}",
        book.doubles
    );
    let double = found[0];
    assert_eq!(
        double.reason,
        "Made from the same paper, but the amount is different."
    );
    assert_eq!(double.count_id, made_id);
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

fn set_money_total(fx: &Fixture, rel: &str, total: &str, currency: &str) {
    let row = shelf_row(fx, rel);
    let mut record = money::read(&fx.root, &row.sha256)
        .expect("read money record")
        .expect("money record");
    record.total_minor = Some(total.to_string());
    record.currency = Some(currency.to_string());
    record.places = if currency == "KWD" { 3 } else { 2 };
    record.amount_needs_check = false;
    if !matches!(
        record.money_direction,
        Some(MoneyDirection::Out | MoneyDirection::In)
    ) {
        record.money_direction = Some(MoneyDirection::Out);
    }
    money::write(&fx.root, &record).expect("rewrite money record");
}

fn save_join_of_two_bills(fx: &Fixture) -> (String, String, String) {
    let first = bill(fx);
    let second = water_bill(fx);
    let names = save(
        fx,
        "join-two-bills",
        vec![file(
            "two_bills",
            "Bills/2026",
            (0..5)
                .map(|index| page(&first, index))
                .chain((0..5).map(|index| page(&second, index)))
                .collect(),
        )],
    );
    assert_eq!(names, vec!["two_bills.pdf"]);
    (
        "Bills/2026/electricity-bill.pdf".to_string(),
        "Bills/2026/water-bill.pdf".to_string(),
        "Bills/2026/two_bills.pdf".to_string(),
    )
}

#[test]
fn a_copy_of_a_bill_counts_once_in_money() {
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
    assert_eq!(total_of(&after), 125_000, "the bill is counted once");
    let original_id = shelf_row(&fx, "Bills/2026/electricity-bill.pdf").id;
    let copy_id = shelf_row(&fx, copied).id;
    let ids = vec![original_id, copy_id];
    assert_eq!(after.doubles.len(), 1, "doubles: {:?}", after.doubles);
    assert_eq!(
        assert_same_double(&after, &ids, "Made from the same paper."),
        original_id,
        "the copy folds into the source"
    );
}

#[test]
fn a_split_of_a_bill_counts_once_in_money() {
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
    assert_eq!(total_of(&after), 125_000, "the amount is counted once");
    let original_id = shelf_row(&fx, "Bills/2026/electricity-bill.pdf").id;
    let part1_id = shelf_row(&fx, "Bills/2026/electricity-bill_part-1.pdf").id;
    let part2_id = shelf_row(&fx, "Bills/2026/electricity-bill_part-2.pdf").id;
    let ids = vec![original_id, part1_id, part2_id];
    assert_eq!(after.doubles.len(), 1, "doubles: {:?}", after.doubles);
    assert_eq!(
        assert_same_double(&after, &ids, "Made from the same paper."),
        original_id
    );
}

#[test]
fn a_joined_pdf_with_a_bill_counts_once_in_money() {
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
    assert_eq!(total_of(&after), 125_000, "the amount is counted once");
    let original_id = shelf_row(&fx, "Bills/2026/electricity-bill.pdf").id;
    let joined_id = shelf_row(&fx, "Bills/2026/cover_joined.pdf").id;
    let ids = vec![original_id, joined_id];
    assert_eq!(after.doubles.len(), 1, "doubles: {:?}", after.doubles);
    assert_eq!(
        assert_same_double(&after, &ids, "Made from the same paper."),
        original_id
    );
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
        clear_fail_next_pdf_save_index_insert, clear_pdf_save_stages,
        fail_next_pdf_save_index_insert, pause_next_pdf_save_at, PdfSaveStage,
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

    fx.state
        .restore_removed(second_id)
        .expect("restore last copy");
    settle(&fx);
    assert_eq!(fs::read(&record_path).expect("record restored"), saved);
    fx.state
        .restore_removed(first_id)
        .expect("restore first copy");
    settle(&fx);
    assert_eq!(fs::read(&record_path).expect("record kept"), saved);
}

#[test]
fn a_copy_of_a_copy_counts_once_with_the_original() {
    let _serial = serial();
    let fx = fixture("pdf-money-copy-of-copy");
    let original = bill(&fx);
    let names = save(
        &fx,
        "copy-one",
        vec![file(
            "first_copy",
            "Bills/2026",
            (0..5).map(|index| page(&original, index)).collect(),
        )],
    );
    assert_eq!(names, vec!["first_copy.pdf"]);
    let first_rel = "Bills/2026/first_copy.pdf";
    give_dates(&fx, &[first_rel]);
    let first = open_pdf(&fx, first_rel);
    let names = save(
        &fx,
        "copy-two",
        vec![file(
            "second_copy",
            "Bills/2026",
            vec![
                page(&first, 1),
                page(&first, 0),
                page(&first, 2),
                page(&first, 3),
                page(&first, 4),
            ],
        )],
    );
    assert_eq!(names, vec!["second_copy.pdf"]);
    let second_rel = "Bills/2026/second_copy.pdf";
    give_dates(&fx, &[second_rel]);

    let after = book(&fx);
    assert_eq!(after.papers.len(), 3);
    assert_eq!(total_of(&after), 125_000);
    let original_id = shelf_row(&fx, "Bills/2026/electricity-bill.pdf").id;
    let first_id = shelf_row(&fx, first_rel).id;
    let second_id = shelf_row(&fx, second_rel).id;
    let ids = vec![original_id, first_id, second_id];
    assert_eq!(after.doubles.len(), 1, "doubles: {:?}", after.doubles);
    assert_eq!(
        assert_same_double(&after, &ids, "Made from the same paper."),
        original_id
    );
}

#[test]
fn removing_and_restoring_the_original_changes_which_copy_is_counted() {
    let _serial = serial();
    let fx = fixture("pdf-money-copy-original-removed");
    let source = bill(&fx);
    let names = save(
        &fx,
        "copy-before-remove",
        vec![file(
            "electricity-bill_copy",
            "Bills/2026",
            (0..5).map(|index| page(&source, index)).collect(),
        )],
    );
    assert_eq!(names, vec!["electricity-bill_copy.pdf"]);
    let original_rel = "Bills/2026/electricity-bill.pdf";
    let copied_rel = "Bills/2026/electricity-bill_copy.pdf";
    give_dates(&fx, &[copied_rel]);
    let original_id = shelf_row(&fx, original_rel).id;
    let copy_id = shelf_row(&fx, copied_rel).id;
    assert_eq!(total_of(&book(&fx)), 125_000);

    fx.state.remove_file(original_id).expect("remove original");
    settle(&fx);
    let without = book(&fx);
    assert_eq!(without.papers.len(), 1);
    assert_eq!(total_of(&without), 125_000, "the copy counts by itself");
    assert!(without.doubles.is_empty(), "doubles: {:?}", without.doubles);
    assert_eq!(
        counted_papers(&without)
            .iter()
            .map(|paper| paper.id)
            .collect::<Vec<_>>(),
        vec![copy_id]
    );

    fx.state
        .restore_removed(original_id)
        .expect("restore original");
    settle(&fx);
    let restored = book(&fx);
    assert_eq!(restored.papers.len(), 2);
    assert_eq!(total_of(&restored), 125_000);
    let restored_original = shelf_row(&fx, original_rel).id;
    let ids = vec![restored_original, copy_id];
    assert_eq!(restored.doubles.len(), 1, "doubles: {:?}", restored.doubles);
    assert_eq!(
        assert_same_double(&restored, &ids, "Made from the same paper."),
        restored_original
    );
}

#[test]
fn joining_two_bills_counts_both_bills_once_and_folds_the_join() {
    let _serial = serial();
    let fx = fixture("pdf-money-join-two-bills");
    let (first_rel, second_rel, joined_rel) = save_join_of_two_bills(&fx);
    let after = book(&fx);
    assert_eq!(after.papers.len(), 3);
    assert_eq!(
        total_of(&after),
        215_000,
        "both bills count once; the join does not"
    );
    let first_id = shelf_row(&fx, &first_rel).id;
    let second_id = shelf_row(&fx, &second_rel).id;
    let joined_id = shelf_row(&fx, &joined_rel).id;
    assert_eq!(after.doubles.len(), 1, "doubles: {:?}", after.doubles);
    let double = &after.doubles[0];
    assert_eq!(double.decision.as_deref(), Some("same"));
    assert_eq!(double.reason, "Made from the same paper.");
    assert!(double.ids.contains(&joined_id), "the join folds away");
    let source_id = if double.ids.contains(&first_id) {
        first_id
    } else {
        second_id
    };
    assert_eq!(
        double.count_id, source_id,
        "the join folds into one of its sources"
    );
    let other_id = if source_id == first_id {
        second_id
    } else {
        first_id
    };
    assert!(
        !double.ids.contains(&other_id),
        "the two bills are not called one payment"
    );
    let counted: HashSet<i64> = counted_papers(&after)
        .iter()
        .map(|paper| paper.id)
        .collect();
    assert_eq!(counted, HashSet::from([first_id, second_id]));
}

#[test]
fn removing_the_original_of_a_split_leaves_only_the_part_with_the_amount() {
    let _serial = serial();
    let fx = fixture("pdf-money-split-original-removed");
    let source = bill(&fx);
    let names = save(
        &fx,
        "split-original-removed",
        vec![
            file(
                "part_one",
                "Bills/2026",
                vec![page(&source, 0), page(&source, 1)],
            ),
            file(
                "part_two",
                "Bills/2026",
                vec![page(&source, 2), page(&source, 3), page(&source, 4)],
            ),
        ],
    );
    assert_eq!(names, vec!["part_one.pdf", "part_two.pdf"]);
    let part1_rel = "Bills/2026/part_one.pdf";
    let part2_rel = "Bills/2026/part_two.pdf";
    give_dates(&fx, &[part2_rel]);
    let original_id = shelf_row(&fx, "Bills/2026/electricity-bill.pdf").id;
    let part1_id = shelf_row(&fx, part1_rel).id;
    let part2_id = shelf_row(&fx, part2_rel).id;
    let before = book(&fx);
    assert_eq!(before.papers.len(), 3);
    assert_eq!(
        total_of(&before),
        125_000,
        "the split counts once while the original is there"
    );
    let ids = vec![original_id, part1_id, part2_id];
    assert_eq!(
        assert_same_double(&before, &ids, "Made from the same paper."),
        original_id
    );

    fx.state.remove_file(original_id).expect("remove original");
    settle(&fx);
    let after = book(&fx);
    assert_eq!(after.papers.len(), 2);
    assert_eq!(total_of(&after), 125_000);
    assert_eq!(
        counted_papers(&after)
            .iter()
            .map(|paper| paper.id)
            .collect::<Vec<_>>(),
        vec![part2_id]
    );
    assert!(after.doubles.is_empty(), "doubles: {:?}", after.doubles);
}

#[test]
fn two_copies_of_a_missing_original_count_once_together() {
    let _serial = serial();
    let fx = fixture("pdf-money-two-copies-missing");
    let source = bill(&fx);
    let names = save(
        &fx,
        "two-copies-missing-source",
        vec![
            file(
                "copy_a",
                "Bills/2026",
                (0..5).map(|index| page(&source, index)).collect(),
            ),
            file(
                "copy_b",
                "Bills/2026",
                vec![
                    page(&source, 1),
                    page(&source, 0),
                    page(&source, 2),
                    page(&source, 3),
                    page(&source, 4),
                ],
            ),
        ],
    );
    assert_eq!(names, vec!["copy_a.pdf", "copy_b.pdf"]);
    let a_rel = "Bills/2026/copy_a.pdf";
    let b_rel = "Bills/2026/copy_b.pdf";
    give_dates(&fx, &[a_rel, b_rel]);
    assert_eq!(
        amount(&fx, b_rel),
        (Some("125000".to_string()), Some("PHP".to_string()))
    );
    let original_id = shelf_row(&fx, "Bills/2026/electricity-bill.pdf").id;
    let a_id = shelf_row(&fx, a_rel).id;
    let b_id = shelf_row(&fx, b_rel).id;
    let before = book(&fx);
    assert_eq!(before.papers.len(), 3);
    assert_eq!(total_of(&before), 125_000);

    fx.state.remove_file(original_id).expect("remove original");
    settle(&fx);
    let after = book(&fx);
    assert_eq!(after.papers.len(), 2);
    assert_eq!(
        total_of(&after),
        125_000,
        "two copies of a missing paper count once"
    );
    let ids = vec![a_id, b_id];
    assert_eq!(after.doubles.len(), 1, "doubles: {:?}", after.doubles);
    let count_id = assert_same_double(&after, &ids, "Made from the same paper.");
    assert!(ids.contains(&count_id));
    assert!(
        after.papers.iter().all(countable),
        "both copies are countable: {:?}",
        after.papers
    );
}

#[test]
fn saying_a_copy_is_different_counts_it_and_taking_it_back_folds_it_again() {
    let _serial = serial();
    let fx = fixture("pdf-money-copy-different");
    let source = bill(&fx);
    let names = save(
        &fx,
        "copy-different",
        vec![file(
            "electricity-bill_copy",
            "Bills/2026",
            (0..5).map(|index| page(&source, index)).collect(),
        )],
    );
    assert_eq!(names, vec!["electricity-bill_copy.pdf"]);
    let copied = "Bills/2026/electricity-bill_copy.pdf";
    give_dates(&fx, &[copied]);
    let original_id = shelf_row(&fx, "Bills/2026/electricity-bill.pdf").id;
    let copy_id = shelf_row(&fx, copied).id;
    let ids = vec![original_id, copy_id];
    let folded = book(&fx);
    assert_eq!(total_of(&folded), 125_000);
    assert_eq!(
        assert_same_double(&folded, &ids, "Made from the same paper."),
        original_id
    );

    fx.state
        .money_decide_double(&ids, Some("different"))
        .expect("say different");
    let apart = book(&fx);
    assert_eq!(
        total_of(&apart),
        250_000,
        "the person's different answer wins"
    );
    assert!(apart.doubles.is_empty(), "doubles: {:?}", apart.doubles);
    let counted: HashSet<i64> = counted_papers(&apart)
        .iter()
        .map(|paper| paper.id)
        .collect();
    assert_eq!(counted, HashSet::from([original_id, copy_id]));

    fx.state.money_decide_double(&ids, None).expect("take back");
    let together = book(&fx);
    assert_eq!(total_of(&together), 125_000);
    assert_eq!(
        assert_same_double(&together, &ids, "Made from the same paper."),
        original_id
    );
}

#[test]
fn a_join_missing_one_source_folds_into_the_matching_source() {
    let _serial = serial();
    let fx = fixture("pdf-money-join-matching-source");
    let (first_rel, second_rel, joined_rel) = save_join_of_two_bills(&fx);
    give_dates(&fx, &[&joined_rel]);
    let second_id = shelf_row(&fx, &second_rel).id;
    fx.state.remove_file(second_id).expect("remove one source");
    settle(&fx);
    set_money_total(&fx, &joined_rel, "125000", "PHP");
    let after = book(&fx);
    assert_eq!(after.papers.len(), 2, "the remaining bill and the join");
    let first_id = shelf_row(&fx, &first_rel).id;
    let joined_id = shelf_row(&fx, &joined_rel).id;
    assert!(
        after
            .papers
            .iter()
            .find(|paper| paper.id == joined_id)
            .is_some_and(countable),
        "the join is countable: {:?}",
        after.papers
    );
    assert_eq!(
        total_of(&after),
        125_000,
        "the join matches the remaining bill and folds"
    );
    let ids = vec![first_id, joined_id];
    assert_eq!(after.doubles.len(), 1, "doubles: {:?}", after.doubles);
    assert_eq!(
        assert_same_double(&after, &ids, "Made from the same paper."),
        first_id
    );
}

#[test]
fn a_join_missing_one_source_with_a_different_amount_asks_and_keeps_the_answer() {
    let _serial = serial();
    let fx = fixture("pdf-money-join-mismatch");
    let (first_rel, second_rel, joined_rel) = save_join_of_two_bills(&fx);
    give_dates(&fx, &[&joined_rel]);
    let second_id = shelf_row(&fx, &second_rel).id;
    fx.state.remove_file(second_id).expect("remove one source");
    settle(&fx);
    set_money_total(&fx, &joined_rel, "130000", "PHP");
    let first_id = shelf_row(&fx, &first_rel).id;
    let joined_id = shelf_row(&fx, &joined_rel).id;
    let ids = vec![first_id, joined_id];

    let open = book(&fx);
    assert_eq!(open.papers.len(), 2);
    assert!(
        open.papers
            .iter()
            .find(|paper| paper.id == joined_id)
            .is_some_and(countable),
        "the join is countable: {:?}",
        open.papers
    );
    assert_eq!(
        total_of(&open),
        255_000,
        "both count while the question is open"
    );
    assert_eq!(open.doubles.len(), 1, "doubles: {:?}", open.doubles);
    assert_made_open(&open, joined_id, first_id);

    fx.state
        .money_decide_double(&ids, Some("same"))
        .expect("say same");
    let same = book(&fx);
    assert_eq!(
        total_of(&same),
        125_000,
        "saying same folds the join into the source"
    );
    assert_eq!(same.doubles.len(), 1, "doubles: {:?}", same.doubles);
    assert_eq!(
        assert_same_double(&same, &ids, "Made from the same paper."),
        first_id
    );

    fx.state
        .money_decide_double(&ids, None)
        .expect("take back same");
    let reopened = book(&fx);
    assert_eq!(total_of(&reopened), 255_000);
    assert_eq!(reopened.doubles.len(), 1, "doubles: {:?}", reopened.doubles);
    assert_made_open(&reopened, joined_id, first_id);

    fx.state
        .money_decide_double(&ids, Some("different"))
        .expect("say different");
    let apart = book(&fx);
    assert_eq!(
        total_of(&apart),
        255_000,
        "the person's different answer counts both"
    );
    assert!(apart.doubles.is_empty(), "doubles: {:?}", apart.doubles);
    let counted: HashSet<i64> = counted_papers(&apart)
        .iter()
        .map(|paper| paper.id)
        .collect();
    assert_eq!(counted, HashSet::from([first_id, joined_id]));

    fx.state
        .money_decide_double(&ids, None)
        .expect("take back different");
    let asked_again = book(&fx);
    assert_eq!(total_of(&asked_again), 255_000);
    assert_eq!(
        asked_again.doubles.len(),
        1,
        "doubles: {:?}",
        asked_again.doubles
    );
    assert_made_open(&asked_again, joined_id, first_id);
}

#[test]
fn undoing_a_save_leaves_the_original_counted_once() {
    let _serial = serial();
    let fx = fixture("pdf-money-undo-count");
    let source = bill(&fx);
    let job = "money-undo-count";
    let names = fx
        .state
        .save_pdfs(
            &[file(
                "electricity-bill_copy",
                "Bills/2026",
                (0..5).map(|index| page(&source, index)).collect(),
            )],
            job,
        )
        .expect("save");
    assert_eq!(names, vec!["electricity-bill_copy.pdf"]);
    settle(&fx);
    let copied = "Bills/2026/electricity-bill_copy.pdf";
    let before = book(&fx);
    assert_eq!(total_of(&before), 125_000);
    let ids = vec![
        shelf_row(&fx, "Bills/2026/electricity-bill.pdf").id,
        shelf_row(&fx, copied).id,
    ];
    assert_eq!(before.doubles.len(), 1, "doubles: {:?}", before.doubles);
    assert_same_double(&before, &ids, "Made from the same paper.");

    let undone = fx.state.undo_pdf_save(job).expect("undo save");
    assert_eq!(undone, vec!["electricity-bill_copy.pdf"]);
    settle(&fx);
    let after = book(&fx);
    assert_eq!(after.papers.len(), 1);
    assert_eq!(total_of(&after), 125_000);
    assert!(after.doubles.is_empty(), "doubles: {:?}", after.doubles);
    assert_eq!(
        after.papers[0].id,
        shelf_row(&fx, "Bills/2026/electricity-bill.pdf").id
    );
}

#[test]
fn rebuilding_the_index_gives_the_same_money_totals() {
    let _serial = serial();
    let fx = fixture("pdf-money-rebuild");
    let source = bill(&fx);
    let names = save(
        &fx,
        "rebuild-copy",
        vec![file(
            "electricity-bill_copy",
            "Bills/2026",
            (0..5).map(|index| page(&source, index)).collect(),
        )],
    );
    assert_eq!(names, vec!["electricity-bill_copy.pdf"]);
    let copied = "Bills/2026/electricity-bill_copy.pdf";
    give_dates(&fx, &[copied]);
    let before = book(&fx);
    assert_eq!(before.papers.len(), 2);
    assert_eq!(total_of(&before), 125_000);
    let original_id = shelf_row(&fx, "Bills/2026/electricity-bill.pdf").id;
    let copy_id = shelf_row(&fx, copied).id;
    let ids = vec![original_id, copy_id];
    assert_eq!(
        assert_same_double(&before, &ids, "Made from the same paper."),
        original_id
    );

    let Fixture {
        _temp,
        root,
        app_data,
        state,
    } = fx;
    drop(state);
    for name in ["index.sqlite3", "index.sqlite3-wal", "index.sqlite3-shm"] {
        let path = app_data.join(name);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => panic!("delete {name}: {error}"),
        }
    }
    let trash = FakeTrash::new(_temp.path().join("TestTrash"));
    let state = Arc::new(AppState::new_with_trash(
        &app_data,
        Arc::new(NoEngine),
        trash,
    ));
    state.vault_use_existing(&root).expect("vault opens");
    state.rebuild_index().expect("rebuild");
    settle_state(&state);
    let fx = Fixture {
        _temp,
        root,
        app_data,
        state,
    };
    let after = book(&fx);
    assert_eq!(after.papers.len(), 2);
    assert_eq!(total_of(&after), 125_000);
    let original_after = shelf_row(&fx, "Bills/2026/electricity-bill.pdf").id;
    let copy_after = shelf_row(&fx, copied).id;
    let ids_after = vec![original_after, copy_after];
    assert_eq!(
        assert_same_double(&after, &ids_after, "Made from the same paper."),
        original_after
    );
}

#[test]
fn a_damaged_or_newer_source_record_is_reported_and_skipped() {
    let _serial = serial();
    let fx = fixture("pdf-money-source-damaged-newer");
    let source = bill(&fx);
    let names = save(
        &fx,
        "damaged-newer",
        vec![
            file(
                "damaged_copy",
                "Bills/2026",
                (0..5).map(|index| page(&source, index)).collect(),
            ),
            file(
                "newer_copy",
                "Bills/2026",
                vec![
                    page(&source, 1),
                    page(&source, 0),
                    page(&source, 2),
                    page(&source, 3),
                    page(&source, 4),
                ],
            ),
        ],
    );
    assert_eq!(names, vec!["damaged_copy.pdf", "newer_copy.pdf"]);
    let damaged_rel = "Bills/2026/damaged_copy.pdf";
    let newer_rel = "Bills/2026/newer_copy.pdf";
    let damaged_id = shelf_row(&fx, damaged_rel).id;
    let newer_id = shelf_row(&fx, newer_rel).id;
    let damaged_sha = shelf_row(&fx, damaged_rel).sha256;
    let newer_sha = shelf_row(&fx, newer_rel).sha256;
    let source_sha = shelf_row(&fx, "Bills/2026/electricity-bill.pdf").sha256;
    fs::write(
        money_sources::record_path(&fx.root, &damaged_sha),
        b"{not a source record",
    )
    .expect("damage record");
    let newer = serde_json::json!({
        "version": 2,
        "sha256": newer_sha,
        "sources": [source_sha],
    });
    fs::write(
        money_sources::record_path(&fx.root, &newer_sha),
        serde_json::to_vec(&newer).expect("newer JSON"),
    )
    .expect("write newer record");

    let book = fx.state.money_book().expect("money book");
    assert_eq!(
        book.papers.len(),
        1,
        "only the readable source paper counts: {:?}",
        book.papers
    );
    assert_eq!(
        total_of(&book),
        125_000,
        "a paper whose source record is unreadable is not guessed at"
    );
    assert!(book.doubles.is_empty(), "doubles: {:?}", book.doubles);
    let problems: HashMap<Option<i64>, String> = book
        .problems
        .iter()
        .map(|problem| (problem.id, format!("{}:{}", problem.name, problem.reason)))
        .collect();
    assert_eq!(
        problems.get(&Some(damaged_id)).map(String::as_str),
        Some("damaged_copy.pdf:damaged")
    );
    assert_eq!(
        problems.get(&Some(newer_id)).map(String::as_str),
        Some("newer_copy.pdf:newer")
    );
    assert_eq!(book.problems.len(), 2, "problems: {:?}", book.problems);
}

#[test]
fn a_file_without_a_source_record_still_asks_today_s_question() {
    let _serial = serial();
    let fx = fixture("pdf-money-no-source-record");
    let source = bill(&fx);
    let names = save(
        &fx,
        "old-version-copy",
        vec![file(
            "electricity-bill_copy",
            "Bills/2026",
            (0..5).map(|index| page(&source, index)).collect(),
        )],
    );
    assert_eq!(names, vec!["electricity-bill_copy.pdf"]);
    let copied = "Bills/2026/electricity-bill_copy.pdf";
    give_dates(&fx, &[copied]);
    let original_id = shelf_row(&fx, "Bills/2026/electricity-bill.pdf").id;
    let copy_id = shelf_row(&fx, copied).id;
    let ids = vec![original_id, copy_id];
    let folded = book(&fx);
    assert_eq!(folded.papers.len(), 2);
    assert_eq!(
        total_of(&folded),
        125_000,
        "with its source record it counts once"
    );
    assert_eq!(folded.doubles.len(), 1, "doubles: {:?}", folded.doubles);
    assert_eq!(
        assert_same_double(&folded, &ids, "Made from the same paper."),
        original_id
    );

    let copy_sha = shelf_row(&fx, copied).sha256;
    assert!(money_sources::remove(&fx.root, &copy_sha).expect("remove source record"));
    assert!(!source_record_path(&fx, copied).exists());
    let asked = book(&fx);
    assert_eq!(
        asked.papers.len(),
        2,
        "without a source record both papers count"
    );
    assert_eq!(
        total_of(&asked),
        250_000,
        "a paper saved by 0.3.0 keeps today's open question"
    );
    assert_eq!(asked.doubles.len(), 1, "doubles: {:?}", asked.doubles);
    assert_one_open_double(&asked, ids);
}

fn write_payment_receipt(
    fx: &Fixture,
    rel: &str,
    title: &str,
    reference: &str,
    date: &str,
    total: &str,
) -> String {
    let ref_line = format!("Ref No: {reference}");
    let date_line = format!("Date: {date}");
    let total_line = format!("TOTAL PHP {total}");
    write_file(
        &fx.root.join(rel),
        &build_text_pages(&[title, "PAYMENT RECEIPT", &ref_line, &date_line, &total_line]),
    );
    seed_paper_metadata(fx, rel, date, title);
    index(fx);
    open_pdf(fx, rel)
}

#[test]
fn a_payment_receipt_for_a_bill_with_a_copy_is_still_asked_about() {
    let _serial = serial();
    let fx = fixture("pdf-money-copy-and-receipt");
    let source = bill(&fx);
    let names = save(
        &fx,
        "copy-beside-receipt",
        vec![file(
            "electricity-bill_copy",
            "Bills/2026",
            (0..5).map(|index| page(&source, index)).collect(),
        )],
    );
    assert_eq!(names, vec!["electricity-bill_copy.pdf"]);
    let copied = "Bills/2026/electricity-bill_copy.pdf";
    give_dates(&fx, &[copied]);
    write_payment_receipt(
        &fx,
        "Receipts/payment-receipt.pdf",
        "BAYANIHAN PAYMENT CENTER",
        "123456",
        "2026-04-02",
        "1,250.00",
    );

    let original_id = shelf_row(&fx, "Bills/2026/electricity-bill.pdf").id;
    let copy_id = shelf_row(&fx, copied).id;
    let receipt_id = shelf_row(&fx, "Receipts/payment-receipt.pdf").id;
    let before = book(&fx);
    assert_eq!(before.papers.len(), 3, "papers: {:?}", before.papers);
    assert_eq!(
        assert_same_double(
            &before,
            &[original_id, copy_id],
            "Made from the same paper.",
        ),
        original_id
    );
    let open = before
        .doubles
        .iter()
        .find(|double| double.decision.is_none())
        .unwrap_or_else(|| panic!("the payment receipt is asked about: {:?}", before.doubles));
    let open_ids = sorted(open.ids.clone());
    assert_eq!(open_ids, sorted(vec![original_id, receipt_id]));
    assert!(open.reason.contains("123456"), "reason: {}", open.reason);

    fx.state
        .money_decide_double(&open.ids, Some("same"))
        .expect("say same");
    let together = book(&fx);
    assert_eq!(together.doubles.len(), 1, "doubles: {:?}", together.doubles);
    let one = &together.doubles[0];
    assert_eq!(one.decision.as_deref(), Some("same"));
    assert_eq!(
        sorted(one.ids.clone()),
        sorted(vec![original_id, copy_id, receipt_id])
    );
    let counted = countable(
        together
            .papers
            .iter()
            .find(|paper| paper.id == one.count_id)
            .expect("counted paper"),
    );
    assert!(counted, "the count id can count: {:?}", one);
    assert_eq!(counted_papers(&together).len(), 1);
    assert_eq!(total_of(&together), 125_000, "one amount for one payment");

    fx.state
        .money_decide_double(&open_ids, None)
        .expect("take back same");
    let asked = book(&fx);
    assert!(
        asked
            .doubles
            .iter()
            .any(|double| double.decision.is_none() && sorted(double.ids.clone()) == open_ids),
        "taking it back asks again: {:?}",
        asked.doubles
    );

    fx.state
        .money_decide_double(&open_ids, Some("different"))
        .expect("say different");
    let apart = book(&fx);
    assert_eq!(counted_papers(&apart).len(), 2);
    assert_eq!(total_of(&apart), 250_000, "two separate amounts");

    fx.state
        .money_decide_double(&open_ids, None)
        .expect("take back different");
    let again = book(&fx);
    assert!(
        again
            .doubles
            .iter()
            .any(|double| double.decision.is_none() && sorted(double.ids.clone()) == open_ids),
        "taking different back asks again: {:?}",
        again.doubles
    );
}

#[test]
fn a_copy_of_a_split_part_whose_middle_paper_was_removed_asks_nothing() {
    let _serial = serial();
    let fx = fixture("pdf-money-split-copy-middle");
    let source = bill(&fx);
    let names = save(
        &fx,
        "split-before-copy",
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
    let part1_rel = "Bills/2026/electricity-bill_part-1.pdf";
    let part2_rel = "Bills/2026/electricity-bill_part-2.pdf";
    give_dates(&fx, &[part2_rel]);
    let part1 = open_pdf(&fx, part1_rel);
    let names = save(
        &fx,
        "copy-part-one",
        vec![file(
            "part_one_copy",
            "Bills/2026",
            vec![
                NewPdfPage {
                    paper: part1.clone(),
                    index: 0,
                    turn: 90,
                },
                page(&part1, 1),
            ],
        )],
    );
    assert_eq!(names, vec!["part_one_copy.pdf"]);
    let copy_rel = "Bills/2026/part_one_copy.pdf";
    give_dates(&fx, &[copy_rel]);
    let part1_id = shelf_row(&fx, part1_rel).id;
    fx.state.remove_file(part1_id).expect("remove middle paper");
    settle(&fx);

    let after = book(&fx);
    assert_eq!(after.papers.len(), 3, "papers: {:?}", after.papers);
    assert_eq!(total_of(&after), 125_000);
    assert!(
        after
            .doubles
            .iter()
            .all(|double| double.decision.as_deref() == Some("same")),
        "the copy with no amount asks nothing: {:?}",
        after.doubles
    );
    let original_id = shelf_row(&fx, "Bills/2026/electricity-bill.pdf").id;
    let part2_id = shelf_row(&fx, part2_rel).id;
    let copy_id = shelf_row(&fx, copy_rel).id;
    assert_eq!(
        assert_same_double(
            &after,
            &[original_id, part2_id, copy_id],
            "Made from the same paper.",
        ),
        original_id
    );
}
