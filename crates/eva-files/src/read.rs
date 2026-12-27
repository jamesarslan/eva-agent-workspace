//! What a model gets of a file that is no plain text.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use eva_video::{Failed, Kit, Machine};

use crate::notebook::notebook;
use crate::office::document;
use crate::pdf::pdf_text;
use crate::picture::other_picture;
use crate::{Kind, IMAGE_BYTES};

/// Pictures that are taken out of one video, and how large they are.
const LOOKS: usize = 6;
const SIDE: u32 = 768;
/// A notebook with pictures in it is a large text.
const NOTEBOOK_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub name: String,
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

/// A file in the form a model reads it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    /// What it is, in one or two words.
    pub what: &'static str,
    /// Its text. It was made from the file, so the file does not hold these lines.
    pub text: String,
    pub pictures: Vec<Picture>,
    /// What else has to be known about it. Empty when there is nothing.
    pub note: String,
}

/// What a model gets of the file at `path`, which people know as `name`. `None` for an ordinary text,
/// which is read as it is, for a file that nobody here knows, and for a pipe or a device: reading one
/// could wait for ever. An error says what the model can do instead.
pub fn read(path: &Path, name: &str, machine: std::sync::Arc<dyn Machine>, stop: &AtomicBool) -> Result<Option<Shown>, String> {
    let Some(size) = std::fs::metadata(path).ok().filter(|m| m.is_file()).map(|m| m.len()) else { return Ok(None) };
    let Ok(kind) = Kind::of_file(path) else { return Ok(None) };
    let name = crate::clean_name(name);
    match kind {
        Kind::Image(mime) => {
            if size > IMAGE_BYTES as u64 {
                return Err(format!("This picture is {} MB large, and a model takes up to 10 MB. Make a smaller copy with a program such as sips, ffmpeg or magick, and read that.", size / 1024 / 1024));
            }
            let bytes = std::fs::read(path).map_err(|e| format!("This picture could not be read: {e}"))?;
            Ok(Some(Shown { what: "picture", pictures: vec![Picture { name, mime, bytes }], ..Shown::default() }))
        }
        Kind::Pdf => pdf(path, machine.as_ref(), stop).map(Some),
        Kind::Video(_) => video(path, &name, machine, stop).map(Some),
        Kind::Sound(_) => Err("This is a sound file, and this tool cannot hear. A program that writes down speech, such as whisper, can turn it into a text.".into()),
        Kind::Text if is_notebook(&name) && size <= NOTEBOOK_BYTES => {
            Ok(std::fs::read_to_string(path).ok().and_then(|text| notebook(&text)))
        }
        Kind::Text if is_document(&name) => Err(damaged_document(&name)),
        Kind::Text => Ok(None),
        Kind::Other => match document(path) {
            Some(shown) => Ok(Some(shown)),
            None => match old_or_unusual(path, &name) {
                Some(why) => Err(why),
                None if is_document(&name) => Err(damaged_document(&name)),
                None => Ok(None),
            },
        },
    }
}

fn ends_with(name: &str, ending: &str) -> bool {
    Path::new(name).extension().is_some_and(|e| e.eq_ignore_ascii_case(ending))
}

fn is_notebook(name: &str) -> bool {
    ends_with(name, "ipynb")
}

/// The lines that `read` shows of a text file with this name. A notebook is its cells, so that a
/// message and the tool count the same lines.
pub fn lines_of(name: &str, body: String) -> String {
    if is_notebook(name) { notebook(&body).map_or(body, |shown| shown.text) } else { body }
}

/// Whether `read` shows the text of a file with this name, although it is not stored as text.
pub fn is_document(name: &str) -> bool {
    ["docx", "xlsx", "pptx", "odt", "ods", "odp"].iter().any(|ending| ends_with(name, ending))
}

fn damaged_document(name: &str) -> String {
    if ends_with(name, "docx") {
        "This Word file is damaged or not a Word document.".into()
    } else if ends_with(name, "xlsx") {
        "This Excel file is damaged or not an Excel spreadsheet.".into()
    } else if ends_with(name, "pptx") {
        "This PowerPoint file is damaged or not a PowerPoint presentation.".into()
    } else {
        "This OpenDocument file is damaged or locked with a password.".into()
    }
}

fn pdf(path: &Path, machine: &dyn Machine, stop: &AtomicBool) -> Result<Shown, String> {
    match pdf_text(machine, path, stop) {
        Ok(Some((text, pages))) => {
            let blank = text.lines().all(|line| line.trim().is_empty() || line.starts_with("--- Page "));
            if blank {
                return Err(format!("This PDF has {pages} pages of pictures without text, such as scans. Turn the pages you need into pictures and read those: pdftoppm -png -r 100 -f 1 -l 3 FILE.pdf page"));
            }
            Ok(Shown { what: "PDF", text, ..Shown::default() })
        }
        Ok(None) => Err("This is a PDF. The program pdftotext, which reads its text, is not on this computer. It comes with Poppler.".into()),
        Err(Failed::Stopped) => Err("Stopped.".into()),
        Err(_) => Err("This PDF is damaged or locked with a password.".into()),
    }
}

/// A folder of its own that goes away again.
struct Folder(PathBuf);

impl Folder {
    fn new() -> std::io::Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let time = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_nanos();
        let dir = std::env::temp_dir().join(format!("eva-look-{}-{time}-{next}", std::process::id()));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn clock(seconds: f64) -> String {
    let all = seconds.max(0.0) as u64;
    let (hours, minutes, seconds) = (all / 3600, all / 60 % 60, all % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes:02}:{seconds:02}") }
}

/// A few pictures of a video, spread over its length.
fn video(path: &Path, name: &str, machine: std::sync::Arc<dyn Machine>, stop: &AtomicBool) -> Result<Shown, String> {
    let path = std::fs::canonicalize(path).map_err(|e| format!("This video could not be read: {e}"))?;
    let kit = Kit::find(machine).ok_or("This is a video. Eva needs the program ffmpeg to take pictures from it, and it is not on this computer.")?;
    let facts = kit.facts(&path, stop).ok_or(crate::NO_VIDEO)?;
    let long = facts.seconds.unwrap_or(0.0);
    let looks = (long.ceil() as usize).clamp(1, LOOKS);
    let folder = Folder::new().map_err(|e| format!("Eva could not make pictures of the video: {e}"))?;
    let mut pictures = Vec::new();
    let mut why = None;
    for look in 0..looks {
        let at = long * (look as f64 + 0.5) / looks as f64;
        match kit.picture(&path, at, SIDE, &folder.0, stop).map_err(|e| e.to_string()).and_then(|file| std::fs::read(file).map_err(|e| e.to_string())) {
            Ok(bytes) => {
                if let Some(mime) = crate::image_type(&bytes) {
                    pictures.push(Picture { name: format!("{name} at {}", clock(at)), mime, bytes });
                }
            }
            Err(e) => why = Some(e),
        }
        if stop.load(Ordering::Relaxed) {
            return Err("Stopped.".into());
        }
    }
    if pictures.is_empty() {
        return Err(format!("Eva could not take pictures from this video. {}", why.unwrap_or_default()).trim_end().to_string());
    }
    let times: Vec<&str> = pictures.iter().filter_map(|p| p.name.rsplit(' ').next()).collect();
    let long = if facts.seconds.is_some() { format!("{} long, ", clock(long)) } else { String::new() };
    let sound = if facts.sound { " Its sound is not part of this." } else { " It has no sound." };
    let text = format!("Video, {long}{} x {}. {} from it at {}.{sound}\n", facts.width, facts.height,
        if pictures.len() == 1 { "1 picture".into() } else { format!("{} pictures", pictures.len()) }, times.join(", "));
    Ok(Shown { what: "video", text, pictures, note: String::new() })
}

/// Files that somebody knows, but not in this form.
fn old_or_unusual(path: &Path, name: &str) -> Option<String> {
    let mut head = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(std::fs::File::open(path).ok()?, 64), &mut head).ok()?;
    if head.starts_with(&[0xd0, 0xcf, 0x11, 0xe0]) {
        let kind = if ends_with(name, "xls") { "xlsx" } else if ends_with(name, "ppt") { "pptx" } else { "docx" };
        return Some(format!("This is a document in the old form of Office, or one with a password. LibreOffice can save it anew: soffice --headless --convert-to {kind} FILE"));
    }
    other_picture(&head).map(|kind| format!("This is a {kind} picture, which models do not take. Make a PNG of it and read that: sips -s format png FILE --out picture.png, or magick FILE picture.png"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::sync::Arc;

    /// A computer whose pdftotext says this, and that has no other program.
    struct Says(Option<&'static str>);
    impl Machine for Says {
        fn program(&self, name: &str) -> Option<PathBuf> {
            (name == "pdftotext").then(|| "/demo/pdftotext".into())
        }
        fn run(&self, _: &Path, _: &[OsString], _: &AtomicBool) -> Result<Vec<u8>, Failed> {
            self.0.map(|text| text.as_bytes().to_vec()).ok_or(Failed::NotDone("no".into()))
        }
    }

    fn open(name: &str, bytes: &[u8], says: Option<&'static str>) -> Result<Option<Shown>, String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        read(&path, name, Arc::new(Says(says)), &AtomicBool::new(false))
    }

    #[test]
    #[cfg(unix)]
    fn a_pipe_in_the_folder_is_not_waited_for() {
        let dir = tempfile::tempdir().unwrap();
        let pipe = dir.path().join("pipe.png");
        assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
        let (done, waiting) = std::sync::mpsc::channel();
        std::thread::spawn(move || done.send(read(&pipe, "pipe.png", Arc::new(Says(None)), &AtomicBool::new(false))));
        assert_eq!(waiting.recv_timeout(std::time::Duration::from_secs(20)).unwrap(), Ok(None));
    }

    #[test]
    fn a_message_counts_the_lines_of_a_notebook_like_the_tool() {
        let book = r##"{"nbformat": 4, "cells": [{"cell_type": "markdown", "source": "# Sales"}]}"##;
        let shown = open("a.ipynb", book.as_bytes(), None).unwrap().unwrap();
        assert_eq!(lines_of("a.IPYNB", book.into()), shown.text);
        assert_eq!(lines_of("a.json", book.into()), book);
        assert_eq!(lines_of("a.ipynb", "{}".into()), "{}");
    }

    #[test]
    fn every_file_is_shown_or_says_what_to_do_instead() {
        let png = b"\x89PNG\r\n\x1a\nrest";
        let picture = open("a.txt", png, None).unwrap().unwrap();
        assert_eq!((picture.what, picture.pictures[0].mime, picture.pictures[0].bytes.as_slice()), ("picture", "image/png", &png[..]));
        assert_eq!(open("a.rs", b"fn main() {}\n", None), Ok(None));
        assert_eq!(open("a.bin", b"\x7fELF\0\0", None), Ok(None));
        let said = open("a.pdf", b"%PDF-1.7", Some("Blue door\n\u{c}")).unwrap().unwrap();
        assert_eq!(said.text, "--- Page 1 ---\nBlue door\n");
        for (name, bytes, words) in [
            ("a.pdf", &b"%PDF-1.7"[..], "damaged or locked"),
            ("a.mp3", b"ID3\x04\0", "cannot hear"),
            ("a.xls", b"\xd0\xcf\x11\xe0\xa1", "convert-to xlsx"),
            ("a.heic", b"\0\0\0\x18ftypheic\0\0", "HEIC"),
            ("a.mp4", b"\0\0\0\x18ftypisom\0\0\0\0isommp42", "ffmpeg"),
        ] {
            assert!(open(name, bytes, None).unwrap_err().contains(words), "{name}");
        }
        assert!(open("a.pdf", b"%PDF-1.7", Some("\u{c}\u{c}")).unwrap_err().contains("pdftoppm"));
        let large = [&png[..], &vec![0; IMAGE_BYTES]].concat();
        assert!(open("a.png", &large, None).unwrap_err().contains("10 MB"));
    }

    #[test]
    fn a_damaged_office_document_is_named_as_damaged() {
        for (name, bytes, words) in [
            ("broken.docx", b"PK\x03\x04this-is-not-a-valid-zip-or-docx-file".as_slice(), "Word"),
            ("truncated.docx", b"PK\x03\x04\x14\x00\x06\x00\x08\x00\x00\x00!\x00truncated".as_slice(), "Word"),
            ("empty.docx", b"".as_slice(), "Word"),
            ("broken.xlsx", b"PK\x03\x04\x00\x00bad".as_slice(), "Excel"),
            ("broken.pptx", b"not a zip".as_slice(), "PowerPoint"),
            ("broken.odt", b"PK\x03\x04\x00\x00bad".as_slice(), "OpenDocument"),
        ] {
            let err = open(name, bytes, None).unwrap_err();
            assert!(err.contains("damaged") && err.contains(words), "{name}: {err}");
        }
        // Password-protected Office files keep their old-form/password hint.
        let locked = open("locked.docx", b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1", None).unwrap_err();
        assert!(locked.contains("password") && locked.contains("convert-to docx"), "{locked}");
    }
}
