//! Safe FTS5 search over file names and OCR text.

use crate::db::{Db, DbError};
use regex::RegexBuilder;
use rusqlite::params;
use std::collections::HashSet;

/// Internal markers inserted by FTS5 `snippet()` and converted to safe
/// `<mark>` tags only after every piece of document text is escaped.
pub const HIGHLIGHT_OPEN_MARKER: char = '\u{1}';
pub const HIGHLIGHT_CLOSE_MARKER: char = '\u{2}';
const FTS_LIMIT: usize = 30;
const ELLIPSIS: &str = "…";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchSource {
    Name,
    Text,
    NameAndText,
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

fn search_fallback(db: &Db, trimmed: &str) -> Result<Vec<SearchHit>, DbError> {
    let conn = db.lock_conn()?;
    let pattern = format!("%{}%", escape_like(trimmed));
    let sql = "SELECT id, sha256, vault_rel_path, shelf, year, date_text
               FROM files
               WHERE LOWER(vault_rel_path) LIKE LOWER(?1) ESCAPE '\\'
               ORDER BY vault_rel_path
               LIMIT 500";
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(params![pattern], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<i32>>(4)?,
            row.get::<_, Option<String>>(5)?,
        ))
    })?;
    let needle = trimmed.to_lowercase();
    let mut hits = Vec::new();
    for row in rows {
        let (file_id, sha256, vault_rel_path, shelf, year, date) = row?;
        let filename = basename(&vault_rel_path).to_string();
        if !filename.to_lowercase().contains(&needle) {
            continue;
        }
        let snippet = highlight_escaped(&crate::paths::display_safe(&filename), trimmed);
        hits.push(SearchHit {
            file_id,
            sha256,
            vault_rel_path,
            filename,
            shelf,
            year,
            date,
            snippet,
            matched_in: MatchSource::Name,
            name_match: true,
        });
        if hits.len() >= FTS_LIMIT {
            break;
        }
    }
    Ok(hits)
}

fn search_fts(db: &Db, match_query: &str) -> Result<Vec<SearchHit>, DbError> {
    let conn = db.lock_conn()?;
    let open = HIGHLIGHT_OPEN_MARKER.to_string();
    let close = HIGHLIGHT_CLOSE_MARKER.to_string();
    let sql = "SELECT f.id, f.sha256, f.vault_rel_path, f.shelf, f.year, f.date_text,
                      snippet(files_fts, 2, ?1, ?2, ?3, 14),
                      snippet(files_fts, 1, ?1, ?2, ?3, 14),
                      bm25(files_fts, 0.0, 4.0, 1.0) AS score
               FROM files_fts
               JOIN files f ON f.id = CAST(files_fts.file_id AS INTEGER)
               WHERE files_fts MATCH ?4
               ORDER BY score, f.vault_rel_path
               LIMIT 30";
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(params![open, close, ELLIPSIS, match_query], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<i32>>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, Option<String>>(6)?,
            row.get::<_, Option<String>>(7)?,
        ))
    })?;
    let mut hits = Vec::new();
    for row in rows {
        let (file_id, sha256, vault_rel_path, shelf, year, date, raw_snippet, raw_name_snippet) =
            row?;
        let raw_snippet = raw_snippet.unwrap_or_default();
        let raw_name_snippet = raw_name_snippet.unwrap_or_default();
        let filename = basename(&vault_rel_path).to_string();
        let (matched_in, name_match) = matched_source(&raw_name_snippet, &raw_snippet);
        hits.push(SearchHit {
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
        });
        if hits.len() >= FTS_LIMIT {
            break;
        }
    }
    Ok(hits)
}

fn quoted_terms(terms: &[&str], prefix: bool) -> String {
    terms
        .iter()
        .map(|term| {
            let escaped = term.replace('"', "\"\"");
            if prefix {
                format!("\"{escaped}\"*")
            } else {
                format!("\"{escaped}\"")
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Searches file names and OCR text. Each term matches the start of a word;
/// exact-term hits sort before prefix-only hits. Returns up to 30 hits ordered
/// by FTS5 bm25 with the name column weighted 4x, or by file name for short
/// and punctuation-only queries. Snippets are HTML-escaped except for our own
/// `<mark>` highlight tags.
pub fn search(db: &Db, query: &str) -> Result<Vec<SearchHit>, DbError> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let raw_terms: Vec<&str> = trimmed.split_whitespace().collect();
    let terms: Vec<&str> = raw_terms
        .iter()
        .copied()
        .filter(|term| term.chars().any(|ch| ch.is_alphanumeric()))
        .collect();
    if trimmed.chars().count() <= 2 || terms.is_empty() {
        return search_fallback(db, trimmed);
    }
    let exact_query = quoted_terms(&terms, false);
    let prefix_query = quoted_terms(&terms, true);
    let mut hits = search_fts(db, &exact_query)?;
    let mut seen: HashSet<String> = hits.iter().map(|hit| hit.vault_rel_path.clone()).collect();
    if hits.len() < FTS_LIMIT {
        for hit in search_fts(db, &prefix_query)? {
            if seen.insert(hit.vault_rel_path.clone()) {
                hits.push(hit);
                if hits.len() >= FTS_LIMIT {
                    break;
                }
            }
        }
    }
    Ok(hits)
}

/// Sanitizes untrusted name or OCR text before inserting it into FTS5 so
/// document characters can never be mistaken for our snippet markers.
pub(crate) fn index_text(text: &str) -> String {
    sanitize_fts_text(text)
}
