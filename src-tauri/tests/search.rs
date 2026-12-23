mod common;

use common::{temp_dir, write_file};
use ligpit_lib::db::{Db, FileRow};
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
        extra: Default::default(),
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

#[test]
fn search_answer_reports_true_total_and_pages_in_stable_exact_first_order() {
    let fixture = fixture("ligpit-search-pages");
    for index in 0..5 {
        add_document(
            &fixture,
            &format!("Receipts/2026/exact-trim-{index}.pdf"),
            format!("exact bytes {index}").as_bytes(),
            "unrelated page words",
        );
    }
    for index in 0..30 {
        add_document(
            &fixture,
            &format!("Receipts/2026/trimmer-{index:02}.pdf"),
            format!("prefix bytes {index}").as_bytes(),
            "unrelated page words",
        );
    }
    let (db, _) = rebuild(&fixture);

    let all =
        search::search_page(&db, search::SearchQuery::new("trim").page(100, 0)).expect("all hits");
    assert_eq!(all.total, 35);
    assert_eq!(all.hits.len(), 35);
    assert!(
        all.hits[..5]
            .iter()
            .all(|hit| hit.filename.starts_with("exact-trim-")),
        "exact matches must come first: {:?}",
        all.hits
            .iter()
            .map(|hit| hit.filename.as_str())
            .collect::<Vec<_>>()
    );
    assert!(
        all.hits[5..]
            .iter()
            .all(|hit| hit.filename.starts_with("trimmer-")),
        "prefix matches must follow exact matches"
    );

    let mut collected = Vec::new();
    let mut offset = 0;
    while offset < all.total {
        let page = search::search_page(&db, search::SearchQuery::new("trim").page(12, offset))
            .expect("page");
        assert_eq!(page.total, 35);
        assert!(page.hits.len() <= 12);
        collected.extend(page.hits.iter().map(|hit| hit.file_id));
        offset += page.hits.len();
        if page.hits.is_empty() {
            break;
        }
    }
    let expected: Vec<i64> = all.hits.iter().map(|hit| hit.file_id).collect();
    assert_eq!(
        collected, expected,
        "pages must not repeat or leave out hits"
    );

    let beyond = search::search_page(&db, search::SearchQuery::new("trim").page(10, 35))
        .expect("beyond end");
    assert_eq!(beyond.total, 35);
    assert!(beyond.hits.is_empty());
}

#[test]
fn date_range_searches_saved_and_waiting_papers_with_or_without_words() {
    let fixture = fixture("ligpit-search-dates");
    let march_rel = "Receipts/2026/2026-03-14_acme.pdf";
    let march_hash = add_document(&fixture, march_rel, b"march bytes", "acme hardware");
    metadata::write_metadata(&fixture.vault, &metadata_for(&march_hash, march_rel))
        .expect("metadata");

    let april_rel = "Receipts/2026/2026-04-02_acme.pdf";
    let april_hash = add_document(&fixture, april_rel, b"april bytes", "acme hardware");
    let mut april = metadata_for(&april_hash, april_rel);
    april.date = Some("2026-04-02".to_string());
    metadata::write_metadata(&fixture.vault, &april).expect("metadata");

    let waiting_rel = "Inbox/waiting.pdf";
    let waiting_hash = add_document(&fixture, waiting_rel, b"waiting bytes", "acme hardware");
    let mut waiting = metadata_for(&waiting_hash, waiting_rel);
    waiting.date = Some("2026-03-05".to_string());
    metadata::write_metadata(&fixture.vault, &waiting).expect("metadata");

    let undated_rel = "Inbox/undated.pdf";
    add_document(&fixture, undated_rel, b"undated bytes", "acme hardware");

    let (db, _) = rebuild(&fixture);
    let march = search::search_page(
        &db,
        search::SearchQuery::new("")
            .dates(Some("2026-03-01"), Some("2026-03-31"))
            .page(10, 0),
    )
    .expect("date range");
    assert_eq!(march.total, 2, "hits: {march:?}");
    assert_eq!(
        march
            .hits
            .iter()
            .map(|hit| hit.date.as_deref())
            .collect::<Vec<_>>(),
        vec![Some("2026-03-14"), Some("2026-03-05")]
    );
    assert!(march
        .hits
        .iter()
        .any(|hit| hit.vault_rel_path == waiting_rel));
    assert!(march.hits.iter().all(|hit| hit.vault_rel_path != april_rel));

    let with_words = search::search_page(
        &db,
        search::SearchQuery::new("acme")
            .dates(Some("2026-03-01"), Some("2026-03-31"))
            .page(10, 0),
    )
    .expect("date and words");
    assert_eq!(with_words.total, 2);
    assert!(with_words
        .hits
        .iter()
        .all(|hit| hit.vault_rel_path != april_rel));

    let from_only = search::search_page(
        &db,
        search::SearchQuery::new("")
            .dates(Some("2026-04-01"), None)
            .page(10, 0),
    )
    .expect("from only");
    assert_eq!(from_only.total, 1);
    assert_eq!(from_only.hits[0].vault_rel_path, april_rel);

    let to_only = search::search_page(
        &db,
        search::SearchQuery::new("")
            .dates(None, Some("2026-03-10"))
            .page(10, 0),
    )
    .expect("to only");
    assert_eq!(to_only.total, 1);
    assert_eq!(to_only.hits[0].vault_rel_path, waiting_rel);

    let first_page = search::search_page(
        &db,
        search::SearchQuery::new("")
            .dates(Some("2026-03-01"), Some("2026-03-31"))
            .page(1, 0),
    )
    .expect("first date page");
    let second_page = search::search_page(
        &db,
        search::SearchQuery::new("")
            .dates(Some("2026-03-01"), Some("2026-03-31"))
            .page(1, 1),
    )
    .expect("second date page");
    assert_eq!(first_page.total, 2);
    assert_eq!(second_page.total, 2);
    assert_ne!(first_page.hits[0].file_id, second_page.hits[0].file_id);

    let bad = search::search_page(
        &db,
        search::SearchQuery::new("acme").dates(Some("not-a-date"), None),
    )
    .expect("bad date is empty, not an error");
    assert_eq!(bad.total, 0);
    assert!(bad.hits.is_empty());

    let reversed = search::search_page(
        &db,
        search::SearchQuery::new("acme").dates(Some("2026-04-01"), Some("2026-03-01")),
    )
    .expect("reversed range is empty");
    assert_eq!(reversed.total, 0);
}

#[test]
fn typed_date_adds_dated_names_and_page_words_in_order_without_duplicates() {
    let fixture = fixture("ligpit-search-typed-date");
    let add_dated = |rel: &str, bytes: &[u8], ocr: &str, date: &str| {
        let hash = add_document(&fixture, rel, bytes, ocr);
        let mut record = metadata_for(&hash, rel);
        record.date = Some(date.to_string());
        metadata::write_metadata(&fixture.vault, &record).expect("metadata");
    };

    add_dated(
        "Warranties/2024/2024-03-20_north.pdf",
        b"typed newest bytes",
        "ordinary words",
        "2024-03-20",
    );
    add_dated(
        "Warranties/2024/alpha.pdf",
        b"typed older bytes",
        "ordinary words",
        "2024-03-02",
    );
    add_document(
        &fixture,
        "Inbox/model-2024-sheet.pdf",
        b"typed name bytes",
        "unrelated page words",
    );
    add_document(
        &fixture,
        "Inbox/2024report.pdf",
        b"typed prefix name bytes",
        "unrelated page words",
    );
    add_document(
        &fixture,
        "Inbox/waiting-valid.pdf",
        b"typed valid bytes",
        "Valid until March 2024",
    );
    add_document(
        &fixture,
        "Inbox/model-number.pdf",
        b"typed model bytes",
        "Model 2024-A serial number",
    );
    add_document(
        &fixture,
        "Inbox/amount.pdf",
        b"typed amount bytes",
        "Amount 1,2024.00 paid",
    );
    add_document(
        &fixture,
        "Inbox/prefix-word.pdf",
        b"typed prefix word bytes",
        "reference 2024report inside",
    );
    add_dated(
        "Inbox/2025-note.pdf",
        b"typed outside bytes",
        "Valid until March 2024 outside",
        "2025-06-01",
    );
    add_document(
        &fixture,
        "Inbox/waiting-page.pdf",
        b"typed waiting bytes",
        "paper says March 2024 due",
    );
    add_document(
        &fixture,
        "Inbox/2024-03_note.pdf",
        b"typed name date bytes",
        "no date words here",
    );
    let (db, _) = rebuild(&fixture);

    let year = search::search_page(
        &db,
        search::SearchQuery::new("2024")
            .typed_dates(Some("2024-01-01"), Some("2024-12-31"))
            .page(100, 0),
    )
    .expect("typed year search");
    let filenames: Vec<&str> = year.hits.iter().map(|hit| hit.filename.as_str()).collect();
    assert_eq!(
        &filenames[..2],
        &["2024-03-20_north.pdf", "alpha.pdf"],
        "dated matches come first, newest first: {filenames:?}"
    );
    assert_eq!(
        year.total,
        year.hits.len(),
        "total must count each paper once: {filenames:?}"
    );
    let unique: std::collections::HashSet<i64> = year.hits.iter().map(|hit| hit.file_id).collect();
    assert_eq!(
        unique.len(),
        year.hits.len(),
        "no paper twice: {filenames:?}"
    );
    for needed in [
        "model-2024-sheet.pdf",
        "2024-03_note.pdf",
        "2024report.pdf",
        "waiting-valid.pdf",
        "model-number.pdf",
        "amount.pdf",
        "2025-note.pdf",
        "waiting-page.pdf",
        "prefix-word.pdf",
    ] {
        assert!(
            filenames.contains(&needed),
            "{needed} missing from typed year search: {filenames:?}"
        );
    }
    let names_start = 2;
    let names_end = filenames
        .iter()
        .position(|name| *name == "2024report.pdf")
        .expect("prefix name hit")
        + 1;
    let page_start = names_end;
    let prefix_word_at = filenames
        .iter()
        .position(|name| *name == "prefix-word.pdf")
        .expect("prefix page hit");
    assert_eq!(
        prefix_word_at,
        filenames.len() - 1,
        "prefix-only page matches come last: {filenames:?}"
    );
    for (i, name) in filenames.iter().enumerate() {
        let in_names = matches!(
            *name,
            "model-2024-sheet.pdf" | "2024-03_note.pdf" | "2024report.pdf"
        );
        let in_words = matches!(
            *name,
            "waiting-valid.pdf"
                | "model-number.pdf"
                | "amount.pdf"
                | "2025-note.pdf"
                | "waiting-page.pdf"
                | "prefix-word.pdf"
        );
        assert!(
            (i >= names_start && i < names_end) == in_names,
            "{name} is not in the name group: {filenames:?}"
        );
        assert!(
            (i >= page_start) == in_words,
            "{name} is not in the page group: {filenames:?}"
        );
    }
    let exact_name = filenames
        .iter()
        .position(|name| *name == "model-2024-sheet.pdf")
        .unwrap();
    let prefix_name = filenames
        .iter()
        .position(|name| *name == "2024report.pdf")
        .unwrap();
    assert!(
        exact_name < prefix_name,
        "exact name matches come before starts of words: {filenames:?}"
    );

    let march = search::search_page(
        &db,
        search::SearchQuery::new("March 2024")
            .typed_dates(Some("2024-03-01"), Some("2024-03-31"))
            .page(100, 0),
    )
    .expect("typed month search");
    let march_names: Vec<&str> = march.hits.iter().map(|hit| hit.filename.as_str()).collect();
    assert_eq!(march.total, 5, "march hits: {march_names:?}");
    assert_eq!(&march_names[..2], &["2024-03-20_north.pdf", "alpha.pdf"]);
    assert!(march_names.contains(&"waiting-page.pdf"));
    assert!(march_names.contains(&"waiting-valid.pdf"));
    assert!(march_names.contains(&"2025-note.pdf"));
    let unique: std::collections::HashSet<i64> = march.hits.iter().map(|hit| hit.file_id).collect();
    assert_eq!(unique.len(), march.hits.len());

    let written_month = search::search_page(
        &db,
        search::SearchQuery::new("2024-03")
            .typed_dates(Some("2024-03-01"), Some("2024-03-31"))
            .page(100, 0),
    )
    .expect("typed filename month search");
    let written_names: Vec<&str> = written_month
        .hits
        .iter()
        .map(|hit| hit.filename.as_str())
        .collect();
    assert_eq!(written_month.total, 3, "written month: {written_names:?}");
    assert_eq!(&written_names[..2], &["2024-03-20_north.pdf", "alpha.pdf"]);
    assert!(written_names.contains(&"2024-03_note.pdf"));

    let mut collected = Vec::new();
    let mut offset = 0;
    while offset < year.total {
        let page = search::search_page(
            &db,
            search::SearchQuery::new("2024")
                .typed_dates(Some("2024-01-01"), Some("2024-12-31"))
                .page(2, offset),
        )
        .expect("typed page");
        assert_eq!(page.total, year.total);
        assert!(!page.hits.is_empty());
        collected.extend(page.hits.iter().map(|hit| hit.file_id));
        offset += page.hits.len();
    }
    let expected: Vec<i64> = year.hits.iter().map(|hit| hit.file_id).collect();
    assert_eq!(collected, expected, "typed date pages must be steady");

    let narrowed = search::search_page(
        &db,
        search::SearchQuery::new("2024")
            .dates(Some("2024-01-01"), Some("2024-12-31"))
            .page(100, 0),
    )
    .expect("narrow date filter");
    let narrowed_names: Vec<&str> = narrowed
        .hits
        .iter()
        .map(|hit| hit.filename.as_str())
        .collect();
    assert_eq!(narrowed.total, 1, "plain dates narrow: {narrowed_names:?}");
    assert_eq!(narrowed_names, vec!["2024-03-20_north.pdf"]);
}

#[test]
fn eighty_mixed_papers_page_in_window_order_with_the_same_list_as_one_go() {
    let fixture = fixture("ligpit-search-eighty");
    let add_dated = |rel: &str, bytes: &[u8], ocr: &str, date: &str| {
        let hash = add_document(&fixture, rel, bytes, ocr);
        let mut record = metadata_for(&hash, rel);
        record.date = Some(date.to_string());
        metadata::write_metadata(&fixture.vault, &record).expect("metadata");
    };
    for i in 0..8 {
        add_dated(
            &format!("Warranties/2024/dated-{i:02}.pdf"),
            format!("dated bytes {i}").as_bytes(),
            "ordinary page words",
            &format!("2024-03-{:02}", i + 1),
        );
    }
    for i in 0..18 {
        add_document(
            &fixture,
            &format!("Inbox/trim-exact-{i:02}.pdf"),
            format!("name exact bytes {i}").as_bytes(),
            "trim also on the page",
        );
        add_document(
            &fixture,
            &format!("Inbox/trimmer-{i:02}.pdf"),
            format!("name prefix bytes {i}").as_bytes(),
            "trim also on the page",
        );
    }
    for i in 0..18 {
        add_document(
            &fixture,
            &format!("Inbox/scan-exact-{i:02}.pdf"),
            format!("page exact bytes {i}").as_bytes(),
            "the trim total",
        );
        add_document(
            &fixture,
            &format!("Inbox/scan-prefix-{i:02}.pdf"),
            format!("page prefix bytes {i}").as_bytes(),
            "the trimmed total",
        );
    }
    let (db, _) = rebuild(&fixture);
    let query = |limit, offset| {
        search::search_page(
            &db,
            search::SearchQuery::new("trim")
                .typed_dates(Some("2024-03-01"), Some("2024-03-31"))
                .page(limit, offset),
        )
        .expect("mixed search")
    };
    let all = query(100, 0);
    assert_eq!(all.total, 80);
    assert_eq!(
        all.groups,
        search::SearchGroups {
            dated: 8,
            names: 36,
            words: 36,
        }
    );
    assert_eq!(all.hits.len(), 80);
    let filenames: Vec<&str> = all.hits.iter().map(|hit| hit.filename.as_str()).collect();
    let expected_dated = [
        "dated-07.pdf",
        "dated-06.pdf",
        "dated-05.pdf",
        "dated-04.pdf",
        "dated-03.pdf",
        "dated-02.pdf",
        "dated-01.pdf",
        "dated-00.pdf",
    ];
    assert_eq!(&filenames[..8], &expected_dated, "dated newest first");
    assert!(
        filenames[8..26]
            .iter()
            .all(|name| name.starts_with("trim-exact-")),
        "exact name matches follow dated: {filenames:?}"
    );
    assert!(
        filenames[26..44]
            .iter()
            .all(|name| name.starts_with("trimmer-")),
        "prefix name matches follow exact names: {filenames:?}"
    );
    assert!(
        filenames[44..62]
            .iter()
            .all(|name| name.starts_with("scan-exact-")),
        "exact page matches follow names: {filenames:?}"
    );
    assert!(
        filenames[62..]
            .iter()
            .all(|name| name.starts_with("scan-prefix-")),
        "prefix page matches come last: {filenames:?}"
    );
    let unique: std::collections::HashSet<i64> = all.hits.iter().map(|hit| hit.file_id).collect();
    assert_eq!(unique.len(), 80, "no paper twice");

    let mut collected = Vec::new();
    for offset in [0, 30, 60] {
        let part = query(30, offset);
        assert_eq!(part.total, 80);
        assert_eq!(part.groups, all.groups);
        assert_eq!(part.hits.len(), if offset == 60 { 20 } else { 30 });
        collected.extend(part.hits);
    }
    assert_eq!(
        collected, all.hits,
        "three parts must equal the list asked for in one go"
    );

    let beyond = query(30, 80);
    assert_eq!(beyond.total, 80);
    assert!(beyond.hits.is_empty());
}

#[test]
fn typed_date_tries_a_close_word_only_when_date_and_words_found_nothing() {
    let fixture = fixture("ligpit-search-typed-close");
    let saved_rel = "Warranties/2024/2024-06-01_north.pdf";
    let saved_hash = add_document(&fixture, saved_rel, b"saved close bytes", "fennel tea");
    let mut record = metadata_for(&saved_hash, saved_rel);
    record.date = Some("2024-06-01".to_string());
    metadata::write_metadata(&fixture.vault, &record).expect("metadata");
    let other_rel = "Inbox/fennel.pdf";
    let other_hash = add_document(&fixture, other_rel, b"other close bytes", "fennel tea");
    let mut record = metadata_for(&other_hash, other_rel);
    record.date = Some("2023-05-01".to_string());
    metadata::write_metadata(&fixture.vault, &record).expect("metadata");
    let (_db, report) = rebuild(&fixture);
    assert!(report.issues.is_empty(), "issues: {:?}", report.issues);
    let db = _db;

    let dated_only = search::search_page(
        &db,
        search::SearchQuery::new("fenel")
            .typed_dates(Some("2024-01-01"), Some("2024-12-31"))
            .page(100, 0),
    )
    .expect("dated close search");
    assert_eq!(dated_only.total, 1, "dated only: {dated_only:?}");
    assert_eq!(dated_only.hits[0].filename, "2024-06-01_north.pdf");
    assert_eq!(
        dated_only.correction, None,
        "a found date means no close word is tried"
    );

    let nothing_else = search::search_page(
        &db,
        search::SearchQuery::new("fenel")
            .typed_dates(Some("2021-01-01"), Some("2021-12-31"))
            .page(100, 0),
    )
    .expect("close word search");
    assert_eq!(nothing_else.total, 2, "close hits: {nothing_else:?}");
    assert!(nothing_else
        .hits
        .iter()
        .any(|hit| hit.filename == "fennel.pdf"));
    assert_eq!(nothing_else.groups.dated, 0);
    assert_eq!(
        nothing_else.correction,
        Some(search::SearchCorrection {
            typed: "fenel".to_string(),
            used: "fennel".to_string(),
        })
    );
}

#[test]
fn misspelling_finds_a_close_word_only_when_the_literal_words_find_nothing() {
    let fixture = fixture("ligpit-search-misspell");
    add_document(
        &fixture,
        "Warranties/2026/fennel.pdf",
        b"fennel bytes",
        "fennel tea and a long warranty",
    );
    let (db, _) = rebuild(&fixture);

    let corrected = search::search(&db, "Fenel").expect("misspelled search");
    assert_eq!(corrected.total, 1, "hits: {corrected:?}");
    assert!(corrected.hits[0].snippet.contains("<mark>fennel</mark>"));
    assert_eq!(
        corrected.correction,
        Some(search::SearchCorrection {
            typed: "Fenel".to_string(),
            used: "fennel".to_string(),
        })
    );

    let warranty = search::search(&db, "warrenty").expect("misspelled warranty");
    assert_eq!(warranty.total, 1, "hits: {warranty:?}");
    assert_eq!(warranty.hits[0].filename, "fennel.pdf");
    assert_eq!(
        warranty.correction,
        Some(search::SearchCorrection {
            typed: "warrenty".to_string(),
            used: "warranty".to_string(),
        })
    );

    let literal = search::search(&db, "fennel").expect("literal search");
    assert_eq!(literal.total, 1);
    assert_eq!(literal.correction, None);

    let missing = search::search(&db, "zzzz").expect("absent word");
    assert_eq!(missing.total, 0);
    assert_eq!(missing.correction, None);
}

#[test]
fn misspelling_never_guesses_numbers_dates_references_or_short_words() {
    let fixture = fixture("ligpit-search-no-guess");
    add_document(
        &fixture,
        "Inbox/warranty.pdf",
        b"no guess bytes",
        "warranty SM-1234 dated 14 Mar 2024 reference number AB-7788 TV and O'Brien marsh",
    );
    add_document(
        &fixture,
        "Inbox/fennel.pdf",
        b"fennel bytes",
        "fennel tea records",
    );
    let (db, _) = rebuild(&fixture);

    for query in [
        "SM-1235",
        "SM1235",
        "2025-03-14",
        "14 Mar 2025",
        "March",
        "AB-7789",
        "O'Briem",
        "tve",
        "TVX",
    ] {
        let answer = search::search(&db, query).expect("safe search");
        assert_eq!(answer.total, 0, "{query} should not be guessed: {answer:?}");
        assert_eq!(answer.correction, None, "{query} must not report a guess");
    }

    let real = search::search(&db, "fennel").expect("real match");
    assert_eq!(real.total, 1);
    assert_eq!(
        real.correction, None,
        "close words must not join real matches"
    );
    assert!(
        real.hits.iter().all(|hit| hit.filename == "fennel.pdf"),
        "a close word was mixed into real matches: {real:?}"
    );
}

#[test]
fn accents_capitals_and_joined_words_are_found_as_people_type_them() {
    let fixture = fixture("ligpit-search-typed");
    add_document(
        &fixture,
        "Inbox/Peña Résumé.pdf",
        b"accent typed bytes",
        "unrelated page words",
    );
    add_document(
        &fixture,
        "Inbox/O'Brien invoice.pdf",
        b"joined typed bytes",
        "Account O'Brien paid 1,250.00 by SM-1234",
    );
    let (db, _) = rebuild(&fixture);

    for query in ["Pena", "PENA", "peña", "Peña"] {
        let answer = search::search(&db, query).expect("accent and case search");
        assert_eq!(answer.total, 1, "{query} should find Peña: {answer:?}");
        assert_eq!(answer.hits[0].filename, "Peña Résumé.pdf");
        assert_eq!(answer.correction, None);
    }

    for query in ["SM-1234", "sm-1234"] {
        let answer = search::search(&db, query).expect("reference search");
        assert_eq!(
            answer.total, 1,
            "{query} should be found as typed: {answer:?}"
        );
        assert_eq!(answer.hits[0].filename, "O'Brien invoice.pdf");
        assert_eq!(answer.correction, None);
    }

    let amount = search::search(&db, "1,250.00").expect("amount search");
    assert_eq!(
        amount.total, 1,
        "amount should be found as typed: {amount:?}"
    );
    assert_eq!(amount.hits[0].filename, "O'Brien invoice.pdf");
    assert_eq!(amount.correction, None);

    for query in ["O'Brien", "o'brien"] {
        let answer = search::search(&db, query).expect("apostrophe search");
        assert_eq!(
            answer.total, 1,
            "{query} should be found as typed: {answer:?}"
        );
        assert_eq!(answer.hits[0].filename, "O'Brien invoice.pdf");
        assert_eq!(answer.hits[0].matched_in, MatchSource::NameAndText);
        assert_eq!(answer.correction, None);
    }
}

#[test]
fn two_letter_queries_find_whole_words_in_page_text_after_file_names() {
    let fixture = fixture("ligpit-search-two-letters");
    add_document(
        &fixture,
        "Inbox/tv-guide.pdf",
        b"tv guide bytes",
        "unrelated page words",
    );
    add_document(
        &fixture,
        "Inbox/atv.pdf",
        b"atv bytes",
        "unrelated page words",
    );
    add_document(
        &fixture,
        "Inbox/warranty.pdf",
        b"warranty bytes",
        "TV warranty covers parts and labour",
    );
    add_document(
        &fixture,
        "Inbox/action.pdf",
        b"action bytes",
        "activity and television are not the letters",
    );
    add_document(
        &fixture,
        "Inbox/alpha.pdf",
        b"alpha bytes",
        "x marks something",
    );
    let (db, _) = rebuild(&fixture);

    let tv = search::search(&db, "TV").expect("two letter search");
    assert_eq!(tv.total, 3, "hits: {tv:?}");
    assert_eq!(
        tv.hits
            .iter()
            .map(|hit| hit.filename.as_str())
            .collect::<Vec<_>>(),
        vec!["atv.pdf", "tv-guide.pdf", "warranty.pdf"],
        "file name matches come first, then whole words on the page"
    );
    assert!(tv.hits[0].name_match);
    assert!(tv.hits[1].name_match);
    assert!(!tv.hits[2].name_match);
    assert_eq!(tv.hits[2].matched_in, MatchSource::Text);
    assert!(
        tv.hits[2].snippet.contains("<mark>TV</mark>"),
        "{:?}",
        tv.hits[2].snippet
    );
    assert!(tv.hits.iter().all(|hit| hit.filename != "action.pdf"));

    let first =
        search::search_page(&db, search::SearchQuery::new("TV").page(2, 0)).expect("first page");
    let second =
        search::search_page(&db, search::SearchQuery::new("TV").page(2, 2)).expect("second page");
    assert_eq!(first.total, 3);
    assert_eq!(second.total, 3);
    assert_eq!(first.hits.len(), 2);
    assert_eq!(second.hits.len(), 1);
    assert_eq!(
        first
            .hits
            .iter()
            .chain(second.hits.iter())
            .map(|hit| hit.filename.as_str())
            .collect::<Vec<_>>(),
        vec!["atv.pdf", "tv-guide.pdf", "warranty.pdf"]
    );

    let one_letter = search::search(&db, "x").expect("one letter search");
    assert_eq!(one_letter.total, 0, "one letter looks only at file names");
}

#[test]
fn results_report_reading_state_and_missing_only_from_the_index() {
    let temp = temp_dir("ligpit-search-reading-state");
    let db = Db::open(temp.path().join("app-data")).expect("db open");
    let make =
        |path: &str, ocr_state: &str, bytes: i64, mtime_ms: i64, date: Option<&str>| FileRow {
            id: 0,
            vault_rel_path: path.to_string(),
            sha256: format!("{:064x}", path.len()),
            bytes,
            mtime_ms,
            ext: "pdf".to_string(),
            shelf: None,
            year: None,
            date_text: date.map(str::to_string),
            store_text: None,
            item_text: None,
            due_date: None,
            reminder_note: None,
            state: Some("none".to_string()),
            snoozed_until: None,
            ocr_state: ocr_state.to_string(),
            ocr_engine: None,
            rotated_deg: 0,
            filed_at_us: None,
        };
    let cases = [
        ("queued", search::ReadingState::Waiting),
        ("waiting", search::ReadingState::Waiting),
        ("running", search::ReadingState::Reading),
        ("done", search::ReadingState::Done),
        ("partial", search::ReadingState::Done),
        ("no_text", search::ReadingState::Done),
        ("failed", search::ReadingState::CouldNotRead),
        ("needs_password", search::ReadingState::CouldNotRead),
        ("unsupported", search::ReadingState::CouldNotRead),
    ];
    let mut rows: Vec<FileRow> = cases
        .iter()
        .map(|(state, _)| {
            make(
                &format!("Inbox/state-{state}.pdf"),
                state,
                100,
                1_700_000_000_000,
                None,
            )
        })
        .collect();
    rows.push(make(
        "Inbox/state-missing#.pdf",
        "done",
        0,
        0,
        Some("2026-03-01"),
    ));
    rows.push(make(
        "Inbox/page.pdf",
        "running",
        100,
        1_700_000_000_000,
        None,
    ));
    db.insert_file_rows(&rows).expect("insert rows");
    let conn = rusqlite::Connection::open(db.path()).expect("external connection");
    conn.execute(
        "UPDATE files_fts SET ocr_text = 'TV warranty' WHERE rowid = (SELECT id FROM files WHERE vault_rel_path = 'Inbox/page.pdf')",
        [],
    )
    .expect("set page text");
    drop(conn);

    #[cfg(debug_assertions)]
    metadata::testing::reset_reads();
    let answer = search::search(&db, "state").expect("state search");
    #[cfg(debug_assertions)]
    assert_eq!(
        metadata::testing::read_count(),
        0,
        "search must not read paper files"
    );
    assert_eq!(answer.total, 10, "hits: {answer:?}");
    for (state, expected) in cases {
        let hit = answer
            .hits
            .iter()
            .find(|hit| hit.filename == format!("state-{state}.pdf"))
            .unwrap_or_else(|| panic!("missing hit for {state}: {answer:?}"));
        assert_eq!(hit.reading_state, expected, "{state}: {hit:?}");
        assert!(!hit.missing, "{state} must not be missing");
    }
    let missing = answer
        .hits
        .iter()
        .find(|hit| hit.filename == "state-missing#.pdf")
        .expect("missing placeholder hit");
    assert_eq!(missing.reading_state, search::ReadingState::Done);
    assert!(
        missing.missing,
        "zero size and time means missing in the index"
    );

    let fallback = search::search(&db, "#").expect("fallback search");
    assert_eq!(fallback.total, 1);
    assert!(fallback.hits[0].missing);
    assert_eq!(fallback.hits[0].reading_state, search::ReadingState::Done);

    let by_date = search::search_page(
        &db,
        search::SearchQuery::new("").dates(Some("2026-03-01"), Some("2026-03-01")),
    )
    .expect("date only search");
    assert_eq!(by_date.total, 1);
    assert!(by_date.hits[0].missing);
    assert_eq!(by_date.hits[0].reading_state, search::ReadingState::Done);

    let page = search::search(&db, "TV").expect("two letter page search");
    assert_eq!(page.total, 1, "hits: {page:?}");
    assert_eq!(page.hits[0].filename, "page.pdf");
    assert_eq!(page.hits[0].reading_state, search::ReadingState::Reading);
    assert!(!page.hits[0].missing);
}

#[test]
fn arbitrary_search_input_returns_an_answer_or_empty_never_an_error() {
    let fixture = fixture("ligpit-search-arbitrary");
    add_document(
        &fixture,
        "Inbox/Peña receipt.pdf",
        b"arbitrary bytes",
        "fennel warranty 1,250.00 SM-1234 O'Brien",
    );
    let (db, _) = rebuild(&fixture);
    let long = "a".repeat(10_000);
    let inputs = [
        "\"",
        "\"\"",
        "'",
        "*",
        "**",
        "NEAR",
        "OR",
        "AND",
        "NOT",
        "NEAR/2",
        "name:foo",
        "ocr_text:foo",
        "file_id:1",
        "(",
        ")",
        "^",
        "-",
        "+",
        "\\",
        "%",
        "_",
        "100%",
        "a\" OR \"b",
        "\0",
        "a\0b",
        "\u{1}\u{2}\u{7}",
        "\n\t\r",
        "🙂",
        "{",
        "}",
        ":",
        "foo:bar",
        "col : foo",
        long.as_str(),
        "\"NEAR\"* OR ocr_text:secret",
        "Fenel\u{0}warranty",
    ];
    for input in inputs {
        let answer = search::search_page(&db, search::SearchQuery::new(input))
            .unwrap_or_else(|error| panic!("input {input:?} failed: {error}"));
        assert!(answer.hits.len() <= answer.total);
        let dated = search::search_page(
            &db,
            search::SearchQuery::new(input).dates(Some("2026-03-01"), Some("2026-03-31")),
        )
        .unwrap_or_else(|error| panic!("dated input {input:?} failed: {error}"));
        assert!(dated.hits.len() <= dated.total);
        let empty = search::search_page(&db, search::SearchQuery::new("").dates(Some(input), None))
            .unwrap_or_else(|error| panic!("date input {input:?} failed: {error}"));
        assert!(empty.hits.len() <= empty.total);
    }
}

#[test]
fn an_index_opened_without_a_rebuild_still_searches() {
    let fixture = fixture("ligpit-search-reopen");
    add_document(
        &fixture,
        "Inbox/kept-paper.pdf",
        b"kept bytes",
        "passport kept safely",
    );
    let (db, _) = rebuild(&fixture);
    drop(db);
    let reopened = Db::open(&fixture.app_data).expect("reopen index");
    let answer = search::search(&reopened, "passport").expect("search after reopen");
    assert_eq!(answer.total, 1);
    assert_eq!(answer.hits[0].filename, "kept-paper.pdf");
    assert_eq!(answer.correction, None);
}

#[test]
fn a_word_that_is_already_right_is_never_swapped_for_a_close_one() {
    let fixture = fixture("ligpit-search-keep-right-word");
    for (name, text) in [
        ("a.pdf", "fennel tea with a long warranty"),
        ("b.pdf", "kennel hire with a long warranty"),
        ("c.pdf", "kennel hire again"),
    ] {
        add_document(
            &fixture,
            &format!("Warranties/2026/{name}"),
            name.as_bytes(),
            text,
        );
    }
    let (db, _) = rebuild(&fixture);
    for (typed, used) in [
        ("fennel warrenty", "fennel warranty"),
        ("fenn warrenty", "fenn warranty"),
    ] {
        let answer = search::search(&db, typed).expect("search");
        assert_eq!(answer.total, 1, "{typed}: {answer:?}");
        assert_eq!(answer.hits[0].filename, "a.pdf");
        assert_eq!(answer.correction.expect("correction").used, used);
    }
}

#[cfg(debug_assertions)]
#[test]
fn vocabulary_is_cached_until_the_index_changes() {
    let fixture = fixture("ligpit-search-vocab-cache");
    let sha = add_document(
        &fixture,
        "Warranties/2026/page.pdf",
        b"cached vocab bytes",
        "fennel tea",
    );
    let (db, _) = rebuild(&fixture);
    search::testing::reset_vocabulary_loads();
    let first = search::search(&db, "Fenel").expect("first correction");
    assert_eq!(
        first.correction.as_ref().map(|item| item.used.as_str()),
        Some("fennel")
    );
    assert_eq!(search::testing::vocabulary_loads(), 1);
    let second = search::search(&db, "fenel").expect("second correction");
    assert_eq!(
        second.correction.as_ref().map(|item| item.used.as_str()),
        Some("fennel")
    );
    assert_eq!(
        search::testing::vocabulary_loads(),
        1,
        "an unchanged index reuses the word list"
    );

    db.complete_ocr_hash(&sha, "done", Some("mock"), "coriander")
        .expect("replace reading");
    let changed = search::search(&db, "Fenel").expect("search after reading change");
    assert_eq!(changed.total, 0);
    assert_eq!(
        search::testing::vocabulary_loads(),
        2,
        "new reading text changes the word list"
    );

    add_document(
        &fixture,
        "Warranties/2026/cinnamon.pdf",
        b"reconciled bytes",
        "cinnamon sticks",
    );
    vault::reconcile_index(&fixture.vault, &db).expect("reconcile new doc");
    let reconciled = search::search(&db, "cinamon").expect("correction after reconcile");
    assert_eq!(
        reconciled
            .correction
            .as_ref()
            .map(|item| item.used.as_str()),
        Some("cinnamon")
    );
    assert_eq!(
        search::testing::vocabulary_loads(),
        3,
        "a changed folder digest reloads the word list"
    );
}

#[test]
fn rebuilding_the_index_drops_stale_correction_words() {
    let fixture = fixture("ligpit-search-vocab-rebuild");
    add_document(
        &fixture,
        "Warranties/2026/old.pdf",
        b"old rebuild bytes",
        "fennel tea",
    );
    let db = Db::open(&fixture.app_data).expect("db open");
    vault::rebuild_index(&fixture.vault, &db).expect("initial rebuild");
    let first = search::search(&db, "fenel").expect("first typo");
    assert_eq!(
        first.correction.as_ref().map(|item| item.used.as_str()),
        Some("fennel"),
        "old word must be corrected before the rebuild"
    );

    std::fs::remove_file(fixture.vault.join("Warranties/2026/old.pdf")).expect("remove old paper");
    add_document(
        &fixture,
        "Warranties/2026/new.pdf",
        b"new rebuild bytes",
        "coriander sticks",
    );
    vault::rebuild_index(&fixture.vault, &db).expect("rebuild changed disk");

    let new_typo = search::search(&db, "corainder").expect("typo of new word");
    assert_eq!(
        new_typo.correction.as_ref().map(|item| item.used.as_str()),
        Some("coriander"),
        "a new word must be corrected after rebuilding the index: {new_typo:?}"
    );
    let removed_typo = search::search(&db, "fenel").expect("typo of removed word");
    assert_eq!(removed_typo.total, 0);
    assert_eq!(
        removed_typo.correction, None,
        "a removed word must not be corrected after rebuilding the index: {removed_typo:?}"
    );
}

#[test]
fn papers_dated_on_either_end_of_a_range_are_found() {
    let fixture = fixture("ligpit-search-edges");
    for (name, date) in [("first", "2026-03-01"), ("last", "2026-03-31")] {
        let rel = format!("Receipts/2026/{name}.pdf");
        let hash = add_document(&fixture, &rel, name.as_bytes(), "acme hardware");
        let mut record = metadata_for(&hash, &rel);
        record.date = Some(date.to_string());
        metadata::write_metadata(&fixture.vault, &record).expect("metadata");
    }
    let (db, _) = rebuild(&fixture);
    let (from, to) = (Some("2026-03-01"), Some("2026-03-31"));
    for words in ["", "acme"] {
        let narrowed = search::search_page(&db, search::SearchQuery::new(words).dates(from, to))
            .expect("narrowed");
        assert_eq!(
            (narrowed.total, narrowed.hits.len()),
            (2, 2),
            "dates, words {words:?}"
        );
        let typed = search::search_page(&db, search::SearchQuery::new(words).typed_dates(from, to))
            .expect("typed");
        assert_eq!(
            (typed.total, typed.hits.len()),
            (2, 2),
            "typed, words {words:?}"
        );
    }
}
