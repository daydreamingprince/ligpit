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

const RULE_DEFS: &[RuleDef] = &[
    // Receipts
    RuleDef {
        id: "receipt_official",
        pattern: r"(?im)^[ \t]*(?:official[ \t]*receipt|opisyal[ \t]*na[ \t]*resibo|sales[ \t]*receipt|resibo|cash[ \t]*receipt|acknowledg(?:e)?ment[ \t]*receipt)(?:[ \t]+(?:no\.?|number|#)?[ \t]*[A-Za-z0-9][A-Za-z0-9-]{0,24})?[ \t]*$",
        shelf: ShelfKind::Receipts,
        doc_kind: DocKind::Receipt,
        strength: 3,
    },
    RuleDef {
        id: "receipt_sales_invoice",
        pattern: r"(?im)^[ \t]*(?:sales[ \t]*invoice|commercial[ \t]*invoice|service[ \t]*invoice)(?:[ \t]+(?:no\.?|number|#)?[ \t]*[A-Za-z0-9][A-Za-z0-9-]{0,24})?[ \t]*$",
        shelf: ShelfKind::Receipts,
        doc_kind: DocKind::Receipt,
        strength: 3,
    },
    RuleDef {
        id: "receipt_word",
        pattern: r"(?im)^[ \t]*receipt(?:[ \t]+(?:no\.?|number|#)?[ \t]*[A-Za-z0-9][A-Za-z0-9-]{0,24})?[ \t]*$",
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
        pattern: r"(?i)\b(?:order[ \t]*confirmation|purchase[ \t]*order|proof[ \t]*of[ \t]*purchase|bought[ \t]*from|paid[ \t]*in[ \t]*full)\b",
        shelf: ShelfKind::Receipts,
        doc_kind: DocKind::Receipt,
        strength: 2,
    },
    RuleDef {
        id: "receipt_subtotal",
        pattern: r"(?im)\bsub\s*[- ]?total\b[ \t]*[:=\-]?[ \t]*(?:₱|\$|€|£|¥|php\.?|usd|sgd)?[ \t]*[0-9][0-9,]*(?:\.[0-9]{1,2})?(?:[ \t]*(?:php|usd|sgd))?[ \t]*$",
        shelf: ShelfKind::Receipts,
        doc_kind: DocKind::Receipt,
        strength: 2,
    },
    RuleDef {
        id: "receipt_total",
        pattern: r"(?im)\btotal(?:[ \t]*(?:due|amount(?:[ \t]*due)?))?[ \t]*[:=\-]?[ \t]*(?:₱|\$|€|£|¥|php\.?|usd|sgd)?[ \t]*[0-9][0-9,]*(?:\.[0-9]{1,2})?(?:[ \t]*(?:php|usd|sgd))?[ \t]*$",
        shelf: ShelfKind::Receipts,
        doc_kind: DocKind::Receipt,
        strength: 1,
    },
    RuleDef {
        id: "receipt_tax",
        pattern: r"(?im)\b(?:tax|vat|vatable(?:[ \t]*sale|[ \t]*sales)?)\b[ \t]*[:=\-]?[ \t]*(?:₱|\$|€|£|¥|php\.?|usd|sgd)?[ \t]*[0-9][0-9,]*(?:\.[0-9]{1,2})?(?:[ \t]*(?:php|usd|sgd))?[ \t]*$",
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
        id: "bill_internet",
        pattern: r"(?i)\b(?:internet[ \t]*bill|fiber[ \t]*internet|internet[ \t]*service|broadband[ \t]*bill|dsl[ \t]*bill|cable[ \t]*bill|postpaid[ \t]*bill|phone[ \t]*bill)\b",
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
        id: "warranty_card",
        pattern: r"(?i)\b(?:warranty[ \t]*card|certificate[ \t]*of[ \t]*warranty|warranty[ \t]*certificate|limited[ \t]*warranty|extended[ \t]*warranty|warranty[ \t]*coverage|garantiya)\b",
        shelf: ShelfKind::Warranties,
        doc_kind: DocKind::Warranty,
        strength: 3,
    },
    RuleDef {
        id: "warranty_phrase",
        pattern: r"(?i)\b(?:warranted|guaranteed)[ \t]*for\b",
        shelf: ShelfKind::Warranties,
        doc_kind: DocKind::Warranty,
        strength: 3,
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
        pattern: r"(?i)\b(?:driver['’]?s?[ \t]*licen[cs]e|drivers?[ \t]*licen[cs]e|lisensya[ \t]*sa[ \t]*pagmamaneho|land[ \t]*transportation[ \t]*office|lto)\b",
        shelf: ShelfKind::Ids,
        doc_kind: DocKind::Id,
        strength: 3,
    },
    RuleDef {
        id: "id_government",
        pattern: r"(?i)\b(?:national[ \t]*id|philippine[ \t]*identification|philsys|phil-?id|umid|unified[ \t]*multi-?purpose[ \t]*id|professional[ \t]*regulation[ \t]*commission|prc[ \t]*id|social[ \t]*security[ \t]*system|sss[ \t]*card|pag-?ibig|philhealth[ \t]*id|voter['’]?s?[ \t]*(?:id|card)|senior[ \t]*citizen[ \t]*id|postal[ \t]*id|taxpayer[ \t]*identification|tin[ \t]*id|government[ \t]*id|valid[ \t]*id|identification[ \t]*card|identity[ \t]*card)\b",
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
        id: "medical_provider",
        pattern: r"(?i)\b(?:clinic|hospital|medical[ \t]*center|health[ \t]*center|laboratory|physician|doctor|patient|diagnosis|medical[ \t]*certificate|medical[ \t]*abstract|discharge[ \t]*summary|consultation|check-?up|gamot|doktor|ospital|pasyente|pharmacy|botika)\b",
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
        pattern: r"(?i)\b(?:certificate[ \t]*of[ \t]*live[ \t]*birth|certificate[ \t]*of[ \t]*birth|live[ \t]*birth(?:[ \t]*certificate)?|birth[ \t]*certificate|marriage[ \t]*certificate|certificate[ \t]*of[ \t]*marriage|diploma|land[ \t]*title|certificate[ \t]*of[ \t]*title|transfer[ \t]*certificate[ \t]*of[ \t]*title|tct|title[ \t]*deed|insurance[ \t]*policy|policy[ \t]*schedule|tax[ \t]*assessment|notice[ \t]*of[ \t]*assessment|government[ \t]*notice|barangay[ \t]*clearance|business[ \t]*permit|mayor['’]?s?[ \t]*permit|affidavit)\b",
        shelf: ShelfKind::Important,
        doc_kind: DocKind::Letter,
        strength: 3,
    },
    RuleDef {
        id: "important_legal",
        pattern: r"(?i)\b(?:demand[ \t]*letter|contract|memorandum[ \t]*of[ \t]*agreement|deed[ \t]*of[ \t]*sale)\b",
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
    Regex::new(r"(?i)\b(?:period[ \t]*of[ \t]*(?:cover|coverage|insurance|validity)|policy(?:[ \t]*(?:period|term|year|coverage))?|cover(?:age)?(?:[ \t]*period)?|validity(?:[ \t]*period)?|valid[ \t]*from|effective[ \t]*from|term(?:[ \t]*(?:of[ \t]*(?:policy|cover|insurance)|period))?|insurance[ \t]*period|insured[ \t]*period|effective[ \t]*period)\b[ \t]*[:\-]?[ \t]*$")
        .expect("period cover label regex should compile")
});

static MONEY_AMOUNT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:₱|\$|€|£|¥|php\.?|usd|sgd)\s*[0-9][0-9,]*(?:\.[0-9]{1,2})?|\b[0-9]{1,3}(?:,[0-9]{3})+(?:\.[0-9]{1,2})?\b|\b[0-9]+\.[0-9]{2}\b")
        .expect("money amount regex should compile")
});

static RECEIPT_TOTAL_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)\btotal(?:[ \t]*(?:due|amount(?:[ \t]*due)?))?[ \t]*[:=\-]?[ \t]*(?:₱|\$|€|£|¥|php\.?|usd|sgd)?[ \t]*[0-9][0-9,]*(?:\.[0-9]{1,2})?(?:[ \t]*(?:php|usd|sgd))?[ \t]*$")
        .expect("receipt total line regex should compile")
});

static PRICED_ITEM_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)^[ \t]*[A-Za-z][^\r\n]{0,60}?[ \t]+(?:₱|\$|€|£|¥|php\.?|usd|sgd)?[ \t]*[0-9][0-9,]*\.[0-9]{2}[ \t]*$")
        .expect("priced item line regex should compile")
});

static RECEIPT_PAYMENT_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)\b(?:gcash|maya|paymaya|paypal|grabpay|visa|mastercard|amex|jcb|debit|credit|card|cash|change|tendered|e-?wallet|instapay|pesonet)\b[^\r\n]{0,24}?(?:[0-9][0-9,]*\.[0-9]{2}\b|[0-9][0-9,]*[ \t]*$)")
        .expect("receipt payment line regex should compile")
});

static RECEIPT_DATETIME_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:(?:\d{1,2}[-/.]\d{1,2}[-/.]\d{2,4})|(?:\d{4}[-/.]\d{1,2}[-/.]\d{1,2}))[T \t]+\d{1,2}:\d{2}(?::\d{2})?(?:[ \t]*(?:am|pm))?\b")
        .expect("receipt date time regex should compile")
});

fn looks_like_till_receipt(text: &str) -> bool {
    RECEIPT_TOTAL_LINE_RE.is_match(text)
        && PRICED_ITEM_LINE_RE.is_match(text)
        && (RECEIPT_PAYMENT_LINE_RE.is_match(text) || RECEIPT_DATETIME_RE.is_match(text))
}

fn match_shelf_rules(text: &str, filename: &str) -> (Option<ShelfKind>, DocKind, bool) {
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

    for (index, rule) in RULES.iter().enumerate() {
        if !has_money
            && matches!(
                rule.def.id,
                "receipt_thanks" | "receipt_cashier" | "receipt_filipino"
            )
        {
            continue;
        }
        if !(rule.regex.is_match(text) || rule.regex.is_match(&filename_rules)) {
            continue;
        }
        any_match = true;
        if rule.def.id == "bill_statement_shared" {
            shared_statement = true;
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

    if looks_like_till_receipt(text) {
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

    let medical_best = scores
        .iter()
        .find(|entry| entry.shelf == ShelfKind::Medical)
        .map(|entry| entry.best)
        .unwrap_or(0);
    if shared_statement && medical_best >= 2 {
        // "Statement of account" is shared by utility bills and medical bills.
        return (None, DocKind::Unknown, true);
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

fn fix_ocr_token(token: &str) -> Option<String> {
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
    if digits > 0 && letters >= 3 && digits * 2 <= letters && only_zero_one {
        let has_lower = lowercase > 0;
        for ch in token.chars() {
            let mapped = match ch {
                '0' => Some(if has_lower { 'o' } else { 'O' }),
                '1' => Some(if has_lower { 'i' } else { 'I' }),
                _ => None,
            };
            if let Some(mapped) = mapped {
                out.push(mapped);
                changed = true;
            } else {
                out.push(ch);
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
        if ch.is_alphanumeric() {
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

const MONTH_NAMES: &str = "enero|pebrero|marso|abril|mayo|hunyo|hulyo|agosto|setyembre|oktubre|nobyembre|disyembre|january|february|september|november|december|october|august|march|april|june|july|sept|jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec|ene|peb|abr|hun|hul|ago|set|okt|nob|dis";

static ISO_DATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?P<y>[12][0-9OoIl]{3})(?P<s1>[-/.])(?P<m>[0-9OoIl]{1,2})(?P<s2>[-/.])(?P<d>[0-9OoIl]{1,2})",
    )
    .expect("iso date regex should compile")
});

static NUMERIC_DATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?P<a>[0-9OoIl]{1,2})(?P<s1>[-/.])(?P<b>[0-9OoIl]{1,2})(?P<s2>[-/.])(?P<y>[0-9OoIl]{2,4})",
    )
    .expect("numeric date regex should compile")
});

static DAY_MONTH_YEAR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\b(?:ika[- ]?)?(?P<d>[0-9OoIl]{{1,2}})(?:st|nd|rd|th)?[ \t,._-]+(?:day[ \t]+of[ \t]+)?(?:of[ \t]+|de[ \t]+|ng[ \t]+)?(?P<mon>{MONTH_NAMES})\b\.?[ \t,._-]+(?P<y>[0-9OoIl]{{2,4}})"
    ))
    .expect("day month year regex should compile")
});

static MONTH_DAY_YEAR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\b(?P<mon>{MONTH_NAMES})\b\.?[ \t,._-]+(?P<d>[0-9OoIl]{{1,2}})(?:st|nd|rd|th)?[ \t,._-]+(?P<y>[0-9OoIl]{{2,4}})"
    ))
    .expect("month day year regex should compile")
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

static EXPIRY_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:due[ \t]*date|payment[ \t]*due(?:[ \t]*date)?|due|pay[ \t]*by|pay[ \t]*before|payable[ \t]*on|on[ \t]*or[ \t]*before|no[ \t]*later[ \t]*than|not[ \t]*later[ \t]*than|deadline|must[ \t]*be[ \t]*paid(?:[ \t]*by|[ \t]*on)?|(?:pay|paid|payable|settle|settled|remit|remitted|send|sent|file|filed|submit|submitted|return|returned|complete|completed|clear|cleared|discharge|discharged|renew|renewed|respond|responded|reply|replied)\b[^\r\n]{0,80}?\b(?:by|before)\b|date[ \t]*of[ \t]*expiry|date[ \t]*of[ \t]*expiration|expiry(?:[ \t]*date)?|expiration(?:[ \t]*date)?|expires?(?:[ \t]*on)?|exp\.?[ \t]*date|valid[ \t]*until|valid[ \t]*thru|valid[ \t]*through|valid[ \t]*til|good[ \t]*until|warranty[ \t]*ends|warranty[ \t]*until|coverage[ \t]*ends|covered[ \t]*until|renewal(?:[ \t]*date)?|renews?|end[ \t]*date|ends[ \t]*on|best[ \t]*before|hanggang|mag-?eexpire|mag-?expire|pag-?expire|takdang[ \t]*petsa|dapat[ \t]*bayaran|bayaran(?:[ \t]*(?:bago|hanggang|sa))?)\b")
        .expect("expiry label regex should compile")
});

static PRINT_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:print[ \t]*date|date[ \t]*printed|printed(?:[ \t]*on)?|generated(?:[ \t]*on)?)\b")
        .expect("print label regex should compile")
});

static ISSUE_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:issue[ \t]*date|date[ \t]*of[ \t]*issue|date[ \t]*issued|issued(?:[ \t]*on)?|invoice[ \t]*date|receipt[ \t]*date|billed[ \t]*on|bill[ \t]*date|statement[ \t]*date|purchase[ \t]*date|date[ \t]*of[ \t]*purchase|bought(?:[ \t]*on)?|purchased(?:[ \t]*on)?|transaction[ \t]*date|date[ \t]*of[ \t]*transaction|sold[ \t]*on|sale[ \t]*date|release[ \t]*date|date[ \t]*of[ \t]*release|filed[ \t]*on|made[ \t]*on|executed[ \t]*on|entered[ \t]*into(?:[ \t]*on)?|dated(?:[ \t]*on)?|petsa(?:[ \t]*ng[ \t]*(?:paglabas|transaksyon|pagbili))?|date)\b")
        .expect("issue label regex should compile")
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DateSource {
    Filename,
    Text,
}

impl DateSource {
    fn rank(self) -> u8 {
        match self {
            DateSource::Filename => 0,
            DateSource::Text => 1,
        }
    }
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
}

struct RawDate {
    date: NaiveDate,
    alt: Option<NaiveDate>,
    ambiguous: bool,
    span: (usize, usize),
}

struct DateRange {
    start: NaiveDate,
    end: NaiveDate,
    span: (usize, usize),
}

static AM_PM_AFTER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:a\.?m\.?|p\.?m\.?)\b").expect("am/pm regex should compile")
});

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
) {
    let context_base: Cow<'_, str> = if source == DateSource::Filename {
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
        if PERIOD_COVER_LABEL_RE.is_match(before.trim_end()) {
            raw.push(RawDate {
                date: range.start,
                alt: None,
                ambiguous: false,
                span: range.span,
            });
            extra_candidates.push(DateCandidate {
                date: range.end,
                alt: None,
                ambiguous: false,
                category: DateCategory::DueExpiry,
                reminder_strength: 2,
                source,
                order: range.span.0,
                has_label_context: true,
            });
        } else {
            raw.push(RawDate {
                date: range.end,
                alt: None,
                ambiguous: false,
                span: range.span,
            });
        }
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
        });
    }

    for caps in DAY_MONTH_YEAR_RE.captures_iter(original) {
        let Some(full) = caps.get(0) else { continue };
        if !boundary_ok(original, full.start(), full.end()) {
            continue;
        }
        let Some(month) = caps
            .name("mon")
            .and_then(|capture| month_number(capture.as_str()))
        else {
            continue;
        };
        let Some(day) = parse_digits(caps.name("d")) else {
            continue;
        };
        let Some(year) = parse_fixed_year(caps.name("y")) else {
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
        });
    }

    for caps in MONTH_DAY_YEAR_RE.captures_iter(original) {
        let Some(full) = caps.get(0) else { continue };
        if !boundary_ok(original, full.start(), full.end()) {
            continue;
        }
        let Some(month) = caps
            .name("mon")
            .and_then(|capture| month_number(capture.as_str()))
        else {
            continue;
        };
        let Some(day) = parse_digits(caps.name("d")) else {
            continue;
        };
        let Some(year) = parse_fixed_year(caps.name("y")) else {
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
        });
    }

    if source == DateSource::Filename {
        for caps in COMPACT_FILENAME_DATE_RE.captures_iter(original) {
            let Some(full) = caps.get(0) else { continue };
            if !boundary_ok(original, full.start(), full.end()) {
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
    classify_date_candidates(&context_base, &kept, source, out);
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

fn valid_date(year: i32, month: u32, day: u32) -> Option<NaiveDate> {
    if !(1900..=2100).contains(&year) {
        return None;
    }
    NaiveDate::from_ymd_opt(year, month, day)
}

fn month_number(name: &str) -> Option<u32> {
    match name.to_ascii_lowercase().as_str() {
        "january" | "jan" | "enero" | "ene" => Some(1),
        "february" | "feb" | "pebrero" | "peb" => Some(2),
        "march" | "mar" | "marso" => Some(3),
        "april" | "apr" | "abril" | "abr" => Some(4),
        "may" | "mayo" => Some(5),
        "june" | "jun" | "hunyo" | "hun" => Some(6),
        "july" | "jul" | "hulyo" | "hul" => Some(7),
        "august" | "aug" | "agosto" | "ago" => Some(8),
        "september" | "sept" | "sep" | "setyembre" | "set" => Some(9),
        "october" | "oct" | "oktubre" | "okt" => Some(10),
        "november" | "nov" | "nobyembre" | "nob" => Some(11),
        "december" | "dec" | "disyembre" | "dis" => Some(12),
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
    if lower == "until"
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
    matches!(
        last.as_str(),
        "amount" | "minimum" | "total" | "balance" | "past"
    )
}

fn labels_in_segment(segment: &str) -> Vec<LabelHit> {
    let patterns: [(&LazyLock<Regex>, DateCategory); 4] = [
        (&BIRTH_LABEL_RE, DateCategory::Birth),
        (&EXPIRY_LABEL_RE, DateCategory::DueExpiry),
        (&PRINT_LABEL_RE, DateCategory::Print),
        (&ISSUE_LABEL_RE, DateCategory::Issue),
    ];
    let mut hits: Vec<(usize, usize, DateCategory, u8)> = Vec::new();
    for (regex, category) in patterns {
        for found in regex.find_iter(segment) {
            if category == DateCategory::DueExpiry && is_money_due(segment, found) {
                continue;
            }
            let strength = if category == DateCategory::DueExpiry {
                expiry_strength(found.as_str())
            } else {
                0
            };
            hits.push((found.start(), found.end(), category, strength));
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
        labels_before.push(labels_in_segment(tail));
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
        });
    }
}

// ---------------------------------------------------------------------------
// Reminders
// ---------------------------------------------------------------------------

static DURATION_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?P<n>one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|isang|isa|dalawang|dalawa|tatlong|tatlo|apat|lima|anim|pito|walo|siyam|sampu|[0-9]{1,3})(?:\s*\(\s*[0-9]{1,2}\s*\))?\s*(?:na\s+)?(?:[- ]\s*)?(?P<unit>months?|buwan|years?|taon|weeks?|linggo|days?|araw)\b")
        .expect("duration regex should compile")
});

static DURATION_ANCHOR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:warranty|warranties|warranted|guarantee|guaranteed|coverage|covers?|covered|valid\s+for|good\s+for|valid|tagal|garantiya)\b")
        .expect("duration anchor regex should compile")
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
        let anchored = DURATION_ANCHOR_RE.is_match(&context) || doc_kind == DocKind::Warranty;
        if !anchored {
            continue;
        }
        let lower = unit_capture.as_str().to_ascii_lowercase();
        if lower.starts_with("month") || lower == "buwan" {
            let months = number;
            if (1..=1200).contains(&months) {
                return Some((DurationUnit::Months, months));
            }
        } else if lower.starts_with("year") || lower == "taon" {
            let months = number.saturating_mul(12);
            if (1..=1200).contains(&months) {
                return Some((DurationUnit::Months, months));
            }
        } else if lower.starts_with("week") || lower == "linggo" {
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
    Regex::new(r"(?im)^[ \t]*(?:merchant|store|shop|vendor|seller|supplier|biller|issuer|issued[ \t]+by|provider|company|landlord|lessor|school|clinic|hospital|laboratory|lab|bank|office|from)[ \t]*[:\-][ \t]*([^\r\n]{1,100})$")
        .expect("store label regex should compile")
});

static ITEM_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)^[ \t]*(?:item|items|description|particulars|product|purchase[ \t]+item|merchandise|binili|subject|re|regarding)(?:[ \t]*[:\-][ \t]*|[ \t]+)([^\r\n]{1,80})$")
        .expect("item label regex should compile")
});

static AGENCY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:department[ \t]+of[ \t]+foreign[ \t]+affairs|land[ \t]+transportation[ \t]+office|philippine[ \t]+statistics[ \t]+authority|professional[ \t]+regulation[ \t]+commission|social[ \t]+security[ \t]+system|pag-?ibig(?:[ \t]+fund)?|philhealth|bureau[ \t]+of[ \t]+internal[ \t]+revenue|commission[ \t]+on[ \t]+elections|city[ \t]+government[ \t]+of[ \t]+[A-Za-z][A-Za-z ]{1,30}|municipality[ \t]+of[ \t]+[A-Za-z][A-Za-z ]{1,30})\b")
        .expect("agency regex should compile")
});

static GENERIC_DOC_TITLE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:(?:official\s+|opisyal\s+na\s+|sales\s+|commercial\s+|billing\s+|cash\s+)?(?:receipt|resibo|invoice|bill)|(?:electricity|electric|power|water|internet|phone|utility|billing)?\s*bill|statement\s+of\s+account|billing\s+statement|credit\s+card\s+statement|warranty(?:\s+(?:card|certificate))?|certificate\s+of\s+warranty|limited\s+warranty|passport|pasaporte|driver['’]?s?\s+licen[cs]e|unified\s+multi-?purpose\s+id|umid|national\s+id|government\s+id|resident\s+pass|philippine\s+identification(?:\s+card)?|philippine\s+id|prescription|reseta|laboratory\s+(?:result|report)|lab\s+(?:result|report)|medical\s+(?:certificate|abstract)|certificate\s+of\s+live\s+birth|certificate\s+of\s+birth|live\s+birth(?:\s+certificate)?|birth\s+certificate|marriage\s+certificate|certificate\s+of\s+marriage|diploma|land\s+title|certificate\s+of\s+title|transfer\s+certificate\s+of\s+title|certificate\s+of\s+registration|registration\s+certificate|(?:admission|acceptance|enrollment|school|scholarship)?\s*letter(?:\s+of\s+.*)?|lease\s+agreement|rental\s+agreement|contract(?:\s+of\s+lease)?|page\s+\d+|republic\s+of\s+the\s+philippines|republika\s+ng\s+pilipinas|republica\s+de\s+filipinas|original|duplicate|customer\s+copy|acknowledg(?:e)?ment\s+receipt|summary|details?|document|documents|paper|scan|file|attachment|untitled|form|(?:final|past\s+due|overdue|rent|payment|urgent|important|reminder|renewal|expiry|disconnection)?\s*(?:notice|reminder|demand)|payslip|pay\s*slip|timesheet|time\s*sheet|boarding\s+pass|(?:gym|membership|loyalty|discount)\s+card|(?:order|purchase)[ \t]*confirmation|purchase[ \t]*order|(?:tax|repair|service|charge|delivery)[ \t]*invoice|(?:sales|delivery)[ \t]*receipt|warranty[ \t]*(?:card|certificate)|certificate[ \t]*of[ \t]*warranty|limited[ \t]*warranty|extended[ \t]*warranty|discharge[ \t]*summary|pathology[ \t]*report|laboratory[ \t]*(?:result|report)|lab[ \t]*(?:result|report)|medical[ \t]*(?:report|certificate|abstract)|barangay[ \t]*clearance|business[ \t]*permit|mayor['’]?s?[ \t]*permit|transcript[ \t]*of[ \t]*records|demand[ \t]*letter|(?:rental|lease)[ \t]*agreement|contract[ \t]*of[ \t]*lease|insurance[ \t]*policy|policy[ \t]*schedule|government[ \t]*notice|notice[ \t]*(?:of[ \t]*assessment)?|tax[ \t]*assessment|statement[ \t]*of[ \t]*account|billing[ \t]*statement|credit[ \t]*card[ \t]*statement|bank[ \t]*statement|account[ \t]*statement)$")
        .expect("generic title regex should compile")
});

static ID_TITLE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:passport|pasaporte|driver['’]?s?\s+licen[cs]e|resident\s+pass|unified\s+multi-?purpose\s+id|umid|national\s+id|government\s+id|philippine\s+identification(?:\s+card)?|philippine\s+id|phil-?id|philsys|philhealth\s+id|pag-?ibig\s+id|sss\s+id|prc\s+id|voter['’]?s?\s+(?:id|card)|postal\s+id|senior\s+citizen\s+id|tin\s+id|identification\s+card|identity\s+card)$")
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
    Regex::new(r"(?i)\b(?:store|shop|mart|hardware|appliances?|pharmacy|clinic|hospital|laboratory|diagnostic|academy|school|university|college|properties|realty|cooperative|electric|water|fiber|internet|telecom|bank|company|corporation|corp\.?|inc\.?|ltd\.?|llc|enterprises?|trading|supplies|supply|services?|restaurant|cafe|bakery|grocer(?:y|ies)|market|tindahan|botika|ospital|residences?|housing|lettings?|holdings?|group|office|department|authority|commission|bureau|supermarkets?|hypermarkets?|minimarts?)\b")
        .expect("store heading regex should compile")
});

static ADDRESS_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*\d+[A-Za-z]?(?:[/-]\d+)?\s+.*\b(?:street|st\.?|road|rd\.?|avenue|ave\.?|lane|drive|dr\.?|boulevard|blvd\.?|highway|hwy\.?)\b.*(?:,|\b(?:city|province|purok|barangay|brgy|blk|block|lot|unit|floor)\b)")
        .expect("address line regex should compile")
});

static SENTENCE_START_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:this|that|these|those|please|dear|if|when|while|we|our|your|you|they|he|she|it|there|here|any|all|not|no)\b")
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
    "or", "per", "the", "to", "via", "with", "vs", "de", "la", "del", "da", "di", "ni", "ng", "sa",
    "mga", "y", "und", "e",
];

const KNOWN_ACRONYMS: &[&str] = &[
    "SSS", "BIR", "IBM", "LTO", "PRC", "DFA", "DTI", "DOH", "DOLE", "TESDA", "CHED", "BSP", "BDO",
    "BPI", "PNB", "PLDT", "SM", "DPWH", "NBI", "NEA", "COA", "BOC", "LRA", "PSA", "NSO", "ID",
    "OR", "CR", "VAT", "TIN",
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
        return true;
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

fn transform_alpha_run(run: &str, is_first: bool, is_last: bool) -> String {
    let lower = run.to_lowercase();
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
    after_apostrophe: bool,
    before_period: bool,
) -> String {
    if after_apostrophe && run.chars().count() == 1 {
        return run.to_lowercase();
    }
    if before_period
        && run.chars().count() <= 3
        && !KNOWN_ACRONYMS
            .iter()
            .any(|acronym| acronym.eq_ignore_ascii_case(run))
    {
        return capitalize_word(&run.to_lowercase());
    }
    transform_alpha_run(run, is_first, is_last)
}

fn title_case_token(token: &str, is_first: bool, is_last: bool) -> String {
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
            after_apostrophe,
            false,
        ));
    }
    out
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
        .map(|(index, token)| title_case_token(token, Some(index) == first, Some(index) == last))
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
    if trimmed.ends_with('.')
        && !(trimmed.ends_with("Inc.")
            || trimmed.ends_with("Corp.")
            || trimmed.ends_with("Co.")
            || trimmed.ends_with("Ltd."))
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

fn clean_store_value(raw: &str, max_chars: usize) -> Option<String> {
    let collapsed = collapse_spaces(raw);
    let trimmed = trim_field_punctuation(&collapsed);
    let scrubbed = scrub_sensitive_numbers(trimmed);
    let collapsed = collapse_spaces(&scrubbed);
    let trimmed = trim_field_punctuation(&collapsed);
    if trimmed.chars().filter(|ch| ch.is_alphabetic()).count() < 2 {
        return None;
    }
    let titled = title_case_heading(trimmed);
    let bounded = truncate_chars(&titled, max_chars);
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
    "electric",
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

fn clean_item_value(raw: &str, max_chars: usize) -> Option<String> {
    let collapsed = collapse_spaces(raw);
    let trimmed = trim_field_punctuation(&collapsed);
    let scrubbed = scrub_sensitive_numbers(trimmed);
    let collapsed = collapse_spaces(&scrubbed);
    let trimmed = trim_field_punctuation(&collapsed);
    if trimmed.is_empty() {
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
    let joined = words.join(" ");
    let bounded = truncate_chars(&joined, max_chars);
    let bounded = bounded
        .trim_end_matches(['.', ',', ';', ':', '-', ' '])
        .trim();
    if bounded.is_empty() || is_generic_document_word(bounded) {
        None
    } else {
        Some(bounded.to_string())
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

fn extract_store(text: &str, doc_kind: DocKind) -> ExtractedField {
    let labeled = collect_labeled_values(text, &STORE_LABEL_RE, clean_store_value, MAX_STORE_CHARS);
    if labeled.value.is_some() {
        return labeled;
    }
    if doc_kind == DocKind::Id {
        if let Some(found) = AGENCY_RE.find(text) {
            if let Some(cleaned) = clean_store_value(found.as_str(), MAX_STORE_CHARS) {
                return ExtractedField {
                    value: Some(cleaned),
                    conflict: false,
                };
            }
        }
        return ExtractedField {
            value: id_heading_store(text),
            conflict: false,
        };
    }
    ExtractedField {
        value: heading_store(text, doc_kind),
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
    let regexes: [&LazyLock<Regex>; 8] = [
        &ISO_DATE_RE,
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
    for line in text.lines().take(32) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.chars().count() > MAX_LINE_CHARS
            || looks_like_sentence(trimmed)
            || line_is_mostly_date(trimmed)
            || ADDRESS_LINE_RE.is_match(trimmed)
            || GENERIC_FIELD_LINE_RE.is_match(trimmed)
            || FIELD_START_RE.is_match(trimmed)
        {
            continue;
        }
        if ID_TITLE_RE.is_match(trimmed) {
            break;
        }
        if GENERIC_DOC_TITLE_RE.is_match(trimmed) {
            continue;
        }
        let was_all_caps = is_all_uppercase_heading(trimmed);
        let Some(cleaned) = clean_store_value(trimmed, MAX_STORE_CHARS) else {
            continue;
        };
        if cleaned.contains(',') || ID_TITLE_RE.is_match(&cleaned) {
            continue;
        }
        if STORE_HEADING_RE.is_match(&cleaned) || was_all_caps {
            return Some(cleaned);
        }
    }
    None
}

fn heading_store(text: &str, doc_kind: DocKind) -> Option<String> {
    let mut title_case_fallback: Option<String> = None;
    let mut non_empty = 0usize;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        non_empty += 1;
        if non_empty > 32 {
            break;
        }
        if trimmed.chars().count() > MAX_LINE_CHARS {
            continue;
        }
        if trimmed.starts_with("Dear ") || trimmed.starts_with("To:") {
            continue;
        }
        if looks_like_sentence(trimmed)
            || line_is_mostly_date(trimmed)
            || ADDRESS_LINE_RE.is_match(trimmed)
        {
            continue;
        }
        if GENERIC_FIELD_LINE_RE.is_match(trimmed) || FIELD_START_RE.is_match(trimmed) {
            continue;
        }
        if GENERIC_DOC_TITLE_RE.is_match(trimmed) {
            continue;
        }
        let was_all_caps = is_all_uppercase_heading(trimmed);
        let Some(cleaned) = clean_store_value(trimmed, MAX_STORE_CHARS) else {
            continue;
        };
        if GENERIC_DOC_TITLE_RE.is_match(&cleaned) {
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
        if doc_kind == DocKind::Unknown {
            if has_keyword {
                return Some(cleaned);
            }
            continue;
        }
        let uppercase_count = cleaned.chars().filter(|ch| ch.is_uppercase()).count();
        let mostly_upper = was_all_caps || uppercase_count * 100 / alpha_count >= 60;
        if has_keyword || mostly_upper {
            return Some(cleaned);
        }
        let first_upper = cleaned
            .chars()
            .next()
            .map(|ch| ch.is_uppercase() || ch.is_numeric())
            .unwrap_or(false);
        if title_case_fallback.is_none()
            && first_upper
            && words <= 6
            && !cleaned.contains(',')
            && !cleaned.contains('.')
            && !cleaned.chars().any(|ch| ch.is_ascii_digit())
        {
            title_case_fallback = Some(cleaned);
        }
    }
    title_case_fallback
}

fn detect_id_item(text: &str) -> &'static str {
    let lower = text.to_ascii_lowercase();
    if lower.contains("resident pass") {
        "resident pass"
    } else if lower.contains("passport") || lower.contains("pasaporte") {
        "passport"
    } else if lower.contains("driver") && lower.contains("licen") {
        "driver's license"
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
    } else if lower.contains("taxpayer") || lower.contains("tin") {
        "TIN ID"
    } else {
        "ID"
    }
}

fn extract_item(text: &str, doc_kind: DocKind) -> ExtractedField {
    let labeled = collect_labeled_values(text, &ITEM_LABEL_RE, clean_item_value, MAX_ITEM_CHARS);
    if labeled.value.is_some() {
        return labeled;
    }
    let lower = text.to_ascii_lowercase();
    let value = match doc_kind {
        DocKind::Receipt => None,
        DocKind::Warranty => None,
        DocKind::Bill => {
            if BILL_ELECTRIC_HINT_RE.is_match(text) {
                Some("electricity".to_string())
            } else if BILL_WATER_HINT_RE.is_match(text) {
                Some("water".to_string())
            } else if BILL_INTERNET_HINT_RE.is_match(text) {
                Some("internet".to_string())
            } else if BILL_PHONE_HINT_RE.is_match(text) {
                Some("phone".to_string())
            } else {
                None
            }
        }
        DocKind::Id => Some(detect_id_item(text).to_string()),
        DocKind::Medical => {
            if lower.contains("prescription") || lower.contains("reseta") {
                Some("prescription".to_string())
            } else if lower.contains("laboratory result")
                || lower.contains("lab result")
                || lower.contains("laboratory report")
                || lower.contains("lab report")
                || lower.contains("blood test")
                || lower.contains("urinalysis")
                || lower.contains("complete blood count")
            {
                Some("lab result".to_string())
            } else if lower.contains("medical certificate") {
                Some("medical certificate".to_string())
            } else {
                None
            }
        }
        DocKind::Letter => {
            if lower.contains("certificate of live birth")
                || lower.contains("certificate of birth")
                || lower.contains("live birth")
                || lower.contains("birth certificate")
            {
                Some("birth certificate".to_string())
            } else if lower.contains("marriage certificate")
                || lower.contains("certificate of marriage")
            {
                Some("marriage certificate".to_string())
            } else if lower.contains("diploma") {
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
            } else if SCHOOL_HINT_RE.is_match(text) {
                Some("school letter".to_string())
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
    match lower.as_str() {
        "pdf" | "jpg" | "jpeg" | "png" | "webp" | "tif" | "tiff" | "heic" => format!(".{lower}"),
        _ => String::new(),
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

pub fn suggest(input: SuggestInput<'_>) -> Suggestion {
    let filename_raw = cap_text(input.filename, MAX_FILENAME_BYTES);
    let text_raw = cap_text(input.text, MAX_TEXT_BYTES);
    let text_fixed = fix_ocr_confusables(text_raw);
    let text_clean = text_fixed.as_ref();

    let (shelf, doc_kind, shelf_doubtful) = match_shelf_rules(text_clean, filename_raw);

    let mut candidates: Vec<DateCandidate> = Vec::new();
    let mut unclear_range = false;
    collect_candidates(
        filename_raw,
        DateSource::Filename,
        input.date_order,
        &mut unclear_range,
        &mut candidates,
    );
    collect_candidates(
        text_clean,
        DateSource::Text,
        input.date_order,
        &mut unclear_range,
        &mut candidates,
    );

    let id_document = doc_kind == DocKind::Id;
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

    if let Some(chosen) = eligible.first() {
        date = chosen.date;
        origin = DateOrigin::Candidate(chosen.category);
        if chosen.ambiguous {
            date_needs_check = true;
            alt_date = chosen.alt;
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

    let reminder = if let Some(explicit) = candidates
        .iter()
        .filter(|candidate| candidate.category == DateCategory::DueExpiry)
        .min_by_key(|candidate| {
            (
                std::cmp::Reverse(candidate.reminder_strength),
                candidate.source.rank(),
                candidate.order,
            )
        }) {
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

    let store_result = extract_store(text_clean, doc_kind);
    let item_result = extract_item(text_clean, doc_kind);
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
