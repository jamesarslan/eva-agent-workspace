//! Conversation messages and model reply types.

use std::path::PathBuf;

use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::text::Text;

/// A tool invocation requested by the assistant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCall {
    /// Provider-assigned identifier for pairing the tool result.
    pub id: String,
    /// Name of the tool to invoke.
    pub name: String,
    /// Raw JSON arguments string as produced by the model.
    pub arguments: String,
    /// Optional opaque provider metadata (for example a reasoning signature) that must be
    /// echoed back unchanged on the next request to the same provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_data: Option<String>,
}

/// Stands in front of what a client keeps with a reply for one service only. Google's signatures
/// come without a mark. They are base64, so none of them begins like this.
const KEPT: &str = "eva:";

/// `data` for `provider_data`, marked for the service that alone gets it back.
pub fn kept_for(service: &str, data: &str) -> String {
    format!("{KEPT}{service}:{data}")
}

/// What was kept for `service`. `None` when nothing was, or when it belongs to another one.
pub fn kept_by<'a>(data: Option<&'a str>, service: &str) -> Option<&'a str> {
    data?.strip_prefix(KEPT)?.strip_prefix(service)?.strip_prefix(':')
}

/// Whether `data` is marked for a service. Without a mark it is a signature of Google.
pub fn is_kept(data: &str) -> bool {
    data.starts_with(KEPT)
}

/// How `provider_data` stands in a saved message. What is marked for a service has a field of its
/// own: Eva 0.25.0 knows only Google's signatures and would send it to Google as one.
mod saved_data {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    struct Saved<T> {
        #[serde(default = "none", skip_serializing_if = "Option::is_none")]
        provider_data: Option<T>,
        #[serde(default = "none", skip_serializing_if = "Option::is_none")]
        kept_data: Option<T>,
    }

    fn none<T>() -> Option<T> {
        None
    }

    pub fn serialize<S: Serializer>(data: &Option<String>, to: S) -> Result<S::Ok, S::Error> {
        let (kept_data, provider_data) = match data.as_deref() {
            Some(data) if super::is_kept(data) => (Some(data), None),
            other => (None, other),
        };
        Saved { provider_data, kept_data }.serialize(to)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Option<String>, D::Error> {
        Saved::<String>::deserialize(from).map(|saved| saved.kept_data.or(saved.provider_data))
    }
}

/// The type of a PDF.
pub const PDF: &str = "application/pdf";

/// An image or a PDF a person sent, or a picture a tool showed. A transcript keeps the place of the file, never its bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageRef {
    pub path: PathBuf,
    pub mime: String,
    pub name: String,
    /// How long a PDF is, when that is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pages: Option<u32>,
}

impl ImageRef {
    /// The file as base64, or `None` when it is no longer there.
    pub fn base64(&self) -> Option<String> {
        let bytes = std::fs::read(&self.path).ok()?;
        Some(base64::engine::general_purpose::STANDARD.encode(bytes))
    }

    /// What a model reads in place of an image it does not get.
    pub fn note(&self, why: &str) -> String {
        format!("[{} {}: {why}]", if self.is_pdf() { "PDF" } else { "Image" }, self.name)
    }

    /// What stands in front of a picture that a tool showed, so that the model does not take it for
    /// a message of the person.
    pub fn shown_by_tool(&self) -> String {
        format!("[eva: the picture that the tool showed, not from the user: {}]", self.name)
    }

    pub fn is_pdf(&self) -> bool {
        self.mime == PDF
    }
}

/// How a message begins that Eva wrote in the place of the person, to go on with the same job.
pub const FROM_EVA: &str = "[Automatic note from Eva, not from the user]";

/// How a daemon continuation message begins when Eva goes on by itself without new approval.
/// Shares [`FROM_EVA`] so every transcript caller recognizes it as program-authored, while keeping
/// the explicit warning that nobody approved anything new.
pub const WORK_CONTINUATION_FROM_EVA: &str =
    "[Automatic note from Eva, not from the user] Nobody approved anything new.";

/// Legacy prefix written by earlier daemon continuation rounds before they shared [`FROM_EVA`].
/// Recognized on read so older transcripts keep their summary, numbering and undo boundaries.
pub const LEGACY_WORK_FROM_EVA: &str =
    "[From Eva, the program, and not from the person. Nobody approved anything new.]";

/// Appended when the person stops a turn, so the model does not carry out the stopped request on
/// the next message unless the person asks it to go on.
pub const TURN_STOPPED_BY_PERSON: &str =
    "[Automatic note from Eva, not from the user] The person stopped this, so what they asked for above is off unless their next message takes it up again. Do only what the next message asks.";

fn has_eva_marker(text: &str, marker: &str) -> bool {
    text.strip_prefix(marker)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
}

/// Whether `text` begins with a program-authored Eva marker (canonical or legacy daemon prefix).
pub fn is_from_eva_text(text: &str) -> bool {
    has_eva_marker(text, FROM_EVA) || has_eva_marker(text, LEGACY_WORK_FROM_EVA)
}

/// One message in a conversation transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Message {
    /// System instructions guiding the model.
    System { content: Text },
    /// Input from the user.
    User {
        content: Text,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<ImageRef>,
    },
    /// Output from the assistant: text, optional thinking, and zero or more tool calls.
    Assistant {
        #[serde(default, skip_serializing_if = "Text::is_empty")]
        content: Text,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning: Option<Text>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<ToolCall>,
        #[serde(flatten, with = "saved_data")]
        provider_data: Option<String>,
    },
    /// Output returned from running a tool call.
    Tool {
        tool_call_id: String,
        name: String,
        content: Text,
        #[serde(default)]
        is_error: bool,
        /// Pictures that the tool showed, such as the one that `read_file` opened.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<ImageRef>,
    },
}

impl Message {
    /// Whether Eva wrote this message in the person's place.
    pub fn is_from_eva(&self) -> bool {
        matches!(self, Self::User { content, .. } if is_from_eva_text(content.as_str()))
    }

    /// Whether this message marks a turn that the person stopped.
    pub fn is_stopped_note(&self) -> bool {
        matches!(self, Self::User { content, .. } if content.as_str() == TURN_STOPPED_BY_PERSON)
    }

    /// Whether it begins a job of the person: they wrote it, and not Eva in their place.
    pub fn begins_job(&self) -> bool {
        matches!(self, Self::User { .. }) && !self.is_from_eva()
    }

    pub fn system(content: impl Into<Text>) -> Self {
        Message::System {
            content: content.into(),
        }
    }

    pub fn user(content: impl Into<Text>) -> Self {
        Self::user_with_images(content, Vec::new())
    }

    pub fn user_with_images(content: impl Into<Text>, images: Vec<ImageRef>) -> Self {
        Message::User {
            content: content.into(),
            images,
        }
    }

    pub fn assistant(
        content: impl Into<Text>,
        reasoning: Option<String>,
        tool_calls: Vec<ToolCall>,
    ) -> Self {
        Message::Assistant {
            content: content.into(),
            reasoning: reasoning.map(Text::from),
            tool_calls,
            provider_data: None,
        }
    }

    pub fn assistant_with_provider_data(
        content: impl Into<Text>,
        reasoning: Option<String>,
        tool_calls: Vec<ToolCall>,
        provider_data: Option<String>,
    ) -> Self {
        Message::Assistant {
            content: content.into(),
            reasoning: reasoning.map(Text::from),
            tool_calls,
            provider_data,
        }
    }

    pub fn tool_result(
        tool_call_id: impl Into<String>,
        name: impl Into<String>,
        content: impl Into<Text>,
        is_error: bool,
    ) -> Self {
        Message::Tool {
            tool_call_id: tool_call_id.into(),
            name: name.into(),
            content: content.into(),
            is_error,
            images: Vec::new(),
        }
    }

    /// The pictures of this message, whoever sent them.
    pub fn images(&self) -> &[ImageRef] {
        match self {
            Message::User { images, .. } | Message::Tool { images, .. } => images,
            Message::System { .. } | Message::Assistant { .. } => &[],
        }
    }

    /// Say something in place of the pictures that `goes` does not want to send.
    pub fn without_images(&mut self, goes: impl Fn(&ImageRef) -> bool, why: &str) {
        if let Message::User { content, images } | Message::Tool { content, images, .. } = self {
            for image in images.iter().filter(|image| !goes(image)) {
                content.push('\n');
                content.push_str(&image.note(why));
            }
            images.retain(goes);
        }
    }
}

/// Token usage reported by a model server, when available.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    #[serde(default)]
    pub prompt_tokens: u64,
    #[serde(default)]
    pub completion_tokens: u64,
    #[serde(default)]
    pub total_tokens: u64,
    /// Prompt tokens the server read before and reused. Part of `prompt_tokens`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cached_tokens: u64,
}

fn is_zero(count: &u64) -> bool {
    *count == 0
}

/// Why the model stopped generating a single reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FinishReason {
    Stop,
    ToolCalls,
    Length,
    ContentFilter,
    Cancelled,
    Other(String),
}

impl FinishReason {
    pub fn from_api(raw: &str) -> Self {
        match raw {
            // `eos`: Together. `model_length`: Mistral, when the context window is full.
            "stop" | "eos" => FinishReason::Stop,
            "tool_calls" | "function_call" => FinishReason::ToolCalls,
            "length" | "model_length" => FinishReason::Length,
            "content_filter" => FinishReason::ContentFilter,
            other => FinishReason::Other(other.to_string()),
        }
    }
}

/// A single completed response from a model call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelReply {
    /// Assistant answer text (excludes `reasoning`).
    pub content: String,
    /// Optional thinking text (e.g. `reasoning_content`), kept apart from `content`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    /// Tool calls requested by the model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    /// Why generation stopped.
    pub finish_reason: FinishReason,
    /// Optional token counts (many local servers omit this).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    /// Optional opaque provider metadata associated with the assistant text part.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_data: Option<String>,
}

impl ModelReply {
    /// Convert this reply into an assistant `Message` for the transcript.
    pub fn into_message(self) -> Message {
        Message::Assistant {
            content: self.content.into(),
            reasoning: self.reasoning.map(Text::from),
            tool_calls: self.tool_calls,
            provider_data: self.provider_data,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_kept_for_one_service_is_nothing_to_another() {
        let kept = kept_for("anthropic", "[1:2]");
        assert_eq!(kept_by(Some(&kept), "anthropic"), Some("[1:2]"));
        assert_eq!((kept_by(Some(&kept), "openai"), kept_by(Some(&kept), "anth"), kept_by(None, "anthropic")), (None, None, None));
        assert!(is_kept(&kept) && !is_kept("CpYBAY89a1+/=="));
        assert_eq!(kept_by(Some("CpYBAY89a1+/=="), "anthropic"), None);
    }

    #[test]
    fn an_older_eva_does_not_take_what_is_kept_for_a_signature_of_google() {
        let said = |data: Option<&str>| Message::assistant_with_provider_data("Yes.", None, Vec::new(), data.map(str::to_string));
        let kept = kept_for("anthropic", "[1:2]");
        for (data, line) in [
            (None, r#"{"role":"assistant","content":"Yes."}"#.to_string()),
            (Some("CpYB=="), r#"{"role":"assistant","content":"Yes.","provider_data":"CpYB=="}"#.to_string()),
            (Some(kept.as_str()), format!(r#"{{"role":"assistant","content":"Yes.","kept_data":"{kept}"}}"#)),
        ] {
            assert_eq!(serde_json::to_string(&said(data)).unwrap(), line);
            assert_eq!(serde_json::from_str::<Message>(&line).unwrap(), said(data));
        }
        // Where it stood before it had a field of its own.
        let before = format!(r#"{{"role":"assistant","content":"Yes.","provider_data":"{kept}"}}"#);
        assert_eq!(serde_json::from_str::<Message>(&before).unwrap(), said(Some(&kept)));
    }

    #[test]
    fn continuation_markers_are_recognized_without_misclassifying_user_mentions() {
        assert!(WORK_CONTINUATION_FROM_EVA.starts_with(FROM_EVA));
        assert!(WORK_CONTINUATION_FROM_EVA.contains("Nobody approved anything new."));
        assert!(TURN_STOPPED_BY_PERSON.starts_with(FROM_EVA));

        for eva_note in [
            FROM_EVA.to_string(),
            format!("{FROM_EVA} You are not done yet."),
            format!("{FROM_EVA}\nGo on."),
            WORK_CONTINUATION_FROM_EVA.to_string(),
            format!("{WORK_CONTINUATION_FROM_EVA} These tasks of your list are still open:\n- Finish"),
            LEGACY_WORK_FROM_EVA.to_string(),
            format!("{LEGACY_WORK_FROM_EVA} "),
            format!("{LEGACY_WORK_FROM_EVA} Eva was started again in the middle of the work."),
            TURN_STOPPED_BY_PERSON.to_string(),
        ] {
            let msg = Message::user(eva_note.clone());
            assert!(msg.is_from_eva(), "expected Eva note: {eva_note}");
            assert!(!msg.begins_job(), "Eva note must not begin a job: {eva_note}");
        }

        for real_user in [
            "Make two folders".to_string(),
            format!("Why did the log show {FROM_EVA} earlier?"),
            format!("Explain {WORK_CONTINUATION_FROM_EVA} in the transcript"),
            format!("What does {LEGACY_WORK_FROM_EVA} mean?"),
            format!("> {FROM_EVA} Go on"),
            format!(" {FROM_EVA} quoted with leading space"),
            format!(" {LEGACY_WORK_FROM_EVA} quoted with leading space"),
            format!("{FROM_EVA}? What is that?"),
            format!("{LEGACY_WORK_FROM_EVA}?"),
            "Automatic note from Eva, not from the user: please check".to_string(),
            "From Eva, the program, and not from the person.".to_string(),
            "[From Eva, the program] please fix the bug".to_string(),
            "[Automatic note from Eva] please fix the bug".to_string(),
        ] {
            let msg = Message::user(real_user.clone());
            assert!(!msg.is_from_eva(), "must not misclassify user message: {real_user}");
            assert!(msg.begins_job(), "real user message must begin a job: {real_user}");
        }

        let reply = Message::assistant(WORK_CONTINUATION_FROM_EVA, None, Vec::new());
        assert!(!reply.is_from_eva() && !reply.begins_job());
        let sys = Message::system(FROM_EVA);
        assert!(!sys.is_from_eva() && !sys.begins_job());
    }

    #[test]
    fn canonical_and_legacy_continuations_preserve_summary_numbering_and_undo() {
        use crate::context::build_model_view;
        use crate::kept::Kept;
        use crate::session::{Session, SessionSummary};

        for (label, prefix) in [
            ("canonical", WORK_CONTINUATION_FROM_EVA),
            ("legacy", LEGACY_WORK_FROM_EVA),
        ] {
            let base = std::env::temp_dir().join(format!(
                "eva-msg-cont-{label}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&base);
            let repo = base.join("demo-repo");
            let sessions = base.join("sessions");
            std::fs::create_dir_all(&repo).unwrap();
            let root = repo.canonicalize().unwrap();
            std::fs::write(root.join("a.txt"), "before\n").unwrap();
            std::fs::write(root.join("b.txt"), "before\n").unwrap();

            let mut session = Session::create_with_metadata(
                &sessions,
                "one",
                &root.display().to_string(),
                "demo",
            )
            .unwrap();
            let kept = Kept::beside(session.path());

            let continuation = format!("{prefix} These tasks of your list are still open:\n- Finish b.txt");
            let user_mention = format!("Does {prefix} show up in old logs?");

            session.append_message(Message::system("You are Eva.")).unwrap();
            // Job 1
            session.append_message(Message::user("First request")).unwrap();
            assert_eq!(session.job(), 1, "{label}");
            kept.write(session.job(), "c1", &root.join("a.txt"), "a.txt", "from-first\n").unwrap();
            session.append_message(Message::assistant("Did first.", None, Vec::new())).unwrap();

            // Job 2 + program continuation round
            session.append_message(Message::user("Second request")).unwrap();
            assert_eq!(session.job(), 2, "{label}");
            kept.write(session.job(), "c2", &root.join("a.txt"), "a.txt", "from-second-1\n").unwrap();
            session.append_message(Message::assistant("Started second.", None, Vec::new())).unwrap();
            session.append_message(Message::user(continuation.clone())).unwrap();
            assert_eq!(session.job(), 2, "{label}: continuation must stay on job 2");
            kept.write(session.job(), "c3", &root.join("b.txt"), "b.txt", "from-second-2\n").unwrap();
            session.append_message(Message::assistant("Finished second.", None, Vec::new())).unwrap();

            // Numbering and rounds treat continuation as part of job 2.
            assert_eq!(
                session.asked().collect::<Vec<_>>(),
                [(1, "First request"), (2, "Second request")],
                "{label}"
            );
            assert_eq!(session.rounds(2), 2, "{label}");

            // Model view after compaction preserves the real newest owner request, not the continuation.
            let summary = SessionSummary {
                covers_through_message: 6,
                summary: "short".into(),
                includes_first: false,
            };
            let view = build_model_view(session.messages(), Some(&summary), None);
            assert!(
                view.contains(&Message::user("Second request")),
                "{label}: view must keep newest owner request: {view:?}"
            );
            assert!(
                !view.contains(&Message::user(continuation.clone())),
                "{label}: summarized continuation must not be pinned as newest user request: {view:?}"
            );

            // Undo rolls back both the initial step and the continuation step of job 2 together,
            // while keeping job 1's edit intact.
            kept.undo(&root, None, false, &|_| false).unwrap();
            assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "from-first\n", "{label}");
            assert_eq!(std::fs::read_to_string(root.join("b.txt")).unwrap(), "before\n", "{label}");

            // A real user message that merely mentions the note still begins a new job.
            session.append_message(Message::user(user_mention.clone())).unwrap();
            assert_eq!(session.job(), 4, "{label}");
            assert_eq!(
                session.asked().collect::<Vec<_>>(),
                [(1, "First request"), (2, "Second request"), (4, user_mention.as_str())],
                "{label}"
            );

            // Title and message_count skip a leading continuation note.
            let mut s2 = Session::create(&sessions, "two").unwrap();
            s2.append_message(Message::user(continuation)).unwrap();
            s2.append_message(Message::user("Real title")).unwrap();
            assert_eq!(crate::glance(s2.path()).unwrap().title.as_deref(), Some("Real title"), "{label}");
            let listed = crate::list_sessions(&sessions).unwrap();
            let two = listed.iter().find(|info| info.id == "two").unwrap();
            assert_eq!((two.title.as_deref(), two.message_count), (Some("Real title"), 1), "{label}");

            let _ = std::fs::remove_dir_all(&base);
        }
    }
}
