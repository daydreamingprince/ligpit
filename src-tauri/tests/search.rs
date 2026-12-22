mod common;

use common::{temp_dir, write_file};
use ligpit_lib::db::Db;
use ligpit_lib::fsops;
use ligpit_lib::metadata::{self, Metadata};
use ligpit_lib::search::{self, MatchSource};
use ligpit_lib::vault;
use std::path::PathBuf;

struct Fixture {
    _temp: tempfile::TempDir,
    vault: PathBuf,
    app_data: PathBuf,
}

fn fixture(prefix: &str) -> Fixture {
    let temp = temp_dir(prefix);
    let vault = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    vault::create_vault(&vault).expect("vault");
    Fixture {
        _temp: temp,
        vault,
        app_data,
    }
}

fn add_document(fixture: &Fixture, rel_path: &str, bytes: &[u8], ocr: &str) -> String {
    let path = fixture.vault.join(rel_path);
    write_file(&path, bytes);
    let hash = fsops::sha256_file(&path).expect("hash");
    metadata::write_ocr_text_with_engine(&fixture.vault, &hash, "vision", ocr).expect("ocr write");
    hash
}

fn rebuild(fixture: &Fixture) -> (Db, vault::RebuildReport) {
    let db = Db::open(&fixture.app_data).expect("db open");
    let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild");
    (db, report)
}

fn metadata_for(hash: &str, rel_path: &str) -> Metadata {
    Metadata {
        version: 1,
        sha256: hash.to_string(),
        last_known_rel_path: rel_path.to_string(),
        store: Some("Acme Hardware".to_string()),
        item: Some("Receipt".to_string()),
        date: Some("2026-03-14".to_string()),
        due_date: None,
        reminder_note: None,
        state: "none".to_string(),
        snoozed_until: None,
        filed_at_us: None,
        rotated_deg: None,
    }
}

#[test]
fn name_match_ranks_above_text_match_and_snippet_comes_from_ocr_text() {
    let fixture = fixture("ligpit-search-rank");
    add_document(
        &fixture,
        "Receipts/2026/invoice-2026.pdf",
        b"synthetic invoice document bytes",
        "some unrelated page words here",
    );
    add_document(
        &fixture,
        "Receipts/2026/page-scan.pdf",
        b"synthetic scan document bytes",
        "the invoice total is due now",
    );
    let (_db, report) = rebuild(&fixture);
    assert!(report.issues.is_empty(), "issues: {:?}", report.issues);

    let hits = search::search(&_db, "invoice").expect("search");
    assert_eq!(hits.len(), 2, "hits: {hits:?}");
    assert_eq!(
        hits[0].vault_rel_path, "Receipts/2026/invoice-2026.pdf",
        "name match must rank above a text-only match"
    );
    assert!(hits[0].name_match);
    assert_eq!(hits[1].vault_rel_path, "Receipts/2026/page-scan.pdf");
    assert_eq!(hits[1].snippet, "the <mark>invoice</mark> total is due now");
    assert_eq!(hits[1].matched_in, MatchSource::Text);

    let text_hits = search::search(&_db, "unrelated").expect("search");
    assert_eq!(text_hits.len(), 1);
    assert!(!text_hits[0].name_match);
    assert!(text_hits[0].snippet.contains("<mark>unrelated</mark> page"));
}

#[test]
fn snippet_escapes_document_html_and_internal_markers() {
    let fixture = fixture("ligpit-search-escape");
    let ocr = concat!(
        "Before <script>alert(\"x\")</script> <mark>not ours</mark> ",
        "invoice & more \u{1}\u{2} after"
    );
    add_document(
        &fixture,
        "Receipts/2026/evil.pdf",
        b"escape test bytes",
        ocr,
    );
    let (db, _) = rebuild(&fixture);

    let hits = search::search(&db, "invoice").expect("search");
    assert_eq!(hits.len(), 1);
    let snippet = &hits[0].snippet;
    assert!(
        snippet.contains("&lt;script&gt;"),
        "script tag must be escaped: {snippet:?}"
    );
    assert!(
        !snippet.contains("<script>"),
        "raw script tag leaked: {snippet:?}"
    );
    assert!(
        snippet.contains("&lt;mark&gt;not ours&lt;/mark&gt;"),
        "document mark text must be escaped: {snippet:?}"
    );
    assert!(
        !snippet.contains("<mark>not ours"),
        "document text must not become a marker: {snippet:?}"
    );
    assert!(
        snippet.contains("<mark>invoice</mark>"),
        "own marker missing: {snippet:?}"
    );
    assert_eq!(snippet.matches("<mark>").count(), 1, "snippet: {snippet:?}");
    assert_eq!(
        snippet.matches("</mark>").count(),
        1,
        "snippet: {snippet:?}"
    );
    assert!(
        !snippet.contains('\u{1}'),
        "open marker leaked: {snippet:?}"
    );
    assert!(
        !snippet.contains('\u{2}'),
        "close marker leaked: {snippet:?}"
    );
    assert!(
        snippet.contains("&amp;"),
        "ampersand must be escaped: {snippet:?}"
    );
}

#[test]
fn punctuation_and_short_queries_fall_back_to_escaped_filename_like() {
    let fixture = fixture("ligpit-search-fallback");
    add_document(
        &fixture,
        "Receipts/2026/Receipt #42 (final)_100%.pdf",
        b"first fallback bytes",
        "unrelated ocr text",
    );
    add_document(
        &fixture,
        "Receipts/2026/other.pdf",
        b"second fallback bytes",
        "unrelated other text",
    );
    let (db, _) = rebuild(&fixture);

    let number = search::search(&db, "42").expect("search");
    assert_eq!(number.len(), 1);
    assert_eq!(
        number[0].vault_rel_path,
        "Receipts/2026/Receipt #42 (final)_100%.pdf"
    );
    assert!(
        number[0].snippet.contains("<mark>42</mark>"),
        "{:?}",
        number[0].snippet
    );

    let hash_hit = search::search(&db, "#").expect("search");
    assert_eq!(hash_hit.len(), 1);

    let percent = search::search(&db, "%").expect("search");
    assert_eq!(percent.len(), 1, "percent must match literally");
    assert_eq!(
        percent[0].vault_rel_path,
        "Receipts/2026/Receipt #42 (final)_100%.pdf"
    );

    let underscore = search::search(&db, "_").expect("search");
    assert_eq!(underscore.len(), 1, "underscore must match literally");

    let one_char = search::search(&db, "o").expect("search");
    assert_eq!(
        one_char.len(),
        1,
        "one-char fallback should find the matching file"
    );
    assert_eq!(one_char[0].vault_rel_path, "Receipts/2026/other.pdf");

    let weird = search::search(&db, "\" OR 1=1 --").expect("search");
    assert!(weird.is_empty() || weird.len() <= 2);

    let empty = search::search(&db, "   ").expect("search");
    assert!(empty.is_empty());

    let named = search::search(&db, "final").expect("search");
    assert_eq!(named.len(), 1);
    assert_eq!(named[0].matched_in, MatchSource::Name);
}

#[test]
fn hits_include_shelf_year_date_and_path() {
    let fixture = fixture("ligpit-search-fields");
    let rel = "Receipts/2026/2026-03-14_acme.pdf";
    let hash = add_document(
        &fixture,
        rel,
        b"field metadata bytes",
        "hardware store purchase",
    );
    metadata::write_metadata(&fixture.vault, &metadata_for(&hash, rel)).expect("metadata");
    let (db, _) = rebuild(&fixture);

    let hits = search::search(&db, "hardware").expect("search");
    assert_eq!(hits.len(), 1);
    let hit = &hits[0];
    assert_eq!(hit.vault_rel_path, rel);
    assert_eq!(hit.filename, "2026-03-14_acme.pdf");
    assert_eq!(hit.sha256, hash);
    assert_eq!(hit.shelf.as_deref(), Some("Receipts"));
    assert_eq!(hit.year, Some(2026));
    assert_eq!(hit.date.as_deref(), Some("2026-03-14"));
    assert!(hit.file_id > 0);
}

#[test]
fn search_is_capped_at_thirty_hits() {
    let fixture = fixture("ligpit-search-limit");
    for index in 0..35 {
        add_document(
            &fixture,
            &format!("Inbox/doc-{index:02}.pdf"),
            format!("synthetic bytes {index}").as_bytes(),
            "shared token inside every document",
        );
    }
    let (db, _) = rebuild(&fixture);
    let hits = search::search(&db, "shared").expect("search");
    assert_eq!(hits.len(), 30);
}

#[test]
fn multi_term_query_requires_all_terms() {
    let fixture = fixture("ligpit-search-multi");
    add_document(&fixture, "Inbox/a.pdf", b"multi a", "acme hardware receipt");
    add_document(&fixture, "Inbox/b.pdf", b"multi b", "acme software invoice");
    let (db, _) = rebuild(&fixture);
    let hits = search::search(&db, "acme hardware").expect("search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].vault_rel_path, "Inbox/a.pdf");
}

#[cfg(unix)]
#[test]
fn fallback_snippet_escapes_special_file_name_characters() {
    let fixture = fixture("ligpit-search-filename-escape");
    add_document(
        &fixture,
        "Inbox/a&b<script>\u{1}\u{2}.pdf",
        b"special filename bytes",
        "nothing matching",
    );
    let (db, _) = rebuild(&fixture);
    let hits = search::search(&db, "&").expect("search");
    assert_eq!(hits.len(), 1);
    assert!(hits[0].snippet.contains("&amp;"), "{:?}", hits[0].snippet);
    assert!(!hits[0].snippet.contains("<script>"));
    assert!(hits[0].snippet.contains("&lt;script&gt;"));
    assert!(!hits[0].snippet.contains('\u{1}'));
    assert!(!hits[0].snippet.contains('\u{2}'));
}

#[test]
fn search_after_missing_ocr_uses_file_name() {
    let fixture = fixture("ligpit-search-no-ocr");
    let hash = add_document(
        &fixture,
        "Inbox/warranty-letter.pdf",
        b"no ocr bytes",
        "existing ocr",
    );
    let db = Db::open(&fixture.app_data).expect("db open");
    vault::rebuild_index(&fixture.vault, &db).expect("rebuild");
    std::fs::remove_file(metadata::ocr_path(&fixture.vault, &hash)).expect("remove ocr");
    vault::rebuild_index(&fixture.vault, &db).expect("rebuild without ocr");
    let hits = search::search(&db, "warranty").expect("search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].vault_rel_path, "Inbox/warranty-letter.pdf");
}

#[test]
fn prefix_terms_match_word_start_and_exact_matches_rank_first() {
    let fixture = fixture("ligpit-search-prefix");
    add_document(
        &fixture,
        "Receipts/2026/exact-trim.pdf",
        b"exact trim bytes",
        "unrelated page text",
    );
    add_document(
        &fixture,
        "Receipts/2026/trimmer-note.pdf",
        b"trimmer bytes",
        "unrelated page text",
    );
    add_document(
        &fixture,
        "Receipts/2026/scan.pdf",
        b"prefix text bytes",
        "the trimmed total is here",
    );
    let (db, _) = rebuild(&fixture);

    let hits = search::search(&db, "trim").expect("search");
    assert!(
        hits.iter()
            .any(|hit| hit.vault_rel_path == "Receipts/2026/exact-trim.pdf"),
        "hits: {hits:?}"
    );
    assert!(
        hits.iter()
            .any(|hit| hit.vault_rel_path == "Receipts/2026/trimmer-note.pdf"),
        "prefix should find trimmer: {hits:?}"
    );
    let text_hit = hits
        .iter()
        .find(|hit| hit.vault_rel_path == "Receipts/2026/scan.pdf")
        .expect("prefix text hit");
    assert!(
        text_hit.snippet.contains("<mark>trimmed</mark>"),
        "{:?}",
        text_hit.snippet
    );
    assert_eq!(
        hits[0].vault_rel_path, "Receipts/2026/exact-trim.pdf",
        "exact matches should sort above prefix matches"
    );

    let no_midword = search::search(&db, "rim").expect("search");
    assert!(
        no_midword.is_empty(),
        "prefix must start at a word start: {no_midword:?}"
    );

    let quoted = search::search(&db, "tr\"im").expect("quoted prefix should stay safe");
    assert!(quoted.len() <= 3);
}

#[test]
fn search_reports_index_errors_instead_of_empty_results() {
    let fixture = fixture("ligpit-search-error");
    add_document(
        &fixture,
        "Receipts/2026/doc.pdf",
        b"search error bytes",
        "invoice text",
    );
    let (db, _) = rebuild(&fixture);
    let conn = rusqlite::Connection::open(db.path()).expect("external connection");
    conn.execute_batch("DROP TABLE files_fts; DROP TABLE files;")
        .expect("break index tables");
    assert!(search::search(&db, "invoice").is_err());
    assert!(search::search(&db, "i").is_err());
}

#[test]
fn name_match_comes_from_the_index_for_accents_and_combinations() {
    let accents = fixture("ligpit-search-accents");
    add_document(
        &accents,
        "Inbox/Peña Résumé.pdf",
        b"accented name bytes",
        "unrelated page words",
    );
    let (db, _) = rebuild(&accents);
    let pena = search::search(&db, "pena").expect("search");
    assert_eq!(pena.len(), 1, "hits: {pena:?}");
    assert!(pena[0].name_match, "accented name should match by index");
    assert_eq!(pena[0].matched_in, MatchSource::Name);

    let resume = search::search(&db, "resume").expect("search");
    assert_eq!(resume.len(), 1, "hits: {resume:?}");
    assert!(resume[0].name_match);
    assert_eq!(resume[0].matched_in, MatchSource::Name);

    let both_fixture = fixture("ligpit-search-both");
    add_document(
        &both_fixture,
        "Inbox/pena-note.pdf",
        b"both fields bytes",
        "pena appears in page text",
    );
    let (db, _) = rebuild(&both_fixture);
    let both = search::search(&db, "pena").expect("search");
    assert_eq!(both.len(), 1);
    assert!(both[0].name_match);
    assert_eq!(both[0].matched_in, MatchSource::NameAndText);
}
