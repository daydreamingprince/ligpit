//! Understand the text inside a QR code without reading pictures.
//!
//! This module turns the decoded payload bytes into a kind, safe labels,
//! masked details and visible marks. It never opens a link, never connects to
//! Wi-Fi, never pays and never uses the network.
//!
//! Secrets such as Wi-Fi passwords, sign-in secrets and full payment account
//! strings stay in [`Secret`] values that do not print, serialize or appear in
//! debug text, errors or panics. Saved records contain only the kind, labels,
//! masked details and marks listed in [`QrRecord`].

use crate::fsops::{self, EntryKind};
use crate::metadata;
use crate::paths;
use chrono::{NaiveDate, NaiveDateTime};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use thiserror::Error;

/// Payloads longer than this are treated as Other without parsing.
pub const MAX_PAYLOAD_BYTES: usize = 64 * 1024;
/// Version stored in `Vault/.ligpit/qr/<sha256>.json`.
pub const QR_RECORD_VERSION: u32 = 1;
/// Largest QR record file that will be read or written.
pub const MAX_QR_RECORD_BYTES: u64 = 64 * 1024;

const MAX_LABEL_CHARS: usize = 80;
const MAX_DETAIL_CHARS: usize = 120;
const MAX_DETAILS: usize = 16;
// A label is capped at 80 Unicode characters; each UTF-8 character is at most
// four bytes, so 320 bytes is the matching saved-record limit.
const MAX_RECORD_LABEL_BYTES: usize = MAX_LABEL_CHARS * 4;
const MAX_RECORD_DETAIL_BYTES: usize = 512;
const MAX_RECORD_DETAILS: usize = 32;
const MAX_TLV_OBJECTS: usize = 512;
const MAX_LINES: usize = 1024;
const MAX_PHYSICAL_LINES: usize = 4096;
const MAX_FIELDS: usize = 32;

// ISO 4217 numeric-code to alphabetic-code table from the official ISO 4217
// list published by SIX Financial Information (list-one.xml, Pblshd
// 2026-09-17), checked 2026-12-22. Entry "999" (XXX) means no currency and is
// never shown. Unknown numbers stay out of visible details.
const ISO_4217_NUMBERS: &[(&str, &str)] = &[
    ("008", "ALL"),
    ("012", "DZD"),
    ("032", "ARS"),
    ("036", "AUD"),
    ("044", "BSD"),
    ("048", "BHD"),
    ("050", "BDT"),
    ("051", "AMD"),
    ("052", "BBD"),
    ("060", "BMD"),
    ("064", "BTN"),
    ("068", "BOB"),
    ("072", "BWP"),
    ("084", "BZD"),
    ("090", "SBD"),
    ("096", "BND"),
    ("104", "MMK"),
    ("108", "BIF"),
    ("116", "KHR"),
    ("124", "CAD"),
    ("132", "CVE"),
    ("136", "KYD"),
    ("144", "LKR"),
    ("152", "CLP"),
    ("156", "CNY"),
    ("170", "COP"),
    ("174", "KMF"),
    ("188", "CRC"),
    ("192", "CUP"),
    ("203", "CZK"),
    ("208", "DKK"),
    ("214", "DOP"),
    ("222", "SVC"),
    ("230", "ETB"),
    ("232", "ERN"),
    ("238", "FKP"),
    ("242", "FJD"),
    ("262", "DJF"),
    ("270", "GMD"),
    ("292", "GIP"),
    ("320", "GTQ"),
    ("324", "GNF"),
    ("328", "GYD"),
    ("332", "HTG"),
    ("340", "HNL"),
    ("344", "HKD"),
    ("348", "HUF"),
    ("352", "ISK"),
    ("356", "INR"),
    ("360", "IDR"),
    ("364", "IRR"),
    ("368", "IQD"),
    ("376", "ILS"),
    ("388", "JMD"),
    ("392", "JPY"),
    ("396", "XAD"),
    ("398", "KZT"),
    ("400", "JOD"),
    ("404", "KES"),
    ("408", "KPW"),
    ("410", "KRW"),
    ("414", "KWD"),
    ("417", "KGS"),
    ("418", "LAK"),
    ("422", "LBP"),
    ("426", "LSL"),
    ("430", "LRD"),
    ("434", "LYD"),
    ("446", "MOP"),
    ("454", "MWK"),
    ("458", "MYR"),
    ("462", "MVR"),
    ("480", "MUR"),
    ("484", "MXN"),
    ("496", "MNT"),
    ("498", "MDL"),
    ("504", "MAD"),
    ("512", "OMR"),
    ("516", "NAD"),
    ("524", "NPR"),
    ("532", "XCG"),
    ("533", "AWG"),
    ("548", "VUV"),
    ("554", "NZD"),
    ("558", "NIO"),
    ("566", "NGN"),
    ("578", "NOK"),
    ("586", "PKR"),
    ("590", "PAB"),
    ("598", "PGK"),
    ("600", "PYG"),
    ("604", "PEN"),
    ("608", "PHP"),
    ("634", "QAR"),
    ("643", "RUB"),
    ("646", "RWF"),
    ("654", "SHP"),
    ("682", "SAR"),
    ("690", "SCR"),
    ("702", "SGD"),
    ("704", "VND"),
    ("706", "SOS"),
    ("710", "ZAR"),
    ("728", "SSP"),
    ("748", "SZL"),
    ("752", "SEK"),
    ("756", "CHF"),
    ("760", "SYP"),
    ("764", "THB"),
    ("776", "TOP"),
    ("780", "TTD"),
    ("784", "AED"),
    ("788", "TND"),
    ("800", "UGX"),
    ("807", "MKD"),
    ("818", "EGP"),
    ("826", "GBP"),
    ("834", "TZS"),
    ("840", "USD"),
    ("858", "UYU"),
    ("860", "UZS"),
    ("882", "WST"),
    ("886", "YER"),
    ("901", "TWD"),
    ("924", "ZWG"),
    ("925", "SLE"),
    ("926", "VED"),
    ("927", "UYW"),
    ("928", "VES"),
    ("929", "MRU"),
    ("930", "STN"),
    ("933", "BYN"),
    ("934", "TMT"),
    ("936", "GHS"),
    ("938", "SDG"),
    ("940", "UYI"),
    ("941", "RSD"),
    ("943", "MZN"),
    ("944", "AZN"),
    ("946", "RON"),
    ("947", "CHE"),
    ("948", "CHW"),
    ("949", "TRY"),
    ("950", "XAF"),
    ("951", "XCD"),
    ("952", "XOF"),
    ("953", "XPF"),
    ("955", "XBA"),
    ("956", "XBB"),
    ("957", "XBC"),
    ("958", "XBD"),
    ("959", "XAU"),
    ("960", "XDR"),
    ("961", "XAG"),
    ("962", "XPT"),
    ("963", "XTS"),
    ("964", "XPD"),
    ("965", "XUA"),
    ("967", "ZMW"),
    ("968", "SRD"),
    ("969", "MGA"),
    ("970", "COU"),
    ("971", "AFN"),
    ("972", "TJS"),
    ("973", "AOA"),
    ("976", "CDF"),
    ("977", "BAM"),
    ("978", "EUR"),
    ("979", "MXV"),
    ("980", "UAH"),
    ("981", "GEL"),
    ("984", "BOV"),
    ("985", "PLN"),
    ("986", "BRL"),
    ("990", "CLF"),
    ("994", "XSU"),
    ("997", "USN"),
    ("999", "XXX"),
];

// ---------------------------------------------------------------------------
// Public result types
// ---------------------------------------------------------------------------

/// The eight kinds a QR code can be put under.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QrKind {
    Payment,
    Wifi,
    Link,
    Contact,
    TicketOrPass,
    Event,
    SignInCode,
    Other,
}

impl QrKind {
    pub const ALL: [QrKind; 8] = [
        QrKind::Payment,
        QrKind::Wifi,
        QrKind::Link,
        QrKind::Contact,
        QrKind::TicketOrPass,
        QrKind::Event,
        QrKind::SignInCode,
        QrKind::Other,
    ];

    /// Stable key used in saved records and the search index.
    pub const fn as_str(self) -> &'static str {
        match self {
            QrKind::Payment => "payment",
            QrKind::Wifi => "wifi",
            QrKind::Link => "link",
            QrKind::Contact => "contact",
            QrKind::TicketOrPass => "ticket_or_pass",
            QrKind::Event => "event",
            QrKind::SignInCode => "sign_in_code",
            QrKind::Other => "other",
        }
    }

    /// Plain words shown to the person.
    pub const fn display_name(self) -> &'static str {
        match self {
            QrKind::Payment => "Payment",
            QrKind::Wifi => "Wi-Fi",
            QrKind::Link => "Link",
            QrKind::Contact => "Contact",
            QrKind::TicketOrPass => "Ticket or pass",
            QrKind::Event => "Event",
            QrKind::SignInCode => "Login code",
            QrKind::Other => "Unknown",
        }
    }
}

impl fmt::Display for QrKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.display_name())
    }
}

/// Holds sensitive payload text without ever printing or serializing it.
///
/// The value is overwritten with zeroes when dropped. There is no `Display`,
/// `Serialize` or derived `Debug`; debugging prints only `Secret([hidden])`.
/// Reading the value requires an explicit [`Secret::expose`] call.
pub struct Secret {
    bytes: Vec<u8>,
}

impl Secret {
    pub fn new(value: impl AsRef<[u8]>) -> Self {
        Self {
            bytes: value.as_ref().to_vec(),
        }
    }

    fn from_string(value: String) -> Self {
        Self {
            bytes: value.into_bytes(),
        }
    }

    /// Reads the secret explicitly. Callers must not log or save the result.
    pub fn expose(&self) -> &str {
        std::str::from_utf8(&self.bytes).unwrap_or("")
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Secret([hidden])")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.bytes.fill(0);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixedAmount {
    pub amount: String,
    pub currency: Option<String>,
}

/// Visible hints about a code. They are hints, not guarantees.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Marks {
    pub fixed_amount: Option<FixedAmount>,
    pub looks_single_use: bool,
    pub expiry: Option<String>,
}

/// Safe payment fields read from a confirmed EMVCo payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentSummary {
    pub name: Option<String>,
    pub city: Option<String>,
    pub country: Option<String>,
    pub currency: Option<String>,
    pub fixed_amount: Option<FixedAmount>,
    pub masked_accounts: Vec<String>,
}

/// Warnings shown before a person decides to open a link.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkFlags {
    pub not_https: bool,
    pub lookalike_letters: bool,
    pub user_info_before_host: bool,
}

/// Full address and real host for the preview; nothing here is opened.
/// Not serializable: the saved record stores only the host, never the path
/// or query. Debug prints only the scheme and host.
#[derive(Clone, PartialEq, Eq)]
pub struct LinkPreview {
    pub address: String,
    pub host: String,
    pub flags: LinkFlags,
}

impl fmt::Debug for LinkPreview {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LinkPreview")
            .field("address", &debug_link_address(&self.address))
            .field("host", &self.host)
            .field("flags", &self.flags)
            .finish()
    }
}

/// What may be shown about a payload. It never contains secrets.
#[derive(Clone, PartialEq, Eq)]
pub struct Understanding {
    pub kind: QrKind,
    pub person_label: Option<String>,
    pub app_label: Option<String>,
    pub masked_details: Vec<String>,
    pub marks: Marks,
    pub needs_kind_choice: bool,
    pub link: Option<LinkPreview>,
    pub payment: Option<PaymentSummary>,
}

impl fmt::Debug for Understanding {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Understanding")
            .field("kind", &self.kind)
            .field("person_label", &self.person_label)
            .field("app_label", &self.app_label)
            .field("masked_details", &self.masked_details)
            .field("marks", &self.marks)
            .field("needs_kind_choice", &self.needs_kind_choice)
            .field("link", &self.link)
            .field("payment", &self.payment)
            .finish()
    }
}

impl Understanding {
    /// Suggests a picture file name such as `Ate-Joy_GCash_QR.png`.
    pub fn suggested_file_name(&self, extension: &str) -> String {
        suggested_file_name(
            self.person_label.as_deref(),
            self.app_label.as_deref(),
            extension,
        )
    }

    /// Builds the safe saved record for this understanding.
    pub fn record(
        &self,
        sha256: impl Into<String>,
        last_known_rel_path: impl Into<String>,
    ) -> QrRecord {
        QrRecord {
            version: QR_RECORD_VERSION,
            sha256: sha256.into(),
            last_known_rel_path: last_known_rel_path.into(),
            kind: self.kind,
            person_label: self.person_label.clone(),
            app_label: self.app_label.clone(),
            masked_details: self.masked_details.clone(),
            marks: self.marks.clone(),
            contains_sign_in_code: (self.kind == QrKind::SignInCode).then_some(true),
        }
    }
}

fn other() -> Understanding {
    Understanding {
        kind: QrKind::Other,
        person_label: None,
        app_label: None,
        masked_details: Vec::new(),
        marks: Marks::default(),
        needs_kind_choice: true,
        link: None,
        payment: None,
    }
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// Reads a QR payload's bytes without keeping or showing its secrets.
///
/// When the payload is malformed, unknown or unsafe to classify, the result is
/// `Other` with `needs_kind_choice` set.
pub fn understand(payload: impl AsRef<[u8]>) -> Understanding {
    let bytes = payload.as_ref();
    if bytes.is_empty() || bytes.len() > MAX_PAYLOAD_BYTES {
        return other();
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return other();
    };
    let text = text.trim();
    if text.is_empty() {
        return other();
    }

    if text.starts_with("0002") {
        return parse_payment(text).unwrap_or_else(other);
    }
    if starts_with_ci(text, "WIFI:") {
        return parse_wifi(text).unwrap_or_else(wifi_without_details);
    }
    if starts_with_ci(text, "http://") || starts_with_ci(text, "https://") {
        return parse_link(text).unwrap_or_else(other);
    }
    if starts_with_ci(text, "otpauth-migration://") {
        return parse_otpauth_migration();
    }
    if starts_with_ci(text, "otpauth:") {
        return parse_signin(text).unwrap_or_else(signin_without_details);
    }
    if starts_with_ci(text, "BEGIN:VCARD") {
        return parse_vcard(text).unwrap_or_else(other);
    }
    if starts_with_ci(text, "MECARD:") {
        return parse_mecard(text).unwrap_or_else(other);
    }
    if text
        .lines()
        .any(|line| line.trim().eq_ignore_ascii_case("BEGIN:VEVENT"))
    {
        return parse_event(text).unwrap_or_else(other);
    }
    if text.len() >= 2 && text.as_bytes()[0] == b'M' && text.as_bytes()[1].is_ascii_digit() {
        return parse_boarding_pass(text).unwrap_or_else(other);
    }
    other()
}

// ---------------------------------------------------------------------------
// Shared text and number helpers
// ---------------------------------------------------------------------------

fn starts_with_ci(text: &str, prefix: &str) -> bool {
    text.as_bytes()
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
}

fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    if starts_with_ci(text, prefix) {
        Some(&text[prefix.len()..])
    } else {
        None
    }
}

fn is_hidden_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}'
            | '\u{061C}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{3164}'
            | '\u{E0000}'..='\u{E007F}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF9}'..='\u{FFFB}'
    )
}

fn is_forbidden_char(ch: char) -> bool {
    ch.is_control() || is_hidden_char(ch)
}

/// Cleans text for display and storage: removes zero-width and bidi controls,
/// turns other controls into spaces, collapses spaces and caps the length.
fn clean_text(raw: &str, max_chars: usize) -> Option<String> {
    let mut cleaned = String::with_capacity(raw.len().min(4096));
    for ch in raw.chars() {
        if is_hidden_char(ch) {
            continue;
        }
        if ch.is_control() {
            cleaned.push(' ');
        } else {
            cleaned.push(ch);
        }
    }
    let joined = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.is_empty() {
        return None;
    }
    let capped: String = joined.chars().take(max_chars).collect();
    let trimmed = capped.trim_end_matches(' ').to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// Rejects controls and hidden characters instead of cleaning them, then caps
/// the length. Used for strict payment fields.
fn strict_text(raw: &str, max_chars: usize) -> Option<String> {
    if raw.is_empty() || raw.chars().any(is_forbidden_char) {
        return None;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > max_chars {
        return None;
    }
    Some(trimmed.to_string())
}

fn is_number_run_char(ch: char) -> bool {
    ch.is_ascii_digit() || matches!(ch, '+' | '-' | '(' | ')' | ' ' | '.')
}

fn mask_email_core(raw: &str) -> Option<String> {
    let (local, domain) = raw.split_once('@')?;
    if local.is_empty() || domain.is_empty() || local.contains(' ') || domain.contains(' ') {
        return None;
    }
    let domain = clean_text(domain, MAX_DETAIL_CHARS)?;
    let prefix = match local.chars().next() {
        Some(first) if local.chars().count() > 1 => format!("{first}\u{2022}\u{2022}\u{2022}"),
        Some(_) => "\u{2022}".to_string(),
        None => return None,
    };
    Some(format!("{prefix}@{domain}"))
}

fn mask_emails_in_text(raw: &str) -> String {
    let mut out = Vec::new();
    for token in raw.split_whitespace() {
        let mut start = 0usize;
        let mut end = token.len();
        while start < end {
            let Some(ch) = token[start..].chars().next() else {
                break;
            };
            if matches!(ch, '(' | '[' | '{' | '<' | '"' | '\'') {
                start += ch.len_utf8();
            } else {
                break;
            }
        }
        while end > start {
            let Some(ch) = token[start..end].chars().next_back() else {
                break;
            };
            if matches!(
                ch,
                ')' | ']' | '}' | '>' | ',' | ';' | ':' | '.' | '!' | '?' | '"' | '\''
            ) {
                end -= ch.len_utf8();
            } else {
                break;
            }
        }
        let core = &token[start..end];
        if let Some(masked) = mask_email_core(core) {
            out.push(format!("{}{}{}", &token[..start], masked, &token[end..]));
        } else {
            out.push(token.to_string());
        }
    }
    out.join(" ")
}

fn scrub_numbers_in_text(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::new();
    let mut index = 0usize;
    while index < chars.len() {
        if !is_number_run_char(chars[index]) {
            out.push(chars[index]);
            index += 1;
            continue;
        }
        let start = index;
        let mut end = index;
        while end < chars.len() && is_number_run_char(chars[end]) {
            end += 1;
        }
        let run = &chars[start..end];
        let mut core_start = 0usize;
        while core_start < run.len() && run[core_start].is_whitespace() {
            core_start += 1;
        }
        let mut core_end = run.len();
        while core_end > core_start && run[core_end - 1].is_whitespace() {
            core_end -= 1;
        }
        let digits: String = run[core_start..core_end]
            .iter()
            .filter(|ch| ch.is_ascii_digit())
            .collect();
        if digits.len() >= 6 {
            let next_is_alphanumeric = end < chars.len() && chars[end].is_alphanumeric();
            if next_is_alphanumeric
                && !out.is_empty()
                && !out.chars().next_back().is_some_and(|ch| ch.is_whitespace())
            {
                out.push(' ');
            }
        } else {
            out.extend(run.iter());
        }
        index = end;
    }
    out
}

fn redact_url_token(token: &str) -> String {
    let mut start = 0usize;
    let mut end = token.len();
    while start < end {
        let Some(ch) = token[start..].chars().next() else {
            break;
        };
        if matches!(ch, '(' | '[' | '{' | '<' | '"' | '\'') {
            start += ch.len_utf8();
        } else {
            break;
        }
    }
    while end > start {
        let Some(ch) = token[start..end].chars().next_back() else {
            break;
        };
        if matches!(
            ch,
            ')' | ']' | '}' | '>' | ',' | ';' | ':' | '!' | '?' | '"' | '\''
        ) {
            end -= ch.len_utf8();
        } else {
            break;
        }
    }
    let core = &token[start..end];
    let lower = core.to_ascii_lowercase();
    let url_like = lower.contains("://")
        || lower.starts_with("www.")
        || (core.contains('.') && (core.contains('/') || core.contains('?') || core.contains('=')));
    if !url_like {
        // A broken URL fragment such as "?pwd=secret" is still hidden.
        if core.contains('?') && core.contains('=') {
            return "[link hidden]".to_string();
        }
        return token.to_string();
    }
    let candidate = if lower.starts_with("http://") || lower.starts_with("https://") {
        core.to_string()
    } else if lower.starts_with("www.") || !core.contains("://") {
        format!("https://{core}")
    } else {
        return "[link hidden]".to_string();
    };
    match parse_web_link_parts(&candidate) {
        Some((host, _)) => host,
        None => "[link hidden]".to_string(),
    }
}

fn redact_urls_in_text(raw: &str) -> String {
    raw.split_whitespace()
        .map(redact_url_token)
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_only_masked_number(text: &str) -> bool {
    let lower = text.trim().to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("ending") else {
        return false;
    };
    let rest = rest.trim_start_matches([' ', '-', '_', ':', '.']);
    rest.len() == 4 && rest.bytes().all(|byte| byte.is_ascii_digit())
}

/// Cleans free text for display and storage: removes hidden text, strips web
/// addresses to their host, masks email local parts and removes long numbers.
fn sanitize_free_text(raw: &str, max_chars: usize) -> Option<String> {
    let redacted = redact_urls_in_text(raw);
    let no_emails = mask_emails_in_text(&redacted);
    let scrubbed = scrub_numbers_in_text(&no_emails);
    let cleaned = clean_text(&scrubbed, max_chars)?;
    if is_only_masked_number(&cleaned) {
        None
    } else {
        Some(cleaned)
    }
}

fn currency_alpha(number: &str) -> Option<String> {
    ISO_4217_NUMBERS
        .iter()
        .find(|(numeric, _)| *numeric == number)
        .map(|(_, alpha)| *alpha)
        .filter(|alpha| *alpha != "XXX")
        .map(str::to_string)
}

fn is_digits(value: &[u8]) -> bool {
    !value.is_empty() && value.iter().all(|byte| byte.is_ascii_digit())
}

/// EMVCo QRCPS Merchant-Presented Mode v1.1, 4.7.4.1: the Transaction Amount
/// uses digits 0-9 and at most one "."; the "." may be present even when
/// there are no decimals, and the value shall be different from zero. Table
/// 3.6 limits the value to 13 characters; ISO 4217 currencies such as KWD
/// use up to three decimals.
fn is_valid_amount(value: &str, max_len: usize, max_frac: usize) -> bool {
    if value.is_empty() || value.len() > max_len {
        return false;
    }
    let mut dot_seen = false;
    let mut digits_before = 0usize;
    let mut digits_after = 0usize;
    let mut any_nonzero = false;
    for ch in value.chars() {
        if ch.is_ascii_digit() {
            if ch != '0' {
                any_nonzero = true;
            }
            if dot_seen {
                digits_after += 1;
            } else {
                digits_before += 1;
            }
        } else if ch == '.' {
            if dot_seen || digits_before == 0 {
                return false;
            }
            dot_seen = true;
        } else {
            return false;
        }
    }
    digits_before > 0 && digits_after <= max_frac && any_nonzero
}

/// EMVCo QRCPS Merchant-Presented Mode v1.1, 4.7.8.1-4.7.8.3: the percentage
/// convenience fee uses digits and at most one ".", may end in ".", and stays
/// between 00.01 and 99.99; Table 3.6 limits it to 5 characters.
fn is_valid_percentage(value: &str) -> bool {
    if value.is_empty() || value.len() > 5 {
        return false;
    }
    let mut dot_seen = false;
    let mut whole = String::new();
    let mut frac_digits = 0usize;
    let mut any_nonzero = false;
    for ch in value.chars() {
        if ch.is_ascii_digit() {
            if ch != '0' {
                any_nonzero = true;
            }
            if dot_seen {
                frac_digits += 1;
            } else {
                whole.push(ch);
            }
        } else if ch == '.' {
            if dot_seen || whole.is_empty() {
                return false;
            }
            dot_seen = true;
        } else {
            return false;
        }
    }
    if whole.is_empty() || frac_digits > 2 || !any_nonzero {
        return false;
    }
    whole.parse::<u32>().is_ok_and(|number| number <= 99)
}

fn normalize_expiry(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > 32 {
        return None;
    }
    if trimmed
        .chars()
        .any(|ch| !(ch.is_ascii_alphanumeric() || matches!(ch, '-' | ':' | 'T' | 'Z')))
    {
        return None;
    }
    for format in ["%Y-%m-%d", "%Y%m%d"] {
        if let Ok(date) = NaiveDate::parse_from_str(trimmed, format) {
            return Some(date.format("%Y-%m-%d").to_string());
        }
    }
    for format in [
        "%Y-%m-%dT%H:%M:%SZ",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%MZ",
        "%Y%m%dT%H%M%SZ",
        "%Y%m%dT%H%M%S",
    ] {
        if let Ok(date_time) = NaiveDateTime::parse_from_str(trimmed, format) {
            if format.ends_with('Z') {
                return Some(format!("{}Z", date_time.format("%Y-%m-%dT%H:%M:%S")));
            }
            return Some(date_time.format("%Y-%m-%dT%H:%M:%S").to_string());
        }
    }
    None
}

fn mask_account(value: &str) -> String {
    let cleaned: String = value.chars().filter(|ch| !is_forbidden_char(*ch)).collect();
    let count = cleaned.chars().count();
    if count < 8 {
        return "account hidden".to_string();
    }
    let tail: String = cleaned.chars().skip(count - 4).collect();
    format!("account ending {tail}")
}

fn mask_phone(raw: &str) -> Option<String> {
    let digits: String = raw.chars().filter(char::is_ascii_digit).collect();
    if digits.len() >= 7 {
        let tail: String = digits.chars().skip(digits.chars().count() - 4).collect();
        Some(format!("phone ending {tail}"))
    } else if !digits.is_empty() {
        Some("phone hidden".to_string())
    } else {
        None
    }
}

fn mask_email(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let (local, domain) = trimmed.split_once('@')?;
    if local.is_empty() || domain.is_empty() {
        return None;
    }
    let domain = clean_text(domain, MAX_DETAIL_CHARS)?;
    let prefix = match local.chars().next() {
        Some(first) if local.chars().count() > 1 => format!("{first}\u{2022}\u{2022}\u{2022}"),
        Some(_) => "\u{2022}".to_string(),
        None => return None,
    };
    Some(format!("email: {prefix}@{domain}"))
}

fn account_detail(raw: &str) -> Option<String> {
    let cleaned = clean_text(raw, MAX_DETAIL_CHARS)?;
    if let Some((local, domain)) = cleaned.split_once('@') {
        let prefix = match local.chars().next() {
            Some(first) if local.chars().count() > 1 => format!("{first}\u{2022}\u{2022}\u{2022}"),
            Some(_) => "\u{2022}".to_string(),
            None => return None,
        };
        let domain = clean_text(domain, MAX_DETAIL_CHARS)?;
        return Some(format!("account: {prefix}@{domain}"));
    }
    let count = cleaned.chars().count();
    if count >= 8 {
        let tail: String = cleaned.chars().skip(count - 4).collect();
        Some(format!("account ending {tail}"))
    } else {
        Some("account hidden".to_string())
    }
}

fn split_semicolon_fields(raw: &str) -> Option<Vec<(String, String)>> {
    let mut fields = Vec::new();
    let mut key = String::new();
    let mut value = String::new();
    let mut in_value = false;
    let mut escaped = false;
    for ch in raw.chars() {
        if escaped {
            if in_value {
                value.push(ch);
            } else {
                key.push(ch);
            }
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            ':' if !in_value => in_value = true,
            ';' => {
                if !in_value {
                    if key.is_empty() && value.is_empty() {
                        continue;
                    }
                    return None;
                }
                if key.is_empty() || key.len() > 32 || value.len() > MAX_PAYLOAD_BYTES {
                    return None;
                }
                fields.push((key.clone(), value.clone()));
                if fields.len() > MAX_FIELDS {
                    return None;
                }
                key.clear();
                value.clear();
                in_value = false;
            }
            _ => {
                if in_value {
                    value.push(ch);
                } else {
                    key.push(ch);
                }
            }
        }
    }
    if escaped || in_value || !key.is_empty() || !value.is_empty() {
        return None;
    }
    Some(fields)
}

// ---------------------------------------------------------------------------
// Payment codes (EMVCo merchant-presented layout)
// ---------------------------------------------------------------------------

fn next_tlv(input: &[u8]) -> Option<([u8; 2], &[u8], &[u8])> {
    if input.len() < 4 {
        return None;
    }
    let id = [input[0], input[1]];
    let length_bytes = [input[2], input[3]];
    if !id.iter().all(|byte| byte.is_ascii_digit())
        || !length_bytes.iter().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let length = usize::from(length_bytes[0] - b'0') * 10 + usize::from(length_bytes[1] - b'0');
    if !(1..=99).contains(&length) {
        return None;
    }
    let end = 4 + length;
    if input.len() < end {
        return None;
    }
    Some((id, &input[4..end], &input[end..]))
}

fn two_digit_id(id: [u8; 2]) -> Option<u8> {
    if !id.iter().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((id[0] - b'0') * 10 + (id[1] - b'0'))
}

fn emv_crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for byte in data {
        crc ^= u16::from(*byte) << 8;
        for _ in 0..8 {
            if crc & 0x8000 != 0 {
                crc = (crc << 1) ^ 0x1021;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

fn is_hex_4(value: &[u8]) -> bool {
    value.len() == 4 && value.iter().all(|byte| byte.is_ascii_hexdigit())
}

/// EMVCo QRCPS Merchant-Presented Mode v1.1, Table 4.2 and 4.7.11.2: a
/// Merchant Account Information template (IDs 26-51) contains a mandatory
/// primitive GUID object ID "00" up to 32 characters, plus optional
/// payment-network-specific fields. The fields are validated and ignored.
fn parse_merchant_template(bytes: &[u8]) -> Option<()> {
    let mut rest = bytes;
    let mut seen = [false; 100];
    let mut has_guid = false;
    let mut count = 0usize;
    while !rest.is_empty() {
        let (id_bytes, value, after) = next_tlv(rest)?;
        let id = usize::from(two_digit_id(id_bytes)?);
        if seen[id] {
            return None;
        }
        seen[id] = true;
        let text = std::str::from_utf8(value).ok()?;
        if text.chars().any(is_forbidden_char) {
            return None;
        }
        if id == 0 {
            if text.is_empty() || text.len() > 32 || !text.is_ascii() {
                return None;
            }
            has_guid = true;
        }
        count += 1;
        if count > 64 {
            return None;
        }
        rest = after;
    }
    if !has_guid {
        return None;
    }
    Some(())
}

/// EMVCo QRCPS Merchant-Presented Mode v1.1, Table 3.8 and 4.9.1.1: the
/// Merchant Information-Language Template (ID 64) requires Language
/// Preference (ID 00, 2 letters) and Merchant Name-Alternate Language
/// (ID 01, up to 25 characters); Merchant City-Alternate Language (ID 02, up
/// to 15 characters) is optional; IDs 03-99 are RFU and refused.
fn parse_language_template(bytes: &[u8]) -> Option<()> {
    let mut rest = bytes;
    let mut seen = [false; 100];
    let mut has_language = false;
    let mut has_name = false;
    let mut count = 0usize;
    while !rest.is_empty() {
        let (id_bytes, value, after) = next_tlv(rest)?;
        let id = usize::from(two_digit_id(id_bytes)?);
        if seen[id] {
            return None;
        }
        seen[id] = true;
        let text = std::str::from_utf8(value).ok()?;
        if text.chars().any(is_forbidden_char) {
            return None;
        }
        match id {
            0 => {
                if text.len() != 2 || !text.bytes().all(|byte| byte.is_ascii_alphabetic()) {
                    return None;
                }
                has_language = true;
            }
            1 => {
                if text.is_empty() || text.chars().count() > 25 {
                    return None;
                }
                has_name = true;
            }
            2 => {
                if text.is_empty() || text.chars().count() > 15 {
                    return None;
                }
            }
            _ => return None,
        }
        count += 1;
        if count > 64 {
            return None;
        }
        rest = after;
    }
    if has_language && has_name {
        Some(())
    } else {
        None
    }
}

/// EMVCo QRCPS Merchant-Presented Mode v1.1, 4.11.1.1-4.11.1.2 and Table 4.8:
/// Unreserved Templates (IDs 80-99) must contain the primitive GUID object
/// ID "00" up to 32 characters; the other fields are context specific and
/// are validated and ignored.
fn parse_unreserved_template(bytes: &[u8]) -> Option<()> {
    let mut rest = bytes;
    let mut seen = [false; 100];
    let mut has_guid = false;
    let mut count = 0usize;
    while !rest.is_empty() {
        let (id_bytes, value, after) = next_tlv(rest)?;
        let id = usize::from(two_digit_id(id_bytes)?);
        if seen[id] {
            return None;
        }
        seen[id] = true;
        let text = std::str::from_utf8(value).ok()?;
        if text.chars().any(is_forbidden_char) {
            return None;
        }
        if id == 0 {
            if text.is_empty() || text.len() > 32 || !text.is_ascii() {
                return None;
            }
            has_guid = true;
        }
        count += 1;
        if count > 64 {
            return None;
        }
        rest = after;
    }
    if has_guid {
        Some(())
    } else {
        None
    }
}

fn parse_additional_data(bytes: &[u8], expiry: &mut Option<String>) -> Option<()> {
    let mut rest = bytes;
    let mut seen = [false; 100];
    let mut count = 0usize;
    while !rest.is_empty() {
        let (id_bytes, value, after) = next_tlv(rest)?;
        let id = usize::from(two_digit_id(id_bytes)?);
        if seen[id] {
            return None;
        }
        seen[id] = true;
        let text = std::str::from_utf8(value).ok()?;
        if text.chars().any(is_forbidden_char) {
            return None;
        }
        let explicit = text
            .strip_prefix("EXP:")
            .or_else(|| text.strip_prefix("EXPIRY:"));
        if let Some(raw) = explicit {
            if let Some(normalized) = normalize_expiry(raw) {
                *expiry = Some(normalized);
            }
        }
        count += 1;
        if count > 64 {
            return None;
        }
        rest = after;
    }
    Some(())
}

fn parse_payment(text: &str) -> Option<Understanding> {
    let bytes = text.as_bytes();
    let mut rest = bytes;
    let mut first = true;
    let mut seen = [false; 100];
    let mut objects = 0usize;
    let mut consumed = 0usize;
    let mut crc_value: Option<&str> = None;
    let mut crc_coverage_len = 0usize;
    let mut has_account = false;
    let mut accounts = Vec::new();
    let mut name: Option<String> = None;
    let mut city: Option<String> = None;
    let mut country: Option<String> = None;
    let mut currency: Option<String> = None;
    let mut amount: Option<String> = None;
    let mut expiry: Option<String> = None;
    let mut looks_single_use = false;

    while !rest.is_empty() {
        let header_start = consumed;
        let (id_bytes, value, after) = next_tlv(rest)?;
        let id = two_digit_id(id_bytes)?;
        if first {
            if id != 0 || value != b"01" {
                return None;
            }
            first = false;
        } else if id == 0 {
            return None;
        }
        if seen[usize::from(id)] {
            return None;
        }
        seen[usize::from(id)] = true;

        match id {
            0 => {}
            1 => match value {
                b"11" => looks_single_use = false,
                b"12" => looks_single_use = true,
                _ => return None,
            },
            // QRCPS v1.1, 4.7.9.1 and 4.7.10: primitive payment-system
            // Merchant Account Information IDs 02-25 are valid account fields
            // without requiring a 26-51 template.
            2..=25 => {
                has_account = true;
                let account = std::str::from_utf8(value).ok()?;
                if account.chars().any(is_forbidden_char) {
                    return None;
                }
                accounts.push(mask_account(account));
            }
            // QRCPS v1.1, 4.7.11: templates 26-51 must contain a GUID; their
            // payment-network-specific fields never say which field is the
            // account, so only "account hidden" is safe.
            26..=51 => {
                has_account = true;
                parse_merchant_template(value)?;
                accounts.push("account hidden".to_string());
            }
            52 => {
                if value.len() != 4 || !is_digits(value) {
                    return None;
                }
            }
            53 => {
                if value.len() != 3 || !is_digits(value) {
                    return None;
                }
                let numeric = std::str::from_utf8(value).ok()?;
                currency = currency_alpha(numeric);
            }
            54 => {
                let text = std::str::from_utf8(value).ok()?;
                if !is_valid_amount(text, 13, 3) {
                    return None;
                }
                amount = Some(text.to_string());
            }
            55 => {
                if !matches!(value, b"01" | b"02" | b"03") {
                    return None;
                }
            }
            56 => {
                let text = std::str::from_utf8(value).ok()?;
                if !is_valid_amount(text, 13, 3) {
                    return None;
                }
            }
            57 => {
                let text = std::str::from_utf8(value).ok()?;
                if !is_valid_percentage(text) {
                    return None;
                }
            }
            58 => {
                if value.len() != 2 || !value.iter().all(|byte| byte.is_ascii_uppercase()) {
                    return None;
                }
                country = Some(std::str::from_utf8(value).ok()?.to_string());
            }
            59 => {
                let raw = std::str::from_utf8(value).ok()?;
                strict_text(raw, 25)?;
                name = sanitize_free_text(raw, 25);
            }
            60 => {
                let raw = std::str::from_utf8(value).ok()?;
                strict_text(raw, 15)?;
                city = sanitize_free_text(raw, 15);
            }
            61 => {
                let raw = std::str::from_utf8(value).ok()?;
                if raw.chars().count() > 10 || raw.chars().any(is_forbidden_char) {
                    return None;
                }
            }
            62 => parse_additional_data(value, &mut expiry)?,
            63 => {
                if !after.is_empty() || !is_hex_4(value) {
                    return None;
                }
                crc_value = Some(std::str::from_utf8(value).ok()?);
                crc_coverage_len = header_start + 4;
            }
            64 => parse_language_template(value)?,
            80..=99 => parse_unreserved_template(value)?,
            _ => return None,
        }
        consumed = bytes.len() - after.len();
        rest = after;
        objects += 1;
        if objects > MAX_TLV_OBJECTS {
            return None;
        }
    }

    if first || !has_account {
        return None;
    }
    let crc = crc_value?;
    let computed = emv_crc16(&bytes[..crc_coverage_len]);
    if !format!("{computed:04X}").eq_ignore_ascii_case(crc) {
        return None;
    }

    let fixed_amount = amount.map(|amount| FixedAmount {
        amount,
        currency: currency.clone(),
    });
    let marks = Marks {
        fixed_amount: fixed_amount.clone(),
        looks_single_use,
        expiry,
    };
    let mut masked_details = Vec::new();
    if let Some(city) = &city {
        masked_details.push(format!("city: {city}"));
    }
    if let Some(country) = &country {
        masked_details.push(format!("country: {country}"));
    }
    if let Some(currency) = &currency {
        masked_details.push(format!("currency: {currency}"));
    }
    masked_details.extend(accounts.iter().cloned());
    let payment = PaymentSummary {
        name: name.clone(),
        city,
        country,
        currency,
        fixed_amount,
        masked_accounts: accounts,
    };
    Some(Understanding {
        kind: QrKind::Payment,
        person_label: name,
        app_label: None,
        masked_details,
        marks,
        needs_kind_choice: false,
        link: None,
        payment: Some(payment),
    })
}

// ---------------------------------------------------------------------------
// Wi-Fi codes
// ---------------------------------------------------------------------------

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Some(true),
        "false" | "0" | "no" => Some(false),
        _ => None,
    }
}

fn strip_matching_quotes(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    }
}

fn wifi_security_label(raw: &str) -> String {
    match raw.trim().to_ascii_uppercase().as_str() {
        "WPA" => "WPA".to_string(),
        "WPA2" => "WPA2".to_string(),
        "WPA3" | "SAE" => "WPA3".to_string(),
        "WEP" => "WEP".to_string(),
        "NOPASS" | "NONE" => "none".to_string(),
        _ => "other".to_string(),
    }
}

#[derive(Default)]
struct WifiState {
    auth: Option<String>,
    ssid: Option<String>,
    seen_ssid: bool,
    hidden: bool,
    seen_hidden: bool,
    password: Option<Secret>,
}

/// Any `WIFI:` payload that cannot be read safely still stays a Wi-Fi code,
/// with every detail left out.
fn wifi_without_details() -> Understanding {
    Understanding {
        kind: QrKind::Wifi,
        person_label: None,
        app_label: None,
        masked_details: Vec::new(),
        marks: Marks::default(),
        needs_kind_choice: false,
        link: None,
        payment: None,
    }
}

impl WifiState {
    fn apply(&mut self, key: &str, value: &mut String) -> Option<()> {
        let field_key = key.trim().to_ascii_uppercase();
        if field_key.is_empty()
            || field_key.len() > 8
            || !field_key.bytes().all(|byte| byte.is_ascii_alphanumeric())
        {
            return None;
        }
        match field_key.as_str() {
            "T" => {
                if self.auth.is_some() {
                    return None;
                }
                self.auth = Some(wifi_security_label(value));
            }
            "S" => {
                if self.seen_ssid {
                    return None;
                }
                self.seen_ssid = true;
                self.ssid = sanitize_free_text(strip_matching_quotes(value), MAX_LABEL_CHARS);
            }
            "P" => {
                if self.password.is_some() {
                    return None;
                }
                let owned = std::mem::take(value);
                self.password = Some(Secret::from_string(owned));
            }
            "H" => {
                if self.seen_hidden {
                    return None;
                }
                self.seen_hidden = true;
                if let Some(hidden) = parse_bool(&value.to_ascii_lowercase()) {
                    self.hidden = hidden;
                }
            }
            // E, A, I, PH2, R and other fields are accepted and ignored.
            _ => {}
        }
        Some(())
    }
}

fn push_wifi_password_field(key: &str, value: &str, out: &mut Vec<Secret>) {
    if !key.trim().eq_ignore_ascii_case("P") || value.is_empty() {
        return;
    }
    let stripped = strip_matching_quotes(value);
    if stripped != value && !stripped.is_empty() {
        out.push(Secret::from_string(stripped.to_string()));
    }
    out.push(Secret::from_string(value.to_string()));
}

const SIGN_IN_SECRET_SIGNS: &[&str] = &[
    "otpauth",
    "authenticator",
    "two-factor",
    "twofactor",
    "2fa",
    "one-timecode",
    "onetimecode",
    "setupkey",
    "secretkey",
    "recoverycode",
    "recoverykey",
    "recoveryphrase",
    "backupcodes",
];

const PASSWORD_SECRET_SIGNS: &[&str] = &[
    "wi-fipassword",
    "wifipassword",
    "password:",
    "password=",
    "passphrase",
];

fn compact_sign_text(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_whitespace())
        .flat_map(|ch| ch.to_lowercase())
        .collect()
}

fn mentions_any_sign(compact: &str, signs: &[&str]) -> bool {
    signs.iter().any(|sign| compact.contains(sign))
}

/// Whether printed text mentions a sign-in secret sign (case, space and
/// linebreak insensitive). An unsure code check still withholds all words
/// when printed text has one of these signs, because they point at sign-in
/// codes, setup keys or recovery codes.
pub fn mentions_sign_in_secret_sign(text: &str) -> bool {
    let compact = compact_sign_text(text);
    mentions_any_sign(&compact, SIGN_IN_SECRET_SIGNS)
}

/// Whether printed text mentions a sign of a secret (case, space and
/// linebreak insensitive). Used to look at PDF page pictures even when their
/// own text would otherwise be trusted. An unsure code check uses
/// [`mentions_sign_in_secret_sign`] to withhold all words, while password
/// signs only drop the lines that name them.
pub fn mentions_secret_sign(text: &str) -> bool {
    let compact = compact_sign_text(text);
    mentions_any_sign(&compact, SIGN_IN_SECRET_SIGNS)
        || mentions_any_sign(&compact, PASSWORD_SECRET_SIGNS)
}

/// Returns the Wi-Fi passwords carried by a payload so saved page text can
/// remove them. It is in-memory only and returns no secrets for other kinds.
/// Malformed `WIFI:` payloads are scanned too, because a password printed
/// beside a damaged code is still a secret.
pub fn secrets_to_remove(payload: impl AsRef<[u8]>) -> Vec<Secret> {
    let bytes = payload.as_ref();
    if bytes.is_empty() || bytes.len() > MAX_PAYLOAD_BYTES {
        return Vec::new();
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Vec::new();
    };
    let text = text.trim();
    let Some(rest) = strip_prefix_ci(text, "WIFI:") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut key = String::new();
    let mut value = String::new();
    let mut in_value = false;
    let mut escaped = false;
    let mut fields = 0usize;
    for ch in rest.chars() {
        if escaped {
            if in_value {
                value.push(ch);
            } else {
                key.push(ch);
            }
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            ':' if !in_value => in_value = true,
            ';' => {
                if in_value {
                    fields += 1;
                    if fields > 16 {
                        break;
                    }
                    push_wifi_password_field(&key, &value, &mut out);
                }
                key.clear();
                value.clear();
                in_value = false;
            }
            _ => {
                if in_value {
                    value.push(ch);
                } else {
                    key.push(ch);
                }
            }
        }
    }
    if !escaped && in_value && fields < 16 {
        push_wifi_password_field(&key, &value, &mut out);
    }
    out
}

fn push_secret_value(out: &mut Vec<Secret>, value: &str) {
    if value.is_empty() {
        return;
    }
    if out.iter().any(|secret| secret.expose() == value) {
        return;
    }
    out.push(Secret::new(value));
}

fn is_hyphen_like(ch: char) -> bool {
    matches!(
        ch,
        '-' | '\u{2010}'
            | '\u{2011}'
            | '\u{2012}'
            | '\u{2013}'
            | '\u{2014}'
            | '\u{2015}'
            | '\u{2212}'
    )
}

fn is_date_or_time_like(value: &str) -> bool {
    let parts: Vec<&str> = value
        .split(|ch: char| is_hyphen_like(ch) || matches!(ch, '/' | '.'))
        .collect();
    if parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit()))
    {
        let lens: Vec<usize> = parts.iter().map(|part| part.len()).collect();
        if (lens[0] == 4 && lens[1] <= 2 && lens[2] <= 2)
            || (lens[2] == 4 && lens[0] <= 2 && lens[1] <= 2)
        {
            return true;
        }
    }
    if value.is_ascii()
        && matches!(value.len(), 8 | 12 | 14)
        && value.chars().all(|ch| ch.is_ascii_digit())
    {
        let year: u32 = value[0..4].parse().unwrap_or(0);
        let month: u32 = value[4..6].parse().unwrap_or(0);
        let day: u32 = value[6..8].parse().unwrap_or(0);
        if (1900..=2100).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day) {
            return true;
        }
    }
    false
}

/// Whether a value carried in a payment code is shaped like an account
/// string rather than an ordinary word, short number, date or amount.
fn looks_like_account_value(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.chars().count() < 4 || is_date_or_time_like(trimmed) {
        return false;
    }
    if !trimmed.chars().any(|ch| ch.is_whitespace()) {
        if let Some((local, domain)) = trimmed.split_once('@') {
            if !local.is_empty()
                && !domain.is_empty()
                && !domain.contains('@')
                && local.chars().any(|ch| ch.is_alphanumeric())
                && domain.chars().any(|ch| ch.is_alphanumeric())
            {
                return true;
            }
        }
    }
    let chars: Vec<char> = trimmed.chars().collect();
    let has_letters = chars.iter().any(|ch| ch.is_alphabetic());
    let has_digits = chars.iter().any(|ch| ch.is_ascii_digit());
    let digit_count = chars.iter().filter(|ch| ch.is_ascii_digit()).count();
    let phone_only = chars.iter().all(|ch| {
        ch.is_ascii_digit()
            || is_hyphen_like(*ch)
            || matches!(ch, '+' | '(' | ')' | ' ' | '\u{00a0}' | '\t')
    });
    if phone_only && digit_count >= 7 {
        return true;
    }
    if trimmed.chars().any(|ch| ch.is_whitespace()) {
        return false;
    }
    let allowed = chars.iter().all(|ch| {
        ch.is_alphanumeric()
            || is_hyphen_like(*ch)
            || matches!(ch, '_' | '.' | '/' | '+' | '=' | ':' | '#' | '~')
    });
    if !allowed {
        return false;
    }
    let alnum_count = chars.iter().filter(|ch| ch.is_alphanumeric()).count();
    let has_separator = chars.iter().any(|ch| {
        is_hyphen_like(*ch) || matches!(ch, '_' | '.' | '/' | '+' | '=' | ':' | '#' | '~')
    });
    if has_letters && has_digits && alnum_count >= 8 {
        return true;
    }
    has_letters
        && !has_digits
        && has_separator
        && alnum_count >= 8
        && chars.iter().any(|ch| ch.is_uppercase())
}

fn collect_payment_values(
    bytes: &[u8],
    out: &mut Vec<Secret>,
    depth: usize,
    account_like_only: bool,
) {
    if depth > 4 {
        return;
    }
    let mut rest = bytes;
    while !rest.is_empty() {
        let Some((id_bytes, value, after)) = next_tlv(rest) else {
            return;
        };
        let Some(id) = two_digit_id(id_bytes) else {
            return;
        };
        let first_value_id = if depth == 0 { 2 } else { 1 };
        if (first_value_id..=25).contains(&id) {
            if let Ok(text) = std::str::from_utf8(value) {
                if text.len() >= 4
                    && !text.chars().any(is_forbidden_char)
                    && (!account_like_only || looks_like_account_value(text))
                {
                    push_secret_value(out, text);
                }
            }
        } else if (26..=51).contains(&id) {
            collect_payment_values(value, out, depth + 1, account_like_only);
        }
        rest = after;
    }
}

fn collect_payment_secret_values(bytes: &[u8], out: &mut Vec<Secret>, depth: usize) {
    collect_payment_values(bytes, out, depth, false);
}

fn collect_payment_reading_values(bytes: &[u8], out: &mut Vec<Secret>, depth: usize) {
    collect_payment_values(bytes, out, depth, true);
}

fn collect_otpauth_secret_values(text: &str, out: &mut Vec<Secret>) {
    if starts_with_ci(text, "otpauth://") || starts_with_ci(text, "otpauth-migration://") {
        if text.len() <= 512 {
            push_secret_value(out, text);
        }
        if let Some((_, query)) = text.split_once('?') {
            for pair in query.split('&') {
                let Some((key, raw_value)) = pair.split_once('=') else {
                    continue;
                };
                if matches!(key.to_ascii_lowercase().as_str(), "secret" | "data") {
                    push_secret_value(out, raw_value);
                    if let Some(decoded) = percent_decode(raw_value) {
                        push_secret_value(out, &decoded);
                    }
                }
            }
        }
    }
}

/// Every sensitive value carried by a payload, for refusing labels that hold
/// a secret of that code. In-memory only; callers never save or log these.
pub(crate) fn code_secrets(payload: impl AsRef<[u8]>) -> Vec<Secret> {
    let bytes = payload.as_ref();
    let mut out = secrets_to_remove(bytes);
    let Ok(text) = std::str::from_utf8(bytes) else {
        return out;
    };
    let text = text.trim();
    if text.starts_with("0002") {
        collect_payment_secret_values(text.as_bytes(), &mut out, 0);
    }
    collect_otpauth_secret_values(text, &mut out);
    out
}

/// Account-like values to remove from saved page readings of a payment code.
/// Other payloads keep using `code_secrets` for their stricter handling.
pub(crate) fn payment_reading_secrets(payload: impl AsRef<[u8]>) -> Vec<Secret> {
    let bytes = payload.as_ref();
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Vec::new();
    };
    let text = text.trim();
    if !text.starts_with("0002") {
        return Vec::new();
    }
    let mut out = Vec::new();
    collect_payment_reading_values(text.as_bytes(), &mut out, 0);
    out
}

/// Whether a short label contains any secret, ignoring case and spacing.
pub(crate) fn text_contains_secret(text: &str, secrets: &[Secret]) -> bool {
    fn compact(value: &str) -> String {
        value
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .flat_map(|ch| ch.to_lowercase())
            .collect()
    }
    if text.is_empty() || secrets.is_empty() {
        return false;
    }
    let lower = text.to_lowercase();
    let compact_text = compact(text);
    secrets.iter().any(|secret| {
        let value = secret.expose();
        if value.is_empty() {
            return false;
        }
        let value_lower = value.to_lowercase();
        let value_compact = compact(value);
        (!value_lower.is_empty() && lower.contains(&value_lower))
            || (!value_compact.is_empty() && compact_text.contains(&value_compact))
    })
}

/// Cleans a label typed by a person, refusing control and hidden characters
/// and the same length limits as saved records.
pub(crate) fn normalize_manual_label(value: Option<&str>) -> Result<Option<String>, ()> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > MAX_LABEL_CHARS
        || trimmed.len() > MAX_RECORD_LABEL_BYTES
        || trimmed.chars().any(is_forbidden_char)
    {
        return Err(());
    }
    Ok(Some(trimmed.to_string()))
}

fn parse_wifi(text: &str) -> Option<Understanding> {
    let rest = strip_prefix_ci(text, "WIFI:")?;
    let mut state = WifiState::default();
    let mut key = String::new();
    let mut value = String::new();
    let mut in_value = false;
    let mut escaped = false;
    let mut fields = 0usize;

    for ch in rest.chars() {
        if escaped {
            if in_value {
                value.push(ch);
            } else {
                key.push(ch);
            }
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            ':' if !in_value => in_value = true,
            ';' => {
                if !in_value {
                    if key.is_empty() && value.is_empty() {
                        continue;
                    }
                    return None;
                }
                state.apply(&key, &mut value)?;
                fields += 1;
                if fields > 16 {
                    return None;
                }
                key.clear();
                value.clear();
                in_value = false;
            }
            _ => {
                if in_value {
                    value.push(ch);
                } else {
                    key.push(ch);
                }
            }
        }
    }
    if escaped {
        return None;
    }
    if in_value || !key.is_empty() || !value.is_empty() {
        if in_value && !key.is_empty() {
            state.apply(&key, &mut value)?;
            fields += 1;
            if fields > 16 {
                return None;
            }
        } else {
            return None;
        }
    }
    if !state.seen_ssid {
        return None;
    }
    let ssid = state.ssid;
    let auth = state.auth.clone().unwrap_or_else(|| "none".to_string());
    // Keep the password only in a Secret; it is never shown or stored.
    let _password = state.password;

    let mut masked_details = vec![format!("security: {auth}")];
    if state.hidden {
        masked_details.push("hidden network".to_string());
    }
    Some(Understanding {
        kind: QrKind::Wifi,
        person_label: ssid,
        app_label: None,
        masked_details,
        marks: Marks::default(),
        needs_kind_choice: false,
        link: None,
        payment: None,
    })
}

// ---------------------------------------------------------------------------
// Sign-in codes
// ---------------------------------------------------------------------------

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return None;
            }
            let high = hex_value(bytes[index + 1])?;
            let low = hex_value(bytes[index + 2])?;
            out.push(high * 16 + low);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn parse_signin(text: &str) -> Option<Understanding> {
    let rest = strip_prefix_ci(text, "otpauth://")?;
    let (before_query, query) = match rest.split_once('?') {
        Some((before, query)) => (before, query),
        None => return None,
    };
    let (kind_part, raw_label) = match before_query.split_once('/') {
        Some((kind, label)) => (kind, label),
        None => (before_query, ""),
    };
    let auth_type = kind_part.to_ascii_lowercase();
    if auth_type != "totp" && auth_type != "hotp" {
        return None;
    }

    let mut secret: Option<Secret> = None;
    let mut issuer: Option<String> = None;
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let Some((key, raw_value)) = pair.split_once('=') else {
            continue;
        };
        match key.to_ascii_lowercase().as_str() {
            "secret" => {
                if secret.is_some() {
                    return None;
                }
                let decoded = percent_decode(raw_value)?;
                if decoded.is_empty() || decoded.chars().any(is_forbidden_char) {
                    return None;
                }
                secret = Some(Secret::from_string(decoded));
            }
            "issuer" => {
                if issuer.is_some() {
                    return None;
                }
                let decoded = percent_decode(raw_value)?;
                issuer = sanitize_free_text(&decoded, MAX_LABEL_CHARS);
            }
            _ => {}
        }
    }
    // The secret stays in a Secret and is dropped, overwritten, at the end.
    let _secret = secret?;

    let decoded_label = percent_decode(raw_label)?;
    let cleaned_label = clean_text(&decoded_label, MAX_DETAIL_CHARS)?;
    let (label_issuer, account) = match cleaned_label.split_once(':') {
        Some((issuer_part, account_part)) => (
            sanitize_free_text(issuer_part.trim(), MAX_LABEL_CHARS),
            account_part.trim().to_string(),
        ),
        None => (None, cleaned_label.clone()),
    };
    // Never use an unmasked account as a label: only the issuer or the
    // issuer part before ":" can become person_label.
    let person_label = issuer.or(label_issuer);

    let mut masked_details = vec![format!("type: {auth_type}")];
    if let Some(issuer) = &person_label {
        masked_details.push(format!("issuer: {issuer}"));
    }
    if !account.is_empty() {
        if let Some(detail) = account_detail(&account) {
            masked_details.push(detail);
        }
    }
    Some(Understanding {
        kind: QrKind::SignInCode,
        person_label,
        app_label: None,
        masked_details,
        marks: Marks::default(),
        needs_kind_choice: false,
        link: None,
        payment: None,
    })
}

/// Any `otpauth:` payload that cannot be read safely still stays a sign-in
/// code, with every detail left out.
fn signin_without_details() -> Understanding {
    Understanding {
        kind: QrKind::SignInCode,
        person_label: None,
        app_label: None,
        masked_details: Vec::new(),
        marks: Marks::default(),
        needs_kind_choice: false,
        link: None,
        payment: None,
    }
}

/// otpauth-migration:// exports authenticator accounts. The data carries
/// secrets, so it is recognized as a sign-in code with no details kept.
fn parse_otpauth_migration() -> Understanding {
    signin_without_details()
}

// ---------------------------------------------------------------------------
// Links
// ---------------------------------------------------------------------------

fn parse_web_link_parts(text: &str) -> Option<(String, LinkFlags)> {
    if text.is_empty()
        || text.len() > MAX_PAYLOAD_BYTES
        || text
            .chars()
            .any(|ch| ch.is_whitespace() || is_forbidden_char(ch))
    {
        return None;
    }
    let scheme_end = text.find("://")?;
    let scheme = &text[..scheme_end];
    let is_https = scheme.eq_ignore_ascii_case("https");
    let is_http = scheme.eq_ignore_ascii_case("http");
    if !is_https && !is_http {
        return None;
    }
    let rest = &text[scheme_end + 3..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return None;
    }
    // Browsers treat "\" as "/" and normalize full-width dots and slashes
    // in the authority; refuse those ambiguous forms rather than show a host
    // the browser would not go to.
    if authority.chars().any(|ch| {
        matches!(
            ch,
            '\\' | '\u{3002}' | '\u{ff0e}' | '\u{ff61}' | '\u{ff0f}' | '\u{ff3c}'
        )
    }) {
        return None;
    }
    let (user_info_before_host, host_port) = match authority.rfind('@') {
        Some(index) => (true, &authority[index + 1..]),
        None => (false, authority),
    };
    if host_port.is_empty() {
        return None;
    }
    let host_raw = if let Some(after_bracket) = host_port.strip_prefix('[') {
        let (inside, remainder) = after_bracket.split_once(']')?;
        if inside.is_empty() {
            return None;
        }
        if !remainder.is_empty() {
            let port = remainder.strip_prefix(':')?;
            if port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
        }
        format!("[{inside}]")
    } else {
        match host_port.rsplit_once(':') {
            Some((host, port)) if !host.contains(':') => {
                if host.is_empty()
                    || port.is_empty()
                    || !port.bytes().all(|byte| byte.is_ascii_digit())
                {
                    return None;
                }
                host.to_string()
            }
            Some(_) => return None,
            None => host_port.to_string(),
        }
    };
    if host_raw.is_empty() || host_raw.contains('@') || host_raw.len() > 255 {
        return None;
    }
    if host_raw.contains('%')
        || host_raw.chars().any(|ch| {
            is_forbidden_char(ch) || matches!(ch, '\\' | '\u{3002}' | '\u{ff0e}' | '\u{ff0f}')
        })
    {
        return None;
    }
    let host = host_raw.trim_end_matches('.').to_lowercase();
    if host.is_empty() || host.starts_with('.') || host.contains("..") {
        return None;
    }
    // Refuse non-canonical numeric IPv4 forms (single integers, hex, octal or
    // shortened forms) whose browser destination differs from the shown host.
    let labels: Vec<&str> = host.split('.').collect();
    let numeric_like = labels.iter().all(|label| {
        (!label.is_empty() && label.bytes().all(|byte| byte.is_ascii_digit()))
            || (label.len() >= 3
                && (label.starts_with("0x") || label.starts_with("0X"))
                && label[2..].bytes().all(|byte| byte.is_ascii_hexdigit()))
    });
    if numeric_like {
        let canonical_ipv4 = labels.len() == 4
            && labels.iter().all(|label| {
                !label.is_empty()
                    && label.bytes().all(|byte| byte.is_ascii_digit())
                    && (label.len() == 1 || !label.starts_with('0'))
                    && label.parse::<u16>().is_ok_and(|part| part <= 255)
            });
        if !canonical_ipv4 {
            return None;
        }
    }
    let lookalike_letters =
        !host.is_ascii() || host.split('.').any(|label| label.starts_with("xn--"));
    let flags = LinkFlags {
        not_https: !is_https,
        lookalike_letters,
        user_info_before_host,
    };
    Some((host, flags))
}

fn debug_link_address(address: &str) -> String {
    let Some((host, _)) = parse_web_link_parts(address) else {
        return "[link hidden]".to_string();
    };
    let Some(scheme_end) = address.find("://") else {
        return "[link hidden]".to_string();
    };
    format!("{}://{}", &address[..scheme_end], host)
}

fn parse_link(text: &str) -> Option<Understanding> {
    let (host, flags) = parse_web_link_parts(text)?;
    let masked_details = vec![format!("host: {host}")];
    Some(Understanding {
        kind: QrKind::Link,
        person_label: None,
        app_label: None,
        masked_details,
        marks: Marks::default(),
        needs_kind_choice: false,
        link: Some(LinkPreview {
            address: text.to_string(),
            host,
            flags,
        }),
        payment: None,
    })
}

// ---------------------------------------------------------------------------
// Contact cards
// ---------------------------------------------------------------------------

fn push_unique(items: &mut Vec<String>, detail: Option<String>, max: usize) {
    if items.len() >= max {
        return;
    }
    if let Some(detail) = detail {
        if !items.contains(&detail) {
            items.push(detail);
        }
    }
}

fn contact_understanding(
    person_label: Option<String>,
    org: Option<String>,
    phones: Vec<String>,
    emails: Vec<String>,
) -> Option<Understanding> {
    if person_label.is_none() && org.is_none() && phones.is_empty() && emails.is_empty() {
        return None;
    }
    let mut masked_details = Vec::new();
    if let Some(org) = &org {
        if person_label.as_deref() != Some(org.as_str()) {
            masked_details.push(format!("org: {org}"));
        }
    }
    masked_details.extend(phones);
    masked_details.extend(emails);
    masked_details.truncate(MAX_DETAILS);
    let person_label = person_label.or(org);
    Some(Understanding {
        kind: QrKind::Contact,
        person_label,
        app_label: None,
        masked_details,
        marks: Marks::default(),
        needs_kind_choice: false,
        link: None,
        payment: None,
    })
}

/// Joins folded vCard and iCalendar lines: a line starting with one space or
/// tab continues the previous line (RFC 6350 folding and RFC 5545 folding).
fn unfold_lines(text: &str) -> Option<Vec<String>> {
    let mut lines: Vec<String> = Vec::new();
    let mut physical = 0usize;
    for raw in text.lines() {
        physical += 1;
        if physical > MAX_PHYSICAL_LINES {
            return None;
        }
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(continuation) = line.strip_prefix(' ').or_else(|| line.strip_prefix('\t')) {
            let last = lines.last_mut()?;
            if last.len() + continuation.len() > MAX_PAYLOAD_BYTES {
                return None;
            }
            last.push_str(continuation);
        } else {
            lines.push(line.to_string());
            if lines.len() > MAX_LINES {
                return None;
            }
        }
    }
    Some(lines)
}

/// Decodes vCard/iCalendar text escapes: \n and \N become a line break,
/// \, \; and \\ become literal characters.
fn decode_ical_text(raw: &str) -> String {
    let mut out = String::new();
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n' | 'N') => out.push('\n'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn split_ical_components(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            current.push('\\');
            if let Some(next) = chars.next() {
                current.push(next);
            }
        } else if ch == ';' {
            out.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    out.push(current);
    out
}

/// vCard 6.2.2 N: Family;Given;Additional;Prefix;Suffix. Without FN, show
/// Given Additional Family (for example "Dela Cruz;Juan" -> "Juan Dela Cruz").
fn vcard_n_name(raw: &str) -> Option<String> {
    let components: Vec<String> = split_ical_components(raw)
        .iter()
        .map(|part| decode_ical_text(part).trim().to_string())
        .collect();
    let part = |index: usize| {
        components
            .get(index)
            .map(String::as_str)
            .filter(|value| !value.is_empty())
    };
    let family = part(0);
    let given = part(1);
    let additional = part(2);
    let prefix = part(3);
    let suffix = part(4);
    let joined = [prefix, given, additional, family, suffix]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
    if joined.is_empty() {
        None
    } else {
        sanitize_free_text(&joined, MAX_LABEL_CHARS)
    }
}

fn parse_vcard(text: &str) -> Option<Understanding> {
    let all_lines = unfold_lines(text)?;
    let first = all_lines
        .iter()
        .find(|line| !line.trim().is_empty())?
        .trim();
    let last = all_lines
        .iter()
        .rev()
        .find(|line| !line.trim().is_empty())?
        .trim();
    if !first.eq_ignore_ascii_case("BEGIN:VCARD") || !last.eq_ignore_ascii_case("END:VCARD") {
        return None;
    }
    let mut full_name: Option<String> = None;
    let mut structured_name: Option<String> = None;
    let mut org: Option<String> = None;
    let mut phones = Vec::new();
    let mut emails = Vec::new();

    for line in &all_lines {
        let line = line.trim();
        if line.is_empty()
            || line.eq_ignore_ascii_case("BEGIN:VCARD")
            || line.eq_ignore_ascii_case("END:VCARD")
        {
            continue;
        }
        let (left, value) = line.split_once(':')?;
        let property_part = left.split(';').next().unwrap_or(left);
        let property = property_part
            .rsplit('.')
            .next()
            .unwrap_or(property_part)
            .trim()
            .to_ascii_uppercase();
        let raw_value = value.trim();
        match property.as_str() {
            "FN" => {
                if full_name.is_none() {
                    full_name = sanitize_free_text(&decode_ical_text(raw_value), MAX_LABEL_CHARS);
                }
            }
            "N" => {
                if structured_name.is_none() {
                    structured_name = vcard_n_name(raw_value);
                }
            }
            "ORG" => {
                if org.is_none() {
                    let joined = split_ical_components(raw_value)
                        .iter()
                        .map(|part| decode_ical_text(part).trim().to_string())
                        .filter(|part| !part.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ");
                    org = sanitize_free_text(&joined, MAX_LABEL_CHARS);
                }
            }
            "TEL" => push_unique(&mut phones, mask_phone(&decode_ical_text(raw_value)), 4),
            "EMAIL" => push_unique(&mut emails, mask_email(&decode_ical_text(raw_value)), 4),
            _ => {}
        }
    }

    let person_label = full_name.or(structured_name).or_else(|| org.clone());
    contact_understanding(person_label, org, phones, emails)
}

fn parse_mecard(text: &str) -> Option<Understanding> {
    let rest = strip_prefix_ci(text, "MECARD:")?;
    let fields = split_semicolon_fields(rest)?;
    let mut name: Option<String> = None;
    let mut org: Option<String> = None;
    let mut phones = Vec::new();
    let mut emails = Vec::new();
    for (key, value) in fields {
        match key.trim().to_ascii_uppercase().as_str() {
            "N" => {
                if name.is_none() {
                    let ordered = if let Some((family, given)) = value.split_once(',') {
                        let family = family.trim();
                        let given = given.trim();
                        match (given.is_empty(), family.is_empty()) {
                            (true, _) => family.to_string(),
                            (_, true) => given.to_string(),
                            _ => format!("{given} {family}"),
                        }
                    } else {
                        value.trim().to_string()
                    };
                    name = sanitize_free_text(&ordered, MAX_LABEL_CHARS);
                }
            }
            "ORG" => {
                if org.is_none() {
                    org = sanitize_free_text(&value, MAX_LABEL_CHARS);
                }
            }
            "TEL" => push_unique(&mut phones, mask_phone(&value), 4),
            "EMAIL" => push_unique(&mut emails, mask_email(&value), 4),
            _ => {}
        }
    }
    contact_understanding(name, org, phones, emails)
}

// ---------------------------------------------------------------------------
// Event codes
// ---------------------------------------------------------------------------

fn parse_event(text: &str) -> Option<Understanding> {
    let unfolded = unfold_lines(text)?;
    let lines: Vec<&str> = unfolded
        .iter()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
        .collect();
    let begin = lines
        .iter()
        .position(|line| line.eq_ignore_ascii_case("BEGIN:VEVENT"))?;
    let end = lines
        .iter()
        .enumerate()
        .skip(begin + 1)
        .find(|(_, line)| line.eq_ignore_ascii_case("END:VEVENT"))?
        .0;
    let mut summary: Option<String> = None;
    let mut location: Option<String> = None;
    let mut expiry: Option<String> = None;
    let mut in_alarm = false;
    let mut fields = 0usize;
    for line in &lines[begin + 1..end] {
        if line.eq_ignore_ascii_case("BEGIN:VALARM") {
            if in_alarm {
                return None;
            }
            in_alarm = true;
            continue;
        }
        if line.eq_ignore_ascii_case("END:VALARM") {
            if !in_alarm {
                return None;
            }
            in_alarm = false;
            continue;
        }
        if in_alarm {
            // An alarm has its own SUMMARY, DESCRIPTION and other fields.
            continue;
        }
        let (left, value) = line.split_once(':')?;
        let key = left
            .split(';')
            .next()
            .unwrap_or(left)
            .trim()
            .to_ascii_uppercase();
        let raw = value.trim();
        match key.as_str() {
            "SUMMARY" => {
                if summary.is_none() {
                    summary = sanitize_free_text(&decode_ical_text(raw), MAX_LABEL_CHARS);
                }
            }
            "LOCATION" => {
                if location.is_none() {
                    location = sanitize_free_text(&decode_ical_text(raw), MAX_DETAIL_CHARS);
                }
            }
            "DTEND" | "EXPIRY" if expiry.is_none() => {
                expiry = normalize_expiry(raw);
            }
            _ => {}
        }
        fields += 1;
        if fields > MAX_LINES {
            return None;
        }
    }
    if in_alarm {
        return None;
    }
    if summary.is_none() && location.is_none() && expiry.is_none() {
        return None;
    }
    let mut masked_details = Vec::new();
    if let Some(location) = location {
        masked_details.push(format!("location: {location}"));
    }
    Some(Understanding {
        kind: QrKind::Event,
        person_label: summary,
        app_label: None,
        masked_details,
        marks: Marks {
            fixed_amount: None,
            looks_single_use: false,
            expiry,
        },
        needs_kind_choice: false,
        link: None,
        payment: None,
    })
}

// ---------------------------------------------------------------------------
// Airline boarding passes (Ticket or pass)
// ---------------------------------------------------------------------------

fn two_hex(bytes: &[u8]) -> Option<usize> {
    if bytes.len() != 2 {
        return None;
    }
    let high = usize::from(hex_value(bytes[0])?);
    let low = usize::from(hex_value(bytes[1])?);
    Some(high * 16 + low)
}

/// Optional boarding-pass section lengths must be internally consistent.
/// The optional section may be empty (length 00) or stop after any complete
/// length-prefixed part; a size that runs past the section is a contradiction.
fn valid_boarding_optional_section(conditional: &[u8]) -> bool {
    if conditional.is_empty() {
        return true;
    }
    if conditional[0] == b'>' {
        if conditional.len() < 2 || !conditional[1].is_ascii_digit() {
            return false;
        }
        if conditional.len() == 2 {
            return true;
        }
        let mut position = 2usize;
        if position + 2 > conditional.len() {
            return false;
        }
        let Some(section_a) = two_hex(&conditional[position..position + 2]) else {
            return false;
        };
        position += 2;
        if position + section_a > conditional.len() {
            return false;
        }
        position += section_a;
        if position == conditional.len() {
            return true;
        }
        if position + 2 > conditional.len() {
            return false;
        }
        let Some(section_b) = two_hex(&conditional[position..position + 2]) else {
            return false;
        };
        position += 2;
        position + section_b <= conditional.len()
    } else {
        if conditional.len() < 2 {
            return false;
        }
        let Some(section_b) = two_hex(&conditional[0..2]) else {
            return false;
        };
        2 + section_b <= conditional.len()
    }
}

/// IATA Bar Coded Boarding Pass (BCBP) version 6 layout, from the public
/// description in the MIT-licensed bcbp library (github.com/georgesmith46/bcbp,
/// README example and src/field-lengths.ts, checked 2026-12-22), with the
/// BCBP standard summary at en.wikipedia.org/wiki/Boarding_pass: format code
/// "M", one-digit number of legs, 20-character passenger name, one-character
/// electronic ticket indicator, then per leg 35 characters of mandatory fields
/// (7 PNR, 3 departure airport, 3 arrival airport, 3 carrier, 5 flight,
/// 3 flight date, 1 compartment, 4 seat, 5 check-in, 1 status) and a
/// two-hex-digit conditional section. Only the airport route is shown; the
/// booking code, ticket number, name and all other fields are secrets.
fn parse_boarding_pass(text: &str) -> Option<Understanding> {
    let bytes = text.as_bytes();
    if bytes.len() < 23
        || !bytes.is_ascii()
        || bytes.iter().any(|byte| !(0x20..=0x7e).contains(byte))
    {
        return None;
    }
    if bytes[0] != b'M' {
        return None;
    }
    let legs = match bytes[1] {
        b'1'..=b'9' => usize::from(bytes[1] - b'0'),
        _ => return None,
    };
    let mut cursor = 2usize;
    let passenger = &bytes[cursor..cursor + 20];
    if passenger.iter().all(|byte| *byte == b' ') {
        return None;
    }
    cursor += 20;
    cursor += 1; // electronic ticket indicator

    let mut routes = Vec::new();
    for _ in 0..legs {
        if cursor + 37 > bytes.len() {
            return None;
        }
        let pnr = &bytes[cursor..cursor + 7];
        cursor += 7;
        let pnr_trimmed = pnr
            .iter()
            .position(|byte| *byte == b' ')
            .map(|index| &pnr[..index])
            .unwrap_or(pnr);
        if pnr_trimmed.len() < 5
            || !pnr_trimmed
                .iter()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
        {
            return None;
        }
        let departure = &bytes[cursor..cursor + 3];
        cursor += 3;
        let arrival = &bytes[cursor..cursor + 3];
        cursor += 3;
        if !departure.iter().all(|byte| byte.is_ascii_uppercase())
            || !arrival.iter().all(|byte| byte.is_ascii_uppercase())
        {
            return None;
        }
        cursor += 3; // operating carrier designator
        cursor += 5; // flight number
        let flight_date = &bytes[cursor..cursor + 3];
        cursor += 3;
        if !flight_date.iter().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let day_of_year = u16::from(flight_date[0] - b'0') * 100
            + u16::from(flight_date[1] - b'0') * 10
            + u16::from(flight_date[2] - b'0');
        if !(1..=366).contains(&day_of_year) {
            return None;
        }
        cursor += 1; // compartment
        cursor += 4; // seat
        cursor += 5; // check-in sequence
        cursor += 1; // passenger status
        let conditional_length = two_hex(&bytes[cursor..cursor + 2])?;
        cursor += 2;
        if cursor + conditional_length > bytes.len() {
            return None;
        }
        let conditional = &bytes[cursor..cursor + conditional_length];
        cursor += conditional_length;
        if !valid_boarding_optional_section(conditional) {
            return None;
        }
        routes.push(format!(
            "{}-{}",
            std::str::from_utf8(departure).ok()?,
            std::str::from_utf8(arrival).ok()?
        ));
    }
    if cursor < bytes.len() {
        if bytes.len() - cursor < 4 || bytes[cursor] != b'^' {
            return None;
        }
        let security_length = two_hex(&bytes[cursor + 2..cursor + 4])?;
        cursor += 4;
        if cursor + security_length != bytes.len() {
            return None;
        }
    }
    let route = sanitize_free_text(&routes.join(", "), MAX_LABEL_CHARS)?;
    Some(Understanding {
        kind: QrKind::TicketOrPass,
        person_label: Some(route),
        app_label: None,
        masked_details: Vec::new(),
        marks: Marks::default(),
        needs_kind_choice: false,
        link: None,
        payment: None,
    })
}

// ---------------------------------------------------------------------------
// Suggested file names
// ---------------------------------------------------------------------------

fn label_slug(input: &str) -> String {
    let replaced = input.replace('&', "and");
    let mut cleaned = String::with_capacity(replaced.len());
    for ch in replaced.chars() {
        if is_hidden_char(ch) || ch.is_control() {
            continue;
        }
        if matches!(
            ch,
            ',' | '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
        ) {
            continue;
        }
        if ch.is_whitespace() {
            cleaned.push(' ');
        } else {
            cleaned.push(ch);
        }
    }
    cleaned
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
        .trim_matches('-')
        .to_string()
}

fn normalized_extension(extension: &str) -> String {
    let trimmed = extension.trim().trim_start_matches('.');
    if trimmed.is_empty()
        || trimmed.len() > 8
        || !trimmed.bytes().all(|byte| byte.is_ascii_alphanumeric())
    {
        return "png".to_string();
    }
    trimmed.to_ascii_lowercase()
}

/// Suggests a picture file name through the existing safe name rules.
pub fn suggested_file_name(
    person_label: Option<&str>,
    app_label: Option<&str>,
    extension: &str,
) -> String {
    let extension = normalized_extension(extension);
    let mut parts = Vec::new();
    if let Some(person) = person_label {
        let slug = label_slug(person);
        if !slug.is_empty() {
            parts.push(slug);
        }
    }
    if let Some(app) = app_label {
        let slug = label_slug(app);
        if !slug.is_empty() {
            parts.push(slug);
        }
    }
    parts.push("QR".to_string());
    let raw = format!("{}.{}", parts.join("_"), extension);
    let sanitized = paths::sanitize_component(&raw);
    if sanitized == paths::FALLBACK_COMPONENT {
        paths::sanitize_component(&format!("QR.{extension}"))
    } else {
        sanitized
    }
}

/// Adds the usual ` (2)` collision suffix inside the safe component limits.
pub fn numbered_file_name(name: &str, sequence: u64) -> String {
    paths::numbered_component(name, sequence, paths::MAX_COMPONENT_CHARS)
}

// ---------------------------------------------------------------------------
// Saved records under Vault/.ligpit/qr
// ---------------------------------------------------------------------------

/// Safe saved record stored in `Vault/.ligpit/qr/<sha256>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QrRecord {
    pub version: u32,
    pub sha256: String,
    pub last_known_rel_path: String,
    pub kind: QrKind,
    pub person_label: Option<String>,
    pub app_label: Option<String>,
    pub masked_details: Vec<String>,
    pub marks: Marks,
    /// True when any code on the picture is a sign-in code. Missing on older
    /// records means "not known" and the screen keeps the picture covered
    /// until it has been read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contains_sign_in_code: Option<bool>,
}

#[derive(Debug, Error)]
pub enum QrStoreError {
    #[error("cannot access {}: {}", path.display(), source)]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("refusing symbolic link or junction: {}", path.display())]
    Link { path: PathBuf },
    #[error("expected a directory: {}", path.display())]
    NotDirectory { path: PathBuf },
    #[error("expected a regular file: {}", path.display())]
    NotFile { path: PathBuf },
    #[error("file is too large (limit {} bytes): {}", limit, path.display())]
    TooLarge { path: PathBuf, limit: u64 },
    #[error("corrupt QR record {}: {}", path.display(), reason)]
    Corrupt { path: PathBuf, reason: String },
    #[error("unsupported QR record version {} in {}", version, path.display())]
    UnsupportedVersion { path: PathBuf, version: u32 },
    #[error("invalid content hash")]
    InvalidHash,
    #[error("invalid relative path: {reason}")]
    InvalidPath { reason: String },
    #[error("invalid QR record field {field}: {reason}")]
    InvalidField { field: &'static str, reason: String },
    #[error("content hash does not match file name: {}", path.display())]
    HashMismatch { path: PathBuf },
    #[error("cannot write {}: {source}", path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: metadata::MetadataError,
    },
}

pub fn qr_dir(vault: &Path) -> PathBuf {
    vault.join(".ligpit").join("qr")
}

pub fn record_path(vault: &Path, sha256: &str) -> PathBuf {
    qr_dir(vault).join(format!("{sha256}.json"))
}

fn kind_of(path: &Path) -> Result<Option<EntryKind>, QrStoreError> {
    fsops::entry_kind_no_follow(path).map_err(|source| QrStoreError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn ensure_real_dir(path: &Path, create: bool) -> Result<bool, QrStoreError> {
    match kind_of(path)? {
        Some(EntryKind::Dir) => Ok(true),
        Some(EntryKind::Link) => Err(QrStoreError::Link {
            path: path.to_path_buf(),
        }),
        Some(_) => Err(QrStoreError::NotDirectory {
            path: path.to_path_buf(),
        }),
        None => {
            if !create {
                return Ok(false);
            }
            match fs::create_dir(path) {
                Ok(()) => Ok(true),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    match kind_of(path)? {
                        Some(EntryKind::Dir) => Ok(true),
                        Some(EntryKind::Link) => Err(QrStoreError::Link {
                            path: path.to_path_buf(),
                        }),
                        _ => Err(QrStoreError::NotDirectory {
                            path: path.to_path_buf(),
                        }),
                    }
                }
                Err(source) => Err(QrStoreError::Io {
                    path: path.to_path_buf(),
                    source,
                }),
            }
        }
    }
}

fn check_qr_subdir(vault: &Path, create: bool) -> Result<Option<PathBuf>, QrStoreError> {
    if !ensure_real_dir(vault, false)? {
        return if create {
            Err(QrStoreError::NotDirectory {
                path: vault.to_path_buf(),
            })
        } else {
            Ok(None)
        };
    }
    let ligpit = vault.join(".ligpit");
    if !ensure_real_dir(&ligpit, create)? {
        return Ok(None);
    }
    let dir = ligpit.join("qr");
    if !ensure_real_dir(&dir, create)? {
        return Ok(None);
    }
    Ok(Some(dir))
}

fn read_capped(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, QrStoreError> {
    metadata::retry_record_read(
        || read_capped_once(path, limit),
        |error| matches!(error, QrStoreError::Io { .. }),
    )
}

fn read_capped_once(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, QrStoreError> {
    metadata::record_read_fault(path).map_err(|source| QrStoreError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    match kind_of(path)? {
        None => return Ok(None),
        Some(EntryKind::Link) => {
            return Err(QrStoreError::Link {
                path: path.to_path_buf(),
            })
        }
        Some(EntryKind::File) => {}
        Some(_) => {
            return Err(QrStoreError::NotFile {
                path: path.to_path_buf(),
            })
        }
    }
    let meta = fs::symlink_metadata(path).map_err(|source| QrStoreError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if meta.len() > limit {
        return Err(QrStoreError::TooLarge {
            path: path.to_path_buf(),
            limit,
        });
    }
    let file = File::open(path).map_err(|source| QrStoreError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| QrStoreError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    if bytes.len() as u64 > limit {
        return Err(QrStoreError::TooLarge {
            path: path.to_path_buf(),
            limit,
        });
    }
    Ok(Some(bytes))
}

fn validate_text_field(
    field: &'static str,
    value: &str,
    max_bytes: usize,
) -> Result<(), QrStoreError> {
    if value.is_empty() || value.len() > max_bytes || value.chars().any(is_forbidden_char) {
        return Err(QrStoreError::InvalidField {
            field,
            reason: "expected short single-line text".to_string(),
        });
    }
    Ok(())
}

fn validate_marks(marks: &Marks) -> Result<(), QrStoreError> {
    if let Some(fixed) = &marks.fixed_amount {
        if !is_valid_amount(&fixed.amount, 13, 3) {
            return Err(QrStoreError::InvalidField {
                field: "fixed_amount",
                reason: "expected a plain decimal amount".to_string(),
            });
        }
        if let Some(currency) = &fixed.currency {
            if currency.len() != 3 || !currency.bytes().all(|byte| byte.is_ascii_uppercase()) {
                return Err(QrStoreError::InvalidField {
                    field: "currency",
                    reason: "expected a three-letter uppercase currency code".to_string(),
                });
            }
        }
    }
    if let Some(expiry) = &marks.expiry {
        if normalize_expiry(expiry).as_deref() != Some(expiry.as_str()) {
            return Err(QrStoreError::InvalidField {
                field: "expiry",
                reason: "expected a valid normalized expiry".to_string(),
            });
        }
    }
    Ok(())
}

fn validate_record_fields(record: &QrRecord, path: &Path) -> Result<(), QrStoreError> {
    if record.version != QR_RECORD_VERSION {
        return Err(QrStoreError::UnsupportedVersion {
            path: path.to_path_buf(),
            version: record.version,
        });
    }
    if !metadata::is_valid_sha256(&record.sha256) {
        return Err(QrStoreError::InvalidHash);
    }
    if !metadata::is_valid_rel_path(&record.last_known_rel_path) {
        return Err(QrStoreError::InvalidPath {
            reason: "expected a safe relative Vault path".to_string(),
        });
    }
    if let Some(label) = &record.person_label {
        validate_text_field("person_label", label, MAX_RECORD_LABEL_BYTES)?;
    }
    if let Some(label) = &record.app_label {
        validate_text_field("app_label", label, MAX_RECORD_LABEL_BYTES)?;
    }
    if record.masked_details.len() > MAX_RECORD_DETAILS {
        return Err(QrStoreError::InvalidField {
            field: "masked_details",
            reason: "too many details".to_string(),
        });
    }
    for detail in &record.masked_details {
        validate_text_field("masked_details", detail, MAX_RECORD_DETAIL_BYTES)?;
    }
    validate_marks(&record.marks)?;
    Ok(())
}

/// Writes a safe QR record with the existing atomic replace, refusing to
/// overwrite a damaged or newer-version file.
pub fn write_record(vault: &Path, record: &QrRecord) -> Result<(), QrStoreError> {
    let path = record_path(vault, &record.sha256);
    validate_record_fields(record, &path)?;
    let Some(_dir) = check_qr_subdir(vault, true)? else {
        return Err(QrStoreError::NotDirectory {
            path: vault.to_path_buf(),
        });
    };
    match kind_of(&path)? {
        None => {}
        Some(EntryKind::File) => {
            read_record(vault, &record.sha256)?;
        }
        Some(EntryKind::Link) => return Err(QrStoreError::Link { path }),
        Some(_) => return Err(QrStoreError::NotFile { path }),
    }
    let mut bytes = serde_json::to_vec_pretty(record).map_err(|_| QrStoreError::Corrupt {
        path: path.clone(),
        reason: "record could not be saved".to_string(),
    })?;
    bytes.push(b'\n');
    if bytes.len() as u64 > MAX_QR_RECORD_BYTES {
        return Err(QrStoreError::TooLarge {
            path,
            limit: MAX_QR_RECORD_BYTES,
        });
    }
    metadata::atomic_replace_file(&path, &bytes).map_err(|source| QrStoreError::Write {
        path: path.clone(),
        source,
    })
}

/// Records whether any code on the picture is a sign-in code, keeping every
/// other field (including labels a person typed) as it is. Missing, damaged
/// and newer records are left alone. Returns true only when the file changed.
pub(crate) fn set_record_contains_sign_in_code(vault: &Path, sha256: &str, contains: bool) -> bool {
    let path = record_path(vault, sha256);
    for _ in 0..16 {
        let Ok(before) = std::fs::read(&path) else {
            return false;
        };
        let Ok(Some(mut record)) = read_record(vault, sha256) else {
            // Missing, damaged or newer records are left alone.
            return false;
        };
        if record.contains_sign_in_code == Some(contains) {
            return false;
        }
        // If the file changed while it was being read, read it again.
        if std::fs::read(&path).ok().as_deref() != Some(before.as_slice()) {
            continue;
        }
        record.contains_sign_in_code = Some(contains);
        let Ok(mut bytes) = serde_json::to_vec_pretty(&record) else {
            return false;
        };
        bytes.push(b'\n');
        if bytes.len() as u64 > MAX_QR_RECORD_BYTES {
            return false;
        }
        #[cfg(debug_assertions)]
        if let Some(pause) = testing::take_sign_in_save_pause(sha256) {
            pause.enter();
        }
        // Just before replacing the file, the metadata writer checks that the
        // record on disk is still byte for byte what was read. If not, read
        // it again; a newer or damaged record will then be left alone.
        match metadata::atomic_replace_file_if_unchanged(&path, &before, &bytes) {
            Ok(true) => return true,
            Ok(false) => continue,
            Err(_) => return false,
        }
    }
    false
}

/// True when two saved record byte strings hold the same record apart from
/// the automatic "contains a sign-in code" answer filled by the full check.
pub(crate) fn records_unchanged_apart_from_sign_in(written: &[u8], current: &[u8]) -> bool {
    let strip = |bytes: &[u8]| -> Option<serde_json::Value> {
        let mut value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
        value.as_object_mut()?.remove("contains_sign_in_code");
        Some(value)
    };
    matches!((strip(written), strip(current)), (Some(written), Some(current)) if written == current)
}

#[cfg(debug_assertions)]
thread_local! {
    static RECORD_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn note_record_read() {
    #[cfg(debug_assertions)]
    RECORD_READS.with(|reads| reads.set(reads.get() + 1));
}

/// Test helpers for counting saved-record reads on this thread. Compiled out of release.
#[cfg(debug_assertions)]
#[doc(hidden)]
pub mod testing {
    use super::RECORD_READS;
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    pub fn reset_record_reads() {
        RECORD_READS.with(|reads| reads.set(0));
    }

    pub fn record_reads() -> usize {
        RECORD_READS.with(|reads| reads.get())
    }

    /// A test-controlled pause placed between reading a saved record and
    /// replacing it, to force a change on disk in that gap.
    pub struct SavePause {
        started: Mutex<bool>,
        released: Mutex<bool>,
        started_cv: Condvar,
        released_cv: Condvar,
    }

    impl SavePause {
        fn new() -> Self {
            Self {
                started: Mutex::new(false),
                released: Mutex::new(false),
                started_cv: Condvar::new(),
                released_cv: Condvar::new(),
            }
        }

        pub(crate) fn enter(&self) {
            *self.started.lock().unwrap_or_else(|p| p.into_inner()) = true;
            self.started_cv.notify_all();
            let mut released = self.released.lock().unwrap_or_else(|p| p.into_inner());
            while !*released {
                released = self
                    .released_cv
                    .wait(released)
                    .unwrap_or_else(|p| p.into_inner());
            }
        }

        pub fn wait_started(&self, timeout: Duration) -> bool {
            let deadline = Instant::now() + timeout;
            let mut started = self.started.lock().unwrap_or_else(|p| p.into_inner());
            while !*started {
                let now = Instant::now();
                if now >= deadline {
                    return false;
                }
                let (next, _) = self
                    .started_cv
                    .wait_timeout(started, deadline - now)
                    .unwrap_or_else(|p| p.into_inner());
                started = next;
            }
            true
        }

        pub fn release(&self) {
            *self.released.lock().unwrap_or_else(|p| p.into_inner()) = true;
            self.released_cv.notify_all();
        }
    }

    /// One entry for each waiting test, so tests that run together never take
    /// or replace each other's pause.
    static SIGN_IN_SAVE_PAUSE: Mutex<Vec<(Arc<SavePause>, String)>> = Mutex::new(Vec::new());

    pub fn pause_next_sign_in_save(sha256: &str) -> Arc<SavePause> {
        let pause = Arc::new(SavePause::new());
        SIGN_IN_SAVE_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((Arc::clone(&pause), sha256.to_string()));
        pause
    }

    pub(crate) fn take_sign_in_save_pause(sha256: &str) -> Option<Arc<SavePause>> {
        let mut slot = SIGN_IN_SAVE_PAUSE.lock().unwrap_or_else(|p| p.into_inner());
        let index = slot.iter().position(|(_, wanted)| wanted == sha256)?;
        Some(slot.remove(index).0)
    }
}

static PENDING_SIGN_IN: LazyLock<Mutex<HashSet<(PathBuf, String)>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

/// Marks that the full check has an answer for this picture's record, but the
/// content gate is busy so the record file has not been updated yet. Until it
/// is saved, every reader sees the picture as "may hold a sign-in code".
pub(crate) fn mark_sign_in_pending(vault: &Path, sha256: &str) {
    PENDING_SIGN_IN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert((vault.to_path_buf(), sha256.to_string()));
}

pub(crate) fn clear_sign_in_pending(vault: &Path, sha256: &str) {
    PENDING_SIGN_IN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(&(vault.to_path_buf(), sha256.to_string()));
}

fn sign_in_is_pending(vault: &Path, sha256: &str) -> bool {
    PENDING_SIGN_IN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .contains(&(vault.to_path_buf(), sha256.to_string()))
}

/// Reads a safe QR record strictly. Returns `None` when the file is absent;
/// damaged files, newer versions and links are errors, never silently used.
pub fn read_record(vault: &Path, sha256: &str) -> Result<Option<QrRecord>, QrStoreError> {
    note_record_read();
    if !metadata::is_valid_sha256(sha256) {
        return Err(QrStoreError::InvalidHash);
    }
    if check_qr_subdir(vault, false)?.is_none() {
        return Ok(None);
    }
    let path = record_path(vault, sha256);
    let bytes = match read_capped(&path, MAX_QR_RECORD_BYTES)? {
        None => return Ok(None),
        Some(bytes) => bytes,
    };
    let metadata::UniqueJsonValue(value) =
        serde_json::from_slice(&bytes).map_err(|_| QrStoreError::Corrupt {
            path: path.clone(),
            reason: "expected valid JSON with no repeated fields".to_string(),
        })?;
    let Some(object) = value.as_object() else {
        return Err(QrStoreError::Corrupt {
            path,
            reason: "expected a JSON object".to_string(),
        });
    };
    let version = object
        .get("version")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| QrStoreError::Corrupt {
            path: path.clone(),
            reason: "missing or invalid version".to_string(),
        })?;
    if version != u64::from(QR_RECORD_VERSION) {
        return Err(QrStoreError::UnsupportedVersion {
            path,
            version: u32::try_from(version).unwrap_or(u32::MAX),
        });
    }
    let record: QrRecord = serde_json::from_value(value).map_err(|_| QrStoreError::Corrupt {
        path: path.clone(),
        reason: "record fields do not match version 1".to_string(),
    })?;
    validate_record_fields(&record, &path)?;
    if record.sha256 != sha256 {
        return Err(QrStoreError::HashMismatch { path });
    }
    let mut record = record;
    if record.contains_sign_in_code != Some(true) && sign_in_is_pending(vault, sha256) {
        record.contains_sign_in_code = None;
    }
    Ok(Some(record))
}

// ---------------------------------------------------------------------------
// QR Codes folder, picture classification and basket records
// ---------------------------------------------------------------------------

/// Top folder for pictures that are mainly a QR code. Not a seventh drawer.
pub(crate) const QR_CODES_FOLDER: &str = "QR Codes";

// A picture is only a candidate when one detected code polygon fills at
// least this much of the page. Everything else stays ordinary paper without
// reading any words. Words read from a candidate then decide.
const MIN_CODE_AREA_FRACTION: f64 = 0.04;

pub(crate) fn kind_folder_name(kind: QrKind) -> String {
    paths::sanitize_component(kind.display_name())
}

pub(crate) fn kind_from_folder_name(name: &str) -> Option<QrKind> {
    let key = paths::collision_key(name);
    QrKind::ALL.iter().copied().find(|kind| {
        paths::collision_key(kind.display_name()) == key
            || kind.as_str().eq_ignore_ascii_case(name)
            || legacy_kind_folder_names(*kind)
                .iter()
                .any(|legacy| paths::collision_key(legacy) == key)
    })
}

/// Folder words used by earlier builds, kept readable after the display
/// names changed.
fn legacy_kind_folder_names(kind: QrKind) -> &'static [&'static str] {
    match kind {
        QrKind::SignInCode => &["Sign-in code"],
        QrKind::Other => &["Other"],
        _ => &[],
    }
}

pub(crate) fn is_qr_rel_path(rel_path: &str) -> bool {
    let normalized = metadata::normalize_rel_path(rel_path);
    let Some(first) = normalized.split('/').next() else {
        return false;
    };
    paths::collision_key(first) == paths::collision_key(QR_CODES_FOLDER)
}

fn picture_path(vault: &Path, rel_path: &str) -> PathBuf {
    rel_path
        .split('/')
        .filter(|part| !part.is_empty())
        .fold(vault.to_path_buf(), |path, part| path.join(part))
}

fn polygon_area(corners: &[[f32; 2]; 4]) -> f64 {
    let mut twice = 0.0f64;
    for index in 0..4 {
        let [x1, y1] = corners[index];
        let [x2, y2] = corners[(index + 1) % 4];
        twice += f64::from(x1) * f64::from(y2) - f64::from(x2) * f64::from(y1);
    }
    (twice.abs() * 0.5).clamp(0.0, 1.0)
}

/// A candidate picture whose code fills enough of the page, together with
/// the decoded image and codes so the reading can be handed to the queue.
pub(crate) struct QrCandidate {
    pub(crate) understanding: Understanding,
    pub(crate) image: Arc<image::DynamicImage>,
    pub(crate) codes: Vec<crate::qr_detect::DetectedCode>,
}

/// True when any code on the picture is a sign-in code.
pub(crate) fn codes_contain_sign_in(codes: &[crate::qr_detect::DetectedCode]) -> bool {
    codes
        .iter()
        .any(|code| understand(code.payload.expose()).kind == QrKind::SignInCode)
}

/// Understands the picture's codes together. One code keeps its kind; several
/// codes of the same kind keep that kind, while mixed kinds become `Other`.
pub(crate) fn understanding_for_codes(
    codes: &[crate::qr_detect::DetectedCode],
) -> Option<Understanding> {
    let first = codes.first()?;
    let mut understanding = understand(first.payload.expose());
    let first_kind = understanding.kind;
    if codes
        .iter()
        .skip(1)
        .any(|code| understand(code.payload.expose()).kind != first_kind)
    {
        understanding.kind = QrKind::Other;
    }
    Some(understanding)
}

fn fill_luma_grid(
    dst: &mut [u8],
    gw: usize,
    gh: usize,
    width: usize,
    height: usize,
    bytes: &[u8],
    channels: usize,
) {
    let mut xs = Vec::with_capacity(gw);
    for gx in 0..gw {
        let x0 = ((gx as u64 * width as u64) / gw as u64) as usize;
        let x1 = (((gx as u64 + 1) * width as u64) / gw as u64) as usize;
        let second = if x1 > x0 + 1 { x0 + (x1 - x0) / 2 } else { x0 };
        xs.push((x0.min(width - 1), second.min(width - 1)));
    }
    let mut ys = Vec::with_capacity(gh);
    for gy in 0..gh {
        let y0 = ((gy as u64 * height as u64) / gh as u64) as usize;
        let y1 = (((gy as u64 + 1) * height as u64) / gh as u64) as usize;
        let second = if y1 > y0 + 1 { y0 + (y1 - y0) / 2 } else { y0 };
        ys.push((y0.min(height - 1), second.min(height - 1)));
    }
    if channels == 3 {
        let stride = width * 3;
        for (gy, &(ya, yb)) in ys.iter().enumerate() {
            let row_a = ya * stride;
            let row_b = yb * stride;
            let row = gy * gw;
            for gx in 0..gw {
                let (xa, xb) = xs[gx];
                let a = row_a + xa * 3;
                let b = row_a + xb * 3;
                let c = row_b + xa * 3;
                let d = row_b + xb * 3;
                let sum = (u32::from(bytes[a]) * 2
                    + u32::from(bytes[a + 1]) * 5
                    + u32::from(bytes[a + 2])
                    + u32::from(bytes[b]) * 2
                    + u32::from(bytes[b + 1]) * 5
                    + u32::from(bytes[b + 2])
                    + u32::from(bytes[c]) * 2
                    + u32::from(bytes[c + 1]) * 5
                    + u32::from(bytes[c + 2])
                    + u32::from(bytes[d]) * 2
                    + u32::from(bytes[d + 1]) * 5
                    + u32::from(bytes[d + 2]))
                    / 32;
                dst[row + gx] = sum as u8;
            }
        }
        return;
    }
    for (gy, &(ya, yb)) in ys.iter().enumerate() {
        let row = gy * gw;
        for gx in 0..gw {
            let (xa, xb) = xs[gx];
            let mut sum = 0u32;
            for sy in [ya, yb] {
                for sx in [xa, xb] {
                    let index = (sy * width + sx) * channels;
                    let value = match channels {
                        1 | 2 => u32::from(bytes[index]),
                        _ => {
                            let r = u32::from(bytes[index]);
                            let g = u32::from(bytes[index + 1]);
                            let b = u32::from(bytes[index + 2]);
                            (r * 2 + g * 5 + b) / 8
                        }
                    };
                    sum += value;
                }
            }
            dst[row + gx] = (sum / 4) as u8;
        }
    }
}

pub(crate) fn luma_grid(image: &image::DynamicImage, grid_w: u32, grid_h: u32) -> Vec<u8> {
    let (gw, gh) = (grid_w as usize, grid_h as usize);
    let (width, height) = (image.width(), image.height());
    let mut grid = vec![0u8; gw * gh];
    if width == 0 || height == 0 {
        return grid;
    }
    match image {
        image::DynamicImage::ImageLuma8(buffer) => fill_luma_grid(
            &mut grid,
            gw,
            gh,
            width as usize,
            height as usize,
            buffer.as_raw(),
            1,
        ),
        image::DynamicImage::ImageLumaA8(buffer) => fill_luma_grid(
            &mut grid,
            gw,
            gh,
            width as usize,
            height as usize,
            buffer.as_raw(),
            2,
        ),
        image::DynamicImage::ImageRgb8(buffer) => fill_luma_grid(
            &mut grid,
            gw,
            gh,
            width as usize,
            height as usize,
            buffer.as_raw(),
            3,
        ),
        image::DynamicImage::ImageRgba8(buffer) => fill_luma_grid(
            &mut grid,
            gw,
            gh,
            width as usize,
            height as usize,
            buffer.as_raw(),
            4,
        ),
        _ => {
            let rgb = image.to_rgb8();
            fill_luma_grid(
                &mut grid,
                gw,
                gh,
                width as usize,
                height as usize,
                rgb.as_raw(),
                3,
            );
        }
    }
    grid
}

fn analyze_candidate_picture(
    image: &image::DynamicImage,
) -> Option<(Understanding, Vec<crate::qr_detect::DetectedCode>)> {
    let codes = crate::qr_detect::detect_codes_for_classification(image).ok()?;
    if codes.is_empty() {
        return None;
    }
    let enough = codes
        .iter()
        .map(|code| polygon_area(&code.corners))
        .any(|area| area.is_finite() && area >= MIN_CODE_AREA_FRACTION);
    if !enough {
        return None;
    }
    let understanding = understanding_for_codes(&codes)?;
    Some((understanding, codes))
}

/// Returns the decoded candidate when one code fills enough of the picture.
/// Ordinary photos and pages with only a small code return `None` without
/// reading any words.
pub(crate) fn find_qr_candidate(path: &Path) -> Option<QrCandidate> {
    let ext = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !crate::intake::is_image_extension(&ext) {
        return None;
    }
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > crate::decode::MAX_IMAGE_BYTES {
        return None;
    }
    let (width, height) = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    if width == 0
        || height == 0
        || width > crate::decode::MAX_IMAGE_EDGE_PX
        || height > crate::decode::MAX_IMAGE_EDGE_PX
        || pixels > crate::decode::MAX_IMAGE_PIXELS
    {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    if bytes.len() as u64 > crate::decode::MAX_IMAGE_BYTES {
        return None;
    }
    let image = crate::decode::decode_bytes(&bytes).ok()?;
    let (understanding, codes) = analyze_candidate_picture(&image)?;
    Some(QrCandidate {
        understanding,
        image: Arc::new(image),
        codes,
    })
}

/// A small read-only probe used by the picture test helpers. It never saves
/// or logs payload details.
#[doc(hidden)]
pub fn probe_picture_classification(path: &Path) -> Option<(f64, usize, String)> {
    let bytes = fs::read(path).ok()?;
    let image = crate::decode::decode_bytes(&bytes).ok()?;
    let codes = crate::qr_detect::detect_codes_for_classification(&image).ok()?;
    let area = codes
        .iter()
        .map(|code| polygon_area(&code.corners))
        .fold(0.0f64, f64::max);
    let understanding = understanding_for_codes(&codes)?;
    Some((area, 0, understanding.kind.as_str().to_string()))
}

/// Test helper: true when the picture is a pixel candidate for QR Codes.
#[doc(hidden)]
pub fn is_mainly_code_picture(path: &Path) -> bool {
    find_qr_candidate(path).is_some()
}

static PAPER_SIGN_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"\btotal\b",
        r"\bkabuuan(?:g)?(?:\s+halaga)?\b",
        r"\bamount\s+due\b",
        r"\bhalagang\s+dapat\s+bayaran\b",
        r"\bkailangang\s+bayaran\b",
        r"\bpaid\b",
        r"\bbayad\s+na\b",
        r"\bnabayaran\b",
        r"\bchange\b",
        r"\bsukli\b",
        r"\bbalance\b",
        r"\bbalanse\b",
        r"\bnatitira(?:ng\s+halaga)?\b",
        r"\bdeposit\b",
        r"\bdeposito\b",
        r"\bpaunang\s+bayad\b",
        r"\breceipt\b",
        r"\bresibo\b",
        r"\bpayment\s+sent\b",
        r"\bmoney\s+sent\b",
        r"\bsent\s+successfully\b",
        r"\bnaipadala\b",
        r"\bipinadala\b",
        r"\blibrary\s+card\b",
        r"\bborrower\b",
        r"\bopisyal\s+na\s+resibo\b",
        r"\binvoice\b",
        r"\bor\.?\s*(?:no\.?|number|num|#)",
        r"\bo\.?\s*r\.?\s*(?:no\.?|number|num|#)",
        r"\bbill\b",
        r"\bbilling\b",
        r"\bsingil\b",
        r"\b(?:claim|stub|parking|admit|queue|pickup|pick-up|repair|voucher|coupon|label|identification|slip|ticket)\b",
        r"\bid\s+card\b",
        r"\bhello\b",
        r"\bhi\s+there\b",
        r"\baccount\s*(?:no\.?|number|num|#)",
        r"\bacct\.?\s*(?:no\.?|number|num|#)",
        r"\bnumero\s+ng\s+account\b",
        r"\bdue\b",
        r"\boverdue\b",
        r"\btakdang\s+petsa\b",
        r"\bdapat\s+bayaran\b",
        r"\bbayaran\s+bago\b",
        r"\bmagbayad\s+bago\b",
        r"\bbayad\s+bago\b",
        r"\bhuling\s+araw\b",
        r"\bwarrant(?:y|ies)\b",
        r"\bguarantee[ds]?\b",
        r"\bgarantiya\b",
        r"\bserial\b",
        r"\bs\s*/\s*n\b",
        r"\bnumero\s+ng\s+serye\b",
        r"\bvalid\s+(?:until|thru|through|to)\b",
        r"\bvalidity\b",
        r"\bexpir(?:es|y|ation)\b",
        r"\bvalid\s+hanggang\b",
        r"\bref(?:erence)?\s*(?:no\.?|number|num|#)",
        r"\breference\s*:",
        r"\bref\s*:",
        r"\bref(?:erence)?\s+[a-z0-9-]*\d",
        r"\b(?:job|ticket)\s*(?:no\.?|number|num|#)",
        r"\bjob\s+order\b",
        r"\bnumero\s+ng\s+(?:trabaho|tiket)\b",
        r"\bdate\s+of\s+purchase\b",
        r"\bpurchase\s+date\b",
        r"\bpetsa\s+ng\s+pagbili\b",
        r"\bbinili\s+noong\b",
        r"\bbought\s+on\b",
        r"\b(?:total|subtotal|amount|balance|paid|payable|due|deposit|change|cash|price|fee|cost|charge|discount|tax|vat|tip|payment|bayad|halaga|kabuuan|sukli|balanse|deposito|gastos|singil|presyo|tawad)\b[^a-z0-9]{0,16}(?:₱|\$|€|£|¥|p\.?|php|usd|sgd|aud|cad|eur|gbp|jpy|cny|inr|idr|myr|thb|vnd|krw|aed|sar|chf|mxn|brl|zar)?\s*[0-9][0-9,]*(?:\.[0-9]{1,2})?",
    ]
    .into_iter()
    .map(|pattern| Regex::new(pattern).expect("paper sign pattern compiles"))
    .collect()
});

static LINK_CARD_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:scan|menu|website|site|visit|open|page|details|learn|more|follow|join|download|app|book|table|view|gallery|tap|info|shop|online|event|map|connect|link|code|contact|save|call|email|order|directions|location|review|rate|whatsapp|instagram|facebook|tiktok|youtube|browse|explore|discover|start|chat|help|support)\b")
        .expect("link card words pattern compiles")
});

static PAYMENT_CARD_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:pay|paying|payment|transfer|receive|receiving|send\s+money|bank|banking|wallet|merchant|counter|checkout|cashier|bayad|magbayad|bayaran|ipadala|padala|tanggap|tumanggap|bangko|pitaka)\b")
        .expect("payment card words pattern compiles")
});

static MONEY_DATE_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        // A currency symbol or code before or after an amount.
        r"(?:₱|\$|€|£|¥|₹|₩|₫|฿|¢|₺|₽|₪)\s*\d",
        r"\b(?:php|usd|sgd|aud|cad|eur|gbp|jpy|cny|inr|idr|myr|thb|vnd|krw|aed|sar|qar|kwd|bhd|omr|chf|sek|nok|dkk|pln|czk|huf|zar|ngn|kes|egp|brl|mxn|ars|clp|cop|rub|uah|ils|twd|hkd|pkr|bdt|lkr|npr|peso|pesos)\.?\s*\d",
        r"\d[\d,]*(?:\.\d{1,2})?\s*(?:₱|\$|€|£|¥|php|usd|sgd|aud|cad|eur|gbp|jpy|cny|inr|idr|myr|thb|vnd|krw|aed|sar|qar|kwd|bhd|omr|chf|sek|nok|dkk|pln|czk|huf|zar|ngn|kes|egp|brl|mxn|ars|clp|cop|rub|uah|ils|twd|hkd|pkr|bdt|lkr|npr)\b",
        r"(?:^| )p\.?\s*\d[\d,]*(?:\.\d{1,2})?",
        // A full date with a year, numeric or with a month name.
        r"\b\d{4}[-/.]\d{1,2}[-/.]\d{1,2}\b",
        r"\b\d{1,2}[-/.]\d{1,2}[-/.]\d{2,4}\b",
        r"\b(?:jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|jun(?:e)?|jul(?:y)?|aug(?:ust)?|sep(?:t|tember)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?|ene|peb|mar|abr|may|hun|hul|ago|set|okt|nob|dis)\.?\s+\d{1,2}(?:st|nd|rd|th)?,?\s+\d{4}\b",
        r"\b\d{1,2}(?:st|nd|rd|th)?\s+(?:jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|jun(?:e)?|jul(?:y)?|aug(?:ust)?|sep(?:t|tember)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?|ene|peb|abr|hun|hul|ago|set|okt|nob|dis)[a-z]*\.?,?\s+\d{4}\b",
    ]
    .into_iter()
    .map(|pattern| Regex::new(pattern).expect("money or date pattern compiles"))
    .collect()
});

static HIDDEN_ACCOUNT_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"\b(?:account|acct)\.?\s*(?:no\.?|number|num|#)?\s*[:#-]?\s*(?:ending|ends\s+in|hidden)\s+[a-z0-9•*·-]{2,12}\b",
        r"\b(?:account|acct)\.?\s*(?:no\.?|number|num|#)?\s*[:#-]?\s*(?:[•*·x]+[\s-]*)+[a-z0-9]{2,12}\b",
    ]
    .into_iter()
    .map(|pattern| Regex::new(pattern).expect("hidden account pattern compiles"))
    .collect()
});

static PHONE_NUMBER_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\+?\(?\d[\d(). -]{5,}\d").expect("phone number pattern compiles")
});

static LINK_PAPER_DATA_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"\b\d{1,4}[-/.]\d{1,2}[-/.]\d{1,4}\b",
        r"(?:₱|\$|€|£|¥)\s*\d",
        r"\b(?:php|usd|sgd|aud|cad|eur|gbp|jpy|cny|inr|idr|myr|thb|vnd|krw|aed|sar|chf|mxn|brl|zar)\.?\s*\d",
        r"\b\d{6,}\b",
        r"\b(?:jan|feb|mar|apr|may|jun|jul|aug|sep|sept|oct|nov|dec)[a-z]*\.?\s+\d{1,2}\b",
    ]
    .into_iter()
    .map(|pattern| Regex::new(pattern).expect("link paper data pattern compiles"))
    .collect()
});

fn normalized_words(text: &str) -> String {
    let lowered = text.to_lowercase();
    let mut out = String::with_capacity(lowered.len());
    let mut in_space = false;
    for ch in lowered.chars() {
        if ch.is_whitespace() {
            if !in_space {
                out.push(' ');
                in_space = true;
            }
        } else {
            out.push(ch);
            in_space = false;
        }
    }
    out
}

/// Payment, contact and Wi-Fi cards sometimes print a phone number or a
/// masked account number. Those are not signs of a paper.
fn without_card_numbers(text: &str) -> String {
    let mut cleaned = text.to_string();
    for pattern in HIDDEN_ACCOUNT_PATTERNS.iter() {
        cleaned = pattern.replace_all(&cleaned, " ").into_owned();
    }
    cleaned = PHONE_NUMBER_PATTERN.replace_all(&cleaned, " ").into_owned();
    cleaned
}

fn has_paper_sign(kind: QrKind, text: &str) -> bool {
    if text.trim().is_empty() {
        return false;
    }
    let normalized = normalized_words(text);
    if MONEY_DATE_PATTERNS
        .iter()
        .any(|pattern| pattern.is_match(&normalized))
    {
        return true;
    }
    let checked = match kind {
        QrKind::Payment | QrKind::Contact | QrKind::Wifi => without_card_numbers(&normalized),
        _ => normalized,
    };
    if checked.trim().is_empty() {
        return false;
    }
    // Phone and hidden-account numbers are allowed on payment, contact and
    // Wi-Fi code cards only; everywhere else a phone number is a paper sign.
    if !matches!(kind, QrKind::Payment | QrKind::Contact | QrKind::Wifi)
        && PHONE_NUMBER_PATTERN.is_match(&checked)
    {
        return true;
    }
    if PAPER_SIGN_PATTERNS
        .iter()
        .any(|pattern| pattern.is_match(&checked))
    {
        return true;
    }
    let suggestion = crate::rules::suggest(crate::rules::SuggestInput {
        filename: "",
        text: &checked,
        today: chrono::Local::now().date_naive(),
        date_order: crate::rules::system_date_order(),
        exif_date: None,
        modified_date: None,
    });
    if suggestion.shelf.is_some() || suggestion.doc_kind != crate::rules::DocKind::Unknown {
        return true;
    }
    let reading = crate::amounts::read_total(
        &checked,
        crate::amounts::DocumentKind::Receipt,
        &crate::amounts::ReadContext::default(),
    );
    reading.total_minor.is_some()
        && !matches!(reading.reason, "unlabeled_amount" | "no_total_label")
}

/// Decides whether a candidate picture is a code after its words were read.
/// Any paper sign sends it to Inbox. An amount with a currency or a full date
/// outside the code means Inbox for every kind. Other/plain text and plain
/// links get the whole link care: short lines, no receipt-like numbers and a
/// code-card cue word when there are words.
/// A very short name with no digits: at most two trimmed lines, each at most
/// 24 characters, and no colon label prefix. Measured on invented counter
/// signs and short papers: shop/person names fit while paper labels are caught
/// by paper-word signs, dates, amounts, phone numbers or digits first.
const SHORT_NAME_MAX_LINES: usize = 2;
const SHORT_NAME_MAX_LINE_CHARS: usize = 24;

fn is_short_name_only(text: &str) -> bool {
    if text.chars().any(|ch| ch.is_numeric()) {
        return false;
    }
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() || lines.len() > SHORT_NAME_MAX_LINES {
        return false;
    }
    lines.iter().all(|line| {
        let count = line.chars().count();
        count > 0
            && count <= SHORT_NAME_MAX_LINE_CHARS
            && !line.contains(':')
            && line.chars().any(|ch| ch.is_alphabetic())
    })
}

pub(crate) fn words_allow_code(kind: QrKind, text: &str) -> bool {
    if has_paper_sign(kind, text) {
        return false;
    }
    if matches!(kind, QrKind::Link | QrKind::Other) && text.chars().any(|ch| ch.is_alphanumeric()) {
        let normalized = normalized_words(text);
        let lines = text.lines().filter(|line| !line.trim().is_empty()).count();
        let card_cue =
            LINK_CARD_WORDS.is_match(&normalized) || PAYMENT_CARD_WORDS.is_match(&normalized);
        if lines > 3
            || LINK_PAPER_DATA_PATTERNS
                .iter()
                .any(|pattern| pattern.is_match(&normalized))
            || (!card_cue && !is_short_name_only(text))
        {
            return false;
        }
    }
    true
}

/// Makes the safe record for a picture already inside QR Codes, using the
/// first readable code or the kind folder when the picture cannot be read.
pub(crate) fn record_for_qr_picture(vault: &Path, rel_path: &str, sha256: &str) -> QrRecord {
    let kind_from_folder = rel_path
        .split('/')
        .nth(1)
        .and_then(kind_from_folder_name)
        .unwrap_or(QrKind::Other);
    let path = picture_path(vault, rel_path);
    let bytes = fs::read(&path).ok();
    let mut full_look_found_no_code = false;
    if let Some(bytes) = bytes.filter(|bytes| bytes.len() as u64 <= crate::decode::MAX_IMAGE_BYTES)
    {
        if let Ok(image) = crate::decode::decode_bytes(&bytes) {
            match crate::qr_detect::check_codes(&image) {
                crate::qr_detect::CodeCheck::Codes(codes) => {
                    if let Some(understanding) = understanding_for_codes(&codes) {
                        let mut record = understanding.record(sha256, rel_path);
                        record.contains_sign_in_code = Some(codes_contain_sign_in(&codes));
                        return record;
                    }
                }
                crate::qr_detect::CodeCheck::NoCodes => full_look_found_no_code = true,
                crate::qr_detect::CodeCheck::CouldNotCheck(_) => {}
            }
        }
    }
    QrRecord {
        version: QR_RECORD_VERSION,
        sha256: sha256.to_string(),
        last_known_rel_path: rel_path.to_string(),
        kind: kind_from_folder,
        person_label: None,
        app_label: None,
        masked_details: Vec::new(),
        marks: Marks::default(),
        contains_sign_in_code: full_look_found_no_code.then_some(false),
    }
}

/// Takes a QR record for the Trash after the picture itself is there,
/// returning the exact bytes so Undo can put the same file back. Damaged and
/// newer records are taken too, while links and non-file entries are refused.
pub(crate) fn take_for_trash(vault: &Path, sha256: &str) -> Result<Option<Vec<u8>>, QrStoreError> {
    if !metadata::is_valid_sha256(sha256) {
        return Err(QrStoreError::InvalidHash);
    }
    if check_qr_subdir(vault, false)?.is_none() {
        return Ok(None);
    }
    let path = record_path(vault, sha256);
    match kind_of(&path)? {
        None => Ok(None),
        Some(EntryKind::Link) => Err(QrStoreError::Link { path }),
        Some(EntryKind::File) => {
            let bytes = fs::read(&path).map_err(|source| QrStoreError::Io {
                path: path.clone(),
                source,
            })?;
            match fs::remove_file(&path) {
                Ok(()) => Ok(Some(bytes)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(source) => Err(QrStoreError::Io { path, source }),
            }
        }
        Some(_) => Err(QrStoreError::NotFile { path }),
    }
}

/// Puts back the exact bytes taken by [`take_for_trash`].
pub(crate) fn restore_trashed_bytes(
    vault: &Path,
    sha256: &str,
    bytes: &[u8],
) -> Result<(), QrStoreError> {
    if !metadata::is_valid_sha256(sha256) {
        return Err(QrStoreError::InvalidHash);
    }
    let Some(_dir) = check_qr_subdir(vault, true)? else {
        return Err(QrStoreError::NotDirectory {
            path: vault.to_path_buf(),
        });
    };
    let path = record_path(vault, sha256);
    match kind_of(&path)? {
        None | Some(EntryKind::File) => {}
        Some(EntryKind::Link) => return Err(QrStoreError::Link { path }),
        Some(_) => return Err(QrStoreError::NotFile { path }),
    }
    metadata::atomic_replace_file(&path, bytes).map_err(|source| QrStoreError::Write {
        path: path.clone(),
        source,
    })
}

#[cfg(all(test, debug_assertions))]
mod sign_in_save_tests {
    use super::*;
    use std::time::Duration;

    fn saved_record(vault: &Path, sha: &str) -> QrRecord {
        std::fs::create_dir_all(vault.join(".ligpit").join("qr")).expect("qr folder");
        let mut record = record_for_qr_picture(vault, "QR Codes/Other/QR.png", sha);
        record.person_label = Some("Before".to_string());
        record.contains_sign_in_code = None;
        write_record(vault, &record).expect("write record");
        record
    }

    #[test]
    fn a_record_changed_while_a_sign_in_mark_is_saved_is_read_again_and_kept() {
        let temp = tempfile::tempdir().expect("temp");
        let vault = temp.path().join("Vault");
        let sha = "b".repeat(64);
        saved_record(&vault, &sha);
        let pause = testing::pause_next_sign_in_save(&sha);
        let thread_vault = vault.clone();
        let thread_sha = sha.clone();
        let saver = std::thread::spawn(move || {
            set_record_contains_sign_in_code(&thread_vault, &thread_sha, false)
        });
        assert!(pause.wait_started(Duration::from_secs(60)));
        let mut changed = read_record(&vault, &sha).expect("read").expect("record");
        changed.person_label = Some("Typed Later".to_string());
        write_record(&vault, &changed).expect("change record");
        pause.release();
        let saved = saver.join().expect("join");
        let after = read_record(&vault, &sha)
            .expect("read after")
            .expect("record after");
        assert_eq!(after.person_label.as_deref(), Some("Typed Later"));
        assert_eq!(after.contains_sign_in_code, Some(false));
        assert!(saved, "the mark should be saved after reading again");
    }

    #[test]
    fn a_damaged_or_newer_record_is_left_alone_when_the_mark_save_races() {
        for newer in [true, false] {
            let temp = tempfile::tempdir().expect("temp");
            let vault = temp.path().join("Vault");
            let sha = "c".repeat(64);
            saved_record(&vault, &sha);
            let pause = testing::pause_next_sign_in_save(&sha);
            let thread_vault = vault.clone();
            let thread_sha = sha.clone();
            let saver = std::thread::spawn(move || {
                set_record_contains_sign_in_code(&thread_vault, &thread_sha, false)
            });
            assert!(pause.wait_started(Duration::from_secs(60)));
            let path = record_path(&vault, &sha);
            let bytes = if newer {
                b"{\"version\":99,\"sha256\":\"blocked\"}".to_vec()
            } else {
                b"{not json".to_vec()
            };
            std::fs::write(&path, &bytes).expect("replace record");
            pause.release();
            assert!(!saver.join().expect("join"));
            assert_eq!(std::fs::read(&path).expect("read raw"), bytes);
        }
    }
}
