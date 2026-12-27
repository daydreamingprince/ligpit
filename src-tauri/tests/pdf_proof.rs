//! Proof measurements for the PDF tools plan (v8, section 9 step 0).
//!
//! Every document here is made up in memory with invented words. No real
//! files, names or network access are involved. Measurements are printed so
//! the report can quote them; assertions lock the behaviour that was measured.

mod common;

#[path = "common/pdf_proof.rs"]
mod support;

use common::{entry_names, read_file, temp_dir, write_file};
use lopdf::{Document, LoadOptions, Object, ObjectId};
use pdfium_render::prelude::PdfPageRenderRotation;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn normalize(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn lenient_options() -> LoadOptions {
    LoadOptions {
        strict: false,
        max_decompressed_size: None,
        ..LoadOptions::default()
    }
}

fn build_job(sources: &[&Path], ops: Vec<support::BuildOp>, output: &Path) -> support::BuildJob {
    support::BuildJob {
        sources: sources.iter().map(|path| path_str(path)).collect(),
        ops,
        output: path_str(output),
    }
}

fn import_op(source: usize, pages: &str) -> support::BuildOp {
    support::BuildOp::Import {
        source,
        pages: pages.to_string(),
    }
}

// ---------------------------------------------------------------------------
// 1. Order, duplicates and two source files
// ---------------------------------------------------------------------------

#[test]
fn pdf_proof_1_order_and_duplicates() {
    let _guard = support::serial();
    let started = Instant::now();
    let temp = temp_dir("pdf-proof-q1");
    let source_a = temp.path().join("source-a.pdf");
    let source_b = temp.path().join("source-b.pdf");
    let output = temp.path().join("out.pdf");
    write_file(
        &source_a,
        &support::build_text_document(support::Q1_SOURCE_A_TOKENS),
    );
    write_file(
        &source_b,
        &support::build_text_document(support::Q1_SOURCE_B_TOKENS),
    );

    // One import operation per source file: pages in any order, one repeated
    // page in the same call, and a second source appended after the first.
    let job = build_job(
        &[&source_a, &source_b],
        vec![import_op(0, "3,1,3,2"), import_op(1, "2,1")],
        &output,
    );
    let (pages, first_text, last_text) =
        support::run_build_in_process(&job).expect("Q1 build succeeds");
    assert_eq!(pages, 6);

    let out_bytes = read_file(&output);
    let production_pages =
        ligpit_lib::pdf::extract_pages(&out_bytes).expect("production extract_pages reads output");
    assert_eq!(production_pages.len(), 6);
    let tokens: Vec<String> = production_pages
        .iter()
        .map(|text| normalize(text))
        .collect();
    let expected: Vec<String> = support::Q1_EXPECTED_TOKENS
        .iter()
        .map(|token| token.to_string())
        .collect();
    let direct = support::pdfium_page_texts(support::pdfium(), &out_bytes).expect("pdfium text");
    let direct_tokens: Vec<String> = direct.iter().map(|text| normalize(text)).collect();

    eprintln!(
        "Q1 pages={pages} bytes={} elapsed_ms={} tokens={tokens:?} first_text={first_text:?} last_text={last_text:?}",
        out_bytes.len(),
        started.elapsed().as_millis()
    );
    assert_eq!(
        tokens, expected,
        "ordered page text from production extraction"
    );
    assert_eq!(direct_tokens, expected, "ordered page text from PDFium");
}

// ---------------------------------------------------------------------------
// 2. Removed content: what stays in a new file after omitting one page?
// ---------------------------------------------------------------------------

#[test]
fn pdf_proof_2_removed_page_leftovers() {
    let _guard = support::serial();
    let started = Instant::now();
    let temp = temp_dir("pdf-proof-q2");
    let source = temp.path().join("source.pdf");
    let source_bytes = support::build_removed_content_fixture();
    write_file(&source, &source_bytes);

    let pdf = support::pdfium();
    let source_audit = support::audit_pdf(pdf, &source_bytes, support::Q2_MARKERS);
    let source_found = source_audit.found_markers(support::Q2_MARKERS);
    eprintln!(
        "{}",
        source_audit.describe("Q2 source", support::Q2_MARKERS)
    );
    assert_eq!(
        source_found.len(),
        support::Q2_MARKERS.len(),
        "the source audit must find every marker before output leftovers are judged"
    );

    // Method A: PDFium imports the three pages kept into a brand-new document.
    let output_pdfium = temp.path().join("output-pdfium.pdf");
    let job = build_job(&[&source], vec![import_op(0, "1,3,4")], &output_pdfium);
    let (pages, _, _) = support::run_build_in_process(&job).expect("PDFium removal build succeeds");
    assert_eq!(pages, 3);
    let pdfium_bytes = read_file(&output_pdfium);
    let pdfium_audit = support::audit_pdf(pdf, &pdfium_bytes, support::Q2_MARKERS);
    eprintln!(
        "{}",
        pdfium_audit.describe("Q2 output PDFium import (pages 1,3,4)", support::Q2_MARKERS)
    );
    let pdfium_texts = support::pdfium_page_texts(pdf, &pdfium_bytes).expect("PDFium output text");
    assert_eq!(
        pdfium_texts
            .iter()
            .map(|text| normalize(text))
            .collect::<Vec<_>>(),
        vec![
            "RETAINED-PAGE-ONE".to_string(),
            "RETAINED-PAGE-THREE".to_string(),
            "RETAINED-PAGE-FOUR".to_string(),
        ]
    );
    // PDFium drops the removed text, catalog features and unreachable object,
    // but keeps the picture reachable through the shared resource dictionary.
    assert_eq!(
        pdfium_audit.leftover_markers(support::Q2_MARKERS),
        vec!["PICMARK9"]
    );
    assert!(!pdfium_audit.anywhere("ZEBRA-REMOVED-9271"));
    assert!(!pdfium_audit.anywhere("GHOST-MARK-5506"));
    assert_eq!(pdfium_audit.page_count, 3);
    assert_eq!(pdfium_audit.object_count, 12);
    assert_eq!(pdfium_audit.reachable_count, 12);
    assert!(pdfium_audit.unreachable_objects.is_empty());
    assert_eq!(pdfium_audit.stream_count, 4);

    // Method B: lopdf deletes page 2 and prunes objects not reachable from the trailer.
    let mut lopdf_doc =
        Document::load_mem_with_options(&source_bytes, lenient_options()).expect("source loads");
    lopdf_doc.delete_pages(&[support::Q2_REMOVED_PAGE_NUMBER]);
    let pruned = lopdf_doc.prune_objects();
    let lopdf_bytes = support::save_doc(&mut lopdf_doc);
    let lopdf_audit = support::audit_pdf(pdf, &lopdf_bytes, support::Q2_MARKERS);
    eprintln!(
        "Q2 method B lopdf delete_pages + prune_objects: pruned={} objects",
        pruned.len()
    );
    eprintln!(
        "{}",
        lopdf_audit.describe("Q2 output lopdf delete_pages+prune", support::Q2_MARKERS)
    );
    assert_eq!(
        lopdf_doc.get_pages().len(),
        3,
        "lopdf keeps three pages after deleting page 2"
    );
    // delete_pages + prune_objects removes page text and the unreachable ghost,
    // but keeps Info, XMP, outlines, attachment and the shared picture.
    assert_eq!(
        lopdf_audit.leftover_markers(support::Q2_MARKERS),
        vec![
            "PICMARK9",
            "TITLE-MARK-5501",
            "XMP-MARK-5502",
            "OUTLINE-MARK-5503",
            "ATTACH-NAME-5504",
            "ATTACH-BODY-5505",
        ]
    );
    assert!(!lopdf_audit.anywhere("ZEBRA-REMOVED-9271"));
    assert!(lopdf_audit.anywhere("PICMARK9"));
    assert_eq!(lopdf_audit.page_count, 3);
    assert_eq!(lopdf_audit.object_count, 18);
    assert_eq!(lopdf_audit.reachable_count, 17);
    assert_eq!(lopdf_audit.unreachable_objects.len(), 1);
    assert_eq!(lopdf_audit.stream_count, 7);
    let lopdf_texts = support::pdfium_page_texts(pdf, &lopdf_bytes).expect("lopdf output text");
    assert_eq!(
        lopdf_texts
            .iter()
            .map(|text| normalize(text))
            .collect::<Vec<_>>(),
        vec![
            "RETAINED-PAGE-ONE".to_string(),
            "RETAINED-PAGE-THREE".to_string(),
            "RETAINED-PAGE-FOUR".to_string(),
        ]
    );

    // Method C: PDFium import, then lopdf strips XObject resource entries that
    // no remaining page content invokes, then prunes unreachable objects.
    let mut mixed_doc = Document::load_mem_with_options(&pdfium_bytes, lenient_options())
        .expect("import output loads");
    let mixed_stripped = support::strip_unused_xobjects(&mut mixed_doc);
    let mixed_pruned = mixed_doc.prune_objects();
    let mixed_bytes = support::save_doc(&mut mixed_doc);
    let mixed_audit = support::audit_pdf(pdf, &mixed_bytes, support::Q2_MARKERS);
    eprintln!(
        "Q2 method C PDFium import then lopdf strip_unused_xobjects + prune_objects: stripped_entries={} pruned={} objects",
        mixed_stripped,
        mixed_pruned.len()
    );
    eprintln!(
        "{}",
        mixed_audit.describe(
            "Q2 output PDFium import + lopdf strip unused XObjects + prune",
            support::Q2_MARKERS
        )
    );
    // This combined method is the working removal proof for the fixture:
    // PDFium's fresh import drops catalog features and unreachable objects;
    // lopdf's content scan removes the unused shared XObject entry; pruning
    // drops the now-unreachable picture stream.
    assert_eq!(mixed_stripped, 1, "one unused XObject entry is stripped");
    assert_eq!(
        mixed_pruned.len(),
        1,
        "one orphaned picture object is pruned"
    );
    assert!(
        mixed_audit.leftover_markers(support::Q2_MARKERS).is_empty(),
        "combined removal leaves no marker: {:?}",
        mixed_audit.leftover_markers(support::Q2_MARKERS)
    );
    assert_eq!(mixed_audit.page_count, 3);
    assert_eq!(mixed_audit.object_count, 11);
    assert_eq!(mixed_audit.reachable_count, 11);
    assert!(mixed_audit.unreachable_objects.is_empty());
    assert_eq!(mixed_audit.stream_count, 3);
    let mixed_texts = support::pdfium_page_texts(pdf, &mixed_bytes).expect("mixed output text");
    assert_eq!(
        mixed_texts
            .iter()
            .map(|text| normalize(text))
            .collect::<Vec<_>>(),
        vec![
            "RETAINED-PAGE-ONE".to_string(),
            "RETAINED-PAGE-THREE".to_string(),
            "RETAINED-PAGE-FOUR".to_string(),
        ]
    );

    eprintln!(
        "Q2 summary: source_bytes={} pdfium_bytes={} lopdf_bytes={} mixed_bytes={} elapsed_ms={}",
        source_bytes.len(),
        pdfium_bytes.len(),
        lopdf_bytes.len(),
        mixed_bytes.len(),
        started.elapsed().as_millis()
    );
    eprintln!(
        "Q2 leftover markers: pdfium={:?} lopdf={:?} pdfium_then_prune={:?}",
        pdfium_audit.leftover_markers(support::Q2_MARKERS),
        lopdf_audit.leftover_markers(support::Q2_MARKERS),
        mixed_audit.leftover_markers(support::Q2_MARKERS),
    );
    eprintln!(
        "Q2 removed-page-only markers (text, picture): pdfium text={} picture={} | lopdf text={} picture={} | mixed text={} picture={}",
        pdfium_audit.anywhere("ZEBRA-REMOVED-9271"),
        pdfium_audit.anywhere("PICMARK9"),
        lopdf_audit.anywhere("ZEBRA-REMOVED-9271"),
        lopdf_audit.anywhere("PICMARK9"),
        mixed_audit.anywhere("ZEBRA-REMOVED-9271"),
        mixed_audit.anywhere("PICMARK9"),
    );

    // The locked assertions are added after the first measurement run:
    // see the report for which method (if any) proved clean.
}

// ---------------------------------------------------------------------------
// 3. Source bytes, size and mtime unchanged, including a killed job
// ---------------------------------------------------------------------------

#[test]
fn pdf_proof_3_source_unchanged_and_killed_job() {
    let _guard = support::serial();
    let temp = temp_dir("pdf-proof-q3");
    let source = temp.path().join("source.pdf");
    write_file(
        &source,
        &support::build_text_document(&["KEEP-SOURCE-ONE", "KEEP-SOURCE-TWO", "KEEP-SOURCE-THREE"]),
    );

    let before_bytes = read_file(&source);
    let before_hash = support::sha256_hex(&before_bytes);
    let before_meta = fs::metadata(&source).expect("source metadata before");
    let before_modified = before_meta.modified().expect("source mtime before");
    let before_len = before_meta.len();

    // Normal helper build.
    let output = temp.path().join("out.pdf");
    let job = build_job(&[&source], vec![import_op(0, "3,1")], &output);
    let run = support::run_build_child(&job, Duration::from_secs(30));
    assert!(!run.timed_out, "normal build timed out. Log:\n{}", run.log);
    assert!(run.exit_ok, "normal build helper failed. Log:\n{}", run.log);
    let result = run.result.expect("normal build helper result");
    assert_eq!(result.outcome, "ok", "normal build result: {result:?}");
    assert!(output.exists(), "normal build should write output");

    let after_bytes = read_file(&source);
    let after_meta = fs::metadata(&source).expect("source metadata after normal build");
    let after_modified = after_meta
        .modified()
        .expect("source mtime after normal build");
    assert_eq!(
        after_bytes, before_bytes,
        "source bytes changed after normal build"
    );
    assert_eq!(support::sha256_hex(&after_bytes), before_hash);
    assert_eq!(after_meta.len(), before_len);
    assert_eq!(
        after_modified, before_modified,
        "source mtime changed after normal build"
    );
    eprintln!(
        "Q3 normal child build: source_len={} source_sha256={} mtime_unchanged=true helper_elapsed_ms={} output_bytes={:?}",
        before_len, before_hash, result.elapsed_ms, result.output_bytes
    );

    // Killed halfway through an unfinished build.
    let output_dir = temp.path().join("killed-output");
    fs::create_dir_all(&output_dir).expect("killed output dir");
    let killed_output = output_dir.join("killed.pdf");
    let status = temp.path().join("status.txt");
    let (saw_started_and_killed, log) =
        support::run_endless_child_kill(&source, &killed_output, &status, Duration::from_secs(30));
    assert!(
        saw_started_and_killed,
        "endless child never reported STARTED and was not killed. Log:\n{log}"
    );
    let status_text = fs::read_to_string(&status).expect("status file from endless child");
    assert_eq!(status_text, "STARTED");

    let killed_bytes = read_file(&source);
    let killed_meta = fs::metadata(&source).expect("source metadata after killed build");
    let killed_modified = killed_meta
        .modified()
        .expect("source mtime after killed build");
    assert_eq!(
        killed_bytes, before_bytes,
        "source bytes changed after killed build"
    );
    assert_eq!(support::sha256_hex(&killed_bytes), before_hash);
    assert_eq!(killed_meta.len(), before_len);
    assert_eq!(
        killed_modified, before_modified,
        "source mtime changed after killed build"
    );
    assert!(
        !killed_output.exists(),
        "a killed build must not leave an output file"
    );
    assert!(
        entry_names(&output_dir).is_empty(),
        "a killed build left files in the output folder: {:?}",
        entry_names(&output_dir)
    );
    eprintln!(
        "Q3 killed child: status={status_text:?} source_unchanged=true output_written={} output_dir_entries={:?}",
        killed_output.exists(),
        entry_names(&output_dir)
    );
}

// ---------------------------------------------------------------------------
// 4. Turning: /Rotate, inherited /Rotate, nonzero CropBox, odd sizes
// ---------------------------------------------------------------------------

fn verify_q4_pages(pdf: &pdfium_render::prelude::Pdfium, bytes: &[u8], label: &str) {
    let expected = support::q4_pages();
    let document = pdf
        .load_pdf_from_byte_slice(bytes, None)
        .expect("Q4 document loads");
    assert_eq!(document.pages().len() as usize, expected.len());
    for (index, page_expected) in expected.iter().enumerate() {
        let page = document.pages().get(index as i32).expect("Q4 page");
        let width_pt = page.width().value;
        let height_pt = page.height().value;
        let rotation = page.rotation().expect("Q4 rotation readable");
        let (bw, bh, rgba) =
            support::render_pdfium_rgba(pdf, bytes, index, 240).expect("Q4 render");
        let ratio = bw as f32 / bh as f32;
        let expected_ratio = page_expected.width_pts / page_expected.height_pts;
        assert!(
            (width_pt - page_expected.width_pts).abs() <= 0.6,
            "{label} page {}: width {width_pt} != expected {}",
            index + 1,
            page_expected.width_pts
        );
        assert!(
            (height_pt - page_expected.height_pts).abs() <= 0.6,
            "{label} page {}: height {height_pt} != expected {}",
            index + 1,
            page_expected.height_pts
        );
        assert!(
            (ratio - expected_ratio).abs() <= 0.04,
            "{label} page {}: rendered ratio {ratio} != expected {expected_ratio}",
            index + 1
        );
        let red = support::color_stats(bw, bh, &rgba, "red");
        let blue = support::color_stats(bw, bh, &rgba, "blue");
        let green = support::color_stats(bw, bh, &rgba, "green");
        support::assert_corner(
            &red,
            page_expected.red_corner,
            &format!("{label} page {} red", index + 1),
        );
        support::assert_corner(
            &blue,
            page_expected.blue_corner,
            &format!("{label} page {} blue", index + 1),
        );
        assert_eq!(
            green.count,
            0,
            "{label} page {}: green square outside CropBox was drawn ({})",
            index + 1,
            green.count
        );
        eprintln!(
            "{label} page {}: rotation={rotation:?} size={width_pt:.1}x{height_pt:.1}pt bitmap={bw}x{bh} red={}@{:?} blue={}@{:?} green={}",
            index + 1,
            red.count,
            red.centroid,
            blue.count,
            blue.centroid,
            green.count
        );
    }
}

#[test]
fn pdf_proof_4_rotation_crop_and_turning() {
    let _guard = support::serial();
    let started = Instant::now();
    let temp = temp_dir("pdf-proof-q4");
    let source = temp.path().join("rotation-crop.pdf");
    let source_bytes = support::build_rotation_crop_fixture();
    write_file(&source, &source_bytes);
    let pdf = support::pdfium();

    verify_q4_pages(pdf, &source_bytes, "Q4 source");

    let imported = temp.path().join("imported.pdf");
    let job = build_job(&[&source], vec![import_op(0, "1-5")], &imported);
    let (pages, _, _) = support::run_build_in_process(&job).expect("Q4 import succeeds");
    assert_eq!(pages, 5);
    let imported_bytes = read_file(&imported);
    verify_q4_pages(pdf, &imported_bytes, "Q4 imported");

    // Turning: SetRotation replaces the page's effective rotation rather than
    // adding to it. Page 1 of the new file comes from source page 5 (no
    // rotation, red top-left, blue bottom-right); page 2 comes from source
    // page 1 (rotation 90, underlying red top-left, blue bottom-right).
    let turned = temp.path().join("turned.pdf");
    let turn_job = build_job(
        &[&source],
        vec![
            import_op(0, "5,1"),
            support::BuildOp::SetRotation {
                page: 0,
                degrees: 90,
            },
            support::BuildOp::SetRotation {
                page: 1,
                degrees: 180,
            },
        ],
        &turned,
    );
    let (turn_pages, _, _) =
        support::run_build_in_process(&turn_job).expect("Q4 turn job succeeds");
    assert_eq!(turn_pages, 2);
    let turned_bytes = read_file(&turned);
    let document = pdf
        .load_pdf_from_byte_slice(&turned_bytes, None)
        .expect("turned document loads");

    // Page 1: source page 5 turned 90: 211 x 333 pt, red top-right, blue bottom-left.
    let page0 = document.pages().get(0).expect("turned page 1");
    let rotation0 = page0.rotation().expect("turned rotation 1");
    let w0 = page0.width().value;
    let h0 = page0.height().value;
    assert_eq!(rotation0, PdfPageRenderRotation::Degrees90);
    assert!((w0 - 211.0).abs() <= 0.6 && (h0 - 333.0).abs() <= 0.6);
    let (bw0, bh0, rgba0) =
        support::render_pdfium_rgba(pdf, &turned_bytes, 0, 240).expect("turn render 1");
    let red0 = support::color_stats(bw0, bh0, &rgba0, "red");
    let blue0 = support::color_stats(bw0, bh0, &rgba0, "blue");
    support::assert_corner(&red0, "top-right", "Q4 turned page 1 red");
    support::assert_corner(&blue0, "bottom-left", "Q4 turned page 1 blue");

    // Page 2: source page 1 already had /Rotate 90; setting 180 yields 180,
    // not 270. Under rotation 180 the underlying red is bottom-right and the
    // blue is top-left, and the page is 300 x 200 pt again.
    let page1 = document.pages().get(1).expect("turned page 2");
    let rotation1 = page1.rotation().expect("turned rotation 2");
    let w1 = page1.width().value;
    let h1 = page1.height().value;
    assert_eq!(rotation1, PdfPageRenderRotation::Degrees180);
    assert!(
        (w1 - 300.0).abs() <= 0.6 && (h1 - 200.0).abs() <= 0.6,
        "set_rotation is absolute: expected 300x200 after 180, got {w1}x{h1}"
    );
    let (bw1, bh1, rgba1) =
        support::render_pdfium_rgba(pdf, &turned_bytes, 1, 240).expect("turn render 2");
    let red1 = support::color_stats(bw1, bh1, &rgba1, "red");
    let blue1 = support::color_stats(bw1, bh1, &rgba1, "blue");
    support::assert_corner(&red1, "bottom-right", "Q4 turned page 2 red");
    support::assert_corner(&blue1, "top-left", "Q4 turned page 2 blue");

    eprintln!(
        "Q4 turning: page1 rotation={rotation0:?} size={w0:.1}x{h0:.1} red={}@{:?} blue={}@{:?}; page2 rotation={rotation1:?} size={w1:.1}x{h1:.1} red={}@{:?} blue={}@{:?} elapsed_ms={}",
        red0.count, red0.centroid, blue0.count, blue0.centroid,
        red1.count, red1.centroid, blue1.count, blue1.centroid,
        started.elapsed().as_millis()
    );
}

// ---------------------------------------------------------------------------
// 5. Flatten: filled form field, ticked box, page note, link
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default)]
struct Q5Pixels {
    width: u32,
    height: u32,
    field_a_red: usize,
    field_b_dark: usize,
    checkbox_green: usize,
    note_yellow: usize,
}

fn q5_pixels(label: &str, bytes: &[u8]) -> Q5Pixels {
    let (width, height, rgba) =
        support::production_render_rgba(bytes, 0, 100).expect("production render of Q5 page");
    let page_pt = [612.0, 792.0];
    let field_a_red = support::rect_color_count(
        width,
        height,
        &rgba,
        support::Q5_FIELD_A_RECT,
        page_pt,
        "red",
    );
    let field_b_dark = support::rect_color_count(
        width,
        height,
        &rgba,
        support::Q5_FIELD_B_RECT,
        page_pt,
        "dark",
    );
    let checkbox_green = support::rect_color_count(
        width,
        height,
        &rgba,
        support::Q5_CHECKBOX_RECT,
        page_pt,
        "green",
    );
    let note_yellow = support::rect_color_count(
        width,
        height,
        &rgba,
        support::Q5_NOTE_RECT,
        page_pt,
        "yellow",
    );
    eprintln!(
        "Q5 {label}: production render {width}x{height} fieldA_red={field_a_red} fieldB_dark={field_b_dark} checkbox_green={checkbox_green} note_yellow={note_yellow}"
    );
    Q5Pixels {
        width,
        height,
        field_a_red,
        field_b_dark,
        checkbox_green,
        note_yellow,
    }
}

fn print_q5_features(label: &str, bytes: &[u8]) -> (support::FeatureReport, support::RawFeatures) {
    let features = support::inspect_features(support::pdfium(), bytes).expect("Q5 features");
    let raw = support::inspect_raw_features(bytes);
    eprintln!(
        "Q5 {label}: pdfium has_form={} annotations={:?} fields={:?} links={:?} | raw acroform={} fields={} text_field={} annots_page1={}",
        features.has_form,
        features.annotations,
        features.form_fields,
        features.links,
        raw.acroform,
        raw.acroform_fields,
        raw.text_field,
        raw.annots_page1
    );
    (features, raw)
}

#[test]
fn pdf_proof_5_flatten_form_and_note() {
    let _guard = support::serial();
    let started = Instant::now();
    let temp = temp_dir("pdf-proof-q5");
    let source = temp.path().join("form.pdf");
    let source_bytes = support::build_form_fixture();
    write_file(&source, &source_bytes);

    let (source_features, source_raw) = print_q5_features("source", &source_bytes);
    let source_pixels = q5_pixels("source", &source_bytes);

    // Import without flattening.
    let plain_out = temp.path().join("imported-plain.pdf");
    let plain_job = build_job(&[&source], vec![import_op(0, "1")], &plain_out);
    let (plain_pages, _, _) =
        support::run_build_in_process(&plain_job).expect("Q5 plain import succeeds");
    assert_eq!(plain_pages, 1);
    let plain_bytes = read_file(&plain_out);
    let (plain_features, plain_raw) = print_q5_features("imported_plain", &plain_bytes);
    let plain_pixels = q5_pixels("imported_plain", &plain_bytes);

    // Flatten in the loaded source copy, then import.
    let flat_out = temp.path().join("imported-flattened.pdf");
    let flat_job = build_job(
        &[&source],
        vec![
            support::BuildOp::Flatten { source: 0, page: 0 },
            import_op(0, "1"),
        ],
        &flat_out,
    );
    let (flat_pages, _, _) =
        support::run_build_in_process(&flat_job).expect("Q5 flatten import succeeds");
    assert_eq!(flat_pages, 1);
    let flat_bytes = read_file(&flat_out);
    let (flat_features, flat_raw) = print_q5_features("flattened_then_imported", &flat_bytes);
    let flat_pixels = q5_pixels("flattened_then_imported", &flat_bytes);

    eprintln!(
        "Q5 sizes: source={} plain={} flat={} elapsed_ms={}",
        source_bytes.len(),
        plain_bytes.len(),
        flat_bytes.len(),
        started.elapsed().as_millis()
    );
    eprintln!(
        "Q5 pixel summary: source={source_pixels:?} plain={plain_pixels:?} flat={flat_pixels:?}"
    );

    // Source: form, filled text field, ticked box, sticky note and link exist
    // and all three marks (field A red, field B dark, box green) plus the
    // sticky note icon are visible in Ligpit's own page picture.
    assert!(source_features.has_form);
    assert_eq!(source_features.form_fields.len(), 3);
    assert!(source_features
        .form_fields
        .iter()
        .any(|field| field.contains("Text:FilledField") && field.contains("WILMA-KEEPSAKE-71")));
    assert!(source_features
        .form_fields
        .iter()
        .any(|field| field.contains("Text:NoAppearanceField") && field.contains("NO-AP-VALUE-88")));
    assert!(source_features
        .form_fields
        .iter()
        .any(|field| field.contains("Checkbox:TickedBox checked=true")));
    assert_eq!(source_features.annotations.len(), 5);
    assert_eq!(source_features.links.len(), 5);
    assert!(source_features
        .links
        .iter()
        .all(|link| link == "uri:https://example.invalid/note-link"));
    assert!(source_raw.acroform);
    assert_eq!(source_raw.acroform_fields, 3);
    assert_eq!(source_raw.annots_page1, 5);
    assert_eq!(source_pixels.width, 850);
    assert_eq!(source_pixels.height, 1100);
    assert!(source_pixels.field_a_red >= 500, "{source_pixels:?}");
    assert!(source_pixels.field_b_dark >= 300, "{source_pixels:?}");
    assert!(source_pixels.checkbox_green >= 200, "{source_pixels:?}");
    assert!(source_pixels.note_yellow >= 100, "{source_pixels:?}");

    // Plain import keeps the annotation dictionaries and the sticky-note icon
    // in the picture, but loses the AcroForm fields so no field value or ticked
    // box is drawn.
    assert!(!plain_features.has_form);
    assert!(plain_features.form_fields.is_empty());
    assert_eq!(
        plain_features.annotations,
        vec![
            "Widget".to_string(),
            "Widget".to_string(),
            "Widget".to_string(),
            "Text".to_string(),
            "Link".to_string(),
        ]
    );
    assert!(!plain_raw.acroform);
    assert_eq!(plain_raw.acroform_fields, 0);
    assert_eq!(plain_raw.annots_page1, 5);
    assert_eq!(plain_pixels.width, 850);
    assert_eq!(plain_pixels.height, 1100);
    assert_eq!(plain_pixels.field_a_red, 0, "plain import hides field A");
    assert_eq!(plain_pixels.field_b_dark, 0, "plain import hides field B");
    assert_eq!(
        plain_pixels.checkbox_green, 0,
        "plain import hides ticked box"
    );
    assert_eq!(plain_pixels.note_yellow, source_pixels.note_yellow);

    // Flatten before import bakes in the appearances that exist (field A and
    // the ticked box), loses the no-appearance field B value and the sticky
    // note icon, and removes all annotations including the link.
    assert!(!flat_features.has_form);
    assert!(flat_features.form_fields.is_empty());
    assert!(flat_features.annotations.is_empty());
    assert!(flat_features.links.is_empty());
    assert!(!flat_raw.acroform);
    assert_eq!(flat_raw.acroform_fields, 0);
    assert_eq!(flat_raw.annots_page1, 0);
    assert_eq!(flat_pixels.width, 850);
    assert_eq!(flat_pixels.height, 1100);
    assert_eq!(
        flat_pixels.field_a_red, source_pixels.field_a_red,
        "flatten keeps field A appearance"
    );
    assert_eq!(
        flat_pixels.field_b_dark, 0,
        "flatten loses no-AP field B value"
    );
    assert_eq!(
        flat_pixels.checkbox_green, source_pixels.checkbox_green,
        "flatten keeps ticked box appearance"
    );
    assert_eq!(flat_pixels.note_yellow, 0, "flatten loses sticky note icon");
}

// ---------------------------------------------------------------------------
// 6. Lost things: links, bookmarks, form fields, attachments, tags, sig field
// ---------------------------------------------------------------------------

fn print_feature_report(label: &str, report: &support::FeatureReport) {
    eprintln!(
        "Q6 {label} pdfium: pages={} links={:?} bookmarks={:?} annotations={:?} form_fields={:?} attachments={:?} attachment_bytes={} attachment_body={:?} tagged={} has_form={} signatures_len={}",
        report.pages,
        report.links,
        report.bookmarks,
        report.annotations,
        report.form_fields,
        report.attachment_names,
        report.attachment_bytes,
        String::from_utf8_lossy(&report.attachment_body),
        report.tagged,
        report.has_form,
        report.signatures
    );
}

#[test]
fn pdf_proof_6_lost_features() {
    let _guard = support::serial();
    let started = Instant::now();
    let temp = temp_dir("pdf-proof-q6");
    let source = temp.path().join("features.pdf");
    let source_bytes = support::build_feature_fixture();
    write_file(&source, &source_bytes);
    let pdf = support::pdfium();

    let source_features =
        support::inspect_features(pdf, &source_bytes).expect("Q6 source features");
    let source_raw = support::inspect_raw_features(&source_bytes);
    print_feature_report("source", &source_features);
    eprintln!("Q6 source raw: {source_raw:?}");

    // Source sanity checks, all made-up content.
    assert_eq!(source_raw.pages, 2);
    assert!(source_raw.outlines);
    assert!(source_raw.acroform);
    assert_eq!(source_raw.acroform_fields, 2);
    assert!(source_raw.embedded_files);
    assert!(source_raw.mark_info);
    assert!(source_raw.struct_tree);
    assert!(source_raw.link_uri);
    assert!(source_raw.link_goto);
    assert!(source_raw.sig_field);
    assert!(source_raw.text_field);
    assert_eq!(source_raw.annots_page1, 4);
    assert!(source_features.tagged);
    assert!(source_features.has_form);
    assert!(source_features
        .bookmarks
        .iter()
        .any(|title| title.as_str() == support::Q6_BOOKMARK_TITLE));
    assert!(source_features
        .links
        .iter()
        .any(|link| link == &format!("uri:{}", support::Q6_LINK_URI)));
    assert!(source_features
        .links
        .iter()
        .any(|link| link.starts_with("dest:")));
    assert!(source_features
        .attachment_names
        .iter()
        .any(|name| name.as_str() == support::Q6_ATTACHMENT_NAME));
    assert!(source_features.attachment_body.as_slice() == support::Q6_ATTACHMENT_BODY.as_bytes());
    assert!(source_features
        .form_fields
        .iter()
        .any(|field| field.contains(support::Q6_FIELD_NAME)));

    // Import all pages into a fresh document.
    let output = temp.path().join("imported-features.pdf");
    let job = build_job(&[&source], vec![import_op(0, "1-2")], &output);
    let (pages, _, _) = support::run_build_in_process(&job).expect("Q6 import succeeds");
    assert_eq!(pages, 2);
    let out_bytes = read_file(&output);
    let out_features = support::inspect_features(pdf, &out_bytes).expect("Q6 output features");
    let out_raw = support::inspect_raw_features(&out_bytes);
    print_feature_report("after_import", &out_features);
    eprintln!("Q6 after_import raw: {out_raw:?}");
    let out_texts = support::pdfium_page_texts(pdf, &out_bytes).expect("Q6 output text");
    eprintln!("Q6 after_import texts={out_texts:?}");
    assert!(out_texts
        .iter()
        .any(|text| text.contains(support::Q6_PAGE_ONE_TOKEN)));
    assert!(out_texts
        .iter()
        .any(|text| text.contains(support::Q6_PAGE_TWO_TOKEN)));

    // Flatten both pages in the loaded copy, then import, so the table also
    // shows what flatten does to each feature.
    let flat_output = temp.path().join("flattened-features.pdf");
    let flat_job = build_job(
        &[&source],
        vec![
            support::BuildOp::Flatten { source: 0, page: 0 },
            support::BuildOp::Flatten { source: 0, page: 1 },
            import_op(0, "1-2"),
        ],
        &flat_output,
    );
    let (flat_pages, _, _) =
        support::run_build_in_process(&flat_job).expect("Q6 flatten import succeeds");
    assert_eq!(flat_pages, 2);
    let flat_bytes = read_file(&flat_output);
    let flat_features = support::inspect_features(pdf, &flat_bytes).expect("Q6 flat features");
    let flat_raw = support::inspect_raw_features(&flat_bytes);
    print_feature_report("after_flatten_import", &flat_features);
    eprintln!("Q6 after_flatten_import raw: {flat_raw:?}");

    eprintln!(
        "Q6 summary: source_bytes={} imported_bytes={} flattened_bytes={} elapsed_ms={}",
        source_bytes.len(),
        out_bytes.len(),
        flat_bytes.len(),
        started.elapsed().as_millis()
    );
    eprintln!(
        "Q6 note: the signature field is a made-up unsigned /FT /Sig field; PDFium signatures().len() is presence of signature dictionaries only and no real signature was checked."
    );

    // After a plain import: the external URI link survives, the internal GoTo
    // destination is broken, and bookmarks, form fields, attachments and
    // accessibility tags are lost. Widget and link annotation dictionaries
    // remain, including their raw /FT entry, but there is no AcroForm.
    assert!(out_features
        .links
        .iter()
        .any(|link| link == "uri:https://example.invalid/made-up-link"));
    assert!(out_features.links.iter().any(|link| link == "none"));
    assert!(out_raw.link_uri);
    assert!(!out_raw.link_goto);
    assert!(out_features.bookmarks.is_empty());
    assert!(!out_raw.outlines);
    assert!(out_features.form_fields.is_empty());
    assert!(!out_features.has_form);
    assert!(!out_raw.acroform);
    assert_eq!(out_raw.acroform_fields, 0);
    assert!(out_features.attachment_names.is_empty());
    assert!(!out_raw.embedded_files);
    assert!(!out_features.tagged);
    assert!(!out_raw.mark_info);
    assert!(!out_raw.struct_tree);
    assert_eq!(out_features.signatures, 0);
    assert_eq!(out_features.annotations.len(), 4);
    assert!(out_raw.text_field && out_raw.sig_field);

    // After flatten then import: every tested feature is gone, including the
    // URI link and the annotations themselves, while page text remains.
    let flat_texts =
        support::pdfium_page_texts(pdf, &flat_bytes).expect("Q6 flattened output text");
    assert!(flat_texts
        .iter()
        .any(|text| text.contains(support::Q6_PAGE_ONE_TOKEN)));
    assert!(flat_texts
        .iter()
        .any(|text| text.contains(support::Q6_PAGE_TWO_TOKEN)));
    assert!(flat_features.links.is_empty());
    assert!(flat_features.bookmarks.is_empty());
    assert!(flat_features.annotations.is_empty());
    assert!(flat_features.form_fields.is_empty());
    assert!(!flat_features.has_form);
    assert!(flat_features.attachment_names.is_empty());
    assert!(!flat_features.tagged);
    assert_eq!(flat_features.signatures, 0);
    assert!(!flat_raw.outlines);
    assert!(!flat_raw.acroform);
    assert_eq!(flat_raw.acroform_fields, 0);
    assert!(!flat_raw.embedded_files);
    assert!(!flat_raw.mark_info);
    assert!(!flat_raw.struct_tree);
    assert!(!flat_raw.link_uri);
    assert!(!flat_raw.link_goto);
    assert!(!flat_raw.sig_field);
    assert!(!flat_raw.text_field);
    assert_eq!(flat_raw.annots_page1, 0);
}

// ---------------------------------------------------------------------------
// 7. Size: one of 200 shared-resource pages, joining the same file twice
// ---------------------------------------------------------------------------

fn shared_token(prefix: &str, page: usize) -> String {
    format!("{prefix}{page:04}")
}

#[test]
fn pdf_proof_7_size_and_shared_content() {
    let _guard = support::serial();
    let started = Instant::now();
    let temp = temp_dir("pdf-proof-q7");
    let prefix = "SHARED";
    let source = temp.path().join("shared-200.pdf");
    let source_bytes = support::build_shared_image_font_document(200, prefix);
    write_file(&source, &source_bytes);
    let pdf = support::pdfium();
    let source_resources = support::inspect_resources(&source_bytes);
    eprintln!(
        "Q7 source: bytes={} pages={} reachable_images={} reachable_fonts={} all_images={} all_fonts={} reachable_image_stream_bytes={} reachable_objects={} all_objects={}",
        source_bytes.len(),
        source_resources.pages,
        source_resources.reachable_images,
        source_resources.reachable_fonts,
        source_resources.all_images,
        source_resources.all_fonts,
        source_resources.reachable_image_stream_bytes,
        source_resources.reachable_objects,
        source_resources.all_objects
    );
    assert_eq!(source_resources.pages, 200);
    assert_eq!(source_resources.reachable_images, 1);
    assert_eq!(source_resources.reachable_fonts, 1);

    // One page out of 200 that share one ~307 KB picture and one font.
    let one_out = temp.path().join("one-page.pdf");
    let one_job = build_job(&[&source], vec![import_op(0, "1")], &one_out);
    let (one_pages, _, _) = support::run_build_in_process(&one_job).expect("Q7 one-page build");
    assert_eq!(one_pages, 1);
    let one_bytes = read_file(&one_out);
    let one_resources = support::inspect_resources(&one_bytes);
    let one_text = support::pdfium_page_text_at(pdf, &one_bytes, 0).expect("Q7 one-page text");
    eprintln!(
        "Q7 one page: bytes={} ratio_to_source={:.4} text={:?} pages={} reachable_images={} reachable_fonts={} all_images={} all_fonts={} reachable_image_stream_bytes={} reachable_objects={} all_objects={}",
        one_bytes.len(),
        one_bytes.len() as f64 / source_bytes.len() as f64,
        one_text,
        one_resources.pages,
        one_resources.reachable_images,
        one_resources.reachable_fonts,
        one_resources.all_images,
        one_resources.all_fonts,
        one_resources.reachable_image_stream_bytes,
        one_resources.reachable_objects,
        one_resources.all_objects
    );
    assert_eq!(normalize(&one_text), shared_token(prefix, 1));
    // Keeping 1 of 200 pages still carries the whole shared 320x320 picture:
    // the result is over 300 KB and about 86% of the source size.
    assert_eq!(one_resources.pages, 1);
    assert_eq!(one_resources.reachable_images, 1);
    assert_eq!(one_resources.reachable_fonts, 1);
    assert_eq!(one_resources.all_images, 1);
    assert_eq!(one_resources.all_fonts, 1);
    assert!(
        one_bytes.len() >= 300_000,
        "one page bytes={}",
        one_bytes.len()
    );
    assert!(one_bytes.len() < source_bytes.len());
    assert!(
        one_bytes.len() as f64 / source_bytes.len() as f64 >= 0.8,
        "one page is unexpectedly small: {} / {}",
        one_bytes.len(),
        source_bytes.len()
    );

    let variants: [(&str, Vec<String>, Vec<support::BuildOp>); 3] = [
        (
            "same_loaded_source_twice",
            vec![path_str(&source)],
            vec![import_op(0, "1-200"), import_op(0, "1-200")],
        ),
        (
            "two_source_entries_same_path",
            vec![path_str(&source), path_str(&source)],
            vec![import_op(0, "1-200"), import_op(1, "1-200")],
        ),
        (
            "alternating_runs",
            vec![path_str(&source)],
            vec![
                import_op(0, "1-100"),
                import_op(0, "101-200"),
                import_op(0, "1-100"),
                import_op(0, "101-200"),
            ],
        ),
    ];

    for (label, sources, ops) in variants {
        let output = temp.path().join(format!("{label}.pdf"));
        let job = support::BuildJob {
            sources,
            ops,
            output: path_str(&output),
        };
        let (pages, _, _) = support::run_build_in_process(&job).expect("Q7 join build");
        assert_eq!(pages, 400, "{label}: pages");
        let bytes = read_file(&output);
        let resources = support::inspect_resources(&bytes);
        let samples = support::pdfium_text_samples(pdf, &bytes, &[0, 199, 200, 399])
            .expect("Q7 join text samples");
        eprintln!(
            "Q7 join {label}: bytes={} ratio_to_source={:.4} pages={} reachable_images={} reachable_fonts={} all_images={} all_fonts={} reachable_image_stream_bytes={} reachable_objects={} all_objects={} samples={:?}",
            bytes.len(),
            bytes.len() as f64 / source_bytes.len() as f64,
            pages,
            resources.reachable_images,
            resources.reachable_fonts,
            resources.all_images,
            resources.all_fonts,
            resources.reachable_image_stream_bytes,
            resources.reachable_objects,
            resources.all_objects,
            samples
        );
        assert_eq!(
            samples,
            vec![
                shared_token(prefix, 1),
                shared_token(prefix, 200),
                shared_token(prefix, 1),
                shared_token(prefix, 200),
            ],
            "{label}: joined page order"
        );
        // Each import run copies its own copy of the shared picture and font:
        // joining the same 200-page file twice stores 2 pictures and 2 fonts
        // (about twice the source size); four alternating import runs store 4
        // copies despite producing the same 400 pages.
        let expected_copies = match label {
            "same_loaded_source_twice" | "two_source_entries_same_path" => 2,
            "alternating_runs" => 4,
            other => panic!("unexpected Q7 variant {other}"),
        };
        assert_eq!(resources.pages, 400, "{label}: pages");
        assert_eq!(
            resources.reachable_images, expected_copies,
            "{label}: images"
        );
        assert_eq!(resources.all_images, expected_copies, "{label}: all images");
        assert_eq!(resources.reachable_fonts, expected_copies, "{label}: fonts");
        assert_eq!(resources.all_fonts, expected_copies, "{label}: all fonts");
        let min_ratio = match expected_copies {
            2 => 2.0,
            4 => 3.7,
            other => panic!("unexpected copy count {other}"),
        };
        assert!(
            bytes.len() as f64 / source_bytes.len() as f64 > min_ratio,
            "{label}: shared content was not duplicated ({} / {})",
            bytes.len(),
            source_bytes.len()
        );
        assert!(
            resources.reachable_image_stream_bytes >= expected_copies as u64 * 300_000,
            "{label}: image stream bytes {}",
            resources.reachable_image_stream_bytes
        );
    }
    eprintln!("Q7 elapsed_ms={}", started.elapsed().as_millis());
}

// ---------------------------------------------------------------------------
// 8. Large files: 2,000 pages (ignored so the small run stays fast)
// ---------------------------------------------------------------------------

fn reversed_pages(count: usize) -> String {
    (1..=count)
        .rev()
        .map(|page| page.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

fn large_token(prefix: &str, page: usize) -> String {
    format!("{prefix}{page:05}")
}

fn run_large_suite(
    label: &str,
    prefix_a: &str,
    prefix_b: &str,
    builder: fn(usize, &str) -> Vec<u8>,
) {
    let temp = temp_dir(&format!("pdf-proof-q8-{label}"));
    let source_a = temp.path().join("large-a.pdf");
    let source_b = temp.path().join("large-b.pdf");
    let fixture_started = Instant::now();
    write_file(&source_a, &builder(2000, prefix_a));
    write_file(&source_b, &builder(2000, prefix_b));
    eprintln!(
        "Q8 {label} fixtures: a_bytes={} b_bytes={} build_ms={}",
        fs::metadata(&source_a).expect("a metadata").len(),
        fs::metadata(&source_b).expect("b metadata").len(),
        fixture_started.elapsed().as_millis()
    );

    // Reorder all 2,000 pages in one import call: 2000, 1999, ..., 1.
    let reorder_out = temp.path().join("reorder.pdf");
    let reorder_job = build_job(
        &[&source_a],
        vec![import_op(0, &reversed_pages(2000))],
        &reorder_out,
    );
    let wall = Instant::now();
    let reorder = support::expect_build_ok(&reorder_job, Duration::from_secs(300));
    let reorder_wall = wall.elapsed().as_millis();
    eprintln!(
        "Q8 {label} reorder_all_reversed: wall_ms={reorder_wall} helper_elapsed_ms={} peak_rss_bytes={:?} output_bytes={:?} pages={} first_text={:?} last_text={:?}",
        reorder.elapsed_ms, reorder.peak_rss_bytes, reorder.output_bytes, reorder.pages, reorder.first_text, reorder.last_text
    );
    assert_eq!(reorder.pages, 2000);
    assert_eq!(
        reorder.first_text.as_deref(),
        Some(large_token(prefix_a, 2000).as_str())
    );
    assert_eq!(
        reorder.last_text.as_deref(),
        Some(large_token(prefix_a, 1).as_str())
    );
    let reorder_bytes = read_file(&reorder_out);
    let reorder_samples =
        support::pdfium_text_samples(support::pdfium(), &reorder_bytes, &[0, 999, 1000, 1999])
            .expect("reorder samples");
    assert_eq!(
        reorder_samples,
        vec![
            large_token(prefix_a, 2000),
            large_token(prefix_a, 1001),
            large_token(prefix_a, 1000),
            large_token(prefix_a, 1),
        ]
    );

    // Remove the middle 10 pages (pages 1000-1009): keep 1-999 and 1010-2000.
    let remove_out = temp.path().join("removed.pdf");
    let remove_job = build_job(
        &[&source_a],
        vec![import_op(0, "1-999,1010-2000")],
        &remove_out,
    );
    let wall = Instant::now();
    let removed = support::expect_build_ok(&remove_job, Duration::from_secs(300));
    let remove_wall = wall.elapsed().as_millis();
    eprintln!(
        "Q8 {label} remove_middle_10: wall_ms={remove_wall} helper_elapsed_ms={} peak_rss_bytes={:?} output_bytes={:?} pages={} first_text={:?} last_text={:?}",
        removed.elapsed_ms, removed.peak_rss_bytes, removed.output_bytes, removed.pages, removed.first_text, removed.last_text
    );
    assert_eq!(removed.pages, 1990);
    assert_eq!(
        removed.first_text.as_deref(),
        Some(large_token(prefix_a, 1).as_str())
    );
    assert_eq!(
        removed.last_text.as_deref(),
        Some(large_token(prefix_a, 2000).as_str())
    );
    let remove_bytes = read_file(&remove_out);
    let remove_samples =
        support::pdfium_text_samples(support::pdfium(), &remove_bytes, &[0, 998, 999, 1989])
            .expect("remove samples");
    assert_eq!(
        remove_samples,
        vec![
            large_token(prefix_a, 1),
            large_token(prefix_a, 999),
            large_token(prefix_a, 1010),
            large_token(prefix_a, 2000),
        ]
    );

    // Join two different 2,000-page files: 4,000 pages total.
    let join_out = temp.path().join("joined.pdf");
    let join_job = build_job(
        &[&source_a, &source_b],
        vec![import_op(0, "1-2000"), import_op(1, "1-2000")],
        &join_out,
    );
    let wall = Instant::now();
    let joined = support::expect_build_ok(&join_job, Duration::from_secs(300));
    let join_wall = wall.elapsed().as_millis();
    eprintln!(
        "Q8 {label} join_two_2000: wall_ms={join_wall} helper_elapsed_ms={} peak_rss_bytes={:?} output_bytes={:?} pages={} first_text={:?} last_text={:?}",
        joined.elapsed_ms, joined.peak_rss_bytes, joined.output_bytes, joined.pages, joined.first_text, joined.last_text
    );
    assert_eq!(joined.pages, 4000);
    assert_eq!(
        joined.first_text.as_deref(),
        Some(large_token(prefix_a, 1).as_str())
    );
    assert_eq!(
        joined.last_text.as_deref(),
        Some(large_token(prefix_b, 2000).as_str())
    );
    let join_bytes = read_file(&join_out);
    let join_samples =
        support::pdfium_text_samples(support::pdfium(), &join_bytes, &[0, 1999, 2000, 3999])
            .expect("join samples");
    assert_eq!(
        join_samples,
        vec![
            large_token(prefix_a, 1),
            large_token(prefix_a, 2000),
            large_token(prefix_b, 1),
            large_token(prefix_b, 2000),
        ]
    );
}

#[test]
#[ignore]
fn pdf_proof_8_large_text_2000_pages() {
    let _guard = support::serial();
    let started = Instant::now();
    run_large_suite("text", "TEXTA", "TEXTB", support::build_large_text_document);
    eprintln!("Q8 text total_ms={}", started.elapsed().as_millis());
}

#[test]
#[ignore]
fn pdf_proof_8_large_picture_2000_pages() {
    let _guard = support::serial();
    let started = Instant::now();
    run_large_suite(
        "picture",
        "PICA",
        "PICB",
        support::build_large_picture_document,
    );
    eprintln!("Q8 picture total_ms={}", started.elapsed().as_millis());
}

// ---------------------------------------------------------------------------
// 9. Bad files: plain error, no hang, no half-written result
// ---------------------------------------------------------------------------

#[test]
fn pdf_proof_9_bad_files() {
    let _guard = support::serial();
    let temp = temp_dir("pdf-proof-q9");
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("password_locked", support::build_locked_pdf()),
        ("damaged_xref", support::build_damaged_xref_pdf()),
        ("zero_pages", support::build_zero_page_pdf()),
        (
            "self_referential_page_tree",
            support::build_self_referential_pdf(),
        ),
    ];

    for (name, bytes) in cases {
        let dir = temp.path().join(name);
        fs::create_dir_all(&dir).expect("bad case dir");
        let source = dir.join("source.pdf");
        let output = dir.join("output.pdf");
        write_file(&source, &bytes);
        let job = support::BadJob {
            source: path_str(&source),
            output: path_str(&output),
        };
        let started = Instant::now();
        let run = support::run_bad_child(&job, Duration::from_secs(30));
        let wall_ms = started.elapsed().as_millis();
        eprintln!(
            "Q9 {name}: wall_ms={wall_ms} timed_out={} exit_ok={} raw_result={} log={:?}",
            run.timed_out, run.exit_ok, run.raw_result, run.log
        );
        assert!(!run.timed_out, "bad file {name} hung the helper");
        assert!(
            run.exit_ok,
            "bad file {name} crashed the helper (timed_out={}, result={:?}). Log:\n{}",
            run.timed_out, run.raw_result, run.log
        );
        let result = run
            .result
            .unwrap_or_else(|| panic!("bad file {name} produced no result. Log:\n{}", run.log));
        assert!(
            !run.log.contains(support::LOCKED_PASSWORD)
                && !run.log.contains(support::LOCKED_OWNER_PASSWORD),
            "password leaked into helper log for {name}"
        );
        assert!(
            !run.raw_result.contains(support::LOCKED_PASSWORD)
                && !run.raw_result.contains(support::LOCKED_OWNER_PASSWORD),
            "password leaked into helper result for {name}"
        );
        assert_eq!(
            fs::read(&source).expect("source readable"),
            bytes,
            "source changed for {name}"
        );

        match result.outcome.as_str() {
            "error" => {
                assert!(
                    !output.exists(),
                    "bad file {name} error left a half-written output file"
                );
                assert!(
                    entry_names(&dir).iter().all(|entry| entry == "source.pdf"),
                    "bad file {name} left extra files: {:?}",
                    entry_names(&dir)
                );
                assert!(!result.output_written);
                eprintln!(
                    "Q9 {name} error: error={:?} pdfium_load={:?} pdfium_pages={:?} lopdf_strict={:?} lenient={:?} force={:?} xref_recovered={:?} lopdf_pages={:?} strict_error={:?} lenient_error={:?}",
                    result.error, result.pdfium_load, result.pdfium_pages,
                    result.lopdf_strict, result.lopdf_lenient, result.lopdf_force,
                    result.lopdf_xref_recovered, result.lopdf_pages,
                    result.lopdf_strict_error, result.lopdf_lenient_error
                );
            }
            "ok" => {
                assert!(
                    output.exists(),
                    "bad file {name} reported ok with no output"
                );
                assert!(result.output_written);
                let out_bytes = read_file(&output);
                let (out_pages, out_error) =
                    support::pdfium_load_outcome(support::pdfium(), &out_bytes);
                eprintln!(
                    "Q9 {name} accepted: pages={} output_bytes={} output_pdfium={:?}/{:?} pdfium_load={:?} pdfium_pages={:?} lopdf_strict={:?} lenient={:?} force={:?} xref_recovered={:?} lopdf_pages={:?} strict_error={:?} lenient_error={:?}",
                    result.pages, out_bytes.len(), out_pages, out_error,
                    result.pdfium_load, result.pdfium_pages,
                    result.lopdf_strict, result.lopdf_lenient, result.lopdf_force,
                    result.lopdf_xref_recovered, result.lopdf_pages,
                    result.lopdf_strict_error, result.lopdf_lenient_error
                );
                assert_eq!(
                    out_pages,
                    Some(result.pages),
                    "{name}: output pages match report"
                );
            }
            other => panic!("bad file {name}: unexpected outcome {other}"),
        }

        // Record the measured behaviour for each bad input.
        match name {
            "password_locked" => {
                assert_eq!(result.outcome, "error");
                let error = result.error.as_deref().unwrap_or("");
                assert!(error.contains("password"), "password error was {error:?}");
                assert_eq!(result.pdfium_load.as_deref(), Some("password"));
                assert_eq!(result.pdfium_pages, None);
                assert_eq!(result.lopdf_strict, Some(true));
                assert_eq!(result.lopdf_lenient, Some(true));
                assert_eq!(result.lopdf_pages, Some(0));
            }
            "damaged_xref" => {
                // PDFium repairs the damaged xref and returns a valid 2-page
                // output; lopdf strict refuses to load it, lenient recovers.
                assert_eq!(result.outcome, "ok");
                assert_eq!(result.pages, 2);
                assert_eq!(result.pdfium_load.as_deref(), Some("ok"));
                assert_eq!(result.pdfium_pages, Some(2));
                assert_eq!(result.lopdf_strict, Some(false));
                assert_eq!(result.lopdf_lenient, Some(true));
                assert_eq!(result.lopdf_xref_recovered, Some(true));
                assert_eq!(result.lopdf_pages, Some(2));
                let strict_error = result.lopdf_strict_error.as_deref().unwrap_or("");
                assert!(
                    strict_error.contains("couldn't parse"),
                    "strict error was {strict_error:?}"
                );
            }
            "zero_pages" => {
                assert_eq!(result.outcome, "error");
                assert_eq!(result.error.as_deref(), Some("zero pages"));
                assert_eq!(result.pdfium_load.as_deref(), Some("ok"));
                assert_eq!(result.pdfium_pages, Some(0));
                assert_eq!(result.lopdf_pages, Some(0));
            }
            "self_referential_page_tree" => {
                assert_eq!(result.outcome, "error");
                let error = result.error.as_deref().unwrap_or("");
                assert!(error.starts_with("import:"), "import error was {error:?}");
                assert_eq!(result.pdfium_load.as_deref(), Some("ok"));
                assert_eq!(result.pdfium_pages, Some(1));
                assert_eq!(result.lopdf_pages, Some(0));
            }
            other => panic!("unexpected bad case {other}"),
        }
    }
}

// ---------------------------------------------------------------------------
// PDFium and lopdf compared on the same files
// ---------------------------------------------------------------------------

fn raw_page_rotation(doc: &Document, page_id: ObjectId) -> Option<i64> {
    let mut current = Some(page_id);
    let mut seen = std::collections::BTreeSet::new();
    while let Some(id) = current {
        if !seen.insert(id) {
            break;
        }
        let Ok(dict) = doc.get_dictionary(id) else {
            break;
        };
        if let Ok(value) = dict.get(b"Rotate") {
            if let Ok(degrees) = value.as_i64() {
                return Some(degrees);
            }
        }
        current = match dict.get(b"Parent") {
            Ok(Object::Reference(parent)) => Some(*parent),
            _ => None,
        };
    }
    None
}

fn raw_box(doc: &Document, page_id: ObjectId, key: &[u8]) -> Vec<f64> {
    let mut current = Some(page_id);
    let mut seen = std::collections::BTreeSet::new();
    while let Some(id) = current {
        if !seen.insert(id) {
            break;
        }
        let Ok(dict) = doc.get_dictionary(id) else {
            break;
        };
        if let Ok(Object::Array(items)) = dict.get(key) {
            return items
                .iter()
                .filter_map(|item| item.as_float_f64().ok())
                .collect();
        }
        current = match dict.get(b"Parent") {
            Ok(Object::Reference(parent)) => Some(*parent),
            _ => None,
        };
    }
    Vec::new()
}

#[test]
fn pdf_proof_overlap_pdfium_vs_lopdf() {
    let _guard = support::serial();
    let pdf = support::pdfium();

    // Page counts and text on the same small text file.
    let text_bytes = support::build_text_document(&["OVERLAP-ONE", "OVERLAP-TWO"]);
    let pdfium_texts = support::pdfium_page_texts(pdf, &text_bytes).expect("PDFium text");
    let lopdf_doc =
        Document::load_mem_with_options(&text_bytes, lenient_options()).expect("lopdf text loads");
    let lopdf_pages = lopdf_doc.get_pages();
    let lopdf_text = lopdf_doc.extract_text(&[1, 2]).expect("lopdf extract_text");
    eprintln!(
        "Overlap text: pdfium_pages={} lopdf_pages={} pdfium_texts={:?} lopdf_text={:?}",
        pdfium_texts.len(),
        lopdf_pages.len(),
        pdfium_texts,
        lopdf_text
    );
    assert_eq!(pdfium_texts.len(), lopdf_pages.len());
    assert_eq!(
        pdfium_texts,
        vec!["OVERLAP-ONE".to_string(), "OVERLAP-TWO".to_string()]
    );
    assert!(normalize(&lopdf_text).contains("OVERLAP-ONE"));
    assert!(normalize(&lopdf_text).contains("OVERLAP-TWO"));

    // Rotation and crop on the Q4 fixture: raw dictionaries vs effective PDFium values.
    let q4_bytes = support::build_rotation_crop_fixture();
    let q4_lopdf =
        Document::load_mem_with_options(&q4_bytes, lenient_options()).expect("Q4 lopdf loads");
    let q4_pdfium = pdf
        .load_pdf_from_byte_slice(&q4_bytes, None)
        .expect("Q4 pdfium loads");
    assert_eq!(q4_pdfium.pages().len() as usize, q4_lopdf.get_pages().len());
    let expected_rotations = [
        PdfPageRenderRotation::Degrees90,
        PdfPageRenderRotation::Degrees180,
        PdfPageRenderRotation::None,
        PdfPageRenderRotation::Degrees270,
        PdfPageRenderRotation::None,
    ];
    for (index, page_id) in q4_lopdf.get_pages().values().copied().enumerate() {
        let pdfium_page = q4_pdfium.pages().get(index as i32).expect("Q4 page");
        let direct_rotate = q4_lopdf
            .get_dictionary(page_id)
            .ok()
            .and_then(|dict| dict.get(b"Rotate").ok())
            .and_then(|value| value.as_i64().ok());
        let inherited_rotate = raw_page_rotation(&q4_lopdf, page_id);
        let media = raw_box(&q4_lopdf, page_id, b"MediaBox");
        let crop = raw_box(&q4_lopdf, page_id, b"CropBox");
        let pdfium_rotation = pdfium_page.rotation().expect("rotation");
        let width = pdfium_page.width().value;
        let height = pdfium_page.height().value;
        eprintln!(
            "Overlap Q4 page {}: lopdf direct_rotate={:?} inherited_rotate={:?} media={:?} crop={:?} | pdfium rotation={:?} size={:.1}x{:.1}",
            index + 1,
            direct_rotate,
            inherited_rotate,
            media,
            crop,
            pdfium_rotation,
            width,
            height
        );
        assert_eq!(pdfium_rotation, expected_rotations[index]);
    }
    let page2_id = q4_lopdf.get_pages()[&2];
    assert!(
        q4_lopdf
            .get_dictionary(page2_id)
            .expect("page 2")
            .get(b"Rotate")
            .is_err(),
        "page 2 rotation is inherited, not stored on the page"
    );
    assert_eq!(raw_page_rotation(&q4_lopdf, page2_id), Some(180));
    let page3_id = q4_lopdf.get_pages()[&3];
    assert_eq!(
        raw_box(&q4_lopdf, page3_id, b"CropBox"),
        vec![50.0, 40.0, 250.0, 160.0]
    );
    let page3_pdfium = q4_pdfium.pages().get(2).expect("page 3");
    assert!((page3_pdfium.width().value - 200.0).abs() <= 0.6);
    assert!((page3_pdfium.height().value - 120.0).abs() <= 0.6);

    // Bad-file handling on the same four fixtures.
    let bad_cases: Vec<(&str, Vec<u8>)> = vec![
        ("password_locked", support::build_locked_pdf()),
        ("damaged_xref", support::build_damaged_xref_pdf()),
        ("zero_pages", support::build_zero_page_pdf()),
        (
            "self_referential_page_tree",
            support::build_self_referential_pdf(),
        ),
    ];
    for (name, bytes) in bad_cases {
        let (pdfium_pages, pdfium_error) = support::pdfium_load_outcome(pdf, &bytes);
        let mut strict_options = lenient_options();
        strict_options.strict = true;
        let strict = Document::load_mem_with_options(&bytes, strict_options);
        let lenient = Document::load_mem_with_options(&bytes, lenient_options());
        let mut force_options = lenient_options();
        force_options.force_reconstruct = true;
        let force = Document::load_mem_with_options(&bytes, force_options);
        let (strict_pages, strict_error) = match strict {
            Ok(doc) => (Some(doc.get_pages().len()), None),
            Err(error) => (None, Some(error.to_string())),
        };
        let (lenient_pages, lenient_recovered, lenient_error) = match lenient {
            Ok(doc) => (
                Some(doc.get_pages().len()),
                Some(doc.xref_recovery.is_some()),
                None,
            ),
            Err(error) => (None, None, Some(error.to_string())),
        };
        let (force_pages, force_recovered, force_error) = match force {
            Ok(doc) => (
                Some(doc.get_pages().len()),
                Some(doc.xref_recovery.is_some()),
                None,
            ),
            Err(error) => (None, None, Some(error.to_string())),
        };
        eprintln!(
            "Overlap bad {name}: pdfium={:?}/{:?} | lopdf strict={:?}/{:?} lenient={:?}/recovered={:?}/{:?} force={:?}/recovered={:?}/{:?}",
            pdfium_pages,
            pdfium_error,
            strict_pages,
            strict_error,
            lenient_pages,
            lenient_recovered,
            lenient_error,
            force_pages,
            force_recovered,
            force_error
        );
        match name {
            "password_locked" => {
                assert_eq!(pdfium_pages, None);
                assert_eq!(pdfium_error.as_deref(), Some("password"));
                // lopdf loads the file structure without a password but sees 0 pages.
                assert_eq!(strict_pages, Some(0));
                assert_eq!(lenient_pages, Some(0));
                assert_eq!(force_pages, Some(0));
            }
            "damaged_xref" => {
                assert_eq!(pdfium_pages, Some(2));
                assert_eq!(pdfium_error, None);
                assert_eq!(strict_pages, None);
                assert!(strict_error
                    .as_deref()
                    .unwrap_or("")
                    .contains("couldn't parse"));
                assert_eq!(lenient_pages, Some(2));
                assert_eq!(lenient_recovered, Some(true));
                assert_eq!(force_pages, Some(2));
            }
            "zero_pages" => {
                assert_eq!(pdfium_pages, Some(0));
                assert_eq!(pdfium_error, None);
                assert_eq!(strict_pages, Some(0));
                assert_eq!(lenient_pages, Some(0));
                assert_eq!(lenient_recovered, Some(false));
            }
            "self_referential_page_tree" => {
                // PDFium reports 1 page from the self-referential tree; lopdf
                // walks the tree defensively and reports 0 pages.
                assert_eq!(pdfium_pages, Some(1));
                assert_eq!(pdfium_error, None);
                assert_eq!(strict_pages, Some(0));
                assert_eq!(lenient_pages, Some(0));
                assert_eq!(lenient_recovered, Some(false));
            }
            other => panic!("unexpected bad fixture {other}"),
        }
    }

    // Feature inspection on the Q6 fixture.
    let feature_bytes = support::build_feature_fixture();
    let pdfium_features =
        support::inspect_features(pdf, &feature_bytes).expect("Q6 pdfium features");
    let lopdf_raw = support::inspect_raw_features(&feature_bytes);
    eprintln!(
        "Overlap features: pdfium links={:?} bookmarks={:?} attachments={:?} tagged={} has_form={} signatures_len={} | lopdf raw={:?}",
        pdfium_features.links,
        pdfium_features.bookmarks,
        pdfium_features.attachment_names,
        pdfium_features.tagged,
        pdfium_features.has_form,
        pdfium_features.signatures,
        lopdf_raw
    );
    assert!(pdfium_features.tagged && lopdf_raw.mark_info && lopdf_raw.struct_tree);
    assert_eq!(pdfium_features.pages, lopdf_raw.pages);
    assert_eq!(
        pdfium_features.links,
        vec![
            format!("uri:{}", support::Q6_LINK_URI),
            "dest:1".to_string(),
        ]
    );
    assert_eq!(
        pdfium_features.bookmarks,
        vec![support::Q6_BOOKMARK_TITLE.to_string()]
    );
    assert_eq!(
        pdfium_features.attachment_names,
        vec![support::Q6_ATTACHMENT_NAME.to_string()]
    );
    assert!(pdfium_features.has_form);
    assert_eq!(pdfium_features.form_fields.len(), 2);
    // Presence detection only: this counts the unsigned made-up /FT /Sig
    // field; no real signature was checked.
    assert_eq!(pdfium_features.signatures, 1);
    assert!(lopdf_raw.outlines && lopdf_raw.acroform && lopdf_raw.embedded_files);
    assert!(
        lopdf_raw.link_uri && lopdf_raw.link_goto && lopdf_raw.sig_field && lopdf_raw.text_field
    );
    assert_eq!(lopdf_raw.acroform_fields, 2);
    assert_eq!(lopdf_raw.annots_page1, 4);
}

// ---------------------------------------------------------------------------
// Child entry point (spawned by the parent tests above)
// ---------------------------------------------------------------------------

#[test]
#[ignore]
fn pdf_proof_child_entry() {
    support::run_child_entry();
}
