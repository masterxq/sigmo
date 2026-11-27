// SPDX-License-Identifier: AGPL-3.0-or-later
//! Generated pictures and sounds of the demo data: profile pictures, photos, a sticker and voice messages.
//! Deterministic for a seed, so screenshots stay the same.

use std::io::Cursor;

use image::{ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

/// Motif of a profile or group picture.
#[derive(Clone, Copy)]
pub enum Avatar {
    Portrait,
    Mountains,
    Sun,
    Leaf,
    Bokeh,
}

/// Motif of a photo.
#[derive(Clone, Copy)]
pub enum Photo {
    Food,
    Lake,
    Forest,
    Sunset,
    City,
}

type Color = [u8; 3];

fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    [0, 1, 2].map(|i| (f32::from(a[i]) * (1.0 - t) + f32::from(b[i]) * t) as u8)
}

fn shade(c: Color, f: f32) -> Color {
    c.map(|v| (f32::from(v) * f).clamp(0.0, 255.0) as u8)
}

fn encode(img: image::DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    let img = if format == ImageFormat::Jpeg { image::DynamicImage::ImageRgb8(img.to_rgb8()) } else { img };
    img.write_to(&mut out, format).expect("encoding to memory does not fail");
    out.into_inner()
}

fn inside_circle(x: f32, y: f32, cx: f32, cy: f32, r: f32) -> bool {
    (x - cx).powi(2) + (y - cy).powi(2) <= r * r
}

/// A square PNG profile picture (256 px) from two colours.
pub fn avatar(kind: Avatar, a: Color, b: Color, seed: u64) -> Vec<u8> {
    const N: u32 = 256;
    let mut rng = StdRng::seed_from_u64(seed);
    let spots: Vec<(f32, f32, f32)> =
        (0..7).map(|_| (rng.random::<f32>() * N as f32, rng.random::<f32>() * N as f32, 18.0 + rng.random::<f32>() * 40.0)).collect();
    let img = RgbImage::from_fn(N, N, |x, y| {
        let (fx, fy) = (x as f32, y as f32);
        let t = (fx + fy) / (2.0 * N as f32);
        let mut c = mix(a, b, t);
        match kind {
            Avatar::Portrait => {
                let skin = mix([0xf1, 0xd3, 0xb8], a, 0.15);
                if inside_circle(fx, fy, 128.0, 105.0, 48.0) {
                    c = skin;
                } else if fy > 170.0 && inside_circle(fx, fy, 128.0, 270.0, 100.0) {
                    c = shade(b, 0.8);
                }
            }
            Avatar::Mountains => {
                let ridge = 150.0 + 40.0 * ((fx / 37.0).sin() + (fx / 13.0).cos() * 0.4);
                if fy > ridge {
                    c = shade(mix(b, [0x40, 0x60, 0x50], 0.5), 0.9 - (fy - ridge) / 600.0);
                }
                if fy < ridge && fy > ridge - 14.0 && ridge < 150.0 {
                    c = [0xf4, 0xf4, 0xf4];
                }
            }
            Avatar::Sun => {
                if inside_circle(fx, fy, 128.0, 128.0, 58.0) {
                    c = mix([0xff, 0xe0, 0x80], b, 0.2);
                } else if ((fy - 128.0).atan2(fx - 128.0) * 6.0).sin() > 0.6 && inside_circle(fx, fy, 128.0, 128.0, 100.0) {
                    c = mix(c, [0xff, 0xf0, 0xc0], 0.5);
                }
            }
            Avatar::Leaf => {
                let (u, v) = ((fx - 128.0) / 90.0, (fy - 128.0) / 50.0);
                let (r, s) = ((u + v) * 0.707, (v - u) * 0.707 * 1.8);
                if r * r + s * s <= 1.0 {
                    c = if s.abs() < 0.04 { shade(b, 0.7) } else { mix(b, [0x9f, 0xd8, 0x8a], (1.0 - r) / 3.0) };
                }
            }
            Avatar::Bokeh => {
                for &(cx, cy, r) in &spots {
                    if inside_circle(fx, fy, cx, cy, r) {
                        c = mix(c, [0xff, 0xff, 0xff], 0.25);
                    }
                }
            }
        }
        Rgb(c)
    });
    encode(img.into(), ImageFormat::Png)
}

/// A JPEG photo of `w` x `h` pixels.
pub fn photo(kind: Photo, w: u32, h: u32, seed: u64) -> Vec<u8> {
    let mut rng = StdRng::seed_from_u64(seed);
    let blobs: Vec<(f32, f32, f32)> =
        (0..24).map(|_| (rng.random::<f32>(), rng.random::<f32>(), 0.02 + rng.random::<f32>() * 0.06)).collect();
    let (sky_top, sky_low, ground): (Color, Color, Color) = match kind {
        Photo::Food => ([0xe9, 0xd8, 0xc0], [0xd8, 0xc0, 0xa0], [0xb0, 0x3a, 0x2e]),
        Photo::Lake => ([0x6f, 0xa8, 0xdc], [0xcf, 0xe6, 0xf5], [0x3b, 0x6e, 0x8f]),
        Photo::Forest => ([0x9c, 0xc5, 0xa1], [0xdc, 0xee, 0xd6], [0x2f, 0x5d, 0x34]),
        Photo::Sunset => ([0x3a, 0x2c, 0x6b], [0xf6, 0x9a, 0x4c], [0x2a, 0x1e, 0x2e]),
        Photo::City => ([0x8e, 0xb8, 0xe5], [0xe8, 0xd5, 0xc4], [0x55, 0x5a, 0x66]),
    };
    let img = RgbImage::from_fn(w, h, |x, y| {
        let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
        let c = match kind {
            Photo::Food => {
                let d = ((u - 0.5).powi(2) + (v - 0.5).powi(2) * (w as f32 / h as f32).powi(2)).sqrt();
                if d < 0.3 {
                    let yolk = blobs.iter().take(4).any(|&(bx, by, r)| (u - (0.35 + bx * 0.3)).powi(2) + (v - (0.35 + by * 0.3)).powi(2) < r * r * 0.5);
                    if yolk { [0xf5, 0xc0, 0x30] } else { mix(ground, [0xe0, 0x60, 0x40], d * 2.0) }
                } else if d < 0.33 {
                    [0x30, 0x30, 0x30]
                } else {
                    mix(sky_top, sky_low, v)
                }
            }
            Photo::City => {
                let col = (u * 14.0) as usize % blobs.len();
                let top = 0.35 + blobs[col].1 * 0.35;
                if v > top {
                    let window = (u * 70.0).fract() < 0.4 && (v * 60.0).fract() < 0.5;
                    if window { [0xf3, 0xe0, 0x9a] } else { shade(ground, 0.8 + blobs[col].0 * 0.4) }
                } else {
                    mix(sky_top, sky_low, v / top)
                }
            }
            _ => {
                let horizon = 0.55 + 0.06 * (u * 9.0 + seed as f32).sin();
                if v < horizon {
                    let mut c = mix(sky_top, sky_low, v / horizon);
                    if matches!(kind, Photo::Sunset) && (u - 0.5).powi(2) + (v - horizon).powi(2) < 0.01 {
                        c = [0xff, 0xd0, 0x70];
                    }
                    c
                } else {
                    let depth = (v - horizon) / (1.0 - horizon);
                    let tree = matches!(kind, Photo::Forest)
                        && blobs.iter().any(|&(bx, _, r)| (u - bx).abs() < r * 0.6 * (1.0 - depth) + 0.004);
                    if tree { shade(ground, 0.6) } else { shade(ground, 0.75 + 0.35 * depth) }
                }
            }
        };
        Rgb(c)
    });
    encode(img.into(), ImageFormat::Jpeg)
}

/// A PNG sticker (512 px, transparent background): a round face.
pub fn sticker(color: Color) -> Vec<u8> {
    const N: u32 = 512;
    let img = RgbaImage::from_fn(N, N, |x, y| {
        let (fx, fy) = (x as f32, y as f32);
        if !inside_circle(fx, fy, 256.0, 256.0, 220.0) {
            return Rgba([0, 0, 0, 0]);
        }
        let eye = inside_circle(fx, fy, 186.0, 200.0, 26.0) || inside_circle(fx, fy, 326.0, 200.0, 26.0);
        let d = ((fx - 256.0).powi(2) + (fy - 270.0).powi(2)).sqrt();
        let mouth = fy > 290.0 && (d - 120.0).abs() < 12.0;
        let c = if eye || mouth { [0x3a, 0x2a, 0x1a] } else { mix(color, shade(color, 0.8), fy / N as f32) };
        Rgba([c[0], c[1], c[2], 255])
    });
    encode(img.into(), ImageFormat::Png)
}

/// A WAV voice message (16 kHz mono) of `ms` milliseconds: syllable-like tones.
pub fn voice(ms: u32, seed: u64) -> Vec<u8> {
    const RATE: u32 = 16_000;
    let mut rng = StdRng::seed_from_u64(seed);
    let samples = RATE * ms / 1000;
    let mut freq = 180.0 + rng.random::<f32>() * 80.0;
    let mut pcm = Vec::with_capacity(samples as usize * 2);
    for i in 0..samples {
        if i % (RATE / 4) == 0 {
            freq = 150.0 + rng.random::<f32>() * 150.0;
        }
        let t = i as f32 / RATE as f32;
        let env = 0.5 * (1.0 - (2.0 * std::f32::consts::PI * (t % 0.25) / 0.25).cos());
        let v = (9000.0 * env * (2.0 * std::f32::consts::PI * freq * t).sin()) as i16;
        pcm.extend_from_slice(&v.to_le_bytes());
    }
    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    out.extend_from_slice(&pcm);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_media_decode() {
        let a = avatar(Avatar::Portrait, [0x5b, 0x8d, 0xd6], [0x2a, 0x4a, 0x8a], 1);
        assert_eq!(image::load_from_memory(&a).unwrap().width(), 256);
        let p = photo(Photo::Lake, 320, 200, 2);
        let img = image::load_from_memory(&p).unwrap();
        assert_eq!((img.width(), img.height()), (320, 200));
        assert!(image::load_from_memory(&sticker([0xff, 0xc8, 0x3d])).is_ok());
        assert_eq!(crate::audio::duration_ms(&voice(3100, 1)), Some(3100));
        assert_eq!(photo(Photo::City, 64, 48, 5), photo(Photo::City, 64, 48, 5));
    }
}
