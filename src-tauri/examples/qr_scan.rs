//! Reads invented QR pictures and prints their payloads with the app's own detector.
//! Used only by the browser scan proof to read a screenshot back.

use ligpit_lib::decode::decode_image;
use ligpit_lib::qr_detect::{check_codes, CodeCheck};
use std::path::Path;

fn main() {
    let mut failed = false;
    for arg in std::env::args().skip(1) {
        let path = Path::new(&arg);
        let image = match decode_image(path) {
            Ok(image) => image,
            Err(error) => {
                eprintln!("could not open {arg}: {error}");
                failed = true;
                continue;
            }
        };
        match check_codes(&image) {
            CodeCheck::Codes(codes) => {
                for code in codes {
                    println!("{}", String::from_utf8_lossy(code.payload.expose()));
                }
            }
            CodeCheck::NoCodes => {}
            CodeCheck::CouldNotCheck(error) => {
                eprintln!("could not check {arg}: {error}");
                failed = true;
            }
        }
    }
    if failed {
        std::process::exit(1);
    }
}
