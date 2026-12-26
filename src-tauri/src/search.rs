//! Safe FTS5 search over file names and OCR text.

use crate::db::{self, Db, DbError};
use regex::RegexBuilder;
use rusqlite::types::Value;
use rusqlite::{params, Connection};
use std::collections::{HashMap, HashSet};
use std::ops::Deref;
use std::sync::Arc;
use unicode_normalization::UnicodeNormalization;

/// Internal markers inserted by FTS5 `snippet()` and converted to safe
/// `<mark>` tags only after every piece of document text is escaped.
pub const HIGHLIGHT_OPEN_MARKER: char = '\u{1}';
pub const HIGHLIGHT_CLOSE_MARKER: char = '\u{2}';
const ELLIPSIS: &str = "…";
/// The number of hits one search returns when the caller does not choose.
pub const DEFAULT_LIMIT: usize = 30;
/// The largest page a caller may ask for in one search.
pub const MAX_LIMIT: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchSource {
    Name,
    Text,
    NameAndText,
}

/// How far reading a paper got, known from the index alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadingState {
    Waiting,
    Reading,
    Done,
    CouldNotRead,
}

impl ReadingState {
    pub(crate) fn from_db(value: &str) -> Self {
        match value {
            "queued" | "waiting" => ReadingState::Waiting,
            "running" => ReadingState::Reading,
            "done" | "partial" | "no_text" => ReadingState::Done,
            "failed" | "needs_password" | "unsupported" => ReadingState::CouldNotRead,
            _ => ReadingState::Waiting,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ReadingState::Waiting => "waiting",
            ReadingState::Reading => "reading",
            ReadingState::Done => "done",
            ReadingState::CouldNotRead => "couldNotRead",
        }
    }
}

fn is_missing_from_index(bytes: i64, mtime_ms: i64) -> bool {
    bytes <= 0 && mtime_ms <= 0
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub file_id: i64,
    pub sha256: String,
    pub vault_rel_path: String,
    pub filename: String,
    pub shelf: Option<String>,
    pub year: Option<i32>,
    pub date: Option<String>,
    pub snippet: String,
    pub matched_in: MatchSource,
    pub name_match: bool,
    pub reading_state: ReadingState,
    pub missing: bool,
}

/// A spelling that was tried instead of the literal words, because they found nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchCorrection {
    pub typed: String,
    pub used: String,
}

/// The true number of matching papers in each part of the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SearchGroups {
    pub dated: usize,
    pub names: usize,
    pub words: usize,
}

/// The answer to one question: the true number of matching papers and the
/// part of them the caller asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchAnswer {
    pub total: usize,
    pub groups: SearchGroups,
    pub hits: Vec<SearchHit>,
    pub correction: Option<SearchCorrection>,
}

impl Deref for SearchAnswer {
    type Target = [SearchHit];

    fn deref(&self) -> &[SearchHit] {
        &self.hits
    }
}

/// One search question, including which part of the answer is wanted.
#[derive(Debug, Clone)]
pub struct SearchQuery<'a> {
    pub query: &'a str,
    pub from: Option<&'a str>,
    pub to: Option<&'a str>,
    pub typed_from: Option<&'a str>,
    pub typed_to: Option<&'a str>,
    pub limit: usize,
    pub offset: usize,
}

impl<'a> SearchQuery<'a> {
    pub fn new(query: &'a str) -> Self {
        Self {
            query,
            from: None,
            to: None,
            typed_from: None,
            typed_to: None,
            limit: DEFAULT_LIMIT,
            offset: 0,
        }
    }

    pub fn page(mut self, limit: usize, offset: usize) -> Self {
        self.limit = limit.min(MAX_LIMIT);
        self.offset = offset;
        self
    }

    /// Restricts the search to papers whose saved date falls in this range.
    pub fn dates(mut self, from: Option<&'a str>, to: Option<&'a str>) -> Self {
        self.from = from;
        self.to = to;
        self
    }

    /// Adds papers whose saved date falls in the range the typed date stands for.
    pub fn typed_dates(mut self, from: Option<&'a str>, to: Option<&'a str>) -> Self {
        self.typed_from = from;
        self.typed_to = to;
        self
    }
}

#[derive(Debug, Clone, Default)]
struct DateFilter {
    from: Option<String>,
    to: Option<String>,
}

impl DateFilter {
    fn parse(from: Option<&str>, to: Option<&str>) -> Result<Self, ()> {
        let clean = |value: Option<&str>| {
            value
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_string)
        };
        let from = clean(from);
        let to = clean(to);
        for value in [from.as_deref(), to.as_deref()].into_iter().flatten() {
            if !crate::metadata::is_valid_date(value) {
                return Err(());
            }
        }
        if let (Some(from), Some(to)) = (from.as_deref(), to.as_deref()) {
            if from > to {
                return Err(());
            }
        }
        Ok(Self { from, to })
    }

    fn is_empty(&self) -> bool {
        self.from.is_none() && self.to.is_none()
    }

    fn intersect(&self, other: &DateFilter) -> DateFilter {
        let from = match (self.from.as_deref(), other.from.as_deref()) {
            (Some(left), Some(right)) => Some(if left >= right { left } else { right }.to_string()),
            (Some(value), None) | (None, Some(value)) => Some(value.to_string()),
            (None, None) => None,
        };
        let to = match (self.to.as_deref(), other.to.as_deref()) {
            (Some(left), Some(right)) => Some(if left <= right { left } else { right }.to_string()),
            (Some(value), None) | (None, Some(value)) => Some(value.to_string()),
            (None, None) => None,
        };
        DateFilter { from, to }
    }
}

fn empty_answer() -> SearchAnswer {
    SearchAnswer {
        total: 0,
        groups: SearchGroups::default(),
        hits: Vec::new(),
        correction: None,
    }
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            HIGHLIGHT_OPEN_MARKER | HIGHLIGHT_CLOSE_MARKER => out.push('\u{FFFD}'),
            other => out.push(other),
        }
    }
    out
}

/// Escapes all document text in a raw FTS5 snippet and lets only our own
/// internal highlight markers become `<mark>` and `</mark>` tags.
pub fn escape_snippet(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 16);
    for ch in raw.chars() {
        match ch {
            HIGHLIGHT_OPEN_MARKER => out.push_str("<mark>"),
            HIGHLIGHT_CLOSE_MARKER => out.push_str("</mark>"),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

fn sanitize_fts_text(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            HIGHLIGHT_OPEN_MARKER | HIGHLIGHT_CLOSE_MARKER | '\0' => '\u{FFFD}',
            other => other,
        })
        .collect()
}

/// Refreshes the search words for one index row. Only QR pictures open their
/// saved record; other rows use their file name without reading any record.
pub fn refresh_qr_search_row(root: &std::path::Path, db: &Db, id: i64) -> Result<(), DbError> {
    let Some(row) = db.file_by_id(id)? else {
        return Ok(());
    };
    let extra = if crate::qr::is_qr_rel_path(&row.vault_rel_path) {
        match crate::qr::read_record(root, &row.sha256) {
            Ok(Some(record)) => Some(qr_record_search_text(&record)),
            _ => None,
        }
    } else {
        None
    };
    let base = basename(&row.vault_rel_path);
    let name = match extra {
        Some(extra) if !extra.is_empty() => format!("{base} {extra}"),
        _ => base.to_string(),
    };
    db.set_search_name_if_changed(row.id, &name)?;
    Ok(())
}

/// Refreshes the searchable words of filed QR pictures from their saved
/// records: labels, kind and masked safe details. Never includes secrets.
/// Damaged or newer records are skipped, leaving the picture findable by name.
/// Run this once when opening or rebuilding a Vault, never during search.
pub fn refresh_qr_search(root: &std::path::Path, db: &Db) -> Result<(), DbError> {
    let rows = db.files_for_qr_prefix()?;
    if !rows
        .iter()
        .any(|row| crate::qr::is_qr_rel_path(&row.vault_rel_path))
    {
        return Ok(());
    }
    let stamps = db.qr_record_stamps()?;
    let mut record_text: HashMap<String, Option<String>> = HashMap::new();
    let mut updates: Vec<db::QrRecordStamp> = Vec::new();
    for row in rows {
        if !crate::qr::is_qr_rel_path(&row.vault_rel_path) {
            continue;
        }
        let text = match record_text.get(&row.sha256) {
            Some(text) => text.clone(),
            None => {
                let record_path = crate::qr::record_path(root, &row.sha256);
                let fingerprint = std::fs::symlink_metadata(&record_path)
                    .ok()
                    .filter(|meta| meta.is_file() && !meta.file_type().is_symlink())
                    .and_then(|meta| {
                        let modified = meta.modified().ok()?;
                        let duration = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
                        Some((
                            duration.as_nanos().min(i64::MAX as u128) as i64,
                            meta.len() as i64,
                        ))
                    });
                let text = if let (Some(stamp), Some((mtime, size))) =
                    (stamps.get(&row.sha256), fingerprint)
                {
                    if stamp.mtime_ns == mtime && stamp.size == size {
                        Some(stamp.search_text.clone())
                    } else {
                        read_qr_search_text(root, &row.sha256, &mut updates)
                    }
                } else {
                    read_qr_search_text(root, &row.sha256, &mut updates)
                };
                record_text.insert(row.sha256.clone(), text.clone());
                text
            }
        };
        let base = basename(&row.vault_rel_path);
        let name = match text {
            Some(extra) if !extra.is_empty() => format!("{base} {extra}"),
            _ => base.to_string(),
        };
        db.set_search_name_if_changed(row.id, &name)?;
    }
    if !updates.is_empty() {
        db.write_qr_record_stamps_batch(&updates)?;
    }
    Ok(())
}

fn read_qr_search_text(
    root: &std::path::Path,
    sha256: &str,
    updates: &mut Vec<db::QrRecordStamp>,
) -> Option<String> {
    let record_path = crate::qr::record_path(root, sha256);
    let meta = std::fs::symlink_metadata(&record_path).ok()?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return None;
    }
    let record = match crate::qr::read_record(root, sha256) {
        Ok(Some(record)) => record,
        _ => return None,
    };
    let search_text = qr_record_search_text(&record);
    let modified = meta.modified().ok()?;
    let duration = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    updates.push(db::QrRecordStamp {
        sha256: sha256.to_string(),
        mtime_ns: duration.as_nanos().min(i64::MAX as u128) as i64,
        size: meta.len() as i64,
        search_text: search_text.clone(),
    });
    Some(search_text)
}

pub(crate) fn qr_record_search_text(record: &crate::qr::QrRecord) -> String {
    let mut parts = Vec::new();
    if let Some(label) = &record.person_label {
        parts.push(label.clone());
    }
    if let Some(label) = &record.app_label {
        parts.push(label.clone());
    }
    parts.push(record.kind.display_name().to_string());
    parts.push(record.kind.as_str().to_string());
    parts.extend(record.masked_details.iter().cloned());
    if let Some(amount) = &record.marks.fixed_amount {
        parts.push(amount.amount.clone());
        if let Some(currency) = &amount.currency {
            parts.push(currency.clone());
        }
    }
    if let Some(expiry) = &record.marks.expiry {
        parts.push(expiry.clone());
    }
    parts.join(" ")
}

fn basename(rel_path: &str) -> &str {
    rel_path.rsplit('/').next().unwrap_or(rel_path)
}

fn escape_like(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            other => out.push(other),
        }
    }
    out
}

fn highlight_escaped(text: &str, query: &str) -> String {
    if query.is_empty() {
        return escape_html(text);
    }
    let pattern = regex::escape(query);
    let Ok(regex) = RegexBuilder::new(&pattern).case_insensitive(true).build() else {
        return escape_html(text);
    };
    match regex.find(text) {
        Some(found) => {
            let mut out = String::new();
            out.push_str(&escape_html(&text[..found.start()]));
            out.push_str("<mark>");
            out.push_str(&escape_html(found.as_str()));
            out.push_str("</mark>");
            out.push_str(&escape_html(&text[found.end()..]));
            out
        }
        None => escape_html(text),
    }
}

fn matched_source(raw_name_snippet: &str, raw_ocr_snippet: &str) -> (MatchSource, bool) {
    let name_match = raw_name_snippet.contains(HIGHLIGHT_OPEN_MARKER);
    let text_match = raw_ocr_snippet.contains(HIGHLIGHT_OPEN_MARKER);
    let source = match (name_match, text_match) {
        (true, true) => MatchSource::NameAndText,
        (true, false) => MatchSource::Name,
        (false, true) => MatchSource::Text,
        (false, false) => MatchSource::Text,
    };
    (source, name_match)
}

struct FallbackRecord {
    file_id: i64,
    sha256: String,
    vault_rel_path: String,
    filename: String,
    shelf: Option<String>,
    year: Option<i32>,
    date: Option<String>,
    ocr_state: String,
    bytes: i64,
    mtime_ms: i64,
}

impl FallbackRecord {
    fn to_hit(&self, trimmed: &str) -> SearchHit {
        let snippet = highlight_escaped(&crate::paths::display_safe(&self.filename), trimmed);
        SearchHit {
            file_id: self.file_id,
            sha256: self.sha256.clone(),
            vault_rel_path: self.vault_rel_path.clone(),
            filename: self.filename.clone(),
            shelf: self.shelf.clone(),
            year: self.year,
            date: self.date.clone(),
            snippet,
            matched_in: MatchSource::Name,
            name_match: true,
            reading_state: ReadingState::from_db(&self.ocr_state),
            missing: is_missing_from_index(self.bytes, self.mtime_ms),
        }
    }
}

fn collect_fallback(
    conn: &Connection,
    trimmed: &str,
    filter: &DateFilter,
) -> Result<Vec<FallbackRecord>, DbError> {
    let pattern = format!("%{}%", escape_like(trimmed));
    let sql =
        "SELECT id, sha256, vault_rel_path, shelf, year, date_text, ocr_state, bytes, mtime_ms
               FROM files
               WHERE LOWER(vault_rel_path) LIKE LOWER(?1) ESCAPE '\\'
                 AND (?2 IS NULL OR date_text >= ?2)
                 AND (?3 IS NULL OR date_text <= ?3)
               ORDER BY vault_rel_path";
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(
        params![pattern, filter.from.as_deref(), filter.to.as_deref()],
        |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<i32>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
            ))
        },
    )?;
    let needle = trimmed.to_lowercase();
    let mut matched = Vec::new();
    for row in rows {
        let (file_id, sha256, vault_rel_path, shelf, year, date, ocr_state, bytes, mtime_ms) = row?;
        let filename = basename(&vault_rel_path).to_string();
        if !filename.to_lowercase().contains(&needle) {
            continue;
        }
        matched.push(FallbackRecord {
            file_id,
            sha256,
            vault_rel_path,
            filename,
            shelf,
            year,
            date,
            ocr_state,
            bytes,
            mtime_ms,
        });
    }
    Ok(matched)
}

fn search_fallback(
    conn: &Connection,
    trimmed: &str,
    filter: &DateFilter,
    limit: usize,
    offset: usize,
) -> Result<SearchAnswer, DbError> {
    let matched = collect_fallback(conn, trimmed, filter)?;
    let total = matched.len();
    let hits = if limit > 0 {
        matched
            .iter()
            .skip(offset)
            .take(limit)
            .map(|record| record.to_hit(trimmed))
            .collect()
    } else {
        Vec::new()
    };
    Ok(SearchAnswer {
        total,
        groups: SearchGroups {
            dated: 0,
            names: total,
            words: 0,
        },
        hits,
        correction: None,
    })
}

fn count_fts(conn: &Connection, match_query: &str, filter: &DateFilter) -> Result<usize, DbError> {
    let sql = "SELECT COUNT(*)
               FROM files_fts
               JOIN files f ON f.id = CAST(files_fts.file_id AS INTEGER)
               WHERE files_fts MATCH ?1
                 AND (?2 IS NULL OR f.date_text >= ?2)
                 AND (?3 IS NULL OR f.date_text <= ?3)";
    let count: i64 = conn.query_row(
        sql,
        params![match_query, filter.from.as_deref(), filter.to.as_deref()],
        |row| row.get(0),
    )?;
    Ok(usize::try_from(count).unwrap_or(0))
}

fn fts_hit_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SearchHit> {
    let file_id: i64 = row.get(0)?;
    let sha256: String = row.get(1)?;
    let vault_rel_path: String = row.get(2)?;
    let shelf: Option<String> = row.get(3)?;
    let year: Option<i32> = row.get(4)?;
    let date: Option<String> = row.get(5)?;
    let ocr_state: String = row.get(6)?;
    let bytes: i64 = row.get(7)?;
    let mtime_ms: i64 = row.get(8)?;
    let raw_snippet: Option<String> = row.get(9)?;
    let raw_name_snippet: Option<String> = row.get(10)?;
    let raw_snippet = raw_snippet.unwrap_or_default();
    let raw_name_snippet = raw_name_snippet.unwrap_or_default();
    let filename = basename(&vault_rel_path).to_string();
    let (matched_in, name_match) = matched_source(&raw_name_snippet, &raw_snippet);
    Ok(SearchHit {
        file_id,
        sha256,
        vault_rel_path,
        filename,
        shelf,
        year,
        date,
        snippet: escape_snippet(&raw_snippet),
        matched_in,
        name_match,
        reading_state: ReadingState::from_db(&ocr_state),
        missing: is_missing_from_index(bytes, mtime_ms),
    })
}

fn fetch_fts(
    conn: &Connection,
    match_query: &str,
    exclude_exact: Option<&str>,
    filter: &DateFilter,
    limit: usize,
    offset: usize,
) -> Result<Vec<SearchHit>, DbError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let open = HIGHLIGHT_OPEN_MARKER.to_string();
    let close = HIGHLIGHT_CLOSE_MARKER.to_string();
    let base = "SELECT f.id, f.sha256, f.vault_rel_path, f.shelf, f.year, f.date_text,
                      f.ocr_state, f.bytes, f.mtime_ms,
                      snippet(files_fts, 2, ?1, ?2, ?3, 14),
                      snippet(files_fts, 1, ?1, ?2, ?3, 14),
                      bm25(files_fts, 0.0, 4.0, 1.0) AS score
               FROM files_fts
               JOIN files f ON f.id = CAST(files_fts.file_id AS INTEGER)
               WHERE files_fts MATCH ?4
                 AND (?5 IS NULL OR f.date_text >= ?5)
                 AND (?6 IS NULL OR f.date_text <= ?6)";
    let sql = match exclude_exact {
        Some(_) => format!(
            "{base}
             AND f.id NOT IN (
                 SELECT CAST(file_id AS INTEGER) FROM files_fts WHERE files_fts MATCH ?7
             )
             ORDER BY score, f.vault_rel_path
             LIMIT ?8 OFFSET ?9"
        ),
        None => format!(
            "{base}
             ORDER BY score, f.vault_rel_path
             LIMIT ?7 OFFSET ?8"
        ),
    };
    let mut stmt = conn.prepare(&sql)?;
    let mut hits = Vec::new();
    if let Some(exact) = exclude_exact {
        let rows = stmt.query_map(
            params![
                open,
                close,
                ELLIPSIS,
                match_query,
                filter.from.as_deref(),
                filter.to.as_deref(),
                exact,
                limit as i64,
                offset as i64
            ],
            fts_hit_from_row,
        )?;
        for row in rows {
            hits.push(row?);
        }
    } else {
        let rows = stmt.query_map(
            params![
                open,
                close,
                ELLIPSIS,
                match_query,
                filter.from.as_deref(),
                filter.to.as_deref(),
                limit as i64,
                offset as i64
            ],
            fts_hit_from_row,
        )?;
        for row in rows {
            hits.push(row?);
        }
    }
    Ok(hits)
}

fn fts_page_ids(
    conn: &Connection,
    match_query: &str,
    filter: &DateFilter,
) -> Result<Vec<i64>, DbError> {
    let sql = "SELECT CAST(files_fts.file_id AS INTEGER)
               FROM files_fts
               JOIN files f ON f.id = CAST(files_fts.file_id AS INTEGER)
               WHERE files_fts MATCH ?1
                 AND (?2 IS NULL OR f.date_text >= ?2)
                 AND (?3 IS NULL OR f.date_text <= ?3)
               ORDER BY bm25(files_fts, 0.0, 4.0, 1.0), f.vault_rel_path";
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(
        params![match_query, filter.from.as_deref(), filter.to.as_deref()],
        |row| row.get::<_, i64>(0),
    )?;
    let mut ids = Vec::new();
    for row in rows {
        ids.push(row?);
    }
    Ok(ids)
}

fn fetch_fts_by_ids(
    conn: &Connection,
    match_query: &str,
    ids: &[i64],
) -> Result<Vec<SearchHit>, DbError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = (0..ids.len())
        .map(|index| format!("?{}", index + 5))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT f.id, f.sha256, f.vault_rel_path, f.shelf, f.year, f.date_text,
                f.ocr_state, f.bytes, f.mtime_ms,
                snippet(files_fts, 2, ?1, ?2, ?3, 14),
                snippet(files_fts, 1, ?1, ?2, ?3, 14),
                bm25(files_fts, 0.0, 4.0, 1.0) AS score
         FROM files_fts
         JOIN files f ON f.id = CAST(files_fts.file_id AS INTEGER)
         WHERE files_fts MATCH ?4
           AND f.id IN ({placeholders})
         ORDER BY score, f.vault_rel_path"
    );
    let mut values = vec![
        Value::Text(HIGHLIGHT_OPEN_MARKER.to_string()),
        Value::Text(HIGHLIGHT_CLOSE_MARKER.to_string()),
        Value::Text(ELLIPSIS.to_string()),
        Value::Text(match_query.to_string()),
    ];
    values.extend(ids.iter().map(|id| Value::Integer(*id)));
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(values), fts_hit_from_row)?;
    let mut by_id = HashMap::new();
    for row in rows {
        let hit = row?;
        by_id.insert(hit.file_id, hit);
    }
    let mut hits = Vec::new();
    for id in ids {
        if let Some(hit) = by_id.remove(id) {
            hits.push(hit);
        }
    }
    Ok(hits)
}

fn quoted_term(term: &str, prefix: bool) -> String {
    let escaped = term.replace('"', "\"\"");
    if prefix {
        format!("\"{escaped}\"*")
    } else {
        format!("\"{escaped}\"")
    }
}

fn quoted_terms(terms: &[&str], prefix: bool) -> String {
    terms
        .iter()
        .map(|term| quoted_term(term, prefix))
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn column_terms(column: &str, terms: &[&str], prefix: bool) -> String {
    terms
        .iter()
        .map(|term| format!("{column} : {}", quoted_term(term, prefix)))
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn opt_text(value: Option<&str>) -> Value {
    match value {
        Some(text) => Value::Text(text.to_string()),
        None => Value::Null,
    }
}

fn count_fts_category(
    conn: &Connection,
    match_query: &str,
    filter: &DateFilter,
    typed: &DateFilter,
    exclusions: &[&str],
) -> Result<usize, DbError> {
    let mut sql = String::from(
        "SELECT COUNT(*)
         FROM files_fts
         JOIN files f ON f.id = CAST(files_fts.file_id AS INTEGER)
         WHERE files_fts MATCH ?1
           AND (?2 IS NULL OR f.date_text >= ?2)
           AND (?3 IS NULL OR f.date_text <= ?3)
           AND (?4 = 0 OR NOT (f.date_text IS NOT NULL
                AND (?5 IS NULL OR f.date_text >= ?5)
                AND (?6 IS NULL OR f.date_text <= ?6)))",
    );
    let mut values = vec![
        Value::Text(match_query.to_string()),
        opt_text(filter.from.as_deref()),
        opt_text(filter.to.as_deref()),
        Value::Integer(i64::from(!typed.is_empty())),
        opt_text(typed.from.as_deref()),
        opt_text(typed.to.as_deref()),
    ];
    let mut next = 7;
    for excluded in exclusions {
        sql.push_str(&format!(
            " AND f.id NOT IN (SELECT CAST(file_id AS INTEGER) FROM files_fts WHERE files_fts MATCH ?{next})"
        ));
        values.push(Value::Text((*excluded).to_string()));
        next += 1;
    }
    let count: i64 = conn.query_row(&sql, rusqlite::params_from_iter(values), |row| row.get(0))?;
    Ok(usize::try_from(count).unwrap_or(0))
}

#[allow(clippy::too_many_arguments)]
fn fetch_fts_category(
    conn: &Connection,
    match_query: &str,
    exclusions: &[&str],
    filter: &DateFilter,
    typed: &DateFilter,
    limit: usize,
    offset: usize,
) -> Result<Vec<SearchHit>, DbError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let mut sql = String::from(
        "SELECT f.id, f.sha256, f.vault_rel_path, f.shelf, f.year, f.date_text,
                f.ocr_state, f.bytes, f.mtime_ms,
                snippet(files_fts, 2, ?1, ?2, ?3, 14),
                snippet(files_fts, 1, ?1, ?2, ?3, 14),
                bm25(files_fts, 0.0, 4.0, 1.0) AS score
         FROM files_fts
         JOIN files f ON f.id = CAST(files_fts.file_id AS INTEGER)
         WHERE files_fts MATCH ?4
           AND (?5 IS NULL OR f.date_text >= ?5)
           AND (?6 IS NULL OR f.date_text <= ?6)
           AND (?7 = 0 OR NOT (f.date_text IS NOT NULL
                AND (?8 IS NULL OR f.date_text >= ?8)
                AND (?9 IS NULL OR f.date_text <= ?9)))",
    );
    let mut values = vec![
        Value::Text(HIGHLIGHT_OPEN_MARKER.to_string()),
        Value::Text(HIGHLIGHT_CLOSE_MARKER.to_string()),
        Value::Text(ELLIPSIS.to_string()),
        Value::Text(match_query.to_string()),
        opt_text(filter.from.as_deref()),
        opt_text(filter.to.as_deref()),
        Value::Integer(i64::from(!typed.is_empty())),
        opt_text(typed.from.as_deref()),
        opt_text(typed.to.as_deref()),
    ];
    let mut next = 10;
    for excluded in exclusions {
        sql.push_str(&format!(
            " AND f.id NOT IN (SELECT CAST(file_id AS INTEGER) FROM files_fts WHERE files_fts MATCH ?{next})"
        ));
        values.push(Value::Text((*excluded).to_string()));
        next += 1;
    }
    sql.push_str(&format!(
        " ORDER BY score, f.vault_rel_path LIMIT ?{next} OFFSET ?{}",
        next + 1
    ));
    values.push(Value::Integer(limit as i64));
    values.push(Value::Integer(offset as i64));
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(values), fts_hit_from_row)?;
    let mut hits = Vec::new();
    for row in rows {
        hits.push(row?);
    }
    Ok(hits)
}

fn count_dated(
    conn: &Connection,
    filter: &DateFilter,
    typed: &DateFilter,
) -> Result<usize, DbError> {
    if typed.is_empty() {
        return Ok(0);
    }
    let sql = "SELECT COUNT(*)
               FROM files f
               WHERE (?1 IS NULL OR f.date_text >= ?1)
                 AND (?2 IS NULL OR f.date_text <= ?2)
                 AND f.date_text IS NOT NULL
                 AND (?3 IS NULL OR f.date_text >= ?3)
                 AND (?4 IS NULL OR f.date_text <= ?4)";
    let count: i64 = conn.query_row(
        sql,
        params![
            filter.from.as_deref(),
            filter.to.as_deref(),
            typed.from.as_deref(),
            typed.to.as_deref()
        ],
        |row| row.get(0),
    )?;
    Ok(usize::try_from(count).unwrap_or(0))
}

fn fetch_dated(
    conn: &Connection,
    filter: &DateFilter,
    typed: &DateFilter,
    limit: usize,
    offset: usize,
) -> Result<Vec<SearchHit>, DbError> {
    if limit == 0 || typed.is_empty() {
        return Ok(Vec::new());
    }
    let sql = "SELECT f.id, f.sha256, f.vault_rel_path, f.shelf, f.year, f.date_text,
                      f.ocr_state, f.bytes, f.mtime_ms
               FROM files f
               WHERE (?1 IS NULL OR f.date_text >= ?1)
                 AND (?2 IS NULL OR f.date_text <= ?2)
                 AND f.date_text IS NOT NULL
                 AND (?3 IS NULL OR f.date_text >= ?3)
                 AND (?4 IS NULL OR f.date_text <= ?4)
               ORDER BY f.date_text DESC, f.vault_rel_path ASC
               LIMIT ?5 OFFSET ?6";
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(
        params![
            filter.from.as_deref(),
            filter.to.as_deref(),
            typed.from.as_deref(),
            typed.to.as_deref(),
            limit as i64,
            offset as i64
        ],
        |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<i32>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
            ))
        },
    )?;
    let mut hits = Vec::new();
    for row in rows {
        let (file_id, sha256, vault_rel_path, shelf, year, date, ocr_state, bytes, mtime_ms) = row?;
        let filename = basename(&vault_rel_path).to_string();
        hits.push(SearchHit {
            file_id,
            sha256,
            vault_rel_path,
            filename,
            shelf,
            year,
            date,
            snippet: String::new(),
            matched_in: MatchSource::Text,
            name_match: false,
            reading_state: ReadingState::from_db(&ocr_state),
            missing: is_missing_from_index(bytes, mtime_ms),
        });
    }
    Ok(hits)
}

fn search_terms(
    conn: &Connection,
    terms: &[&str],
    filter: &DateFilter,
    typed: &DateFilter,
    limit: usize,
    offset: usize,
) -> Result<SearchAnswer, DbError> {
    let exact_general = quoted_terms(terms, false);
    let prefix_general = quoted_terms(terms, true);
    let exact_name = column_terms("name", terms, false);
    let prefix_name = column_terms("name", terms, true);
    let exact_name_match = format!("({exact_name}) AND ({exact_general})");
    let prefix_name_match = format!("({prefix_name}) AND ({prefix_general})");

    let dated_total = count_dated(conn, filter, typed)?;
    let name_exact_total = count_fts_category(conn, &exact_name, filter, typed, &[])?;
    let name_prefix_total =
        count_fts_category(conn, &prefix_name, filter, typed, &[exact_name.as_str()])?;
    let page_exact_total =
        count_fts_category(conn, &exact_general, filter, typed, &[prefix_name.as_str()])?;
    let page_prefix_total = count_fts_category(
        conn,
        &prefix_general,
        filter,
        typed,
        &[exact_general.as_str(), prefix_name.as_str()],
    )?;
    let names_total = name_exact_total + name_prefix_total;
    let words_total = page_exact_total + page_prefix_total;
    let total = dated_total + names_total + words_total;

    let mut hits = Vec::new();
    if limit > 0 && offset < total {
        let mut skip = offset;
        let mut remaining = limit;
        if skip < dated_total && remaining > 0 {
            let take = remaining.min(dated_total - skip);
            let dated = fetch_dated(conn, filter, typed, take, skip)?;
            remaining = remaining.saturating_sub(dated.len());
            hits.extend(dated);
            skip = 0;
        } else {
            skip = skip.saturating_sub(dated_total);
        }
        let no_exclusions: [&str; 0] = [];
        let no_exact_name: [&str; 1] = [exact_name.as_str()];
        let no_name_prefix: [&str; 1] = [prefix_name.as_str()];
        let no_page_exact_or_name: [&str; 2] = [exact_general.as_str(), prefix_name.as_str()];
        let categories: [(usize, &str, &[&str]); 4] = [
            (name_exact_total, exact_name_match.as_str(), &no_exclusions),
            (
                name_prefix_total,
                prefix_name_match.as_str(),
                &no_exact_name,
            ),
            (page_exact_total, exact_general.as_str(), &no_name_prefix),
            (
                page_prefix_total,
                prefix_general.as_str(),
                &no_page_exact_or_name,
            ),
        ];
        for (count, match_query, exclusions) in categories {
            if remaining == 0 {
                break;
            }
            if skip >= count {
                skip -= count;
                continue;
            }
            let take = remaining.min(count - skip);
            let fetched =
                fetch_fts_category(conn, match_query, exclusions, filter, typed, take, skip)?;
            remaining = remaining.saturating_sub(fetched.len());
            hits.extend(fetched);
            skip = 0;
        }
    }
    Ok(SearchAnswer {
        total,
        groups: SearchGroups {
            dated: dated_total,
            names: names_total,
            words: words_total,
        },
        hits,
        correction: None,
    })
}

fn search_two_letter(
    conn: &Connection,
    trimmed: &str,
    filter: &DateFilter,
    limit: usize,
    offset: usize,
) -> Result<SearchAnswer, DbError> {
    let name_matches = collect_fallback(conn, trimmed, filter)?;
    let name_total = name_matches.len();
    let escaped = trimmed.replace('"', "\"\"");
    let match_query = format!("ocr_text : \"{escaped}\"");
    let name_ids: HashSet<i64> = name_matches.iter().map(|record| record.file_id).collect();
    let (page_total, page_ids) = if name_ids.is_empty() {
        (count_fts(conn, &match_query, filter)?, None)
    } else {
        let filtered: Vec<i64> = fts_page_ids(conn, &match_query, filter)?
            .into_iter()
            .filter(|id| !name_ids.contains(id))
            .collect();
        let total = filtered.len();
        (total, Some(filtered))
    };
    let total = name_total + page_total;
    let mut hits = Vec::new();
    if limit > 0 && offset < total {
        if offset < name_total {
            let take = limit.min(name_total - offset);
            for record in name_matches.iter().skip(offset).take(take) {
                hits.push(record.to_hit(trimmed));
            }
        }
        let remaining = limit.saturating_sub(hits.len());
        if remaining > 0 {
            let page_offset = offset.saturating_sub(name_total);
            if page_offset < page_total {
                if let Some(ids) = &page_ids {
                    let page: Vec<i64> = ids
                        .iter()
                        .copied()
                        .skip(page_offset)
                        .take(remaining)
                        .collect();
                    hits.extend(fetch_fts_by_ids(conn, &match_query, &page)?);
                } else {
                    hits.extend(fetch_fts(
                        conn,
                        &match_query,
                        None,
                        filter,
                        remaining,
                        page_offset,
                    )?);
                }
            }
        }
    }
    Ok(SearchAnswer {
        total,
        groups: SearchGroups {
            dated: 0,
            names: name_total,
            words: page_total,
        },
        hits,
        correction: None,
    })
}

fn search_by_date(
    conn: &Connection,
    filter: &DateFilter,
    limit: usize,
    offset: usize,
) -> Result<SearchAnswer, DbError> {
    let count_sql = "SELECT COUNT(*)
                     FROM files f
                     WHERE (?1 IS NULL OR f.date_text >= ?1)
                       AND (?2 IS NULL OR f.date_text <= ?2)";
    let total: i64 = conn.query_row(
        count_sql,
        params![filter.from.as_deref(), filter.to.as_deref()],
        |row| row.get(0),
    )?;
    let total = usize::try_from(total).unwrap_or(0);
    let mut hits = Vec::new();
    if limit > 0 && offset < total {
        let sql = "SELECT f.id, f.sha256, f.vault_rel_path, f.shelf, f.year, f.date_text,
                          f.ocr_state, f.bytes, f.mtime_ms
                   FROM files f
                   WHERE (?1 IS NULL OR f.date_text >= ?1)
                     AND (?2 IS NULL OR f.date_text <= ?2)
                   ORDER BY f.date_text DESC, f.vault_rel_path ASC
                   LIMIT ?3 OFFSET ?4";
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map(
            params![
                filter.from.as_deref(),
                filter.to.as_deref(),
                limit as i64,
                offset as i64
            ],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<i32>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, i64>(8)?,
                ))
            },
        )?;
        for row in rows {
            let (file_id, sha256, vault_rel_path, shelf, year, date, ocr_state, bytes, mtime_ms) =
                row?;
            let filename = basename(&vault_rel_path).to_string();
            hits.push(SearchHit {
                file_id,
                sha256,
                vault_rel_path,
                filename,
                shelf,
                year,
                date,
                snippet: String::new(),
                matched_in: MatchSource::Text,
                name_match: false,
                reading_state: ReadingState::from_db(&ocr_state),
                missing: is_missing_from_index(bytes, mtime_ms),
            });
        }
    }
    Ok(SearchAnswer {
        total,
        groups: SearchGroups {
            dated: total,
            names: 0,
            words: 0,
        },
        hits,
        correction: None,
    })
}

fn fold_word(word: &str) -> String {
    word.nfd()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(|ch| ch.to_lowercase())
        .collect()
}

fn is_date_word(folded: &str) -> bool {
    matches!(
        folded,
        "january"
            | "february"
            | "march"
            | "april"
            | "may"
            | "june"
            | "july"
            | "august"
            | "september"
            | "october"
            | "november"
            | "december"
            | "jan"
            | "feb"
            | "mar"
            | "apr"
            | "jun"
            | "jul"
            | "aug"
            | "sep"
            | "sept"
            | "oct"
            | "nov"
            | "dec"
            | "monday"
            | "tuesday"
            | "wednesday"
            | "thursday"
            | "friday"
            | "saturday"
            | "sunday"
            | "today"
            | "tomorrow"
            | "yesterday"
    )
}

fn can_guess_word(term: &str) -> bool {
    let count = term.chars().count();
    if !(4..=64).contains(&count) || !term.chars().all(|ch| ch.is_alphabetic()) {
        return false;
    }
    let folded = fold_word(term);
    !is_date_word(&folded)
}

fn edit_distance_within(a: &[char], b: &[char], max: usize) -> Option<usize> {
    if a.len().abs_diff(b.len()) > max {
        return None;
    }
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    let mut current = vec![0usize; b.len() + 1];
    for (i, left) in a.iter().enumerate() {
        current[0] = i + 1;
        for (j, right) in b.iter().enumerate() {
            let cost = usize::from(left != right);
            current[j + 1] = (previous[j] + cost)
                .min(previous[j + 1] + 1)
                .min(current[j] + 1);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    let distance = previous[b.len()];
    (distance <= max && distance > 0).then_some(distance)
}

pub(crate) struct VocabWord {
    term: String,
    folded: Vec<char>,
    doc: i64,
}

#[cfg(debug_assertions)]
pub mod testing {
    thread_local! {
        static VOCABULARY_LOADS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    pub(super) fn record_vocabulary_load() {
        VOCABULARY_LOADS.with(|count| count.set(count.get() + 1));
    }

    pub fn vocabulary_loads() -> usize {
        VOCABULARY_LOADS.with(std::cell::Cell::get)
    }

    pub fn reset_vocabulary_loads() {
        VOCABULARY_LOADS.with(|count| count.set(0));
    }
}

fn load_vocabulary(conn: &Connection) -> Result<Vec<VocabWord>, DbError> {
    #[cfg(debug_assertions)]
    testing::record_vocabulary_load();
    conn.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS temp.ligpit_search_vocab USING fts5vocab(main, files_fts, 'row')",
    )?;
    let mut stmt =
        conn.prepare("SELECT term, doc FROM temp.ligpit_search_vocab WHERE doc > 0 ORDER BY term")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
    })?;
    let mut words = Vec::new();
    for row in rows {
        let (term, doc) = row?;
        if term.chars().count() < 4 || !term.chars().all(|ch| ch.is_alphabetic()) {
            continue;
        }
        let folded: Vec<char> = fold_word(&term).chars().collect();
        if folded.len() < 4 {
            continue;
        }
        words.push(VocabWord { term, folded, doc });
    }
    Ok(words)
}

fn vocabulary(db: &Db, conn: &Connection) -> Result<Arc<Vec<VocabWord>>, DbError> {
    let generation = db.index_generation();
    if let Some(words) = db.cached_vocabulary(generation) {
        return Ok(words);
    }
    let words = Arc::new(load_vocabulary(conn)?);
    db.cache_vocabulary(generation, Arc::clone(&words));
    Ok(words)
}

fn close_word(term: &str, vocabulary: &[VocabWord]) -> Option<String> {
    if !can_guess_word(term) {
        return None;
    }
    let folded = fold_word(term);
    let chars: Vec<char> = folded.chars().collect();
    if chars.len() < 4 {
        return None;
    }
    // A word some paper already has, or that starts one, was typed right.
    if vocabulary
        .iter()
        .any(|word| word.folded.starts_with(&chars))
    {
        return None;
    }
    let max = if chars.len() <= 7 { 1 } else { 2 };
    let mut best: Option<(usize, i64, &str)> = None;
    for word in vocabulary {
        if word.folded.len().abs_diff(chars.len()) > max {
            continue;
        }
        let Some(distance) = edit_distance_within(&chars, &word.folded, max) else {
            continue;
        };
        let better = match best {
            None => true,
            Some((best_distance, best_doc, best_term)) => {
                distance < best_distance
                    || (distance == best_distance
                        && (word.doc > best_doc
                            || (word.doc == best_doc && word.term.as_str() < best_term)))
            }
        };
        if better {
            best = Some((distance, word.doc, word.term.as_str()));
        }
    }
    best.map(|(_, _, term)| term.to_string())
}

fn corrected_answer(
    db: &Db,
    conn: &Connection,
    terms: &[&str],
    filter: &DateFilter,
    typed_dates: &DateFilter,
    request: &SearchQuery<'_>,
) -> Result<Option<SearchAnswer>, DbError> {
    if !terms.iter().any(|term| can_guess_word(term)) {
        return Ok(None);
    }
    let vocabulary = vocabulary(db, conn)?;
    if vocabulary.is_empty() {
        return Ok(None);
    }
    let mut corrected: Vec<String> = Vec::with_capacity(terms.len());
    let mut changed = false;
    for term in terms {
        match close_word(term, &vocabulary) {
            Some(word) => {
                corrected.push(word);
                changed = true;
            }
            None => corrected.push((*term).to_string()),
        }
    }
    if !changed {
        return Ok(None);
    }
    let corrected_refs: Vec<&str> = corrected.iter().map(String::as_str).collect();
    let mut answer = search_terms(
        conn,
        &corrected_refs,
        filter,
        typed_dates,
        request.limit,
        request.offset,
    )?;
    if answer.total == 0 {
        return Ok(None);
    }
    answer.correction = Some(SearchCorrection {
        typed: request.query.trim().to_string(),
        used: corrected.join(" "),
    });
    Ok(Some(answer))
}

/// Searches file names and OCR text. Each term matches the start of a word;
/// exact-term hits sort before prefix-only hits. The answer carries the true
/// total and the requested page of hits. Snippets are HTML-escaped except for
/// our own `<mark>` highlight tags.
pub fn search_page(db: &Db, request: SearchQuery<'_>) -> Result<SearchAnswer, DbError> {
    let filter = match DateFilter::parse(request.from, request.to) {
        Ok(filter) => filter,
        Err(()) => return Ok(empty_answer()),
    };
    let typed_dates = match DateFilter::parse(request.typed_from, request.typed_to) {
        Ok(filter) => filter,
        Err(()) => return Ok(empty_answer()),
    };
    let trimmed = request.query.trim();
    if trimmed.is_empty() {
        if filter.is_empty() && typed_dates.is_empty() {
            return Ok(empty_answer());
        }
        let effective = if typed_dates.is_empty() {
            filter
        } else if filter.is_empty() {
            typed_dates
        } else {
            filter.intersect(&typed_dates)
        };
        let conn = db.lock_conn()?;
        return search_by_date(&conn, &effective, request.limit, request.offset);
    }
    let searchable: String = trimmed
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let terms: Vec<&str> = searchable
        .split_whitespace()
        .filter(|term| term.chars().any(|ch| ch.is_alphanumeric()))
        .collect();
    let conn = db.lock_conn()?;
    let letter_count = trimmed.chars().count();
    if letter_count == 2 && trimmed.chars().all(|ch| ch.is_alphabetic()) {
        return search_two_letter(&conn, trimmed, &filter, request.limit, request.offset);
    }
    if letter_count <= 2 || terms.is_empty() {
        return search_fallback(&conn, trimmed, &filter, request.limit, request.offset);
    }
    let answer = search_terms(
        &conn,
        &terms,
        &filter,
        &typed_dates,
        request.limit,
        request.offset,
    )?;
    if answer.total > 0 {
        return Ok(answer);
    }
    if let Some(corrected) = corrected_answer(db, &conn, &terms, &filter, &typed_dates, &request)? {
        return Ok(corrected);
    }
    Ok(answer)
}

/// Searches file names and OCR text, returning the first page.
pub fn search(db: &Db, query: &str) -> Result<SearchAnswer, DbError> {
    search_page(db, SearchQuery::new(query))
}

/// Sanitizes untrusted name or OCR text before inserting it into FTS5 so
/// document characters can never be mistaken for our snippet markers.
pub(crate) fn index_text(text: &str) -> String {
    sanitize_fts_text(text)
}
