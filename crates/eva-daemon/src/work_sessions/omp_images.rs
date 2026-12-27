//! Images a person adds to a message for OMP. The page makes them smaller first, because OMP
//! reads a message as one line of at most 1 MiB.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};

const MOST: usize = 4;
const ROOM: usize = 900 * 1024;
const THUMB: usize = 32 * 1024;
const TOO_MUCH: &str = "Add up to 4 images. Together they can be about 650 KB.";
const NOT_IMAGE: &str = "Eva could not read one of the images. Use a PNG, JPEG, WebP or GIF file.";
pub(super) const NO_IMAGES: &str =
    "The model of this session does not take images. Send the text only, or choose another model.";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Image {
    #[serde(rename = "type")]
    kind: String,
    data: String,
    /// A small JPEG of the image for the conversation page.
    #[serde(default)]
    thumb: String,
}

fn is(kind: &str, data: &str) -> bool {
    let Ok(bytes) = STANDARD.decode(data) else { return false };
    match kind {
        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => bytes.starts_with(b"\xff\xd8\xff"),
        "image/gif" => bytes.starts_with(b"GIF8"),
        "image/webp" => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
        _ => false,
    }
}

pub(super) fn check(images: &[Image]) -> Result<(), &'static str> {
    if images.len() > MOST || images.iter().map(|i| i.data.len()).sum::<usize>() > ROOM {
        return Err(TOO_MUCH);
    }
    let good = |i: &Image| is(&i.kind, &i.data)
        && (i.thumb.is_empty() || i.thumb.len() <= THUMB && is("image/jpeg", &i.thumb));
    if images.iter().all(good) { Ok(()) } else { Err(NOT_IMAGE) }
}

/// The images as OMP takes them.
pub(super) fn content(images: &[Image]) -> Vec<Value> {
    images.iter().map(|i| json!({"type":"image", "mimeType":i.kind, "data":i.data})).collect()
}

/// What the conversation keeps: the small pictures only.
pub(super) fn kept(images: &[Image]) -> Vec<&str> {
    images.iter().map(|i| i.thumb.as_str()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(kind: &str, bytes: &[u8]) -> Image {
        Image { kind: kind.into(), data: STANDARD.encode(bytes), thumb: String::new() }
    }

    #[test]
    fn only_real_images_of_a_sendable_size_pass() {
        let png = image("image/png", b"\x89PNG\r\n\x1a\nrest");
        assert_eq!(check(&[png.clone()]), Ok(()));
        assert_eq!(content(&[png.clone()])[0]["mimeType"], "image/png");
        assert_eq!(check(&[image("image/svg+xml", b"<svg/>")]), Err(NOT_IMAGE));
        assert_eq!(check(&[image("image/jpeg", b"\x89PNG\r\n\x1a\nrest")]), Err(NOT_IMAGE));
        assert_eq!(check(&vec![png.clone(); 5]), Err(TOO_MUCH));
        assert_eq!(check(&[Image { data: "A".repeat(ROOM + 4), ..png.clone() }]), Err(TOO_MUCH));
        assert_eq!(check(&[Image { thumb: png.data.clone(), ..png }]), Err(NOT_IMAGE));
    }
}
