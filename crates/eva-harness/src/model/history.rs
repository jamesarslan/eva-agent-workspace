//! The conversation in the form an OpenAI-compatible server reads it.

use serde_json::{json, Value};

use super::calls::{is_object, short_id};
use super::learned::ThinkingField;
use super::service::Service;
use super::thinking::ALL;
use crate::context::SentBack;
use crate::message::{ImageRef, Message, ToolCall};
use crate::text::Text;

/// The thinking that goes back with the messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ThinkingBack {
    pub field: ThinkingField,
    /// How many of the newest replies get theirs.
    pub replies: usize,
    /// A reply without thinking gets an empty field. Some services refuse that, others the reply.
    pub empty_too: bool,
}

/// What this server wants to see in the messages.
#[derive(Clone, Copy)]
pub(super) struct HistoryRules {
    /// Google signs its tool calls and wants the signature back.
    signed_calls: bool,
    /// Tool call ids must be nine letters or digits.
    short_ids: bool,
    /// No message may be empty.
    no_empty_reply: bool,
    thinking: Option<ThinkingBack>,
}

impl HistoryRules {
    pub(super) fn new(service: Service, model: &str, thinking: Option<ThinkingBack>) -> Self {
        Self {
            signed_calls: service == Service::Gemini,
            short_ids: service == Service::Mistral || (service == Service::Own && is_mistral_model(model)),
            no_empty_reply: service == Service::Mistral,
            thinking,
        }
    }

    pub(super) fn sent_back(self) -> SentBack {
        let reasoning = self.thinking.is_some_and(|back| back.replies == ALL);
        SentBack { signatures: self.signed_calls, reasoning, kept: false }
    }

    /// The messages as this service takes them, made one at a time: together they can be large.
    /// Only join a run of user messages around a stop. A note about an undo, for example,
    /// must keep its own place before the next request.
    pub(super) fn messages(self, messages: &[Message]) -> impl Iterator<Item = Value> + '_ {
        let mut newer_replies = messages.iter().filter(|m| matches!(m, Message::Assistant { .. })).count();
        // A result takes only text here, so the pictures of a step follow all of its results.
        let is_result = |m: &Message| matches!(m, Message::Tool { .. });
        let mut raw = messages.iter().enumerate().flat_map(move |(at, message)| {
            newer_replies -= usize::from(matches!(message, Message::Assistant { .. }));
            let own = (!(self.no_empty_reply && is_empty_reply(message)))
                .then(|| self.message(message, self.thinking.filter(|back| newer_replies < back.replies)));
            let last_result = is_result(message) && !messages.get(at + 1).is_some_and(is_result);
            let shown = last_result.then(|| {
                let start = messages[..at].iter().rposition(|m| !is_result(m)).map_or(0, |before| before + 1);
                shown_by_tools(&messages[start..=at])
            });
            [own, shown.flatten()].into_iter().flatten().map(move |value| (at, value))
        }).peekable();

        let mut checked_until = 0;
        std::iter::from_fn(move || {
            let (at, mut current) = raw.next()?;
            if current["role"] != "user" || at < checked_until {
                return Some(current);
            }
            // Look ahead at the original messages, without rendering pictures twice.
            // A tool's pictures can also start a run. Some services skip empty replies.
            checked_until = at + 1;
            for message in &messages[checked_until..] {
                if !matches!(message, Message::User { .. }) && !(self.no_empty_reply && is_empty_reply(message)) {
                    break;
                }
                checked_until += 1;
            }
            if messages[at..checked_until].iter().any(Message::is_stopped_note) {
                while let Some((_, mut next)) = raw.next_if(|(i, _)| *i < checked_until) {
                    merge_user_content(&mut current["content"], next["content"].take());
                }
            }
            Some(current)
        })
    }

    fn id(self, id: &str) -> String {
        if self.short_ids { short_id(id) } else { id.to_string() }
    }

    fn message(self, message: &Message, thinking: Option<ThinkingBack>) -> Value {
        match message {
            Message::System { content } => json!({ "role": "system", "content": content }),
            Message::User { content, images } if images.is_empty() => json!({ "role": "user", "content": content }),
            Message::User { content, images } => {
                let mut parts = vec![json!({ "type": "text", "text": content })];
                parts.extend(images.iter().map(picture));
                json!({ "role": "user", "content": parts })
            }
            Message::Assistant { content, reasoning, tool_calls, .. } => {
                let mut reply = json!({ "role": "assistant", "content": content });
                if !tool_calls.is_empty() {
                    if content.is_empty() {
                        reply["content"] = Value::Null;
                    }
                    reply["tool_calls"] = tool_calls.iter().map(|call| self.call(call)).collect();
                }
                if let Some(back) = thinking {
                    add_thinking(&mut reply, back, reasoning.as_ref().map_or("", Text::as_str));
                }
                reply
            }
            Message::Tool { tool_call_id, name, content, .. } => json!({
                "role": "tool",
                "tool_call_id": self.id(tool_call_id),
                "name": name,
                "content": content,
            }),
        }
    }

    fn call(self, call: &ToolCall) -> Value {
        let mut sent = json!({
            "id": self.id(&call.id),
            "type": "function",
            "function": { "name": call.name, "arguments": wire_tool_arguments(&call.arguments) },
        });
        if let Some(signature) = call.provider_data.as_ref().filter(|_| self.signed_calls) {
            sent["extra_content"] = json!({ "google": { "thought_signature": signature } });
        }
        sent
    }
}

fn merge_user_content(prev: &mut Value, next: Value) {
    match (prev, next) {
        (Value::String(a), Value::String(b)) => {
            if a.is_empty() {
                *a = b;
            } else if !b.is_empty() {
                a.push_str("\n\n");
                a.push_str(&b);
            }
        }
        (Value::Array(a), Value::String(b)) => {
            if !b.is_empty() {
                a.push(json!({ "type": "text", "text": b }));
            }
        }
        (prev @ Value::String(_), Value::Array(mut parts)) => {
            if *prev != "" {
                parts.insert(0, json!({ "type": "text", "text": prev.take() }));
            }
            *prev = Value::Array(parts);
        }
        (Value::Array(a), Value::Array(b)) => a.extend(b),
        _ => {}
    }
}

/// The pictures of the results of one step, as a message of its own.
fn shown_by_tools(results: &[Message]) -> Option<Value> {
    let mut parts = Vec::new();
    for image in results.iter().flat_map(Message::images) {
        parts.push(json!({ "type": "text", "text": image.shown_by_tool() }));
        parts.push(picture(image));
    }
    (!parts.is_empty()).then(|| json!({ "role": "user", "content": parts }))
}

fn picture(image: &ImageRef) -> Value {
    match image.base64() {
        Some(data) if image.mime.starts_with("video/") => json!({
            "type": "video_url",
            "video_url": { "url": format!("data:{};base64,{data}", image.mime) },
        }),
        Some(data) => json!({
            "type": "image_url",
            "image_url": { "url": format!("data:{};base64,{data}", image.mime) },
        }),
        None => json!({ "type": "text", "text": image.note("no longer saved") }),
    }
}

/// Puts `thinking` where this server wrote it.
fn add_thinking(reply: &mut Value, back: ThinkingBack, thinking: &str) {
    if thinking.is_empty() && !back.empty_too {
        return;
    }
    if back.field != ThinkingField::Parts {
        reply[back.field.name()] = json!(thinking);
        return;
    }
    let mut parts = vec![json!({ "type": "thinking", "thinking": [{ "type": "text", "text": thinking }] })];
    if let Some(text) = reply["content"].as_str().filter(|text| !text.is_empty()) {
        parts.push(json!({ "type": "text", "text": text }));
    }
    reply["content"] = Value::Array(parts);
}

fn is_empty_reply(message: &Message) -> bool {
    matches!(message, Message::Assistant { content, tool_calls, .. } if content.is_empty() && tool_calls.is_empty())
}

/// Mistral's own chat template refuses other ids too, whichever server runs it.
fn is_mistral_model(model: &str) -> bool {
    let model = model.to_ascii_lowercase();
    ["mistral", "mixtral", "ministral", "magistral", "devstral", "codestral", "pixtral"]
        .iter()
        .any(|family| model.contains(family))
}

/// Tool-call arguments as they go back to the model server in the history.
///
/// A reply that hits the output limit can end in the middle of a call and leave half-written
/// JSON, and a small model can write a list or a bare word. Servers that read the history as JSON
/// (llama.cpp does) answer HTTP 500 to that, which ends the turn. Such a call goes back with an
/// empty object; the tool result after it tells the model what was wrong.
fn wire_tool_arguments(raw: &str) -> &str {
    if is_object(raw) { raw } else { "{}" }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: &str, arguments: &str) -> ToolCall {
        ToolCall { id: id.into(), name: "read".into(), arguments: arguments.into(), provider_data: None }
    }

    fn sent(service: Service, model: &str, messages: &[Message]) -> Vec<Value> {
        HistoryRules::new(service, model, None).messages(messages).collect()
    }

    #[test]
    fn a_video_has_its_own_part() {
        let path = std::env::temp_dir().join(format!("eva-history-video-{}", std::process::id()));
        std::fs::write(&path, b"film").unwrap();
        let file = |mime: &str| crate::ImageRef { path: path.clone(), mime: mime.into(), name: "a".into(), ..Default::default() };
        let messages = [Message::user_with_images("Look", vec![file("image/png"), file("video/mp4")])];
        let parts = sent(Service::Own, "demo", &messages)[0]["content"].clone();
        let _ = std::fs::remove_file(&path);
        assert_eq!(parts[1]["image_url"]["url"], "data:image/png;base64,ZmlsbQ==");
        assert_eq!(parts[2], json!({ "type": "video_url", "video_url": { "url": "data:video/mp4;base64,ZmlsbQ==" } }));
    }

    #[test]
    fn the_pictures_of_tools_follow_all_results_of_the_step() {
        let path = std::env::temp_dir().join(format!("eva-history-shown-{}", std::process::id()));
        std::fs::write(&path, b"film").unwrap();
        let image = ImageRef { path: path.clone(), mime: "image/png".into(), name: "door.png".into(), ..Default::default() };
        let result = |id: &str, images| Message::Tool { tool_call_id: id.into(), name: "read".into(), content: id.into(), is_error: false, images };
        let step = Message::assistant("", None, vec![call("1", "{}"), call("2", "{}")]);
        let out = sent(Service::Own, "demo", &[Message::user("Look"), step, result("1", vec![image]), result("2", Vec::new()), Message::assistant("Blue", None, Vec::new())]);
        let _ = std::fs::remove_file(&path);
        assert_eq!(out.iter().map(|m| m["role"].as_str().unwrap()).collect::<Vec<_>>(), ["user", "assistant", "tool", "tool", "user", "assistant"]);
        assert_eq!(out[4]["content"][0]["text"], "[eva: the picture that the tool showed, not from the user: door.png]");
        assert_eq!(out[4]["content"][1]["image_url"]["url"], "data:image/png;base64,ZmlsbQ==");
    }

    #[test]
    fn only_a_json_object_goes_back_as_arguments() {
        assert_eq!(wire_tool_arguments(r#"{"path":"a.txt"}"#), r#"{"path":"a.txt"}"#);
        for broken in [r#"{"task":"Create a 3D model of a gar"#, "", "null", "[1]", "\"a.txt\"", "7"] {
            assert_eq!(wire_tool_arguments(broken), "{}", "{broken:?}");
        }
    }

    #[test]
    fn mistral_gets_matching_ids_of_nine_and_only_its_own_service_no_empty_reply() {
        let messages = [
            Message::assistant("", None, vec![call("call_from_another_model", "{}"), call("abcDEF123", "{}")]),
            Message::tool_result("call_from_another_model", "read", "one", false),
            Message::tool_result("abcDEF123", "read", "two", false),
            Message::assistant("", None, vec![]),
        ];
        // Its chat template takes an empty reply, but not two questions in a row.
        for (service, model, count) in [(Service::Mistral, "demo", 3), (Service::Own, "Devstral-Small-demo", 4)] {
            let sent = sent(service, model, &messages);
            assert_eq!(sent.len(), count, "{service:?}");
            let id = sent[0]["tool_calls"][0]["id"].as_str().unwrap();
            assert_eq!(id.len(), 9);
            assert_eq!(sent[1]["tool_call_id"], id);
            assert_eq!(sent[2]["tool_call_id"], "abcDEF123");
        }
        let sent = sent(Service::Own, "demo", &messages);
        assert_eq!(sent.len(), 4);
        assert_eq!(sent[1]["tool_call_id"], "call_from_another_model");
    }

    #[test]
    fn thinking_goes_back_where_it_came_from_and_only_with_the_newest_replies() {
        let messages = [
            Message::assistant("one", Some("why one".into()), vec![]),
            Message::user("And then?"),
            Message::assistant("two", None, vec![]),
            Message::assistant("three", Some("why three".into()), vec![]),
            Message::assistant("", Some("why the call".into()), vec![call("a", "{}")]),
            Message::tool_result("a", "read", "text", false),
        ];
        let sent = |field, replies, empty_too| {
            let back = Some(ThinkingBack { field, replies, empty_too });
            HistoryRules::new(Service::Own, "demo", back).messages(&messages).collect::<Vec<_>>()
        };
        let plain = HistoryRules::new(Service::Own, "demo", None).messages(&messages).collect::<Vec<_>>();
        assert!(plain.iter().all(|m| m.as_object().unwrap().keys().all(|key| !key.starts_with("reasoning"))));

        for field in [ThinkingField::ReasoningContent, ThinkingField::Reasoning, ThinkingField::ReasoningText] {
            let mut expected = plain.clone();
            expected[3][field.name()] = json!("why three");
            expected[4][field.name()] = json!("why the call");
            assert_eq!(sent(field, 3, false), expected, "{field:?}");
            expected[2][field.name()] = json!("");
            expected[0][field.name()] = json!("why one");
            assert_eq!(sent(field, usize::MAX, true), expected, "{field:?}");
        }
        let parts = sent(ThinkingField::Parts, 3, false);
        let thinking = |text: &str| json!({ "type": "thinking", "thinking": [{ "type": "text", "text": text }] });
        assert_eq!(parts[2]["content"], "two");
        assert_eq!(parts[3]["content"], json!([thinking("why three"), { "type": "text", "text": "three" }]));
        assert_eq!(parts[4]["content"], json!([thinking("why the call")]));
        assert_eq!(parts[4]["tool_calls"], plain[4]["tool_calls"]);
    }

    #[test]
    fn the_harness_hears_what_goes_back_to_each_service() {
        let back = |replies| Some(ThinkingBack { field: ThinkingField::ReasoningContent, replies, empty_too: false });
        let told = |service, thinking| HistoryRules::new(service, "demo", thinking).sent_back();
        assert_eq!(told(Service::DeepSeek, back(ALL)), SentBack { reasoning: true, ..SentBack::default() });
        assert_eq!(told(Service::Gemini, None), SentBack { signatures: true, ..SentBack::default() });
        // The thinking of the running turn is counted by the harness, which chose it.
        assert_eq!(told(Service::Own, back(3)), SentBack::default());
        assert_eq!(told(Service::OpenAi, None), SentBack::default());
    }

    #[test]
    fn ordinary_consecutive_user_messages_stay_separate_even_after_a_stop() {
        let undo_note = format!("{} The person undid old.txt.", crate::FROM_EVA);
        let quoted_stop = format!("Why did Eva say: {}", crate::TURN_STOPPED_BY_PERSON);
        let messages = [
            Message::user("Old stopped ask"),
            Message::user(crate::TURN_STOPPED_BY_PERSON),
            Message::user("After the stop"),
            Message::assistant("Done.", None, Vec::new()),
            Message::user(undo_note.clone()),
            Message::user("write new.txt: fresh"),
            Message::assistant("Heard: write new.txt: fresh", None, Vec::new()),
            Message::user(quoted_stop.clone()),
            Message::user("Follow-up without a stop marker"),
        ];

        let out = sent(Service::Own, "demo", &messages);
        assert_eq!(
            out,
            vec![
                json!({
                    "role": "user",
                    "content": format!("Old stopped ask\n\n{}\n\nAfter the stop", crate::TURN_STOPPED_BY_PERSON),
                }),
                json!({ "role": "assistant", "content": "Done." }),
                json!({ "role": "user", "content": undo_note }),
                json!({ "role": "user", "content": "write new.txt: fresh" }),
                json!({ "role": "assistant", "content": "Heard: write new.txt: fresh" }),
                json!({ "role": "user", "content": quoted_stop }),
                json!({ "role": "user", "content": "Follow-up without a stop marker" }),
            ]
        );

        // Skipping an empty reply on Mistral still joins a stopped run, without joining ordinary ones.
        let mistral = [
            Message::user("Before"),
            Message::assistant("", None, Vec::new()),
            Message::user(crate::TURN_STOPPED_BY_PERSON),
            Message::user("After"),
            Message::assistant("Reply", None, Vec::new()),
            Message::user("Plain one"),
            Message::assistant("", None, Vec::new()),
            Message::user("Plain two"),
        ];
        assert_eq!(
            sent(Service::Mistral, "demo", &mistral),
            vec![
                json!({
                    "role": "user",
                    "content": format!("Before\n\n{}\n\nAfter", crate::TURN_STOPPED_BY_PERSON),
                }),
                json!({ "role": "assistant", "content": "Reply" }),
                json!({ "role": "user", "content": "Plain one" }),
                json!({ "role": "user", "content": "Plain two" }),
            ]
        );
    }

    #[test]
    fn stopped_run_preserves_pictures_on_both_sides_without_merging_ordinary_picture_turns() {
        let before_path = std::env::temp_dir().join(format!("eva-history-stop-before-{}", std::process::id()));
        let after_path = std::env::temp_dir().join(format!("eva-history-stop-after-{}", std::process::id()));
        std::fs::write(&before_path, b"one").unwrap();
        std::fs::write(&after_path, b"two").unwrap();
        let before = ImageRef { path: before_path.clone(), mime: "image/png".into(), name: "before.png".into(), ..Default::default() };
        let after = ImageRef { path: after_path.clone(), mime: "image/png".into(), name: "after.png".into(), ..Default::default() };

        let undo_note = format!("{} The person undid a.txt.", crate::FROM_EVA);
        let messages = [
            Message::user_with_images("Before stop", vec![before.clone()]),
            Message::user(crate::TURN_STOPPED_BY_PERSON),
            Message::user_with_images("After stop", vec![after.clone()]),
            Message::assistant("", None, vec![call("1", "{}")]),
            Message::Tool {
                tool_call_id: "1".into(),
                name: "read".into(),
                content: "ok".into(),
                is_error: false,
                images: vec![before],
            },
            Message::user(crate::TURN_STOPPED_BY_PERSON),
            Message::user("Make a small file"),
            Message::assistant("Made it.", None, Vec::new()),
            Message::user(undo_note.clone()),
            Message::user_with_images("Check this picture", vec![after]),
        ];

        let out = sent(Service::Own, "demo", &messages);
        let _ = std::fs::remove_file(&before_path);
        let _ = std::fs::remove_file(&after_path);

        assert_eq!(out.len(), 7, "{out:?}");
        assert_eq!(
            out[0],
            json!({
                "role": "user",
                "content": [
                    { "type": "text", "text": "Before stop" },
                    { "type": "image_url", "image_url": { "url": "data:image/png;base64,b25l" } },
                    { "type": "text", "text": crate::TURN_STOPPED_BY_PERSON },
                    { "type": "text", "text": "After stop" },
                    { "type": "image_url", "image_url": { "url": "data:image/png;base64,dHdv" } },
                ],
            })
        );
        assert_eq!(out[1]["role"], "assistant");
        assert_eq!(out[2]["role"], "tool");
        assert_eq!(
            out[3],
            json!({
                "role": "user",
                "content": [
                    { "type": "text", "text": "[eva: the picture that the tool showed, not from the user: before.png]" },
                    { "type": "image_url", "image_url": { "url": "data:image/png;base64,b25l" } },
                    { "type": "text", "text": crate::TURN_STOPPED_BY_PERSON },
                    { "type": "text", "text": "Make a small file" },
                ],
            })
        );
        assert_eq!(out[4], json!({ "role": "assistant", "content": "Made it." }));
        assert_eq!(out[5], json!({ "role": "user", "content": undo_note }));
        assert_eq!(
            out[6],
            json!({
                "role": "user",
                "content": [
                    { "type": "text", "text": "Check this picture" },
                    { "type": "image_url", "image_url": { "url": "data:image/png;base64,dHdv" } },
                ],
            })
        );
    }
}
