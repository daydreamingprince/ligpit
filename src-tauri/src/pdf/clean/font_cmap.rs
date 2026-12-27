//! Parsing and writing CMap, ToUnicode, and code-space data.

use super::{fail, Res, C};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub(super) struct CMapRange {
    pub low: u32,
    pub high: u32,
    pub width: usize,
    pub cid: u32,
}

#[derive(Clone, Default)]
pub(super) struct CMapData {
    pub codespaces: Vec<(u32, u32, usize)>,
    pub cid_ranges: Vec<CMapRange>,
    pub cid_chars: BTreeMap<Vec<u8>, u32>,
    pub to_unicode: BTreeMap<Vec<u8>, Vec<u8>>,
    pub bf_ranges: Vec<(Vec<u8>, Vec<u8>, Vec<u8>, Option<Vec<Vec<u8>>>)>,
}

impl CMapData {
    pub(super) fn split_codes(&self, bytes: &[u8]) -> Res<Vec<Vec<u8>>> {
        if self.codespaces.is_empty() {
            return fail(C::FontMapping, "CMap has no code space");
        }
        let mut out = Vec::new();
        let mut index = 0usize;
        while index < bytes.len() {
            let mut matched: Option<usize> = None;
            for &(low, high, width) in &self.codespaces {
                if width == 0 || index + width > bytes.len() {
                    continue;
                }
                let mut value = 0u32;
                for &byte in &bytes[index..index + width] {
                    value = (value << 8) | byte as u32;
                }
                if value >= low && value <= high {
                    matched = Some(match matched {
                        Some(prev) if prev >= width => prev,
                        _ => width,
                    });
                }
            }
            let Some(width) = matched else {
                return fail(C::FontMapping, "text code falls outside the CMap code space");
            };
            out.push(bytes[index..index + width].to_vec());
            index += width;
        }
        Ok(out)
    }

    pub(super) fn cid_for_code(&self, code: &[u8]) -> Option<u32> {
        if let Some(cid) = self.cid_chars.get(code) {
            return Some(*cid);
        }
        let value = bytes_to_u32(code)?;
        for range in &self.cid_ranges {
            if range.width == code.len() && value >= range.low && value <= range.high {
                return Some(range.cid + (value - range.low));
            }
        }
        None
    }
}

pub(super) fn bytes_to_u32(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || bytes.len() > 4 {
        return None;
    }
    let mut value = 0u32;
    for &byte in bytes {
        value = (value << 8) | byte as u32;
    }
    Some(value)
}

#[derive(Clone, Debug)]
enum Token {
    Hex(Vec<u8>),
    Int(i64),
    Word(Vec<u8>),
    LBracket,
    RBracket,
}

fn tokenize_cmap(bytes: &[u8]) -> Res<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte.is_ascii_whitespace() || byte == 0 {
            index += 1;
            continue;
        }
        if byte == b'%' {
            while index < bytes.len() && bytes[index] != b'\n' && bytes[index] != b'\r' {
                index += 1;
            }
            continue;
        }
        match byte {
            b'<' => {
                if bytes.get(index + 1) == Some(&b'<') {
                    index += 2;
                    continue;
                }
                index += 1;
                let mut hex = Vec::new();
                while index < bytes.len() && bytes[index] != b'>' {
                    let ch = bytes[index];
                    if !ch.is_ascii_whitespace() {
                        hex.push(ch);
                    }
                    index += 1;
                }
                if index >= bytes.len() {
                    return fail(C::FontMapping, "CMap hex string is not closed");
                }
                index += 1;
                if hex.len() % 2 != 0 || !hex.iter().all(u8::is_ascii_hexdigit) {
                    return fail(C::FontMapping, "CMap hex string is malformed");
                }
                let mut data = Vec::with_capacity(hex.len() / 2);
                for pair in hex.chunks_exact(2) {
                    let text = std::str::from_utf8(pair)
                        .map_err(|_| super::refusal(C::FontMapping, "CMap hex string is malformed"))?;
                    let value = u8::from_str_radix(text, 16)
                        .map_err(|_| super::refusal(C::FontMapping, "CMap hex string is malformed"))?;
                    data.push(value);
                }
                tokens.push(Token::Hex(data));
            }
            b'>' => {
                index += 1;
            }
            b'[' => {
                tokens.push(Token::LBracket);
                index += 1;
            }
            b']' => {
                tokens.push(Token::RBracket);
                index += 1;
            }
            b'(' => {
                index += 1;
                let mut depth = 1usize;
                while index < bytes.len() && depth > 0 {
                    match bytes[index] {
                        b'\\' => {
                            index = (index + 2).min(bytes.len());
                            continue;
                        }
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                    index += 1;
                }
                tokens.push(Token::Word(Vec::new()));
            }
            b'/' | b'{' | b'}' => {
                index += 1;
            }
            b'-' | b'0'..=b'9' => {
                let start = index;
                if byte == b'-' {
                    index += 1;
                }
                while index < bytes.len() && bytes[index].is_ascii_digit() {
                    index += 1;
                }
                let text = std::str::from_utf8(&bytes[start..index])
                    .map_err(|_| super::refusal(C::FontMapping, "CMap number is malformed"))?;
                let value = text
                    .parse::<i64>()
                    .map_err(|_| super::refusal(C::FontMapping, "CMap number is malformed"))?;
                tokens.push(Token::Int(value));
            }
            _ => {
                let start = index;
                while index < bytes.len() {
                    let ch = bytes[index];
                    if ch.is_ascii_whitespace()
                        || matches!(ch, b'<' | b'>' | b'[' | b']' | b'(' | b')' | b'%' | b'/')
                    {
                        break;
                    }
                    index += 1;
                }
                if index == start {
                    return fail(C::FontMapping, "CMap has an unexpected delimiter");
                }
                tokens.push(Token::Word(bytes[start..index].to_vec()));
            }
        }
    }
    Ok(tokens)
}

pub(super) fn parse_cmap(bytes: &[u8]) -> Res<CMapData> {
    let tokens = tokenize_cmap(bytes)?;
    let mut data = CMapData::default();
    let mut index = 0usize;
    while index < tokens.len() {
        let word = match &tokens[index] {
            Token::Word(word) => word.clone(),
            _ => {
                index += 1;
                continue;
            }
        };
        match word.as_slice() {
            b"begincodespacerange" => {
                index += 1;
                let mut pair = Vec::new();
                while index < tokens.len() {
                    match &tokens[index] {
                        Token::Word(end) if end == b"endcodespacerange" => {
                            index += 1;
                            break;
                        }
                        Token::Hex(bytes) => {
                            index += 1;
                            pair.push(bytes.clone());
                            if pair.len() == 2 {
                                if pair[0].len() != pair[1].len()
                                    || pair[0].is_empty()
                                    || pair[0].len() > 4
                                {
                                    return fail(C::FontMapping, "CMap code space range is malformed");
                                }
                                let low = bytes_to_u32(&pair[0]).unwrap();
                                let high = bytes_to_u32(&pair[1]).unwrap();
                                if low > high {
                                    return fail(C::FontMapping, "CMap code space range is reversed");
                                }
                                data.codespaces.push((low, high, pair[0].len()));
                                pair.clear();
                            }
                        }
                        _ => return fail(C::FontMapping, "CMap code space entry is malformed"),
                    }
                }
                if data.codespaces.is_empty() {
                    return fail(C::FontMapping, "CMap code space block is empty");
                }
            }
            b"begincidchar" => {
                index += 1;
                let mut left: Option<Vec<u8>> = None;
                while index < tokens.len() {
                    match &tokens[index] {
                        Token::Word(end) if end == b"endcidchar" => {
                            index += 1;
                            break;
                        }
                        Token::Hex(bytes) => {
                            index += 1;
                            if left.is_none() {
                                left = Some(bytes.clone());
                            } else {
                                return fail(C::FontMapping, "CMap cidchar entry is malformed");
                            }
                        }
                        Token::Int(cid) => {
                            index += 1;
                            let Some(code) = left.take() else {
                                return fail(C::FontMapping, "CMap cidchar lacks a code");
                            };
                            if *cid < 0 || *cid > u32::MAX as i64 {
                                return fail(C::FontMapping, "CMap cid is out of range");
                            }
                            data.cid_chars.insert(code, *cid as u32);
                        }
                        _ => return fail(C::FontMapping, "CMap cidchar entry is malformed"),
                    }
                }
            }
            b"begincidrange" => {
                index += 1;
                let mut pair: Vec<Vec<u8>> = Vec::new();
                while index < tokens.len() {
                    match &tokens[index] {
                        Token::Word(end) if end == b"endcidrange" => {
                            index += 1;
                            break;
                        }
                        Token::Hex(bytes) => {
                            index += 1;
                            pair.push(bytes.clone());
                        }
                        Token::Int(cid) => {
                            index += 1;
                            if pair.len() != 2 || pair[0].len() != pair[1].len() {
                                return fail(C::FontMapping, "CMap cidrange entry is malformed");
                            }
                            if *cid < 0 || *cid > u32::MAX as i64 {
                                return fail(C::FontMapping, "CMap cid is out of range");
                            }
                            let low = bytes_to_u32(&pair[0]).unwrap();
                            let high = bytes_to_u32(&pair[1]).unwrap();
                            if low > high || pair[0].len() > 4 {
                                return fail(C::FontMapping, "CMap cidrange is reversed");
                            }
                            data.cid_ranges.push(CMapRange {
                                low,
                                high,
                                width: pair[0].len(),
                                cid: *cid as u32,
                            });
                            pair.clear();
                        }
                        _ => return fail(C::FontMapping, "CMap cidrange entry is malformed"),
                    }
                }
            }
            b"beginbfchar" => {
                index += 1;
                let mut left: Option<Vec<u8>> = None;
                while index < tokens.len() {
                    match &tokens[index] {
                        Token::Word(end) if end == b"endbfchar" => {
                            index += 1;
                            break;
                        }
                        Token::Hex(bytes) => {
                            index += 1;
                            if let Some(code) = left.take() {
                                data.to_unicode.insert(code, bytes.clone());
                            } else {
                                left = Some(bytes.clone());
                            }
                        }
                        _ => return fail(C::FontMapping, "ToUnicode bfchar entry is malformed"),
                    }
                }
                if left.is_some() {
                    return fail(C::FontMapping, "ToUnicode bfchar entry is incomplete");
                }
            }
            b"beginbfrange" => {
                index += 1;
                while index < tokens.len() {
                    match &tokens[index] {
                        Token::Word(end) if end == b"endbfrange" => {
                            index += 1;
                            break;
                        }
                        Token::Hex(start) => {
                            let start = start.clone();
                            index += 1;
                            let end = match tokens.get(index) {
                                Some(Token::Hex(bytes)) => bytes.clone(),
                                _ => return fail(C::FontMapping, "ToUnicode bfrange lacks an end code"),
                            };
                            index += 1;
                            if start.len() != end.len() || start.is_empty() || start.len() > 4 {
                                return fail(C::FontMapping, "ToUnicode bfrange code widths differ");
                            }
                            let low = bytes_to_u32(&start).unwrap();
                            let high = bytes_to_u32(&end).unwrap();
                            if low > high || high - low > 1_000_000 {
                                return fail(C::FontMapping, "ToUnicode bfrange is out of range");
                            }
                            match tokens.get(index) {
                                Some(Token::Hex(dst)) => {
                                    let dst = dst.clone();
                                    index += 1;
                                    let mut current = dst.clone();
                                    for value in low..=high {
                                        data.to_unicode.insert(int_to_code(value, start.len()), current.clone());
                                        increment_destination(&mut current)?;
                                    }
                                    data.bf_ranges
                                        .push((start, end, dst, None));
                                }
                                Some(Token::LBracket) => {
                                    index += 1;
                                    let mut destinations = Vec::new();
                                    while index < tokens.len() {
                                        match &tokens[index] {
                                            Token::RBracket => {
                                                index += 1;
                                                break;
                                            }
                                            Token::Hex(dst) => {
                                                destinations.push(dst.clone());
                                                index += 1;
                                            }
                                            _ => {
                                                return fail(
                                                    C::FontMapping,
                                                    "ToUnicode bfrange array is malformed",
                                                )
                                            }
                                        }
                                    }
                                    if destinations.len() as u64 != high as u64 - low as u64 + 1 {
                                        return fail(
                                            C::FontMapping,
                                            "ToUnicode bfrange array length differs from its range",
                                        );
                                    }
                                    for (offset, dst) in destinations.iter().enumerate() {
                                        let code = int_to_code(low + offset as u32, start.len());
                                        data.to_unicode.insert(code, dst.clone());
                                    }
                                    data.bf_ranges.push((start, end, Vec::new(), Some(destinations)));
                                }
                                _ => return fail(C::FontMapping, "ToUnicode bfrange lacks a destination"),
                            }
                        }
                        _ => return fail(C::FontMapping, "ToUnicode bfrange entry is malformed"),
                    }
                }
            }
            _ => index += 1,
        }
    }
    Ok(data)
}

fn increment_destination(bytes: &mut Vec<u8>) -> Res<()> {
    if bytes.is_empty() {
        return fail(C::FontMapping, "ToUnicode destination is empty");
    }
    for byte in bytes.iter_mut().rev() {
        let (next, carry) = byte.overflowing_add(1);
        *byte = next;
        if !carry {
            return Ok(());
        }
    }
    fail(C::FontMapping, "ToUnicode bfrange destination overflowed")
}

fn int_to_code(value: u32, width: usize) -> Vec<u8> {
    let mut out = vec![0u8; width];
    for index in 0..width {
        out[width - 1 - index] = ((value >> (index * 8)) & 0xff) as u8;
    }
    out
}

fn hex_string(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() * 2 + 2);
    out.push(b'<');
    for &byte in bytes {
        out.extend_from_slice(format!("{byte:02X}").as_bytes());
    }
    out.push(b'>');
    out
}

pub(super) fn write_to_unicode(entries: &BTreeMap<Vec<u8>, Vec<u8>>) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(
        b"/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
          /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
          /CMapName /Ligpit-UCS def\n/CMapType 2 def\n",
    );
    if entries.is_empty() {
        out.extend_from_slice(b"1 begincodespacerange\n<00> <FF>\nendcodespacerange\n");
    } else {
        let mut ranges: BTreeMap<usize, (u32, u32)> = BTreeMap::new();
        for code in entries.keys() {
            let width = code.len();
            let value = bytes_to_u32(code).unwrap_or(0);
            ranges
                .entry(width)
                .and_modify(|range| {
                    range.0 = range.0.min(value);
                    range.1 = range.1.max(value);
                })
                .or_insert((value, value));
        }
        out.extend_from_slice(format!("{} begincodespacerange\n", ranges.len()).as_bytes());
        for (width, (low, high)) in ranges {
            out.extend_from_slice(&hex_string(&int_to_code(low, width)));
            out.push(b' ');
            out.extend_from_slice(&hex_string(&int_to_code(high, width)));
            out.push(b'\n');
        }
        out.extend_from_slice(b"endcodespacerange\n");
        let items: Vec<(&Vec<u8>, &Vec<u8>)> = entries.iter().collect();
        for chunk in items.chunks(100) {
            out.extend_from_slice(format!("{} beginbfchar\n", chunk.len()).as_bytes());
            for (code, destination) in chunk {
                out.extend_from_slice(&hex_string(code));
                out.push(b' ');
                out.extend_from_slice(&hex_string(destination));
                out.push(b'\n');
            }
            out.extend_from_slice(b"endbfchar\n");
        }
    }
    out.extend_from_slice(
        b"endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n",
    );
    out
}

pub(super) fn write_embedded_cmap(entries: &BTreeMap<Vec<u8>, u32>) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(
        b"/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
          /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> def\n\
          /CMapName /Ligpit-Codes def\n/CMapType 1 def\n",
    );
    if entries.is_empty() {
        out.extend_from_slice(b"1 begincodespacerange\n<00> <FF>\nendcodespacerange\n");
    } else {
        let items: Vec<(&Vec<u8>, &u32)> = entries.iter().collect();
        for chunk in items.chunks(100) {
            out.extend_from_slice(format!("{} begincodespacerange\n", chunk.len()).as_bytes());
            for (code, _) in chunk {
                out.extend_from_slice(&hex_string(code));
                out.push(b' ');
                out.extend_from_slice(&hex_string(code));
                out.push(b'\n');
            }
            out.extend_from_slice(b"endcodespacerange\n");
        }
        for chunk in items.chunks(100) {
            out.extend_from_slice(format!("{} begincidchar\n", chunk.len()).as_bytes());
            for (code, cid) in chunk {
                out.extend_from_slice(&hex_string(code));
                out.extend_from_slice(format!(" {cid}\n").as_bytes());
            }
            out.extend_from_slice(b"endcidchar\n");
        }
    }
    out.extend_from_slice(
        b"endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n",
    );
    out
}

pub(super) fn split_text_with_widths(bytes: &[u8], widths: &[(u32, u32, usize)]) -> Res<Vec<Vec<u8>>> {
    if widths.is_empty() {
        return fail(C::FontMapping, "font has no code space");
    }
    let mut out = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        let mut matched = None;
        for &(low, high, width) in widths {
            if width == 0 || index + width > bytes.len() {
                continue;
            }
            let mut value = 0u32;
            for &byte in &bytes[index..index + width] {
                value = (value << 8) | byte as u32;
            }
            if value >= low && value <= high {
                matched = Some(match matched {
                    Some(prev) if prev >= width => prev,
                    _ => width,
                });
            }
        }
        let Some(width) = matched else {
            return fail(C::FontMapping, "text code falls outside the font code space");
        };
        out.push(bytes[index..index + width].to_vec());
        index += width;
    }
    Ok(out)
}

pub(super) fn identity_codespaces(start: u8) -> Vec<(u32, u32, usize)> {
    let width = if start == 1 { 1 } else { 2 };
    let high = if width == 1 { 0xff } else { 0xffff };
    vec![(0, high, width)]
}

pub(super) fn used_code_set(codes: &BTreeSet<Vec<u8>>) -> BTreeSet<u16> {
    codes
        .iter()
        .filter_map(|code| {
            if code.len() == 1 {
                Some(code[0] as u16)
            } else {
                None
            }
        })
        .collect()
}
