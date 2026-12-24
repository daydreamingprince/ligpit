//! End-to-end queue timing against a mock engine.
//!
//! Every picture, PDF page and word below is invented in test code. Run with:
//! `cargo test --locked --test measure_queue -- --ignored --nocapture`

mod common;

use common::{temp_dir, write_file, WAIT_TIMEOUT};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, OcrState};
use ligpit_lib::fsops;
use ligpit_lib::metadata;
use ligpit_lib::ocr::{OcrEngine, OcrOutput};
use ligpit_lib::vault;
use lopdf::{dictionary, Document, Object, Stream};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
fn process_cpu_time() -> Duration {
    #[repr(C)]
    struct Timeval {
        tv_sec: i64,
        tv_usec: i32,
    }
    #[repr(C)]
    struct Rusage {
        utime: Timeval,
        stime: Timeval,
        opaque: [i64; 14],
    }
    extern "C" {
        fn getrusage(who: i32, usage: *mut Rusage) -> i32;
    }
    let mut usage = Rusage {
        utime: Timeval {
            tv_sec: 0,
            tv_usec: 0,
        },
        stime: Timeval {
            tv_sec: 0,
            tv_usec: 0,
        },
        opaque: [0; 14],
    };
    let ok = unsafe { getrusage(0, &mut usage) } == 0;
    if ok {
        let user = usage.utime.tv_sec.max(0) as u64 * 1_000_000 + usage.utime.tv_usec.max(0) as u64;
        let system =
            usage.stime.tv_sec.max(0) as u64 * 1_000_000 + usage.stime.tv_usec.max(0) as u64;
        Duration::from_micros(user + system)
    } else {
        Duration::ZERO
    }
}

#[cfg(not(target_os = "macos"))]
fn process_cpu_time() -> Duration {
    std::time::Instant::now().elapsed()
}

struct BusyEngine {
    busy_ms: u64,
    busy_ns: AtomicU64,
    calls: AtomicUsize,
}

impl BusyEngine {
    fn new(busy_ms: u64) -> Arc<Self> {
        Arc::new(Self {
            busy_ms,
            busy_ns: AtomicU64::new(0),
            calls: AtomicUsize::new(0),
        })
    }

    fn reset(&self) {
        self.busy_ns.store(0, Ordering::SeqCst);
        self.calls.store(0, Ordering::SeqCst);
    }

    fn busy(&self) -> Duration {
        Duration::from_nanos(self.busy_ns.load(Ordering::SeqCst))
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl OcrEngine for BusyEngine {
    fn ocr_image(&self, image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let started = Instant::now();
        if self.busy_ms > 0 {
            let target = Duration::from_millis(self.busy_ms);
            let mut spin = u64::from(image.width());
            while started.elapsed() < target {
                for _ in 0..256 {
                    spin = std::hint::black_box(
                        spin.wrapping_mul(6364136223846793005)
                            .wrapping_add(1442695040888963407),
                    );
                }
            }
        }
        self.busy_ns
            .fetch_add(started.elapsed().as_nanos() as u64, Ordering::SeqCst);
        Ok(OcrOutput {
            text: "Invented ordinary receipt words 1234".to_string(),
            lines: Vec::new(),
            engine: "mock".to_string(),
            duration_ms: self.busy_ms,
        })
    }
}

fn jpeg_bytes(image: &RgbImage, quality: u8) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    let mut encoder = JpegEncoder::new_with_quality(&mut cursor, quality);
    encoder
        .encode_image(&DynamicImage::ImageRgb8(image.clone()))
        .expect("JPEG encodes");
    cursor.into_inner()
}

fn png_bytes(image: &RgbImage) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image.clone())
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("PNG encodes");
    cursor.into_inner()
}

fn printed_page(width: u32, height: u32, noisy: bool) -> RgbImage {
    let mut page = RgbImage::from_pixel(width, height, Rgb([247, 245, 240]));
    for line in 0..(height / 70) {
        let y = 90 + line * 70;
        if y + 18 >= height {
            break;
        }
        let mut x = width / 14;
        for word in 0..(4 + (line as usize % 6)) {
            let len = width / 22 + ((word as u32 * 37 + line * 19) % (width / 12));
            let end = (x as usize + len as usize).min(width as usize - width as usize / 14);
            for yy in y..(y + 11).min(height) {
                for xx in x as usize..end {
                    let value = 30 + ((xx * 7 + yy as usize * 13 + line as usize * 31) % 25) as u8;
                    page.put_pixel(xx as u32, yy, Rgb([value, value, value + 2]));
                }
            }
            x += len + width / 90;
            if x >= width - width / 9 {
                break;
            }
        }
    }
    if noisy {
        let mut state = 0x1234_5678_9abc_def0u64;
        for (x, y, pixel) in page.enumerate_pixels_mut() {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let grain = ((state >> 40) & 0x3f) as i32 - 32;
            let ripple = (((x / 7 + y / 11) % 17) as i32 - 8) * 2;
            let base = pixel.0[0] as i32 + grain + ripple;
            let warm = ((state >> 16) & 0x1f) as i32 - 16;
            *pixel = Rgb([
                base.clamp(0, 255) as u8,
                (base + warm / 2).clamp(0, 255) as u8,
                (base - warm / 2).clamp(0, 255) as u8,
            ]);
        }
    }
    page
}

fn escape_text(text: &str) -> String {
    let mut escaped = String::new();
    for ch in text.chars() {
        match ch {
            '(' | ')' | '\\' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            _ => escaped.push(ch),
        }
    }
    escaped
}

fn text_pdf(pages: usize) -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => Vec::<Object>::new(),
            "Count" => 0,
        }),
    );
    let lines = [
        "Sample Hardware receipt number 8842 dated March fourteen for a claw hammer",
        "sandpaper two paint brushes and a small bag of nails total paid forty two ten",
        "thanks for shopping with us today and have a pleasant afternoon at home",
    ];
    for _ in 0..pages {
        let mut content = String::from("BT /F1 12 Tf 14 TL 50 740 Td\n");
        for line in lines {
            content.push('(');
            content.push_str(&escape_text(line));
            content.push_str(") Tj T*\n");
        }
        content.push_str("ET");
        let content_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
            "Contents" => content_id,
        });
        let kids = doc
            .get_object_mut(pages_id)
            .and_then(|object| object.as_dict_mut())
            .expect("pages dict")
            .get_mut(b"Kids")
            .and_then(|object| object.as_array_mut())
            .expect("kids");
        kids.push(page_id.into());
    }
    let count = pages as i64;
    doc.get_object_mut(pages_id)
        .and_then(|object| object.as_dict_mut())
        .expect("pages dict")
        .set("Count", count);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("PDF saves");
    bytes
}

fn text_pdf_with_logo(pages: usize, logo: &RgbImage) -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => Vec::<Object>::new(),
            "Count" => 0,
        }),
    );
    let mut pixels = Vec::with_capacity((logo.width() * logo.height() * 3) as usize);
    for pixel in logo.pixels() {
        pixels.extend_from_slice(&pixel.0);
    }
    let image_id = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => logo.width() as i64,
            "Height" => logo.height() as i64,
            "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8,
        },
        pixels,
    ));
    let lines = [
        "Sample Hardware receipt number 8842 dated March fourteen for a claw hammer",
        "sandpaper two paint brushes and a small bag of nails total paid forty two ten",
        "thanks for shopping with us today and have a pleasant afternoon at home",
    ];
    for _ in 0..pages {
        let mut content =
            String::from("q 64 0 0 48 40 80 cm /Im0 Do Q\nBT /F1 12 Tf 14 TL 50 740 Td\n");
        for line in lines {
            content.push('(');
            content.push_str(&escape_text(line));
            content.push_str(") Tj T*\n");
        }
        content.push_str("ET");
        let content_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! {
                "Font" => dictionary! { "F1" => font_id },
                "XObject" => dictionary! { "Im0" => image_id },
            },
            "Contents" => content_id,
        });
        let kids = doc
            .get_object_mut(pages_id)
            .and_then(|object| object.as_dict_mut())
            .expect("pages dict")
            .get_mut(b"Kids")
            .and_then(|object| object.as_array_mut())
            .expect("kids");
        kids.push(page_id.into());
    }
    let count = pages as i64;
    doc.get_object_mut(pages_id)
        .and_then(|object| object.as_dict_mut())
        .expect("pages dict")
        .set("Count", count);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("PDF saves");
    bytes
}

fn scanned_pdf(pages: usize, page_image: &RgbImage) -> Vec<u8> {
    let jpeg = jpeg_bytes(page_image, 70);
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => Vec::<Object>::new(),
            "Count" => 0,
        }),
    );
    let image_id = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => page_image.width() as i64,
            "Height" => page_image.height() as i64,
            "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8,
            "Filter" => "DCTDecode",
        },
        jpeg,
    ));
    for _ in 0..pages {
        let content_id = doc.add_object(Stream::new(
            dictionary! {},
            b"q 612 0 0 792 0 0 cm /Im0 Do Q".to_vec(),
        ));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! {
                "XObject" => dictionary! { "Im0" => image_id },
            },
            "Contents" => content_id,
        });
        let kids = doc
            .get_object_mut(pages_id)
            .and_then(|object| object.as_dict_mut())
            .expect("pages dict")
            .get_mut(b"Kids")
            .and_then(|object| object.as_array_mut())
            .expect("kids");
        kids.push(page_id.into());
    }
    let count = pages as i64;
    doc.get_object_mut(pages_id)
        .and_then(|object| object.as_dict_mut())
        .expect("pages dict")
        .set("Count", count);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("PDF saves");
    bytes
}

#[derive(Clone, Copy)]
struct Measure {
    total: Duration,
    pipeline: Duration,
    engine_work: Duration,
    cpu: Duration,
    cpu_pipeline: Duration,
    calls: usize,
}

fn measure_papers(
    label: &str,
    source: &Path,
    engine: &Arc<BusyEngine>,
    runs: usize,
    root: &Path,
) -> Measure {
    let mut best: Option<Measure> = None;
    for run in 0..runs {
        let base = root.join(format!("{label}-{}-{run}", engine.busy_ms));
        let vault_root = base.join("Vault");
        let app_data = base.join("app-data");
        fs::create_dir_all(&vault_root).expect("vault parent");
        fs::create_dir_all(&app_data).expect("app parent");
        vault::create_vault(&vault_root).expect("vault creates");
        engine.reset();
        let state = AppState::new(&app_data, engine.clone());
        state.vault_choose(&vault_root).expect("choose vault");
        let started = Instant::now();
        let cpu_started = process_cpu_time();
        let imported = state
            .import_paths(vec![source.to_path_buf()])
            .expect("import");
        assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
        let total = started.elapsed();
        let cpu = process_cpu_time().saturating_sub(cpu_started);
        let id = imported[0].id.expect("file id");
        let file = state.get_file(id).expect("get file");
        assert_eq!(file.ocr_state, OcrState::Done);
        drop(state);
        let engine_work = engine.busy();
        let calls = engine.calls();
        let measure = Measure {
            total,
            pipeline: total.saturating_sub(engine_work),
            engine_work,
            cpu,
            cpu_pipeline: cpu.saturating_sub(engine_work),
            calls,
        };
        if best
            .as_ref()
            .map(|current| measure.cpu < current.cpu)
            .unwrap_or(true)
        {
            best = Some(measure);
        }
        println!(
            "MEASURE mode=paper case={label} engine_ms={} total_ms={:.2} pipeline_ms={:.2} cpu_ms={:.2} cpu_pipeline_ms={:.2} engine_ms_measured={:.2} calls={}",
            engine.busy_ms,
            measure.total.as_secs_f64() * 1000.0,
            measure.pipeline.as_secs_f64() * 1000.0,
            measure.cpu.as_secs_f64() * 1000.0,
            measure.cpu_pipeline.as_secs_f64() * 1000.0,
            measure.engine_work.as_secs_f64() * 1000.0,
            measure.calls
        );
    }
    best.expect("at least one run")
}

fn measure_restart(
    engine: &Arc<BusyEngine>,
    _root: &Path,
    vault_root: &Path,
    app_data: &Path,
    runs: usize,
) -> Measure {
    let mut best: Option<Measure> = None;
    for run in 0..runs {
        engine.reset();
        let started = Instant::now();
        let cpu_started = process_cpu_time();
        let state = AppState::new(app_data, engine.clone());
        state.vault_use_existing(vault_root).expect("use vault");
        assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
        let total = started.elapsed();
        let cpu = process_cpu_time().saturating_sub(cpu_started);
        drop(state);
        let engine_work = engine.busy();
        let calls = engine.calls();
        assert_eq!(calls, 0, "finished papers must not need the engine");
        let measure = Measure {
            total,
            pipeline: total.saturating_sub(engine_work),
            engine_work,
            cpu,
            cpu_pipeline: cpu.saturating_sub(engine_work),
            calls,
        };
        println!(
            "MEASURE mode=restart run={} total_ms={:.2} pipeline_ms={:.2} cpu_ms={:.2} engine_ms_measured={:.2} calls={}",
            run,
            measure.total.as_secs_f64() * 1000.0,
            measure.pipeline.as_secs_f64() * 1000.0,
            measure.cpu.as_secs_f64() * 1000.0,
            measure.engine_work.as_secs_f64() * 1000.0,
            measure.calls
        );
        if best
            .as_ref()
            .map(|current| measure.cpu < current.cpu)
            .unwrap_or(true)
        {
            best = Some(measure);
        }
    }
    best.expect("at least one run")
}

fn seed_restart_vault(root: &Path, engine: &Arc<BusyEngine>) -> (PathBuf, PathBuf) {
    let base = root.join("restart-seed");
    let vault_root = base.join("Vault");
    let app_data = base.join("app-data");
    fs::create_dir_all(&vault_root).expect("vault parent");
    fs::create_dir_all(&app_data).expect("app parent");
    let layout = vault::create_vault(&vault_root).expect("vault creates");
    for index in 0..200u32 {
        let mut image = RgbImage::from_pixel(16, 16, Rgb([240, 240, 240]));
        image.put_pixel(index % 16, (index / 16) % 16, Rgb([20, 20, 20]));
        let path = layout.inbox.join(format!("paper-{index:03}.png"));
        write_file(&path, &png_bytes(&image));
        let sha = fsops::sha256_file(&path).expect("hash");
        metadata::write_ocr_text_with_engine(
            &vault_root,
            &sha,
            "mock",
            &format!("Finished paper number {index} with invented words"),
        )
        .expect("write saved reading");
    }
    engine.reset();
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&vault_root).expect("choose seed vault");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    drop(state);
    (vault_root, app_data)
}

#[test]
#[ignore = "measurement harness; run with --ignored --nocapture"]
fn measure_queue_against_baseline_fixtures() {
    let temp = temp_dir("ligpit-qr-measure-queue");
    let fixture_dir = temp.path().join("fixtures");
    fs::create_dir_all(&fixture_dir).expect("fixture dir");

    let clean_photo = printed_page(1600, 1200, false);
    let clean_photo_path = fixture_dir.join("clean-photo.jpg");
    write_file(&clean_photo_path, &jpeg_bytes(&clean_photo, 82));

    let noisy_photo = printed_page(4000, 3000, true);
    let noisy_photo_path = fixture_dir.join("noisy-12mp.jpg");
    write_file(&noisy_photo_path, &jpeg_bytes(&noisy_photo, 85));

    let scanned_page = printed_page(1275, 1650, false);
    let scanned_one_path = fixture_dir.join("scanned-1.pdf");
    write_file(&scanned_one_path, &scanned_pdf(1, &scanned_page));
    let scanned_ten_path = fixture_dir.join("scanned-10.pdf");
    write_file(&scanned_ten_path, &scanned_pdf(10, &scanned_page));

    let text_ten_path = fixture_dir.join("text-10.pdf");
    write_file(&text_ten_path, &text_pdf(10));
    let logo = RgbImage::from_fn(64, 48, |x, y| {
        if (x / 8 + y / 8) % 2 == 0 {
            Rgb([40, 40, 40])
        } else {
            Rgb([220, 220, 220])
        }
    });
    let text_logo_ten_path = fixture_dir.join("text-10-logo.pdf");
    write_file(&text_logo_ten_path, &text_pdf_with_logo(10, &logo));

    let quick = BusyEngine::new(0);
    let busy = BusyEngine::new(150);
    let only = std::env::var("MEASURE_ONLY").ok();
    let selected = |label: &str| only.as_deref().is_none_or(|want| want == label);
    let requested_runs = std::env::var("MEASURE_RUNS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|runs| *runs > 0);

    for (label, path, default_runs) in [
        ("clean-photo", clean_photo_path.clone(), 3usize),
        ("noisy-12mp", noisy_photo_path.clone(), 2usize),
        ("scanned-pdf-1", scanned_one_path.clone(), 2usize),
        ("scanned-pdf-10", scanned_ten_path.clone(), 2usize),
        ("text-pdf-10", text_ten_path.clone(), 3usize),
    ] {
        if !selected(label) {
            continue;
        }
        let runs = requested_runs.unwrap_or(default_runs);
        println!("MEASURE case={label} engine=quick");
        measure_papers(label, &path, &quick, runs, temp.path());
        println!("MEASURE case={label} engine=busy");
        measure_papers(label, &path, &busy, runs, temp.path());
    }

    if selected("text-pdf-10-logo") {
        println!("MEASURE case=text-pdf-10-logo engine=quick");
        measure_papers(
            "text-pdf-10-logo",
            &text_logo_ten_path,
            &quick,
            requested_runs.unwrap_or(1),
            temp.path(),
        );
    }

    if selected("restart-200") {
        let (restart_vault, restart_app) = seed_restart_vault(temp.path(), &quick);
        let runs = requested_runs.unwrap_or(3);
        println!("MEASURE case=restart-200 engine=quick");
        measure_restart(&quick, temp.path(), &restart_vault, &restart_app, runs);
        println!("MEASURE case=restart-200 engine=busy");
        measure_restart(&busy, temp.path(), &restart_vault, &restart_app, runs);
    }
}
