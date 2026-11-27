// SPDX-License-Identifier: AGPL-3.0-or-later
//! Playing time of audio attachments, read from the container without decoding. Covers the formats Signal
//! clients record voice messages in: AAC in ADTS frames (Android), MPEG-4 audio (iOS) and Ogg with Opus or
//! Vorbis, and uncompressed WAV.

/// Files larger than this are not read for their duration.
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Playing time in milliseconds, or None for other formats and broken files.
pub fn duration_ms(bytes: &[u8]) -> Option<u64> {
    if bytes.len() >= 8 && &bytes[4..8] == b"ftyp" {
        return mp4_duration_ms(bytes);
    }
    if bytes.starts_with(b"OggS") {
        return ogg_duration_ms(bytes);
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE") {
        return wav_duration_ms(bytes);
    }
    adts_duration_ms(skip_id3(bytes))
}

/// Like `duration_ms`, for a file.
pub fn file_duration_ms(path: &str) -> Option<u64> {
    let len = std::fs::metadata(path).ok()?.len();
    if len > MAX_FILE_BYTES {
        return None;
    }
    duration_ms(&std::fs::read(path).ok()?)
}

/// RIFF/WAVE: size of the `data` chunk divided by the byte rate of the `fmt ` chunk.
fn wav_duration_ms(b: &[u8]) -> Option<u64> {
    let (mut at, mut byte_rate) = (12usize, None);
    while at + 8 <= b.len() {
        let id = &b[at..at + 4];
        let len = le_u32(b, at + 4)? as usize;
        match id {
            b"fmt " => byte_rate = le_u32(b, at + 16).filter(|r| *r > 0),
            b"data" => return Some(len as u64 * 1000 / u64::from(byte_rate?)),
            _ => {}
        }
        at = at.checked_add(8 + len + (len & 1))?;
    }
    None
}

fn be_u32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn be_u64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

fn le_u16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn le_u32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn le_u64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// An ID3v2 tag in front of ADTS frames.
fn skip_id3(b: &[u8]) -> &[u8] {
    if b.len() >= 10 && b.starts_with(b"ID3") {
        let size = b[6..10].iter().fold(0usize, |acc, x| (acc << 7) | usize::from(x & 0x7f));
        return b.get(10 + size..).unwrap_or_default();
    }
    b
}

const ADTS_RATES: [u64; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];

/// AAC in ADTS frames: 1024 samples per raw data block, the frames are counted.
fn adts_duration_ms(b: &[u8]) -> Option<u64> {
    let mut pos = 0usize;
    let mut samples = 0u64;
    let mut rate = 0u64;
    while pos + 7 <= b.len() {
        let h = &b[pos..pos + 7];
        if h[0] != 0xff || h[1] & 0xf6 != 0xf0 {
            break;
        }
        let r = *ADTS_RATES.get(usize::from((h[2] >> 2) & 0x0f))?;
        if rate != 0 && r != rate {
            break;
        }
        rate = r;
        let len = (usize::from(h[3] & 0x03) << 11) | (usize::from(h[4]) << 3) | usize::from(h[5] >> 5);
        if len < 7 {
            break;
        }
        samples += 1024 * (u64::from(h[6] & 0x03) + 1);
        pos += len;
    }
    (samples > 0 && rate > 0).then(|| samples * 1000 / rate)
}

/// Boxes of an MPEG-4 file: (type, payload).
fn mp4_boxes(b: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut pos = 0usize;
    std::iter::from_fn(move || {
        let size = be_u32(b, pos)? as usize;
        let kind = b.get(pos + 4..pos + 8)?;
        let (header, size) = match size {
            0 => (8, b.len() - pos),
            1 => (16, usize::try_from(be_u64(b, pos + 8)?).ok()?),
            s => (8, s),
        };
        if size < header {
            return None;
        }
        let payload = b.get(pos + header..pos.checked_add(size)?)?;
        pos += size;
        Some((kind, payload))
    })
}

/// MPEG-4: duration and time scale of the movie header (`moov/mvhd`).
fn mp4_duration_ms(b: &[u8]) -> Option<u64> {
    let (_, moov) = mp4_boxes(b).find(|(k, _)| *k == b"moov")?;
    let (_, mvhd) = mp4_boxes(moov).find(|(k, _)| *k == b"mvhd")?;
    let (scale, duration) = match mvhd.first()? {
        0 => (u64::from(be_u32(mvhd, 12)?), u64::from(be_u32(mvhd, 16)?)),
        1 => (u64::from(be_u32(mvhd, 20)?), be_u64(mvhd, 24)?),
        _ => return None,
    };
    (scale > 0).then(|| duration.saturating_mul(1000) / scale)
}

/// Ogg: granule position of the last page, in samples (Opus: 48 kHz after the pre-skip; Vorbis: its rate).
fn ogg_duration_ms(b: &[u8]) -> Option<u64> {
    // The first packet of the first page identifies the codec.
    let segments = usize::from(*b.get(26)?);
    let first = b.get(27 + segments..)?;
    let (rate, skip) = if first.starts_with(b"OpusHead") {
        (48_000u64, u64::from(le_u16(first, 10)?))
    } else if first.starts_with(b"\x01vorbis") {
        (u64::from(le_u32(first, 12)?), 0)
    } else {
        return None;
    };
    let last = (0..=b.len().saturating_sub(27)).rev().find(|&i| b[i..].starts_with(b"OggS"))?;
    let granule = le_u64(b, last + 6)?;
    if granule == u64::MAX || rate == 0 {
        return None;
    }
    Some(granule.saturating_sub(skip) * 1000 / rate)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ADTS frames of `len` bytes each at 44.1 kHz, one raw data block per frame.
    fn adts(frames: usize) -> Vec<u8> {
        let len = 20usize;
        let mut out = Vec::new();
        for _ in 0..frames {
            let mut h = vec![0xff, 0xf1, (1 << 6) | (4 << 2), 0x80, 0, 0, 0xfc];
            h[3] |= ((len >> 11) & 0x03) as u8;
            h[4] = ((len >> 3) & 0xff) as u8;
            h[5] = (((len & 0x07) << 5) | 0x1f) as u8;
            h.resize(len, 0);
            out.extend(h);
        }
        out
    }

    fn mp4_box(kind: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut out = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend(kind);
        out.extend(payload);
        out
    }

    fn ogg_page(granule: u64, packet: &[u8]) -> Vec<u8> {
        let mut out = b"OggS".to_vec();
        out.extend([0, 0]);
        out.extend(granule.to_le_bytes());
        out.extend([0u8; 12]);
        out.push(1);
        out.push(packet.len() as u8);
        out.extend(packet);
        out
    }

    #[test]
    fn adts_counts_frames() {
        // 431 frames * 1024 samples / 44100 Hz = 10.0078 s.
        assert_eq!(duration_ms(&adts(431)), Some(10_007));
        let mut tagged = b"ID3\x04\x00\x00\x00\x00\x00\x02xx".to_vec();
        tagged.extend(adts(43));
        assert_eq!(duration_ms(&tagged), Some(998));
        assert_eq!(duration_ms(b"plain text, no audio"), None);
        assert_eq!(duration_ms(&[]), None);
    }

    #[test]
    fn mp4_movie_header() {
        let mut mvhd = vec![0u8; 100];
        mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
        mvhd[16..20].copy_from_slice(&7400u32.to_be_bytes());
        let mut file = mp4_box(b"ftyp", b"M4A \0\0\0\0");
        file.extend(mp4_box(b"moov", &mp4_box(b"mvhd", &mvhd)));
        assert_eq!(duration_ms(&file), Some(7400));
        // Truncated: no answer, no panic.
        assert_eq!(duration_ms(&file[..40]), None);
    }

    #[test]
    fn ogg_opus_and_vorbis() {
        let mut head = b"OpusHead\x01\x01".to_vec();
        head.extend(312u16.to_le_bytes());
        head.extend([0u8; 7]);
        let mut file = ogg_page(0, &head);
        file.extend(ogg_page(0, b"OpusTags"));
        file.extend(ogg_page(48_000 * 3 + 312, b"audio"));
        assert_eq!(duration_ms(&file), Some(3000));

        let mut ident = b"\x01vorbis\0\0\0\0\x01".to_vec();
        ident.extend(44_100u32.to_le_bytes());
        ident.extend([0u8; 13]);
        let mut file = ogg_page(0, &ident);
        file.extend(ogg_page(44_100 * 2, b"audio"));
        assert_eq!(duration_ms(&file), Some(2000));
    }
}
