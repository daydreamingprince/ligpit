//! Test helpers for page removal: an independent searcher, renderer and naive remover.
#![allow(dead_code)]

use ligpit_lib::pdf;
use lopdf::{Document, LoadOptions, Object};
use pdfium_render::prelude::*;
use std::sync::{Mutex, MutexGuard, OnceLock};

static SERIAL: Mutex<()> = Mutex::new(());

pub fn serial() -> MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

static PDFIUM: OnceLock<Result<Pdfium, String>> = OnceLock::new();

pub fn pdfium() -> &'static Pdfium {
    let loaded = PDFIUM.get_or_init(|| {
        let path = pdf::library_path().map_err(|error| error.to_string())?;
        let bindings = Pdfium::bind_to_library(&path).map_err(|error| error.to_string())?;
        Ok(Pdfium::new(bindings))
    });
    match loaded {
        Ok(pdfium) => pdfium,
        Err(error) => panic!("bundled PDFium could not be loaded: {error}"),
    }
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

fn search_object_strings(object: &Object, needle: &[u8], found: &mut Vec<&'static str>) {
    match object {
        Object::String(bytes, _) | Object::Name(bytes) => {
            if contains(bytes, needle) && !found.contains(&"string") {
                found.push("string");
            }
        }
        Object::Array(items) => {
            for item in items {
                search_object_strings(item, needle, found);
            }
        }
        Object::Dictionary(dict) => {
            for (key, value) in dict.iter() {
                if contains(key, needle) && !found.contains(&"string") {
                    found.push("string");
                }
                search_object_strings(value, needle, found);
            }
        }
        Object::Stream(stream) => {
            for (key, value) in stream.dict.iter() {
                if contains(key, needle) && !found.contains(&"string") {
                    found.push("string");
                }
                search_object_strings(value, needle, found);
            }
            let decoded = stream
                .decompressed_content()
                .unwrap_or_else(|_| stream.content.clone());
            if contains(&decoded, needle) && !found.contains(&"decompressed-stream") {
                found.push("decompressed-stream");
            }
            if contains(&stream.content, needle) && !found.contains(&"stream-raw") {
                found.push("stream-raw");
            }
        }
        _ => {}
    }
}

fn add_place(found: &mut Vec<&'static str>, place: &'static str) {
    if !found.contains(&place) {
        found.push(place);
    }
}

fn utf16_bytes(text: &str, little_endian: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + text.len() * 2);
    if little_endian {
        out.extend_from_slice(&[0xff, 0xfe]);
    } else {
        out.extend_from_slice(&[0xfe, 0xff]);
    }
    for unit in text.encode_utf16() {
        if little_endian {
            out.extend_from_slice(&unit.to_le_bytes());
        } else {
            out.extend_from_slice(&unit.to_be_bytes());
        }
    }
    out
}

struct MarkerForms {
    utf8: Vec<u8>,
    utf16be: Vec<u8>,
    utf16le: Vec<u8>,
}

impl MarkerForms {
    fn new(marker: &str) -> Self {
        Self {
            utf8: marker.as_bytes().to_vec(),
            utf16be: utf16_bytes(marker, false),
            utf16le: utf16_bytes(marker, true),
        }
    }

    fn contains_plain(&self, bytes: &[u8]) -> bool {
        contains(bytes, &self.utf8)
    }

    fn contains_utf16(&self, bytes: &[u8]) -> bool {
        contains(bytes, &self.utf16be) || contains(bytes, &self.utf16le)
    }

    fn needles(&self) -> Vec<&[u8]> {
        let mut needles: Vec<&[u8]> = vec![&self.utf8];
        needles.push(&self.utf16be);
        needles.push(&self.utf16le);
        needles
    }
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Finds markers written as PDF hex strings like `<52454D...>`, with optional
/// whitespace between the hex digits.
fn contains_hex_string(bytes: &[u8], needles: &[&[u8]]) -> bool {
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'<' && bytes.get(index + 1) != Some(&b'<') {
            let mut digits = Vec::new();
            let mut cursor = index + 1;
            let mut valid = true;
            while cursor < bytes.len() && bytes[cursor] != b'>' {
                let byte = bytes[cursor];
                if !byte.is_ascii_whitespace() {
                    if hex_value(byte).is_none() {
                        valid = false;
                        break;
                    }
                    digits.push(byte);
                }
                cursor += 1;
            }
            if valid && cursor < bytes.len() && bytes[cursor] == b'>' && digits.len() % 2 == 0 {
                let decoded: Vec<u8> = digits
                    .chunks_exact(2)
                    .map(|pair| {
                        (hex_value(pair[0]).unwrap_or(0) << 4) | hex_value(pair[1]).unwrap_or(0)
                    })
                    .collect();
                if needles.iter().any(|needle| contains(&decoded, needle)) {
                    return true;
                }
            }
        }
        index += 1;
    }
    false
}

fn add_text_places(
    found: &mut Vec<&'static str>,
    base: &'static str,
    forms: &MarkerForms,
    bytes: &[u8],
) {
    let plain = forms.contains_plain(bytes);
    let utf16 = forms.contains_utf16(bytes);
    let hex = contains_hex_string(bytes, &forms.needles());
    if plain || utf16 || hex {
        add_place(found, base);
    }
    if utf16 {
        add_place(found, "utf-16");
    }
    if hex {
        add_place(found, "hex-string");
    }
}

/// Searches many markers with one lenient load and one PDFium load.
pub fn marker_places_many(pdf_bytes: &[u8], markers: &[&str]) -> Vec<Vec<&'static str>> {
    let mut found = vec![Vec::new(); markers.len()];
    let forms: Vec<MarkerForms> = markers
        .iter()
        .map(|marker| MarkerForms::new(marker))
        .collect();
    for (index, form) in forms.iter().enumerate() {
        add_text_places(&mut found[index], "raw", form, pdf_bytes);
    }
    if let Ok(doc) = Document::load_mem_with_options(pdf_bytes, lenient()) {
        let mut strings: Vec<Vec<u8>> = Vec::new();
        let mut decoded_streams: Vec<Vec<u8>> = Vec::new();
        let mut raw_streams: Vec<Vec<u8>> = Vec::new();
        fn collect(
            object: &Object,
            strings: &mut Vec<Vec<u8>>,
            decoded_streams: &mut Vec<Vec<u8>>,
            raw_streams: &mut Vec<Vec<u8>>,
        ) {
            match object {
                Object::String(bytes, _) | Object::Name(bytes) => strings.push(bytes.clone()),
                Object::Array(items) => {
                    for item in items {
                        collect(item, strings, decoded_streams, raw_streams);
                    }
                }
                Object::Dictionary(dict) => {
                    for (key, value) in dict.iter() {
                        strings.push(key.clone());
                        collect(value, strings, decoded_streams, raw_streams);
                    }
                }
                Object::Stream(stream) => {
                    for (key, value) in stream.dict.iter() {
                        strings.push(key.clone());
                        collect(value, strings, decoded_streams, raw_streams);
                    }
                    let decoded = stream
                        .decompressed_content()
                        .unwrap_or_else(|_| stream.content.clone());
                    decoded_streams.push(decoded);
                    raw_streams.push(stream.content.clone());
                }
                _ => {}
            }
        }
        for object in doc.objects.values() {
            collect(object, &mut strings, &mut decoded_streams, &mut raw_streams);
        }
        collect(
            &Object::Dictionary(doc.trailer.clone()),
            &mut strings,
            &mut decoded_streams,
            &mut raw_streams,
        );
        for (index, form) in forms.iter().enumerate() {
            if strings
                .iter()
                .any(|bytes| form.contains_plain(bytes) || form.contains_utf16(bytes))
            {
                add_place(&mut found[index], "string");
                if strings.iter().any(|bytes| form.contains_utf16(bytes)) {
                    add_place(&mut found[index], "utf-16");
                }
            }
            if decoded_streams.iter().any(|bytes| {
                form.contains_plain(bytes)
                    || form.contains_utf16(bytes)
                    || contains_hex_string(bytes, &form.needles())
            }) {
                add_place(&mut found[index], "decompressed-stream");
                if decoded_streams
                    .iter()
                    .any(|bytes| form.contains_utf16(bytes))
                {
                    add_place(&mut found[index], "utf-16");
                }
                if decoded_streams
                    .iter()
                    .any(|bytes| contains_hex_string(bytes, &form.needles()))
                {
                    add_place(&mut found[index], "hex-string");
                }
            }
            if raw_streams.iter().any(|bytes| {
                form.contains_plain(bytes)
                    || form.contains_utf16(bytes)
                    || contains_hex_string(bytes, &form.needles())
            }) {
                add_place(&mut found[index], "stream-raw");
                if raw_streams.iter().any(|bytes| form.contains_utf16(bytes)) {
                    add_place(&mut found[index], "utf-16");
                }
                if raw_streams
                    .iter()
                    .any(|bytes| contains_hex_string(bytes, &form.needles()))
                {
                    add_place(&mut found[index], "hex-string");
                }
            }
        }
    }
    {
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
                if texts.contains(marker) {
                    add_place(&mut found[index], "text");
                }
            }
        }
    }
    found
}

/// Searches where a marker appears, using neither the cleaning nor the checking code.
/// Returns labels such as `raw`, `decompressed-stream`, `string` and `text`.
pub fn marker_places(pdf_bytes: &[u8], marker: &str) -> Vec<&'static str> {
    marker_places_many(pdf_bytes, &[marker])
        .pop()
        .unwrap_or_default()
}

pub fn assert_marker_absent(pdf_bytes: &[u8], marker: &str, context: &str) {
    let places = marker_places(pdf_bytes, marker);
    assert!(
        places.is_empty(),
        "{context}: marker {marker} found in {places:?}"
    );
}

pub fn assert_marker_present(pdf_bytes: &[u8], marker: &str, context: &str) {
    let places = marker_places(pdf_bytes, marker);
    assert!(
        !places.is_empty(),
        "{context}: marker {marker} was expected but not found"
    );
}

/// Removes page references from the page tree but leaves every object and
/// resource entry untouched. This is the uncleaned result used to show a leak.
pub fn naive_remove_pages(source: &[u8], keep_zero_based: &[usize]) -> Vec<u8> {
    let mut doc = Document::load_mem_with_options(source, lenient()).expect("naive load");
    let pages = doc.get_pages();
    let root_id = doc
        .catalog()
        .and_then(|catalog| catalog.get(b"Pages"))
        .and_then(Object::as_reference)
        .expect("naive root pages");
    let kids: Vec<Object> = keep_zero_based
        .iter()
        .map(|index| {
            let id = pages
                .get(&((*index + 1) as u32))
                .copied()
                .expect("naive kept page");
            Object::Reference(id)
        })
        .collect();
    let count = kids.len() as i32;
    {
        let root = doc
            .get_object_mut(root_id)
            .and_then(Object::as_dict_mut)
            .expect("naive pages dict");
        root.set("Kids", Object::Array(kids));
        root.set("Count", Object::Integer(i64::from(count)));
    }
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("naive save");
    bytes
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

/// Extracts the page text through PDFium for the blunt comparison and checks.
pub fn pdfium_page_texts(pdf_bytes: &[u8]) -> Vec<String> {
    let _guard = serial();
    let document = pdfium()
        .load_pdf_from_byte_slice(pdf_bytes, None)
        .expect("PDFium opens the document");
    let pages = document.pages();
    let mut out = Vec::new();
    for index in 0..pages.len() {
        let page = pages.get(index).expect("PDFium page");
        out.push(page.text().expect("PDFium text").all());
    }
    out
}

pub fn pdfium_page_count(pdf_bytes: &[u8]) -> usize {
    let _guard = serial();
    let document = pdfium()
        .load_pdf_from_byte_slice(pdf_bytes, None)
        .expect("PDFium opens the document");
    document.pages().len().max(0) as usize
}
