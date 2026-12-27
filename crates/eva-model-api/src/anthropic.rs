//! A request to Anthropic's Messages API.

mod answer;

use std::borrow::Cow;

use eva_harness::ImageRef;
use serde::Serialize;
use serde_json::value::RawValue;
use serde_json::{json, Value};

pub(crate) use self::answer::Reader;
use crate::answer::object;
use crate::client::Ask;
use crate::history::{shown, History, Outcome, Part, Said, Turn};

/// The version of the interface that this file was written for.
pub(crate) const VERSION: &str = "2026-10-21";
/// The header for `block_binding`. Thinking that no longer fits its conversation, because Eva
/// shortened the beginning, is then left out by the service and the request still works.
pub(crate) const BINDING: &str = "thinking-binding-controls-2026-08-01";

/// The longest name of a file that goes along.
const TITLE_CHARS: usize = 200;

#[derive(Serialize)]
struct Body<'a> {
    model: &'a str,
    max_tokens: u32,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_config: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<&'a RawValue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_choice: Option<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    system: Vec<Content<'a>>,
    messages: Vec<Message<'a>>,
}

#[derive(Serialize)]
struct Message<'a> {
    role: &'static str,
    content: Vec<Content<'a>>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Content<'a> {
    Own {
        #[serde(flatten)]
        block: Block<'a>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_control: Option<Mark>,
    },
    Whole(&'a Value),
}

/// Where the service may read on from the next time.
#[derive(Serialize)]
struct Mark {
    r#type: &'static str,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Block<'a> {
    Text { text: Cow<'a, str> },
    ToolUse { id: &'a str, name: &'a str, input: &'a RawValue },
    ToolResult {
        tool_use_id: &'a str,
        content: Told<'a>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        is_error: bool,
    },
    Image { source: Source<'a> },
    Document { source: Source<'a>, title: String },
}

/// What a tool said, and the pictures that it showed.
#[derive(Serialize)]
#[serde(untagged)]
enum Told<'a> {
    Text(&'a str),
    Blocks(Vec<Block<'a>>),
}

#[derive(Serialize)]
struct Source<'a> {
    r#type: &'static str,
    media_type: &'a str,
    data: String,
}

impl<'a> From<Block<'a>> for Content<'a> {
    fn from(block: Block<'a>) -> Self {
        Content::Own { block, cache_control: None }
    }
}

impl Content<'_> {
    fn mark(&mut self) {
        if let Content::Own { cache_control, .. } = self {
            *cache_control = Some(Mark { r#type: "ephemeral" });
        }
    }
}

pub(crate) fn body(ask: &Ask, history: &History) -> Vec<u8> {
    let mut system: Vec<Content> = Vec::new();
    if !history.system.is_empty() {
        system.push(Block::Text { text: history.system.as_str().into() }.into());
    }
    let mut messages = messages(&history.turns);
    mark(&mut system, &mut messages);
    let body = Body {
        model: ask.model,
        max_tokens: ask.max_tokens.unwrap_or(ANSWER),
        stream: true,
        // It thinks as long as it needs. The summary is what a person reads meanwhile.
        thinking: ask.thinks.then(|| json!({
            "type": "adaptive", "display": "summarized", "block_binding": { "prefix_mismatch_behavior": "drop_block" },
        })),
        output_config: ask.effort.map(|effort| json!({ "effort": effort })),
        tools: ask.tools,
        tool_choice: (ask.tools.is_some() && ask.only_text).then(|| json!({ "type": "none" })),
        system,
        messages,
    };
    serde_json::to_vec(&body).unwrap_or_default()
}

/// The answer length when nobody set one. The service wants a number.
const ANSWER: u32 = 32_000;

/// The service reads on behind a mark that an earlier request had in the same place. So the last
/// message has one for the next request, and the last message of the request before keeps its own.
/// The one behind the instructions serves every conversation with the same tools.
fn mark(system: &mut [Content], messages: &mut [Message]) {
    system.last_mut().into_iter().for_each(Content::mark);
    let asked = messages.iter_mut().rev().filter(|message| message.role == "user").take(2);
    asked.filter_map(|message| message.content.last_mut()).for_each(Content::mark);
}

fn messages<'a>(turns: &'a [Turn]) -> Vec<Message<'a>> {
    let mut messages: Vec<Message> = Vec::with_capacity(turns.len());
    for turn in turns {
        let (role, content): (_, Vec<Content>) = match turn {
            Turn::Person(parts) => ("user", parts.iter().map(|part| person(part.borrowed()).into()).collect()),
            Turn::Results(all) => ("user", results(all)),
            Turn::Model(said) => ("assistant", said.iter().map(model).collect()),
        };
        match messages.last_mut() {
            // Results stand first in the message of the person, and what the person says follows.
            Some(before) if before.role == role => before.content.extend(content),
            _ => messages.push(Message { role, content }),
        }
    }
    messages
}

/// A result that reports an error takes only text. Its pictures follow behind all results, which
/// have to stand first.
fn results<'a>(results: &'a [Outcome]) -> Vec<Content<'a>> {
    let own = results.iter().map(|result| {
        let text: &str = &result.content;
        let content = if result.is_error || result.images.is_empty() {
            Told::Text(text)
        } else {
            let said = (!text.is_empty()).then(|| Block::Text { text: text.into() });
            Told::Blocks(said.into_iter().chain(result.images.iter().map(file)).collect())
        };
        Block::ToolResult { tool_use_id: &result.id, content, is_error: result.is_error }.into()
    });
    let behind = results.iter().filter(|result| result.is_error).flat_map(|result| result.images);
    own.chain(behind.flat_map(shown).map(|part| person(part).into())).collect()
}

fn model<'a>(said: &'a Said) -> Content<'a> {
    match said {
        Said::Text(text, _) => Block::Text { text: text.as_ref().into() }.into(),
        Said::Whole(whole) => Content::Whole(whole),
        Said::Call { id, name, arguments, .. } => {
            let input = serde_json::from_str(object(arguments)).unwrap_or(RawValue::NULL);
            Block::ToolUse { id, name, input }.into()
        }
    }
}

fn person(part: Part<'_>) -> Block<'_> {
    match part {
        Part::Text(text) => Block::Text { text },
        Part::File(image) => file(image),
    }
}

fn file(file: &ImageRef) -> Block<'_> {
    let picture = matches!(file.mime.as_str(), "image/jpeg" | "image/png" | "image/gif" | "image/webp");
    if !picture && !file.is_pdf() {
        return Block::Text { text: file.note("this model takes no files of this kind").into() };
    }
    let Some(data) = file.base64() else { return Block::Text { text: file.note("no longer saved").into() } };
    let source = Source { r#type: "base64", media_type: &file.mime, data };
    if picture {
        Block::Image { source }
    } else {
        Block::Document { source, title: file.name.chars().take(TITLE_CHARS).collect() }
    }
}
