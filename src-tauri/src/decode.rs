//! Decodes untrusted image files for text reading and previews.
//!
//! The format is detected from the file bytes, never from the extension.
//! Before decoding, the image dimensions are checked against fixed limits:
//!
//! - input size: [`MAX_IMAGE_BYTES`] (64 MiB)
//! - longest input edge: [`MAX_IMAGE_EDGE_PX`] (20,000 px)
//! - total input pixels: [`MAX_IMAGE_PIXELS`] (52,000,000 px)
//! - decoder memory allowance: [`MAX_DECODE_ALLOC_BYTES`] (208,000,000 bytes)
//! - decoded output longest edge: [`MAX_DECODE_LONG_EDGE_PX`] (4,000 px)
//!
//! JPEG, PNG, WebP and TIFF are decoded with `image`; HEIC uses ImageIO on
//! macOS and the system HEIF decoder on Windows, where a missing decoder is a
//! plain [`DecodeError::HeicUnavailable`]. Large HEIC images are decoded at a
//! reduced size where the system supports it and large other images are
//! resized before text reading. EXIF orientation is applied exactly once
//! after decoding. Errors are normal values and never contain file names or
//! document text.

use image::metadata::Orientation;
use image::{DynamicImage, ImageFormat, ImageReader, RgbaImage};
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;
use thiserror::Error;

/// Largest image file accepted for decoding.
pub const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
/// Largest allowed input width or height of an image.
pub const MAX_IMAGE_EDGE_PX: u32 = 20_000;
/// Largest allowed total input pixel count of an image.
pub const MAX_IMAGE_PIXELS: u64 = 52_000_000;
/// Largest allowed decoder allocation, in bytes.
pub const MAX_DECODE_ALLOC_BYTES: u64 = MAX_IMAGE_PIXELS * 4;
/// Longest edge of the image returned for reading (about 4,000 px).
pub const MAX_DECODE_LONG_EDGE_PX: u32 = 4000;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DecodeError {
    #[error("this file could not be opened")]
    Io,
    #[error("this file is too large to read")]
    TooLarge,
    #[error("this file is not a supported image")]
    UnsupportedFormat,
    #[error("this file is not a readable image")]
    InvalidImage,
    #[error("this image has no pixels")]
    ZeroSize,
    #[error("this image has too many pixels")]
    TooManyPixels,
    #[error("Install HEIF Image Extensions and HEVC Video Extensions from the Microsoft Store to open this HEIC photo.")]
    HeicUnavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DetectedFormat {
    Jpeg,
    Png,
    WebP,
    Tiff,
    Heic,
}

fn sniff_format(bytes: &[u8]) -> Option<DetectedFormat> {
    if bytes.len() >= 3 && bytes[0] == 0xff && bytes[1] == 0xd8 && bytes[2] == 0xff {
        return Some(DetectedFormat::Jpeg);
    }
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        return Some(DetectedFormat::Png);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(DetectedFormat::WebP);
    }
    if bytes.len() >= 4
        && (bytes.starts_with(&[b'I', b'I', 0x2a, 0x00])
            || bytes.starts_with(&[b'M', b'M', 0x00, 0x2a]))
    {
        return Some(DetectedFormat::Tiff);
    }
    if is_heic(bytes) {
        return Some(DetectedFormat::Heic);
    }
    None
}

fn is_heic_brand(brand: &[u8]) -> bool {
    matches!(
        brand,
        b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis" | b"hevm" | b"hevs"
    )
}

fn is_generic_heif_brand(brand: &[u8]) -> bool {
    matches!(brand, b"mif1" | b"msf1")
}

fn is_avif_brand(brand: &[u8]) -> bool {
    matches!(brand, b"avif" | b"avis")
}

fn is_heic(bytes: &[u8]) -> bool {
    if bytes.len() < 12 || &bytes[4..8] != b"ftyp" {
        return false;
    }
    let declared_size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let box_end = if declared_size >= 16 && declared_size <= bytes.len() {
        declared_size
    } else {
        bytes.len()
    };
    let major = &bytes[8..12];
    if is_heic_brand(major) {
        return true;
    }
    let mut has_generic_heif = is_generic_heif_brand(major);
    let mut has_avif = is_avif_brand(major);
    let mut offset = 16usize;
    while offset + 4 <= box_end {
        let brand = &bytes[offset..offset + 4];
        if is_heic_brand(brand) {
            return true;
        }
        if is_generic_heif_brand(brand) {
            has_generic_heif = true;
        }
        if is_avif_brand(brand) {
            has_avif = true;
        }
        offset += 4;
    }
    has_generic_heif && !has_avif
}

fn validate_dimensions(width: u64, height: u64) -> Result<(), DecodeError> {
    if width == 0 || height == 0 {
        return Err(DecodeError::ZeroSize);
    }
    if width > u64::from(MAX_IMAGE_EDGE_PX) || height > u64::from(MAX_IMAGE_EDGE_PX) {
        return Err(DecodeError::TooManyPixels);
    }
    let pixels = width
        .checked_mul(height)
        .ok_or(DecodeError::TooManyPixels)?;
    if pixels > MAX_IMAGE_PIXELS || pixels.saturating_mul(4) > MAX_DECODE_ALLOC_BYTES {
        return Err(DecodeError::TooManyPixels);
    }
    Ok(())
}

fn exif_orientation(bytes: &[u8]) -> Option<u8> {
    let mut cursor = Cursor::new(bytes);
    let exif = exif::Reader::new().read_from_container(&mut cursor).ok()?;
    let field = exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?;
    let value = field.value.get_uint(0)?;
    if (1..=8).contains(&value) {
        Some(value as u8)
    } else {
        None
    }
}

pub(crate) fn apply_orientation_value(image: &mut DynamicImage, value: Option<u8>) {
    if let Some(orientation) = value.and_then(Orientation::from_exif) {
        image.apply_orientation(orientation);
    }
}

fn shrink_to_long_edge(image: DynamicImage) -> Result<DynamicImage, DecodeError> {
    let width = image.width();
    let height = image.height();
    let longest = width.max(height);
    if longest <= MAX_DECODE_LONG_EDGE_PX {
        return Ok(image);
    }
    if longest == 0 {
        return Err(DecodeError::ZeroSize);
    }
    let scale = f64::from(MAX_DECODE_LONG_EDGE_PX) / f64::from(longest);
    let target_width = ((f64::from(width) * scale).round() as u32).max(1);
    let target_height = ((f64::from(height) * scale).round() as u32).max(1);
    Ok(image.thumbnail_exact(target_width, target_height))
}

fn decode_standard(bytes: &[u8], format: ImageFormat) -> Result<DynamicImage, DecodeError> {
    let mut limits = image::Limits::no_limits();
    limits.max_image_width = Some(MAX_IMAGE_EDGE_PX);
    limits.max_image_height = Some(MAX_IMAGE_EDGE_PX);
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
    let (width, height) = ImageReader::with_format(Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(|_| DecodeError::InvalidImage)?;
    validate_dimensions(u64::from(width), u64::from(height))?;

    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let image = reader.decode().map_err(|_| DecodeError::InvalidImage)?;
    let mut image = shrink_to_long_edge(image)?;
    apply_orientation_value(&mut image, exif_orientation(bytes));
    Ok(image)
}

fn decode_inner(bytes: &[u8]) -> Result<DynamicImage, DecodeError> {
    match sniff_format(bytes) {
        Some(DetectedFormat::Jpeg) => decode_standard(bytes, ImageFormat::Jpeg),
        Some(DetectedFormat::Png) => decode_standard(bytes, ImageFormat::Png),
        Some(DetectedFormat::WebP) => decode_standard(bytes, ImageFormat::WebP),
        Some(DetectedFormat::Tiff) => decode_standard(bytes, ImageFormat::Tiff),
        Some(DetectedFormat::Heic) => decode_heic(bytes),
        None => Err(DecodeError::UnsupportedFormat),
    }
}

/// Decodes an image from bytes, checking dimensions before decoding, shrinking
/// to [`MAX_DECODE_LONG_EDGE_PX`] and applying EXIF orientation once.
pub fn decode_bytes(bytes: &[u8]) -> Result<DynamicImage, DecodeError> {
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err(DecodeError::TooLarge);
    }
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decode_inner(bytes))) {
        Ok(result) => result,
        Err(_) => Err(DecodeError::InvalidImage),
    }
}

/// Reads and decodes an image file. The file is only read, never changed.
pub fn decode_image(path: &Path) -> Result<DynamicImage, DecodeError> {
    let meta = std::fs::symlink_metadata(path).map_err(|_| DecodeError::Io)?;
    if !meta.is_file() {
        return Err(DecodeError::Io);
    }
    if meta.len() > MAX_IMAGE_BYTES {
        return Err(DecodeError::TooLarge);
    }
    let file = File::open(path).map_err(|_| DecodeError::Io)?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| DecodeError::Io)?;
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err(DecodeError::TooLarge);
    }
    decode_bytes(&bytes)
}

#[cfg(target_os = "macos")]
fn check_reading_dimensions(width: u32, height: u32) -> Result<(), DecodeError> {
    validate_dimensions(u64::from(width), u64::from(height))?;
    if width > MAX_DECODE_LONG_EDGE_PX || height > MAX_DECODE_LONG_EDGE_PX {
        return Err(DecodeError::TooManyPixels);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
#[derive(Debug)]
pub(crate) enum ReadingPixels<'a> {
    Borrowed(&'a [u8]),
    Owned(Vec<u8>),
}

#[cfg(target_os = "macos")]
impl ReadingPixels<'_> {
    pub(crate) fn as_slice(&self) -> &[u8] {
        match self {
            Self::Borrowed(bytes) => bytes,
            Self::Owned(bytes) => bytes,
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn rgb_on_white<'a>(
    image: &'a DynamicImage,
) -> Result<(u32, u32, ReadingPixels<'a>), DecodeError> {
    let width = image.width();
    let height = image.height();
    check_reading_dimensions(width, height)?;
    if let DynamicImage::ImageRgb8(rgb) = image {
        return Ok((width, height, ReadingPixels::Borrowed(rgb.as_raw())));
    }
    Ok((
        width,
        height,
        ReadingPixels::Owned(rgb_on_white_owned(image)),
    ))
}

/// Converts an image to opaque BGRA pixels for the Windows OCR software
/// bitmap, blending see-through pixels onto white so they do not read as black.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn bgra_on_white(image: &DynamicImage) -> Vec<u8> {
    let pixel_count = image.width() as usize * image.height() as usize;
    let mut out = Vec::with_capacity(pixel_count * 4);
    match image {
        DynamicImage::ImageRgb8(rgb) => {
            for chunk in rgb.as_raw().as_chunks::<3>().0 {
                out.extend_from_slice(&[chunk[2], chunk[1], chunk[0], 255]);
            }
        }
        DynamicImage::ImageRgba8(rgba) => {
            for chunk in rgba.as_raw().as_chunks::<4>().0 {
                let alpha = chunk[3];
                out.extend_from_slice(&[
                    blend_on_white(chunk[2], alpha),
                    blend_on_white(chunk[1], alpha),
                    blend_on_white(chunk[0], alpha),
                    255,
                ]);
            }
        }
        other => {
            let rgba = other.to_rgba8();
            for chunk in rgba.as_raw().as_chunks::<4>().0 {
                let alpha = chunk[3];
                out.extend_from_slice(&[
                    blend_on_white(chunk[2], alpha),
                    blend_on_white(chunk[1], alpha),
                    blend_on_white(chunk[0], alpha),
                    255,
                ]);
            }
        }
    }
    out
}

#[cfg_attr(not(any(target_os = "windows", target_os = "macos")), allow(dead_code))]
fn blend_on_white(channel: u8, alpha: u8) -> u8 {
    if alpha == 255 {
        channel
    } else {
        let inverse = u32::from(255 - alpha);
        ((u32::from(channel) * u32::from(alpha) + 255 * inverse + 127) / 255) as u8
    }
}

#[cfg(target_os = "macos")]
fn rgb_on_white_owned(image: &DynamicImage) -> Vec<u8> {
    let pixel_count = image.width() as usize * image.height() as usize;
    let mut out = Vec::with_capacity(pixel_count * 3);
    match image {
        DynamicImage::ImageRgb8(rgb) => {
            out.extend_from_slice(rgb.as_raw());
        }
        DynamicImage::ImageRgba8(rgba) => {
            for chunk in rgba.as_raw().as_chunks::<4>().0 {
                let alpha = chunk[3];
                out.push(blend_on_white(chunk[0], alpha));
                out.push(blend_on_white(chunk[1], alpha));
                out.push(blend_on_white(chunk[2], alpha));
            }
        }
        DynamicImage::ImageLuma8(gray) => {
            for &luma in gray.as_raw() {
                out.extend_from_slice(&[luma, luma, luma]);
            }
        }
        DynamicImage::ImageLumaA8(luma) => {
            for chunk in luma.as_raw().as_chunks::<2>().0 {
                let value = blend_on_white(chunk[0], chunk[1]);
                out.extend_from_slice(&[value, value, value]);
            }
        }
        other => {
            let rgba = other.to_rgba8();
            for chunk in rgba.as_raw().as_chunks::<4>().0 {
                let alpha = chunk[3];
                out.push(blend_on_white(chunk[0], alpha));
                out.push(blend_on_white(chunk[1], alpha));
                out.push(blend_on_white(chunk[2], alpha));
            }
        }
    }
    out
}

#[cfg(target_os = "macos")]
pub(crate) fn cg_image_from_rgb_owned(
    width: u32,
    height: u32,
    pixels: Vec<u8>,
) -> Option<objc2_core_foundation::CFRetained<objc2_core_graphics::CGImage>> {
    use objc2_core_graphics::{
        CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage,
        CGImageAlphaInfo,
    };
    use std::ffi::c_void;

    unsafe extern "C-unwind" fn release_buffer(
        info: *mut std::ffi::c_void,
        _data: std::ptr::NonNull<std::ffi::c_void>,
        _size: usize,
    ) {
        if !info.is_null() {
            drop(unsafe { Box::from_raw(info.cast::<Box<[u8]>>()) });
        }
    }

    check_reading_dimensions(width, height).ok()?;
    let width = width as usize;
    let height = height as usize;
    let row_bytes = width.checked_mul(3)?;
    if row_bytes.checked_mul(height)? != pixels.len() {
        return None;
    }
    let boxed: Box<[u8]> = pixels.into_boxed_slice();
    let len = boxed.len();
    let data_ptr = boxed.as_ptr().cast::<c_void>();
    let info = Box::into_raw(Box::new(boxed)).cast::<c_void>();
    let provider =
        match unsafe { CGDataProvider::with_data(info, data_ptr, len, Some(release_buffer)) } {
            Some(provider) => provider,
            None => {
                unsafe { drop(Box::from_raw(info.cast::<Box<[u8]>>())) };
                return None;
            }
        };
    let color_space = CGColorSpace::new_device_rgb()?;
    let bitmap_info = CGBitmapInfo(CGImageAlphaInfo::None.0);
    unsafe {
        CGImage::new(
            width,
            height,
            8,
            24,
            row_bytes,
            Some(&color_space),
            bitmap_info,
            Some(&provider),
            std::ptr::null(),
            false,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn cg_image_from_pixels(
    width: u32,
    height: u32,
    pixels: &[u8],
) -> Option<objc2_core_foundation::CFRetained<objc2_core_graphics::CGImage>> {
    use objc2_core_foundation::CFData;
    use objc2_core_graphics::{
        CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage,
        CGImageAlphaInfo, CGImageByteOrderInfo,
    };
    validate_dimensions(u64::from(width), u64::from(height)).ok()?;
    let width = width as usize;
    let height = height as usize;
    let row_bytes = width.checked_mul(4)?;
    if row_bytes.checked_mul(height)? != pixels.len() {
        return None;
    }
    let data = CFData::from_bytes(pixels);
    let provider = CGDataProvider::with_cf_data(Some(&data))?;
    let color_space = CGColorSpace::new_device_rgb()?;
    let bitmap_info =
        CGBitmapInfo(CGImageAlphaInfo::PremultipliedLast.0 | CGImageByteOrderInfo::Order32Big.0);
    unsafe {
        CGImage::new(
            width,
            height,
            8,
            32,
            row_bytes,
            Some(&color_space),
            bitmap_info,
            Some(&provider),
            std::ptr::null(),
            false,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn dynamic_from_cg_image(
    cg_image: &objc2_core_graphics::CGImage,
) -> Result<DynamicImage, DecodeError> {
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_core_graphics::{
        CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo,
        CGImageByteOrderInfo,
    };
    use std::ffi::c_void;

    let width = CGImage::width(Some(cg_image));
    let height = CGImage::height(Some(cg_image));
    validate_dimensions(width as u64, height as u64)?;
    let bytes_per_row = width.checked_mul(4).ok_or(DecodeError::TooManyPixels)?;
    let byte_count = bytes_per_row
        .checked_mul(height)
        .ok_or(DecodeError::TooManyPixels)?;
    let mut buffer = vec![0u8; byte_count];
    let color_space = CGColorSpace::new_device_rgb().ok_or(DecodeError::InvalidImage)?;
    let bitmap_info = CGImageAlphaInfo::PremultipliedLast.0 | CGImageByteOrderInfo::Order32Big.0;
    let context = unsafe {
        CGBitmapContextCreate(
            buffer.as_mut_ptr().cast::<c_void>(),
            width,
            height,
            8,
            bytes_per_row,
            Some(&color_space),
            bitmap_info,
        )
    }
    .ok_or(DecodeError::InvalidImage)?;
    let rect = CGRect::new(
        CGPoint::new(0.0, 0.0),
        CGSize::new(width as f64, height as f64),
    );
    CGContext::draw_image(Some(&context), rect, Some(cg_image));
    drop(context);

    for chunk in buffer.as_chunks_mut::<4>().0 {
        let alpha = chunk[3];
        if alpha != 0 && alpha != 255 {
            for channel in &mut chunk[..3] {
                *channel = ((u32::from(*channel) * 255) / u32::from(alpha)).min(255) as u8;
            }
        }
    }
    let image = RgbaImage::from_raw(width as u32, height as u32, buffer)
        .ok_or(DecodeError::InvalidImage)?;
    Ok(DynamicImage::ImageRgba8(image))
}

#[cfg(target_os = "macos")]
fn decode_heic(bytes: &[u8]) -> Result<DynamicImage, DecodeError> {
    use objc2::rc::autoreleasepool;
    use objc2_core_foundation::{
        CFBoolean, CFDictionary, CFNumber, CFNumberType, CFString, CFType,
    };
    use objc2_image_io::{
        kCGImagePropertyOrientation, kCGImagePropertyPixelHeight, kCGImagePropertyPixelWidth,
        kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceCreateThumbnailWithTransform,
        kCGImageSourceThumbnailMaxPixelSize, CGImageSource,
    };

    fn property_i64(dict: &CFDictionary, key: &CFString) -> Option<i64> {
        let value = unsafe { dict.value(key as *const CFString as *const std::ffi::c_void) };
        if value.is_null() {
            return None;
        }
        let number = unsafe { &*(value as *const CFNumber) };
        let mut out: i64 = 0;
        let ok = unsafe {
            number.value(
                CFNumberType::SInt64Type,
                (&mut out as *mut i64).cast::<std::ffi::c_void>(),
            )
        };
        if ok {
            Some(out)
        } else {
            None
        }
    }

    autoreleasepool(|_| {
        let data = objc2_core_foundation::CFData::from_bytes(bytes);
        let source =
            unsafe { CGImageSource::with_data(&data, None) }.ok_or(DecodeError::InvalidImage)?;
        let properties =
            unsafe { source.properties_at_index(0, None) }.ok_or(DecodeError::InvalidImage)?;
        let width = property_i64(&properties, unsafe { kCGImagePropertyPixelWidth })
            .ok_or(DecodeError::InvalidImage)?;
        let height = property_i64(&properties, unsafe { kCGImagePropertyPixelHeight })
            .ok_or(DecodeError::InvalidImage)?;
        if width <= 0 || height <= 0 {
            return Err(DecodeError::ZeroSize);
        }
        validate_dimensions(width as u64, height as u64)?;
        let orientation = property_i64(&properties, unsafe { kCGImagePropertyOrientation })
            .filter(|value| (1..=8).contains(value))
            .map(|value| value as u8);

        let raw_longest = width.max(height) as u64;
        let cg_image = if raw_longest > u64::from(MAX_DECODE_LONG_EDGE_PX) {
            let always_key: &CFString = unsafe { kCGImageSourceCreateThumbnailFromImageAlways };
            let max_key: &CFString = unsafe { kCGImageSourceThumbnailMaxPixelSize };
            let transform_key: &CFString = unsafe { kCGImageSourceCreateThumbnailWithTransform };
            let max_number = CFNumber::new_i32(MAX_DECODE_LONG_EDGE_PX as i32);
            let always_value = CFBoolean::new(true);
            let transform_value = CFBoolean::new(false);
            let always_ref: &CFType = always_key.as_ref();
            let max_ref: &CFType = max_key.as_ref();
            let transform_ref: &CFType = transform_key.as_ref();
            let always_bool: &CFType = always_value.as_ref();
            let max_num: &CFType = max_number.as_ref();
            let transform_bool: &CFType = transform_value.as_ref();
            let keys = [always_ref, max_ref, transform_ref];
            let values = [always_bool, max_num, transform_bool];
            let options = CFDictionary::<CFType, CFType>::from_slices(&keys, &values);
            unsafe { source.thumbnail_at_index(0, Some(options.as_ref())) }
        } else {
            unsafe { source.image_at_index(0, None) }
        }
        .ok_or(DecodeError::InvalidImage)?;
        let mut image = dynamic_from_cg_image(&cg_image)?;
        image = shrink_to_long_edge(image)?;
        apply_orientation_value(&mut image, orientation);
        Ok(image)
    })
}

/// Maps the Windows Imaging Component error codes that mean the HEIF/HEVC
/// decoder is only partially installed (for example the HEVC extension is
/// missing) to `HeicUnavailable`, which keeps the file queued until the
/// decoder works. Other failures stay `InvalidImage` so damaged files are not
/// promised to work after an install.
#[cfg(any(windows, test))]
fn map_windows_heic_hresult(code: i32) -> DecodeError {
    const WINCODEC_ERR_COMPONENT_INITIALIZE_FAILURE: i32 = 0x8898_2F8B_u32 as i32;
    const WINCODEC_ERR_COMPONENT_NOT_FOUND: i32 = 0x8898_2F50_u32 as i32;
    if code == WINCODEC_ERR_COMPONENT_INITIALIZE_FAILURE || code == WINCODEC_ERR_COMPONENT_NOT_FOUND
    {
        DecodeError::HeicUnavailable
    } else {
        DecodeError::InvalidImage
    }
}

#[cfg(windows)]
fn map_windows_decode_error(error: windows::core::Error) -> DecodeError {
    map_windows_heic_hresult(error.code().0)
}

#[cfg(windows)]
fn memory_stream(
    bytes: &[u8],
) -> Result<windows::Storage::Streams::InMemoryRandomAccessStream, DecodeError> {
    use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};

    let stream = InMemoryRandomAccessStream::new().map_err(|_| DecodeError::InvalidImage)?;
    let writer = DataWriter::CreateDataWriter(&stream).map_err(|_| DecodeError::InvalidImage)?;
    writer
        .WriteBytes(bytes)
        .map_err(|_| DecodeError::InvalidImage)?;
    writer
        .StoreAsync()
        .map_err(|_| DecodeError::InvalidImage)?
        .join()
        .map_err(|_| DecodeError::InvalidImage)?;
    writer
        .FlushAsync()
        .map_err(|_| DecodeError::InvalidImage)?
        .join()
        .map_err(|_| DecodeError::InvalidImage)?;
    let _ = writer.DetachStream();
    stream.Seek(0).map_err(|_| DecodeError::InvalidImage)?;
    Ok(stream)
}

/// Decodes any stream the Windows Imaging Component can open, shrinking the
/// result so its longest edge is at most `max_edge`. BitmapTransform scales in
/// the raw image axes, so a 90/270-degree EXIF orientation swaps the scaled
/// width and height while the output keeps the oriented axes.
#[cfg(windows)]
fn decode_bitmap_stream<P>(stream: P, max_edge: u32) -> Result<DynamicImage, DecodeError>
where
    P: windows::core::Param<windows::Storage::Streams::IRandomAccessStream>,
{
    use windows::Graphics::Imaging::{
        BitmapAlphaMode, BitmapDecoder, BitmapPixelFormat, BitmapTransform, ColorManagementMode,
        ExifOrientationMode,
    };

    let decoder = BitmapDecoder::CreateAsync(stream)
        .map_err(map_windows_decode_error)?
        .join()
        .map_err(map_windows_decode_error)?;
    let raw_width = decoder.PixelWidth().map_err(map_windows_decode_error)?;
    let raw_height = decoder.PixelHeight().map_err(map_windows_decode_error)?;
    validate_dimensions(u64::from(raw_width), u64::from(raw_height))?;
    let oriented_width = decoder
        .OrientedPixelWidth()
        .map_err(map_windows_decode_error)?;
    let oriented_height = decoder
        .OrientedPixelHeight()
        .map_err(map_windows_decode_error)?;
    validate_dimensions(u64::from(oriented_width), u64::from(oriented_height))?;

    let transform = BitmapTransform::new().map_err(|_| DecodeError::InvalidImage)?;
    let max_edge = max_edge.max(1);
    let longest = oriented_width.max(oriented_height);
    let (output_width, output_height) = if longest > max_edge {
        let scale = f64::from(max_edge) / f64::from(longest);
        let width = ((f64::from(oriented_width) * scale).round() as u32).max(1);
        let height = ((f64::from(oriented_height) * scale).round() as u32).max(1);
        let swapped_axes =
            oriented_width == raw_height && oriented_height == raw_width && raw_width != raw_height;
        let (scaled_raw_width, scaled_raw_height) = if swapped_axes {
            (height, width)
        } else {
            (width, height)
        };
        transform
            .SetScaledWidth(scaled_raw_width)
            .map_err(map_windows_decode_error)?;
        transform
            .SetScaledHeight(scaled_raw_height)
            .map_err(map_windows_decode_error)?;
        (width, height)
    } else {
        (oriented_width, oriented_height)
    };
    validate_dimensions(u64::from(output_width), u64::from(output_height))?;

    let pixels = decoder
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Bgra8,
            BitmapAlphaMode::Straight,
            &transform,
            ExifOrientationMode::RespectExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )
        .map_err(map_windows_decode_error)?
        .join()
        .map_err(map_windows_decode_error)?
        .DetachPixelData()
        .map_err(map_windows_decode_error)?;
    let pixel_bytes = pixels.as_slice();
    let expected = (output_width as usize)
        .checked_mul(output_height as usize)
        .and_then(|count| count.checked_mul(4))
        .ok_or(DecodeError::TooManyPixels)?;
    if pixel_bytes.len() != expected {
        return Err(DecodeError::InvalidImage);
    }
    let mut rgba = Vec::with_capacity(expected);
    for chunk in pixel_bytes.as_chunks::<4>().0 {
        rgba.extend_from_slice(&[chunk[2], chunk[1], chunk[0], chunk[3]]);
    }
    let image =
        RgbaImage::from_raw(output_width, output_height, rgba).ok_or(DecodeError::InvalidImage)?;
    Ok(DynamicImage::ImageRgba8(image))
}

#[cfg(windows)]
fn decode_heic(bytes: &[u8]) -> Result<DynamicImage, DecodeError> {
    use windows::Graphics::Imaging::BitmapDecoder;

    let decoder_available = (|| -> windows::core::Result<bool> {
        let heif_id = BitmapDecoder::HeifDecoderId()?;
        let decoders = BitmapDecoder::GetDecoderInformationEnumerator()?;
        let count = decoders.Size()?;
        for index in 0..count {
            if decoders.GetAt(index)?.CodecId()? == heif_id {
                return Ok(true);
            }
        }
        Ok(false)
    })()
    .unwrap_or(false);
    if !decoder_available {
        return Err(DecodeError::HeicUnavailable);
    }
    let stream = memory_stream(bytes)?;
    decode_bitmap_stream(&stream, MAX_DECODE_LONG_EDGE_PX)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn decode_heic(_bytes: &[u8]) -> Result<DynamicImage, DecodeError> {
    Err(DecodeError::HeicUnavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_size_50_megapixel_phone_photo_is_allowed() {
        assert!(validate_dimensions(8192, 6144).is_ok());
    }

    #[test]
    fn limits_are_stated_and_checked_before_decoding() {
        assert_eq!(MAX_IMAGE_BYTES, 64 * 1024 * 1024);
        assert_eq!(MAX_IMAGE_PIXELS, 52_000_000);
        assert_eq!(MAX_DECODE_LONG_EDGE_PX, 4000);
        assert!(validate_dimensions(0, 10).is_err());
        assert!(validate_dimensions(10, 0).is_err());
        assert!(validate_dimensions(10_000, 5_200).is_ok());
        assert!(validate_dimensions(10_000, 5_201).is_err());
        assert!(validate_dimensions(20_001, 1).is_err());
    }

    #[test]
    fn windows_heic_component_errors_map_to_unavailable_only() {
        assert_eq!(
            map_windows_heic_hresult(0x8898_2F8B_u32 as i32),
            DecodeError::HeicUnavailable
        );
        assert_eq!(
            map_windows_heic_hresult(0x8898_2F50_u32 as i32),
            DecodeError::HeicUnavailable
        );
        assert_eq!(
            map_windows_heic_hresult(0x8898_2F04_u32 as i32),
            DecodeError::InvalidImage
        );
        assert_eq!(
            map_windows_heic_hresult(0x8000_4005_u32 as i32),
            DecodeError::InvalidImage
        );
    }

    #[cfg(all(test, windows))]
    #[test]
    fn windows_scaled_oriented_jpeg_keeps_quadrants() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("oriented.jpg");
        let bytes = std::fs::read(&path).expect("oriented fixture");
        let stream = memory_stream(&bytes).expect("memory stream");
        let image = decode_bitmap_stream(&stream, 20).expect("scaled decode");
        assert_eq!((image.width(), image.height()), (10, 20));
        let rgba = image.to_rgba8();
        let top_left = rgba.get_pixel(2, 5).0;
        assert!(
            top_left[2] > top_left[0] + 40 && top_left[2] > top_left[1] + 40,
            "top-left should be blue: {top_left:?}"
        );
        let top_right = rgba.get_pixel(7, 5).0;
        assert!(
            top_right[0] > top_right[1] + 40 && top_right[0] > top_right[2] + 40,
            "top-right should be red: {top_right:?}"
        );
        let bottom_left = rgba.get_pixel(2, 15).0;
        assert!(
            bottom_left[0] > bottom_left[2] + 40 && bottom_left[1] > bottom_left[2] + 40,
            "bottom-left should be yellow: {bottom_left:?}"
        );
        let bottom_right = rgba.get_pixel(7, 15).0;
        assert!(
            bottom_right[1] > bottom_right[0] + 40 && bottom_right[1] > bottom_right[2] + 40,
            "bottom-right should be green: {bottom_right:?}"
        );
    }

    #[test]
    fn see_through_pixels_are_blended_onto_white_in_bgra_order() {
        let clear =
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(1, 1, image::Rgba([0, 0, 0, 0])));
        assert_eq!(bgra_on_white(&clear), vec![255, 255, 255, 255]);

        let half =
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(1, 1, image::Rgba([0, 0, 0, 128])));
        assert_eq!(bgra_on_white(&half), vec![127, 127, 127, 255]);

        let red =
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255])));
        assert_eq!(bgra_on_white(&red), vec![0, 0, 255, 255]);

        let rgb =
            DynamicImage::ImageRgb8(image::RgbImage::from_pixel(2, 1, image::Rgb([12, 34, 56])));
        assert_eq!(bgra_on_white(&rgb), vec![56, 34, 12, 255, 56, 34, 12, 255]);
    }

    #[test]
    fn shrink_to_long_edge_keeps_aspect_and_small_images() {
        let wide = DynamicImage::new_rgb8(4001, 1);
        let shrunk = shrink_to_long_edge(wide).expect("shrunk image");
        assert_eq!((shrunk.width(), shrunk.height()), (4000, 1));
        let small = DynamicImage::new_rgb8(3, 2);
        let same = shrink_to_long_edge(small).expect("unchanged image");
        assert_eq!((same.width(), same.height()), (3, 2));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn rgb_on_white_borrows_rgb_and_blends_transparency_onto_white() {
        let image =
            DynamicImage::ImageRgb8(image::RgbImage::from_pixel(2, 1, image::Rgb([12, 34, 56])));
        let (width, height, pixels) = rgb_on_white(&image).expect("rgb pixels");
        assert_eq!((width, height), (2, 1));
        assert!(matches!(pixels, ReadingPixels::Borrowed(_)));
        assert_eq!(pixels.as_slice(), &[12, 34, 56, 12, 34, 56]);

        let transparent = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            2,
            1,
            image::Rgba([0, 0, 0, 0]),
        ));
        let (_, _, pixels) = rgb_on_white(&transparent).expect("transparent rgb");
        assert_eq!(pixels.as_slice(), &[255, 255, 255, 255, 255, 255]);

        let half_black = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            1,
            1,
            image::Rgba([0, 0, 0, 128]),
        ));
        let (_, _, pixels) = rgb_on_white(&half_black).expect("half rgb");
        assert_eq!(pixels.as_slice(), &[127, 127, 127]);

        let luma = DynamicImage::ImageLuma8(image::GrayImage::from_pixel(1, 1, image::Luma([42])));
        let (_, _, pixels) = rgb_on_white(&luma).expect("luma rgb");
        assert_eq!(pixels.as_slice(), &[42, 42, 42]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn rgb_on_white_refuses_absurd_dimensions_before_allocating() {
        let too_wide = DynamicImage::new_rgb8(MAX_DECODE_LONG_EDGE_PX + 1, 1);
        assert_eq!(
            rgb_on_white(&too_wide).unwrap_err(),
            DecodeError::TooManyPixels
        );
        let empty = DynamicImage::new_rgb8(0, 1);
        assert_eq!(rgb_on_white(&empty).unwrap_err(), DecodeError::ZeroSize);
        let picture = DynamicImage::new_rgb8(2, 1);
        let (_, _, pixels) = rgb_on_white(&picture).expect("small rgb image");
        assert_eq!(pixels.as_slice().len(), 6);
        let owned = pixels.as_slice().to_vec();
        assert!(cg_image_from_rgb_owned(2, 1, owned.clone()).is_some());
        assert!(cg_image_from_rgb_owned(2, 1, vec![0u8; 5]).is_none());
        assert!(cg_image_from_rgb_owned(2, 2, owned).is_none());
    }

    #[test]
    fn heic_brand_detection_ignores_other_iso_media() {
        assert!(is_heic(b"\0\0\0\x18ftypheic\0\0\0\0heicmif1"));
        assert!(is_heic(b"\0\0\0\x18ftypmif1\0\0\0\0mif1heic"));
        assert!(!is_heic(b"\0\0\0\x14ftypmp41\0\0\0\0mp41"));
        assert!(!is_heic(b"\0\0\0\x18ftypavif\0\0\0\0avifmif1"));
    }
}
