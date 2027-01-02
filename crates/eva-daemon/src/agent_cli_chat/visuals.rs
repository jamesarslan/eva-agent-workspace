//! A connected CLI can format a visual reply even with no tool access. It
//! chooses only the content. The daemon owns the file and its download link.
use super::{AtomicBool, CliInvocationOutcome, DeltaSink, EvaDb, Ordering, Value};
use crate::artifacts_api::{delivered_from_validated, format_artifact_markdown, stage_visual};
use crate::harness_chat::visuals::{holds_secret, images_on};
use serde::Deserialize;
use std::cell::Cell;

const FAILED: &str = "I couldn’t make the attachment. Try asking for a simpler version.";
const MAX_REPLY: usize = 64 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Access {
    None,
    Local,
    Images,
}

impl Access {
    // A structured vendor reply cannot stop for Native tool approval.
    // Keep local attachments available even when a paid prompt is forbidden.
    pub(super) fn for_turn(db: &EvaDb, enabled: bool, cap: crate::policy::CapabilityLevel) -> Self {
        if !enabled {
            Self::None
        } else if crate::harness_chat::visuals::image_capability(cap) && may_spend(db) {
            Self::Images
        } else {
            Self::Local
        }
    }
}

fn may_spend(db: &EvaDb) -> bool {
    db.work_level() != eva_worklevel::WorkLevel::Safe
        && db.project_access != crate::agent_spaces::access::Access::Strict
        && !db.agent.as_ref().is_some_and(|p| p.options.ask_changes)
        && images_on(db, eva_images::Audience::Native)
}

pub(super) fn guidance(access: Access) -> String {
    format!(
        "Answer normally in plain text or Markdown. If asked for a chart, table image, drawing or PDF, or if one makes the answer clearer, Eva can attach it here even without tools. \
         Respect requests for text alone. For a visual, return ONLY a JSON object with two keys, caption (a short plain reply in the user's language) and eva_visual (described below). \
         Example: {{\"caption\":\"Five hours in total.\",\"eva_visual\":{{\"kind\":\"chart\",\"title\":\"Study\",\"unit\":\"h\",\"labels\":[\"Mon\",\"Tue\"],\"values\":[2,3]}}}}. \
         Do not create another copy, name a recipient or claim delivery. {} {}",
        eva_visuals::GUIDE, if access == Access::Images { eva_images::REPLY } else { "" }
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    caption: String,
    eva_visual: Value,
}

fn attachment(db: &EvaDb, raw: &str, cancel: &AtomicBool, access: Access) -> Option<String> {
    if raw.len() > MAX_REPLY {
        return None;
    }
    let body = raw
        .strip_prefix("```json")
        .or_else(|| raw.strip_prefix("```"))
        .and_then(|s| s.strip_suffix("```"))
        .unwrap_or(raw);
    let Reply {
        caption,
        eva_visual,
    } = serde_json::from_str(body).ok()?;
    let caption = caption.trim();
    if caption.is_empty()
        || caption.encode_utf16().count() > 1024
        || caption.chars().any(|c| c.is_control() && c != '\n')
        || holds_secret(db, &Value::String(caption.to_owned()))
        || holds_secret(db, &eva_visual)
    {
        return None;
    }
    let file = if eva_visual["kind"] == "image" {
        if access != Access::Images || !may_spend(db) {
            return None;
        }
        eva_images::reply(
            &db.data_dir(),
            eva_images::Audience::Native,
            &eva_visual,
            cancel,
        )
        .ok()?
    } else {
        eva_visuals::render(&eva_visual).ok()?
    };
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let valid = stage_visual(db, &file)?;
    let art = delivered_from_validated(&valid, eva_visual["title"].as_str());
    Some(format!("{caption}\n\n{}", format_artifact_markdown(&art)))
}

/// Keep streaming prose, including progress before a tool call. Once a JSON
/// object starts, leave its bytes in the CLI's existing answer buffer until
/// the CLI confirms success. Even the opening fence can span several deltas.
#[derive(Default)]
pub(super) struct Stream {
    sent: Cell<usize>,
    prefix: Cell<String>,
    held: Cell<bool>,
}

impl Stream {
    pub(super) fn push(&self, chunk: &str, emit: DeltaSink<'_>) {
        if self.held.get() {
            return;
        }
        let mut prefix = self.prefix.take();
        let text = if prefix.is_empty() {
            chunk
        } else {
            prefix.push_str(chunk);
            &prefix
        };
        let mut end = text.len();
        for (start, _) in text.match_indices(['{', '`']) {
            let tail = &text[start..];
            let body = tail
                .strip_prefix("```json")
                .or_else(|| tail.strip_prefix("```"))
                .unwrap_or(tail)
                .trim_start();
            let key = body.strip_prefix('{').map(str::trim_start);
            if key.is_some_and(|s| s.starts_with('"')) {
                self.held.set(true);
            } else if "```json".starts_with(tail) || body.is_empty() || key == Some("") {
                // A few bytes are enough for a split delimiter. Bound the
                // extra buffer even for a run of arbitrary whitespace.
                if tail.len() > 64 {
                    self.held.set(true);
                } else {
                    self.prefix.set(tail.to_string());
                }
            } else {
                continue;
            }
            end = start;
            break;
        }
        if end > 0 {
            self.sent.set(self.sent.get() + end);
            emit(&text[..end]);
        }
    }

    pub(super) fn finish(
        self,
        db: &EvaDb,
        access: Access,
        outcome: &mut CliInvocationOutcome,
        cancel: &AtomicBool,
        emit: DeltaSink<'_>,
    ) {
        if !self.held.get() && self.prefix.take().is_empty() {
            return;
        }
        let Some(tail) = outcome.answer.get(self.sent.get()..) else {
            return;
        };
        if !tail.contains("\"eva_visual\"") && !(outcome.cancelled && self.held.get()) {
            emit(tail);
            return;
        }
        let stopped = || outcome.cancelled || cancel.load(Ordering::Relaxed);
        let rendered =
            if access != Access::None && !stopped() && outcome.question_batches.is_empty() {
                attachment(db, tail.trim(), cancel, access)
            } else {
                None
            };
        outcome.answer.truncate(self.sent.get());
        if stopped() {
            outcome.cancelled = true;
            return;
        }
        let text = rendered.as_deref().unwrap_or(FAILED);
        outcome.answer.push_str(text);
        emit(text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;

    #[test]
    fn restricted_cli_replies_keep_local_drawings_without_requesting_a_paid_image() {
        use crate::policy::CapabilityLevel::*;
        let home = tempfile::tempdir().unwrap();
        let db = EvaDb::open(home.path().join("eva.db")).unwrap();
        let grant = eva_images::Choice {
            model: eva_images::Model::Automatic,
            ..Default::default()
        };
        eva_images::save(home.path(), grant, None, None).unwrap();
        let fake =
            json!({"caption":"Here","eva_visual":{"kind":"image","prompt":"A kite"}}).to_string();
        let cancel = AtomicBool::new(false);
        assert_eq!(Access::for_turn(&db, false, Orchestrator), Access::None);
        for cap in [ReadOnly, DraftOnly] {
            assert!(!crate::harness_chat::visuals::image_capability(cap));
            let access = Access::for_turn(&db, true, cap);
            assert_eq!(access, Access::Local);
            assert!(!guidance(access).contains(eva_images::REPLY));
            assert!(attachment(&db, &fake, &cancel, access).is_none());
        }
        let mut safe = db.clone();
        safe.from_afar = true;
        assert_eq!(Access::for_turn(&safe, true, Orchestrator), Access::Local);
        assert!(attachment(&safe, &fake, &cancel, Access::Images).is_none());
        assert!(!home.path().join("image-usage").exists());
    }

    #[test]
    fn cli_visual_replies_preserve_text_and_refuse_secrets_and_cancelled_output() {
        let home = tempfile::tempdir().unwrap();
        let db = EvaDb::open(home.path().join("eva.db")).unwrap();
        let stream = Stream::default();
        let text = RefCell::new(String::new());
        let push = |s: &str| text.borrow_mut().push_str(s);
        stream.push("Still working.", &push);
        assert_eq!(&*text.borrow(), "Still working.");
        stream.push("\n\n```rust\nfn main() {}\n", &push);
        assert!(text.borrow().ends_with("fn main() {}\n"));
        stream.push("```", &push);
        let mut result = CliInvocationOutcome {
            answer: "Still working.\n\n```rust\nfn main() {}\n```".into(),
            ..Default::default()
        };
        stream.finish(
            &db,
            Access::Local,
            &mut result,
            &AtomicBool::new(false),
            &push,
        );
        assert_eq!(*text.borrow(), result.answer);

        let pdf = json!({"kind":"pdf","title":"Plan","text":"Monday and Tuesday."});
        let reply = json!({"caption":"Your plan.","eva_visual":pdf}).to_string();
        let secret = reply.replace("Monday", r#"password=\u0073wordfish"#);
        for (raw, enabled, cancelled) in [
            (reply.clone(), false, false),
            (reply.clone(), true, true),
            ("{\"caption\":\"Partial".into(), true, true),
            (secret, true, false),
            (
                json!({"caption":"A","eva_visual":pdf,"path":"read.txt"}).to_string(),
                true,
                false,
            ),
            ("{\"eva_visual\":".into(), true, false),
        ] {
            let stream = Stream::default();
            text.borrow_mut().clear();
            for c in raw.chars() {
                stream.push(&c.to_string(), &push);
            }
            assert!(text.borrow().is_empty());
            let mut outcome = CliInvocationOutcome {
                answer: raw,
                cancelled,
                ..Default::default()
            };
            stream.finish(
                &db,
                if enabled { Access::Local } else { Access::None },
                &mut outcome,
                &AtomicBool::new(cancelled),
                &push,
            );
            assert_eq!(outcome.answer, if cancelled { "" } else { FAILED });
            assert_eq!(*text.borrow(), outcome.answer);
        }
        assert!(!db.data_dir().join("artifacts").exists());

        let stream = Stream::default();
        text.borrow_mut().clear();
        let mut outcome = CliInvocationOutcome {
            answer: format!("Checking.\n\n```json\n{reply}\n```"),
            ..Default::default()
        };
        for c in outcome.answer.chars() {
            stream.push(&c.to_string(), &push);
        }
        assert_eq!(&*text.borrow(), "Checking.\n\n");
        stream.finish(
            &db,
            Access::Local,
            &mut outcome,
            &AtomicBool::new(false),
            &push,
        );
        assert_eq!(*text.borrow(), outcome.answer);
        assert!(outcome
            .answer
            .starts_with("Checking.\n\nYour plan.\n\n[Plan](/api/files/artifact?path="));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn connected_cli_chat_streams_and_saves_the_visual_instead_of_json() {
        use super::super::{run_agent_cli_turn, AgentCliTurnContext, CliAgentKind, EvaConfig};
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let db = EvaDb::open(home.path().join("eva.db")).unwrap();
        let cfg = EvaConfig::default();
        let id = "vp_0123456789abcdef0123456789abcdef";
        crate::agent_profiles::seed_test(&db, id, "omp", "openai-codex", "sample");
        let bin = home.path().join("omp");
        std::fs::write(&bin, r#"#!/bin/sh
set -eu
case "$*" in
    *"usage accounts"*) echo '{"accounts":[{"provider":"openai-codex","identityKey":"sample"}]}'; exit 0 ;;
    *"--no-tools"*) ;;
    *) exit 2 ;;
esac
case "$(cat)" in
    *eva_visual*)
        echo '{"type":"text_delta","delta":"{"}'
        echo '{"type":"text_delta","delta":"\"caption\":\"Your chart.\",\"eva_visual\":{\"kind\":\"chart\",\"title\":\"Hours\",\"labels\":[\"Mon\",\"Tue\"],\"values\":[2,3]}}"}'
        ;;
    *) echo '{"type":"text_delta","delta":"Plan only."}' ;;
esac
echo '{"type":"agent_end"}'
"#).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();
        let selected = crate::agent_profiles::acquire(&cfg, &db, id, "omp", Some(bin))
            .await
            .unwrap();
        let dot = db.get_dot("eva").unwrap().unwrap();
        for mode in ["plan", "chat"] {
            let streamed = RefCell::new(String::new());
            let ctx = AgentCliTurnContext {
                selected: Some(selected.clone()),
                chat_mode: Some(mode.into()),
                ..Default::default()
            };
            let (answer, _) = run_agent_cli_turn(
                &cfg,
                &db,
                &dot,
                "eva",
                mode,
                "local-owner",
                "Show hours.",
                CliAgentKind::Omp,
                &crate::router::no_progress,
                &|s| streamed.borrow_mut().push_str(s),
                &AtomicBool::new(false),
                ctx,
            )
            .unwrap();
            assert_eq!(*streamed.borrow(), answer.content);
            let saved = db
                .list_messages_for_thread("eva", mode, 10)
                .unwrap()
                .pop()
                .unwrap();
            assert_eq!(saved.content, answer.content);
            if mode == "plan" {
                assert_eq!(saved.content, "Plan only.");
                assert!(!db.data_dir().join("artifacts").exists());
            } else {
                assert!(
                    saved
                        .content
                        .starts_with("Your chart.\n\n![Hours](/api/files/artifact?path="),
                    "{saved:?}"
                );
                assert_eq!(saved.content.matches("artifact?path=").count(), 1);
                assert!(!saved.content.contains("eva_visual"));
            }
        }
        assert!(db.list_approvals(10).unwrap().is_empty());
    }
}
