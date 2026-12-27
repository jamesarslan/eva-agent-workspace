//! Anthropic Messages and OpenAI Responses keep the stopped mark between the old and new request
//! in order without emitting consecutive user messages.

mod fake;

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use eva_harness::{Message, Model, ToolCall, ToolSpec, TURN_STOPPED_BY_PERSON};
use eva_model_api::{ApiClient, ApiConfig, Memory, Service};
use fake::{text, Fake, Reply};
use serde_json::{json, Value};

fn config(service: Service, fake: &Fake) -> ApiConfig {
    ApiConfig {
        service,
        base_url: fake.url.clone(),
        relayed: false,
        model: "demo".into(),
        api_key: "demo-key".into(),
        tokens: None,
        timeout: Duration::from_secs(5),
        max_tokens: Some(4_000),
        effort: String::new(),
        least_effort: None,
        adaptive: None,
        memory: Memory::default(),
    }
}

fn wire_body(service: Service, start: fn(Vec<Reply>) -> Fake, messages: &[Message], tools: &[ToolSpec]) -> Value {
    let fake = start(vec![Reply::Says(vec![text("Done.")])]);
    let client = ApiClient::new(config(service, &fake));
    client
        .complete_stream(messages, tools, &AtomicBool::new(false), &mut |_| {}, &mut |_| {})
        .unwrap();
    fake.bodies()[0].clone()
}

#[test]
fn anthropic_and_openai_responses_merge_stopped_mark_in_order() {
    let before_text = [
        Message::user("Write 1,500 words about pears"),
        Message::user(TURN_STOPPED_BY_PERSON),
        Message::user("Make a small file"),
    ];
    let mid_answer = [
        Message::user("Write 1,500 words about pears"),
        Message::assistant("Pears are a fruit.", None, Vec::new()),
        Message::user(TURN_STOPPED_BY_PERSON),
        Message::user("Make a small file"),
    ];
    let mid_tools = [
        Message::user("Read files"),
        Message::assistant(
            "",
            None,
            vec![ToolCall { id: "c1".into(), name: "read_file".into(), arguments: r#"{"path":"a.txt"}"#.into(), provider_data: None }],
        ),
        Message::tool_result("c1", "read_file", "Not run: the turn was stopped.", true),
        Message::user(TURN_STOPPED_BY_PERSON),
        Message::user("Make a small file"),
    ];

    let read_tool = vec![ToolSpec {
        name: "read_file".into(),
        description: "Reads a file.".into(),
        parameters_schema: json!({ "type": "object", "properties": { "path": { "type": "string" } } }),
    }];

    // Anthropic: no consecutive user messages; all text blocks stay in order.
    let body = wire_body(Service::Anthropic, Fake::claude_plays, &before_text, &[]);
    let msgs = body["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 1, "{msgs:?}");
    let texts: Vec<&str> = msgs[0]["content"].as_array().unwrap().iter().map(|b| b["text"].as_str().unwrap()).collect();
    assert_eq!(texts, ["Write 1,500 words about pears", TURN_STOPPED_BY_PERSON, "Make a small file"]);

    let body = wire_body(Service::Anthropic, Fake::claude_plays, &mid_answer, &[]);
    let msgs = body["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 3, "{msgs:?}");
    let texts: Vec<&str> = msgs[2]["content"].as_array().unwrap().iter().map(|b| b["text"].as_str().unwrap()).collect();
    assert_eq!(texts, [TURN_STOPPED_BY_PERSON, "Make a small file"]);

    let body = wire_body(Service::Anthropic, Fake::claude_plays, &mid_tools, &read_tool);
    let msgs = body["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 3, "{msgs:?}");
    let blocks = msgs[2]["content"].as_array().unwrap();
    assert_eq!(blocks[0]["type"], "tool_result");
    assert_eq!(blocks[1]["text"], TURN_STOPPED_BY_PERSON);
    assert_eq!(blocks[2]["text"], "Make a small file");

    // OpenAI Responses: consecutive user messages merged into one input item with parts in order.
    let body = wire_body(Service::OpenAi, Fake::gpt_plays, &before_text, &[]);
    let input = body["input"].as_array().unwrap();
    assert_eq!(input.len(), 1, "{input:?}");
    let texts: Vec<&str> = input[0]["content"].as_array().unwrap().iter().map(|p| p["text"].as_str().unwrap()).collect();
    assert_eq!(texts, ["Write 1,500 words about pears", TURN_STOPPED_BY_PERSON, "Make a small file"]);

    let body = wire_body(Service::OpenAi, Fake::gpt_plays, &mid_answer, &[]);
    let input = body["input"].as_array().unwrap();
    assert_eq!(input.len(), 3, "{input:?}");
    let texts: Vec<&str> = input[2]["content"].as_array().unwrap().iter().map(|p| p["text"].as_str().unwrap()).collect();
    assert_eq!(texts, [TURN_STOPPED_BY_PERSON, "Make a small file"]);

    let body = wire_body(Service::OpenAi, Fake::gpt_plays, &mid_tools, &read_tool);
    let input = body["input"].as_array().unwrap();
    let last = input.last().unwrap();
    assert_eq!(last["role"], "user");
    let texts: Vec<&str> = last["content"].as_array().unwrap().iter().map(|p| p["text"].as_str().unwrap()).collect();
    assert_eq!(texts, [TURN_STOPPED_BY_PERSON, "Make a small file"]);
}
