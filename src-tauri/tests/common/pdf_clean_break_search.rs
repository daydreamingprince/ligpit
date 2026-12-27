//! Independent searcher and renderer for break tests.
//!
//! This module deliberately does not call the engine checker or the older
//! `marker_places*` helper. It has its own PDF tokenizer, content-stream
//! parser, font-code decoder, stream unpacker, and PDFium loader.
#![allow(dead_code)]

use lopdf::{Dictionary, Document, LoadOptions, Object, ObjectId};
use pdfium_render::prelude::{PdfRenderConfig, Pdfium};
use std::collections::BTreeMap;
use std::sync::MutexGuard;

pub fn serial() -> MutexGuard<'static, ()> {
    super::pdf_clean_support::serial()
}

pub fn pdfium() -> &'static Pdfium {
    super::pdf_clean_support::pdfium()
}

fn lenient() -> LoadOptions {
    LoadOptions {
        strict: false,
        max_decompressed_size: None,
        ..LoadOptions::default()
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

fn add(found: &mut Vec<&'static str>, label: &'static str) {
    if !found.contains(&label) {
        found.push(label);
    }
}

#[derive(Clone)]
struct Marker {
    text: Vec<u8>,
    utf16be: Vec<u8>,
    utf16be_bare: Vec<u8>,
    utf16le: Vec<u8>,
    utf16le_bare: Vec<u8>,
}

impl Marker {
    fn new(text: &str) -> Self {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut be = Vec::with_capacity(2 + units.len() * 2);
        let mut le = Vec::with_capacity(2 + units.len() * 2);
        let mut be_bare = Vec::with_capacity(units.len() * 2);
        let mut le_bare = Vec::with_capacity(units.len() * 2);
        be.extend_from_slice(&[0xfe, 0xff]);
        le.extend_from_slice(&[0xff, 0xfe]);
        for unit in units {
            be.extend_from_slice(&unit.to_be_bytes());
            le.extend_from_slice(&unit.to_le_bytes());
            be_bare.extend_from_slice(&unit.to_be_bytes());
            le_bare.extend_from_slice(&unit.to_le_bytes());
        }
        Self {
            text: text.as_bytes().to_vec(),
            utf16be: be,
            utf16be_bare: be_bare,
            utf16le: le,
            utf16le_bare: le_bare,
        }
    }

    fn plain(&self, bytes: &[u8]) -> bool {
        contains(bytes, &self.text)
    }

    fn utf16(&self, bytes: &[u8]) -> bool {
        contains(bytes, &self.utf16be)
            || contains(bytes, &self.utf16be_bare)
            || contains(bytes, &self.utf16le)
            || contains(bytes, &self.utf16le_bare)
    }

    fn any(&self, bytes: &[u8]) -> bool {
        self.plain(bytes) || self.utf16(bytes)
    }
}

fn check_blob(marker: &Marker, bytes: &[u8], base: &'static str, found: &mut Vec<&'static str>) {
    if marker.plain(bytes) {
        add(found, base);
    }
    if marker.utf16(bytes) {
        add(found, base);
        add(found, "utf-16");
    }
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn decode_hex(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut digits = Vec::with_capacity(bytes.len());
    for &byte in bytes {
        if byte.is_ascii_whitespace() {
            continue;
        }
        digits.push(hex_digit(byte)?);
    }
    if digits.len() % 2 == 1 {
        digits.push(0);
    }
    let mut out = Vec::with_capacity(digits.len() / 2);
    for pair in digits.chunks_exact(2) {
        out.push((pair[0] << 4) | pair[1]);
    }
    Some(out)
}

#[derive(Clone, Debug)]
enum Tok {
    Str { bytes: Vec<u8>, escaped: bool },
    Hex(Vec<u8>),
    Name(Vec<u8>),
    Atom(String),
    Array(Vec<Tok>),
    Dict(Vec<(Vec<u8>, Tok)>),
    DictEnd,
}

struct Lexer<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Lexer<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn skip_space(&mut self) {
        loop {
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }
            if self.pos < self.bytes.len() && self.bytes[self.pos] == b'%' {
                while self.pos < self.bytes.len()
                    && self.bytes[self.pos] != b'\n'
                    && self.bytes[self.pos] != b'\r'
                {
                    self.pos += 1;
                }
            } else {
                break;
            }
        }
    }

    fn is_delim(byte: u8) -> bool {
        byte.is_ascii_whitespace()
            || matches!(
                byte,
                b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
            )
    }

    fn literal(&mut self) -> Tok {
        // Current byte is '('.
        self.pos += 1;
        let mut depth = 1usize;
        let mut out = Vec::new();
        let mut escaped = false;
        while self.pos < self.bytes.len() && depth > 0 {
            let byte = self.bytes[self.pos];
            self.pos += 1;
            match byte {
                b'\\' => {
                    escaped = true;
                    if self.pos >= self.bytes.len() {
                        break;
                    }
                    let next = self.bytes[self.pos];
                    self.pos += 1;
                    match next {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'(' => out.push(b'('),
                        b')' => out.push(b')'),
                        b'\\' => out.push(b'\\'),
                        b'\r' => {
                            if self.pos < self.bytes.len() && self.bytes[self.pos] == b'\n' {
                                self.pos += 1;
                            }
                        }
                        b'\n' => {}
                        b'0'..=b'7' => {
                            let mut value = (next - b'0') as u32;
                            for _ in 0..2 {
                                if self.pos < self.bytes.len()
                                    && (b'0'..=b'7').contains(&self.bytes[self.pos])
                                {
                                    value = value * 8 + (self.bytes[self.pos] - b'0') as u32;
                                    self.pos += 1;
                                } else {
                                    break;
                                }
                            }
                            out.push((value & 0xff) as u8);
                        }
                        other => out.push(other),
                    }
                }
                b'(' => {
                    depth += 1;
                    out.push(byte);
                }
                b')' => {
                    depth -= 1;
                    if depth > 0 {
                        out.push(byte);
                    }
                }
                other => out.push(other),
            }
        }
        Tok::Str { bytes: out, escaped }
    }

    fn hex(&mut self) -> Tok {
        self.pos += 1; // '<'
        let start = self.pos;
        while self.pos < self.bytes.len() && self.bytes[self.pos] != b'>' {
            self.pos += 1;
        }
        let raw = &self.bytes[start..self.pos];
        if self.pos < self.bytes.len() {
            self.pos += 1;
        }
        let bytes = decode_hex(raw).unwrap_or_default();
        Tok::Hex(bytes)
    }

    fn name(&mut self) -> Tok {
        self.pos += 1; // '/'
        let mut out = Vec::new();
        while self.pos < self.bytes.len() && !Self::is_delim(self.bytes[self.pos]) {
            let byte = self.bytes[self.pos];
            self.pos += 1;
            if byte == b'#' && self.pos + 1 < self.bytes.len() {
                if let (Some(a), Some(b)) = (
                    hex_digit(self.bytes[self.pos]),
                    hex_digit(self.bytes[self.pos + 1]),
                ) {
                    out.push((a << 4) | b);
                    self.pos += 2;
                    continue;
                }
            }
            out.push(byte);
        }
        Tok::Name(out)
    }

    fn atom(&mut self) -> Tok {
        let start = self.pos;
        while self.pos < self.bytes.len() && !Self::is_delim(self.bytes[self.pos]) {
            self.pos += 1;
        }
        if start == self.pos {
            // Stray delimiter: consume it so the parser always makes progress.
            self.pos += 1;
            return Tok::Atom(String::new());
        }
        Tok::Atom(String::from_utf8_lossy(&self.bytes[start..self.pos]).into_owned())
    }

    fn value(&mut self) -> Option<Tok> {
        self.skip_space();
        if self.pos >= self.bytes.len() {
            return None;
        }
        let byte = self.bytes[self.pos];
        match byte {
            b'(' => Some(self.literal()),
            b'/' => Some(self.name()),
            b'<' => {
                if self.bytes.get(self.pos + 1) == Some(&b'<') {
                    self.pos += 2;
                    let mut items = Vec::new();
                    loop {
                        self.skip_space();
                        if self.pos >= self.bytes.len() {
                            break;
                        }
                        if self.bytes[self.pos] == b'>' && self.bytes.get(self.pos + 1) == Some(&b'>')
                        {
                            self.pos += 2;
                            break;
                        }
                        let key = match self.value() {
                            Some(Tok::Name(name)) => name,
                            Some(Tok::Str { bytes, .. }) => bytes,
                            _ => Vec::new(),
                        };
                        let value = match self.value() {
                            Some(Tok::DictEnd) | None => Tok::Atom(String::new()),
                            Some(other) => other,
                        };
                        items.push((key, value));
                    }
                    Some(Tok::Dict(items))
                } else {
                    Some(self.hex())
                }
            }
            b'[' => {
                self.pos += 1;
                let mut items = Vec::new();
                loop {
                    self.skip_space();
                    if self.pos >= self.bytes.len() {
                        break;
                    }
                    if self.bytes[self.pos] == b']' {
                        self.pos += 1;
                        break;
                    }
                    match self.value() {
                        Some(item) => items.push(item),
                        None => break,
                    }
                }
                Some(Tok::Array(items))
            }
            b'>' => {
                if self.bytes.get(self.pos + 1) == Some(&b'>') {
                    self.pos += 2;
                    Some(Tok::DictEnd)
                } else {
                    self.pos += 1;
                    Some(Tok::Atom(String::new()))
                }
            }
            b']' | b')' | b'{' | b'}' => {
                self.pos += 1;
                Some(Tok::Atom(String::new()))
            }
            _ => Some(self.atom()),
        }
    }
}

fn walk_all_tokens(bytes: &[u8], marker: &Marker, found: &mut Vec<&'static str>) {
    let mut lexer = Lexer::new(bytes);
    while let Some(tok) = lexer.value() {
        walk_token(&tok, marker, found);
    }
}

fn walk_token(tok: &Tok, marker: &Marker, found: &mut Vec<&'static str>) {
    match tok {
        Tok::Str { bytes, escaped } => {
            check_blob(marker, bytes, "content-string", found);
            if *escaped && marker.any(bytes) {
                add(found, "octal-escaped");
            }
        }
        Tok::Hex(bytes) => {
            check_blob(marker, bytes, "hex-string", found);
        }
        Tok::Name(bytes) => {
            check_blob(marker, bytes, "content-name", found);
        }
        Tok::Array(items) => {
            for item in items {
                walk_token(item, marker, found);
            }
        }
        Tok::Dict(items) => {
            for (key, value) in items {
                check_blob(marker, key, "content-name", found);
                walk_token(value, marker, found);
            }
        }
        Tok::Atom(_) | Tok::DictEnd => {}
    }
}

#[derive(Clone, Debug)]
struct TextRun {
    font: Option<Vec<u8>>,
    bytes: Vec<u8>,
    split: bool,
}

fn string_bytes(tok: &Tok) -> Option<&[u8]> {
    match tok {
        Tok::Str { bytes, .. } | Tok::Hex(bytes) => Some(bytes),
        _ => None,
    }
}

/// Parse a content stream independently and collect every string, name, text
/// run, concatenated TJ sequence, and font selector.
fn parse_content(
    bytes: &[u8],
    marker: &Marker,
    found: &mut Vec<&'static str>,
    text_runs: &mut Vec<TextRun>,
) {
    let mut lexer = Lexer::new(bytes);
    let mut operands: Vec<Tok> = Vec::new();
    let mut current_font: Option<Vec<u8>> = None;
    while let Some(tok) = lexer.value() {
        if let Tok::Atom(ref word) = tok {
            let is_operand = word.is_empty()
                || word == "true"
                || word == "false"
                || word == "null"
                || word.parse::<f64>().is_ok()
                || word.starts_with('{')
                || word == "}";
            if is_operand {
                operands.push(tok);
                continue;
            }
            let op = word.as_str();
            match op {
                "Tf" => {
                    current_font = operands.iter().rev().find_map(|item| match item {
                        Tok::Name(name) => Some(name.clone()),
                        _ => None,
                    });
                }
                "Tj" | "'" | "\"" => {
                    for operand in operands.iter().rev() {
                        if let Some(bytes) = string_bytes(operand) {
                            let text = bytes.to_vec();
                            if marker.any(&text) {
                                add(found, "content-text");
                            }
                            text_runs.push(TextRun {
                                font: current_font.clone(),
                                bytes: text,
                                split: false,
                            });
                            break;
                        }
                    }
                }
                "TJ" => {
                    for operand in operands.iter().rev() {
                        if let Tok::Array(items) = operand {
                            let mut joined = Vec::new();
                            let mut any = false;
                            for item in items {
                                if let Some(bytes) = string_bytes(item) {
                                    if marker.any(bytes) {
                                        add(found, "content-text");
                                    }
                                    joined.extend_from_slice(bytes);
                                    any = true;
                                }
                            }
                            if any {
                                if marker.any(&joined) {
                                    add(found, "split-tj");
                                }
                                text_runs.push(TextRun {
                                    font: current_font.clone(),
                                    bytes: joined,
                                    split: true,
                                });
                            }
                            break;
                        }
                    }
                }
                _ => {}
            }
            for operand in &operands {
                walk_token(operand, marker, found);
            }
            operands.clear();
        } else {
            operands.push(tok);
        }
    }
}

#[derive(Default, Clone)]
struct FontDecoder {
    two_byte: bool,
    map: BTreeMap<u32, String>,
}

fn decode_utf16be(bytes: &[u8]) -> String {
    let mut units = Vec::new();
    let mut chunks = bytes.chunks_exact(2);
    for chunk in &mut chunks {
        units.push(u16::from_be_bytes([chunk[0], chunk[1]]));
    }
    let text = String::from_utf16_lossy(&units);
    text.trim_matches('\u{feff}').to_string()
}

fn hex_code(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .fold(0u32, |value, byte| (value << 8) | u32::from(*byte))
}

fn parse_tounicode(bytes: &[u8], decoder: &mut FontDecoder) {
    let mut lexer = Lexer::new(bytes);
    let mut toks = Vec::new();
    while let Some(tok) = lexer.value() {
        toks.push(tok);
    }
    let mut index = 0;
    while index < toks.len() {
        match &toks[index] {
            Tok::Atom(word) if word == "beginbfchar" => {
                index += 1;
                while index < toks.len() {
                    if matches!(&toks[index], Tok::Atom(w) if w == "endbfchar") {
                        index += 1;
                        break;
                    }
                    let Some(Tok::Hex(src)) = toks.get(index) else {
                        index += 1;
                        continue;
                    };
                    let Some(Tok::Hex(dst)) = toks.get(index + 1) else {
                        index += 1;
                        continue;
                    };
                    let code = hex_code(src);
                    if src.len() > 1 {
                        decoder.two_byte = true;
                    }
                    decoder.map.insert(code, decode_utf16be(dst));
                    index += 2;
                }
            }
            Tok::Atom(word) if word == "beginbfrange" => {
                index += 1;
                while index < toks.len() {
                    if matches!(&toks[index], Tok::Atom(w) if w == "endbfrange") {
                        index += 1;
                        break;
                    }
                    let (Some(Tok::Hex(src_lo)), Some(Tok::Hex(src_hi)), Some(dst)) =
                        (toks.get(index), toks.get(index + 1), toks.get(index + 2))
                    else {
                        index += 1;
                        continue;
                    };
                    let lo = hex_code(src_lo);
                    let hi = hex_code(src_hi);
                    if src_lo.len() > 1 {
                        decoder.two_byte = true;
                    }
                    match dst {
                        Tok::Hex(dst) => {
                            let base = hex_code(dst);
                            let width = dst.len();
                            if hi >= lo && hi - lo < 65_536 {
                                for offset in 0..=(hi - lo) {
                                    let mut bytes = Vec::with_capacity(width);
                                    let value = base + offset;
                                    for shift in (0..width).rev() {
                                        bytes.push((value >> (shift * 8)) as u8);
                                    }
                                    decoder.map.insert(lo + offset, decode_utf16be(&bytes));
                                }
                            }
                        }
                        Tok::Array(items) => {
                            for (offset, item) in items.iter().enumerate() {
                                if let Tok::Hex(dst) = item {
                                    decoder.map.insert(lo + offset as u32, decode_utf16be(dst));
                                }
                            }
                        }
                        _ => {}
                    }
                    index += 3;
                }
            }
            _ => index += 1,
        }
    }
}

fn glyph_name_char(name: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(name);
    match text.as_ref() {
        "space" => return Some(" ".to_string()),
        "hyphen" => return Some("-".to_string()),
        "period" => return Some(".".to_string()),
        "comma" => return Some(",".to_string()),
        "colon" => return Some(":".to_string()),
        "slash" => return Some("/".to_string()),
        "underscore" => return Some("_".to_string()),
        "parenleft" => return Some("(".to_string()),
        "parenright" => return Some(")".to_string()),
        "quotesingle" => return Some("'".to_string()),
        "quotedbl" => return Some("\"".to_string()),
        "zero" => return Some("0".to_string()),
        "one" => return Some("1".to_string()),
        "two" => return Some("2".to_string()),
        "three" => return Some("3".to_string()),
        "four" => return Some("4".to_string()),
        "five" => return Some("5".to_string()),
        "six" => return Some("6".to_string()),
        "seven" => return Some("7".to_string()),
        "eight" => return Some("8".to_string()),
        "nine" => return Some("9".to_string()),
        _ => {}
    }
    if let Some(hex) = text.strip_prefix("uni") {
        if hex.len() == 4 {
            if let Ok(value) = u32::from_str_radix(hex, 16) {
                if let Some(ch) = char::from_u32(value) {
                    return Some(ch.to_string());
                }
            }
        }
    }
    if let Some(hex) = text.strip_prefix('u') {
        if hex.len() >= 4 {
            if let Ok(value) = u32::from_str_radix(hex, 16) {
                if let Some(ch) = char::from_u32(value) {
                    return Some(ch.to_string());
                }
            }
        }
    }
    let mut chars = text.chars();
    if let (Some(ch), None) = (chars.next(), chars.next()) {
        if ch.is_ascii_alphanumeric() {
            return Some(ch.to_string());
        }
    }
    None
}

fn font_decoder(doc: &Document, font: &Dictionary) -> FontDecoder {
    let mut decoder = FontDecoder::default();
    let subtype = font
        .get(b"Subtype")
        .ok()
        .and_then(|value| value.as_name().ok())
        .unwrap_or_default();
    decoder.two_byte = subtype == b"Type0";
    if let Ok(tounicode) = font.get(b"ToUnicode") {
        let stream = match tounicode {
            Object::Reference(id) => match doc.get_object(*id) {
                Ok(Object::Stream(stream)) => Some(stream),
                _ => None,
            },
            Object::Stream(stream) => Some(stream),
            _ => None,
        };
        if let Some(stream) = stream {
            if let Ok(bytes) = stream.decompressed_content() {
                parse_tounicode(&bytes, &mut decoder);
            }
        }
    }
    if !decoder.two_byte {
        for byte in 0x20u32..=0x7e {
            decoder
                .map
                .entry(byte)
                .or_insert_with(|| char::from_u32(byte).unwrap().to_string());
        }
        if let Ok(encoding) = font.get(b"Encoding") {
            let resolved = match encoding {
                Object::Reference(id) => doc.get_object(*id).ok(),
                other => Some(other),
            };
            if let Some(Object::Dictionary(enc)) = resolved {
                if let Ok(Object::Array(diffs)) = enc.get(b"Differences") {
                    let mut code = 0u32;
                    for item in diffs {
                        match item {
                            Object::Integer(value) => code = *value as u32,
                            Object::Real(value) => code = *value as u32,
                            Object::Name(name) => {
                                if let Some(text) = glyph_name_char(name) {
                                    decoder.map.insert(code, text);
                                }
                                code += 1;
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }
    decoder
}

fn decode_font(decoder: &FontDecoder, bytes: &[u8]) -> String {
    if decoder.two_byte {
        let mut out = String::new();
        for chunk in bytes.chunks(2) {
            if chunk.len() < 2 {
                break;
            }
            let code = u32::from_be_bytes([0, 0, chunk[0], chunk[1]]);
            if let Some(text) = decoder.map.get(&code) {
                out.push_str(text);
            }
        }
        out
    } else {
        let mut out = String::new();
        for &byte in bytes {
            if let Some(text) = decoder.map.get(&(byte as u32)) {
                out.push_str(text);
            }
        }
        out
    }
}

fn walk_object(
    object: &Object,
    marker: &Marker,
    found: &mut Vec<&'static str>,
    decoded_streams: &mut Vec<(Vec<u8>, &'static str)>,
    content_streams: &mut Vec<Vec<u8>>,
    fonts: &mut Vec<Dictionary>,
) {
    match object {
        Object::String(bytes, _) => check_blob(marker, bytes, "string", found),
        Object::Name(bytes) => check_blob(marker, bytes, "name", found),
        Object::Array(items) => {
            for item in items {
                walk_object(
                    item,
                    marker,
                    found,
                    decoded_streams,
                    content_streams,
                    fonts,
                );
            }
        }
        Object::Dictionary(dict) => {
            if dict
                .get(b"Subtype")
                .ok()
                .and_then(|value| value.as_name().ok())
                .is_some_and(|subtype| {
                    matches!(
                        subtype,
                        b"Type0"
                            | b"Type1"
                            | b"TrueType"
                            | b"Type3"
                            | b"MMType1"
                            | b"CIDFontType0"
                            | b"CIDFontType2"
                    )
                })
            {
                fonts.push(dict.clone());
            }
            for (key, value) in dict.iter() {
                check_blob(marker, key, "key", found);
                walk_object(
                    value,
                    marker,
                    found,
                    decoded_streams,
                    content_streams,
                    fonts,
                );
            }
        }
        Object::Stream(stream) => {
            let kind = if stream.dict.get(b"Subtype").ok().and_then(|v| v.as_name().ok())
                == Some(b"Image".as_slice())
            {
                "image-stream"
            } else if [b"FontFile".as_slice(), b"FontFile2", b"FontFile3"]
                .iter()
                .any(|key| stream.dict.get(key).is_ok())
            {
                "font-file"
            } else if stream.dict.get(b"Type").ok().and_then(|v| v.as_name().ok())
                == Some(b"Metadata".as_slice())
            {
                "metadata-stream"
            } else {
                "stream"
            };
            check_blob(marker, &stream.content, "stream-raw", found);
            if kind != "stream" {
                check_blob(marker, &stream.content, kind, found);
            }
            if let Ok(decoded) = stream.decompressed_content() {
                check_blob(marker, &decoded, "stream-decoded", found);
                if kind != "stream" {
                    check_blob(marker, &decoded, kind, found);
                }
                let is_tounicode = stream
                    .dict
                    .get(b"Type")
                    .ok()
                    .and_then(|v| v.as_name().ok())
                    .is_some_and(|name| name == b"CMap")
                    || stream.dict.get(b"UseCMap").is_ok();
                if is_tounicode {
                    check_blob(marker, &decoded, "font-cmap", found);
                }
                let is_objstm = stream
                    .dict
                    .get(b"Type")
                    .ok()
                    .and_then(|v| v.as_name().ok())
                    .is_some_and(|name| name == b"ObjStm");
                if is_objstm {
                    walk_all_tokens(&decoded, marker, found);
                }
                if kind != "image-stream" {
                    content_streams.push(decoded.clone());
                }
                decoded_streams.push((decoded, kind));
            } else {
                if kind != "image-stream" {
                    content_streams.push(stream.content.clone());
                }
            }
            for (key, value) in stream.dict.iter() {
                check_blob(marker, key, "key", found);
                walk_object(
                    value,
                    marker,
                    found,
                    decoded_streams,
                    content_streams,
                    fonts,
                );
            }
        }
        _ => {}
    }
}

fn scan_raw_tokens(bytes: &[u8], marker: &Marker, found: &mut Vec<&'static str>) {
    let mut pos = 0usize;
    while pos < bytes.len() {
        match bytes[pos] {
            b'(' => {
                let mut depth = 1usize;
                let mut cursor = pos + 1;
                let mut out = Vec::new();
                let mut escaped = false;
                let limit = (pos + 8192).min(bytes.len());
                while cursor < limit && depth > 0 {
                    let byte = bytes[cursor];
                    cursor += 1;
                    match byte {
                        b'\\' => {
                            escaped = true;
                            if cursor >= limit {
                                break;
                            }
                            let next = bytes[cursor];
                            cursor += 1;
                            match next {
                                b'n' => out.push(b'\n'),
                                b'r' => out.push(b'\r'),
                                b't' => out.push(b'\t'),
                                b'0'..=b'7' => {
                                    let mut value = (next - b'0') as u32;
                                    for _ in 0..2 {
                                        if cursor < limit
                                            && (b'0'..=b'7').contains(&bytes[cursor])
                                        {
                                            value = value * 8 + (bytes[cursor] - b'0') as u32;
                                            cursor += 1;
                                        } else {
                                            break;
                                        }
                                    }
                                    out.push((value & 0xff) as u8);
                                }
                                other => out.push(other),
                            }
                        }
                        b'(' => {
                            depth += 1;
                            out.push(byte);
                        }
                        b')' => {
                            depth -= 1;
                            if depth > 0 {
                                out.push(byte);
                            }
                        }
                        other => out.push(other),
                    }
                }
                if depth == 0 {
                    if marker.any(&out) {
                        add(found, "raw-string");
                        if escaped {
                            add(found, "octal-escaped");
                        }
                    }
                }
                pos = cursor.max(pos + 1);
            }
            b'<' if bytes.get(pos + 1) != Some(&b'<') => {
                let start = pos + 1;
                let mut cursor = start;
                let limit = (pos + 16384).min(bytes.len());
                while cursor < limit && bytes[cursor] != b'>' {
                    cursor += 1;
                }
                if cursor < bytes.len() && bytes[cursor] == b'>' {
                    if let Some(decoded) = decode_hex(&bytes[start..cursor]) {
                        if marker.any(&decoded) {
                            add(found, "raw-hex-string");
                        }
                    }
                    pos = cursor + 1;
                } else {
                    pos += 1;
                }
            }
            _ => pos += 1,
        }
    }
}

fn inherited_resources(doc: &Document, page_id: ObjectId) -> Option<Dictionary> {
    let mut current = Some(page_id);
    for _ in 0..64 {
        let id = current?;
        let dict = doc.get_dictionary(id).ok()?;
        if let Ok(value) = dict.get(b"Resources") {
            match value {
                Object::Reference(res_id) => {
                    if let Ok(dict) = doc.get_dictionary(*res_id) {
                        return Some(dict.clone());
                    }
                }
                Object::Dictionary(dict) => return Some(dict.clone()),
                _ => {}
            }
        }
        current = match dict.get(b"Parent") {
            Ok(Object::Reference(parent)) => Some(*parent),
            _ => None,
        };
    }
    None
}

fn collect_decoders(
    doc: &Document,
    marker: &Marker,
    extra_fonts: &[Dictionary],
    found: &mut Vec<&'static str>,
) -> Vec<FontDecoder> {
    let mut decoders = Vec::new();
    let mut add_font = |dict: &Dictionary| {
        let subtype = dict
            .get(b"Subtype")
            .ok()
            .and_then(|value| value.as_name().ok());
        if subtype.is_some_and(|name| {
            matches!(
                name,
                b"Type0"
                    | b"Type1"
                    | b"TrueType"
                    | b"Type3"
                    | b"MMType1"
                    | b"CIDFontType0"
                    | b"CIDFontType2"
            )
        }) {
            let decoder = font_decoder(doc, dict);
            if !decoder.map.is_empty() {
                // Decode every ToUnicode target too, including mappings that
                // are not used by any visible text run.
                for text in decoder.map.values() {
                    if marker.plain(text.as_bytes()) || marker.utf16(text.as_bytes()) {
                        add(found, "font-cmap-target");
                    }
                }
                decoders.push(decoder);
            }
        }
    };
    for object in doc.objects.values() {
        if let Object::Dictionary(dict) = object {
            add_font(dict);
        }
    }
    for dict in extra_fonts {
        add_font(dict);
    }
    decoders
}

fn pdfium_text(pdf_bytes: &[u8], markers: &[Marker], found: &mut [Vec<&'static str>]) {
    let _guard = serial();
    if let Ok(document) = pdfium().load_pdf_from_byte_slice(pdf_bytes, None) {
        let pages = document.pages();
        let mut texts = String::new();
        for index in 0..pages.len() {
            if let Ok(page) = pages.get(index) {
                if let Ok(text) = page.text() {
                    texts.push_str(&text.all());
                    texts.push('\n');
                }
            }
        }
        for (index, marker) in markers.iter().enumerate() {
            if let Ok(text) = std::str::from_utf8(&marker.text) {
                if texts.contains(text) {
                    add(&mut found[index], "pdfium-text");
                }
            }
        }
    }
}

/// Searches several markers in a PDF and returns where each was found.
pub fn places_many(pdf_bytes: &[u8], markers: &[&str]) -> Vec<Vec<&'static str>> {
    let built: Vec<Marker> = markers.iter().map(|marker| Marker::new(marker)).collect();
    let mut found: Vec<Vec<&'static str>> = vec![Vec::new(); markers.len()];

    // Raw bytes: plain UTF-8 and UTF-16 spellings.
    for (index, marker) in built.iter().enumerate() {
        check_blob(marker, pdf_bytes, "raw", &mut found[index]);
        scan_raw_tokens(pdf_bytes, marker, &mut found[index]);
    }

    let doc = Document::load_mem_with_options(pdf_bytes, lenient());
    if let Ok(doc) = doc {
        let mut content_streams_by_marker: Vec<Vec<Vec<u8>>> = vec![Vec::new(); markers.len()];
        let mut text_runs_by_marker: Vec<Vec<TextRun>> = vec![Vec::new(); markers.len()];
        let mut decoders_by_marker: Vec<Vec<FontDecoder>> = vec![Vec::new(); markers.len()];
        for (index, marker) in built.iter().enumerate() {
            let mut decoded_streams = Vec::new();
            let mut content_streams = Vec::new();
            let mut fonts = Vec::new();
            for object in doc.objects.values() {
                walk_object(
                    object,
                    marker,
                    &mut found[index],
                    &mut decoded_streams,
                    &mut content_streams,
                    &mut fonts,
                );
            }
            walk_object(
                &Object::Dictionary(doc.trailer.clone()),
                marker,
                &mut found[index],
                &mut decoded_streams,
                &mut content_streams,
                &mut fonts,
            );
            content_streams_by_marker[index] = content_streams;
            decoders_by_marker[index] =
                collect_decoders(&doc, marker, &fonts, &mut found[index]);
        }
        for (index, marker) in built.iter().enumerate() {
            for stream in &content_streams_by_marker[index] {
                parse_content(
                    stream,
                    marker,
                    &mut found[index],
                    &mut text_runs_by_marker[index],
                );
            }
        }
        // Decode every text run with every font decoder found in the document.
        for (index, marker) in built.iter().enumerate() {
            let decoders = &decoders_by_marker[index];
            if decoders.is_empty() {
                continue;
            }
            for run in &text_runs_by_marker[index] {
                for decoder in decoders {
                    let decoded = decode_font(decoder, &run.bytes);
                    if !decoded.is_empty()
                        && (marker.plain(decoded.as_bytes())
                            || marker.utf16(decoded.as_bytes()))
                    {
                        add(&mut found[index], "font-code");
                        if run.split {
                            add(&mut found[index], "split-tj");
                        }
                    }
                }
            }
        }
        // Explicitly decode page content with the page's own font resources.
        for page_id in doc.get_pages().values() {
            let resources = inherited_resources(&doc, *page_id);
            let font_map: BTreeMap<Vec<u8>, FontDecoder> = resources
                .as_ref()
                .and_then(|res| res.get(b"Font").ok())
                .and_then(|value| match value {
                    Object::Reference(id) => doc.get_dictionary(*id).ok(),
                    Object::Dictionary(dict) => Some(dict),
                    _ => None,
                })
                .map(|fonts| {
                    fonts
                        .iter()
                        .filter_map(|(name, value)| {
                            let dict: &Dictionary = match value {
                                Object::Reference(id) => doc.get_dictionary(*id).ok()?,
                                Object::Dictionary(dict) => dict,
                                _ => return None,
                            };
                            Some((name.clone(), font_decoder(&doc, dict)))
                        })
                        .collect()
                })
                .unwrap_or_default();
            if font_map.is_empty() {
                continue;
            }
            let page = match doc.get_dictionary(*page_id) {
                Ok(dict) => dict,
                Err(_) => continue,
            };
            let mut parts = Vec::new();
            if let Ok(contents) = page.get(b"Contents") {
                match contents {
                    Object::Reference(id) => {
                        if let Ok(Object::Stream(stream)) = doc.get_object(*id) {
                            if let Ok(bytes) = stream.decompressed_content() {
                                parts.push(bytes);
                            }
                        }
                    }
                    Object::Array(items) => {
                        for item in items {
                            if let Object::Reference(id) = item {
                                if let Ok(Object::Stream(stream)) = doc.get_object(*id) {
                                    if let Ok(bytes) = stream.decompressed_content() {
                                        parts.push(bytes);
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            for part in parts {
                for (index, marker) in built.iter().enumerate() {
                    let mut runs = Vec::new();
                    parse_content(&part, marker, &mut found[index], &mut runs);
                    for run in runs {
                        if let Some(font) = &run.font {
                            if let Some(decoder) = font_map.get(font) {
                                let decoded = decode_font(decoder, &run.bytes);
                                if marker.plain(decoded.as_bytes())
                                    || marker.utf16(decoded.as_bytes())
                                {
                                    add(&mut found[index], "font-code");
                                    if run.split {
                                        add(&mut found[index], "split-tj");
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    pdfium_text(pdf_bytes, &built, &mut found);
    for places in &mut found {
        places.sort();
        places.dedup();
    }
    found
}

pub fn places(pdf_bytes: &[u8], marker: &str) -> Vec<&'static str> {
    places_many(pdf_bytes, &[marker])
        .pop()
        .unwrap_or_default()
}

pub fn assert_absent(pdf_bytes: &[u8], markers: &[&str], context: &str) {
    let results = places_many(pdf_bytes, markers);
    for (marker, places) in markers.iter().zip(results) {
        assert!(
            places.is_empty(),
            "{context}: removed marker {marker} found by independent search in {places:?}"
        );
    }
}

pub fn assert_present(pdf_bytes: &[u8], markers: &[&str], context: &str) {
    let results = places_many(pdf_bytes, markers);
    for (marker, places) in markers.iter().zip(results) {
        assert!(
            !places.is_empty(),
            "{context}: kept marker {marker} not found by independent search"
        );
    }
}

pub fn render_page_rgba_width(
    pdf_bytes: &[u8],
    page_index: usize,
    width: i32,
) -> (u32, u32, Vec<u8>) {
    let _guard = serial();
    let document = pdfium()
        .load_pdf_from_byte_slice(pdf_bytes, None)
        .expect("PDFium opens the document");
    let page = document
        .pages()
        .get(page_index as i32)
        .expect("PDFium opens the page");
    let config = PdfRenderConfig::new().set_target_width(width);
    let bitmap = page
        .render_with_config(&config)
        .expect("PDFium renders the page");
    let image = bitmap.as_image().expect("bitmap becomes an image");
    let rgba = image.to_rgba8();
    (rgba.width(), rgba.height(), rgba.into_raw())
}

pub fn render_page_rgba(pdf_bytes: &[u8], page_index: usize) -> (u32, u32, Vec<u8>) {
    render_page_rgba_width(pdf_bytes, page_index, 180)
}

/// Draws every kept page before and after and requires identical pixels.
pub fn assert_kept_pages_render_same(
    source: &[u8],
    keep_zero_based: &[usize],
    output: &[u8],
    label: &str,
) {
    for (new_index, &old_index) in keep_zero_based.iter().enumerate() {
        let before = render_page_rgba(source, old_index);
        let after = render_page_rgba(output, new_index);
        assert_eq!(
            before.0, after.0,
            "{label}: page {new_index} width changed from {} to {}",
            before.0, after.0
        );
        assert_eq!(
            before.1, after.1,
            "{label}: page {new_index} height changed from {} to {}",
            before.1, after.1
        );
        let differing = before
            .2
            .iter()
            .zip(after.2.iter())
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(
            differing, 0,
            "{label}: page {new_index} has {differing} differing pixel bytes"
        );
    }
}

pub fn strict_load(pdf_bytes: &[u8]) -> Document {
    Document::load_mem_with_options(
        pdf_bytes,
        LoadOptions {
            strict: true,
            ..LoadOptions::default()
        },
    )
    .expect("strict load of finished PDF")
}
