//! A request to OpenAI's Responses API. Nothing is stored there (`store` is false), so the whole
//! conversation goes along each time, with the encrypted thinking of the earlier steps.

mod answer;

use std::borrow::Cow;

use eva_harness::ImageRef;
use serde::Serialize;
use serde_json::value::RawValue;
use serde_json::{json, Value};

pub(crate) use self::answer::Reader;
use crate::answer::object;
use crate::client::Ask;
use crate::tools::GROUP;
use crate::history::{History, Outcome, Part, Said, Turn};

/// The service refuses a request for a shorter answer than this.
const SHORTEST_ANSWER: u32 = 16;

#[derive(Serialize)]
struct Body<'a> {
    model: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_output_tokens: Option<u32>,
    stream: bool,
    store: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<&'a RawValue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_choice: Option<&'static str>,
    input: Vec<Item<'a>>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Item<'a> {
    Message { role: &'static str, content: Vec<Content<'a>> },
    /// A reply of the model, or a part of one, that came from elsewhere.
    Reply { role: &'static str, content: &'a str },
    Output { r#type: &'static str, call_id: &'a str, output: Told<'a> },
    Whole(Cow<'a, Value>),
}

/// What a tool said, and the pictures that it showed.
#[derive(Serialize)]
#[serde(untagged)]
enum Told<'a> {
    Text(&'a str),
    Parts(Vec<Content<'a>>),
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Content<'a> {
    InputText { text: Cow<'a, str> },
    InputImage { image_url: String, detail: &'static str },
    InputFile { filename: &'a str, file_data: String },
}

pub(crate) fn body(ask: &Ask, history: &History) -> Vec<u8> {
    let mut input = Vec::with_capacity(history.turns.len() + 1);
    if !history.system.is_empty() {
        // At the beginning of the input, where the service can read it from its cache. It puts the
        // field `instructions` behind the conversation for its newer models.
        input.push(Item::Message { role: "developer", content: vec![Content::InputText { text: history.system.as_str().into() }] });
    }
    for turn in &history.turns {
        match turn {
            Turn::Person(parts) => input.push(Item::Message { role: "user", content: parts.iter().map(person).collect() }),
            Turn::Results(results) => input.extend(results.iter().map(|result| Item::Output {
                r#type: "function_call_output", call_id: &result.id, output: told(result),
            })),
            Turn::Model(said) => input.extend(said.iter().map(|said| model(said, ask.plan))),
        }
    }
    let mut reasoning = serde_json::Map::new();
    reasoning.extend(ask.effort.map(|effort| ("effort".into(), json!(effort))));
    reasoning.extend(ask.summary.then(|| ("summary".into(), json!("auto"))));
    let body = Body {
        model: ask.model,
        // A plan refuses a request that says how long the answer may be.
        max_output_tokens: ask.max_tokens.filter(|_| !ask.plan).map(|most| most.max(SHORTEST_ANSWER)),
        stream: true,
        store: false,
        reasoning: (!reasoning.is_empty()).then_some(Value::Object(reasoning)),
        tools: ask.tools,
        tool_choice: (ask.tools.is_some() && ask.only_text).then_some("none"),
        input,
    };
    serde_json::to_vec(&body).unwrap_or_default()
}

fn told<'a>(result: &'a Outcome) -> Told<'a> {
    let text: &str = &result.content;
    if result.images.is_empty() {
        return Told::Text(text);
    }
    let said = (!text.is_empty()).then(|| Content::InputText { text: text.into() });
    Told::Parts(said.into_iter().chain(result.images.iter().map(file)).collect())
}

fn model<'a>(said: &'a Said, plan: bool) -> Item<'a> {
    match said {
        Said::Whole(whole) => Item::Whole(Cow::Borrowed(whole)),
        Said::Text(text, Value::Object(about)) => {
            let mut message = about.clone();
            message.insert("content".into(), json!([{ "type": "output_text", "text": text, "annotations": [] }]));
            Item::Whole(Cow::Owned(Value::Object(message)))
        }
        Said::Text(text, _) => Item::Reply { role: "assistant", content: text },
        Said::Call { id, name, arguments, about } => {
            let mut call = about.as_object().cloned().unwrap_or_default();
            call.insert("type".into(), "function_call".into());
            call.insert("call_id".into(), json!(id));
            call.insert("name".into(), json!(name));
            call.insert("arguments".into(), json!(object(arguments)));
            // Also a call that another model made has to belong to the group that the plan knows.
            if plan {
                call.entry("namespace").or_insert_with(|| json!(GROUP));
            }
            Item::Whole(Cow::Owned(Value::Object(call)))
        }
    }
}

fn person<'a>(part: &'a Part) -> Content<'a> {
    match part {
        Part::Text(text) => Content::InputText { text: text.as_ref().into() },
        Part::File(image) => file(image),
    }
}

fn file(file: &ImageRef) -> Content<'_> {
    let picture = matches!(file.mime.as_str(), "image/jpeg" | "image/png" | "image/gif" | "image/webp");
    if !picture && !file.is_pdf() {
        return Content::InputText { text: file.note("this model takes no files of this kind").into() };
    }
    let Some(data) = file.base64() else { return Content::InputText { text: file.note("no longer saved").into() } };
    let data = format!("data:{};base64,{data}", file.mime);
    if picture {
        Content::InputImage { image_url: data, detail: "auto" }
    } else {
        Content::InputFile { filename: &file.name, file_data: data }
    }
}
