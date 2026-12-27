//! What a file is, and the limits and the words for files in a message.

use std::io::Read;
use std::path::Path;

pub const IMAGE_BYTES: usize = 10 * 1024 * 1024;
pub const VIDEO_BYTES: u64 = 500 * 1024 * 1024;
/// The largest PDF that Google takes.
pub const PDF_BYTES: u64 = 50 * 1024 * 1024;
/// A text file in Chat goes to the model whole.
pub const CHAT_TEXT_BYTES: usize = 256 * 1024;
/// In Work the model reads a text file in parts.
pub const WORK_TEXT_BYTES: usize = 20 * 1024 * 1024;
/// Any other file in Work.
pub const OTHER_BYTES: u64 = 100 * 1024 * 1024;
/// Files one message can carry, and how large they can be together.
pub const PER_MESSAGE: usize = 8;
pub const MESSAGE_BYTES: i64 = VIDEO_BYTES as i64;

// The web page says the same in chat-attachments.js, and a test compares the two.
pub const WRONG_KIND: &str = "Chat reads pictures, PDFs, videos and text files. This is something else.";
pub const NO_VIDEO: &str = "This video is damaged or has no pictures. Check that it plays on this computer.";
pub const NO_PDF: &str = "This PDF is damaged or locked with a password. Save it without the password and add it again.";
pub const EMPTY: &str = "This file is empty.";
pub const LARGE_IMAGE: &str = "This picture is larger than 10 MB. Choose a smaller one.";
pub const LARGE_VIDEO: &str = "This video is larger than 500 MB. Add a shorter or smaller one.";
pub const LARGE_PDF: &str = "This PDF is larger than 50 MB. Add a part of it.";
pub const LARGE_FILE: &str = "This file is larger than 10 MB. Choose a smaller one.";
pub const LARGE_OTHER: &str = "This file is larger than 100 MB. Put it into the project folder instead.";
pub const LONG_CHAT_TEXT: &str =
    "This text is larger than 256 KB, the most that Chat reads. Add a part of it, or open it in a Work session.";
pub const LONG_WORK_TEXT: &str = "This text is larger than 20 MB. Add a part of it.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A picture that models take, with its type.
    Image(&'static str),
    Video(eva_video::Kind),
    /// A recording, with its type.
    Sound(&'static str),
    Pdf,
    Text,
    /// Everything else.
    Other,
}

/// Where a file goes along with a message. Chat sends a text whole, Work lets the model read it in
/// parts and takes every other file too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Chat,
    Work,
}

impl Kind {
    /// The kind of the file that starts with `head`. `whole` says that nothing follows.
    pub fn of(head: &[u8], whole: bool) -> Self {
        if let Some(mime) = image_type(head) {
            return Self::Image(mime);
        }
        if let Some(video) = eva_video::Kind::of(head) {
            return Self::Video(video);
        }
        if is_pdf(head) {
            return Self::Pdf;
        }
        if let Some(mime) = sound_type(head) {
            return Self::Sound(mime);
        }
        // The last letter may be cut in two.
        let text = std::str::from_utf8(head).map_or_else(|e| !whole && e.error_len().is_none(), |_| true);
        if text && !head.contains(&0) { Self::Text } else { Self::Other }
    }

    /// The kind of a file, from its first 64 KB.
    pub fn of_file(path: &Path) -> std::io::Result<Self> {
        const HEAD: u64 = 64 * 1024;
        let mut head = Vec::new();
        std::fs::File::open(path)?.take(HEAD).read_to_end(&mut head)?;
        Ok(Self::of(&head, (head.len() as u64) < HEAD))
    }

    /// The word for it on a chip and in a sentence.
    pub fn word(self) -> &'static str {
        match self {
            Self::Image(_) => "Picture",
            Self::Video(_) => "Video",
            Self::Sound(_) => "Sound",
            Self::Pdf => "PDF",
            Self::Text => "Text",
            Self::Other => "File",
        }
    }
}

/// Look at the bytes, never at the name.
pub fn image_type(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}

pub fn sound_type(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [b'I', b'D', b'3', 2..=4, ..] => Some("audio/mpeg"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'A', b'V', b'E', ..] => Some("audio/wav"),
        [b'F', b'O', b'R', b'M', _, _, _, _, b'A', b'I', b'F', b'F' | b'C', ..] => Some("audio/aiff"),
        [b'f', b'L', b'a', b'C', ..] => Some("audio/flac"),
        [b'O', b'g', b'g', b'S', ..] => Some("audio/ogg"),
        [_, _, _, _, b'f', b't', b'y', b'p', b'M', b'4', b'A' | b'B', b' ', ..] => Some("audio/mp4"),
        // AAC and MP3 without a header of their own: a sync word and values that can be.
        [0xff, 0xf1 | 0xf9, rate, ..] if (rate >> 2) & 0xf < 13 => Some("audio/aac"),
        [0xff, 0xfb | 0xf3 | 0xf2 | 0xfa, rate, ..] if (0x10..0xf0).contains(rate) && rate & 0xc != 0xc => Some("audio/mpeg"),
        _ => None,
    }
}

pub fn is_pdf(head: &[u8]) -> bool {
    head.starts_with(b"%PDF-")
}

/// Why a file of this kind and size cannot go along with a message.
pub fn check(kind: Kind, size: u64, place: Place) -> Result<(), &'static str> {
    let (most, words) = match (kind, place) {
        _ if size == 0 => return Err(EMPTY),
        (Kind::Image(_), _) => (IMAGE_BYTES as u64, LARGE_IMAGE),
        (Kind::Video(_), _) => (VIDEO_BYTES, LARGE_VIDEO),
        (Kind::Pdf, _) => (PDF_BYTES, LARGE_PDF),
        (Kind::Text, Place::Chat) => (CHAT_TEXT_BYTES as u64, LONG_CHAT_TEXT),
        (Kind::Text, Place::Work) => (WORK_TEXT_BYTES as u64, LONG_WORK_TEXT),
        (Kind::Sound(_) | Kind::Other, Place::Chat) => return Err(WRONG_KIND),
        (Kind::Sound(_) | Kind::Other, Place::Work) => (OTHER_BYTES, LARGE_OTHER),
    };
    if size > most { Err(words) } else { Ok(()) }
}

/// Refuse too many files, or too much, in one message.
pub fn check_together(sizes: impl IntoIterator<Item = i64>) -> Result<(), String> {
    let (count, size) = sizes.into_iter().fold((0, 0i64), |(count, all), size| (count + 1, all.saturating_add(size)));
    if count > PER_MESSAGE {
        return Err(format!("One message can carry {PER_MESSAGE} files. Remove some of them."));
    }
    if size > MESSAGE_BYTES {
        return Err("The files of one message can be 500 MB together. Remove some of them.".into());
    }
    Ok(())
}

/// The last part of a name, without anything that could move it or show it as another name.
pub fn clean_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let turns = |c: char| matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let clean: String = last.chars().filter(|c| !c.is_control() && !turns(*c)).take(120).collect();
    let clean = clean.trim();
    if clean.is_empty() || clean.chars().all(|c| c == '.') { "file".into() } else { clean.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bytes_say_what_a_file_is() {
        let of = |bytes: &[u8]| Kind::of(bytes, true);
        assert_eq!(of(b"\x89PNG\r\n\x1a\nrest"), Kind::Image("image/png"));
        assert_eq!(of(b"%PDF-1.7\n\xff"), Kind::Pdf);
        assert_eq!(of(b"RIFF\0\0\0\0WAVEfmt "), Kind::Sound("audio/wav"));
        assert_eq!(of(b"RIFF\0\0\0\0WEBPVP8 "), Kind::Image("image/webp"));
        assert_eq!(of(b"\0\0\0\x20ftypM4A \0\0\0\0M4A mp42isom"), Kind::Sound("audio/mp4"));
        assert_eq!(of(b"\0\0\0\x18ftypisom\0\0\0\0isommp42"), Kind::Video(eva_video::Kind::Mp4));
        assert_eq!(of(b"\xff\xfb\x90\x64\0\0"), Kind::Sound("audio/mpeg"));
        assert_eq!(of("caf\u{e9}\n".as_bytes()), Kind::Text);
        assert_eq!(of(b"PK\x03\x04\0\0"), Kind::Other);
        // UTF-16 with its mark is no sound.
        assert_eq!(of(b"\xff\xfeh\0i\0"), Kind::Other);
    }

    #[test]
    fn a_letter_that_is_cut_in_two_at_the_end_of_the_look_is_still_text() {
        let cut = &"é".as_bytes()[..1];
        assert_eq!(Kind::of(cut, false), Kind::Text);
        assert_eq!(Kind::of(cut, true), Kind::Other);
    }

    #[test]
    fn a_file_that_cannot_go_along_says_why() {
        assert_eq!(check(Kind::Text, CHAT_TEXT_BYTES as u64, Place::Chat), Ok(()));
        assert_eq!(check(Kind::Text, CHAT_TEXT_BYTES as u64 + 1, Place::Chat), Err(LONG_CHAT_TEXT));
        assert_eq!(check(Kind::Text, CHAT_TEXT_BYTES as u64 + 1, Place::Work), Ok(()));
        assert_eq!(check(Kind::Other, 1, Place::Chat), Err(WRONG_KIND));
        assert_eq!(check(Kind::Sound("audio/mpeg"), 1, Place::Chat), Err(WRONG_KIND));
        assert_eq!(check(Kind::Image("image/png"), 0, Place::Chat), Err(EMPTY));
        // In Work a sound file is a file like any other.
        assert_eq!(check(Kind::Sound("audio/mpeg"), OTHER_BYTES, Place::Work), Ok(()));
        assert_eq!(check(Kind::Sound("audio/mpeg"), OTHER_BYTES + 1, Place::Work), Err(LARGE_OTHER));
        assert!(check_together([1; PER_MESSAGE]).is_ok());
        assert!(check_together([1; PER_MESSAGE + 1]).unwrap_err().contains("8 files"));
        assert!(check_together([MESSAGE_BYTES, 1]).unwrap_err().contains("500 MB together"));
    }

    #[test]
    fn a_name_cannot_lead_anywhere_or_look_like_another() {
        assert_eq!(clean_name("../../etc/pass\u{202e}fdp.exe"), "passfdp.exe");
        assert_eq!(clean_name("C:\\Users\\demo\\a b.txt"), "a b.txt");
        for name in ["..", "/", " ", "a/", "\u{0}"] {
            assert_eq!(clean_name(name), "file", "{name:?}");
        }
    }
}
