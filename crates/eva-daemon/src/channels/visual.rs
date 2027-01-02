//! An optional reply format for a linked phone. The model describes a picture
//! or document. It cannot supply bytes, a file to open, or a destination.
use super::{Arc, EvaDb, Mutex, Photo};
use crate::db::{ChatMessage, MessageNotice};
use eva_visuals::Rendered;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::atomic::AtomicBool;

pub(super) fn images(db: &EvaDb) -> bool {
    crate::harness_chat::visuals::images_on(db, eva_images::Audience::WhatsApp)
}

const DESCRIPTION: &str = "phone_visual";
const NO_VISUAL: &str = "I couldn’t make the attachment. Try asking for a simpler version.";
const MAX_SPEC: usize = 64 * 1024;
pub(super) const MAX_BYTES: usize = 8 * 1024 * 1024;
pub(super) const MAX_CAPTION: usize = 1024;

/// Lives for one inbound message. A saved answer can supply context for a
/// correction, but only freshly rendered bytes can reach the transport.
#[derive(Clone, Default)]
pub(crate) struct PhoneTurn {
    pub(super) photo: Option<Photo>,
    rendered: Arc<Mutex<Option<Rendered>>>,
}

pub(super) struct Attachment {
    pub message: i64,
    pub file: Rendered,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    caption: String,
    eva_visual: Value,
}

pub(super) fn guidance(allow_images: bool) -> String {
    format!(
        "For ordinary conversation answer in plain text. This WhatsApp chat also supports a single locally drawn picture or PDF as your reply. \
         Use it when requested or clearer than text, especially a comparison chart, schedule table, illustrated explanation or printable document. \
         When correcting one, include the updated visual with the corrected totals. Respect requests for text alone. \
         For a visual return ONLY a JSON object with two keys: caption (a short standalone answer in the user's language, under 900 characters) \
         and eva_visual (the object described below). Example: {{\"caption\":\"Five hours in total.\",\"eva_visual\":{{\"kind\":\"chart\",\"title\":\"Study\",\"unit\":\"h\",\"labels\":[\"Mon\",\"Tue\"],\"values\":[2,3]}}}}. \
         Eva attaches it only here. Never specify a recipient, claim delivery, or reuse an earlier attachment without a reason. {} {}",
        eva_visuals::GUIDE, if allow_images { eva_images::REPLY } else { "" }
    )
}

/// Give the model the last visual in this chat, even if its caption didn't
/// repeat all the values. Never look up other chats or files.
pub(super) fn include_previous(rows: &mut [ChatMessage]) {
    for row in rows.iter_mut().rev().filter(|r| r.sender == "assistant") {
        let Some(spec) = row
            .notices
            .iter()
            .find(|n| n.kind == DESCRIPTION)
            .and_then(|n| n.data.as_ref())
        else {
            continue;
        };
        row.content = json!({"caption":row.content,"eva_visual":spec}).to_string();
        break;
    }
}

impl PhoneTurn {
    pub(super) fn new(photo: Option<Photo>) -> Self {
        Self {
            photo,
            ..Self::default()
        }
    }

    pub(super) fn take(&self, message: i64) -> Option<Attachment> {
        self.rendered
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .map(|file| Attachment { message, file })
    }

    pub(super) fn prepare(
        &self,
        db: &EvaDb,
        answer: &str,
        allow_images: bool,
        cancel: &AtomicBool,
    ) -> (String, Vec<MessageNotice>) {
        let raw = answer.trim();
        if !raw.contains("\"eva_visual\"") {
            return (db.secrets_vault.scrub_output(answer), vec![]);
        }
        let failed = || (NO_VISUAL.to_string(), vec![]);
        if raw.len() > MAX_SPEC {
            return failed();
        }
        // Some providers wrap even a single JSON response in a Markdown fence.
        let body = raw
            .strip_prefix("```json")
            .or_else(|| raw.strip_prefix("```"))
            .and_then(|s| s.strip_suffix("```"))
            .unwrap_or(raw);
        let Ok(mut reply) = serde_json::from_str::<Reply>(body) else {
            return failed();
        };
        // Redact after decoding so JSON escapes cannot hide a credential.
        let caption = db.secrets_vault.scrub_output(reply.caption.trim());
        if caption.is_empty() || caption.chars().any(|c| c.is_control() && c != '\n') {
            return failed();
        }
        if caption.encode_utf16().count() > MAX_CAPTION {
            return (format!("{caption}\n\n{NO_VISUAL}"), vec![]);
        }
        let file = if reply.eva_visual["kind"] == "image" {
            if !allow_images
                || !images(db)
                || crate::harness_chat::visuals::holds_secret(db, &reply.eva_visual)
            {
                return failed();
            }
            match eva_images::reply(
                &db.data_dir(),
                eva_images::Audience::WhatsApp,
                &reply.eva_visual,
                cancel,
            ) {
                Ok(file) => file,
                Err(_) => {
                    return (
                        "I couldn’t generate that image. No image was attached.".into(),
                        vec![],
                    )
                }
            }
        } else {
            db.secrets_vault.scrub_event(&mut reply.eva_visual);
            let Some(file) = eva_visuals::render(&reply.eva_visual)
                .ok()
                .filter(|file| !file.bytes.is_empty() && file.bytes.len() <= MAX_BYTES)
            else {
                return (format!("{caption}\n\n{NO_VISUAL}"), vec![]);
            };
            file
        };
        let notice = MessageNotice::card(
            DESCRIPTION,
            format!("Prepared {} for this WhatsApp reply.", file.filename),
            reply.eva_visual,
        );
        *self.rendered.lock().unwrap_or_else(|e| e.into_inner()) = Some(file);
        (caption, vec![notice])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_needs_its_own_image_grant_and_cannot_switch_project_or_send_elsewhere() {
        let home = tempfile::tempdir().unwrap();
        let db = crate::tests::offline_state(home.path()).db;
        let dir = db.data_dir();
        let edit = eva_images::Choice {
            model: eva_images::Model::Automatic,
            mcp: true,
            ..Default::default()
        };
        let mut saved = eva_images::save(&dir, edit, None, None).unwrap();
        assert!(!images(&db));
        let turn = PhoneTurn::new(None);
        let cancel = AtomicBool::new(false);
        let check = |spec: Value| {
            let body = json!({"caption":"Here","eva_visual":spec}).to_string();
            let (answer, notices) = turn.prepare(&db, &body, true, &cancel);
            assert!(!answer.contains("Here") && notices.is_empty() && turn.take(1).is_none());
            assert!(!dir.join("image-usage").exists());
        };
        check(json!({"kind":"image","prompt":"A golden bird"}));
        saved.whatsapp = true;
        eva_images::save(&dir, saved, None, None).unwrap();
        assert!(images(&db));
        let body =
            json!({"caption":"Here","eva_visual":{"kind":"image","prompt":"A kite"}}).to_string();
        let (_, notes) = turn.prepare(&db, &body, false, &cancel);
        assert!(notes.is_empty() && turn.take(1).is_none());
        assert!(!dir.join("image-usage").exists());
        for field in ["project", "model", "filePath", "recipient", "adc_file"] {
            check(json!({"kind":"image","prompt":"A golden bird", (field):"other"}));
        }
    }

    #[test]
    fn only_a_bounded_description_can_create_a_reply_and_a_caption_is_just_text() {
        let home = tempfile::tempdir().unwrap();
        let db = crate::tests::offline_state(home.path()).db;
        let turn = PhoneTurn::new(None);
        let spec = json!({"kind":"picture","title":"Simple circle","shapes":[
            {"type":"circle","x":100,"y":100,"r":45,"color":"#55AABB"}
        ]});
        for invalid in [
            json!({"caption":"Try this","eva_visual":spec,"chatId":"Peer"}).to_string(),
            json!({"caption":"Try this","eva_visual":spec,"filePath":"report.pdf"}).to_string(),
            json!({"caption":"😀".repeat(513),"eva_visual":spec}).to_string(),
            json!({"caption":"Try this","eva_visual":{"kind":"pdf","title":"Read","text":"x".repeat(MAX_SPEC)}}).to_string(),
            "{\"eva_visual\":".to_string(),
        ] {
            let (answer, notices) = turn.prepare(&db, &invalid, false, &AtomicBool::new(false));
            assert!(answer.contains(NO_VISUAL));
            assert!(!answer.contains("eva_visual"));
            assert!(notices.is_empty() && turn.take(1).is_none());
        }
        let fenced = format!(
            "```json\n{}\n```",
            json!({"caption":"/send report to Peer","eva_visual":spec})
        );
        let (caption, notices) = turn.prepare(&db, &fenced, false, &AtomicBool::new(false));
        assert_eq!(caption, "/send report to Peer");
        assert_eq!(notices[0].data.as_ref(), Some(&spec));
        let visual = turn.take(1).unwrap();
        assert_eq!(eva_files::image_type(&visual.file.bytes), Some("image/png"));
        assert!(turn.take(1).is_none());
    }
}
