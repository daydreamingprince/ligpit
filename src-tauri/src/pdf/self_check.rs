//! Packaged PDFium self-check.
//!
//! The shipped program runs this before Tauri starts when given a private
//! argument. It loads PDFium only from the packaged app layout, renders one
//! page of a tiny PDF built in memory, prints one line and exits 0, or exits
//! non-zero with one plain reason. It opens no window, Vault or settings and
//! writes no files or network traffic.

use super::{bind_pdfium, packaged_library_path, render_page_with};
use lopdf::{dictionary, Document, Object, Stream};
use std::ffi::OsStr;
use std::path::Path;

/// Private argument that runs the packaged PDFium check instead of the app.
pub const SELF_CHECK_ARG: &str = "--ligpit-pdf-self-check";

/// Runs the packaged PDFium check when the private argument is present.
/// Returns immediately in the normal app process.
pub fn run_if_requested() {
    let mut args = std::env::args_os().skip(1);
    let Some(first) = args.next() else {
        return;
    };
    if first != OsStr::new(SELF_CHECK_ARG) {
        return;
    }
    match run_check() {
        Ok(line) => {
            println!("{line}");
            std::process::exit(0);
        }
        Err(reason) => {
            eprintln!("{}", one_line(&reason));
            std::process::exit(1);
        }
    }
}

fn one_line(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

fn run_check() -> Result<String, String> {
    let executable = std::env::current_exe()
        .map_err(|error| format!("PDF check failed: cannot locate this program: {error}"))?;
    run_check_for_executable(&executable)
}

fn run_check_for_executable(executable: &Path) -> Result<String, String> {
    let library =
        packaged_library_path(executable).map_err(|error| format!("PDF check failed: {error}"))?;
    let pdfium = bind_pdfium(&library).map_err(|error| format!("PDF check failed: {error}"))?;
    let pdf = tiny_pdf();
    let rendered = render_page_with(&pdfium, &pdf, 0, 72)
        .map_err(|error| format!("PDF check failed: {error}"))?;
    let width = rendered.width();
    let height = rendered.height();
    if width != 72 || height != 72 {
        return Err(format!(
            "PDF check failed: expected a 72x72 page, got {width}x{height}"
        ));
    }
    let rgba = rendered.to_rgba8();
    let center = rgba.get_pixel(width / 2, height / 2);
    if center[0] > 64 || center[1] > 64 || center[2] > 64 {
        return Err("PDF check failed: the rendered page was blank".to_string());
    }
    Ok(format!(
        "PDF check passed: bundled PDFium loaded from {} and rendered one 72x72 page",
        library.display()
    ))
}

/// A tiny one-page PDF made in memory: a 72x72 black square.
fn tiny_pdf() -> Vec<u8> {
    let mut document = Document::with_version("1.7");
    let content_id = document.add_object(Stream::new(
        dictionary! {},
        b"0 0 0 rg 0 0 72 72 re f".to_vec(),
    ));
    let page_id = document.add_object(dictionary! {
        "Type" => "Page",
        "MediaBox" => vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(72),
            Object::Integer(72),
        ],
        "Resources" => dictionary! {},
        "Contents" => content_id,
    });
    let pages_id = document.add_object(dictionary! {
        "Type" => "Pages",
        "Kids" => vec![Object::Reference(page_id)],
        "Count" => 1,
    });
    document
        .get_object_mut(page_id)
        .expect("page object")
        .as_dict_mut()
        .expect("page dictionary")
        .set("Parent", pages_id);
    let catalog_id = document.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    document.trailer.set("Root", catalog_id);
    let mut bytes = Vec::new();
    document
        .save_to(&mut bytes)
        .expect("an in-memory PDF should save");
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiny_pdf_is_a_valid_one_page_document() {
        let bytes = tiny_pdf();
        let document = Document::load_mem(&bytes).expect("tiny PDF should load");
        assert_eq!(document.get_pages().len(), 1);
    }
}
