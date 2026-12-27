//! Validated still PNG payloads and terminal inline-image encoding (iTerm2 OSC 1337 and Kitty
//! graphics protocol).

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use std::fmt;
use std::io::Cursor;

/// Maximum accepted raw PNG input size (8 MiB).
const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;
/// Maximum accepted image width or height in pixels.
const MAX_DIM: u32 = 4096;
/// Maximum accepted pixel count (`width * height`).
const MAX_PIXELS: u64 = 4_000_000;
/// Maximum decoded pixel buffer size (4M pixels * 4 bytes RGBA8).
const MAX_PIXEL_BYTES: usize = 4_000_000 * 4;
/// Cap on internal decoder allocations.
const MAX_DECODE_BYTES: usize = 24 * 1024 * 1024;

/// Maximum output width in terminal cells.
const MAX_COLS: usize = 76;
/// Minimum usable width in terminal cells.
const MIN_COLS: usize = 12;
/// Minimum usable height in terminal cells.
const MIN_ROWS: usize = 4;

/// Kitty graphics protocol chunk limit (must be <= 4096 and a multiple of 4).
const KITTY_CHUNK: usize = 4096;

/// Standard 8-byte PNG file signature.
const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// Terminal inline image wire protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageProtocol {
    /// iTerm2 OSC 1337 inline image protocol.
    Iterm,
    /// Kitty terminal graphics protocol (direct PNG transmission).
    Kitty,
}

/// A validated, re-encoded still PNG image ready for terminal display.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    width: u32,
    height: u32,
    png: Vec<u8>,
}

impl fmt::Debug for Picture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Picture")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("bytes", &self.png.len())
            .finish()
    }
}

impl Picture {
    /// Validate and re-encode a still PNG image.
    ///
    /// Rejects inputs larger than 8 MiB, images wider or taller than 4096 px or with more than
    /// 4 million pixels, corrupt CRCs, animation chunks (APNG), truncated or malformed streams,
    /// and strips all ancillary metadata by re-encoding only the decoded pixels.
    pub fn from_png(bytes: &[u8]) -> Option<Self> {
        let sanitized = sanitize_png(bytes)?;
        let mut limits = png::Limits::default();
        limits.bytes = MAX_DECODE_BYTES;
        let mut decoder = png::Decoder::new_with_limits(Cursor::new(sanitized), limits);
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().ok()?;
        let info = reader.info();
        let (width, height) = (info.width, info.height);
        if !valid_dims(width, height) || info.is_animated() {
            return None;
        }
        let buf_size = reader.output_buffer_size()?;
        if buf_size == 0 || buf_size > MAX_PIXEL_BYTES {
            return None;
        }
        let mut buf = vec![0u8; buf_size];
        let out = reader.next_frame(&mut buf).ok()?;
        if out.width != width || out.height != height || out.bit_depth != png::BitDepth::Eight {
            return None;
        }
        let channels = match out.color_type {
            png::ColorType::Grayscale => 1,
            png::ColorType::GrayscaleAlpha => 2,
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
            png::ColorType::Indexed => return None,
        };
        let expected_line = (width as usize).checked_mul(channels)?;
        let expected = expected_line.checked_mul(height as usize)?;
        if out.line_size != expected_line || expected > buf.len() {
            return None;
        }
        // The terminal displays at most 76 columns. Average source pixels in
        // small blocks to avoid sending a multi-megabyte render to the terminal.
        // Write into the decoded buffer. Each source row is read before reuse.
        let step = width.div_ceil(960).max(height.div_ceil(540)) as usize;
        let mut size = expected;
        if step > 1 {
            let (w, h) = (width as usize, height as usize);
            let alpha = channels == 2 || channels == 4;
            let colors = channels - usize::from(alpha);
            size = 0;
            for y in (0..h).step_by(step) {
                for x in (0..w).step_by(step) {
                    let mut sum = [0u32; 3];
                    let mut weight = 0;
                    let mut count = 0;
                    for row in y..(y + step).min(h) {
                        for col in x..(x + step).min(w) {
                            let at = (row * w + col) * channels;
                            let a = if alpha { u32::from(buf[at + colors]) } else { 1 };
                            weight += a;
                            count += 1;
                            for i in 0..colors {
                                sum[i] += u32::from(buf[at + i]) * a;
                            }
                        }
                    }
                    for value in &sum[..colors] {
                        buf[size] = ((value + weight / 2) / weight.max(1)) as u8;
                        size += 1;
                    }
                    if alpha {
                        buf[size] = ((weight + count / 2) / count) as u8;
                        size += 1;
                    }
                }
            }
        }
        let (width, height) = (width.div_ceil(step as u32), height.div_ceil(step as u32));
        let encoded = encode_png(width, height, out.color_type, &buf[..size])?;
        Some(Self { width, height, png: encoded })
    }

    /// Build a validated still PNG from raw 8-bit RGB pixels (`width * height * 3` bytes).
    pub fn from_rgb(width: u32, height: u32, rgb: &[u8]) -> Option<Self> {
        if !valid_dims(width, height) {
            return None;
        }
        let expected = (width as usize).checked_mul(height as usize)?.checked_mul(3)?;
        if rgb.len() != expected {
            return None;
        }
        let encoded = encode_png(width, height, png::ColorType::Rgb, rgb)?;
        Some(Self { width, height, png: encoded })
    }

    /// Fit this picture into `max_cols x max_rows` cells while preserving its aspect ratio under
    /// an approximate 2:1 cell height-to-width ratio. Returns `None` if there is not enough room.
    pub(crate) fn fit(&self, max_cols: usize, max_rows: usize) -> Option<(usize, usize)> {
        let max_cols = max_cols.min(MAX_COLS);
        if max_cols < MIN_COLS || max_rows < MIN_ROWS {
            return None;
        }
        let pw = u128::from(self.width);
        let ph = u128::from(self.height);
        let mc = max_cols as u128;
        let mr = max_rows as u128;
        // Visual ratio of (cols, rows) is cols / (2 * rows) because terminal cells are ~2:1 tall.
        let (cols, rows) = if mc * ph <= 2 * mr * pw {
            let cols = max_cols;
            let rows = ((cols as u128) * ph + pw) / (2 * pw);
            (cols, (rows as usize).clamp(1, max_rows))
        } else {
            let rows = max_rows;
            let cols = (2 * (rows as u128) * pw + ph / 2) / ph;
            ((cols as usize).clamp(1, max_cols), rows)
        };
        Some((cols, rows))
    }

    /// Encode the wire control sequence(s) for displaying this picture at the current cursor
    /// position in `cols x rows` cells. Only base64 of the re-encoded PNG is placed in the stream.
    pub(crate) fn encode_sequence(&self, protocol: ImageProtocol, cols: usize, rows: usize) -> String {
        let b64 = STANDARD.encode(&self.png);
        match protocol {
            ImageProtocol::Iterm => format!(
                "\x1b]1337;File=inline=1;size={};width={cols};height={rows};preserveAspectRatio=1:{b64}\x07",
                self.png.len(),
            ),
            ImageProtocol::Kitty => encode_kitty(&b64, cols, rows),
        }
    }
}

fn valid_dims(width: u32, height: u32) -> bool {
    width > 0
        && height > 0
        && width <= MAX_DIM
        && height <= MAX_DIM
        && u64::from(width) * u64::from(height) <= MAX_PIXELS
}

fn encode_png(width: u32, height: u32, color: png::ColorType, pixels: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(color);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(pixels).ok()?;
    writer.finish().ok()?;
    Some(out)
}

fn encode_kitty(b64: &str, cols: usize, rows: usize) -> String {
    let chunks: Vec<&[u8]> = b64.as_bytes().chunks(KITTY_CHUNK).collect();
    let last = chunks.len().saturating_sub(1);
    let mut out = String::with_capacity(b64.len() + chunks.len() * 48);
    for (i, chunk) in chunks.iter().enumerate() {
        let more = usize::from(i < last);
        let payload = std::str::from_utf8(chunk).expect("base64 is ASCII");
        if i == 0 {
            out.push_str(&format!("\x1b_Ga=T,f=100,q=2,C=1,c={cols},r={rows},m={more};{payload}\x1b\\"));
        } else {
            out.push_str(&format!("\x1b_Gm={more},q=2;{payload}\x1b\\"));
        }
    }
    out
}

/// Validate every PNG chunk's framing, dimensions, and CRC-32, reject animation/unknown critical
/// chunks and trailing data, and return a clean byte buffer keeping only the chunks needed for
/// still-image decoding (`IHDR`, `PLTE`, `tRNS`, `IDAT`, `IEND`) so compressed metadata chunks
/// (`zTXt`, `iTXt`, `iCCP`) can never expand inside the decoder.
fn sanitize_png(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() < PNG_SIG.len() + 12 || bytes.len() > MAX_SOURCE_BYTES || !bytes.starts_with(PNG_SIG) {
        return None;
    }
    let mut kept = Vec::with_capacity(bytes.len());
    kept.extend_from_slice(PNG_SIG);
    let mut pos = PNG_SIG.len();
    let mut first = true;
    let mut seen_idat = false;
    let mut seen_iend = false;

    while pos < bytes.len() {
        let header = bytes.get(pos..pos + 8)?;
        let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
        // PNG chunk lengths are restricted to 2^31 - 1.
        if len > 0x7FFF_FFFF {
            return None;
        }
        let kind: [u8; 4] = [header[4], header[5], header[6], header[7]];
        if !kind.iter().all(|b| b.is_ascii_alphabetic()) {
            return None;
        }
        let data_start = pos + 8;
        let data_end = data_start.checked_add(len as usize)?;
        let crc_end = data_end.checked_add(4)?;
        let data = bytes.get(data_start..data_end)?;
        let crc_bytes = bytes.get(data_end..crc_end)?;
        let expected_crc = u32::from_be_bytes([crc_bytes[0], crc_bytes[1], crc_bytes[2], crc_bytes[3]]);
        if crc32(&kind, data) != expected_crc {
            return None;
        }

        if first {
            if &kind != b"IHDR" || len != 13 {
                return None;
            }
            let width = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
            let height = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
            if !valid_dims(width, height) {
                return None;
            }
            first = false;
        } else if &kind == b"IHDR" {
            return None;
        }

        // Reject APNG animation chunks.
        if matches!(&kind, b"acTL" | b"fcTL" | b"fdAT") {
            return None;
        }

        // Reject unknown critical chunks (bit 5 of first byte is 0 for critical chunks).
        let critical = (kind[0] & 0x20) == 0;
        let keep = matches!(&kind, b"IHDR" | b"PLTE" | b"tRNS" | b"IDAT" | b"IEND");
        if critical && !keep {
            return None;
        }

        if &kind == b"IDAT" {
            seen_idat = true;
        }
        if &kind == b"IEND" {
            if len != 0 || crc_end != bytes.len() {
                return None;
            }
            seen_iend = true;
        }

        if keep {
            kept.extend_from_slice(&bytes[pos..crc_end]);
        }
        pos = crc_end;
        if seen_iend {
            break;
        }
    }

    if !seen_idat || !seen_iend || pos != bytes.len() {
        return None;
    }
    Some(kept)
}

fn crc32(chunk_type: &[u8; 4], data: &[u8]) -> u32 {
    let mut crc = crc32fast::Hasher::new();
    crc.update(chunk_type);
    crc.update(data);
    crc.finalize()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(12 + data.len());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        out.extend_from_slice(&crc32(kind, data).to_be_bytes());
        out
    }

    fn rgb_png(width: u32, height: u32) -> Vec<u8> {
        let mut rgb = Vec::with_capacity((width * height * 3) as usize);
        for y in 0..height {
            for x in 0..width {
                rgb.push((x * 17) as u8);
                rgb.push((y * 31) as u8);
                rgb.push(((x ^ y) * 13) as u8);
            }
        }
        encode_png(width, height, png::ColorType::Rgb, &rgb).unwrap()
    }

    fn insert_before_iend(png_bytes: &[u8], extra: &[u8]) -> Vec<u8> {
        let iend_len = 12;
        let split = png_bytes.len() - iend_len;
        let mut out = Vec::with_capacity(png_bytes.len() + extra.len());
        out.extend_from_slice(&png_bytes[..split]);
        out.extend_from_slice(extra);
        out.extend_from_slice(&png_bytes[split..]);
        out
    }

    #[test]
    fn crc32_matches_standard_vectors() {
        assert_eq!(crc32(b"IEND", &[]), 0xAE42_6082);
        assert_eq!(crc32(b"1234", b"56789"), 0xCBF4_3926);
    }

    #[test]
    fn from_rgb_and_from_png_round_trip_and_strip_metadata() {
        let pic = Picture::from_rgb(4, 2, &[
            10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120,
            130, 140, 150, 160, 170, 180, 190, 200, 210, 220, 230, 240,
        ]).unwrap();
        // Inject an attacker tEXt chunk containing terminal escape sequences.
        let text_chunk = chunk(b"tEXt", b"Comment\0\x1b]52;c;cHdu\x07attacker");
        let with_meta = insert_before_iend(&pic.png, &text_chunk);
        assert!(with_meta.windows(8).any(|w| w == b"attacker"));

        let cleaned = Picture::from_png(&with_meta).unwrap();
        assert_eq!((cleaned.width, cleaned.height), (4, 2));
        assert!(!cleaned.png.windows(4).any(|w| w == b"tEXt"));
        assert!(!cleaned.png.windows(8).any(|w| w == b"attacker"));

        // Decoded pixels match the original RGB buffer.
        let mut reader = png::Decoder::new(Cursor::new(&cleaned.png)).read_info().unwrap();
        let mut buf = vec![0u8; reader.output_buffer_size().unwrap()];
        let out = reader.next_frame(&mut buf).unwrap();
        assert_eq!((out.width, out.height), (4, 2));
        assert_eq!(&buf[..3], &[10, 20, 30]);
        assert_eq!(&buf[21..24], &[220, 230, 240]);
    }

    #[test]
    fn large_previews_keep_the_aspect_ratio_and_do_not_mix_in_invisible_colors() {
        let photo = Picture::from_png(&rgb_png(1600, 900)).unwrap();
        assert_eq!((photo.width, photo.height), (800, 450));
        let mut pixels = [255, 0, 0, 255, 0, 0, 255, 0].repeat(480);
        pixels.extend_from_slice(&[50, 90, 130, 255]);
        let odd = encode_png(961, 1, png::ColorType::Rgba, &pixels).unwrap();
        let tiny = Picture::from_png(&odd).unwrap();
        assert_eq!((tiny.width, tiny.height), (481, 1));
        let mut decoder = png::Decoder::new(Cursor::new(tiny.png)).read_info().unwrap();
        let mut row = vec![0; 481 * 4];
        decoder.next_frame(&mut row).unwrap();
        assert_eq!(&row[..4], &[255, 0, 0, 128]);
        assert_eq!(&row[480 * 4..], &[50, 90, 130, 255]);
    }

    #[test]
    fn rejects_invalid_dimensions_oversized_sources_bad_crc_truncation_and_apng() {
        // Zero dims, oversized dims, pixel count over 4M, mismatched rgb length.
        assert!(Picture::from_rgb(0, 1, &[]).is_none());
        assert!(Picture::from_rgb(1, 0, &[]).is_none());
        assert!(Picture::from_rgb(4097, 1, &[]).is_none());
        assert!(Picture::from_rgb(1, 4097, &[]).is_none());
        assert!(Picture::from_rgb(2001, 2000, &[]).is_none());
        assert!(Picture::from_rgb(2, 2, &[0u8; 11]).is_none());

        // Over 8 MiB source rejected before decoding.
        let mut huge = rgb_png(2, 2);
        huge.resize(MAX_SOURCE_BYTES + 1, 0);
        assert!(Picture::from_png(&huge).is_none());

        // Non-PNG / empty rejected.
        assert!(Picture::from_png(&[]).is_none());
        assert!(Picture::from_png(b"not a png").is_none());

        let valid = rgb_png(8, 6);

        // Corrupt CRC rejected.
        let mut bad_crc = valid.clone();
        let last = bad_crc.len() - 1;
        bad_crc[last] ^= 0x01;
        assert!(Picture::from_png(&bad_crc).is_none());

        // Truncated stream rejected.
        assert!(Picture::from_png(&valid[..valid.len() - 1]).is_none());
        assert!(Picture::from_png(&valid[..valid.len() - 12]).is_none());

        // Trailing bytes after IEND rejected.
        let mut trailing = valid.clone();
        trailing.extend_from_slice(b"extra");
        assert!(Picture::from_png(&trailing).is_none());

        // APNG animation chunk rejected even with valid CRC.
        let actl = chunk(b"acTL", &[0, 0, 0, 2, 0, 0, 0, 0]);
        let apng = insert_before_iend(&valid, &actl);
        assert!(Picture::from_png(&apng).is_none());

        // Fake oversized IHDR (> 4096 or > 4M pixels) rejected before allocation.
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&4097u32.to_be_bytes());
        ihdr.extend_from_slice(&1u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
        let mut wide_png = PNG_SIG.to_vec();
        wide_png.extend_from_slice(&chunk(b"IHDR", &ihdr));
        wide_png.extend_from_slice(&chunk(b"IDAT", &[0]));
        wide_png.extend_from_slice(&chunk(b"IEND", &[]));
        assert!(Picture::from_png(&wide_png).is_none());

        let mut ihdr4m = Vec::new();
        ihdr4m.extend_from_slice(&2001u32.to_be_bytes());
        ihdr4m.extend_from_slice(&2000u32.to_be_bytes());
        ihdr4m.extend_from_slice(&[8, 2, 0, 0, 0]);
        let mut many_png = PNG_SIG.to_vec();
        many_png.extend_from_slice(&chunk(b"IHDR", &ihdr4m));
        many_png.extend_from_slice(&chunk(b"IDAT", &[0]));
        many_png.extend_from_slice(&chunk(b"IEND", &[]));
        assert!(Picture::from_png(&many_png).is_none());

        // Unknown critical chunk rejected.
        let bad_crit = insert_before_iend(&valid, &chunk(b"AbCd", b"hi"));
        assert!(Picture::from_png(&bad_crit).is_none());

        // Decompression bomb in zTXt ancillary chunk is stripped instead of expanding.
        let fake_ztxt = insert_before_iend(&valid, &chunk(b"zTXt", b"Bomb\0\0not-even-zlib"));
        assert!(Picture::from_png(&fake_ztxt).is_some());
    }

    #[test]
    fn fit_preserves_aspect_ratio_and_respects_caps() {
        let wide = Picture::from_rgb(160, 90, &vec![0u8; 160 * 90 * 3]).unwrap();
        assert_eq!(wide.fit(120, 40), Some((76, 21)));
        assert_eq!(wide.fit(79, 21), Some((75, 21)));
        assert_eq!(wide.fit(79, 20), Some((71, 20)));
        assert_eq!(wide.fit(11, 20), None);
        assert_eq!(wide.fit(76, 3), None);

        let square = Picture::from_rgb(100, 100, &vec![0u8; 100 * 100 * 3]).unwrap();
        assert_eq!(square.fit(79, 20), Some((40, 20)));
    }

    #[test]
    fn kitty_chunks_stay_within_limit_and_decode_back() {
        // Large enough PNG to require multiple 4096-char Kitty chunks.
        let mut rgb = vec![0u8; 120 * 80 * 3];
        let mut state = 1u32;
        for byte in &mut rgb {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            *byte = (state >> 24) as u8;
        }
        let pic = Picture::from_rgb(120, 80, &rgb).unwrap();
        let seq = pic.encode_sequence(ImageProtocol::Kitty, 48, 16);
        let chunks: Vec<&str> = seq.split("\x1b\\").filter(|s| !s.is_empty()).collect();
        assert!(chunks.len() >= 2, "expected multiple chunks, got {}", chunks.len());

        let mut joined = String::new();
        for (i, part) in chunks.iter().enumerate() {
            let body = part.strip_prefix("\x1b_G").unwrap();
            let (params, payload) = body.split_once(';').unwrap();
            assert!(payload.len() <= KITTY_CHUNK);
            if i + 1 < chunks.len() {
                assert_eq!(payload.len() % 4, 0);
                assert!(params.contains("m=1"));
            } else {
                assert!(params.contains("m=0"));
            }
            assert!(params.contains("q=2"));
            if i == 0 {
                assert!(params.contains("a=T"));
                assert!(params.contains("f=100"));
                assert!(params.contains("C=1"));
                assert!(params.contains("c=48"));
                assert!(params.contains("r=16"));
            }
            joined.push_str(payload);
        }
        let decoded = STANDARD.decode(joined).unwrap();
        assert_eq!(decoded, pic.png);
    }
}
