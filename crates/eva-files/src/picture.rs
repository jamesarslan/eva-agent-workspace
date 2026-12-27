//! Pictures that a model does not take as they are: too large ones, and kinds such as HEIC. The web
//! page lets the browser make a copy, and the terminal asks a program of this computer.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use eva_video::Machine;

use crate::shape::picture_size;
use crate::{Kind, IMAGE_BYTES};

/// The same as on the web page. Models look at a smaller picture anyway.
const LONGEST_SIDE: u32 = 2048;

/// The name of a picture kind that has to be turned into another one first.
pub fn other_picture(head: &[u8]) -> Option<&'static str> {
    match head {
        [_, _, _, _, b'f', b't', b'y', b'p', b'h', b'e', ..] | [_, _, _, _, b'f', b't', b'y', b'p', b'm', b'i', b'f', ..] => Some("HEIC"),
        [_, _, _, _, b'f', b't', b'y', b'p', b'a', b'v', b'i', ..] => Some("AVIF"),
        [b'I', b'I', b'*', 0, ..] | [b'M', b'M', 0, b'*', ..] => Some("TIFF"),
        [b'B', b'M', _, _, _, _, 0, 0, 0, 0, ..] => Some("BMP"),
        _ => None,
    }
}

/// The endings that a copy of the picture at `path` can have, the best first. None for a picture that
/// goes as it is and for everything that is no picture.
fn endings(path: &Path) -> Option<(&'static [&'static str], bool)> {
    let mut head = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(std::fs::File::open(path).ok()?, 64), &mut head).ok()?;
    let size = std::fs::metadata(path).ok()?.len();
    match (crate::image_type(&head), other_picture(&head)) {
        // A smaller GIF would no longer move.
        (Some("image/gif"), _) => None,
        (Some(_), _) if size <= IMAGE_BYTES as u64 => None,
        // It may be see-through. A photo that was saved as one stays large.
        (Some("image/png"), _) => Some((&["png", "jpg"], false)),
        // ffmpeg can take one tile of such a picture for all of it.
        (_, Some("HEIC" | "AVIF")) => Some((&["jpg"], true)),
        (Some(_), _) | (_, Some(_)) => Some((&["jpg"], false)),
        _ => None,
    }
}

/// Whether the file is a picture that only goes along as a copy.
pub fn is_unfit(path: &Path) -> bool {
    endings(path).is_some()
}

/// A copy of the picture at `path` that a model takes, called like `copy` with the ending of its
/// kind. `None` when it goes as it is, when it is no picture, and when no program here can do it.
pub fn fitting(path: &Path, copy: &Path, machine: &dyn Machine, stop: &AtomicBool) -> Option<PathBuf> {
    let (endings, tiles) = endings(path)?;
    let programs: &[&str] = if tiles { &["sips", "magick"] } else { &PROGRAMS };
    made(path, copy, endings, programs, (IMAGE_BYTES as u64, LONGEST_SIDE), machine, stop)
}

const PROGRAMS: [&str; 3] = ["sips", "magick", "ffmpeg"];

/// A copy of the picture at `path` that has at most this many bytes and pixels on a side, beside it.
/// It is made once and stays until [`forget_copies`]. Of a picture that moves it holds the first
/// one. `None` when no program here can do it.
pub fn copy_within(path: &Path, (bytes, side): (u64, u32), machine: &dyn Machine, stop: &AtomicBool) -> Option<PathBuf> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    if let Some(copy) = kept_copy(path) {
        return Some(copy);
    }
    let mut head = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(std::fs::File::open(path).ok()?, 64), &mut head).ok()?;
    let endings: &[&str] = match crate::image_type(&head)? {
        "image/png" | "image/gif" => &["png", "jpg"],
        _ => &["jpg"],
    };
    // Some of the programs would also make a small picture larger.
    let side = picture_size(path).map_or(side, |(width, height)| width.max(height).min(side));
    // Two turns can want it at the same time.
    let place = path.with_extension(format!("{}-{}.new", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let new = made(path, &place, endings, &PROGRAMS, (bytes, side), machine, stop)?;
    let to = path.with_extension(format!("{COPY}.{}", new.extension()?.to_str()?));
    std::fs::rename(&new, &to).ok()?;
    Some(to)
}

const COPY: &str = "smaller";

fn copies(path: &Path) -> [PathBuf; 2] {
    ["png", "jpg"].map(|ending| path.with_extension(format!("{COPY}.{ending}")))
}

/// The copy that [`copy_within`] made of the picture at `path`.
pub fn kept_copy(path: &Path) -> Option<PathBuf> {
    copies(path).into_iter().find(|copy| copy.is_file())
}

/// Remove the copies of the picture at `path`, which goes away or becomes another one.
pub fn forget_copies(path: &Path) {
    for copy in copies(path) {
        let _ = std::fs::remove_file(copy);
    }
}

/// A copy made by the first of these programs that gets it within `bytes` and `side`.
fn made(
    path: &Path, copy: &Path, endings: &[&str], programs: &[&str], (bytes, side): (u64, u32), machine: &dyn Machine, stop: &AtomicBool,
) -> Option<PathBuf> {
    let from = std::fs::canonicalize(path).ok()?;
    for ending in endings {
        let to = copy.with_extension(ending);
        for name in programs {
            let Some(program) = machine.program(name) else { continue };
            let _ = std::fs::remove_file(&to);
            let made = machine.run(&program, &call(name, &from, &to, side), stop).is_ok();
            let fits = std::fs::metadata(&to).is_ok_and(|m| m.len() <= bytes)
                && picture_size(&to).is_none_or(|(width, height)| width.max(height) <= side);
            if made && fits && matches!(Kind::of_file(&to), Ok(Kind::Image(_))) {
                return Some(to);
            }
        }
        let _ = std::fs::remove_file(&to);
    }
    None
}

fn call(program: &str, from: &Path, to: &Path, side: u32) -> Vec<OsString> {
    let words = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
    let png = to.extension().is_some_and(|ending| ending == "png");
    match program {
        "sips" => {
            let kind = if png { words(&["-s", "format", "png"]) } else { words(&["-s", "format", "jpeg", "-s", "formatOptions", "90"]) };
            [kind, words(&["-Z", &side.to_string()]), vec![from.into(), "--out".into(), to.into()]].concat()
        }
        "magick" => {
            // Only the first picture of a file that holds several.
            let mut first = from.as_os_str().to_owned();
            first.push("[0]");
            [vec![first], words(&["-auto-orient", "-resize", &format!("{side}x{side}>"), "-quality", "90"]), vec![to.into()]].concat()
        }
        _ => {
            let scale = format!("scale='min({side},iw)':'min({side},ih)':force_original_aspect_ratio=decrease");
            [
                words(&["-nostdin", "-loglevel", "error", "-y", "-protocol_whitelist", "file", "-i"]),
                vec![from.into()],
                words(&["-frames:v", "1", "-vf", &scale, "-q:v", "3"]),
                vec![to.into()],
            ]
            .concat()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_video::Failed;
    use std::sync::Mutex;

    /// Has these programs. Each one writes a picture of this size.
    struct Makes(&'static [&'static str], usize, Mutex<Vec<String>>);

    impl Machine for Makes {
        fn program(&self, name: &str) -> Option<PathBuf> {
            self.0.contains(&name).then(|| name.into())
        }
        fn run(&self, program: &Path, args: &[OsString], _: &AtomicBool) -> Result<Vec<u8>, Failed> {
            self.2.lock().unwrap().push(program.display().to_string());
            let png = args.last().is_some_and(|to| to.to_string_lossy().ends_with("png"));
            let start: &[u8] = if png { b"\x89PNG\r\n\x1a\n" } else { b"\xff\xd8\xff" };
            std::fs::write(args.last().unwrap(), [start, &vec![0; if png { self.1 } else { 9 }]].concat()).unwrap();
            Ok(Vec::new())
        }
    }

    #[test]
    fn a_picture_that_is_too_large_or_of_another_kind_gets_a_copy_that_goes() {
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("copy");
        let try_it = |start: &[u8], size: usize, programs: &'static [&'static str], made: usize| {
            let path = dir.path().join("it");
            std::fs::write(&path, [start, &vec![0; size]].concat()).unwrap();
            let machine = Makes(programs, made, Mutex::default());
            let got = fitting(&path, &copy, &machine, &AtomicBool::new(false));
            (got.map(|path| path.extension().unwrap().to_string_lossy().into_owned()), machine.2.into_inner().unwrap())
        };
        let (png, heic) = (&b"\x89PNG\r\n\x1a\n"[..], &b"\0\0\0\x18ftypheic"[..]);
        let ran = |names: &[&str]| names.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        assert_eq!(try_it(png, 9, &["sips"], 9), (None, vec![]), "it goes as it is");
        assert_eq!(try_it(png, IMAGE_BYTES, &["sips", "ffmpeg"], 9), (Some("png".into()), ran(&["sips"])));
        assert_eq!(try_it(png, IMAGE_BYTES, &["ffmpeg"], IMAGE_BYTES), (Some("jpg".into()), ran(&["ffmpeg", "ffmpeg"])), "still too large");
        assert_eq!(try_it(heic, 9, &["magick"], 9), (Some("jpg".into()), ran(&["magick"])));
        assert_eq!(try_it(heic, 9, &["ffmpeg"], 9), (None, vec![]));
        assert_eq!(try_it(b"GIF89a", IMAGE_BYTES, &["sips"], 9), (None, vec![]));
        assert_eq!(try_it(b"plain text", 9, &["sips"], 9), (None, vec![]));
    }
    #[test]
    fn a_smaller_copy_is_made_once_and_lies_beside_the_picture() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("7-0.picture");
        std::fs::write(&path, b"GIF89a and more").unwrap();
        let copy = |programs: &'static [&'static str], made: usize| {
            let machine = Makes(programs, made, Mutex::default());
            let got = copy_within(&path, (100, 2_576), &machine, &AtomicBool::new(false));
            (got.map(|path| path.file_name().unwrap().to_string_lossy().into_owned()), machine.2.into_inner().unwrap().len())
        };
        assert_eq!(copy(&[], 9), (None, 0));
        assert_eq!(copy(&["sips"], 9), (Some("7-0.smaller.png".into()), 1));
        assert_eq!(copy(&["sips"], 9), (Some("7-0.smaller.png".into()), 0), "it is there");
        forget_copies(&path);
        assert_eq!(copy(&["sips", "ffmpeg"], 100), (Some("7-0.smaller.jpg".into()), 3), "the PNG has too many bytes");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
