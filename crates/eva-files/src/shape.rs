//! What the bytes of a picture say about it: how large it is, whether it moves, and whether its end is
//! missing.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

/// The width and height of a PNG, JPEG, GIF or WebP picture in pixels.
pub fn picture_size(path: &Path) -> Option<(u32, u32)> {
    let mut file = BufReader::new(File::open(path).ok()?);
    let mut head = [0; 30];
    let mut got = 0;
    while got < head.len() {
        match file.read(&mut head[got..]).ok()? {
            0 => break,
            read => got += read,
        }
    }
    let head = &head[..got];
    let small = |at: usize| Some(u32::from(u16::from_le_bytes(head.get(at..at + 2)?.try_into().ok()?)));
    let large = |at: usize| Some(u32::from_be_bytes(head.get(at..at + 4)?.try_into().ok()?));
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some((large(16)?, large(20)?)).filter(|_| &head[12..16] == b"IHDR");
    }
    if head.starts_with(b"GIF8") {
        return Some((small(6)?, small(8)?));
    }
    if head.starts_with(b"\xff\xd8") {
        return jpeg_size(&mut file);
    }
    if !head.starts_with(b"RIFF") || head.get(8..12)? != b"WEBP" {
        return None;
    }
    match head.get(12..16)? {
        b"VP8 " => Some((small(26)? & 0x3fff, small(28)? & 0x3fff)),
        b"VP8L" => {
            let bits = u32::from_le_bytes(head.get(21..25)?.try_into().ok()?);
            Some(((bits & 0x3fff) + 1, (bits >> 14 & 0x3fff) + 1))
        }
        b"VP8X" => {
            let side = |at: usize| Some(u32::from_le_bytes([*head.get(at)?, *head.get(at + 1)?, *head.get(at + 2)?, 0]) + 1);
            Some((side(24)?, side(27)?))
        }
        _ => None,
    }
}

/// The size stands behind the parts with the data of the camera, which can be long.
fn jpeg_size(file: &mut BufReader<File>) -> Option<(u32, u32)> {
    file.seek(SeekFrom::Start(2)).ok()?;
    loop {
        let mut mark = [0; 4];
        file.read_exact(&mut mark).ok()?;
        // A mark can have any number of 0xff in front.
        if mark[0] == 0xff && mark[1] == 0xff {
            file.seek_relative(-3).ok()?;
            continue;
        }
        let length = u16::from_be_bytes([mark[2], mark[3]]);
        if mark[0] != 0xff || length < 2 {
            return None;
        }
        if matches!(mark[1], 0xc0..=0xcf) && !matches!(mark[1], 0xc4 | 0xc8 | 0xcc) {
            let mut size = [0; 5];
            file.read_exact(&mut size).ok()?;
            let side = |at: usize| u32::from(u16::from_be_bytes([size[at], size[at + 1]]));
            return Some((side(3), side(1)));
        }
        file.seek_relative(i64::from(length) - 2).ok()?;
    }
}

/// Whether this is a GIF with more than one picture.
pub fn is_moving(bytes: &[u8]) -> bool {
    bytes.starts_with(b"GIF8") && gif_pictures(bytes) > 1
}

/// How many pictures a GIF holds. The count ends at two.
fn gif_pictures(bytes: &[u8]) -> usize {
    let colours = |at: usize| bytes.get(at).map_or(0, |packed| if packed & 0x80 == 0 { 0 } else { 3 << ((packed & 7) + 1) });
    let after_blocks = |mut at: usize| {
        while let Some(length) = bytes.get(at).filter(|length| **length > 0) {
            at += 1 + usize::from(*length);
        }
        at + 1
    };
    let (mut at, mut count) = (13 + colours(10), 0);
    while count < 2 {
        at = match bytes.get(at) {
            Some(0x21) => after_blocks(at + 2),
            Some(0x2c) => {
                count += 1;
                after_blocks(at + 11 + colours(at + 9))
            }
            _ => break,
        };
    }
    count
}

/// Whether the end of a picture is missing, as after a download that broke off.
pub fn is_cut_off(bytes: &[u8]) -> bool {
    let end = &bytes[bytes.len().saturating_sub(64 * 1024)..];
    let holds = |mark: &[u8]| end.windows(mark.len()).any(|part| part == mark);
    match crate::image_type(bytes) {
        Some("image/png") => !holds(b"IEND"),
        Some("image/jpeg") => !holds(b"\xff\xd9"),
        Some("image/webp") => bytes.get(4..8).is_none_or(|size| u32::from_le_bytes(size.try_into().unwrap_or_default()) as usize + 8 > bytes.len()),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gif(pictures: usize) -> Vec<u8> {
        let mut gif = b"GIF89a\x20\0\x10\0\x80\0\0abcdef".to_vec();
        gif.extend(b"\x21\xff\x0bNETSCAPE2.0\x03\x01\0\0\0");
        for _ in 0..pictures {
            // The bytes of a picture can look like the beginning of another one.
            gif.extend(b"\x2c\0\0\0\0\x20\0\x10\0\0\x02\x03\x2c\x2c\x2c\0");
        }
        gif.push(0x3b);
        gif
    }

    #[test]
    fn the_first_bytes_tell_how_large_a_picture_is() {
        let dir = tempfile::tempdir().unwrap();
        let size = |bytes: &[u8]| {
            std::fs::write(dir.path().join("it"), bytes).unwrap();
            picture_size(&dir.path().join("it"))
        };
        assert_eq!(size(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\x0d\x80\0\0\x08\xba"), Some((3456, 2234)));
        assert_eq!(size(&gif(1)), Some((32, 16)));
        let camera = [&b"\xff\xe1\xff\xf0"[..], &[0xff; 0xffee]].concat();
        let jpeg = [&b"\xff\xd8"[..], &camera, b"\xff\xff\xc4\0\x03\0\xff\xc2\0\x11\x08\x04\x38\x07\x80\x03"].concat();
        assert_eq!(size(&jpeg), Some((1920, 1080)));
        assert_eq!(size(b"RIFF\0\0\0\0WEBPVP8 \0\0\0\0\0\0\0\x9d\x01\x2a\x20\x03\x58\x02"), Some((800, 600)));
        assert_eq!(size(b"RIFF\0\0\0\0WEBPVP8X\0\0\0\0\0\0\0\0\x1f\x03\0\x57\x02\0"), Some((800, 600)));
        assert_eq!(size(b"RIFF\0\0\0\0WEBPVP8L\0\0\0\0\x2f\x1f\xc3\x95\0\0\0\0\0\0"), Some((800, 600)));
        for nothing in [&b"\x89PNG\r\n\x1a\nblue"[..], b"\xff\xd8\xff", b"RIFF", b"plain text", b""] {
            assert_eq!(size(nothing), None, "{nothing:?}");
        }
    }

    #[test]
    fn a_moving_gif_is_told_apart_from_a_still_one() {
        assert!(is_moving(&gif(2)) && is_moving(&gif(9)));
        assert!(!is_moving(&gif(1)) && !is_moving(&gif(0)) && !is_moving(b"GIF89a") && !is_moving(b"plain text"));
    }

    #[test]
    fn a_picture_without_its_end_is_noticed() {
        assert!(is_cut_off(b"\x89PNG\r\n\x1a\nhalf") && !is_cut_off(b"\x89PNG\r\n\x1a\nall\0\0\0\0IEND\xae\x42\x60\x82"));
        assert!(is_cut_off(b"\xff\xd8\xff\xe0half") && !is_cut_off(b"\xff\xd8\xff\xe0all\xff\xd9\0\0"));
        assert!(is_cut_off(b"RIFF\x20\0\0\0WEBPVP8 ") && !is_cut_off(b"RIFF\x08\0\0\0WEBPVP8 "));
        assert!(!is_cut_off(b"%PDF-1.7") && !is_cut_off(&gif(1)));
    }
}
