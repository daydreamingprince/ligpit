//! Invented picture test set for deciding whether a picture is mainly a QR code.
//! Every label, account, payload and picture here is invented in test code.
//! The set is split into a choose half and an untouched report half.

mod common;

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::qr;
use qrcode::types::Color;
use qrcode::{EcLevel, QrCode};
use std::collections::BTreeMap;
use std::fs;
use std::io::Cursor;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Half {
    Choose,
    Report,
}

impl Half {
    fn label(self) -> &'static str {
        match self {
            Half::Choose => "choose",
            Half::Report => "report",
        }
    }
}

struct Case {
    name: String,
    category: &'static str,
    is_code: bool,
    half: Half,
    image: RgbImage,
}

// ---------------------------------------------------------------------------
// Tiny invented 3x5 font, shapes, QR drawing
// ---------------------------------------------------------------------------

fn glyph(ch: char) -> [u8; 5] {
    match ch.to_ascii_uppercase() {
        'A' => [0b010, 0b101, 0b111, 0b101, 0b101],
        'B' => [0b110, 0b101, 0b110, 0b101, 0b110],
        'C' => [0b011, 0b100, 0b100, 0b100, 0b011],
        'D' => [0b110, 0b101, 0b101, 0b101, 0b110],
        'E' => [0b111, 0b100, 0b110, 0b100, 0b111],
        'F' => [0b111, 0b100, 0b110, 0b100, 0b100],
        'G' => [0b011, 0b100, 0b101, 0b101, 0b011],
        'H' => [0b101, 0b101, 0b111, 0b101, 0b101],
        'I' => [0b111, 0b010, 0b010, 0b010, 0b111],
        'J' => [0b001, 0b001, 0b001, 0b101, 0b010],
        'K' => [0b101, 0b101, 0b110, 0b101, 0b101],
        'L' => [0b100, 0b100, 0b100, 0b100, 0b111],
        'M' => [0b101, 0b111, 0b111, 0b101, 0b101],
        'N' => [0b101, 0b111, 0b111, 0b111, 0b101],
        'O' => [0b010, 0b101, 0b101, 0b101, 0b010],
        'P' => [0b110, 0b101, 0b110, 0b100, 0b100],
        'Q' => [0b010, 0b101, 0b101, 0b111, 0b011],
        'R' => [0b110, 0b101, 0b110, 0b101, 0b101],
        'S' => [0b011, 0b100, 0b010, 0b001, 0b110],
        'T' => [0b111, 0b010, 0b010, 0b010, 0b010],
        'U' => [0b101, 0b101, 0b101, 0b101, 0b111],
        'V' => [0b101, 0b101, 0b101, 0b101, 0b010],
        'W' => [0b101, 0b101, 0b111, 0b111, 0b101],
        'X' => [0b101, 0b101, 0b010, 0b101, 0b101],
        'Y' => [0b101, 0b101, 0b010, 0b010, 0b010],
        'Z' => [0b111, 0b001, 0b010, 0b100, 0b111],
        '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        '2' => [0b110, 0b001, 0b010, 0b100, 0b111],
        '3' => [0b110, 0b001, 0b010, 0b001, 0b110],
        '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        '5' => [0b111, 0b100, 0b110, 0b001, 0b110],
        '6' => [0b011, 0b100, 0b111, 0b101, 0b111],
        '7' => [0b111, 0b001, 0b010, 0b010, 0b010],
        '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        '9' => [0b111, 0b101, 0b111, 0b001, 0b110],
        '.' => [0b000, 0b000, 0b000, 0b000, 0b010],
        ',' => [0b000, 0b000, 0b000, 0b010, 0b100],
        '-' => [0b000, 0b000, 0b111, 0b000, 0b000],
        '_' => [0b000, 0b000, 0b000, 0b000, 0b111],
        '/' => [0b001, 0b001, 0b010, 0b100, 0b100],
        ':' => [0b000, 0b010, 0b000, 0b010, 0b000],
        '$' => [0b011, 0b110, 0b011, 0b110, 0b010],
        '*' => [0b101, 0b010, 0b111, 0b010, 0b101],
        '#' => [0b101, 0b111, 0b101, 0b111, 0b101],
        '&' => [0b010, 0b101, 0b010, 0b101, 0b011],
        '(' => [0b001, 0b010, 0b010, 0b010, 0b001],
        ')' => [0b100, 0b010, 0b010, 0b010, 0b100],
        '+' => [0b000, 0b010, 0b111, 0b010, 0b000],
        '=' => [0b000, 0b111, 0b000, 0b111, 0b000],
        _ => [0b000; 5],
    }
}

fn fill_rect(image: &mut RgbImage, x: u32, y: u32, width: u32, height: u32, color: Rgb<u8>) {
    let x1 = (x.saturating_add(width)).min(image.width());
    let y1 = (y.saturating_add(height)).min(image.height());
    for py in y.min(image.height())..y1 {
        for px in x.min(image.width())..x1 {
            image.put_pixel(px, py, color);
        }
    }
}

fn fill_circle(image: &mut RgbImage, cx: i32, cy: i32, radius: i32, color: Rgb<u8>) {
    let r2 = radius * radius;
    for y in (cy - radius).max(0)..(cy + radius + 1).min(image.height() as i32) {
        for x in (cx - radius).max(0)..(cx + radius + 1).min(image.width() as i32) {
            let dx = x - cx;
            let dy = y - cy;
            if dx * dx + dy * dy <= r2 {
                image.put_pixel(x as u32, y as u32, color);
            }
        }
    }
}

fn draw_text(image: &mut RgbImage, x: u32, y: u32, text: &str, scale: u32, color: Rgb<u8>) -> u32 {
    let mut cursor = x;
    let step = scale.max(1);
    for ch in text.chars() {
        if ch == ' ' {
            cursor = cursor.saturating_add(step * 4);
            continue;
        }
        let bits = glyph(ch);
        for (row, line) in bits.iter().enumerate() {
            for col in 0..3u32 {
                if line & (1 << (2 - col)) != 0 {
                    fill_rect(
                        image,
                        cursor + col * step,
                        y + row as u32 * step,
                        step,
                        step,
                        color,
                    );
                }
            }
        }
        cursor = cursor.saturating_add(step * 4);
    }
    cursor.saturating_sub(x)
}

fn draw_lines<S: AsRef<str>>(
    image: &mut RgbImage,
    x: u32,
    y_start: u32,
    line_height: u32,
    scale: u32,
    color: Rgb<u8>,
    lines: &[S],
) -> u32 {
    let mut y = y_start;
    for line in lines {
        if y + scale * 5 >= image.height() {
            break;
        }
        draw_text(image, x, y, line.as_ref(), scale, color);
        y += line_height;
    }
    y
}

#[allow(clippy::too_many_arguments)]
fn draw_qr_colored(
    image: &mut RgbImage,
    payload: &str,
    module: u32,
    left: u32,
    top: u32,
    dark: Rgb<u8>,
    light: Rgb<u8>,
    quiet: i32,
) -> u32 {
    let code = QrCode::with_error_correction_level(payload.as_bytes(), EcLevel::Q)
        .expect("invented payload fits a QR code");
    let colors = code.to_colors();
    let modules = code.width() as i32;
    let total = modules + quiet * 2;
    let side = total as u32 * module;
    for my in 0..total {
        for mx in 0..total {
            let color =
                if mx < quiet || my < quiet || mx >= modules + quiet || my >= modules + quiet {
                    light
                } else {
                    let x = (mx - quiet) as usize;
                    let y = (my - quiet) as usize;
                    if colors[y * code.width() + x] == Color::Dark {
                        dark
                    } else {
                        light
                    }
                };
            let px0 = left + mx as u32 * module;
            let py0 = top + my as u32 * module;
            fill_rect(image, px0, py0, module, module, color);
        }
    }
    side
}

fn qr_side(payload: &str, module: u32) -> u32 {
    let code = QrCode::with_error_correction_level(payload.as_bytes(), EcLevel::Q)
        .expect("invented payload fits a QR code");
    (code.width() as u32 + 8) * module
}

fn centered_qr(
    image: &mut RgbImage,
    payload: &str,
    module: u32,
    dark: Rgb<u8>,
    light: Rgb<u8>,
    top_fraction: f32,
) -> (u32, u32, u32) {
    let side = qr_side(payload, module);
    let left = image.width().saturating_sub(side) / 2;
    let top =
        ((image.height() as f32 * top_fraction) as u32).min(image.height().saturating_sub(side));
    draw_qr_colored(image, payload, module, left, top, dark, light, 4);
    (left, top, side)
}

// ---------------------------------------------------------------------------
// Invented payloads
// ---------------------------------------------------------------------------

fn tlv(tag: &str, value: &str) -> String {
    format!("{tag}{:02}{value}", value.len())
}

fn crc16(bytes: &[u8]) -> u16 {
    let mut crc = 0xffffu16;
    for byte in bytes {
        crc ^= u16::from(*byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn payment_payload(account: &str, name: &str) -> String {
    let mut body = String::new();
    body.push_str(&tlv("00", "01"));
    body.push_str(&tlv("01", "12"));
    body.push_str(&tlv(
        "26",
        &format!("{}{}", tlv("00", "com.example.pay"), tlv("01", account)),
    ));
    body.push_str(&tlv("52", "5999"));
    body.push_str(&tlv("53", "608"));
    body.push_str(&tlv("54", "83.25"));
    body.push_str(&tlv("58", "PH"));
    body.push_str(&tlv("59", name));
    body.push_str(&tlv("60", "Invented City"));
    let with_header = format!("{body}6304");
    format!("{with_header}{:04X}", crc16(with_header.as_bytes()))
}

fn wifi_payload(net: &str, password: &str) -> String {
    format!("WIFI:T:WPA;S:{net};P:{password};H:false;;")
}

fn link_payload(i: usize) -> String {
    format!("https://example.test/invented-code-{i}")
}

fn contact_payload(name: &str, org: &str, phone: &str) -> String {
    let email = format!("person{}@example.test", phone.len());
    format!("BEGIN:VCARD\nVERSION:3.0\nFN:{name}\nORG:{org}\nTEL:{phone}\nEMAIL:{email}\nEND:VCARD")
}

fn event_payload(title: &str, date: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\nBEGIN:VEVENT\nSUMMARY:{title}\nDTSTART:{date}T090000\nDTEND:{date}T110000\nLOCATION:Invented Hall\nEND:VEVENT\nEND:VCALENDAR"
    )
}

fn payload_for(i: usize) -> String {
    match i % 8 {
        0 => link_payload(i),
        1 => wifi_payload(
            &format!("Invented Net {i}"),
            &format!("INVENTED-PASS-{i:04}"),
        ),
        2 => payment_payload(&format!("INVENTEDACCOUNT-{i:04}"), "Ate Joy"),
        3 => contact_payload("Invented Person", "Invented Works", "555-0100"),
        4 => event_payload("Invented Meeting", "20260410"),
        5 => format!("otpauth://totp/Invented:demo{i}?secret=INVENTEDSECRET{i:04}&issuer=Invented"),
        6 => format!("M1INVENTED/PASS/{i}"),
        _ => format!("INVENTED PLAIN CODE {i}"),
    }
}

// ---------------------------------------------------------------------------
// Picture builders: mainly a code (positives)
// ---------------------------------------------------------------------------

fn plain_code_images(cases: &mut Vec<Case>) {
    let backgrounds = [
        Rgb([252, 252, 250]),
        Rgb([246, 244, 236]),
        Rgb([236, 242, 248]),
        Rgb([255, 250, 235]),
        Rgb([244, 248, 244]),
    ];
    let inks = [
        Rgb([8, 8, 8]),
        Rgb([15, 25, 60]),
        Rgb([20, 45, 30]),
        Rgb([30, 15, 40]),
    ];
    for i in 0..10usize {
        let payload = payload_for(i);
        let module = 4 + (i as u32 % 5);
        let side = qr_side(&payload, module);
        let margin = 28 + (i as u32 % 4) * 22;
        let width = side + margin * 2;
        let height = side + margin * 2 + (i as u32 % 3) * 24;
        let mut image = RgbImage::from_pixel(width, height, backgrounds[i % backgrounds.len()]);
        let left = (width - side) / 2;
        let top = (height - side) / 2;
        draw_qr_colored(
            &mut image,
            &payload,
            module,
            left,
            top,
            inks[i % inks.len()],
            backgrounds[i % backgrounds.len()],
            4,
        );
        push_case(cases, format!("plain-{i}"), "plain", true, image);
    }
}

fn inverted_code_images(cases: &mut Vec<Case>) {
    let darks = [
        Rgb([12, 16, 28]),
        Rgb([7, 30, 25]),
        Rgb([30, 12, 35]),
        Rgb([35, 28, 12]),
        Rgb([16, 16, 16]),
        Rgb([8, 22, 45]),
    ];
    let lights = [
        Rgb([245, 246, 242]),
        Rgb([232, 250, 240]),
        Rgb([255, 240, 225]),
        Rgb([245, 245, 255]),
        Rgb([250, 250, 240]),
        Rgb([240, 250, 255]),
    ];
    for i in 0..6usize {
        let payload = payload_for(i + 2);
        let module = 4 + (i as u32 % 4);
        let side = qr_side(&payload, module);
        let width = side + 120;
        let height = side + 130;
        let mut image = RgbImage::from_pixel(width, height, darks[i]);
        let left = (width - side) / 2;
        let top = (height - side) / 2;
        draw_qr_colored(
            &mut image, &payload, module, left, top, lights[i], darks[i], 4,
        );
        push_case(cases, format!("inverted-{i}"), "white-on-dark", true, image);
    }
}

fn branded_card_images(cases: &mut Vec<Case>) {
    let palettes = [
        (Rgb([15, 104, 118]), Rgb([0, 82, 148]), Rgb([250, 220, 70])),
        (Rgb([65, 35, 110]), Rgb([112, 48, 160]), Rgb([255, 190, 80])),
        (Rgb([160, 62, 30]), Rgb([195, 75, 35]), Rgb([255, 235, 180])),
        (Rgb([22, 70, 45]), Rgb([30, 120, 65]), Rgb([250, 225, 110])),
        (Rgb([28, 45, 85]), Rgb([45, 80, 155]), Rgb([240, 180, 90])),
        (Rgb([120, 25, 65]), Rgb([165, 40, 95]), Rgb([250, 220, 160])),
        (Rgb([15, 15, 20]), Rgb([45, 45, 55]), Rgb([120, 220, 255])),
        (
            Rgb([225, 235, 245]),
            Rgb([15, 90, 160]),
            Rgb([255, 200, 60]),
        ),
    ];
    let names = [
        "INVENTED PAY",
        "SAMPLE WALLET",
        "DEMO CARD",
        "GREEN PURSE",
        "BLUE TRANSFER",
        "ROSE CREDIT",
        "NIGHT BANK",
        "LIGHT PAY",
    ];
    for i in 0..8usize {
        let (bg, header, accent) = palettes[i];
        let (width, height) = if i % 3 == 0 { (720, 1240) } else { (600, 1000) };
        let mut image = RgbImage::from_pixel(width, height, bg);
        let ink_on_dark = if i == 7 {
            Rgb([20, 20, 20])
        } else {
            Rgb([235, 240, 240])
        };
        draw_text(&mut image, 24, 20, "9:41", 2, ink_on_dark);
        fill_rect(&mut image, width - 110, 18, 26, 12, ink_on_dark);
        fill_rect(&mut image, width - 76, 18, 18, 12, ink_on_dark);
        fill_rect(&mut image, width - 50, 16, 24, 16, ink_on_dark);
        let card_left = 40;
        let card_top = 130;
        let card_width = width - 80;
        let card_height = height - 250;
        fill_rect(
            &mut image,
            card_left,
            card_top,
            card_width,
            card_height,
            Rgb([250, 250, 250]),
        );
        let header_height = if i % 4 == 1 { 80 } else { 96 };
        fill_rect(
            &mut image,
            card_left,
            card_top,
            card_width,
            header_height,
            header,
        );
        if i % 2 == 0 {
            fill_circle(
                &mut image,
                card_left as i32 + 52,
                card_top as i32 + header_height as i32 / 2,
                22,
                accent,
            );
        } else {
            fill_rect(&mut image, card_left + 28, card_top + 24, 52, 48, accent);
        }
        draw_text(
            &mut image,
            card_left + 96,
            card_top + 34,
            names[i],
            3,
            Rgb([248, 248, 248]),
        );
        draw_text(
            &mut image,
            card_left + 40,
            card_top + header_height + 30,
            "INVENTED PERSON",
            3,
            Rgb([28, 28, 28]),
        );
        draw_text(
            &mut image,
            card_left + 40,
            card_top + header_height + 72,
            "MEMBER SINCE 2024",
            2,
            Rgb([100, 100, 100]),
        );
        let payload = payment_payload(&format!("INVENTEDACCOUNT-{}", 9000 + i), "Ate Joy");
        let module = if i % 3 == 0 { 8 } else { 6 };
        let side = qr_side(&payload, module);
        let qr_left = (width.saturating_sub(side)) / 2;
        let qr_top = card_top + header_height + 112;
        draw_qr_colored(
            &mut image,
            &payload,
            module,
            qr_left,
            qr_top,
            Rgb([12, 12, 12]),
            Rgb([252, 252, 252]),
            4,
        );
        let below = qr_top + side + 24;
        draw_text(
            &mut image,
            qr_left + 20,
            below,
            "**** 4821",
            2,
            Rgb([35, 35, 35]),
        );
        draw_text(
            &mut image,
            qr_left + 30,
            below + 36,
            "SCAN TO PAY",
            2,
            header,
        );
        if i % 2 == 1 {
            draw_text(
                &mut image,
                qr_left + 10,
                below + 68,
                "INVENTED PAYMENTS ONLY",
                2,
                Rgb([120, 120, 120]),
            );
        }
        push_case(
            cases,
            format!("branded-{i}"),
            "branded-payment",
            true,
            image,
        );
    }
}

#[allow(clippy::needless_range_loop)]
fn wifi_card_images(cases: &mut Vec<Case>) {
    let palettes = [
        (Rgb([248, 249, 250]), Rgb([30, 100, 180])),
        (Rgb([225, 242, 248]), Rgb([20, 80, 130])),
        (Rgb([250, 244, 225]), Rgb([120, 75, 25])),
        (Rgb([235, 248, 235]), Rgb([25, 105, 55])),
        (Rgb([242, 235, 250]), Rgb([85, 45, 140])),
    ];
    for i in 0..5usize {
        let (bg, accent) = palettes[i];
        let mut image = RgbImage::from_pixel(600, 800, bg);
        fill_rect(&mut image, 0, 0, 600, 24, accent);
        fill_circle(&mut image, 300, 126, 58, accent);
        fill_circle(&mut image, 300, 126, 42, bg);
        fill_circle(&mut image, 300, 126, 24, accent);
        fill_circle(&mut image, 300, 126, 10, bg);
        draw_text(&mut image, 105, 212, "JOIN INVENTED WIFI", 3, accent);
        draw_text(
            &mut image,
            145,
            258,
            &format!("NETWORK {}", i + 1),
            2,
            Rgb([55, 55, 55]),
        );
        draw_text(&mut image, 215, 288, "PASSWORD: ****", 2, Rgb([90, 90, 90]));
        let payload = wifi_payload(
            &format!("Invented Guest Net {i}"),
            &format!("INVENTED-WIFI-{i:04}"),
        );
        let module = 7 + (i as u32 % 2);
        centered_qr(
            &mut image,
            &payload,
            module,
            Rgb([10, 10, 10]),
            Rgb([252, 252, 252]),
            0.42,
        );
        push_case(cases, format!("wifi-card-{i}"), "wifi-card", true, image);
    }
}

#[allow(clippy::needless_range_loop)]
fn contact_card_images(cases: &mut Vec<Case>) {
    let palettes = [
        (Rgb([250, 248, 242]), Rgb([30, 60, 110])),
        (Rgb([242, 245, 250]), Rgb([90, 30, 80])),
        (Rgb([252, 250, 252]), Rgb([25, 80, 60])),
        (Rgb([248, 248, 248]), Rgb([130, 55, 20])),
    ];
    for i in 0..4usize {
        let (bg, accent) = palettes[i];
        let mut image = RgbImage::from_pixel(600, 820, bg);
        fill_circle(&mut image, 144, 130, 78, accent);
        fill_circle(&mut image, 144, 120, 30, bg);
        fill_rect(&mut image, 92, 150, 104, 46, bg);
        draw_text(&mut image, 238, 76, "INVENTED PERSON", 3, Rgb([25, 25, 25]));
        draw_text(
            &mut image,
            238,
            120,
            "PRODUCT DESIGNER",
            2,
            Rgb([80, 80, 80]),
        );
        draw_text(&mut image, 238, 152, "DEMO WORKS", 2, accent);
        draw_text(&mut image, 70, 220, "PHONE 555-0100", 2, Rgb([60, 60, 60]));
        draw_text(
            &mut image,
            70,
            252,
            "INVENTED@EXAMPLE.TEST",
            2,
            Rgb([60, 60, 60]),
        );
        let payload = contact_payload("Invented Person", "Demo Works", "555-0100");
        let module = 7 + (i as u32 % 2);
        centered_qr(
            &mut image,
            &payload,
            module,
            Rgb([8, 8, 8]),
            Rgb([252, 252, 252]),
            0.42,
        );
        push_case(cases, format!("contact-{i}"), "contact-card", true, image);
    }
}

#[allow(clippy::needless_range_loop)]
fn mostly_code_ticket_images(cases: &mut Vec<Case>) {
    let palettes = [
        (Rgb([255, 244, 215]), Rgb([145, 45, 35])),
        (Rgb([225, 240, 255]), Rgb([25, 70, 145])),
        (Rgb([238, 250, 235]), Rgb([30, 100, 55])),
        (Rgb([250, 235, 248]), Rgb([120, 35, 105])),
        (Rgb([250, 250, 245]), Rgb([35, 35, 35])),
        (Rgb([255, 235, 225]), Rgb([175, 70, 25])),
    ];
    for i in 0..6usize {
        let (bg, header) = palettes[i];
        let mut image = RgbImage::from_pixel(600, 900, bg);
        fill_rect(&mut image, 0, 0, 600, 104, header);
        draw_text(&mut image, 58, 26, "INVENTED EVENT", 4, bg);
        draw_text(&mut image, 58, 70, "ADMIT ONE", 2, bg);
        draw_text(
            &mut image,
            52,
            136,
            &format!("SEAT {}", i + 3),
            3,
            Rgb([25, 25, 25]),
        );
        draw_text(
            &mut image,
            52,
            184,
            "2026-04-10 09:00",
            2,
            Rgb([70, 70, 70]),
        );
        draw_text(&mut image, 52, 216, "INVENTED HALL", 2, Rgb([70, 70, 70]));
        let payload = link_payload(i);
        let module = 8 + (i as u32 % 2);
        let side = qr_side(&payload, module);
        let left = (600 - side) / 2;
        let top = 270.min(880 - side);
        draw_qr_colored(
            &mut image,
            &payload,
            module,
            left,
            top,
            Rgb([10, 10, 10]),
            Rgb([250, 250, 250]),
            4,
        );
        for x in (20..580).step_by(36) {
            fill_circle(&mut image, x, 860, 5, Rgb([180, 180, 180]));
        }
        push_case(
            cases,
            format!("ticket-code-{i}"),
            "mostly-code-ticket",
            true,
            image,
        );
    }
}

#[allow(clippy::needless_range_loop)]
fn tall_screenshot_images(cases: &mut Vec<Case>) {
    let palettes = [
        (Rgb([20, 24, 32]), Rgb([60, 140, 240])),
        (Rgb([248, 249, 252]), Rgb([120, 40, 180])),
        (Rgb([12, 55, 48]), Rgb([70, 190, 165])),
        (Rgb([252, 245, 235]), Rgb([200, 90, 25])),
        (Rgb([18, 18, 18]), Rgb([235, 195, 70])),
        (Rgb([235, 245, 255]), Rgb([20, 105, 170])),
    ];
    for i in 0..6usize {
        let (bg, accent) = palettes[i];
        let text_color = if i == 1 || i == 3 || i == 5 {
            Rgb([30, 30, 30])
        } else {
            Rgb([240, 240, 240])
        };
        let (width, height) = match i % 3 {
            0 => (720, 1500),
            1 => (750, 1600),
            _ => (680, 1450),
        };
        let mut image = RgbImage::from_pixel(width, height, bg);
        draw_text(&mut image, 28, 24, "9:41", 2, text_color);
        fill_rect(&mut image, width - 120, 24, 26, 10, text_color);
        fill_rect(&mut image, width - 84, 24, 18, 10, text_color);
        fill_rect(&mut image, width - 56, 22, 24, 14, text_color);
        draw_text(
            &mut image,
            width / 2 - 120,
            100,
            "SCAN TO CONNECT",
            3,
            text_color,
        );
        let card_left = 50;
        let card_width = width - 100;
        let qr_module = if width >= 720 { 9 } else { 8 };
        let payload = payload_for(i + 1);
        let side = qr_side(&payload, qr_module);
        let card_top = 170;
        let card_height = side + 110;
        fill_rect(
            &mut image,
            card_left,
            card_top,
            card_width,
            card_height,
            Rgb([250, 250, 250]),
        );
        let qr_left = (width - side) / 2;
        let qr_top = card_top + 36;
        draw_qr_colored(
            &mut image,
            &payload,
            qr_module,
            qr_left,
            qr_top,
            Rgb([10, 10, 10]),
            Rgb([252, 252, 252]),
            4,
        );
        draw_text(
            &mut image,
            qr_left + 20,
            qr_top + side + 20,
            "INVENTED CODE",
            2,
            Rgb([75, 75, 75]),
        );
        let button_y = card_top + card_height + 46;
        fill_rect(&mut image, 80, button_y, width - 160, 64, accent);
        draw_text(
            &mut image,
            width / 2 - 70,
            button_y + 18,
            "CONTINUE",
            2,
            if i == 4 {
                Rgb([20, 20, 20])
            } else {
                Rgb([250, 250, 250])
            },
        );
        draw_text(
            &mut image,
            width / 2 - 110,
            button_y + 92,
            "INVENTED APP",
            2,
            text_color,
        );
        push_case(
            cases,
            format!("screenshot-{i}"),
            "tall-phone-screenshot",
            true,
            image,
        );
    }
}

fn place_rotated_card(
    table: &mut RgbImage,
    card: &RgbImage,
    degrees: f32,
    cx: i32,
    cy: i32,
    shadow: bool,
) {
    let radians = degrees.to_radians();
    let (sin, cos) = radians.sin_cos();
    let card_w = card.width() as i32;
    let card_h = card.height() as i32;
    let mut output = table.clone();
    let table_w = table.width() as i32;
    let table_h = table.height() as i32;
    let radius = ((card_w * card_w + card_h * card_h) as f32).sqrt() / 2.0 + 30.0;
    let x_start = (cx - radius as i32).max(0);
    let x_end = (cx + radius as i32 + 1).min(table_w);
    let y_start = (cy - radius as i32).max(0);
    let y_end = (cy + radius as i32 + 1).min(table_h);
    for y in y_start..y_end {
        for x in x_start..x_end {
            let dx = (x - cx) as f32;
            let dy = (y - cy) as f32;
            let sx = (dx * cos + dy * sin + card_w as f32 / 2.0).round() as i32;
            let sy = (-dx * sin + dy * cos + card_h as f32 / 2.0).round() as i32;
            if sx >= 0 && sy >= 0 && sx < card_w && sy < card_h {
                output.put_pixel(x as u32, y as u32, *card.get_pixel(sx as u32, sy as u32));
            } else if shadow {
                let shadow_x =
                    ((x - 14 - cx) as f32 * cos + (y - 18 - cy) as f32 * sin + card_w as f32 / 2.0)
                        .round() as i32;
                let shadow_y = (-((x - 14 - cx) as f32) * sin
                    + (y - 18 - cy) as f32 * cos
                    + card_h as f32 / 2.0)
                    .round() as i32;
                if shadow_x >= 0 && shadow_y >= 0 && shadow_x < card_w && shadow_y < card_h {
                    let existing = table.get_pixel(x as u32, y as u32);
                    let darkened = Rgb([
                        (u16::from(existing[0]) * 3 / 5) as u8,
                        (u16::from(existing[1]) * 3 / 5) as u8,
                        (u16::from(existing[2]) * 3 / 5) as u8,
                    ]);
                    output.put_pixel(x as u32, y as u32, darkened);
                }
            }
        }
    }
    *table = output;
}

fn table_background(width: u32, height: u32, seed: u32) -> RgbImage {
    RgbImage::from_fn(width, height, |x, y| {
        let grain = ((x.wrapping_mul(37 + seed) ^ y.wrapping_mul(91 + seed * 3)) & 0xff) as u8 / 6;
        let stripe = (((x + seed * 11) / (19 + seed % 13)) % 4) as u8 * 5;
        let warmth = match seed % 3 {
            0 => [142u8, 108, 72],
            1 => [92, 108, 122],
            _ => [110, 120, 94],
        };
        Rgb([
            warmth[0].saturating_add(grain).saturating_add(stripe),
            warmth[1].saturating_add(grain / 2),
            warmth[2].saturating_add(grain / 3),
        ])
    })
}

#[allow(clippy::needless_range_loop)]
fn camera_photo_images(cases: &mut Vec<Case>) {
    let angles = [-6.0f32, 4.5, -3.0, 7.0, -5.0, 2.5, -7.0, 5.5];
    for i in 0..8usize {
        let (table_w, table_h) = if i % 2 == 0 { (1200, 800) } else { (1400, 900) };
        let mut table = table_background(table_w, table_h, i as u32);
        let card_w = 700u32;
        let card_h = 680u32;
        let mut card = RgbImage::from_pixel(card_w, card_h, Rgb([247, 246, 241]));
        draw_text(&mut card, 200, 42, "INVENTED SHOP", 3, Rgb([25, 25, 25]));
        let payload = link_payload(i + 10);
        let module = 8;
        let side = qr_side(&payload, module);
        let left = (card_w - side) / 2;
        let top = 108.min(card_h.saturating_sub(side + 64));
        draw_qr_colored(
            &mut card,
            &payload,
            module,
            left,
            top,
            Rgb([12, 12, 12]),
            Rgb([248, 248, 244]),
            4,
        );
        draw_text(
            &mut card,
            left + 18,
            top + side + 18,
            "SCAN TO PAY",
            2,
            Rgb([35, 35, 35]),
        );
        place_rotated_card(
            &mut table,
            &card,
            angles[i],
            (table_w / 2) as i32 - 10,
            (table_h / 2) as i32,
            true,
        );
        // Soft shadow, uneven light and small sensor noise.
        for y in 0..table_h {
            for x in 0..table_w {
                let dx = (x as f32 - table_w as f32 / 2.0) / (table_w as f32 / 2.0);
                let dy = (y as f32 - table_h as f32 / 2.0) / (table_h as f32 / 2.0);
                let shade = 1.0 - 0.14 * (dx * dx + dy * dy);
                let noise =
                    (((x.wrapping_mul(53 + i as u32) ^ y.wrapping_mul(97)) & 0x1f) as i16 - 16) / 3;
                let p = *table.get_pixel(x, y);
                table.put_pixel(
                    x,
                    y,
                    Rgb([
                        ((f64::from(p[0]) * f64::from(shade)) as u32).min(255) as u8,
                        ((f64::from(p[1]) * f64::from(shade) + f64::from(noise) * 0.4)
                            .clamp(0.0, 255.0)) as u8,
                        ((f64::from(p[2]) * f64::from(shade) + f64::from(noise) * 0.3)
                            .clamp(0.0, 255.0)) as u8,
                    ]),
                );
            }
        }
        push_case(
            cases,
            format!("camera-photo-{i}"),
            "camera-photo",
            true,
            table,
        );
    }
}

// ---------------------------------------------------------------------------
// Picture builders: ordinary paper (negatives)
// ---------------------------------------------------------------------------

fn receipt_lines(index: usize) -> Vec<String> {
    let items = [
        "RICE 2KG 185.00",
        "MILK 1L 95.50",
        "BREAD LOAF 62.00",
        "SOAP BAR 48.75",
        "COFFEE 250G 175.00",
        "NOODLES PACK 36.00",
        "WATER 6PK 120.00",
        "BISCUITS 85.25",
        "SUGAR 1KG 78.00",
        "EGGS 12PC 132.50",
    ];
    let mut lines = vec![
        "INVENTED STORE".to_string(),
        "123 DEMO STREET".to_string(),
        "INVENTED CITY".to_string(),
        "TEL 555-0100".to_string(),
        "OR #000000".to_string(),
        "- - - - - - - - - - -".to_string(),
    ];
    for k in 0..24usize {
        let item = items[(k + index) % items.len()];
        lines.push(format!("{} X{}", item, 1 + (k + index) % 3));
    }
    lines.push("- - - - - - - - - - -".to_string());
    lines.push("SUBTOTAL 1250.00".to_string());
    lines.push("VAT 12% 150.00".to_string());
    lines.push("TOTAL 1400.00".to_string());
    lines.push("CASH 1500.00".to_string());
    lines.push("CHANGE 100.00".to_string());
    lines.push("THANK YOU FOR SHOPPING".to_string());
    lines
}

fn receipt_images(cases: &mut Vec<Case>) {
    for i in 0..8usize {
        let mut image = RgbImage::from_pixel(600, 1000, Rgb([250, 249, 244]));
        draw_lines(
            &mut image,
            54,
            32,
            22,
            2,
            Rgb([32, 32, 32]),
            &receipt_lines(i),
        );
        let payload = link_payload(i + 20);
        let side = qr_side(&payload, 4);
        let left = (600 - side) / 2;
        let top = 790.min(1000 - side - 12);
        fill_rect(
            &mut image,
            left - 12,
            top - 12,
            side + 24,
            side + 24,
            Rgb([255, 255, 255]),
        );
        draw_qr_colored(
            &mut image,
            &payload,
            4,
            left,
            top,
            Rgb([15, 15, 15]),
            Rgb([255, 255, 255]),
            4,
        );
        push_case(
            cases,
            format!("receipt-{i}"),
            "receipt-with-code",
            false,
            image,
        );
    }
}

fn bill_images(cases: &mut Vec<Case>) {
    let lines = vec![
        "INVENTED POWER COMPANY".to_string(),
        "ACCOUNT 555-000-111".to_string(),
        "SERVICE 01 MAR 2026 - 31 MAR 2026".to_string(),
        "METER 00048210".to_string(),
        "READING 1000 TO 1250".to_string(),
        "- - - - - - - - - - - -".to_string(),
        "CHARGES".to_string(),
        "GENERATION 450.00".to_string(),
        "TRANSMISSION 120.00".to_string(),
        "DISTRIBUTION 180.00".to_string(),
        "TAXES 150.00".to_string(),
        "UNIVERSAL CHARGE 80.00".to_string(),
        "SUBSIDIES 45.00".to_string(),
        "TOTAL AMOUNT DUE 1025.00".to_string(),
        "DUE DATE 15 APR 2026".to_string(),
        "PLEASE PAY BEFORE DUE DATE".to_string(),
        "LATE PAYMENT MAY APPLY".to_string(),
        "INVENTED BILLING SERVICES".to_string(),
        "CUSTOMER SERVICE 555-0199".to_string(),
        "PAYMENT REFERENCE 0000012345".to_string(),
        "SCAN BELOW TO PAY".to_string(),
    ];
    for i in 0..6usize {
        let mut image = RgbImage::from_pixel(600, 900, Rgb([250, 248, 242]));
        fill_rect(&mut image, 0, 0, 600, 64, Rgb([25, 80, 130]));
        draw_text(
            &mut image,
            32,
            18,
            "INVENTED POWER",
            3,
            Rgb([250, 250, 250]),
        );
        let mut custom = lines.clone();
        custom[1] = format!("ACCOUNT 555-000-{}", 110 + i);
        custom.push(format!("INVOICE 2026-{}", 400 + i));
        draw_lines(&mut image, 44, 88, 21, 2, Rgb([35, 35, 35]), &custom);
        let payload = link_payload(i + 30);
        let side = qr_side(&payload, 4);
        let left = 420.min(600 - side - 20);
        let top = 760.min(900 - side - 10);
        fill_rect(
            &mut image,
            left - 10,
            top - 10,
            side + 20,
            side + 20,
            Rgb([255, 255, 255]),
        );
        draw_qr_colored(
            &mut image,
            &payload,
            4,
            left,
            top,
            Rgb([12, 12, 12]),
            Rgb([255, 255, 255]),
            4,
        );
        push_case(cases, format!("bill-{i}"), "bill-with-code", false, image);
    }
}

fn warranty_images(cases: &mut Vec<Case>) {
    let terms = [
        "LIMITED WARRANTY FOR INVENTED PRODUCT",
        "THIS WARRANTY COVERS DEFECTS IN",
        "MATERIALS AND WORKMANSHIP FOR ONE",
        "YEAR FROM THE DATE OF PURCHASE.",
        "PROOF OF PURCHASE IS REQUIRED.",
        "DAMAGE FROM MISUSE OR ACCIDENT",
        "IS NOT COVERED BY THIS WARRANTY.",
        "SERVICE CENTERS ARE LISTED ON",
        "THE INVENTED SUPPORT WEBSITE.",
        "KEEP THIS CARD WITH YOUR RECEIPT.",
        "MODEL 000-4821",
        "SERIAL 000-7788",
        "PURCHASE DATE 2026-03-10",
        "DEALER INVENTED ELECTRONICS",
        "CUSTOMER CARE 555-0100",
        "WARRANTY ID 000-4422",
        "TERMS AND CONDITIONS APPLY",
        "REGISTER YOUR PRODUCT ONLINE",
        "INVENTED WARRANTY SERVICES",
        "COVERAGE VALID IN INVENTED CITY",
    ];
    for i in 0..6usize {
        let mut image = RgbImage::from_pixel(700, 1000, Rgb([250, 249, 244]));
        fill_rect(&mut image, 0, 0, 700, 110, Rgb([30, 95, 75]));
        draw_text(&mut image, 40, 28, "WARRANTY CARD", 4, Rgb([250, 250, 245]));
        draw_text(
            &mut image,
            40,
            74,
            "INVENTED PRODUCT",
            2,
            Rgb([230, 240, 235]),
        );
        let mut lines = terms.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        lines.insert(0, format!("WARRANTY NUMBER 2026-{}", 1000 + i));
        draw_lines(&mut image, 48, 140, 21, 2, Rgb([35, 35, 35]), &lines);
        let payload = link_payload(i + 40);
        let side = qr_side(&payload, 5);
        let left = 480.min(700 - side - 16);
        let top = 820.min(1000 - side - 10);
        fill_rect(
            &mut image,
            left - 10,
            top - 10,
            side + 20,
            side + 20,
            Rgb([255, 255, 255]),
        );
        draw_qr_colored(
            &mut image,
            &payload,
            5,
            left,
            top,
            Rgb([15, 15, 15]),
            Rgb([255, 255, 255]),
            4,
        );
        push_case(
            cases,
            format!("warranty-{i}"),
            "warranty-card",
            false,
            image,
        );
    }
}

fn letter_images(cases: &mut Vec<Case>) {
    let lines = [
        "INVENTED BANK OFFICE",
        "100 DEMO AVENUE",
        "INVENTED CITY 0000",
        "10 APRIL 2026",
        "DEAR INVENTED CUSTOMER,",
        "THANK YOU FOR YOUR RECENT REQUEST.",
        "WE ARE WRITING TO CONFIRM YOUR",
        "ACCOUNT DETAILS AND THE DOCUMENTS",
        "RECEIVED BY OUR OFFICE ON APRIL 2.",
        "PLEASE REVIEW THE INFORMATION BELOW",
        "AND TELL US IF ANYTHING NEEDS TO BE",
        "CORRECTED BEFORE WE CONTINUE.",
        "A COPY OF YOUR STATEMENT IS INCLUDED",
        "FOR YOUR RECORDS AND REFERENCE.",
        "IF YOU HAVE QUESTIONS, PLEASE CALL",
        "OUR INVENTED SERVICE TEAM AT 555-0100",
        "OR VISIT THE INVENTED BRANCH OFFICE.",
        "WE APPRECIATE YOUR TIME AND PATIENCE.",
        "SINCERELY,",
        "INVENTED SERVICE TEAM",
        "ENCLOSURE: STATEMENT COPY",
    ];
    for i in 0..5usize {
        let mut image = RgbImage::from_pixel(700, 1000, Rgb([252, 251, 247]));
        draw_text(&mut image, 60, 46, "INVENTED BANK", 3, Rgb([35, 55, 95]));
        draw_lines(&mut image, 60, 105, 24, 2, Rgb([35, 35, 35]), &lines);
        let payload = link_payload(i + 50);
        let side = qr_side(&payload, 5);
        let left = 60;
        let top = 770.min(1000 - side - 10);
        draw_qr_colored(
            &mut image,
            &payload,
            5,
            left,
            top,
            Rgb([15, 15, 15]),
            Rgb([252, 251, 247]),
            4,
        );
        draw_text(
            &mut image,
            left + side + 26,
            top + 20,
            "SCAN FOR DETAILS",
            2,
            Rgb([70, 70, 70]),
        );
        push_case(cases, format!("letter-{i}"), "letter", false, image);
    }
}

fn mostly_text_ticket_images(cases: &mut Vec<Case>) {
    let lines = [
        "INVENTED EVENT 2026",
        "ADMISSION TICKET",
        "DATE 2026-04-10",
        "DOORS OPEN 08:30",
        "START 09:00 END 11:00",
        "VENUE INVENTED HALL",
        "ADDRESS 200 DEMO ROAD",
        "SECTION ORCHESTRA",
        "ROW 12 SEAT 18",
        "PRICE 1250.00",
        "TERMS AND CONDITIONS APPLY",
        "NO FOOD OR DRINKS INSIDE",
        "NO RE ENTRY AFTER START",
        "PLEASE ARRIVE EARLY",
        "BRING VALID IDENTIFICATION",
        "TICKETS ARE NON TRANSFERABLE",
        "MANAGEMENT RESERVES RIGHTS",
        "INVENTED TICKETING PROVIDER",
        "SUPPORT 555-0100",
        "THANK YOU FOR ATTENDING",
    ];
    for i in 0..6usize {
        let mut image = RgbImage::from_pixel(600, 900, Rgb([250, 249, 245]));
        fill_rect(&mut image, 0, 0, 600, 96, Rgb([120, 45, 85]));
        draw_text(
            &mut image,
            64,
            22,
            "INVENTED EVENT",
            4,
            Rgb([250, 248, 248]),
        );
        draw_text(
            &mut image,
            64,
            64,
            "ADMISSION TICKET",
            2,
            Rgb([245, 230, 240]),
        );
        draw_lines(&mut image, 50, 128, 22, 2, Rgb([35, 35, 35]), &lines);
        let payload = link_payload(i + 60);
        let side = qr_side(&payload, 5);
        let left = 390.min(600 - side - 10);
        let top = 760.min(900 - side - 10);
        fill_rect(
            &mut image,
            left - 8,
            top - 8,
            side + 16,
            side + 16,
            Rgb([255, 255, 255]),
        );
        draw_qr_colored(
            &mut image,
            &payload,
            5,
            left,
            top,
            Rgb([15, 15, 15]),
            Rgb([255, 255, 255]),
            4,
        );
        push_case(
            cases,
            format!("ticket-text-{i}"),
            "mostly-text-ticket",
            false,
            image,
        );
    }
}

#[allow(clippy::needless_range_loop)]
fn poster_images(cases: &mut Vec<Case>) {
    let palettes = [
        (Rgb([245, 225, 180]), Rgb([160, 40, 50]), Rgb([30, 60, 110])),
        (
            Rgb([195, 225, 245]),
            Rgb([20, 70, 130]),
            Rgb([230, 110, 30]),
        ),
        (Rgb([228, 240, 210]), Rgb([35, 90, 40]), Rgb([120, 50, 120])),
        (Rgb([250, 228, 235]), Rgb([150, 35, 95]), Rgb([25, 85, 90])),
        (Rgb([245, 235, 220]), Rgb([50, 50, 50]), Rgb([185, 75, 25])),
    ];
    let sponsor_lines = [
        "INVENTED ARTS COUNCIL PRESENTS",
        "MAIN SPONSOR INVENTED WORKS",
        "SUPPORTED BY DEMO FOUNDATION",
        "COMMUNITY PARTNER SAMPLE GROUP",
        "THANKS TO ALL INVENTED VOLUNTEERS",
        "TICKETS AT EXAMPLE.TEST/INVENTED",
        "TERMS AND CONDITIONS APPLY",
        "PROGRAM SCHEDULE AVAILABLE ONLINE",
        "NO REFUNDS OR EXCHANGES",
        "CHILDREN UNDER FIVE FREE",
        "INVENTED HALL BOX OFFICE",
        "CALL 555-0100 FOR DETAILS",
        "LATE SEATING SUBJECT TO SPACE",
        "RECORDING AND PHOTOS ALLOWED",
        "PLEASE KEEP AISLES CLEAR",
        "THANK YOU FOR YOUR SUPPORT",
    ];
    for i in 0..5usize {
        let (bg, accent, accent2) = palettes[i];
        let mut image = RgbImage::from_pixel(700, 1000, bg);
        fill_circle(&mut image, 150, 210, 125, accent);
        fill_rect(&mut image, 340, 90, 290, 230, accent2);
        fill_circle(&mut image, 520, 420, 90, accent);
        fill_rect(&mut image, 40, 420, 180, 160, accent2);
        draw_text(&mut image, 40, 80, "INVENTED FESTIVAL", 5, accent);
        draw_text(&mut image, 40, 150, "MUSIC ART FOOD", 3, accent2);
        draw_text(
            &mut image,
            320,
            280,
            "APRIL 10 2026",
            3,
            Rgb([250, 250, 250]),
        );
        let lines = sponsor_lines
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>();
        draw_lines(&mut image, 50, 610, 21, 2, Rgb([30, 30, 30]), &lines);
        let payload = link_payload(i + 70);
        let side = qr_side(&payload, 5);
        let left = 520.min(700 - side - 10);
        let top = 760.min(1000 - side - 10);
        fill_rect(
            &mut image,
            left - 10,
            top - 10,
            side + 20,
            side + 20,
            Rgb([255, 255, 255]),
        );
        draw_qr_colored(
            &mut image,
            &payload,
            5,
            left,
            top,
            Rgb([15, 15, 15]),
            Rgb([255, 255, 255]),
            4,
        );
        push_case(cases, format!("poster-{i}"), "poster", false, image);
    }
}

fn room_photo_images(cases: &mut Vec<Case>) {
    for i in 0..5usize {
        let mut image = RgbImage::from_pixel(900, 700, Rgb([225, 218, 205]));
        fill_rect(&mut image, 0, 430, 900, 270, Rgb([125, 95, 70]));
        fill_rect(&mut image, 40, 300, 240, 140, Rgb([150, 100, 75]));
        fill_rect(&mut image, 620, 250, 220, 190, Rgb([70, 95, 115]));
        fill_circle(&mut image, 180, 190, 70, Rgb([190, 160, 90]));
        fill_rect(&mut image, 500, 410, 160, 30, Rgb([50, 50, 55]));
        fill_circle(&mut image, 720, 160, 30, Rgb([70, 130, 70]));
        fill_rect(&mut image, 700, 140, 40, 120, Rgb([120, 80, 50]));
        for y in 0..700u32 {
            for x in 0..900u32 {
                let p = image.get_pixel(x, y);
                let grain =
                    (((x.wrapping_mul(37 + i as u32) ^ y.wrapping_mul(73)) & 0x0f) as i16 - 8) / 2;
                image.put_pixel(
                    x,
                    y,
                    Rgb([
                        (i16::from(p[0]) + grain).clamp(0, 255) as u8,
                        (i16::from(p[1]) + grain).clamp(0, 255) as u8,
                        (i16::from(p[2]) + grain).clamp(0, 255) as u8,
                    ]),
                );
            }
        }
        let payload = link_payload(i + 80);
        let module = 3;
        let side = qr_side(&payload, module);
        let left = 370.min(600 - side);
        let top = 300.min(380 - side);
        fill_rect(
            &mut image,
            left - 8,
            top - 8,
            side + 16,
            side + 16,
            Rgb([245, 242, 235]),
        );
        draw_qr_colored(
            &mut image,
            &payload,
            module,
            left,
            top,
            Rgb([20, 20, 20]),
            Rgb([245, 242, 235]),
            4,
        );
        push_case(
            cases,
            format!("room-{i}"),
            "room-photo-small-code",
            false,
            image,
        );
    }
}

fn no_code_photo_images(cases: &mut Vec<Case>) {
    for i in 0..6usize {
        let (width, height) = if i % 2 == 0 { (1200, 800) } else { (1000, 750) };
        let mut image = RgbImage::from_fn(width, height, |x, y| {
            let fx = x as f32 / width as f32;
            let fy = y as f32 / height as f32;
            let grain = (((x.wrapping_mul(41 + i as u32) ^ y.wrapping_mul(83)) & 0x0f) as u8) / 2;
            let base = match i % 3 {
                0 => [
                    (70.0 + 100.0 * fx) as u8,
                    (110.0 + 70.0 * fy) as u8,
                    (150.0 - 50.0 * fx) as u8,
                ],
                1 => [
                    (80.0 + 80.0 * fy) as u8,
                    (95.0 + 50.0 * fx) as u8,
                    (70.0 + 40.0 * (1.0 - fy)) as u8,
                ],
                _ => [
                    (40.0 + 130.0 * (fx * fy)) as u8,
                    (60.0 + 80.0 * (1.0 - fx)) as u8,
                    (100.0 + 90.0 * fy) as u8,
                ],
            };
            Rgb([
                base[0].saturating_add(grain),
                base[1].saturating_add(grain),
                base[2].saturating_add(grain),
            ])
        });
        if i % 2 == 0 {
            fill_circle(
                &mut image,
                (width / 3) as i32,
                (height / 2) as i32,
                140,
                Rgb([120, 70, 45]),
            );
            fill_rect(
                &mut image,
                width / 2,
                height / 4,
                width / 4,
                height / 2,
                Rgb([45, 80, 110]),
            );
        } else {
            for y in height / 3..height * 2 / 3 {
                for x in width / 4..width * 3 / 4 {
                    let stripe = if (x / 24 + y / 24) % 2 == 0 { 35 } else { 5 };
                    let p = image.get_pixel(x, y);
                    image.put_pixel(
                        x,
                        y,
                        Rgb([
                            p[0].saturating_sub(stripe),
                            p[1].saturating_sub(stripe),
                            p[2].saturating_add(stripe),
                        ]),
                    );
                }
            }
        }
        push_case(
            cases,
            format!("no-code-photo-{i}"),
            "no-code-photo",
            false,
            image,
        );
    }
}

// ---------------------------------------------------------------------------
// Set assembly, encoding and evaluation
// ---------------------------------------------------------------------------

fn push_case(
    cases: &mut Vec<Case>,
    name: String,
    category: &'static str,
    is_code: bool,
    image: RgbImage,
) {
    let before = cases
        .iter()
        .filter(|case| case.category == category)
        .count();
    let half = if before % 2 == 0 {
        Half::Choose
    } else {
        Half::Report
    };
    cases.push(Case {
        name,
        category,
        is_code,
        half,
        image,
    });
}

fn build_cases() -> Vec<Case> {
    let mut cases = Vec::new();
    plain_code_images(&mut cases);
    inverted_code_images(&mut cases);
    branded_card_images(&mut cases);
    wifi_card_images(&mut cases);
    contact_card_images(&mut cases);
    mostly_code_ticket_images(&mut cases);
    tall_screenshot_images(&mut cases);
    camera_photo_images(&mut cases);
    receipt_images(&mut cases);
    bill_images(&mut cases);
    warranty_images(&mut cases);
    letter_images(&mut cases);
    mostly_text_ticket_images(&mut cases);
    poster_images(&mut cases);
    room_photo_images(&mut cases);
    no_code_photo_images(&mut cases);
    cases
}

fn encode_png(image: &RgbImage) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image.clone())
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("PNG encodes");
    cursor.into_inner()
}

fn encode_jpeg(image: &RgbImage, quality: u8) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    let mut encoder = JpegEncoder::new_with_quality(&mut cursor, quality);
    encoder
        .encode_image(&DynamicImage::ImageRgb8(image.clone()))
        .expect("JPEG encodes");
    cursor.into_inner()
}

struct Tally {
    total: usize,
    caught: usize,
    missed: usize,
    taken: usize,
}

#[test]
fn invented_picture_set_is_split_and_never_takes_ordinary_paper_for_a_code() {
    let mode = std::env::var("LIGPIT_CORPUS_HALF").unwrap_or_else(|_| "both".to_string());
    let cases = build_cases();
    let cache_dir = std::env::var_os("LIGPIT_CORPUS_DIR").map(std::path::PathBuf::from);
    let temp = if cache_dir.is_none() {
        Some(
            tempfile::Builder::new()
                .prefix("ligpit-real-codes-")
                .tempdir()
                .expect("temp folder for corpus"),
        )
    } else {
        None
    };
    let corpus_dir = match &cache_dir {
        Some(dir) => {
            fs::create_dir_all(dir).expect("corpus cache folder");
            dir.clone()
        }
        None => temp.as_ref().expect("temp folder").path().to_path_buf(),
    };
    let positive_bases = cases.iter().filter(|case| case.is_code).count();
    let negative_bases = cases.iter().filter(|case| !case.is_code).count();
    assert!(positive_bases >= 40, "need at least 40 code pictures");
    assert!(negative_bases >= 40, "need at least 40 ordinary pictures");

    let mut tables: BTreeMap<(Half, &'static str), Tally> = BTreeMap::new();
    let mut misses: Vec<String> = Vec::new();
    let mut false_positives: Vec<String> = Vec::new();
    let mut report_lines: Vec<String> = Vec::new();
    let mut chosen_bases = 0usize;

    for case in &cases {
        if mode == "choose" && case.half != Half::Choose {
            continue;
        }
        if mode == "report" && case.half != Half::Report {
            continue;
        }
        if case.half == Half::Choose {
            chosen_bases += 1;
        }
        for (variant_name, is_png, quality) in [
            ("png", true, 0u8),
            ("jpg-q88", false, 88),
            ("jpg-q55", false, 55),
        ] {
            let label = format!("{}/{}-{variant_name}", case.category, case.name);
            let dir = corpus_dir.join(case.category);
            fs::create_dir_all(&dir).expect("corpus category folder");
            let file_name = format!(
                "{}-{variant_name}.{}",
                case.name,
                if is_png { "png" } else { "jpg" }
            );
            let path: &Path = &dir.join(file_name);
            if cache_dir.is_none() || !path.exists() {
                let bytes = if is_png {
                    encode_png(&case.image)
                } else {
                    encode_jpeg(&case.image, quality)
                };
                fs::write(path, &bytes).expect("write invented picture");
            }
            let predicted = qr::is_mainly_code_picture(path);
            let tally = tables.entry((case.half, case.category)).or_insert(Tally {
                total: 0,
                caught: 0,
                missed: 0,
                taken: 0,
            });
            tally.total += 1;
            if predicted {
                if case.is_code {
                    tally.caught += 1;
                } else {
                    tally.taken += 1;
                    false_positives.push(label.clone());
                }
            } else if case.is_code {
                tally.missed += 1;
                let metrics = if mode == "choose" {
                    String::new()
                } else {
                    qr::probe_picture_classification(path)
                        .map(|(area, lines, kind)| {
                            format!("area={area:.3} text_lines={lines} kind={kind}")
                        })
                        .unwrap_or_else(|| "no codes detected".to_string())
                };
                misses.push(format!("{label} ({metrics})"));
            }
            if mode == "choose" {
                let metrics = qr::probe_picture_classification(path)
                    .map(|(area, lines, kind)| {
                        format!("area={area:.3} text_lines={lines} kind={kind}")
                    })
                    .unwrap_or_else(|| "no codes detected".to_string());
                report_lines.push(format!(
                    "{} {} predicted={} {metrics}",
                    case.half.label(),
                    label,
                    predicted
                ));
            }
        }
    }

    if mode == "choose" {
        for line in &report_lines {
            println!("{line}");
        }
        let false_count = false_positives.len();
        println!(
            "choose half bases={chosen_bases} (positive_bases={positive_bases}, negative_bases={negative_bases})"
        );
        for (half, category) in tables.keys() {
            let tally = &tables[&(*half, *category)];
            println!(
                "{} {} total={} caught={} missed={} wrongly_taken={}",
                half.label(),
                category,
                tally.total,
                tally.caught,
                tally.missed,
                tally.taken
            );
        }
        println!("choose misses: {misses:?}");
        println!("choose false positives: {false_positives:?}");
        assert_eq!(
            false_count, 0,
            "ordinary paper taken for a code: {false_positives:?}"
        );
        return;
    }

    println!(
        "Invented picture set: {} code base pictures and {} ordinary base pictures, each saved as PNG, JPEG q88 and JPEG q55",
        positive_bases, negative_bases
    );
    for half in [Half::Choose, Half::Report] {
        println!("\n{} half table:", half.label());
        println!("category | pictures | codes caught | codes missed | ordinary taken");
        let mut caught = 0usize;
        let mut missed = 0usize;
        let mut taken = 0usize;
        let mut total = 0usize;
        for (key_half, category) in tables.keys() {
            if *key_half != half {
                continue;
            }
            let tally = &tables[&(*key_half, *category)];
            println!(
                "{} | {} | {} | {} | {}",
                category, tally.total, tally.caught, tally.missed, tally.taken
            );
            caught += tally.caught;
            missed += tally.missed;
            taken += tally.taken;
            total += tally.total;
        }
        println!("TOTAL | {total} | {caught} | {missed} | {taken}");
    }
    println!("\nCode pictures missed:");
    for miss in &misses {
        println!("- {miss}");
    }
    println!("Ordinary pictures taken for a code:");
    for false_positive in &false_positives {
        println!("- {false_positive}");
    }
    let report_half = cases
        .iter()
        .filter(|case| case.half == Half::Report)
        .count();
    let choose_half = cases
        .iter()
        .filter(|case| case.half == Half::Choose)
        .count();
    assert!(
        choose_half > 0 && report_half > 0,
        "both halves must have pictures"
    );
    assert!(
        false_positives.is_empty(),
        "ordinary paper taken for a code: {false_positives:?}"
    );
}
