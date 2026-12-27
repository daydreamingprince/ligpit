//! Page-removal tests for q103. Every PDF is built in memory with invented words.

mod common;

use common::pdf_clean_fixtures::{
    add_helvetica, build_resource_fixture, compressed_stream, escape_text, page_object, save,
    stream_text,
};
use common::pdf_clean_fixtures_more::*;
use common::pdf_clean_fixtures_ui::*;
use common::pdf_clean_support::{
    assert_kept_pages_render_same, marker_places, marker_places_many, naive_remove_pages,
    pdfium_page_texts, render_page_rgba, render_page_rgba_width,
};
use common::{temp_dir, write_file};
use ligpit_lib::pdf::clean::{clean_pdf, clean_pdf_detailed, clean_pdf_file, CleanRefusalCode};
use lopdf::{dictionary, Document, LoadOptions, Object, Stream};
use std::time::Instant;

fn strict_doc(bytes: &[u8]) -> Document {
    Document::load_mem_with_options(
        bytes,
        LoadOptions {
            strict: true,
            ..LoadOptions::default()
        },
    )
    .expect("strict load of finished PDF")
}

fn assert_markers_absent(bytes: &[u8], markers: &[&str], context: &str) {
    let places = marker_places_many(bytes, markers);
    for (marker, found) in markers.iter().zip(places) {
        assert!(
            found.is_empty(),
            "{context}: removed marker {marker} appears in {found:?}"
        );
    }
}

fn assert_markers_present(bytes: &[u8], markers: &[&str], context: &str) {
    let places = marker_places_many(bytes, markers);
    for (marker, found) in markers.iter().zip(places) {
        assert!(
            !found.is_empty(),
            "{context}: kept marker {marker} is missing"
        );
    }
}

fn assert_naive_leaves(source: &[u8], keep: &[usize], markers: &[&str], context: &str) {
    let naive = naive_remove_pages(source, keep);
    let places = marker_places_many(&naive, markers);
    for (marker, found) in markers.iter().zip(places) {
        assert!(
            !found.is_empty(),
            "{context}: naive page-list edit was expected to leave {marker}"
        );
    }
}

fn resolved<'a>(doc: &'a Document, object: &'a Object) -> &'a Object {
    match object {
        Object::Reference(id) => doc.get_object(*id).expect("object reference resolves"),
        other => other,
    }
}

fn dict<'a>(doc: &'a Document, object: &'a Object) -> &'a lopdf::Dictionary {
    resolved(doc, object).as_dict().expect("dictionary")
}

fn keys(dictionary: &lopdf::Dictionary) -> Vec<String> {
    let mut out: Vec<String> = dictionary
        .iter()
        .map(|(key, _)| String::from_utf8_lossy(key).into_owned())
        .collect();
    out.sort();
    out
}

#[test]
fn clean_item1_removes_every_unused_nested_resource() {
    let fixture = build_resource_fixture();
    assert_naive_leaves(
        &fixture.source,
        &fixture.keep,
        &fixture.removed_markers,
        "item1 naive",
    );
    let output = clean_pdf(&fixture.source, &fixture.keep).expect("resource fixture cleans");
    assert_markers_absent(&output, &fixture.removed_markers, "item1 clean");
    assert_markers_present(&output, &fixture.kept_markers, "item1 clean");
    assert_kept_pages_render_same(&fixture.source, &fixture.keep, &output, "item1");
    let doc = strict_doc(&output);
    assert_eq!(doc.get_pages().len(), 1);
}

#[test]
fn clean_item2_drops_actions_destinations_popups_and_shared_field_tree() {
    let fixture = build_interactive_fixture();
    assert_naive_leaves(
        &fixture.source,
        &fixture.keep,
        &fixture.removed_markers,
        "item2 naive",
    );
    let output = clean_pdf(&fixture.source, &fixture.keep).expect("interactive fixture cleans");
    assert_markers_absent(&output, &fixture.removed_markers, "item2 clean");
    assert_markers_present(&output, &fixture.kept_markers, "item2 clean");
    assert_kept_pages_render_same(&fixture.source, &fixture.keep, &output, "item2");
    let doc = strict_doc(&output);
    let pages = doc.get_pages();
    assert_eq!(pages.len(), 1);
    let page = doc.get_dictionary(*pages.values().next().unwrap()).unwrap();
    let annots = page
        .get(b"Annots")
        .expect("kept annotations stay")
        .as_array()
        .expect("annotations array");
    assert_eq!(annots.len(), 2, "square and widget stay, link and popup go");
    for annot in annots {
        let annotation = dict(&doc, annot);
        let allowed = ["AP", "AS", "C", "F", "Rect", "Subtype", "Type"];
        for key in keys(annotation) {
            assert!(
                allowed.contains(&key.as_str()),
                "unexpected annotation key {key}"
            );
        }
    }
}

#[test]
fn clean_item3_refuses_xfa_and_drops_shared_parent_fields() {
    let xfa = build_xfa_fixture();
    let refusal = clean_pdf(&xfa, &[0]).expect_err("XFA is refused");
    assert_eq!(refusal.code, CleanRefusalCode::UnsupportedStructure);

    let fixture = build_interactive_fixture();
    let output = clean_pdf(&fixture.source, &fixture.keep).expect("shared parent form cleans");
    for marker in [
        "PARENT-SHARED-FIELD-MARK",
        "WIDGET-KEPT-REMOVED-MARK",
        "WIDGET-REMOVED-MARK",
    ] {
        assert_markers_absent(&output, &[marker], "item3 shared parent");
    }
    let doc = strict_doc(&output);
    assert!(doc.catalog().unwrap().get(b"AcroForm").is_err());
}

#[test]
fn clean_item4_keeps_shared_clipped_form_and_image_whole() {
    let fixture = build_shared_hidden_fixture();
    let output = clean_pdf(&fixture.source, &fixture.keep).expect("shared hidden fixture cleans");
    assert_markers_absent(&output, &fixture.removed_markers, "item4 clean");
    assert_markers_present(&output, &fixture.kept_markers, "item4 clean");
    assert!(
        marker_places(&output, "SHARED-HIDDEN-IMAGE-MARK").contains(&"decompressed-stream"),
        "the removed-only half of the shared form stays in its shared image stream"
    );
    assert_kept_pages_render_same(&fixture.source, &fixture.keep, &output, "item4");
}

#[test]
fn clean_item5_removes_unique_fonts_and_keeps_shared_embedded_fonts() {
    let fixture = build_unique_font_fixture();
    assert_naive_leaves(
        &fixture.source,
        &fixture.keep,
        &fixture.removed_markers,
        "item5 naive",
    );
    let output = clean_pdf(&fixture.source, &fixture.keep).expect("unique fonts clean");
    assert_markers_absent(&output, &fixture.removed_markers, "item5 clean");
    assert_markers_present(&output, &fixture.kept_markers, "item5 clean");
    assert_kept_pages_render_same(&fixture.source, &fixture.keep, &output, "item5");

    for type3 in [false, true] {
        let shared = build_shared_embedded_font_fixture(type3);
        if type3 {
            let refusal =
                clean_pdf_detailed(&shared, &[0]).expect_err("shared Type 3 source is refused");
            assert_eq!(refusal.code, CleanRefusalCode::SharedEmbeddedFont);
        } else {
            let cleaned = clean_pdf_detailed(&shared, &[0])
                .expect("a whole shared embedded TrueType font stays");
            assert!(cleaned.kept_shared_font);
            assert_markers_absent(&cleaned.bytes, &["SHARED-PAGE-1"], "shared font");
            assert_markers_present(&cleaned.bytes, &["SHARED-PAGE-0"], "shared font");
            assert_kept_pages_render_same(&shared, &[0], &cleaned.bytes, "shared font");
        }
    }
}

#[test]
fn clean_item6_drops_catalog_and_page_extras() {
    let fixture = build_extras_fixture();
    assert_naive_leaves(
        &fixture.source,
        &fixture.keep,
        &fixture.removed_markers,
        "item6 naive",
    );
    let output = clean_pdf(&fixture.source, &fixture.keep).expect("extras fixture cleans");
    assert_markers_absent(&output, &fixture.removed_markers, "item6 clean");
    assert_markers_present(&output, &fixture.kept_markers, "item6 clean");
    assert_kept_pages_render_same(&fixture.source, &fixture.keep, &output, "item6");

    let doc = strict_doc(&output);
    let catalog = doc.catalog().unwrap();
    assert_eq!(keys(catalog), vec!["Pages", "Type"]);
    assert_eq!(keys(&doc.trailer), vec!["Root", "Size"]);
    let pages = doc.get_pages();
    assert_eq!(pages.len(), 1);
    let page = doc.get_dictionary(*pages.values().next().unwrap()).unwrap();
    for key in [
        "Metadata",
        "Thumb",
        "PieceInfo",
        "AA",
        "LastModified",
        "Tabs",
        "StructParents",
        "B",
    ] {
        assert!(page.get(key.as_bytes()).is_err(), "page key {key} is gone");
    }
    let raw = String::from_utf8_lossy(&output);
    for word in [
        "Producer",
        "Creator",
        "CreationDate",
        "ModDate",
        "/Info",
        "/ID",
    ] {
        assert!(!raw.contains(word), "finished file contains {word}");
    }
}

#[test]
fn clean_item7_rewrites_revisions_object_streams_ghosts_comments_and_trailing_bytes() {
    let revision = build_revision_and_ghost_fixture();
    assert_markers_present(
        &revision.source,
        &[
            "BASE-REVISION-STALE-MARK",
            "GHOST-BASE-OBJECT-MARK",
            "TRAILING-AFTER-EOF-MARK",
        ],
        "item7 source revision",
    );
    let output = clean_pdf(&revision.source, &revision.keep).expect("revision fixture cleans");
    assert_markers_absent(&output, &revision.removed_markers, "item7 revision");
    assert_markers_present(&output, &revision.kept_markers, "item7 revision");
    assert_kept_pages_render_same(&revision.source, &revision.keep, &output, "item7 revision");
    let doc = strict_doc(&output);
    assert_eq!(doc.get_pages().len(), 1);
    assert_eq!(doc.revision_count(), 1);
    assert_eq!(doc.xref_section_count, 1);
    let eofs = output
        .windows(5)
        .filter(|window| *window == b"%%EOF")
        .count();
    assert_eq!(eofs, 1, "one final end marker only");

    let objstm = build_object_stream_fixture();
    let source_raw = String::from_utf8_lossy(&objstm.source);
    assert!(
        source_raw.contains("/ObjStm"),
        "source fixture uses object streams"
    );
    assert_markers_present(
        &objstm.source,
        &objstm.removed_markers,
        "item7 objstm source",
    );
    let output = clean_pdf(&objstm.source, &objstm.keep).expect("object stream fixture cleans");
    assert_markers_absent(&output, &objstm.removed_markers, "item7 objstm");
    assert_markers_present(&output, &objstm.kept_markers, "item7 objstm");
    assert_kept_pages_render_same(&objstm.source, &objstm.keep, &output, "item7 objstm");
    let raw = String::from_utf8_lossy(&output);
    assert!(!raw.contains("/ObjStm"));
    assert!(!raw.contains("/XRef"));
    let doc = strict_doc(&output);
    assert_eq!(doc.revision_count(), 1);
    assert_eq!(doc.get_pages().len(), 1);

    let damaged = damage_startxref(&objstm.source);
    assert!(is_damaged_refused(&damaged));
    let refusal = clean_pdf(&damaged, &[0]).expect_err("damaged xref is refused");
    assert_eq!(refusal.code, CleanRefusalCode::DamagedSource);
}

#[test]
fn clean_item8_keeps_jpeg_metadata_report_only_and_removes_removed_jpeg() {
    let fixture = build_jpeg_metadata_fixture();
    assert_naive_leaves(
        &fixture.source,
        &fixture.keep,
        &fixture.removed_markers,
        "item8 naive",
    );
    let output = clean_pdf(&fixture.source, &fixture.keep).expect("JPEG fixture cleans");
    assert_markers_absent(&output, &fixture.removed_markers, "item8 clean");
    assert_markers_present(&output, &fixture.kept_markers, "item8 clean");
    assert!(
        marker_places(&output, "JPEG-EXIF-MARK").contains(&"stream-raw"),
        "the kept JPEG bytes with EXIF metadata stay unchanged"
    );
    assert_kept_pages_render_same(&fixture.source, &fixture.keep, &output, "item8");
}

#[test]
fn clean_item9_writes_fresh_ids_and_no_producer_dates_or_source_path() {
    let fixture = build_extras_fixture();
    let output = clean_pdf(&fixture.source, &fixture.keep).expect("extras fixture cleans");
    assert_markers_absent(
        &output,
        &[
            "PRODUCER-MARK",
            "CREATOR-MARK",
            "CREATION-MARK",
            "MOD-MARK",
            "TRAILER-ID-ONE-MARK",
            "TRAILER-ID-TWO-MARK",
        ],
        "item9 bytes call",
    );
    let doc = strict_doc(&output);
    assert_eq!(keys(&doc.trailer), vec!["Root", "Size"]);

    let directory = temp_dir("ligpit-q103-path");
    let unique_name = "SOURCE-PATH-FILENAME-MADEUP-MARK.pdf";
    let source_path = directory.path().join(unique_name);
    write_file(&source_path, &fixture.source);
    let from_file = clean_pdf_file(&source_path, &fixture.keep).expect("file call cleans");
    assert_markers_absent(
        &from_file,
        &[
            unique_name,
            "ligpit-q103-path",
            "SOURCE-PATH-FILENAME-MADEUP-MARK",
        ],
        "item9 file call",
    );
    assert_markers_absent(&from_file, &fixture.removed_markers, "item9 file leftovers");
    assert_markers_present(&from_file, &fixture.kept_markers, "item9 file leftovers");
    let missing = clean_pdf_file(&directory.path().join("absent-madeup.pdf"), &[0]).unwrap_err();
    assert_eq!(missing.code, CleanRefusalCode::Io);
}

#[test]
fn clean_keeps_requested_order_duplicates_and_all_pages() {
    let tokens = ["ORDER-PAGE-ONE", "ORDER-PAGE-TWO", "ORDER-PAGE-THREE"];
    let source = build_text_pages(&tokens);
    let keep = [2usize, 0, 2];
    let output = clean_pdf(&source, &keep).expect("ordered pages clean");
    assert_eq!(strict_doc(&output).get_pages().len(), 3);
    assert_kept_pages_render_same(&source, &keep, &output, "order duplicates");
    let texts = pdfium_page_texts(&output);
    assert_eq!(texts.len(), 3);
    assert!(texts[0].contains("ORDER-PAGE-THREE"));
    assert!(texts[1].contains("ORDER-PAGE-ONE"));
    assert!(texts[2].contains("ORDER-PAGE-THREE"));
    assert_markers_absent(&output, &["ORDER-PAGE-TWO"], "order duplicates");

    let all = [0usize, 1, 2];
    let output = clean_pdf(&source, &all).expect("keeping every page cleans too");
    assert_eq!(strict_doc(&output).get_pages().len(), 3);
    assert_kept_pages_render_same(&source, &all, &output, "keep all");
}

#[test]
fn clean_refuses_bad_selections_unreadable_encrypted_and_malformed_sources() {
    let source = build_text_pages(&["REFUSAL-PAGE-ONE", "REFUSAL-PAGE-TWO"]);
    assert_eq!(
        clean_pdf(&source, &[]).unwrap_err().code,
        CleanRefusalCode::EmptySelection
    );
    assert_eq!(
        clean_pdf(&source, &[2]).unwrap_err().code,
        CleanRefusalCode::PageOutOfRange
    );
    assert_eq!(
        clean_pdf(&source, &[usize::MAX]).unwrap_err().code,
        CleanRefusalCode::PageOutOfRange
    );
    assert_eq!(
        clean_pdf(b"this is not a pdf", &[0]).unwrap_err().code,
        CleanRefusalCode::UnreadableSource
    );
    let encrypted = build_encrypted_fixture();
    assert_eq!(
        clean_pdf(&encrypted, &[0]).unwrap_err().code,
        CleanRefusalCode::EncryptedSource
    );
    let missing = build_missing_resource_fixture();
    assert_eq!(
        clean_pdf(&missing, &[0]).unwrap_err().code,
        CleanRefusalCode::MissingResource
    );
    let malformed = build_malformed_content_fixture();
    let refusal = clean_pdf(&malformed, &[0]).unwrap_err();
    assert_eq!(refusal.code, CleanRefusalCode::ContentParse);

    let cycle_start = Instant::now();
    let cycle = build_cycle_fixture();
    let refusal = clean_pdf(&cycle, &[0]).expect_err("cyclic forms are refused");
    assert_eq!(refusal.code, CleanRefusalCode::TooDeepOrCyclic);
    assert!(cycle_start.elapsed().as_secs() < 5, "cycle returns quickly");
}

#[test]
fn clean_rasterization_comparison_is_measured() {
    let tokens: Vec<String> = (0..10)
        .map(|index| format!("RASTER-PAGE-{index:02}"))
        .collect();
    let token_refs: Vec<&str> = tokens.iter().map(String::as_str).collect();
    let source = build_text_pages(&token_refs);
    let keep = [0usize, 1, 2, 3, 4, 5, 6, 7, 8, 9];

    let clean_started = Instant::now();
    let cleaned = clean_pdf(&source, &keep).expect("ten page text fixture cleans");
    let clean_elapsed = clean_started.elapsed();

    let raster_started = Instant::now();
    let mut raster_doc = Document::with_version("1.7");
    let pages_id = raster_doc.new_object_id();
    let mut kids = Vec::new();
    for &source_index in &keep {
        let (width, height, rgba) = render_page_rgba_width(&source, source_index, 1700);
        let mut rgb = Vec::with_capacity((width * height * 3) as usize);
        for pixel in rgba.chunks_exact(4) {
            rgb.extend_from_slice(&pixel[..3]);
        }
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 80)
            .encode(&rgb, width, height, image::ExtendedColorType::Rgb8)
            .expect("rendered page encodes as JPEG");
        let image = raster_doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => width as i32,
                "Height" => height as i32,
                "ColorSpace" => "DeviceRGB",
                "BitsPerComponent" => 8,
                "Filter" => "DCTDecode",
            },
            jpeg,
        ));
        let resources = raster_doc.add_object(dictionary! {
            "XObject" => dictionary! { "Im0" => image },
        });
        let content = raster_doc.add_object(stream_text("q 612 0 0 792 0 0 cm /Im0 Do Q"));
        let page = raster_doc.add_object(page_object(
            pages_id,
            Some(Object::Reference(resources)),
            Object::Reference(content),
            None,
        ));
        kids.push(Object::Reference(page));
    }
    raster_doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => keep.len() as i32,
        }
        .into(),
    );
    let catalog = raster_doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    raster_doc.trailer.set("Root", catalog);
    let rasterized = save(&mut raster_doc);
    let raster_elapsed = raster_started.elapsed();

    let clean_texts = pdfium_page_texts(&cleaned);
    let raster_texts = pdfium_page_texts(&rasterized);
    assert_eq!(clean_texts.len(), keep.len());
    assert_eq!(raster_texts.len(), keep.len());
    for (index, &source_index) in keep.iter().enumerate() {
        assert!(clean_texts[index].contains(&tokens[source_index]));
        assert!(!raster_texts[index].contains(&tokens[source_index]));
        assert!(!raster_texts[index].contains("RASTER-PAGE-"));
    }
    let mut differing_after_raster = 0usize;
    for (new_index, &source_index) in keep.iter().enumerate() {
        let before = render_page_rgba(&source, source_index);
        let after = render_page_rgba(&rasterized, new_index);
        if before.0 != after.0 || before.1 != after.1 {
            differing_after_raster += before.2.len().max(after.2.len());
        } else {
            differing_after_raster += before
                .2
                .iter()
                .zip(after.2.iter())
                .filter(|(left, right)| left != right)
                .count();
        }
    }
    assert!(
        differing_after_raster > 0,
        "raster copy changes pixel bytes"
    );
    assert!(
        cleaned.len() < rasterized.len(),
        "clean output {} bytes is smaller than raster {} bytes",
        cleaned.len(),
        rasterized.len()
    );
    eprintln!(
        "rasterization comparison: clean {} bytes in {:?}, raster {} bytes in {:?}, differing pixel bytes {}",
        cleaned.len(),
        clean_elapsed,
        rasterized.len(),
        raster_elapsed,
        differing_after_raster
    );
}

// Keep these helpers referenced so the module builds with warnings denied when
// a future fixture uses them directly.
#[allow(dead_code)]
fn _fixture_builder_helpers_stay_used() {
    let mut doc = Document::with_version("1.7");
    let _font = add_helvetica(&mut doc);
    let _stream = compressed_stream(b"BT (x) Tj ET");
    let _text = stream_text(&escape_text("x"));
}
