//! Models that cannot see images: recognise the refusal, and keep a chat with older images going.

use std::sync::atomic::AtomicBool;

use eva_harness::{HarnessError, Message, Model, ModelReply, ToolSpec};
use eva_model_api::Trouble;

pub const CANNOT_SEE: &str =
    "This model cannot see images. Choose a model that can, or send the message without the image.";
const NOT_TAKEN: &str =
    "The model did not take an image of this chat. It may be too large or damaged. Send it again in a smaller size, or choose another model.";
pub(crate) const CANNOT_SEE_IT: &str = "this model cannot see it";
pub(crate) const LEFT_OUT: &str = "left out, because the files of this conversation are too large for one request";

/// Whether the files of a request were too many bytes for a service.
pub(crate) fn too_large(error: &HarnessError) -> bool {
    matches!(error, HarnessError::Model(why) if why == Trouble::Large.sentence())
}

/// The picture that was sent, and not the model, is the trouble.
const NOT_OPENED: &str =
    "The model could not open the picture, which may be damaged. Save it again as PNG or JPEG, or send the message without it.";

pub use eva_harness::refused_images as refused;

/// What to tell the person when a model did not take the files of a message.
pub fn refusal(error: &HarnessError) -> Option<&'static str> {
    Some(match error {
        _ if too_large(error) => Trouble::Large.sentence(),
        _ if !refused(error) => return None,
        _ if eva_harness::damaged_picture(error) => NOT_OPENED,
        _ if eva_harness::picture_not_taken(error) => NOT_TAKEN,
        _ => CANNOT_SEE,
    })
}

/// The same model, told where images were instead of getting them.
pub(crate) struct WithoutImages<'a> {
    pub model: &'a dyn Model,
    /// Why it does not get them.
    pub why: &'static str,
}

fn told(messages: &[Message], why: &str) -> Vec<Message> {
    let mut told = messages.to_vec();
    for message in &mut told {
        message.without_images(|_| false, why);
    }
    told
}

impl Model for WithoutImages<'_> {
    fn complete(
        &self, messages: &[Message], tools: &[ToolSpec], on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        self.model.complete(&told(messages, self.why), tools, on_text)
    }

    fn complete_stream(
        &self, messages: &[Message], tools: &[ToolSpec], cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str), on_thinking: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        self.model.complete_stream(&told(messages, self.why), tools, cancel, on_text, on_thinking)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_harness::ImageRef;

    #[test]
    fn only_a_refusal_about_images_counts() {
        let http = |status, body: &str| HarnessError::ModelHttp { status, body: body.into() };
        assert!(refused(&http(500, "image input is not supported - hint: provide the mmproj")));
        assert!(refused(&http(400, "This model does not support Image inputs")));
        assert!(!refused(&http(400, "maximum context length")));
        assert!(!refused(&http(429, "image quota")));
        assert!(!refused(&HarnessError::Model("image".into())));
    }

    #[test]
    fn one_image_that_is_too_large_does_not_make_a_model_blind() {
        let http = |body: &str| HarnessError::ModelHttp { status: 400, body: body.into() };
        assert_eq!(refusal(&http("messages.0.content.0.image.source.base64: image exceeds 10 MB maximum")), Some(NOT_TAKEN));
        assert_eq!(refusal(&http(Trouble::Pictures.sentence())), Some(NOT_TAKEN), "as a relay says it");
        assert_eq!(refusal(&http("image input is not supported - hint: provide the mmproj")), Some(CANNOT_SEE));
        assert_eq!(crate::failure::notice(&http(Trouble::Pictures.sentence())).as_deref(), Some(NOT_TAKEN));
        let all = HarnessError::Model(Trouble::Large.sentence().into());
        assert_eq!(refusal(&all), Some(Trouble::Large.sentence()));
    }

    #[test]
    fn a_damaged_picture_is_not_blamed_on_the_model() {
        let said = |status, body: &str| refusal(&HarnessError::ModelHttp { status, body: body.into() });
        for body in ["Unable to process input image. Please retry", "Could not process image", "The image data you provided does not represent a valid image.",
            "Failed to load image or audio file", "cannot identify image file <_io.BytesIO object>",
            "The provided file is malformed or corrupted and could not be decoded."] {
            assert_eq!(said(400, body), Some(NOT_OPENED), "{body}");
        }
        for body in ["image input is not supported - hint: provide the mmproj", "This model does not support image inputs", "No endpoints found that support image input"] {
            assert_eq!(said(404, body), Some(CANNOT_SEE), "{body}");
        }
        assert_eq!(said(400, "maximum context length"), None);
    }

    #[test]
    fn a_blind_model_reads_a_note_in_place_of_the_image() {
        let image = ImageRef { path: "/none".into(), mime: "image/png".into(), name: "chart.png".into(), ..Default::default() };
        let out = told(&[Message::user("Hi"), Message::user_with_images("Look", vec![image])], CANNOT_SEE_IT);
        assert_eq!(out[0], Message::user("Hi"));
        assert_eq!(out[1], Message::user("Look\n[Image chart.png: this model cannot see it]"));
    }
}
