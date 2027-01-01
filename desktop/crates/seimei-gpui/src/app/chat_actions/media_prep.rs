//! Attachment validation and image preparation matching web/chat.js limits.
//! Enforces 6 images / 10 files / 50 MB limits, 1568 px JPEG 0.85 resize, and animated GIF <= 5 MB detection.

use std::io::Cursor;

use base64::Engine as _;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView, ImageReader, RgbaImage};

pub const MAX_IMAGES: usize = 6;
pub const MAX_FILES: usize = 10;
pub const MAX_FILE_BYTES: usize = 50 * 1024 * 1024;
pub const MAX_GIF_BYTES: usize = 5 * 1024 * 1024;
pub const MAX_MODEL_BYTES: usize = 3_500_000;
pub const MAX_IMAGE_DIM: u32 = 1568;
pub const JPEG_QUALITY: u8 = 85;

pub fn is_image_ext(ext: &str) -> bool {
    matches!(ext.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif")
}

/// Returns true when `bytes` is a valid GIF87a/GIF89a container with more than one image frame.
pub fn is_animated_gif(bytes: &[u8]) -> bool {
    if bytes.len() < 14 || (&bytes[0..6] != b"GIF87a" && &bytes[0..6] != b"GIF89a") {
        return false;
    }
    let packed = bytes[10];
    let mut pos = 13usize;
    if packed & 0x80 != 0 {
        let gct_size = 3usize * (1usize << ((packed & 0x07) + 1));
        pos = pos.saturating_add(gct_size);
    }
    let mut frames = 0u32;
    while pos < bytes.len() {
        match bytes[pos] {
            0x2C => {
                // Image Descriptor: 10 bytes + optional Local Color Table + LZW sub-blocks.
                frames += 1;
                if frames > 1 {
                    return true;
                }
                if pos + 10 > bytes.len() {
                    break;
                }
                let lct_packed = bytes[pos + 9];
                pos += 10;
                if lct_packed & 0x80 != 0 {
                    let lct_size = 3usize * (1usize << ((lct_packed & 0x07) + 1));
                    pos = pos.saturating_add(lct_size);
                }
                // LZW minimum code size byte
                pos = pos.saturating_add(1);
                pos = skip_gif_sub_blocks(bytes, pos);
            }
            0x21 => {
                // Extension introducer + label + sub-blocks.
                pos = pos.saturating_add(2);
                pos = skip_gif_sub_blocks(bytes, pos);
            }
            0x3B => break, // Trailer
            _ => break,
        }
    }
    false
}

fn skip_gif_sub_blocks(bytes: &[u8], mut pos: usize) -> usize {
    while pos < bytes.len() {
        let len = bytes[pos] as usize;
        pos += 1;
        if len == 0 {
            break;
        }
        pos = pos.saturating_add(len);
    }
    pos
}

/// Prepares an image file for Chat send: preserves animated GIFs <= 5 MB, downscales other images to <= 1568px JPEG 0.85.
pub fn prepare_image_bytes(name: &str, bytes: &[u8]) -> Result<String, String> {
    if bytes.is_empty() {
        return Err(format!("{name} is empty"));
    }
    if bytes.len() > MAX_FILE_BYTES {
        return Err(format!("{name} exceeds the 50 MB limit"));
    }
    if is_animated_gif(bytes) {
        if bytes.len() > MAX_GIF_BYTES {
            return Err(format!("{name} is an animated GIF larger than 5 MB"));
        }
        return Ok(base64::engine::general_purpose::STANDARD.encode(bytes));
    }
    // Check dimensions from the image header first to avoid decoding pixels when no resize/reencode is needed.
    if bytes.len() <= MAX_MODEL_BYTES
        && let Ok(reader) = ImageReader::new(Cursor::new(bytes)).with_guessed_format()
        && let Ok((w, h)) = reader.into_dimensions()
        && w <= MAX_IMAGE_DIM
        && h <= MAX_IMAGE_DIM
    {
        return Ok(base64::engine::general_purpose::STANDARD.encode(bytes));
    }
    let img = image::load_from_memory(bytes).map_err(|e| format!("Couldn't read image {name}: {e}"))?;
    let (w, h) = img.dimensions();
    if w <= MAX_IMAGE_DIM && h <= MAX_IMAGE_DIM && bytes.len() <= MAX_MODEL_BYTES {
        return Ok(base64::engine::general_purpose::STANDARD.encode(bytes));
    }
    resize_and_encode_jpeg(img)
}

/// Encodes raw RGBA pixels (e.g. from clipboard paste) to a resized JPEG 0.85 base64 string.
pub fn prepare_rgba_image(width: u32, height: u32, rgba: Vec<u8>) -> Result<String, String> {
    let buf = RgbaImage::from_raw(width, height, rgba).ok_or_else(|| "Invalid clipboard image buffer".to_string())?;
    resize_and_encode_jpeg(DynamicImage::ImageRgba8(buf))
}

fn resize_and_encode_jpeg(img: DynamicImage) -> Result<String, String> {
    let (w, h) = img.dimensions();
    let img = if w > MAX_IMAGE_DIM || h > MAX_IMAGE_DIM {
        img.resize(MAX_IMAGE_DIM, MAX_IMAGE_DIM, FilterType::Lanczos3)
    } else {
        img
    };
    let rgb = img.into_rgb8();
    let mut out = Vec::new();
    let mut enc = JpegEncoder::new_with_quality(Cursor::new(&mut out), JPEG_QUALITY);
    enc.encode(rgb.as_raw(), rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8)
        .map_err(|e| format!("JPEG encode failed: {e}"))?;
    Ok(base64::engine::general_purpose::STANDARD.encode(&out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resizes_oversized_image_to_1568_jpeg() {
        let img = RgbaImage::from_pixel(2400, 1200, image::Rgba([40, 120, 200, 255]));
        let b64 = prepare_rgba_image(2400, 1200, img.into_raw()).expect("encodes");
        let raw = base64::engine::general_purpose::STANDARD.decode(&b64).expect("valid b64");
        let decoded = image::load_from_memory(&raw).expect("valid jpeg");
        assert_eq!(decoded.dimensions(), (1568, 784));
    }

    #[test]
    fn detects_animated_gif_with_two_frames() {
        // Minimal 1x1 GIF89a with two Image Descriptors.
        let mut gif = Vec::new();
        gif.extend_from_slice(b"GIF89a");
        gif.extend_from_slice(&[1, 0, 1, 0, 0x00, 0, 0]); // Logical Screen Descriptor (no GCT)
        // Frame 1
        gif.push(0x2C);
        gif.extend_from_slice(&[0, 0, 0, 0, 1, 0, 1, 0, 0x00]);
        gif.extend_from_slice(&[2, 2, 0x4C, 0x01, 0]); // LZW min code size + sub-block + terminator
        // Frame 2
        gif.push(0x2C);
        gif.extend_from_slice(&[0, 0, 0, 0, 1, 0, 1, 0, 0x00]);
        gif.extend_from_slice(&[2, 2, 0x4C, 0x01, 0]);
        gif.push(0x3B);
        assert!(is_animated_gif(&gif));

        // Single-frame GIF is not animated.
        let mut single = Vec::new();
        single.extend_from_slice(b"GIF89a");
        single.extend_from_slice(&[1, 0, 1, 0, 0x00, 0, 0]);
        single.push(0x2C);
        single.extend_from_slice(&[0, 0, 0, 0, 1, 0, 1, 0, 0x00]);
        single.extend_from_slice(&[2, 2, 0x4C, 0x01, 0]);
        single.push(0x3B);
        assert!(!is_animated_gif(&single));
    }
}
