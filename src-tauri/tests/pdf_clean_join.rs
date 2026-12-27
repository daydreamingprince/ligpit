//! Joining chosen pages from several invented PDFs into one file.

mod common;

use common::pdf_clean_fixtures_more::build_text_pages;
use common::pdf_clean_fonts::build_shared_truetype_removed_encodings_fixture;
use common::pdf_clean_support::{
    assert_marker_absent, assert_marker_present, pdfium_page_texts, render_page_rgba,
};
use ligpit_lib::pdf::clean::{clean_pdf_join, CleanRefusalCode, JoinPage, PdfSource};

fn assert_page_same(
    source: &[u8],
    source_index: usize,
    output: &[u8],
    output_index: usize,
    context: &str,
) {
    let before = render_page_rgba(source, source_index);
    let after = render_page_rgba(output, output_index);
    assert_eq!(
        before, after,
        "{context}: output page {output_index} differs from source page {source_index}"
    );
}

#[test]
fn join_takes_chosen_pages_from_several_sources_in_any_order_and_repeats() {
    let left = build_text_pages(&["JOIN-LEFT-ZERO", "JOIN-LEFT-ONE", "JOIN-LEFT-REMOVED"]);
    let right = build_text_pages(&[
        "JOIN-RIGHT-REMOVED-ZERO",
        "JOIN-RIGHT-REMOVED-ONE",
        "JOIN-RIGHT-TWO",
    ]);
    let sources = [PdfSource::new(&left), PdfSource::new(&right)];
    let pages = [
        JoinPage::new(1, 2),
        JoinPage::new(0, 0),
        JoinPage::new(1, 2),
        JoinPage::new(0, 1),
    ];
    let output = clean_pdf_join(&sources, &pages).expect("chosen pages join");
    assert_marker_absent(&output.bytes, "JOIN-LEFT-REMOVED", "join left removed");
    assert_marker_absent(
        &output.bytes,
        "JOIN-RIGHT-REMOVED-ZERO",
        "join right removed zero",
    );
    assert_marker_absent(
        &output.bytes,
        "JOIN-RIGHT-REMOVED-ONE",
        "join right removed one",
    );
    for kept in ["JOIN-LEFT-ZERO", "JOIN-LEFT-ONE", "JOIN-RIGHT-TWO"] {
        assert_marker_present(&output.bytes, kept, "join kept");
    }
    let texts = pdfium_page_texts(&output.bytes);
    assert_eq!(texts.len(), 4);
    assert!(texts[0].contains("JOIN-RIGHT-TWO"));
    assert!(texts[1].contains("JOIN-LEFT-ZERO"));
    assert!(texts[2].contains("JOIN-RIGHT-TWO"));
    assert!(texts[3].contains("JOIN-LEFT-ONE"));
    assert_page_same(&right, 2, &output.bytes, 0, "join right duplicate first");
    assert_page_same(&left, 0, &output.bytes, 1, "join left zero");
    assert_page_same(&right, 2, &output.bytes, 2, "join right duplicate second");
    assert_page_same(&left, 1, &output.bytes, 3, "join left one");
    assert!(!output.kept_shared_font);
}

#[test]
fn join_reports_a_shared_font_kept_for_a_source_with_a_removed_page() {
    let plain = build_text_pages(&["JOIN-PLAIN-KEEP", "JOIN-PLAIN-REMOVED"]);
    let shared = build_shared_truetype_removed_encodings_fixture();
    let sources = [PdfSource::new(&plain), PdfSource::new(&shared.source)];
    let pages = [
        JoinPage::new(0, 0),
        JoinPage::new(1, 0),
        JoinPage::new(1, 2),
    ];
    let output = clean_pdf_join(&sources, &pages).expect("shared font source joins");
    assert!(output.kept_shared_font);
    for marker in &shared.removed_markers {
        assert_marker_absent(&output.bytes, marker, "join shared font removed source");
    }
    assert_marker_present(&output.bytes, "JOIN-PLAIN-KEEP", "join plain kept");
    assert_page_same(&plain, 0, &output.bytes, 0, "join plain");
    assert_page_same(&shared.source, 0, &output.bytes, 1, "join shared kept zero");
    assert_page_same(&shared.source, 2, &output.bytes, 2, "join shared kept two");
}

#[test]
fn join_refuses_empty_or_out_of_range_choices() {
    let source = build_text_pages(&["JOIN-REFUSAL-ZERO", "JOIN-REFUSAL-ONE"]);
    let sources = [PdfSource::new(&source)];
    assert_eq!(
        clean_pdf_join(&sources, &[]).unwrap_err().code,
        CleanRefusalCode::EmptySelection
    );
    assert_eq!(
        clean_pdf_join(&sources, &[JoinPage::new(0, 2)])
            .unwrap_err()
            .code,
        CleanRefusalCode::PageOutOfRange
    );
    assert_eq!(
        clean_pdf_join(&sources, &[JoinPage::new(1, 0)])
            .unwrap_err()
            .code,
        CleanRefusalCode::PageOutOfRange
    );
}

fn build_join_picture_link_fixture(prefix: &str) -> Vec<u8> {
    use common::pdf_clean_fixtures::{
        add_helvetica, marker_image, page_object, save, stream_text,
    };
    use lopdf::{dictionary, Document, Object};
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let mut kids = Vec::new();
    for index in 0..3 {
        let text_marker = format!("{prefix}-PAGE-{index}-TEXT-MARK");
        let image_marker = format!("{prefix}-IMG-{index}-MARK");
        let uri = format!("https://example.invalid/{prefix}-LINK-{index}-MARK");
        let image = doc.add_object(marker_image(&image_marker, 24, 24));
        let resources = doc.add_object(dictionary! {
            "Font" => dictionary! { "F1" => font },
            "XObject" => dictionary! { "Im0" => image },
        });
        let content = doc.add_object(stream_text(&format!(
            "BT /F1 14 Tf 48 735 Td ({text_marker}) Tj ET\nq 80 0 0 80 100 300 cm /Im0 Do Q"
        )));
        let link = doc.add_object(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Link",
            "Rect" => vec![50.into(), 700.into(), 240.into(), 720.into()],
            "A" => dictionary! {
                "S" => "URI",
                "URI" => Object::string_literal(uri),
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
            "Count" => 3,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    save(&mut doc)
}

#[test]
fn join_repeats_one_source_with_different_pages_without_mixing_object_numbers() {
    use common::pdf_clean_break_search::{assert_absent, assert_present};
    let left = build_join_picture_link_fixture("JOINPIC-LEFT");
    let right = build_join_picture_link_fixture("JOINPIC-RIGHT");
    let sources = [
        PdfSource::new(&left),
        PdfSource::new(&left),
        PdfSource::new(&right),
        PdfSource::new(&right),
    ];
    let pages = [
        JoinPage::new(0, 0),
        JoinPage::new(1, 2),
        JoinPage::new(2, 0),
        JoinPage::new(3, 1),
    ];
    let output = clean_pdf_join(&sources, &pages).expect("repeated picture/link source joins");
    assert_absent(
        &output.bytes,
        &[
            "JOINPIC-LEFT-PAGE-1-TEXT-MARK",
            "JOINPIC-LEFT-IMG-1-MARK",
            "JOINPIC-LEFT-LINK-1-MARK",
            "JOINPIC-RIGHT-PAGE-2-TEXT-MARK",
            "JOINPIC-RIGHT-IMG-2-MARK",
            "JOINPIC-RIGHT-LINK-2-MARK",
        ],
        "repeated join removed",
    );
    assert_present(
        &output.bytes,
        &[
            "JOINPIC-LEFT-PAGE-0-TEXT-MARK",
            "JOINPIC-LEFT-PAGE-2-TEXT-MARK",
            "JOINPIC-LEFT-IMG-0-MARK",
            "JOINPIC-LEFT-IMG-2-MARK",
            "JOINPIC-LEFT-LINK-0-MARK",
            "JOINPIC-LEFT-LINK-2-MARK",
            "JOINPIC-RIGHT-PAGE-0-TEXT-MARK",
            "JOINPIC-RIGHT-PAGE-1-TEXT-MARK",
            "JOINPIC-RIGHT-IMG-0-MARK",
            "JOINPIC-RIGHT-IMG-1-MARK",
            "JOINPIC-RIGHT-LINK-0-MARK",
            "JOINPIC-RIGHT-LINK-1-MARK",
        ],
        "repeated join kept",
    );
    assert_page_same(&left, 0, &output.bytes, 0, "repeated left page zero");
    assert_page_same(&left, 2, &output.bytes, 1, "repeated left page two");
    assert_page_same(&right, 0, &output.bytes, 2, "colliding right page zero");
    assert_page_same(&right, 1, &output.bytes, 3, "colliding right page one");
}
