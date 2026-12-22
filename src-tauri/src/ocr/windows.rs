//! Windows.Media.Ocr text recognition through the `windows` crate.
//!
//! This stays intentionally thin: the image is converted to a BGRA software
//! bitmap, recognized with the user profile language engine, and its line
//! boxes are passed to the shared grouping code. A missing OCR language pack
//! is the plain [`OcrError::Unavailable`] result, never a failure of the
//! document.

use crate::ocr::group::{self, OcrPoint, TextObservation};
use crate::ocr::{OcrEngine, OcrError, OcrLine, OcrOutput, Result};
use image::imageops::FilterType;
use image::DynamicImage;
use std::time::Instant;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine as WinOcrEngine;
use windows::Storage::Streams::DataWriter;

/// Windows.Media.Ocr text reader.
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsOcrEngine;

impl WindowsOcrEngine {
    pub fn new() -> Self {
        Self
    }
}

fn software_bitmap(image: &DynamicImage) -> std::result::Result<SoftwareBitmap, OcrError> {
    let rgba = image.to_rgba8();
    let width = i32::try_from(rgba.width()).map_err(|_| OcrError::Engine)?;
    let height = i32::try_from(rgba.height()).map_err(|_| OcrError::Engine)?;
    let mut bgra = Vec::with_capacity(rgba.len());
    for pixel in rgba.pixels() {
        bgra.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
    }
    let writer = DataWriter::new().map_err(|_| OcrError::Engine)?;
    writer.WriteBytes(&bgra).map_err(|_| OcrError::Engine)?;
    let buffer = writer.DetachBuffer().map_err(|_| OcrError::Engine)?;
    SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Bgra8, width, height)
        .map_err(|_| OcrError::Engine)
}

fn pixel_box_to_observation(
    text: String,
    min_x: f32,
    min_y: f32,
    max_x: f32,
    max_y: f32,
    width: f32,
    height: f32,
) -> TextObservation {
    let left = (min_x / width).clamp(0.0, 1.0);
    let top = (min_y / height).clamp(0.0, 1.0);
    let right = (max_x / width).clamp(0.0, 1.0);
    let bottom = (max_y / height).clamp(0.0, 1.0);
    TextObservation {
        text,
        confidence: None,
        corners: [
            OcrPoint { x: left, y: top },
            OcrPoint { x: right, y: top },
            OcrPoint {
                x: right,
                y: bottom,
            },
            OcrPoint { x: left, y: bottom },
        ],
    }
}

impl OcrEngine for WindowsOcrEngine {
    fn ocr_image(&self, image: &DynamicImage) -> Result<OcrOutput> {
        let started = Instant::now();
        let languages =
            WinOcrEngine::AvailableRecognizerLanguages().map_err(|_| OcrError::Unavailable)?;
        if languages.Size().map_err(|_| OcrError::Unavailable)? == 0 {
            return Err(OcrError::Unavailable);
        }
        let engine =
            WinOcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| OcrError::Unavailable)?;
        let max_dimension = WinOcrEngine::MaxImageDimension().unwrap_or(0);
        let resized = if max_dimension > 0
            && (image.width() > max_dimension || image.height() > max_dimension)
        {
            let scale = f64::from(max_dimension) / f64::from(image.width().max(image.height()));
            let width = ((f64::from(image.width()) * scale).floor() as u32).max(1);
            let height = ((f64::from(image.height()) * scale).floor() as u32).max(1);
            Some(image.resize_exact(width, height, FilterType::Triangle))
        } else {
            None
        };
        let work = resized.as_ref().unwrap_or(image);
        let bitmap = software_bitmap(work)?;
        let result = engine
            .RecognizeAsync(&bitmap)
            .map_err(|_| OcrError::Engine)?
            .join()
            .map_err(|_| OcrError::Engine)?;
        let lines_view = result.Lines().map_err(|_| OcrError::Engine)?;
        let count = lines_view.Size().map_err(|_| OcrError::Engine)?;
        let width = work.width().max(1) as f32;
        let height = work.height().max(1) as f32;
        let mut observations = Vec::with_capacity(count as usize);
        for index in 0..count {
            let line = lines_view.GetAt(index).map_err(|_| OcrError::Engine)?;
            let text = line.Text().map_err(|_| OcrError::Engine)?.to_string_lossy();
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mut min_x = f32::INFINITY;
            let mut min_y = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            let mut max_y = f32::NEG_INFINITY;
            if let Ok(words) = line.Words() {
                if let Ok(word_count) = words.Size() {
                    for word_index in 0..word_count {
                        if let Ok(word) = words.GetAt(word_index) {
                            if let Ok(rect) = word.BoundingRect() {
                                min_x = min_x.min(rect.X);
                                min_y = min_y.min(rect.Y);
                                max_x = max_x.max(rect.X + rect.Width);
                                max_y = max_y.max(rect.Y + rect.Height);
                            }
                        }
                    }
                }
            }
            if !min_x.is_finite() || max_x <= min_x || max_y <= min_y {
                let top = (index as f32 * 0.025).clamp(0.0, 0.9);
                observations.push(pixel_box_to_observation(
                    trimmed.to_string(),
                    0.0,
                    top * height,
                    width,
                    (top + 0.02) * height,
                    width,
                    height,
                ));
            } else {
                observations.push(pixel_box_to_observation(
                    trimmed.to_string(),
                    min_x,
                    min_y,
                    max_x,
                    max_y,
                    width,
                    height,
                ));
            }
        }
        let lines: Vec<OcrLine> = group::group_observations(observations);
        let text = lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        Ok(OcrOutput {
            text,
            lines,
            engine: "windows".to_string(),
            duration_ms: started.elapsed().as_millis() as u64,
        })
    }
}
