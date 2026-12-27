//! Progress messages and stopping a page job between pages.

mod common;

use common::pdf_clean_fixtures_more::{build_missing_resource_fixture, build_text_pages};
use common::pdf_clean_support::pdfium_page_texts;
use common::{temp_dir, write_file};
use ligpit_lib::pdf::clean::{
    clean_pdf_join_to_file, clean_pdf_join_with_progress, CleanRefusalCode, JobControl, JoinPage,
    PdfSource,
};
use std::fs;

#[test]
fn progress_reports_every_copied_page_and_a_finished_file_is_written() {
    let left = build_text_pages(&[
        "PROGRESS-LEFT-ZERO",
        "PROGRESS-LEFT-ONE",
        "PROGRESS-LEFT-TWO",
    ]);
    let right = build_text_pages(&["PROGRESS-RIGHT-ZERO", "PROGRESS-RIGHT-ONE"]);
    let sources = [PdfSource::new(&left), PdfSource::new(&right)];
    let pages = [
        JoinPage::new(0, 0),
        JoinPage::new(1, 1),
        JoinPage::new(0, 2),
        JoinPage::new(1, 0),
    ];
    let mut seen = Vec::new();
    let output = clean_pdf_join_with_progress(&sources, &pages, &mut |done, total| {
        seen.push((done, total));
        JobControl::Continue
    })
    .expect("page job finishes");
    assert_eq!(seen, vec![(0, 4), (1, 4), (2, 4), (3, 4), (4, 4)]);
    let texts = pdfium_page_texts(&output.bytes);
    assert_eq!(texts.len(), 4);
    assert!(texts[0].contains("PROGRESS-LEFT-ZERO"));
    assert!(texts[1].contains("PROGRESS-RIGHT-ONE"));
    assert!(texts[2].contains("PROGRESS-LEFT-TWO"));
    assert!(texts[3].contains("PROGRESS-RIGHT-ZERO"));

    let directory = temp_dir("ligpit-q103-progress-save");
    let destination = directory.path().join("made-up-finished.pdf");
    let mut file_seen = Vec::new();
    let saved = clean_pdf_join_to_file(&sources, &pages, &destination, &mut |done, total| {
        file_seen.push((done, total));
        JobControl::Continue
    })
    .expect("finished page job writes its file");
    assert_eq!(file_seen, seen);
    assert_eq!(saved.bytes, output.bytes);
    assert_eq!(
        fs::read(&destination).expect("finished file readable"),
        saved.bytes
    );
}

#[test]
fn stopping_between_pages_cancels_and_leaves_no_file() {
    let good = build_text_pages(&["PROGRESS-GOOD-ZERO"]);
    let bad = build_missing_resource_fixture();
    let sources = [PdfSource::new(&good), PdfSource::new(&bad)];
    let pages = [JoinPage::new(0, 0), JoinPage::new(1, 0)];

    // Stop right away before any page is copied.
    let mut initial = Vec::new();
    let refusal = clean_pdf_join_with_progress(&sources, &pages, &mut |done, total| {
        initial.push((done, total));
        JobControl::Stop
    })
    .expect_err("stopped before the first page");
    assert_eq!(refusal.code, CleanRefusalCode::Cancelled);
    assert_eq!(initial, vec![(0, 2)]);

    // Stop after the first page; the second source's page would be refused if copied.
    let mut seen = Vec::new();
    let refusal = clean_pdf_join_with_progress(&sources, &pages, &mut |done, total| {
        seen.push((done, total));
        if done == 1 {
            JobControl::Stop
        } else {
            JobControl::Continue
        }
    })
    .expect_err("stopped between the two pages");
    assert_eq!(refusal.code, CleanRefusalCode::Cancelled);
    assert_eq!(seen, vec![(0, 2), (1, 2)]);

    let directory = temp_dir("ligpit-q103-progress-stop");
    let destination = directory.path().join("must-not-exist-madeup.pdf");
    let mut file_seen = Vec::new();
    let refusal = clean_pdf_join_to_file(&sources, &pages, &destination, &mut |done, total| {
        file_seen.push((done, total));
        if done == 1 {
            JobControl::Stop
        } else {
            JobControl::Continue
        }
    })
    .expect_err("stopped file job");
    assert_eq!(refusal.code, CleanRefusalCode::Cancelled);
    assert_eq!(file_seen, vec![(0, 2), (1, 2)]);
    assert!(
        !destination.exists(),
        "stopped job must leave no output file"
    );
    assert_eq!(
        fs::read_dir(directory.path())
            .expect("temp dir readable")
            .count(),
        0,
        "stopped job must leave no temporary file"
    );

    // An existing file is never changed, whether the job stops or finishes.
    let existing = directory.path().join("made-up-existing.pdf");
    write_file(&existing, b"MADE-UP-ORIGINAL-FILE-BYTES");
    let existing_sources = [PdfSource::new(&good)];
    let existing_pages = [JoinPage::new(0, 0), JoinPage::new(0, 0)];
    let mut existing_seen = Vec::new();
    let refusal = clean_pdf_join_to_file(
        &existing_sources,
        &existing_pages,
        &existing,
        &mut |done, total| {
            existing_seen.push((done, total));
            JobControl::Continue
        },
    )
    .expect_err("existing destination is not replaced");
    assert_eq!(refusal.code, CleanRefusalCode::Io);
    assert_eq!(existing_seen, vec![(0, 2), (1, 2), (2, 2)]);
    assert_eq!(
        fs::read(&existing).expect("existing file readable"),
        b"MADE-UP-ORIGINAL-FILE-BYTES"
    );

    // Stopping on the last page still prevents writing the checked output.
    let finish = build_text_pages(&["PROGRESS-FINISH-ZERO", "PROGRESS-FINISH-ONE"]);
    let finish_sources = [PdfSource::new(&finish)];
    let finish_pages = [JoinPage::new(0, 0), JoinPage::new(0, 1)];
    let last_destination = directory.path().join("made-up-last-page-stop.pdf");
    let mut last_seen = Vec::new();
    let refusal = clean_pdf_join_to_file(
        &finish_sources,
        &finish_pages,
        &last_destination,
        &mut |done, total| {
            last_seen.push((done, total));
            if done == total {
                JobControl::Stop
            } else {
                JobControl::Continue
            }
        },
    )
    .expect_err("stopped on the last page");
    assert_eq!(refusal.code, CleanRefusalCode::Cancelled);
    assert_eq!(last_seen, vec![(0, 2), (1, 2), (2, 2)]);
    assert!(
        !last_destination.exists(),
        "last-page stop must leave no file"
    );
}

fn build_picture_link_pages(prefix: &str) -> Vec<u8> {
    use common::pdf_clean_fixtures::{add_helvetica, marker_image, page_object, save, stream_text};
    use lopdf::{dictionary, Document, Object};
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let mut kids = Vec::new();
    for index in 0..2 {
        let image = doc.add_object(marker_image(&format!("{prefix}-IMG-{index}-MARK"), 24, 24));
        let resources = doc.add_object(dictionary! {
            "Font" => dictionary! { "F1" => font },
            "XObject" => dictionary! { "Im0" => image },
        });
        let content = doc.add_object(stream_text(&format!(
            "BT /F1 14 Tf 48 735 Td ({prefix}-TEXT-{index}-MARK) Tj ET\nq 80 0 0 80 100 300 cm /Im0 Do Q"
        )));
        let link = doc.add_object(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Link",
            "Rect" => vec![50.into(), 700.into(), 240.into(), 720.into()],
            "A" => dictionary! {
                "S" => "URI",
                "URI" => Object::string_literal(format!("https://example.invalid/{prefix}-LINK-{index}-MARK")),
            },
        });
        let page = doc.add_object(page_object(
            pages_id,
            Some(Object::Reference(resources)),
            Object::Reference(content),
            Some(vec![Object::Reference(link)]),
        ));
        kids.push(Object::Reference(page));
    }
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => 2,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    save(&mut doc)
}

#[test]
fn stopping_a_picture_and_link_job_halfway_leaves_no_file_or_temp_file() {
    let source = build_picture_link_pages("PROGRESSPIC");
    let sources = [PdfSource::new(&source)];
    let pages = [JoinPage::new(0, 0), JoinPage::new(0, 1)];
    let directory = temp_dir("ligpit-q103-progress-picture-link-stop");
    let destination = directory.path().join("made-up-picture-stop.pdf");
    let mut seen = Vec::new();
    let refusal = clean_pdf_join_to_file(&sources, &pages, &destination, &mut |done, total| {
        seen.push((done, total));
        if done == 1 {
            JobControl::Stop
        } else {
            JobControl::Continue
        }
    })
    .expect_err("stopped picture/link file job");
    assert_eq!(refusal.code, CleanRefusalCode::Cancelled);
    assert_eq!(seen, vec![(0, 2), (1, 2)]);
    assert!(
        !destination.exists(),
        "stopped job must leave no output file"
    );
    assert_eq!(
        fs::read_dir(directory.path())
            .expect("temp dir readable")
            .count(),
        0,
        "stopped job must leave no temporary file"
    );
}
