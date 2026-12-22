use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=pdfium-checksums.json");
    println!("cargo:rerun-if-changed=../scripts/fetch-pdfium.mjs");

    let target = env::var("TARGET").expect("Cargo sets TARGET for build scripts");
    let manifest_dir =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("Cargo sets CARGO_MANIFEST_DIR"));
    let script = manifest_dir
        .parent()
        .expect("src-tauri should have a parent")
        .join("scripts")
        .join("fetch-pdfium.mjs");

    let library_name = if target.contains("windows") {
        "pdfium.dll"
    } else {
        "libpdfium.dylib"
    };
    // Rerun when the generated library is missing or changes, so a restored
    // build cache without the gitignored resources folder fetches it again.
    println!("cargo:rerun-if-changed=resources/pdfium/{library_name}");

    let status = Command::new("node")
        .arg(&script)
        .arg("--target")
        .arg(&target)
        .status()
        .unwrap_or_else(|error| {
            panic!(
                "failed to run node to fetch PDFium ({error}). Node.js is required at build time."
            )
        });
    if !status.success() {
        panic!("failed to fetch or verify PDFium for {target}");
    }

    tauri_build::build();
}
