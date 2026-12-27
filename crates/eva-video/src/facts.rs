//! What a video file says about itself. Only the few boxes that hold the length and the size are
//! read, so a file of any length takes a moment.
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// The video files that Eva takes. A file is recognised by its first bytes, never by its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Mp4,
    Mov,
    WebM,
}

impl Kind {
    /// The kind of the file that starts with `head`. 64 bytes are enough.
    pub fn of(head: &[u8]) -> Option<Self> {
        if head.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
            // Matroska starts the same way and names itself here.
            return head[..head.len().min(64)].windows(4).any(|w| w == b"webm").then_some(Self::WebM);
        }
        if head.get(4..8)? != b"ftyp" {
            return None;
        }
        let size = u32::from_be_bytes(head.get(..4)?.try_into().ok()?) as usize;
        let brands: Vec<&[u8]> = head[..size.min(head.len())].get(8..)?.chunks_exact(4).collect();
        let main = *brands.first()?;
        if main == b"qt  " {
            return Some(Self::Mov);
        }
        // Pictures and music come in the same wrapping.
        const NO_VIDEO: [&[u8]; 11] =
            [b"heic", b"heix", b"heim", b"heis", b"hevc", b"mif1", b"msf1", b"avif", b"avis", b"M4A ", b"M4B "];
        if NO_VIDEO.contains(&main) {
            return None;
        }
        let video = |brand: &[u8]| {
            [&b"iso"[..], b"mp4", b"avc1", b"M4V", b"3gp", b"dash", b"MSNV"].iter().any(|start| brand.starts_with(start))
        };
        brands.iter().enumerate().any(|(i, brand)| i != 1 && video(brand)).then_some(Self::Mp4)
    }

    pub fn of_file(path: &Path) -> std::io::Result<Option<Self>> {
        let mut head = Vec::new();
        File::open(path)?.take(64).read_to_end(&mut head)?;
        Ok(Self::of(&head))
    }

    pub fn mime(self) -> &'static str {
        match self {
            Self::Mp4 => "video/mp4",
            Self::Mov => "video/quicktime",
            Self::WebM => "video/webm",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mov => "mov",
            Self::WebM => "webm",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    /// `None` when the file does not say it, as with some recordings made in a browser.
    pub seconds: Option<f64>,
    pub width: u32,
    pub height: u32,
    pub sound: bool,
}

/// What the file says, or `None` when it is no video that Eva takes or is damaged.
pub fn facts(path: &Path) -> Option<Facts> {
    let mut file = File::open(path).ok()?;
    let end = file.metadata().ok()?.len();
    let found = match Kind::of_file(path).ok()?? {
        Kind::WebM => webm(&mut file, end),
        Kind::Mp4 | Kind::Mov => mp4(&mut file, end),
    }?;
    (found.width > 0 && found.height > 0).then_some(found)
}

/// A damaged file must not keep Eva busy.
const MOST_BOXES: usize = 4096;

fn bytes<const N: usize>(file: &mut File, at: u64) -> Option<[u8; N]> {
    let mut out = [0; N];
    file.seek(SeekFrom::Start(at)).ok()?;
    file.read_exact(&mut out).ok()?;
    Some(out)
}

fn number(file: &mut File, at: u64, wide: bool) -> Option<u64> {
    Some(if wide { u64::from_be_bytes(bytes(file, at)?) } else { u32::from_be_bytes(bytes(file, at)?).into() })
}

/// The boxes between two places: name, start of the content, end.
fn boxes(file: &mut File, mut at: u64, end: u64) -> Vec<([u8; 4], u64, u64)> {
    let mut out = Vec::new();
    while at + 8 <= end && out.len() < MOST_BOXES {
        let Some(head) = bytes::<8>(file, at) else { break };
        let (mut size, mut skip) = (u64::from(u32::from_be_bytes([head[0], head[1], head[2], head[3]])), 8);
        if size == 1 {
            let Some(long) = number(file, at + 8, true) else { break };
            (size, skip) = (long, 16);
        } else if size == 0 {
            size = end - at;
        }
        if size < skip || size > end - at {
            break;
        }
        out.push(([head[4], head[5], head[6], head[7]], at + skip, at + size));
        at += size;
    }
    out
}

fn mp4(file: &mut File, end: u64) -> Option<Facts> {
    let find = |list: &[([u8; 4], u64, u64)], name: &[u8; 4]| list.iter().find(|b| &b.0 == name).map(|b| (b.1, b.2));
    let top = boxes(file, 0, end);
    let (from, to) = find(&top, b"moov")?;
    let movie = boxes(file, from, to);
    let (head, _) = find(&movie, b"mvhd")?;
    let wide = bytes::<1>(file, head)?[0] == 1;
    let (scale_at, length_at) = if wide { (head + 20, head + 24) } else { (head + 12, head + 16) };
    let scale = number(file, scale_at, false)?;
    let mut length = number(file, length_at, wide)?;
    if length == 0 {
        // A file written piece by piece keeps its length somewhere else, or not at all.
        if let Some((from, to)) = find(&movie, b"mvex") {
            let extra = boxes(file, from, to);
            if let Some((at, _)) = find(&extra, b"mehd") {
                let wide = bytes::<1>(file, at)?[0] == 1;
                length = number(file, at + 4, wide)?;
            }
        }
    }
    let unknown = scale == 0 || length == 0 || length == u64::from(u32::MAX) || length == u64::MAX;
    let mut found = Facts { seconds: (!unknown).then(|| length as f64 / scale as f64), ..Facts::default() };
    for (_, from, to) in movie.iter().filter(|b| &b.0 == b"trak") {
        let track = boxes(file, *from, *to);
        let Some((media, media_end)) = find(&track, b"mdia") else { continue };
        let media = boxes(file, media, media_end);
        let Some((handler, _)) = find(&media, b"hdlr") else { continue };
        match &bytes::<4>(file, handler + 8)? {
            b"soun" => found.sound = true,
            b"vide" if found.width == 0 => {
                let (head, _) = find(&track, b"tkhd")?;
                let wide = bytes::<1>(file, head)?[0] == 1;
                let at = head + if wide { 88 } else { 76 };
                // Both are written with 16 bits after the point.
                let mut size = (number(file, at, false)? as u32 >> 16, number(file, at + 4, false)? as u32 >> 16);
                // A phone held upright records a turned picture and says so in the matrix.
                let turned = number(file, at - 36, false)? == 0 && number(file, at - 32, false)? != 0;
                if turned {
                    size = (size.1, size.0);
                }
                (found.width, found.height) = size;
            }
            _ => {}
        }
    }
    Some(found)
}

/// One number in the variable-length way of WebM. With `keep` its length bits stay, as in names.
fn vint(file: &mut File, at: u64, keep: bool) -> Option<(u64, u64)> {
    let first = bytes::<1>(file, at)?[0];
    let len = u64::from(first.leading_zeros()) + 1;
    if len > 8 {
        return None;
    }
    let mut value = if keep { u64::from(first) } else { u64::from(first) & ((1 << (8 - len)) - 1) };
    let mut all_ones = !keep && value == (1 << (8 - len)) - 1;
    for i in 1..len {
        let byte = bytes::<1>(file, at + i)?[0];
        all_ones &= byte == 0xff;
        value = (value << 8) | u64::from(byte);
    }
    Some((if all_ones { u64::MAX } else { value }, len))
}

fn elements(file: &mut File, mut at: u64, end: u64, until: u64) -> Vec<(u64, u64, u64)> {
    let mut out = Vec::new();
    while at < end && out.len() < MOST_BOXES {
        let Some((name, a)) = vint(file, at, true) else { break };
        let Some((size, b)) = vint(file, at + a, false) else { break };
        let from = at + a + b;
        let to = if size == u64::MAX { end } else { from.saturating_add(size).min(end) };
        out.push((name, from, to));
        if name == until {
            break;
        }
        at = to;
    }
    out
}

const SEGMENT: u64 = 0x1853_8067;
const CLUSTER: u64 = 0x1f43_b675;
const INFO: u64 = 0x1549_a966;
const TRACKS: u64 = 0x1654_ae6b;

fn webm(file: &mut File, end: u64) -> Option<Facts> {
    let (_, from, to) = *elements(file, 0, end, SEGMENT).iter().find(|e| e.0 == SEGMENT)?;
    let mut found = Facts::default();
    // Length and tracks are written before the first cluster, which holds the pictures.
    for (name, from, to) in elements(file, from, to, CLUSTER) {
        match name {
            INFO => {
                let list = elements(file, from, to, 0);
                let scale = list.iter().find(|e| e.0 == 0x002a_d7b1).and_then(|e| whole(file, e.1, e.2)).unwrap_or(1_000_000);
                found.seconds = list.iter().find(|e| e.0 == 0x4489).and_then(|e| match e.2 - e.1 {
                    4 => Some(f64::from(f32::from_be_bytes(bytes(file, e.1)?))),
                    8 => Some(f64::from_be_bytes(bytes(file, e.1)?)),
                    _ => None,
                }).map(|length| length * scale as f64 / 1e9).filter(|s| s.is_finite() && *s > 0.0);
            }
            TRACKS => {
                for (_, from, to) in elements(file, from, to, 0).into_iter().filter(|e| e.0 == 0xae) {
                    let track = elements(file, from, to, 0);
                    match track.iter().find(|e| e.0 == 0x83).and_then(|e| whole(file, e.1, e.2)) {
                        Some(2) => found.sound = true,
                        Some(1) if found.width == 0 => {
                            let (_, from, to) = *track.iter().find(|e| e.0 == 0xe0)?;
                            let size = elements(file, from, to, 0);
                            let mut side = |name| size.iter().find(|e| e.0 == name).and_then(|e| whole(file, e.1, e.2));
                            (found.width, found.height) = (side(0xb0)? as u32, side(0xba)? as u32);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    Some(found)
}

fn whole(file: &mut File, from: u64, to: u64) -> Option<u64> {
    let mut value = 0;
    for at in from..to.min(from + 8) {
        value = (value << 8) | u64::from(bytes::<1>(file, at)?[0]);
    }
    Some(value)
}
