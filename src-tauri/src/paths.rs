//! Safe path components and the Vault folder layout.

use std::fmt;
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

pub const MAX_COMPONENT_CHARS: usize = 120;
pub const MAX_COMPONENT_BYTES: usize = 255;
pub const COLLISION_RESERVE_CHARS: usize = 4;
pub const MAX_PATH_CHARS: usize = 240;
pub const FALLBACK_COMPONENT: &str = "untitled";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ShelfKind {
    Receipts,
    Warranties,
    Bills,
    Ids,
    Medical,
    Important,
}

impl ShelfKind {
    pub const fn folder_name(self) -> &'static str {
        match self {
            ShelfKind::Receipts => "Receipts",
            ShelfKind::Warranties => "Warranties",
            ShelfKind::Bills => "Bills",
            ShelfKind::Ids => "IDs",
            ShelfKind::Medical => "Medical",
            ShelfKind::Important => "Important",
        }
    }

    pub const fn key(self) -> u8 {
        match self {
            ShelfKind::Receipts => 1,
            ShelfKind::Warranties => 2,
            ShelfKind::Bills => 3,
            ShelfKind::Ids => 4,
            ShelfKind::Medical => 5,
            ShelfKind::Important => 6,
        }
    }

    pub fn from_key(key: u8) -> Option<Self> {
        shelves().into_iter().find(|shelf| shelf.key() == key)
    }
}

impl fmt::Display for ShelfKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.folder_name())
    }
}

/// Keys 1-6 map to Receipts, Warranties, Bills, IDs, Medical, Important.
pub fn shelves() -> [ShelfKind; 6] {
    [
        ShelfKind::Receipts,
        ShelfKind::Warranties,
        ShelfKind::Bills,
        ShelfKind::Ids,
        ShelfKind::Medical,
        ShelfKind::Important,
    ]
}

pub fn shelf_dir(vault: impl AsRef<Path>, shelf: ShelfKind) -> PathBuf {
    vault.as_ref().join(shelf.folder_name())
}

/// Decided shelf-first layout: `Vault/<Shelf>/<Year>/`.
pub fn filing_dir(vault: impl AsRef<Path>, shelf: ShelfKind, year: i32) -> PathBuf {
    shelf_dir(vault, shelf).join(year.to_string())
}

/// A shelf/year folder from its validated relative path `Shelf/Year`.
pub(crate) fn filing_dir_for_rel(vault: &Path, rel_path: &str) -> PathBuf {
    rel_path
        .split('/')
        .fold(vault.to_path_buf(), |path, part| path.join(part))
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

fn take_bounded(text: &str, max_units: usize, max_bytes: usize) -> String {
    let mut out = String::new();
    let mut used_units = 0;
    let mut used_bytes = 0;
    for ch in text.chars() {
        let unit_width = ch.len_utf16();
        let byte_width = ch.len_utf8();
        if used_units + unit_width > max_units || used_bytes + byte_width > max_bytes {
            break;
        }
        out.push(ch);
        used_units += unit_width;
        used_bytes += byte_width;
    }
    out
}

fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(index) if index > 0 && index + 1 < name.len() => (&name[..index], &name[index..]),
        _ => (name, ""),
    }
}

pub(crate) fn is_bidi_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
    )
}

pub(crate) fn is_windows_reserved(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end_matches([' ', '.'])
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM0"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT0"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
            | "COM\u{b9}"
            | "COM\u{b2}"
            | "COM\u{b3}"
            | "LPT\u{b9}"
            | "LPT\u{b2}"
            | "LPT\u{b3}"
            | "CONIN$"
            | "CONOUT$"
    )
}

fn sanitize_basic(input: &str) -> String {
    let normalized: String = input.nfc().collect();
    let mut replaced = String::with_capacity(normalized.len());
    for ch in normalized.chars() {
        if is_bidi_control(ch) {
            continue;
        }
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            replaced.push(' ');
        } else {
            replaced.push(ch);
        }
    }
    replaced
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_matches(['.', ' '])
        .to_string()
}

fn truncate_component_to(component: &str, max_units: usize, max_bytes: usize) -> String {
    if max_units == 0 || max_bytes == 0 {
        return String::new();
    }
    if units(component) <= max_units && component.len() <= max_bytes {
        return component.to_string();
    }
    let (stem, ext) = split_extension(component);
    let ext_units = units(ext);
    let ext_bytes = ext.len();
    if !ext.is_empty() && ext_units < max_units && ext_bytes < max_bytes {
        let stem_units = max_units - ext_units;
        let stem_bytes = max_bytes - ext_bytes;
        let mut stem_cut = take_bounded(stem, stem_units, stem_bytes);
        stem_cut = stem_cut.trim_end_matches(' ').to_string();
        if stem_cut.is_empty() {
            stem_cut = take_bounded("_", stem_units, stem_bytes);
        }
        return format!("{stem_cut}{ext}");
    }
    let mut cut = take_bounded(component, max_units, max_bytes);
    cut = cut.trim_end_matches([' ', '.']).to_string();
    if cut.is_empty() {
        cut = take_bounded(FALLBACK_COMPONENT, max_units, max_bytes);
        if cut.is_empty() {
            cut = take_bounded("_", max_units, max_bytes);
        }
    }
    cut
}

/// Sanitizes one filename component for macOS and Windows.
///
/// Removes Unicode bidirectional controls, NFC-normalizes, replaces forbidden
/// characters and controls with spaces, collapses spaces, trims leading dots
/// and trailing dots/spaces, avoids Windows device names (including superscript
/// `COM¹`/`LPT¹` forms and `CONIN$`/`CONOUT$`), and caps the component at 116
/// UTF-16 units and 251 UTF-8 bytes so a collision suffix such as ` (2)` fits
/// inside the 120-character and 255-byte filesystem limits. The extension is
/// kept when it fits. Returns [`FALLBACK_COMPONENT`] when nothing usable remains.
pub fn sanitize_component(input: &str) -> String {
    sanitize_with_limits(
        input,
        MAX_COMPONENT_CHARS - COLLISION_RESERVE_CHARS,
        MAX_COMPONENT_BYTES - COLLISION_RESERVE_CHARS,
    )
}

/// Sanitizes a component without reserving room for a collision suffix. Used
/// for a name that already is the final, numbered name to save.
pub(crate) fn sanitize_full_component(input: &str) -> String {
    sanitize_with_limits(input, MAX_COMPONENT_CHARS, MAX_COMPONENT_BYTES)
}

fn sanitize_with_limits(input: &str, max_units: usize, max_bytes: usize) -> String {
    let basic = sanitize_basic(input);
    let mut name = if basic.is_empty() || basic == "." || basic == ".." {
        FALLBACK_COMPONENT.to_string()
    } else {
        basic
    };
    if is_windows_reserved(&name) {
        name.insert(0, '_');
    }
    let truncated = truncate_component_to(&name, max_units, max_bytes);
    if truncated.is_empty() {
        truncate_component_to(FALLBACK_COMPONENT, max_units, max_bytes)
    } else {
        truncated
    }
}

/// Whether a file name is already a single safe component that fits within
/// the component limits without further shortening. Existing names a person
/// made by hand are allowed as long as this system can hold them.
pub(crate) fn is_valid_exact_component(name: &str) -> bool {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['/', '\\', '\0'])
        || name.eq_ignore_ascii_case(".ligpit")
        || units(name) > MAX_COMPONENT_CHARS
        || name.len() > MAX_COMPONENT_BYTES
    {
        return false;
    }
    if cfg!(windows)
        && (name.contains(':')
            || name.ends_with([' ', '.'])
            || name.chars().any(|ch| ch.is_control())
            || is_windows_reserved(name))
    {
        return false;
    }
    true
}

/// Builds a collision name (`name (2).ext`) inside `max_units` UTF-16 units,
/// the 120-character component cap and the 255-byte component cap. Returns an
/// empty string when the suffix cannot fit at all.
pub fn numbered_component(base: &str, sequence: u64, max_units: usize) -> String {
    let max_units = max_units.min(MAX_COMPONENT_CHARS);
    if sequence <= 1 {
        return truncate_component_to(
            base,
            max_units,
            MAX_COMPONENT_BYTES - COLLISION_RESERVE_CHARS,
        );
    }
    let suffix = format!(" ({sequence})");
    let suffix_units = units(&suffix);
    let suffix_bytes = suffix.len();
    let Some(base_units) = max_units.checked_sub(suffix_units) else {
        return String::new();
    };
    let Some(base_bytes) = MAX_COMPONENT_BYTES.checked_sub(suffix_bytes) else {
        return String::new();
    };
    if base_units == 0 || base_bytes == 0 {
        return String::new();
    }
    let fit = truncate_component_to(base, base_units, base_bytes);
    if fit.is_empty() {
        return String::new();
    }
    let (stem, ext) = split_extension(&fit);
    format!("{stem}{suffix}{ext}")
}

/// Shortens a component by roughly a quarter, keeping its extension, for
/// retrying after a filesystem reports a name that is still too long.
pub(crate) fn shorten_component(component: &str) -> Option<String> {
    let (stem, ext) = split_extension(component);
    if stem.is_empty() {
        return None;
    }
    let target_units = (units(stem) * 3 / 4).max(1);
    let target_bytes = (stem.len() * 3 / 4).max(1);
    let mut cut = take_bounded(stem, target_units, target_bytes);
    cut = cut.trim_end_matches([' ', '.']).to_string();
    if cut.is_empty() || cut.as_str() == stem {
        let mut chars: Vec<char> = stem.chars().collect();
        if chars.len() <= 1 {
            return None;
        }
        chars.pop();
        cut = chars.into_iter().collect();
        cut = cut.trim_end_matches([' ', '.']).to_string();
        if cut.is_empty() {
            return None;
        }
    }
    let shortened = format!("{cut}{ext}");
    if shortened == component || shortened.is_empty() {
        None
    } else {
        Some(shortened)
    }
}

/// Length of a path in UTF-16 code units, matching Windows path accounting.
pub fn path_units(path: &Path) -> usize {
    units(&path.to_string_lossy())
}

/// Makes a file name or relative path safe to show in the window: removes
/// Unicode direction controls and replaces line breaks and other control
/// characters with spaces. The real path on disk is never changed.
pub fn display_safe(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if is_bidi_control(ch) {
            continue;
        }
        if ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}') {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

/// Comparison key for case-insensitive and normalization-insensitive collisions.
pub(crate) fn collision_key(name: &str) -> String {
    if name.is_ascii() {
        return name.trim_end_matches([' ', '.']).to_ascii_lowercase();
    }
    let normalized: String = name.nfc().collect();
    let lowered: String = normalized.to_lowercase();
    let folded: String = lowered.nfc().collect();
    folded.trim_end_matches([' ', '.']).to_string()
}

/// Whether an existing name has the collision key `key`, without allocating a
/// key for the common all-ASCII case.
pub(crate) fn collision_matches(name: &str, key: &str) -> bool {
    if name.is_ascii() && key.is_ascii() {
        name.trim_end_matches([' ', '.']).eq_ignore_ascii_case(key)
    } else {
        collision_key(name) == key
    }
}
