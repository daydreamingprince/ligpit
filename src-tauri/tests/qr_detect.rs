//! Tests for finding QR codes in page pictures and keeping their secrets out
//! of saved readings. Every payload and picture below is invented in test code.

use image::{DynamicImage, GenericImageView, Rgb, RgbImage};
use ligpit_lib::qr_detect::testing as qr_testing;
use ligpit_lib::qr_detect::{check_codes, detect_codes, CodeCheck, DetectError, MAX_CODES};
use qrcode::{types::Color, EcLevel, QrCode};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Invented picture builders
// ---------------------------------------------------------------------------

struct QrBits {
    width: usize,
    colors: Vec<Color>,
}

fn qr_bits(text: &str) -> QrBits {
    let code =
        QrCode::with_error_correction_level(text.as_bytes(), EcLevel::Q).expect("QR encodes");
    QrBits {
        width: code.width(),
        colors: code.to_colors(),
    }
}

fn qr_raw_bits(bytes: &[u8]) -> QrBits {
    let code = QrCode::with_error_correction_level(bytes, EcLevel::M).expect("QR encodes bytes");
    QrBits {
        width: code.width(),
        colors: code.to_colors(),
    }
}

fn draw_qr_bits(
    page: &mut RgbImage,
    bits: &QrBits,
    left: u32,
    top: u32,
    module: u32,
    invert: bool,
) {
    let quiet = 4u32;
    let dark = if invert {
        Rgb([250, 250, 250])
    } else {
        Rgb([10, 10, 10])
    };
    let light = if invert {
        Rgb([5, 5, 5])
    } else {
        Rgb([250, 250, 250])
    };
    let modules = bits.width as u32;
    let total = modules + quiet * 2;
    for my in 0..total {
        for mx in 0..total {
            let color =
                if mx < quiet || my < quiet || mx >= modules + quiet || my >= modules + quiet {
                    light
                } else {
                    let x = (mx - quiet) as usize;
                    let y = (my - quiet) as usize;
                    let module_color = bits.colors[y * bits.width + x];
                    if module_color == Color::Dark {
                        dark
                    } else {
                        light
                    }
                };
            for dy in 0..module {
                for dx in 0..module {
                    let px = left + mx * module + dx;
                    let py = top + my * module + dy;
                    if px < page.width() && py < page.height() {
                        page.put_pixel(px, py, color);
                    }
                }
            }
        }
    }
}

fn qr_size(bits: &QrBits, module: u32) -> u32 {
    (bits.width as u32 + 8) * module
}

fn blank_page(width: u32, height: u32) -> RgbImage {
    RgbImage::from_pixel(width, height, Rgb([250, 250, 250]))
}

fn one_code_page(text: &str, module: u32, invert: bool) -> DynamicImage {
    let bits = qr_bits(text);
    let size = qr_size(&bits, module);
    let mut page = blank_page(size, size);
    draw_qr_bits(&mut page, &bits, 0, 0, module, invert);
    DynamicImage::ImageRgb8(page)
}

fn rotate_nearest(image: &RgbImage, degrees: f32) -> RgbImage {
    let radians = degrees.to_radians();
    let (sin, cos) = radians.sin_cos();
    let width = image.width();
    let height = image.height();
    let (new_width, new_height) = if (degrees as u32).is_multiple_of(180) {
        (width, height)
    } else {
        (
            (width as f32 * cos.abs() + height as f32 * sin.abs()).ceil() as u32,
            (width as f32 * sin.abs() + height as f32 * cos.abs()).ceil() as u32,
        )
    };
    let mut out = RgbImage::from_pixel(new_width, new_height, Rgb([250, 250, 250]));
    let cx = (width as f32 - 1.0) / 2.0;
    let cy = (height as f32 - 1.0) / 2.0;
    let ncx = (new_width as f32 - 1.0) / 2.0;
    let ncy = (new_height as f32 - 1.0) / 2.0;
    for y in 0..new_height {
        for x in 0..new_width {
            let dx = x as f32 - ncx;
            let dy = y as f32 - ncy;
            let sx = dx * cos + dy * sin + cx;
            let sy = -dx * sin + dy * cos + cy;
            let ix = sx.round() as i32;
            let iy = sy.round() as i32;
            if ix >= 0 && iy >= 0 && (ix as u32) < width && (iy as u32) < height {
                out.put_pixel(x, y, *image.get_pixel(ix as u32, iy as u32));
            }
        }
    }
    out
}

fn box_blur(image: &RgbImage, radius: u32) -> RgbImage {
    let width = image.width();
    let height = image.height();
    let mut out = RgbImage::new(width, height);
    let side = (radius * 2 + 1) as i64;
    for y in 0..height {
        for x in 0..width {
            let mut sum = [0i64; 3];
            let mut count = 0i64;
            for dy in -(radius as i64)..=(radius as i64) {
                for dx in -(radius as i64)..=(radius as i64) {
                    let px = x as i64 + dx;
                    let py = y as i64 + dy;
                    if px >= 0 && py >= 0 && px < width as i64 && py < height as i64 {
                        let pixel = image.get_pixel(px as u32, py as u32);
                        for c in 0..3 {
                            sum[c] += pixel[c] as i64;
                        }
                        count += 1;
                    }
                }
            }
            let value = |c: usize| -> u8 {
                if count == 0 {
                    250
                } else {
                    (sum[c] / count) as u8
                }
            };
            out.put_pixel(x, y, Rgb([value(0), value(1), value(2)]));
        }
    }
    let _ = side;
    out
}

fn noise_u8(seed: &mut u64) -> u8 {
    *seed = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    (*seed >> 33) as u8
}

fn noisy_page(width: u32, height: u32, seed: u64) -> RgbImage {
    let mut state = seed;
    RgbImage::from_fn(width, height, |_, _| {
        let value = noise_u8(&mut state);
        Rgb([value, value, value])
    })
}

fn patch_noise(image: &mut RgbImage, seed: u64, amplitude: u8) {
    let mut state = seed;
    for y in 0..image.height() {
        for x in 0..image.width() {
            let pixel = image.get_pixel_mut(x, y);
            let noise = noise_u8(&mut state) % amplitude;
            for c in 0..3 {
                let base = pixel[c] as i32;
                let value = if base > 128 {
                    base - noise as i32
                } else {
                    base + noise as i32
                };
                pixel[c] = value.clamp(0, 255) as u8;
            }
        }
    }
}

fn payloads(codes: &[ligpit_lib::qr_detect::DetectedCode]) -> Vec<Vec<u8>> {
    codes
        .iter()
        .map(|code| code.payload.expose().to_vec())
        .collect()
}

fn bounds(corners: &[[f32; 2]; 4]) -> (f32, f32, f32, f32) {
    let min_x = corners.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min);
    let max_x = corners
        .iter()
        .map(|p| p[0])
        .fold(f32::NEG_INFINITY, f32::max);
    let min_y = corners.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
    let max_y = corners
        .iter()
        .map(|p| p[1])
        .fold(f32::NEG_INFINITY, f32::max);
    (min_x, min_y, max_x, max_y)
}

fn assert_near(actual: f32, expected: f32, tolerance: f32, context: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{context}: {actual} is not within {tolerance} of {expected}"
    );
}

// ---------------------------------------------------------------------------
// Detector cases
// ---------------------------------------------------------------------------

#[test]
fn straight_code_returns_payload_and_four_page_fraction_corners() {
    let text = "https://example.test/straight-invented";
    let bits = qr_bits(text);
    let module = 6;
    let mut page = blank_page(400, 300);
    draw_qr_bits(&mut page, &bits, 100, 50, module, false);
    let codes = detect_codes(&DynamicImage::ImageRgb8(page)).expect("picture accepted");
    assert_eq!(payloads(&codes), vec![text.as_bytes().to_vec()]);
    let (min_x, min_y, max_x, max_y) = bounds(&codes[0].corners);
    let quiet_px = 4 * module;
    let code_px = bits.width as u32 * module;
    let expected_left = (100 + quiet_px) as f32 / 400.0;
    let expected_right = (100 + quiet_px + code_px) as f32 / 400.0;
    let expected_top = (50 + quiet_px) as f32 / 300.0;
    let expected_bottom = (50 + quiet_px + code_px) as f32 / 300.0;
    assert_near(min_x, expected_left, 0.06, "left");
    assert_near(max_x, expected_right, 0.06, "right");
    assert_near(min_y, expected_top, 0.06, "top");
    assert_near(max_y, expected_bottom, 0.06, "bottom");
    for corner in codes[0].corners {
        assert!((0.0..=1.0).contains(&corner[0]), "x fraction {corner:?}");
        assert!((0.0..=1.0).contains(&corner[1]), "y fraction {corner:?}");
    }
}

#[test]
fn quarter_turns_and_small_tilts_are_found() {
    let text = "https://example.test/turned-invented";
    let base = one_code_page(text, 5, false);
    let base = base.to_rgb8();
    for degrees in [90.0f32, 180.0, 270.0] {
        let turned = rotate_nearest(&base, degrees);
        let codes = detect_codes(&DynamicImage::ImageRgb8(turned)).expect("turned picture");
        assert_eq!(
            payloads(&codes),
            vec![text.as_bytes().to_vec()],
            "{degrees} deg"
        );
    }
    for degrees in [4.0f32, -7.0, 12.0] {
        let tilted = rotate_nearest(&base, degrees);
        let codes = detect_codes(&DynamicImage::ImageRgb8(tilted)).expect("tilted picture");
        assert_eq!(
            payloads(&codes),
            vec![text.as_bytes().to_vec()],
            "{degrees} deg"
        );
        let (min_x, min_y, max_x, max_y) = bounds(&codes[0].corners);
        let width = max_x - min_x;
        let height = max_y - min_y;
        assert!(
            width > 0.1 && height > 0.1,
            "{degrees} deg corners inside page"
        );
    }
}

#[test]
fn small_and_large_codes_on_one_page_are_found() {
    let small_text = "tiny-invented";
    let large_text = "large-invented-payload";
    let small_bits = qr_bits(small_text);
    let large_bits = qr_bits(large_text);
    let mut page = blank_page(800, 500);
    draw_qr_bits(&mut page, &small_bits, 20, 20, 2, false);
    draw_qr_bits(&mut page, &large_bits, 250, 80, 10, false);
    let codes = detect_codes(&DynamicImage::ImageRgb8(page)).expect("picture");
    let found = payloads(&codes);
    assert!(
        found.contains(&small_text.as_bytes().to_vec()),
        "small code: {found:?}"
    );
    assert!(
        found.contains(&large_text.as_bytes().to_vec()),
        "large code: {found:?}"
    );

    let mut small_alone = blank_page(400, 300);
    draw_qr_bits(&mut small_alone, &small_bits, 37, 41, 2, false);
    let alone_codes = detect_codes(&DynamicImage::ImageRgb8(small_alone)).expect("small alone");
    assert_eq!(payloads(&alone_codes), vec![small_text.as_bytes().to_vec()]);
}

#[test]
fn several_codes_on_one_page_keep_their_own_corners() {
    let texts = ["first-invented", "second-invented", "third-invented"];
    let mut page = blank_page(900, 600);
    let positions = [(20u32, 30u32), (330, 40), (630, 300)];
    for (text, (left, top)) in texts.iter().zip(positions) {
        let bits = qr_bits(text);
        draw_qr_bits(&mut page, &bits, left, top, 6, false);
    }
    let codes = detect_codes(&DynamicImage::ImageRgb8(page)).expect("picture");
    let found = payloads(&codes);
    assert_eq!(found.len(), texts.len(), "found {found:?}");
    for (text, (left, top)) in texts.iter().zip(positions) {
        let code = codes
            .iter()
            .find(|code| code.payload.expose() == text.as_bytes())
            .unwrap_or_else(|| panic!("missing {text} in {found:?}"));
        let (min_x, min_y, max_x, max_y) = bounds(&code.corners);
        let center_x = (min_x + max_x) / 2.0;
        let center_y = (min_y + max_y) / 2.0;
        let expected_x = (left as f32 + 110.0) / 900.0;
        let expected_y = (top as f32 + 110.0) / 600.0;
        assert_near(center_x, expected_x, 0.08, text);
        assert_near(center_y, expected_y, 0.08, text);
    }
}

#[test]
fn dark_on_light_and_light_on_dark_are_both_found() {
    let text = "https://example.test/inverted-invented";
    for invert in [false, true] {
        let page = one_code_page(text, 5, invert);
        let codes = detect_codes(&page).expect("picture");
        assert_eq!(
            payloads(&codes),
            vec![text.as_bytes().to_vec()],
            "invert={invert}"
        );
    }
}

#[test]
fn raw_bytes_are_kept_and_debug_never_prints_payload() {
    let raw = b"\x00\xffinvented-bytes\x01";
    let bits = qr_raw_bits(raw);
    let size = qr_size(&bits, 6);
    let mut page = blank_page(size, size);
    draw_qr_bits(&mut page, &bits, 0, 0, 6, false);
    let codes = detect_codes(&DynamicImage::ImageRgb8(page)).expect("picture");
    assert_eq!(codes.len(), 1);
    assert_eq!(codes[0].payload.expose(), raw);
    let debug = format!("{:?}", codes[0]);
    assert!(!debug.contains("invented-bytes"), "{debug}");
    assert!(!format!("{:?}", codes[0].payload).contains("invented-bytes"));
    assert!(format!("{:?}", codes[0].payload).contains("hidden"));
}

#[test]
fn blurred_and_half_covered_codes_report_what_is_found_and_missed() {
    let text = "blur-invented";
    let base = one_code_page(text, 5, false).to_rgb8();
    let mild = box_blur(&base, 1);
    let mild_codes = detect_codes(&DynamicImage::ImageRgb8(mild)).expect("mild blur");
    println!("blur radius 1 found {}", mild_codes.len());
    let heavy = box_blur(&base, 4);
    let heavy_codes = detect_codes(&DynamicImage::ImageRgb8(heavy)).expect("heavy blur");
    println!("blur radius 4 found {}", heavy_codes.len());

    let mut covered = base.clone();
    let width = covered.width();
    let height = covered.height();
    for y in height / 2..height {
        for x in 0..width {
            covered.put_pixel(x, y, Rgb([250, 250, 250]));
        }
    }
    let covered_codes = detect_codes(&DynamicImage::ImageRgb8(covered)).expect("covered");
    println!("half covered found {}", covered_codes.len());
    assert!(
        covered_codes.is_empty(),
        "a half covered code should be reported as missed"
    );
}

#[test]
fn photo_like_noise_and_blank_pages_are_safe() {
    let blank = blank_page(640, 480);
    assert!(detect_codes(&DynamicImage::ImageRgb8(blank))
        .expect("blank")
        .is_empty());

    let noise = noisy_page(320, 240, 42);
    let noise_codes = detect_codes(&DynamicImage::ImageRgb8(noise)).expect("noise");
    println!("pure noise found {}", noise_codes.len());
    assert!(noise_codes.is_empty(), "pure noise has no real code");

    let text = "noisy-photo-invented";
    let bits = qr_bits(text);
    let size = qr_size(&bits, 6);
    let mut page = blank_page(size + 120, size + 120);
    draw_qr_bits(&mut page, &bits, 60, 60, 6, false);
    patch_noise(&mut page, 99, 18);
    let found = detect_codes(&DynamicImage::ImageRgb8(page)).expect("noisy photo");
    println!("noisy photo found {}", found.len());
    assert_eq!(payloads(&found), vec![text.as_bytes().to_vec()]);
}

#[test]
fn picture_limits_match_the_reading_limits_and_stop_early() {
    let too_wide = DynamicImage::new_rgb8(20_001, 1);
    assert_eq!(detect_codes(&too_wide), Err(DetectError::TooLarge));
    let too_many_pixels = DynamicImage::new_rgb8(10_000, 10_000);
    assert_eq!(detect_codes(&too_many_pixels), Err(DetectError::TooLarge));

    let mut page = blank_page(1200, 900);
    let mut left = 10;
    let mut top = 10;
    for index in 0..(MAX_CODES + 4) {
        let text = format!("crowd-invented-{index}");
        let bits = qr_bits(&text);
        if left + qr_size(&bits, 2) > 1200 {
            left = 10;
            top += 90;
        }
        draw_qr_bits(&mut page, &bits, left, top, 2, false);
        left += 90;
    }
    // This checks the number of codes, not the speed. A busy computer can hit
    // the time limit, so look again then; it must still finish once.
    let page = DynamicImage::ImageRgb8(page);
    let mut found = detect_codes(&page);
    for _ in 0..9 {
        if found != Err(DetectError::TooSlow) {
            break;
        }
        found = detect_codes(&page);
    }
    match found {
        Ok(codes) => assert!(codes.len() <= MAX_CODES, "at most {MAX_CODES} codes"),
        Err(other) => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn hostile_noise_finishes_within_the_time_limit_without_panicking() {
    let noise = noisy_page(900, 700, 7);
    let started = Instant::now();
    let result = detect_codes(&DynamicImage::ImageRgb8(noise));
    let elapsed = started.elapsed();
    println!("hostile noise detection took {elapsed:?}");
    assert!(
        elapsed <= Duration::from_secs(4),
        "hostile picture took {elapsed:?}"
    );
    assert!(
        result.is_ok() || matches!(result, Err(DetectError::TooSlow) | Err(DetectError::Failed)),
        "hostile picture returned {result:?}"
    );
}

#[test]
fn wifi_secrets_to_remove_are_hidden_and_include_escaped_and_malformed_passwords() {
    use ligpit_lib::qr::secrets_to_remove;

    let plain = secrets_to_remove("WIFI:T:WPA;S:Sample Home;P:Sample Pass 77;;");
    assert_eq!(plain.len(), 1);
    assert_eq!(plain[0].expose(), "Sample Pass 77");
    assert_eq!(format!("{:?}", plain), "[Secret([hidden])]");

    let escaped = secrets_to_remove("WIFI:T:WPA;S:Net;P:pa\\;ss\\\"word;;");
    assert_eq!(escaped.len(), 1);
    assert_eq!(escaped[0].expose(), "pa;ss\"word");

    let malformed = secrets_to_remove("wifi:P:secret-without-ssid");
    assert_eq!(malformed.len(), 1);
    assert_eq!(malformed[0].expose(), "secret-without-ssid");

    let quoted = secrets_to_remove("WIFI:S:Net;T:WPA;P:\"quoted-pass\";;");
    assert!(quoted.iter().any(|secret| secret.expose() == "quoted-pass"));
    assert!(quoted
        .iter()
        .all(|secret| !format!("{secret:?}").contains("quoted-pass")));

    assert!(secrets_to_remove("https://example.test/no-wifi").is_empty());
    assert!(secrets_to_remove(b"WIFI:T:WPA;S:Net;P:secret\xff;;").is_empty());
}

#[test]
fn failed_check_retries_once_on_a_smaller_copy_and_reports_could_not_check() {
    let just_too_wide = DynamicImage::new_rgb8(20_001, 1);
    assert_eq!(check_codes(&just_too_wide), CodeCheck::NoCodes);

    let too_wide_even_halved = DynamicImage::new_rgb8(40_003, 1);
    assert!(matches!(
        check_codes(&too_wide_even_halved),
        CodeCheck::CouldNotCheck(DetectError::TooLarge)
    ));

    qr_testing::fail_size(123, 77, DetectError::TooSlow);
    qr_testing::fail_size(62, 39, DetectError::TooSlow);
    let slow = DynamicImage::new_rgb8(123, 77);
    assert!(matches!(
        check_codes(&slow),
        CodeCheck::CouldNotCheck(DetectError::TooSlow)
    ));
    qr_testing::clear();

    let bits = qr_bits("crash-invented");
    let size = qr_size(&bits, 8);
    let mut page = blank_page(size + 60, size + 60);
    draw_qr_bits(&mut page, &bits, 30, 30, 8, false);
    let image = DynamicImage::ImageRgb8(page);
    let (width, height) = image.dimensions();
    qr_testing::panic_size(width, height);
    qr_testing::panic_size(width.div_ceil(2), height.div_ceil(2));
    assert!(matches!(
        check_codes(&image),
        CodeCheck::CouldNotCheck(DetectError::Failed)
    ));
    qr_testing::clear();
}

#[test]
fn retry_on_a_smaller_copy_can_find_a_code_after_the_first_attempt_fails() {
    let text = "retry-invented";
    let bits = qr_bits(text);
    let size = qr_size(&bits, 10);
    let mut page = blank_page(size + 80, size + 80);
    draw_qr_bits(&mut page, &bits, 40, 40, 10, false);
    let image = DynamicImage::ImageRgb8(page);
    let (width, height) = image.dimensions();
    qr_testing::fail_size(width, height, DetectError::TooSlow);
    match check_codes(&image) {
        CodeCheck::Codes(codes) => {
            assert_eq!(payloads(&codes), vec![text.as_bytes().to_vec()])
        }
        other => panic!("expected the smaller retry to find the code: {other:?}"),
    }
    qr_testing::clear();
}

fn draw_scaled_qr(width: u32, payload: &str, level: EcLevel) -> RgbImage {
    let code = QrCode::with_error_correction_level(payload.as_bytes(), level).expect("QR encodes");
    let modules = code.width();
    let colors = code.to_colors();
    let total = modules as u32 + 8;
    let mut image = RgbImage::from_pixel(width, width, Rgb([250, 250, 250]));
    for y in 0..width {
        let my = ((y as u64 * total as u64) / width as u64) as usize;
        for x in 0..width {
            let mx = ((x as u64 * total as u64) / width as u64) as usize;
            let dark = mx >= 4
                && my >= 4
                && mx < modules + 4
                && my < modules + 4
                && colors[(my - 4) * modules + (mx - 4)] == Color::Dark;
            if dark {
                image.put_pixel(x, y, Rgb([10, 10, 10]));
            }
        }
    }
    image
}

fn draw_finder_only_page() -> RgbImage {
    let mut page = RgbImage::from_pixel(360, 360, Rgb([250, 250, 250]));
    let pattern = [
        [1u8, 1, 1, 1, 1, 1, 1],
        [1, 0, 0, 0, 0, 0, 1],
        [1, 0, 1, 1, 1, 0, 1],
        [1, 0, 1, 1, 1, 0, 1],
        [1, 0, 1, 1, 1, 0, 1],
        [1, 0, 0, 0, 0, 0, 1],
        [1, 1, 1, 1, 1, 1, 1],
    ];
    let module = 6u32;
    let places = [(36u32, 36u32), (278, 36), (36, 278)];
    for (left, top) in places {
        for (row, cells) in pattern.iter().enumerate() {
            for (col, dark) in cells.iter().enumerate() {
                if *dark == 0 {
                    continue;
                }
                for dy in 0..module {
                    for dx in 0..module {
                        page.put_pixel(
                            left + col as u32 * module + dx,
                            top + row as u32 * module + dy,
                            Rgb([10, 10, 10]),
                        );
                    }
                }
            }
        }
    }
    page
}

fn stretch_nearest(image: &RgbImage, factor_x: f32) -> RgbImage {
    let width = ((image.width() as f32 * factor_x).round() as u32).max(1);
    let mut out = RgbImage::new(width, image.height());
    for x in 0..width {
        let sx = (((x as f32 + 0.5) / factor_x - 0.5).round() as i32)
            .clamp(0, image.width() as i32 - 1) as u32;
        for y in 0..image.height() {
            out.put_pixel(x, y, *image.get_pixel(sx, y));
        }
    }
    out
}

#[test]
fn sharp_scaled_codes_at_157_q_and_171_h_are_read() {
    let payload = "https://example.test/invented-matrix-code";
    for (width, level) in [(157u32, EcLevel::Q), (171, EcLevel::H)] {
        let image = draw_scaled_qr(width, payload, level);
        let codes = detect_codes(&DynamicImage::ImageRgb8(image)).expect("picture accepted");
        assert_eq!(
            payloads(&codes),
            vec![payload.as_bytes().to_vec()],
            "width {width} level {level:?}"
        );
    }
}

#[test]
fn wide_finder_limits_keep_a_tilted_wifi_code_read() {
    let payload = "WIFI:T:WPA;S:Sample Home;P:Sample Pass 77;;";
    let bits = qr_bits(payload);
    let size = qr_size(&bits, 5);
    let mut page = blank_page(size, size);
    draw_qr_bits(&mut page, &bits, 0, 0, 5, false);
    let stretched = stretch_nearest(&page, 1.4);
    let check = check_codes(&DynamicImage::ImageRgb8(stretched));
    match check {
        CodeCheck::Codes(codes) => {
            assert_eq!(payloads(&codes), vec![payload.as_bytes().to_vec()]);
        }
        other => panic!("stretched Wi-Fi code should be read: {other:?}"),
    }
}

#[test]
fn marks_seen_but_unreadable_reports_could_not_check() {
    let image = draw_finder_only_page();
    let check = check_codes(&DynamicImage::ImageRgb8(image));
    assert!(
        matches!(check, CodeCheck::CouldNotCheck(_)),
        "three finder marks with no readable code must be could-not-check, got {check:?}"
    );
}

#[test]
fn marks_seen_but_unreadable_checks_each_second_look_and_stays_could_not_check() {
    qr_testing::reset_fallback_looks();
    let image = draw_finder_only_page();
    let check = check_codes(&DynamicImage::ImageRgb8(image));
    assert!(
        matches!(check, CodeCheck::CouldNotCheck(_)),
        "marks with no readable code must stay could-not-check after the second looks: {check:?}"
    );
    assert!(
        qr_testing::blur_looks() >= 1,
        "the light-blur second look must have run"
    );
    assert!(
        qr_testing::scale_looks() >= 1,
        "the other-scale second look must have run"
    );
}
