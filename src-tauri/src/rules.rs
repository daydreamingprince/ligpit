//! Deterministic, offline filing suggestions.
//!
//! Every input — today's date, the region's date order, file name, OCR text,
//! EXIF date and modified date — is passed in so the rules stay pure and
//! testable. No network, no model, and never a default shelf.

use crate::paths::{sanitize_component, ShelfKind};
use chrono::{Datelike, Days, Months, NaiveDate};
use regex::Regex;
use std::borrow::Cow;
use std::sync::LazyLock;

/// The most OCR text examined by the rules. Longer input is ignored past this
/// prefix so a huge or hostile document cannot slow down the desk.
pub const MAX_TEXT_BYTES: usize = 64 * 1024;

const MAX_FILENAME_BYTES: usize = 512;
const MAX_LINE_CHARS: usize = 96;
const MAX_DATE_CANDIDATES: usize = 256;
const MAX_STORE_CHARS: usize = 80;
const MAX_ITEM_CHARS: usize = 60;

#[cfg(debug_assertions)]
#[doc(hidden)]
pub mod testing {
    use std::cell::Cell;

    thread_local! {
        static EXAMINED_TEXT_BYTES: Cell<usize> = const { Cell::new(0) };
    }

    pub fn reset_examined_text_bytes() {
        EXAMINED_TEXT_BYTES.with(|bytes| bytes.set(0));
    }

    pub fn examined_text_bytes() -> usize {
        EXAMINED_TEXT_BYTES.with(|bytes| bytes.get())
    }

    pub(crate) fn record_examined_text(bytes: usize) {
        EXAMINED_TEXT_BYTES.with(|total| total.set(total.get() + bytes));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateOrder {
    Dmy,
    Mdy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocKind {
    Receipt,
    Warranty,
    Bill,
    Id,
    Medical,
    Letter,
    Unknown,
}

impl DocKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            DocKind::Receipt => "receipt",
            DocKind::Warranty => "warranty",
            DocKind::Bill => "bill",
            DocKind::Id => "id",
            DocKind::Medical => "medical",
            DocKind::Letter => "letter",
            DocKind::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReminderKind {
    Warranty,
    Bill,
    Id,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReminderSource {
    ExplicitDate,
    Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReminderCandidate {
    pub date: NaiveDate,
    pub kind: ReminderKind,
    pub source: ReminderSource,
    /// True when the reminder date is before the supplied `today`.
    pub is_past: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct SuggestInput<'a> {
    pub filename: &'a str,
    pub text: &'a str,
    pub today: NaiveDate,
    pub date_order: DateOrder,
    pub exif_date: Option<NaiveDate>,
    pub modified_date: Option<NaiveDate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub date: NaiveDate,
    pub date_needs_check: bool,
    pub store: Option<String>,
    pub item: Option<String>,
    pub shelf: Option<ShelfKind>,
    pub filename: String,
    pub reminder: Option<ReminderCandidate>,
    pub doc_kind: DocKind,
    pub doubtful_fields: Vec<String>,
    pub alt_date: Option<NaiveDate>,
}

// ---------------------------------------------------------------------------
// Platform region lookup (kept separate so the rules can be tested without it)
// ---------------------------------------------------------------------------

/// Maps an ISO 3166-1 alpha-2 region to the order used for ambiguous numeric
/// dates. Regions that commonly write month first are listed explicitly;
/// everything else uses day first.
pub fn date_order_for_region(region: Option<&str>) -> DateOrder {
    let Some(code) = region else {
        return DateOrder::Dmy;
    };
    match code.trim().to_ascii_uppercase().as_str() {
        "US" | "PH" | "CA" | "FM" | "MH" | "PW" | "GU" | "AS" | "VI" | "PR" => DateOrder::Mdy,
        _ => DateOrder::Dmy,
    }
}

/// Reads the current user's region from the OS. Small on purpose; the pure
/// rule engine takes the date order as an input.
pub fn system_date_order() -> DateOrder {
    date_order_for_region(region_code().as_deref())
}

#[cfg(target_os = "macos")]
fn region_code() -> Option<String> {
    use objc2_foundation::NSLocale;
    NSLocale::currentLocale()
        .regionCode()
        .map(|code| code.to_string())
}

#[cfg(windows)]
fn region_code() -> Option<String> {
    use windows::Globalization::GeographicRegion;
    GeographicRegion::new()
        .ok()
        .and_then(|region| region.CodeTwoLetter().ok())
        .map(|code| code.to_string_lossy())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn region_code() -> Option<String> {
    None
}

/// Parses EXIF `YYYY:MM:DD HH:MM:SS` (as returned by `kamadak-exif`) as well
/// as plain `YYYY-MM-DD` so callers have one small date-input helper.
pub fn parse_exif_date(raw: &str) -> Option<NaiveDate> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 32 {
        return None;
    }
    let date_part = trimmed
        .split([' ', 'T'])
        .next()
        .expect("split always yields one part");
    let separator = if date_part.contains(':') {
        ':'
    } else if date_part.contains('-') {
        '-'
    } else {
        return None;
    };
    let mut parts = date_part.split(separator);
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    let day: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1900..=2100).contains(&year) {
        return None;
    }
    NaiveDate::from_ymd_opt(year, month, day)
}

// ---------------------------------------------------------------------------
// Fixed rule table
// ---------------------------------------------------------------------------

struct RuleDef {
    id: &'static str,
    pattern: &'static str,
    shelf: ShelfKind,
    doc_kind: DocKind,
    strength: u8,
}

const RECEIPT_TITLE_PATTERN: &str = r"(?im)^[ \t]*(?:[A-Za-z][A-Za-z0-9&.'/ -]{0,48}[ \t]+)?(?:receipt|resibo|credit[ \t]*note|return[ \t]*slip|refund[ \t]*slip)(?:[ \t]*/[ \t]*[A-Za-z][A-Za-z ]{0,30})?(?:[ \t]+(?:no\.?|number|#|blg\.?)?[ \t]*[A-Za-z0-9][A-Za-z0-9-]{0,24})?[ \t]*$";

// Trailing money signs kept on amounts by ocr::group::KEPT_TAILS; all four
// receipt amount patterns share this one list.
macro_rules! receipt_money_signs {
    () => {
        r"zł|Kč|₹|₩|₫|฿|€|£|¥|₱|¢|₺|₽|₪"
    };
}

#[cfg(test)]
#[test]
fn receipt_money_sign_pattern_matches_the_shared_trailing_signs() {
    assert_eq!(
        receipt_money_signs!(),
        crate::ocr::group::TRAILING_CURRENCY_SIGNS.join("|")
    );
}

const FOREIGN_RECEIPT_TITLE_PATTERN: &str = r"(?im)^[ \t]*(?:factura[ \t]+simplificada|ticket[ \t]+de[ \t]+caisse|kassenbon|quittung|scontrino|documento[ \t]+commerciale|cupom[ \t]+fiscal|recibo|kassabon|struk(?:[ \t]+pembelian)?|resit)[ \t]*[:.\-]?[ \t]*$";

const RULE_DEFS: &[RuleDef] = &[
    // Receipts
    RuleDef {
        id: "receipt_official",
        pattern: r"(?im)^[ \t]*(?:official[ \t]*receipt|opisyal[ \t]*na[ \t]*resibo|sales[ \t]*receipt|resibo|cash[ \t]*receipt|acknowledg(?:e)?ment[ \t]*receipt)(?:[ \t]+(?:no\.?|number|#|blg\.?)?[ \t]*[A-Za-z0-9][A-Za-z0-9-]{0,24})?(?:[ \t]*\*+)?[ \t]*$",
        shelf: ShelfKind::Receipts,
        doc_kind: DocKind::Receipt,
        strength: 3,
    },
    RuleDef {
        id: "receipt_sales_invoice",
        pattern: r"(?im)^[ \t]*(?:sales|commercial|service|tax|cash)[ \t]*invoice(?:[ \t]+(?:no\.?|number|nr\.?|#)?[ \t]*[A-Za-z0-9][A-Za-z0-9-]{0,24})?(?:[ \t]*\*+)?[ \t]*$",
        shelf: ShelfKind::Receipts,
        doc_kind: DocKind::Receipt,
        strength: 3,
    },
    RuleDef {
        id: "receipt_word",
        pattern: r"(?im)^[ \t]*receipt(?:[ \t]+(?:no\.?|number|#|blg\.?)?[ \t]*[A-Za-z0-9][A-Za-z0-9-]{0,24})?[ \t]*$",
        shelf: ShelfKind::Receipts,
        doc_kind: DocKind::Receipt,
        strength: 3,
    },
    RuleDef {
        id: "receipt_title",
        pattern: RECEIPT_TITLE_PATTERN,
        shelf: ShelfKind::Receipts,
        doc_kind: DocKind::Receipt,
        strength: 3,
    },
    RuleDef {
        id: "receipt_foreign_title",
        pattern: FOREIGN_RECEIPT_TITLE_PATTERN,
        shelf: ShelfKind::Receipts,
        doc_kind: DocKind::Receipt,
        strength: 3,
    },
    RuleDef {
        id: "receipt_broken_title",
        pattern: r"(?im)^[ \t]*(?:[A-Za-z][A-Za-z ]{0,24})?(?:receipt|resibo)\b[^\r\n]{0,40}-[ \t]*$",
        shelf: ShelfKind::Receipts,
        doc_kind: DocKind::Receipt,
        strength: 3,
    },
    RuleDef {
        id: "receipt_invoice",
        pattern: r"(?i)\binvoice\b",
        shelf: ShelfKind::Receipts,
        doc_kind: DocKind::Receipt,
        strength: 2,
    },
    RuleDef {
        id: "receipt_phrases",
        pattern: r"(?i)\b(?:order[ \t]*confirmation|proof[ \t]*of[ \t]*purchase|bought[ \t]*from|paid[ \t]*in[ \t]*full)\b",
        shelf: ShelfKind::Receipts,
        doc_kind: DocKind::Receipt,
        strength: 2,
    },
    RuleDef {
        id: "receipt_subtotal",
        pattern: concat!(
            r"(?im)\bsub\s*[- ]?total\b[ \t]*[:=\-]?[ \t]*(?:(?:aud|cad|nzd|hkd|sgd|usd|php|eur|gbp|jpy|cny|inr|idr|myr|thb|vnd|krw|aed|sar|chf|mxn|brl|zar)\.?[ \t]*)?(?:₱|\$|€|£|¥)?[ \t]*[0-9][0-9,]*(?:\.[0-9]{1,2})?(?:[ \t]*(?:(?:php|usd|sgd|aud|cad|nzd|hkd|eur|gbp|jpy|cny|inr|idr|myr|thb|vnd|krw|aed|sar|chf|mxn|brl|zar)\.?|",
            receipt_money_signs!(),
            r"))?[ \t]*$"
        ),
        shelf: ShelfKind::Receipts,
        doc_kind: DocKind::Receipt,
        strength: 2,
    },
    RuleDef {
        id: "receipt_total",
        pattern: concat!(
            r"(?im)\b(?:total(?:[ \t]*(?:due|amount(?:[ \t]*due)?))?|kabuuan(?:g[ \t]+halaga)?|net[ \t]*amt|to[ \t\r\n]*tal)\b[ \t]*[:=\-]?[ \t\r\n]*(?:(?:aud|cad|nzd|hkd|sgd|usd|php|eur|gbp|jpy|cny|inr|idr|myr|thb|vnd|krw|aed|sar|chf|mxn|brl|zar)\.?[ \t]*)?(?:s\$|p\.?|₱|\$|€|£|¥|r)?[ \t\r\n]*[0-9][0-9,]*(?:\.[0-9]{1,2})?(?:[ \t]*(?:(?:php|usd|sgd|aud|cad|nzd|hkd|eur|gbp|jpy|cny|inr|idr|myr|thb|vnd|krw|aed|sar|chf|mxn|brl|zar)\.?|",
            receipt_money_signs!(),
            r"))?[ \t]*$"
        ),
        shelf: ShelfKind::Receipts,
        doc_kind: DocKind::Receipt,
        strength: 1,
    },
    RuleDef {
        id: "receipt_tax",
        pattern: concat!(
            r"(?im)\b(?:tax|vat|vatable(?:[ \t]*sale|[ \t]*sales)?)\b[ \t]*[:=\-]?[ \t]*(?:(?:aud|cad|nzd|hkd|sgd|usd|php|eur|gbp|jpy|cny|inr|idr|myr|thb|vnd|krw|aed|sar|chf|mxn|brl|zar)\.?[ \t]*)?(?:₱|\$|€|£|¥)?[ \t]*[0-9][0-9,]*(?:\.[0-9]{1,2})?(?:[ \t]*(?:(?:php|usd|sgd|aud|cad|nzd|hkd|eur|gbp|jpy|cny|inr|idr|myr|thb|vnd|krw|aed|sar|chf|mxn|brl|zar)\.?|",
            receipt_money_signs!(),
            r"))?[ \t]*$"
        ),
        shelf: ShelfKind::Receipts,
        doc_kind: DocKind::Receipt,
        strength: 1,
    },
    RuleDef {
        id: "receipt_tender",
        pattern: r"(?i)(?:\b(?:card|cash|change|tendered)\b[^\r\n]{0,20}?(?:₱|\$|€|£|¥|php\.?|usd|sgd)\s*[0-9][0-9,]*(?:\.[0-9]{1,2})?|\b(?:card|cash|change|tendered)\b[^\r\n]{0,20}?[0-9][0-9,]*\.[0-9]{2}\b)",
        shelf: ShelfKind::Receipts,
        doc_kind: DocKind::Receipt,
        strength: 1,
    },
    RuleDef {
        id: "receipt_thanks",
        pattern: r"(?i)\b(?:thank[ \t]*you|salamat[ \t]*po|see[ \t]*you[ \t]*soon)\b",
        shelf: ShelfKind::Receipts,
        doc_kind: DocKind::Receipt,
        strength: 1,
    },
    RuleDef {
        id: "receipt_cashier",
        pattern: r"(?i)\bcashier\b",
        shelf: ShelfKind::Receipts,
        doc_kind: DocKind::Receipt,
        strength: 1,
    },
    RuleDef {
        id: "receipt_filipino",
        pattern: r"(?i)\b(?:binili|bumili|bayad|halaga)\b",
        shelf: ShelfKind::Receipts,
        doc_kind: DocKind::Receipt,
        strength: 1,
    },
    // Bills
    RuleDef {
        id: "bill_electric",
        pattern: r"(?i)\b(?:electricity[ \t]*bill|electric[ \t]*bill|power[ \t]*bill|electric[ \t]*cooperative|electricity[ \t]*cooperative|electric[ \t]*company|electric[ \t]*utility)\b",
        shelf: ShelfKind::Bills,
        doc_kind: DocKind::Bill,
        strength: 3,
    },
    RuleDef {
        id: "bill_water",
        pattern: r"(?i)\b(?:water[ \t]*bill|water[ \t]*district|water[ \t]*utility|tubig[ \t]*bill)\b",
        shelf: ShelfKind::Bills,
        doc_kind: DocKind::Bill,
        strength: 3,
    },
    RuleDef {
        id: "bill_water_filipino",
        pattern: r"(?i)\b(?:singil[ \t]*sa[ \t]*tubig|tubig)\b",
        shelf: ShelfKind::Bills,
        doc_kind: DocKind::Bill,
        strength: 2,
    },
    RuleDef {
        id: "bill_gas",
        pattern: r"(?i)\b(?:gas[ \t]*bill|gas[ \t]*utility|gas[ \t]*company|natural[ \t]*gas[ \t]*(?:bill|utility))\b",
        shelf: ShelfKind::Bills,
        doc_kind: DocKind::Bill,
        strength: 3,
    },
    RuleDef {
        id: "bill_internet",
        pattern: r"(?i)\b(?:internet[ \t]*bill|fiber[ \t]*internet|internet[ \t]*service|broadband[ \t]*bill|dsl[ \t]*bill|cable[ \t]*bill|postpaid[ \t]*(?:mobile[ \t]*)?bill|mobile[ \t]*bill|phone[ \t]*bill)\b",
        shelf: ShelfKind::Bills,
        doc_kind: DocKind::Bill,
        strength: 3,
    },
    RuleDef {
        id: "bill_statement_titles",
        pattern: r"(?i)\b(?:tuition[ \t]*(?:statement|bill)|insurance[ \t]*premium(?:[ \t]*(?:notice|bill))?|premium[ \t]*(?:notice|bill)|broadband[ \t]*statement|(?:[A-Za-z]+[ \t]+)?dues[ \t]*(?:statement|notice|bill)|waste[ \t]*collection[ \t]*bill|home[ \t]*loan[ \t]*account[ \t]*statement|loan[ \t]*account[ \t]*statement)\b",
        shelf: ShelfKind::Bills,
        doc_kind: DocKind::Bill,
        strength: 3,
    },
    RuleDef {
        id: "bill_known_biller",
        pattern: r"(?i)\b(?:meralco|maynilad|manila[ \t]*water|pldt|globe[ \t]*at[ \t]*home|converge|dito[ \t]*telecom|primewater|veco|smart[ \t]*broadband)\b",
        shelf: ShelfKind::Bills,
        doc_kind: DocKind::Bill,
        strength: 3,
    },
    RuleDef {
        id: "bill_credit_statement",
        pattern: r"(?i)\b(?:credit[ \t]*card[ \t]*statement|card[ \t]*statement|bank[ \t]*statement|account[ \t]*statement)\b",
        shelf: ShelfKind::Bills,
        doc_kind: DocKind::Bill,
        strength: 3,
    },
    RuleDef {
        id: "bill_statement_shared",
        pattern: r"(?i)\b(?:statement[ \t]*of[ \t]*account|billing[ \t]*statement)\b",
        shelf: ShelfKind::Bills,
        doc_kind: DocKind::Bill,
        strength: 3,
    },
    RuleDef {
        id: "bill_utility_word",
        pattern: r"(?i)\b(?:utility[ \t]*bill|electricity|kuryente|koryente|water|internet|broadband|fiber|telecom|postpaid|mobile[ \t]*plan|phone[ \t]*company|wifi)\b",
        shelf: ShelfKind::Bills,
        doc_kind: DocKind::Bill,
        strength: 2,
    },
    RuleDef {
        id: "bill_word",
        pattern: r"(?i)\bbill\b",
        shelf: ShelfKind::Bills,
        doc_kind: DocKind::Bill,
        strength: 2,
    },
    RuleDef {
        id: "bill_weak",
        pattern: r"(?i)\b(?:billing|balance[ \t]*due|payment[ \t]*due|due[ \t]*date|minimum[ \t]*amount[ \t]*due|amount[ \t]*due|account[ \t]*(?:number|no\.?)|meter[ \t]*(?:number|no\.?)|customer[ \t]*(?:number|no\.?)|kwh|consumption|bayaran)\b",
        shelf: ShelfKind::Bills,
        doc_kind: DocKind::Bill,
        strength: 1,
    },
    // Warranties
    RuleDef {
        id: "warranty_heading",
        pattern: r"(?im)^[ \t]*(?:warranty[ \t]*(?:slip|card|certificate|document|coverage)\b[^\r\n]*|warranty[ \t]*/[ \t]*(?:(?:card|certificate|guarantee|garantiya)\b[^\r\n]*|[^\x00-\x7F][^\r\n]*)|guarantee[ \t]*(?:certificate|card|slip|document)\b[^\r\n]*)[ \t]*$",
        shelf: ShelfKind::Warranties,
        doc_kind: DocKind::Warranty,
        strength: 3,
    },
    RuleDef {
        id: "warranty_card",
        pattern: r"(?i)\b(?:warranty[ \t]*card|certificate[ \t]*of[ \t]*warranty|warranty[ \t]*certificate|limited[ \t]*warranty|extended[ \t]*warranty|product[ \t]*warranty|performance[ \t]*warranty|warranty[ \t]*(?:document|coverage)|garantiya)\b",
        shelf: ShelfKind::Warranties,
        doc_kind: DocKind::Warranty,
        strength: 3,
    },
    RuleDef {
        id: "warranty_booklet",
        pattern: r"(?im)^[ \t]*(?:[A-Za-z][A-Za-z0-9&.'/ -]{0,48}[ \t]+)?warranty[ \t]*booklets?(?:[ \t]+(?:no\.?|number|#)?[ \t]*[A-Za-z0-9][A-Za-z0-9-]{0,24})?[ \t]*$",
        shelf: ShelfKind::Warranties,
        doc_kind: DocKind::Warranty,
        strength: 3,
    },
    RuleDef {
        id: "warranty_phrase",
        pattern: r"(?i)\b(?:warranted|guaranteed)[ \t]*for\b",
        shelf: ShelfKind::Warranties,
        doc_kind: DocKind::Warranty,
        strength: 2,
    },
    RuleDef {
        id: "warranty_word",
        pattern: r"(?i)\b(?:warranty|warranties|warranted|guarantee|guaranteed)\b",
        shelf: ShelfKind::Warranties,
        doc_kind: DocKind::Warranty,
        strength: 2,
    },
    RuleDef {
        id: "warranty_weak",
        pattern: r"(?i)\b(?:covered[ \t]*under|coverage|authorized[ \t]*service[ \t]*center|dealer|model[ \t]*no\.?)\b",
        shelf: ShelfKind::Warranties,
        doc_kind: DocKind::Warranty,
        strength: 1,
    },
    // IDs
    RuleDef {
        id: "id_passport",
        pattern: r"(?i)\b(?:passport|pasaporte|department[ \t]*of[ \t]*foreign[ \t]*affairs)\b",
        shelf: ShelfKind::Ids,
        doc_kind: DocKind::Id,
        strength: 3,
    },
    RuleDef {
        id: "id_drivers_license",
        pattern: r"(?i)\b(?:driver['’]?s?[ \t]*licen[cs]e|drivers?[ \t]*licen[cs]e|driving[ \t]*licen[cs]e|lisensya[ \t]*sa[ \t]*pagmamaneho|land[ \t]*transportation[ \t]*office|lto)\b",
        shelf: ShelfKind::Ids,
        doc_kind: DocKind::Id,
        strength: 3,
    },
    RuleDef {
        id: "id_government",
        pattern: r"(?i)\b(?:national[ \t]*id|philippine[ \t]*identification|philsys|phil-?id|umid|unified[ \t]*multi-?purpose[ \t]*id|professional[ \t]*regulation[ \t]*commission|professional[ \t]*licen[cs]e|prc[ \t]*id|social[ \t]*security[ \t]*system|social[ \t]*insurance[ \t]*(?:membership[ \t]*)?(?:card|id)|sss[ \t]*card|pag-?ibig|philhealth[ \t]*id|health[ \t]*insurance[ \t]*(?:membership[ \t]*)?(?:card|id)|voter['’]?s?[ \t]*(?:registration[ \t]*)?(?:id|card)|senior[ \t]*citizen[ \t]*(?:id|card)|osca[ \t]*(?:id|card)|pwd[ \t]*(?:id|card)|person(?:s)?[ \t]+with[ \t]+disabilit(?:y|ies)[ \t]+(?:id|card)|postal[ \t]*id|taxpayer[ \t]*identification|tax[ \t]*identification[ \t]*card|tin[ \t]*id|government[ \t]*id|identification[ \t]*card|identity[ \t]*card)\b",
        shelf: ShelfKind::Ids,
        doc_kind: DocKind::Id,
        strength: 3,
    },
    RuleDef {
        id: "id_title_line",
        pattern: r"(?im)^[ \t]*(?:membership[ \t]*card|(?:member|student|staff|employee)[ \t]*(?:id|identification)(?:[ \t]*card)?)(?:[ \t]+(?:sample|specimen|copy))?[ \t]*$",
        shelf: ShelfKind::Ids,
        doc_kind: DocKind::Id,
        strength: 3,
    },
    RuleDef {
        id: "id_resident_pass",
        pattern: r"(?i)\bresident[ \t]*pass\b",
        shelf: ShelfKind::Ids,
        doc_kind: DocKind::Id,
        strength: 3,
    },
    RuleDef {
        id: "id_residence_permit",
        pattern: r"(?i)\b(?:residence|residential|work)[ \t]*permit\b",
        shelf: ShelfKind::Ids,
        doc_kind: DocKind::Id,
        strength: 3,
    },
    RuleDef {
        id: "id_clearance",
        pattern: r"(?i)\bnbi[ \t]*clearance\b",
        shelf: ShelfKind::Ids,
        doc_kind: DocKind::Id,
        strength: 3,
    },
    RuleDef {
        id: "id_medium",
        pattern: r"(?i)\b(?:identification|id[ \t]*number|id[ \t]*no\.?|card[ \t]*no\.?|pass[ \t]*no\.?)\b",
        shelf: ShelfKind::Ids,
        doc_kind: DocKind::Id,
        strength: 2,
    },
    RuleDef {
        id: "id_weak",
        pattern: r"(?i)\b(?:date[ \t]*of[ \t]*birth|birth[ \t]*date|place[ \t]*of[ \t]*birth|citizenship|blood[ \t]*type|signature|photo)\b",
        shelf: ShelfKind::Ids,
        doc_kind: DocKind::Id,
        strength: 1,
    },
    // Medical
    RuleDef {
        id: "medical_rx_heading",
        pattern: r"(?im)^[ \t]*rx(?:[ \t]*$|[ \t]*[:.][^\r\n]*$|[ \t]+[A-Za-z][^\r\n]*$)",
        shelf: ShelfKind::Medical,
        doc_kind: DocKind::Medical,
        strength: 3,
    },
    RuleDef {
        id: "medical_prescription",
        pattern: r"(?i)\b(?:prescription|reseta|medical[ \t]*prescription|refill[ \t]*prescription)\b",
        shelf: ShelfKind::Medical,
        doc_kind: DocKind::Medical,
        strength: 3,
    },
    RuleDef {
        id: "medical_lab",
        pattern: r"(?i)\b(?:laboratory[ \t]*result|laboratory[ \t]*report|lab[ \t]*result|lab[ \t]*report|diagnostic[ \t]*result|diagnostic[ \t]*laboratory|blood[ \t]*test|urinalysis|complete[ \t]*blood[ \t]*count|laboratoryo|pathology[ \t]*report|medical[ \t]*result)\b",
        shelf: ShelfKind::Medical,
        doc_kind: DocKind::Medical,
        strength: 3,
    },
    RuleDef {
        id: "medical_certificate",
        pattern: r"(?i)\b(?:medical[ \t]*certificate|medical[ \t]*abstract|discharge[ \t]*summary|medical[ \t]*letter|medical[ \t]*report)\b",
        shelf: ShelfKind::Medical,
        doc_kind: DocKind::Medical,
        strength: 3,
    },
    RuleDef {
        id: "medical_report_title",
        pattern: r"(?im)^[ \t]*(?:ultrasound(?:[ \t]*report)?|imaging[ \t]*report|radiology[ \t]*report|physical[ \t]*therapy(?:[ \t]*plan)?|physiotherapy|therapy[ \t]*plan|electrocardiogram|ecg(?:[ \t]*report)?|dental[ \t]*(?:treatment[ \t]*)?plan|vaccination[ \t]*(?:record|card)|pediatric[ \t]*consultation(?:[ \t]*record)?|discharge[ \t]*summary|optometry[ \t]*prescription|consultation[ \t]*record)\b",
        shelf: ShelfKind::Medical,
        doc_kind: DocKind::Medical,
        strength: 3,
    },
    RuleDef {
        id: "medical_vaccination_card",
        pattern: r"(?i)\bvaccination[ \t]*card\b",
        shelf: ShelfKind::Medical,
        doc_kind: DocKind::Medical,
        strength: 3,
    },
    RuleDef {
        id: "medical_provider",
        pattern: r"(?i)\b(?:clinic|hospital|medical[ \t]*center|health[ \t]*center|laboratory|physician|doctor|patient|diagnosis|medical[ \t]*certificate|medical[ \t]*abstract|discharge[ \t]*summary|consultation|check-?up|gamot|doktor|ospital|pasyente|pharmacy|botika|dental|dentist|physiotherap\w*|radiolog\w*|imaging|ultrasound|vaccination|pediatric|optometr\w*)\b",
        shelf: ShelfKind::Medical,
        doc_kind: DocKind::Medical,
        strength: 2,
    },
    RuleDef {
        id: "medical_weak",
        pattern: r"(?i)\b(?:rx|take[ \t]*\d+|tablet|capsule|twice[ \t]*daily|once[ \t]*daily|as[ \t]*needed)\b",
        shelf: ShelfKind::Medical,
        doc_kind: DocKind::Medical,
        strength: 1,
    },
    // Important / letters
    RuleDef {
        id: "important_tenancy",
        pattern: r"(?i)\b(?:lease[ \t]*agreement|tenancy[ \t]*agreement|rental[ \t]*agreement|contract[ \t]*of[ \t]*lease|letter[ \t]*of[ \t]*rent(?:[ \t]*increase)?|rent[ \t]*increase|rent[ \t]*due|rent[ \t]*payment|notice[ \t]*to[ \t]*vacate|notice[ \t]*of[ \t]*rent(?:[ \t]*increase)?|landlord|lessor|lessee|tenant|kontrata[ \t]*sa[ \t]*upahan|upahan|paupa|nagpapaupa)\b",
        shelf: ShelfKind::Important,
        doc_kind: DocKind::Letter,
        strength: 3,
    },
    RuleDef {
        id: "important_school",
        pattern: r"(?i)\b(?:admission[ \t]*letter|acceptance[ \t]*letter|enrollment[ \t]*letter|school[ \t]*letter|scholarship[ \t]*letter|report[ \t]*card|transcript[ \t]*of[ \t]*records|student[ \t]*record|principal|registrar|tuition[ \t]*fee|matrikula)\b",
        shelf: ShelfKind::Important,
        doc_kind: DocKind::Letter,
        strength: 3,
    },
    RuleDef {
        id: "important_vital",
        pattern: r"(?i)\b(?:certificate[ \t]*of[ \t]*live[ \t]*birth|certificate[ \t]*of[ \t]*birth|live[ \t]*birth(?:[ \t]*certificate)?|birth[ \t]*certificate|marriage[ \t]*certificate|certificate[ \t]*of[ \t]*marriage|diploma|land[ \t]*title|certificate[ \t]*of[ \t]*title|transfer[ \t]*certificate[ \t]*of[ \t]*title|certificate[ \t]*of[ \t]*registration|registration[ \t]*certificate|tct|title[ \t]*deed|policy[ \t]*schedule|tax[ \t]*assessment|tax[ \t]*declaration|notice[ \t]*of[ \t]*assessment|government[ \t]*notice|barangay[ \t]*clearance|business[ \t]*permit|mayor['’]?s?[ \t]*permit|power[ \t]*of[ \t]*attorney|affidavit)\b",
        shelf: ShelfKind::Important,
        doc_kind: DocKind::Letter,
        strength: 3,
    },
    RuleDef {
        id: "important_degree",
        pattern: r"(?i)\b(?:has[ \t]+conferred[ \t]+(?:up)?on|the[ \t]+degree[ \t]+of)\b",
        shelf: ShelfKind::Important,
        doc_kind: DocKind::Letter,
        strength: 3,
    },
    RuleDef {
        id: "important_birth_entry",
        pattern: r"(?i)\bcertified[ \t]+copy[ \t]+of[ \t]+an[ \t]+entry\b",
        shelf: ShelfKind::Important,
        doc_kind: DocKind::Letter,
        strength: 3,
    },
    RuleDef {
        id: "important_insurance_title",
        pattern: r"(?im)^[ \t]*(?:[A-Za-z]+[ \t]+){0,2}insurance[ \t]*(?:policy|certificate)(?:[ \t]*(?:/[ \t]*[A-Za-z][A-Za-z0-9 ]*|schedule))?[ \t]*$",
        shelf: ShelfKind::Important,
        doc_kind: DocKind::Letter,
        strength: 3,
    },
    RuleDef {
        id: "important_legal",
        pattern: r"(?i)\b(?:demand[ \t]*letter|contract|memorandum[ \t]*of[ \t]*agreement|deed[ \t]*of[ \t]*sale|power[ \t]*of[ \t]*attorney)\b",
        shelf: ShelfKind::Important,
        doc_kind: DocKind::Letter,
        strength: 3,
    },
    RuleDef {
        id: "important_school_word",
        pattern: r"(?i)\b(?:school|university|college|academy|student|estudyante|mag-?aaral|paaralan|teacher|guro)\b",
        shelf: ShelfKind::Important,
        doc_kind: DocKind::Letter,
        strength: 2,
    },
    RuleDef {
        id: "important_letter",
        pattern: r"(?i)\b(?:dear[ \t]*(?:sir|madam|mr\.?|ms\.?|mrs\.?|tenant|parent|student|resident)|sincerely|respectfully[ \t]*yours|letter|sulat|liham)\b",
        shelf: ShelfKind::Important,
        doc_kind: DocKind::Letter,
        strength: 2,
    },
];

struct CompiledRule {
    def: &'static RuleDef,
    regex: Regex,
}

static RULES: LazyLock<Vec<CompiledRule>> = LazyLock::new(|| {
    RULE_DEFS
        .iter()
        .map(|def| CompiledRule {
            def,
            regex: Regex::new(def.pattern).expect("rule regex should compile"),
        })
        .collect()
});

/// Stable ids of the fixed rule table, in table order.
pub fn rule_ids() -> Vec<&'static str> {
    RULE_DEFS.iter().map(|rule| rule.id).collect()
}

static PERIOD_COVER_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:period[ \t]*of[ \t]*(?:cover|coverage|insurance|validity)|policy(?:[ \t]*(?:period|term|year|coverage))?|cover(?:age)?(?:[ \t]*period)?|validity(?:[ \t]*period)?|valid[ \t]*from|effective[ \t]*from|term(?:[ \t]*(?:of[ \t]*(?:policy|cover|insurance)|period))?|insurance[ \t]*period|insured[ \t]*period|effective[ \t]*period|zeitraum)\b[ \t]*[:\-]?[ \t]*(?:from[ \t]*)?$")
        .expect("period cover label regex should compile")
});

static MONEY_AMOUNT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:₱|\$|€|£|¥|php\.?|usd|sgd)\s*[0-9][0-9,]*(?:\.[0-9]{1,2})?|\b[0-9]{1,3}(?:,[0-9]{3})+(?:\.[0-9]{1,2})?\b|\b[0-9]+\.[0-9]{2}\b")
        .expect("money amount regex should compile")
});

static RECEIPT_TOTAL_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
            r"(?im)\b(?:total(?:[ \t]*(?:due|amount(?:[ \t]*due)?))?|kabuuan(?:g[ \t]+halaga)?|net[ \t]*amt|to[ \t\r\n]*tal)\b[ \t]*[:=\-]?[ \t\r\n]*(?:(?:aud|cad|nzd|hkd|sgd|usd|php|eur|gbp|jpy|cny|inr|idr|myr|thb|vnd|krw|aed|sar|chf|mxn|brl|zar)\.?[ \t]*)?(?:s\$|p\.?|₱|\$|€|£|¥|r)?[ \t\r\n]*[0-9][0-9,]*(?:\.[0-9]{1,2})?(?:[ \t]*(?:(?:php|usd|sgd|aud|cad|nzd|hkd|eur|gbp|jpy|cny|inr|idr|myr|thb|vnd|krw|aed|sar|chf|mxn|brl|zar)\.?|",
            receipt_money_signs!(),
            r"))?[ \t]*$"
        ))
        .expect("receipt total line regex should compile")
});

static RECEIPT_PAYMENT_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)^[ \t]*(?:(?:gcash|maya|paymaya|paypal|grabpay|visa|mastercard|amex|jcb|tendered|paid|bayad(?:\s+na)?|sukli|e-?wallet|instapay|pesonet|upi|paynow|paylah|gpay|apple[ \t]*pay|google[ \t]*pay)\b|cash\b(?:[ \t]*[:=\-]?[ \t]*[0-9]|$)|change\b(?:[ \t]*[:=\-]?[ \t]*[0-9]|$)|card\b(?:[ \t]*[:=\-]?[ \t]*(?:[0-9]|$))|debit\b(?:[ \t]*[:=\-]?[ \t]*[0-9]|$))")
        .expect("receipt payment line regex should compile")
});

static RECEIPT_DATETIME_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:(?:\d{1,2}[-/.]\d{1,2}[-/.]\d{2,4})|(?:\d{4}[-/.]\d{1,2}[-/.]\d{1,2}))[T \t]+\d{1,2}:\d{2}(?::\d{2})?(?:[ \t]*(?:am|pm))?\b")
        .expect("receipt date time regex should compile")
});

static RECEIPT_TITLE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(RECEIPT_TITLE_PATTERN).expect("receipt title regex should compile")
});

static FOREIGN_RECEIPT_TITLE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(FOREIGN_RECEIPT_TITLE_PATTERN).expect("foreign receipt title regex should compile")
});

fn has_foreign_receipt_title(text: &str) -> bool {
    text.lines()
        .any(|line| FOREIGN_RECEIPT_TITLE_RE.is_match(line.trim()))
}

fn has_receipt_or_invoice_heading(text: &str) -> bool {
    RULES.iter().any(|rule| {
        matches!(
            rule.def.id,
            "receipt_official"
                | "receipt_sales_invoice"
                | "receipt_word"
                | "receipt_title"
                | "receipt_foreign_title"
                | "receipt_broken_title"
        ) && rule.regex.is_match(text)
    })
}

fn has_vat_sales_lines(text: &str) -> bool {
    RULES
        .iter()
        .any(|rule| rule.def.id == "receipt_tax" && rule.regex.is_match(text))
}

static PRESCRIPTION_WORD_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:prescription|reseta)\b").expect("prescription word regex should compile")
});

static STRONG_DEADLINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:due[ \t]*date|payment[ \t]*due(?:[ \t]*date)?|pay[ \t]*by|pay[ \t]*before|payable[ \t]*(?:on|until)|deadline|on[ \t]*or[ \t]*(?:before|after)|no[ \t]*later[ \t]*than|not[ \t]*later[ \t]*than|accept|confirm)\b")
        .expect("strong deadline regex should compile")
});

static DUE_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:due(?:[ \t]*date)?|payment[ \t]*due(?:[ \t]*date)?|pay[ \t]*by|pay[ \t]*before|payable[ \t]*(?:on|until)|on[ \t]*or[ \t]*(?:before|after)|no[ \t]*later[ \t]*than|not[ \t]*later[ \t]*than|deadline|must[ \t]*be[ \t]*paid|settle(?:d)?(?:[ \t]*(?:by|before|on[ \t]*or[ \t]*before))?|accept|confirm|dapat[ \t]*bayaran|bayaran|takdang[ \t]*petsa|huling[ \t]+araw(?:[ \t]+ng[ \t]+pagbabayad)?|magbayad[ \t]+bago(?:[ \t]+o[ \t]+sa)?|bago[ \t]+o[ \t]+sa|vencimiento|échéance|echéance|echeance|zahlbar[ \t]+bis|fällig|faellig|scadenza|vencimento|vervaldatum|jatuh[ \t]+tempo|bayar[ \t]+sebelum|納期限|お支払い期限|支払期限)\b")
        .expect("due label regex should compile")
});

static SECONDARY_DATE_SUFFIX_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:reading|pickup|pick-up|delivery|check-?in|check-?out|completed|completion|arrival|departure|ready[ \t]+for[ \t]+pickup|claim|travel|event|release[- ]by|validity|expiry|expiration|due|payment[ \t]+due|birth|(?:^|[ \t])(?:print|printed|repeat))[ \t]*$")
        .expect("secondary date suffix regex should compile")
});

static PAGE_HEADER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:page\s+\d+\s*(?:of|/)\s*\d+|continued\s+on\s+next\s+page)\b")
        .expect("page header regex should compile")
});

static NON_PAYMENT_TITLE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:quotation|quote|estimate|estimated|estimation|estimates|tantiya|tantya|tantsa|estimasyon|pagtatantiya|proforma(?:[ \t]+invoice)?|pro[ \t]*-?[ \t]*forma|purchase[ \t]+order|porma(?:ng)?(?:[ \t]+ng)?[ \t]+order|order[ \t]+(?:form|sheet|slip)|price[ \t]+list|listahan[ \t]+ng[ \t]+(?:mga[ \t]+)?presyo|talaan[ \t]+ng[ \t]+(?:mga[ \t]+)?presyo|presyuhan|presyo|menu|(?:talaan|listahan)[ \t]+ng[ \t]+(?:mga[ \t]+)?pagkain|delivery[ \t]+(?:note|slip|receipt)|hatid[ \t]+note|packing[ \t]+list|paking[ \t]+list|listahan[ \t]+ng[ \t]+(?:mga[ \t]+)?laman|payslip|pay[ \t]+slip|sweldo|sahod|salary[ \t]+slip|pahayag[ \t]+ng[ \t]+(?:sweldo|sahod)|budget|badyet|plano[ \t]+ng[ \t]+gastos|planong[ \t]+gastos)\b")
        .expect("non-payment title regex should compile")
});

static OWED_PHRASE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:payment[ \t]*(?:due(?:[ \t]*date)?)|minimum[ \t]*amount[ \t]*due|amount[ \t]*due|total[ \t]+due[ \t]+by|due[ \t]+by|instal(?:l)?ment[ \t]+due|settle[ \t]+by|no[ \t]+later[ \t]+than|due[ \t]*date|due[ \t]+on|balance[ \t]*due|unpaid|past[ \t]*due|overdue|pay[ \t]+(?:by|before)|payable(?:[ \t]+(?:on|by|until))?|please[ \t]+pay|must[ \t]+be[ \t]+paid|huling[ \t]+araw(?:[ \t]+ng[ \t]+pagbabayad)?|magbayad[ \t]+bago(?:[ \t]+o[ \t]+sa)?|bago[ \t]+o[ \t]+sa)\b")
        .expect("owed phrase regex should compile")
});

static AMOUNT_OR_DATE_START_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[ \t\r\n]*(?:[:=\-][ \t]*)?(?:(?:[0-9]{1,4}[-/.])?[0-9]{1,2}[-/.][0-9]{1,2}(?:[-/.][0-9]{2,4})?|[0-9]{1,2}(?:st|nd|rd|th)?[ \t]+(?:jan|feb|mar|apr|may|jun|jul|aug|sep|sept|oct|nov|dec)[a-z]*\.?|(?:jan|feb|mar|apr|may|jun|jul|aug|sep|sept|oct|nov|dec)[a-z]*\.?[ \t]+[0-9]{1,2}|[0-9]|₱|\$|€|£|¥)")
        .expect("amount or date start regex should compile")
});

static LEADING_AMOUNT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*[:=\-]?\s*(?:₱|\$|€|£|¥|p\.?|php\.?|usd|sgd|aud|cad|nzd|hkd|eur|gbp|jpy)?\s*([0-9][0-9,]*(?:\.[0-9]{1,2})?)")
        .expect("leading amount regex should compile")
});

static PAID_SIGNAL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)(?:\bpaid\b|\bpayment[ \t]+received\b|^[ \t]*received[ \t]+from\b|\bcash\b[^\r\n]{0,16}[0-9]|\bchange\b[^\r\n]{0,16}[0-9]|\bbayad\b[^\r\n]{0,16}[0-9]|\bsukli\b[^\r\n]{0,16}[0-9]|\b(?:card|visa|mastercard|amex|jcb|debit|credit)\b[^\r\n]{0,24}\bapproved\b|\bbalance(?:[ \t]+due)?[ \t]*[:=\-]?[ \t]*(?:₱|\$|€|£|¥|php\.?|usd|sgd|aud|cad|nzd|hkd|eur|gbp|jpy)?[ \t]*0(?:\.0+)?\b|\bamount[ \t]+due[ \t]*[:=\-]?[ \t]*(?:₱|\$|€|£|¥|php\.?|usd|sgd|aud|cad|nzd|hkd|eur|gbp|jpy)?[ \t]*0(?:\.0+)?\b)")
        .expect("paid signal regex should compile")
});

static MEDICAL_HEADING_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:clinic|hospital|medical[ \t]*center|health[ \t]*center|laboratory|diagnostic|pharmacy|drugstore|botika|dental|dentist|physician|doctor|optometry|imaging|ultrasound|vaccination|pediatric|veterinary)\b")
        .expect("medical heading regex should compile")
});

fn looks_like_priced_item_row(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.len() < 4 {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    const SUMMARY_PREFIXES: &[&str] = &[
        "total",
        "subtotal",
        "sub-total",
        "sub total",
        "kabuuan",
        "net amt",
        "net amount",
        "cash",
        "change",
        "vat",
        "tax",
        "discount",
        "amount",
        "balance",
        "paid",
        "payment",
        "due",
        "date",
        "statement",
        "bill",
        "invoice",
        "receipt",
        "page ",
        "continued",
        "tel",
        "phone",
        "time",
        "promo",
        "offer",
        "valid",
        "terms",
        "note",
        "notes",
        "room:",
        "plan:",
        "customer",
        "account",
        "meter",
        "order",
        "issued",
        "service charge",
        "shipping",
    ];
    if SUMMARY_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix))
    {
        return false;
    }
    let Some(amount) = PRICED_AMOUNT_TOKEN_RE.find(trimmed) else {
        return false;
    };
    trimmed[..amount.start()]
        .chars()
        .any(|ch| ch.is_alphabetic())
}

fn looks_like_statement_title(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("statement of account")
        || lower.starts_with("statement ng account")
        || lower.starts_with("pahayag ng account")
    {
        return true;
    }
    let mut words: Vec<&str> = trimmed.split_whitespace().collect();
    while let Some(last) = words.last() {
        let cleaned = last
            .trim_matches(|ch: char| !ch.is_alphanumeric())
            .to_ascii_lowercase();
        if cleaned.is_empty()
            || cleaned.chars().any(|ch| ch.is_ascii_digit())
            || month_number(&cleaned).is_some()
            || matches!(cleaned.as_str(), "no" | "nr" | "number")
        {
            words.pop();
        } else {
            break;
        }
    }
    if words.is_empty() || words.len() > 7 {
        return false;
    }
    let last = words
        .last()
        .unwrap_or(&"")
        .trim_matches(|ch: char| !ch.is_alphanumeric())
        .to_ascii_lowercase();
    last == "statement" || last == "pahayag"
}

fn title_line_words_ok(line: &str) -> bool {
    const TITLE_WORDS: &str = "quotation quote estimate estimated estimation estimates tantiya tantya tantsa estimasyon pagtatantiya proforma pro forma purchase order porma pormang form sheet slip price list listahan talaan presyo presyuhan menu pagkain delivery note hatid packing paking laman payslip pay sweldo sahod salary pahayag budget badyet plano planong gastos cost repair rental rent service job work auto monthly daily weekly annual total plan dated valid until of the our my your a an for to ng mga sa ni and no nr number invoice receipt";
    let line_lower = line.to_ascii_lowercase();
    for raw in line.split_whitespace() {
        let token = raw.trim_matches(|ch: char| !ch.is_alphanumeric() && ch != '-');
        if token.is_empty() || token.chars().any(|ch| ch.is_ascii_digit()) {
            continue;
        }
        if month_number(token).is_some() {
            continue;
        }
        let lower = token.to_ascii_lowercase();
        if lower == "invoice" && !line_lower.contains("proforma") {
            return false;
        }
        if lower == "receipt" && !line_lower.contains("delivery receipt") {
            return false;
        }
        if !TITLE_WORDS.split_whitespace().any(|word| word == lower) {
            return false;
        }
    }
    true
}

fn line_is_non_payment_title(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() || looks_like_priced_item_row(trimmed) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("pro forma") || lower.starts_with("proforma") {
        return true;
    }
    if trimmed.ends_with('.') {
        return false;
    }
    let word_count = trimmed.split_whitespace().count();
    if word_count > 8 || (looks_like_sentence(trimmed) && word_count > 3) {
        return false;
    }
    if looks_like_statement_title(trimmed) {
        return true;
    }
    if !NON_PAYMENT_TITLE_RE.is_match(trimmed) {
        return false;
    }
    if title_line_words_ok(trimmed) {
        return true;
    }
    store_prefix_from_title_line(trimmed).is_some() && line_ends_with_nonpayment_title(trimmed)
}

fn statement_has_running_balance_table(text: &str) -> bool {
    for line in text.lines() {
        let words: Vec<String> = line
            .split_whitespace()
            .map(|word| {
                word.trim_matches(|ch: char| !ch.is_alphanumeric())
                    .to_ascii_lowercase()
            })
            .filter(|word| !word.is_empty())
            .collect();
        if words.len() < 2 {
            continue;
        }
        let has_balance = words.iter().any(|word| word == "balance" || word == "bal");
        let has_date = words.iter().any(|word| word == "date" || word == "dated");
        let has_detail = words.iter().any(|word| {
            matches!(
                word.as_str(),
                "details"
                    | "detail"
                    | "description"
                    | "particulars"
                    | "transaction"
                    | "transactions"
                    | "deposit"
                    | "deposits"
                    | "withdrawal"
                    | "withdrawals"
                    | "debit"
                    | "credit"
            )
        });
        if has_balance && (has_date || has_detail) {
            return true;
        }
    }
    false
}

fn document_has_non_payment_title(text: &str) -> bool {
    text.lines().any(line_is_non_payment_title)
}

fn document_has_offer_title(text: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim();
        line_is_non_payment_title(trimmed) && NON_PAYMENT_TITLE_RE.is_match(trimmed)
    })
}

fn amount_is_zero(raw: &str) -> bool {
    let cleaned = raw.replace(',', "");
    cleaned
        .parse::<f64>()
        .map(|value| value == 0.0)
        .unwrap_or(false)
}

fn owed_label_in_this_paper(text: &str, found: regex::Match<'_>) -> bool {
    let line_start = text[..found.start()]
        .rfind('\n')
        .map(|index| index + 1)
        .unwrap_or(0);
    let line_end = text[found.start()..]
        .find('\n')
        .map(|offset| found.start() + offset)
        .unwrap_or(text.len());
    let line = &text[line_start..line_end];
    if found.as_str().eq_ignore_ascii_case("no later than") {
        let lower_line = line.to_ascii_lowercase();
        if !["pay", "payment", "settle", "remit"]
            .iter()
            .any(|word| contains_word(&lower_line, word))
        {
            return false;
        }
    }
    let mut remainder = text[found.end()..line_end]
        .trim_start_matches(|ch: char| ch.is_whitespace() || matches!(ch, ':' | '=' | '-' | ','));
    let mut trimmed_words = 0usize;
    while trimmed_words < 6 {
        let Some(word) = remainder.split_whitespace().next() else {
            break;
        };
        let cleaned = word
            .trim_matches(|ch: char| !ch.is_alphanumeric())
            .to_ascii_lowercase();
        if matches!(
            cleaned.as_str(),
            "by" | "before"
                | "on"
                | "at"
                | "until"
                | "til"
                | "due"
                | "date"
                | "is"
                | "the"
                | "balance"
                | "balances"
                | "amount"
                | "total"
                | "fee"
                | "fees"
                | "dues"
                | "charge"
                | "charges"
                | "payment"
                | "payments"
        ) {
            remainder = remainder[word.len()..].trim_start_matches(|ch: char| {
                ch.is_whitespace() || matches!(ch, ':' | '=' | '-' | ',')
            });
            trimmed_words += 1;
        } else {
            break;
        }
    }
    let line_word_count = if line.len() <= 96 {
        line.split_whitespace().count()
    } else {
        usize::MAX
    };
    if remainder
        .trim_matches(|ch: char| ch.is_whitespace() || matches!(ch, '.' | ';' | ':' | ','))
        .is_empty()
    {
        return line_word_count <= 5;
    }
    if LEADING_AMOUNT_RE.captures(remainder).is_some() {
        return true;
    }
    if line_word_count <= 2 {
        return true;
    }
    let first = remainder
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches(|ch: char| !ch.is_alphanumeric());
    first
        .chars()
        .next()
        .map(|ch| ch.is_ascii_digit())
        .unwrap_or(false)
        || month_number(first).is_some()
        || remainder.to_ascii_lowercase().starts_with("zero")
}

fn owed_signals(text: &str) -> (bool, bool) {
    let mut any_owed = false;
    let mut strong_owed = false;
    for found in OWED_PHRASE_RE.find_iter(text) {
        let phrase = found
            .as_str()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();
        if !owed_label_in_this_paper(text, found) {
            continue;
        }
        let needs_target = matches!(
            phrase.as_str(),
            "due by"
                | "total due"
                | "total due by"
                | "instalment due"
                | "installment due"
                | "settle by"
                | "no later than"
        );
        if needs_target && !AMOUNT_OR_DATE_START_RE.is_match(&text[found.end()..]) {
            continue;
        }
        let weak_phrase = (phrase.contains("amount due") && !phrase.contains("minimum"))
            || phrase == "unpaid"
            || phrase == "due on"
            || phrase == "total due";
        if phrase.contains("amount due") || phrase.contains("balance due") {
            let after = &text[found.end()..];
            if let Some(capture) = LEADING_AMOUNT_RE.captures(after) {
                if capture
                    .get(1)
                    .map(|value| amount_is_zero(value.as_str()))
                    .unwrap_or(false)
                {
                    continue;
                }
            }
        }
        any_owed = true;
        if !weak_phrase {
            strong_owed = true;
        }
    }
    (any_owed, strong_owed)
}

fn has_owed_signal(text: &str) -> bool {
    owed_signals(text).0
}

fn has_paid_signal(text: &str) -> bool {
    PAID_SIGNAL_RE.is_match(text)
}

fn medical_heading_present(text: &str) -> bool {
    let mut seen = 0usize;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if looks_like_priced_item_row(trimmed) {
            break;
        }
        seen += 1;
        if seen > 3 {
            break;
        }
        let words: Vec<&str> = trimmed.split_whitespace().collect();
        if trimmed.starts_with('[')
            || trimmed.starts_with('-')
            || trimmed.starts_with('*')
            || trimmed.ends_with('.')
            || trimmed.chars().any(|ch| ch.is_ascii_digit())
            || words.is_empty()
            || words.len() > 8
        {
            continue;
        }
        let first_upper = trimmed
            .chars()
            .next()
            .map(|ch| ch.is_uppercase())
            .unwrap_or(false);
        if !first_upper {
            continue;
        }
        let all_caps = trimmed
            .chars()
            .filter(|ch| ch.is_alphabetic())
            .all(|ch| ch.is_uppercase());
        let heading_case = all_caps
            || words.iter().skip(1).all(|word| {
                word.chars().next().is_some_and(|ch| ch.is_uppercase())
                    || matches!(
                        word.to_ascii_lowercase().as_str(),
                        "of" | "the" | "and" | "&" | "de" | "del" | "la" | "ng" | "sa"
                    )
            });
        if !heading_case {
            continue;
        }
        if MEDICAL_HEADING_RE.is_match(trimmed) {
            return true;
        }
    }
    false
}

fn strip_title_reference(mut line: &str) -> &str {
    loop {
        let trimmed = line.trim_end();
        let Some(last) = trimmed.split_whitespace().last() else {
            return trimmed;
        };
        let cleaned = last.trim_matches(|ch: char| !ch.is_alphanumeric());
        if !cleaned.is_empty() && cleaned.chars().all(|ch| ch.is_ascii_digit()) {
            line = trimmed[..trimmed.len() - last.len()].trim_end();
            continue;
        }
        if matches!(
            last.trim_matches(|ch: char| !ch.is_alphanumeric())
                .to_ascii_lowercase()
                .as_str(),
            "no" | "nr" | "number"
        ) {
            line = trimmed[..trimmed.len() - last.len()].trim_end();
            continue;
        }
        return trimmed;
    }
}

fn title_words_only(prefix: &str) -> bool {
    const TITLE_WORDS: &[&str] = &[
        "official",
        "sales",
        "service",
        "tax",
        "commercial",
        "billing",
        "cash",
        "delivery",
        "acknowledgement",
        "acknowledgment",
        "credit",
        "card",
        "bank",
        "account",
        "e",
        "ticket",
        "eticket",
        "rent",
        "club",
        "dues",
        "estimate",
        "tantiya",
        "menu",
        "talaan",
        "ng",
        "pagkain",
        "payslip",
        "sweldo",
        "order",
        "purchase",
        "proforma",
        "price",
        "list",
        "listahan",
        "presyo",
        "form",
        "slip",
        "note",
        "packing",
        "paking",
        "receipt",
        "resibo",
        "invoice",
        "bill",
        "statement",
        "budget",
        "badyet",
        "quotation",
        "quote",
        "delivery",
        "hatid",
        "photo",
        "copy",
        "original",
        "duplicate",
        "customer",
        "talaan",
        "pagkain",
        "porma",
        "pormang",
        "job",
        "work",
        "district",
        "cooling",
        "heating",
        "conservancy",
        "maintenance",
        "management",
        "facilities",
        "facility",
        "sanitation",
        "waste",
        "sewer",
        "sewerage",
        "street",
        "lighting",
        "association",
        "salary",
        "pay",
        "electricity",
        "electric",
        "power",
        "gas",
        "water",
        "internet",
        "phone",
        "mobile",
        "postpaid",
        "broadband",
        "fiber",
        "utility",
        "tuition",
        "insurance",
        "premium",
        "donation",
        "membership",
        "repair",
        "charge",
        "delivery",
        "sales",
        "service",
        "tax",
        "billing",
        "credit",
        "debit",
        "card",
        "statement",
        "receipt",
        "invoice",
        "bill",
        "order",
        "return",
        "medical",
        "dental",
        "laboratory",
        "lab",
    ];
    for token in prefix.split(|ch: char| !ch.is_alphanumeric()) {
        if token.is_empty() {
            continue;
        }
        if !TITLE_WORDS.contains(&token.to_ascii_lowercase().as_str()) {
            return false;
        }
    }
    true
}

fn prefix_left_is_shop_name(prefix: &str) -> bool {
    let trimmed = prefix.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.ends_with('&') {
        return true;
    }
    let words: Vec<String> = trimmed
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| word.to_ascii_lowercase())
        .collect();
    let Some(last) = words.last() else {
        return false;
    };
    const JOINING: &str = "ni nina ng sa the of for and at";
    if JOINING.split_whitespace().any(|word| word == last) {
        return true;
    }
    const SHOP_WORDS: &str = "shop store tindahan tienda mart market supermarket minimart bakery bakeshop cafe restaurant eatery kusina karinderya salon barber barbershop pharmacy drugstore botika hardware grocery grocer depot outlet hub center centre studio works services service trading supplies supply corner house home stall kiosk sari palengke merkado pamilihan bilihan general local";
    const NOISE_WORDS: &str = "the a an our my your its their this that";
    let mut has_shop_word = false;
    for word in &words {
        if SHOP_WORDS.split_whitespace().any(|item| item == word) {
            has_shop_word = true;
            continue;
        }
        if NOISE_WORDS.split_whitespace().any(|item| item == word) {
            continue;
        }
        if JOINING.split_whitespace().any(|item| item == word) {
            continue;
        }
        return false;
    }
    has_shop_word
}

fn line_ends_with_nonpayment_title(line: &str) -> bool {
    let lower = line.trim().to_ascii_lowercase();
    let phrases = [
        "purchase order",
        "order form",
        "order slip",
        "price list",
        "delivery note",
        "delivery slip",
        "delivery receipt",
        "packing list",
        "pay slip",
        "pahayag ng sweldo",
        "pahayag ng sahod",
        "listahan ng presyo",
        "talaan ng presyo",
        "talaan ng pagkain",
        "pormang order",
        "porma ng order",
        "quotation",
        "estimate",
        "proforma",
        "pro forma",
        "menu",
        "budget",
        "badyet",
        "sweldo",
        "sahod",
        "tantiya",
        "tantya",
        "presyo",
        "presyuhan",
        "quote",
    ];
    for suffix in phrases {
        if lower.len() > suffix.len()
            && lower.ends_with(suffix)
            && lower[..lower.len() - suffix.len()]
                .chars()
                .next_back()
                .map(|ch| !ch.is_alphanumeric())
                .unwrap_or(false)
        {
            return true;
        }
    }
    false
}

fn store_prefix_from_title_line(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() || !trimmed.is_ascii() {
        return None;
    }
    if line_is_non_store_line(trimmed) {
        return None;
    }
    let without_reference = strip_title_reference(trimmed);
    let lower = without_reference.to_ascii_lowercase();
    const TITLE_SUFFIXES: &[&str] = &[
        "credit card statement",
        "card statement",
        "bank statement",
        "account statement",
        "billing statement",
        "statement of account",
        "order receipt",
        "sales receipt",
        "service receipt",
        "delivery receipt",
        "official receipt",
        "sales invoice",
        "service invoice",
        "tax invoice",
        "proforma invoice",
        "purchase order",
        "order form",
        "order slip",
        "price list",
        "delivery note",
        "delivery slip",
        "packing list",
        "listahan ng presyo",
        "talaan ng presyo",
        "talaan ng pagkain",
        "pormang order",
        "porma ng order",
        "payslip",
        "pay slip",
        "quotation",
        "estimate",
        "proforma",
        "credit card",
        "statement",
        "receipt",
        "resibo",
        "invoice",
        "menu",
        "budget",
        "badyet",
        "sweldo",
        "tantiya",
        "bill",
    ];
    if TITLE_SUFFIXES.contains(&lower.trim()) {
        return None;
    }
    for suffix in TITLE_SUFFIXES {
        if lower.len() <= suffix.len() || !lower.ends_with(suffix) {
            continue;
        }
        let boundary = lower.len() - suffix.len();
        let before = lower[..boundary].chars().next_back();
        if before.map(|ch| ch.is_alphanumeric()).unwrap_or(false) {
            continue;
        }
        let mut prefix = without_reference[..boundary].trim();
        if prefix_left_is_shop_name(prefix) {
            return None;
        }
        const NOISE: &[&str] = &[
            "our", "the", "this", "a", "an", "my", "your", "its", "their",
        ];
        while let Some(last) = prefix.split_whitespace().last() {
            let cleaned = last
                .trim_matches(|ch: char| !ch.is_alphanumeric())
                .to_ascii_lowercase();
            if NOISE.contains(&cleaned.as_str()) {
                prefix = prefix[..prefix.len() - last.len()].trim_end();
            } else {
                break;
            }
        }
        let prefix_first = prefix
            .split_whitespace()
            .next()
            .map(|word| {
                word.trim_matches(|ch: char| !ch.is_alphanumeric())
                    .to_ascii_lowercase()
            })
            .unwrap_or_default();
        if prefix_first == "your" || line_is_non_store_line(prefix) {
            return None;
        }
        if prefix.split_whitespace().count() >= 2
            && prefix.chars().filter(|ch| ch.is_alphabetic()).count() >= 2
            && !title_words_only(prefix)
        {
            return Some(prefix.to_string());
        }
    }
    None
}

fn strip_item_lines(text: &str) -> Cow<'_, str> {
    let mut changed = false;
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        if looks_like_priced_item_row(line) {
            changed = true;
        } else {
            out.push_str(line);
        }
    }
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(text)
    }
}

fn looks_like_receipt_total_signal(text: &str) -> bool {
    if RECEIPT_TOTAL_LINE_RE.is_match(text) {
        return true;
    }
    for line in text.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        let Some(rest) = lower.strip_prefix("amount") else {
            continue;
        };
        let rest = rest.trim_start_matches(|ch: char| {
            ch == ':' || ch == '=' || ch == '-' || ch.is_whitespace()
        });
        if rest.starts_with("due")
            || rest.starts_with("payable")
            || rest.starts_with("unpaid")
            || rest.starts_with("outstanding")
            || rest.starts_with("owed")
        {
            continue;
        }
        if trimmed.chars().any(|ch| ch.is_ascii_digit()) {
            return true;
        }
    }
    false
}

fn line_has_bare_sale_price(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.len() < 4 || looks_like_address_line(trimmed) || line_is_mostly_date(trimmed) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let first = lower
        .split(|ch: char| !ch.is_alphanumeric())
        .find(|word| !word.is_empty())
        .unwrap_or("");
    if matches!(
        first,
        "total"
            | "subtotal"
            | "sub"
            | "sub-total"
            | "vatable"
            | "sales"
            | "exempt"
            | "gst"
            | "cgst"
            | "sgst"
            | "igst"
            | "grand"
            | "gross"
            | "amt"
            | "round"
            | "off"
            | "tendered"
            | "kabuuan"
            | "net"
            | "cash"
            | "change"
            | "vat"
            | "tax"
            | "discount"
            | "amount"
            | "balance"
            | "paid"
            | "payment"
            | "instalment"
            | "installment"
            | "payable"
            | "remaining"
            | "outstanding"
            | "due"
            | "date"
            | "tel"
            | "phone"
            | "time"
            | "receipt"
            | "invoice"
            | "order"
            | "customer"
            | "address"
    ) {
        return false;
    }
    let Some(last) = trimmed.split_whitespace().last() else {
        return false;
    };
    let cleaned = last.trim_matches(|ch: char| !ch.is_alphanumeric());
    if cleaned.is_empty()
        || cleaned.chars().count() > 7
        || !cleaned
            .chars()
            .all(|ch| ch.is_ascii_digit() || matches!(ch, 'O' | 'o' | 'l' | 'I'))
        || !cleaned.chars().any(|ch| ch.is_ascii_digit())
    {
        return false;
    }
    let Some(before) = trimmed.strip_suffix(last) else {
        return false;
    };
    before.chars().any(|ch| ch.is_alphabetic())
}

fn looks_like_till_receipt(text: &str, context: &SummaryContext) -> bool {
    let has_total = looks_like_receipt_total_signal(text);
    let has_payment = RECEIPT_PAYMENT_LINE_RE.is_match(text);
    if !has_total && !has_payment {
        return false;
    }
    let table_layout = has_item_table_header(text);
    let mut has_priced_item = false;
    let mut has_quantity_or_currency = false;
    for (index, line) in text.lines().enumerate() {
        if looks_like_priced_item_row(line) {
            has_priced_item = true;
            if let PricedLineOutcome::Product(_, true) = priced_line_outcome(line, context, index) {
                has_quantity_or_currency = true;
            }
            continue;
        }
        if table_layout && price_only_line(line) {
            has_priced_item = true;
            has_quantity_or_currency = true;
            continue;
        }
        if line_has_bare_sale_price(line) {
            has_priced_item = true;
        }
    }
    if !(has_priced_item || (has_payment && MONEY_AMOUNT_RE.is_match(text))) {
        return false;
    }
    if has_payment || has_quantity_or_currency {
        return true;
    }
    if has_total {
        return RECEIPT_DATETIME_RE.is_match(text)
            || ISO_DATE_RE.is_match(text)
            || NUMERIC_DATE_RE.is_match(text)
            || DAY_MONTH_YEAR_RE.is_match(text)
            || MONTH_DAY_YEAR_RE.is_match(text);
    }
    false
}

fn match_shelf_rules(
    text: &str,
    filename: &str,
    summary_context: &SummaryContext,
) -> (Option<ShelfKind>, DocKind, bool) {
    let rules_text_owned = strip_item_lines(text);
    let rules_text = rules_text_owned.as_ref();
    let filename_rules = normalize_for_rules(filename);
    let has_money = MONEY_AMOUNT_RE.is_match(text) || MONEY_AMOUNT_RE.is_match(&filename_rules);
    let mut scores: Vec<ShelfScore> = crate::paths::shelves()
        .into_iter()
        .map(|shelf| ShelfScore {
            shelf,
            best: 0,
            matched_rules: 0,
            first_rule: usize::MAX,
            doc_kind: shelf_doc_kind(shelf),
            kind_strength: 0,
        })
        .collect();
    let mut any_match = false;
    let mut shared_statement = false;
    let mut bills_strong_other = false;
    let paid_signal = has_paid_signal(text);
    let tender_signal = RECEIPT_PAYMENT_LINE_RE.is_match(text);
    let non_payment_doc = document_has_non_payment_title(text) && !paid_signal;
    let payslip_title = text
        .lines()
        .any(|line| PAYSLIP_TITLE_RE.is_match(line.trim()));
    let (mut owed_signal, mut strong_owed_signal) = owed_signals(text);
    let lower_text = text.to_ascii_lowercase();
    let cert_registration_lto = lower_text.contains("certificate of registration")
        && (lower_text.contains("land transportation office") || contains_word(&lower_text, "lto"));
    let has_amount_phrase = lower_text.contains("amount due")
        || lower_text.contains("payment due")
        || lower_text.contains("due on")
        || lower_text.contains("balance due")
        || lower_text.contains("unpaid")
        || lower_text.contains("past due")
        || lower_text.contains("overdue")
        || lower_text.contains("pay by")
        || lower_text.contains("pay before")
        || lower_text.contains("payable");
    if !has_money && !has_amount_phrase {
        owed_signal = false;
        strong_owed_signal = false;
    }
    if (paid_signal || tender_signal) && !strong_owed_signal {
        owed_signal = false;
    }
    let till_receipt = looks_like_till_receipt(text, summary_context);
    let receipt_evident = till_receipt || RECEIPT_TITLE_RE.is_match(rules_text);
    let sales_evidence = !non_payment_doc
        && (has_receipt_or_invoice_heading(rules_text)
            || till_receipt
            || has_vat_sales_lines(text));
    let mentions_invoice = lower_text.contains("invoice");

    for (index, rule) in RULES.iter().enumerate() {
        if payslip_title && rule.def.shelf == ShelfKind::Ids {
            continue;
        }
        if sales_evidence && matches!(rule.def.id, "id_government" | "id_medium" | "id_weak") {
            continue;
        }
        if cert_registration_lto && rule.def.id == "id_drivers_license" {
            continue;
        }
        if rule.def.shelf == ShelfKind::Receipts
            && (non_payment_doc || strong_owed_signal || (owed_signal && rule.def.strength < 3))
        {
            continue;
        }
        if !has_money
            && matches!(
                rule.def.id,
                "receipt_thanks" | "receipt_cashier" | "receipt_filipino"
            )
        {
            continue;
        }
        if rule.def.id == "receipt_title" && PRESCRIPTION_WORD_RE.is_match(rules_text) {
            continue;
        }
        if rule.def.id == "warranty_booklet" && receipt_evident {
            continue;
        }
        if rule.def.id == "bill_statement_shared"
            && statement_has_running_balance_table(text)
            && !has_amount_phrase
            && !owed_signal
        {
            continue;
        }
        if !(rule.regex.is_match(rules_text) || rule.regex.is_match(&filename_rules)) {
            continue;
        }
        any_match = true;
        if rule.def.id == "bill_statement_shared" {
            shared_statement = true;
        }
        if rule.def.shelf == ShelfKind::Bills
            && rule.def.strength >= 3
            && rule.def.id != "bill_statement_shared"
        {
            bills_strong_other = true;
        }
        let Some(entry) = scores
            .iter_mut()
            .find(|entry| entry.shelf == rule.def.shelf)
        else {
            continue;
        };
        entry.best = entry.best.max(rule.def.strength);
        entry.matched_rules = entry.matched_rules.saturating_add(1);
        entry.first_rule = entry.first_rule.min(index);
        if rule.def.strength > entry.kind_strength {
            entry.kind_strength = rule.def.strength;
            entry.doc_kind = rule.def.doc_kind;
        }
    }

    if till_receipt && !non_payment_doc && !owed_signal {
        if let Some(entry) = scores
            .iter_mut()
            .find(|entry| entry.shelf == ShelfKind::Receipts)
        {
            entry.best = entry.best.max(2);
            entry.matched_rules = entry.matched_rules.saturating_add(2);
            if entry.kind_strength < 2 {
                entry.kind_strength = 2;
                entry.doc_kind = DocKind::Receipt;
            }
        }
        any_match = true;
    }

    if paid_signal && !owed_signal && !non_payment_doc && mentions_invoice {
        if let Some(entry) = scores
            .iter_mut()
            .find(|entry| entry.shelf == ShelfKind::Receipts)
        {
            entry.best = entry.best.max(3);
            entry.matched_rules = entry.matched_rules.saturating_add(2);
            if entry.kind_strength < 3 {
                entry.kind_strength = 3;
                entry.doc_kind = DocKind::Receipt;
            }
        }
        any_match = true;
    }

    if medical_heading_present(text)
        && !owed_signal
        && !receipt_evident
        && !scores
            .iter()
            .any(|entry| entry.shelf != ShelfKind::Medical && entry.best >= 3)
    {
        if let Some(entry) = scores
            .iter_mut()
            .find(|entry| entry.shelf == ShelfKind::Medical && entry.best == 2)
        {
            entry.best = 3;
            entry.kind_strength = 3;
            entry.doc_kind = DocKind::Medical;
            entry.matched_rules = entry.matched_rules.saturating_add(2);
            any_match = true;
        }
    }

    let medical_best = scores
        .iter()
        .find(|entry| entry.shelf == ShelfKind::Medical)
        .map(|entry| entry.best)
        .unwrap_or(0);
    if shared_statement && medical_best >= 2 && !bills_strong_other && medical_heading_present(text)
    {
        // A clinic or hospital statement of account belongs in Medical unless
        // another bill rule names the utility or account type.
        return (Some(ShelfKind::Medical), DocKind::Medical, false);
    }

    if owed_signal {
        let strong_non_bill = scores.iter().any(|entry| {
            !matches!(entry.shelf, ShelfKind::Bills | ShelfKind::Receipts) && entry.best >= 3
        });
        if !strong_non_bill {
            let keep_receipt = !strong_owed_signal
                && lower_text.contains("sales invoice")
                && scores
                    .iter()
                    .find(|entry| entry.shelf == ShelfKind::Receipts)
                    .map(|entry| entry.best >= 3)
                    .unwrap_or(false);
            if !keep_receipt {
                return (Some(ShelfKind::Bills), DocKind::Bill, false);
            }
        }
    }

    let mut candidates: Vec<&ShelfScore> = scores
        .iter()
        .filter(|entry| entry.best >= 3 || entry.matched_rules >= 2)
        .collect();
    candidates.sort_by(|a, b| {
        b.best
            .cmp(&a.best)
            .then_with(|| b.matched_rules.cmp(&a.matched_rules))
            .then_with(|| a.first_rule.cmp(&b.first_rule))
    });

    let Some(top) = candidates.first() else {
        return (None, DocKind::Unknown, any_match);
    };

    let receipt_strong = candidates
        .iter()
        .any(|entry| entry.shelf == ShelfKind::Receipts && entry.best >= 3);
    if receipt_strong
        && RECEIPT_TITLE_RE.is_match(rules_text)
        && (paid_signal || tender_signal)
        && candidates
            .iter()
            .any(|entry| entry.shelf != ShelfKind::Receipts && entry.best >= 3)
    {
        return (Some(ShelfKind::Receipts), DocKind::Receipt, false);
    }

    if let Some(second) = candidates.get(1) {
        let top_strong = top.best >= 3;
        let second_strong = second.best >= 3;
        if top_strong && second_strong {
            return (None, DocKind::Unknown, true);
        }
        if !top_strong && !second_strong {
            return (None, DocKind::Unknown, true);
        }
    }

    (Some(top.shelf), top.doc_kind, false)
}

struct ShelfScore {
    shelf: ShelfKind,
    best: u8,
    matched_rules: u16,
    first_rule: usize,
    doc_kind: DocKind,
    kind_strength: u8,
}

fn shelf_doc_kind(shelf: ShelfKind) -> DocKind {
    match shelf {
        ShelfKind::Receipts => DocKind::Receipt,
        ShelfKind::Warranties => DocKind::Warranty,
        ShelfKind::Bills => DocKind::Bill,
        ShelfKind::Ids => DocKind::Id,
        ShelfKind::Medical => DocKind::Medical,
        ShelfKind::Important => DocKind::Letter,
    }
}

fn fix_money_token(token: &str) -> Option<String> {
    let (whole, frac) = token.rsplit_once('.')?;
    if frac.len() != 2
        || !frac
            .chars()
            .all(|ch| ch.is_ascii_digit() || matches!(ch, 'O' | 'o' | 'l' | 'I'))
    {
        return None;
    }
    if !whole
        .chars()
        .all(|ch| ch.is_ascii_digit() || matches!(ch, 'O' | 'o' | 'l' | 'I') || ch == ',')
    {
        return None;
    }
    if !whole.chars().any(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let mut out = String::with_capacity(token.len());
    let mut changed = false;
    for ch in token.chars() {
        let mapped = match ch {
            'O' | 'o' => Some('0'),
            'l' | 'I' => Some('1'),
            _ => None,
        };
        if let Some(mapped) = mapped {
            out.push(mapped);
            changed = true;
        } else {
            out.push(ch);
        }
    }
    if changed {
        Some(out)
    } else {
        None
    }
}

fn fix_ocr_token(token: &str) -> Option<String> {
    if let Some(fixed) = fix_money_token(token) {
        return Some(fixed);
    }
    let mut letters = 0usize;
    let mut digits = 0usize;
    let mut uppercase = 0usize;
    let mut lowercase = 0usize;
    let mut only_zero_one = true;
    let mut lower_lookalike = false;
    for ch in token.chars() {
        if ch.is_alphabetic() {
            letters += 1;
            if ch.is_uppercase() {
                uppercase += 1;
            }
            if ch.is_lowercase() {
                lowercase += 1;
                if ch != 'l' {
                    lower_lookalike = true;
                }
            }
        } else if ch.is_numeric() {
            digits += 1;
            if ch != '0' && ch != '1' {
                only_zero_one = false;
            }
        } else {
            return None;
        }
    }
    if letters == 0 {
        return None;
    }
    let mut out = String::with_capacity(token.len());
    let mut changed = false;
    let short_zero_token =
        digits == 1 && letters == 2 && token.chars().count() == 3 && token.contains('0');
    if digits > 0 && (letters >= 3 || short_zero_token) && digits * 2 <= letters && only_zero_one {
        let has_lower = lowercase > 0;
        let mut previous_alpha: Option<char> = None;
        for ch in token.chars() {
            let mapped = match ch {
                '0' => Some(if has_lower { 'o' } else { 'O' }),
                '1' => {
                    let prev_vowel = previous_alpha
                        .map(|prev| {
                            matches!(prev.to_ascii_lowercase(), 'a' | 'e' | 'i' | 'o' | 'u')
                        })
                        .unwrap_or(false);
                    if prev_vowel {
                        Some(if has_lower { 'l' } else { 'L' })
                    } else {
                        Some(if has_lower { 'i' } else { 'I' })
                    }
                }
                _ => None,
            };
            if let Some(mapped) = mapped {
                out.push(mapped);
                changed = true;
            } else {
                out.push(ch);
                if ch.is_alphabetic() {
                    previous_alpha = Some(ch);
                }
            }
        }
    } else if digits == 0
        && uppercase >= 2
        && lowercase > 0
        && !lower_lookalike
        && token.chars().any(|ch| ch == 'l')
    {
        for ch in token.chars() {
            if ch == 'l' {
                out.push('I');
                changed = true;
            } else {
                out.push(ch);
            }
        }
    } else {
        return None;
    }
    if changed {
        Some(out)
    } else {
        None
    }
}

fn fix_ocr_confusables(input: &str) -> Cow<'_, str> {
    let mut out: Option<String> = None;
    let mut start = 0usize;
    let push_fixed = |out: &mut Option<String>, input: &str, start: usize, end: usize| {
        let token = &input[start..end];
        if token.is_empty() {
            return;
        }
        let fixed = fix_ocr_token(token);
        match out {
            Some(buffer) => buffer.push_str(fixed.as_deref().unwrap_or(token)),
            None => {
                if let Some(fixed) = fixed {
                    let mut buffer = String::with_capacity(input.len());
                    buffer.push_str(&input[..start]);
                    buffer.push_str(&fixed);
                    *out = Some(buffer);
                }
            }
        }
    };
    for (index, ch) in input.char_indices() {
        let inner_numeric_sep = matches!(ch, '.' | ',')
            && index > start
            && input[start..index]
                .chars()
                .last()
                .is_some_and(|prev| prev.is_ascii_digit() || matches!(prev, 'O' | 'o' | 'l' | 'I'))
            && input[index + ch.len_utf8()..]
                .chars()
                .next()
                .is_some_and(|next| next.is_ascii_digit() || matches!(next, 'O' | 'o' | 'l' | 'I'));
        if ch.is_alphanumeric() || inner_numeric_sep {
            continue;
        }
        if index > start {
            push_fixed(&mut out, input, start, index);
        }
        if let Some(buffer) = out.as_mut() {
            buffer.push(ch);
        }
        start = index + ch.len_utf8();
    }
    if start < input.len() {
        push_fixed(&mut out, input, start, input.len());
    }
    match out {
        Some(buffer) => Cow::Owned(buffer),
        None => Cow::Borrowed(input),
    }
}

fn normalize_for_rules(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if ch.is_alphanumeric() || ch == '\'' || ch == '’' {
            out.push(ch);
        } else {
            out.push(' ');
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Date extraction
// ---------------------------------------------------------------------------

const MONTH_NAMES: &str = "january|february|march|april|may|june|july|august|september|october|november|december|janvier|février|mars|avril|mai|juin|juillet|août|septembre|octobre|novembre|décembre|enero|febrero|marzo|abril|mayo|junio|julio|agosto|septiembre|octubre|noviembre|diciembre|januar|februar|märz|juni|juli|oktober|dezember|gennaio|febbraio|aprile|maggio|giugno|luglio|settembre|ottobre|dicembre|janeiro|fevereiro|março|maio|junho|julho|setembro|outubro|novembro|dezembro|januari|februari|maart|mei|augustus|maret|mac|julai|agustus|ogos|disember|desember|marso|pebrero|hunyo|hulyo|setyembre|oktubre|nobyembre|disyembre|ene|peb|abr|hun|hul|ago|set|okt|nob|dis|jan|feb|mar|apr|jun|jul|aug|sep|sept|oct|nov|dec|stycznia|styczeń|lutego|luty|marca|marzec|kwietnia|kwiecień|maja|maj|czerwca|czerwiec|lipca|lipiec|sierpnia|sierpień|września|wrzesień|października|październik|listopada|listopad|grudnia|grudzień|marts|มกราคม|กุมภาพันธ์|มีนาคม|เมษายน|พฤษภาคม|มิถุนายน|กรกฎาคม|สิงหาคม|กันยายน|ตุลาคม|พฤศจิกายน|ธันวาคม";

static WRAP_DAY_MONTH_END_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)(?:^|[^0-9A-Za-z])(?:ika[- ]?)?(?P<d>[0-9OoIl]{{1,2}})(?:st|nd|rd|th)?[ \t,._-]+(?:day[ \t]+of[ \t]+)?(?:of[ \t]+|de[ \t]+|ng[ \t]+)?(?P<mon>{MONTH_NAMES})\b\.?[ \t]*$"
    ))
    .expect("wrapped day month suffix regex should compile")
});

static WRAP_MONTH_DAY_END_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\b(?P<mon>{MONTH_NAMES})\b\.?[ \t,._-]+(?P<d>[0-9OoIl]{{1,2}})(?:st|nd|rd|th)?[ \t,]*$"
    ))
    .expect("wrapped month day suffix regex should compile")
});

static WRAP_DAY_SUFFIX_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[^0-9A-Za-z.])(?P<d>[0-9OoIl]{1,2})(?:st|nd|rd|th)?[ \t:.,-]*$")
        .expect("wrapped day suffix regex should compile")
});

static WRAP_MONTH_SUFFIX_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)(?:^|[^A-Za-z])(?P<mon>{MONTH_NAMES})\b\.?[ \t:.,-]*$"
    ))
    .expect("wrapped month suffix regex should compile")
});

static WRAP_DAY_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[ \t]*(?P<d>[0-9OoIl]{1,2})(?:st|nd|rd|th)?[ \t]*$")
        .expect("wrapped day line regex should compile")
});

static WRAP_MONTH_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"(?i)^[ \t]*(?P<mon>{MONTH_NAMES})\b\.?[ \t]*$"))
        .expect("wrapped month line regex should compile")
});

static WRAP_YEAR_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[ \t]*(?P<y>[12][0-9OoIl]{3})\.?[ \t]*$")
        .expect("wrapped year line regex should compile")
});

static WRAP_MONTH_YEAR_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)^[ \t]*(?P<mon>{MONTH_NAMES})\b\.?[ \t,._-]+(?P<y>[12][0-9OoIl]{{3}})\.?[ \t]*$"
    ))
    .expect("wrapped month year line regex should compile")
});

static WRAP_DAY_YEAR_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[ \t]*(?P<d>[0-9OoIl]{1,2})(?:st|nd|rd|th)?[ \t,._-]+(?P<y>[12][0-9OoIl]{3})\.?[ \t]*$")
        .expect("wrapped day year line regex should compile")
});

static WRAP_LABEL_HINT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:due|date|petsa|bayad|bayar\w*|payment|pay|paid|before|bago|by|until|hanggang|expir\w*|valid|coverage|cover|ends?|purchase\w*|bought|issued?|statement|bill|invoice|receipt|born|birth|takdang|dapat|settle|deadline|renew\w*|accept|confirm)\b")
        .expect("wrapped date label hint regex should compile")
});

fn wrapped_date_from_caps(
    day: Option<regex::Match<'_>>,
    month: Option<regex::Match<'_>>,
    year: Option<regex::Match<'_>>,
) -> Option<NaiveDate> {
    let month = month_number(month?.as_str())?;
    let day = parse_digits(day)?;
    let year = parse_fixed_year(year)?;
    valid_date(year, month, day)
}

fn day_only_left_caps(left: &str) -> Option<u32> {
    if let Some(caps) = WRAP_DAY_LINE_RE.captures(left) {
        return parse_digits(caps.name("d"));
    }
    let caps = WRAP_DAY_SUFFIX_RE.captures(left)?;
    let whole = caps.get(0)?;
    let prefix = left[..whole.start()].trim();
    if prefix.is_empty()
        || prefix.chars().any(|ch| ch.is_ascii_digit())
        || !WRAP_LABEL_HINT_RE.is_match(prefix)
    {
        return None;
    }
    parse_digits(caps.name("d"))
}

fn month_only_left_caps(left: &str) -> Option<u32> {
    if let Some(caps) = WRAP_MONTH_LINE_RE.captures(left) {
        return month_number(caps.name("mon")?.as_str());
    }
    let caps = WRAP_MONTH_SUFFIX_RE.captures(left)?;
    let whole = caps.get(0)?;
    let prefix = left[..whole.start()].trim();
    if prefix.is_empty()
        || prefix.chars().any(|ch| ch.is_ascii_digit())
        || !WRAP_LABEL_HINT_RE.is_match(prefix)
    {
        return None;
    }
    month_number(caps.name("mon")?.as_str())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JoinedDateKind {
    Birth,
    DueOrExpiry,
    Plain,
}

fn joined_date_kind(context: &str) -> JoinedDateKind {
    let mut kind = JoinedDateKind::Plain;
    let mut best_end = 0usize;
    for found in BIRTH_LABEL_RE.find_iter(context) {
        if found.end() > best_end {
            kind = JoinedDateKind::Birth;
            best_end = found.end();
        }
    }
    for regex in [&EXPIRY_LABEL_RE, &DUE_LABEL_RE, &STRONG_DEADLINE_RE] {
        for found in regex.find_iter(context) {
            if found.end() > best_end {
                kind = JoinedDateKind::DueOrExpiry;
                best_end = found.end();
            }
        }
    }
    kind
}

fn joined_year_is_reasonable(
    year: i32,
    context: &str,
    reference_min: i32,
    reference_max: i32,
) -> bool {
    match joined_date_kind(context) {
        JoinedDateKind::Birth => year <= reference_max + 1,
        JoinedDateKind::DueOrExpiry | JoinedDateKind::Plain => {
            year >= reference_min - 2 && year <= reference_max + 20
        }
    }
}

fn date_suffix_prefix_ok(left: &str, caps: &regex::Captures<'_>) -> bool {
    let Some(whole) = caps.get(0) else {
        return false;
    };
    let prefix = left[..whole.start()].trim();
    if prefix.is_empty() {
        return true;
    }
    !prefix.chars().any(|ch| ch.is_ascii_digit()) && WRAP_LABEL_HINT_RE.is_match(prefix)
}

fn try_join_date_pair(
    left: &str,
    right: &str,
    context: &str,
    reference_min: i32,
    reference_max: i32,
) -> Option<String> {
    let left = left.trim_end();
    let right = right.trim();
    if left.is_empty() || right.is_empty() {
        return None;
    }
    if let Some(year_caps) = WRAP_YEAR_LINE_RE.captures(right) {
        let year = parse_fixed_year(year_caps.name("y"))?;
        if !joined_year_is_reasonable(year, context, reference_min, reference_max) {
            return None;
        }
        if let Some(caps) = WRAP_DAY_MONTH_END_RE.captures(left) {
            if !date_suffix_prefix_ok(left, &caps) {
                return None;
            }
            if wrapped_date_from_caps(caps.name("d"), caps.name("mon"), year_caps.name("y"))
                .is_some()
            {
                return Some(format!("{left} {right}"));
            }
        }
        if let Some(caps) = WRAP_MONTH_DAY_END_RE.captures(left) {
            if !date_suffix_prefix_ok(left, &caps) {
                return None;
            }
            if wrapped_date_from_caps(caps.name("d"), caps.name("mon"), year_caps.name("y"))
                .is_some()
            {
                return Some(format!("{left} {right}"));
            }
        }
        return None;
    }
    if let Some(right_caps) = WRAP_MONTH_YEAR_LINE_RE.captures(right) {
        if let Some(day) = day_only_left_caps(left) {
            let month = right_caps
                .name("mon")
                .and_then(|m| month_number(m.as_str()));
            let year = parse_fixed_year(right_caps.name("y"));
            if let (Some(month), Some(year)) = (month, year) {
                if joined_year_is_reasonable(year, context, reference_min, reference_max)
                    && valid_date(year, month, day).is_some()
                {
                    return Some(format!("{left} {right}"));
                }
            }
        }
    }
    if let Some(right_caps) = WRAP_DAY_YEAR_LINE_RE.captures(right) {
        if let Some(month) = month_only_left_caps(left) {
            let day = parse_digits(right_caps.name("d"));
            let year = parse_fixed_year(right_caps.name("y"));
            if let (Some(day), Some(year)) = (day, year) {
                if joined_year_is_reasonable(year, context, reference_min, reference_max)
                    && valid_date(year, month, day).is_some()
                {
                    return Some(format!("{left} {right}"));
                }
            }
        }
    }
    None
}

fn try_join_date_triple(
    left: &str,
    middle: &str,
    right: &str,
    context: &str,
    reference_min: i32,
    reference_max: i32,
) -> Option<String> {
    let left = left.trim();
    let middle = middle.trim();
    let right = right.trim();
    if left.is_empty() || middle.is_empty() || right.is_empty() {
        return None;
    }
    if let (Some(day), Some(month_caps), Some(year_caps)) = (
        day_only_left_caps(left),
        WRAP_MONTH_LINE_RE.captures(middle),
        WRAP_YEAR_LINE_RE.captures(right),
    ) {
        let month = month_caps
            .name("mon")
            .and_then(|m| month_number(m.as_str()));
        let year = parse_fixed_year(year_caps.name("y"));
        if let (Some(month), Some(year)) = (month, year) {
            if joined_year_is_reasonable(year, context, reference_min, reference_max)
                && valid_date(year, month, day).is_some()
            {
                return Some(format!("{left} {middle} {right}"));
            }
        }
    }
    if let (Some(month), Some(day_caps), Some(year_caps)) = (
        month_only_left_caps(left),
        WRAP_DAY_LINE_RE.captures(middle),
        WRAP_YEAR_LINE_RE.captures(right),
    ) {
        let day = parse_digits(day_caps.name("d"));
        let year = parse_fixed_year(year_caps.name("y"));
        if let (Some(day), Some(year)) = (day, year) {
            if joined_year_is_reasonable(year, context, reference_min, reference_max)
                && valid_date(year, month, day).is_some()
            {
                return Some(format!("{left} {middle} {right}"));
            }
        }
    }
    None
}

fn date_reference_years(text: &str, today: NaiveDate) -> (i32, i32) {
    let mut min = today.year();
    let mut max = today.year();
    let mut add = |year: i32| {
        if (1900..=2100).contains(&year) {
            min = min.min(year);
            max = max.max(year);
        }
    };
    for caps in ISO_DATE_RE.captures_iter(text) {
        if let Some(year) = parse_fixed_year(caps.name("y")) {
            add(year);
        }
    }
    for caps in NUMERIC_DATE_RE.captures_iter(text) {
        if let Some(year) = parse_fixed_year(caps.name("y")) {
            add(year);
        }
    }
    for caps in DAY_MONTH_YEAR_RE.captures_iter(text) {
        if let Some(year) = parse_fixed_year(caps.name("y")) {
            add(year);
        }
    }
    for caps in MONTH_DAY_YEAR_RE.captures_iter(text) {
        if let Some(year) = parse_fixed_year(caps.name("y")) {
            add(year);
        }
    }
    for caps in COMPACT_DAY_MONTH_YEAR_RE.captures_iter(text) {
        if let Some(year) = parse_fixed_year(caps.name("y")) {
            add(year);
        }
    }
    for caps in MONTH_YEAR_RE.captures_iter(text) {
        if let Some(year) = parse_fixed_year(caps.name("y")) {
            add(year);
        }
    }
    (min, max)
}

fn numeric_date_fragment(left: &str, right: &str) -> bool {
    let left = left.trim();
    let right = right.trim();
    if left.is_empty()
        || right.is_empty()
        || !left
            .chars()
            .all(|ch| ch.is_ascii_digit() || matches!(ch, '/' | '-' | '.'))
        || !right
            .chars()
            .all(|ch| ch.is_ascii_digit() || matches!(ch, '/' | '-' | '.'))
        || !left.chars().any(|ch| ch.is_ascii_digit())
        || !right.chars().any(|ch| ch.is_ascii_digit())
    {
        return false;
    }
    let combined = format!("{left}{right}");
    if let Some(caps) = NUMERIC_DATE_RE.captures(&combined) {
        if let Some(full) = caps.get(0) {
            if full.start() == 0 && full.end() == combined.len() {
                let year = parse_fixed_year(caps.name("y"));
                let first = parse_digits(caps.name("a"));
                let second = parse_digits(caps.name("b"));
                if let (Some(year), Some(first), Some(second)) = (year, first, second) {
                    return valid_date(year, second, first).is_some()
                        || valid_date(year, first, second).is_some();
                }
            }
        }
    }
    if let Some(caps) = ISO_DATE_RE.captures(&combined) {
        if let Some(full) = caps.get(0) {
            if full.start() == 0 && full.end() == combined.len() {
                let year = parse_fixed_year(caps.name("y"));
                let month = parse_digits(caps.name("m"));
                let day = parse_digits(caps.name("d"));
                if let (Some(year), Some(month), Some(day)) = (year, month, day) {
                    return valid_date(year, month, day).is_some();
                }
            }
        }
    }
    false
}

fn try_merge_broken_fragment(left: &str, right: &str) -> Option<String> {
    let left_trimmed = left.trim_end();
    let right_trimmed = right.trim_start();
    if left_trimmed.is_empty() || right_trimmed.is_empty() {
        return None;
    }
    if numeric_date_fragment(left_trimmed, right_trimmed) {
        return Some(format!("{}{}", left_trimmed.trim(), right_trimmed.trim()));
    }
    let first_raw = right_trimmed.split_whitespace().next()?;
    let first = first_raw.trim_matches(|ch: char| !ch.is_alphanumeric());
    if first.is_empty()
        || first.len() > 3
        || !first.chars().all(|ch| ch.is_ascii_lowercase())
        || matches!(
            first,
            "po" | "po!"
                | "you"
                | "the"
                | "and"
                | "for"
                | "with"
                | "from"
                | "that"
                | "this"
                | "see"
                | "sir"
                | "madam"
        )
    {
        return None;
    }
    let rest = right_trimmed[first_raw.len()..].trim_start();
    if !rest.is_empty() && !rest.chars().next()?.is_ascii_digit() {
        return None;
    }
    let last_raw = left_trimmed.split_whitespace().last()?;
    let last = last_raw.trim_matches(|ch: char| !ch.is_alphanumeric());
    if last.is_empty() || !last.chars().all(|ch| ch.is_alphabetic()) {
        return None;
    }
    let prefix = &left_trimmed[..left_trimmed.len() - last_raw.len()];
    let merged_word = format!("{last}{first}");
    if merged_word.chars().count() < 4 {
        return None;
    }
    if rest.is_empty() {
        Some(format!("{prefix}{merged_word}"))
    } else if left_trimmed.split_whitespace().count() == 1
        && !is_summary_word(&merged_word.to_ascii_lowercase())
    {
        Some(format!("{prefix}{last} {first} {rest}"))
    } else {
        Some(format!("{prefix}{merged_word} {rest}"))
    }
}

fn join_broken_fragments(text: &str) -> Cow<'_, str> {
    if !text.contains('\n') {
        return Cow::Borrowed(text);
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut changed = false;
    let mut index = 0usize;
    while index < lines.len() {
        if index + 1 < lines.len() {
            if let Some(merged) = try_merge_broken_fragment(lines[index], lines[index + 1]) {
                out.push(merged);
                index += 2;
                changed = true;
                continue;
            }
        }
        out.push(lines[index].to_string());
        index += 1;
    }
    if changed {
        Cow::Owned(out.join("\n"))
    } else {
        Cow::Borrowed(text)
    }
}

fn join_wrapped_date_lines(text: &str, today: NaiveDate) -> Cow<'_, str> {
    if !text.contains('\n') {
        return Cow::Borrowed(text);
    }
    let (reference_min, reference_max) = date_reference_years(text, today);
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut changed = false;
    let mut index = 0usize;
    while index < lines.len() {
        let mut context = String::new();
        for line in &lines[index.saturating_sub(3)..index] {
            context.push_str(line);
            context.push(' ');
        }
        context.push_str(lines[index]);
        if index + 2 < lines.len() {
            if let Some(joined) = try_join_date_triple(
                lines[index],
                lines[index + 1],
                lines[index + 2],
                &context,
                reference_min,
                reference_max,
            ) {
                out.push(joined);
                index += 3;
                changed = true;
                continue;
            }
        }
        if index + 1 < lines.len() {
            if let Some(joined) = try_join_date_pair(
                lines[index],
                lines[index + 1],
                &context,
                reference_min,
                reference_max,
            ) {
                out.push(joined);
                index += 2;
                changed = true;
                continue;
            }
        }
        out.push(lines[index].to_string());
        index += 1;
    }
    if changed {
        Cow::Owned(out.join("\n"))
    } else {
        Cow::Borrowed(text)
    }
}

static ISO_DATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?P<y>[12][0-9OoIl]{3})(?P<s1>[-/.])(?P<m>[0-9OoIl]{1,2})(?P<s2>[-/.])(?P<d>[0-9OoIl]{1,2})",
    )
    .expect("iso date regex should compile")
});

static JAPANESE_DATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?P<y>[12][0-9OoIl]{3})年(?P<m>[0-9OoIl]{1,2})月(?P<d>[0-9OoIl]{1,2})日")
        .expect("Japanese date regex should compile")
});

static JAPANESE_ERA_DATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?P<era>令和|平成|昭和|大正|明治)(?P<y>[0-9OoIl元]{1,4})年(?P<m>[0-9OoIl]{1,2})月(?P<d>[0-9OoIl]{1,2})日")
        .expect("Japanese era date regex should compile")
});

static KOREAN_DATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?P<y>[0-9OoIl]{4})년\s*(?P<m>[0-9OoIl]{1,2})월\s*(?P<d>[0-9OoIl]{1,2})일")
        .expect("Korean date regex should compile")
});

static NUMERIC_DATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?P<a>[0-9OoIl]{1,2})(?P<s1>[-/.])(?P<b>[0-9OoIl]{1,2})(?P<s2>[-/.])(?P<y>[0-9OoIl]{2,4})",
    )
    .expect("numeric date regex should compile")
});

static DAY_MONTH_YEAR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\b(?:ika[- ]?)?(?P<d>[0-9OoIl]{{1,2}})(?:st|nd|rd|th|er)?[ \t,._-]+(?:day[ \t]+of[ \t]+)?(?:of[ \t]+|de[ \t]+|ng[ \t]+)?(?P<mon>{MONTH_NAMES})\b\.?[ \t,._-]+(?:de[ \t]+)?(?P<y>[0-9OoIl]{{2,4}})"
    ))
    .expect("day month year regex should compile")
});

static MONTH_DAY_YEAR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\b(?P<mon>{MONTH_NAMES})\b\.?[ \t,._-]+(?P<d>[0-9OoIl]{{1,2}})(?:st|nd|rd|th)?[ \t,._-]+(?P<y>[0-9OoIl]{{2,4}})"
    ))
    .expect("month day year regex should compile")
});

static COMPACT_DAY_MONTH_YEAR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\b(?P<d>[0-9OoIl]{{1,2}})(?:st|nd|rd|th)?(?P<mon>{MONTH_NAMES})(?P<y>[12][0-9OoIl]{{3}})\b"
    ))
    .expect("compact day month year regex should compile")
});

static MONTH_YEAR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?P<m>[0-9OoIl]{1,2})[/.-](?P<y>[12][0-9OoIl]{3})\b")
        .expect("month year regex should compile")
});

static BARE_EXP_DATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bexp\.?[ \t]*([0-9OoIl]{1,2}[-/.][0-9OoIl]{1,2}[-/.][0-9OoIl]{2,4})\b")
        .expect("bare expiry date regex should compile")
});

static RANGE_MONTH_SAME_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\b(?P<mon>{MONTH_NAMES})\b\.?[ \t]+(?P<d1>[0-9OoIl]{{1,2}})(?:st|nd|rd|th)?[ \t]*(?:-|–|—|\bto\b)[ \t]*(?P<d2>[0-9OoIl]{{1,2}})(?:st|nd|rd|th)?[ \t]*,?[ \t]*(?P<y>[0-9OoIl]{{2,4}})\b"
    ))
    .expect("same month range regex should compile")
});

static RANGE_DAY_SAME_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\b(?P<d1>[0-9OoIl]{{1,2}})(?:st|nd|rd|th)?[ \t]*(?:-|–|—|\bto\b)[ \t]*(?P<d2>[0-9OoIl]{{1,2}})(?:st|nd|rd|th)?[ \t]+(?P<mon>{MONTH_NAMES})\b\.?[ \t]*,?[ \t]*(?P<y>[0-9OoIl]{{2,4}})\b"
    ))
    .expect("day first same month range regex should compile")
});

static RANGE_MONTH_MONTH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\b(?P<mon1>{MONTH_NAMES})\b\.?[ \t]+(?P<d1>[0-9OoIl]{{1,2}})(?:st|nd|rd|th)?(?:[ \t]*,?[ \t]*(?P<y1>[0-9OoIl]{{4}}))?[ \t]*(?:-|–|—|\bto\b)[ \t]*(?P<mon2>{MONTH_NAMES})\b\.?[ \t]+(?P<d2>[0-9OoIl]{{1,2}})(?:st|nd|rd|th)?[ \t]*,?[ \t]*(?P<y2>[0-9OoIl]{{2,4}})\b"
    ))
    .expect("two month range regex should compile")
});

static RANGE_DAY_MONTH_MONTH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\b(?P<d1>[0-9OoIl]{{1,2}})(?:st|nd|rd|th)?[ \t]+(?P<mon1>{MONTH_NAMES})\b\.?(?:[ \t]*,?[ \t]*(?P<y1>[0-9OoIl]{{4}}))?[ \t]*(?:-|–|—|\bto\b)[ \t]*(?P<d2>[0-9OoIl]{{1,2}})(?:st|nd|rd|th)?[ \t]+(?P<mon2>{MONTH_NAMES})\b\.?[ \t]*,?[ \t]*(?P<y2>[0-9OoIl]{{2,4}})\b"
    ))
    .expect("two month day first range regex should compile")
});

static NUMERIC_RANGE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?P<a>[0-9OoIl]{1,2})(?P<s1>[-/.])(?P<b>[0-9OoIl]{1,2})(?P<s2>[-/.])(?P<y1>[0-9OoIl]{2,4})[ \t]*(?:-|–|—|\bto\b)[ \t]*(?P<c>[0-9OoIl]{1,2})(?P<s3>[-/.])(?P<d>[0-9OoIl]{1,2})(?P<s4>[-/.])(?P<y2>[0-9OoIl]{2,4})\b")
        .expect("numeric range regex should compile")
});

static RANGE_HAZARD_MONTH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\b(?:{MONTH_NAMES})\b\.?[ \t]+[0-9OoIl]{{1,2}}(?:st|nd|rd|th)?[ \t]*(?:-|–|—|\bto\b)[ \t]*(?:(?:{MONTH_NAMES})\b\.?[ \t]+)?[0-9OoIl]{{1,2}}(?:st|nd|rd|th)?\b"
    ))
    .expect("month range hazard regex should compile")
});

static RANGE_HAZARD_DAY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\b[0-9OoIl]{{1,2}}(?:st|nd|rd|th)?[ \t]*(?:-|–|—|\bto\b)[ \t]*[0-9OoIl]{{1,2}}(?:st|nd|rd|th)?[ \t]+(?:{MONTH_NAMES})\b"
    ))
    .expect("day range hazard regex should compile")
});

static RANGE_HAZARD_DAY_MONTH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\b[0-9OoIl]{{1,2}}(?:st|nd|rd|th)?[ \t]+(?:{MONTH_NAMES})\b\.?[ \t]*(?:-|–|—|\bto\b)[ \t]*[0-9OoIl]{{1,2}}(?:st|nd|rd|th)?[ \t]+(?:{MONTH_NAMES})\b"
    ))
    .expect("day month range hazard regex should compile")
});

static COMPACT_FILENAME_DATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?P<y>[12][0-9OoIl]{3})(?P<m>[0-9OoIl]{2})(?P<d>[0-9OoIl]{2})")
        .expect("compact filename date regex should compile")
});

static NON_DATE_BEFORE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[^A-Za-z])(?:(?:serial|s/n|sn|account|acct|phone|telephone|tel|mobile|contact|time|ref(?:erence)?|control|document|invoice|receipt|or|order|policy|meter|license|passport|id|tin|vat|amount|total|balance|subtotal|price|qty|quantity|item|model|batch|lot|tracking|waybill|check|cheque)\s*(?:(?:no\.?|number|#)\s*[:=-]?\s*|[:=-]\s*)(?:[A-Za-z]{1,4}[\s-]*)?|\b(?:tin|vat|abn|gst|ssn|nif|rfc)\s+|\b(?:invoice|receipt|order|or)\s+(?:no\.?|number|#)\s+)\s*$")
        .expect("non-date label regex should compile")
});

static BIRTH_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:date[ \t]*of[ \t]*birth|birth[ \t]*date|birthdate|dob|born|kapanganakan|ipinanganak|birth)\b")
        .expect("birth label regex should compile")
});

static PRINT_VALIDITY_BOILERPLATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:atp|ptr|ptu|accreditation|accredited|permit[ \t]+to[ \t]+use|authority[ \t]+to[ \t]+print)\b")
        .expect("print validity boilerplate regex should compile")
});

static EXPIRY_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:due[ \t]*date|payment[ \t]*due(?:[ \t]*date)?|due|pay[ \t]*by|pay[ \t]*before|payable[ \t]*(?:on|until)|on[ \t]*or[ \t]*(?:before|after)|no[ \t]*later[ \t]*than|not[ \t]*later[ \t]*than|deadline|must[ \t]*be[ \t]*paid(?:[ \t]*by|[ \t]*on)?|(?:pay|paid|payable|settle|settled|remit|remitted|send|sent|file|filed|submit|submitted|return|returned|complete|completed|clear|cleared|discharge|discharged|renew|renewed|respond|responded|reply|replied|accept|confirm)\b[^\r\n]{0,80}?\b(?:by|before)\b|date[ \t]*of[ \t]*expiry|date[ \t]*of[ \t]*expiration|expiry(?:[ \t]*date)?|expiration(?:[ \t]*date)?|expires?(?:[ \t]*on)?|exp\.?[ \t]*date|valid[ \t]*until|valid[ \t]*thru|valid[ \t]*through|valid[ \t]*to|valid[ \t]*til|good[ \t]*until|validity[ \t]*date|warranty[ \t]*ends|warranty[ \t]*until|coverage[ \t]*ends|covered[ \t]*until|(?:replacement[ \t]*)?eligib(?:le|ility)[ \t]*until|renewal(?:[ \t]*date)?|renews?|end[ \t]*date|ends?(?:[ \t]+on)?|best[ \t]*before|follow-?up(?:[ \t]*(?:visit|test|scan|session|appointment))?|next[ \t]*(?:appointment|visit|session|dose|well-?child(?:[ \t]*visit)?|revision)|appointment(?:[ \t]*(?:on|date))?|repeat[ \t]*(?:scan|test|ecg)(?:[ \t]*on)?|hanggang|magtatapos|matatapos|mag-?eexpire|mag-?expire|pag-?expire|takdang[ \t]*petsa|dapat[ \t]*bayaran|bayaran(?:[ \t]*(?:bago|hanggang|sa))?|huling[ \t]+araw(?:[ \t]+ng[ \t]+pagbabayad)?|magbayad[ \t]+bago|bago[ \t]+o[ \t]+sa|vencimiento|échéance|echéance|echeance|zahlbar[ \t]+bis|fällig|faellig|scadenza|vencimento|vervaldatum|jatuh[ \t]+tempo|bayar[ \t]+sebelum|納期限|お支払い期限|支払期限|有効期限)\b")
        .expect("expiry label regex should compile")
});

static ID_UNTIL_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:from\b[^\r\n]{1,40}?\b)?until\b")
        .expect("id until label regex should compile")
});

static PAYSLIP_TITLE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[ \t]*(?:payslip|pay[ \t]*slip|salary[ \t]*slip)[ \t]*[:.\-]?[ \t]*$")
        .expect("payslip title regex should compile")
});

static REVISION_CONTEXT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:rev|revision|form|version|edition)\b[^\r\n]{0,16}$")
        .expect("revision context regex should compile")
});

static PRINT_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[ \t])(?:print[ \t]*date|date[ \t]*printed|printed(?:[ \t]*on)?|generated(?:[ \t]*on)?)\b")
        .expect("print label regex should compile")
});

static ISSUE_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:issue[ \t]*date|date[ \t]*of[ \t]*issue|date[ \t]*issued|issued(?:[ \t]*on)?|invoice[ \t]*date|receipt[ \t]*date|billed[ \t]*on|bill[ \t]*date|statement[ \t]*date|purchase[ \t]*date|date[ \t]*of[ \t]*purchase|bought(?:[ \t]*on)?|purchased(?:[ \t]*on)?|member[ \t]*since|transaction[ \t]*date|date[ \t]*of[ \t]*transaction|sold[ \t]*on|sale[ \t]*date|release[ \t]*date|date[ \t]*of[ \t]*release|reported(?:[ \t]*on)?|result[ \t]*date|discharged|discharge[ \t]*date|study[ \t]*date|current[ \t]*visit[ \t]*date|visit[ \t]*date|recorded(?:[ \t]*on)?|filed[ \t]*on|made[ \t]*on|executed[ \t]*on|entered[ \t]*into(?:[ \t]*on)?|dated(?:[ \t]*on)?|datum|dato|fecha[ \t]+de[ \t]+(?:emisión|emision|expedición|expedicion|factura|compra|solicitud|registro|alta|pago)|fecha|data|tarih|วันที่|日期|發票日期|开票日期|發行日期|发行日期|発行日|날짜|petsa(?:[ \t]*ng[ \t]*(?:paglabas|transaksyon|pagbili))?|date)\b")
        .expect("issue label regex should compile")
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DateSource {
    Filename,
    Text,
    CameraFilename,
}

impl DateSource {
    fn rank(self) -> u8 {
        match self {
            DateSource::Filename => 0,
            DateSource::Text => 1,
            DateSource::CameraFilename => 2,
        }
    }
}

fn filename_is_camera_name(filename: &str) -> bool {
    let name = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    let lower = name.to_ascii_lowercase();
    if lower.starts_with("img_")
        || lower.starts_with("pxl_")
        || lower.starts_with("screenshot_")
        || lower.starts_with("whatsapp image ")
    {
        return true;
    }
    if lower.starts_with("img-") && lower.contains("-wa") {
        return true;
    }
    let stem = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => stem,
        _ => name,
    };
    let bytes = stem.as_bytes();
    bytes.len() == 15
        && bytes[..8].iter().all(u8::is_ascii_digit)
        && bytes[8] == b'_'
        && bytes[9..].iter().all(u8::is_ascii_digit)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DateCategory {
    Issue,
    Plain,
    DueExpiry,
    Print,
    Birth,
}

impl DateCategory {
    fn within_group(self) -> u8 {
        match self {
            DateCategory::Issue => 0,
            DateCategory::Plain => 1,
            _ => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DateOrigin {
    Candidate(DateCategory),
    Exif,
    Modified,
    Today,
}

#[derive(Debug, Clone, Copy)]
struct DateCandidate {
    date: NaiveDate,
    alt: Option<NaiveDate>,
    ambiguous: bool,
    category: DateCategory,
    reminder_strength: u8,
    source: DateSource,
    order: usize,
    has_label_context: bool,
    from_range: bool,
}

struct RawDate {
    date: NaiveDate,
    alt: Option<NaiveDate>,
    ambiguous: bool,
    span: (usize, usize),
    from_range: bool,
}

struct DateRange {
    start: NaiveDate,
    end: NaiveDate,
    span: (usize, usize),
}

static AM_PM_AFTER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:a\.?m\.?|p\.?m\.?)\b").expect("am/pm regex should compile")
});

fn set_month_is_allowed(original: &str, caps: &regex::Captures<'_>) -> bool {
    let any_four_year = ["y", "y1", "y2"].iter().any(|key| {
        caps.name(key).is_some_and(|matched| {
            matched
                .as_str()
                .chars()
                .filter(|ch| ch.is_ascii_digit())
                .count()
                == 4
        })
    });
    for key in ["mon", "mon1", "mon2"] {
        if let Some(month) = caps.name(key) {
            if month.as_str().eq_ignore_ascii_case("set") {
                let dotted = original[month.end()..].starts_with('.');
                if !dotted && !any_four_year {
                    return false;
                }
            }
        }
    }
    true
}

fn same_month_range(caps: &regex::Captures<'_>) -> Option<(NaiveDate, NaiveDate)> {
    let month = month_number(caps.name("mon")?.as_str())?;
    let year = parse_fixed_year(caps.name("y"))?;
    let day1 = parse_digits(caps.name("d1"))?;
    let day2 = parse_digits(caps.name("d2"))?;
    let start = valid_date(year, month, day1)?;
    let end = valid_date(year, month, day2)?;
    (start <= end).then_some((start, end))
}

fn two_month_range(caps: &regex::Captures<'_>) -> Option<(NaiveDate, NaiveDate)> {
    let month1 = month_number(caps.name("mon1")?.as_str())?;
    let month2 = month_number(caps.name("mon2")?.as_str())?;
    let day1 = parse_digits(caps.name("d1"))?;
    let day2 = parse_digits(caps.name("d2"))?;
    let end_year = parse_fixed_year(caps.name("y2"))?;
    let end = valid_date(end_year, month2, day2)?;
    let start_year = match caps.name("y1") {
        Some(year_match) => parse_fixed_year(Some(year_match))?,
        None if month1 > month2 => end_year.checked_sub(1)?,
        None => end_year,
    };
    let start = valid_date(start_year, month1, day1)?;
    (start <= end).then_some((start, end))
}

fn numeric_range_date(
    caps: &regex::Captures<'_>,
    first_key: &str,
    second_key: &str,
    year_key: &str,
    date_order: DateOrder,
) -> Option<(NaiveDate, Option<NaiveDate>)> {
    let year = parse_fixed_year(caps.name(year_key))?;
    let first = parse_digits(caps.name(first_key))?;
    let second = parse_digits(caps.name(second_key))?;
    let dmy = valid_date(year, second, first);
    let mdy = valid_date(year, first, second);
    match (dmy, mdy) {
        (Some(dmy), Some(mdy)) if dmy != mdy => {
            let (chosen, other) = if date_order == DateOrder::Dmy {
                (dmy, mdy)
            } else {
                (mdy, dmy)
            };
            Some((chosen, Some(other)))
        }
        (Some(dmy), _) => Some((dmy, None)),
        (None, Some(mdy)) => Some((mdy, None)),
        (None, None) => None,
    }
}

fn spans_overlap(spans: &[(usize, usize)], start: usize, end: usize) -> bool {
    spans
        .iter()
        .any(|(span_start, span_end)| start < *span_end && *span_start < end)
}

fn gather_ranges(
    original: &str,
    regex: &Regex,
    parser: fn(&regex::Captures<'_>) -> Option<(NaiveDate, NaiveDate)>,
    ranges: &mut Vec<DateRange>,
    spans: &mut Vec<(usize, usize)>,
    unclear_range: &mut bool,
) {
    for caps in regex.captures_iter(original) {
        let Some(full) = caps.get(0) else { continue };
        let span = (full.start(), full.end());
        if !boundary_ok(original, span.0, span.1) || spans_overlap(spans, span.0, span.1) {
            continue;
        }
        if !set_month_is_allowed(original, &caps) {
            continue;
        }
        match parser(&caps) {
            Some((start, end)) => ranges.push(DateRange { start, end, span }),
            None => *unclear_range = true,
        }
        spans.push(span);
    }
}

fn gather_range_hazards(
    original: &str,
    regex: &Regex,
    spans: &mut Vec<(usize, usize)>,
    unclear_range: &mut bool,
) {
    for found in regex.find_iter(original) {
        let span = (found.start(), found.end());
        if !boundary_ok(original, span.0, span.1) || spans_overlap(spans, span.0, span.1) {
            continue;
        }
        spans.push(span);
        *unclear_range = true;
    }
}

fn collect_candidates(
    original: &str,
    source: DateSource,
    date_order: DateOrder,
    unclear_range: &mut bool,
    out: &mut Vec<DateCandidate>,
    id_document: bool,
) {
    let context_base: Cow<'_, str> =
        if matches!(source, DateSource::Filename | DateSource::CameraFilename) {
            Cow::Owned(original.replace('_', " "))
        } else {
            Cow::Borrowed(original)
        };
    let mut raw: Vec<RawDate> = Vec::new();
    let mut range_spans: Vec<(usize, usize)> = Vec::new();
    let mut range_dates: Vec<DateRange> = Vec::new();
    let mut extra_candidates: Vec<DateCandidate> = Vec::new();
    gather_ranges(
        original,
        &RANGE_MONTH_SAME_RE,
        same_month_range,
        &mut range_dates,
        &mut range_spans,
        unclear_range,
    );
    gather_ranges(
        original,
        &RANGE_DAY_SAME_RE,
        same_month_range,
        &mut range_dates,
        &mut range_spans,
        unclear_range,
    );
    gather_ranges(
        original,
        &RANGE_MONTH_MONTH_RE,
        two_month_range,
        &mut range_dates,
        &mut range_spans,
        unclear_range,
    );
    gather_ranges(
        original,
        &RANGE_DAY_MONTH_MONTH_RE,
        two_month_range,
        &mut range_dates,
        &mut range_spans,
        unclear_range,
    );
    gather_range_hazards(
        original,
        &RANGE_HAZARD_MONTH_RE,
        &mut range_spans,
        unclear_range,
    );
    gather_range_hazards(
        original,
        &RANGE_HAZARD_DAY_RE,
        &mut range_spans,
        unclear_range,
    );
    gather_range_hazards(
        original,
        &RANGE_HAZARD_DAY_MONTH_RE,
        &mut range_spans,
        unclear_range,
    );
    for range in range_dates {
        let before = context_before(&context_base, range.span.0, 64);
        let before_same_line = line_prefix(&context_base, range.span.0);
        let sentence = sentence_before_index(before_same_line, before_same_line.len());
        if nearest_subject_is_paper(sentence) == Some(false) {
            continue;
        }
        if PERIOD_COVER_LABEL_RE.is_match(before.trim_end()) {
            raw.push(RawDate {
                date: range.start,
                alt: None,
                ambiguous: false,
                span: range.span,
                from_range: true,
            });
            extra_candidates.push(DateCandidate {
                date: range.end,
                alt: None,
                ambiguous: false,
                category: DateCategory::DueExpiry,
                reminder_strength: 1,
                source,
                order: range.span.0,
                has_label_context: true,
                from_range: true,
            });
        } else {
            raw.push(RawDate {
                date: range.end,
                alt: None,
                ambiguous: false,
                span: range.span,
                from_range: true,
            });
        }
    }

    for caps in NUMERIC_RANGE_RE.captures_iter(original) {
        let Some(full) = caps.get(0) else { continue };
        let span = (full.start(), full.end());
        if !boundary_ok(original, span.0, span.1) || spans_overlap(&range_spans, span.0, span.1) {
            continue;
        }
        if caps.name("s1").map(|m| m.as_str()) != caps.name("s2").map(|m| m.as_str())
            || caps.name("s3").map(|m| m.as_str()) != caps.name("s4").map(|m| m.as_str())
        {
            continue;
        }
        let before = context_before(&context_base, span.0, 64);
        if !PERIOD_COVER_LABEL_RE.is_match(before.trim_end()) {
            continue;
        }
        let Some((start, start_alt)) = numeric_range_date(&caps, "a", "b", "y1", date_order) else {
            continue;
        };
        let Some((end, end_alt)) = numeric_range_date(&caps, "c", "d", "y2", date_order) else {
            continue;
        };
        if end < start {
            continue;
        }
        let ambiguous = start_alt.is_some() || end_alt.is_some();
        range_spans.push(span);
        raw.push(RawDate {
            date: start,
            alt: start_alt,
            ambiguous,
            span,
            from_range: true,
        });
        extra_candidates.push(DateCandidate {
            date: end,
            alt: end_alt,
            ambiguous,
            category: DateCategory::DueExpiry,
            reminder_strength: 1,
            source,
            order: span.0,
            has_label_context: true,
            from_range: true,
        });
    }

    for caps in ISO_DATE_RE.captures_iter(original) {
        let Some(full) = caps.get(0) else { continue };
        if !boundary_ok(original, full.start(), full.end()) {
            continue;
        }
        if caps.name("s1").map(|m| m.as_str()) != caps.name("s2").map(|m| m.as_str()) {
            continue;
        }
        let Some(year) = parse_fixed_year(caps.name("y")) else {
            continue;
        };
        let Some(month) = parse_digits(caps.name("m")) else {
            continue;
        };
        let Some(day) = parse_digits(caps.name("d")) else {
            continue;
        };
        let Some(date) = valid_date(year, month, day) else {
            continue;
        };
        if spans_overlap(&range_spans, full.start(), full.end()) {
            continue;
        }
        raw.push(RawDate {
            date,
            alt: None,
            ambiguous: false,
            span: (full.start(), full.end()),
            from_range: false,
        });
    }

    for caps in JAPANESE_DATE_RE.captures_iter(original) {
        let Some(full) = caps.get(0) else { continue };
        if !boundary_ok(original, full.start(), full.end()) {
            continue;
        }
        let Some(year) = parse_fixed_year(caps.name("y")) else {
            continue;
        };
        let Some(month) = parse_digits(caps.name("m")) else {
            continue;
        };
        let Some(day) = parse_digits(caps.name("d")) else {
            continue;
        };
        let Some(date) = valid_date(year, month, day) else {
            continue;
        };
        if spans_overlap(&range_spans, full.start(), full.end()) {
            continue;
        }
        raw.push(RawDate {
            date,
            alt: None,
            ambiguous: false,
            span: (full.start(), full.end()),
            from_range: false,
        });
    }

    for caps in JAPANESE_ERA_DATE_RE.captures_iter(original) {
        let Some(full) = caps.get(0) else { continue };
        if !boundary_ok(original, full.start(), full.end()) {
            continue;
        }
        let Some(era) = caps.name("era").map(|m| m.as_str()) else {
            continue;
        };
        let Some(raw_year) = caps.name("y").map(|m| m.as_str()) else {
            continue;
        };
        let era_year: i32 = if raw_year == "元" {
            1
        } else {
            let mut cleaned = String::with_capacity(raw_year.len());
            let mut valid = true;
            for ch in raw_year.chars() {
                match ch {
                    'O' | 'o' => cleaned.push('0'),
                    'I' | 'l' => cleaned.push('1'),
                    '0'..='9' => cleaned.push(ch),
                    _ => {
                        valid = false;
                        break;
                    }
                }
            }
            if !valid {
                continue;
            }
            match cleaned.parse::<i32>() {
                Ok(value) if (1..=99).contains(&value) => value,
                _ => continue,
            }
        };
        let base = match era {
            "令和" => 2018,
            "平成" => 1988,
            "昭和" => 1925,
            "大正" => 1911,
            "明治" => 1867,
            _ => continue,
        };
        let Some(month) = parse_digits(caps.name("m")) else {
            continue;
        };
        let Some(day) = parse_digits(caps.name("d")) else {
            continue;
        };
        let Some(date) = valid_date(base + era_year, month, day) else {
            continue;
        };
        if spans_overlap(&range_spans, full.start(), full.end()) {
            continue;
        }
        raw.push(RawDate {
            date,
            alt: None,
            ambiguous: false,
            span: (full.start(), full.end()),
            from_range: false,
        });
    }

    for caps in KOREAN_DATE_RE.captures_iter(original) {
        let Some(full) = caps.get(0) else { continue };
        if !boundary_ok(original, full.start(), full.end()) {
            continue;
        }
        let Some(year) = parse_fixed_year(caps.name("y")) else {
            continue;
        };
        let Some(month) = parse_digits(caps.name("m")) else {
            continue;
        };
        let Some(day) = parse_digits(caps.name("d")) else {
            continue;
        };
        let Some(date) = valid_date(year, month, day) else {
            continue;
        };
        if spans_overlap(&range_spans, full.start(), full.end()) {
            continue;
        }
        raw.push(RawDate {
            date,
            alt: None,
            ambiguous: false,
            span: (full.start(), full.end()),
            from_range: false,
        });
    }

    for caps in NUMERIC_DATE_RE.captures_iter(original) {
        let Some(full) = caps.get(0) else { continue };
        if !boundary_ok(original, full.start(), full.end()) {
            continue;
        }
        if caps.name("s1").map(|m| m.as_str()) != caps.name("s2").map(|m| m.as_str()) {
            continue;
        }
        let Some(year) = parse_fixed_year(caps.name("y")) else {
            continue;
        };
        let Some(first) = parse_digits(caps.name("a")) else {
            continue;
        };
        let Some(second) = parse_digits(caps.name("b")) else {
            continue;
        };
        let dmy = valid_date(year, second, first);
        let mdy = valid_date(year, first, second);
        let (date, alt, ambiguous) = match (dmy, mdy) {
            (Some(dmy), Some(mdy)) if dmy != mdy => {
                let (chosen, other) = if date_order == DateOrder::Dmy {
                    (dmy, mdy)
                } else {
                    (mdy, dmy)
                };
                (chosen, Some(other), true)
            }
            (Some(dmy), _) => (dmy, None, false),
            (None, Some(mdy)) => (mdy, None, false),
            (None, None) => continue,
        };
        if spans_overlap(&range_spans, full.start(), full.end()) {
            continue;
        }
        raw.push(RawDate {
            date,
            alt,
            ambiguous,
            span: (full.start(), full.end()),
            from_range: false,
        });
    }

    for caps in DAY_MONTH_YEAR_RE.captures_iter(original) {
        let Some(full) = caps.get(0) else { continue };
        if !boundary_ok(original, full.start(), full.end()) {
            continue;
        }
        if !set_month_is_allowed(original, &caps) {
            continue;
        }
        let Some(month_capture) = caps.name("mon") else {
            continue;
        };
        let Some(month) = month_number(month_capture.as_str()) else {
            continue;
        };
        let Some(day) = parse_digits(caps.name("d")) else {
            continue;
        };
        let Some(year_raw) = parse_fixed_year(caps.name("y")) else {
            continue;
        };
        let year = thai_year_to_common(month_capture.as_str(), year_raw);
        let Some(date) = valid_date(year, month, day) else {
            continue;
        };
        if spans_overlap(&range_spans, full.start(), full.end()) {
            continue;
        }
        raw.push(RawDate {
            date,
            alt: None,
            ambiguous: false,
            span: (full.start(), full.end()),
            from_range: false,
        });
    }

    for caps in MONTH_DAY_YEAR_RE.captures_iter(original) {
        let Some(full) = caps.get(0) else { continue };
        if !boundary_ok(original, full.start(), full.end()) {
            continue;
        }
        if !set_month_is_allowed(original, &caps) {
            continue;
        }
        let Some(month_capture) = caps.name("mon") else {
            continue;
        };
        let Some(month) = month_number(month_capture.as_str()) else {
            continue;
        };
        let Some(day) = parse_digits(caps.name("d")) else {
            continue;
        };
        let Some(year_raw) = parse_fixed_year(caps.name("y")) else {
            continue;
        };
        let year = thai_year_to_common(month_capture.as_str(), year_raw);
        let Some(date) = valid_date(year, month, day) else {
            continue;
        };
        if spans_overlap(&range_spans, full.start(), full.end()) {
            continue;
        }
        raw.push(RawDate {
            date,
            alt: None,
            ambiguous: false,
            span: (full.start(), full.end()),
            from_range: false,
        });
    }

    for caps in COMPACT_DAY_MONTH_YEAR_RE.captures_iter(original) {
        let Some(full) = caps.get(0) else { continue };
        if !boundary_ok(original, full.start(), full.end()) {
            continue;
        }
        if !set_month_is_allowed(original, &caps) {
            continue;
        }
        let Some(month_capture) = caps.name("mon") else {
            continue;
        };
        let Some(month) = month_number(month_capture.as_str()) else {
            continue;
        };
        let Some(day) = parse_digits(caps.name("d")) else {
            continue;
        };
        let Some(year_raw) = parse_fixed_year(caps.name("y")) else {
            continue;
        };
        let year = thai_year_to_common(month_capture.as_str(), year_raw);
        let Some(date) = valid_date(year, month, day) else {
            continue;
        };
        if spans_overlap(&range_spans, full.start(), full.end()) {
            continue;
        }
        raw.push(RawDate {
            date,
            alt: None,
            ambiguous: false,
            span: (full.start(), full.end()),
            from_range: false,
        });
    }

    for caps in MONTH_YEAR_RE.captures_iter(original) {
        let Some(full) = caps.get(0) else { continue };
        if !boundary_ok(original, full.start(), full.end()) {
            continue;
        }
        let prefix_line = line_prefix(original, full.start());
        if REVISION_CONTEXT_RE.is_match(prefix_line) {
            continue;
        }
        let Some(month) = parse_digits(caps.name("m")) else {
            continue;
        };
        let Some(year) = parse_fixed_year(caps.name("y")) else {
            continue;
        };
        if !(1..=12).contains(&month) {
            continue;
        }
        let Some(date) = month_end_date(year, month) else {
            continue;
        };
        if spans_overlap(&range_spans, full.start(), full.end()) {
            continue;
        }
        raw.push(RawDate {
            date,
            alt: None,
            ambiguous: false,
            span: (full.start(), full.end()),
            from_range: false,
        });
    }

    if matches!(source, DateSource::Filename | DateSource::CameraFilename) {
        for caps in COMPACT_FILENAME_DATE_RE.captures_iter(original) {
            let Some(full) = caps.get(0) else { continue };
            let camera_time_suffix = source == DateSource::CameraFilename
                && original[full.end()..]
                    .strip_prefix('-')
                    .is_some_and(|rest| {
                        rest.len() >= 6 && rest.as_bytes()[..6].iter().all(u8::is_ascii_digit)
                    });
            if !boundary_ok(original, full.start(), full.end()) && !camera_time_suffix {
                continue;
            }
            let Some(year) = parse_full_year(caps.name("y")) else {
                continue;
            };
            let Some(month) = parse_digits(caps.name("m")) else {
                continue;
            };
            let Some(day) = parse_digits(caps.name("d")) else {
                continue;
            };
            let Some(date) = valid_date(year, month, day) else {
                continue;
            };
            if spans_overlap(&range_spans, full.start(), full.end()) {
                continue;
            }
            raw.push(RawDate {
                date,
                alt: None,
                ambiguous: false,
                span: (full.start(), full.end()),
                from_range: false,
            });
        }
    }

    raw.sort_by_key(|candidate| candidate.span.0);
    let mut last_end = 0usize;
    let mut kept: Vec<RawDate> = Vec::new();
    for candidate in raw {
        if candidate.span.0 < last_end {
            continue;
        }
        let before = context_before(&context_base, candidate.span.0, 64);
        if NON_DATE_BEFORE_RE.is_match(&before) {
            continue;
        }
        let after_for_time = context_after(&context_base, candidate.span.1, 16);
        if AM_PM_AFTER_RE.is_match(after_for_time.trim_start()) {
            continue;
        }
        last_end = candidate.span.1;
        kept.push(candidate);
        if kept.len() >= MAX_DATE_CANDIDATES {
            break;
        }
    }
    classify_date_candidates(&context_base, &kept, source, out, id_document);
    for candidate in extra_candidates {
        if out.len() >= MAX_DATE_CANDIDATES {
            break;
        }
        out.push(candidate);
    }
}

fn boundary_ok(text: &str, start: usize, end: usize) -> bool {
    let before = text[..start].chars().next_back();
    let after = text[end..].chars().next();
    let before_ok = match before {
        None => true,
        Some(ch) if ch.is_alphanumeric() => false,
        Some('-' | '/' | '.') => {
            let prior = text[..start].chars().rev().nth(1);
            !matches!(prior, Some(prior) if prior.is_numeric())
        }
        Some(_) => true,
    };
    let after_ok = match after {
        None => true,
        Some(ch) if ch.is_numeric() => false,
        Some(ch) if ch.is_alphabetic() => {
            let mut rest = text[end..].chars();
            let first = rest.next();
            let second = rest.next();
            matches!(first, Some('T' | 't'))
                && matches!(second, Some(digit) if digit.is_ascii_digit())
        }
        Some('-' | '/' | '.') => {
            let next = text[end..].chars().nth(1);
            !matches!(next, Some(next) if next.is_numeric())
        }
        Some(_) => true,
    };
    before_ok && after_ok
}

fn parse_digits(capture: Option<regex::Match<'_>>) -> Option<u32> {
    let raw = capture?.as_str();
    let mut cleaned = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            'O' | 'o' => cleaned.push('0'),
            'I' | 'l' => cleaned.push('1'),
            '0'..='9' => cleaned.push(ch),
            _ => return None,
        }
    }
    cleaned.parse().ok()
}

fn month_end_date(year: i32, month: u32) -> Option<NaiveDate> {
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    NaiveDate::from_ymd_opt(next_year, next_month, 1).and_then(|date| date.pred_opt())
}

fn parse_fixed_year(capture: Option<regex::Match<'_>>) -> Option<i32> {
    let raw = capture?.as_str();
    let mut cleaned = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            'O' | 'o' => cleaned.push('0'),
            'I' | 'l' => cleaned.push('1'),
            '0'..='9' => cleaned.push(ch),
            _ => return None,
        }
    }
    match cleaned.len() {
        2 => {
            let value: i32 = cleaned.parse().ok()?;
            let year = if value <= 69 {
                2000 + value
            } else {
                1900 + value
            };
            Some(year)
        }
        4 => {
            let value: i32 = cleaned.parse().ok()?;
            Some(value)
        }
        _ => None,
    }
}

fn parse_full_year(capture: Option<regex::Match<'_>>) -> Option<i32> {
    let raw = capture?.as_str();
    let mut cleaned = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            'O' | 'o' => cleaned.push('0'),
            'I' | 'l' => cleaned.push('1'),
            '0'..='9' => cleaned.push(ch),
            _ => return None,
        }
    }
    if cleaned.len() != 4 {
        return None;
    }
    cleaned.parse().ok()
}

fn is_thai_month(name: &str) -> bool {
    matches!(
        name.to_lowercase().as_str(),
        "มกราคม"
            | "กุมภาพันธ์"
            | "มีนาคม"
            | "เมษายน"
            | "พฤษภาคม"
            | "มิถุนายน"
            | "กรกฎาคม"
            | "สิงหาคม"
            | "กันยายน"
            | "ตุลาคม"
            | "พฤศจิกายน"
            | "ธันวาคม"
    )
}

fn thai_year_to_common(name: &str, year: i32) -> i32 {
    if is_thai_month(name) && (2400..=2600).contains(&year) {
        year - 543
    } else {
        year
    }
}

fn valid_date(year: i32, month: u32, day: u32) -> Option<NaiveDate> {
    if !(1900..=2100).contains(&year) {
        return None;
    }
    NaiveDate::from_ymd_opt(year, month, day)
}

fn month_number(name: &str) -> Option<u32> {
    match name.to_lowercase().as_str() {
        "january" | "jan" | "janvier" | "januar" | "enero" | "ene" | "gennaio" | "janeiro"
        | "januari" | "stycznia" | "styczeń" | "มกราคม" => Some(1),
        "february"
        | "feb"
        | "février"
        | "februar"
        | "febrero"
        | "pebrero"
        | "peb"
        | "febbraio"
        | "fevereiro"
        | "februari"
        | "lutego"
        | "luty"
        | "กุมภาพันธ์" => Some(2),
        "march" | "mar" | "mars" | "märz" | "marzo" | "marso" | "março" | "maart" | "maret"
        | "mac" | "marts" | "marca" | "marzec" | "มีนาคม" => Some(3),
        "april" | "apr" | "avril" | "abril" | "abr" | "aprile" | "kwietnia" | "kwiecień"
        | "เมษายน" => Some(4),
        "may" | "mai" | "maj" | "mayo" | "maggio" | "maio" | "mei" | "maja" | "พฤษภาคม" => {
            Some(5)
        }
        "june"
        | "jun"
        | "juin"
        | "juni"
        | "junio"
        | "hunyo"
        | "hun"
        | "giugno"
        | "junho"
        | "czerwca"
        | "czerwiec"
        | "มิถุนายน" => Some(6),
        "july"
        | "jul"
        | "juillet"
        | "juli"
        | "julio"
        | "hulyo"
        | "hul"
        | "luglio"
        | "julho"
        | "julai"
        | "lipca"
        | "lipiec"
        | "กรกฎาคม" => Some(7),
        "august"
        | "aug"
        | "août"
        | "augustus"
        | "agosto"
        | "ago"
        | "agustus"
        | "ogos"
        | "sierpnia"
        | "sierpień"
        | "สิงหาคม" => Some(8),
        "september"
        | "sept"
        | "sep"
        | "septembre"
        | "septiembre"
        | "setyembre"
        | "set"
        | "settembre"
        | "setembro"
        | "września"
        | "wrzesień"
        | "กันยายน" => Some(9),
        "october" | "oct" | "octobre" | "octubre" | "oktober" | "oktubre" | "okt" | "ottobre"
        | "outubro" | "października" | "październik" | "ตุลาคม" => Some(10),
        "november"
        | "nov"
        | "novembre"
        | "noviembre"
        | "nobyembre"
        | "nob"
        | "novembro"
        | "listopada"
        | "listopad"
        | "พฤศจิกายน" => Some(11),
        "december"
        | "dec"
        | "décembre"
        | "diciembre"
        | "dezember"
        | "disyembre"
        | "dis"
        | "dicembre"
        | "dezembro"
        | "desember"
        | "disember"
        | "grudnia"
        | "grudzień"
        | "ธันวาคม" => Some(12),
        _ => None,
    }
}
fn context_before(text: &str, start: usize, max_chars: usize) -> String {
    let mut chars: Vec<char> = text[..start].chars().rev().take(max_chars).collect();
    chars.reverse();
    chars
        .into_iter()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

fn context_after(text: &str, end: usize, max_chars: usize) -> String {
    text[end..]
        .chars()
        .take(max_chars)
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

fn line_prefix(text: &str, index: usize) -> &str {
    let line_start = text[..index].rfind('\n').map(|line| line + 1).unwrap_or(0);
    &text[line_start..index]
}

fn contains_word(text: &str, word: &str) -> bool {
    text.split(|ch: char| !ch.is_alphanumeric())
        .any(|token| token.eq_ignore_ascii_case(word))
}

fn is_sentence_boundary(text: &str, index: usize) -> bool {
    let ch = text[index..].chars().next().unwrap_or(' ');
    if matches!(ch, '!' | '?' | ';') {
        return true;
    }
    if ch != '.' {
        return false;
    }
    let before = &text[..index];
    let after = &text[index + 1..];
    if before
        .chars()
        .next_back()
        .map(|c| c.is_ascii_digit())
        .unwrap_or(false)
        && after
            .chars()
            .next()
            .map(|c| c.is_ascii_digit())
            .unwrap_or(false)
    {
        return false;
    }
    let word: String = before
        .chars()
        .rev()
        .take_while(|c| c.is_alphabetic())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<String>();
    let lower = word.to_ascii_lowercase();
    if word.chars().count() <= 1 {
        return false;
    }
    if matches!(
        lower.as_str(),
        "no" | "nos"
            | "mr"
            | "mrs"
            | "ms"
            | "dr"
            | "st"
            | "rd"
            | "ave"
            | "blvd"
            | "inc"
            | "ltd"
            | "co"
            | "corp"
            | "vs"
            | "approx"
            | "ref"
            | "tel"
            | "dept"
            | "govt"
            | "rep"
            | "gen"
            | "sr"
            | "jr"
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
            | "yrs"
            | "yr"
            | "years"
            | "year"
            | "mos"
            | "mo"
            | "months"
            | "month"
            | "wks"
            | "wk"
            | "weeks"
            | "week"
            | "days"
            | "day"
            | "hrs"
            | "hr"
            | "mins"
            | "min"
    ) {
        return false;
    }
    true
}

fn sentence_start_before(text: &str, end: usize) -> usize {
    let mut start = 0usize;
    let mut index = 0usize;
    while index < end && index < text.len() {
        let Some(ch) = text[index..].chars().next() else {
            break;
        };
        if is_sentence_boundary(text, index) {
            start = index + ch.len_utf8();
        }
        index += ch.len_utf8();
    }
    start
}

fn sentence_before_label(segment: &str, start: usize, _end: usize) -> &str {
    let line_start = segment[..start]
        .rfind('\n')
        .map(|index| index + 1)
        .unwrap_or(0);
    let line = &segment[line_start..];
    let rel_start = start - line_start;
    let sentence_start = sentence_start_before(line, rel_start);
    &line[sentence_start..rel_start]
}

const PAPER_SUBJECT_WORDS: &[&str] = &[
    "lease",
    "leases",
    "contract",
    "contracts",
    "policy",
    "policies",
    "permit",
    "permits",
    "licence",
    "licences",
    "license",
    "licenses",
    "passport",
    "passports",
    "id",
    "ids",
    "warranty",
    "warranties",
    "membership",
    "memberships",
    "plan",
    "plans",
    "agreement",
    "agreements",
    "coverage",
    "cover",
    "kontrata",
    "kasunduan",
    "polisa",
    "permiso",
    "lisensya",
    "pase",
    "garantiya",
    "miyembro",
    "plano",
    "saklaw",
];

const PROMO_SUBJECT_WORDS: &[&str] = &[
    "promo",
    "promos",
    "promotion",
    "promotions",
    "point",
    "points",
    "reward",
    "rewards",
    "loyalty",
    "voucher",
    "vouchers",
    "coupon",
    "coupons",
    "offer",
    "offers",
    "discount",
    "discounts",
    "deal",
    "deals",
    "sale",
    "sales",
    "puntos",
    "kupon",
    "alok",
    "diskwento",
    "descuento",
    "recompensa",
    "rebaja",
];

fn nearest_subject_is_paper(prefix: &str) -> Option<bool> {
    for token in prefix
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .rev()
    {
        let lower = token.to_ascii_lowercase();
        if PAPER_SUBJECT_WORDS.contains(&lower.as_str()) {
            return Some(true);
        }
        if PROMO_SUBJECT_WORDS.contains(&lower.as_str()) {
            return Some(false);
        }
    }
    None
}

fn sentence_before_index(text: &str, end: usize) -> &str {
    let start = sentence_start_before(text, end);
    &text[start..end]
}

fn first_label(context: &str) -> Option<(DateCategory, u8)> {
    let patterns: [(&LazyLock<Regex>, DateCategory); 4] = [
        (&BIRTH_LABEL_RE, DateCategory::Birth),
        (&EXPIRY_LABEL_RE, DateCategory::DueExpiry),
        (&PRINT_LABEL_RE, DateCategory::Print),
        (&ISSUE_LABEL_RE, DateCategory::Issue),
    ];
    for (regex, category) in patterns {
        if let Some(found) = regex.find(context) {
            let strength = if category == DateCategory::DueExpiry {
                expiry_strength(found.as_str())
            } else {
                0
            };
            return Some((category, strength));
        }
    }
    None
}

fn expiry_strength(label: &str) -> u8 {
    let lower = label.to_ascii_lowercase();
    if DUE_LABEL_RE.is_match(&lower) {
        3
    } else if lower == "until"
        || lower == "renew"
        || lower == "renews"
        || lower == "renewal"
        || lower == "renewal date"
    {
        1
    } else {
        2
    }
}

#[derive(Debug, Clone, Copy)]
struct LabelHit {
    category: DateCategory,
    strength: u8,
}

fn label_priority(category: DateCategory) -> u8 {
    match category {
        DateCategory::Birth => 0,
        DateCategory::DueExpiry => 1,
        DateCategory::Print => 2,
        DateCategory::Issue => 3,
        DateCategory::Plain => 4,
    }
}

fn is_money_due(segment: &str, found: regex::Match<'_>) -> bool {
    if !found.as_str().eq_ignore_ascii_case("due") {
        return false;
    }
    let before = segment[..found.start()].trim_end();
    let last = before
        .split_whitespace()
        .last()
        .unwrap_or("")
        .to_ascii_lowercase();
    if !matches!(
        last.as_str(),
        "amount" | "minimum" | "total" | "balance" | "past"
    ) {
        return false;
    }
    let after = segment[found.end()..]
        .trim_matches(|ch: char| ch.is_whitespace() || matches!(ch, ':' | '-' | '='));
    if after.is_empty() {
        return false;
    }
    let lower = after.to_ascii_lowercase();
    let only_connectors = lower.split_whitespace().all(|word| {
        matches!(
            word.trim_matches(|ch: char| !ch.is_alphanumeric()),
            "on" | "by" | "before" | "until" | "til" | "date"
        )
    });
    !only_connectors
}

fn flatten_line_breaks(segment: &str) -> Cow<'_, str> {
    if segment.contains(['\n', '\r']) {
        Cow::Owned(
            segment
                .chars()
                .map(|ch| if ch == '\n' || ch == '\r' { ' ' } else { ch })
                .collect(),
        )
    } else {
        Cow::Borrowed(segment)
    }
}

fn labels_in_segment(segment: &str, id_document: bool) -> Vec<LabelHit> {
    let flat_segment = flatten_line_breaks(segment);
    let patterns: [(&LazyLock<Regex>, DateCategory); 4] = [
        (&BIRTH_LABEL_RE, DateCategory::Birth),
        (&EXPIRY_LABEL_RE, DateCategory::DueExpiry),
        (&PRINT_LABEL_RE, DateCategory::Print),
        (&ISSUE_LABEL_RE, DateCategory::Issue),
    ];
    let mut hits: Vec<(usize, usize, DateCategory, u8)> = Vec::new();
    if id_document {
        for found in ID_UNTIL_LABEL_RE.find_iter(&flat_segment) {
            hits.push((
                found.start(),
                found.end(),
                DateCategory::DueExpiry,
                expiry_strength(found.as_str()),
            ));
        }
    }
    for (regex, category) in patterns {
        for found in regex.find_iter(&flat_segment) {
            let mut expiry_boilerplate = false;
            let mut effective_category = category;
            let hit_line_start = segment[..found.start()]
                .rfind('\n')
                .map(|index| index + 1)
                .unwrap_or(0);
            let hit_line_end = segment[found.start()..]
                .find('\n')
                .map(|offset| found.start() + offset)
                .unwrap_or(segment.len());
            if found.as_str().eq_ignore_ascii_case("data") {
                let before = segment[hit_line_start..found.start()].trim();
                let after = flat_segment[found.end()..hit_line_end].trim();
                let after_is_label_tail = after
                    .chars()
                    .all(|ch| matches!(ch, ':' | '-' | '.' | ' ' | '\t'));
                if !before.is_empty() || !after_is_label_tail {
                    continue;
                }
            }
            if found.as_str().eq_ignore_ascii_case("fecha")
                && flat_segment[found.end()..hit_line_end]
                    .trim_start()
                    .to_lowercase()
                    .starts_with("de ")
            {
                continue;
            }
            if category == DateCategory::Issue {
                let prior: Vec<&str> = segment[..hit_line_start].lines().collect();
                let mut window = String::new();
                let from = prior.len().saturating_sub(2);
                for line in &prior[from..] {
                    window.push_str(line);
                    window.push('\n');
                }
                window.push_str(&segment[hit_line_start..hit_line_end]);
                if PRINT_VALIDITY_BOILERPLATE_RE.is_match(&window) {
                    effective_category = DateCategory::Print;
                }
            }
            let mut member_since_fallback = false;
            if found.as_str().eq_ignore_ascii_case("member since") && !id_document {
                effective_category = DateCategory::Print;
                member_since_fallback = true;
            }
            if found.as_str().eq_ignore_ascii_case("on or after") {
                let before = segment[hit_line_start..found.start()].to_ascii_lowercase();
                let has_payment_action = [
                    "collect", "debit", "pay", "paid", "payment", "deduct", "charge", "remit",
                    "settle", "owe",
                ]
                .iter()
                .any(|word| contains_word(&before, word));
                if !has_payment_action {
                    continue;
                }
            }
            if found.end() <= hit_line_end {
                let after_label_on_line = segment[found.end()..hit_line_end].trim();
                if !after_label_on_line.is_empty()
                    && after_label_on_line
                        .split_whitespace()
                        .last()
                        .is_some_and(|word| {
                            word.trim_matches(|ch: char| !ch.is_alphanumeric())
                                .eq_ignore_ascii_case("card")
                        })
                {
                    continue;
                }
            }
            if category == DateCategory::DueExpiry {
                if is_money_due(&flat_segment, found) {
                    continue;
                }
                let line_start = hit_line_start;
                let after_found = &segment[found.end()..];
                let line_end = found.end() + after_found.find('\n').unwrap_or(after_found.len());
                let line = &segment[line_start..line_end];
                if PRINT_VALIDITY_BOILERPLATE_RE.is_match(line) {
                    expiry_boilerplate = true;
                }
                let after_label = segment[found.end()..line_end].trim();
                let residual = after_label.trim_matches(|ch: char| {
                    ch.is_whitespace() || matches!(ch, ':' | '=' | '-' | '.' | ';' | ',')
                });
                if !residual.is_empty() {
                    let residual_is_value_or_label = residual.split_whitespace().all(|word| {
                        let cleaned = word.trim_matches(|ch: char| !ch.is_alphanumeric());
                        cleaned.is_empty()
                            || cleaned.chars().any(|ch| ch.is_ascii_digit())
                            || month_number(cleaned).is_some()
                            || matches!(
                                cleaned.to_ascii_lowercase().as_str(),
                                "on" | "by"
                                    | "before"
                                    | "at"
                                    | "until"
                                    | "til"
                                    | "due"
                                    | "date"
                                    | "sa"
                                    | "ng"
                                    | "mga"
                                    | "hanggang"
                                    | "bago"
                                    | "am"
                            )
                    });
                    if !residual_is_value_or_label && !looks_like_sentence(line) {
                        continue;
                    }
                }
                let after_same_line = segment[found.end()..]
                    .split('\n')
                    .next()
                    .unwrap_or("")
                    .trim();
                if found.as_str().to_ascii_lowercase().ends_with("by")
                    && !after_same_line.is_empty()
                    && !after_same_line.chars().any(|ch| ch.is_ascii_digit())
                    && after_same_line.split_whitespace().count() <= 3
                {
                    continue;
                }
                let subject = sentence_before_label(segment, found.start(), found.end());
                if nearest_subject_is_paper(subject) == Some(false)
                    && !STRONG_DEADLINE_RE.is_match(found.as_str())
                {
                    hits.push((found.start(), found.end(), effective_category, 0));
                    continue;
                }
            }
            if category == DateCategory::Issue {
                let lower_found = found.as_str().to_ascii_lowercase();
                if lower_found.starts_with("issued") {
                    let after = context_after(segment, found.end(), 12);
                    if after.trim_start().to_ascii_lowercase().starts_with("by") {
                        continue;
                    }
                }
                if found.as_str().eq_ignore_ascii_case("date") {
                    let before = context_before(segment, found.start(), 32);
                    if SECONDARY_DATE_SUFFIX_RE.is_match(before.trim_end()) {
                        continue;
                    }
                    let line_start = segment[..found.start()]
                        .rfind('\n')
                        .map(|index| index + 1)
                        .unwrap_or(0);
                    let line_end = segment[line_start..]
                        .find('\n')
                        .map(|offset| line_start + offset)
                        .unwrap_or(segment.len());
                    let line_lower = segment[line_start..line_end].to_ascii_lowercase();
                    if line_lower.contains("description")
                        || line_lower.contains("descr")
                        || line_lower.contains("particulars")
                    {
                        continue;
                    }
                }
            }
            let strength = if member_since_fallback {
                250
            } else if effective_category == DateCategory::DueExpiry {
                if expiry_boilerplate {
                    0
                } else {
                    expiry_strength(found.as_str())
                }
            } else {
                0
            };
            hits.push((found.start(), found.end(), effective_category, strength));
        }
    }
    hits.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| label_priority(a.2).cmp(&label_priority(b.2)))
            .then_with(|| b.1.cmp(&a.1))
    });
    let mut labels: Vec<LabelHit> = Vec::new();
    let mut last_end = 0usize;
    for (start, end, category, strength) in hits {
        if start < last_end {
            continue;
        }
        last_end = end;
        if let Some(previous) = labels.last_mut() {
            if previous.category == category {
                previous.strength = previous.strength.max(strength);
                continue;
            }
        }
        labels.push(LabelHit { category, strength });
    }
    labels
}

fn tail_chars_slice(text: &str, max_chars: usize) -> &str {
    let count = text.chars().count();
    if count <= max_chars {
        return text;
    }
    let skip = count - max_chars;
    let start = text
        .char_indices()
        .nth(skip)
        .map(|(index, _)| index)
        .unwrap_or(text.len());
    &text[start..]
}

fn gap_is_separator(gap: &str) -> bool {
    gap.chars()
        .all(|ch| ch.is_whitespace() || matches!(ch, ',' | ';' | '/' | '|' | '-'))
}

fn classify_date_candidates(
    base: &str,
    raw: &[RawDate],
    source: DateSource,
    out: &mut Vec<DateCandidate>,
    id_document: bool,
) {
    let mut labels_before: Vec<Vec<LabelHit>> = Vec::with_capacity(raw.len());
    for index in 0..raw.len() {
        let segment_start = if index == 0 { 0 } else { raw[index - 1].span.1 };
        let segment = if segment_start <= raw[index].span.0 {
            &base[segment_start..raw[index].span.0]
        } else {
            ""
        };
        let tail = tail_chars_slice(segment, 200);
        labels_before.push(labels_in_segment(tail, id_document));
    }

    let mut assigned: Vec<Option<(DateCategory, u8)>> = vec![None; raw.len()];
    let mut index = 0usize;
    while index < raw.len() {
        if labels_before[index].is_empty() {
            index += 1;
            continue;
        }
        let mut run_end = index + 1;
        while run_end < raw.len() && labels_before[run_end].is_empty() {
            let gap = &base[raw[run_end - 1].span.1..raw[run_end].span.0];
            if !gap_is_separator(gap) {
                break;
            }
            run_end += 1;
        }
        let labels = &labels_before[index];
        let run_len = run_end - index;
        if labels.len() == run_len {
            for offset in 0..run_len {
                assigned[index + offset] = Some((labels[offset].category, labels[offset].strength));
            }
        } else if labels.len() == 1
            && labels[0].category == DateCategory::Print
            && labels[0].strength == 250
        {
            assigned[index] = Some((DateCategory::Print, 250));
        } else if run_len == 1
            && labels
                .last()
                .is_some_and(|label| label.category == DateCategory::Birth)
        {
            assigned[index] = Some((DateCategory::Birth, 0));
        } else {
            for slot in assigned.iter_mut().skip(index).take(run_len) {
                *slot = Some((DateCategory::Plain, 0));
            }
        }
        index = run_end;
    }

    for (index, candidate) in raw.iter().enumerate() {
        let mut label_context = !labels_before[index].is_empty();
        let (category, reminder_strength) = match assigned[index] {
            Some(value) => value,
            None => {
                let after = context_after(base, candidate.span.1, 48);
                let trimmed = after.trim_start();
                if let Some(rest) = trimmed.strip_prefix('(') {
                    if let Some(close) = rest.find(')') {
                        let inside: String = rest[..close].chars().take(40).collect();
                        if let Some(found) = first_label(&inside) {
                            label_context = true;
                            found
                        } else {
                            (DateCategory::Plain, 0)
                        }
                    } else {
                        (DateCategory::Plain, 0)
                    }
                } else {
                    (DateCategory::Plain, 0)
                }
            }
        };
        out.push(DateCandidate {
            date: candidate.date,
            alt: candidate.alt,
            ambiguous: candidate.ambiguous,
            category,
            reminder_strength,
            source,
            order: candidate.span.0,
            has_label_context: label_context,
            from_range: candidate.from_range,
        });
    }
}

// ---------------------------------------------------------------------------
// Reminders
// ---------------------------------------------------------------------------

static DURATION_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?P<n>one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|isang|isa|dalawang|dalawa|tatlong|tatlo|apat|lima|anim|pito|walo|siyam|sampu|[0-9]{1,3})(?:\s*\(\s*[0-9]{1,2}\s*\))?\s*(?:na\s+)?(?:[- ]\s*)?(?P<unit>months?|monate?|mois|meses?|buwan|years?|yrs?|jahre?|ans?|taon|年|weeks?|woche?|linggo|週間|週|days?|tage?|dias?|día|jours?|jour|araw|日|か月|カ月|ヶ月)\b")
        .expect("duration regex should compile")
});

static DURATION_ANCHOR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:warranty|warranties|warranted|guarantee|guaranteed|guarantees|garantie|garantia|garanzia|gewährleistung|gewahrleistung|coverage|covers?|covered|valid\s+for|good\s+for|validade|válida|validez|valid|tagal|garantiya|保証期間|保証)\b")
        .expect("duration anchor regex should compile")
});

static WARRANTY_DURATION_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:warranty|warranties|warranted|garantie|garantia|garanzia|gewährleistung|gewahrleistung|garantiya|保証期間|保証)\b")
        .expect("warranty duration regex should compile")
});

static RETURN_POLICY_CONTEXT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:returns?|exchanges?|refunds?)\b[^\r\n]{0,30}\b(?:accepted|policy|window|period|allowed)\b|\b(?:returns?|exchanges?|refunds?)[ \t]+(?:policy|window|period)\b")
        .expect("return policy context regex should compile")
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DurationUnit {
    Months,
    Days,
}

fn duration_number(raw: &str) -> Option<u32> {
    match raw.to_ascii_lowercase().as_str() {
        "one" => Some(1),
        "two" => Some(2),
        "three" => Some(3),
        "four" => Some(4),
        "five" => Some(5),
        "six" => Some(6),
        "seven" => Some(7),
        "eight" => Some(8),
        "nine" => Some(9),
        "ten" => Some(10),
        "eleven" => Some(11),
        "twelve" => Some(12),
        "isa" | "isang" => Some(1),
        "dalawa" | "dalawang" => Some(2),
        "tatlo" | "tatlong" => Some(3),
        "apat" => Some(4),
        "lima" => Some(5),
        "anim" => Some(6),
        "pito" => Some(7),
        "walo" => Some(8),
        "siyam" => Some(9),
        "sampu" => Some(10),
        other => other.parse().ok(),
    }
}

fn find_duration_offset(text: &str, doc_kind: DocKind) -> Option<(DurationUnit, u32)> {
    for found in DURATION_RE.captures_iter(text) {
        let Some(full) = found.get(0) else { continue };
        let Some(number) = found.name("n").and_then(|m| duration_number(m.as_str())) else {
            continue;
        };
        let Some(unit_capture) = found.name("unit") else {
            continue;
        };
        let before = context_before(text, full.start(), 64);
        let after = context_after(text, full.end(), 40);
        let context = format!("{before} {after}");
        if RETURN_POLICY_CONTEXT_RE.is_match(&context) {
            continue;
        }
        let anchored = if doc_kind == DocKind::Receipt {
            WARRANTY_DURATION_RE.is_match(&context)
        } else {
            DURATION_ANCHOR_RE.is_match(&context) || doc_kind == DocKind::Warranty
        };
        if !anchored {
            continue;
        }
        let lower = unit_capture.as_str().to_ascii_lowercase();
        if matches!(lower.as_str(), "年" | "日" | "月") {
            let before_char = text[..full.start()].chars().next_back();
            let after_char = text[full.end()..].chars().next();
            if matches!(before_char, Some('和' | '成' | '昭' | '大' | '明'))
                || (matches!(lower.as_str(), "日") && matches!(before_char, Some('月' | '年')))
                || before_char.is_some_and(|ch| ch.is_ascii_digit())
                || after_char.is_some_and(|ch| ch.is_ascii_digit())
            {
                continue;
            }
        }
        if lower.starts_with("month")
            || matches!(
                lower.as_str(),
                "monat" | "monate" | "mois" | "mes" | "meses"
            )
            || lower == "buwan"
            || matches!(lower.as_str(), "か月" | "カ月" | "ヶ月")
        {
            let months = number;
            if (1..=1200).contains(&months) {
                return Some((DurationUnit::Months, months));
            }
        } else if lower.starts_with("year")
            || lower.starts_with("yr")
            || matches!(lower.as_str(), "jahr" | "jahre" | "an" | "ans" | "年")
            || lower == "taon"
        {
            let months = number.saturating_mul(12);
            if (1..=1200).contains(&months) {
                return Some((DurationUnit::Months, months));
            }
        } else if lower.starts_with("week")
            || matches!(lower.as_str(), "woche" | "wochen" | "週間" | "週")
            || lower == "linggo"
        {
            let days = number.saturating_mul(7);
            if (1..=36_500).contains(&days) {
                return Some((DurationUnit::Days, days));
            }
        } else {
            let days = number;
            if (1..=36_500).contains(&days) {
                return Some((DurationUnit::Days, days));
            }
        }
    }
    None
}

fn add_duration(anchor: NaiveDate, unit: DurationUnit, amount: u32) -> Option<NaiveDate> {
    match unit {
        DurationUnit::Months => anchor.checked_add_months(Months::new(amount)),
        DurationUnit::Days => anchor.checked_add_days(Days::new(u64::from(amount))),
    }
}

fn bare_id_expiry_date(text: &str, order: DateOrder) -> Option<NaiveDate> {
    let caps = BARE_EXP_DATE_RE.captures(text)?;
    let raw = caps.get(1)?.as_str();
    let mut unclear_range = false;
    let mut candidates = Vec::new();
    collect_candidates(
        raw,
        DateSource::Text,
        order,
        &mut unclear_range,
        &mut candidates,
        true,
    );
    candidates.first().map(|candidate| candidate.date)
}

fn reminder_kind(doc_kind: DocKind) -> ReminderKind {
    match doc_kind {
        DocKind::Warranty => ReminderKind::Warranty,
        DocKind::Bill => ReminderKind::Bill,
        DocKind::Id => ReminderKind::Id,
        _ => ReminderKind::Other,
    }
}

// ---------------------------------------------------------------------------
// Merchant / item extraction
// ---------------------------------------------------------------------------

static STORE_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)^[ \t]*(?:merchant|store|shop|supplier|biller|issuer|provider|company|landlord|lessor|school|clinic|hospital|laboratory|lab|office)[ \t]*[:\-][ \t]*([^\r\n]{1,100})$")
        .expect("store label regex should compile")
});

static ISSUER_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[ \t]*(issued[ \t]+by|billed[ \t]+by|sold[ \t]+by|received[ \t]+by|from)(?:[ \t]*[:\-][ \t]*(.*)|[ \t]*)$")
        .expect("issuer label regex should compile")
});

static RECIPIENT_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[ \t]*(billed[ \t]+to|bill[ \t]+to|sold[ \t]+to|received[ \t]+from|ship(?:ped)?[ \t]+to|deliver(?:ed)?[ \t]+to|customer|to)(?:[ \t]*[:\-][ \t]*(.*)|[ \t]*)$")
        .expect("recipient label regex should compile")
});

static TO_SPACE_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[ \t]*to[ \t]+[^:\-]").expect("to space line regex should compile")
});

static FROM_SPACE_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[ \t]*from[ \t]+[^:\-]").expect("from space line regex should compile")
});

static TO_PARTY_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[ \t]*(?:transfer(?:red)?[ \t]+to|sent[ \t]+to|send[ \t]+to|paid[ \t]+to|recipient|payee|beneficiary|to)(?:[ \t]*[:\-][ \t]*(.*)|[ \t]+(.+)|[ \t]*)$")
        .expect("to party line regex should compile")
});

static LETTERHEAD_ADDRESS_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:brgy\.?|barangay|purok|sitio|street|st\.?|road|rd\.?|avenue|ave\.?|lane|drive|boulevard|blvd\.?|city|province|municipality)\b")
        .expect("letterhead address regex should compile")
});

static LETTERHEAD_TIN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:vat[ \t]*(?:reg\.?|registered)?[ \t]*tin|tin|tax[ \t]+identification[ \t]+number)\b[ \t:.-]*[0-9]")
        .expect("letterhead tin regex should compile")
});

static PARTY_STORE_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)^[ \t]*(?:vendor|seller)[ \t]*[:\-][ \t]*([^\r\n]{1,100})$")
        .expect("party store label regex should compile")
});

static ITEM_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)^[ \t]*(?:(?:item|items|product|purchase[ \t]+item)[ \t]*[:\-][ \t]*|(?:in[ \t]+payment[ \t]+for|payment[ \t]+for)[ \t]*[:\-]?[ \t]*|(?:description|particulars|merchandise|binili)(?:[ \t]*[:\-][ \t]*|[ \t]+)|re[ \t]*:[ \t]*)([^\r\n]{1,80})$")
        .expect("item label regex should compile")
});

static ITEM_TABLE_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(description|descr|desc|particulars|item|service|details|product|rate|status|amount|amt|total|price)\s*:")
        .expect("item table label regex should compile")
});

static EMAIL_SUBJECT_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)^[ \t]*(?:subject|regarding)[ \t]*[:\-][ \t]*([^\r\n]{1,80})$")
        .expect("email subject label regex should compile")
});

static PLAIN_PRODUCT_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)^[ \t]*product[ \t]+([^\r\n]{1,80})$")
        .expect("plain product label regex should compile")
});

static PRODUCT_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)^[ \t]*(?:tool[ \t]*/[ \t]*equipment|equipment|furniture|system|device|battery|medication)[ \t]*[:\-][ \t]*([^\r\n]{1,80})$")
        .expect("product label regex should compile")
});

static MODEL_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)^[ \t]*model(?:[ \t]+(?:name|no\.?))?[ \t]*[:\-][ \t]*([^\r\n]{1,80})$")
        .expect("model label regex should compile")
});

static PRICED_AMOUNT_TOKEN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:[0-9]{1,3}(?:,[0-9]{3})+(?:\.[0-9]{1,2})?|[0-9]+\.[0-9]{1,2})")
        .expect("priced amount token regex should compile")
});

static ITEM_AMOUNT_TOKEN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:[0-9OoIl]{1,3}(?:,[0-9OoIl]{3})+(?:\.[0-9OoIl]{1,2})?|[0-9OoIl]*[0-9][0-9OoIl]*\.[0-9OoIl]{1,2})",
    )
    .expect("item amount token regex should compile")
});

static AGENCY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:department[ \t]+of[ \t]+foreign[ \t]+affairs|land[ \t]+transportation[ \t]+office|philippine[ \t]+statistics[ \t]+authority|professional[ \t]+regulation[ \t]+commission|social[ \t]+security[ \t]+system|pag-?ibig(?:[ \t]+fund)?|philhealth|bureau[ \t]+of[ \t]+internal[ \t]+revenue|commission[ \t]+on[ \t]+elections|city[ \t]+government[ \t]+of[ \t]+[A-Za-z][A-Za-z ]{1,30}|municipality[ \t]+of[ \t]+[A-Za-z][A-Za-z ]{1,30})\b")
        .expect("agency regex should compile")
});

static SAMPLE_MARKER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:sample|specimen)\b").expect("sample marker regex should compile")
});

static NON_STORE_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^[^A-Za-z0-9]*(?:this\s+is\s+not\b|thank(?:s|\s+you)\b|salamat\b|(?:job|work)\s+order\b|service\s*&\s*[A-Za-z ]*\b(?:charges?|fees?)\b|(?:service|billing)\s+(?:period|from)\b|(?:cover(?:age)?|policy|insurance|period)\s+(?:period|from|between)\b|(?:vat|tin|abn|bsb|gst|gstin|cgst|sgst|trn|rfc|ssn|ein|pan|uen|acn|nif|iban|swift)\b(?:[ \t]+(?:no\.?|number|reg\.?|id|#|sample|specimen)[^\r\n]*|[^\r\n]*[0-9])|(?:bank\s+(?:account|no\.?|number)|tax\s+(?:id|no\.?|number))\b)|\b(?:medicare|philhealth)\b[^\n]*\bcard\b|\bhealth\s+card\b|\bmedical\s+(?:card|record)\b|\b(?:membership|loyalty|discount|benefit|insurance|health|medical|id|identity|identification)\b[^\n]*\bcard\b|\b(?:notes?|summary|details?)\b\s*$|\b(?:holiday|clearance|year-?end|mega|special|flash)\s+sale\b|\bsale\s+ends\b|\b\d+\s*%\s*off\b)")
        .expect("non store line regex should compile")
});

static PLACEHOLDER_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[^A-Za-z0-9]*(?:sample|specimen|not\s+a\s+real\b|not\s+valid\b|placeholder\b|void\b|counterfeit\b)")
        .expect("placeholder line regex should compile")
});

static GENERIC_DOC_TITLE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:(?:official\s+|opisyal\s+na\s+|sales\s+|commercial\s+|billing\s+|cash\s+)?(?:receipt|resibo|invoice|bill)|(?:electricity|electric|power|water|internet|phone|utility|billing)?\s*bill|statement\s+of\s+account|billing\s+statement|credit\s+card\s+statement|warranty(?:\s+(?:card|certificate))?|certificate\s+of\s+warranty|limited\s+warranty|passport|pasaporte|driver['’]?s?\s+licen[cs]e|unified\s+multi-?purpose\s+id|umid|national\s+id|government\s+id|resident\s+pass|philippine\s+identification(?:\s+card)?|philippine\s+id|prescription|reseta|laboratory\s+(?:result|report)|lab\s+(?:result|report)|medical\s+(?:certificate|abstract)|certificate\s+of\s+live\s+birth|certificate\s+of\s+birth|live\s+birth(?:\s+certificate)?|birth\s+certificate|marriage\s+certificate|certificate\s+of\s+marriage|diploma|land\s+title|certificate\s+of\s+title|transfer\s+certificate\s+of\s+title|certificate\s+of\s+registration|registration\s+certificate|(?:admission|acceptance|enrollment|school|scholarship)?\s*letter(?:\s+of\s+.*)?|lease\s+agreement|rental\s+agreement|(?:rental|lease)[ \t]*contract|contract(?:\s+of\s+lease)?|page\s+\d+|republic\s+of\s+the\s+philippines|republika\s+ng\s+pilipinas|republica\s+de\s+filipinas|(?:original|duplicate)(?:[ \t]+for[ \t]+\w+)?|triplicate[ \t]+for[ \t]+\w+|(?:duplicate|merchant|store|cardholder)[ \t]+copy|re-?print|welcome(?:[ \t]+to)?|customer\s+copy|acknowledg(?:e)?ment\s+receipt|summary|details?|document|documents|paper|scan|file|attachment|untitled|form|(?:pamilihan[ \t]*/[ \t]*)?(?:grocery|shopping)[ \t]*list|to-?do[ \t]*list|(?:final|past\s+due|overdue|rent|payment|urgent|important|reminder|renewal|expiry|disconnection)?\s*(?:notice|reminder|demand)|payslip|pay\s*slip|timesheet|time\s*sheet|boarding\s+pass|(?:gym|membership|loyalty|discount)\s+card|(?:order|purchase)[ \t]*confirmation|purchase[ \t]*order|(?:tax|repair|service|charge|delivery)[ \t]*invoice|(?:sales|delivery)[ \t]*receipt|warranty[ \t]*(?:card|certificate)|certificate[ \t]*of[ \t]*warranty|limited[ \t]*warranty|extended[ \t]*warranty|guarantee[ \t]*(?:certificate|card|slip|document)|discharge[ \t]*summary|pathology[ \t]*report|laboratory[ \t]*(?:result|report)|lab[ \t]*(?:result|report)|medical[ \t]*(?:report|certificate|abstract)|barangay[ \t]*clearance|business[ \t]*permit|mayor['’]?s?[ \t]*permit|transcript[ \t]*of[ \t]*records|demand[ \t]*letter|(?:rental|lease)[ \t]*agreement|contract[ \t]*of[ \t]*lease|(?:covid(?:-?[0-9]+)?[ \t]+)?vaccination[ \t]*(?:record|card)|certified[ \t]+copy[ \t]+of[ \t]+an[ \t]+entry|birth|insurance[ \t]*policy|policy[ \t]*schedule|government[ \t]*notice|notice[ \t]*(?:of[ \t]*assessment)?|tax[ \t]*assessment|statement[ \t]*of[ \t]*account|billing[ \t]*statement|credit[ \t]*card[ \t]*statement|bank[ \t]*statement|account[ \t]*statement)$")
        .expect("generic title regex should compile")
});

static DOCUMENT_TITLE_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[ \t]*(?:(?:sales|official|service|billing|commercial|cash|delivery|acknowledg(?:e)?ment)[ \t]+)?(?:invoice|receipt)(?:[ \t]*(?:(?:no\.?|number|nr\.?|#)[ \t]*)?[A-Za-z0-9][A-Za-z0-9./-]{0,24})?[ \t]*$|^[ \t]*statement[ \t]+of[ \t]+account(?:[ \t]*(?:(?:no\.?|number|nr\.?|#)[ \t]*)?[A-Za-z0-9][A-Za-z0-9./-]{0,24})?[ \t]*$")
        .expect("document title line regex should compile")
});

fn strip_sample_markers(line: &str) -> String {
    let replaced = SAMPLE_MARKER_RE.replace_all(line, " ");
    let collapsed = collapse_spaces(&replaced);
    collapsed
        .trim_matches(|ch: char| !ch.is_alphanumeric())
        .trim()
        .to_string()
}

fn fold_latin_word(word: &str) -> String {
    let mut out = String::new();
    for ch in word.chars().flat_map(char::to_lowercase) {
        match ch {
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => out.push('a'),
            'é' | 'è' | 'ê' | 'ë' => out.push('e'),
            'í' | 'ì' | 'î' | 'ï' => out.push('i'),
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' => out.push('o'),
            'ú' | 'ù' | 'û' | 'ü' => out.push('u'),
            'ç' => out.push('c'),
            'ñ' => out.push('n'),
            'ý' | 'ÿ' => out.push('y'),
            'ø' => out.push('o'),
            'ß' => out.push_str("ss"),
            'æ' => out.push_str("ae"),
            'œ' => out.push_str("oe"),
            other => out.push(other),
        }
    }
    out
}

fn is_placeholder_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return true;
    }
    let has_sample_marker = SAMPLE_MARKER_RE.is_match(trimmed);
    if !has_sample_marker && PLACEHOLDER_LINE_RE.is_match(trimmed) {
        return true;
    }
    let probe = strip_sample_markers(trimmed);
    if probe.is_empty() {
        return true;
    }
    let tokens: Vec<String> = probe
        .split_whitespace()
        .map(|word| fold_latin_word(word.trim_matches(|ch: char| !ch.is_alphanumeric())))
        .filter(|word| !word.is_empty())
        .collect();
    if tokens.is_empty() {
        return true;
    }
    has_sample_marker
        && tokens.iter().all(|token| {
            matches!(
                token.as_str(),
                "sample"
                    | "specimen"
                    | "copy"
                    | "void"
                    | "placeholder"
                    | "only"
                    | "for"
                    | "not"
                    | "a"
                    | "an"
                    | "real"
                    | "document"
                    | "valid"
                    | "no"
                    | "non"
            )
        })
}

fn line_is_payment_heading(line: &str) -> bool {
    let tokens: Vec<String> = line
        .split_whitespace()
        .map(|word| fold_latin_word(word.trim_matches(|ch: char| !ch.is_alphanumeric())))
        .filter(|word| !word.is_empty())
        .collect();
    if tokens.is_empty() {
        return false;
    }
    const CORE: &[&str] = &[
        "payment",
        "payments",
        "pay",
        "paid",
        "bayad",
        "pago",
        "paiement",
        "zahlung",
        "pagamento",
        "pembayaran",
        "betaling",
    ];
    if !tokens.iter().any(|token| CORE.contains(&token.as_str())) {
        return false;
    }
    tokens.iter().all(|token| {
        CORE.contains(&token.as_str())
            || matches!(
                token.as_str(),
                "mode"
                    | "method"
                    | "methods"
                    | "type"
                    | "status"
                    | "state"
                    | "details"
                    | "detail"
                    | "info"
                    | "information"
                    | "of"
                    | "by"
                    | "via"
                    | "with"
                    | "through"
                    | "using"
                    | "received"
                    | "made"
                    | "total"
                    | "amount"
                    | "bdo"
                    | "bpi"
                    | "cash"
                    | "card"
                    | "debit"
                    | "credit"
                    | "online"
                    | "bank"
                    | "transfer"
                    | "tendered"
                    | "change"
                    | "sukli"
                    | "efectivo"
                    | "bar"
                    | "geld"
                    | "especes"
                    | "cashless"
                    | "gcash"
                    | "maya"
                    | "paymaya"
                    | "paypal"
                    | "grabpay"
                    | "visa"
                    | "mastercard"
                    | "amex"
                    | "jcb"
                    | "ewallet"
                    | "instapay"
                    | "pesonet"
                    | "upi"
                    | "paynow"
                    | "paylah"
                    | "gpay"
                    | "apple"
                    | "google"
                    | "cod"
                    | "collection"
                    | "reference"
                    | "ref"
                    | "no"
                    | "number"
                    | "date"
                    | "time"
            )
    })
}

fn line_is_parking_or_ticket_heading(line: &str) -> bool {
    let probe = strip_sample_markers(line.trim());
    let base = strip_title_reference(&probe);
    let tokens: Vec<String> = base
        .split_whitespace()
        .map(|word| fold_latin_word(word.trim_matches(|ch: char| !ch.is_alphanumeric())))
        .filter(|word| !word.is_empty())
        .collect();
    if tokens.is_empty() {
        return false;
    }
    const HEADING_WORDS: &[&str] = &[
        "parking",
        "ticket",
        "tickets",
        "area",
        "lot",
        "entry",
        "exit",
        "fee",
        "fees",
        "receipt",
        "slip",
        "level",
        "zone",
        "space",
        "public",
        "visitor",
        "covered",
        "open",
        "admission",
        "boarding",
        "pass",
        "valet",
        "basement",
        "gate",
        "garage",
        "structure",
        "coupon",
        "stub",
        "park",
    ];
    let has_core = tokens.iter().any(|token| {
        matches!(
            token.as_str(),
            "parking" | "ticket" | "tickets" | "admission" | "boarding" | "park"
        )
    });
    has_core
        && tokens
            .iter()
            .all(|token| HEADING_WORDS.contains(&token.as_str()))
}

fn line_is_sale_banner(line: &str) -> bool {
    let tokens: Vec<String> = line
        .split_whitespace()
        .map(|word| fold_latin_word(word.trim_matches(|ch: char| !ch.is_alphanumeric())))
        .filter(|word| !word.is_empty())
        .collect();
    if tokens.is_empty() {
        return false;
    }
    let has_sale_word = tokens.iter().any(|token| {
        matches!(
            token.as_str(),
            "sale"
                | "promo"
                | "promos"
                | "promotion"
                | "promotions"
                | "offer"
                | "offers"
                | "discount"
                | "discounts"
                | "clearance"
                | "bargain"
                | "bargains"
                | "deal"
                | "deals"
                | "markdown"
                | "savings"
                | "save"
                | "off"
                | "buy"
        )
    });
    if !has_sale_word {
        return false;
    }
    tokens.iter().all(|token| {
        matches!(
            token.as_str(),
            "sale"
                | "sales"
                | "big"
                | "huge"
                | "mega"
                | "super"
                | "special"
                | "flash"
                | "holiday"
                | "christmas"
                | "xmas"
                | "year"
                | "end"
                | "yearend"
                | "clearance"
                | "storewide"
                | "store"
                | "wide"
                | "today"
                | "now"
                | "only"
                | "new"
                | "arrival"
                | "arrivals"
                | "limited"
                | "time"
                | "weekend"
                | "summer"
                | "monsoon"
                | "stock"
                | "red"
                | "hot"
                | "promo"
                | "promos"
                | "promotion"
                | "promotions"
                | "offer"
                | "offers"
                | "discount"
                | "discounts"
                | "bargain"
                | "bargains"
                | "deal"
                | "deals"
                | "markdown"
                | "savings"
                | "save"
                | "off"
                | "up"
                | "to"
                | "buy"
                | "get"
                | "take"
                | "free"
                | "one"
                | "two"
                | "three"
                | "lowest"
                | "low"
                | "best"
                | "price"
                | "prices"
                | "drop"
                | "drops"
                | "final"
                | "days"
                | "day"
                | "last"
                | "chance"
                | "exclusive"
                | "member"
                | "members"
                | "more"
                | "for"
                | "less"
                | "all"
                | "items"
                | "item"
                | "everything"
                | "must"
                | "go"
                | "going"
                | "on"
                | "at"
                | "in"
                | "the"
                | "a"
                | "an"
                | "and"
                | "plus"
                | "bonus"
                | "extra"
                | "half"
        ) || token.chars().all(|ch| ch.is_ascii_digit())
    })
}

fn is_split_heading_line(line: &str) -> bool {
    let words: Vec<String> = line
        .split_whitespace()
        .map(|word| fold_latin_word(word.trim_matches(|ch: char| !ch.is_alphanumeric())))
        .filter(|word| !word.is_empty())
        .collect();
    if words.len() < 2 || words.len() > 4 {
        return false;
    }
    const PREFIX_HEADS: &[&str] = &[
        "state",
        "government",
        "office",
        "department",
        "ministry",
        "bureau",
        "province",
        "city",
        "municipality",
        "county",
        "district",
        "republic",
        "commonwealth",
        "board",
        "commission",
        "authority",
        "council",
        "court",
        "registry",
        "embassy",
        "consulate",
        "faculty",
        "school",
        "college",
        "university",
        "kingdom",
        "territory",
        "union",
        "division",
        "bank",
        "house",
        "order",
        "society",
        "institute",
        "academy",
        "hospital",
        "church",
        "temple",
        "estado",
        "gobierno",
        "oficina",
        "departamento",
        "ministerio",
        "provincia",
        "ciudad",
        "municipio",
        "condado",
        "distrito",
        "republica",
        "reino",
        "consulado",
        "embajada",
        "universidad",
        "colegio",
        "escuela",
        "pamahalaan",
        "tanggapan",
        "opisina",
        "lalawigan",
        "bayan",
        "lungsod",
    ];
    const CONNECTORS: &[&str] = &["of", "de", "del", "di", "da", "ng"];
    const ARTICLES: &[&str] = &["the", "la", "le", "el", "mga"];
    if !PREFIX_HEADS.contains(&words[0].as_str()) {
        return false;
    }
    let last = words.last().map(String::as_str).unwrap_or("");
    if CONNECTORS.contains(&last) {
        return true;
    }
    if words.len() >= 3 {
        let second_last = words[words.len() - 2].as_str();
        return ARTICLES.contains(&last) && CONNECTORS.contains(&second_last);
    }
    false
}

fn split_heading_continuation_is_name(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > MAX_LINE_CHARS
        || trimmed.contains(':')
        || trimmed.contains('@')
        || trimmed.contains("://")
        || trimmed.chars().any(|ch| ch.is_ascii_digit())
    {
        return false;
    }
    if is_placeholder_line(trimmed)
        || line_is_non_store_line(trimmed)
        || is_document_title_line(trimmed)
        || is_split_heading_line(trimmed)
    {
        return false;
    }
    let words: Vec<&str> = trimmed.split_whitespace().collect();
    if words.is_empty() || words.len() > 8 {
        return false;
    }
    if looks_like_sentence(trimmed)
        || GENERIC_FIELD_LINE_RE.is_match(trimmed)
        || trimmed.starts_with('-')
        || trimmed.starts_with('*')
    {
        return false;
    }
    let alpha_count = trimmed.chars().filter(|ch| ch.is_alphabetic()).count();
    alpha_count >= 2 && !is_generic_document_word(trimmed)
}

fn join_split_heading(prefix: &str, lines: &[&str], index: usize) -> Option<String> {
    let prefix = heading_store_line(prefix);
    if !is_split_heading_line(prefix) {
        return None;
    }
    let next = lines
        .iter()
        .skip(index + 1)
        .map(|line| heading_store_line(line))
        .find(|line| !line.trim().is_empty())?;
    if !split_heading_continuation_is_name(next) {
        return None;
    }
    let combined = format!("{prefix} {}", next.trim());
    clean_store_value(&combined, MAX_STORE_CHARS)
}

fn line_is_country_or_place_only(line: &str) -> bool {
    let folded = fold_latin_word(
        line.trim()
            .trim_matches(|ch: char| !ch.is_alphanumeric() && !ch.is_whitespace()),
    );
    let collapsed = folded.split_whitespace().collect::<Vec<_>>().join(" ");
    const PLACES: &[&str] = &[
        "united kingdom",
        "uk",
        "united states",
        "united states of america",
        "usa",
        "philippines",
        "republic of the philippines",
        "pilipinas",
        "republika ng pilipinas",
        "canada",
        "australia",
        "new zealand",
        "singapore",
        "malaysia",
        "indonesia",
        "india",
        "japan",
        "south korea",
        "germany",
        "deutschland",
        "france",
        "spain",
        "espana",
        "italy",
        "italia",
        "portugal",
        "brazil",
        "brasil",
        "netherlands",
        "nederland",
        "belgium",
        "switzerland",
        "austria",
        "sweden",
        "norway",
        "denmark",
        "finland",
        "ireland",
        "mexico",
        "argentina",
        "chile",
        "colombia",
        "peru",
        "south africa",
        "nigeria",
        "kenya",
        "egypt",
        "saudi arabia",
        "united arab emirates",
        "uae",
        "qatar",
        "thailand",
        "vietnam",
        "viet nam",
        "taiwan",
        "hong kong",
        "china",
        "pakistan",
        "bangladesh",
        "sri lanka",
        "nepal",
    ];
    PLACES.contains(&collapsed.as_str())
}

fn line_is_non_store_line(line: &str) -> bool {
    let trimmed = line.trim();
    NON_STORE_LINE_RE.is_match(trimmed)
        || line_is_payment_heading(trimmed)
        || line_is_parking_or_ticket_heading(trimmed)
        || line_is_sale_banner(trimmed)
}

fn is_document_title_line(line: &str) -> bool {
    let trimmed = line.trim();
    let probe = strip_sample_markers(trimmed);
    if line_is_non_payment_title(trimmed)
        || DOCUMENT_TITLE_LINE_RE.is_match(&probe)
        || GENERIC_DOC_TITLE_RE.is_match(&probe)
        || RECEIPT_TITLE_RE.is_match(trimmed)
    {
        return true;
    }
    let base = strip_title_reference(&probe);
    let base_words: Vec<String> = base
        .split_whitespace()
        .map(|word| fold_latin_word(word.trim_matches(|ch: char| !ch.is_alphanumeric())))
        .filter(|word| !word.is_empty())
        .collect();
    if base_words.is_empty() || base_words.len() > 8 {
        return false;
    }
    const STORE_PLACE_WORDS: &[&str] = &[
        "eyewear",
        "optic",
        "optics",
        "optometry",
        "stationery",
        "realty",
        "properties",
        "motors",
        "auto",
        "automotive",
        "hardware",
        "electrical",
        "plumbing",
        "printing",
        "press",
        "tailor",
        "tailoring",
        "laundry",
        "cleaning",
        "spa",
        "gym",
        "fitness",
        "dental",
        "medical",
        "veterinary",
        "groceries",
        "grocery",
        "supermarket",
        "eatery",
        "diner",
        "grill",
        "kitchen",
        "bistro",
        "coffee",
        "bakery",
        "pharmacy",
        "clinic",
        "salon",
        "studio",
        "boutique",
        "fashion",
        "furniture",
        "electronics",
        "books",
        "bookstore",
        "store",
        "shops",
        "stores",
        "shop",
        "office",
        "offices",
        "authority",
        "department",
        "departments",
        "bureau",
        "commission",
        "agency",
        "ministry",
        "co",
        "ltd",
        "limited",
        "inc",
        "incorporated",
        "corp",
        "corporation",
        "llc",
        "llp",
        "plc",
        "pty",
        "pte",
        "sdn",
        "bhd",
        "gmbh",
        "frames",
        "toys",
        "market",
        "mart",
        "cafe",
        "restaurant",
        "hotel",
        "garage",
        "works",
        "supply",
        "supplies",
        "services",
        "tools",
        "garden",
        "corner",
        "world",
        "house",
        "home",
        "center",
        "centers",
        "centre",
        "centres",
        "depot",
        "outlet",
        "company",
        "companies",
        "enterprise",
        "enterprises",
        "trading",
        "holdings",
        "ventures",
        "solutions",
        "industries",
        "manufacturing",
        "group",
        "station",
        "bank",
        "mall",
    ];
    if base_words.len() >= 2
        && base_words
            .iter()
            .skip(1)
            .any(|word| STORE_PLACE_WORDS.contains(&word.as_str()))
    {
        return false;
    }
    const TITLE_TAILS: &[&str] = &[
        "notice",
        "statement",
        "statements",
        "bill",
        "bills",
        "invoice",
        "invoices",
        "receipt",
        "receipts",
        "resibo",
        "recibo",
        "quittung",
        "ricevuta",
        "scontrino",
        "beleg",
        "slip",
        "reminder",
        "demand",
        "ticket",
        "pass",
        "summary",
        "assessment",
        "schedule",
        "policy",
        "contract",
        "contracts",
        "contrato",
        "contrat",
        "vertrag",
        "contratto",
        "overeenkomst",
        "perjanjian",
        "kontrak",
        "kontrata",
        "agreement",
        "agreements",
        "kasunduan",
        "certificate",
        "certificates",
        "sertipiko",
        "certificado",
        "certificat",
        "zertifikat",
        "certificato",
        "certidao",
        "certificaat",
        "sertifikat",
        "urkunde",
        "bescheinigung",
        "zeugnis",
        "passport",
        "passports",
        "pasaporte",
        "passeport",
        "reisepass",
        "passaporto",
        "paspoort",
        "permit",
        "permits",
        "pahintulot",
        "permiso",
        "permis",
        "genehmigung",
        "permesso",
        "permissao",
        "vergunning",
        "izin",
        "licence",
        "licences",
        "license",
        "licenses",
        "lisensya",
        "licencia",
        "licencias",
        "licenca",
        "fuhrerschein",
        "patente",
        "rijbewijs",
        "form",
        "porma",
        "formulario",
        "formulaire",
        "formular",
        "modulo",
        "formulier",
        "antrag",
        "formulir",
        "pahayag",
        "estado",
        "extracto",
        "extrato",
        "releve",
        "kontoauszug",
        "estratto",
        "afschrift",
        "laporan",
        "auszug",
    ];
    let last = base_words.last().map(String::as_str).unwrap_or("");
    if TITLE_TAILS.contains(&last) {
        return true;
    }
    const DOCUMENT_HEADS: &[&str] = &[
        "agreement",
        "agreements",
        "kasunduan",
        "contrato",
        "contrat",
        "vertrag",
        "contratto",
        "overeenkomst",
        "perjanjian",
        "kontrak",
        "kontrata",
        "certificate",
        "certificates",
        "sertipiko",
        "certificado",
        "certificat",
        "zertifikat",
        "certificato",
        "certidao",
        "certificaat",
        "sertifikat",
        "urkunde",
        "bescheinigung",
        "zeugnis",
        "passport",
        "passports",
        "pasaporte",
        "passeport",
        "reisepass",
        "passaporto",
        "paspoort",
        "permit",
        "permits",
        "pahintulot",
        "permiso",
        "permis",
        "genehmigung",
        "permesso",
        "permissao",
        "vergunning",
        "izin",
        "licence",
        "licences",
        "license",
        "licenses",
        "lisensya",
        "licencia",
        "licencias",
        "licenca",
        "fuhrerschein",
        "patente",
        "rijbewijs",
        "form",
        "forms",
        "porma",
        "formulario",
        "formulaire",
        "formular",
        "modulo",
        "formulier",
        "antrag",
        "formulir",
        "pahayag",
        "estado",
        "extracto",
        "extrato",
        "releve",
        "kontoauszug",
        "estratto",
        "afschrift",
        "laporan",
        "auszug",
        "statement",
        "statements",
    ];
    if base_words.len() <= 8 && DOCUMENT_HEADS.contains(&base_words[0].as_str()) {
        return true;
    }
    false
}

static ID_TITLE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:(?:passport|pasaporte)(?:\s*/\s*(?:passport|pasaporte))?|driver['’]?s?\s+licen[cs]e|driving\s+licen[cs]e|residen(?:t|ce)\s+(?:pass|permit)|work\s+permit|resident\s+identity\s+card|unified\s+multi-?purpose\s+id|umid|national\s+id|government\s+id|philippine\s+identification(?:\s+card)?|philippine\s+id|phil-?id|philsys|philhealth\s+id|pag-?ibig\s+id|sss\s+id|prc\s+id|voter['’]?s?\s+(?:id|card)|postal\s+id|senior\s+citizen\s+(?:id|card)|osca\s+id|pwd\s+(?:id|card)|person(?:s)?\s+with\s+disabilit(?:y|ies)\s+(?:id|card)|membership\s+card|tin\s+id|identification\s+card|identity\s+card|(?:[a-z]+[ \t]+)?visa)(?:\s+(?:usa|ph|philippines|united\s+states))?$")
        .expect("id title regex should compile")
});

static GENERIC_FIELD_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[A-Za-z][A-Za-z .]{0,24}\s*:")
        .expect("generic field line regex should compile")
});

static FIELD_START_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:date|petsa|receipt|invoice|bill|account|meter|serial|phone|tel|time|amount|total|subtotal|cashier|patient|surname|given\s+name|holder|address|signature|sex|nationality|birth|license|passport|no\.|or\s+no|due|plan|result|item|quantity|issued|valid|pass\s+no|product|model)\b")
        .expect("field start regex should compile")
});

static STORE_HEADING_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:store|shop|mart|hardware|appliances?|pharmacy|clinic|hospital|health|laboratory|diagnostic|academy|school|university|college|properties|realty|cooperative|electric|power|energy|water|fiber|internet|telecom|bank|insurance|company|corporation|corp\.?|inc\.?|ltd\.?|llc|enterprises?|trading|supplies|supply|services?|restaurant|cafe|bakery|grocer(?:y|ies)|market|tindahan|botika|ospital|residences?|housing|lettings?|holdings?|group|office|department|authority|commission|bureau|board|ministry|agency|institute|supermarkets?|hypermarkets?|minimarts?)\b")
        .expect("store heading regex should compile")
});

static ADDRESS_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*\d+[A-Za-z]?(?:[/-]\d+)?\s+.*\b(?:street|st\.?|road|rd\.?|avenue|ave\.?|lane|drive|dr\.?|boulevard|blvd\.?|highway|hwy\.?)\b.*(?:,|\b(?:city|province|purok|barangay|brgy|blk|block|lot|unit|floor)\b)")
        .expect("address line regex should compile")
});

static SENTENCE_START_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:this|that|these|those|please|dear|if|when|while|between|we|our|your|you|they|he|she|it|there|here|any|all|not|no)\b")
        .expect("sentence start regex should compile")
});

static LEADING_DATE_PREFIX_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:\d{4}[-_.]\d{1,2}[-_.]\d{1,2}|\d{8})[-_. ]+")
        .expect("leading date prefix regex should compile")
});

static BILL_ELECTRIC_HINT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:electricity|electric|kuryente|koryente|power)\b")
        .expect("electric hint regex should compile")
});
static BILL_WATER_HINT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:water|tubig)\b").expect("water hint regex should compile")
});
static BILL_INTERNET_HINT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:internet|fiber|broadband|wifi|dsl)\b")
        .expect("internet hint regex should compile")
});
static BILL_PHONE_HINT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:phone|mobile|postpaid|telecom|globe|smart|dito)\b")
        .expect("phone hint regex should compile")
});

fn bill_phone_hint(text: &str) -> bool {
    let mut first_line = true;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let is_first = first_line;
        first_line = false;
        if !BILL_PHONE_HINT_RE.is_match(trimmed) {
            continue;
        }
        if is_first {
            let lower = trimmed.to_ascii_lowercase();
            let has_service_word = [
                "bill",
                "statement",
                "invoice",
                "notice",
                "plan",
                "service",
                "account",
            ]
            .iter()
            .any(|word| lower.contains(word));
            if !has_service_word {
                continue;
            }
        }
        return true;
    }
    false
}

static TENANCY_HINT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:rent|tenant|lease|landlord|upahan|paupa)\b")
        .expect("tenancy hint regex should compile")
});
static SCHOOL_HINT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:school|academy|university|college|enrollment|tuition|student|registrar|matricula)\b")
        .expect("school hint regex should compile")
});

const SMALL_WORDS: &[&str] = &[
    "a", "an", "and", "as", "at", "but", "by", "for", "from", "in", "into", "nor", "of", "on",
    "or", "per", "the", "to", "via", "with", "vs", "de", "la", "del", "da", "di", "ni", "nina",
    "ng", "sa", "mga", "y", "und", "e",
];

const FOREIGN_ARTICLES: &[&str] = &[
    "el", "la", "le", "les", "los", "las", "de", "du", "der", "die", "das", "il", "lo",
];

const KNOWN_ACRONYMS: &[&str] = &[
    "SSS", "BIR", "IBM", "LTO", "PRC", "DFA", "DTI", "DOH", "DOLE", "TESDA", "CHED", "BSP", "BDO",
    "BPI", "PNB", "PLDT", "SM", "DPWH", "NBI", "NEA", "COA", "BOC", "LRA", "PSA", "NSO", "ID",
    "OR", "CR", "VAT", "TIN", "DVLA",
];

fn scrub_sensitive_numbers(input: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut pending: Vec<&str> = Vec::new();
    let mut pending_digits = 0usize;

    for token in input.split_whitespace() {
        if is_number_like_token(token) {
            pending.push(token);
            pending_digits += numeric_count(token);
            continue;
        }
        if pending_digits < 5 {
            kept.append(&mut pending);
        } else {
            pending.clear();
        }
        pending_digits = 0;
        if !is_sensitive_token(token) {
            kept.push(token);
        }
    }
    if pending_digits < 5 {
        kept.append(&mut pending);
    }
    kept.join(" ")
}

fn numeric_count(token: &str) -> usize {
    token.chars().filter(|ch| ch.is_numeric()).count()
}

fn is_number_like_token(token: &str) -> bool {
    let mut has_digit = false;
    for ch in token.chars() {
        if ch.is_numeric() {
            has_digit = true;
        } else if !matches!(
            ch,
            '-' | '.' | ',' | '/' | '(' | ')' | '#' | ':' | '+' | '_'
        ) {
            return false;
        }
    }
    has_digit
}

fn is_sensitive_token(token: &str) -> bool {
    let digits = numeric_count(token);
    if digits >= 5 {
        return true;
    }
    let has_letters = token.chars().any(|ch| ch.is_alphabetic());
    has_letters && digits >= 5
}

fn collapse_spaces(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    input.chars().take(max_chars).collect()
}

fn trim_field_punctuation(input: &str) -> &str {
    input.trim_matches(|ch: char| {
        matches!(
            ch,
            '.' | ','
                | ';'
                | ':'
                | '-'
                | '_'
                | '/'
                | '|'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '"'
                | '\''
        )
    })
}

fn is_all_uppercase_heading(input: &str) -> bool {
    let mut has_alpha = false;
    let mut has_upper = false;
    for ch in input.chars() {
        if ch.is_alphabetic() {
            has_alpha = true;
            if ch.is_lowercase() {
                return false;
            }
            if ch.is_uppercase() {
                has_upper = true;
            }
        }
    }
    has_alpha && has_upper
}

fn is_probable_acronym(run: &str) -> bool {
    if run.chars().any(|ch| ch.is_lowercase()) {
        return false;
    }
    if run.chars().count() <= 2 {
        return !run.eq_ignore_ascii_case("CO");
    }
    if KNOWN_ACRONYMS.contains(&run) {
        return true;
    }
    !run.chars()
        .any(|ch| matches!(ch.to_ascii_lowercase(), 'a' | 'e' | 'i' | 'o' | 'u'))
}

fn capitalize_word(lower: &str) -> String {
    let mut chars = lower.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = String::new();
    out.extend(first.to_uppercase());
    out.push_str(&chars.as_str().to_lowercase());
    out
}

fn company_ending_case(lower: &str) -> Option<&'static str> {
    match lower {
        "inc" => Some("Inc"),
        "incorporated" => Some("Incorporated"),
        "corp" => Some("Corp"),
        "corporation" => Some("Corporation"),
        "co" => Some("Co"),
        "company" => Some("Company"),
        "ltd" => Some("Ltd"),
        "limited" => Some("Limited"),
        "llc" => Some("LLC"),
        "llp" => Some("LLP"),
        "plc" => Some("PLC"),
        "pty" => Some("Pty"),
        "pte" => Some("Pte"),
        "sdn" => Some("Sdn"),
        "bhd" => Some("Bhd"),
        "berhad" => Some("Berhad"),
        "tbk" => Some("Tbk"),
        "gmbh" => Some("GmbH"),
        "sas" => Some("SAS"),
        "sarl" => Some("Sarl"),
        "srl" => Some("SRL"),
        "ag" => Some("AG"),
        "oy" => Some("Oy"),
        "aps" => Some("ApS"),
        "kk" => Some("KK"),
        "yk" => Some("YK"),
        _ => None,
    }
}

fn transform_alpha_run(run: &str, is_first: bool, is_last: bool, company_position: bool) -> String {
    let lower = run.to_lowercase();
    if company_position {
        if let Some(ending) = company_ending_case(&lower) {
            return ending.to_string();
        }
    }
    if FOREIGN_ARTICLES.contains(&lower.as_str()) {
        return capitalize_word(&lower);
    }
    if SMALL_WORDS.contains(&lower.as_str()) {
        if is_first || is_last {
            capitalize_word(&lower)
        } else {
            lower
        }
    } else if is_probable_acronym(run) {
        run.to_string()
    } else {
        capitalize_word(&lower)
    }
}

fn transform_alpha_run_ctx(
    run: &str,
    is_first: bool,
    is_last: bool,
    company_position: bool,
    after_apostrophe: bool,
    before_period: bool,
) -> String {
    if after_apostrophe && run.chars().count() == 1 {
        return run.to_lowercase();
    }
    if company_position {
        if let Some(ending) = company_ending_case(&run.to_lowercase()) {
            return ending.to_string();
        }
    }
    if before_period
        && run.chars().count() <= 3
        && !KNOWN_ACRONYMS
            .iter()
            .any(|acronym| acronym.eq_ignore_ascii_case(run))
    {
        return capitalize_word(&run.to_lowercase());
    }
    transform_alpha_run(run, is_first, is_last, company_position)
}

fn title_case_token(token: &str, is_first: bool, is_last: bool, company_position: bool) -> String {
    let mut out = String::with_capacity(token.len());
    let mut run = String::new();
    let mut after_apostrophe = false;
    for ch in token.chars() {
        if ch.is_alphabetic() {
            run.push(ch);
        } else {
            if !run.is_empty() {
                out.push_str(&transform_alpha_run_ctx(
                    &run,
                    is_first,
                    is_last,
                    company_position,
                    after_apostrophe,
                    ch == '.',
                ));
                run.clear();
            }
            out.push(ch);
            after_apostrophe = matches!(ch, '\'' | '’');
        }
    }
    if !run.is_empty() {
        out.push_str(&transform_alpha_run_ctx(
            &run,
            is_first,
            is_last,
            company_position,
            after_apostrophe,
            false,
        ));
    }
    out
}

fn token_is_trailing_annotation(token: &str) -> bool {
    let trimmed = token.trim_matches(|ch: char| !ch.is_alphanumeric());
    if trimmed.is_empty() || trimmed.chars().all(|ch| ch.is_ascii_digit()) {
        return true;
    }
    if token.trim_start().starts_with('(') {
        return true;
    }
    matches!(
        trimmed.to_lowercase().as_str(),
        "branch"
            | "store"
            | "code"
            | "outlet"
            | "counter"
            | "terminal"
            | "no"
            | "number"
            | "brgy"
            | "unit"
            | "floor"
            | "flr"
            | "bldg"
            | "building"
            | "mall"
            | "plaza"
    )
}

fn title_case_heading(input: &str) -> String {
    if !is_all_uppercase_heading(input) {
        return input.to_string();
    }
    let tokens: Vec<&str> = input.split_whitespace().collect();
    let alpha_indices: Vec<usize> = tokens
        .iter()
        .enumerate()
        .filter(|(_, token)| token.chars().any(|ch| ch.is_alphabetic()))
        .map(|(index, _)| index)
        .collect();
    let first = alpha_indices.first().copied();
    let last = alpha_indices.last().copied();
    tokens
        .iter()
        .enumerate()
        .map(|(index, token)| {
            let lower = token
                .trim_matches(|ch: char| !ch.is_alphanumeric())
                .to_lowercase();
            let next_lower = tokens
                .get(index + 1)
                .map(|next| {
                    next.trim_matches(|ch: char| !ch.is_alphanumeric())
                        .to_lowercase()
                })
                .unwrap_or_default();
            let ending_prefix = matches!(
                (lower.as_str(), next_lower.as_str()),
                ("pty", "ltd") | ("sdn", "bhd") | ("sdn", "berhad")
            );
            let trailing_annotation = Some(index) > first
                && tokens[index + 1..]
                    .iter()
                    .all(|next| token_is_trailing_annotation(next));
            title_case_token(
                token,
                Some(index) == first,
                Some(index) == last,
                Some(index) == last || ending_prefix || trailing_annotation,
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn period_breaks_sentence(text: &str) -> bool {
    const ABBREVIATIONS: &[&str] = &[
        "st", "dr", "mr", "mrs", "ms", "no", "blk", "brgy", "ave", "rd", "inc", "corp", "co",
        "ltd", "sr", "jr", "dept", "govt", "rep", "gen", "vs", "approx", "est",
    ];
    for (index, _) in text.match_indices(". ") {
        let word: String = text[..index]
            .chars()
            .rev()
            .take_while(|ch| ch.is_alphabetic())
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if !ABBREVIATIONS.contains(&word.to_ascii_lowercase().as_str()) {
            return true;
        }
    }
    false
}

fn looks_like_sentence(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower_trimmed = trimmed.to_ascii_lowercase();
    if trimmed.ends_with('.')
        && !(lower_trimmed.ends_with("inc.")
            || lower_trimmed.ends_with("corp.")
            || lower_trimmed.ends_with("co.")
            || lower_trimmed.ends_with("ltd."))
    {
        return true;
    }
    if trimmed.ends_with('!')
        || trimmed.ends_with('?')
        || trimmed.ends_with(';')
        || period_breaks_sentence(trimmed)
        || trimmed.contains("; ")
    {
        return true;
    }
    if SENTENCE_START_RE.is_match(trimmed) {
        return true;
    }
    let words: Vec<&str> = trimmed.split_whitespace().collect();
    if words.is_empty() || words.len() > 8 {
        return true;
    }
    if trimmed.to_ascii_lowercase().starts_with("the ") && words.len() >= 4 {
        return true;
    }
    if trimmed.chars().any(|ch| ch.is_lowercase()) {
        let mut saw_alpha = false;
        for word in words {
            let alpha: Vec<char> = word.chars().filter(|ch| ch.is_alphabetic()).collect();
            if alpha.is_empty() {
                continue;
            }
            if !saw_alpha {
                saw_alpha = true;
                continue;
            }
            if alpha[0].is_uppercase() {
                continue;
            }
            let lower: String = word
                .chars()
                .filter(|ch| ch.is_alphabetic())
                .flat_map(char::to_lowercase)
                .collect();
            if !SMALL_WORDS.contains(&lower.as_str()) {
                return true;
            }
        }
    }
    false
}

fn is_generic_document_word(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "document"
            | "documents"
            | "doc"
            | "paper"
            | "scan"
            | "file"
            | "attachment"
            | "untitled"
            | "form"
    )
}

fn trim_store_edge_punctuation(input: &str) -> &str {
    input.trim_matches(|ch: char| {
        ch.is_whitespace()
            || matches!(
                ch,
                '.' | ',' | ';' | ':' | '-' | '_' | '/' | '|' | '"' | '\''
            )
    })
}

fn strip_unbalanced_brackets(input: &str) -> String {
    let mut out: Vec<char> = Vec::new();
    let mut stack: Vec<(char, usize)> = Vec::new();
    for ch in input.chars() {
        match ch {
            '(' | '[' | '{' => {
                stack.push((ch, out.len()));
                out.push(ch);
            }
            ')' | ']' | '}' => {
                let expected = match ch {
                    ')' => '(',
                    ']' => '[',
                    _ => '{',
                };
                if stack.last().map(|(open, _)| *open) == Some(expected) {
                    stack.pop();
                    out.push(ch);
                }
            }
            _ => out.push(ch),
        }
    }
    if let Some((_, first_open)) = stack.first() {
        out.truncate(*first_open);
    }
    out.into_iter().collect()
}

fn is_store_code_token(token: &str, allow_alpha: bool) -> bool {
    let cleaned =
        token.trim_matches(|ch: char| matches!(ch, ',' | ';' | ':' | '.' | '"' | '\'' | '(' | ')'));
    let core = cleaned.trim_start_matches('#');
    if core.is_empty() || core.chars().count() > 12 {
        return false;
    }
    if !core
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '/' | '-' | '_'))
    {
        return false;
    }
    if company_ending_case(&core.to_ascii_lowercase()).is_some() {
        return false;
    }
    core.chars().any(|ch| ch.is_ascii_digit())
        || (allow_alpha && core.chars().any(|ch| ch.is_ascii_alphabetic()))
}

fn is_store_code_keyword(token: &str) -> bool {
    let lower = token
        .trim_matches(|ch: char| matches!(ch, '(' | ')' | ',' | ';' | ':' | '.'))
        .to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "branch"
            | "store"
            | "outlet"
            | "shop"
            | "station"
            | "kiosk"
            | "counter"
            | "booth"
            | "warehouse"
            | "depot"
    )
}

fn is_store_code_label(token: &str) -> bool {
    let lower = token
        .trim_matches(|ch: char| matches!(ch, '(' | ')' | ',' | ';' | ':' | '.' | '#'))
        .to_ascii_lowercase();
    matches!(lower.as_str(), "no" | "number" | "nr" | "code")
}

fn parenthetical_is_store_code(inner: &str) -> bool {
    let tokens: Vec<&str> = inner.split_whitespace().collect();
    if tokens.is_empty() {
        return false;
    }
    if tokens.len() == 1 && tokens[0].starts_with('#') {
        return is_store_code_token(tokens[0], true);
    }
    let last = tokens[tokens.len() - 1];
    let label = tokens.len() >= 2 && is_store_code_label(tokens[tokens.len() - 2]);
    let keyword_index = if label {
        if tokens.len() < 3 {
            return false;
        }
        tokens.len() - 3
    } else {
        if tokens.len() < 2 {
            return false;
        }
        tokens.len() - 2
    };
    is_store_code_keyword(tokens[keyword_index])
        && is_store_code_token(last, label || last.starts_with('#'))
}

fn trim_trailing_store_code(value: &str) -> String {
    let original = value.trim();
    let mut current = original.to_string();
    if current.ends_with(')') {
        if let Some(open) = current.rfind('(') {
            let inner = &current[open + 1..current.len() - 1];
            if parenthetical_is_store_code(inner) {
                let prefix = trim_store_edge_punctuation(current[..open].trim());
                if !prefix.is_empty() {
                    current = prefix.to_string();
                }
            }
        }
    }
    let tokens: Vec<&str> = current.split_whitespace().collect();
    let mut prefix_len = tokens.len();
    loop {
        if prefix_len == 0 {
            break;
        }
        let code = tokens[prefix_len - 1];
        let code_trimmed = code
            .trim_matches(|ch: char| matches!(ch, ',' | ';' | ':' | '.' | '"' | '\'' | '(' | ')'));
        if code_trimmed.is_empty() {
            break;
        }
        let bare_hash = code_trimmed.starts_with('#');
        let label_present = prefix_len >= 2 && is_store_code_label(tokens[prefix_len - 2]);
        if !is_store_code_token(code_trimmed, bare_hash || label_present) {
            break;
        }
        let mut keyword_end = prefix_len - 1;
        if label_present {
            keyword_end -= 1;
        }
        if keyword_end >= 2 && is_store_code_keyword(tokens[keyword_end - 1]) {
            let new_len = keyword_end - 1;
            if new_len == 0 {
                break;
            }
            prefix_len = new_len;
            continue;
        }
        if bare_hash && prefix_len >= 2 {
            prefix_len -= 1;
            continue;
        }
        break;
    }
    if prefix_len == tokens.len() {
        return original.to_string();
    }
    let joined = tokens[..prefix_len].join(" ");
    let prefix = trim_store_edge_punctuation(joined.trim());
    if prefix.is_empty() {
        original.to_string()
    } else {
        prefix.to_string()
    }
}

fn trim_branch_suffix(value: &str, text: &str, allow_named: bool) -> String {
    let lower = value.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut search = 0usize;
    while let Some(relative) = lower[search..].find("branch") {
        let start = search + relative;
        let end = start + "branch".len();
        search = end;
        let before_ok = start > 0 && matches!(bytes[start - 1], b' ' | b'(' | b'-' | b',' | b'_');
        let after_ok =
            end == lower.len() || matches!(bytes[end], b' ' | b')' | b',' | b'.' | b'/' | b'-');
        if !before_ok || !after_ok {
            continue;
        }
        let prefix = value[..start].trim_end_matches(|ch: char| {
            ch.is_whitespace() || matches!(ch, '(' | '-' | ',' | ':' | '_')
        });
        let suffix = value[end..]
            .trim_start_matches(|ch: char| {
                ch.is_whitespace() || matches!(ch, ')' | '-' | ',' | ':' | '_' | '.')
            })
            .trim_end_matches(|ch: char| {
                ch.is_whitespace() || matches!(ch, ')' | '.' | ',' | ';' | ':' | '_')
            });
        if prefix.is_empty() || suffix.is_empty() {
            continue;
        }
        let suffix_lower = suffix.to_ascii_lowercase();
        let numeric = suffix
            .chars()
            .next()
            .map(|ch| ch.is_ascii_digit())
            .unwrap_or(false)
            || suffix_lower.starts_with("no.")
            || suffix_lower.starts_with("number ")
            || suffix_lower.starts_with("#")
            || suffix_lower.starts_with("code ");
        let suffix_word = suffix_lower
            .split(|ch: char| !ch.is_alphanumeric())
            .find(|word| !word.is_empty())
            .unwrap_or("");
        let address_words = [
            "brgy",
            "barangay",
            "purok",
            "blk",
            "block",
            "lot",
            "street",
            "st.",
            "road",
            "rd.",
            "avenue",
            "ave.",
            "city",
            "province",
            "district",
            "town",
            "municipality",
        ];
        const BUSINESS_WORDS: &[&str] = &[
            "cafe",
            "store",
            "shop",
            "market",
            "mart",
            "pharmacy",
            "clinic",
            "bakery",
            "restaurant",
            "hotel",
            "garage",
            "works",
            "studio",
            "salon",
            "supply",
            "supplies",
            "services",
            "service",
            "tools",
            "books",
            "garden",
            "corner",
            "world",
            "house",
            "home",
            "center",
            "centre",
            "depot",
            "outlet",
            "company",
            "group",
            "station",
            "bank",
            "mall",
        ];
        let protected_word =
            BUSINESS_WORDS.contains(&suffix_word) || company_ending_case(suffix_word).is_some();
        let named_suffix = allow_named
            && !suffix_word.is_empty()
            && !protected_word
            && text.lines().any(|line| {
                let line_lower = line.to_ascii_lowercase();
                if line_lower.contains(" branch ") || line_lower.contains("(branch") {
                    return false;
                }
                address_words.iter().any(|word| line_lower.contains(word))
                    && line_lower
                        .split(|ch: char| !ch.is_alphanumeric())
                        .any(|word| word == suffix_word)
            });
        if numeric || named_suffix {
            return prefix.to_string();
        }
    }
    value.to_string()
}

fn clean_store_value(raw: &str, max_chars: usize) -> Option<String> {
    if raw.contains("__") || raw.contains('@') || raw.contains("://") {
        return None;
    }
    let collapsed = collapse_spaces(raw);
    let brackets_cleaned = strip_unbalanced_brackets(&collapsed);
    let trimmed = trim_store_edge_punctuation(brackets_cleaned.trim());
    let scrubbed = scrub_sensitive_numbers(trimmed);
    let collapsed = collapse_spaces(&scrubbed);
    let trimmed = trim_store_edge_punctuation(&collapsed);
    if trimmed.chars().filter(|ch| ch.is_alphabetic()).count() < 2
        || is_placeholder_line(trimmed)
        || is_split_heading_line(trimmed)
    {
        return None;
    }
    let titled = title_case_heading(trimmed);
    let without_code = trim_trailing_store_code(&titled);
    let edge_trimmed = trim_store_edge_punctuation(without_code.trim());
    let bounded = truncate_chars(edge_trimmed, max_chars);
    let bounded = bounded.trim_end_matches(['.', ',', ';', ':', '-', ' ']);
    if bounded.is_empty() || is_generic_document_word(bounded) {
        None
    } else {
        Some(bounded.to_string())
    }
}
const ITEM_MODIFIERS: &[&str] = &[
    "cordless",
    "wireless",
    "rechargeable",
    "stainless",
    "digital",
    "portable",
    "mini",
    "compact",
    "professional",
    "premium",
    "heavy-duty",
    "original",
    "genuine",
    "smart",
    "automatic",
    "manual",
    "foldable",
    "waterproof",
    "corded",
];

fn is_table_header_value(value: &str) -> bool {
    let words: Vec<String> = value
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| word.to_ascii_lowercase())
        .collect();
    if words.is_empty() {
        return false;
    }
    const HEADER_WORDS: &[&str] = &[
        "qty",
        "quantity",
        "price",
        "amount",
        "u",
        "amt",
        "cost",
        "uom",
        "hsn",
        "sac",
        "sr",
        "sl",
        "mrp",
        "net",
        "gross",
        "disc",
        "total",
        "subtotal",
        "desc",
        "description",
        "rate",
        "unit",
        "liter",
        "liters",
        "l",
        "item",
        "items",
        "serial",
        "model",
        "no",
        "number",
        "details",
        "particulars",
        "status",
        "code",
        "name",
        "date",
        "time",
        "ref",
        "reference",
        "php",
        "usd",
        "sgd",
        "id",
        "value",
    ];
    words
        .iter()
        .all(|word| HEADER_WORDS.contains(&word.as_str()))
}

fn is_title_like_item(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    lower == "warr"
        || (lower.contains("warranty")
            && (lower.contains("plan")
                || lower.contains("protection")
                || lower.contains("certificate")
                || lower.contains("coverage")
                || lower.ends_with("document")
                || lower == "warranty"
                || lower == "warranties"))
}

fn is_table_number_line(line: &str) -> bool {
    let tokens: Vec<String> = line
        .split_whitespace()
        .map(|token| {
            token
                .trim_matches(|ch: char| !ch.is_alphanumeric())
                .to_ascii_lowercase()
        })
        .filter(|token| !token.is_empty())
        .collect();
    tokens.len() == 3
        && tokens[0] == "table"
        && tokens[1].chars().all(|ch| ch.is_ascii_digit())
        && tokens[2].chars().all(|ch| ch.is_ascii_digit())
}

fn is_table_number_prefix(prefix: &str) -> bool {
    let tokens: Vec<&str> = prefix.split_whitespace().collect();
    tokens.len() == 3
        && tokens[0].eq_ignore_ascii_case("table")
        && tokens[1]
            .trim_matches(|ch: char| !ch.is_alphanumeric())
            .chars()
            .all(|ch| ch.is_ascii_digit())
        && tokens[2]
            .trim_matches(|ch: char| !ch.is_alphanumeric())
            .chars()
            .all(|ch| ch.is_ascii_digit())
        && !tokens[1]
            .trim_matches(|ch: char| !ch.is_alphanumeric())
            .is_empty()
        && !tokens[2]
            .trim_matches(|ch: char| !ch.is_alphanumeric())
            .is_empty()
}

fn trim_currency_token(token: &str) -> &str {
    token.trim_matches(|ch: char| {
        !ch.is_alphanumeric()
            && !matches!(
                ch,
                '$' | '€'
                    | '£'
                    | '¥'
                    | '₱'
                    | '฿'
                    | '₹'
                    | '₩'
                    | '₽'
                    | '₪'
                    | '₫'
                    | '₦'
                    | '₴'
                    | '₺'
            )
    })
}

fn is_currency_token_loose(token: &str) -> bool {
    let trimmed = trim_currency_token(token);
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "p" | "p."
            | "php"
            | "php."
            | "₱"
            | "$"
            | "us$"
            | "usd"
            | "€"
            | "eur"
            | "£"
            | "gbp"
            | "¥"
            | "jpy"
            | "sgd"
            | "s$"
            | "cny"
            | "rmb"
            | "inr"
            | "₹"
            | "idr"
            | "rp"
            | "myr"
            | "rm"
            | "thb"
            | "฿"
            | "vnd"
            | "₫"
            | "krw"
            | "₩"
            | "aud"
            | "a$"
            | "au$"
            | "cad"
            | "c$"
            | "ca$"
            | "nzd"
            | "nz$"
            | "hkd"
            | "hk$"
            | "twd"
            | "nt$"
            | "chf"
            | "sek"
            | "nok"
            | "dkk"
            | "pln"
            | "zł"
            | "czk"
            | "kč"
            | "huf"
            | "ron"
            | "bgn"
            | "try"
            | "₺"
            | "rub"
            | "₽"
            | "uah"
            | "₴"
            | "aed"
            | "sar"
            | "qar"
            | "kwd"
            | "bhd"
            | "omr"
            | "ils"
            | "₪"
            | "zar"
            | "ngn"
            | "₦"
            | "kes"
            | "egp"
            | "mad"
            | "brl"
            | "r$"
            | "mxn"
            | "ars"
            | "clp"
            | "cop"
            | "pen"
            | "uyu"
            | "kr"
            | "fr"
    )
}

fn is_currency_token_strict(token: &str, attached: bool, preceding_words: usize) -> bool {
    let trimmed = trim_currency_token(token);
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if matches!(lower.as_str(), "p" | "p.") {
        return attached || preceding_words >= 2;
    }
    is_currency_token_loose(trimmed)
}

fn is_quantity_unit_word(word: &str) -> bool {
    matches!(
        word,
        "box"
            | "boxes"
            | "pc"
            | "pcs"
            | "piece"
            | "pieces"
            | "pack"
            | "packs"
            | "packet"
            | "packets"
            | "bottle"
            | "bottles"
            | "can"
            | "cans"
            | "caps"
            | "capsule"
            | "capsules"
            | "tab"
            | "tabs"
            | "tablet"
            | "tablets"
            | "kg"
            | "g"
            | "l"
            | "ml"
            | "liter"
            | "liters"
            | "litre"
            | "litres"
            | "m"
            | "cm"
            | "mm"
            | "km"
            | "ft"
            | "in"
            | "lb"
            | "lbs"
            | "oz"
            | "night"
            | "nights"
            | "hr"
            | "hrs"
            | "hour"
            | "hours"
            | "day"
            | "days"
            | "pair"
            | "pairs"
            | "dozen"
            | "piraso"
    )
}

fn is_attached_x_quantity(token: &str) -> bool {
    let lower = token
        .trim_matches(|ch: char| !ch.is_alphanumeric())
        .to_ascii_lowercase();
    if lower.len() < 2 {
        return false;
    }
    let digits_like = |text: &str| {
        !text.is_empty()
            && text
                .chars()
                .all(|ch| ch.is_ascii_digit() || matches!(ch, 'l' | 'i' | 'o'))
            && text.chars().any(|ch| ch.is_ascii_digit())
    };
    if let Some(rest) = lower.strip_prefix('x') {
        return digits_like(rest);
    }
    if let Some(rest) = lower.strip_suffix('x') {
        return digits_like(rest);
    }
    false
}

fn is_decimal_measurement_token(token: &str) -> bool {
    let cleaned = token
        .trim_matches(|ch: char| !ch.is_alphanumeric() && ch != '.')
        .to_ascii_lowercase();
    let prefix_len: usize = cleaned
        .chars()
        .take_while(|ch| ch.is_ascii_digit() || *ch == '.')
        .map(char::len_utf8)
        .sum();
    if prefix_len == 0 || prefix_len >= cleaned.len() {
        return false;
    }
    let prefix = &cleaned[..prefix_len];
    let unit = &cleaned[prefix_len..];
    prefix.contains('.')
        && prefix.chars().any(|ch| ch.is_ascii_digit())
        && is_quantity_unit_word(unit)
}

fn is_quantity_token(token: &str) -> bool {
    let cleaned = token.trim_matches(|ch: char| !ch.is_alphanumeric() && ch != '|');
    if cleaned.is_empty() {
        return true;
    }
    if cleaned.chars().all(|ch| ch.is_ascii_digit()) {
        return true;
    }
    if cleaned
        .chars()
        .all(|ch| ch.is_ascii_digit() || ch == '.' || ch == ',')
        && cleaned.chars().any(|ch| ch.is_ascii_digit())
    {
        return true;
    }
    cleaned.chars().count() == 1 && matches!(cleaned, "l" | "L" | "I" | "i" | "O" | "o" | "|")
}

fn strip_trailing_quantity_tokens(tokens: &mut Vec<&str>) -> bool {
    let mut stripped = false;
    while let Some(last) = tokens.last() {
        let cleaned = last.trim_matches(|ch: char| !ch.is_alphanumeric() && ch != '|');
        let lower = cleaned.to_ascii_lowercase();
        if lower == "x" && tokens.len() >= 2 && is_quantity_token(tokens[tokens.len() - 2]) {
            tokens.pop();
            tokens.pop();
            stripped = true;
            continue;
        }
        if is_attached_x_quantity(cleaned) {
            tokens.pop();
            stripped = true;
            continue;
        }
        if is_decimal_measurement_token(cleaned) && tokens.len() >= 2 {
            tokens.pop();
            stripped = true;
            continue;
        }
        if is_quantity_token(cleaned) {
            tokens.pop();
            stripped = true;
            continue;
        }
        if is_quantity_unit_word(&lower) && tokens.len() >= 2 {
            let previous = tokens[tokens.len() - 2];
            if is_quantity_token(previous) {
                tokens.pop();
                tokens.pop();
                stripped = true;
                continue;
            }
        }
        break;
    }
    stripped
}

fn strip_leading_quantity_tokens(tokens: &mut Vec<&str>) -> bool {
    let mut stripped = false;
    loop {
        if tokens.len() < 2 {
            break;
        }
        let first = tokens[0].trim_matches(|ch: char| !ch.is_alphanumeric());
        let second = tokens[1].trim_matches(|ch: char| !ch.is_alphanumeric());
        let first_lower = first.to_ascii_lowercase();
        let second_lower = second.to_ascii_lowercase();
        if first_lower == "x" && is_quantity_token(second) {
            tokens.remove(0);
            tokens.remove(0);
            stripped = true;
            continue;
        }
        if is_attached_x_quantity(first) {
            tokens.remove(0);
            stripped = true;
            continue;
        }
        if is_quantity_token(first) && (second_lower == "x" || is_quantity_unit_word(&second_lower))
        {
            tokens.remove(0);
            tokens.remove(0);
            stripped = true;
            continue;
        }
        break;
    }
    stripped
}

fn strip_trailing_currency_tokens(tokens: &mut Vec<&str>, before: &str) -> bool {
    let attached = !before.ends_with(char::is_whitespace);
    let mut stripped = false;
    while let Some(last) = tokens.last() {
        let last_trimmed = trim_currency_token(last);
        let lower = last_trimmed.to_ascii_lowercase();
        if tokens.len() >= 2 && matches!(lower.as_str(), "$" | "€" | "£" | "¥") {
            let previous = trim_currency_token(tokens[tokens.len() - 2]).to_ascii_lowercase();
            if matches!(
                previous.as_str(),
                "us" | "s" | "au" | "a" | "c" | "ca" | "hk" | "nt" | "nz" | "r"
            ) {
                tokens.pop();
                tokens.pop();
                stripped = true;
                continue;
            }
        }
        if is_currency_token_strict(last, attached, tokens.len().saturating_sub(1)) {
            tokens.pop();
            stripped = true;
            continue;
        }
        if lower == "@" || (lower == "at" && stripped) {
            tokens.pop();
            stripped = true;
            continue;
        }
        break;
    }
    stripped
}

fn is_measurement_unit_word(word: &str) -> bool {
    is_quantity_unit_word(word)
}

fn find_item_amount(text: &str) -> Option<regex::Match<'_>> {
    let mut chosen = None;
    for found in ITEM_AMOUNT_TOKEN_RE.find_iter(text) {
        let after = &text[found.end()..];
        if let Some(next) = after.chars().next() {
            if matches!(next, '.' | ',' | '/' | '-')
                && after[next.len_utf8()..]
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_digit())
            {
                continue;
            }
            if next.is_alphabetic() {
                let token_end = after
                    .find(|ch: char| {
                        !ch.is_alphanumeric() && !matches!(ch, '$' | '€' | '£' | '¥' | '₱')
                    })
                    .unwrap_or(after.len());
                let piece = &after[..token_end];
                let two_decimals = found
                    .as_str()
                    .rsplit_once('.')
                    .is_some_and(|(_, fraction)| fraction.len() == 2);
                let single_tax_letter = two_decimals
                    && piece.len() == 1
                    && piece.chars().all(|ch| ch.is_ascii_alphabetic())
                    && !is_measurement_unit_word(&piece.to_ascii_lowercase());
                if !is_currency_token_loose(piece) && !single_tax_letter {
                    continue;
                }
            } else if next.is_whitespace() {
                let rest = after.trim_start();
                let token_end = rest
                    .find(|ch: char| !ch.is_alphanumeric())
                    .unwrap_or(rest.len());
                let piece = &rest[..token_end];
                if is_measurement_unit_word(&piece.to_ascii_lowercase())
                    && !is_currency_token_loose(piece)
                {
                    continue;
                }
            }
        }
        chosen = Some(found);
    }
    chosen
}

fn looks_like_address_line(line: &str) -> bool {
    let trimmed = line.trim();
    if ADDRESS_LINE_RE.is_match(trimmed) {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    let tokens: Vec<&str> = lower
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect();
    let has_number = trimmed.chars().any(|ch| ch.is_ascii_digit());
    if !has_number {
        return false;
    }
    let full_address = tokens.iter().any(|token| {
        matches!(
            *token,
            "street"
                | "road"
                | "avenue"
                | "lane"
                | "drive"
                | "boulevard"
                | "highway"
                | "purok"
                | "barangay"
                | "brgy"
                | "blk"
                | "block"
        )
    });
    let short_address = tokens.iter().any(|token| {
        matches!(
            *token,
            "st" | "rd" | "ave" | "dr" | "blvd" | "hwy" | "lot" | "unit" | "floor"
        )
    });
    let starts_number = trimmed
        .chars()
        .next()
        .map(|ch| ch.is_ascii_digit())
        .unwrap_or(false);
    if starts_number && (full_address || short_address) {
        return true;
    }
    let starts_address_word = lower.starts_with("unit ")
        || lower.starts_with("blk ")
        || lower.starts_with("block ")
        || lower.starts_with("lot ")
        || lower.starts_with("purok ");
    starts_address_word
        && (trimmed.contains(',')
            || tokens.iter().any(|token| {
                matches!(
                    *token,
                    "street"
                        | "road"
                        | "avenue"
                        | "lane"
                        | "drive"
                        | "boulevard"
                        | "highway"
                        | "purok"
                        | "barangay"
                        | "brgy"
                )
            }))
}

const COMMON_TOTAL_WORDS: &[&str] = &[
    "abono",
    "acompte",
    "acrescimo",
    "amount",
    "amt",
    "arrhes",
    "babayaran",
    "baki",
    "balance",
    "bar",
    "bargeld",
    "bayad",
    "bayar",
    "bayaran",
    "bayarin",
    "bedrag",
    "betaald",
    "betalen",
    "betrag",
    "brut",
    "bruto",
    "brutto",
    "btw",
    "cambio",
    "cash",
    "cgst",
    "change",
    "charge",
    "charges",
    "contant",
    "contante",
    "contanti",
    "cost",
    "costs",
    "cukai",
    "cuota",
    "debe",
    "delivery",
    "deposit",
    "desconto",
    "descuento",
    "dibayar",
    "dinheiro",
    "discount",
    "diskaun",
    "diskon",
    "dovuto",
    "due",
    "efectivo",
    "endbetrag",
    "especes",
    "euro",
    "euros",
    "exempt",
    "exento",
    "fare",
    "fares",
    "fee",
    "fees",
    "geral",
    "gesamt",
    "gesamtbetrag",
    "gesamtsumme",
    "gorjeta",
    "grand",
    "gratuity",
    "gravado",
    "gross",
    "gst",
    "haber",
    "halaga",
    "harga",
    "ht",
    "igst",
    "importe",
    "importo",
    "imposto",
    "impuesto",
    "installment",
    "instalment",
    "iva",
    "jumlah",
    "kabuuan",
    "kabuuang",
    "kembali",
    "kembalian",
    "keseluruhan",
    "kontan",
    "korting",
    "less",
    "liquido",
    "lordo",
    "membayar",
    "member",
    "minimum",
    "monnaie",
    "montant",
    "montante",
    "monto",
    "mwst",
    "natitira",
    "net",
    "neto",
    "netto",
    "off",
    "pagado",
    "pagar",
    "pagare",
    "pagato",
    "pago",
    "paid",
    "pajak",
    "parking",
    "payable",
    "paye",
    "payer",
    "payment",
    "pin",
    "potongan",
    "presyo",
    "prezzo",
    "price",
    "propina",
    "rabatt",
    "reais",
    "recargo",
    "rechnungsbetrag",
    "remise",
    "rendu",
    "resto",
    "round",
    "rounding",
    "rueckgeld",
    "rückgeld",
    "saldo",
    "sales",
    "sconto",
    "senior",
    "service",
    "sgst",
    "shipping",
    "skonto",
    "som",
    "soma",
    "somma",
    "somme",
    "spesa",
    "sub",
    "sub-total",
    "subtotaal",
    "subtotal",
    "subtotale",
    "sukli",
    "suma",
    "summe",
    "tax",
    "tendered",
    "tip",
    "tot",
    "totaal",
    "totaalbedrag",
    "total",
    "totale",
    "trinkgeld",
    "troco",
    "ttc",
    "tunai",
    "tva",
    "ust",
    "utang",
    "valor",
    "valore",
    "vat",
    "vatable",
    "verschuldigd",
    "wechselgeld",
    "wisselgeld",
    "zahlbar",
    "zahlbetrag",
    "zahlen",
    "zahlender",
    "zwischensumme",
    "おつり",
    "お会計",
    "お釣り",
    "合計",
    "小計",
    "現金",
    "税抜",
    "税込",
];

const SUMMARY_EXTRA_WORDS: &[&str] = &[
    "a",
    "aan",
    "account",
    "address",
    "al",
    "amex",
    "annual",
    "au",
    "aux",
    "avenue",
    "bago",
    "barangay",
    "bill",
    "blk",
    "block",
    "brgy",
    "card",
    "cashier",
    "closing",
    "continued",
    "convenience",
    "credit",
    "current",
    "customer",
    "da",
    "das",
    "date",
    "debit",
    "descr",
    "description",
    "do",
    "dos",
    "e-wallet",
    "em",
    "estimated",
    "floor",
    "gcash",
    "grabpay",
    "in",
    "instapay",
    "interest",
    "invoice",
    "issued",
    "item",
    "items",
    "jcb",
    "late",
    "lot",
    "mastercard",
    "maya",
    "membership",
    "meter",
    "mga",
    "mobile",
    "name",
    "ng",
    "note",
    "notes",
    "offer",
    "opening",
    "order",
    "out",
    "page",
    "particulars",
    "paymaya",
    "paypal",
    "penalty",
    "perlu",
    "pesonet",
    "phone",
    "plan",
    "por",
    "pour",
    "previous",
    "processing",
    "product",
    "promo",
    "purchase",
    "qty",
    "quantity",
    "receipt",
    "received",
    "reg",
    "road",
    "room",
    "semua",
    "ship",
    "statement",
    "street",
    "surcharge",
    "te",
    "tel",
    "telephone",
    "terms",
    "time",
    "tin",
    "to",
    "transaction",
    "unit",
    "valid",
    "visa",
    "zu",
];

fn is_summary_word(word: &str) -> bool {
    let folded = fold_latin_word(word);
    let word = folded.as_str();
    COMMON_TOTAL_WORDS.binary_search(&word).is_ok()
        || SUMMARY_EXTRA_WORDS.binary_search(&word).is_ok()
}

const LANG_FRENCH: u16 = 1 << 0;
const LANG_GERMAN: u16 = 1 << 1;
const LANG_DUTCH: u16 = 1 << 2;
const LANG_SPANISH: u16 = 1 << 3;
const LANG_ITALIAN: u16 = 1 << 4;
const LANG_PORTUGUESE: u16 = 1 << 5;
const LANG_INDONESIAN: u16 = 1 << 6;
const LANG_FILIPINO: u16 = 1 << 7;

fn foreign_total_language_bits(word: &str) -> u16 {
    match word {
        "a" => LANG_FRENCH | LANG_SPANISH | LANG_ITALIAN | LANG_PORTUGUESE,
        "brut" | "pour" => LANG_FRENCH,
        "bar" => LANG_GERMAN,
        "pin" | "som" => LANG_DUTCH,
        "do" => LANG_PORTUGUESE,
        "resto" | "tot" => LANG_ITALIAN | LANG_DUTCH,
        "soma" | "valor" => LANG_SPANISH | LANG_PORTUGUESE,
        _ => 0,
    }
}

fn language_sign_bits(word: &str) -> u16 {
    match word {
        "tva" | "ttc" | "ht" | "montant" | "somme" | "payer" | "paye" | "payable" | "especes"
        | "rendu" | "monnaie" | "remise" | "acompte" | "arrhes" | "facture" | "recu" | "merci"
        | "bonjour" | "prix" | "livraison" | "pourboire" | "reste" | "quittance" | "echeance" => {
            LANG_FRENCH
        }
        "summe" | "gesamtbetrag" | "gesamtsumme" | "gesamt" | "zwischensumme" | "endbetrag"
        | "rechnungsbetrag" | "netto" | "brutto" | "betrag" | "zahlen" | "zahlbar"
        | "zahlender" | "zahlbetrag" | "bargeld" | "rueckgeld" | "rückgeld" | "wechselgeld"
        | "mwst" | "ust" | "rabatt" | "skonto" | "trinkgeld" | "rechnung" | "quittung"
        | "kassenbon" | "kassenzettel" | "rechnungsnummer" | "datum" | "kaufdatum"
        | "rechnungsdatum" | "bezahlt" | "uberweisung" | "lastschrift" | "steuer" | "kunde"
        | "einkauf" | "menge" | "garantie" | "garantiekarte" | "strasse" => LANG_GERMAN,
        "totaal" | "subtotaal" | "bedrag" | "betalen" | "betaald" | "contant" | "wisselgeld"
        | "korting" | "btw" | "verschuldigd" | "totaalbedrag" | "factuur" | "klant"
        | "rekening" | "vervaldatum" | "aankoop" | "winkel" | "prijs" | "aantal" | "artikel"
        | "betaling" | "bon" | "kassa" | "pinnen" => LANG_DUTCH,
        "factura" | "recibo" | "fecha" | "importe" | "garantia" | "vencimiento" | "compra"
        | "cliente" | "telefono" | "direccion" | "senor" | "senora" | "gracias" | "monto"
        | "saldo" | "iva" | "emision" | "electricidad" | "certificado" | "boleta"
        | "comprobante" | "propina" | "impuesto" | "descuento" | "efectivo" | "devolucion"
        | "suma" | "pagar" | "pago" | "pagado" | "cambio" | "debe" | "haber" | "abono" | "neto"
        | "bruto" | "recargo" | "cuota" | "exento" | "gravado" => LANG_SPANISH,
        "fattura" | "ricevuta" | "scontrino" | "importo" | "totale" | "subtotale" | "sconto"
        | "contanti" | "contante" | "cassa" | "grazie" | "scadenza" | "negozio" | "spesa"
        | "pagamento" | "dovuto" | "bollo" | "tassa" | "acquisto" | "pagare" | "pagato"
        | "lordo" | "prezzo" | "valore" => LANG_ITALIAN,
        "valor" | "troco" | "dinheiro" | "cartao" | "obrigado" | "vencimento" | "desconto"
        | "imposto" | "fiscal" | "loja" | "fatura" | "emitente" | "destinatario" | "produto"
        | "quantidade" | "preco" | "soma" | "montante" | "geral" | "liquido" | "acrescimo"
        | "gorjeta" | "reais" | "nota" | "cupom" => LANG_PORTUGUESE,
        "jumlah" | "bayar" | "bayaran" | "dibayar" | "membayar" | "tunai" | "kontan"
        | "kembali" | "kembalian" | "baki" | "cukai" | "diskaun" | "diskon" | "potongan"
        | "harga" | "perlu" | "pajak" | "semua" | "keseluruhan" | "terima" | "kasih"
        | "pelanggan" | "struk" | "faktur" | "tarikh" | "ringgit" | "rupiah" | "jalan"
        | "kelurahan" | "kecamatan" | "kabupaten" | "provinsi" | "toko" | "warung" | "restoran"
        | "pembelian" | "penjualan" | "barang" | "sebelum" | "kuitansi" => LANG_INDONESIAN,
        "kabuuan" | "kabuuang" | "halaga" | "bayad" | "bayarin" | "babayaran" | "sukli"
        | "utang" | "natitira" | "presyo" | "bago" | "resibo" | "tindahan" | "petsa"
        | "kliyente" | "kumpanya" | "araw" | "buwan" | "taon" | "hanggang" | "dapat" | "tawad"
        | "benta" | "sangla" | "padala" | "opisyal" | "enero" | "pebrero" | "marso" | "abril"
        | "mayo" | "hunyo" | "hulyo" | "agosto" | "setyembre" | "oktubre" | "nobyembre"
        | "disyembre" | "salamat" | "palengke" => LANG_FILIPINO,
        _ => 0,
    }
}

struct SummaryContext {
    language_mask: u16,
    among_totals: Vec<bool>,
}

impl SummaryContext {
    fn from_text(text: &str) -> Self {
        let lines: Vec<&str> = text.lines().collect();
        let mut language_mask = 0u16;
        let mut clear_lines = Vec::with_capacity(lines.len());
        for line in &lines {
            let folded = fold_latin_word(line);
            let mut clear = false;
            for token in folded.split(|ch: char| !ch.is_alphanumeric()) {
                if token.is_empty() {
                    continue;
                }
                language_mask |= language_sign_bits(token);
                if foreign_total_language_bits(token) == 0 && is_total_word(token) {
                    clear = true;
                }
            }
            clear_lines.push(clear);
        }
        let mut among_totals = vec![false; lines.len()];
        let mut last_nonempty_clear = None;
        for (index, line) in lines.iter().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            among_totals[index] = clear_lines[index] || last_nonempty_clear.unwrap_or(false);
            last_nonempty_clear = Some(clear_lines[index]);
        }
        Self {
            language_mask,
            among_totals,
        }
    }

    fn allows_total_word(&self, word: &str, line_index: Option<usize>) -> bool {
        let bits = foreign_total_language_bits(word);
        if bits == 0 {
            return true;
        }
        if self.language_mask & bits != 0 {
            return true;
        }
        line_index
            .and_then(|index| self.among_totals.get(index))
            .copied()
            .unwrap_or(false)
    }

    fn is_summary_token(&self, token: &str, line_index: Option<usize>) -> bool {
        is_summary_word(token) && self.allows_total_word(token, line_index)
    }

    fn is_total_token(&self, token: &str, line_index: Option<usize>) -> bool {
        is_total_word(token) && self.allows_total_word(token, line_index)
    }
}

fn tokens_before_amount_are_summary_ctx(
    before: &str,
    context: &SummaryContext,
    line_index: Option<usize>,
) -> bool {
    if before.contains('%') {
        return true;
    }
    let mut saw_word = false;
    let mut prev_was_number = false;
    for raw in before.split_whitespace() {
        let token = fold_latin_word(
            raw.trim_matches(|ch: char| !ch.is_alphanumeric() && ch != '-')
                .trim_matches('-'),
        );
        let is_number = !token.is_empty() && token.chars().all(|ch| ch.is_ascii_digit());
        let was_prev_number = prev_was_number;
        prev_was_number = is_number;
        if token.is_empty() || !token.chars().any(|ch| ch.is_alphabetic()) {
            continue;
        }
        if token.chars().count() == 1 && matches!(token.as_str(), "l" | "i" | "o") {
            continue;
        }
        if is_currency_token_loose(&token)
            || (month_number(&token).is_some() && saw_word && was_prev_number)
        {
            continue;
        }
        saw_word = true;
        if !context.is_summary_token(&token, line_index) {
            return false;
        }
    }
    saw_word
}

fn tokens_before_amount_are_summary(before: &str) -> bool {
    if before.contains('%') {
        return true;
    }
    let mut saw_word = false;
    let mut prev_was_number = false;
    for raw in before.split_whitespace() {
        let token = fold_latin_word(
            raw.trim_matches(|ch: char| !ch.is_alphanumeric() && ch != '-')
                .trim_matches('-'),
        );
        let is_number = !token.is_empty() && token.chars().all(|ch| ch.is_ascii_digit());
        let was_prev_number = prev_was_number;
        prev_was_number = is_number;
        if token.is_empty() || !token.chars().any(|ch| ch.is_alphabetic()) {
            continue;
        }
        if token.chars().count() == 1 && matches!(token.as_str(), "l" | "i" | "o") {
            continue;
        }
        if is_currency_token_loose(&token)
            || (month_number(&token).is_some() && saw_word && was_prev_number)
        {
            continue;
        }
        saw_word = true;
        if !is_summary_word(&token) {
            return false;
        }
    }
    saw_word
}

fn line_is_summary_only(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    if let Some(found) = find_item_amount(trimmed) {
        if tokens_before_amount_are_summary(&trimmed[..found.start()]) {
            return true;
        }
    }
    tokens_before_amount_are_summary(trimmed)
}

fn looks_like_money_phrase_item(value: &str) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    if lower.starts_with("the amount of") || lower.starts_with("amount of") {
        return true;
    }
    let words: Vec<&str> = lower
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    if words.is_empty() {
        return false;
    }
    const MONEY_WORDS: &[&str] = &[
        "amount",
        "balance",
        "payable",
        "remaining",
        "outstanding",
        "due",
        "total",
        "subtotal",
        "payment",
        "paid",
        "charge",
        "charges",
        "fee",
        "fees",
        "the",
        "of",
        "to",
        "in",
        "for",
        "on",
        "by",
        "a",
        "an",
        "minimum",
        "current",
        "previous",
        "closing",
        "opening",
    ];
    words.iter().all(|word| MONEY_WORDS.contains(word))
        && words.iter().any(|word| {
            matches!(
                *word,
                "amount" | "balance" | "payable" | "remaining" | "outstanding"
            )
        })
}

fn is_total_word(word: &str) -> bool {
    COMMON_TOTAL_WORDS.binary_search(&word).is_ok()
}

fn is_total_only_item_ctx(
    value: &str,
    context: &SummaryContext,
    line_index: Option<usize>,
) -> bool {
    let folded = fold_latin_word(value);
    let tokens: Vec<&str> = folded
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect();
    if tokens.is_empty() {
        return false;
    }
    const FILLERS: &[&str] = &[
        "a", "au", "aux", "de", "del", "da", "do", "dos", "das", "du", "des", "of", "the", "ng",
        "sa", "por", "para", "to", "te", "zu", "em", "al", "y", "e", "und", "le", "la", "el",
        "los", "las", "di", "den", "der", "die", "das", "aan", "voor", "pour", "per", "con", "at",
        "in", "all", "on",
    ];
    let mut saw_total = false;
    for token in tokens {
        if token.chars().all(|ch| ch.is_ascii_digit()) || is_currency_token_loose(token) {
            continue;
        }
        if FILLERS.contains(&token) {
            continue;
        }
        if context.is_total_token(token, line_index) {
            saw_total = true;
            continue;
        }
        return false;
    }
    saw_total
}

fn is_date_piece_item(value: &str) -> bool {
    const WEEKDAYS: &[&str] = &[
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "sunday",
        "mon",
        "tue",
        "tues",
        "wed",
        "thu",
        "thur",
        "thurs",
        "fri",
        "sat",
        "sun",
        "lunes",
        "martes",
        "miercoles",
        "jueves",
        "viernes",
        "sabado",
        "domingo",
        "lundi",
        "mardi",
        "mercredi",
        "jeudi",
        "vendredi",
        "samedi",
        "dimanche",
        "montag",
        "dienstag",
        "mittwoch",
        "donnerstag",
        "freitag",
        "samstag",
        "sonntag",
        "lunedi",
        "martedi",
        "mercoledi",
        "giovedi",
        "venerdi",
        "sabato",
        "domenica",
        "segunda",
        "terca",
        "quarta",
        "quinta",
        "sexta",
        "senin",
        "selasa",
        "rabu",
        "kamis",
        "jumat",
        "sabtu",
        "minggu",
    ];
    const CONNECTORS: &[&str] = &[
        "de", "del", "da", "do", "dos", "das", "of", "the", "ng", "sa", "ika", "on", "day", "year",
        "taon", "am", "pm", "at", "und", "le", "la", "el", "los", "las", "di", "du", "des", "den",
        "der", "die", "das", "van", "voor", "st", "nd", "rd", "th",
    ];
    let folded = fold_latin_word(value);
    let mut saw_date_token = false;
    for raw in folded.split(|ch: char| !ch.is_alphanumeric()) {
        if raw.is_empty() {
            continue;
        }
        if month_number(raw).is_some() || WEEKDAYS.contains(&raw) {
            saw_date_token = true;
            continue;
        }
        let mut numeric = raw;
        for suffix in ["st", "nd", "rd", "th"] {
            if let Some(prefix) = raw.strip_suffix(suffix) {
                if !prefix.is_empty() && prefix.chars().all(|ch| ch.is_ascii_digit()) {
                    numeric = prefix;
                    break;
                }
            }
        }
        if !numeric.is_empty() && numeric.chars().all(|ch| ch.is_ascii_digit()) {
            saw_date_token = true;
            continue;
        }
        if CONNECTORS.contains(&raw) {
            continue;
        }
        return false;
    }
    saw_date_token
}

fn is_fuel_grade_word(word: &str) -> bool {
    matches!(
        word,
        "diesel"
            | "gasoline"
            | "gasolina"
            | "gasolene"
            | "petrol"
            | "benzina"
            | "benzin"
            | "essence"
            | "gasoil"
            | "gazole"
            | "gas"
            | "fuel"
            | "unleaded"
            | "leaded"
            | "premium"
            | "regular"
            | "super"
            | "supreme"
            | "vpower"
            | "v-power"
            | "ron"
            | "octane"
            | "cetane"
            | "e10"
            | "e5"
            | "e85"
            | "bioethanol"
            | "ethanol"
            | "kerosene"
            | "kerosine"
            | "lpg"
            | "autogas"
            | "cng"
            | "lng"
            | "biodiesel"
            | "petroleum"
            | "gpl"
            | "eurodiesel"
    )
}

fn is_size_grade_word(word: &str) -> bool {
    matches!(
        word,
        "xxs"
            | "xs"
            | "s"
            | "m"
            | "l"
            | "xl"
            | "xxl"
            | "xxxl"
            | "xxxxl"
            | "small"
            | "medium"
            | "large"
            | "extra"
            | "plus"
            | "petite"
            | "tall"
            | "big"
            | "queen"
            | "king"
            | "twin"
            | "full"
            | "single"
            | "double"
            | "one"
            | "free"
            | "os"
            | "size"
            | "uk"
            | "us"
            | "eu"
            | "cm"
            | "mm"
            | "inch"
            | "inches"
    )
}

fn is_fuel_product_word(word: &str) -> bool {
    matches!(
        word,
        "diesel"
            | "gasoline"
            | "gasolina"
            | "gasolene"
            | "petrol"
            | "benzina"
            | "benzin"
            | "essence"
            | "gasoil"
            | "gazole"
            | "kerosene"
            | "kerosine"
            | "biodiesel"
            | "petroleum"
            | "eurodiesel"
            | "autogas"
    )
}

fn is_grade_only_item(value: &str) -> bool {
    let folded = fold_latin_word(value);
    let tokens: Vec<&str> = folded
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect();
    if tokens.is_empty() {
        return false;
    }
    let mut saw_grade = false;
    for token in tokens {
        if token.chars().all(|ch| ch.is_ascii_digit()) {
            continue;
        }
        if is_fuel_grade_word(token) || is_size_grade_word(token) {
            saw_grade = true;
            continue;
        }
        let leading_digits: String = token.chars().take_while(|ch| ch.is_ascii_digit()).collect();
        let trailing_digits: String = token
            .chars()
            .rev()
            .take_while(|ch| ch.is_ascii_digit())
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if !leading_digits.is_empty() && leading_digits.len() < token.len() {
            let suffix = &token[leading_digits.len()..];
            if is_fuel_grade_word(suffix) || is_size_grade_word(suffix) {
                saw_grade = true;
                continue;
            }
        }
        if !trailing_digits.is_empty() && trailing_digits.len() < token.len() {
            let prefix = &token[..token.len() - trailing_digits.len()];
            if is_fuel_grade_word(prefix) || is_size_grade_word(prefix) {
                saw_grade = true;
                continue;
            }
        }
        return false;
    }
    saw_grade
}

fn clean_item_value(raw: &str, max_chars: usize) -> Option<String> {
    let context = SummaryContext {
        language_mask: u16::MAX,
        among_totals: Vec::new(),
    };
    clean_item_value_ctx(raw, max_chars, &context, None)
}

fn clean_item_value_ctx(
    raw: &str,
    max_chars: usize,
    context: &SummaryContext,
    line_index: Option<usize>,
) -> Option<String> {
    if raw.trim_end().ends_with('-') {
        return None;
    }
    let collapsed = collapse_spaces(raw);
    let trimmed = trim_field_punctuation(&collapsed);
    if PAGE_HEADER_RE.is_match(trimmed) || find_item_amount(trimmed).is_some() {
        return None;
    }
    let scrubbed = scrub_sensitive_numbers(trimmed);
    let collapsed = collapse_spaces(&scrubbed);
    let trimmed = trim_field_punctuation(&collapsed);
    let lower_check = trimmed.to_ascii_lowercase();
    if trimmed.is_empty()
        || is_table_header_value(trimmed)
        || is_title_like_item(trimmed)
        || is_rate_status_phrase(trimmed)
        || looks_like_money_phrase_item(trimmed)
        || find_item_amount(trimmed).is_some()
        || lower_check.starts_with("sold")
        || lower_check.starts_with("count")
    {
        return None;
    }
    let mut base = trimmed.split(';').next().unwrap_or(trimmed);
    if let Some((before, _)) = base.split_once(',') {
        if before.split_whitespace().count() >= 2 {
            base = before;
        }
    }
    let mut words: Vec<&str> = base.split_whitespace().collect();
    while words.len() > 2 {
        let first_lower = words[0].to_lowercase();
        if ITEM_MODIFIERS.contains(&first_lower.as_str()) {
            words.remove(0);
        } else {
            break;
        }
    }
    while let Some(last) = words.last() {
        let cleaned = last
            .trim_matches(|ch: char| !ch.is_alphanumeric())
            .to_ascii_lowercase();
        if matches!(
            cleaned.as_str(),
            "size" | "no" | "of" | "with" | "for" | "x" | "and"
        ) {
            words.pop();
        } else {
            break;
        }
    }
    let joined = words.join(" ");
    let bounded = truncate_chars(&joined, max_chars);
    let bounded = bounded
        .trim_end_matches(['.', ',', ';', ':', '-', ' '])
        .trim();
    if bounded.is_empty()
        || is_generic_document_word(bounded)
        || is_table_header_value(bounded)
        || is_title_like_item(bounded)
        || is_rate_status_phrase(bounded)
        || is_date_piece_item(bounded)
        || is_grade_only_item(bounded)
        || is_total_only_item_ctx(bounded, context, line_index)
    {
        None
    } else {
        Some(bounded.to_string())
    }
}

fn clean_labeled_item_value(raw: &str, max_chars: usize) -> Option<String> {
    let mut base = raw.trim();
    if let Some(found) = find_item_amount(base) {
        base = base[..found.start()].trim_end();
    }
    let mut tokens: Vec<&str> = base.split_whitespace().collect();
    strip_trailing_currency_tokens(&mut tokens, base);
    strip_trailing_quantity_tokens(&mut tokens);
    strip_leading_quantity_tokens(&mut tokens);
    if tokens.is_empty() {
        return None;
    }
    clean_item_value(&tokens.join(" "), max_chars)
}

enum PricedLineOutcome {
    NotItemLine,
    Product(String, bool),
    Doubt,
}

fn priced_line_outcome(
    line: &str,
    context: &SummaryContext,
    line_index: usize,
) -> PricedLineOutcome {
    let trimmed = line.trim();
    if trimmed.len() < 3 || trimmed.starts_with('-') || trimmed.starts_with('=') {
        return PricedLineOutcome::NotItemLine;
    }
    let Some(amount_match) = find_item_amount(trimmed) else {
        return PricedLineOutcome::NotItemLine;
    };
    let before = &trimmed[..amount_match.start()];
    if looks_like_address_line(trimmed)
        || is_table_number_line(trimmed)
        || is_table_number_prefix(before)
        || tokens_before_amount_are_summary_ctx(before, context, Some(line_index))
    {
        return PricedLineOutcome::NotItemLine;
    }
    if !before.chars().any(|ch| ch.is_alphabetic()) {
        return PricedLineOutcome::NotItemLine;
    }
    let starts_with_total = trimmed
        .split_whitespace()
        .next()
        .map(|word| {
            word.trim_matches(|ch: char| !ch.is_alphanumeric())
                .eq_ignore_ascii_case("total")
        })
        .unwrap_or(false);
    let mut tokens: Vec<&str> = before.split_whitespace().collect();
    let currency_removed = strip_trailing_currency_tokens(&mut tokens, before);
    let mut item_quantity = strip_trailing_quantity_tokens(&mut tokens);
    item_quantity |= strip_leading_quantity_tokens(&mut tokens);
    if starts_with_total && tokens.len() <= 1 {
        return PricedLineOutcome::NotItemLine;
    }
    if starts_with_total && tokens.len() > 1 {
        let rest = tokens[1..].join(" ");
        if tokens_before_amount_are_summary_ctx(&rest, context, Some(line_index)) {
            return PricedLineOutcome::NotItemLine;
        }
    }
    if tokens.len() >= 2 {
        let first = tokens[0].trim_matches(|ch: char| !ch.is_alphanumeric());
        let second = tokens[1]
            .trim_matches(|ch: char| !ch.is_alphanumeric())
            .to_ascii_lowercase();
        if first.len() == 1
            && first.chars().all(|ch| ch.is_ascii_digit())
            && second != "x"
            && !is_quantity_unit_word(&second)
        {
            tokens.remove(0);
        }
    }
    while let Some(first) = tokens.first() {
        let low = first
            .trim_matches(|ch: char| !ch.is_alphanumeric())
            .to_ascii_lowercase();
        if low.is_empty() {
            tokens.remove(0);
            continue;
        }
        let next_is_day = tokens
            .get(1)
            .map(|next| {
                let next = next.trim_matches(|ch: char| !ch.is_alphanumeric());
                !next.is_empty() && next.chars().all(|ch| ch.is_ascii_digit())
            })
            .unwrap_or(false);
        if month_number(&low).is_some() && next_is_day {
            tokens.remove(0);
        } else {
            break;
        }
    }
    if tokens.is_empty() {
        return PricedLineOutcome::Doubt;
    }
    let candidate = tokens.join(" ");
    if is_rate_status_phrase(&candidate) {
        return PricedLineOutcome::NotItemLine;
    }
    let grade_only = is_grade_only_item(&candidate);
    let pumped_fuel_name = grade_only
        && tokens.len() == 1
        && is_fuel_product_word(&tokens[0].to_ascii_lowercase())
        && trimmed
            .split_whitespace()
            .filter(|token| token.chars().any(|ch| ch.is_ascii_digit()))
            .count()
            >= 3;
    if is_date_piece_item(&candidate)
        || (grade_only && !pumped_fuel_name)
        || is_total_only_item_ctx(&candidate, context, Some(line_index))
    {
        return PricedLineOutcome::NotItemLine;
    }
    if pumped_fuel_name {
        return PricedLineOutcome::Product(candidate, true);
    }
    let had_quantity = item_quantity || currency_removed;
    match clean_item_value_ctx(&candidate, MAX_ITEM_CHARS, context, Some(line_index)) {
        Some(name) => PricedLineOutcome::Product(name, had_quantity),
        None => PricedLineOutcome::Doubt,
    }
}

fn first_priced_item_line(text: &str, context: &SummaryContext) -> Option<String> {
    for (index, line) in text.lines().enumerate() {
        match priced_line_outcome(line, context, index) {
            PricedLineOutcome::NotItemLine => continue,
            PricedLineOutcome::Product(name, _) => return Some(name),
            PricedLineOutcome::Doubt => return None,
        }
    }
    None
}

fn first_quantity_item_line(text: &str, context: &SummaryContext) -> Option<String> {
    for (index, line) in text.lines().enumerate() {
        match priced_line_outcome(line, context, index) {
            PricedLineOutcome::NotItemLine => continue,
            PricedLineOutcome::Product(name, true) => return Some(name),
            PricedLineOutcome::Product(_, false) | PricedLineOutcome::Doubt => return None,
        }
    }
    None
}

fn looks_like_ticket_document(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let ticket_re = Regex::new(
        r"(?i)\b(?:ticket|admission|boarding[ \t]+pass|cinema|screen[ \t]*[0-9]+|seat[ \t]*[a-z]?[0-9]+|movie)\b",
    )
    .expect("ticket document regex should compile");
    ticket_re.is_match(&lower)
}

fn item_fallback_bounds(lines: &[&str]) -> (usize, usize) {
    let mut start = 0usize;
    let mut saw_anchor = false;
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if RECEIPT_TITLE_RE.is_match(trimmed) || line_is_mostly_date(trimmed) {
            start = index + 1;
            saw_anchor = true;
            continue;
        }
        if saw_anchor && is_total_cutoff_line(trimmed) {
            return (start, index);
        }
    }
    (if saw_anchor { start } else { 0 }, lines.len())
}

fn is_total_cutoff_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    if RECEIPT_TOTAL_LINE_RE.is_match(trimmed) {
        return true;
    }
    let first = trimmed
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches(|ch: char| !ch.is_alphanumeric())
        .to_ascii_lowercase();
    matches!(
        first.as_str(),
        "total" | "totals" | "subtotal" | "sub-total" | "grand" | "balance" | "amount" | "net"
    )
}

fn item_fallback_header_reference(line: &str) -> bool {
    let first = line
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches(|ch: char| !ch.is_alphanumeric())
        .to_ascii_lowercase();
    matches!(
        first.as_str(),
        "trans"
            | "txn"
            | "ref"
            | "term"
            | "terms"
            | "store"
            | "pos"
            | "pin"
            | "plate"
            | "confirmation"
            | "booth"
            | "pump"
            | "bay"
            | "slot"
    )
}

fn first_bare_priced_item_line(text: &str, context: &SummaryContext) -> Option<String> {
    if has_foreign_receipt_title(text) {
        return None;
    }
    let lines: Vec<&str> = text.lines().collect();
    let (start, end) = item_fallback_bounds(&lines);
    for (offset, line) in lines[start..end].iter().enumerate() {
        let line_index = start + offset;
        let trimmed = line.trim();
        if trimmed.len() < 4
            || looks_like_address_line(trimmed)
            || line_is_mostly_date(trimmed)
            || is_document_title_line(trimmed)
            || is_table_number_line(trimmed)
            || FIELD_START_RE.is_match(trimmed)
            || item_fallback_header_reference(trimmed)
        {
            continue;
        }
        let Some(last) = trimmed.split_whitespace().last() else {
            continue;
        };
        if last.starts_with('#') {
            continue;
        }
        let cleaned = last.trim_matches(|ch: char| !ch.is_alphanumeric());
        if cleaned.len() < 3 || cleaned.len() > 7 || !cleaned.chars().all(|ch| ch.is_ascii_digit())
        {
            continue;
        }
        let Some(before) = trimmed.strip_suffix(last) else {
            continue;
        };
        if before.contains('#')
            || before.split_whitespace().any(|token| {
                let cleaned = token.trim_matches(|ch: char| !ch.is_alphanumeric());
                month_number(cleaned).is_some()
            })
            || !before.chars().any(|ch| ch.is_alphabetic())
            || tokens_before_amount_are_summary_ctx(before, context, Some(line_index))
        {
            continue;
        }
        let mut tokens: Vec<&str> = before.split_whitespace().collect();
        strip_trailing_currency_tokens(&mut tokens, before);
        strip_trailing_quantity_tokens(&mut tokens);
        strip_leading_quantity_tokens(&mut tokens);
        while let Some(last) = tokens.last() {
            let cleaned = last.trim_matches(|ch: char| !ch.is_alphanumeric());
            let prefix_len: usize = cleaned
                .chars()
                .take_while(|ch| ch.is_ascii_digit())
                .map(char::len_utf8)
                .sum();
            let unit = cleaned[prefix_len..].to_ascii_lowercase();
            if prefix_len > 0 && is_quantity_unit_word(&unit) {
                tokens.pop();
            } else {
                break;
            }
        }
        if let Some(first_token) = tokens.first() {
            let cleaned = first_token.trim_matches(|ch: char| !ch.is_alphanumeric());
            if !cleaned.is_empty()
                && cleaned.len() <= 2
                && cleaned.chars().all(|ch| ch.is_ascii_digit())
            {
                tokens.remove(0);
            }
        }
        if tokens.is_empty() {
            continue;
        }
        if let Some(name) =
            clean_item_value_ctx(&tokens.join(" "), MAX_ITEM_CHARS, context, Some(line_index))
        {
            return Some(name);
        }
    }
    None
}

fn currency_piece_is_empty(piece: &str) -> bool {
    let trimmed = piece
        .trim()
        .trim_matches(|ch: char| matches!(ch, '(' | ')' | ','));
    if trimmed.is_empty() {
        return true;
    }
    is_currency_token_loose(trimmed)
}

fn price_only_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    let Some(found) = find_item_amount(trimmed) else {
        return false;
    };
    currency_piece_is_empty(&trimmed[..found.start()])
        && currency_piece_is_empty(&trimmed[found.end()..])
}

fn clean_price_block_name(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty()
        || PAGE_HEADER_RE.is_match(trimmed)
        || looks_like_address_line(trimmed)
        || is_table_number_line(trimmed)
        || line_is_summary_only(trimmed)
        || find_item_amount(trimmed).is_some()
        || line_is_mostly_date(trimmed)
        || GENERIC_FIELD_LINE_RE.is_match(trimmed)
        || FIELD_START_RE.is_match(trimmed)
        || is_document_title_line(trimmed)
    {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let first_word = lower
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches(|ch: char| !ch.is_alphanumeric());
    if matches!(
        first_word,
        "cashier"
            | "server"
            | "customer"
            | "guest"
            | "patient"
            | "tel"
            | "phone"
            | "date"
            | "address"
            | "member"
            | "name"
            | "plan"
    ) {
        return None;
    }
    let mut tokens: Vec<&str> = trimmed.split_whitespace().collect();
    strip_leading_quantity_tokens(&mut tokens);
    strip_trailing_quantity_tokens(&mut tokens);
    if tokens.is_empty() {
        return None;
    }
    clean_item_value(&tokens.join(" "), MAX_ITEM_CHARS)
}

fn item_from_price_block(text: &str) -> Option<String> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let mut index = 0usize;
    while index < lines.len() {
        if !price_only_line(lines[index]) {
            index += 1;
            continue;
        }
        let price_start = index;
        let mut price_end = index;
        while price_end < lines.len() && price_only_line(lines[price_end]) {
            price_end += 1;
        }
        let price_count = price_end - price_start;
        if price_count > 0 && price_count <= 20 {
            let mut name_start = price_start;
            while name_start > 0 && clean_price_block_name(lines[name_start - 1]).is_some() {
                name_start -= 1;
            }
            let quantity_lines = lines[price_start..price_end]
                .iter()
                .filter(|line| {
                    let trimmed = line.trim();
                    !trimmed.is_empty()
                        && trimmed.len() <= 3
                        && trimmed.chars().all(|ch| ch.is_ascii_digit())
                })
                .count();
            let name_count = price_start - name_start;
            if name_count == price_count || name_count + quantity_lines == price_count {
                if let Some(first) = clean_price_block_name(lines[name_start]) {
                    return Some(first);
                }
            }
            if name_count == 0 && price_start >= 2 {
                let quantity = lines[price_start - 1].trim();
                if !quantity.is_empty()
                    && quantity.len() <= 3
                    && quantity.chars().all(|ch| ch.is_ascii_digit())
                {
                    if let Some(first) = clean_price_block_name(lines[price_start - 2]) {
                        return Some(first);
                    }
                }
            }
            return None;
        }
        index = price_end;
    }
    None
}

fn receipt_thing_key(value: &str) -> String {
    let tokens: Vec<String> = value
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(|token| token.to_ascii_lowercase())
        .collect();
    let start = tokens
        .iter()
        .position(|token| !token.chars().all(|ch| ch.is_ascii_digit()))
        .unwrap_or(tokens.len());
    tokens[start..].join(" ")
}

fn is_receipt_descriptor_code(token: &str) -> bool {
    if token.is_empty() || token.len() > 16 {
        return false;
    }
    token
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '/' | '.'))
        && (token.chars().any(|ch| ch.is_ascii_digit()) || token.len() <= 4)
}

fn is_receipt_descriptor_value(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    if token.chars().all(|ch| ch.is_ascii_digit()) || is_size_grade_word(&lower) {
        return true;
    }
    const COLOURS: &[&str] = &[
        "amber",
        "aqua",
        "assorted",
        "beige",
        "black",
        "blue",
        "bright",
        "bronze",
        "brown",
        "burgundy",
        "charcoal",
        "checked",
        "clear",
        "copper",
        "coral",
        "cream",
        "crimson",
        "cyan",
        "dark",
        "floral",
        "forest",
        "fuchsia",
        "glossy",
        "gold",
        "gray",
        "green",
        "grey",
        "indigo",
        "ivory",
        "khaki",
        "lavender",
        "light",
        "lime",
        "magenta",
        "maroon",
        "matte",
        "metallic",
        "mint",
        "multicolor",
        "multicolour",
        "mustard",
        "navy",
        "olive",
        "orange",
        "pale",
        "patterned",
        "peach",
        "plain",
        "plum",
        "purple",
        "red",
        "rose",
        "rust",
        "sand",
        "scarlet",
        "sea",
        "silver",
        "sky",
        "solid",
        "stone",
        "striped",
        "tan",
        "teal",
        "transparent",
        "turquoise",
        "violet",
        "white",
        "wine",
        "yellow",
    ];
    COLOURS.contains(&lower.as_str())
        || (token.chars().any(|ch| ch.is_ascii_digit())
            && token.len() <= 12
            && token
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '/')))
}

fn is_receipt_descriptor_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return true;
    }
    let tokens: Vec<&str> = trimmed
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect();
    if tokens.len() < 2 {
        return false;
    }
    let first = tokens[0].to_ascii_lowercase();
    let separator = trimmed.contains(':') || trimmed.contains('=');
    let rest = &tokens[1..];
    match first.as_str() {
        "size" | "colour" | "color" => {
            if rest.is_empty() {
                return false;
            }
            if separator && rest.len() <= 4 {
                return true;
            }
            rest.iter().all(|token| is_receipt_descriptor_value(token))
        }
        "serial" | "sn" => {
            let value = match rest.first() {
                Some(next)
                    if matches!(
                        next.to_ascii_lowercase().as_str(),
                        "no" | "number" | "num" | "nr" | "code"
                    ) =>
                {
                    &rest[1..]
                }
                _ => rest,
            };
            !value.is_empty()
                && (separator || value.iter().all(|token| is_receipt_descriptor_code(token)))
        }
        "barcode" => {
            let value = match rest.first() {
                Some(next) if next.eq_ignore_ascii_case("code") => &rest[1..],
                _ => rest,
            };
            !value.is_empty()
                && (separator || value.iter().all(|token| is_receipt_descriptor_code(token)))
        }
        "bar" => {
            if rest
                .first()
                .is_some_and(|next| next.eq_ignore_ascii_case("code"))
            {
                let value = &rest[1..];
                !value.is_empty()
                    && (separator || value.iter().all(|token| is_receipt_descriptor_code(token)))
            } else {
                false
            }
        }
        "ean" | "upc" | "sku" => {
            !rest.is_empty()
                && (separator || rest.iter().all(|token| is_receipt_descriptor_code(token)))
        }
        _ => false,
    }
}

fn is_receipt_non_thing_name(name: &str) -> bool {
    let key = receipt_thing_key(name);
    if key.is_empty() {
        return true;
    }
    let tokens: Vec<&str> = key.split(' ').collect();
    const EXACT: &[&str] = &[
        "admin fee",
        "administration fee",
        "bag",
        "bag charge",
        "bag fee",
        "bags",
        "bonus points",
        "bottle deposit",
        "bulk discount",
        "baki",
        "balance due at pickup",
        "balance due on pickup",
        "balance on collection",
        "balance on delivery",
        "balance on pickup",
        "carrier bag",
        "cash change",
        "cash on delivery",
        "cod",
        "due on delivery",
        "due on pickup",
        "kembali",
        "kembalian",
        "pay on delivery",
        "sukli",
        "balance",
        "balance due",
        "balance payable",
        "change",
        "change due",
        "city tax",
        "credit issued",
        "credit memo",
        "credit note",
        "deposit paid",
        "deposit received",
        "down payment",
        "downpayment",
        "e wallet",
        "ewallet",
        "gcash ewallet",
        "gcash type ewallet",
        "grand total",
        "installment",
        "instalment",
        "maya wallet",
        "net amount",
        "net payable",
        "net total",
        "partial payment",
        "part payment",
        "payment",
        "payment made",
        "payment received",
        "refund",
        "refund amount",
        "refund due",
        "refund issued",
        "refund tender",
        "refund to card",
        "refund total",
        "refunded",
        "refunds",
        "remaining balance",
        "return credit",
        "returned credit",
        "salamat",
        "salamat po",
        "store credit",
        "store credit issued",
        "sub total",
        "subtotal",
        "thank you",
        "thank you come again",
        "thanks",
        "thankyou",
        "total",
        "total due",
        "total payable",
        "total refund",
        "youre welcome",
        "container deposit",
        "convenience fee",
        "corkage",
        "corkage fee",
        "courier fee",
        "cover charge",
        "delivery",
        "delivery charge",
        "delivery cost",
        "delivery fee",
        "deposit",
        "deposit fee",
        "deposits",
        "discount",
        "discounts",
        "employee discount",
        "express delivery",
        "extended warranty",
        "freight",
        "gst",
        "cgst",
        "government tax",
        "gratuities",
        "gratuity",
        "grocery bag",
        "handling fee",
        "igst",
        "input tax",
        "labor",
        "labor charge",
        "labour",
        "labour charge",
        "local delivery",
        "local tax",
        "loyalty discount",
        "loyalty points",
        "member discount",
        "output tax",
        "packaging fee",
        "packing fee",
        "paper bag",
        "plastic bag",
        "platform fee",
        "point",
        "points",
        "points balance",
        "points earned",
        "points redeemed",
        "postage",
        "processing fee",
        "promo discount",
        "pwd discount",
        "reward points",
        "rewards points",
        "round",
        "round off",
        "rounding",
        "rounding adjustment",
        "rounding off",
        "sales tax",
        "same day delivery",
        "security deposit",
        "senior discount",
        "service",
        "service charge",
        "service fee",
        "service labor",
        "service labour",
        "service tax",
        "shipping",
        "shipping charge",
        "shipping cost",
        "shipping fee",
        "shopping bag",
        "state tax",
        "student discount",
        "takeaway fee",
        "takeout fee",
        "tax",
        "tax amount",
        "taxes",
        "tip",
        "tips",
        "vat",
        "vat amount",
        "warranty",
        "warranty plan",
        "warranty text",
        "workmanship",
    ];
    if EXACT.contains(&key.as_str()) {
        return true;
    }
    let alpha: Vec<&str> = tokens
        .iter()
        .copied()
        .filter(|token| token.chars().any(|ch| ch.is_alphabetic()))
        .collect();
    if alpha.is_empty() {
        return false;
    }
    const PAYMENT_WORDS: &[&str] = &[
        "amex",
        "amount",
        "apple",
        "approval",
        "approved",
        "at",
        "aud",
        "authorized",
        "advance",
        "balance",
        "bank",
        "bdo",
        "bpi",
        "by",
        "cad",
        "card",
        "cardholder",
        "cardholders",
        "cards",
        "cash",
        "cashier",
        "check",
        "cheque",
        "client",
        "clients",
        "company",
        "companies",
        "customer",
        "customers",
        "cimb",
        "cny",
        "cod",
        "collect",
        "collection",
        "contactless",
        "credit",
        "debit",
        "dbs",
        "declined",
        "delivery",
        "direct",
        "down",
        "due",
        "eftpos",
        "employer",
        "employers",
        "eur",
        "ewallet",
        "family",
        "final",
        "for",
        "friend",
        "friends",
        "from",
        "full",
        "gcash",
        "gbp",
        "google",
        "grand",
        "grabpay",
        "guardian",
        "guardians",
        "guest",
        "guests",
        "hand",
        "hkd",
        "hsbc",
        "idr",
        "in",
        "initial",
        "inr",
        "insurance",
        "insured",
        "insurer",
        "insurers",
        "interac",
        "issued",
        "jpy",
        "lah",
        "landbank",
        "master",
        "mastercard",
        "maya",
        "maybank",
        "metrobank",
        "money",
        "mxn",
        "myr",
        "nab",
        "net",
        "now",
        "nzd",
        "ocbc",
        "of",
        "on",
        "online",
        "order",
        "outstanding",
        "p",
        "paid",
        "partner",
        "partners",
        "part",
        "partial",
        "party",
        "patient",
        "patients",
        "pay",
        "payable",
        "payment",
        "payments",
        "paylah",
        "paymaya",
        "paynow",
        "paypal",
        "paywave",
        "php",
        "pickup",
        "qr",
        "qrph",
        "r",
        "rbc",
        "received",
        "refund",
        "refunded",
        "refunds",
        "relative",
        "remaining",
        "samsung",
        "scotiabank",
        "sepa",
        "settle",
        "settled",
        "settlement",
        "sgd",
        "shopeepay",
        "spouse",
        "standing",
        "store",
        "subtotal",
        "tender",
        "tendered",
        "terminal",
        "thb",
        "third",
        "through",
        "transaction",
        "to",
        "total",
        "type",
        "uob",
        "transfer",
        "usd",
        "using",
        "via",
        "visa",
        "vnd",
        "westpac",
        "wire",
        "with",
        "zar",
    ];
    if alpha.iter().all(|token| PAYMENT_WORDS.contains(token))
        && alpha.iter().any(|token| {
            matches!(
                *token,
                "amex"
                    | "apple"
                    | "bank"
                    | "card"
                    | "cards"
                    | "cash"
                    | "cashier"
                    | "check"
                    | "cheque"
                    | "contactless"
                    | "credit"
                    | "dbs"
                    | "debit"
                    | "direct"
                    | "due"
                    | "eftpos"
                    | "gcash"
                    | "google"
                    | "grand"
                    | "grabpay"
                    | "hsbc"
                    | "interac"
                    | "master"
                    | "mastercard"
                    | "maya"
                    | "maybank"
                    | "metrobank"
                    | "money"
                    | "net"
                    | "nab"
                    | "ocbc"
                    | "online"
                    | "order"
                    | "paid"
                    | "pay"
                    | "payment"
                    | "payments"
                    | "paylah"
                    | "paymaya"
                    | "paynow"
                    | "paypal"
                    | "paywave"
                    | "qr"
                    | "qrph"
                    | "rbc"
                    | "received"
                    | "refund"
                    | "refunded"
                    | "refunds"
                    | "samsung"
                    | "scotiabank"
                    | "sepa"
                    | "settle"
                    | "settled"
                    | "settlement"
                    | "shopeepay"
                    | "standing"
                    | "subtotal"
                    | "tender"
                    | "tendered"
                    | "total"
                    | "transfer"
                    | "uob"
                    | "visa"
                    | "westpac"
                    | "wire"
            )
        })
    {
        return true;
    }
    const DELIVERY_WORDS: &[&str] = &[
        "amount",
        "and",
        "carriage",
        "carriages",
        "charge",
        "charges",
        "cost",
        "costs",
        "courier",
        "day",
        "deliveries",
        "delivery",
        "express",
        "fee",
        "fees",
        "freight",
        "free",
        "handling",
        "local",
        "next",
        "or",
        "packaging",
        "packing",
        "postage",
        "rush",
        "same",
        "service",
        "ship",
        "shipping",
        "standard",
        "total",
    ];
    if alpha.iter().any(|token| {
        matches!(
            *token,
            "delivery"
                | "deliveries"
                | "shipping"
                | "postage"
                | "freight"
                | "courier"
                | "carriage"
                | "carriages"
        )
    }) && alpha.iter().all(|token| DELIVERY_WORDS.contains(token))
    {
        return true;
    }
    const SERVICE_ACTION_WORDS: &[&str] = &[
        "and",
        "appliance",
        "appliances",
        "assemble",
        "assembled",
        "assembling",
        "assembly",
        "away",
        "carriage",
        "charge",
        "charges",
        "connection",
        "cost",
        "costs",
        "delivery",
        "dispose",
        "disposal",
        "fee",
        "fees",
        "for",
        "free",
        "haul",
        "haulage",
        "hauled",
        "hauling",
        "install",
        "installation",
        "installed",
        "installing",
        "labor",
        "labour",
        "of",
        "old",
        "or",
        "package",
        "packaging",
        "pick",
        "pickup",
        "recycle",
        "recycled",
        "recycling",
        "remove",
        "removal",
        "service",
        "services",
        "set",
        "setup",
        "standard",
        "to",
        "unpack",
        "unpacking",
        "up",
    ];
    if alpha.iter().any(|token| {
        matches!(
            *token,
            "assemble"
                | "assembled"
                | "assembling"
                | "assembly"
                | "dispose"
                | "disposal"
                | "haul"
                | "haulage"
                | "hauled"
                | "hauling"
                | "install"
                | "installation"
                | "installed"
                | "installing"
                | "recycle"
                | "recycled"
                | "recycling"
                | "remove"
                | "removal"
        )
    }) && alpha
        .iter()
        .all(|token| SERVICE_ACTION_WORDS.contains(token))
    {
        return true;
    }
    const CHARGE_WORDS: &[&str] = &[
        "activation",
        "admin",
        "administration",
        "amount",
        "bag",
        "booking",
        "charge",
        "charges",
        "city",
        "cleaning",
        "connection",
        "convenience",
        "cost",
        "costs",
        "cover",
        "corkage",
        "delivery",
        "energy",
        "environmental",
        "facility",
        "fee",
        "fees",
        "fuel",
        "government",
        "handling",
        "installation",
        "local",
        "maintenance",
        "management",
        "municipal",
        "packaging",
        "packing",
        "parking",
        "platform",
        "processing",
        "regulatory",
        "reservation",
        "service",
        "services",
        "shipping",
        "state",
        "surcharge",
        "surcharges",
        "takeaway",
        "takeout",
        "transaction",
        "utility",
        "utilities",
        "waste",
    ];
    if alpha.iter().any(|token| {
        matches!(
            *token,
            "fee" | "fees" | "charge" | "charges" | "surcharge" | "surcharges" | "cost" | "costs"
        )
    }) && alpha.iter().all(|token| CHARGE_WORDS.contains(token))
    {
        return true;
    }
    const TOTAL_LABEL_WORDS: &[&str] = &[
        "after",
        "amount",
        "balance",
        "basket",
        "before",
        "bill",
        "by",
        "card",
        "cart",
        "cash",
        "cashier",
        "change",
        "charge",
        "charges",
        "counter",
        "credit",
        "customer",
        "debit",
        "discount",
        "due",
        "excl",
        "excluding",
        "fee",
        "fees",
        "final",
        "for",
        "goods",
        "grand",
        "gross",
        "gst",
        "in",
        "incl",
        "include",
        "included",
        "including",
        "invoice",
        "item",
        "items",
        "less",
        "line",
        "lines",
        "meter",
        "net",
        "nozzle",
        "of",
        "on",
        "order",
        "paid",
        "payable",
        "payment",
        "points",
        "pos",
        "price",
        "pump",
        "receipt",
        "register",
        "round",
        "rounding",
        "sale",
        "sales",
        "savings",
        "service",
        "services",
        "sub",
        "subtotal",
        "subtotals",
        "tax",
        "tender",
        "tendered",
        "till",
        "to",
        "total",
        "totals",
        "transaction",
        "vat",
        "visa",
        "weight",
    ];
    if alpha.iter().any(|token| {
        matches!(
            *token,
            "total" | "totals" | "subtotal" | "subtotals" | "net" | "gross"
        )
    }) && alpha.iter().all(|token| TOTAL_LABEL_WORDS.contains(token))
    {
        return true;
    }
    const TAX_WORDS: &[&str] = &[
        "added",
        "amount",
        "business",
        "cgst",
        "city",
        "consumption",
        "corporate",
        "due",
        "estate",
        "excise",
        "export",
        "federal",
        "franchise",
        "gov",
        "government",
        "gst",
        "hst",
        "igst",
        "import",
        "income",
        "input",
        "local",
        "municipal",
        "national",
        "output",
        "payable",
        "ppn",
        "professional",
        "property",
        "provincial",
        "real",
        "reduced",
        "sales",
        "service",
        "sgst",
        "standard",
        "state",
        "tax",
        "taxes",
        "total",
        "value",
        "vat",
        "withholding",
        "zero",
        "rated",
        "pst",
        "qst",
        "sst",
        "btw",
        "mwst",
        "iva",
        "tva",
    ];
    if alpha.iter().any(|token| {
        matches!(
            *token,
            "tax" | "taxes" | "vat" | "gst" | "cgst" | "sgst" | "igst" | "ppn"
        )
    }) && alpha.iter().all(|token| TAX_WORDS.contains(token))
    {
        return true;
    }
    const POINTS_WORDS: &[&str] = &[
        "account",
        "available",
        "balance",
        "bonus",
        "card",
        "current",
        "earn",
        "earned",
        "expire",
        "expires",
        "expiring",
        "loyalty",
        "member",
        "members",
        "month",
        "point",
        "points",
        "redeem",
        "redeemed",
        "reward",
        "rewards",
        "this",
        "total",
        "until",
        "valid",
        "week",
        "year",
    ];
    if alpha
        .iter()
        .any(|token| matches!(*token, "point" | "points"))
        && alpha.iter().all(|token| POINTS_WORDS.contains(token))
    {
        return true;
    }
    const BAG_WORDS: &[&str] = &[
        "bag",
        "bags",
        "biodegradable",
        "carrier",
        "charge",
        "charges",
        "checkout",
        "cost",
        "eco",
        "extra",
        "fee",
        "fees",
        "friendly",
        "grocery",
        "large",
        "medium",
        "paper",
        "plastic",
        "reusable",
        "retail",
        "shopping",
        "small",
        "takeaway",
        "takeout",
    ];
    if alpha.iter().any(|token| matches!(*token, "bag" | "bags"))
        && alpha.iter().all(|token| BAG_WORDS.contains(token))
    {
        return true;
    }
    const TIP_WORDS: &[&str] = &[
        "amount",
        "barista",
        "bellhop",
        "charge",
        "courier",
        "delivery",
        "driver",
        "extra",
        "fee",
        "gratuities",
        "gratuity",
        "housekeeping",
        "optional",
        "porter",
        "rider",
        "server",
        "service",
        "staff",
        "tip",
        "tips",
        "valet",
        "waiter",
        "waitress",
    ];
    if alpha
        .iter()
        .any(|token| matches!(*token, "tip" | "tips" | "gratuity" | "gratuities"))
        && alpha.iter().all(|token| TIP_WORDS.contains(token))
    {
        return true;
    }
    const DEPOSIT_WORDS: &[&str] = &[
        "amount",
        "bottle",
        "can",
        "charge",
        "container",
        "crate",
        "damage",
        "deposit",
        "deposits",
        "fee",
        "keg",
        "pallet",
        "refundable",
        "rental",
        "returnable",
        "security",
    ];
    if alpha
        .iter()
        .any(|token| matches!(*token, "deposit" | "deposits"))
        && alpha.iter().all(|token| DEPOSIT_WORDS.contains(token))
    {
        return true;
    }
    const DISCOUNT_WORDS: &[&str] = &[
        "amount",
        "bulk",
        "citizen",
        "discount",
        "discounts",
        "employee",
        "less",
        "loyalty",
        "member",
        "minus",
        "off",
        "promo",
        "promotional",
        "pwd",
        "rebate",
        "sale",
        "savings",
        "sc",
        "senior",
        "staff",
        "student",
        "total",
        "vip",
    ];
    if alpha
        .iter()
        .any(|token| matches!(*token, "discount" | "discounts" | "savings" | "rebate"))
        && alpha.iter().all(|token| DISCOUNT_WORDS.contains(token))
    {
        return true;
    }
    const ROUNDING_WORDS: &[&str] = &[
        "adjustment",
        "amount",
        "down",
        "error",
        "nearest",
        "off",
        "round",
        "rounding",
        "up",
    ];
    if alpha
        .iter()
        .any(|token| matches!(*token, "round" | "rounding"))
        && alpha.iter().all(|token| ROUNDING_WORDS.contains(token))
    {
        return true;
    }
    const CHANGE_WORDS: &[&str] = &[
        "amount", "balance", "cash", "change", "due", "given", "returned",
    ];
    if alpha.contains(&"change") && alpha.iter().all(|token| CHANGE_WORDS.contains(token)) {
        return true;
    }
    const WARRANTY_WORDS: &[&str] = &[
        "a",
        "against",
        "an",
        "and",
        "at",
        "batteries",
        "battery",
        "board",
        "by",
        "card",
        "certificate",
        "chassis",
        "component",
        "components",
        "compressor",
        "compressors",
        "cooling",
        "corrosion",
        "coverage",
        "cover",
        "covered",
        "covering",
        "covers",
        "date",
        "day",
        "days",
        "defect",
        "defects",
        "display",
        "document",
        "drivetrain",
        "electrical",
        "electronic",
        "electronics",
        "engine",
        "engines",
        "extended",
        "for",
        "frame",
        "free",
        "from",
        "gearbox",
        "guarantee",
        "guaranteed",
        "guarantees",
        "heater",
        "heating",
        "if",
        "include",
        "included",
        "includes",
        "including",
        "install",
        "installation",
        "inverter",
        "labor",
        "labors",
        "labour",
        "labours",
        "leak",
        "leaks",
        "lifetime",
        "limited",
        "manufacture",
        "manufacturer",
        "manufacturers",
        "material",
        "materials",
        "mechanical",
        "mo",
        "month",
        "months",
        "motherboard",
        "mos",
        "motor",
        "motors",
        "of",
        "on",
        "or",
        "panel",
        "parts",
        "period",
        "plan",
        "policy",
        "product",
        "products",
        "protection",
        "pump",
        "purchase",
        "removed",
        "repair",
        "replacement",
        "rust",
        "screen",
        "service",
        "structural",
        "text",
        "the",
        "to",
        "transmission",
        "valid",
        "void",
        "warrant",
        "warranties",
        "warranty",
        "with",
        "workmanship",
        "year",
        "years",
        "yr",
        "yrs",
    ];
    alpha.iter().any(|token| {
        matches!(
            *token,
            "warranty" | "warranties" | "warrant" | "guarantee" | "guaranteed" | "guarantees"
        )
    }) && alpha
        .iter()
        .all(|token| WARRANTY_WORDS.contains(token) || token.chars().any(|ch| ch.is_ascii_digit()))
        && !(alpha.len() == 2 && alpha[0] == "warranty" && alpha[1] == "card")
}

fn receipt_thing_allowed(name: &str) -> bool {
    !is_rate_status_phrase(name)
        && !is_receipt_non_thing_name(name)
        && !is_receipt_descriptor_name(name)
}

fn add_receipt_thing(seen: &mut Vec<String>, name: &str) -> bool {
    if !receipt_thing_allowed(name) {
        return false;
    }
    let key = receipt_thing_key(name);
    if key.is_empty() {
        return false;
    }
    if !seen.iter().any(|existing| existing == &key) {
        seen.push(key);
    }
    seen.len() >= 2
}

fn receipt_price_block_names(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let mut names = Vec::new();
    let mut index = 0usize;
    while index < lines.len() {
        if !price_only_line(lines[index]) {
            index += 1;
            continue;
        }
        let price_start = index;
        let mut price_end = index;
        while price_end < lines.len() && price_only_line(lines[price_end]) {
            price_end += 1;
        }
        let price_count = price_end - price_start;
        if price_count > 0 && price_count <= 20 {
            let mut name_start = price_start;
            while name_start > 0 && clean_price_block_name(lines[name_start - 1]).is_some() {
                name_start -= 1;
            }
            let quantity_lines = lines[price_start..price_end]
                .iter()
                .filter(|line| {
                    let trimmed = line.trim();
                    !trimmed.is_empty()
                        && trimmed.len() <= 3
                        && trimmed.chars().all(|ch| ch.is_ascii_digit())
                })
                .count();
            let name_count = price_start - name_start;
            if name_count == price_count || name_count + quantity_lines == price_count {
                for line in &lines[name_start..price_start] {
                    if let Some(name) = clean_price_block_name(line) {
                        names.push(name);
                    }
                }
            } else if name_count == 0 && price_start >= 2 {
                let quantity = lines[price_start - 1].trim();
                if !quantity.is_empty()
                    && quantity.len() <= 3
                    && quantity.chars().all(|ch| ch.is_ascii_digit())
                {
                    if let Some(name) = clean_price_block_name(lines[price_start - 2]) {
                        names.push(name);
                    }
                }
            }
        }
        index = price_end;
    }
    names
}

fn receipt_price_block_item_line(text: &str) -> Option<String> {
    receipt_price_block_names(text)
        .into_iter()
        .find(|name| receipt_thing_allowed(name))
}

fn first_receipt_priced_item_line(text: &str, context: &SummaryContext) -> Option<String> {
    for (index, line) in text.lines().enumerate() {
        match priced_line_outcome(line, context, index) {
            PricedLineOutcome::NotItemLine => continue,
            PricedLineOutcome::Product(name, _) if !receipt_thing_allowed(&name) => continue,
            PricedLineOutcome::Product(name, _) => return Some(name),
            PricedLineOutcome::Doubt => return None,
        }
    }
    None
}

fn first_receipt_quantity_item_line(text: &str, context: &SummaryContext) -> Option<String> {
    for (index, line) in text.lines().enumerate() {
        match priced_line_outcome(line, context, index) {
            PricedLineOutcome::NotItemLine => continue,
            PricedLineOutcome::Product(name, _) if !receipt_thing_allowed(&name) => continue,
            PricedLineOutcome::Product(name, true) => return Some(name),
            PricedLineOutcome::Product(_, false) | PricedLineOutcome::Doubt => return None,
        }
    }
    None
}

fn first_receipt_unpriced_quantity_item_line(
    text: &str,
    context: &SummaryContext,
) -> Option<String> {
    if has_foreign_receipt_title(text) {
        return None;
    }
    let lines: Vec<&str> = text.lines().collect();
    let (start, end) = item_fallback_bounds(&lines);
    for (offset, line) in lines[start..end].iter().enumerate() {
        let line_index = start + offset;
        let trimmed = line.trim();
        if trimmed.len() < 3
            || looks_like_address_line(trimmed)
            || line_is_mostly_date(trimmed)
            || is_document_title_line(trimmed)
            || item_fallback_header_reference(trimmed)
        {
            continue;
        }
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        if tokens.len() < 2 {
            continue;
        }
        let first = tokens[0].trim_matches(|ch: char| !ch.is_alphanumeric());
        let leading_count =
            !first.is_empty() && first.len() <= 2 && first.chars().all(|ch| ch.is_ascii_digit());
        let has_x_quantity = tokens.iter().any(|token| {
            let cleaned = token.trim_matches(|ch: char| !ch.is_alphanumeric());
            is_attached_x_quantity(cleaned)
        });
        if !leading_count && !has_x_quantity {
            continue;
        }
        let mut item_tokens = tokens;
        strip_trailing_quantity_tokens(&mut item_tokens);
        strip_leading_quantity_tokens(&mut item_tokens);
        if let Some(first_token) = item_tokens.first() {
            let cleaned = first_token.trim_matches(|ch: char| !ch.is_alphanumeric());
            if !cleaned.is_empty()
                && cleaned.len() <= 2
                && cleaned.chars().all(|ch| ch.is_ascii_digit())
            {
                item_tokens.remove(0);
            }
        }
        if item_tokens.is_empty() {
            continue;
        }
        if let Some(name) = clean_item_value_ctx(
            &item_tokens.join(" "),
            MAX_ITEM_CHARS,
            context,
            Some(line_index),
        ) {
            if receipt_thing_allowed(&name) {
                return Some(name);
            }
        }
    }
    None
}

fn first_receipt_bare_priced_item_line(text: &str, context: &SummaryContext) -> Option<String> {
    if has_foreign_receipt_title(text) {
        return None;
    }
    let lines: Vec<&str> = text.lines().collect();
    let (start, end) = item_fallback_bounds(&lines);
    for (offset, line) in lines[start..end].iter().enumerate() {
        let line_index = start + offset;
        let trimmed = line.trim();
        if trimmed.len() < 4
            || looks_like_address_line(trimmed)
            || line_is_mostly_date(trimmed)
            || is_document_title_line(trimmed)
            || is_table_number_line(trimmed)
            || FIELD_START_RE.is_match(trimmed)
            || item_fallback_header_reference(trimmed)
        {
            continue;
        }
        let Some(last) = trimmed.split_whitespace().last() else {
            continue;
        };
        if last.starts_with('#') {
            continue;
        }
        let cleaned = last.trim_matches(|ch: char| !ch.is_alphanumeric());
        if cleaned.len() < 3 || cleaned.len() > 7 || !cleaned.chars().all(|ch| ch.is_ascii_digit())
        {
            continue;
        }
        let Some(before) = trimmed.strip_suffix(last) else {
            continue;
        };
        if before.contains('#')
            || before.split_whitespace().any(|token| {
                let cleaned = token.trim_matches(|ch: char| !ch.is_alphanumeric());
                month_number(cleaned).is_some()
            })
            || !before.chars().any(|ch| ch.is_alphabetic())
            || tokens_before_amount_are_summary_ctx(before, context, Some(line_index))
        {
            continue;
        }
        let mut tokens: Vec<&str> = before.split_whitespace().collect();
        strip_trailing_currency_tokens(&mut tokens, before);
        strip_trailing_quantity_tokens(&mut tokens);
        strip_leading_quantity_tokens(&mut tokens);
        while let Some(last) = tokens.last() {
            let cleaned = last.trim_matches(|ch: char| !ch.is_alphanumeric());
            let prefix_len: usize = cleaned
                .chars()
                .take_while(|ch| ch.is_ascii_digit())
                .map(char::len_utf8)
                .sum();
            let unit = cleaned[prefix_len..].to_ascii_lowercase();
            if prefix_len > 0 && is_quantity_unit_word(&unit) {
                tokens.pop();
            } else {
                break;
            }
        }
        if let Some(first_token) = tokens.first() {
            let cleaned = first_token.trim_matches(|ch: char| !ch.is_alphanumeric());
            if !cleaned.is_empty()
                && cleaned.len() <= 2
                && cleaned.chars().all(|ch| ch.is_ascii_digit())
            {
                tokens.remove(0);
            }
        }
        if tokens.is_empty() {
            continue;
        }
        if let Some(name) =
            clean_item_value_ctx(&tokens.join(" "), MAX_ITEM_CHARS, context, Some(line_index))
        {
            if receipt_thing_allowed(&name) {
                return Some(name);
            }
        }
    }
    None
}

fn receipt_lists_several_things(text: &str, context: &SummaryContext, primary: &str) -> bool {
    let mut seen: Vec<String> = Vec::new();
    let _ = add_receipt_thing(&mut seen, primary);
    for (index, line) in text.lines().enumerate() {
        if let PricedLineOutcome::Product(name, _) = priced_line_outcome(line, context, index) {
            if add_receipt_thing(&mut seen, &name) {
                return true;
            }
        }
    }
    for name in receipt_price_block_names(text) {
        if add_receipt_thing(&mut seen, &name) {
            return true;
        }
    }
    if looks_like_ticket_document(text) || has_foreign_receipt_title(text) {
        return false;
    }
    let lines: Vec<&str> = text.lines().collect();
    let (start, end) = item_fallback_bounds(&lines);
    for (offset, line) in lines[start..end].iter().enumerate() {
        let line_index = start + offset;
        let trimmed = line.trim();
        if trimmed.len() < 3
            || looks_like_address_line(trimmed)
            || line_is_mostly_date(trimmed)
            || is_document_title_line(trimmed)
            || item_fallback_header_reference(trimmed)
        {
            continue;
        }
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        if tokens.len() < 2 {
            continue;
        }
        let first = tokens[0].trim_matches(|ch: char| !ch.is_alphanumeric());
        let leading_count =
            !first.is_empty() && first.len() <= 2 && first.chars().all(|ch| ch.is_ascii_digit());
        let has_x_quantity = tokens.iter().any(|token| {
            let cleaned = token.trim_matches(|ch: char| !ch.is_alphanumeric());
            is_attached_x_quantity(cleaned)
        });
        if !leading_count && !has_x_quantity {
            continue;
        }
        let mut item_tokens = tokens;
        strip_trailing_quantity_tokens(&mut item_tokens);
        strip_leading_quantity_tokens(&mut item_tokens);
        if let Some(first_token) = item_tokens.first() {
            let cleaned = first_token.trim_matches(|ch: char| !ch.is_alphanumeric());
            if !cleaned.is_empty()
                && cleaned.len() <= 2
                && cleaned.chars().all(|ch| ch.is_ascii_digit())
            {
                item_tokens.remove(0);
            }
        }
        if item_tokens.is_empty() {
            continue;
        }
        if let Some(name) = clean_item_value_ctx(
            &item_tokens.join(" "),
            MAX_ITEM_CHARS,
            context,
            Some(line_index),
        ) {
            if add_receipt_thing(&mut seen, &name) {
                return true;
            }
        }
    }
    for (offset, line) in lines[start..end].iter().enumerate() {
        let line_index = start + offset;
        let trimmed = line.trim();
        if trimmed.len() < 4
            || looks_like_address_line(trimmed)
            || line_is_mostly_date(trimmed)
            || is_document_title_line(trimmed)
            || is_table_number_line(trimmed)
            || FIELD_START_RE.is_match(trimmed)
            || item_fallback_header_reference(trimmed)
        {
            continue;
        }
        let Some(last) = trimmed.split_whitespace().last() else {
            continue;
        };
        if last.starts_with('#') {
            continue;
        }
        let cleaned = last.trim_matches(|ch: char| !ch.is_alphanumeric());
        if cleaned.len() < 3 || cleaned.len() > 7 || !cleaned.chars().all(|ch| ch.is_ascii_digit())
        {
            continue;
        }
        let Some(before) = trimmed.strip_suffix(last) else {
            continue;
        };
        if before.contains('#')
            || before.split_whitespace().any(|token| {
                let cleaned = token.trim_matches(|ch: char| !ch.is_alphanumeric());
                month_number(cleaned).is_some()
            })
            || !before.chars().any(|ch| ch.is_alphabetic())
            || tokens_before_amount_are_summary_ctx(before, context, Some(line_index))
        {
            continue;
        }
        let mut tokens: Vec<&str> = before.split_whitespace().collect();
        strip_trailing_currency_tokens(&mut tokens, before);
        strip_trailing_quantity_tokens(&mut tokens);
        strip_leading_quantity_tokens(&mut tokens);
        while let Some(last) = tokens.last() {
            let cleaned = last.trim_matches(|ch: char| !ch.is_alphanumeric());
            let prefix_len: usize = cleaned
                .chars()
                .take_while(|ch| ch.is_ascii_digit())
                .map(char::len_utf8)
                .sum();
            let unit = cleaned[prefix_len..].to_ascii_lowercase();
            if prefix_len > 0 && is_quantity_unit_word(&unit) {
                tokens.pop();
            } else {
                break;
            }
        }
        if let Some(first_token) = tokens.first() {
            let cleaned = first_token.trim_matches(|ch: char| !ch.is_alphanumeric());
            if !cleaned.is_empty()
                && cleaned.len() <= 2
                && cleaned.chars().all(|ch| ch.is_ascii_digit())
            {
                tokens.remove(0);
            }
        }
        if tokens.is_empty() {
            continue;
        }
        if let Some(name) =
            clean_item_value_ctx(&tokens.join(" "), MAX_ITEM_CHARS, context, Some(line_index))
        {
            if add_receipt_thing(&mut seen, &name) {
                return true;
            }
        }
    }
    false
}

fn first_line_after_heading(text: &str, prefixes: &[&str]) -> Option<String> {
    let mut take_next = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if take_next {
            return clean_item_value(trimmed, MAX_ITEM_CHARS);
        }
        let lower = trimmed.to_ascii_lowercase();
        if prefixes.iter().any(|prefix| lower.starts_with(prefix)) {
            take_next = true;
        }
    }
    None
}

const RATE_STATUS_RATE_WORDS: &[&str] = &[
    "standard",
    "monthly",
    "annual",
    "yearly",
    "quarterly",
    "weekly",
    "daily",
    "hourly",
    "cloud",
    "tier",
    "plan",
    "basic",
    "premium",
    "pro",
    "plus",
    "garden",
    "regular",
    "flat",
    "fixed",
    "unit",
    "per",
    "rate",
    "subscription",
    "trial",
    "promo",
    "promotional",
    "discount",
    "discounted",
    "senior",
    "starter",
    "business",
    "enterprise",
    "custom",
    "flexible",
    "variable",
];

const RATE_STATUS_STATUS_WORDS: &[&str] = &[
    "waived",
    "included",
    "paid",
    "unpaid",
    "charge",
    "charges",
    "free",
    "complimentary",
    "no",
    "not",
    "excluded",
    "covered",
    "void",
    "voided",
    "settled",
    "pending",
    "active",
    "inactive",
    "applied",
    "approved",
];

const RATE_STATUS_PAIRS: &[(&str, &str)] = &[
    ("cloud", "tier"),
    ("garden", "plan"),
    ("per", "month"),
    ("per", "year"),
    ("per", "quarter"),
    ("per", "week"),
    ("per", "day"),
    ("flat", "rate"),
    ("fixed", "rate"),
    ("unit", "rate"),
    ("standard", "plan"),
    ("basic", "plan"),
    ("premium", "plan"),
    ("monthly", "plan"),
    ("annual", "plan"),
    ("starter", "plan"),
    ("business", "plan"),
    ("subscription", "plan"),
];

fn rate_status_tokens(value: &str) -> Vec<String> {
    value
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(|token| token.to_ascii_lowercase())
        .collect()
}

fn is_rate_status_phrase(value: &str) -> bool {
    let tokens = rate_status_tokens(value);
    if tokens.is_empty() {
        return false;
    }
    let mut saw_status = false;
    for token in &tokens {
        if RATE_STATUS_STATUS_WORDS.contains(&token.as_str()) {
            saw_status = true;
        } else if RATE_STATUS_RATE_WORDS.contains(&token.as_str()) {
            continue;
        } else {
            return false;
        }
    }
    saw_status
}

fn is_meta_only_phrase(value: &str) -> bool {
    let tokens = rate_status_tokens(value);
    !tokens.is_empty() && tokens.iter().all(|token| rate_status_kind(token).is_some())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RateStatusKind {
    Rate,
    Status,
}

fn rate_status_kind(token: &str) -> Option<RateStatusKind> {
    let lower = token
        .trim_matches(|ch: char| !ch.is_alphanumeric())
        .to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    if RATE_STATUS_STATUS_WORDS.contains(&lower.as_str()) {
        return Some(RateStatusKind::Status);
    }
    if RATE_STATUS_RATE_WORDS.contains(&lower.as_str()) {
        return Some(RateStatusKind::Rate);
    }
    None
}

fn is_rate_phrase_pair(first: &str, second: &str) -> bool {
    let first = first
        .trim_matches(|ch: char| !ch.is_alphanumeric())
        .to_ascii_lowercase();
    let second = second
        .trim_matches(|ch: char| !ch.is_alphanumeric())
        .to_ascii_lowercase();
    RATE_STATUS_PAIRS.contains(&(first.as_str(), second.as_str()))
}

fn consume_rate_prefix(tokens: &[&str]) -> usize {
    if tokens.is_empty() || rate_status_kind(tokens[0]) != Some(RateStatusKind::Rate) {
        return 0;
    }
    if tokens.len() >= 2
        && rate_status_kind(tokens[1]) == Some(RateStatusKind::Rate)
        && is_rate_phrase_pair(tokens[0], tokens[1])
    {
        return 2;
    }
    1
}

fn consume_rate_suffix(tokens: &[&str]) -> usize {
    let Some(last) = tokens.last() else {
        return 0;
    };
    if rate_status_kind(last) != Some(RateStatusKind::Rate) {
        return 0;
    }
    if tokens.len() >= 2 && is_rate_phrase_pair(tokens[tokens.len() - 2], last) {
        return 2;
    }
    1
}

fn consume_status_prefix(tokens: &[&str]) -> usize {
    if tokens.is_empty() || rate_status_kind(tokens[0]) != Some(RateStatusKind::Status) {
        return 0;
    }
    if tokens.len() >= 2 && rate_status_kind(tokens[1]) == Some(RateStatusKind::Status) {
        2
    } else {
        1
    }
}

fn consume_status_suffix(tokens: &[&str]) -> usize {
    let Some(last) = tokens.last() else {
        return 0;
    };
    if rate_status_kind(last) != Some(RateStatusKind::Status) {
        return 0;
    }
    if tokens.len() >= 2
        && rate_status_kind(tokens[tokens.len() - 2]) == Some(RateStatusKind::Status)
    {
        2
    } else {
        1
    }
}

fn strip_meta_prefix(tokens: &mut Vec<&str>, columns: usize) {
    for _ in 0..columns {
        let Some(first) = tokens.first() else {
            break;
        };
        let Some(kind) = rate_status_kind(first) else {
            break;
        };
        let consumed = match kind {
            RateStatusKind::Rate => consume_rate_prefix(tokens),
            RateStatusKind::Status => consume_status_prefix(tokens),
        };
        if consumed == 0 || tokens.len() <= consumed {
            break;
        }
        tokens.drain(..consumed);
    }
}

fn strip_meta_suffix(tokens: &mut Vec<&str>, columns: usize) {
    for _ in 0..columns {
        let Some(last) = tokens.last() else {
            break;
        };
        let Some(kind) = rate_status_kind(last) else {
            break;
        };
        let consumed = match kind {
            RateStatusKind::Rate => consume_rate_suffix(tokens),
            RateStatusKind::Status => consume_status_suffix(tokens),
        };
        if consumed == 0 || tokens.len() <= consumed {
            break;
        }
        let keep = tokens.len() - consumed;
        tokens.truncate(keep);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemTableColumn {
    Description,
    Rate,
    Status,
    Amount,
}

fn parse_item_table_header(line: &str) -> Option<Vec<ItemTableColumn>> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.chars().any(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let mut columns = Vec::new();
    for raw in trimmed.split(|ch: char| ch.is_whitespace() || matches!(ch, '|' | ',' | ':')) {
        let token: String = raw
            .chars()
            .filter(|ch| ch.is_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        if token.is_empty() || matches!(token.as_str(), "php" | "peso" | "pesos" | "currency") {
            continue;
        }
        let column = match token.as_str() {
            "description" | "descr" | "desc" | "particulars" | "particular" | "item" | "items"
            | "service" | "services" | "details" | "detail" | "product" | "products"
            | "merchandise" | "name" => ItemTableColumn::Description,
            "rate" | "rates" => ItemTableColumn::Rate,
            "status" => ItemTableColumn::Status,
            "amount" | "amt" | "total" | "price" | "cost" | "value" => ItemTableColumn::Amount,
            _ => return None,
        };
        columns.push(column);
    }
    let description_count = columns
        .iter()
        .filter(|column| matches!(**column, ItemTableColumn::Description))
        .count();
    let amount_count = columns
        .iter()
        .filter(|column| matches!(**column, ItemTableColumn::Amount))
        .count();
    let has_rate = columns
        .iter()
        .any(|column| matches!(*column, ItemTableColumn::Rate));
    let has_status = columns
        .iter()
        .any(|column| matches!(*column, ItemTableColumn::Status));
    if description_count == 1 && amount_count == 1 && (has_rate || has_status) {
        Some(columns)
    } else {
        None
    }
}

fn item_table_meta_count(columns: &[ItemTableColumn]) -> usize {
    columns
        .iter()
        .filter(|column| matches!(**column, ItemTableColumn::Rate | ItemTableColumn::Status))
        .count()
}

fn item_table_row_tokens(text: &str) -> Vec<&str> {
    text.split_whitespace()
        .map(|token| token.trim_matches(|ch: char| matches!(ch, '|' | ';')))
        .filter(|token| !token.is_empty())
        .collect()
}

fn strip_table_currency_edge(tokens: &mut Vec<&str>, from_end: bool) {
    loop {
        let Some(token) = (if from_end {
            tokens.last().copied()
        } else {
            tokens.first().copied()
        }) else {
            break;
        };
        if is_currency_token_loose(token) {
            if from_end {
                tokens.pop();
            } else {
                tokens.remove(0);
            }
        } else {
            break;
        }
    }
}

fn derive_item_table_description(
    columns: &[ItemTableColumn],
    before: &str,
    after: &str,
) -> Option<String> {
    let description_index = columns
        .iter()
        .position(|column| *column == ItemTableColumn::Description)?;
    let amount_index = columns
        .iter()
        .position(|column| *column == ItemTableColumn::Amount)?;
    let (source, meta_before, meta_after) = if description_index < amount_index {
        (
            before,
            item_table_meta_count(&columns[..description_index]),
            item_table_meta_count(&columns[description_index + 1..amount_index]),
        )
    } else {
        (
            after,
            item_table_meta_count(&columns[amount_index + 1..description_index]),
            item_table_meta_count(&columns[description_index + 1..]),
        )
    };
    let mut tokens = item_table_row_tokens(source);
    strip_table_currency_edge(&mut tokens, description_index < amount_index);
    strip_meta_prefix(&mut tokens, meta_before);
    strip_meta_suffix(&mut tokens, meta_after);
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" "))
    }
}

struct ItemTableLabeledRow<'a> {
    description: Option<&'a str>,
    amount: Option<&'a str>,
    saw_description_label: bool,
    saw_rate_or_status_label: bool,
    saw_amount_label: bool,
}

fn parse_item_table_labeled_row(line: &str) -> Option<ItemTableLabeledRow<'_>> {
    let captures: Vec<_> = ITEM_TABLE_LABEL_RE.captures_iter(line).collect();
    if captures.is_empty() {
        return None;
    }
    let mut row = ItemTableLabeledRow {
        description: None,
        amount: None,
        saw_description_label: false,
        saw_rate_or_status_label: false,
        saw_amount_label: false,
    };
    for (position, caps) in captures.iter().enumerate() {
        let Some(label_match) = caps.get(1) else {
            continue;
        };
        let Some(full_match) = caps.get(0) else {
            continue;
        };
        let value_start = full_match.end();
        let value_end = captures
            .get(position + 1)
            .and_then(|next| next.get(0))
            .map(|next| next.start())
            .unwrap_or(line.len());
        let raw_value = &line[value_start..value_end];
        let value =
            raw_value.trim_matches(|ch: char| ch.is_whitespace() || matches!(ch, '|' | ';' | ','));
        let value = if value.is_empty() { None } else { Some(value) };
        let label = label_match.as_str().to_ascii_lowercase();
        match label.as_str() {
            "description" | "descr" | "desc" | "particulars" | "item" | "service" | "details"
            | "product" => {
                row.saw_description_label = true;
                if row.description.is_none() {
                    row.description = value;
                }
            }
            "rate" | "status" => {
                row.saw_rate_or_status_label = true;
            }
            "amount" | "amt" | "total" | "price" => {
                row.saw_amount_label = true;
                if row.amount.is_none() {
                    row.amount = value;
                }
            }
            _ => {}
        }
    }
    if !row.saw_description_label && !row.saw_rate_or_status_label && !row.saw_amount_label {
        None
    } else {
        Some(row)
    }
}

fn item_amount_is_above_zero(token: &str) -> bool {
    let mut cleaned = String::new();
    for ch in token.chars() {
        match ch {
            '0'..='9' | '.' => cleaned.push(ch),
            'O' | 'o' => cleaned.push('0'),
            'I' | 'l' => cleaned.push('1'),
            ',' => {}
            _ => {}
        }
    }
    let mut parts = cleaned.split('.');
    let whole: u128 = parts.next().unwrap_or("").parse().unwrap_or(0);
    let fraction: String = parts.next().unwrap_or("").chars().take(2).collect();
    whole > 0 || fraction.chars().any(|ch| ch != '0')
}

#[derive(Default)]
struct ItemTableAccumulator {
    positive_rows: usize,
    selected: Option<String>,
    invalid_positive: bool,
}

impl ItemTableAccumulator {
    fn add_row(&mut self, positive: bool, description: Option<String>) {
        if !positive {
            return;
        }
        self.positive_rows += 1;
        if self.positive_rows > 1 || description.is_none() {
            self.invalid_positive = true;
            return;
        }
        self.selected = description;
    }

    fn result(self) -> Option<String> {
        if self.positive_rows == 1 && !self.invalid_positive {
            self.selected
        } else {
            None
        }
    }
}

fn push_item_table_row(
    accumulator: &mut ItemTableAccumulator,
    positive: bool,
    raw_description: Option<String>,
    context: &SummaryContext,
    line_index: usize,
) {
    if !positive {
        return;
    }
    let description = raw_description
        .and_then(|raw| clean_item_value_ctx(&raw, MAX_ITEM_CHARS, context, Some(line_index)));
    accumulator.add_row(true, description);
}

fn parse_item_table_after_header(
    lines: &[&str],
    start: usize,
    columns: &[ItemTableColumn],
    context: &SummaryContext,
) -> Option<String> {
    let mut accumulator = ItemTableAccumulator::default();
    let mut pending_description: Option<String> = None;
    for (index, raw_line) in lines.iter().enumerate().skip(start) {
        if index > start + 100 {
            break;
        }
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if is_total_cutoff_line(trimmed) {
            break;
        }
        if parse_item_table_header(trimmed).is_some() {
            continue;
        }
        if let Some(fields) = parse_item_table_labeled_row(trimmed) {
            if let Some(amount_text) = fields.amount {
                if let Some(amount_match) = find_item_amount(amount_text) {
                    let description = fields
                        .description
                        .map(str::to_string)
                        .or_else(|| pending_description.take());
                    pending_description = None;
                    let positive = item_amount_is_above_zero(amount_match.as_str());
                    push_item_table_row(&mut accumulator, positive, description, context, index);
                }
                continue;
            }
            if let Some(description) = fields.description {
                if find_item_amount(trimmed).is_none() {
                    pending_description = Some(description.trim().to_string());
                    continue;
                }
            }
            if fields.saw_description_label
                || fields.saw_rate_or_status_label
                || fields.saw_amount_label
            {
                continue;
            }
        }
        let Some(amount_match) = find_item_amount(trimmed) else {
            if is_meta_only_phrase(trimmed)
                || PAGE_HEADER_RE.is_match(trimmed)
                || looks_like_address_line(trimmed)
                || line_is_mostly_date(trimmed)
                || is_document_title_line(trimmed)
                || GENERIC_FIELD_LINE_RE.is_match(trimmed)
            {
                continue;
            }
            pending_description = match pending_description {
                Some(existing) => Some(format!("{existing} {trimmed}")),
                None => Some(trimmed.to_string()),
            };
            continue;
        };
        let description = pending_description.take().or_else(|| {
            derive_item_table_description(
                columns,
                &trimmed[..amount_match.start()],
                &trimmed[amount_match.end()..],
            )
        });
        let positive = item_amount_is_above_zero(amount_match.as_str());
        push_item_table_row(&mut accumulator, positive, description, context, index);
    }
    accumulator.result()
}

fn parse_standalone_colon_item_table(
    lines: &[&str],
    context: &SummaryContext,
) -> Option<Option<String>> {
    let mut accumulator = ItemTableAccumulator::default();
    let mut saw_row = false;
    for (index, raw_line) in lines.iter().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if saw_row && is_total_cutoff_line(trimmed) {
            break;
        }
        let Some(fields) = parse_item_table_labeled_row(trimmed) else {
            continue;
        };
        if !fields.saw_description_label
            || !fields.saw_rate_or_status_label
            || !fields.saw_amount_label
        {
            continue;
        }
        let Some(description) = fields.description else {
            continue;
        };
        let Some(amount_text) = fields.amount else {
            continue;
        };
        let Some(amount_match) = find_item_amount(amount_text) else {
            continue;
        };
        saw_row = true;
        let positive = item_amount_is_above_zero(amount_match.as_str());
        push_item_table_row(
            &mut accumulator,
            positive,
            Some(description.to_string()),
            context,
            index,
        );
    }
    if saw_row {
        Some(accumulator.result())
    } else {
        None
    }
}

fn item_table_item(text: &str, context: &SummaryContext) -> Option<Option<String>> {
    let lines: Vec<&str> = text.lines().collect();
    for (index, line) in lines.iter().enumerate().take(100) {
        if let Some(columns) = parse_item_table_header(line) {
            return Some(parse_item_table_after_header(
                &lines,
                index + 1,
                &columns,
                context,
            ));
        }
    }
    parse_standalone_colon_item_table(&lines, context)
}

fn has_item_table_header(text: &str) -> bool {
    let mut priced_rows = 0usize;
    for line in text.lines().take(80) {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if [
            "qty",
            "quantity",
            "price",
            "rate",
            "description",
            "descr",
            "particulars",
        ]
        .iter()
        .any(|word| contains_word(&lower, word))
        {
            return true;
        }
        if trimmed.len() < 3 || trimmed.starts_with('-') || trimmed.starts_with('=') {
            continue;
        }
        if [
            "total",
            "subtotal",
            "cash",
            "change",
            "vat",
            "tax",
            "discount",
            "balance",
            "paid",
            "payment",
            "promo",
            "page ",
            "date",
            "tel",
            "order",
            "invoice",
            "receipt",
            "issued",
            "statement",
            "bill to",
            "ship to",
            "time",
        ]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
            || lower.contains("total amount")
            || lower.contains("subtotal")
        {
            continue;
        }
        if let Some(amount_match) = find_item_amount(trimmed) {
            if trimmed[..amount_match.start()]
                .chars()
                .any(|ch| ch.is_alphabetic())
            {
                priced_rows += 1;
                if priced_rows >= 2 {
                    return true;
                }
            }
        }
    }
    false
}

fn looks_like_purchase_title(text: &str) -> bool {
    for line in text.lines().take(24) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("this ")
            || lower.starts_with("please ")
            || lower.starts_with("keep ")
            || lower.ends_with('.')
        {
            continue;
        }
        if RECEIPT_TITLE_RE.is_match(trimmed) {
            return true;
        }
        if (lower.contains("receipt")
            || lower.contains("resibo")
            || lower.contains("invoice")
            || lower.contains("charge slip"))
            && trimmed.split_whitespace().count() <= 8
        {
            return true;
        }
    }
    false
}

fn finish_store_name(value: &str, text: &str, allow_named: bool) -> Option<String> {
    let branched = trim_branch_suffix(value, text, allow_named);
    let trimmed = trim_store_edge_punctuation(branched.trim());
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

struct ExtractedField {
    value: Option<String>,
    conflict: bool,
}

fn collect_labeled_values(
    text: &str,
    regex: &Regex,
    cleaner: fn(&str, usize) -> Option<String>,
    max_chars: usize,
) -> ExtractedField {
    let mut values: Vec<String> = Vec::new();
    for found in regex.captures_iter(text).take(12) {
        let Some(raw) = found.get(1) else { continue };
        let Some(cleaned) = cleaner(raw.as_str(), max_chars) else {
            continue;
        };
        let already = values
            .iter()
            .any(|existing| existing.to_lowercase() == cleaned.to_lowercase());
        if !already {
            values.push(cleaned);
        }
    }
    let conflict = values.len() > 1;
    ExtractedField {
        value: values.into_iter().next(),
        conflict,
    }
}

fn transfer_page_has_ordinary_title(text: &str) -> bool {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(12)
        .any(|line| {
            let words: Vec<String> = line
                .split(|ch: char| !ch.is_alphanumeric())
                .filter(|word| !word.is_empty())
                .map(|word| word.to_ascii_lowercase())
                .collect();
            let joined = words.join(" ");
            matches!(
                joined.as_str(),
                "official receipt"
                    | "sales receipt"
                    | "cash receipt"
                    | "service receipt"
                    | "billing receipt"
                    | "commercial receipt"
                    | "acknowledgement receipt"
                    | "acknowledgment receipt"
                    | "receipt"
                    | "invoice"
                    | "sales invoice"
                    | "commercial invoice"
                    | "service invoice"
                    | "tax invoice"
                    | "billing invoice"
                    | "delivery note"
                    | "delivery receipt"
                    | "delivery slip"
                    | "statement"
                    | "statement of account"
                    | "billing statement"
                    | "bill"
                    | "purchase order"
            ) || (words.len() <= 4 && words.last().is_some_and(|word| word == "bill"))
                || line_is_non_payment_title(line)
        })
}

fn looks_like_correspondence(text: &str) -> bool {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(12)
        .any(|line| {
            if EMAIL_SUBJECT_LABEL_RE.is_match(line) {
                return true;
            }
            let lower = line.to_ascii_lowercase();
            lower.starts_with("dear ") || lower.starts_with("hello ") || lower.starts_with("hi ")
        })
}

fn transfer_page_has_sent_line(text: &str) -> bool {
    text.lines().any(|line| {
        let lower = line.trim().to_ascii_lowercase();
        if lower.starts_with("sent:") {
            return false;
        }
        lower
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .filter(|word| !word.is_empty())
            .any(|word| matches!(word, "sent" | "successful" | "success"))
    })
}

fn transfer_page_has_reference(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("reference")
        || lower.contains("ref no")
        || lower.contains("ref.")
        || lower.contains("ref:")
        || lower.contains("ref #")
        || lower.contains("confirmation")
        || lower.contains("transaction no")
}

fn transfer_page_has_amount(text: &str) -> bool {
    MONEY_AMOUNT_RE.is_match(text)
        || text.lines().any(|line| {
            let lower = line.to_ascii_lowercase();
            (lower.contains("amount") || lower.contains("total"))
                && line.chars().any(|ch| ch.is_ascii_digit())
        })
}

fn looks_like_transfer_page(text: &str) -> bool {
    if transfer_page_has_ordinary_title(text) || looks_like_correspondence(text) {
        return false;
    }
    let has_to = text
        .lines()
        .any(|line| TO_PARTY_LINE_RE.is_match(line.trim()));
    let has_from = text.lines().any(|line| {
        let trimmed = line.trim();
        ISSUER_LABEL_RE.is_match(trimmed) || FROM_SPACE_LINE_RE.is_match(trimmed)
    });
    let has_amount = transfer_page_has_amount(text);
    let has_sent = transfer_page_has_sent_line(text);
    let has_reference = transfer_page_has_reference(text);
    if has_from && has_sent && has_reference && has_amount {
        return true;
    }
    let has_transfer_title = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(8)
        .any(|trimmed| {
            !trimmed.contains(':')
                && !trimmed.contains(',')
                && !trimmed.chars().any(|ch| ch.is_ascii_digit())
                && is_generic_transfer_heading(trimmed)
        });
    has_transfer_title && has_amount && (has_to || has_from)
}

fn line_names_company(line: &str) -> bool {
    line.split_whitespace()
        .map(|word| {
            word.trim_matches(|ch: char| !ch.is_alphanumeric())
                .to_ascii_lowercase()
        })
        .filter(|word| !word.is_empty())
        .any(|word| company_ending_case(&word).is_some() || STORE_HEADING_RE.is_match(&word))
}

fn has_letterhead_identity(text: &str) -> bool {
    let non_empty: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(12)
        .collect();
    let heading_index = non_empty
        .iter()
        .enumerate()
        .take(3)
        .position(|(index, line)| {
            if index > 0 && is_document_title_line(non_empty[index - 1]) {
                return false;
            }
            if line.chars().count() > MAX_LINE_CHARS
                || line.contains(':')
                || line.contains(',')
                || line.chars().any(|ch| ch.is_ascii_digit())
                || is_document_title_line(line)
                || line_is_non_store_line(line)
                || looks_like_sentence(line)
                || GENERIC_FIELD_LINE_RE.is_match(line)
                || line_is_mostly_date(line)
                || looks_like_address_line(line)
            {
                return false;
            }
            let alpha_count = line.chars().filter(|ch| ch.is_alphabetic()).count();
            let words = line.split_whitespace().count();
            alpha_count >= 3
                && words <= 8
                && (is_all_uppercase_heading(line) || STORE_HEADING_RE.is_match(line))
        });
    let Some(heading_index) = heading_index else {
        return false;
    };
    if non_empty
        .iter()
        .skip(heading_index)
        .take(3)
        .any(|line| line_names_company(line))
    {
        return true;
    }
    non_empty
        .iter()
        .skip(heading_index + 1)
        .take(5)
        .any(|line| {
            LETTERHEAD_TIN_RE.is_match(line)
                || looks_like_address_line(line)
                || LETTERHEAD_ADDRESS_RE.is_match(line)
        })
}

fn heading_label_boundary(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.is_empty()
        || GENERIC_FIELD_LINE_RE.is_match(trimmed)
        || FIELD_START_RE.is_match(trimmed)
        || is_document_title_line(trimmed)
        || PAGE_HEADER_RE.is_match(trimmed)
        || line_is_mostly_date(trimmed)
        || line_is_summary_only(trimmed)
        || ISSUER_LABEL_RE.is_match(trimmed)
        || RECIPIENT_LABEL_RE.is_match(trimmed)
        || TO_SPACE_LINE_RE.is_match(trimmed)
}

fn looks_like_recipient_detail(line: &str) -> bool {
    let trimmed = line.trim();
    let lower = trimmed.to_ascii_lowercase();
    looks_like_address_line(trimmed)
        || LETTERHEAD_ADDRESS_RE.is_match(trimmed)
        || trimmed.chars().any(|ch| ch.is_ascii_digit())
        || trimmed.contains(',')
        || lower.contains("tel")
        || lower.contains("phone")
        || trimmed.contains('@')
}

fn to_shop_heading(lines: &[&str], index: usize, transfer: bool) -> bool {
    if transfer {
        return false;
    }
    let trimmed = lines.get(index).map(|line| line.trim()).unwrap_or("");
    if !TO_SPACE_LINE_RE.is_match(trimmed) || !line_names_company(trimmed) {
        return false;
    }
    let Some(next) = lines
        .get(index + 1..)
        .unwrap_or(&[])
        .iter()
        .map(|line| line.trim())
        .find(|line| !line.is_empty())
    else {
        return false;
    };
    looks_like_address_line(next)
        || LETTERHEAD_ADDRESS_RE.is_match(next)
        || (next.chars().any(|ch| ch.is_ascii_digit()) && next.contains(','))
}

fn label_skips_for_heading(lines: &[&str], transfer: bool) -> Vec<bool> {
    let mut skip = vec![false; lines.len()];
    let mut index = 0;
    while index < lines.len() {
        let trimmed = lines[index].trim();
        if trimmed.is_empty() {
            index += 1;
            continue;
        }
        if transfer {
            if let Some(caps) = TO_PARTY_LINE_RE.captures(trimmed) {
                let inline = caps
                    .get(1)
                    .or_else(|| caps.get(2))
                    .map(|found| found.as_str().trim())
                    .unwrap_or("");
                let candidate_index = if inline.is_empty() {
                    let mut next = index + 1;
                    while next < lines.len() && lines[next].trim().is_empty() {
                        next += 1;
                    }
                    (next < lines.len()).then_some(next)
                } else {
                    Some(index)
                };
                let raw = candidate_index.map(|at| {
                    if at == index {
                        inline
                    } else {
                        lines[at].trim()
                    }
                });
                if let Some(raw) = raw {
                    if cleaned_transfer_party_name(raw).is_some() {
                        skip[index] = true;
                        if let Some(at) = candidate_index {
                            if at != index {
                                skip[at] = true;
                            }
                            let mut detail = at + 1;
                            while detail < lines.len() {
                                let line = lines[detail].trim();
                                if line.is_empty()
                                    || heading_label_boundary(line)
                                    || FROM_SPACE_LINE_RE.is_match(line)
                                    || TO_SPACE_LINE_RE.is_match(line)
                                    || RECIPIENT_LABEL_RE.is_match(line)
                                    || ISSUER_LABEL_RE.is_match(line)
                                    || TO_PARTY_LINE_RE.is_match(line)
                                {
                                    break;
                                }
                                skip[detail] = true;
                                detail += 1;
                            }
                        }
                        index += 1;
                        continue;
                    }
                }
            }
        }
        let recipient = RECIPIENT_LABEL_RE.captures(trimmed);
        let to_space = TO_SPACE_LINE_RE.is_match(trimmed);
        let from_space = FROM_SPACE_LINE_RE.is_match(trimmed);
        let issuer = ISSUER_LABEL_RE.captures(trimmed);
        if recipient.is_none() && !to_space && !from_space && issuer.is_none() {
            index += 1;
            continue;
        }
        if recipient.is_none() && to_space && to_shop_heading(lines, index, transfer) {
            index += 1;
            continue;
        }
        skip[index] = true;
        let standalone = recipient
            .as_ref()
            .map(|caps| {
                caps.get(2)
                    .is_none_or(|value| value.as_str().trim().is_empty())
            })
            .or_else(|| {
                issuer.as_ref().map(|caps| {
                    caps.get(2)
                        .is_none_or(|value| value.as_str().trim().is_empty())
                })
            })
            .unwrap_or(false);
        if standalone && !to_space {
            let mut next = index + 1;
            while next < lines.len() && lines[next].trim().is_empty() {
                next += 1;
            }
            if next < lines.len() {
                let candidate = lines[next].trim();
                if !heading_label_boundary(candidate) {
                    skip[next] = true;
                    let mut detail = next + 1;
                    while detail < lines.len() {
                        let line = lines[detail].trim();
                        if line.is_empty()
                            || heading_label_boundary(line)
                            || !looks_like_recipient_detail(line)
                        {
                            break;
                        }
                        skip[detail] = true;
                        detail += 1;
                    }
                }
            }
        }
        index += 1;
    }
    skip
}

fn next_issuer_value_line(lines: &[&str], start: usize) -> Option<String> {
    let trimmed = lines.get(start)?.trim();
    if trimmed.is_empty() || heading_label_boundary(trimmed) || looks_like_address_line(trimmed) {
        return None;
    }
    Some(trimmed.to_string())
}

fn issuer_value_looks_like_person_or_till(value: &str) -> bool {
    let words: Vec<String> = value
        .split_whitespace()
        .map(|word| {
            word.trim_matches(|ch: char| !ch.is_alphanumeric())
                .to_ascii_lowercase()
        })
        .filter(|word| !word.is_empty())
        .collect();
    if words.is_empty() || line_names_company(value) {
        return false;
    }
    let till = words.iter().any(|word| {
        matches!(word.as_str(), "cashier" | "counter" | "teller")
            || word.chars().any(|ch| ch.is_ascii_digit())
    });
    words.len() <= 4 || till
}

fn collect_issuer_label(text: &str, doc_kind: DocKind) -> ExtractedField {
    if doc_kind == DocKind::Unknown {
        return ExtractedField {
            value: None,
            conflict: false,
        };
    }
    let heading_wins_over_person_or_till = has_letterhead_identity(text);
    let transfer = looks_like_transfer_page(text);
    let lines: Vec<&str> = text.lines().collect();
    let mut values: Vec<String> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        let Some(caps) = ISSUER_LABEL_RE.captures(trimmed) else {
            continue;
        };
        let label = caps
            .get(1)
            .map(|found| found.as_str().to_ascii_lowercase())
            .unwrap_or_default();
        let allowed = match label.as_str() {
            "received by" => doc_kind == DocKind::Receipt,
            "from" => !transfer,
            _ => true,
        };
        if !allowed {
            continue;
        }
        let inline = caps.get(2).map(|found| found.as_str().trim()).unwrap_or("");
        let raw = if inline.is_empty() {
            match next_issuer_value_line(&lines, index + 1) {
                Some(value) => value,
                None => continue,
            }
        } else {
            inline.to_string()
        };
        if heading_label_boundary(&raw) || looks_like_address_line(&raw) {
            continue;
        }
        let Some(cleaned) = clean_store_value(&raw, MAX_STORE_CHARS) else {
            continue;
        };
        if heading_wins_over_person_or_till && issuer_value_looks_like_person_or_till(&cleaned) {
            continue;
        }
        let already = values
            .iter()
            .any(|existing| existing.to_lowercase() == cleaned.to_lowercase());
        if !already {
            values.push(cleaned);
        }
    }
    let conflict = values.len() > 1;
    ExtractedField {
        value: values.into_iter().next(),
        conflict,
    }
}

fn is_generic_transfer_heading(value: &str) -> bool {
    let words: Vec<String> = value
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| word.to_ascii_lowercase())
        .collect();
    if words.is_empty() {
        return false;
    }
    const TRANSFER_WORDS: &[&str] = &[
        "bank",
        "fund",
        "money",
        "wire",
        "online",
        "transfer",
        "transferred",
        "receipt",
        "confirmation",
        "confirm",
        "successful",
        "success",
        "completed",
        "complete",
        "sent",
        "send",
        "express",
        "instapay",
        "pesonet",
        "payment",
        "payments",
        "transaction",
        "details",
        "slip",
        "advice",
        "reference",
        "you",
        "via",
        "to",
        "from",
    ];
    let has_core = words.iter().any(|word| {
        matches!(
            word.as_str(),
            "transfer" | "transferred" | "sent" | "send" | "express" | "instapay" | "pesonet"
        )
    });
    has_core
        && words
            .iter()
            .all(|word| TRANSFER_WORDS.contains(&word.as_str()))
}

fn strip_leading_to_label(value: &str) -> Option<String> {
    let trimmed = value.trim();
    let lower = trimmed.to_ascii_lowercase();
    for prefix in ["to:", "to ", "to-"] {
        if lower.starts_with(prefix) {
            let rest = trimmed[prefix.len()..].trim_start_matches([' ', ':', '-', '\t']);
            if rest.is_empty() {
                return None;
            }
            return Some(rest.to_string());
        }
    }
    Some(trimmed.to_string())
}

fn next_non_empty_line<'a>(lines: &'a [&str], start: usize) -> Option<&'a str> {
    let mut index = start;
    while index < lines.len() {
        let trimmed = lines[index].trim();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
        index += 1;
    }
    None
}

fn looks_like_account_number_only(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.chars().any(|ch| ch.is_ascii_digit()) {
        return false;
    }
    let alpha_words: Vec<String> = trimmed
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty() && word.chars().any(|ch| ch.is_ascii_alphabetic()))
        .map(|word| word.to_ascii_lowercase())
        .collect();
    alpha_words.is_empty()
        || alpha_words.iter().all(|word| {
            matches!(
                word.as_str(),
                "account" | "acct" | "a" | "c" | "no" | "number" | "num"
            )
        })
}

fn cleaned_transfer_party_name(raw: &str) -> Option<String> {
    if raw.is_empty()
        || heading_label_boundary(raw)
        || looks_like_address_line(raw)
        || line_is_mostly_date(raw)
        || ISSUER_LABEL_RE.is_match(raw)
        || FROM_SPACE_LINE_RE.is_match(raw)
        || looks_like_account_number_only(raw)
    {
        return None;
    }
    let cleaned = clean_store_value(raw, MAX_STORE_CHARS)?;
    let cleaned = strip_leading_to_label(&cleaned)?;
    if cleaned.is_empty()
        || cleaned.eq_ignore_ascii_case("to")
        || cleaned.eq_ignore_ascii_case("from")
    {
        return None;
    }
    Some(cleaned)
}

fn transfer_to_name(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(caps) = TO_PARTY_LINE_RE.captures(trimmed) else {
            continue;
        };
        let inline = caps
            .get(1)
            .or_else(|| caps.get(2))
            .map(|found| found.as_str().trim())
            .unwrap_or("");
        let raw = if inline.is_empty() {
            let Some(candidate) = next_non_empty_line(&lines, index + 1) else {
                continue;
            };
            candidate.to_string()
        } else {
            inline.to_string()
        };
        if let Some(cleaned) = cleaned_transfer_party_name(&raw) {
            return Some(cleaned);
        }
    }
    None
}

fn is_transfer_page_chrome(line: &str) -> bool {
    let lower = line.trim().to_ascii_lowercase();
    lower.starts_with("back to ")
        || lower.starts_with("created ")
        || lower.starts_with("reference")
        || lower.starts_with("ref ")
        || lower.starts_with("invoice")
        || lower.starts_with("amount")
        || lower.starts_with("total")
        || lower.starts_with("send money")
        || matches!(
            lower.as_str(),
            "back"
                | "favorite"
                | "favourite"
                | "print"
                | "ok"
                | "share"
                | "download"
                | "save"
                | "done"
                | "close"
                | "sent"
                | "sent!"
                | "notifications"
        )
}

fn transfer_heading_wins(text: &str, heading: &str) -> bool {
    if is_generic_transfer_heading(heading) {
        return false;
    }
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if TO_PARTY_LINE_RE.is_match(trimmed) {
            return false;
        }
        if is_transfer_page_chrome(trimmed) {
            continue;
        }
        if let Some(cleaned) = clean_store_value(trimmed, MAX_STORE_CHARS) {
            if cleaned == heading {
                return true;
            }
        }
    }
    false
}

fn extract_store(text: &str, doc_kind: DocKind) -> ExtractedField {
    if doc_kind != DocKind::Unknown {
        let issuer = collect_issuer_label(text, doc_kind);
        if let Some(value) = issuer.value {
            return ExtractedField {
                value: finish_store_name(&value, text, true),
                conflict: issuer.conflict,
            };
        }
        let labeled =
            collect_labeled_values(text, &STORE_LABEL_RE, clean_store_value, MAX_STORE_CHARS);
        if let Some(value) = labeled.value {
            return ExtractedField {
                value: finish_store_name(&value, text, true),
                conflict: labeled.conflict,
            };
        }
    }
    if doc_kind == DocKind::Id {
        if let Some(found) = AGENCY_RE.find(text) {
            if let Some(cleaned) = clean_store_value(found.as_str(), MAX_STORE_CHARS) {
                return ExtractedField {
                    value: finish_store_name(&cleaned, text, true),
                    conflict: false,
                };
            }
        }
        return ExtractedField {
            value: id_heading_store(text).and_then(|value| finish_store_name(&value, text, true)),
            conflict: false,
        };
    }
    let transfer = looks_like_transfer_page(text);
    let heading = heading_store(text, doc_kind);
    if transfer {
        if let Some(value) = transfer_to_name(text) {
            let heading_wins = heading
                .as_deref()
                .is_some_and(|heading| transfer_heading_wins(text, heading));
            if !heading_wins {
                if let Some(value) = finish_store_name(&value, text, true) {
                    return ExtractedField {
                        value: Some(value),
                        conflict: false,
                    };
                }
            }
        }
    }
    if let Some(value) = heading.as_deref() {
        if !(transfer && is_generic_transfer_heading(value)) {
            return ExtractedField {
                value: finish_store_name(value, text, true),
                conflict: false,
            };
        }
    }
    if let Some(value) = heading {
        return ExtractedField {
            value: finish_store_name(&value, text, true),
            conflict: false,
        };
    }
    if doc_kind != DocKind::Unknown {
        let party = collect_labeled_values(
            text,
            &PARTY_STORE_LABEL_RE,
            clean_store_value,
            MAX_STORE_CHARS,
        );
        if let Some(value) = party.value {
            return ExtractedField {
                value: finish_store_name(&value, text, true),
                conflict: party.conflict,
            };
        }
    }
    ExtractedField {
        value: None,
        conflict: false,
    }
}

fn line_is_mostly_date(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    let significant = trimmed.chars().filter(|ch| ch.is_alphanumeric()).count();
    if significant == 0 {
        return false;
    }
    let regexes: [&LazyLock<Regex>; 11] = [
        &ISO_DATE_RE,
        &JAPANESE_DATE_RE,
        &JAPANESE_ERA_DATE_RE,
        &KOREAN_DATE_RE,
        &NUMERIC_DATE_RE,
        &DAY_MONTH_YEAR_RE,
        &MONTH_DAY_YEAR_RE,
        &RANGE_MONTH_SAME_RE,
        &RANGE_DAY_SAME_RE,
        &RANGE_MONTH_MONTH_RE,
        &RANGE_DAY_MONTH_MONTH_RE,
    ];
    regexes.iter().any(|regex| {
        regex.find_iter(trimmed).any(|found| {
            let matched = found
                .as_str()
                .chars()
                .filter(|ch| ch.is_alphanumeric())
                .count();
            matched * 2 >= significant
        })
    })
}

fn id_heading_store(text: &str) -> Option<String> {
    let mut past_title = false;
    let lines: Vec<&str> = text.lines().take(32).collect();
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if is_split_heading_line(trimmed) {
            if let Some(joined) = join_split_heading(trimmed, &lines, index) {
                return Some(joined);
            }
            continue;
        }
        let probe = strip_sample_markers(trimmed);
        if probe.is_empty() || is_placeholder_line(trimmed) {
            continue;
        }
        if ID_TITLE_RE.is_match(&probe) {
            past_title = true;
            continue;
        }
        if PAGE_HEADER_RE.is_match(trimmed)
            || line_is_non_store_line(trimmed)
            || looks_like_sentence(trimmed)
            || line_is_mostly_date(trimmed)
            || looks_like_address_line(trimmed)
            || line_is_summary_only(trimmed)
            || GENERIC_FIELD_LINE_RE.is_match(trimmed)
            || FIELD_START_RE.is_match(trimmed)
        {
            continue;
        }
        if is_document_title_line(trimmed) || is_document_title_line(&probe) {
            continue;
        }
        let was_all_caps = is_all_uppercase_heading(&probe);
        let Some(cleaned) = clean_store_value(&probe, MAX_STORE_CHARS) else {
            continue;
        };
        if cleaned.contains(',') || ID_TITLE_RE.is_match(&cleaned) {
            continue;
        }
        let post_title_business = past_title
            && (STORE_HEADING_RE.is_match(&cleaned)
                || cleaned.split_whitespace().any(|word| {
                    matches!(
                        word.trim_matches(|ch: char| !ch.is_alphanumeric())
                            .to_ascii_lowercase()
                            .as_str(),
                        "books"
                            | "bookstore"
                            | "stationery"
                            | "boutique"
                            | "fashion"
                            | "furniture"
                            | "electronics"
                            | "salon"
                            | "studio"
                    )
                }));
        if STORE_HEADING_RE.is_match(&cleaned)
            || AGENCY_RE.is_match(trimmed)
            || (!past_title && was_all_caps)
            || post_title_business
        {
            return Some(cleaned);
        }
    }
    None
}

static HEADING_META_SPLIT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[ \t]{2,}(?:date|tel\.?|phone|telephone|time|no\.?|number)\b")
        .expect("heading metadata split regex should compile")
});

fn heading_store_line(line: &str) -> &str {
    let trimmed = line.trim();
    if let Some(found) = HEADING_META_SPLIT_RE.find(trimmed) {
        trimmed[..found.start()].trim_end()
    } else {
        trimmed
    }
}

fn stray_heading_tail_token(first_token: &str, tail_token: &str) -> bool {
    let first = first_token.trim_matches(|ch: char| !ch.is_alphanumeric());
    let tail = tail_token.trim_matches(|ch: char| !ch.is_alphanumeric());
    if first.len() < 4 || !first.chars().all(|ch| ch.is_ascii_alphabetic()) {
        return false;
    }
    if tail.is_empty() || tail.len() > 3 || !tail.chars().all(|ch| ch.is_ascii_alphabetic()) {
        return false;
    }
    let lower = tail.to_ascii_lowercase();
    if company_ending_case(&lower).is_some()
        || matches!(lower.as_str(), "sm" | "ph")
        || KNOWN_ACRONYMS
            .iter()
            .any(|acronym| acronym.eq_ignore_ascii_case(&lower))
    {
        return false;
    }
    true
}

fn trim_repeated_heading_tail(line: &str, lines: &[&str], index: usize) -> Option<String> {
    let trimmed = line.trim();
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    if tokens.len() < 2 {
        return None;
    }
    let first_token = tokens[0].trim_matches(|ch: char| !ch.is_alphanumeric());
    let tail_token = tokens[tokens.len() - 1];
    if !stray_heading_tail_token(first_token, tail_token) {
        return None;
    }
    let next = next_non_empty_line(lines, index + 1)?;
    let next_first = next
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches(|ch: char| !ch.is_alphanumeric());
    if next_first.len() < 4
        || !next_first.chars().all(|ch| ch.is_ascii_alphabetic())
        || !next_first.eq_ignore_ascii_case(first_token)
    {
        return None;
    }
    Some(tokens[..tokens.len() - 1].join(" "))
}

fn heading_store(text: &str, doc_kind: DocKind) -> Option<String> {
    let mut title_case_fallback: Option<String> = None;
    let mut non_empty = 0usize;
    let non_payment_doc = document_has_non_payment_title(text);
    let lines: Vec<&str> = text.lines().collect();
    let transfer = looks_like_transfer_page(text);
    let label_skips = label_skips_for_heading(&lines, transfer);
    for (index, line) in lines.iter().enumerate() {
        let original_trimmed = heading_store_line(line);
        if original_trimmed.is_empty() || is_placeholder_line(original_trimmed) {
            continue;
        }
        if is_split_heading_line(original_trimmed) {
            if let Some(joined) = join_split_heading(original_trimmed, &lines, index) {
                return Some(joined);
            }
            continue;
        }
        let trimmed_tail = trim_repeated_heading_tail(original_trimmed, &lines, index);
        let stray_trimmed = trimmed_tail.is_some();
        let trimmed = trimmed_tail.as_deref().unwrap_or(original_trimmed);
        non_empty += 1;
        if non_empty > 32 {
            break;
        }
        if label_skips.get(index).copied().unwrap_or(false) {
            continue;
        }
        if trimmed.chars().count() > MAX_LINE_CHARS {
            continue;
        }
        let first_word = trimmed
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_matches(|ch: char| !ch.is_alphanumeric())
            .to_ascii_lowercase();
        let lower_line = trimmed.to_ascii_lowercase();
        let to_shop = to_shop_heading(&lines, index, transfer);
        if matches!(first_word.as_str(), "hello" | "hi" | "dear")
            || (!to_shop
                && (lower_line == "to"
                    || lower_line.starts_with("to:")
                    || lower_line.starts_with("to ")))
            || PAGE_HEADER_RE.is_match(trimmed)
            || line_is_non_store_line(trimmed)
            || line_is_country_or_place_only(trimmed)
        {
            continue;
        }
        if let Some(prefix) = store_prefix_from_title_line(trimmed) {
            if let Some(cleaned) = clean_store_value(&prefix, MAX_STORE_CHARS) {
                return Some(cleaned);
            }
        }
        let first_heading_like = non_empty == 1
            && trimmed.split_whitespace().count() <= 4
            && !trimmed.ends_with('.')
            && !trimmed.chars().any(|ch| ch.is_ascii_digit())
            && !trimmed.chars().any(|ch| ch.is_uppercase())
            && STORE_HEADING_RE.is_match(trimmed);
        let first_line_wallet = non_empty == 1
            && matches!(
                trimmed.to_ascii_lowercase().as_str(),
                "gcash" | "maya" | "paymaya" | "paypal" | "grabpay"
            );
        if (!first_heading_like && looks_like_sentence(trimmed))
            || line_is_mostly_date(trimmed)
            || looks_like_address_line(trimmed)
            || (line_is_summary_only(trimmed) && !first_line_wallet)
        {
            continue;
        }
        let field_start = FIELD_START_RE.is_match(trimmed);
        let first_line_name_without_amount = non_empty == 1
            && field_start
            && !trimmed.contains(':')
            && !trimmed.chars().any(|ch| ch.is_ascii_digit())
            && find_item_amount(trimmed).is_none();
        if GENERIC_FIELD_LINE_RE.is_match(trimmed)
            || (field_start && !first_line_name_without_amount)
        {
            continue;
        }
        let title_probe = trimmed.trim_matches(|ch: char| !ch.is_alphanumeric());
        if is_document_title_line(trimmed) || is_document_title_line(title_probe) {
            continue;
        }
        let was_all_caps = is_all_uppercase_heading(trimmed);
        let Some(cleaned) = clean_store_value(trimmed, MAX_STORE_CHARS) else {
            continue;
        };
        if is_document_title_line(&cleaned) || is_currency_token_loose(&cleaned) {
            continue;
        }
        let words = cleaned.split_whitespace().count();
        if words > 8 {
            continue;
        }
        let alpha_count = cleaned.chars().filter(|ch| ch.is_alphabetic()).count();
        if alpha_count < 3 {
            continue;
        }
        let has_keyword = STORE_HEADING_RE.is_match(&cleaned);
        let first_upper = cleaned
            .chars()
            .next()
            .map(|ch| ch.is_uppercase() || ch.is_numeric())
            .unwrap_or(false);
        if doc_kind == DocKind::Unknown {
            if has_keyword || stray_trimmed {
                return Some(cleaned);
            }
            if non_payment_doc
                && title_case_fallback.is_none()
                && first_upper
                && (2..=6).contains(&words)
                && !cleaned.contains(',')
                && !cleaned.contains('.')
                && !cleaned.chars().any(|ch| ch.is_ascii_digit())
                && !trimmed.chars().any(|ch| ch.is_ascii_digit())
            {
                title_case_fallback = Some(cleaned);
            }
            continue;
        }
        let uppercase_count = cleaned.chars().filter(|ch| ch.is_uppercase()).count();
        let mostly_upper = was_all_caps || uppercase_count * 100 / alpha_count >= 60;
        if has_keyword || mostly_upper {
            return Some(cleaned);
        }
        if title_case_fallback.is_none()
            && first_upper
            && words <= 6
            && !cleaned.contains(',')
            && !cleaned.contains('.')
            && !cleaned.chars().any(|ch| ch.is_ascii_digit())
            && !trimmed.chars().any(|ch| ch.is_ascii_digit())
        {
            title_case_fallback = Some(cleaned);
        }
    }
    title_case_fallback
}

fn first_warranty_model_line(text: &str) -> Option<String> {
    let mut after_heading = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.contains("warranty") || lower.contains("guarantee") {
            if trimmed.split_whitespace().count() <= 5 {
                after_heading = true;
            }
            continue;
        }
        if !after_heading || trimmed.contains(':') || trimmed.contains('$') || trimmed.contains('₱')
        {
            continue;
        }
        if [
            "purchased",
            "date",
            "price",
            "total",
            "receipt",
            "invoice",
            "year",
            "month",
            "day",
            "form",
            "revision",
            "rev",
            "version",
            "edition",
        ]
        .iter()
        .any(|word| contains_word(&lower, word))
        {
            continue;
        }
        let has_alpha = trimmed.chars().any(|ch| ch.is_ascii_alphabetic());
        let has_digit = trimmed.chars().any(|ch| ch.is_ascii_digit());
        if !has_alpha || !has_digit || trimmed.split_whitespace().count() > 6 {
            continue;
        }
        let cleaned = clean_item_value(trimmed, MAX_ITEM_CHARS)?;
        let kept: Vec<&str> = cleaned
            .split_whitespace()
            .filter(|token| {
                let lower = token
                    .trim_matches(|ch: char| !ch.is_alphanumeric())
                    .to_ascii_lowercase();
                let is_capacity = ["gb", "tb", "mb"].iter().any(|unit| {
                    lower.ends_with(unit)
                        && lower[..lower.len() - unit.len()]
                            .chars()
                            .all(|ch| ch.is_ascii_digit())
                        && lower.len() > unit.len()
                });
                !is_capacity
            })
            .collect();
        if !kept.is_empty() {
            return Some(kept.join(" "));
        }
    }
    None
}

fn detect_id_item(text: &str) -> &'static str {
    let lower = text.to_ascii_lowercase();
    let visa_title = text
        .lines()
        .take(4)
        .any(|line| contains_word(&line.to_ascii_lowercase(), "visa"));
    if lower.contains("nbi clearance") {
        "NBI clearance"
    } else if lower.contains("residence permit") {
        "residence permit"
    } else if lower.contains("work permit") {
        "work permit"
    } else if visa_title {
        "visa"
    } else if lower.contains("resident pass") {
        "resident pass"
    } else if lower.contains("passport") || lower.contains("pasaporte") {
        "passport"
    } else if (lower.contains("driver") || lower.contains("driving")) && lower.contains("licen") {
        "driver's license"
    } else if lower.contains("professional license") || lower.contains("professional licence") {
        "professional license"
    } else if lower.contains("health insurance") {
        "health insurance"
    } else if lower.contains("social insurance") {
        "social insurance"
    } else if lower.contains("umid") || lower.contains("unified multi-purpose") {
        "UMID"
    } else if lower.contains("philhealth") {
        "PhilHealth ID"
    } else if lower.contains("pag-ibig") || lower.contains("pagibig") {
        "Pag-IBIG ID"
    } else if lower.contains("social security") || lower.contains("sss") {
        "SSS ID"
    } else if lower.contains("professional regulation") || lower.contains("prc") {
        "PRC ID"
    } else if lower.contains("voter registration") {
        "voter registration card"
    } else if lower.contains("voter") {
        "voter's ID"
    } else if lower.contains("postal") {
        "postal ID"
    } else if lower.contains("senior citizen") {
        "senior citizen ID"
    } else if lower.contains("national id")
        || lower.contains("philsys")
        || lower.contains("phil-id")
    {
        "national ID"
    } else if lower.contains("tax identification") {
        "tax identification card"
    } else if lower.contains("taxpayer") || contains_word(&lower, "tin") {
        "TIN ID"
    } else {
        "ID"
    }
}

fn extract_item(text: &str, doc_kind: DocKind, summary_context: &SummaryContext) -> ExtractedField {
    if let Some(value) = item_table_item(text, summary_context) {
        return ExtractedField {
            value,
            conflict: false,
        };
    }
    let mut labeled = collect_labeled_values(
        text,
        &ITEM_LABEL_RE,
        clean_labeled_item_value,
        MAX_ITEM_CHARS,
    );
    if labeled.value.is_none() {
        let subject = collect_labeled_values(
            text,
            &EMAIL_SUBJECT_LABEL_RE,
            clean_labeled_item_value,
            MAX_ITEM_CHARS,
        );
        if let Some(ref value) = subject.value {
            let lower_value = value.to_ascii_lowercase();
            if !contains_word(&lower_value, "receipt") && !contains_word(&lower_value, "order") {
                labeled = subject;
            }
        }
    }
    if doc_kind == DocKind::Unknown
        && text.lines().any(|line| {
            let lower = line.trim_start().to_ascii_lowercase();
            lower.starts_with("re:") || lower.starts_with("re ") || lower.starts_with("regarding")
        })
    {
        labeled.value = None;
    }
    if labeled.value.is_none() {
        labeled = collect_labeled_values(
            text,
            &PRODUCT_LABEL_RE,
            clean_labeled_item_value,
            MAX_ITEM_CHARS,
        );
    }
    if labeled.value.is_none() {
        labeled = collect_labeled_values(
            text,
            &PLAIN_PRODUCT_LABEL_RE,
            clean_item_value,
            MAX_ITEM_CHARS,
        );
    }
    if doc_kind == DocKind::Receipt && labeled.conflict {
        return ExtractedField {
            value: None,
            conflict: false,
        };
    }
    if labeled.value.is_some() {
        return labeled;
    }
    let lower = text.to_ascii_lowercase();
    let purchase_title = looks_like_purchase_title(text);
    if doc_kind == DocKind::Receipt && purchase_title {
        let item = first_receipt_priced_item_line(text, summary_context)
            .or_else(|| receipt_price_block_item_line(text));
        let item = item.or_else(|| {
            if looks_like_ticket_document(text) {
                None
            } else {
                first_receipt_unpriced_quantity_item_line(text, summary_context)
                    .or_else(|| first_receipt_bare_priced_item_line(text, summary_context))
            }
        });
        if let Some(item) = item {
            if receipt_lists_several_things(text, summary_context, &item) {
                return ExtractedField {
                    value: None,
                    conflict: false,
                };
            }
            return ExtractedField {
                value: Some(item),
                conflict: false,
            };
        }
    }
    if doc_kind == DocKind::Receipt
        && !purchase_title
        && looks_like_till_receipt(text, summary_context)
    {
        if let Some(item) = first_receipt_quantity_item_line(text, summary_context) {
            if receipt_lists_several_things(text, summary_context, &item) {
                return ExtractedField {
                    value: None,
                    conflict: false,
                };
            }
            return ExtractedField {
                value: Some(item),
                conflict: false,
            };
        }
        if !looks_like_ticket_document(text) {
            if let Some(item) = first_receipt_priced_item_line(text, summary_context)
                .or_else(|| first_receipt_bare_priced_item_line(text, summary_context))
            {
                if receipt_lists_several_things(text, summary_context, &item) {
                    return ExtractedField {
                        value: None,
                        conflict: false,
                    };
                }
                return ExtractedField {
                    value: Some(item),
                    conflict: false,
                };
            }
        }
    }
    if doc_kind == DocKind::Medical {
        if (lower.contains("pharmacy") || lower.contains("drugstore") || lower.contains("botika"))
            && looks_like_purchase_title(text)
            && has_item_table_header(text)
        {
            if let Some(item) = first_priced_item_line(text, summary_context) {
                return ExtractedField {
                    value: Some(item),
                    conflict: false,
                };
            }
        }
        if let Some(item) = first_line_after_heading(text, &["medication", "medications"]) {
            return ExtractedField {
                value: Some(item),
                conflict: false,
            };
        }
    }
    let value = match doc_kind {
        DocKind::Receipt => None,
        DocKind::Warranty => {
            let model =
                collect_labeled_values(text, &MODEL_LABEL_RE, clean_item_value, MAX_ITEM_CHARS);
            if model.value.is_some() {
                model.value
            } else {
                first_priced_item_line(text, summary_context)
                    .or_else(|| first_bare_priced_item_line(text, summary_context))
                    .or_else(|| first_warranty_model_line(text))
            }
        }
        DocKind::Bill => {
            let mapped = if BILL_ELECTRIC_HINT_RE.is_match(text) {
                Some("electricity".to_string())
            } else if BILL_WATER_HINT_RE.is_match(text) {
                Some("water".to_string())
            } else if contains_word(&lower, "broadband") {
                Some("broadband".to_string())
            } else if BILL_INTERNET_HINT_RE.is_match(text) {
                Some("internet".to_string())
            } else if lower.contains("postpaid mobile") {
                Some("postpaid mobile".to_string())
            } else if bill_phone_hint(text) {
                Some("phone".to_string())
            } else if contains_word(&lower, "gas") {
                Some("gas".to_string())
            } else if lower.contains("home loan") || lower.contains("loan account") {
                Some("home loan".to_string())
            } else if contains_word(&lower, "tuition") {
                Some("tuition".to_string())
            } else if lower.contains("condominium dues") {
                Some("condominium dues".to_string())
            } else if lower.contains("waste collection") {
                Some("waste collection".to_string())
            } else if lower.contains("insurance premium")
                || lower.contains("premium due")
                || lower.contains("total premium")
                || (lower.contains("premium notice") && lower.contains("insurance policy"))
            {
                Some("insurance premium".to_string())
            } else {
                None
            };
            mapped
                .or_else(|| first_quantity_item_line(text, summary_context))
                .or_else(|| item_from_price_block(text))
        }
        DocKind::Id => Some(detect_id_item(text).to_string()),
        DocKind::Medical => {
            if lower.contains("prescription")
                || lower.contains("reseta")
                || contains_word(&lower, "rx")
            {
                Some("prescription".to_string())
            } else if lower.contains("laboratory result")
                || lower.contains("lab result")
                || lower.contains("laboratory report")
                || lower.contains("lab report")
                || lower.contains("blood test")
                || lower.contains("urinalysis")
                || lower.contains("complete blood count")
                || lower.contains("hematology")
                || lower.contains("chemistry")
                || lower.contains("x-ray result")
                || lower.contains("xray result")
            {
                Some("lab result".to_string())
            } else if lower.contains("medical certificate") {
                Some("medical certificate".to_string())
            } else if lower.contains("dental treatment plan") || lower.contains("dental plan") {
                Some("dental treatment plan".to_string())
            } else if lower.contains("physical therapy plan") || lower.contains("therapy plan") {
                Some("physical therapy plan".to_string())
            } else if lower.contains("ultrasound report") || lower.contains("ultrasound") {
                Some("ultrasound report".to_string())
            } else if lower.contains("ecg report") || lower.contains("electrocardiogram") {
                Some("ecg report".to_string())
            } else if lower.contains("vaccination record") || lower.contains("vaccination card") {
                Some("vaccination record".to_string())
            } else if lower.contains("pediatric consultation") {
                Some("pediatric consultation".to_string())
            } else if lower.contains("discharge summary") {
                Some("discharge summary".to_string())
            } else {
                None
            }
        }
        DocKind::Letter => {
            if lower.contains("certificate of live birth")
                || lower.contains("certificate of birth")
                || lower.contains("live birth")
                || lower.contains("birth certificate")
                || (lower.contains("certified copy of an entry") && lower.contains("birth"))
            {
                Some("birth certificate".to_string())
            } else if lower.contains("marriage certificate")
                || lower.contains("certificate of marriage")
            {
                Some("marriage certificate".to_string())
            } else if lower.contains("admission letter")
                || lower.contains("acceptance letter")
                || lower.contains("enrollment letter")
                || lower.contains("offer of enrollment")
            {
                Some("school letter".to_string())
            } else if lower.contains("deed of sale") {
                Some("deed of sale".to_string())
            } else if lower.contains("power of attorney") {
                Some("power of attorney".to_string())
            } else if lower.contains("business permit")
                || lower.contains("mayor's permit")
                || lower.contains("mayor’s permit")
            {
                Some("business permit".to_string())
            } else if lower.contains("tax declaration") {
                Some("tax declaration".to_string())
            } else if lower.contains("certificate of registration")
                || lower.contains("registration certificate")
            {
                Some("certificate of registration".to_string())
            } else if lower.contains("rental contract") {
                Some("rental contract".to_string())
            } else if lower.contains("diploma")
                || lower.contains("has conferred")
                || lower.contains("degree of")
            {
                Some("diploma".to_string())
            } else if lower.contains("land title")
                || lower.contains("certificate of title")
                || lower.contains("title deed")
                || lower.contains(" tct")
            {
                Some("land title".to_string())
            } else if lower.contains("contract of lease")
                || lower.contains("lease agreement")
                || lower.contains("rental agreement")
                || lower.contains("tenancy agreement")
            {
                Some("lease agreement".to_string())
            } else if TENANCY_HINT_RE.is_match(text) {
                Some("tenancy letter".to_string())
            } else if lower.contains("contract") {
                Some("contract".to_string())
            } else if SCHOOL_HINT_RE.is_match(text) {
                Some("school letter".to_string())
            } else if lower.contains("insurance certificate") {
                None
            } else if lower_contains_any(text, &["insurance policy", "policy schedule"]) {
                Some("insurance policy".to_string())
            } else if lower_contains_any(text, &["notice", "permit", "clearance", "affidavit"]) {
                Some("notice".to_string())
            } else {
                Some("letter".to_string())
            }
        }
        DocKind::Unknown => None,
    };
    ExtractedField {
        value,
        conflict: false,
    }
}

fn lower_contains_any(text: &str, needles: &[&str]) -> bool {
    let lower = text.to_ascii_lowercase();
    needles.iter().any(|needle| lower.contains(needle))
}

// ---------------------------------------------------------------------------
// File name assembly
// ---------------------------------------------------------------------------

fn design_slug(input: &str, lowercase: bool) -> String {
    let replaced = input.replace('&', "and");
    let mut cleaned = String::with_capacity(replaced.len());
    for ch in replaced.chars() {
        if matches!(
            ch,
            ',' | '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
        ) || ch.is_control()
        {
            continue;
        }
        if ch.is_whitespace() {
            cleaned.push(' ');
        } else {
            cleaned.push(ch);
        }
    }
    let joined = cleaned.split_whitespace().collect::<Vec<_>>().join("-");
    let slug = if lowercase {
        joined.to_lowercase()
    } else {
        joined
    };
    slug.trim_matches('-').to_string()
}

fn strip_leading_date_prefix(input: &str) -> &str {
    match LEADING_DATE_PREFIX_RE.find(input) {
        Some(found) if found.start() == 0 => &input[found.end()..],
        _ => input,
    }
}

fn is_camera_or_scanner_name(tokens: &[String]) -> bool {
    let Some(first) = tokens.first() else {
        return true;
    };
    matches!(
        first.as_str(),
        "img"
            | "image"
            | "images"
            | "photo"
            | "photos"
            | "picture"
            | "pictures"
            | "pic"
            | "dsc"
            | "dscf"
            | "dscn"
            | "pxl"
            | "screenshot"
            | "screen"
            | "scan"
            | "scanned"
            | "scanning"
            | "capture"
            | "cam"
            | "mvimg"
            | "pano"
            | "document"
            | "documents"
            | "doc"
            | "file"
            | "files"
            | "untitled"
            | "whatsapp"
            | "telegram"
    )
}

fn unknown_filename_stem(original_filename: &str) -> String {
    let trimmed = original_filename.trim();
    let filename_only = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    let stem = match filename_only.rsplit_once('.') {
        Some((base, extension))
            if !base.is_empty()
                && !extension.is_empty()
                && extension.len() <= 8
                && extension.chars().all(|ch| ch.is_ascii_alphanumeric()) =>
        {
            base
        }
        _ => filename_only,
    };
    let stripped = strip_leading_date_prefix(stem);
    let scrubbed = scrub_sensitive_numbers(stripped);
    let tokens: Vec<String> = scrubbed
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(|token| token.to_ascii_lowercase())
        .collect();
    if tokens.is_empty() || is_camera_or_scanner_name(&tokens) {
        return "paper".to_string();
    }
    let slug = design_slug(&scrubbed, false);
    if slug.is_empty() {
        "paper".to_string()
    } else {
        slug
    }
}

fn safe_extension(filename: &str) -> String {
    let trimmed = filename.trim_end_matches(['.', ' ']);
    let Some((stem, extension)) = trimmed.rsplit_once('.') else {
        return String::new();
    };
    if stem.is_empty() || extension.is_empty() || extension.len() > 8 {
        return String::new();
    }
    let lower = extension.to_ascii_lowercase();
    if crate::intake::is_accepted_extension(&lower) {
        format!(".{lower}")
    } else {
        String::new()
    }
}

fn kind_word(doc_kind: DocKind) -> Option<&'static str> {
    match doc_kind {
        DocKind::Receipt => Some("receipt"),
        DocKind::Warranty => Some("warranty"),
        DocKind::Bill => Some("bill"),
        _ => None,
    }
}

pub fn filename_for(
    date: NaiveDate,
    store: Option<&str>,
    item: Option<&str>,
    doc_kind: DocKind,
    original_filename: &str,
) -> String {
    build_filename(date, store, item, doc_kind, original_filename)
}

fn build_filename(
    date: NaiveDate,
    store: Option<&str>,
    item: Option<&str>,
    doc_kind: DocKind,
    original_filename: &str,
) -> String {
    let date_part = format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day());
    let extension = safe_extension(original_filename);
    let raw = if doc_kind == DocKind::Unknown {
        let stem = unknown_filename_stem(original_filename);
        format!("{date_part}_{stem}{extension}")
    } else {
        let mut parts = vec![date_part.clone()];
        if let Some(store) = store {
            let slug = design_slug(store, false);
            if !slug.is_empty() {
                parts.push(slug);
            }
        }
        if let Some(kind) = kind_word(doc_kind) {
            let what = match item.map(str::trim).filter(|value| !value.is_empty()) {
                Some(item) => format!("{item} {kind}"),
                None => kind.to_string(),
            };
            let slug = design_slug(&what, true);
            if !slug.is_empty() {
                parts.push(slug);
            }
        } else if let Some(item) = item.map(str::trim).filter(|value| !value.is_empty()) {
            let slug = design_slug(item, true);
            if !slug.is_empty() {
                parts.push(slug);
            }
        }
        format!("{}{}", parts.join("_"), extension)
    };
    let sanitized = sanitize_component(&raw);
    if sanitized == crate::paths::FALLBACK_COMPONENT {
        format!("{date_part}_paper{extension}")
    } else {
        sanitized
    }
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

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

fn clue_has_phrase(words: &[&str], phrase: &str) -> bool {
    let mut parts = phrase.split_whitespace();
    let Some(first) = parts.next() else {
        return false;
    };
    let Some(second) = parts.next() else {
        return words.contains(&first);
    };
    if !words.contains(&first) {
        return false;
    }
    let mut parts_vec = Vec::with_capacity(4);
    parts_vec.push(first);
    parts_vec.push(second);
    parts_vec.extend(parts);
    if parts_vec.len() > words.len() {
        return false;
    }
    words
        .windows(parts_vec.len())
        .any(|window| window == parts_vec.as_slice())
}

fn clue_matches_any_with_set(
    words: &[&str],
    word_set: &std::collections::HashSet<&str>,
    clues: &[&str],
) -> bool {
    clues.iter().any(|clue| {
        let mut parts = clue.split_whitespace();
        let Some(first) = parts.next() else {
            return false;
        };
        let Some(second) = parts.next() else {
            return word_set.contains(first);
        };
        if !word_set.contains(first) {
            return false;
        }
        let mut parts_vec = Vec::with_capacity(4);
        parts_vec.push(first);
        parts_vec.push(second);
        parts_vec.extend(parts);
        if parts_vec.len() > words.len() {
            return false;
        }
        words
            .windows(parts_vec.len())
            .any(|window| window == parts_vec.as_slice())
    })
}

fn clue_matches_any(words: &[&str], clues: &[&str]) -> bool {
    clues.iter().any(|clue| clue_has_phrase(words, clue))
}

struct PaperDateOrderClue {
    proof: Option<DateOrder>,
    suggestion: Option<DateOrder>,
    proof_needs_check: bool,
}

static US_STATE_ZIP_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?P<state>[A-Za-z]{2})[ \t]+[0-9]{5}(?:-[0-9]{4})?\b")
        .expect("US state ZIP regex should compile")
});

const US_STATE_CODES: &[&str] = &[
    "AL", "AK", "AZ", "AR", "CA", "CO", "CT", "DE", "FL", "GA", "HI", "ID", "IL", "IN", "IA", "KS",
    "KY", "LA", "ME", "MD", "MA", "MI", "MN", "MS", "MO", "MT", "NE", "NV", "NH", "NJ", "NM", "NY",
    "NC", "ND", "OH", "OK", "OR", "PA", "RI", "SC", "SD", "TN", "TX", "UT", "VT", "VA", "WA", "WV",
    "WI", "WY", "DC",
];

fn has_us_state_zip_address(text: &str) -> bool {
    for caps in US_STATE_ZIP_RE.captures_iter(text) {
        let Some(state) = caps.name("state") else {
            continue;
        };
        let raw = state.as_str();
        if !US_STATE_CODES
            .iter()
            .any(|code| code.eq_ignore_ascii_case(raw))
        {
            continue;
        }
        if raw.chars().all(|ch| ch.is_ascii_uppercase()) {
            return true;
        }
        if text[..state.start()].trim_end().ends_with(',') {
            return true;
        }
    }
    false
}

/// Where the line holding this date ends, and whether the line names a due or
/// expiry day.
fn reminder_words_on_line(text: &str, start: usize, end: usize) -> (usize, bool) {
    let line_start = text[..start].rfind('\n').map_or(0, |index| index + 1);
    let line_end = text[end..]
        .find('\n')
        .map_or(text.len(), |index| end + index);
    let line = text[line_start..line_end].to_ascii_lowercase();
    let found = [
        "due",
        "expir",
        "valid until",
        "valid thru",
        "valid through",
        "deadline",
        "before",
        "huling araw",
        "pagbabayad",
    ]
    .iter()
    .any(|word| line.contains(word));
    (line_end, found)
}

fn paper_date_order_clue(text: &str) -> PaperDateOrderClue {
    let mut ambiguous_styles: Vec<(char, char)> = Vec::new();
    let mut proof_styles: Vec<((char, char), bool, bool)> = Vec::new();
    let mut proof_from_reminder = false;
    // Each line is read once, however many dates stand on it.
    let mut read_line: Option<(usize, bool)> = None;
    for caps in NUMERIC_DATE_RE.captures_iter(text) {
        let Some(full) = caps.get(0) else { continue };
        if !boundary_ok(text, full.start(), full.end()) {
            continue;
        }
        let Some(s1) = caps.name("s1").and_then(|m| m.as_str().chars().next()) else {
            continue;
        };
        let Some(s2) = caps.name("s2").and_then(|m| m.as_str().chars().next()) else {
            continue;
        };
        if s1 != s2 {
            continue;
        }
        let Some(year) = parse_fixed_year(caps.name("y")) else {
            continue;
        };
        let Some(first) = parse_digits(caps.name("a")) else {
            continue;
        };
        let Some(second) = parse_digits(caps.name("b")) else {
            continue;
        };
        let style = (s1, s2);
        let dmy_date = valid_date(year, second, first);
        let mdy_date = valid_date(year, first, second);
        if first <= 12
            && second <= 12
            && dmy_date.is_some()
            && mdy_date.is_some()
            && dmy_date != mdy_date
            && !ambiguous_styles.contains(&style)
        {
            ambiguous_styles.push(style);
        }
        let record = if first > 12 && second <= 12 && dmy_date.is_some() {
            Some(true)
        } else if second > 12 && first <= 12 && mdy_date.is_some() {
            Some(false)
        } else {
            None
        };
        if let Some(is_dmy) = record {
            let reminder_line = match read_line {
                Some((line_end, answer)) if full.start() < line_end => answer,
                _ => {
                    let (line_end, answer) = reminder_words_on_line(text, full.start(), full.end());
                    read_line = Some((line_end, answer));
                    answer
                }
            };
            if reminder_line {
                proof_from_reminder = true;
            }
            if let Some(entry) = proof_styles
                .iter_mut()
                .find(|(known, _, _)| *known == style)
            {
                if is_dmy {
                    entry.1 = true;
                } else {
                    entry.2 = true;
                }
            } else {
                proof_styles.push((style, is_dmy, !is_dmy));
            }
        }
    }
    let mut proof = None;
    if !proof_styles.is_empty() {
        let all_dmy = proof_styles.iter().all(|(_, dmy, _)| *dmy);
        let all_mdy = proof_styles.iter().all(|(_, _, mdy)| *mdy);
        let candidate = match (all_dmy, all_mdy) {
            (true, false) => Some(DateOrder::Dmy),
            (false, true) => Some(DateOrder::Mdy),
            _ => None,
        };
        if let Some(order) = candidate {
            let covered = ambiguous_styles.is_empty()
                || ambiguous_styles.iter().all(|style| {
                    proof_styles.iter().any(|(known, dmy, mdy)| {
                        known == style && if order == DateOrder::Dmy { *dmy } else { *mdy }
                    })
                });
            if covered {
                proof = Some(order);
            }
        }
    }
    let mut proof_needs_check = false;
    if let Some(order) = proof {
        if proof_from_reminder {
            let folded = fold_latin_word(text);
            let words: Vec<&str> = folded
                .split(|ch: char| !ch.is_alphanumeric())
                .filter(|word| !word.is_empty())
                .collect();
            const MDY_CURRENCIES: &[&str] = &["php", "usd", "cad"];
            const DMY_CURRENCIES: &[&str] = &[
                "gbp", "eur", "aud", "nzd", "sgd", "jpy", "cny", "rmb", "inr", "idr", "myr", "thb",
                "vnd", "krw", "aed", "sar", "qar", "kwd", "bhd", "omr", "chf", "sek", "nok", "dkk",
                "pln", "czk", "huf", "bgn", "zar", "ngn", "kes", "egp", "brl", "mxn", "ars", "clp",
                "cop", "rub", "uah", "ils", "twd", "hkd", "pkr", "bdt", "lkr", "npr",
            ];
            proof_needs_check = match order {
                DateOrder::Dmy => clue_matches_any(&words, MDY_CURRENCIES),
                DateOrder::Mdy => clue_matches_any(&words, DMY_CURRENCIES),
            };
        }
        return PaperDateOrderClue {
            proof,
            suggestion: None,
            proof_needs_check,
        };
    }
    let folded = fold_latin_word(text);
    let words: Vec<&str> = folded
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let word_set: std::collections::HashSet<&str> = words.iter().copied().collect();
    const MDY_PLACES: &[&str] = &[
        "united states",
        "united states of america",
        "u s a",
        "usa",
        "philippines",
        "pilipinas",
        "republic of the philippines",
        "republika ng pilipinas",
        "canada",
        "guam",
        "puerto rico",
        "american samoa",
        "us virgin islands",
        "micronesia",
        "marshall islands",
        "palau",
        "northern mariana islands",
        "quezon city",
        "metro manila",
        "metro cebu",
        "metro davao",
        "cebu city",
        "davao city",
        "baguio city",
        "iloilo city",
        "taguig city",
        "pasig city",
        "paranaque city",
        "las pinas city",
        "mandaluyong city",
        "marikina city",
        "valenzuela city",
        "caloocan city",
        "malabon city",
        "navotas city",
        "muntinlupa city",
        "pasay city",
        "antipolo city",
        "bacoor city",
        "dasmarinas city",
        "lucena city",
        "olongapo city",
        "tarlac city",
        "dagupan city",
        "urdaneta city",
        "vigan city",
        "laoag city",
        "tuguegarao city",
        "iligan city",
        "butuan city",
        "surigao city",
        "ozamiz city",
        "pagadian city",
        "dipolog city",
        "dumaguete city",
        "tacloban city",
        "ormoc city",
        "legazpi city",
        "naga city",
        "sorsogon city",
        "masbate city",
        "calapan city",
        "tagbilaran city",
        "zamboanga city",
        "general santos city",
        "roxas city",
        "imus city",
        "malolos city",
        "balanga city",
        "cabanatuan city",
        "gapan city",
        "meycauayan city",
        "san jose del monte city",
        "mabalacat city",
        "angeles city",
        "san fernando city",
        "malaybalay city",
        "valencia city",
        "kidapawan city",
        "koronadal city",
        "tacurong city",
        "cotabato city",
        "marawi city",
        "isabela city",
        "lamitan city",
        "tabuk city",
    ];
    const DMY_PLACES: &[&str] = &[
        "united kingdom",
        "uk",
        "u k",
        "great britain",
        "england",
        "scotland",
        "wales",
        "northern ireland",
        "australia",
        "new zealand",
        "ireland",
        "singapore",
        "malaysia",
        "indonesia",
        "india",
        "japan",
        "south korea",
        "korea",
        "north korea",
        "germany",
        "deutschland",
        "france",
        "spain",
        "espana",
        "italy",
        "italia",
        "portugal",
        "brazil",
        "brasil",
        "netherlands",
        "nederland",
        "holland",
        "belgium",
        "switzerland",
        "austria",
        "sweden",
        "norway",
        "denmark",
        "finland",
        "mexico",
        "argentina",
        "chile",
        "colombia",
        "peru",
        "ecuador",
        "uruguay",
        "paraguay",
        "bolivia",
        "venezuela",
        "south africa",
        "nigeria",
        "kenya",
        "egypt",
        "ghana",
        "ethiopia",
        "morocco",
        "tunisia",
        "algeria",
        "saudi arabia",
        "united arab emirates",
        "uae",
        "u a e",
        "qatar",
        "kuwait",
        "bahrain",
        "oman",
        "jordan",
        "lebanon",
        "israel",
        "turkey",
        "turkiye",
        "thailand",
        "vietnam",
        "viet nam",
        "taiwan",
        "hong kong",
        "china",
        "pakistan",
        "bangladesh",
        "sri lanka",
        "nepal",
        "poland",
        "czech",
        "czechia",
        "czech republic",
        "slovakia",
        "hungary",
        "romania",
        "bulgaria",
        "greece",
        "croatia",
        "serbia",
        "slovenia",
        "bosnia",
        "bosnia and herzegovina",
        "macedonia",
        "north macedonia",
        "albania",
        "estonia",
        "latvia",
        "lithuania",
        "iceland",
        "luxembourg",
        "malta",
        "cyprus",
        "russia",
        "ukraine",
        "belarus",
        "moldova",
        "monaco",
        "andorra",
        "san marino",
        "liechtenstein",
        "montenegro",
        "kosovo",
        "armenia",
        "azerbaijan",
        "kazakhstan",
        "uzbekistan",
        "turkmenistan",
        "kyrgyzstan",
        "tajikistan",
        "afghanistan",
        "iraq",
        "iran",
        "syria",
        "yemen",
        "libya",
        "sudan",
        "south sudan",
        "somalia",
        "eritrea",
        "djibouti",
        "senegal",
        "gambia",
        "guinea",
        "mali",
        "niger",
        "burkina faso",
        "benin",
        "togo",
        "cote d ivoire",
        "ivory coast",
        "liberia",
        "sierra leone",
        "cameroon",
        "central african republic",
        "gabon",
        "congo",
        "democratic republic of the congo",
        "uganda",
        "rwanda",
        "burundi",
        "tanzania",
        "zambia",
        "zimbabwe",
        "malawi",
        "mozambique",
        "madagascar",
        "mauritius",
        "seychelles",
        "botswana",
        "namibia",
        "eswatini",
        "swaziland",
        "lesotho",
        "angola",
        "fiji",
        "papua new guinea",
        "samoa",
        "tonga",
        "vanuatu",
        "solomon islands",
        "kiribati",
        "tuvalu",
        "nauru",
        "cook islands",
        "french polynesia",
        "new caledonia",
        "brunei",
        "cambodia",
        "laos",
        "myanmar",
        "burma",
        "maldives",
        "bhutan",
        "mongolia",
        "macau",
        "macao",
        "timor leste",
        "east timor",
        "palestine",
        "greenland",
        "faroe islands",
        "gibraltar",
        "bermuda",
        "cayman islands",
        "trinidad and tobago",
    ];
    const MDY_LANGUAGE: &[&str] = &[
        "petsa",
        "kabuuan",
        "kabuuang",
        "halaga",
        "bayad",
        "bayaran",
        "babayaran",
        "sukli",
        "resibo",
        "tindahan",
        "presyo",
        "kliyente",
        "kumpanya",
        "araw",
        "buwan",
        "taon",
        "hanggang",
        "bago",
        "dapat",
        "utang",
        "tawad",
        "benta",
        "sangla",
        "padala",
        "bayarin",
        "opisyal",
        "enero",
        "pebrero",
        "marso",
        "abril",
        "mayo",
        "hunyo",
        "hulyo",
        "agosto",
        "setyembre",
        "oktubre",
        "nobyembre",
        "disyembre",
    ];
    const DMY_LANGUAGE: &[&str] = &[
        "factura",
        "recibo",
        "fecha",
        "importe",
        "garantia",
        "vencimiento",
        "compra",
        "cliente",
        "telefono",
        "direccion",
        "senor",
        "senora",
        "gracias",
        "monto",
        "saldo",
        "iva",
        "emision",
        "electricidad",
        "certificado",
        "boleta",
        "comprobante",
        "propina",
        "impuesto",
        "descuento",
        "efectivo",
        "devolucion",
        "facture",
        "recu",
        "montant",
        "echeance",
        "especes",
        "pourboire",
        "livraison",
        "merci",
        "prix",
        "reste",
        "tva",
        "quittance",
        "acompte",
        "arrhes",
        "factuur",
        "totaal",
        "bedrag",
        "korting",
        "btw",
        "klant",
        "wisselgeld",
        "contant",
        "rekening",
        "vervaldatum",
        "aankoop",
        "winkel",
        "prijs",
        "aantal",
        "artikel",
        "betaald",
        "betaling",
        "rechnung",
        "quittung",
        "kassenbon",
        "kassenzettel",
        "datum",
        "kaufdatum",
        "rechnungsdatum",
        "garantie",
        "garantiekarte",
        "zahlbar",
        "betrag",
        "summe",
        "mwst",
        "bargeld",
        "ruckgeld",
        "wechselgeld",
        "strasse",
        "rechnungsnummer",
        "kunde",
        "einkauf",
        "preis",
        "menge",
        "bezahlt",
        "uberweisung",
        "lastschrift",
        "steuer",
        "rabatt",
        "fattura",
        "ricevuta",
        "scontrino",
        "documento commerciale",
        "importo",
        "totale",
        "sconto",
        "resto",
        "contanti",
        "cassa",
        "cliente",
        "grazie",
        "scadenza",
        "negozio",
        "spesa",
        "pagamento",
        "dovuto",
        "bollo",
        "tassa",
        "acquisto",
        "garanzia",
        "nota fiscal",
        "cupom fiscal",
        "valor",
        "troco",
        "dinheiro",
        "cartao",
        "obrigado",
        "vencimento",
        "desconto",
        "imposto",
        "fiscal",
        "chave de acesso",
        "loja",
        "fatura",
        "emitente",
        "destinatario",
        "produto",
        "quantidade",
        "preco",
        "jumlah",
        "bayar",
        "tunai",
        "kembalian",
        "harga",
        "diskon",
        "pajak",
        "terima kasih",
        "pelanggan",
        "struk",
        "nota",
        "faktur",
        "tarikh",
        "cukai",
        "ringgit",
        "rupiah",
        "jalan",
        "kelurahan",
        "kecamatan",
        "kabupaten",
        "provinsi",
        "toko",
        "warung",
        "restoran",
        "pembelian",
        "penjualan",
        "barang",
        "diskaun",
        "kuitansi",
    ];
    const MDY_CURRENCIES: &[&str] = &["php", "usd", "cad"];
    const DMY_CURRENCIES: &[&str] = &[
        "gbp", "eur", "aud", "nzd", "sgd", "jpy", "cny", "rmb", "inr", "idr", "myr", "thb", "vnd",
        "krw", "aed", "sar", "qar", "kwd", "bhd", "omr", "chf", "sek", "nok", "dkk", "pln", "czk",
        "huf", "bgn", "zar", "ngn", "kes", "egp", "brl", "mxn", "ars", "clp", "cop", "rub", "uah",
        "ils", "twd", "hkd", "pkr", "bdt", "lkr", "npr",
    ];
    let mdy = (clue_matches_any_with_set(&words, &word_set, MDY_PLACES)
        || has_us_state_zip_address(text))
        || clue_matches_any_with_set(&words, &word_set, MDY_LANGUAGE)
        || clue_matches_any_with_set(&words, &word_set, MDY_CURRENCIES);
    let dmy = clue_matches_any_with_set(&words, &word_set, DMY_PLACES)
        || clue_matches_any_with_set(&words, &word_set, DMY_LANGUAGE)
        || clue_matches_any_with_set(&words, &word_set, DMY_CURRENCIES);
    let suggestion = match (dmy, mdy) {
        (true, false) => Some(DateOrder::Dmy),
        (false, true) => Some(DateOrder::Mdy),
        _ => None,
    };
    PaperDateOrderClue {
        proof: None,
        suggestion,
        proof_needs_check,
    }
}

pub fn suggest(input: SuggestInput<'_>) -> Suggestion {
    let filename_raw = cap_text(input.filename, MAX_FILENAME_BYTES);
    let text_raw = cap_text(input.text, MAX_TEXT_BYTES);
    let text_fixed = fix_ocr_confusables(text_raw);
    let text_repaired = join_broken_fragments(text_fixed.as_ref());
    let text_clean = text_repaired.as_ref();
    #[cfg(debug_assertions)]
    testing::record_examined_text(text_clean.len());

    let summary_context = SummaryContext::from_text(text_clean);
    let (shelf, doc_kind, shelf_doubtful) =
        match_shelf_rules(text_clean, filename_raw, &summary_context);
    let date_text = join_wrapped_date_lines(text_clean, input.today);
    let paper_order_clue = paper_date_order_clue(text_clean);
    let paper_order_proven =
        paper_order_clue.proof.is_some() && !paper_order_clue.proof_needs_check;
    let effective_order = paper_order_clue
        .proof
        .or(paper_order_clue.suggestion)
        .unwrap_or(input.date_order);

    let mut candidates: Vec<DateCandidate> = Vec::new();
    let mut unclear_range = false;
    let id_document = doc_kind == DocKind::Id;
    let filename_source = if filename_is_camera_name(filename_raw) {
        DateSource::CameraFilename
    } else {
        DateSource::Filename
    };
    collect_candidates(
        filename_raw,
        filename_source,
        effective_order,
        &mut unclear_range,
        &mut candidates,
        id_document,
    );
    collect_candidates(
        date_text.as_ref(),
        DateSource::Text,
        effective_order,
        &mut unclear_range,
        &mut candidates,
        id_document,
    );

    let mut eligible: Vec<&DateCandidate> = candidates
        .iter()
        .filter(|candidate| {
            if id_document {
                candidate.category == DateCategory::Issue
                    || (candidate.category == DateCategory::Plain && candidate.has_label_context)
            } else {
                matches!(
                    candidate.category,
                    DateCategory::Issue | DateCategory::Plain
                )
            }
        })
        .collect();
    eligible.sort_by_key(|candidate| {
        (
            candidate.source.rank(),
            candidate.category.within_group(),
            candidate.order,
        )
    });

    let date;
    let mut date_needs_check = false;
    let mut alt_date = None;
    let mut date_from_fallback = false;
    let origin;

    let chosen_candidate = eligible.first().copied().or_else(|| {
        candidates.iter().find(|candidate| {
            candidate.category == DateCategory::Print && candidate.reminder_strength == 250
        })
    });
    if let Some(chosen) = chosen_candidate {
        date = chosen.date;
        origin = DateOrigin::Candidate(chosen.category);
        if doc_kind == DocKind::Unknown
            && chosen.category == DateCategory::Plain
            && !chosen.has_label_context
            && chosen.source == DateSource::Text
            && !chosen.from_range
            && !paper_order_proven
        {
            date_needs_check = true;
        }
        if chosen.source == DateSource::CameraFilename {
            date_needs_check = true;
        }
        if chosen.ambiguous {
            if !paper_order_proven {
                date_needs_check = true;
                alt_date = chosen.alt;
            }
        } else if chosen.category == DateCategory::Issue {
            let conflicting = eligible.iter().find(|other| {
                other.category == DateCategory::Issue
                    && other.source == chosen.source
                    && other.date != chosen.date
            });
            if let Some(other) = conflicting {
                date_needs_check = true;
                alt_date = Some(other.date);
            }
        }
    } else {
        date = input
            .exif_date
            .or(input.modified_date)
            .unwrap_or(input.today);
        date_from_fallback = true;
        origin = if input.exif_date.is_some() {
            DateOrigin::Exif
        } else if input.modified_date.is_some() {
            DateOrigin::Modified
        } else {
            DateOrigin::Today
        };
    }

    if unclear_range {
        date_needs_check = true;
    }

    let suppress_offer_reminder =
        document_has_offer_title(text_clean) && !has_owed_signal(text_clean);
    let paid_signal = has_paid_signal(text_clean);
    let mut reminder_needs_check = false;
    let reminder = if suppress_offer_reminder {
        None
    } else if let Some(explicit) = candidates
        .iter()
        .filter(|candidate| {
            if candidate.category != DateCategory::DueExpiry || candidate.reminder_strength == 0 {
                return false;
            }
            if paid_signal && candidate.source == DateSource::Text {
                let prefix: String = line_prefix(date_text.as_ref(), candidate.order)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                if prefix.to_ascii_lowercase().contains("for bill due") {
                    return false;
                }
            }
            true
        })
        .min_by_key(|candidate| {
            (
                std::cmp::Reverse(candidate.reminder_strength),
                candidate.source.rank(),
                candidate.order,
            )
        })
    {
        if explicit.ambiguous && !paper_order_proven {
            reminder_needs_check = true;
        }
        Some(ReminderCandidate {
            date: explicit.date,
            kind: reminder_kind(doc_kind),
            source: ReminderSource::ExplicitDate,
            is_past: explicit.date < input.today,
        })
    } else {
        let anchor_allowed = matches!(
            origin,
            DateOrigin::Candidate(DateCategory::Issue | DateCategory::Plain) | DateOrigin::Exif
        );
        if anchor_allowed {
            find_duration_offset(text_clean, doc_kind).and_then(|(unit, amount)| {
                let end = add_duration(date, unit, amount)?;
                Some(ReminderCandidate {
                    date: end,
                    kind: reminder_kind(doc_kind),
                    source: ReminderSource::Duration,
                    is_past: end < input.today,
                })
            })
        } else {
            None
        }
    };
    let reminder = reminder.or_else(|| {
        if doc_kind == DocKind::Id {
            bare_id_expiry_date(text_clean, effective_order).map(|end| ReminderCandidate {
                date: end,
                kind: reminder_kind(doc_kind),
                source: ReminderSource::ExplicitDate,
                is_past: end < input.today,
            })
        } else {
            None
        }
    });

    if reminder_needs_check {
        date_needs_check = true;
    }

    let store_result = extract_store(text_clean, doc_kind);
    let item_result = extract_item(text_clean, doc_kind, &summary_context);
    let store = store_result.value;
    let item = item_result.value;
    let filename = build_filename(
        date,
        store.as_deref(),
        item.as_deref(),
        doc_kind,
        filename_raw,
    );

    let mut doubtful_fields: Vec<String> = Vec::new();
    if date_needs_check || date_from_fallback {
        doubtful_fields.push("date".to_string());
    }
    if store_result.conflict {
        doubtful_fields.push("store".to_string());
    }
    if item_result.conflict {
        doubtful_fields.push("item".to_string());
    }
    if shelf_doubtful || shelf.is_none() {
        doubtful_fields.push("shelf".to_string());
    }

    Suggestion {
        date,
        date_needs_check,
        store,
        item,
        shelf,
        filename,
        reminder,
        doc_kind,
        doubtful_fields,
        alt_date,
    }
}
