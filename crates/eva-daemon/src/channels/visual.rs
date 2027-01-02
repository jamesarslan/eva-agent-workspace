//! An optional reply format for a linked phone. The model describes a picture
//! or document. It cannot supply bytes, a file to open, or a destination.
use super::{Arc, EvaDb, Mutex, Photo};
use crate::db::{ChatMessage, DotProfile, MessageNotice};
use crate::harness_chat::visuals::{holds_secret, image_capability, image_grant};
use eva_visuals::Rendered;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) struct Images {
    grant: eva_images::Grant,
    agent: String,
    revision: Option<i64>,
}

fn capable(dot: &DotProfile) -> bool {
    dot.enabled && image_capability(crate::policy::CapabilityLevel::from_str_lossy(&dot.capability))
}

pub(super) fn images(db: &EvaDb, dot: &DotProfile) -> Option<Images> {
    if !capable(dot) || db.agent.as_ref().is_some_and(|p| p.options.ask_changes) {
        return None;
    }
    Some(Images {
        grant: image_grant(db, eva_images::Audience::WhatsApp)?,
        agent: dot.id.clone(),
        revision: db.agent.as_ref().map(|p| p.revision),
    })
}

impl Images {
    fn agent_current(&self, db: &EvaDb) -> bool {
        let Ok(c) = db.open_conn() else { return false };
        c.query_row(
            "SELECT d.capability, s.revision FROM dots d
             LEFT JOIN agent_settings s ON s.dot_id=d.id
             WHERE d.id=?1 AND d.enabled=1 AND COALESCE(s.archived,0)=0",
            [&self.agent],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?)),
        ).is_ok_and(|(cap, revision)| {
            revision == self.revision
                && image_capability(crate::policy::CapabilityLevel::from_str_lossy(&cap))
        })
    }
}

const DESCRIPTION: &str = "phone_visual";
const NO_VISUAL: &str = "I couldn’t make the attachment. Try asking for a simpler version.";
const MAX_SPEC: usize = 64 * 1024;
pub(super) const MAX_BYTES: usize = 8 * 1024 * 1024;
pub(super) const MAX_CAPTION: usize = 1024;

/// Lives for one inbound message. A saved answer can supply context for a
/// correction, but only freshly rendered bytes can reach the transport.
#[derive(Clone)]
pub(crate) struct PhoneTurn {
    pub(super) photo: Option<Photo>,
    pub(super) link: String,
    pub(super) authorized: Arc<dyn Fn() -> bool + Send + Sync>,
    pending: Arc<Mutex<Pending>>,
}

#[derive(Default)]
struct Pending {
    requested_image: bool,
    rendered: Option<(Rendered, Option<Images>)>,
}

pub(super) struct Attachment {
    pub message: i64,
    pub file: Rendered,
    link: String,
    images: Option<Images>,
}

impl Attachment {
    pub(super) fn permitted(&self, db: &EvaDb, link: &str) -> bool {
        link == self.link && self.images.as_ref().is_none_or(|images| {
            images.grant.current(&db.data_dir()) && images.agent_current(db)
        })
    }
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
    pub(super) fn new(
        photo: Option<Photo>,
        link: &str,
        authorized: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Self {
        Self {
            photo,
            link: link.to_owned(),
            authorized: Arc::new(authorized),
            pending: Default::default(),
        }
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, Pending> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn take(self, message: i64) -> Option<Attachment> {
        let (file, images) = self.pending().rendered.take()?;
        Some(Attachment { message, file, link: self.link, images })
    }

    pub(super) fn prepare(
        &self,
        db: &EvaDb,
        answer: &str,
        images: Option<Images>,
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
        let Ok(reply) = serde_json::from_str::<Reply>(body) else {
            return failed();
        };
        // Use the same decoded-value checks as Native, including saved values
        // without a recognizable prefix. Once drawn, pixels cannot be scrubbed.
        let caption = reply.caption.trim();
        if caption.is_empty()
            || caption.chars().any(|c| c.is_control() && c != '\n')
            || holds_secret(db, &Value::String(caption.to_owned()))
            || holds_secret(db, &reply.eva_visual)
            || cancel.load(Ordering::Acquire)
            || !(self.authorized)()
        {
            return failed();
        }
        if caption.encode_utf16().count() > MAX_CAPTION {
            return (format!("{caption}\n\n{NO_VISUAL}"), vec![]);
        }
        let (file, grant) = if reply.eva_visual["kind"] == "image" {
            let Some(images) = images else {
                return ("AI images aren’t available for this reply. I can still make a chart or PDF here.".into(), vec![]);
            };
            // The input receipt survives restarts; within this same turn even
            // an inconclusive provider response consumes the only attempt.
            if std::mem::replace(&mut self.pending().requested_image, true) {
                return failed();
            }
            match images.grant.reply(&db.data_dir(), &reply.eva_visual, cancel, &|| {
                (self.authorized)() && images.agent_current(db)
            }) {
                Ok(file) => (file, Some(images)),
                Err(_) => {
                    return (
                        "I couldn’t generate that image. No image was attached.".into(),
                        vec![],
                    )
                }
            }
        } else {
            let Some(file) = eva_visuals::render(&reply.eva_visual)
                .ok()
                .filter(|file| !file.bytes.is_empty() && file.bytes.len() <= MAX_BYTES)
            else {
                return (format!("{caption}\n\n{NO_VISUAL}"), vec![]);
            };
            (file, None)
        };
        let notice = MessageNotice::card(
            DESCRIPTION,
            format!("Prepared {} for this WhatsApp reply.", file.filename),
            reply.eva_visual,
        );
        self.pending().rendered = Some((file, grant));
        (caption.to_owned(), vec![notice])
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
        let dot = db.get_dot("eva").unwrap().unwrap();
        assert!(images(&db, &dot).is_none());
        let cancel = AtomicBool::new(false);
        let check = |spec: Value| {
            let turn = PhoneTurn::new(None, "linked-test", || true);
            let body = json!({"caption":"Here","eva_visual":spec}).to_string();
            let (answer, notices) = turn.prepare(&db, &body, images(&db, &dot), &cancel);
            assert!(!answer.contains("Here") && notices.is_empty() && turn.take(1).is_none());
            assert!(!dir.join("image-usage").exists());
        };
        check(json!({"kind":"image","prompt":"A golden bird"}));
        saved.whatsapp = true;
        eva_images::save(&dir, saved, None, None).unwrap();
        assert!(images(&db, &dot).is_some());
        let turn = PhoneTurn::new(None, "linked-test", || true);
        let body =
            json!({"caption":"Here","eva_visual":{"kind":"image","prompt":"A kite"}}).to_string();
        let (_, notes) = turn.prepare(&db, &body, None, &cancel);
        assert!(notes.is_empty() && turn.take(1).is_none());
        assert!(!dir.join("image-usage").exists());
        for field in ["project", "model", "filePath", "recipient", "adc_file"] {
            check(json!({"kind":"image","prompt":"A golden bird", (field):"other"}));
        }
    }

    #[test]
    fn linked_visuals_reject_saved_secrets_and_late_image_authority_changes() {
        let home = tempfile::tempdir().unwrap();
        let db = crate::tests::offline_state(home.path()).db;
        let dir = db.data_dir();
        std::fs::write(dir.join("secrets.env"), "DEMO_KEY=sample-opaque-value").unwrap();
        let cancel = AtomicBool::new(false);
        let turn = PhoneTurn::new(None, "linked-test", || true);
        let pdf = |caption: &str, text: &str| json!({
            "caption":caption, "eva_visual":{"kind":"pdf","title":"Plan","text":text}
        }).to_string();
        for body in [
            pdf("Report", "sample-opaque-value"),
            pdf("sample-opaque-value", "Body"),
            pdf("Report", "password=swordfish").replace("swordfish", r"\u0073wordfish"),
        ] {
            let (answer, notices) = turn.prepare(&db, &body, None, &cancel);
            assert_eq!(answer, NO_VISUAL);
            assert!(notices.is_empty() && turn.clone().take(1).is_none());
        }
        let choice = eva_images::Choice {
            model: eva_images::Model::Automatic, whatsapp: true, ..Default::default()
        };
        eva_images::save(&dir, choice, None, None).unwrap();
        let dot = db.get_dot("eva").unwrap().unwrap();
        let grant = images(&db, &dot).unwrap();
        assert!(grant.agent_current(&db));
        db.open_conn().unwrap().execute(
            "INSERT OR REPLACE INTO agent_settings(dot_id,revision,profile_id,custom,archived,options)
                VALUES('eva',1,'',0,0,'{\"internet\":false}')", [],
        ).unwrap();
        assert!(!grant.agent_current(&db));
        let body = json!({"caption":"Here","eva_visual":{"kind":"image","prompt":"A kite"}}).to_string();
        let (_, notes) = turn.prepare(&db, &body, Some(grant), &cancel);
        assert!(notes.is_empty() && turn.clone().take(1).is_none());
        assert!(!dir.join("image-usage").exists());
        // A retry of the same inbound turn cannot consume a fresh attempt.
        // Leave the agent disabled as a second barrier against a real request.
        let (retry, _) = turn.clone().prepare(&db, &body, images(&db, &dot), &cancel);
        assert_eq!(retry, NO_VISUAL);
        let revoked = PhoneTurn::new(None, "linked-test", || false);
        let (answer, _) = revoked.prepare(&db, &pdf("Plan", "New trees"), None, &cancel);
        assert_eq!(answer, NO_VISUAL);
        assert!(revoked.take(1).is_none());
        let (_, notes) = turn.prepare(&db, &pdf("Plan", "New trees"), None, &cancel);
        assert_eq!(notes.len(), 1);
        assert!(eva_files::is_pdf(&turn.take(1).unwrap().file.bytes));
    }

    #[test]
    fn only_a_bounded_description_can_create_a_reply_and_a_caption_is_just_text() {
        let home = tempfile::tempdir().unwrap();
        let db = crate::tests::offline_state(home.path()).db;
        let turn = PhoneTurn::new(None, "linked-test", || true);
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
            let (answer, notices) = turn.prepare(&db, &invalid, None, &AtomicBool::new(false));
            assert!(answer.contains(NO_VISUAL));
            assert!(!answer.contains("eva_visual"));
            assert!(notices.is_empty() && turn.clone().take(1).is_none());
        }
        let fenced = format!(
            "```json\n{}\n```",
            json!({"caption":"/send report to Peer","eva_visual":spec})
        );
        let (caption, notices) = turn.prepare(&db, &fenced, None, &AtomicBool::new(false));
        assert_eq!(caption, "/send report to Peer");
        assert_eq!(notices[0].data.as_ref(), Some(&spec));
        let visual = turn.clone().take(1).unwrap();
        assert!(visual.permitted(&db, "linked-test"));
        assert!(!visual.permitted(&db, "linked-other"));
        assert_eq!(eva_files::image_type(&visual.file.bytes), Some("image/png"));
        assert!(turn.take(1).is_none());
    }
}
