//! Vertex AI merges consecutive user messages (such as a stopped mark before the next message)
//! in order while keeping functionResponse turns separate.

use eva_harness::{Message, ToolCall, TURN_STOPPED_BY_PERSON};
use eva_model_vertex::protocol::build_request_body;
use eva_model_vertex::VertexConfig;

fn config() -> VertexConfig {
    VertexConfig::new("demo-project", "gemini-4-neon")
}

#[test]
fn vertex_merges_stopped_mark_and_next_message_in_order() {
    // Stopped before any text: old request + stopped mark + new request merge into one user turn.
    let body = build_request_body(
        &config(),
        &[
            Message::user("Write 1,500 words about pears"),
            Message::user(TURN_STOPPED_BY_PERSON),
            Message::user("Make a small file"),
        ],
        &[],
        false,
    );
    let contents = body["contents"].as_array().unwrap();
    assert_eq!(contents.len(), 1, "{contents:?}");
    assert_eq!(contents[0]["role"], "user");
    let texts: Vec<&str> = contents[0]["parts"].as_array().unwrap().iter().map(|p| p["text"].as_str().unwrap()).collect();
    assert_eq!(texts, ["Write 1,500 words about pears", TURN_STOPPED_BY_PERSON, "Make a small file"]);

    // Stopped mid-answer: old request -> model -> merged (stopped mark + new request).
    let body = build_request_body(
        &config(),
        &[
            Message::user("Write 1,500 words about pears"),
            Message::assistant("Pears are a fruit.", None, Vec::new()),
            Message::user(TURN_STOPPED_BY_PERSON),
            Message::user("Make a small file"),
        ],
        &[],
        false,
    );
    let contents = body["contents"].as_array().unwrap();
    assert_eq!(contents.len(), 3, "{contents:?}");
    assert_eq!(contents[0]["role"], "user");
    assert_eq!(contents[1]["role"], "model");
    assert_eq!(contents[2]["role"], "user");
    let texts: Vec<&str> = contents[2]["parts"].as_array().unwrap().iter().map(|p| p["text"].as_str().unwrap()).collect();
    assert_eq!(texts, [TURN_STOPPED_BY_PERSON, "Make a small file"]);

    // Stopped mid-tool-calls: functionResponse turn stays pure, stopped mark + new request merge behind it.
    let call = ToolCall {
        id: "c1".into(),
        name: "read_file".into(),
        arguments: r#"{"path":"a.txt"}"#.into(),
        provider_data: Some("sig".into()),
    };
    let body = build_request_body(
        &config(),
        &[
            Message::user("Read files"),
            Message::assistant("", None, vec![call]),
            Message::tool_result("c1", "read_file", "Not run: the turn was stopped.", true),
            Message::user(TURN_STOPPED_BY_PERSON),
            Message::user("Make a small file"),
        ],
        &[],
        false,
    );
    let contents = body["contents"].as_array().unwrap();
    assert_eq!(contents.len(), 4, "{contents:?}");
    assert!(contents[2]["parts"][0].get("functionResponse").is_some());
    assert_eq!(contents[2]["parts"].as_array().unwrap().len(), 1);
    let texts: Vec<&str> = contents[3]["parts"].as_array().unwrap().iter().map(|p| p["text"].as_str().unwrap()).collect();
    assert_eq!(texts, [TURN_STOPPED_BY_PERSON, "Make a small file"]);
}
