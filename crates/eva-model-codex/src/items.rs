//! Eva's messages and tools in the form that Codex keeps a conversation in.

use eva_harness::{ImageRef, Message, ToolSpec};
use serde_json::{json, Value};

/// Eva's notes that are part of one request only, such as the plan, begin like this on their own line.
const NOTE: &str = "[eva:";

/// The instructions at the start, and the conversation after them.
pub(crate) fn split(messages: &[Message]) -> (String, &[Message]) {
    let count = messages.iter().take_while(|message| matches!(message, Message::System { .. })).count();
    let (system, rest) = messages.split_at(count);
    fn text(message: &Message) -> &str {
        match message {
            Message::System { content } => content,
            _ => "",
        }
    }
    (system.iter().map(text).collect::<Vec<_>>().join("\n\n"), rest)
}

pub(crate) fn tools(specs: &[ToolSpec]) -> Vec<Value> {
    let tool = |spec: &ToolSpec| {
        json!({
            "type": "function",
            "name": spec.name,
            "description": spec.description,
            "inputSchema": spec.parameters_schema,
        })
    };
    specs.iter().map(tool).collect()
}

pub(crate) fn history(messages: &[Message]) -> Vec<Value> {
    let mut items = Vec::new();
    for message in messages {
        match message {
            Message::System { content } => items.push(said("developer", vec![text("input_text", content)])),
            Message::User { content, images } => {
                let mut parts = vec![text("input_text", content)];
                for image in images {
                    parts.push(picture(image));
                }
                items.push(said("user", parts));
            }
            Message::Assistant { content, tool_calls, .. } => {
                if !content.trim().is_empty() {
                    items.push(said("assistant", vec![text("output_text", content)]));
                }
                items.extend(tool_calls.iter().map(|call| {
                    json!({"type": "function_call", "name": call.name, "arguments": call.arguments, "call_id": call.id})
                }));
            }
            Message::Tool { tool_call_id, content, images, .. } => {
                let mut output = json!(content);
                if !images.is_empty() {
                    let parts = std::iter::once(text("input_text", content)).chain(images.iter().map(picture));
                    output = parts.collect();
                }
                items.push(json!({"type": "function_call_output", "call_id": tool_call_id, "output": output}));
            }
        }
    }
    items
}

fn said(role: &str, content: Vec<Value>) -> Value {
    json!({"type": "message", "role": role, "content": content})
}

fn text(kind: &str, text: &str) -> Value {
    json!({"type": kind, "text": text})
}

/// The result of a tool as Codex takes it while the model waits for it.
pub(crate) fn result(content: &str, images: &[ImageRef]) -> Vec<Value> {
    let shown = images.iter().map(|image| match image.base64() {
        Some(data) => json!({"type": "inputImage", "imageUrl": format!("data:{};base64,{data}", image.mime)}),
        None => text("inputText", &image.note("no longer saved")),
    });
    std::iter::once(text("inputText", content)).chain(shown).collect()
}

fn picture(image: &ImageRef) -> Value {
    match image.base64() {
        Some(data) => json!({"type": "input_image", "image_url": format!("data:{};base64,{data}", image.mime)}),
        None => text("input_text", &image.note("no longer saved")),
    }
}

/// Whether `new` says the same as `old`, which the model already has. Thoughts are not compared:
/// Codex keeps its own.
pub(crate) fn same(old: &Message, new: &Message) -> bool {
    match (old, new) {
        (Message::System { content: old }, Message::System { content: new }) => old == new,
        (Message::User { content: old, images: seen }, Message::User { content: new, images }) => {
            same_text(old, new) && seen.iter().map(|i| &i.path).eq(images.iter().map(|i| &i.path))
        }
        (
            Message::Assistant { content: old, tool_calls: made, .. },
            Message::Assistant { content: new, tool_calls: calls, .. },
        ) => {
            let key = |call: &eva_harness::ToolCall| (call.id.clone(), call.name.clone(), call.arguments.clone());
            old.trim() == new.trim() && made.iter().map(key).eq(calls.iter().map(key))
        }
        (
            Message::Tool { tool_call_id: id, content: old, .. },
            Message::Tool { tool_call_id: new_id, content: new, .. },
        ) => id == new_id && same_text(old, new),
        _ => false,
    }
}

/// The model may have one of Eva's notes under a message, from the request that brought it.
fn same_text(old: &str, new: &str) -> bool {
    old.strip_prefix(new).is_some_and(|more| more.is_empty() || more.trim_start().starts_with(NOTE))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(content: &str) -> Message {
        Message::Tool { tool_call_id: "1".into(), name: "read_file".into(), content: content.into(), is_error: false, images: Vec::new() }
    }

    #[test]
    fn a_note_of_the_last_request_does_not_make_a_message_new() {
        let old = tool("41\n\n[eva: your plan now, 1 of 2 steps done.]\n[eva: to do: Add]");
        assert!(same(&old, &tool("41")));
        assert!(!same(&tool("41 and more"), &tool("41")), "a result that was shortened is a new one");
        assert!(!same(&tool("41"), &tool("42")));
    }

    #[test]
    fn a_picture_goes_along_and_a_lost_one_is_named() {
        let path = std::env::temp_dir().join(format!("eva-picture-{}", std::process::id()));
        std::fs::write(&path, b"demo").unwrap();
        let image = |path: &std::path::Path| ImageRef { path: path.into(), mime: "image/png".into(), name: "a.png".into(), ..Default::default() };
        let images = vec![image(&path), image(&path.with_extension("gone"))];
        let items = history(&[Message::User { content: "Look".into(), images }]);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(items[0]["content"][0]["text"], "Look");
        assert_eq!(items[0]["content"][1]["image_url"], "data:image/png;base64,ZGVtbw==");
        assert_eq!(items[0]["content"][2]["text"], "[Image a.png: no longer saved]");
    }

    #[test]
    fn a_picture_that_a_tool_showed_is_part_of_its_result() {
        let path = std::env::temp_dir().join(format!("eva-shown-{}", std::process::id()));
        std::fs::write(&path, b"demo").unwrap();
        let image = ImageRef { path: path.clone(), mime: "image/png".into(), name: "a.png".into(), ..Default::default() };
        let live = result("Picture a.png", std::slice::from_ref(&image));
        let shown = Message::Tool { tool_call_id: "1".into(), name: "read_file".into(), content: "Picture a.png".into(), is_error: false, images: vec![image] };
        let items = history(&[shown]);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(items[0]["output"][0], json!({"type": "input_text", "text": "Picture a.png"}));
        assert_eq!(items[0]["output"][1], json!({"type": "input_image", "image_url": "data:image/png;base64,ZGVtbw=="}));
        assert_eq!(live[1], json!({"type": "inputImage", "imageUrl": "data:image/png;base64,ZGVtbw=="}));
        assert_eq!(history(&[tool("41")])[0]["output"], "41", "a text stays one text");
    }

    #[test]
    fn instructions_stay_apart_and_later_ones_keep_their_place() {
        let system = |text: &str| Message::System { content: text.into() };
        let user = Message::User { content: "Hi".into(), images: Vec::new() };
        let messages = [system("One"), system("Two"), user, system("Three")];
        let (start, rest) = split(&messages);
        assert_eq!(start, "One\n\nTwo");
        let items = history(rest);
        assert_eq!(items[0]["role"], "user");
        assert_eq!(items[1]["role"], "developer");
    }
}
