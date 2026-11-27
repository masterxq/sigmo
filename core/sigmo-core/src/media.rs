// SPDX-License-Identifier: AGPL-3.0-or-later
//! Image helpers: thumbnails for received pictures, avatars scaled down for upload.

use std::io::Cursor;

use anyhow::{Context, Result};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageReader};

/// Longest edge of a thumbnail in pixels.
pub const THUMB_EDGE: u32 = 320;
/// Longest edge of an uploaded avatar in pixels (as Signal-Android).
pub const AVATAR_EDGE: u32 = 640;
/// Images larger than this are not decoded (pixel count), to bound memory use on the phone.
const MAX_PIXELS: u64 = 40_000_000;

fn decode(bytes: &[u8]) -> Result<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_PIXELS * 4);
    reader.limits(limits);
    let (w, h) = reader.into_dimensions().context("unknown image format")?;
    anyhow::ensure!(u64::from(w) * u64::from(h) <= MAX_PIXELS, "image too large");
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_PIXELS * 4);
    reader.limits(limits);
    Ok(reader.decode()?)
}

fn jpeg(img: &DynamicImage, quality: u8) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let rgb = img.to_rgb8();
    JpegEncoder::new_with_quality(&mut out, quality).encode_image(&rgb)?;
    Ok(out)
}

/// Width and height of an encoded image without decoding the pixels.
#[cfg(test)]
fn dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok()
}

/// A JPEG thumbnail (longest edge `THUMB_EDGE`) and the original dimensions.
pub fn thumbnail(bytes: &[u8]) -> Result<(Vec<u8>, u32, u32)> {
    let img = decode(bytes)?;
    let (w, h) = (img.width(), img.height());
    let thumb = if w.max(h) > THUMB_EDGE { img.thumbnail(THUMB_EDGE, THUMB_EDGE) } else { img };
    Ok((jpeg(&thumb, 80)?, w, h))
}

/// Reads an image file and returns it as JPEG with the longest edge at most `AVATAR_EDGE`.
pub fn avatar_from_file(path: &str) -> Result<Vec<u8>> {
    let bytes = std::fs::read(path).with_context(|| format!("cannot read {path}"))?;
    let img = decode(&bytes)?;
    let img = if img.width().max(img.height()) > AVATAR_EDGE { img.thumbnail(AVATAR_EDGE, AVATAR_EDGE) } else { img };
    jpeg(&img, 85)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(w, h, image::Rgb([200, 10, 10])));
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    #[test]
    fn thumbnail_keeps_aspect() {
        let (thumb, w, h) = thumbnail(&png(1000, 500)).unwrap();
        assert_eq!((w, h), (1000, 500));
        assert_eq!(dimensions(&thumb), Some((THUMB_EDGE, THUMB_EDGE / 2)));
        let (thumb, _, _) = thumbnail(&png(20, 10)).unwrap();
        assert_eq!(dimensions(&thumb), Some((20, 10)));
        assert!(thumbnail(b"not an image").is_err());
    }

    #[test]
    fn avatar_is_scaled_jpeg() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.png");
        std::fs::write(&p, png(2000, 1000)).unwrap();
        let out = avatar_from_file(p.to_str().unwrap()).unwrap();
        assert_eq!(&out[..2], &[0xff, 0xd8]);
        assert_eq!(dimensions(&out), Some((AVATAR_EDGE, AVATAR_EDGE / 2)));
    }
}
