//! Reading the total, currency and direction from OCR paper text.
//!
//! Amounts are always whole minor units in `i64` plus an ISO 4217 code; no
//! floating point arithmetic is used. Every rule is deterministic and local.
//!
//! The local minor-unit table follows the active ISO 4217 currency list from
//! the ISO 4217 maintenance agency (SIX Financial Information,
//! <https://www.six-group.com/en/products-services/financial-information/data-standards.html>),
//! checked on 2026-12-22. Codes with no minor unit (precious metals and
//! special drawing rights) are omitted because they are not payable totals in
//! minor units.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

/// The most OCR text examined, matching the filing rules so a huge or hostile
/// document cannot slow down reading.
pub const MAX_TEXT_BYTES: usize = 64 * 1024;

const MAX_LINES: usize = 512;
const MAX_TOKENS_PER_LINE: usize = 256;
const MAX_AMOUNT_INPUT_BYTES: usize = 256;
const MAX_AMOUNT_DIGITS: usize = 13;

/// Active ISO 4217 currency codes and their minor-unit exponents, checked
/// against the ISO 4217 list on 2026-12-22.
const ISO_4217_MINOR_UNITS: &[(&str, u8)] = &[
    ("AED", 2),
    ("AFN", 2),
    ("ALL", 2),
    ("AMD", 2),
    ("ANG", 2),
    ("AOA", 2),
    ("ARS", 2),
    ("AUD", 2),
    ("AWG", 2),
    ("AZN", 2),
    ("BAM", 2),
    ("BBD", 2),
    ("BDT", 2),
    ("BGN", 2),
    ("BHD", 3),
    ("BIF", 0),
    ("BMD", 2),
    ("BND", 2),
    ("BOB", 2),
    ("BOV", 2),
    ("BRL", 2),
    ("BSD", 2),
    ("BTN", 2),
    ("BWP", 2),
    ("BYN", 2),
    ("BZD", 2),
    ("CAD", 2),
    ("CDF", 2),
    ("CHE", 2),
    ("CHF", 2),
    ("CHW", 2),
    ("CLF", 4),
    ("CLP", 0),
    ("CNY", 2),
    ("COP", 2),
    ("COU", 2),
    ("CRC", 2),
    ("CUP", 2),
    ("CVE", 2),
    ("CZK", 2),
    ("DJF", 0),
    ("DKK", 2),
    ("DOP", 2),
    ("DZD", 2),
    ("EGP", 2),
    ("ERN", 2),
    ("ETB", 2),
    ("EUR", 2),
    ("FJD", 2),
    ("FKP", 2),
    ("GBP", 2),
    ("GEL", 2),
    ("GHS", 2),
    ("GIP", 2),
    ("GMD", 2),
    ("GNF", 0),
    ("GTQ", 2),
    ("GYD", 2),
    ("HKD", 2),
    ("HNL", 2),
    ("HTG", 2),
    ("HUF", 2),
    ("IDR", 2),
    ("ILS", 2),
    ("INR", 2),
    ("IQD", 3),
    ("IRR", 2),
    ("ISK", 0),
    ("JMD", 2),
    ("JOD", 3),
    ("JPY", 0),
    ("KES", 2),
    ("KGS", 2),
    ("KHR", 2),
    ("KMF", 0),
    ("KPW", 2),
    ("KRW", 0),
    ("KWD", 3),
    ("KYD", 2),
    ("KZT", 2),
    ("LAK", 2),
    ("LBP", 2),
    ("LKR", 2),
    ("LRD", 2),
    ("LSL", 2),
    ("LYD", 3),
    ("MAD", 2),
    ("MDL", 2),
    ("MGA", 2),
    ("MKD", 2),
    ("MMK", 2),
    ("MNT", 2),
    ("MOP", 2),
    ("MRU", 2),
    ("MUR", 2),
    ("MVR", 2),
    ("MWK", 2),
    ("MXN", 2),
    ("MXV", 2),
    ("MYR", 2),
    ("MZN", 2),
    ("NAD", 2),
    ("NGN", 2),
    ("NIO", 2),
    ("NOK", 2),
    ("NPR", 2),
    ("NZD", 2),
    ("OMR", 3),
    ("PAB", 2),
    ("PEN", 2),
    ("PGK", 2),
    ("PHP", 2),
    ("PKR", 2),
    ("PLN", 2),
    ("PYG", 0),
    ("QAR", 2),
    ("RON", 2),
    ("RSD", 2),
    ("RUB", 2),
    ("RWF", 0),
    ("SAR", 2),
    ("SBD", 2),
    ("SCR", 2),
    ("SDG", 2),
    ("SEK", 2),
    ("SGD", 2),
    ("SHP", 2),
    ("SLE", 2),
    ("SOS", 2),
    ("SRD", 2),
    ("SSP", 2),
    ("STN", 2),
    ("SVC", 2),
    ("SYP", 2),
    ("SZL", 2),
    ("THB", 2),
    ("TJS", 2),
    ("TMT", 2),
    ("TND", 3),
    ("TOP", 2),
    ("TRY", 2),
    ("TTD", 2),
    ("TWD", 2),
    ("TZS", 2),
    ("UAH", 2),
    ("UGX", 0),
    ("USD", 2),
    ("USN", 2),
    ("UYI", 0),
    ("UYU", 2),
    ("UYW", 4),
    ("UZS", 2),
    ("VES", 2),
    ("VND", 0),
    ("VUV", 0),
    ("WST", 2),
    ("XAF", 0),
    ("XCD", 2),
    ("XCG", 2),
    ("XOF", 0),
    ("XPF", 0),
    ("YER", 2),
    ("ZAR", 2),
    ("ZMW", 2),
    ("ZWG", 2),
];

/// Returns the number of decimal places for an active ISO 4217 currency code,
/// or `None` when the code is not in the local table.
pub fn decimal_places(currency: &str) -> Option<u8> {
    let code = currency.trim();
    if code.len() != 3 || !code.chars().all(|ch| ch.is_ascii_alphabetic()) {
        return None;
    }
    let upper = code.to_ascii_uppercase();
    ISO_4217_MINOR_UNITS
        .binary_search_by(|(known, _)| known.cmp(&upper.as_str()))
        .ok()
        .map(|index| ISO_4217_MINOR_UNITS[index].1)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedAmount {
    pub minor_units: i64,
    pub needs_check: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmountError {
    Empty,
    Invalid,
    UnknownCurrency,
    AmbiguousSeparator,
    Overflow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentKind {
    Receipt,
    Bill,
    Invoice,
    PaymentScreenshot,
    Payslip,
    Refund,
    Quotation,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoneyDirection {
    Out,
    In,
    NotPayment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CurrencyChoices<'a> {
    pub shop_currency: Option<&'a str>,
    pub usual_currency: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrencyChoice {
    pub currency: Option<String>,
    pub is_guess: bool,
    pub needs_check: bool,
    pub reason: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReadContext<'a> {
    /// An explicit currency already known by the caller, if any.
    pub currency: Option<&'a str>,
    /// The person's last currency for this shop and usual currency.
    pub choices: CurrencyChoices<'a>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AmountReading {
    pub total_minor: Option<i64>,
    pub currency: Option<String>,
    pub money_direction: Option<MoneyDirection>,
    pub amount_needs_check: bool,
    pub currency_is_guess: bool,
    /// Short internal reason code for tests only; never contains document text
    /// and must never be logged with document text.
    pub reason: &'static str,
}

fn cap_text(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SepStyle {
    Unknown,
    DotDecimal,
    CommaDecimal,
    ScriptGrouping,
}

/// Parses a single amount string into whole minor units for `currency`.
///
/// Spaces, apostrophes and commas or dots can group thousands. A decimal part
/// shorter than the currency's exponent is padded and marked `needs_check`.
/// A lone separator followed by three digits is ambiguous unless the currency
/// settles it: `1.234` is exact for a 3-decimal currency, `1,234` is grouping
/// for a 0-decimal currency, and the rest are errors or resolved by
/// [`read_total`] from the rest of the paper.
pub fn parse_minor(text: &str, currency: &str) -> Result<ParsedAmount, AmountError> {
    let code = currency.to_ascii_uppercase();
    let exponent = decimal_places(&code).ok_or(AmountError::UnknownCurrency)?;
    parse_with_style(text, &code, exponent, SepStyle::Unknown)
}

fn parse_with_style(
    text: &str,
    currency: &str,
    exponent: u8,
    style: SepStyle,
) -> Result<ParsedAmount, AmountError> {
    if text.len() > MAX_AMOUNT_INPUT_BYTES {
        return Err(AmountError::Overflow);
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(AmountError::Empty);
    }
    let mut body = trimmed;
    let mut negative = false;
    if let Some(inner) = body.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        negative = true;
        body = inner.trim();
    }
    if let Some(rest) = body.strip_prefix('-').or_else(|| body.strip_prefix('−')) {
        negative = true;
        body = rest.trim_start();
    } else if let Some(rest) = body.strip_prefix('+') {
        body = rest.trim_start();
    }
    if body.is_empty() {
        return Err(AmountError::Invalid);
    }
    let mut trailing_dash_check = false;
    if let Some(rest) = body.strip_suffix("/-") {
        body = rest;
    } else if let Some(rest) = body.strip_suffix(",-").or_else(|| body.strip_suffix(".-")) {
        body = rest;
    } else if body.ends_with('-')
        && body[..body.len() - 1]
            .chars()
            .last()
            .map(|ch| ch.is_ascii_digit())
            .unwrap_or(false)
    {
        body = &body[..body.len() - 1];
        trailing_dash_check = true;
    }
    let body = body.trim();
    if body.is_empty() {
        return Err(AmountError::Invalid);
    }

    // Normalize OCR digit lookalikes and apostrophe grouping to spaces.
    let mut normalized = String::with_capacity(body.len());
    for ch in body.chars() {
        match ch {
            '0'..='9' | '.' | ',' => normalized.push(ch),
            '\'' | '’' | ' ' | '\u{00a0}' | '\u{202f}' | '\u{2009}' => normalized.push(' '),
            'O' | 'o' => normalized.push('0'),
            'l' | 'I' | '|' => normalized.push('1'),
            _ => return Err(AmountError::Invalid),
        }
    }
    let normalized = normalized.trim();
    if normalized.is_empty() || !normalized.chars().any(|ch| ch.is_ascii_digit()) {
        return Err(AmountError::Invalid);
    }

    let dot_positions: Vec<usize> = normalized
        .char_indices()
        .filter_map(|(index, ch)| (ch == '.').then_some(index))
        .collect();
    let comma_positions: Vec<usize> = normalized
        .char_indices()
        .filter_map(|(index, ch)| (ch == ',').then_some(index))
        .collect();

    let (integer_digits, fraction_digits, short_decimal) = if dot_positions.is_empty()
        && comma_positions.is_empty()
    {
        let digits = grouped_integer_digits(normalized)?;
        (digits, String::new(), false)
    } else if !dot_positions.is_empty() && !comma_positions.is_empty() {
        let last_dot = *dot_positions.last().unwrap_or(&0);
        let last_comma = *comma_positions.last().unwrap_or(&0);
        let (decimal_pos, decimal_char) = if last_dot > last_comma {
            (last_dot, '.')
        } else {
            (last_comma, ',')
        };
        let integer_part = &normalized[..decimal_pos];
        let fraction_part = &normalized[decimal_pos + decimal_char.len_utf8()..];
        if integer_part.contains(decimal_char) || fraction_part.is_empty() {
            return Err(AmountError::Invalid);
        }
        if !fraction_part.chars().all(|ch| ch.is_ascii_digit()) {
            return Err(AmountError::Invalid);
        }
        let digits = grouped_integer_digits(integer_part)?;
        let (fraction, short) = scale_fraction(fraction_part, exponent)?;
        let frac_ok = !fraction_part.is_empty();
        if !frac_ok {
            return Err(AmountError::Invalid);
        }
        (digits, fraction, short)
    } else {
        let (positions, separator) = if !dot_positions.is_empty() {
            (dot_positions, '.')
        } else {
            (comma_positions, ',')
        };
        if positions.len() >= 2 {
            // Multiple separators of one kind must be grouping; a decimal
            // separator cannot repeat.
            let digits = grouped_integer_digits(normalized)?;
            (digits, String::new(), false)
        } else {
            let sep_pos = positions[0];
            let integer_part = &normalized[..sep_pos];
            let fraction_part = &normalized[sep_pos + 1..];
            if fraction_part.is_empty() || !fraction_part.chars().all(|ch| ch.is_ascii_digit()) {
                return Err(AmountError::Invalid);
            }
            let tail_len = fraction_part.len();
            if tail_len == 3 {
                // A single separator with exactly three trailing digits can
                // be grouping or a decimal part. Use the style/currency rule.
                if exponent == 0 || (separator == '.' && currency == "IDR") {
                    let full_digits = grouped_integer_digits(normalized)?;
                    (full_digits, String::new(), false)
                } else if separator == '.' && exponent == 3 && style == SepStyle::Unknown {
                    let digits = grouped_integer_digits(integer_part)?;
                    let (fraction, short) = scale_fraction(fraction_part, exponent)?;
                    (digits, fraction, short)
                } else {
                    match style {
                        SepStyle::CommaDecimal if separator == '.' => {
                            let digits = grouped_integer_digits(normalized)?;
                            (digits, String::new(), false)
                        }
                        SepStyle::DotDecimal | SepStyle::ScriptGrouping if separator == ',' => {
                            let digits = grouped_integer_digits(normalized)?;
                            (digits, String::new(), false)
                        }
                        _ if separator == '.' && exponent >= 3 => {
                            let digits = grouped_integer_digits(integer_part)?;
                            let (fraction, short) = scale_fraction(fraction_part, exponent)?;
                            (digits, fraction, short)
                        }
                        _ if separator == ','
                            && exponent >= 3
                            && style == SepStyle::CommaDecimal =>
                        {
                            let digits = grouped_integer_digits(integer_part)?;
                            let (fraction, short) = scale_fraction(fraction_part, exponent)?;
                            (digits, fraction, short)
                        }
                        _ => return Err(AmountError::AmbiguousSeparator),
                    }
                }
            } else {
                let digits = grouped_integer_digits(integer_part)?;
                let (fraction, short) = scale_fraction(fraction_part, exponent)?;
                (digits, fraction, short)
            }
        }
    };

    let minor_units = build_minor(&integer_digits, &fraction_digits, exponent, negative)?;
    Ok(ParsedAmount {
        minor_units,
        needs_check: short_decimal || trailing_dash_check,
    })
}

fn scale_fraction(fraction_part: &str, exponent: u8) -> Result<(String, bool), AmountError> {
    if exponent == 0 {
        return Err(AmountError::Invalid);
    }
    let count = fraction_part.len();
    if count > usize::from(exponent) {
        return Err(AmountError::Invalid);
    }
    let mut fraction = fraction_part.to_string();
    let short = count < usize::from(exponent);
    while fraction.len() < usize::from(exponent) {
        fraction.push('0');
    }
    Ok((fraction, short))
}

fn grouped_integer_digits(raw: &str) -> Result<String, AmountError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok("0".to_string());
    }
    // Spaces/apostrophes are grouping only. If dot and comma are both present
    // in an integer part, reject the mix as ambiguous formatting.
    let has_dot = raw.contains('.');
    let has_comma = raw.contains(',');
    if has_dot && has_comma {
        return Err(AmountError::Invalid);
    }
    let mut groups: Vec<&str> = Vec::new();
    let mut start = 0usize;
    for (index, ch) in raw.char_indices() {
        if ch.is_ascii_digit() {
            continue;
        }
        if matches!(
            ch,
            '.' | ',' | '\'' | '’' | ' ' | '\u{00a0}' | '\u{202f}' | '\u{2009}'
        ) {
            let group = &raw[start..index];
            if group.is_empty() || !group.chars().all(|c| c.is_ascii_digit()) {
                return Err(AmountError::Invalid);
            }
            groups.push(group);
            start = index + ch.len_utf8();
        } else {
            return Err(AmountError::Invalid);
        }
    }
    let last = &raw[start..];
    if last.is_empty() || !last.chars().all(|c| c.is_ascii_digit()) {
        return Err(AmountError::Invalid);
    }
    groups.push(last);
    if groups.len() == 1 {
        let digits = groups[0];
        if digits.len() > 32 {
            return Err(AmountError::Overflow);
        }
        return Ok(digits.to_string());
    }
    let lengths: Vec<usize> = groups.iter().map(|group| group.len()).collect();
    let standard = (1..=3).contains(&lengths[0]) && lengths[1..].iter().all(|len| *len == 3);
    let indian = lengths.len() >= 3
        && (1..=2).contains(&lengths[0])
        && lengths[1..lengths.len() - 1].iter().all(|len| *len == 2)
        && lengths[lengths.len() - 1] == 3;
    if !standard && !indian {
        return Err(AmountError::Invalid);
    }
    let mut digits = String::new();
    for group in groups {
        digits.push_str(group);
    }
    if digits.len() > 32 {
        return Err(AmountError::Overflow);
    }
    Ok(digits)
}

fn build_minor(
    integer_digits: &str,
    fraction_digits: &str,
    exponent: u8,
    negative: bool,
) -> Result<i64, AmountError> {
    let mut value: i64 = 0;
    for ch in integer_digits.chars() {
        let digit = ch.to_digit(10).ok_or(AmountError::Invalid)? as i64;
        value = value
            .checked_mul(10)
            .and_then(|v| v.checked_add(digit))
            .ok_or(AmountError::Overflow)?;
    }
    let mut scale: i64 = 1;
    for _ in 0..exponent {
        scale = scale.checked_mul(10).ok_or(AmountError::Overflow)?;
    }
    value = value.checked_mul(scale).ok_or(AmountError::Overflow)?;
    if !fraction_digits.is_empty() {
        let mut frac: i64 = 0;
        for ch in fraction_digits.chars() {
            let digit = ch.to_digit(10).ok_or(AmountError::Invalid)? as i64;
            frac = frac
                .checked_mul(10)
                .and_then(|v| v.checked_add(digit))
                .ok_or(AmountError::Overflow)?;
        }
        value = value.checked_add(frac).ok_or(AmountError::Overflow)?;
    }
    if negative {
        value = value.checked_neg().ok_or(AmountError::Overflow)?;
    }
    Ok(value)
}

fn normalize_currency_code(raw: &str) -> Option<String> {
    let code = raw.trim();
    if code.len() == 3 && code.chars().all(|ch| ch.is_ascii_alphabetic()) {
        let upper = code.to_ascii_uppercase();
        if decimal_places(&upper).is_some() {
            return Some(upper);
        }
    }
    None
}

const AMBIGUOUS_CODE_WORDS: &[&str] = &[
    "ALL", "ANG", "BAM", "BOB", "COP", "CUP", "ETB", "GEL", "LAK", "MAD", "MOP", "PEN", "RON",
    "SOS", "TOP", "TRY",
];

fn is_ambiguous_code_word(code: &str) -> bool {
    AMBIGUOUS_CODE_WORDS.contains(&code)
}

fn clean_code_token(token: &str) -> &str {
    token.trim_matches(|ch: char| !ch.is_alphanumeric())
}

fn explicit_code_in_token_strict(token: &str) -> Option<(String, bool)> {
    let cleaned = clean_code_token(token);
    if cleaned.len() == 3 && cleaned.chars().all(|ch| ch.is_ascii_alphabetic()) {
        let upper = cleaned.to_ascii_uppercase();
        if decimal_places(&upper).is_some() {
            return Some((upper, false));
        }
    }
    if cleaned.len() > 3 {
        let bytes = cleaned.as_bytes();
        if bytes[0].is_ascii_alphabetic()
            && bytes[1].is_ascii_alphabetic()
            && bytes[2].is_ascii_alphabetic()
        {
            if let Ok(prefix) = std::str::from_utf8(&bytes[..3]) {
                let upper = prefix.to_ascii_uppercase();
                if decimal_places(&upper).is_some() {
                    let rest = &cleaned[3..];
                    let mut rest_chars = rest.chars();
                    if let Some(first) = rest_chars.next() {
                        let starts_amount = if first.is_ascii_digit() {
                            true
                        } else if matches!(first, '-' | '−' | '+' | '(') {
                            rest_chars
                                .next()
                                .map(|ch| ch.is_ascii_digit())
                                .unwrap_or(false)
                        } else {
                            false
                        };
                        if starts_amount {
                            return Some((upper, true));
                        }
                    }
                }
            }
        }
        let n = cleaned.len();
        if n > 3 {
            let start = n - 3;
            if let Ok(suffix) = std::str::from_utf8(&bytes[start..]) {
                if suffix.chars().all(|ch| ch.is_ascii_alphabetic()) {
                    let upper = suffix.to_ascii_uppercase();
                    if decimal_places(&upper).is_some() {
                        let before = &cleaned[..start];
                        if before
                            .chars()
                            .last()
                            .map(|ch| ch.is_ascii_digit() || matches!(ch, '.' | ','))
                            .unwrap_or(false)
                        {
                            return Some((upper, true));
                        }
                    }
                }
            }
        }
    }
    None
}

fn token_is_amountish(token: &str) -> bool {
    extract_amount_token(token)
        .map(|raw| raw.numeric.chars().any(|ch| ch.is_ascii_digit()))
        .unwrap_or(false)
}

fn neighbor_is_amount(tokens: &[String], index: usize, forward: bool) -> bool {
    let mut cursor = index as isize;
    loop {
        cursor += if forward { 1 } else { -1 };
        if cursor < 0 || cursor as usize >= tokens.len() {
            return false;
        }
        let token = &tokens[cursor as usize];
        if !token.chars().any(|ch| ch.is_alphanumeric()) {
            continue;
        }
        return token_is_amountish(token);
    }
}

fn is_currency_symbol_char(ch: char) -> bool {
    matches!(
        ch,
        '₱' | '€'
            | '£'
            | '₹'
            | '₩'
            | '฿'
            | '₫'
            | '₴'
            | '₪'
            | '₺'
            | '₽'
            | '₦'
            | '₵'
            | '₡'
            | '₲'
            | '₭'
            | '₮'
            | '₸'
            | '₼'
            | '₾'
            | '৳'
            | '¥'
            | '￥'
            | '$'
    )
}

fn ambiguous_code_placement(
    tokens: &[String],
    index: usize,
    cleaned: &str,
    spans: &[Span],
) -> bool {
    if cleaned.is_empty() || cleaned != cleaned.to_ascii_uppercase() {
        return false;
    }
    let next_amount = neighbor_is_amount(tokens, index, true);
    let prev_amount = neighbor_is_amount(tokens, index, false);
    if next_amount {
        let mut cursor = index as isize - 1;
        while cursor >= 0 {
            let token = &tokens[cursor as usize];
            if !token.chars().any(|ch| ch.is_alphanumeric()) {
                cursor -= 1;
                continue;
            }
            let prev_index = cursor as usize;
            return spans.iter().any(|span| {
                span.start <= prev_index
                    && prev_index <= span.end
                    && span.kind != LabelKind::Excluded
            });
        }
        return true;
    }
    if prev_amount {
        let mut cursor = index + 1;
        while cursor < tokens.len() {
            let token = &tokens[cursor];
            if !token.chars().any(|ch| ch.is_alphanumeric()) {
                cursor += 1;
                continue;
            }
            return false;
        }
        return true;
    }
    false
}

#[derive(Clone, Debug)]
enum NearMarker {
    Resolved { code: String, reason: &'static str },
    AmbiguousDollar,
    AmbiguousYen,
    AmbiguousP,
    AmbiguousShared { codes: &'static [&'static str] },
}

fn shared_money_word_codes(
    lower_token: &str,
    cleaned_lower: &str,
) -> Option<&'static [&'static str]> {
    if lower_token == "kr" || cleaned_lower == "kr" {
        return Some(KR_CODES);
    }
    let kr_suffix = lower_token.ends_with("kr")
        && lower_token.len() > 2
        && lower_token[..lower_token.len() - 2]
            .chars()
            .last()
            .map(|ch| ch.is_ascii_digit() || matches!(ch, '.' | ','))
            .unwrap_or(false);
    let kr_prefix = lower_token.starts_with("kr") && token_tail_starts_digit(lower_token, 2);
    if kr_suffix || kr_prefix {
        return Some(KR_CODES);
    }
    match cleaned_lower {
        "rs" | "rupee" | "rupees" => Some(RS_CODES),
        "pound" | "pounds" => Some(POUND_CODES),
        "krona" | "kronor" | "krone" | "kroner" | "kronur" => Some(KR_CODES),
        "peso" | "pesos" => Some(PESO_CODES),
        "dinar" | "dinars" => Some(DINAR_CODES),
        "dirham" | "dirhams" => Some(DIRHAM_CODES),
        "riyal" | "riyals" | "rial" | "rials" | "ريال" => Some(RIYAL_CODES),
        "franc" | "francs" => Some(FRANC_CODES),
        "shilling" | "shillings" => Some(SHILLING_CODES),
        "won" => Some(WON_CODES),
        "yuan" | "yuans" => Some(YUAN_CODES),
        "yen" | "yens" => Some(YEN_CODES),
        _ => None,
    }
}

fn token_tail_starts_digit(token: &str, offset: usize) -> bool {
    token[offset..]
        .chars()
        .next()
        .map(|ch| ch.is_ascii_digit())
        .unwrap_or(false)
}

fn shared_word_placement(tokens: &[String], index: usize, spans: &[Span]) -> bool {
    let next_amount = neighbor_is_amount(tokens, index, true);
    let prev_amount = neighbor_is_amount(tokens, index, false);
    if next_amount {
        let mut cursor = index as isize - 1;
        while cursor >= 0 {
            let token = &tokens[cursor as usize];
            if !token.chars().any(|ch| ch.is_alphanumeric()) {
                cursor -= 1;
                continue;
            }
            let prev_index = cursor as usize;
            let prev_is_label = spans.iter().any(|span| {
                span.start <= prev_index
                    && prev_index <= span.end
                    && span.kind != LabelKind::Excluded
            });
            if !prev_is_label {
                return false;
            }
            break;
        }
        let mut amount_cursor = index as isize + 1;
        while (amount_cursor as usize) < tokens.len() {
            let token = &tokens[amount_cursor as usize];
            if token.chars().any(|ch| ch.is_alphanumeric()) {
                break;
            }
            amount_cursor += 1;
        }
        let mut after = amount_cursor + 1;
        while (after as usize) < tokens.len() {
            let token = &tokens[after as usize];
            if token.chars().any(|ch| ch.is_alphanumeric()) {
                return false;
            }
            after += 1;
        }
        return true;
    }
    if prev_amount {
        let mut cursor = index + 1;
        while cursor < tokens.len() {
            if tokens[cursor].chars().any(|ch| ch.is_alphanumeric()) {
                return false;
            }
            cursor += 1;
        }
        return true;
    }
    false
}

fn line_near_markers(tokens: &[String], spans: &[Span], adjacent_amount: bool) -> Vec<NearMarker> {
    let amountish: Vec<bool> = tokens
        .iter()
        .map(|token| token_is_amountish(token))
        .collect();
    let neighbor_amount = |index: usize, forward: bool| -> bool {
        let mut cursor = index as isize;
        loop {
            cursor += if forward { 1 } else { -1 };
            if cursor < 0 || cursor as usize >= tokens.len() {
                return false;
            }
            let token = &tokens[cursor as usize];
            if !token.chars().any(|ch| ch.is_alphanumeric()) {
                continue;
            }
            return amountish[cursor as usize];
        }
    };
    let mut markers = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        let self_amount = amountish[index];
        let next_amount = neighbor_amount(index, true);
        let prev_amount = neighbor_amount(index, false);
        let near_amount = self_amount || next_amount || prev_amount || adjacent_amount;
        if !near_amount {
            continue;
        }
        let token_upper = token.to_ascii_uppercase();
        let mut skip_dollar = false;
        for (prefix, code) in PREFIXED_DOLLARS {
            if token_upper.contains(prefix) {
                markers.push(NearMarker::Resolved {
                    code: (*code).to_string(),
                    reason: "near_money_symbol",
                });
                skip_dollar = true;
                break;
            }
        }
        if !skip_dollar {
            for (symbol, code) in CLEAR_SYMBOLS {
                if token.contains(symbol) {
                    markers.push(NearMarker::Resolved {
                        code: (*code).to_string(),
                        reason: "near_money_symbol",
                    });
                    skip_dollar = true;
                    break;
                }
            }
        }
        for (symbol, codes) in SHARED_SYMBOLS {
            if token.contains(symbol) {
                markers.push(NearMarker::AmbiguousShared { codes });
                break;
            }
        }
        if !skip_dollar
            && token.starts_with('P')
            && token.len() > 1
            && self_amount
            && token[1..]
                .chars()
                .next()
                .map(|ch| ch.is_ascii_digit() || matches!(ch, 'l' | 'I' | 'O' | 'o'))
                .unwrap_or(false)
        {
            markers.push(NearMarker::Resolved {
                code: "PHP".to_string(),
                reason: "near_money_symbol",
            });
        }
        if token == "đ" || (token.ends_with('đ') && token.chars().any(|ch| ch.is_ascii_digit())) {
            markers.push(NearMarker::Resolved {
                code: "VND".to_string(),
                reason: "near_money_symbol",
            });
        }
        if token.starts_with('R')
            && token.len() > 1
            && !token.starts_with("R$")
            && token[1..]
                .chars()
                .next()
                .map(|ch| ch.is_ascii_digit())
                .unwrap_or(false)
        {
            markers.push(NearMarker::Resolved {
                code: "ZAR".to_string(),
                reason: "near_money_symbol",
            });
        }
        let lower_token = token.to_ascii_lowercase();
        let cleaned_lower = clean_code_token(token).to_ascii_lowercase();
        let rs_attached = (lower_token.starts_with("rs.")
            && token_tail_starts_digit(&lower_token, 3))
            || (lower_token.starts_with("rs")
                && !lower_token.starts_with("rs.")
                && token_tail_starts_digit(&lower_token, 2));
        if rs_attached {
            markers.push(NearMarker::AmbiguousShared { codes: RS_CODES });
        } else if let Some(codes) = shared_money_word_codes(&lower_token, &cleaned_lower) {
            if shared_word_placement(tokens, index, spans) {
                markers.push(NearMarker::AmbiguousShared { codes });
            }
        }
        let rp_attached = lower_token.starts_with("rp")
            && token.len() > 2
            && token[2..]
                .chars()
                .next()
                .map(|ch| ch.is_ascii_digit())
                .unwrap_or(false);
        if (lower_token == "rp" || rp_attached) && (self_amount || next_amount || prev_amount) {
            markers.push(NearMarker::Resolved {
                code: "IDR".to_string(),
                reason: "near_money_symbol",
            });
        }
        let rm_attached = lower_token.starts_with("rm")
            && token.len() > 2
            && token[2..]
                .chars()
                .next()
                .map(|ch| ch.is_ascii_digit())
                .unwrap_or(false);
        if (lower_token == "rm" || rm_attached) && (self_amount || next_amount || prev_amount) {
            markers.push(NearMarker::Resolved {
                code: "MYR".to_string(),
                reason: "near_money_symbol",
            });
        }
        let exact_word_symbol = if token == "zł" || token == "zl" || token == "ZŁ" || token == "ZL"
        {
            Some("PLN")
        } else if token.eq_ignore_ascii_case("ksh") {
            Some("KES")
        } else if token.eq_ignore_ascii_case("tl") {
            Some("TRY")
        } else {
            None
        };
        if let Some(code) = exact_word_symbol {
            markers.push(NearMarker::Resolved {
                code: code.to_string(),
                reason: "near_money_symbol",
            });
        }
        let word_alias = match lower_token.as_str() {
            "euro" | "euros" => Some("EUR"),
            "人民币" | "人民幣" | "renminbi" => Some("CNY"),
            "rupiah" => Some("IDR"),
            "ringgit" => Some("MYR"),
            "baht" | "บาท" => Some("THB"),
            _ => None,
        };
        if let Some(code) = word_alias {
            if next_amount || prev_amount {
                markers.push(NearMarker::Resolved {
                    code: code.to_string(),
                    reason: "near_money_word",
                });
            }
        }
        if let Some((code, attached)) = explicit_code_in_token_strict(token) {
            let cleaned = clean_code_token(token);
            let label_before = spans
                .iter()
                .any(|span| span.kind != LabelKind::Excluded && span.end < index);
            let excluded_label_before = spans
                .iter()
                .any(|span| span.kind == LabelKind::Excluded && span.end < index);
            let accepted = if attached {
                !is_ambiguous_code_word(&code)
            } else if is_ambiguous_code_word(&code) {
                (ambiguous_code_placement(tokens, index, cleaned, spans)
                    || (excluded_label_before
                        && cleaned == cleaned.to_ascii_uppercase()
                        && (next_amount || prev_amount)))
                    && (next_amount || prev_amount || adjacent_amount || label_before)
            } else {
                next_amount || prev_amount || adjacent_amount || label_before
            };
            if accepted {
                markers.push(NearMarker::Resolved {
                    code,
                    reason: "near_money_code",
                });
            }
        }
        if !skip_dollar && token.contains('$') {
            markers.push(NearMarker::AmbiguousDollar);
        }
        if token.contains('¥') || token.contains('￥') {
            markers.push(NearMarker::AmbiguousYen);
        }
        if token == "P" && (next_amount || adjacent_amount) && !token.contains('$') {
            markers.push(NearMarker::AmbiguousP);
        }
    }
    markers
}

fn standalone_code_line(tokens: &[String]) -> Option<(String, bool)> {
    let meaningful: Vec<&String> = tokens
        .iter()
        .filter(|token| token.chars().any(|ch| ch.is_alphanumeric()))
        .collect();
    if meaningful.len() != 1 {
        return None;
    }
    let cleaned = clean_code_token(meaningful[0]);
    if cleaned.len() != 3 || !cleaned.chars().all(|ch| ch.is_ascii_alphabetic()) {
        return None;
    }
    let upper = cleaned.to_ascii_uppercase();
    decimal_places(&upper)?;
    Some((upper.clone(), is_ambiguous_code_word(&upper)))
}

fn line_index_has_amount(info: &LineInfo) -> bool {
    info.amounts
        .iter()
        .any(|amount| amount.raw.numeric.chars().any(|ch| ch.is_ascii_digit()))
}

fn all_text_markers(
    infos: &[LineInfo],
    skip: &[usize],
    skip_amount_lines: bool,
) -> Vec<NearMarker> {
    let mut markers = Vec::new();
    for (index, info) in infos.iter().enumerate() {
        if skip.binary_search(&index).is_ok() {
            continue;
        }
        if skip_amount_lines && !info.amounts.is_empty() {
            continue;
        }
        markers.extend(line_near_markers(&info.tokens, &info.spans, false));
    }
    if !markers
        .iter()
        .any(|marker| matches!(marker, NearMarker::Resolved { .. }))
    {
        for (index, info) in infos.iter().enumerate() {
            if skip.binary_search(&index).is_ok() {
                continue;
            }
            if skip_amount_lines && !info.amounts.is_empty() {
                continue;
            }
            for token in &info.tokens {
                for (symbol, code) in CLEAR_SYMBOLS {
                    if token.contains(symbol) {
                        markers.push(NearMarker::Resolved {
                            code: (*code).to_string(),
                            reason: "near_money_symbol",
                        });
                        break;
                    }
                }
            }
        }
        for index in 0..infos.len() {
            if skip.binary_search(&index).is_ok() {
                continue;
            }
            if skip_amount_lines && !infos[index].amounts.is_empty() {
                continue;
            }
            if let Some((code, ambiguous)) = standalone_code_line(&infos[index].tokens) {
                if ambiguous {
                    continue;
                }
                let adjacent_amount = (index > 0 && line_index_has_amount(&infos[index - 1]))
                    || (index + 1 < infos.len() && line_index_has_amount(&infos[index + 1]));
                if adjacent_amount {
                    markers.push(NearMarker::Resolved {
                        code,
                        reason: "near_money_code",
                    });
                }
            }
        }
    }
    markers
}

fn chosen_money_lines(infos: &[LineInfo]) -> Vec<usize> {
    let (labeled, _) = collect_candidates(infos);
    if labeled.is_empty() {
        return Vec::new();
    }
    let max_priority = labeled
        .iter()
        .map(|candidate| candidate.kind.priority())
        .max()
        .unwrap_or(0);
    let mut lines: Vec<usize> = labeled
        .iter()
        .filter(|candidate| candidate.kind.priority() == max_priority)
        .map(|candidate| candidate.line_index)
        .collect();
    lines.sort_unstable();
    lines.dedup();
    lines
}

const PREFIXED_DOLLARS: &[(&str, &str)] = &[
    ("USD$", "USD"),
    ("US$", "USD"),
    ("HKD$", "HKD"),
    ("HK$", "HKD"),
    ("SGD$", "SGD"),
    ("SG$", "SGD"),
    ("S$", "SGD"),
    ("AUD$", "AUD"),
    ("AU$", "AUD"),
    ("CAD$", "CAD"),
    ("CA$", "CAD"),
    ("C$", "CAD"),
    ("NZD$", "NZD"),
    ("NZ$", "NZD"),
    ("MXN$", "MXN"),
    ("MX$", "MXN"),
    ("NT$", "TWD"),
    ("R$", "BRL"),
    ("A$", "AUD"),
];

const CLEAR_SYMBOLS: &[(&str, &str)] = &[
    ("₱", "PHP"),
    ("€", "EUR"),
    ("₹", "INR"),
    ("฿", "THB"),
    ("₫", "VND"),
    ("₴", "UAH"),
    ("₪", "ILS"),
    ("₺", "TRY"),
    ("₽", "RUB"),
    ("₦", "NGN"),
    ("₵", "GHS"),
    ("₡", "CRC"),
    ("₲", "PYG"),
    ("₭", "LAK"),
    ("₮", "MNT"),
    ("₸", "KZT"),
    ("₼", "AZN"),
    ("₾", "GEL"),
    ("৳", "BDT"),
    ("円", "JPY"),
    ("Kč", "CZK"),
    ("원", "KRW"),
];
const RS_CODES: &[&str] = &["INR", "PKR", "LKR", "NPR", "MUR", "SCR"];
const POUND_CODES: &[&str] = &[
    "GBP", "EGP", "LBP", "SYP", "SDG", "SSP", "GIP", "FKP", "SHP",
];
const KR_CODES: &[&str] = &["SEK", "NOK", "DKK", "ISK"];
const PESO_CODES: &[&str] = &["PHP", "MXN", "ARS", "CLP", "COP", "CUP", "DOP", "UYU"];
const DINAR_CODES: &[&str] = &["BHD", "DZD", "IQD", "JOD", "KWD", "LYD", "RSD", "TND"];
const DIRHAM_CODES: &[&str] = &["AED", "MAD"];
const RIYAL_CODES: &[&str] = &["QAR", "SAR", "YER", "OMR", "IRR"];
const FRANC_CODES: &[&str] = &[
    "CHF", "BIF", "CDF", "DJF", "GNF", "KMF", "RWF", "XAF", "XOF", "XPF",
];
const SHILLING_CODES: &[&str] = &["KES", "TZS", "UGX", "SOS"];
const WON_CODES: &[&str] = &["KRW", "KPW"];
const YUAN_CODES: &[&str] = &["CNY", "TWD"];
const YEN_CODES: &[&str] = &["JPY", "CNY"];
const DOLLAR_CODES: &[&str] = &[
    "USD", "CAD", "AUD", "NZD", "SGD", "HKD", "MXN", "TWD", "ARS", "CLP", "COP", "CUP", "DOP",
    "UYU", "BBD", "BSD", "BZD", "BMD", "BND", "KYD", "FJD", "GYD", "JMD", "LRD", "NAD", "SBD",
    "SRD", "TTD", "XCD",
];
const SHARED_SYMBOLS: &[(&str, &[&str])] = &[("£", POUND_CODES), ("₩", WON_CODES), ("₨", RS_CODES)];

fn phrase_in_words(words: &[String], word_set: &HashSet<&str>, phrase: &str) -> bool {
    let parts: Vec<&str> = phrase.split_whitespace().collect();
    if parts.is_empty() || !parts.iter().all(|part| word_set.contains(part)) {
        return false;
    }
    parts.len() == 1 || words_contain(words, &parts)
}

const COUNTRY_CLUES: &[(&str, &[&str])] = &[
    ("PHP", &["philippines", "pilipinas"]),
    ("USD", &["united states", "usa"]),
    (
        "GBP",
        &[
            "united kingdom",
            "uk",
            "england",
            "great britain",
            "britain",
        ],
    ),
    (
        "EUR",
        &[
            "germany",
            "deutschland",
            "france",
            "spain",
            "espana",
            "italy",
            "italia",
            "portugal",
            "netherlands",
            "nederland",
            "holland",
            "belgium",
            "austria",
            "ireland",
            "finland",
            "greece",
            "slovakia",
            "slovenia",
            "estonia",
            "latvia",
            "lithuania",
        ],
    ),
    ("CAD", &["canada"]),
    ("AUD", &["australia"]),
    ("NZD", &["new zealand"]),
    ("SGD", &["singapore"]),
    ("HKD", &["hong kong"]),
    ("JPY", &["japan", "nippon"]),
    ("CNY", &["china", "prc"]),
    ("KRW", &["south korea", "korea", "republic of korea"]),
    ("THB", &["thailand"]),
    ("AED", &["united arab emirates", "uae"]),
    ("SAR", &["saudi arabia"]),
    ("BHD", &["bahrain"]),
    ("KWD", &["kuwait"]),
    ("INR", &["india"]),
    ("MXN", &["mexico"]),
    ("CHF", &["switzerland", "schweiz", "suisse", "svizzera"]),
    ("IDR", &["indonesia"]),
    ("MYR", &["malaysia"]),
    ("VND", &["vietnam", "viet nam"]),
    ("BRL", &["brazil", "brasil"]),
    ("ARS", &["argentina"]),
    ("CLP", &["chile"]),
    ("COP", &["colombia"]),
    ("PEN", &["peru"]),
    ("ZAR", &["south africa"]),
    ("NGN", &["nigeria"]),
    ("KES", &["kenya"]),
    ("EGP", &["egypt"]),
    ("ILS", &["israel"]),
    ("TRY", &["turkey", "turkiye"]),
    ("RUB", &["russia"]),
    ("PLN", &["poland"]),
    ("CZK", &["czech", "czechia"]),
    ("HUF", &["hungary"]),
    ("RON", &["romania"]),
    ("SEK", &["sweden"]),
    ("NOK", &["norway"]),
    ("DKK", &["denmark"]),
    ("TWD", &["taiwan"]),
    ("PKR", &["pakistan"]),
    ("BDT", &["bangladesh"]),
    ("LKR", &["sri lanka"]),
    ("NPR", &["nepal"]),
    ("KHR", &["cambodia"]),
    ("LAK", &["laos"]),
    ("MMK", &["myanmar"]),
    ("MNT", &["mongolia"]),
    ("KZT", &["kazakhstan"]),
    ("UZS", &["uzbekistan"]),
    ("MUR", &["mauritius"]),
    ("SCR", &["seychelles"]),
    ("LBP", &["lebanon"]),
    ("SYP", &["syria"]),
    ("SDG", &["sudan"]),
    ("SSP", &["south sudan"]),
    ("GIP", &["gibraltar"]),
    ("FKP", &["falkland islands"]),
    ("SHP", &["saint helena"]),
    ("ISK", &["iceland"]),
    ("DZD", &["algeria"]),
    ("IQD", &["iraq"]),
    ("JOD", &["jordan"]),
    ("LYD", &["libya"]),
    ("RSD", &["serbia"]),
    ("TND", &["tunisia"]),
    ("MAD", &["morocco"]),
    ("QAR", &["qatar"]),
    ("OMR", &["oman"]),
    ("YER", &["yemen"]),
    ("IRR", &["iran"]),
    ("CUP", &["cuba"]),
    ("DOP", &["dominican republic"]),
    ("UYU", &["uruguay"]),
    ("KPW", &["north korea"]),
    ("BIF", &["burundi"]),
    ("CDF", &["democratic republic of the congo", "dr congo"]),
    ("DJF", &["djibouti"]),
    ("GNF", &["guinea"]),
    ("KMF", &["comoros"]),
    ("RWF", &["rwanda"]),
    (
        "XAF",
        &[
            "central african republic",
            "cameroon",
            "chad",
            "equatorial guinea",
            "gabon",
        ],
    ),
    (
        "XOF",
        &[
            "benin",
            "burkina faso",
            "ivory coast",
            "cote d ivoire",
            "mali",
            "niger",
            "senegal",
            "togo",
            "guinea bissau",
        ],
    ),
    (
        "XPF",
        &["french polynesia", "new caledonia", "wallis and futuna"],
    ),
    ("TZS", &["tanzania"]),
    ("UGX", &["uganda"]),
    ("SOS", &["somalia"]),
];

const ADDRESS_CLUES: &[(&str, &[&str])] = &[
    (
        "PHP",
        &[
            "quezon", "manila", "cebu", "davao", "makati", "pasig", "taguig", "batangas", "iloilo",
            "bacolod", "baguio", "pampanga", "barangay", "brgy", "luzon", "visayas", "mindanao",
        ],
    ),
    (
        "USD",
        &[
            "austin",
            "dallas",
            "houston",
            "portland",
            "seattle",
            "chicago",
            "new york",
            "california",
            "texas",
            "oregon",
            "washington",
            "florida",
            "illinois",
            "boston",
            "denver",
            "phoenix",
            "atlanta",
            "miami",
            "las vegas",
            "san francisco",
            "los angeles",
            "zip code",
        ],
    ),
    (
        "GBP",
        &[
            "london",
            "manchester",
            "birmingham",
            "liverpool",
            "leeds",
            "glasgow",
            "edinburgh",
            "cardiff",
            "belfast",
        ],
    ),
    (
        "CAD",
        &[
            "toronto",
            "vancouver",
            "montreal",
            "ottawa",
            "calgary",
            "edmonton",
            "winnipeg",
            "quebec",
            "ontario",
            "british columbia",
            "alberta",
        ],
    ),
    (
        "AUD",
        &[
            "sydney",
            "melbourne",
            "brisbane",
            "perth",
            "adelaide",
            "canberra",
            "hobart",
            "darwin",
            "nsw",
            "queensland",
        ],
    ),
    (
        "NZD",
        &[
            "auckland",
            "wellington",
            "christchurch",
            "hamilton",
            "dunedin",
        ],
    ),
    (
        "JPY",
        &[
            "tokyo", "osaka", "kyoto", "yokohama", "nagoya", "sapporo", "fukuoka", "ginza",
            "shinjuku",
        ],
    ),
    (
        "CNY",
        &[
            "beijing",
            "shanghai",
            "shenzhen",
            "guangzhou",
            "chengdu",
            "hangzhou",
        ],
    ),
    ("KRW", &["seoul", "busan", "incheon", "daegu"]),
    ("THB", &["bangkok", "chiang mai", "phuket", "pattaya"]),
    ("AED", &["dubai", "abu dhabi", "sharjah"]),
    ("SAR", &["riyadh", "jeddah", "dammam", "mecca", "الرياض"]),
    ("BHD", &["manama", "muharraq"]),
    ("KWD", &["kuwait city", "hawalli", "salmiya"]),
    (
        "INR",
        &[
            "mumbai",
            "pune",
            "delhi",
            "new delhi",
            "bengaluru",
            "bangalore",
            "chennai",
            "kolkata",
            "hyderabad",
            "ahmedabad",
            "jaipur",
        ],
    ),
    (
        "MXN",
        &[
            "ciudad de mexico",
            "mexico city",
            "monterrey",
            "guadalajara",
            "puebla",
            "tijuana",
        ],
    ),
    ("CHF", &["zurich", "geneva", "basel", "bern", "lausanne"]),
    (
        "EUR",
        &[
            "berlin",
            "munchen",
            "munich",
            "hamburg",
            "frankfurt",
            "cologne",
            "paris",
            "lyon",
            "marseille",
            "toulouse",
            "madrid",
            "barcelona",
            "valencia",
            "sevilla",
            "roma",
            "rome",
            "milano",
            "milan",
            "napoli",
            "turin",
            "lisboa",
            "lisbon",
            "porto",
            "amsterdam",
            "rotterdam",
            "utrecht",
            "eindhoven",
            "bruxelles",
            "brussels",
        ],
    ),
    (
        "IDR",
        &[
            "jakarta", "surabaya", "bandung", "medan", "semarang", "bali", "denpasar",
        ],
    ),
    (
        "MYR",
        &[
            "kuala lumpur",
            "penang",
            "george town",
            "johor",
            "shah alam",
            "ipoh",
        ],
    ),
    (
        "VND",
        &[
            "ho chi minh",
            "saigon",
            "ha noi",
            "hanoi",
            "da nang",
            "hue",
            "can tho",
        ],
    ),
    ("BRL", &["sao paulo", "rio de janeiro", "brasilia"]),
    (
        "SEK",
        &["stockholm", "uppsala", "gothenburg", "goteborg", "malmo"],
    ),
    ("NOK", &["oslo", "bergen", "trondheim", "stavanger"]),
    ("DKK", &["copenhagen", "kobenhavn", "aarhus", "odense"]),
    ("ISK", &["reykjavik", "akureyri"]),
    (
        "PKR",
        &["karachi", "lahore", "islamabad", "faisalabad", "rawalpindi"],
    ),
    ("LKR", &["colombo", "kandy", "galle", "jaffna"]),
    ("NPR", &["kathmandu", "pokhara"]),
    ("MUR", &["port louis"]),
    ("EGP", &["cairo", "alexandria", "giza", "luxor"]),
    ("LBP", &["beirut"]),
    ("SYP", &["damascus", "aleppo"]),
    ("SDG", &["khartoum"]),
    ("SSP", &["juba"]),
    ("DZD", &["algiers", "oran"]),
    ("IQD", &["baghdad", "basra", "erbil"]),
    ("JOD", &["amman", "aqaba"]),
    ("LYD", &["tripoli", "benghazi"]),
    ("RSD", &["belgrade", "novi sad"]),
    ("TND", &["tunis", "sfax"]),
    ("MAD", &["casablanca", "marrakesh", "rabat", "fez"]),
    ("QAR", &["doha"]),
    ("OMR", &["muscat", "salalah"]),
    ("YER", &["sanaa", "aden"]),
    ("IRR", &["tehran", "isfahan", "shiraz"]),
    ("CUP", &["havana"]),
    ("DOP", &["santo domingo"]),
    ("UYU", &["montevideo"]),
    ("ARS", &["buenos aires", "cordoba", "rosario"]),
    ("CLP", &["santiago", "valparaiso"]),
    ("COP", &["bogota", "medellin", "cali"]),
    ("KPW", &["pyongyang"]),
    ("TWD", &["taipei", "kaohsiung"]),
    ("KES", &["nairobi", "mombasa"]),
    ("TZS", &["dar es salaam", "arusha", "zanzibar"]),
    ("UGX", &["kampala", "entebbe"]),
    ("SOS", &["mogadishu"]),
];

const TAX_CLUES: &[(&str, &[&str])] = &[
    ("PHP", &["vat reg tin", "vat registered tin"]),
    ("USD", &["sales tax"]),
    ("INR", &["gstin"]),
    ("KRW", &["부가세"]),
    ("SGD", &["gst reg", "gst registration", "uen"]),
    ("AUD", &["abn"]),
    ("CAD", &["hst", "gsthst", "gst hst"]),
    ("MXN", &["rfc"]),
    (
        "EUR",
        &[
            "mwst",
            "ust",
            "tva",
            "btw",
            "partita iva",
            "codice fiscale",
            "siret",
            "siren",
            "nipc",
            "nif",
            "cif",
        ],
    ),
    ("IDR", &["ppn", "npwp"]),
    ("MYR", &["sst"]),
    ("AED", &["trn"]),
];

fn has_tin_identifier(text: &str) -> bool {
    for line in text.lines().take(MAX_LINES) {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        for (index, token) in tokens.iter().enumerate() {
            let cleaned = token.trim_matches(|ch: char| !ch.is_alphanumeric());
            if cleaned == "TIN" {
                if let Some(next) = tokens.get(index + 1) {
                    let digits = next.chars().filter(|ch| ch.is_ascii_digit()).count();
                    if digits >= 6 {
                        return true;
                    }
                }
            } else if cleaned.starts_with("TIN:") {
                let digits = cleaned.chars().filter(|ch| ch.is_ascii_digit()).count();
                if digits >= 6 {
                    return true;
                }
            }
        }
    }
    false
}

fn has_us_state_code(original: &str) -> bool {
    const STATES: &[&str] = &[
        "AL", "AK", "AZ", "AR", "CA", "CO", "CT", "DE", "DC", "FL", "GA", "HI", "ID", "IL", "IN",
        "IA", "KS", "KY", "LA", "ME", "MD", "MA", "MI", "MN", "MS", "MO", "MT", "NE", "NV", "NH",
        "NJ", "NM", "NY", "NC", "ND", "OH", "OK", "OR", "PA", "RI", "SC", "SD", "TN", "TX", "UT",
        "VT", "VA", "WA", "WV", "WI", "WY",
    ];
    let chars: Vec<char> = original.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        if chars[index] == ',' {
            let mut cursor = index + 1;
            while cursor < chars.len() && chars[cursor].is_whitespace() {
                cursor += 1;
            }
            if cursor + 1 < chars.len()
                && chars[cursor].is_ascii_uppercase()
                && chars[cursor + 1].is_ascii_uppercase()
            {
                let after = chars.get(cursor + 2).copied();
                if after
                    .map(|ch| !ch.is_ascii_alphabetic() && ch != '.')
                    .unwrap_or(true)
                {
                    let code: String = chars[cursor..cursor + 2].iter().collect();
                    if STATES.contains(&code.as_str()) {
                        return true;
                    }
                }
            }
        }
        index += 1;
    }
    false
}

const WEAK_TAX_PHRASES: &[&str] = &["trn", "cif", "ust", "uen", "btw"];

fn has_trn_15_digits(text: &str) -> bool {
    for line in text.lines().take(MAX_LINES) {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        for (index, token) in tokens.iter().enumerate() {
            let normalized = normalize_label_token(token);
            if normalized != "trn" {
                continue;
            }
            for next in tokens.iter().skip(index + 1) {
                let digits: String = next.chars().filter(|ch| ch.is_ascii_digit()).collect();
                if digits.len() == 15 {
                    return true;
                }
                if digits.chars().any(|ch| ch.is_ascii_digit()) {
                    break;
                }
            }
        }
    }
    false
}

#[derive(Clone, Debug)]
struct CurrencyClue {
    code: String,
    reason: &'static str,
    weak: bool,
}

fn clue_has_address_shape(text: &str, phrase: &str) -> bool {
    let parts: Vec<String> = phrase
        .split_whitespace()
        .map(normalize_label_token)
        .collect();
    if parts.is_empty() {
        return false;
    }
    for line in text
        .lines()
        .take(MAX_LINES)
        .filter(|line| !line.trim().is_empty())
        .take(5)
    {
        let raw_tokens: Vec<&str> = line.split_whitespace().collect();
        let has_postcode = raw_tokens.iter().any(|token| {
            let cleaned = token.trim_matches(|ch: char| !ch.is_ascii_alphanumeric());
            if !cleaned.chars().all(|ch| ch.is_ascii_alphanumeric()) {
                return false;
            }
            let digits = cleaned.chars().filter(|ch| ch.is_ascii_digit()).count();
            let alpha = cleaned
                .chars()
                .filter(|ch| ch.is_ascii_alphabetic())
                .count();
            ((4..=6).contains(&digits) && alpha == 0)
                || (digits >= 1 && alpha >= 1 && cleaned.len() >= 3 && cleaned.len() <= 7)
        });
        let pairs: Vec<(&str, String)> = raw_tokens
            .iter()
            .map(|token| (*token, normalize_label_token(token)))
            .filter(|(_, normalized)| !normalized.is_empty())
            .collect();
        if pairs.len() < parts.len() {
            continue;
        }
        for start in 0..=pairs.len() - parts.len() {
            if !parts
                .iter()
                .enumerate()
                .all(|(offset, part)| pairs[start + offset].1 == *part)
            {
                continue;
            }
            let end = start + parts.len();
            if pairs[start].0.starts_with(',')
                || (start > 0 && pairs[start - 1].0.ends_with(','))
                || pairs[end - 1].0.ends_with(',')
                || (end < pairs.len() && pairs[end].0.starts_with(','))
            {
                return true;
            }
            if has_postcode {
                return true;
            }
            if pairs.len() == parts.len() {
                return true;
            }
            if end < pairs.len() && pairs[end].1 == "city" {
                return true;
            }
            if end < pairs.len() {
                let next = pairs[end].0;
                let next_core = next.trim_matches(|ch: char| !ch.is_ascii_alphanumeric());
                if next_core.len() >= 2
                    && next_core.len() <= 3
                    && next_core.chars().all(|ch| ch.is_ascii_uppercase())
                {
                    return true;
                }
            }
            if end == pairs.len()
                && !line.contains(':')
                && !line.chars().any(|ch| ch.is_ascii_digit())
            {
                return true;
            }
        }
    }
    false
}

fn clue_currency(text: &str, words: &[String]) -> Option<CurrencyClue> {
    if ["令和", "平成", "昭和", "大正", "明治"]
        .iter()
        .any(|era| text.contains(era))
    {
        return Some(CurrencyClue {
            code: "JPY".to_string(),
            reason: "country_clue",
            weak: true,
        });
    }
    let word_set: HashSet<&str> = words.iter().map(String::as_str).collect();
    let mut weak_clue: Option<CurrencyClue> = None;
    for &(code, phrases) in COUNTRY_CLUES {
        for phrase in phrases {
            if phrase_in_words(words, &word_set, phrase) {
                let strong = clue_has_address_shape(text, phrase);
                let clue = CurrencyClue {
                    code: code.to_string(),
                    reason: "country_clue",
                    weak: true,
                };
                if strong {
                    return Some(clue);
                }
                weak_clue.get_or_insert(clue);
            }
        }
    }
    for &(code, phrases) in ADDRESS_CLUES {
        for phrase in phrases {
            if phrase_in_words(words, &word_set, phrase) {
                let strong = clue_has_address_shape(text, phrase);
                let clue = CurrencyClue {
                    code: code.to_string(),
                    reason: "address_clue",
                    weak: true,
                };
                if strong {
                    return Some(clue);
                }
                weak_clue.get_or_insert(clue);
            }
        }
    }
    if has_us_state_code(text) {
        return Some(CurrencyClue {
            code: "USD".to_string(),
            reason: "address_clue",
            weak: true,
        });
    }
    for &(code, phrases) in TAX_CLUES {
        for phrase in phrases {
            if !phrase_in_words(words, &word_set, phrase) {
                continue;
            }
            let weak = WEAK_TAX_PHRASES.contains(phrase);
            if *phrase == "trn" && !has_trn_15_digits(text) {
                continue;
            }
            let clue = CurrencyClue {
                code: code.to_string(),
                reason: "tax_clue",
                weak: true,
            };
            if !weak {
                return Some(clue);
            }
            weak_clue.get_or_insert(clue);
        }
    }
    if has_tin_identifier(text) {
        return Some(CurrencyClue {
            code: "PHP".to_string(),
            reason: "tax_clue",
            weak: true,
        });
    }
    weak_clue
}

fn is_dollar_currency(code: &str) -> bool {
    DOLLAR_CODES.contains(&code)
}

fn resolved_marker_choice(markers: &[NearMarker]) -> Option<CurrencyChoice> {
    let mut resolved: Vec<(&str, &'static str)> = Vec::new();
    for marker in markers {
        if let NearMarker::Resolved { code, reason } = marker {
            resolved.push((code.as_str(), *reason));
        }
    }
    if resolved.is_empty() {
        return None;
    }
    let first_code = resolved[0].0.to_string();
    let first_reason = resolved[0].1;
    let mut distinct: Vec<&str> = resolved.iter().map(|(code, _)| *code).collect();
    distinct.sort_unstable();
    distinct.dedup();
    Some(CurrencyChoice {
        currency: Some(first_code),
        is_guess: false,
        needs_check: distinct.len() > 1,
        reason: first_reason,
    })
}

fn resolve_near_markers(
    markers: &[NearMarker],
    clue: Option<&CurrencyClue>,
) -> Option<CurrencyChoice> {
    if let Some(choice) = resolved_marker_choice(markers) {
        return Some(choice);
    }
    let has_dollar = markers
        .iter()
        .any(|marker| matches!(marker, NearMarker::AmbiguousDollar));
    let has_yen = markers
        .iter()
        .any(|marker| matches!(marker, NearMarker::AmbiguousYen));
    let has_p = markers
        .iter()
        .any(|marker| matches!(marker, NearMarker::AmbiguousP));
    let shared_groups: Vec<&[&str]> = markers
        .iter()
        .filter_map(|marker| match marker {
            NearMarker::AmbiguousShared { codes } => Some(*codes),
            _ => None,
        })
        .collect();
    let has_shared = !shared_groups.is_empty();
    if let Some(clue) = clue {
        if clue.weak && markers.is_empty() {
            return None;
        }
        let code = &clue.code;
        let reason = clue.reason;
        if has_yen {
            if YEN_CODES.contains(&code.as_str()) {
                return Some(CurrencyChoice {
                    currency: Some(code.clone()),
                    is_guess: false,
                    needs_check: false,
                    reason,
                });
            }
            return Some(CurrencyChoice {
                currency: None,
                is_guess: false,
                needs_check: true,
                reason: "ambiguous_symbol_yen",
            });
        }
        if has_p && code.as_str() == "PHP" && !has_dollar && !has_shared {
            return Some(CurrencyChoice {
                currency: Some("PHP".to_string()),
                is_guess: false,
                needs_check: false,
                reason: "near_money_symbol",
            });
        }
        if !has_dollar && !has_p && !has_shared {
            return Some(CurrencyChoice {
                currency: Some(code.clone()),
                is_guess: false,
                needs_check: false,
                reason,
            });
        }
        let mut matched = false;
        let mut blocked = false;
        if has_dollar {
            if is_dollar_currency(code) {
                matched = true;
            } else {
                blocked = true;
            }
        }
        if has_p {
            if code.as_str() == "PHP" && !has_dollar {
                matched = true;
            } else {
                blocked = true;
            }
        }
        if has_shared {
            if shared_groups
                .iter()
                .any(|codes| codes.contains(&code.as_str()))
            {
                matched = true;
            } else {
                blocked = true;
            }
        }
        if matched && !blocked {
            return Some(CurrencyChoice {
                currency: Some(code.clone()),
                is_guess: false,
                needs_check: false,
                reason,
            });
        }
        return None;
    }
    None
}

fn left_tokens_can_attach_to_total(tokens: &[String]) -> bool {
    let words: Vec<String> = tokens
        .iter()
        .map(|token| normalize_label_token(token))
        .collect();
    if words.is_empty() || words.len() > 4 {
        return false;
    }
    if words
        .iter()
        .all(|word| is_total_word(word) || is_total_prefix_exclusion(word))
    {
        return true;
    }
    if words.len() == 1 {
        let word = words[0].as_str();
        return TOTAL_WORD_FORMS
            .iter()
            .any(|total| total.starts_with(word) && total.chars().count() > word.chars().count())
            || TOTAL_QUALIFIER_WORDS.iter().any(|qualifier| {
                qualifier.starts_with(word) && qualifier.chars().count() > word.chars().count()
            });
    }
    false
}

fn tokens_contain_total_word(tokens: &[String]) -> bool {
    tokens.iter().any(|token| {
        let normalized = normalize_label_token(token);
        is_total_word(&normalized) || contains_total_word(&normalized)
    })
}

fn right_tokens_start_with_qualifier(tokens: &[String]) -> bool {
    tokens
        .first()
        .map(|token| {
            let normalized = normalize_label_token(token);
            word_has_qualifier(&normalized) && !is_total_word(&normalized)
        })
        .unwrap_or(false)
}

fn left_and_right_form_total_word(left: &[String], right: &[String]) -> bool {
    let Some(left_word) = left.last().map(|token| normalize_label_token(token)) else {
        return false;
    };
    let Some(right_word) = right.first().map(|token| normalize_label_token(token)) else {
        return false;
    };
    let combined = format!("{left_word}{right_word}");
    is_total_word(&combined)
}

fn joined_tokens_are_total_exclusion(tokens: &[String]) -> bool {
    tokens_contain_total_word(tokens)
}

fn join_split_label_lines(text: &str) -> std::borrow::Cow<'_, str> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut changed = false;
    let mut index = 0usize;
    while index < lines.len() {
        let left = lines[index];
        let left_trimmed = left.trim();
        if !left_trimmed.is_empty()
            && left.chars().count() <= 32
            && left_trimmed.split_whitespace().count() <= 4
            && !left_trimmed.chars().any(|ch| ch.is_ascii_digit())
            && index + 1 < lines.len()
        {
            let right = lines[index + 1];
            let right_trimmed = right.trim();
            if !right_trimmed.is_empty() && right.chars().count() <= 64 {
                let left_tokens = tokenize_line(left_trimmed);
                let right_tokens = tokenize_line(right_trimmed);
                if !left_tokens.is_empty() && !right_tokens.is_empty() {
                    let left_spans = find_spans_for(&left_tokens, None);
                    let right_spans = find_spans_for(&right_tokens, None);
                    let both_pieces_label_free = left_spans.is_empty() && right_spans.is_empty();
                    let left_attaches = left_tokens_can_attach_to_total(&left_tokens);
                    let left_is_total = tokens_contain_total_word(&left_tokens);
                    let right_is_total = tokens_contain_total_word(&right_tokens);
                    let right_qualifier = right_tokens_start_with_qualifier(&right_tokens);
                    let completes_total =
                        left_and_right_form_total_word(&left_tokens, &right_tokens);
                    let right_has_amount = right_tokens
                        .iter()
                        .any(|token| extract_amount_token(token).is_some());
                    let first_line_refund = index == 0
                        && left_tokens.len() == 1
                        && normalize_label_token(&left_tokens[0]) == "refund";
                    let total_compound_attempt = right_has_amount
                        && !first_line_refund
                        && ((left_attaches && (right_is_total || completes_total))
                            || (left_is_total && right_qualifier));
                    if both_pieces_label_free || total_compound_attempt {
                        let mut joined = None;
                        for candidate in [
                            format!("{left_trimmed}{right_trimmed}"),
                            format!("{left_trimmed} {right_trimmed}"),
                        ] {
                            let tokens = tokenize_line(&candidate);
                            if tokens.is_empty() {
                                continue;
                            }
                            let spans = find_spans_for(&tokens, None);
                            let accepted = if both_pieces_label_free {
                                !spans.is_empty()
                            } else {
                                !spans.is_empty()
                                    && spans.iter().all(|span| span.kind == LabelKind::Excluded)
                                    && joined_tokens_are_total_exclusion(&tokens)
                            };
                            if accepted {
                                joined = Some(candidate);
                                break;
                            }
                        }
                        if let Some(candidate) = joined {
                            out.push(candidate);
                            changed = true;
                            index += 2;
                            continue;
                        }
                    }
                }
            }
        }
        out.push(left.to_string());
        index += 1;
    }
    if changed {
        std::borrow::Cow::Owned(out.join("\n"))
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

/// Resolves the currency from page clues and the person's saved choices.
///
/// It stores nothing. A currency code or symbol beside the chosen money line
/// wins first. A clue beside a shared sign settles which currency that sign
/// means. A remembered shop answer settles the shop's papers without a guess
/// mark. A clue alone is only a guess, offered after the usual currency. The
/// usual choice is always a guess.
pub fn resolve_currency(clues: &str, choices: CurrencyChoices<'_>) -> CurrencyChoice {
    let raw_text = cap_text(clues, MAX_TEXT_BYTES);
    let repaired = join_split_label_lines(raw_text);
    resolve_currency_repaired(repaired.as_ref(), choices)
}

fn resolve_currency_repaired(text: &str, choices: CurrencyChoices<'_>) -> CurrencyChoice {
    let infos = build_line_infos(text);
    let chosen = chosen_money_lines(&infos);
    let mut markers: Vec<NearMarker> = Vec::new();
    if !chosen.is_empty() {
        for &index in &chosen {
            if let Some(info) = infos.get(index) {
                markers.extend(line_near_markers(&info.tokens, &info.spans, false));
            }
        }
        if markers.is_empty() {
            for &index in &chosen {
                let Some(chosen_info) = infos.get(index) else {
                    continue;
                };
                if !line_index_has_amount(chosen_info) {
                    continue;
                }
                for offset in [-2isize, -1, 1, 2] {
                    let near = index as isize + offset;
                    if near < 0 || near as usize >= infos.len() {
                        continue;
                    }
                    let near_index = near as usize;
                    if chosen.contains(&near_index) {
                        continue;
                    }
                    let near_info = &infos[near_index];
                    if near_info.amounts.is_empty() {
                        if let Some((code, ambiguous)) = standalone_code_line(&near_info.tokens) {
                            if !ambiguous {
                                markers.push(NearMarker::Resolved {
                                    code,
                                    reason: "near_money_code",
                                });
                            }
                        }
                        if markers.is_empty() {
                            markers.extend(line_near_markers(
                                &near_info.tokens,
                                &near_info.spans,
                                true,
                            ));
                        }
                    }
                    if !markers.is_empty() {
                        break;
                    }
                }
                if !markers.is_empty() {
                    break;
                }
            }
        }
    } else {
        markers = all_text_markers(&infos, &[], false);
    }
    if let Some(choice) = resolved_marker_choice(&markers) {
        return choice;
    }
    let words = whole_text_words(text);
    let clue = clue_currency(text, &words);
    if let Some(choice) = resolve_near_markers(&markers, clue.as_ref()) {
        return choice;
    }
    if markers.is_empty() && !chosen.is_empty() && chosen.len() < infos.len() {
        markers = all_text_markers(&infos, &chosen, clue.is_some());
        if let Some(choice) = resolve_near_markers(&markers, clue.as_ref()) {
            return choice;
        }
    }
    let has_dollar = markers
        .iter()
        .any(|marker| matches!(marker, NearMarker::AmbiguousDollar));
    let has_yen = markers
        .iter()
        .any(|marker| matches!(marker, NearMarker::AmbiguousYen));
    let has_p = markers
        .iter()
        .any(|marker| matches!(marker, NearMarker::AmbiguousP));
    let has_shared = markers
        .iter()
        .any(|marker| matches!(marker, NearMarker::AmbiguousShared { .. }));
    if let Some(code) = choices.shop_currency.and_then(normalize_currency_code) {
        let compatible = if has_dollar {
            is_dollar_currency(&code)
        } else if has_yen {
            YEN_CODES.contains(&code.as_str())
        } else if has_p {
            code == "PHP"
        } else if has_shared {
            markers.iter().any(|marker| match marker {
                NearMarker::AmbiguousShared { codes } => codes.contains(&code.as_str()),
                _ => false,
            })
        } else {
            true
        };
        if compatible {
            return CurrencyChoice {
                currency: Some(code),
                is_guess: false,
                needs_check: false,
                reason: if has_dollar {
                    "dollar_shop_guess"
                } else {
                    "shop_guess"
                },
            };
        }
    }
    if let Some(code) = choices.usual_currency.and_then(normalize_currency_code) {
        if !has_dollar || is_dollar_currency(&code) {
            return CurrencyChoice {
                currency: Some(code),
                is_guess: true,
                needs_check: false,
                reason: if has_dollar {
                    "dollar_usual_guess"
                } else {
                    "usual_guess"
                },
            };
        }
    }
    if let Some(weak) = clue.as_ref().filter(|clue| clue.weak) {
        let no_conflicting_marker = if has_yen {
            YEN_CODES.contains(&weak.code.as_str())
        } else if has_p {
            weak.code == "PHP" && !has_dollar && !has_shared
        } else if has_dollar {
            is_dollar_currency(&weak.code) && !has_p && !has_shared
        } else {
            !has_shared
        };
        if no_conflicting_marker {
            return CurrencyChoice {
                currency: Some(weak.code.clone()),
                is_guess: true,
                needs_check: false,
                reason: weak.reason,
            };
        }
    }
    CurrencyChoice {
        currency: None,
        is_guess: false,
        needs_check: true,
        reason: if has_yen {
            "ambiguous_symbol_yen"
        } else if has_p {
            "ambiguous_symbol_p"
        } else if has_dollar {
            "ambiguous_symbol_dollar"
        } else if has_shared {
            "ambiguous_shared_money"
        } else {
            "currency_unknown"
        },
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LabelKind {
    Excluded,
    NetPay,
    TotalCharged,
    AmountDue,
    Total,
    Fare,
    AmountPaid,
    Received,
    StatementBalance,
    Payment,
    Balance,
    Amount,
}

impl LabelKind {
    fn priority_for(self, kind: DocumentKind) -> u8 {
        if self == LabelKind::NetPay && kind != DocumentKind::Payslip {
            90
        } else if kind == DocumentKind::Receipt && self == LabelKind::Received {
            97
        } else {
            self.priority()
        }
    }

    fn priority(self) -> u8 {
        match self {
            LabelKind::Excluded => 0,
            LabelKind::NetPay => 100,
            LabelKind::TotalCharged => 98,
            LabelKind::AmountDue => 96,
            LabelKind::Total => 95,
            LabelKind::Fare => 95,
            LabelKind::AmountPaid => 94,
            LabelKind::Received => 94,
            LabelKind::StatementBalance => 92,
            LabelKind::Payment => 72,
            LabelKind::Balance => 68,
            LabelKind::Amount => 60,
        }
    }

    fn reason(self) -> &'static str {
        match self {
            LabelKind::Excluded => "excluded",
            LabelKind::NetPay => "net_pay",
            LabelKind::TotalCharged => "total_charged",
            LabelKind::AmountDue => "amount_due",
            LabelKind::Total => "total_label",
            LabelKind::Fare => "amount_label",
            LabelKind::AmountPaid => "amount_paid",
            LabelKind::Received => "amount_received",
            LabelKind::StatementBalance => "statement_balance",
            LabelKind::Payment => "payment_label",
            LabelKind::Balance => "balance_label",
            LabelKind::Amount => "amount_label",
        }
    }
}

const EXCLUSION_PHRASES: &[&[&str]] = &[
    &["subtotal"],
    &["sub", "total"],
    &["tax"],
    &["taxes"],
    &["sales", "tax"],
    &["service", "tax"],
    &["gst"],
    &["hst"],
    &["vat"],
    &["vatable"],
    &["vatable", "sales"],
    &["vat", "amount"],
    &["mwst"],
    &["steuern"],
    &["steuer"],
    &["iva"],
    &["impuesto"],
    &["buwis"],
    &["tax", "amount"],
    &["pajak"],
    &["vergi"],
    &["podatek"],
    &["taxe"],
    &["ضريبة"],
    &["الضريبة"],
    &["税"],
    &["税额"],
    &["税金"],
    &["消费税"],
    &["discount"],
    &["discounts"],
    &["折扣"],
    &["优惠"],
    &["割引"],
    &["値引"],
    &["indirim"],
    &["rabatt"],
    &["rabatte"],
    &["rabaty"],
    &["rabat"],
    &["nachlass"],
    &["sconto"],
    &["sconti"],
    &["korting"],
    &["descuento"],
    &["descuentos"],
    &["desconto"],
    &["remise"],
    &["reduction"],
    &["rabais"],
    &["خصم"],
    &["الخصم"],
    &["sleva"],
    &["alennus"],
    &["avslag"],
    &["diskuwento"],
    &["promo"],
    &["promotion"],
    &["cash"],
    &["cash", "given"],
    &["cash", "tendered"],
    &["amount", "tendered"],
    &["tendered"],
    &["bar"],
    &["efectivo"],
    &["kontant"],
    &["change"],
    &["sukli"],
    &["wechselgeld"],
    &["cambio"],
    &["change", "due"],
    &["cash", "back"],
    &["tip"],
    &["tips"],
    &["gratuity"],
    &["gratuities"],
    &["trinkgeld"],
    &["service", "charge"],
    &["service", "fee"],
    &["minimum"],
    &["minimum", "due"],
    &["minimum", "amount", "due"],
    &["minimum", "payment"],
    &["minimum", "payment", "due"],
    &["min", "due"],
    &["min", "amount", "due"],
    &["previous", "balance"],
    &["prior", "balance"],
    &["balance", "after", "payment"],
    &["balance", "after"],
    &["natitirang", "balanse"],
    &["available", "credit"],
    &["credit", "limit"],
    &["available", "limit"],
    &["available", "balance"],
    &["points"],
    &["点数"],
    &["ポイント"],
    &["积分"],
    &["積分"],
    &["نقاط"],
    &["reward"],
    &["rewards"],
    &["miles"],
    &["gross"],
    &["gross", "pay"],
    &["gross", "salary"],
    &["total", "earnings"],
    &["gross", "earnings"],
    &["bruttolohn"],
    &["brutto"],
    &["salaire", "brut"],
    &["deduction"],
    &["deductions"],
    &["total", "deductions"],
    &["kaltas"],
    &["mga", "kaltas"],
    &["prelevements"],
    &["prelevement"],
    &["fee"],
    &["fees"],
    &["surcharge"],
    &["surcharges"],
    &["late", "payment", "surcharge"],
    &["late", "fee"],
    &["late", "fees"],
    &["fee", "amount"],
    &["qty"],
    &["quantity"],
    &["items"],
    &["item", "count"],
    &["total", "items"],
    &["total", "quantity"],
    &["total", "qty"],
    &["total", "weight"],
    &["total", "kg"],
    &["total", "kgs"],
    &["total", "kwh"],
    &["total", "liters"],
    &["total", "litres"],
    &["total", "ltr"],
    &["total", "ltrs"],
    &["amount", "after", "due", "date"],
    &["after", "due", "date"],
    &["amount", "after", "due"],
    &["if", "paid", "after"],
    &["payments"],
    &["purchases"],
    &["purchase"],
    &["current", "charges"],
    &["current", "charge"],
    &["total", "debited"],
    &["debited"],
    &["quotation"],
    &["quote"],
    &["refund"],
    &["refunds"],
    &["credit", "note"],
    &["credit", "memo"],
    &["return", "receipt"],
    &["gutschrift"],
    &["total", "savings"],
    &["total", "saved"],
    &["total", "discount"],
    &["total", "discounts"],
    &["total", "tax"],
    &["total", "taxes"],
    &["total", "vat"],
    &["tax", "total"],
    &["taxes", "total"],
    &["vat", "total"],
    &["total", "ht"],
    &["montant", "ht"],
    &["hors", "taxes"],
    &["hors", "taxe"],
    &["discount", "total"],
    &["discounts", "total"],
    &["total", "points"],
    &["savings"],
    &["saved"],
    &["you", "saved"],
    &["you", "save"],
    &["deposit"],
    &["deposit", "paid"],
    &["anzahlung"],
    &["acompte"],
    &["arrhes"],
    &["versement"],
    &["anticipo"],
    &["zaliczka"],
    &["zadatek"],
    &["kapora"],
    &["定金"],
    &["订金"],
    &["押金"],
    &["预付"],
    &["预收"],
    &["内金"],
    &["前受金"],
    &["前払金"],
    &["手付金"],
    &["vorschuss"],
    &["vorauszahlung"],
    &["deposito"],
    &["depot"],
    &["acconto"],
    &["caparra"],
    &["sinal"],
    &["adiantamento"],
    &["aanbetaling"],
    &["voorschot"],
    &["عربون"],
    &["مقدم"],
    &["مقدمة"],
    &["تأمين"],
    &["มัดจำ"],
    &["เงินมัดจำ"],
    &["เงินจอง"],
    &["handpenning"],
    &["advance"],
    &["prepayment"],
    &["down", "payment"],
    &["instalment"],
    &["instalments"],
    &["installment"],
    &["installments"],
    &["monthly", "instalment"],
    &["monthly", "installment"],
    &["gegeben"],
    &["ruckgeld"],
    &["rueckgeld"],
    &["especes"],
    &["rendu"],
    &["monnaie"],
    &["tva"],
    &["total", "articles"],
    &["gotowka"],
    &["reszta"],
    &["ptu"],
    &["kdv"],
    &["nakit"],
    &["para", "ustu"],
    &["ภาษมลคาเพม"],
    &["รบเงน"],
    &["สวนลด"],
    &["ضريبة", "القيمة", "المضافة"],
    &["نقدا"],
    &["الباقي"],
    &["propina"],
    &["pourboire"],
    &["mancia"],
    &["gorjeta"],
    &["contanti"],
    &["resto"],
    &["dinheiro"],
    &["troco"],
    &["btw"],
    &["contant"],
    &["wisselgeld"],
    &["ppn"],
    &["tunai"],
    &["kembalian"],
    &["diskon"],
    &["potongan"],
    &["cukai"],
    &["baki"],
    &["diskaun"],
    &["tam", "tinh"],
    &["thue"],
    &["tien", "mat"],
    &["tien", "thua"],
    &["tien", "thoi"],
    &["小計"],
    &["税込"],
    &["税別"],
    &["消費税"],
    &["現金"],
    &["お釣り"],
    &["おつり"],
    &["釣銭"],
    &["sous", "total"],
    &["zwischensumme"],
    &["delsum"],
    &["delsumma"],
    &["moms"],
    &["mva"],
    &["ust"],
    &["subtotale"],
    &["subtotaal"],
    &["vaxel"],
    &["veksel"],
    &["vekslepenger"],
    &["byttepenger"],
    &["pwd"],
    &["senior"],
    &["senior", "discount"],
    &["senior", "citizen"],
    &["senior", "citizen", "discount"],
    &["service", "charges"],
    &["cgst"],
    &["sgst"],
    &["igst"],
    &["cgstsgst"],
    &["vatexempt"],
    &["zero", "rated"],
    &["zerorated"],
    &["内消費税"],
    &["内税"],
    &["hotově"],
    &["hotove"],
    &["vráceno"],
    &["vraceno"],
    &["sub"],
    &["현금"],
    &["과세물품가액"],
    &["부가세"],
    &["총급여"],
    &["공제"],
    &["total", "for", "the", "year"],
    &["total", "for", "this", "year"],
    &["total", "for", "year"],
    &["total", "of", "payments"],
    &["total", "of", "payment"],
    &["total", "of", "the", "payments"],
    &["total", "payments"],
    &["gesamt", "fur", "das", "jahr"],
    &["gesamt", "fuer", "das", "jahr"],
    &["total", "del", "ano"],
    &["total", "de", "lannee"],
    &["total", "de", "l", "annee"],
    &["total", "du", "contrat"],
    &["total", "des", "paiements"],
    &["total", "der", "zahlungen"],
    &["total", "dei", "pagamenti"],
    &["total", "pembayaran"],
    &["total", "per", "year"],
    &["total", "par", "an"],
    &["total", "par", "ano"],
    &["total", "pro", "jahr"],
    &["total", "de", "pagos"],
    &["total", "des", "versements"],
    &["kabuuan", "ng", "taon"],
    &["pago", "minimo"],
    &["pago", "minimo", "mensual"],
    &["pago", "minimo", "vencido"],
    &["pagamento", "minimo"],
    &["paiement", "minimum"],
    &["versement", "minimum"],
    &["mindestzahlung"],
    &["mindestbetrag"],
    &["mindestzahlung", "fallig"],
    &["最低支払額"],
    &["最低お支払い額"],
    &["最低返済額"],
];

const LABEL_PHRASES: &[(&[&str], LabelKind)] = &[
    (&["amount", "due", "now"], LabelKind::AmountDue),
    (&["amount", "due", "today"], LabelKind::AmountDue),
    (&["amount", "due", "this", "month"], LabelKind::AmountDue),
    (&["total", "due", "now"], LabelKind::AmountDue),
    (&["total", "due", "today"], LabelKind::AmountDue),
    (&["due", "now"], LabelKind::AmountDue),
    (&["now", "due"], LabelKind::AmountDue),
    (&["due", "today"], LabelKind::AmountDue),
    (&["due", "immediately"], LabelKind::AmountDue),
    (&["due", "this", "month"], LabelKind::AmountDue),
    (&["pay", "now"], LabelKind::AmountDue),
    (&["pay", "today"], LabelKind::AmountDue),
    (&["amount", "now", "due"], LabelKind::AmountDue),
    (&["payable", "now"], LabelKind::AmountDue),
    (&["payable", "today"], LabelKind::AmountDue),
    (&["a", "pagar", "ahora"], LabelKind::AmountDue),
    (&["a", "pagar", "hoy"], LabelKind::AmountDue),
    (&["vence", "hoy"], LabelKind::AmountDue),
    (&["pagar", "ahora"], LabelKind::AmountDue),
    (&["pagar", "hoy"], LabelKind::AmountDue),
    (&["pago", "de", "este", "mes"], LabelKind::AmountDue),
    (&["cuota", "de", "este", "mes"], LabelKind::AmountDue),
    (&["a", "payer", "maintenant"], LabelKind::AmountDue),
    (&["a", "payer", "aujourdhui"], LabelKind::AmountDue),
    (&["du", "maintenant"], LabelKind::AmountDue),
    (&["du", "aujourdhui"], LabelKind::AmountDue),
    (&["du", "ce", "mois"], LabelKind::AmountDue),
    (&["a", "payer", "ce", "mois"], LabelKind::AmountDue),
    (&["jetzt", "fallig"], LabelKind::AmountDue),
    (&["heute", "fallig"], LabelKind::AmountDue),
    (&["fallig", "jetzt"], LabelKind::AmountDue),
    (&["sofort", "fallig"], LabelKind::AmountDue),
    (&["zahlbar", "jetzt"], LabelKind::AmountDue),
    (&["diesen", "monat"], LabelKind::AmountDue),
    (&["dieser", "monat"], LabelKind::AmountDue),
    (&["laufender", "monat"], LabelKind::AmountDue),
    (&["da", "pagare", "oggi"], LabelKind::AmountDue),
    (&["da", "pagare", "ora"], LabelKind::AmountDue),
    (&["dovuto", "ora"], LabelKind::AmountDue),
    (&["a", "pagar", "hoje"], LabelKind::AmountDue),
    (&["a", "pagar", "agora"], LabelKind::AmountDue),
    (&["vence", "hoje"], LabelKind::AmountDue),
    (&["bayaran", "ngayon"], LabelKind::AmountDue),
    (&["bayad", "ngayon"], LabelKind::AmountDue),
    (&["this", "month"], LabelKind::AmountDue),
    (&["este", "mes"], LabelKind::AmountDue),
    (&["ce", "mois"], LabelKind::AmountDue),
    (&["questo", "mese"], LabelKind::AmountDue),
    (&["今月"], LabelKind::AmountDue),
    (&["今月分"], LabelKind::AmountDue),
    (&["今月のお支払い"], LabelKind::AmountDue),
    (&["今月のお支払い額"], LabelKind::AmountDue),
    (&["当月"], LabelKind::AmountDue),
    (&["当月分"], LabelKind::AmountDue),
    (&["nuevo", "saldo"], LabelKind::StatementBalance),
    (&["saldo", "actual"], LabelKind::StatementBalance),
    (&["saldo", "nuevo"], LabelKind::StatementBalance),
    (&["nouveau", "solde"], LabelKind::StatementBalance),
    (&["solde", "actuel"], LabelKind::StatementBalance),
    (&["neuer", "saldo"], LabelKind::StatementBalance),
    (&["neues", "saldo"], LabelKind::StatementBalance),
    (&["aktueller", "saldo"], LabelKind::StatementBalance),
    (&["novo", "saldo"], LabelKind::StatementBalance),
    (&["saldo", "atual"], LabelKind::StatementBalance),
    (&["nuovo", "saldo"], LabelKind::StatementBalance),
    (&["saldo", "attuale"], LabelKind::StatementBalance),
    (&["bagong", "balanse"], LabelKind::StatementBalance),
    (&["今回残高"], LabelKind::StatementBalance),
    (&["新残高"], LabelKind::StatementBalance),
    (&["if", "paid", "by"], LabelKind::AmountDue),
    (&["if", "paid", "before"], LabelKind::AmountDue),
    (&["if", "paid", "until"], LabelKind::AmountDue),
    (&["net", "pay"], LabelKind::NetPay),
    (&["net", "salary"], LabelKind::NetPay),
    (&["net", "pay", "paid"], LabelKind::NetPay),
    (&["take", "home", "pay"], LabelKind::NetPay),
    (&["netong", "sahod"], LabelKind::NetPay),
    (&["liquido", "a", "percibir"], LabelKind::NetPay),
    (&["netto"], LabelKind::NetPay),
    (&["total", "amount", "due"], LabelKind::AmountDue),
    (&["total", "due"], LabelKind::AmountDue),
    (&["amount", "due"], LabelKind::AmountDue),
    (&["amount", "payable"], LabelKind::AmountDue),
    (&["total", "payable"], LabelKind::AmountDue),
    (&["balance", "due"], LabelKind::AmountDue),
    (&["total", "na", "babayaran"], LabelKind::AmountDue),
    (&["kabuuang", "bayarin"], LabelKind::AmountDue),
    (&["kabuuang", "babayaran"], LabelKind::AmountDue),
    (&["halagang", "babayaran"], LabelKind::AmountDue),
    (&["net", "payable"], LabelKind::AmountDue),
    (&["maksettava"], LabelKind::AmountDue),
    (&["total", "deposit"], LabelKind::AmountDue),
    (&["ご請求金額"], LabelKind::AmountDue),
    (&["celkem"], LabelKind::Total),
    (&["합계"], LabelKind::Total),
    (&["실수령액"], LabelKind::NetPay),
    (&["金"], LabelKind::Total),
    (&["net", "a", "payer"], LabelKind::AmountDue),
    (&["montant", "a", "payer"], LabelKind::AmountDue),
    (&["importe", "a", "pagar"], LabelKind::AmountDue),
    (&["total", "a", "pagar"], LabelKind::AmountDue),
    (&["total", "charged"], LabelKind::TotalCharged),
    (&["amount", "charged"], LabelKind::TotalCharged),
    (&["grand", "total"], LabelKind::Total),
    (&["total", "amount"], LabelKind::Total),
    (&["total", "ttc"], LabelKind::Total),
    (&["montant", "ttc"], LabelKind::Total),
    (&["total", "purchase"], LabelKind::Total),
    (&["total", "purchases"], LabelKind::Total),
    (&["invoice", "total"], LabelKind::Total),
    (&["importe", "total"], LabelKind::Total),
    (&["montant", "total"], LabelKind::Total),
    (&["kabuuang", "halaga"], LabelKind::Total),
    (&["kabuuan"], LabelKind::Total),
    (&["gesamt"], LabelKind::Total),
    (&["summe"], LabelKind::Total),
    (&["endbetrag"], LabelKind::Total),
    (&["totale"], LabelKind::Total),
    (&["totaal"], LabelKind::Total),
    (&["jumlah"], LabelKind::Total),
    (&["tong", "cong"], LabelKind::Total),
    (&["gesamtbetrag"], LabelKind::Total),
    (&["gesamtpreis"], LabelKind::Total),
    (&["rechnungsbetrag"], LabelKind::Total),
    (&["zahlbetrag"], LabelKind::Total),
    (&["slutsumma"], LabelKind::Total),
    (&["totalbelopp"], LabelKind::Total),
    (&["totalbelop"], LabelKind::Total),
    (&["totalsum"], LabelKind::Total),
    (&["totalt"], LabelKind::Total),
    (&["samtals"], LabelKind::Total),
    (&["summa"], LabelKind::Total),
    (&["suma"], LabelKind::Total),
    (&["soma"], LabelKind::Total),
    (&["somma"], LabelKind::Total),
    (&["sum"], LabelKind::Total),
    (&["somme"], LabelKind::Total),
    (&["importo", "totale"], LabelKind::Total),
    (&["totaalbedrag"], LabelKind::Total),
    (&["totaal", "te", "betalen"], LabelKind::AmountDue),
    (&["jumlah", "total"], LabelKind::Total),
    (&["jumlah", "bayar"], LabelKind::Total),
    (&["total", "bayar"], LabelKind::Total),
    (&["total", "belanja"], LabelKind::Total),
    (&["tong", "tien"], LabelKind::Total),
    (&["合計金額"], LabelKind::Total),
    (&["税込合計"], LabelKind::Total),
    (&["totale", "da", "pagare"], LabelKind::AmountDue),
    (&["da", "pagare"], LabelKind::AmountDue),
    (&["att", "betala"], LabelKind::AmountDue),
    (&["a", "betala"], LabelKind::AmountDue),
    (&["att", "betale"], LabelKind::AmountDue),
    (&["a", "betale"], LabelKind::AmountDue),
    (&["at", "betale"], LabelKind::AmountDue),
    (&["i", "alt"], LabelKind::Total),
    (&["zu", "zahlen"], LabelKind::AmountDue),
    (&["zu", "bezahlen"], LabelKind::AmountDue),
    (&["a", "payer"], LabelKind::AmountDue),
    (&["fare"], LabelKind::Fare),
    (&["tarifa"], LabelKind::Fare),
    (&["tarif"], LabelKind::Fare),
    (&["ucret"], LabelKind::Fare),
    (&["fahrpreis"], LabelKind::Fare),
    (&["车费"], LabelKind::Fare),
    (&["運賃"], LabelKind::Fare),
    (&["a", "pagar"], LabelKind::AmountDue),
    (&["te", "betalen"], LabelKind::AmountDue),
    (&["harus", "dibayar"], LabelKind::AmountDue),
    (&["perlu", "dibayar"], LabelKind::AmountDue),
    (&["tong", "thanh", "toan"], LabelKind::AmountDue),
    (&["お支払い金額"], LabelKind::AmountDue),
    (&["お支払金額"], LabelKind::AmountDue),
    (&["請求金額"], LabelKind::AmountDue),
    (&["領収金額"], LabelKind::AmountDue),
    (&["ご請求額"], LabelKind::AmountDue),
    (&["お支払い額"], LabelKind::AmountDue),
    (&["total", "to", "pay"], LabelKind::AmountDue),
    (&["amount", "to", "pay"], LabelKind::AmountDue),
    (&["pay", "this", "amount"], LabelKind::AmountDue),
    (&["合計"], LabelKind::Total),
    (&["总计"], LabelKind::Total),
    (&["合计"], LabelKind::Total),
    (&["納付金額"], LabelKind::AmountDue),
    (&["รวมทงสน"], LabelKind::Total),
    (&["รวม"], LabelKind::Total),
    (&["ยอดชำระ"], LabelKind::AmountDue),
    (&["المجموع"], LabelKind::Total),
    (&["الاجمالي"], LabelKind::Total),
    (&["اجمالي"], LabelKind::Total),
    (&["razem"], LabelKind::Total),
    (&["do", "zapłaty"], LabelKind::AmountDue),
    (&["toplam"], LabelKind::Total),
    (&["genel", "toplam"], LabelKind::Total),
    (&["odenecek"], LabelKind::AmountDue),
    (&["solde", "a", "payer"], LabelKind::AmountDue),
    (&["restbetrag", "zu", "zahlen"], LabelKind::AmountDue),
    (&["お会計"], LabelKind::Total),
    (&["total"], LabelKind::Total),
    (&["实付"], LabelKind::AmountPaid),
    (&["实收"], LabelKind::AmountPaid),
    (&["お支払"], LabelKind::AmountPaid),
    (&["お支払い"], LabelKind::AmountPaid),
    (&["pagado"], LabelKind::AmountPaid),
    (&["paye"], LabelKind::AmountPaid),
    (&["bezahlt"], LabelKind::AmountPaid),
    (&["odenen"], LabelKind::AmountPaid),
    (&["dibayar"], LabelKind::AmountPaid),
    (&["amount", "paid"], LabelKind::AmountPaid),
    (&["total", "paid"], LabelKind::AmountPaid),
    (&["paid", "total"], LabelKind::AmountPaid),
    (&["amount", "sent"], LabelKind::AmountPaid),
    (&["you", "sent"], LabelKind::AmountPaid),
    (&["bayad", "na"], LabelKind::AmountPaid),
    (&["sent"], LabelKind::AmountPaid),
    (&["paid"], LabelKind::AmountPaid),
    (&["bayad"], LabelKind::AmountPaid),
    (&["you", "received"], LabelKind::Received),
    (&["you", "got"], LabelKind::Received),
    (&["amount", "received"], LabelKind::Received),
    (&["money", "received"], LabelKind::Received),
    (&["received", "from"], LabelKind::Received),
    (&["received"], LabelKind::Received),
    (&["statement", "balance"], LabelKind::StatementBalance),
    (&["new", "balance"], LabelKind::StatementBalance),
    (&["total", "balance"], LabelKind::StatementBalance),
    (&["outstanding", "balance"], LabelKind::StatementBalance),
    (&["current", "balance"], LabelKind::StatementBalance),
    (&["remaining", "balance"], LabelKind::Balance),
    (&["payment"], LabelKind::Payment),
    (&["balance"], LabelKind::Balance),
    (&["amount"], LabelKind::Amount),
];

static SORTED_LABEL_PHRASES: LazyLock<Vec<(&'static [&'static str], LabelKind)>> =
    LazyLock::new(|| {
        let mut phrases: Vec<_> = LABEL_PHRASES.to_vec();
        phrases.sort_by_key(|phrase| std::cmp::Reverse(phrase.0.len()));
        phrases
    });

type ExclusionBucket = Vec<(usize, &'static [&'static str])>;
type LabelBucket = Vec<(usize, &'static [&'static str], LabelKind)>;

static EXCLUSION_BY_FIRST: LazyLock<HashMap<&'static str, ExclusionBucket>> = LazyLock::new(|| {
    let mut map: HashMap<&'static str, ExclusionBucket> = HashMap::new();
    for (index, phrase) in EXCLUSION_PHRASES.iter().enumerate() {
        if let Some(first) = phrase.first() {
            map.entry(first).or_default().push((index, phrase));
        }
    }
    map
});

static LABEL_BY_FIRST: LazyLock<HashMap<&'static str, LabelBucket>> = LazyLock::new(|| {
    let mut map: HashMap<&'static str, LabelBucket> = HashMap::new();
    for (index, (phrase, kind)) in SORTED_LABEL_PHRASES.iter().enumerate() {
        if let Some(first) = phrase.first() {
            map.entry(first).or_default().push((index, phrase, *kind));
        }
    }
    map
});

static JOINED_LABEL_SUFFIXES: LazyLock<Vec<String>> = LazyLock::new(|| {
    let mut suffixes = Vec::new();
    for (phrase, _) in LABEL_PHRASES {
        for word in *phrase {
            if word.chars().count() >= 2 {
                let normalized = normalize_label_token(word);
                if !normalized.is_empty() {
                    suffixes.push(normalized);
                }
            }
        }
    }
    for phrase in EXCLUSION_PHRASES {
        for word in *phrase {
            if word.chars().count() >= 2 {
                let normalized = normalize_label_token(word);
                if !normalized.is_empty() {
                    suffixes.push(normalized);
                }
            }
        }
    }
    suffixes.sort();
    suffixes.dedup();
    suffixes
});

fn prefix_ends_with_joined_label(prefix: &str) -> bool {
    if prefix.len() > 32 {
        return false;
    }
    let normalized = normalize_label_token(prefix);
    if normalized.is_empty() {
        return false;
    }
    JOINED_LABEL_SUFFIXES
        .iter()
        .any(|suffix| normalized.ends_with(suffix.as_str()))
}

#[derive(Clone, Debug)]
struct RawAmount {
    numeric: String,
    negative: bool,
    had_sep: bool,
    has_currency: bool,
    trailing_dash_check: bool,
}

fn is_ocr_zero(ch: char) -> bool {
    matches!(ch, 'O' | 'o')
}

fn is_ocr_one(ch: char) -> bool {
    matches!(ch, 'l' | 'I' | '|')
}

fn currency_symbol_prefixes() -> &'static [&'static str] {
    &[
        "₱", "US$", "USD$", "S$", "SGD$", "HK$", "HKD$", "A$", "AU$", "AUD$", "C$", "CA$", "CAD$",
        "NZ$", "NZD$", "MX$", "MXN$", "NT$", "R$", "€", "£", "¥", "￥", "₹", "₩", "฿", "₫", "₴",
        "₪", "₺", "₽", "₦", "₵", "₡", "₲", "₭", "₮", "₸", "₼", "₾", "৳", "$", "PHP", "USD", "EUR",
        "GBP", "JPY", "CNY", "INR", "KRW", "THB", "SGD", "HKD", "AUD", "CAD", "CHF", "KWD", "BHD",
        "AED", "SAR", "MXN", "NZD", "TWD", "IDR", "MYR", "VND", "Rs.", "Rs", "Rp", "RM", "kr",
        "Kr", "円", "Kč", "원", "đ",
    ]
}

fn strip_leading_currency<'a>(
    mut s: &'a str,
    negative: &mut bool,
    has_currency: &mut bool,
) -> &'a str {
    loop {
        if s.starts_with('(') && s.ends_with(')') {
            *negative = true;
            s = &s[1..];
            continue;
        }
        if s.starts_with('(') {
            s = &s[1..];
            continue;
        }
        let mut changed = false;
        for symbol in currency_symbol_prefixes() {
            if let Some(rest) = s.strip_prefix(symbol) {
                *has_currency = true;
                s = rest;
                changed = true;
                break;
            }
        }
        if changed {
            continue;
        }
        if s.len() >= 4 {
            let bytes = s.as_bytes();
            let starts_alpha = bytes[0].is_ascii_alphabetic()
                && bytes[1].is_ascii_alphabetic()
                && bytes[2].is_ascii_alphabetic();
            if starts_alpha {
                if let Ok(code) = std::str::from_utf8(&bytes[..3]) {
                    if decimal_places(code).is_some() {
                        let rest = &s[3..];
                        if rest
                            .chars()
                            .next()
                            .map(|ch| {
                                ch.is_ascii_digit()
                                    || matches!(
                                        ch,
                                        '-' | '−' | '+' | '.' | ',' | 'l' | 'I' | 'O' | 'o'
                                    )
                            })
                            .unwrap_or(false)
                        {
                            *has_currency = true;
                            s = rest;
                            continue;
                        }
                    }
                }
            }
        }
        if let Some(rest) = s.strip_prefix('P') {
            if rest
                .chars()
                .next()
                .map(|ch| ch.is_ascii_digit() || is_ocr_one(ch) || is_ocr_zero(ch))
                .unwrap_or(false)
            {
                *has_currency = true;
                s = rest;
                continue;
            }
        }
        if let Some(rest) = s.strip_prefix('R') {
            if rest
                .chars()
                .next()
                .map(|ch| ch.is_ascii_digit())
                .unwrap_or(false)
            {
                *has_currency = true;
                s = rest;
                continue;
            }
        }
        if let Some(rest) = s
            .strip_prefix('-')
            .or_else(|| s.strip_prefix('−'))
            .or_else(|| s.strip_prefix('–'))
        {
            *negative = true;
            s = rest;
            continue;
        }
        if let Some(rest) = s.strip_prefix('+') {
            s = rest;
            continue;
        }
        break;
    }
    s
}

fn strip_trailing_currency<'a>(mut s: &'a str, has_currency: &mut bool) -> &'a str {
    loop {
        if let Some(rest) = s.strip_suffix(')') {
            s = rest;
            continue;
        }
        if let Some(rest) = s.strip_suffix('也') {
            s = rest;
            continue;
        }
        let mut changed = false;
        for symbol in currency_symbol_prefixes() {
            if let Some(rest) = s.strip_suffix(symbol) {
                *has_currency = true;
                s = rest;
                changed = true;
                break;
            }
        }
        if changed {
            continue;
        }
        if let Some(rest) = s.strip_suffix(':').or_else(|| s.strip_suffix(';')) {
            s = rest;
            continue;
        }
        if s.len() >= 4 {
            let bytes = s.as_bytes();
            let n = bytes.len();
            if bytes[n - 3].is_ascii_alphabetic()
                && bytes[n - 2].is_ascii_alphabetic()
                && bytes[n - 1].is_ascii_alphabetic()
            {
                if let Ok(code) = std::str::from_utf8(&bytes[n - 3..]) {
                    if decimal_places(code).is_some() {
                        let prev = &s[..n - 3];
                        if prev
                            .chars()
                            .last()
                            .map(|ch| {
                                ch.is_ascii_digit()
                                    || matches!(ch, '.' | ',' | '\'' | ' ' | 'l' | 'I' | 'O' | 'o')
                            })
                            .unwrap_or(false)
                        {
                            *has_currency = true;
                            s = prev;
                            continue;
                        }
                    }
                }
            }
        }
        break;
    }
    s
}
fn extract_amount_token(token: &str) -> Option<RawAmount> {
    let mut s = token.trim();
    if s.is_empty() {
        return None;
    }
    let mut negative = false;
    let mut has_currency = false;
    s = strip_leading_currency(s, &mut negative, &mut has_currency);
    s = strip_trailing_currency(s, &mut has_currency);
    s = strip_leading_currency(s, &mut negative, &mut has_currency);
    let mut trailing_dash_check = false;
    if let Some(rest) = s.strip_suffix("/-") {
        s = rest;
    } else if let Some(rest) = s.strip_suffix(",-").or_else(|| s.strip_suffix(".-")) {
        s = rest;
    } else if s.ends_with('-')
        && s[..s.len() - 1]
            .chars()
            .last()
            .map(|ch| ch.is_ascii_digit())
            .unwrap_or(false)
    {
        s = &s[..s.len() - 1];
        trailing_dash_check = true;
    }
    if s.is_empty() {
        return None;
    }
    let mut numeric = String::with_capacity(s.len());
    let mut has_real_digit = false;
    for ch in s.chars() {
        if ch.is_ascii_digit() {
            numeric.push(ch);
            has_real_digit = true;
        } else if matches!(ch, '.' | ',') {
            numeric.push(ch);
        } else if matches!(ch, '\'' | '’' | ' ' | '\u{00a0}' | '\u{202f}' | '\u{2009}') {
            numeric.push(' ');
        } else if is_ocr_zero(ch) {
            numeric.push('0');
        } else if is_ocr_one(ch) {
            numeric.push('1');
        } else {
            return None;
        }
    }
    if !numeric.chars().any(|ch| ch.is_ascii_digit()) {
        return None;
    }
    // No paper carries money this long, and keeping such figures out means
    // that adding up every line of a paper can never overflow.
    if numeric.chars().filter(char::is_ascii_digit).count() > MAX_AMOUNT_DIGITS {
        return None;
    }
    let had_sep = numeric.contains(['.', ',', ' ']);
    if !has_real_digit && !had_sep {
        return None;
    }
    Some(RawAmount {
        numeric,
        negative,
        had_sep,
        has_currency,
        trailing_dash_check,
    })
}

fn normalize_label_token(token: &str) -> String {
    let mut out = String::with_capacity(token.len());
    for ch in token.chars() {
        if ch.is_ascii() {
            let mapped = match ch.to_ascii_lowercase() {
                '0' => 'o',
                '1' => 'l',
                other => other,
            };
            if mapped.is_ascii_alphanumeric() {
                out.push(mapped);
            }
            continue;
        }
        for lower in ch.to_lowercase() {
            let code = lower as u32;
            let keep_composed = matches!(
                code,
                0x3040..=0x30ff
                    | 0x3400..=0x9fff
                    | 0xac00..=0xd7af
                    | 0x1100..=0x11ff
                    | 0x3130..=0x318f
            );
            if keep_composed {
                if lower.is_alphanumeric() {
                    out.push(lower);
                }
                continue;
            }
            for part in lower.to_string().nfd() {
                if is_combining_mark(part) {
                    continue;
                }
                let mapped = match part {
                    '0' => 'o',
                    '1' => 'l',
                    other => other,
                };
                if mapped.is_alphanumeric() {
                    out.push(mapped);
                }
            }
        }
    }
    out
}

#[derive(Clone, Copy, Debug)]
struct Span {
    start: usize,
    end: usize,
    kind: LabelKind,
}

#[derive(Clone, Debug)]
struct AmountToken {
    token_index: usize,
    raw: RawAmount,
}

#[derive(Clone, Debug)]
struct LabeledCandidate {
    raw: RawAmount,
    kind: LabelKind,
    line_index: usize,
    token_index: usize,
    needs_check: bool,
    grand_total: bool,
}

#[derive(Clone, Debug)]
struct LineInfo {
    tokens: Vec<String>,
    spans: Vec<Span>,
    amounts: Vec<AmountToken>,
    label_only: bool,
    amount_only: bool,
}

fn tokenize_line(line: &str) -> Vec<String> {
    let mut raw_tokens: Vec<(usize, usize)> = Vec::new();
    let mut start: Option<usize> = None;
    let mut previous: Option<char> = None;
    let mut before_previous: Option<char> = None;
    for (index, ch) in line.char_indices() {
        if ch.is_whitespace() {
            if let Some(token_start) = start.take() {
                raw_tokens.push((token_start, index));
            }
            previous = None;
            before_previous = None;
            continue;
        }
        if let Some(prev) = previous {
            let starts_money = ch.is_ascii_digit() || is_currency_symbol_char(ch);
            let p_plus_digit = matches!(ch, 'P' | 'p')
                && line[index + ch.len_utf8()..]
                    .chars()
                    .next()
                    .map(|next| next.is_ascii_digit())
                    .unwrap_or(false);
            let colon_between_digits = matches!(prev, ':' | ';')
                && before_previous
                    .map(|previous_char| previous_char.is_ascii_digit())
                    .unwrap_or(false)
                && ch.is_ascii_digit();
            let after_label = (!colon_between_digits && matches!(prev, ':' | ';'))
                || (!prev.is_ascii() && !is_currency_symbol_char(prev));
            let joined_label = (starts_money || p_plus_digit)
                && prev.is_ascii_alphabetic()
                && start
                    .map(|token_start| prefix_ends_with_joined_label(&line[token_start..index]))
                    .unwrap_or(false);
            if (starts_money || p_plus_digit) && (after_label || joined_label) {
                if let Some(token_start) = start.replace(index) {
                    raw_tokens.push((token_start, index));
                }
            }
        }
        if start.is_none() {
            start = Some(index);
        }
        before_previous = previous;
        previous = Some(ch);
    }
    if let Some(token_start) = start {
        raw_tokens.push((token_start, line.len()));
    }

    let mut merged: Vec<String> = Vec::new();
    let mut index = 0usize;
    while index < raw_tokens.len() {
        let (token_start, mut token_end) = raw_tokens[index];
        let mut text = line[token_start..token_end].to_string();
        while index + 1 < raw_tokens.len() {
            let (next_start, next_end) = raw_tokens[index + 1];
            let gap = &line[token_end..next_start];
            if !is_single_space_gap(gap)
                || !merge_left_ok(&text)
                || !merge_right_ok(&line[next_start..next_end])
            {
                break;
            }
            text.push(' ');
            text.push_str(&line[next_start..next_end]);
            token_end = next_end;
            index += 1;
        }
        merged.push(text);
        index += 1;
    }
    merged.truncate(MAX_TOKENS_PER_LINE);
    merged
}

fn is_single_space_gap(gap: &str) -> bool {
    gap == " " || gap == "\u{00a0}" || gap == "\u{202f}" || gap == "\u{2009}"
}

fn merge_left_ok(text: &str) -> bool {
    let Some(raw) = extract_amount_token(text) else {
        return false;
    };
    if raw.negative {
        return false;
    }
    if raw.numeric.contains(['.', ',']) {
        return false;
    }
    let digits = raw.numeric.chars().filter(|ch| ch.is_ascii_digit()).count();
    digits > 0
        && digits <= 12
        && raw
            .numeric
            .chars()
            .all(|ch| ch.is_ascii_digit() || ch == ' ')
}

fn merge_right_ok(text: &str) -> bool {
    let Some(raw) = extract_amount_token(text) else {
        return false;
    };
    if raw.negative {
        return false;
    }
    let numeric = raw.numeric.as_str();
    if numeric.contains('.') {
        return false;
    }
    let bytes = numeric.as_bytes();
    if bytes.len() < 3 {
        return false;
    }
    if !bytes[0].is_ascii_digit() || !bytes[1].is_ascii_digit() || !bytes[2].is_ascii_digit() {
        return false;
    }
    if bytes.len() == 3 {
        return true;
    }
    matches!(bytes[3], b',' | b' ' | b'\'')
}

fn is_bare_count_token(token: &str) -> bool {
    let trimmed = token.trim_matches(|ch| ch == '(' || ch == ')');
    !trimmed.is_empty() && trimmed.chars().all(|ch| ch.is_ascii_digit())
}

fn count_unit_indices(tokens: &[String]) -> Vec<usize> {
    let mut ignored = Vec::new();
    for index in 0..tokens.len().saturating_sub(1) {
        if !is_bare_count_token(&tokens[index]) {
            continue;
        }
        let next = normalize_label_token(&tokens[index + 1]);
        if matches!(
            next.as_str(),
            "item" | "items" | "pc" | "pcs" | "piece" | "pieces"
        ) {
            ignored.push(index);
            ignored.push(index + 1);
        }
    }
    ignored
}

const MONTH_WORDS: &[&str] = &[
    "jan",
    "january",
    "feb",
    "february",
    "mar",
    "march",
    "apr",
    "april",
    "may",
    "jun",
    "june",
    "jul",
    "july",
    "aug",
    "august",
    "sep",
    "sept",
    "september",
    "oct",
    "october",
    "nov",
    "november",
    "dec",
    "december",
    "ene",
    "abr",
    "ago",
    "dic",
    "mai",
    "okt",
    "dez",
    "janv",
    "fevr",
    "mars",
    "avr",
    "juin",
    "juil",
    "aout",
];

fn is_month_word(word: &str) -> bool {
    MONTH_WORDS.contains(&word)
}

fn raw_token_looks_like_date(raw: &str) -> bool {
    let trimmed = raw.trim_end_matches([':', ',', ';', '.']);
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.chars().all(|ch| ch.is_ascii_digit()) {
        if let Ok(number) = trimmed.parse::<u32>() {
            return (1..=31).contains(&number) || (1900..=2100).contains(&number);
        }
    }
    if let Some(prefix) = trimmed.strip_suffix("th") {
        if prefix.chars().all(|ch| ch.is_ascii_digit()) {
            if let Ok(number) = prefix.parse::<u32>() {
                return (1..=31).contains(&number);
            }
        }
    }
    if let Some(prefix) = trimmed.strip_suffix("st") {
        if prefix.chars().all(|ch| ch.is_ascii_digit()) {
            if let Ok(number) = prefix.parse::<u32>() {
                return (1..=31).contains(&number);
            }
        }
    }
    if let Some(prefix) = trimmed.strip_suffix("nd") {
        if prefix.chars().all(|ch| ch.is_ascii_digit()) {
            if let Ok(number) = prefix.parse::<u32>() {
                return (1..=31).contains(&number);
            }
        }
    }
    if let Some(prefix) = trimmed.strip_suffix("rd") {
        if prefix.chars().all(|ch| ch.is_ascii_digit()) {
            if let Ok(number) = prefix.parse::<u32>() {
                return (1..=31).contains(&number);
            }
        }
    }
    for separator in ['/', '.', '-'] {
        if trimmed.contains(separator) {
            let parts: Vec<&str> = trimmed.split(separator).collect();
            let plausible = parts.len() >= 2
                && parts.len() <= 3
                && parts
                    .iter()
                    .all(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit()));
            if plausible {
                if separator == '.' && parts.len() == 2 {
                    return false;
                }
                return true;
            }
        }
    }
    false
}

fn token_is_date_context(raw: &str, normalized: &str) -> bool {
    matches!(normalized, "due" | "date" | "deadline" | "cutoff")
        || is_month_word(normalized)
        || raw_token_looks_like_date(raw)
}

fn token_is_time_marker(token: &str) -> bool {
    let word = normalize_label_token(token);
    matches!(
        word.as_str(),
        "am" | "pm" | "uhr" | "heure" | "heures" | "hr" | "hrs" | "time"
    )
}

fn clock_part(value: &str, max: u32) -> Option<u32> {
    if value.is_empty() || !value.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    value.parse::<u32>().ok().filter(|number| *number <= max)
}

fn clock_values_are_plausible(parts: &[&str]) -> bool {
    if !(2..=3).contains(&parts.len()) || parts[0].is_empty() || parts[0].len() > 2 {
        return false;
    }
    if parts[1].len() != 2 || (parts.len() == 3 && parts[2].len() != 2) {
        return false;
    }
    let hour_ok = clock_part(parts[0], 24).is_some();
    let minute_ok = clock_part(parts[1], 59).is_some();
    let second_ok = parts.len() < 3 || clock_part(parts[2], 59).is_some();
    hour_ok && minute_ok && second_ok
}

fn token_is_colon_clock(token: &str) -> bool {
    let trimmed = token
        .trim()
        .trim_end_matches([' ', ',', ';', ':', '.', ')']);
    if trimmed.is_empty() || !trimmed.is_ascii() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let mut core = lower.as_str();
    for suffix in ["a.m.", "p.m.", "am", "pm"] {
        if let Some(rest) = core.strip_suffix(suffix) {
            core = rest;
            break;
        }
    }
    if !core.contains(':') {
        return false;
    }
    let parts: Vec<&str> = core.split(':').collect();
    clock_values_are_plausible(&parts)
}

fn token_is_dot_clock(token: &str) -> bool {
    let trimmed = token
        .trim()
        .trim_end_matches([' ', ',', ';', ':', '.', ')']);
    if trimmed.is_empty() || !trimmed.is_ascii() {
        return false;
    }
    if !trimmed.contains('.') && !trimmed.contains(',') {
        return false;
    }
    let parts: Vec<&str> = trimmed.split(['.', ',']).collect();
    clock_values_are_plausible(&parts)
}

fn token_is_hour_minute_clock(token: &str) -> bool {
    let trimmed = token
        .trim()
        .trim_end_matches([' ', ',', ';', ':', '.', ')']);
    if trimmed.is_empty() || !trimmed.is_ascii() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let parts: Vec<&str> = lower.split('h').collect();
    if parts.len() != 2 || parts[0].is_empty() || parts[0].len() > 2 || parts[1].len() != 2 {
        return false;
    }
    clock_part(parts[0], 24).is_some() && clock_part(parts[1], 59).is_some()
}

fn token_is_attached_meridiem(token: &str) -> bool {
    let trimmed = token
        .trim()
        .trim_end_matches([' ', ',', ';', ':', '.', ')']);
    if trimmed.is_empty() || !trimmed.is_ascii() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    for suffix in ["am", "pm"] {
        if let Some(prefix) = lower.strip_suffix(suffix) {
            if !prefix.is_empty()
                && prefix.len() <= 2
                && prefix.chars().all(|ch| ch.is_ascii_digit())
                && clock_part(prefix, 24).is_some()
            {
                return true;
            }
        }
    }
    false
}

fn token_is_time_of_day(tokens: &[String], index: usize) -> bool {
    let Some(token) = tokens.get(index) else {
        return false;
    };
    let trimmed = token
        .trim()
        .trim_end_matches([' ', ',', ';', ':', '.', ')']);
    if trimmed.is_empty() {
        return false;
    }
    if token_is_colon_clock(trimmed)
        || token_is_hour_minute_clock(trimmed)
        || token_is_attached_meridiem(trimmed)
    {
        return true;
    }
    let adjacent_marker = (index > 0 && token_is_time_marker(&tokens[index - 1]))
        || (index + 1 < tokens.len() && token_is_time_marker(&tokens[index + 1]));
    if !adjacent_marker {
        return false;
    }
    token_is_dot_clock(trimmed)
        || (trimmed.len() <= 2
            && trimmed.chars().all(|ch| ch.is_ascii_digit())
            && clock_part(trimmed, 24).is_some())
}

fn raw_amount_has_cents(raw: &RawAmount) -> bool {
    let numeric = raw.numeric.trim();
    let Some(last_position) = numeric.rfind(['.', ',']) else {
        return false;
    };
    let tail = &numeric[last_position + 1..];
    !tail.is_empty() && tail.len() <= 2 && tail.chars().all(|ch| ch.is_ascii_digit())
}

fn currency_attached_to_amount(tokens: &[String], index: usize, raw: &RawAmount) -> bool {
    if raw.has_currency {
        return true;
    }
    if index > 0 && token_is_currency_only(&tokens[index - 1]) {
        return true;
    }
    if index + 1 < tokens.len() && token_is_currency_only(&tokens[index + 1]) {
        let currency_belongs_to_next = tokens
            .get(index + 2)
            .map(|token| extract_amount_token(token).is_some())
            .unwrap_or(false);
        if !currency_belongs_to_next {
            return true;
        }
    }
    false
}

fn token_is_bare_year_or_day(tokens: &[String], index: usize, raw: &RawAmount) -> bool {
    if raw.negative || raw.trailing_dash_check || raw.has_currency {
        return false;
    }
    if raw.numeric.is_empty() || !raw.numeric.chars().all(|ch| ch.is_ascii_digit()) {
        return false;
    }
    let Ok(value) = raw.numeric.parse::<u32>() else {
        return false;
    };
    if !((1..=31).contains(&value) || (1900..=2100).contains(&value)) {
        return false;
    }
    !currency_attached_to_amount(tokens, index, raw)
}

fn amount_has_currency_or_cents(tokens: &[String], index: usize, raw: &RawAmount) -> bool {
    raw_amount_has_cents(raw) || currency_attached_to_amount(tokens, index, raw)
}

fn token_has_currency_on_or_beside(tokens: &[String], index: usize) -> bool {
    if extract_amount_token(&tokens[index])
        .map(|raw| raw.has_currency)
        .unwrap_or(false)
    {
        return true;
    }
    let neighbor_belongs_to_other_amount = |other: Option<&String>| {
        other
            .map(|token| extract_amount_token(token).is_some())
            .unwrap_or(false)
    };
    if index > 0
        && token_is_currency_only(&tokens[index - 1])
        && !neighbor_belongs_to_other_amount(index.checked_sub(2).and_then(|i| tokens.get(i)))
    {
        return true;
    }
    if index + 1 < tokens.len()
        && token_is_currency_only(&tokens[index + 1])
        && !neighbor_belongs_to_other_amount(tokens.get(index + 2))
    {
        return true;
    }
    false
}

fn token_is_date_not_amount(tokens: &[String], index: usize) -> bool {
    let raw = tokens[index].trim();
    if raw.is_empty() {
        return false;
    }
    let core = raw.trim_end_matches([':', ',', ';', '.']);
    let all_digits = !core.is_empty() && core.chars().all(|ch| ch.is_ascii_digit());
    if all_digits {
        if token_has_currency_on_or_beside(tokens, index) {
            return false;
        }
        if !raw_token_looks_like_date(raw) {
            return false;
        }
        let neighbor_is_month = |neighbor: Option<&String>| {
            neighbor
                .map(|token| is_month_word(&normalize_label_token(token)))
                .unwrap_or(false)
        };
        if neighbor_is_month(index.checked_sub(1).and_then(|i| tokens.get(i)))
            || neighbor_is_month(tokens.get(index + 1))
        {
            return true;
        }
        if let Some(prev_index) = index.checked_sub(1) {
            if let Some(prev) = tokens.get(prev_index) {
                let prev_core = prev.trim_end_matches([':', ',', ';']);
                if !prev_core.is_empty()
                    && prev_core.chars().all(|ch| ch.is_ascii_digit())
                    && prev_core
                        .parse::<u32>()
                        .map(|n| (1..=31).contains(&n))
                        .unwrap_or(false)
                    && neighbor_is_month(prev_index.checked_sub(1).and_then(|i| tokens.get(i)))
                {
                    return true;
                }
            }
        }
    }
    let date_core = raw.trim_end_matches([':', ',', ';']);
    if date_core.chars().all(|ch| ch.is_ascii_digit() || ch == '.') {
        let parts: Vec<&str> = date_core.split('.').collect();
        if parts.len() == 3
            && parts
                .iter()
                .all(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit()))
        {
            let day_month_year = parts[0].len() <= 2
                && parts[1].len() <= 2
                && (parts[2].len() == 2 || parts[2].len() == 4);
            let year_month_day = parts[0].len() == 4 && parts[1].len() <= 2 && parts[2].len() <= 2;
            if day_month_year || year_month_day {
                return true;
            }
        }
    }
    false
}

const TOTAL_WORD_FORMS: &[&str] = &[
    "total",
    "totale",
    "totaal",
    "gesamt",
    "summe",
    "suma",
    "sum",
    "soma",
    "somme",
    "jumlah",
    "totalt",
    "summa",
    "totalsum",
    "totalbelopp",
    "totalbelop",
    "slutsumma",
    "samtals",
    "celkem",
    "totaalbedrag",
    "gesamtbetrag",
    "gesamtpreis",
    "rechnungsbetrag",
    "zahlbetrag",
    "合計",
    "总计",
    "合计",
    "المجموع",
    "الاجمالي",
    "اجمالي",
    "รวม",
    "รวมทงสน",
    "razem",
    "toplam",
    "somma",
    "endbetrag",
    "kabuuan",
    "مجموع",
    "إجمالي",
    "الإجمالي",
    "إجمالى",
    "الإجمالى",
    "합계",
    "총계",
    "總計",
    "總額",
    "总价",
    "總價",
];

const TOTAL_QUALIFIER_WORDS: &[&str] = &[
    "discount",
    "discounts",
    "diskon",
    "potongan",
    "diskaun",
    "descuento",
    "descuentos",
    "desconto",
    "remise",
    "reduction",
    "rabais",
    "rabatt",
    "rabatte",
    "nachlass",
    "sconto",
    "sconti",
    "korting",
    "rabat",
    "rabaty",
    "indirim",
    "sleva",
    "alennus",
    "avslag",
    "promo",
    "promotion",
    "diskuwento",
    "折扣",
    "优惠",
    "割引",
    "値引",
    "สวนลด",
    "ส่วนลด",
    "خصم",
    "الخصم",
    "tax",
    "taxes",
    "vat",
    "gst",
    "hst",
    "iva",
    "impuesto",
    "impuestos",
    "tva",
    "mwst",
    "steuer",
    "steuern",
    "btw",
    "ppn",
    "kdv",
    "ptu",
    "cukai",
    "pajak",
    "vergi",
    "podatek",
    "taxe",
    "moms",
    "mva",
    "ust",
    "cgst",
    "sgst",
    "igst",
    "vatable",
    "ภาษ",
    "税",
    "税额",
    "税金",
    "消费税",
    "消費税",
    "内税",
    "ضريبة",
    "الضريبة",
    "items",
    "item",
    "quantity",
    "qty",
    "count",
    "articles",
    "article",
    "units",
    "pcs",
    "pieces",
    "adet",
    "miktar",
    "urun",
    "ilosc",
    "sztuk",
    "szt",
    "عدد",
    "كمية",
    "数量",
    "件数",
    "点数",
    "ポイント",
    "积分",
    "積分",
    "نقاط",
    "النقاط",
    "point",
    "points",
    "poin",
    "punkte",
    "punkty",
    "puan",
    "puntos",
    "pontos",
    "punti",
    "loyalty",
    "miles",
    "stamps",
    "คะแนน",
    "แต้ม",
    "รายการ",
    "จำนวน",
    "net",
    "netto",
    "neto",
    "nett",
    "净",
    "淨",
    "صافي",
    "الصافي",
    "sub",
    "sous",
    "ara",
    "alt",
    "zwischen",
    "الفرعي",
    "فرعي",
    "小计",
    "小計",
    "before",
    "avant",
    "vor",
    "przed",
    "قبل",
    "gross",
    "annual",
    "annually",
    "yearly",
    "year",
    "years",
    "contract",
    "contracts",
    "anual",
    "anuales",
    "annuel",
    "annuelle",
    "annee",
    "annuo",
    "annuale",
    "jahres",
    "jahr",
    "vertrag",
    "vertrags",
    "jaarlijks",
    "jaar",
    "taon",
    "tahunan",
    "年間",
    "年度",
    "연간",
];

static TOTAL_WORD_SET: LazyLock<HashSet<&'static str>> =
    LazyLock::new(|| TOTAL_WORD_FORMS.iter().copied().collect());

fn is_total_word(word: &str) -> bool {
    TOTAL_WORD_SET.contains(word)
}

fn contains_total_word(word: &str) -> bool {
    TOTAL_WORD_FORMS.iter().any(|total| word.contains(*total))
}

fn word_has_qualifier(word: &str) -> bool {
    TOTAL_QUALIFIER_WORDS
        .iter()
        .any(|qualifier| word == *qualifier || (*qualifier != "alt" && word.contains(*qualifier)))
}

fn raw_tokens_have_dash_break(tokens: &[String], left: usize, right: usize) -> bool {
    if right <= left + 1 {
        return false;
    }
    tokens[left + 1..right].iter().any(|token| {
        token
            .chars()
            .any(|ch| matches!(ch, '-' | '\u{2013}' | '\u{2014}' | '\u{2212}'))
    })
}

fn is_total_prefix_exclusion(word: &str) -> bool {
    word_has_qualifier(word)
        || EXCLUSION_PHRASES
            .iter()
            .any(|phrase| phrase.len() == 1 && phrase[0] == word)
        || matches!(
            word,
            "cash"
                | "amount"
                | "balance"
                | "remaining"
                | "available"
                | "change"
                | "tip"
                | "tips"
                | "gratuity"
                | "gratuities"
                | "trinkgeld"
                | "service"
                | "fee"
                | "fees"
                | "surcharge"
                | "surcharges"
                | "points"
                | "reward"
                | "rewards"
                | "savings"
                | "saved"
                | "refund"
                | "refunds"
                | "deposit"
                | "down"
                | "previous"
                | "prior"
                | "minimum"
                | "min"
                | "late"
                | "purchase"
                | "purchases"
                | "payment"
                | "payments"
                | "current"
                | "quotation"
                | "quote"
                | "return"
                | "debit"
                | "credit"
                | "instalment"
                | "instalments"
                | "installment"
                | "installments"
        )
}

fn total_compound_is_allowed(word: &str) -> bool {
    matches!(
        word,
        "税込合計"
            | "税込総額"
            | "含税合计"
            | "含税总计"
            | "含税总价"
            | "含税总额"
            | "含稅合計"
            | "含稅總計"
            | "含稅總價"
            | "含稅總額"
    )
}

fn total_preceding_modifier_is_allowed(word: &str) -> bool {
    matches!(word, "税込" | "税込み" | "内税" | "含税" | "含稅")
}

fn line_words(info: &LineInfo) -> Vec<String> {
    info.tokens
        .iter()
        .map(|token| normalize_label_token(token))
        .collect()
}

fn words_have_any(words: &[String], list: &[&str]) -> bool {
    words.iter().any(|word| {
        list.iter()
            .any(|entry| word == entry || (!entry.is_ascii() && word.contains(*entry)))
    })
}

fn words_have_pair(words: &[String], first: &str, second: &str) -> bool {
    words
        .windows(2)
        .any(|window| window[0] == first && window[1] == second)
}

const CHANGE_WORDS: &[&str] = &[
    "change",
    "sukli",
    "wechselgeld",
    "ruckgeld",
    "cambio",
    "retour",
    "vraceno",
    "reszta",
    "rendu",
    "resto",
    "troco",
    "kembalian",
    "tres",
    "おつり",
    "お釣り",
    "釣銭",
    "找零",
    "零钱",
    "الباقي",
    "باقي",
    "ทอน",
    "เงินทอน",
    "거스름돈",
    "找贖",
    "找赎",
    "сдача",
    "monnaie",
    "vuelto",
    "tien thua",
];

const CHANGE_COST_WORDS: &[&str] = &[
    "fee",
    "fees",
    "penalty",
    "penalties",
    "charge",
    "charges",
    "surcharge",
    "surcharges",
    "cost",
    "costs",
    "cargo",
    "cargos",
    "comision",
    "commission",
    "provision",
    "frais",
    "gebuhr",
    "gebuhren",
    "oplata",
    "oplaty",
    "biaya",
    "penalizacion",
    "penalidad",
    "multa",
    "sancion",
    "penalite",
    "penale",
    "sanzione",
    "penalizzazione",
    "boete",
    "kara",
    "penalti",
    "commissione",
    "comissao",
    "provvigione",
    "custo",
    "custos",
    "costi",
    "spese",
    "recargo",
    "majoration",
    "supplement",
    "zuschlag",
    "aufschlag",
    "taxa",
    "tarifa",
    "admin",
    "administration",
    "bearbeitung",
    "bearbeitungsgebuhr",
    "modification",
    "modificacion",
    "modifica",
    "remarcacao",
    "alteracao",
    "aenderung",
    "anderung",
    "罚款",
    "手续费",
    "手数料",
    "罰金",
    "違約金",
    "위약금",
    "수수료",
    "ค่าปรับ",
    "ค่าธรรมเนียม",
    "رسوم",
    "غرامة",
    "штраф",
    "пеня",
    "сбор",
];

const CHANGE_ALTERATION_WORDS: &[&str] = &[
    "ticket",
    "tickets",
    "billete",
    "billet",
    "boleto",
    "vuelo",
    "vuelos",
    "flight",
    "flights",
    "booking",
    "rebooking",
    "reservation",
    "reserva",
    "date",
    "fecha",
    "datum",
    "order",
    "pedido",
    "modification",
    "modificacion",
    "modifica",
    "aenderung",
    "anderung",
    "umbuchung",
    "reschedule",
    "reissue",
    "reemision",
    "rerouting",
    "itinerary",
    "itinerario",
    "route",
    "ruta",
    "biglietto",
    "biglietti",
    "volo",
    "prenotazione",
    "data",
    "vol",
    "voyage",
    "trajet",
    "bilhete",
    "voo",
    "flug",
    "reise",
];

const FARE_DIFFERENCE_WORDS: &[&str] = &[
    "difference",
    "differences",
    "diff",
    "diferencia",
    "diferencias",
    "differenz",
    "differenza",
    "diferenca",
    "verschil",
    "fark",
    "farki",
    "unterschied",
    "差价",
    "差额",
    "差額",
    "차액",
    "فرق",
    "الفرق",
    "ส่วนต่าง",
];

fn line_has_change_cost(words: &[String]) -> bool {
    let has_change = words_have_any(words, CHANGE_WORDS)
        || words_have_pair(words, "para", "ustu")
        || words_have_pair(words, "para", "üstü");
    if !has_change {
        return false;
    }
    words_have_any(words, CHANGE_COST_WORDS) || words_have_any(words, CHANGE_ALTERATION_WORDS)
}

fn line_has_change_word(words: &[String]) -> bool {
    if line_has_change_cost(words) {
        return false;
    }
    words_have_any(words, CHANGE_WORDS)
        || words_have_pair(words, "para", "ustu")
        || words_have_pair(words, "para", "üstü")
}

fn is_fare_difference_word(word: &str) -> bool {
    FARE_DIFFERENCE_WORDS.iter().any(|entry| {
        word == *entry || (*entry != "diff" && entry.len() >= 5 && word.contains(*entry))
    })
}

fn line_is_fare_difference(words: &[String]) -> bool {
    words.iter().any(|word| is_fare_word(word))
        && words.iter().any(|word| is_fare_difference_word(word))
}

fn filtered_line_is_fare_difference(filtered: &[(usize, String)]) -> bool {
    filtered.iter().any(|(_, word)| is_fare_word(word))
        && filtered
            .iter()
            .any(|(_, word)| is_fare_difference_word(word))
}

fn is_bare_month_label(phrase: &[&str]) -> bool {
    matches!(
        phrase,
        ["this", "month"]
            | ["este", "mes"]
            | ["ce", "mois"]
            | ["questo", "mese"]
            | ["diesen", "monat"]
            | ["dieser", "monat"]
    )
}

const CASH_WORDS: &[&str] = &[
    "cash",
    "tendered",
    "given",
    "gegeben",
    "nakit",
    "gotowka",
    "especes",
    "espèces",
    "efectivo",
    "contant",
    "contanti",
    "dinheiro",
    "tunai",
    "bar",
    "bayad",
    "tender",
    "现金",
    "現金",
    "เงินสด",
    "نقدا",
    "نقداً",
    "كاش",
];

fn line_has_payment_word(words: &[String]) -> bool {
    line_is_cash_given(words)
        || words_have_any(
            words,
            &[
                "paid",
                "paye",
                "pagado",
                "bezahlt",
                "odenen",
                "odenecek",
                "payment",
                "payments",
                "debit",
                "credit",
                "card",
                "visa",
                "mastercard",
                "amex",
                "carte",
                "karte",
                "tarjeta",
                "cartao",
                "ec",
                "transfer",
                "upi",
                "venmo",
                "zelle",
                "promptpay",
                "pay",
                "payable",
                "实付",
                "实收",
                "お支払",
                "お支払い",
                "ยอดชำระ",
                "ชำระ",
                "ชาระ",
                "dibayar",
                "settled",
                "settlement",
                "支付",
                "付款",
                "已付",
                "支払",
                "支払い",
                "カード",
                "クレジット",
                "현금",
                "카드",
                "결제",
                "지불",
                "완납",
                "จ่าย",
                "บัตร",
                "بطاقة",
                "مدفوع",
                "الدفع",
                "karta",
                "zaplacono",
                "zapłacono",
                "pago",
                "paiement",
                "zahlung",
                "cartão",
                "pagamento",
                "carta",
                "pagato",
                "kartu",
                "bayar",
                "kad",
                "tien mat",
                "the",
                "da thanh toan",
                "kiraya",
                "pamasahe",
            ],
        )
}
fn line_has_installment_word(words: &[String]) -> bool {
    words.iter().any(|word| {
        let trimmed = word.trim_matches(|ch: char| !ch.is_alphanumeric());
        matches!(
            trimmed,
            "x" | "vezes"
                | "parcela"
                | "parcelas"
                | "cuota"
                | "cuotas"
                | "installment"
                | "installments"
                | "instalment"
                | "instalments"
                | "taksit"
                | "taksitler"
                | "rate"
                | "rates"
                | "rata"
                | "raty"
                | "回"
                | "回払い"
        ) || (trimmed.len() >= 2
            && trimmed.ends_with('x')
            && trimmed[..trimmed.len() - 1]
                .chars()
                .all(|ch| ch.is_ascii_digit()))
    })
}

const DEPOSIT_WORDS: &[&str] = &[
    "deposit",
    "deposito",
    "depot",
    "advance",
    "prepayment",
    "anzahlung",
    "vorschuss",
    "vorauszahlung",
    "acompte",
    "arrhes",
    "verse",
    "versement",
    "anticipo",
    "sena",
    "zaliczka",
    "zadatek",
    "kapora",
    "avans",
    "acconto",
    "caparra",
    "sinal",
    "adiantamento",
    "aanbetaling",
    "voorschot",
    "deposito",
    "deposit",
    "muka",
    "panjar",
    "dp",
    "定金",
    "订金",
    "押金",
    "预付",
    "预收",
    "内金",
    "前受金",
    "前払金",
    "手付金",
    "預り金",
    "預金",
    "عربون",
    "مقدم",
    "مقدمة",
    "تأمين",
    "وديعة",
    "ضمان",
    "มัดจำ",
    "เงินมัดจำ",
    "เงินจอง",
    "handpenning",
    "avance",
    "downpayment",
    "depositum",
    "entrada",
    "arras",
    "pago inicial",
    "zaloha",
    "kaucja",
    "slozka",
    "depozito",
    "ดาวน์",
    "เงินดาวน์",
    "预付款",
    "预缴",
    "首付",
    "前払",
    "前払い",
    "頭金",
    "申込金",
    "계약금",
    "보증금",
    "선금",
    "선납",
    "예약금",
    "аванс",
    "предоплата",
    "задаток",
    "eloleg",
    "ара",
];

fn line_has_deposit_word(words: &[String]) -> bool {
    words_have_any(words, DEPOSIT_WORDS)
        || words_have_pair(words, "down", "payment")
        || words_have_pair(words, "uang", "muka")
        || words_have_pair(words, "on", "odeme")
        || words_have_pair(words, "ön", "ödeme")
}

const DISCOUNT_WORDS: &[&str] = &[
    "discount",
    "discounts",
    "diskon",
    "potongan",
    "diskaun",
    "descuento",
    "descuentos",
    "desconto",
    "remise",
    "reduction",
    "rabais",
    "rabatt",
    "rabatte",
    "rabaty",
    "rabat",
    "nachlass",
    "sconto",
    "sconti",
    "korting",
    "indirim",
    "sleva",
    "alennus",
    "avslag",
    "promo",
    "promotion",
    "diskuwento",
    "折扣",
    "优惠",
    "割引",
    "値引",
    "สวนลด",
    "ส่วนลด",
    "خصم",
    "الخصم",
    "تخفيض",
    "حسم",
    "rebaja",
    "rebajas",
    "rebate",
    "rebates",
    "markdown",
    "promotions",
    "abattement",
    "skonto",
    "クーポン",
    "割引き",
    "값인하",
    "할인",
    "에누리",
    "減價",
    "减价",
    "折让",
    "折讓",
    "满减",
    "滿減",
    "ลดราคา",
    "znizka",
    "obniżka",
    "obnizka",
    "kedvezmeny",
    "reducere",
    "εκπτωση",
    "скидка",
    "знижка",
    "giam gia",
    "tawad",
];

fn line_has_discount_word(words: &[String]) -> bool {
    words_have_any(words, DISCOUNT_WORDS)
}

fn line_has_credit_or_discount_word(words: &[String]) -> bool {
    line_has_deposit_word(words)
        || line_has_discount_word(words)
        || words_have_any(
            words,
            &[
                "credit",
                "less",
                "minus",
                "payment",
                "paid",
                "paye",
                "remise",
                "discount",
                "deposit",
                "acompte",
                "arrhes",
                "verse",
                "versement",
                "anzahlung",
                "depot",
                "advance",
                "down",
            ],
        )
}

fn line_has_deduction_word(words: &[String]) -> bool {
    if line_has_deposit_word(words) || line_has_discount_word(words) {
        return true;
    }
    let card_word = words_have_any(
        words,
        &[
            "card",
            "cards",
            "carte",
            "karte",
            "tarjeta",
            "mastercard",
            "visa",
            "amex",
        ],
    );
    if card_word {
        return false;
    }
    words_have_any(
        words,
        &[
            "less",
            "minus",
            "credit",
            "remise",
            "deduction",
            "voucher",
            "coupon",
        ],
    )
}

fn find_spans(tokens: &[String]) -> Vec<Span> {
    find_spans_for(tokens, None)
}

fn preceded_by_inclusion_word(tokens: &[String], index: usize) -> bool {
    let mut cursor = index;
    let mut steps = 0usize;
    while cursor > 0 && steps < 10 {
        cursor -= 1;
        steps += 1;
        let token = &tokens[cursor];
        let word = normalize_label_token(token);
        if word.is_empty() {
            continue;
        }
        if word.starts_with("incl") {
            return true;
        }
        if token_is_currency_only(token) || extract_amount_token(token).is_some() {
            let trimmed = token.trim();
            let only_percent_figure = !trimmed.is_empty()
                && trimmed
                    .chars()
                    .all(|ch| ch.is_ascii_digit() || matches!(ch, '%' | '.' | ',' | ':' | ';'));
            if only_percent_figure {
                continue;
            }
            return false;
        }
        if matches!(
            word.as_str(),
            "of" | "the"
                | "a"
                | "and"
                | "or"
                | "vat"
                | "tax"
                | "taxes"
                | "fee"
                | "fees"
                | "charge"
                | "charges"
                | "service"
                | "late"
                | "payment"
                | "payments"
                | "percent"
                | "pct"
                | "plus"
                | "with"
        ) {
            continue;
        }
        return false;
    }
    false
}

fn is_tax_or_discount_word(word: &str) -> bool {
    matches!(
        word,
        "tax"
            | "taxes"
            | "sales"
            | "service"
            | "gst"
            | "hst"
            | "vat"
            | "vatable"
            | "mwst"
            | "steuern"
            | "steuer"
            | "iva"
            | "impuesto"
            | "buwis"
            | "tva"
            | "btw"
            | "ppn"
            | "diskon"
            | "potongan"
            | "cukai"
            | "diskaun"
            | "thue"
            | "moms"
            | "mva"
            | "ust"
            | "cgst"
            | "sgst"
            | "igst"
            | "cgstsgst"
            | "vatexempt"
            | "zero"
            | "rated"
            | "zerorated"
            | "税込"
            | "税別"
            | "消費税"
            | "内消費税"
            | "内税"
            | "부가세"
            | "과세물품가액"
            | "discount"
            | "discounts"
            | "diskuwento"
            | "promo"
            | "promotion"
            | "amount"
            | "value"
            | "added"
    )
}

fn exclusion_follows_after_word(filtered: &[(usize, String)], start: usize) -> bool {
    let mut cursor = start;
    while cursor > 0 {
        cursor -= 1;
        let word = filtered[cursor].1.as_str();
        if word == "after" {
            return true;
        }
        if is_tax_or_discount_word(word)
            || matches!(word, "the" | "a" | "an" | "of" | "any" | "all")
            || word.chars().all(|ch| ch.is_ascii_digit() || ch == '%')
        {
            continue;
        }
        return false;
    }
    false
}

fn find_spans_for(tokens: &[String], kind: Option<DocumentKind>) -> Vec<Span> {
    let ignored_count_tokens = count_unit_indices(tokens);
    find_spans_with_ignored(tokens, kind, &ignored_count_tokens)
}

fn find_spans_with_ignored(
    tokens: &[String],
    kind: Option<DocumentKind>,
    ignored_count_tokens: &[usize],
) -> Vec<Span> {
    let mut filtered: Vec<(usize, String)> = Vec::new();
    let mut paren_depth = 0usize;
    let mut in_incl_tail = false;
    for (index, token) in tokens.iter().enumerate() {
        if ignored_count_tokens.contains(&index) {
            continue;
        }
        let opens = token.chars().filter(|ch| *ch == '(').count();
        let closes = token.chars().filter(|ch| *ch == ')').count();
        let inside_parens = paren_depth > 0 || opens > 0;
        paren_depth = paren_depth.saturating_add(opens).saturating_sub(closes);
        let normalized = normalize_label_token(token);
        if normalized.is_empty() {
            continue;
        }
        if in_incl_tail {
            if token.chars().any(|ch| ch.is_ascii_digit()) || extract_amount_token(token).is_some()
            {
                in_incl_tail = false;
            } else {
                continue;
            }
        }
        if normalized.starts_with("incl") {
            in_incl_tail = true;
            continue;
        }
        if inside_parens && extract_amount_token(token).is_none() {
            continue;
        }
        filtered.push((index, normalized));
    }
    if filtered.is_empty() {
        return Vec::new();
    }
    let mut excluded = vec![false; filtered.len()];
    let mut spans = Vec::new();
    let mut exclusion_matches: Vec<(usize, usize)> = Vec::new();
    for (start, (_, word)) in filtered.iter().enumerate() {
        let Some(candidates) = EXCLUSION_BY_FIRST.get(word.as_str()) else {
            continue;
        };
        for &(phrase_index, phrase) in candidates {
            let len = phrase.len();
            if start + len > filtered.len() {
                continue;
            }
            if (*phrase == ["purchase"]
                || *phrase == ["purchases"]
                || *phrase == ["deposit"]
                || *phrase == ["fee"]
                || *phrase == ["fees"]
                || *phrase == ["service", "fee"])
                && start > 0
                && filtered[start - 1].1 == "total"
            {
                continue;
            }
            if *phrase == ["deposit"]
                && start + 1 < filtered.len()
                && filtered[start + 1].1 == "received"
            {
                continue;
            }
            // "Total kg 5" counts goods, but with money on the line it is a total.
            if matches!(
                phrase,
                [
                    "total",
                    "weight" | "kg" | "kgs" | "kwh" | "liters" | "litres" | "ltr" | "ltrs"
                ]
            ) && tokens.iter().any(|token| {
                token_is_currency_only(token)
                    || extract_amount_token(token).is_some_and(|raw| raw.has_currency)
            }) {
                continue;
            }
            if *phrase == ["brutto"] && start > 0 && is_total_word(&filtered[start - 1].1) {
                continue;
            }
            let discount_after_word = start > 0
                && matches!(filtered[start - 1].1.as_str(), "after" | "less" | "minus")
                && phrase
                    .iter()
                    .any(|word| matches!(*word, "discount" | "discounts"));
            let tax_after_word = start > 0
                && phrase.iter().any(|word| is_tax_or_discount_word(word))
                && exclusion_follows_after_word(&filtered, start);
            if discount_after_word || tax_after_word {
                continue;
            }
            if phrase
                .iter()
                .skip(1)
                .enumerate()
                .all(|(offset, word)| filtered[start + offset + 1].1 == *word)
            {
                exclusion_matches.push((phrase_index, start));
            }
        }
    }
    exclusion_matches.sort_unstable();
    for (phrase_index, start) in exclusion_matches {
        let len = EXCLUSION_PHRASES[phrase_index].len();
        for offset in 0..len {
            excluded[start + offset] = true;
        }
        spans.push(Span {
            start: filtered[start].0,
            end: filtered[start + len - 1].0,
            kind: LabelKind::Excluded,
        });
    }
    for index in 0..filtered.len() {
        if excluded[index] {
            continue;
        }
        let word = filtered[index].1.as_str();
        if contains_total_word(word) && word_has_qualifier(word) && !total_compound_is_allowed(word)
        {
            excluded[index] = true;
            let token_index = filtered[index].0;
            if !spans.iter().any(|span| {
                span.kind == LabelKind::Excluded
                    && span.start == token_index
                    && span.end == token_index
            }) {
                spans.push(Span {
                    start: token_index,
                    end: token_index,
                    kind: LabelKind::Excluded,
                });
            }
        }
    }
    for index in 0..filtered.len() {
        if excluded[index] || !is_total_word(&filtered[index].1) {
            continue;
        }
        let word = filtered[index].1.clone();
        if total_compound_is_allowed(&word) {
            continue;
        }
        let mut first = None;
        let mut last = None;
        if index > 0
            && !raw_tokens_have_dash_break(tokens, filtered[index - 1].0, filtered[index].0)
            && is_total_prefix_exclusion(&filtered[index - 1].1)
            && !total_preceding_modifier_is_allowed(&filtered[index - 1].1)
        {
            first = Some(index - 1);
            last = Some(index - 1);
        }
        if index + 1 < filtered.len()
            && !raw_tokens_have_dash_break(tokens, filtered[index].0, filtered[index + 1].0)
            && word_has_qualifier(&filtered[index + 1].1)
            && !total_preceding_modifier_is_allowed(&filtered[index + 1].1)
        {
            if first.is_none() {
                first = Some(index + 1);
            }
            last = Some(index + 1);
        }
        if let (Some(left), Some(right)) = (first, last) {
            let start_index = index.min(left);
            let end_index = index.max(right);
            for mark in excluded.iter_mut().take(end_index + 1).skip(start_index) {
                *mark = true;
            }
            let start_token = filtered[start_index].0;
            let end_token = filtered[end_index].0;
            if !spans.iter().any(|span| {
                span.kind == LabelKind::Excluded
                    && span.start == start_token
                    && span.end == end_token
            }) {
                spans.push(Span {
                    start: start_token,
                    end: end_token,
                    kind: LabelKind::Excluded,
                });
            }
        }
    }
    let mut late_starts: Vec<usize> = Vec::new();
    let mut late_ranges: Vec<(usize, usize)> = Vec::new();
    for index in 0..filtered.len() {
        let word = filtered[index].1.as_str();
        let mut range_end = None;
        if word == "after" {
            if kind == Some(DocumentKind::Receipt)
                && preceded_by_inclusion_word(tokens, filtered[index].0)
            {
                continue;
            }
            for (next, (token_index, next_word)) in
                filtered.iter().enumerate().take(index + 5).skip(index + 1)
            {
                let token_index = *token_index;
                let next_word = next_word.as_str();
                if token_is_time_of_day(tokens, token_index) {
                    continue;
                }
                let raw = &tokens[token_index];
                if token_is_date_context(raw, next_word) {
                    range_end = Some(next);
                    break;
                }
                if let Some(amount) = extract_amount_token(raw) {
                    if amount.had_sep || amount.has_currency || !raw_token_looks_like_date(raw) {
                        break;
                    }
                }
                if !matches!(next_word, "the" | "this" | "next" | "of") {
                    let looked = next - index;
                    if looked >= 3 {
                        break;
                    }
                }
            }
        } else if word == "late" {
            if kind == Some(DocumentKind::Receipt)
                && preceded_by_inclusion_word(tokens, filtered[index].0)
            {
                continue;
            }
            if let Some(next) = ((index + 1)..filtered.len().min(index + 3)).find(|next| {
                matches!(
                    filtered[*next].1.as_str(),
                    "payment"
                        | "payments"
                        | "fee"
                        | "fees"
                        | "charge"
                        | "charges"
                        | "penalty"
                        | "penalties"
                        | "surcharge"
                        | "surcharges"
                )
            }) {
                range_end = Some(next);
            } else if index > 0
                && matches!(filtered[index - 1].1.as_str(), "paid" | "pay" | "payment")
            {
                range_end = Some(index);
            }
        } else if matches!(word, "surcharge" | "surcharges")
            && !(kind == Some(DocumentKind::Receipt)
                && preceded_by_inclusion_word(tokens, filtered[index].0))
        {
            range_end = Some(index);
        }
        if let Some(end) = range_end {
            late_starts.push(filtered[index].0);
            late_ranges.push((index, end));
        }
    }
    for (token_index, token) in tokens.iter().enumerate() {
        let word = normalize_label_token(token);
        if matches!(word.as_str(), "surcharge" | "surcharges")
            && !late_starts.contains(&token_index)
            && !(kind == Some(DocumentKind::Receipt)
                && preceded_by_inclusion_word(tokens, token_index))
        {
            late_starts.push(token_index);
        }
    }
    for (start, end) in &late_ranges {
        for mark in excluded.iter_mut().take(*end + 1).skip(*start) {
            *mark = true;
        }
        let start_token = filtered[*start].0;
        let end_token = filtered[*end].0;
        if !spans.iter().any(|span| {
            span.kind == LabelKind::Excluded && span.start == start_token && span.end == end_token
        }) {
            spans.push(Span {
                start: start_token,
                end: end_token,
                kind: LabelKind::Excluded,
            });
        }
    }
    let mut claimed = vec![false; filtered.len()];
    for index in 0..filtered.len() {
        if excluded[index] {
            continue;
        }
        let word = filtered[index].1.as_str();
        if !matches!(word, "pay" | "paid" | "payment" | "payable") {
            continue;
        }
        if word == "pay" && index > 0 && filtered[index - 1].1 == "please" {
            continue;
        }
        let mut prep = None;
        for next in (index + 1)..filtered.len().min(index + 5) {
            if excluded[next] {
                break;
            }
            let token_index = filtered[next].0;
            if token_is_time_of_day(tokens, token_index) {
                continue;
            }
            let next_word = filtered[next].1.as_str();
            if matches!(
                next_word,
                "by" | "before" | "until" | "till" | "through" | "thru" | "on" | "or"
            ) {
                prep = Some(next);
                break;
            }
            let raw = &tokens[token_index];
            if let Some(amount) = extract_amount_token(raw) {
                if amount.had_sep || amount.has_currency {
                    break;
                }
            }
        }
        let Some(prep_index) = prep else {
            continue;
        };
        let mut date_index = None;
        for next in (prep_index + 1)..filtered.len().min(prep_index + 5) {
            if excluded[next] {
                break;
            }
            let token_index = filtered[next].0;
            if token_is_time_of_day(tokens, token_index) {
                continue;
            }
            let raw = &tokens[token_index];
            let next_word = filtered[next].1.as_str();
            if token_is_date_context(raw, next_word) {
                date_index = Some(next);
                break;
            }
            if let Some(amount) = extract_amount_token(raw) {
                if amount.had_sep || amount.has_currency {
                    break;
                }
            }
        }
        if let Some(end) = date_index {
            if (index..=end).all(|mark| !excluded[mark] && !claimed[mark]) {
                for mark in claimed.iter_mut().take(end + 1).skip(index) {
                    *mark = true;
                }
                spans.push(Span {
                    start: filtered[index].0,
                    end: filtered[end].0,
                    kind: LabelKind::AmountDue,
                });
            }
        }
    }
    let mut label_candidates: Vec<(usize, usize, &'static [&'static str], LabelKind)> = Vec::new();
    for (start, (_, word)) in filtered.iter().enumerate() {
        let Some(candidates) = LABEL_BY_FIRST.get(word.as_str()) else {
            continue;
        };
        for &(phrase_index, phrase, kind) in candidates {
            if start + phrase.len() <= filtered.len() {
                label_candidates.push((phrase_index, start, phrase, kind));
            }
        }
    }
    label_candidates.sort_unstable_by_key(|candidate| (candidate.0, candidate.1));
    for (_, start, phrase, kind) in label_candidates {
        let len = phrase.len();
        let matches = !excluded[start]
            && !claimed[start]
            && phrase.iter().skip(1).enumerate().all(|(offset, word)| {
                let index = start + offset + 1;
                filtered[index].1 == *word && !excluded[index] && !claimed[index]
            });
        if matches
            && !(kind == LabelKind::Fare && filtered_line_is_fare_difference(&filtered))
            && !(is_bare_month_label(phrase) && start > 0)
        {
            for offset in 0..len {
                claimed[start + offset] = true;
            }
            spans.push(Span {
                start: filtered[start].0,
                end: filtered[start + len - 1].0,
                kind,
            });
        }
    }
    let first_amount_token = tokens
        .iter()
        .enumerate()
        .find(|(index, token)| {
            extract_amount_token(token).is_some()
                && !token_is_date_not_amount(tokens, *index)
                && !token_is_time_of_day(tokens, *index)
        })
        .map(|(index, _)| index);
    let late_before_amount = late_starts.iter().any(|start| {
        first_amount_token
            .map(|first| *start < first)
            .unwrap_or(true)
    });
    if late_before_amount {
        for span in &mut spans {
            if first_amount_token
                .map(|first| span.end < first)
                .unwrap_or(true)
            {
                span.kind = LabelKind::Excluded;
            }
        }
    }
    spans.sort_by_key(|span| (span.start, span.end));
    spans
}

fn token_is_parenthesized_integer(token: &str) -> bool {
    let trimmed = token.trim();
    trimmed.len() >= 3
        && trimmed.starts_with('(')
        && trimmed.ends_with(')')
        && trimmed[1..trimmed.len() - 1]
            .chars()
            .all(|ch| ch.is_ascii_digit())
}

fn build_line_infos(text: &str) -> Vec<LineInfo> {
    build_line_infos_for(text, None)
}

fn build_line_infos_for(text: &str, kind: Option<DocumentKind>) -> Vec<LineInfo> {
    let mut infos = Vec::new();
    for line in text.lines().take(MAX_LINES) {
        if line.trim().is_empty() {
            continue;
        }
        let tokens = tokenize_line(line);
        if tokens.is_empty() {
            continue;
        }
        let ignored_count_tokens = count_unit_indices(&tokens);
        let spans = find_spans_with_ignored(&tokens, kind, &ignored_count_tokens);
        let mut amounts = Vec::new();
        for (token_index, token) in tokens.iter().enumerate() {
            if ignored_count_tokens.contains(&token_index) {
                continue;
            }
            if token_is_time_of_day(&tokens, token_index) {
                continue;
            }
            if token_is_date_not_amount(&tokens, token_index) {
                continue;
            }
            if let Some(raw) = extract_amount_token(token) {
                amounts.push(AmountToken { token_index, raw });
            }
        }
        if amounts
            .iter()
            .any(|amount| amount_has_currency_or_cents(&tokens, amount.token_index, &amount.raw))
        {
            let has_currency_marker = amounts.iter().any(|amount| {
                amount.raw.has_currency
                    || currency_attached_to_amount(&tokens, amount.token_index, &amount.raw)
            });
            amounts.retain(|amount| {
                if !token_is_bare_year_or_day(&tokens, amount.token_index, &amount.raw) {
                    return true;
                }
                if let Ok(value) = amount.raw.numeric.parse::<u32>() {
                    if (1..=31).contains(&value) && !(1900..=2100).contains(&value) {
                        let previous_is_total = amount.token_index > 0
                            && normalize_label_token(&tokens[amount.token_index - 1]) == "total";
                        if previous_is_total && !has_currency_marker && value <= 9 {
                            return true;
                        }
                    }
                }
                false
            });
        }
        if amounts.len() > 1
            && amounts
                .iter()
                .any(|amount| !token_is_parenthesized_integer(&tokens[amount.token_index]))
        {
            amounts.retain(|amount| !token_is_parenthesized_integer(&tokens[amount.token_index]));
        }
        let label_only = !spans.is_empty() && amounts.is_empty();
        let amount_only = spans.is_empty() && !amounts.is_empty();
        infos.push(LineInfo {
            tokens,
            spans,
            amounts,
            label_only,
            amount_only,
        });
    }
    infos
}

fn nearest_span(spans: &[Span], token_index: usize) -> Option<LabelKind> {
    let mut best_before: Option<Span> = None;
    let mut best_after: Option<Span> = None;
    for span in spans {
        if span.end < token_index {
            if best_before.map(|best| span.end > best.end).unwrap_or(true) {
                best_before = Some(*span);
            }
        } else if span.start > token_index
            && best_after
                .map(|best| span.start < best.start)
                .unwrap_or(true)
        {
            best_after = Some(*span);
        }
    }
    best_before.or(best_after).map(|span| span.kind)
}

fn best_span_kind(spans: &[Span]) -> LabelKind {
    let mut best = LabelKind::Excluded;
    for span in spans {
        if span.kind.priority() > best.priority() {
            best = span.kind;
        }
    }
    best
}

fn is_ignorable_metadata_line(info: &LineInfo) -> bool {
    if !info.amounts.is_empty() || info.spans.is_empty() {
        return false;
    }
    if !info
        .spans
        .iter()
        .all(|span| span.kind == LabelKind::Excluded)
    {
        return false;
    }
    info.tokens.iter().any(|token| {
        let normalized = normalize_label_token(token);
        matches!(
            normalized.as_str(),
            "id" | "no" | "ref" | "reg" | "tin" | "acct" | "account"
        )
    })
}

fn amount_token_is_phone_noise(token: &str, raw: &RawAmount) -> bool {
    if raw.had_sep || raw.has_currency {
        return false;
    }
    let digits = raw.numeric.chars().filter(|ch| ch.is_ascii_digit()).count();
    digits >= 9 || (digits >= 4 && token.trim_start().starts_with('0'))
}

fn line_looks_like_phone(info: &LineInfo) -> bool {
    let mut digits = 0usize;
    let mut any_leading_zero = false;
    let mut any_text = false;
    for token in &info.tokens {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            continue;
        }
        any_text = true;
        // A leading "+" is a country code, as telling as a leading zero.
        if trimmed.starts_with('0') || trimmed.starts_with('+') {
            any_leading_zero = true;
        }
        for ch in trimmed.chars() {
            if ch.is_ascii_digit() {
                digits += 1;
            } else if !matches!(ch, ' ' | '-' | '(' | ')' | '+') {
                return false;
            }
        }
    }
    any_text && any_leading_zero && digits >= 7
}

fn token_is_currency_only(token: &str) -> bool {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.chars().all(|ch| {
        matches!(
            ch,
            '₱' | '₨'
                | '₹'
                | '$'
                | '£'
                | '€'
                | '¥'
                | '₩'
                | '₫'
                | '円'
                | '원'
                | '元'
                | '也'
                | ':'
        )
    }) {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if matches!(lower.as_str(), "zł" | "zl" | "ksh" | "tl" | "ريال" | "บาท") {
        return true;
    }
    let upper = trimmed
        .trim_matches(|ch: char| !ch.is_ascii_alphabetic())
        .to_ascii_uppercase();
    decimal_places(&upper).is_some()
}

fn line_is_figure_only(info: &LineInfo) -> bool {
    if info.amounts.is_empty() {
        return false;
    }
    let amount_indices: Vec<usize> = info.amounts.iter().map(|a| a.token_index).collect();
    info.tokens
        .iter()
        .enumerate()
        .all(|(index, token)| amount_indices.contains(&index) || token_is_currency_only(token))
}

fn amount_info_is_phone_noise(info: &LineInfo) -> bool {
    if info.amounts.is_empty() {
        return false;
    }
    if line_looks_like_phone(info) {
        return true;
    }
    if info.amounts.len() == 1 {
        let amount = &info.amounts[0];
        return amount_token_is_phone_noise(&info.tokens[amount.token_index], &amount.raw);
    }
    let mut total_digits = 0usize;
    let mut any_leading_zero = false;
    for amount in &info.amounts {
        if amount.raw.had_sep || amount.raw.has_currency {
            return false;
        }
        let digits = amount
            .raw
            .numeric
            .chars()
            .filter(|ch| ch.is_ascii_digit())
            .count();
        if digits == 0 {
            return false;
        }
        total_digits += digits;
        if info.tokens[amount.token_index]
            .trim_start()
            .starts_with('0')
        {
            any_leading_zero = true;
        }
    }
    total_digits >= 7 || any_leading_zero
}

fn inline_candidate_may_be_shifted(infos: &[LineInfo], line_index: usize) -> bool {
    let previous_is_label = line_index > 0
        && infos[line_index - 1].label_only
        && !infos[line_index - 1].spans.is_empty()
        && !is_ignorable_metadata_line(&infos[line_index - 1]);
    let next = infos.get(line_index + 1);
    let next_is_figure = next
        .map(|info| {
            info.amount_only && line_is_figure_only(info) && !amount_info_is_phone_noise(info)
        })
        .unwrap_or(false);
    previous_is_label && next_is_figure
}

fn tokens_have_grand_total(tokens: &[String]) -> bool {
    tokens
        .iter()
        .map(|token| normalize_label_token(token))
        .collect::<Vec<_>>()
        .windows(2)
        .any(|window| window[0] == "grand" && window[1] == "total")
}

fn collect_candidates(infos: &[LineInfo]) -> (Vec<LabeledCandidate>, Vec<RawAmount>) {
    let mut labeled = Vec::new();
    let mut unlabeled: Vec<(usize, RawAmount)> = Vec::new();
    let mut used_figure_lines = vec![false; infos.len()];
    let mut excluded_late_figure_lines = vec![false; infos.len()];
    let mut split_figure_blocks = 0usize;
    for (line_index, info) in infos.iter().enumerate() {
        if !info.spans.is_empty() && !info.amounts.is_empty() {
            let shifted = inline_candidate_may_be_shifted(infos, line_index);
            for amount in &info.amounts {
                if let Some(kind) = nearest_span(&info.spans, amount.token_index) {
                    if kind != LabelKind::Excluded {
                        labeled.push(LabeledCandidate {
                            raw: amount.raw.clone(),
                            kind,
                            line_index,
                            token_index: amount.token_index,
                            needs_check: shifted,
                            grand_total: tokens_have_grand_total(&info.tokens),
                        });
                    }
                } else {
                    unlabeled.push((line_index, amount.raw.clone()));
                }
            }
        } else if info.spans.is_empty() && !info.amounts.is_empty() && !line_looks_like_phone(info)
        {
            for amount in &info.amounts {
                unlabeled.push((line_index, amount.raw.clone()));
            }
        }
    }

    let mut index = 0usize;
    while index < infos.len() {
        if is_ignorable_metadata_line(&infos[index]) {
            index += 1;
            continue;
        }
        if infos[index].label_only {
            let label_start = index;
            let mut label_end = index;
            while label_end < infos.len()
                && infos[label_end].label_only
                && !is_ignorable_metadata_line(&infos[label_end])
            {
                label_end += 1;
            }
            let mut figure_rows: Vec<(usize, Vec<&AmountToken>)> = Vec::new();
            let mut noise_lines: Vec<usize> = Vec::new();
            let mut scan = label_end;
            while scan < infos.len() {
                let info = &infos[scan];
                if is_ignorable_metadata_line(info) {
                    scan += 1;
                    continue;
                }
                if !info.amount_only || !line_is_figure_only(info) {
                    break;
                }
                if amount_info_is_phone_noise(info) {
                    noise_lines.push(scan);
                } else {
                    figure_rows.push((scan, info.amounts.iter().collect()));
                }
                scan += 1;
            }
            let label_count = label_end - label_start;
            let row_count = figure_rows.len();
            for (figure_line, _) in &figure_rows {
                used_figure_lines[*figure_line] = true;
            }
            let block_is_late_excluded = infos[label_start..label_end].iter().all(|info| {
                !info.spans.is_empty()
                    && info
                        .spans
                        .iter()
                        .all(|span| span.kind == LabelKind::Excluded)
            }) && infos[label_start..label_end].iter().any(|info| {
                info.tokens.iter().any(|token| {
                    let word = normalize_label_token(token);
                    matches!(word.as_str(), "after" | "late" | "surcharge" | "surcharges")
                })
            });
            if block_is_late_excluded {
                for (figure_line, _) in &figure_rows {
                    excluded_late_figure_lines[*figure_line] = true;
                }
            }
            let label_texts: Vec<Vec<String>> = infos[label_start..label_end]
                .iter()
                .map(|info| {
                    info.tokens
                        .iter()
                        .map(|token| normalize_label_token(token))
                        .collect()
                })
                .collect();
            let duplicate_label_line = label_texts
                .iter()
                .enumerate()
                .any(|(left, text)| !text.is_empty() && label_texts[left + 1..].contains(text));
            let joined_label_gap = infos[label_start..label_end].iter().any(|info| {
                if info.spans.len() < 2 {
                    return false;
                }
                let first = info.spans.iter().map(|span| span.start).min().unwrap_or(0);
                let last = info.spans.iter().map(|span| span.end).max().unwrap_or(0);
                (first..=last).any(|token_index| {
                    let covered = info
                        .spans
                        .iter()
                        .any(|span| token_index >= span.start && token_index <= span.end);
                    !covered
                        && info
                            .tokens
                            .get(token_index)
                            .map(|token| token.chars().any(|ch| ch.is_ascii_digit() || ch == '%'))
                            .unwrap_or(false)
                })
            });
            let duplicate_block = duplicate_label_line || joined_label_gap;
            let extra_label_text = infos[label_start..label_end].iter().any(|info| {
                let first = info.spans.iter().map(|span| span.start).min().unwrap_or(0);
                let uncovered_before = info
                    .tokens
                    .iter()
                    .enumerate()
                    .filter(|(token_index, token)| {
                        *token_index < first
                            && token.chars().any(|ch| ch.is_alphabetic())
                            && normalize_currency_code(token).is_none()
                    })
                    .count();
                uncovered_before >= 2
            });
            let repeated_figure_value = |figure_line: usize, amount: &AmountToken| {
                figure_rows.iter().any(|(other_line, amounts)| {
                    *other_line != figure_line
                        && amounts.iter().any(|other| {
                            other.raw.numeric == amount.raw.numeric
                                && other.raw.negative == amount.raw.negative
                        })
                })
            };
            if row_count > 0 {
                split_figure_blocks += 1;
                if label_count > row_count && row_count == 1 && figure_rows[0].1.len() == 1 {
                    let (figure_line, amounts) = &figure_rows[0];
                    let amount = amounts[0];
                    let mut kinds: Vec<(LabelKind, bool)> = Vec::new();
                    for label_line in &infos[label_start..label_end] {
                        let kind = best_span_kind(&label_line.spans);
                        let excluded = kind == LabelKind::Excluded;
                        if !excluded {
                            kinds.push((kind, true));
                        } else {
                            kinds.push((kind, false));
                        }
                    }
                    let winner = kinds
                        .iter()
                        .filter(|(kind, _)| *kind != LabelKind::Excluded)
                        .map(|(kind, _)| *kind)
                        .max_by_key(|kind| kind.priority());
                    if let Some(winner) = winner {
                        let other_high = kinds.iter().any(|(kind, non_excluded)| {
                            *non_excluded
                                && *kind != winner
                                && kind.priority() > LabelKind::Payment.priority()
                        });
                        let noise_before = noise_lines.iter().any(|&noise| noise < *figure_line);
                        let grand_total = infos[label_start..label_end]
                            .iter()
                            .any(|info| tokens_have_grand_total(&info.tokens));
                        labeled.push(LabeledCandidate {
                            raw: amount.raw.clone(),
                            kind: winner,
                            line_index: *figure_line,
                            token_index: amount.token_index,
                            needs_check: noise_before
                                || other_high
                                || duplicate_block
                                || extra_label_text
                                || repeated_figure_value(*figure_line, amount),
                            grand_total,
                        });
                    }
                } else if label_count > row_count {
                    for row in 0..row_count {
                        let (figure_line, amounts) = &figure_rows[row];
                        let spans = &infos[label_start + row].spans;
                        let grand_total = tokens_have_grand_total(&infos[label_start + row].tokens);
                        if spans.len() == amounts.len() {
                            for (span, amount) in spans.iter().zip(amounts.iter()) {
                                if span.kind != LabelKind::Excluded {
                                    labeled.push(LabeledCandidate {
                                        raw: amount.raw.clone(),
                                        kind: span.kind,
                                        line_index: *figure_line,
                                        token_index: amount.token_index,
                                        needs_check: true,
                                        grand_total,
                                    });
                                }
                            }
                        } else if amounts.len() == 1 {
                            let kind = best_span_kind(spans);
                            if kind != LabelKind::Excluded {
                                labeled.push(LabeledCandidate {
                                    raw: amounts[0].raw.clone(),
                                    kind,
                                    line_index: *figure_line,
                                    token_index: amounts[0].token_index,
                                    needs_check: true,
                                    grand_total,
                                });
                            }
                        }
                    }
                } else {
                    let mut offset = 0usize;
                    let mut offset_uncertain = false;
                    if label_count < row_count {
                        let deficit = row_count - label_count;
                        let mut available = 0usize;
                        let mut back = label_start;
                        while back > 0 {
                            let prev = &infos[back - 1];
                            if prev.spans.is_empty() && prev.amounts.is_empty() {
                                available += 1;
                                back -= 1;
                            } else {
                                break;
                            }
                        }
                        offset = deficit;
                        offset_uncertain = available <= deficit;
                    }
                    for row in 0..label_count {
                        let figure_index = row + offset;
                        if figure_index >= row_count {
                            break;
                        }
                        let (figure_line, amounts) = &figure_rows[figure_index];
                        let spans = &infos[label_start + row].spans;
                        let grand_total = tokens_have_grand_total(&infos[label_start + row].tokens);
                        let noise_before = noise_lines.iter().any(|&noise| noise < *figure_line);
                        let needs_check = noise_before
                            || offset_uncertain
                            || duplicate_block
                            || extra_label_text
                            || repeated_figure_value(*figure_line, amounts[0]);
                        if spans.len() == amounts.len() {
                            for (span, amount) in spans.iter().zip(amounts.iter()) {
                                if span.kind != LabelKind::Excluded {
                                    labeled.push(LabeledCandidate {
                                        raw: amount.raw.clone(),
                                        kind: span.kind,
                                        line_index: *figure_line,
                                        token_index: amount.token_index,
                                        needs_check,
                                        grand_total,
                                    });
                                }
                            }
                        } else if amounts.len() == 1 {
                            let kind = best_span_kind(spans);
                            if kind != LabelKind::Excluded {
                                labeled.push(LabeledCandidate {
                                    raw: amounts[0].raw.clone(),
                                    kind,
                                    line_index: *figure_line,
                                    token_index: amounts[0].token_index,
                                    needs_check,
                                    grand_total,
                                });
                            }
                        }
                    }
                }
            }
            index = scan.max(index + 1);
        } else {
            index += 1;
        }
    }
    let leftover_figure_lines = infos.iter().enumerate().any(|(line_index, info)| {
        !used_figure_lines[line_index]
            && info.amount_only
            && line_is_figure_only(info)
            && !amount_info_is_phone_noise(info)
            && !is_ignorable_metadata_line(info)
    });
    if leftover_figure_lines || split_figure_blocks > 2 {
        for candidate in &mut labeled {
            candidate.needs_check = true;
        }
    }
    let unlabeled = unlabeled
        .into_iter()
        .filter(|(line_index, _)| !excluded_late_figure_lines[*line_index])
        .map(|(_, raw)| raw)
        .collect();
    (labeled, unlabeled)
}

fn detect_style(infos: &[LineInfo], exponent: u8) -> SepStyle {
    let mut dot_decimal = 0usize;
    let mut comma_decimal = 0usize;
    for info in infos {
        for amount in &info.amounts {
            let raw = amount.raw.numeric.as_str();
            let dots: Vec<usize> = raw
                .char_indices()
                .filter_map(|(index, ch)| (ch == '.').then_some(index))
                .collect();
            let commas: Vec<usize> = raw
                .char_indices()
                .filter_map(|(index, ch)| (ch == ',').then_some(index))
                .collect();
            if !dots.is_empty() && !commas.is_empty() {
                if dots[dots.len() - 1] > commas[commas.len() - 1] {
                    dot_decimal += 1;
                } else {
                    comma_decimal += 1;
                }
                continue;
            }
            let (positions, sep) = if !dots.is_empty() {
                (dots, '.')
            } else if !commas.is_empty() {
                (commas, ',')
            } else {
                continue;
            };
            if positions.len() == 1 {
                let tail = raw.len() - positions[0] - 1;
                match tail {
                    1 | 2 | 4 => {
                        if sep == '.' {
                            dot_decimal += 1;
                        } else {
                            comma_decimal += 1;
                        }
                    }
                    3 if exponent == 3 && sep == '.' => dot_decimal += 1,
                    _ => {}
                }
            }
        }
    }
    if dot_decimal > comma_decimal {
        SepStyle::DotDecimal
    } else if comma_decimal > dot_decimal {
        SepStyle::CommaDecimal
    } else {
        SepStyle::Unknown
    }
}

fn whole_text_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    for line in text.lines().take(MAX_LINES) {
        for token in line.split_whitespace() {
            let normalized = normalize_label_token(token);
            if !normalized.is_empty() {
                words.push(normalized);
            }
        }
    }
    words
}

fn words_contain(words: &[String], phrase: &[&str]) -> bool {
    if phrase.is_empty() || words.len() < phrase.len() {
        return false;
    }
    for start in 0..=words.len() - phrase.len() {
        if phrase
            .iter()
            .enumerate()
            .all(|(offset, word)| words[start + offset] == *word)
        {
            return true;
        }
    }
    false
}

fn has_any_phrase(words: &[String], phrases: &[&[&str]]) -> bool {
    phrases.iter().any(|phrase| words_contain(words, phrase))
}

const CREDIT_NOTE_PHRASES: &[&[&str]] = &[
    &["credit", "note"],
    &["credit", "memo"],
    &["refund", "receipt"],
    &["return", "receipt"],
    &["credit", "adjustment"],
    &["gutschrift"],
];

fn has_refund_heading(text: &str) -> bool {
    for line in text
        .lines()
        .take(MAX_LINES)
        .filter(|line| !line.trim().is_empty())
        .take(5)
    {
        let words: Vec<String> = line
            .split_whitespace()
            .map(normalize_label_token)
            .filter(|word| !word.is_empty())
            .collect();
        let heading: Vec<&str> = words.iter().map(String::as_str).collect();
        if matches!(
            heading[..],
            ["refund"]
                | ["storno"]
                | ["remboursement"]
                | ["devolucion"]
                | ["rimborso"]
                | ["reso", "merce"]
                | ["reembolso"]
                | ["estorno"]
                | ["返品"]
                | ["返金"]
                | ["환불"]
        ) {
            return true;
        }
    }
    false
}

const QUOTATION_PHRASES: &[&[&str]] = &[&["not", "an", "invoice"], &["pro", "forma"]];

const QUOTATION_WORDS: &[&[&str]] = &[
    &["quotation"],
    &["quotations"],
    &["quote"],
    &["quotes"],
    &["estimate"],
    &["estimates"],
];

fn has_quotation_heading(text: &str) -> bool {
    for line in text
        .lines()
        .take(MAX_LINES)
        .filter(|line| !line.trim().is_empty())
        .take(5)
    {
        let Some(first) = line.split_whitespace().next() else {
            continue;
        };
        let normalized = normalize_label_token(first);
        if matches!(
            normalized.as_str(),
            "quotation" | "quotations" | "quote" | "quotes" | "estimate" | "estimates"
        ) {
            return true;
        }
    }
    false
}

fn has_money_label(text: &str) -> bool {
    text.lines().take(MAX_LINES).any(|line| {
        let tokens = tokenize_line(line);
        find_spans(&tokens)
            .iter()
            .any(|span| span.kind != LabelKind::Excluded)
    })
}

const PENDING_PHRASES: &[&[&str]] = &[
    &["payment", "request"],
    &["request", "money"],
    &["waiting", "for", "payment"],
    &["not", "yet", "paid"],
    &["pending", "payment"],
];

fn direction_for(
    kind: DocumentKind,
    words: &[String],
    chosen_kind: Option<LabelKind>,
) -> MoneyDirection {
    match kind {
        DocumentKind::Payslip => MoneyDirection::In,
        DocumentKind::Refund => MoneyDirection::In,
        DocumentKind::Quotation | DocumentKind::Other => MoneyDirection::NotPayment,
        DocumentKind::PaymentScreenshot => {
            if matches!(chosen_kind, Some(LabelKind::Received))
                || has_any_phrase(
                    words,
                    &[
                        &["you", "received"],
                        &["amount", "received"],
                        &["money", "received"],
                        &["received", "from"],
                        &["cash", "in"],
                    ],
                )
            {
                MoneyDirection::In
            } else {
                MoneyDirection::Out
            }
        }
        DocumentKind::Receipt | DocumentKind::Bill | DocumentKind::Invoice => {
            if has_any_phrase(
                words,
                &[
                    &["no", "payment", "needed"],
                    &["no", "payment", "due"],
                    &["no", "payment", "required"],
                    &["cash", "deposit", "slip"],
                    &["deposit", "slip"],
                ],
            ) {
                MoneyDirection::NotPayment
            } else {
                MoneyDirection::Out
            }
        }
    }
}

fn amount_has_credit_marker(info: &LineInfo, token_index: usize) -> bool {
    for token in info.tokens.iter().skip(token_index + 1) {
        if !token.chars().any(|ch| ch.is_alphanumeric()) {
            continue;
        }
        let normalized = normalize_label_token(token);
        return matches!(normalized.as_str(), "cr" | "cr.");
    }
    false
}

fn has_japanese_or_korean_script(text: &str) -> bool {
    text.chars().any(|ch| {
        matches!(
            ch as u32,
            0x3040..=0x30ff | 0xac00..=0xd7af | 0x1100..=0x11ff | 0x3130..=0x318f
        )
    })
}

fn has_unresolved_symbol_guard(text: &str, words: &[String]) -> bool {
    let mut families = 0u8;
    for ch in text.chars() {
        let family = match ch {
            '$' => 1,
            '£' => 2,
            '¥' | '￥' => 4,
            '₩' => 8,
            '₨' => 16,
            _ => 0,
        };
        families |= family;
    }
    if words.iter().any(|word| word == "rs") {
        families |= 16;
    }
    families.count_ones() > 1
}

fn cash_change_delta(infos: &[LineInfo], code: &str, exponent: u8, style: SepStyle) -> Option<i64> {
    let mut cash: Option<i64> = None;
    let mut change: Option<i64> = None;
    for info in infos {
        if info.amounts.is_empty() {
            continue;
        }
        let words = line_words(info);
        let is_cash = line_is_cash_given(&words);
        let is_change = line_has_change_word(&words);
        if !is_cash && !is_change {
            continue;
        }
        for amount in &info.amounts {
            if amount.raw.negative {
                continue;
            }
            if let Ok(parsed) = parse_with_style(&amount.raw.numeric, code, exponent, style) {
                if is_cash && cash.is_none() {
                    cash = Some(parsed.minor_units);
                }
                if is_change && change.is_none() {
                    change = Some(parsed.minor_units);
                }
            }
        }
    }
    match (cash, change) {
        (Some(cash), Some(change)) if cash > change => Some(cash - change),
        _ => None,
    }
}

fn service_fee_amount(
    infos: &[LineInfo],
    code: &str,
    exponent: u8,
    style: SepStyle,
) -> Option<i64> {
    let mut total = 0i64;
    let mut found = false;
    for info in infos {
        if info.amounts.is_empty() {
            continue;
        }
        let words: Vec<String> = info
            .tokens
            .iter()
            .map(|token| normalize_label_token(token))
            .collect();
        let has_tax_word = words
            .iter()
            .any(|word| matches!(word.as_str(), "tax" | "taxes" | "vat" | "gst" | "hst"));
        let has_service_fee = words.windows(2).any(|window| {
            window[0] == "service"
                && matches!(window[1].as_str(), "fee" | "fees" | "charge" | "charges")
        }) || (!has_tax_word
            && words
                .iter()
                .any(|word| matches!(word.as_str(), "fee" | "fees")));
        if !has_service_fee {
            continue;
        }
        for amount in &info.amounts {
            if amount.raw.negative {
                continue;
            }
            if let Ok(parsed) = parse_with_style(&amount.raw.numeric, code, exponent, style) {
                total = total.saturating_add(parsed.minor_units);
                found = true;
            }
        }
    }
    found.then_some(total)
}

fn tip_line(words: &[String]) -> bool {
    words.iter().any(|word| {
        matches!(
            word.as_str(),
            "tip"
                | "tips"
                | "gratuity"
                | "gratuities"
                | "trinkgeld"
                | "propina"
                | "pourboire"
                | "mancia"
                | "gorjeta"
        )
    })
}

fn service_charge_line(words: &[String]) -> bool {
    words.windows(2).any(|window| {
        window[0] == "service"
            && matches!(window[1].as_str(), "charge" | "charges" | "fee" | "fees")
    })
}

fn add_on_amount(
    infos: &[LineInfo],
    service: bool,
    code: &str,
    exponent: u8,
    style: SepStyle,
) -> Option<(i64, usize)> {
    let mut found: Option<(i64, usize)> = None;
    for (line_index, info) in infos.iter().enumerate() {
        let words: Vec<String> = info
            .tokens
            .iter()
            .map(|token| normalize_label_token(token))
            .collect();
        let matches = if service {
            service_charge_line(&words)
        } else {
            tip_line(&words)
        };
        if !matches {
            continue;
        }
        if words.iter().any(|word| {
            matches!(
                word.as_str(),
                "suggested"
                    | "suggest"
                    | "suggestion"
                    | "suggestions"
                    | "optional"
                    | "option"
                    | "options"
                    | "guide"
                    | "guides"
            )
        }) {
            continue;
        }
        if !service
            && words
                .iter()
                .any(|word| matches!(word.as_str(), "total" | "subtotal" | "grand"))
        {
            continue;
        }
        let (amount, amount_line_index) = if info.amounts.len() == 1 {
            (&info.amounts[0], line_index)
        } else if info.amounts.is_empty() {
            if words
                .iter()
                .any(|word| matches!(word.as_str(), "tips" | "gratuities"))
            {
                continue;
            }
            let Some(next) = infos.get(line_index + 1) else {
                continue;
            };
            if !next.amount_only || next.amounts.len() != 1 || !line_is_figure_only(next) {
                continue;
            }
            if let Some(after_next) = infos.get(line_index + 2) {
                if after_next.amount_only
                    && !after_next.amounts.is_empty()
                    && line_is_figure_only(after_next)
                {
                    return None;
                }
            }
            (&next.amounts[0], line_index + 1)
        } else {
            return None;
        };
        if amount.raw.negative {
            return None;
        }
        let parsed = parse_with_style(&amount.raw.numeric, code, exponent, style).ok()?;
        if found.is_some() {
            return None;
        }
        found = Some((parsed.minor_units, amount_line_index));
    }
    found
}

fn service_charge_above_total_due_matches_base(
    infos: &[LineInfo],
    chosen_line_index: usize,
    total_minor: i64,
    code: &str,
    exponent: u8,
    style: SepStyle,
) -> bool {
    let Some(chosen_info) = infos.get(chosen_line_index) else {
        return false;
    };
    let chosen_words = line_words(chosen_info);
    if !has_any_phrase(
        &chosen_words,
        &[&["total", "due"], &["total", "amount", "due"]],
    ) {
        return false;
    }
    let Some((fee, fee_line_index)) = add_on_amount(infos, true, code, exponent, style) else {
        return false;
    };
    if fee <= 0 || fee_line_index >= chosen_line_index {
        return false;
    }
    let Some(base) = total_minor.checked_sub(fee) else {
        return false;
    };
    if base <= 0 {
        return false;
    }
    infos.iter().enumerate().any(|(line_index, info)| {
        if line_index >= chosen_line_index
            || line_index == fee_line_index
            || info.amounts.len() != 1
            || info.amounts[0].raw.negative
        {
            return false;
        }
        let words = line_words(info);
        if line_has_payment_word(&words)
            || line_has_change_word(&words)
            || line_has_deposit_word(&words)
            || line_has_discount_word(&words)
        {
            return false;
        }
        if info.spans.iter().any(|span| {
            matches!(
                span.kind,
                LabelKind::Total | LabelKind::AmountDue | LabelKind::Excluded
            )
        }) || words.iter().any(|word| is_total_word(word))
        {
            return false;
        }
        parsed_line_value(info, code, exponent, style) == Some(base)
    })
}

fn corroborated_grand_total_index(
    infos: &[LineInfo],
    best: &[&LabeledCandidate],
    parsed: &[(ParsedAmount, LabelKind)],
    code: &str,
    exponent: u8,
    style: SepStyle,
) -> Option<usize> {
    if parsed.len() != best.len() || best.len() < 2 {
        return None;
    }
    if !best
        .iter()
        .all(|candidate| candidate.kind == LabelKind::Total)
    {
        return None;
    }
    let grand_indices: Vec<usize> = best
        .iter()
        .enumerate()
        .filter(|(_, candidate)| candidate.grand_total)
        .map(|(index, _)| index)
        .collect();
    if grand_indices.is_empty() {
        return None;
    }
    let grand_value = parsed[grand_indices[0]].0.minor_units;
    if grand_indices
        .iter()
        .any(|index| parsed[*index].0.minor_units != grand_value)
    {
        return None;
    }
    let grand_line = best[grand_indices[0]].line_index;
    let mut base_value: Option<i64> = None;
    let mut base_line = 0usize;
    for (index, candidate) in best.iter().enumerate() {
        if candidate.grand_total {
            continue;
        }
        if candidate.line_index >= grand_line {
            return None;
        }
        let value = parsed[index].0.minor_units;
        if base_value.map(|base| base != value).unwrap_or(false) {
            return None;
        }
        base_value = Some(value);
        base_line = base_line.max(candidate.line_index);
    }
    let base_value = base_value?;
    let tip = add_on_amount(infos, false, code, exponent, style);
    let service = add_on_amount(infos, true, code, exponent, style);
    let matches_add_on = |add_on: Option<(i64, usize)>| {
        let Some((value, line_index)) = add_on else {
            return false;
        };
        value > 0
            && line_index > base_line
            && line_index < grand_line
            && base_value.checked_add(value) == Some(grand_value)
    };
    let matches_both = match (tip, service) {
        (Some((tip_value, tip_line)), Some((service_value, service_line))) => {
            tip_value > 0
                && service_value > 0
                && tip_line > base_line
                && tip_line < grand_line
                && service_line > base_line
                && service_line < grand_line
                && base_value
                    .checked_add(tip_value)
                    .and_then(|sum| sum.checked_add(service_value))
                    == Some(grand_value)
        }
        _ => false,
    };
    if matches_add_on(tip) || matches_add_on(service) || matches_both {
        Some(grand_indices[0])
    } else {
        None
    }
}

fn reconstruct_missing_decimal(
    raw: &RawAmount,
    parsed_minor: i64,
    delta: Option<i64>,
) -> Option<i64> {
    if !raw.numeric.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let literal = raw.numeric.parse::<i64>().ok()?;
    let delta = delta?;
    if delta > 0 && literal == delta && parsed_minor != delta {
        Some(delta)
    } else {
        None
    }
}

fn non_payment_lines_sum_matches_target(
    infos: &[LineInfo],
    chosen_line_index: usize,
    target_value: i64,
    parse_code: &str,
    exponent: u8,
    style: SepStyle,
) -> bool {
    let mut sum = 0i64;
    for (line_index, info) in infos.iter().enumerate() {
        if line_index == chosen_line_index || info.amounts.is_empty() {
            continue;
        }
        let words = line_words(info);
        if line_has_payment_word(&words) || line_has_change_word(&words) {
            continue;
        }
        if info
            .spans
            .iter()
            .any(|span| matches!(span.kind, LabelKind::Total | LabelKind::AmountDue))
            || words.iter().any(|word| is_total_word(word))
        {
            continue;
        }
        if line_has_discount_word(&words) {
            continue;
        }
        if let Some(value) = parsed_line_value(info, parse_code, exponent, style) {
            sum += value;
        }
    }
    sum == target_value
}

fn parsed_line_value(
    info: &LineInfo,
    parse_code: &str,
    exponent: u8,
    style: SepStyle,
) -> Option<i64> {
    info.amounts.iter().find_map(|token| {
        parse_with_style(&token.raw.numeric, parse_code, exponent, style)
            .ok()
            .map(|amount| amount.minor_units)
    })
}

fn line_has_negative_sign(info: &LineInfo) -> bool {
    if info.amounts.iter().any(|token| token.raw.negative) {
        return true;
    }
    info.tokens.iter().any(|token| {
        let trimmed = token.trim();
        trimmed.starts_with('-')
            || trimmed.starts_with('−')
            || trimmed.starts_with('–')
            || (trimmed.starts_with('(') && !trimmed.ends_with(')'))
    })
}

fn parsed_line_signed_by_sign(
    info: &LineInfo,
    parse_code: &str,
    exponent: u8,
    style: SepStyle,
) -> Option<i64> {
    let value = parsed_line_value(info, parse_code, exponent, style)?;
    Some(if line_has_negative_sign(info) {
        -value
    } else {
        value
    })
}

const MINIMUM_PAYMENT_PHRASES: &[&[&str]] = &[
    &["minimum"],
    &["minimum", "due"],
    &["minimum", "amount", "due"],
    &["minimum", "payment"],
    &["minimum", "payment", "due"],
    &["min", "due"],
    &["min", "amount", "due"],
    &["pago", "minimo"],
    &["pago", "minimo", "mensual"],
    &["pago", "minimo", "vencido"],
    &["pagamento", "minimo"],
    &["paiement", "minimum"],
    &["versement", "minimum"],
    &["mindestzahlung"],
    &["mindestbetrag"],
    &["mindestzahlung", "fallig"],
    &["最低支払額"],
    &["最低お支払い額"],
    &["最低返済額"],
];

fn line_has_minimum_payment(words: &[String]) -> bool {
    MINIMUM_PAYMENT_PHRASES.iter().any(|phrase| {
        let matches = words.iter().any(|word| {
            phrase.iter().any(|part| {
                word == part
                    || (!part.is_ascii() && word.contains(*part))
                    || (*part == "minimum" && word.contains("minimum"))
            })
        });
        matches
            && if phrase.len() == 1 {
                true
            } else {
                words.windows(phrase.len()).any(|window| {
                    phrase
                        .iter()
                        .enumerate()
                        .all(|(index, part)| window[index] == *part)
                })
            }
    })
}

fn line_has_new_balance_word(words: &[String]) -> bool {
    words.windows(2).any(|window| {
        matches!(
            (window[0].as_str(), window[1].as_str()),
            ("new", "balance")
                | ("nuevo", "saldo")
                | ("saldo", "nuevo")
                | ("saldo", "actual")
                | ("nouveau", "solde")
                | ("solde", "actuel")
                | ("neuer", "saldo")
                | ("neues", "saldo")
                | ("aktueller", "saldo")
                | ("novo", "saldo")
                | ("saldo", "atual")
                | ("nuovo", "saldo")
                | ("saldo", "attuale")
                | ("bagong", "balanse")
                | ("outstanding", "balance")
                | ("current", "balance")
                | ("total", "balance")
        )
    }) || words
        .iter()
        .any(|word| matches!(word.as_str(), "今回残高" | "新残高"))
}

fn line_has_non_balance_card_word(words: &[String]) -> bool {
    words_have_any(
        words,
        &[
            "available",
            "limit",
            "rewards",
            "reward",
            "points",
            "point",
            "miles",
            "date",
            "rate",
            "apr",
            "after",
        ],
    )
}

fn statement_balance_row_sum(
    infos: &[LineInfo],
    chosen_line_index: usize,
    parse_code: &str,
    exponent: u8,
    style: SepStyle,
) -> (usize, i64) {
    let mut rows = 0usize;
    let mut sum = 0i64;
    for (line_index, info) in infos.iter().enumerate() {
        if line_index == chosen_line_index || info.amounts.is_empty() {
            continue;
        }
        let words = line_words(info);
        if line_has_minimum_payment(&words) || line_has_non_balance_card_word(&words) {
            continue;
        }
        if info.spans.iter().any(|span| {
            span.kind != LabelKind::Excluded
                && matches!(
                    span.kind,
                    LabelKind::Total | LabelKind::AmountDue | LabelKind::StatementBalance
                )
        }) || words.iter().any(|word| is_total_word(word))
        {
            continue;
        }
        let Some(mut value) = parsed_line_signed_by_sign(info, parse_code, exponent, style) else {
            continue;
        };
        if value > 0
            && (line_has_payment_word(&words)
                || line_has_discount_word(&words)
                || line_has_deduction_word(&words)
                || words_have_any(&words, REFUND_WORDS)
                || words_have_any(
                    &words,
                    &[
                        "credit",
                        "credits",
                        "gutschrift",
                        "retourne",
                        "paiements",
                        "zahlungen",
                        "pagos",
                        "pagamenti",
                        "pagamentos",
                        "pembayaran",
                        "返済",
                        "入金",
                    ],
                ))
        {
            value = -value;
        }
        sum = sum.checked_add(value).unwrap_or(i64::MAX);
        rows += 1;
    }
    (rows, sum)
}

const REFUND_WORDS: &[&str] = &[
    "refund",
    "refunds",
    "refunded",
    "refunding",
    "return",
    "returns",
    "returned",
    "reimburse",
    "reimbursed",
    "reimbursement",
    "reembolso",
    "reembolsado",
    "reembolsar",
    "devuelto",
    "devuelta",
    "devolucion",
    "rembourse",
    "remboursee",
    "remboursement",
    "erstattet",
    "erstattung",
    "ruckerstattet",
    "ruckerstattung",
    "rueckerstattet",
    "rimborso",
    "rimborsato",
    "restituito",
    "devolvido",
    "devolvida",
    "返金",
    "返金済",
    "払戻",
    "払戻し",
    "払い戻し",
    "환불",
    "반품",
    "คืนเงิน",
    "استرداد",
    "возврат",
    "возвращено",
    "terugbetaling",
    "terugbetaald",
    "zwrot",
    "zwrocono",
    "refundacja",
    "kembalikan",
    "pengembalian",
    "hoan tien",
    "tra lai",
    "retourne",
    "retournee",
    "reintegro",
    "reintegrado",
    "zuruckerstattet",
    "zurueckerstattet",
    "返還",
    "退款",
    "退还",
    "退回",
    "반환",
    "คืน",
];

const REFUND_TRIP_WORDS: &[&str] = &[
    "fare", "fares", "ticket", "tickets", "trip", "journey", "flight", "bus", "train", "ferry",
    "route", "leg", "tarifa", "billete", "billet",
];

fn line_has_refund_word(words: &[String]) -> bool {
    let strong_refund = words.iter().any(|word| {
        REFUND_WORDS.iter().any(|entry| {
            *entry != "return"
                && *entry != "returns"
                && (word == entry || (!entry.is_ascii() && word.contains(*entry)))
        })
    }) || words_have_pair(words, "hoan", "tien")
        || words_have_pair(words, "tra", "lai");
    if strong_refund {
        return true;
    }
    words_have_any(words, &["return", "returns"]) && !words_have_any(words, REFUND_TRIP_WORDS)
}

fn unique_values(values: &[i64]) -> Vec<i64> {
    let mut unique = values.to_vec();
    unique.sort_unstable();
    unique.dedup();
    unique
}

fn is_fare_word(word: &str) -> bool {
    matches!(
        word,
        "fare"
            | "fares"
            | "airfare"
            | "airfares"
            | "basefare"
            | "cabfare"
            | "taxifare"
            | "trainfare"
            | "busfare"
            | "ferryfare"
            | "tollfare"
            | "tarifa"
            | "tarif"
            | "tariffe"
            | "ucret"
            | "fahrpreis"
            | "fahrtkosten"
            | "车费"
            | "車費"
            | "票价"
            | "票價"
            | "运费"
            | "運費"
            | "交通费"
            | "運賃"
            | "料金"
            | "交通費"
            | "乗車料金"
            | "요금"
            | "운임"
            | "운수비"
            | "ค่าโดยสาร"
            | "ค่าเดินทาง"
            | "ค่ารถ"
            | "أجرة"
            | "اجرة"
            | "أجور"
            | "تذكرة"
            | "ثمن التذكرة"
            | "oplata"
            | "opłata"
            | "przejazd"
            | "bilet"
            | "ongkos"
            | "tiket"
            | "pasaje"
            | "boleto"
            | "passagem"
            | "billet"
            | "biglietto"
            | "тариф"
            | "билет"
            | "проезд"
            | "ve"
            | "gia ve"
            | "kiraya"
            | "pamasahe"
            | "pasahe"
    )
}

enum FareResolution {
    Sure(i64),
    Ask,
}

fn line_is_fare_line(info: &LineInfo, words: &[String]) -> bool {
    let marked = words.iter().any(|word| is_fare_word(word))
        || info.spans.iter().any(|span| span.kind == LabelKind::Fare);
    marked && !line_is_fare_difference(words)
}

fn line_is_total_target(info: &LineInfo, words: &[String]) -> bool {
    let all_excluded = !info.spans.is_empty()
        && info
            .spans
            .iter()
            .all(|span| span.kind == LabelKind::Excluded);
    if all_excluded {
        return false;
    }
    info.spans.iter().any(|span| {
        span.kind != LabelKind::Excluded
            && matches!(span.kind, LabelKind::Total | LabelKind::AmountDue)
    }) || words.iter().any(|word| {
        is_total_word(word)
            || matches!(
                word.as_str(),
                "gesamtbetrag" | "rechnungsbetrag" | "zahlbetrag"
            )
    })
}

fn line_has_vat_exempt_word(words: &[String]) -> bool {
    let has_vat = words.iter().any(|word| word.contains("vat"));
    let has_exempt = words
        .iter()
        .any(|word| word.contains("exempt") || word.contains("zero"));
    has_vat && has_exempt
}

const TICKET_TRANSPORT_WORDS: &[&str] = &[
    "fare", "fares", "airfare", "bus", "jeepney", "ferry", "rail", "railway", "train", "transit",
    "shuttle", "taxi", "cab", "pamasahe", "pasahe", "boarding",
];

const PARKING_TOLL_WORDS: &[&str] = &["parking", "toll"];

const PARKING_PROOF_WORDS: &[&str] = &[
    "fee", "fees", "rate", "rates", "ticket", "tickets", "plate", "plates", "hours", "hour", "hrs",
    "km", "kms", "vehicle", "car", "van", "motor", "truck", "entry", "exit",
];

const TICKET_CONTEXT_WORDS: &[&str] = &[
    "trip",
    "plate",
    "km",
    "kms",
    "kilometre",
    "kilometres",
    "kilometer",
    "kilometers",
    "ticket",
    "tickets",
    "coach",
    "passenger",
    "passengers",
];

const TICKET_METADATA_EXTRA_WORDS: &[&str] = &[
    "seat",
    "seats",
    "class",
    "classes",
    "trips",
    "plates",
    "coaches",
    "hour",
    "hours",
    "hrs",
    "pax",
    "gate",
    "platform",
    "zone",
    "bay",
    "slot",
    "item",
    "items",
    "qty",
    "quantity",
    "pcs",
    "pieces",
    "no",
    "number",
    "tin",
    "or",
    "ref",
    "reference",
    "receipt",
    "invoice",
    "id",
    "account",
    "date",
    "time",
    "phone",
    "mobile",
    "card",
    "gcash",
    "maya",
];

fn line_is_ticket_metadata(words: &[String]) -> bool {
    words_have_any(words, TICKET_CONTEXT_WORDS)
        || words_have_any(words, TICKET_METADATA_EXTRA_WORDS)
}

fn line_is_bare_count_line(info: &LineInfo, words: &[String]) -> bool {
    if info.amounts.is_empty() {
        return false;
    }
    let all_bare = info
        .amounts
        .iter()
        .all(|token| !token.raw.had_sep && !token.raw.has_currency);
    if !all_bare {
        return false;
    }
    let has_alpha_word = words
        .iter()
        .any(|word| word.chars().any(|ch| ch.is_alphabetic()));
    !has_alpha_word || line_is_ticket_metadata(words)
}

fn has_ticket_context(infos: &[LineInfo]) -> bool {
    infos.iter().any(|info| {
        let words = line_words(info);
        words_have_any(&words, TICKET_TRANSPORT_WORDS)
            || words_have_any(&words, TICKET_CONTEXT_WORDS)
            || (words_have_any(&words, PARKING_TOLL_WORDS)
                && words_have_any(&words, PARKING_PROOF_WORDS))
    })
}

fn fare_total_resolution(
    infos: &[LineInfo],
    parse_code: &str,
    exponent: u8,
    style: SepStyle,
) -> Option<FareResolution> {
    let mut fare_sum = 0i64;
    let mut fare_values = Vec::new();
    let mut component_sum = 0i64;
    let mut component_lines = 0usize;
    let mut change_sum = 0i64;
    let mut payment_targets = Vec::new();
    let mut total_targets = Vec::new();
    for info in infos {
        if info.amounts.is_empty() {
            continue;
        }
        let words = line_words(info);
        if line_is_total_target(info, &words) {
            if let Some(value) = parsed_line_signed_by_sign(info, parse_code, exponent, style) {
                if value != 0 {
                    total_targets.push(value.abs());
                }
            }
            continue;
        }
        if line_is_fare_line(info, &words) {
            if let Some(value) = parsed_line_signed_by_sign(info, parse_code, exponent, style) {
                fare_sum += value;
                fare_values.push(value);
            }
            continue;
        }
        if line_is_bare_count_line(info, &words) {
            continue;
        }
        let Some(mut value) = parsed_line_signed_by_sign(info, parse_code, exponent, style) else {
            continue;
        };
        if value == 0 {
            continue;
        }
        if line_has_change_word(&words) {
            change_sum += value.abs();
            continue;
        }
        let is_payment_target = line_has_payment_word(&words)
            || info.spans.iter().any(|span| {
                span.kind != LabelKind::Excluded
                    && matches!(
                        span.kind,
                        LabelKind::AmountPaid | LabelKind::Received | LabelKind::Payment
                    )
            });
        if is_payment_target {
            payment_targets.push(value.abs());
            continue;
        }
        if value > 0 && line_has_discount_word(&words) {
            value = -value;
        }
        component_sum = component_sum.checked_add(value).unwrap_or(i64::MAX);
        component_lines += 1;
    }
    let ticket_context = has_ticket_context(infos);
    let has_component_line = component_lines > 0;
    if fare_values.is_empty() && !(ticket_context && has_component_line) {
        return None;
    }
    let parts = fare_sum.checked_add(component_sum).unwrap_or(i64::MAX);
    if !total_targets.is_empty() || !payment_targets.is_empty() {
        let all_totals_ok = total_targets.iter().all(|&value| value == parts);
        let all_payments_ok = payment_targets.iter().all(|&value| {
            value == parts
                || (change_sum > 0 && value > parts && value.checked_sub(change_sum) == Some(parts))
        });
        if all_totals_ok && all_payments_ok {
            return Some(FareResolution::Sure(parts));
        }
        if !total_targets.is_empty() {
            let unique_totals = unique_values(&total_targets);
            if unique_totals.len() != 1 {
                return Some(FareResolution::Ask);
            }
            let total = unique_totals[0];
            if !payment_targets.is_empty() {
                let payments_agree = payment_targets.iter().all(|&value| {
                    value == total
                        || (change_sum > 0
                            && value > total
                            && value.checked_sub(change_sum) == Some(total))
                });
                if !payments_agree {
                    return Some(FareResolution::Ask);
                }
            }
            return Some(FareResolution::Sure(total));
        }
        let unique_payments = unique_values(&payment_targets);
        if unique_payments.len() == 1 && fare_values.contains(&unique_payments[0]) {
            return Some(FareResolution::Sure(unique_payments[0]));
        }
        return Some(FareResolution::Ask);
    }
    if change_sum == 0 && !has_component_line {
        return Some(FareResolution::Sure(fare_sum));
    }
    if fare_values.is_empty()
        && ticket_context
        && component_lines == 1
        && change_sum == 0
        && component_sum > 0
    {
        return Some(FareResolution::Sure(component_sum));
    }
    Some(FareResolution::Ask)
}

fn line_has_balance_word(words: &[String]) -> bool {
    words
        .iter()
        .any(|word| word.contains("balance") || word == "balanse")
}

fn line_is_post_total_deduction(words: &[String]) -> bool {
    if line_has_balance_word(words) {
        return false;
    }
    if words_have_any(
        words,
        &["total", "net", "due", "payable", "after", "balance"],
    ) {
        return false;
    }
    line_has_discount_word(words)
        || line_has_vat_exempt_word(words)
        || words_have_any(words, &["less", "minus", "senior", "pwd", "sc"])
}

fn line_is_cash_given(words: &[String]) -> bool {
    words_have_any(words, CASH_WORDS)
}

enum SimpleResolution {
    Sure(i64, &'static str),
    Ask(Option<i64>, &'static str),
}

fn line_is_left_on_card_balance(words: &[String]) -> bool {
    if words
        .windows(2)
        .any(|window| window[0] == "remaining" && matches!(window[1].as_str(), "load" | "loads"))
    {
        return true;
    }
    if !line_has_balance_word(words) {
        return false;
    }
    words_have_any(
        words,
        &[
            "rfid",
            "card",
            "cards",
            "wallet",
            "available",
            "load",
            "gcash",
            "maya",
            "paymaya",
            "ewallet",
        ],
    ) || words.windows(2).any(|window| window[0] == "new")
}

fn line_has_card_activity_word(words: &[String]) -> bool {
    words_have_any(
        words,
        &[
            "toll",
            "tolls",
            "load",
            "loads",
            "reload",
            "reloads",
            "topup",
            "cashin",
            "fare",
            "fares",
            "gift",
            "giftcard",
            "giftcards",
        ],
    ) || words_have_pair(words, "top", "up")
        || words_have_pair(words, "cash", "in")
}

const LOCAL_PAYMENT_NAMES: &[&str] = &[
    "gcash",
    "maya",
    "paymaya",
    "grabpay",
    "paypal",
    "ewallet",
    "cash",
    "card",
    "cards",
    "visa",
    "mastercard",
    "debit",
    "credit",
];

fn line_has_fee_or_tax_word(words: &[String]) -> bool {
    words_have_any(
        words,
        &[
            "fee",
            "fees",
            "tax",
            "taxes",
            "vat",
            "surcharge",
            "surcharges",
            "service",
            "charge",
            "charges",
        ],
    )
}

fn card_balance_resolution(
    kind: DocumentKind,
    infos: &[LineInfo],
    parse_code: &str,
    exponent: u8,
    style: SepStyle,
) -> Option<SimpleResolution> {
    if !matches!(
        kind,
        DocumentKind::Receipt | DocumentKind::PaymentScreenshot
    ) {
        return None;
    }
    let has_left_balance = infos
        .iter()
        .any(|info| !info.amounts.is_empty() && line_is_left_on_card_balance(&line_words(info)));
    if !has_left_balance {
        return None;
    }
    let mut activity_values = Vec::new();
    let mut settlement_values = Vec::new();
    let mut extra_sum = 0i64;
    for info in infos {
        if info.amounts.is_empty() {
            continue;
        }
        let words = line_words(info);
        if line_has_balance_word(&words)
            || line_is_left_on_card_balance(&words)
            || line_has_change_word(&words)
        {
            continue;
        }
        let Some(value) = parsed_line_value(info, parse_code, exponent, style) else {
            continue;
        };
        if value <= 0 {
            continue;
        }
        let activity = line_has_card_activity_word(&words);
        let settlement = line_has_payment_word(&words)
            || words_have_any(&words, LOCAL_PAYMENT_NAMES)
            || words_have_any(
                &words,
                &["total", "grand", "paid", "payment", "received", "amount"],
            )
            || info.spans.iter().any(|span| {
                span.kind != LabelKind::Excluded
                    && matches!(
                        span.kind,
                        LabelKind::Total
                            | LabelKind::TotalCharged
                            | LabelKind::AmountDue
                            | LabelKind::AmountPaid
                            | LabelKind::Received
                            | LabelKind::NetPay
                    )
            });
        if activity {
            activity_values.push(value);
        } else if settlement {
            settlement_values.push(value);
        } else if line_has_fee_or_tax_word(&words) {
            extra_sum += value;
        }
    }
    let activity_unique = unique_values(&activity_values);
    let settlement_unique = unique_values(&settlement_values);
    let expected = activity_values.iter().sum::<i64>() + extra_sum;
    if !settlement_unique.is_empty() {
        if settlement_unique.len() == 1
            && (activity_unique.is_empty() || settlement_unique[0] == expected)
        {
            return Some(SimpleResolution::Sure(
                settlement_unique[0],
                "card_balance_paid",
            ));
        }
        return Some(SimpleResolution::Ask(None, "card_balance_unproven"));
    }
    if activity_unique.len() == 1 {
        return Some(SimpleResolution::Sure(
            activity_unique[0],
            "card_balance_paid",
        ));
    }
    Some(SimpleResolution::Ask(None, "card_balance_unproven"))
}

fn line_is_patient_share(words: &[String]) -> bool {
    words.windows(2).any(|window| {
        matches!(
            (window[0].as_str(), window[1].as_str()),
            ("patient", "pays")
                | ("patient", "pay")
                | ("patient", "share")
                | ("member", "pays")
                | ("member", "pay")
                | ("member", "share")
                | ("your", "share")
                | ("customer", "pays")
                | ("customer", "pay")
                | ("customer", "share")
                | ("co", "pay")
        )
    }) || words.iter().any(|word| {
        matches!(
            word.as_str(),
            "copay" | "copays" | "copayment" | "copayments"
        )
    })
}

fn line_is_coverage_share(words: &[String]) -> bool {
    if line_is_patient_share(words) {
        return false;
    }
    words_have_any(
        words,
        &[
            "coverage",
            "coverages",
            "covered",
            "hmo",
            "philhealth",
            "medicare",
            "insurance",
            "insurer",
            "company",
            "employer",
            "share",
            "scholarship",
            "scholarships",
            "grant",
            "grants",
            "subsidy",
            "subsidies",
            "aid",
            "assistance",
        ],
    )
}

fn patient_share_resolution(
    kind: DocumentKind,
    infos: &[LineInfo],
    parse_code: &str,
    exponent: u8,
    style: SepStyle,
) -> Option<SimpleResolution> {
    if !matches!(
        kind,
        DocumentKind::Bill | DocumentKind::Invoice | DocumentKind::Receipt
    ) {
        return None;
    }
    let mut share_lines: Vec<(usize, i64)> = Vec::new();
    for (line_index, info) in infos.iter().enumerate() {
        if info.amounts.is_empty() {
            continue;
        }
        let words = line_words(info);
        if !line_is_patient_share(&words) {
            continue;
        }
        if let Some(value) = parsed_line_value(info, parse_code, exponent, style) {
            if value > 0 {
                share_lines.push((line_index, value));
            }
        }
    }
    let &(share_index, share_value) = share_lines.last()?;
    let base = infos.iter().enumerate().find_map(|(line_index, info)| {
        if line_index == share_index || info.amounts.is_empty() {
            return None;
        }
        let words = line_words(info);
        if line_is_patient_share(&words) {
            return None;
        }
        let total_like = info.spans.iter().any(|span| {
            span.kind != LabelKind::Excluded
                && matches!(
                    span.kind,
                    LabelKind::Total | LabelKind::TotalCharged | LabelKind::AmountDue
                )
        }) || words.iter().any(|word| is_total_word(word));
        if !total_like {
            return None;
        }
        parsed_line_value(info, parse_code, exponent, style)
            .filter(|value| *value > 0)
            .map(|value| (line_index, value))
    });
    let Some((base_index, base_value)) = base else {
        return Some(SimpleResolution::Ask(None, "patient_share_unproven"));
    };
    let mut coverage_sum = 0i64;
    let mut coverages = 0usize;
    for (line_index, info) in infos.iter().enumerate() {
        if line_index == base_index || line_index == share_index || info.amounts.is_empty() {
            continue;
        }
        let words = line_words(info);
        if line_is_patient_share(&words) || words.iter().any(|word| is_total_word(word)) {
            continue;
        }
        if !line_is_coverage_share(&words) {
            continue;
        }
        if let Some(value) = parsed_line_value(info, parse_code, exponent, style) {
            if value > 0 {
                coverage_sum += value;
                coverages += 1;
            }
        }
    }
    if coverages == 0 {
        return Some(SimpleResolution::Ask(None, "patient_share_unproven"));
    }
    if base_value > share_value && base_value - coverage_sum == share_value {
        Some(SimpleResolution::Sure(share_value, "patient_share"))
    } else {
        Some(SimpleResolution::Ask(None, "patient_share_unproven"))
    }
}

fn line_is_points_or_voucher_used(words: &[String]) -> bool {
    let points = words_have_any(words, &["point", "points"])
        && words_have_any(
            words,
            &["used", "redeemed", "redeem", "applied", "deducted"],
        );
    let voucher = words_have_any(words, &["voucher", "vouchers", "coupon", "coupons"]);
    let gift_certificate = words.windows(2).any(|window| {
        window[0] == "gift" && matches!(window[1].as_str(), "certificate" | "certificates")
    }) || words_have_any(words, &["giftcertificate", "giftcert"]);
    points || voucher || gift_certificate
}

fn points_voucher_resolution(
    kind: DocumentKind,
    infos: &[LineInfo],
    parse_code: &str,
    exponent: u8,
    style: SepStyle,
) -> Option<SimpleResolution> {
    if matches!(
        kind,
        DocumentKind::Payslip
            | DocumentKind::Refund
            | DocumentKind::Quotation
            | DocumentKind::Other
    ) {
        return None;
    }
    let base = infos.iter().enumerate().find_map(|(line_index, info)| {
        if info.amounts.is_empty() {
            return None;
        }
        let words = line_words(info);
        if line_is_points_or_voucher_used(&words) {
            return None;
        }
        let total_like = info.spans.iter().any(|span| {
            span.kind != LabelKind::Excluded
                && matches!(
                    span.kind,
                    LabelKind::Total | LabelKind::TotalCharged | LabelKind::AmountDue
                )
        }) || words.iter().any(|word| is_total_word(word));
        if !total_like {
            return None;
        }
        parsed_line_value(info, parse_code, exponent, style)
            .filter(|value| *value > 0)
            .map(|value| (line_index, value))
    })?;
    let (base_index, base_value) = base;
    let mut used_sum = 0i64;
    let mut used_count = 0usize;
    let mut lower_values = Vec::new();
    for (line_index, info) in infos.iter().enumerate() {
        if line_index <= base_index || info.amounts.is_empty() {
            continue;
        }
        let words = line_words(info);
        if line_has_change_word(&words) || line_has_installment_word(&words) {
            continue;
        }
        if line_is_points_or_voucher_used(&words) {
            if let Some(value) = parsed_line_value(info, parse_code, exponent, style) {
                if value > 0 {
                    used_sum += value;
                    used_count += 1;
                }
            }
            continue;
        }
        if line_has_balance_word(&words) || line_has_deposit_word(&words) {
            continue;
        }
        let is_settlement = line_has_payment_word(&words)
            || words_have_any(&words, LOCAL_PAYMENT_NAMES)
            || words_have_any(&words, &["paid", "payment", "total"])
            || info.spans.iter().any(|span| {
                span.kind != LabelKind::Excluded
                    && matches!(
                        span.kind,
                        LabelKind::AmountPaid
                            | LabelKind::Received
                            | LabelKind::Payment
                            | LabelKind::AmountDue
                    )
            });
        if !is_settlement {
            continue;
        }
        if let Some(value) = parsed_line_value(info, parse_code, exponent, style) {
            if value > 0 && value < base_value {
                lower_values.push(value);
            }
        }
    }
    if used_count == 0 {
        return None;
    }
    let lower_unique = unique_values(&lower_values);
    if lower_unique.len() == 1 && used_sum > 0 && base_value - used_sum == lower_unique[0] {
        Some(SimpleResolution::Sure(
            lower_unique[0],
            "points_voucher_paid",
        ))
    } else {
        Some(SimpleResolution::Ask(None, "points_voucher_unproven"))
    }
}

fn post_total_discount_resolution(
    infos: &[LineInfo],
    parse_code: &str,
    exponent: u8,
    style: SepStyle,
    cash_delta: Option<i64>,
) -> Option<SimpleResolution> {
    if infos
        .iter()
        .any(|info| line_has_balance_word(&line_words(info)))
    {
        return None;
    }
    let mut base: Option<(usize, i64)> = None;
    for (line_index, info) in infos.iter().enumerate() {
        if info.amounts.is_empty() {
            continue;
        }
        let words = line_words(info);
        if words.is_empty() {
            continue;
        }
        let total_like = info.spans.iter().any(|span| {
            span.kind != LabelKind::Excluded
                && matches!(
                    span.kind,
                    LabelKind::Total | LabelKind::AmountDue | LabelKind::TotalCharged
                )
        });
        let has_excluded_span = info
            .spans
            .iter()
            .any(|span| span.kind == LabelKind::Excluded);
        if !total_like || has_excluded_span {
            continue;
        }
        let Some(base_value) = parsed_line_value(info, parse_code, exponent, style) else {
            continue;
        };
        if base_value <= 0 {
            continue;
        }
        let has_later_deduction =
            infos
                .iter()
                .enumerate()
                .skip(line_index + 1)
                .any(|(_, later)| {
                    !later.amounts.is_empty()
                        && line_is_post_total_deduction(&line_words(later))
                        && parsed_line_value(later, parse_code, exponent, style).is_some()
                });
        if has_later_deduction {
            base = Some((line_index, base_value));
            break;
        }
    }
    let (base_index, base_value) = base?;
    let mut deduction_sum = 0i64;
    for info in infos.iter().skip(base_index + 1) {
        if info.amounts.is_empty() {
            continue;
        }
        let words = line_words(info);
        if line_is_post_total_deduction(&words) {
            if let Some(value) = parsed_line_value(info, parse_code, exponent, style) {
                if value > 0 {
                    deduction_sum += value;
                }
            }
        }
    }
    if deduction_sum <= 0 {
        return None;
    }
    let mut lower_values = Vec::new();
    for info in infos.iter().skip(base_index + 1) {
        if info.amounts.is_empty() {
            continue;
        }
        let words = line_words(info);
        if line_is_post_total_deduction(&words)
            || line_has_change_word(&words)
            || line_is_cash_given(&words)
            || line_has_deposit_word(&words)
            || line_has_installment_word(&words)
        {
            continue;
        }
        if info
            .amounts
            .iter()
            .all(|token| !token.raw.had_sep && !token.raw.has_currency)
        {
            continue;
        }
        if let Some(value) = parsed_line_value(info, parse_code, exponent, style) {
            if value > 0 && value < base_value {
                lower_values.push(value);
            }
        }
    }
    let expected = base_value - deduction_sum;
    let unique_lower = unique_values(&lower_values);
    if unique_lower.len() > 1 {
        return Some(SimpleResolution::Ask(Some(base_value), "discount_unproven"));
    }
    if let Some(&answer) = unique_lower.first() {
        if answer == expected {
            if let Some(delta) = cash_delta {
                if delta != answer {
                    return Some(SimpleResolution::Ask(Some(base_value), "discount_unproven"));
                }
            }
            return Some(SimpleResolution::Sure(answer, "discount_after_total"));
        }
        return Some(SimpleResolution::Ask(Some(base_value), "discount_unproven"));
    }
    if let Some(delta) = cash_delta {
        if delta == expected && expected > 0 {
            return Some(SimpleResolution::Sure(expected, "discount_after_total"));
        }
    }
    Some(SimpleResolution::Ask(Some(base_value), "discount_unproven"))
}

fn line_has_bill_reduction_word(words: &[String]) -> bool {
    line_has_payment_word(words)
        || line_has_deduction_word(words)
        || words_have_any(
            words,
            &[
                "coverage",
                "coverages",
                "covered",
                "hmo",
                "philhealth",
                "medicare",
                "insurance",
                "insurer",
                "scholarship",
                "scholarships",
                "grant",
                "grants",
                "subsidy",
                "subsidies",
                "aid",
                "assistance",
            ],
        )
}

fn line_is_scheduled_part_payment(words: &[String]) -> bool {
    let has_pay_word = line_has_payment_word(words)
        || words_have_any(words, &["part", "partial", "installment", "instalment"]);
    let has_deadline_word = words_have_any(
        words,
        &["by", "before", "until", "till", "through", "thru", "on"],
    );
    has_pay_word && has_deadline_word
}

fn bill_balance_resolution(
    kind: DocumentKind,
    infos: &[LineInfo],
    parse_code: &str,
    exponent: u8,
    style: SepStyle,
) -> Option<SimpleResolution> {
    if !matches!(kind, DocumentKind::Bill | DocumentKind::Invoice) {
        return None;
    }
    if infos
        .iter()
        .any(|info| line_is_scheduled_part_payment(&line_words(info)))
    {
        return None;
    }
    let mut base: Option<(usize, i64)> = None;
    for (line_index, info) in infos.iter().enumerate() {
        if info.amounts.is_empty() {
            continue;
        }
        let words = line_words(info);
        if line_has_balance_word(&words) {
            continue;
        }
        let total_like = info.spans.iter().any(|span| {
            span.kind != LabelKind::Excluded
                && matches!(
                    span.kind,
                    LabelKind::Total | LabelKind::TotalCharged | LabelKind::AmountDue
                )
        }) || words.iter().any(|word| is_total_word(word));
        if !total_like {
            continue;
        }
        if let Some(value) = parsed_line_value(info, parse_code, exponent, style) {
            if value > 0 {
                base = Some((line_index, value));
                break;
            }
        }
    }
    let (base_index, base_value) = base?;
    let mut balances: Vec<(usize, i64, LabelKind)> = Vec::new();
    for (line_index, info) in infos.iter().enumerate() {
        if line_index <= base_index || info.amounts.is_empty() {
            continue;
        }
        let words = line_words(info);
        if !line_has_balance_word(&words) {
            continue;
        }
        if line_has_non_balance_card_word(&words)
            || words_have_any(&words, &["previous", "prior", "minimum", "credit"])
        {
            continue;
        }
        let Some(value) = parsed_line_value(info, parse_code, exponent, style) else {
            continue;
        };
        if value <= 0 {
            continue;
        }
        let kind = if words.iter().any(|word| word == "due") {
            LabelKind::AmountDue
        } else {
            LabelKind::Balance
        };
        balances.push((line_index, value, kind));
    }
    let first_balance = balances.first().copied()?;
    let balance_value = first_balance.1;
    if balances.iter().any(|(_, value, _)| *value != balance_value) {
        return Some(SimpleResolution::Ask(None, "balance_unproven"));
    }
    let balance_index = first_balance.0;
    let mut reduction_sum = 0i64;
    let mut reductions = 0usize;
    for (line_index, info) in infos.iter().enumerate() {
        if line_index == base_index || line_index == balance_index || info.amounts.is_empty() {
            continue;
        }
        let words = line_words(info);
        if !line_has_bill_reduction_word(&words) || words.iter().any(|w| is_total_word(w)) {
            continue;
        }
        if let Some(value) = parsed_line_value(info, parse_code, exponent, style) {
            if value > 0 {
                reduction_sum += value;
                reductions += 1;
            }
        }
    }
    if reductions == 0 {
        return None;
    }
    let expected = base_value - reduction_sum;
    if balance_value == expected && base_value > balance_value {
        let reason = match first_balance.2 {
            LabelKind::AmountDue => "amount_due",
            _ => "balance_label",
        };
        Some(SimpleResolution::Sure(balance_value, reason))
    } else {
        Some(SimpleResolution::Ask(None, "balance_unproven"))
    }
}

fn is_subtotal_line(words: &[String]) -> bool {
    words.iter().any(|word| {
        word.contains("subtotal")
            || matches!(
                word.as_str(),
                "zwischensumme" | "soustotal" | "subtotaal" | "小計" | "小计"
            )
    }) || words.windows(2).any(|window| {
        matches!(
            (window[0].as_str(), window[1].as_str()),
            ("sub", "total") | ("sous", "total")
        )
    })
}

fn subtotal_components_match_total(
    infos: &[LineInfo],
    chosen_line_index: usize,
    total_value: i64,
    parse_code: &str,
    exponent: u8,
    style: SepStyle,
) -> bool {
    let mut subtotal: Option<(usize, i64)> = None;
    for (line_index, info) in infos.iter().enumerate() {
        if line_index >= chosen_line_index {
            break;
        }
        if info.amounts.is_empty() {
            continue;
        }
        let words = line_words(info);
        if is_subtotal_line(&words) {
            if let Some(value) = parsed_line_value(info, parse_code, exponent, style) {
                subtotal = Some((line_index, value));
            }
        }
    }
    let Some((subtotal_index, subtotal_value)) = subtotal else {
        return false;
    };
    let mut sum = subtotal_value;
    for info in infos
        .iter()
        .take(chosen_line_index)
        .skip(subtotal_index + 1)
    {
        if info.amounts.is_empty() {
            continue;
        }
        let words = line_words(info);
        if line_has_payment_word(&words) || line_has_change_word(&words) {
            continue;
        }
        if info
            .spans
            .iter()
            .any(|span| matches!(span.kind, LabelKind::Total | LabelKind::AmountDue))
            || words.iter().any(|word| is_total_word(word))
        {
            continue;
        }
        if let Some(value) = parsed_line_value(info, parse_code, exponent, style) {
            if line_has_discount_word(&words) {
                sum -= value;
            } else {
                sum += value;
            }
        }
    }
    sum == total_value
}

/// Whether a lone "Balance" figure sits beside money that was actually moved,
/// as on a transfer or cash machine slip. Then the balance is what is left.
fn balance_beside_other_money(
    infos: &[LineInfo],
    labeled: &[LabeledCandidate],
    best: &[&LabeledCandidate],
    code: &str,
    exponent: u8,
    style: SepStyle,
) -> bool {
    let value = |raw: &RawAmount| {
        parse_with_style(&raw.numeric, code, exponent, style)
            .ok()
            .map(|amount| amount.minor_units)
    };
    let Some(balance) = best.iter().find_map(|candidate| value(&candidate.raw)) else {
        return false;
    };
    let labeled_amount = labeled.iter().any(|candidate| {
        candidate.kind == LabelKind::Amount
            && value(&candidate.raw).is_some_and(|other| other != balance)
    });
    labeled_amount
        || infos.iter().any(|info| {
            words_have_any(
                &line_words(info),
                &["withdrawal", "withdraw", "withdrawn", "transfer", "sent"],
            ) && info.amounts.iter().any(|token| {
                // A bare "7" or "24" in a footer is not money that was moved.
                let raw = &token.raw;
                (raw.has_currency
                    || raw.had_sep
                    || raw.numeric.chars().filter(char::is_ascii_digit).count() >= 3)
                    && value(raw).is_some_and(|other| other != balance)
            })
        })
}

fn read_total_inner(text: &str, kind: DocumentKind, context: &ReadContext<'_>) -> AmountReading {
    let raw_text = cap_text(text, MAX_TEXT_BYTES);
    let repaired = join_split_label_lines(raw_text);
    let text = repaired.as_ref();
    let words = whole_text_words(text);
    let currency_choice = if let Some(code) = context.currency.and_then(normalize_currency_code) {
        CurrencyChoice {
            currency: Some(code),
            is_guess: false,
            needs_check: false,
            reason: "context_currency",
        }
    } else {
        resolve_currency_repaired(text, context.choices)
    };
    let currency = currency_choice.currency.clone();
    let currency_is_guess = currency_choice.is_guess;
    let currency_needs_check = currency_choice.needs_check;
    if kind == DocumentKind::Other {
        if has_any_phrase(&words, &[&["store", "credit", "issued"]]) {
            let infos = build_line_infos_for(text, Some(kind));
            let (labeled, unlabeled) = collect_candidates(&infos);
            let mut store_credit_amount = None;
            for candidate in &labeled {
                if let Ok(parsed) =
                    parse_with_style(&candidate.raw.numeric, "USD", 2, SepStyle::Unknown)
                {
                    store_credit_amount = Some(parsed.minor_units);
                    break;
                }
            }
            if store_credit_amount.is_none() {
                for raw in &unlabeled {
                    if let Ok(parsed) = parse_with_style(&raw.numeric, "USD", 2, SepStyle::Unknown)
                    {
                        store_credit_amount = Some(parsed.minor_units);
                        break;
                    }
                }
            }
            if let Some(amount) = store_credit_amount {
                return AmountReading {
                    total_minor: Some(amount),
                    currency: None,
                    money_direction: Some(MoneyDirection::NotPayment),
                    amount_needs_check: false,
                    currency_is_guess: false,
                    reason: "amount_label",
                };
            }
        }
        return AmountReading {
            total_minor: None,
            currency: None,
            money_direction: Some(MoneyDirection::NotPayment),
            amount_needs_check: false,
            currency_is_guess: false,
            reason: "no_amount",
        };
    }
    if kind == DocumentKind::Refund
        || has_any_phrase(&words, CREDIT_NOTE_PHRASES)
        || has_refund_heading(text)
    {
        return AmountReading {
            total_minor: None,
            currency,
            money_direction: Some(MoneyDirection::In),
            amount_needs_check: true,
            currency_is_guess,
            reason: "credit_note",
        };
    }
    let stray_quotation_with_total =
        has_any_phrase(&words, QUOTATION_WORDS) && has_money_label(text);
    if kind == DocumentKind::Quotation
        || has_quotation_heading(text)
        || has_any_phrase(&words, QUOTATION_PHRASES)
    {
        return AmountReading {
            total_minor: None,
            currency,
            money_direction: Some(MoneyDirection::NotPayment),
            amount_needs_check: false,
            currency_is_guess,
            reason: "not_payment",
        };
    }
    if has_any_phrase(&words, PENDING_PHRASES) {
        return AmountReading {
            total_minor: None,
            currency,
            money_direction: Some(MoneyDirection::NotPayment),
            amount_needs_check: true,
            currency_is_guess,
            reason: "not_payment_pending",
        };
    }
    let has_instalments = has_any_phrase(
        &words,
        &[
            &["instalment"],
            &["instalments"],
            &["installment"],
            &["installments"],
        ],
    );
    let has_contract_price = has_any_phrase(&words, &[&["contract", "price"], &["total", "price"]]);
    if has_instalments && has_contract_price {
        return AmountReading {
            total_minor: None,
            currency,
            money_direction: Some(direction_for(kind, &words, None)),
            amount_needs_check: true,
            currency_is_guess,
            reason: "instalment_contract",
        };
    }
    let currency_unknown = currency.is_none();
    if currency_unknown && has_unresolved_symbol_guard(text, &words) {
        let has_amount = text.lines().take(MAX_LINES).any(|line| {
            tokenize_line(line)
                .iter()
                .any(|token| extract_amount_token(token).is_some())
        });
        return AmountReading {
            total_minor: None,
            currency: None,
            money_direction: Some(direction_for(kind, &words, None)),
            amount_needs_check: true,
            currency_is_guess: false,
            reason: if has_amount {
                "currency_unknown"
            } else {
                "no_amount"
            },
        };
    }

    let infos = build_line_infos_for(text, Some(kind));
    let (mut labeled, unlabeled) = collect_candidates(&infos);
    if kind != DocumentKind::Payslip {
        labeled.retain(|candidate| candidate.kind != LabelKind::NetPay);
    }
    let direction = direction_for(kind, &words, None);
    if labeled.is_empty() && unlabeled.is_empty() {
        return AmountReading {
            total_minor: None,
            currency,
            money_direction: Some(direction),
            amount_needs_check: true,
            currency_is_guess,
            reason: "no_amount",
        };
    }
    let (exponent, parse_code) = if let Some(code) = currency.as_deref() {
        let Some(exponent) = decimal_places(code) else {
            return AmountReading {
                total_minor: None,
                currency: None,
                money_direction: Some(direction),
                amount_needs_check: true,
                currency_is_guess: false,
                reason: "currency_unknown",
            };
        };
        (exponent, code)
    } else {
        (2, "USD")
    };
    let mut style = detect_style(&infos, exponent);
    if style == SepStyle::Unknown && has_japanese_or_korean_script(text) {
        style = SepStyle::ScriptGrouping;
    }
    let cash_delta = cash_change_delta(&infos, parse_code, exponent, style);

    // Choice order: (1) ticket/fare breakdown, (2) post-total discounts,
    // (3) money left on a card, patient shares, points or vouchers used,
    // (4) bill total less payments/coverages, (5) strong labeled candidate
    // (statement minimum proof inside), (6) unlabeled settlement fallback.
    let simple_reading = |outcome: Option<i64>,
                          direction: MoneyDirection,
                          force_check: bool,
                          reason: &'static str| {
        AmountReading {
            total_minor: outcome,
            currency: if currency_unknown {
                None
            } else {
                currency.clone()
            },
            money_direction: Some(direction),
            amount_needs_check: force_check || (!currency_unknown && currency_needs_check),
            currency_is_guess: if currency_unknown {
                false
            } else {
                currency_is_guess
            },
            reason,
        }
    };
    if let Some(fare) = fare_total_resolution(&infos, parse_code, exponent, style) {
        let fare_direction = direction_for(kind, &words, Some(LabelKind::Fare));
        return match fare {
            FareResolution::Sure(amount) => {
                simple_reading(Some(amount), fare_direction, false, "fare_breakdown")
            }
            FareResolution::Ask => simple_reading(None, fare_direction, true, "fare_unreconciled"),
        };
    }
    let finish_simple = |resolution: SimpleResolution| match resolution {
        SimpleResolution::Sure(amount, reason) => {
            simple_reading(Some(amount), direction, false, reason)
        }
        SimpleResolution::Ask(amount, reason) => simple_reading(amount, direction, true, reason),
    };
    if let Some(resolution) =
        post_total_discount_resolution(&infos, parse_code, exponent, style, cash_delta)
    {
        return finish_simple(resolution);
    }
    if let Some(resolution) = card_balance_resolution(kind, &infos, parse_code, exponent, style) {
        return finish_simple(resolution);
    }
    if let Some(resolution) = patient_share_resolution(kind, &infos, parse_code, exponent, style) {
        return finish_simple(resolution);
    }
    if let Some(resolution) = points_voucher_resolution(kind, &infos, parse_code, exponent, style) {
        return finish_simple(resolution);
    }
    if let Some(resolution) = bill_balance_resolution(kind, &infos, parse_code, exponent, style) {
        return finish_simple(resolution);
    }

    // Strong labeled candidate: highest priority label wins; statement balances
    // still need their minimum payment and rows checked before becoming sure.
    if !labeled.is_empty() {
        let max_priority = labeled
            .iter()
            .map(|candidate| candidate.kind.priority_for(kind))
            .max()
            .unwrap_or(0);
        let mut best: Vec<&LabeledCandidate> = labeled
            .iter()
            .filter(|candidate| candidate.kind.priority_for(kind) == max_priority)
            .collect();
        if best
            .iter()
            .any(|candidate| candidate.kind != LabelKind::Fare)
        {
            best.retain(|candidate| candidate.kind != LabelKind::Fare);
        }
        let negative = best.iter().any(|candidate| candidate.raw.negative);
        let parenthesized_negative = best.iter().all(|candidate| {
            candidate.raw.negative
                && infos
                    .get(candidate.line_index)
                    .and_then(|info| info.tokens.get(candidate.token_index))
                    .map(|token| {
                        let trimmed = token.trim();
                        trimmed.starts_with('(') && trimmed.ends_with(')')
                    })
                    .unwrap_or(false)
        });
        let received_words = has_any_phrase(
            &words,
            &[&["received"], &["resibo"], &["natanggap"], &["recu"]],
        );
        let parenthesized_received = parenthesized_negative && received_words;
        if negative && !parenthesized_received {
            return AmountReading {
                total_minor: None,
                currency,
                money_direction: Some(MoneyDirection::In),
                amount_needs_check: true,
                currency_is_guess,
                reason: "negative_amount",
            };
        }
        if max_priority == LabelKind::Balance.priority()
            && balance_beside_other_money(&infos, &labeled, &best, parse_code, exponent, style)
        {
            return AmountReading {
                total_minor: None,
                currency,
                money_direction: Some(direction),
                amount_needs_check: true,
                currency_is_guess,
                reason: "ambiguous_candidates",
            };
        }
        let mut parsed: Vec<(ParsedAmount, LabelKind)> = Vec::new();
        let mut had_error = false;
        let mut error_kind: Option<AmountError> = None;
        for candidate in &best {
            match parse_with_style(&candidate.raw.numeric, parse_code, exponent, style) {
                Ok(mut amount) => {
                    if let Some(reconstructed) =
                        reconstruct_missing_decimal(&candidate.raw, amount.minor_units, cash_delta)
                    {
                        amount.minor_units = reconstructed;
                        amount.needs_check = true;
                    }
                    if !candidate.raw.had_sep
                        && !matches!(style, SepStyle::Unknown | SepStyle::ScriptGrouping)
                    {
                        let corroborated = infos.iter().enumerate().any(|(line_index, info)| {
                            info.amounts.iter().any(|token| {
                                token.raw.had_sep
                                    && !(line_index == candidate.line_index
                                        && token.token_index == candidate.token_index)
                                    && parse_with_style(
                                        &token.raw.numeric,
                                        parse_code,
                                        exponent,
                                        style,
                                    )
                                    .map(|other| other.minor_units == amount.minor_units)
                                    .unwrap_or(false)
                            })
                        });
                        if !corroborated {
                            amount.needs_check = true;
                        }
                    }
                    parsed.push((amount, candidate.kind));
                }
                Err(err) => {
                    had_error = true;
                    error_kind = Some(err);
                }
            }
        }
        if had_error && parsed.is_empty() {
            let reason = match error_kind {
                Some(AmountError::AmbiguousSeparator) => "ambiguous_separator",
                _ => "invalid_amount",
            };
            return AmountReading {
                total_minor: None,
                currency,
                money_direction: Some(direction),
                amount_needs_check: true,
                currency_is_guess,
                reason,
            };
        }
        if had_error {
            return AmountReading {
                total_minor: None,
                currency,
                money_direction: Some(direction),
                amount_needs_check: true,
                currency_is_guess,
                reason: "ambiguous_candidates",
            };
        }
        if parsed.is_empty() {
            return AmountReading {
                total_minor: None,
                currency,
                money_direction: Some(direction),
                amount_needs_check: true,
                currency_is_guess,
                reason: "invalid_amount",
            };
        }
        let first_value = parsed[0].0.minor_units;
        let values_differ = parsed
            .iter()
            .any(|(amount, _)| amount.minor_units != first_value);
        let mut resolved_grand = None;
        if values_differ {
            if max_priority == LabelKind::Total.priority()
                && best
                    .iter()
                    .all(|candidate| candidate.kind == LabelKind::Total)
            {
                let strong_indices: Vec<usize> = best
                    .iter()
                    .enumerate()
                    .filter(|(_, candidate)| {
                        infos
                            .get(candidate.line_index)
                            .map(|info| line_words(info).iter().any(|word| word.contains("ทงสน")))
                            .unwrap_or(false)
                    })
                    .map(|(index, _)| index)
                    .collect();
                if !strong_indices.is_empty() {
                    let strong_value = parsed[strong_indices[0]].0.minor_units;
                    if strong_indices
                        .iter()
                        .all(|&index| parsed[index].0.minor_units == strong_value)
                    {
                        resolved_grand = Some(strong_indices[0]);
                    }
                }
                if resolved_grand.is_none() {
                    resolved_grand = corroborated_grand_total_index(
                        &infos, &best, &parsed, parse_code, exponent, style,
                    );
                }
            }
            if resolved_grand.is_none() {
                return AmountReading {
                    total_minor: None,
                    currency,
                    money_direction: Some(direction),
                    amount_needs_check: true,
                    currency_is_guess,
                    reason: "ambiguous_candidates",
                };
            }
        }
        let selected = resolved_grand.unwrap_or(0);
        if resolved_grand.is_some() {
            let chosen_candidate = best[selected];
            best = vec![chosen_candidate];
        }
        let mut parsed_amount = parsed[selected].0;
        let mut chosen_kind = parsed[selected].1;
        let mut zero_balance_positive_doubt = false;
        let mut replaced_zero_with_positive = false;
        if parsed_amount.minor_units == 0
            && matches!(
                kind,
                DocumentKind::Receipt | DocumentKind::Bill | DocumentKind::Invoice
            )
        {
            let mut positive: Vec<(&LabeledCandidate, ParsedAmount)> = labeled
                .iter()
                .filter(|candidate| {
                    matches!(
                        candidate.kind,
                        LabelKind::TotalCharged
                            | LabelKind::Total
                            | LabelKind::AmountPaid
                            | LabelKind::Received
                            | LabelKind::Payment
                            | LabelKind::Amount
                    )
                })
                .filter_map(|candidate| {
                    parse_with_style(&candidate.raw.numeric, parse_code, exponent, style)
                        .ok()
                        .filter(|amount| amount.minor_units > 0)
                        .map(|amount| (candidate, amount))
                })
                .collect();
            if !positive.is_empty() {
                let mut distinct_values: Vec<i64> = positive
                    .iter()
                    .map(|(_, amount)| amount.minor_units)
                    .collect();
                distinct_values.sort_unstable();
                distinct_values.dedup();
                let top_priority = positive
                    .iter()
                    .map(|(candidate, _)| candidate.kind.priority_for(kind))
                    .max()
                    .unwrap_or(0);
                positive.retain(|(candidate, _)| candidate.kind.priority_for(kind) == top_priority);
                positive.sort_by_key(|(candidate, _)| {
                    (
                        candidate.needs_check,
                        candidate.line_index,
                        candidate.token_index,
                    )
                });
                let (candidate, amount) = positive[0];
                best = vec![candidate];
                parsed_amount = amount;
                chosen_kind = candidate.kind;
                replaced_zero_with_positive = true;
                zero_balance_positive_doubt = distinct_values.len() > 1
                    || candidate.needs_check
                    || amount.needs_check
                    || matches!(chosen_kind, LabelKind::Payment | LabelKind::Amount);
            }
        }
        let mut amount_due_with_fee = false;
        if chosen_kind == LabelKind::AmountDue {
            if let Some(fee) = service_fee_amount(&infos, parse_code, exponent, style) {
                for candidate in &labeled {
                    if candidate.kind == LabelKind::Total
                        && candidate.kind.priority_for(kind) < max_priority
                    {
                        if let Ok(total_amount) =
                            parse_with_style(&candidate.raw.numeric, parse_code, exponent, style)
                        {
                            if total_amount.minor_units != parsed_amount.minor_units
                                && parsed_amount
                                    .minor_units
                                    .checked_add(fee)
                                    .map(|sum| sum == total_amount.minor_units)
                                    .unwrap_or(false)
                            {
                                parsed_amount = total_amount;
                                chosen_kind = candidate.kind;
                                break;
                            }
                        }
                    }
                }
                if chosen_kind == LabelKind::AmountDue
                    && !service_charge_above_total_due_matches_base(
                        &infos,
                        best.first()
                            .map(|candidate| candidate.line_index)
                            .unwrap_or(0),
                        parsed_amount.minor_units,
                        parse_code,
                        exponent,
                        style,
                    )
                {
                    amount_due_with_fee = true;
                }
            }
        }
        let chosen_line_index = best
            .first()
            .map(|candidate| candidate.line_index)
            .unwrap_or(0);
        let base_total: Option<(usize, i64)> = if chosen_kind == LabelKind::Total {
            Some((chosen_line_index, parsed_amount.minor_units))
        } else if chosen_kind == LabelKind::AmountDue {
            labeled
                .iter()
                .filter(|candidate| candidate.kind == LabelKind::Total)
                .filter_map(|candidate| {
                    parse_with_style(&candidate.raw.numeric, parse_code, exponent, style)
                        .ok()
                        .map(|amount| (candidate.line_index, amount.minor_units))
                })
                .filter(|(line_index, value)| {
                    *line_index < chosen_line_index && *value > parsed_amount.minor_units
                })
                .max_by_key(|(_, value)| *value)
        } else {
            None
        };
        let deduction_sum = infos
            .iter()
            .enumerate()
            .filter_map(|(line_index, info)| {
                if Some(line_index) == base_total.map(|(index, _)| index)
                    || line_index == chosen_line_index
                {
                    return None;
                }
                let words = line_words(info);
                if !line_has_deduction_word(&words) {
                    return None;
                }
                parsed_line_value(info, parse_code, exponent, style)
            })
            .sum::<i64>();
        let payment_and_deposit_total = infos
            .iter()
            .enumerate()
            .filter_map(|(line_index, info)| {
                if line_index == chosen_line_index || info.amounts.is_empty() {
                    return None;
                }
                let words = line_words(info);
                if line_has_change_word(&words) || line_has_installment_word(&words) {
                    return None;
                }
                let is_payment_line = line_has_payment_word(&words)
                    || line_has_deposit_word(&words)
                    || info.spans.iter().any(|span| {
                        matches!(
                            span.kind,
                            LabelKind::AmountPaid | LabelKind::Received | LabelKind::Payment
                        )
                    });
                if !is_payment_line {
                    return None;
                }
                parsed_line_value(info, parse_code, exponent, style).filter(|value| *value > 0)
            })
            .sum::<i64>();
        let mut deposit_ambiguity = false;
        if matches!(chosen_kind, LabelKind::Total | LabelKind::AmountDue) {
            let deposit_sum = infos
                .iter()
                .enumerate()
                .filter_map(|(line_index, info)| {
                    if line_index == chosen_line_index || info.amounts.is_empty() {
                        return None;
                    }
                    let words = line_words(info);
                    if words.iter().any(|word| is_total_word(word)) {
                        return None;
                    }
                    if !line_has_deposit_word(&words) {
                        return None;
                    }
                    parsed_line_value(info, parse_code, exponent, style)
                })
                .sum::<i64>();
            if deposit_sum > 0 {
                let room_proof = infos.iter().enumerate().any(|(line_index, info)| {
                    if line_index == chosen_line_index || info.amounts.is_empty() {
                        return false;
                    }
                    let words = line_words(info);
                    if line_has_payment_word(&words) || line_has_change_word(&words) {
                        return false;
                    }
                    parsed_line_value(info, parse_code, exponent, style)
                        .map(|value| {
                            value
                                == deposit_sum
                                    .checked_add(parsed_amount.minor_units)
                                    .unwrap_or(i64::MAX)
                        })
                        .unwrap_or(false)
                });
                let payment_cover_proof = payment_and_deposit_total > 0
                    && payment_and_deposit_total == parsed_amount.minor_units;
                let proved = if chosen_kind == LabelKind::AmountDue {
                    let base_proof = base_total
                        .map(|(_, base_value)| {
                            let difference = base_value - parsed_amount.minor_units;
                            difference > 0 && deduction_sum > 0 && deduction_sum == difference
                        })
                        .unwrap_or(false);
                    let sum_proof = non_payment_lines_sum_matches_target(
                        &infos,
                        chosen_line_index,
                        parsed_amount.minor_units,
                        parse_code,
                        exponent,
                        style,
                    );
                    base_proof || sum_proof || room_proof || payment_cover_proof
                } else {
                    subtotal_components_match_total(
                        &infos,
                        chosen_line_index,
                        parsed_amount.minor_units,
                        parse_code,
                        exponent,
                        style,
                    ) || non_payment_lines_sum_matches_target(
                        &infos,
                        chosen_line_index,
                        parsed_amount.minor_units,
                        parse_code,
                        exponent,
                        style,
                    ) || room_proof
                        || payment_cover_proof
                };
                deposit_ambiguity = !proved;
            }
        }
        let mut total_due_mismatch = false;
        if chosen_kind == LabelKind::AmountDue {
            for candidate in &labeled {
                if candidate.kind == LabelKind::Total
                    && candidate.kind.priority_for(kind) < max_priority
                {
                    if let Ok(total_amount) =
                        parse_with_style(&candidate.raw.numeric, parse_code, exponent, style)
                    {
                        if total_amount.minor_units != parsed_amount.minor_units {
                            let difference =
                                (total_amount.minor_units - parsed_amount.minor_units).abs();
                            let explained_by_credit = total_amount.minor_units
                                > parsed_amount.minor_units
                                && ((deduction_sum > 0 && deduction_sum == difference)
                                    || infos.iter().any(|info| {
                                        let words = line_words(info);
                                        line_has_credit_or_discount_word(&words)
                                            && info.amounts.iter().any(|token| {
                                                parse_with_style(
                                                    &token.raw.numeric,
                                                    parse_code,
                                                    exponent,
                                                    style,
                                                )
                                                .map(|value| value.minor_units == difference)
                                                .unwrap_or(false)
                                            })
                                    }));
                            let explained_by_addon = total_amount.minor_units
                                < parsed_amount.minor_units
                                && (amount_due_with_fee
                                    || service_fee_amount(&infos, parse_code, exponent, style)
                                        .map(|fee| fee == difference)
                                        .unwrap_or(false)
                                    || infos.iter().any(|info| {
                                        let words = line_words(info);
                                        words_have_any(
                                            &words,
                                            &[
                                                "fee",
                                                "fees",
                                                "surcharge",
                                                "surcharges",
                                                "tip",
                                                "tips",
                                                "service",
                                                "delivery",
                                                "shipping",
                                            ],
                                        ) && info.amounts.iter().any(|token| {
                                            parse_with_style(
                                                &token.raw.numeric,
                                                parse_code,
                                                exponent,
                                                style,
                                            )
                                            .map(|value| value.minor_units == difference)
                                            .unwrap_or(false)
                                        })
                                    }));
                            let explained = if total_amount.minor_units > parsed_amount.minor_units
                            {
                                explained_by_credit
                            } else {
                                explained_by_addon
                            };
                            if !explained {
                                total_due_mismatch = true;
                            }
                        }
                    }
                }
            }
        }
        let chosen_line_has_early_payment_wording = best.iter().any(|candidate| {
            infos
                .get(candidate.line_index)
                .map(|info| {
                    let words: Vec<String> = info
                        .tokens
                        .iter()
                        .map(|token| normalize_label_token(token))
                        .collect();
                    words
                        .iter()
                        .any(|word| matches!(word.as_str(), "pay" | "paid" | "payment" | "payable"))
                        || (words.iter().any(|word| word == "due")
                            && words.iter().any(|word| {
                                matches!(
                                    word.as_str(),
                                    "by" | "before" | "until" | "till" | "through" | "thru" | "on"
                                )
                            }))
                })
                .unwrap_or(false)
        });
        let part_payment_bigger_balance = chosen_kind == LabelKind::AmountDue
            && chosen_line_has_early_payment_wording
            && labeled.iter().any(|candidate| {
                matches!(
                    candidate.kind,
                    LabelKind::Total | LabelKind::Balance | LabelKind::StatementBalance
                ) && parse_with_style(&candidate.raw.numeric, parse_code, exponent, style)
                    .map(|amount| amount.minor_units > parsed_amount.minor_units)
                    .unwrap_or(false)
            });
        let chosen_statement_words = infos
            .get(chosen_line_index)
            .map(line_words)
            .unwrap_or_default();
        let has_minimum_line = infos
            .iter()
            .any(|info| !info.amounts.is_empty() && line_has_minimum_payment(&line_words(info)));
        let (statement_rows, statement_row_sum) =
            statement_balance_row_sum(&infos, chosen_line_index, parse_code, exponent, style);
        let statement_proven = statement_rows > 0 && statement_row_sum == parsed_amount.minor_units;
        let statement_minimum_ambiguity = chosen_kind == LabelKind::StatementBalance
            && has_minimum_line
            && (line_has_new_balance_word(&chosen_statement_words) || statement_rows > 0)
            && !statement_proven;
        let refund_after_total = matches!(chosen_kind, LabelKind::Total | LabelKind::AmountDue)
            && infos.iter().enumerate().any(|(line_index, info)| {
                line_index > chosen_line_index
                    && !info.amounts.is_empty()
                    && line_has_refund_word(&line_words(info))
            });
        let trailing_dash_check = best
            .iter()
            .any(|candidate| candidate.raw.trailing_dash_check);
        let block_check = best.iter().any(|candidate| candidate.needs_check);
        let matching_amount_and_total = chosen_kind == LabelKind::Total
            && !currency_unknown
            && !currency_needs_check
            && labeled.iter().any(|candidate| {
                candidate.kind == LabelKind::Amount
                    && parse_with_style(&candidate.raw.numeric, parse_code, exponent, style)
                        .map(|amount| {
                            !amount.needs_check && amount.minor_units == parsed_amount.minor_units
                        })
                        .unwrap_or(false)
            });
        let credit_marker = best.iter().any(|candidate| {
            infos
                .get(candidate.line_index)
                .map(|info| amount_has_credit_marker(info, candidate.token_index))
                .unwrap_or(false)
        });
        let has_change_word = infos.iter().any(|info| {
            let words = line_words(info);
            if info.amounts.is_empty() {
                words_have_any(
                    &words,
                    &[
                        "change",
                        "sukli",
                        "wechselgeld",
                        "cambio",
                        "retour",
                        "vraceno",
                    ],
                ) && !line_has_change_cost(&words)
            } else {
                line_has_change_word(&words)
            }
        });
        let tendered_kind = has_change_word
            && matches!(
                chosen_kind,
                LabelKind::Payment | LabelKind::AmountPaid | LabelKind::Received
            );
        let generic_amount_kind = chosen_kind == LabelKind::Amount
            && infos.iter().any(|info| {
                info.spans.iter().any(|span| {
                    span.kind == LabelKind::Amount
                        && span.start == 0
                        && span.end == 0
                        && info
                            .tokens
                            .first()
                            .map(|token| normalize_label_token(token) == "amount")
                            .unwrap_or(false)
                })
            });
        let paid_on_bill = matches!(kind, DocumentKind::Bill | DocumentKind::Invoice)
            && chosen_kind == LabelKind::AmountPaid
            && !replaced_zero_with_positive;
        let total_with_deposit = chosen_kind == LabelKind::Total
            && infos.iter().enumerate().any(|(line_index, info)| {
                line_index > chosen_line_index
                    && !info.amounts.is_empty()
                    && info.tokens.iter().any(|token| {
                        matches!(
                            normalize_label_token(token).as_str(),
                            "deposit"
                                | "acompte"
                                | "verse"
                                | "versement"
                                | "arrhes"
                                | "advance"
                                | "down"
                                | "anzahlung"
                                | "depot"
                        )
                    })
            });
        let statement_after_due = chosen_kind == LabelKind::StatementBalance
            && has_any_phrase(
                &words,
                &[
                    &["after", "due"],
                    &["after", "due", "date"],
                    &["payable", "after", "due"],
                    &["payable", "after", "due", "date"],
                ],
            );
        let chosen_direction = if credit_marker {
            MoneyDirection::In
        } else if parsed_amount.minor_units == 0
            && matches!(
                kind,
                DocumentKind::Receipt | DocumentKind::Bill | DocumentKind::Invoice
            )
        {
            MoneyDirection::NotPayment
        } else {
            direction_for(kind, &words, Some(chosen_kind))
        };
        return AmountReading {
            total_minor: Some(parsed_amount.minor_units),
            currency: if currency_unknown { None } else { currency },
            money_direction: Some(chosen_direction),
            amount_needs_check: parsed_amount.needs_check
                || trailing_dash_check
                || (block_check && !matching_amount_and_total)
                || (!currency_unknown && currency_needs_check)
                || stray_quotation_with_total
                || credit_marker
                || tendered_kind
                || generic_amount_kind
                || statement_after_due
                || paid_on_bill
                || amount_due_with_fee
                || total_due_mismatch
                || deposit_ambiguity
                || part_payment_bigger_balance
                || statement_minimum_ambiguity
                || refund_after_total
                || (total_with_deposit && deposit_ambiguity)
                || zero_balance_positive_doubt,
            currency_is_guess: if currency_unknown {
                false
            } else {
                currency_is_guess
            },
            reason: chosen_kind.reason(),
        };
    }

    // Unlabeled fallback: only a single settlement figure on or after the last
    // label may be chosen, and its blockers are checked in one place below.
    let has_money_label = infos.iter().any(|info| {
        info.spans
            .iter()
            .any(|span| span.kind != LabelKind::Excluded)
    });
    let last_money_label_line = infos.iter().rposition(|info| {
        info.spans
            .iter()
            .any(|span| span.kind != LabelKind::Excluded)
    });
    let amount_on_or_after_last_label = last_money_label_line
        .map(|line| {
            !infos[line].amounts.is_empty()
                || infos[line + 1..]
                    .iter()
                    .any(|info| !info.amounts.is_empty())
        })
        .unwrap_or(false);
    let has_currency_amount = infos
        .iter()
        .any(|info| info.amounts.iter().any(|amount| amount.raw.has_currency));
    let allow_unlabeled = if has_money_label {
        amount_on_or_after_last_label
    } else {
        has_currency_amount
    };
    if !allow_unlabeled {
        return AmountReading {
            total_minor: None,
            currency,
            money_direction: Some(direction),
            amount_needs_check: true,
            currency_is_guess,
            reason: "no_amount",
        };
    }
    let mut parsed_unlabeled: Vec<ParsedAmount> = Vec::new();
    let mut unlabeled_trailing_dash = false;
    for raw in &unlabeled {
        if raw.negative || (!raw.had_sep && !raw.has_currency) {
            continue;
        }
        if raw.trailing_dash_check {
            unlabeled_trailing_dash = true;
        }
        if let Ok(mut amount) = parse_with_style(&raw.numeric, parse_code, exponent, style) {
            if let Some(reconstructed) =
                reconstruct_missing_decimal(raw, amount.minor_units, cash_delta)
            {
                amount.minor_units = reconstructed;
                amount.needs_check = true;
            }
            parsed_unlabeled.push(amount);
        }
    }
    if parsed_unlabeled.is_empty() {
        return AmountReading {
            total_minor: None,
            currency,
            money_direction: Some(direction),
            amount_needs_check: true,
            currency_is_guess,
            reason: "no_amount",
        };
    }
    let first_value = parsed_unlabeled[0].minor_units;
    if parsed_unlabeled
        .iter()
        .any(|amount| amount.minor_units != first_value)
    {
        return AmountReading {
            total_minor: None,
            currency,
            money_direction: Some(direction),
            amount_needs_check: true,
            currency_is_guess,
            reason: "no_total_label",
        };
    }
    let unlabeled_check = true;
    let _ = (
        unlabeled_trailing_dash,
        stray_quotation_with_total,
        currency_needs_check,
    );
    let unlabeled_direction = if first_value == 0
        && matches!(
            kind,
            DocumentKind::Receipt | DocumentKind::Bill | DocumentKind::Invoice
        ) {
        MoneyDirection::NotPayment
    } else {
        direction
    };
    AmountReading {
        total_minor: Some(first_value),
        currency: if currency_unknown { None } else { currency },
        money_direction: Some(unlabeled_direction),
        amount_needs_check: unlabeled_check,
        currency_is_guess: if currency_unknown {
            false
        } else {
            currency_is_guess
        },
        reason: "unlabeled_amount",
    }
}

/// Reads the total actually paid or owed from OCR text.
///
/// Subtotal, tax, cash given, change, tip, minimum due, balance after payment,
/// discount, points and excluded labels are never chosen. Labels and amounts
/// may be on different lines or in split OCR columns. Reflexive and credit
/// papers stay empty and marked for now. Ties and ambiguity are marked rather
/// than guessed, and no amount is invented when none is present.
pub fn read_total(text: &str, kind: DocumentKind, context: &ReadContext<'_>) -> AmountReading {
    let mut reading = read_total_inner(text, kind, context);
    if reading.total_minor.is_some() && has_failed_payment_stamp(cap_text(text, MAX_TEXT_BYTES)) {
        reading.amount_needs_check = true;
    }
    reading
}

const REFUND_TITLE_LINES: &[&[&str]] = &[
    &["refund"],
    &["refund", "receipt"],
    &["refund", "slip"],
    &["return", "receipt"],
    &["return", "slip"],
    &["credit", "note"],
    &["credit", "memo"],
    &["credit", "adjustment"],
    &["cash", "back"],
    &["cashback"],
    &["reversal"],
    &["chargeback"],
];

fn line_is_refund_title(words: &[String]) -> bool {
    REFUND_TITLE_LINES.iter().any(|phrase| {
        words.len() == phrase.len()
            && words
                .iter()
                .zip(phrase.iter())
                .all(|(word, expected)| word == expected)
    })
}

fn line_is_refund_policy(words: &[String]) -> bool {
    const POLICY_WORDS: &[&str] = &[
        "no",
        "not",
        "non",
        "never",
        "without",
        "after",
        "bawal",
        "walang",
        "hindi",
        "policy",
        "policies",
        "accepted",
        "accept",
        "processed",
        "please",
        "returnable",
        "refundable",
        "within",
        "days",
        "day",
        "weeks",
        "week",
        "months",
        "month",
        "years",
        "year",
    ];
    words.iter().any(|word| {
        POLICY_WORDS.contains(&word.as_str())
            || word.starts_with("nonrefund")
            || word.starts_with("nonreturn")
    })
}

fn line_names_refund_amount(words: &[String], has_amount: bool) -> bool {
    if line_is_refund_policy(words) || !line_has_refund_word(words) {
        return false;
    }
    let total_word = words_have_any(
        words,
        &[
            "total", "amount", "amt", "due", "sum", "payable", "refunded", "issued", "paid",
            "tender",
        ],
    );
    total_word || has_amount
}

fn line_names_refund_status(words: &[String]) -> bool {
    !line_is_refund_policy(words)
        && words_have_any(
            words,
            &[
                "refunded",
                "reversed",
                "reversal",
                "reversals",
                "chargeback",
                "chargebacks",
                "returned",
            ],
        )
}

/// Whether the paper's words name a refund, return, credit note, cash back
/// or reversal. Such a paper's direction answer is kept for that paper only.
pub(crate) fn names_refund_return_or_reversal(text: &str) -> bool {
    let text = cap_text(text, MAX_TEXT_BYTES);
    if has_refund_heading(text) {
        return true;
    }
    let infos = build_line_infos_for(text, Some(DocumentKind::Receipt));
    for info in &infos {
        let words = line_words(info);
        if line_is_refund_title(&words)
            || line_names_refund_amount(&words, !info.amounts.is_empty())
            || line_names_refund_status(&words)
        {
            return true;
        }
    }
    let reading = read_total(text, DocumentKind::Receipt, &ReadContext::default());
    reading.money_direction == Some(MoneyDirection::In)
}

/// A line that says by itself that the sale was voided or did not go through.
pub(crate) fn has_failed_payment_stamp(text: &str) -> bool {
    text.lines().take(MAX_LINES).any(|line| {
        let words: Vec<String> = line
            .split_whitespace()
            .map(normalize_label_token)
            .filter(|word| !word.is_empty())
            .collect();
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        matches!(
            words[..],
            ["void" | "voided" | "declined" | "cancelled" | "canceled"]
                | [
                    "transaction" | "payment" | "card" | "sale",
                    "void" | "voided" | "declined" | "cancelled" | "canceled" | "failed"
                ]
        )
    })
}
