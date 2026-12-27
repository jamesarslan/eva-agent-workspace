//! Single requests to both services: what goes out, what comes back, and what a person is told
//! when something is wrong.

mod fake;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use eva_harness::{FinishReason, HarnessError, ImageRef, Message, Model, ModelReply, ToolCall, ToolSpec};
use eva_model_api::{ApiClient, ApiConfig, Memory, Service};
use fake::{call, text, think, Fake, Part, Reply};
use serde_json::{json, Value};

fn config(service: Service, fake: &Fake) -> ApiConfig {
    ApiConfig {
        service,
        base_url: fake.url.clone(),
        relayed: false,
        model: "demo".into(),
        api_key: if service == Service::ChatGptPlan { "demo-token" } else { "demo-key" }.into(),
        tokens: None,
        timeout: Duration::from_secs(5),
        max_tokens: Some(4_000),
        effort: String::new(),
        least_effort: None,
        adaptive: None,
        memory: Memory::default(),
    }
}

fn tools() -> Vec<ToolSpec> {
    vec![ToolSpec { name: "look".into(), description: "Looks.".into(), parameters_schema: json!({ "type": "object", "properties": { "at": { "type": "string" } } }) }]
}

struct Told {
    reply: Result<ModelReply, HarnessError>,
    text: String,
    thinking: String,
}

fn ask(client: &ApiClient, messages: &[Message], tools: &[ToolSpec]) -> Told {
    let (mut text, mut thinking) = (String::new(), String::new());
    let reply = client.complete_stream(messages, tools, &AtomicBool::new(false), &mut |piece| text.push_str(piece), &mut |piece| thinking.push_str(piece));
    Told { reply, text, thinking }
}

fn both() -> [(Service, fn(Vec<Reply>) -> Fake); 2] {
    [(Service::Anthropic, Fake::claude_plays), (Service::OpenAi, Fake::gpt_plays)]
}

/// Both, and OpenAI for a ChatGPT plan.
fn every() -> [(Service, fn(Vec<Reply>) -> Fake); 3] {
    let [claude, gpt] = both();
    [claude, gpt, (Service::ChatGptPlan, Fake::plan_plays)]
}

fn parts() -> Vec<Part> {
    vec![think("First look."), text("I look, então."), think("Both."), call("look", json!({ "at": "a" })), call("look", json!({ "at": "b" }))]
}

#[test]
fn a_step_with_thinking_goes_back_as_it_came() {
    for (service, plays) in every() {
        let fake = plays(vec![Reply::Says(parts()), Reply::Says(vec![think("Done."), text("Found it.")])]);
        let client = ApiClient::new(ApiConfig { effort: "high".into(), ..config(service, &fake) });
        let mut messages = vec![Message::system("Be brief."), Message::user("Look")];
        let first = ask(&client, &messages, &tools());
        let reply = first.reply.unwrap();
        assert_eq!((reply.content.as_str(), first.text.as_str()), ("I look, então.", "I look, então."), "{service:?}");
        assert_eq!((reply.reasoning.as_deref(), first.thinking.as_str()), (Some("First look.\n\nBoth."), "First look.\n\nBoth."));
        assert_eq!((reply.finish_reason.clone(), reply.tool_calls.len()), (FinishReason::ToolCalls, 2));
        assert_eq!(reply.tool_calls[1].arguments, r#"{"at":"b"}"#);
        let results: Vec<Message> = reply.tool_calls.iter().map(|c| Message::tool_result(&c.id, &c.name, "here", false)).collect();
        messages.push(reply.into_message());
        messages.extend(results);
        // A session is saved and read again between two steps.
        let messages: Vec<Message> = serde_json::from_str(&serde_json::to_string(&messages).unwrap()).unwrap();
        let reply = ask(&client, &messages, &tools()).reply.unwrap();
        assert_eq!((reply.content.as_str(), &reply.finish_reason), ("Found it.", &FinishReason::Stop));
        let usage = reply.usage.unwrap();
        assert!(usage.prompt_tokens > 50 && usage.cached_tokens > 0 && usage.completion_tokens > 0, "{usage:?}");
        assert_eq!(usage.total_tokens, usage.prompt_tokens + usage.completion_tokens);
        let seen = fake.seen();
        assert_eq!((seen.read_again, seen.dropped, seen.refused.len()), (2, 0, 0), "{service:?} {:?}", seen.refused);
    }
}

#[test]
fn a_reply_that_ends_in_blank_lines_does_not_go_back_with_a_thought_at_its_end() {
    for (service, plays) in every() {
        let replies = vec![Reply::Says(vec![think("One."), text("Yes."), think("Two."), text("\n\n")]), Reply::Says(vec![text("More.")])];
        let fake = plays(replies);
        let client = ApiClient::new(config(service, &fake));
        let mut messages = vec![Message::user("Look")];
        messages.push(ask(&client, &messages, &tools()).reply.unwrap().into_message());
        messages.push(Message::user("And?"));
        assert_eq!(ask(&client, &messages, &tools()).reply.unwrap().content, "More.", "{service:?}");
        let seen = fake.seen();
        assert_eq!((seen.requests.len(), seen.read_again, seen.dropped), (2, 1, 0), "{service:?} {:?}", seen.refused);
    }
}

/// What both services say to a request for more than the model can write.
#[test]
fn an_answer_length_that_is_too_much_is_asked_for_once_only() {
    let claude = "max_tokens: 200000 > 64000, which is the maximum allowed number of output tokens for length-demo";
    let gpt = "max_output_tokens is too large: 200000. This model supports at most 16384 output tokens, whereas you provided 200000.";
    for ((service, plays), words, field, then) in
        both().into_iter().zip([(claude, "max_tokens", json!(32_000)), (gpt, "max_output_tokens", Value::Null)]).map(|(a, (b, c, d))| (a, b, c, d))
    {
        let refuses = Reply::Refuses(400, "", json!({ "error": { "type": "invalid_request_error", "message": words } }));
        let fake = plays(vec![refuses, Reply::Says(vec![text("Yes.")]), Reply::Says(vec![text("Yes.")])]);
        let client = ApiClient::new(ApiConfig { max_tokens: Some(200_000), model: "length-demo".into(), ..config(service, &fake) });
        for _ in 0..2 {
            assert_eq!(ask(&client, &[Message::user("Write")], &[]).reply.unwrap().content, "Yes.", "{service:?}");
        }
        let asked: Vec<Value> = fake.bodies().iter().map(|body| body[field].clone()).collect();
        assert_eq!(asked, [json!(200_000), then.clone(), then], "{service:?}");
    }
}

#[test]
fn claude_gets_its_own_fields_and_places_for_the_cache() {
    let fake = Fake::claude_plays(vec![Reply::Says(vec![text("Yes.")]), Reply::Says(vec![text("Yes.")])]);
    let client = ApiClient::new(ApiConfig { effort: "max".into(), ..config(Service::Anthropic, &fake) });
    let messages = [Message::system("Be brief."), Message::user("One"), Message::assistant("1", None, vec![]), Message::user("Two")];
    ask(&client, &messages, &tools()).reply.unwrap();
    ask(&client, &messages, &[]).reply.unwrap();
    let bodies = fake.bodies();
    let body = &bodies[0];
    assert_eq!((&body["max_tokens"], &body["output_config"]), (&json!(4_000), &json!({ "effort": "max" })));
    assert_eq!(body["thinking"], json!({ "type": "adaptive", "display": "summarized", "block_binding": { "prefix_mismatch_behavior": "drop_block" } }));
    let mark = json!({ "type": "ephemeral" });
    assert_eq!(body["system"], json!([{ "type": "text", "text": "Be brief.", "cache_control": mark }]));
    assert_eq!(body["messages"][0]["content"][0]["cache_control"], mark);
    assert_eq!(body["messages"][1]["content"][0].get("cache_control"), None);
    assert_eq!(body["messages"][2]["content"][0]["cache_control"], mark);
    assert_eq!(bodies[1].get("tools"), None, "no tools are named in a conversation without calls");
}

#[test]
fn a_request_without_tools_still_names_those_that_were_called() {
    for (service, plays) in every() {
        let fake = plays(vec![Reply::Says(parts()), Reply::Says(vec![text("Enough.")]), Reply::Says(vec![text("Enough.")])]);
        let shared = config(service, &fake);
        let memory = shared.memory.clone();
        let client = ApiClient::new(shared);
        let mut messages = vec![Message::user("Look")];
        messages.push(ask(&client, &messages, &tools()).reply.unwrap().into_message());
        // The harness makes a new client for a request with a shorter answer.
        let client = ApiClient::new(ApiConfig { memory, ..config(service, &fake) });
        assert_eq!(ask(&client, &messages, &[]).reply.unwrap().content, "Enough.");
        // A conversation that began elsewhere: nobody knows the tools.
        assert_eq!(ask(&ApiClient::new(config(service, &fake)), &messages, &[]).reply.unwrap().content, "Enough.");
        let seen = fake.seen();
        assert_eq!((seen.read_again, seen.dropped, &seen.refused), (2, 0, &vec![]), "{service:?}");
        let body = &seen.requests[1].body;
        assert!(body["tools"].is_array() && body["tool_choice"].to_string().contains("none"), "{body}");
        let body = seen.requests[2].body.to_string();
        assert!(!body.contains("tool_use") && !body.contains("function_call") && body.contains("[Called look with"), "{body}");
    }
}

#[test]
fn pictures_and_documents_go_along_as_they_are() {
    let dir = std::env::temp_dir().join(format!("eva-api-files-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = |name: &str, mime: &str| {
        std::fs::write(dir.join(name), b"demo").unwrap();
        ImageRef { path: dir.join(name), mime: mime.into(), name: name.into(), ..Default::default() }
    };
    let mut files = vec![file("a.png", "image/png"), file("b.pdf", "application/pdf"), file("c.mp4", "video/mp4")];
    files.push(ImageRef { path: dir.join("gone.png"), mime: "image/png".into(), name: "gone.png".into(), ..Default::default() });
    let messages = [Message::user_with_images("Read", files)];
    for (service, plays) in every() {
        let fake = plays(vec![Reply::Says(vec![text("Yes.")])]);
        ask(&ApiClient::new(config(service, &fake)), &messages, &[]).reply.unwrap();
        let body = fake.bodies().remove(0);
        let sent = if service == Service::Anthropic { &body["messages"][0]["content"] } else { &body["input"][0]["content"] };
        let expected = match service {
            Service::Anthropic => [
                json!({ "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "ZGVtbw==" } }),
                json!({ "type": "document", "source": { "type": "base64", "media_type": "application/pdf", "data": "ZGVtbw==" }, "title": "b.pdf" }),
            ],
            Service::OpenAi | Service::ChatGptPlan => [
                json!({ "type": "input_image", "image_url": "data:image/png;base64,ZGVtbw==", "detail": "auto" }),
                json!({ "type": "input_file", "filename": "b.pdf", "file_data": "data:application/pdf;base64,ZGVtbw==" }),
            ],
        };
        assert_eq!((&sent[0], &sent[1]), (&expected[0], &expected[1]));
        assert!(sent[2]["text"].as_str().unwrap().contains("c.mp4") && sent[3]["text"].as_str().unwrap().contains("no longer saved"), "{sent}");
        assert_eq!(sent[4]["text"], "Read");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_picture_that_a_tool_showed_stands_in_its_result() {
    let dir = std::env::temp_dir().join(format!("eva-api-shown-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.png"), b"demo").unwrap();
    let picture = |name: &str| ImageRef { path: dir.join(name), mime: "image/png".into(), name: name.into(), ..Default::default() };
    let shows = |id: &str, text: &str, is_error, images| Message::Tool { tool_call_id: id.into(), name: "look".into(), content: text.into(), is_error, images };
    let called = ["one", "two", "three", "four"].map(|id| ToolCall { id: id.into(), name: "look".into(), arguments: "{}".into(), provider_data: None });
    let messages = [
        Message::user("Look"),
        Message::assistant("", None, called.to_vec()),
        shows("one", "The door", false, vec![picture("a.png")]),
        shows("two", "It broke off", true, vec![picture("a.png")]),
        shows("three", " ", false, vec![picture("a.png"), picture("gone.png")]),
        shows("four", " ", false, vec![]),
        // Its call went away when the conversation was shortened.
        shows("lost", "The window", false, vec![picture("a.png")]),
    ];
    for (service, plays) in every() {
        let fake = plays(vec![Reply::Says(vec![text("Blue.")]), Reply::Says(vec![text("Blue.")])]);
        let client = ApiClient::new(config(service, &fake));
        assert_eq!(ask(&client, &messages, &tools()).reply.unwrap().content, "Blue.", "{service:?}");
        // A summary is asked for without tools. The pictures stay.
        ask(&ApiClient::new(config(service, &fake)), &messages, &[]).reply.unwrap();
        let bodies = fake.bodies();
        assert_eq!(bodies[1].to_string().matches("ZGVtbw==").count(), 4, "{service:?}");
        let body = &bodies[0];
        let words = |part: &Value| part["text"].as_str().unwrap_or_default().to_string();
        let (results, after) = match service {
            Service::Anthropic => {
                let all = body["messages"][2]["content"].as_array().unwrap();
                (all[..4].iter().map(|b| b["content"].clone()).collect::<Vec<_>>(), all[4..].to_vec())
            }
            Service::OpenAi | Service::ChatGptPlan => {
                let all = body["input"].as_array().unwrap();
                (all[5..9].iter().map(|i| i["output"].clone()).collect(), all[9]["content"].as_array().unwrap().clone())
            }
        };
        let shown = match service {
            Service::Anthropic => json!({ "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "ZGVtbw==" } }),
            Service::OpenAi | Service::ChatGptPlan => json!({ "type": "input_image", "image_url": "data:image/png;base64,ZGVtbw==", "detail": "auto" }),
        };
        assert_eq!((words(&results[0][0]).as_str(), &results[0][1]), ("The door", &shown), "{service:?}");
        assert_eq!(&results[2][0], &shown, "a text of blanks does not go along");
        assert!(words(&results[2][1]).contains("gone.png: no longer saved"), "{results:?}");
        assert_eq!(results[3], "(no output)");
        // Claude takes no picture in a result that reports an error, so it follows behind them all.
        let from = if service == Service::Anthropic {
            assert_eq!(results[1], "It broke off");
            assert!(words(&after[0]).contains("not from the user: a.png"), "{after:?}");
            assert_eq!(after[1]["type"], shown["type"]);
            2
        } else {
            assert_eq!((words(&results[1][0]).as_str(), &results[1][1]), ("It broke off", &shown));
            0
        };
        assert_eq!(words(&after[from]), "[The result of look]\nThe window");
        assert!(words(&after[from + 1]).contains("not from the user: a.png"), "{after:?}");
        assert_eq!((after.len(), &after[from + 2]["type"]), (from + 3, &shown["type"]));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The message of a reply that this service wrote, with thinking in it.
fn earlier(service: Service, plays: fn(Vec<Reply>) -> Fake) -> Vec<Message> {
    let fake = plays(vec![Reply::Says(vec![think("Hm."), text("One.")])]);
    let mut messages = vec![Message::user("Count")];
    messages.push(ask(&ApiClient::new(config(service, &fake)), &messages, &tools()).reply.unwrap().into_message());
    messages.push(Message::user("Go on"));
    messages
}

#[test]
fn a_changed_beginning_costs_the_thinking_and_not_the_turn() {
    for (service, plays) in every() {
        let mut messages = earlier(service, plays);
        messages[0] = Message::user("Count, but in another way");
        let fake = plays(vec![Reply::Says(vec![text("Two.")])]);
        assert_eq!(ask(&ApiClient::new(config(service, &fake)), &messages, &tools()).reply.unwrap().content, "Two.");
        let seen = fake.seen();
        assert_eq!((seen.dropped, seen.requests.len()), (1, 1), "{service:?} {:?}", seen.refused);
    }
}

#[test]
fn thinking_that_is_refused_is_left_out_for_the_rest_of_the_turn() {
    let claude = json!({ "type": "error", "error": { "type": "invalid_request_error",
        "message": "messages.1.content.0: Invalid `signature` in `thinking` block." } });
    let gpt = json!({ "error": { "code": "invalid_encrypted_content", "param": "input[1]", "message": "private" } });
    for ((service, plays), refusal) in both().into_iter().zip([claude, gpt]) {
        let messages = earlier(service, plays);
        let fake = plays(vec![Reply::Refuses(400, "", refusal), Reply::Says(vec![text("Two.")]), Reply::Says(vec![text("Two.")])]);
        let first = config(service, &fake);
        let memory = first.memory.clone();
        assert_eq!(ask(&ApiClient::new(first), &messages, &tools()).reply.unwrap().content, "Two.");
        ask(&ApiClient::new(ApiConfig { memory, ..config(service, &fake) }), &messages, &tools()).reply.unwrap();
        let holds: Vec<bool> = fake.bodies().iter().map(|body| body.to_string().contains("\"Hm.\"")).collect();
        assert_eq!(holds, [true, false, false], "{service:?}");
    }
}

#[test]
fn a_field_that_a_model_does_not_take_is_sent_once_only() {
    let refusal = |message: &str, param: &str| json!({ "error": { "type": "invalid_request_error", "param": param, "message": message } });
    let ok = || Reply::Says(vec![text("Yes.")]);
    let cases: [(Service, Vec<Value>, &[&str]); 3] = [
        (Service::Anthropic, vec![refusal("\"thinking.type.adaptive\" is not supported for this model.", ""), refusal("This model does not support the effort parameter.", "")], &["thinking", "output_config"]),
        (Service::OpenAi, vec![refusal("Unsupported parameter", "reasoning.summary")], &["summary"]),
        (Service::OpenAi, vec![refusal("Unsupported parameter: 'reasoning'", "reasoning")], &["reasoning"]),
    ];
    for (service, refusals, gone) in cases {
        let mut replies: Vec<Reply> = refusals.iter().map(|body| Reply::Refuses(400, "", body.clone())).collect();
        replies.extend([ok(), ok()]);
        let fake = if service == Service::Anthropic { Fake::claude_plays(replies) } else { Fake::gpt_plays(replies) };
        for _ in 0..2 {
            // Two turns: what a model does not take stays known.
            let client = ApiClient::new(ApiConfig { effort: "high".into(), ..config(service, &fake) });
            assert_eq!(ask(&client, &[Message::user("Hi")], &[]).reply.unwrap().content, "Yes.");
        }
        let bodies = fake.bodies();
        assert_eq!(bodies.len(), refusals.len() + 2, "{service:?}");
        for name in gone {
            assert!(bodies[0].to_string().contains(name) && !bodies.last().unwrap().to_string().contains(name), "{name}");
        }
    }
}

#[test]
fn a_model_that_cannot_think_by_itself_is_not_asked_to() {
    let fake = Fake::claude_plays(vec![Reply::Says(vec![text("Yes.")])]);
    let client = ApiClient::new(ApiConfig { adaptive: Some(false), ..config(Service::Anthropic, &fake) });
    ask(&client, &[Message::user("Hi")], &[]).reply.unwrap();
    assert_eq!(fake.bodies()[0].get("thinking"), None);
    assert!(!fake.seen().requests[0].headers.contains_key("anthropic-beta"));
}

fn fails(service: Service, plays: fn(Vec<Reply>) -> Fake, reply: Reply) -> HarnessError {
    let fake = plays(vec![reply]);
    let error = ask(&ApiClient::new(config(service, &fake)), &[Message::user("Hi")], &[]).reply.unwrap_err();
    assert_eq!(fake.seen().requests.len(), 1, "a client never asks again by itself");
    error
}

#[test]
fn errors_of_the_services_keep_their_meaning() {
    let claude = |kind: &str, more: Value| json!({ "type": "error", "error": { "type": kind, "message": "private", "details": more } });
    let gpt = |code: &str| json!({ "error": { "code": code, "type": code, "message": "private" } });
    let [(a, plays_a), (o, plays_o)] = both();
    // The key is wrong, the service is busy, or it asks to wait.
    for (service, plays, status, body) in [
        (a, plays_a, 401, claude("authentication_error", json!({}))), (a, plays_a, 529, claude("overloaded_error", json!({}))),
        (a, plays_a, 429, claude("rate_limit_error", json!({}))), (o, plays_o, 401, gpt("invalid_api_key")),
        (o, plays_o, 429, gpt("rate_limit_exceeded")), (o, plays_o, 503, gpt("server_is_overloaded")),
    ] {
        let error = fails(service, plays, Reply::Refuses(status, "Retry-After: 3\r\n", body));
        assert!(matches!(&error, HarnessError::ModelHttp { status: got, .. } if *got == status), "{error}");
        assert_eq!(error.is_retryable(), status != 401, "{error}");
    }
    // The account cannot pay: a sentence for the person, and nobody asks again.
    for (service, plays, status, body, words) in [
        (a, plays_a, 402, claude("billing_error", json!({})), "no credit left"),
        (a, plays_a, 429, claude("rate_limit_error", json!({ "error_code": "enforced_spend_limit_reached" })), "spend limit for this month"),
        (o, plays_o, 429, gpt("credit_balance_exhausted"), "A ChatGPT plan does not pay"),
        (o, plays_o, 429, gpt("project_spend_limit_exceeded"), "spend limit"),
    ] {
        let error = fails(service, plays, Reply::Refuses(status, "", body));
        assert!(matches!(&error, HarnessError::ModelAccount(text) if text.contains(words)), "{error}");
        assert!(!error.is_retryable() && !error.to_string().contains("private"));
    }
}

#[test]
fn an_error_inside_an_answer_depends_on_what_was_shown() {
    let claude = |kind: &str| json!({ "type": "error", "error": { "type": kind, "message": "private" } });
    let gpt = |code: &str| json!({ "type": "response.failed", "response": { "status": "failed", "error": { "code": code, "message": "private" } } });
    let [(a, plays_a), (o, plays_o)] = both();
    for (service, plays, event, status) in [
        (a, plays_a, claude("overloaded_error"), 529), (a, plays_a, claude("api_error"), 500),
        (o, plays_o, gpt("server_error"), 500), (o, plays_o, gpt("rate_limit_exceeded"), 429),
        (o, plays_o, json!({ "type": "error", "code": "server_is_overloaded", "message": "private" }), 529),
    ] {
        let before = fails(service, plays, Reply::Then(vec![], vec![event.clone()]));
        assert!(matches!(&before, HarnessError::ModelHttp { status: got, body } if *got == status && !body.contains("private")), "{before}");
        assert!(before.is_retryable());
        let after = fails(service, plays, Reply::Then(vec![text("So")], vec![event]));
        assert!(matches!(after, HarnessError::ModelCut(_)), "{after}");
    }
    let empty = fails(o, plays_o, Reply::Then(vec![], vec![gpt("insufficient_quota")]));
    assert!(matches!(empty, HarnessError::ModelAccount(_)), "{empty}");
    for (service, plays) in every() {
        for ends in [Reply::Breaks, Reply::Tears] {
            let early = fails(service, plays, ends(vec![]));
            assert!(matches!(early, HarnessError::ModelTransient { .. }), "{early}");
            let late = fails(service, plays, ends(vec![text("So far")]));
            assert!(matches!(late, HarnessError::ModelCut(_)), "{late}");
        }
        let odd = fails(service, plays, Reply::Then(vec![], vec![json!("not an event"), json!({ "type": "new.event", "x": 1 })]));
        assert!(matches!(odd, HarnessError::ModelTransient { .. }), "{odd}");
    }
}

#[test]
fn an_answer_that_is_cut_off_says_so_and_goes_back_whole() {
    for ((service, plays), reason) in both().into_iter().zip(["max_tokens", "max_output_tokens"]) {
        let cut = vec![think("Long."), text("I write."), Part::Call("look".into(), "{\"at\":\"a".into())];
        let fake = plays(vec![Reply::Stops(reason, cut), Reply::Says(vec![text("Again.")])]);
        let client = ApiClient::new(config(service, &fake));
        let mut messages = vec![Message::user("Write")];
        let reply = ask(&client, &messages, &tools()).reply.unwrap();
        assert_eq!((&reply.finish_reason, reply.tool_calls[0].arguments.as_str()), (&FinishReason::Length, "{\"at\":\"a"));
        let id = reply.tool_calls[0].id.clone();
        messages.push(reply.into_message());
        messages.push(Message::tool_result(id, "look", "The call was cut off.", true));
        assert_eq!(ask(&client, &messages, &tools()).reply.unwrap().content, "Again.");
        let seen = fake.seen();
        assert_eq!((seen.read_again, seen.dropped, &seen.refused), (1, 0, &vec![]), "{service:?}");
    }
}

#[test]
fn a_declined_answer_is_explained_and_runs_nothing() {
    let [(a, plays_a), (o, plays_o)] = both();
    for (service, plays, reason) in [(a, plays_a, "refusal"), (o, plays_o, "content_filter")] {
        let fake = plays(vec![Reply::Stops(reason, vec![text("Well"), call("look", json!({}))])]);
        let told = ask(&ApiClient::new(config(service, &fake)), &[Message::user("Hi")], &tools());
        let reply = told.reply.unwrap();
        assert_eq!((&reply.finish_reason, reply.tool_calls.len()), (&FinishReason::ContentFilter, 0));
        assert!(reply.content.contains("safety check stopped") && reply.content == told.text, "{}", reply.content);
    }
}

#[test]
fn a_person_can_stop_at_any_moment() {
    for (service, plays) in every() {
        let fake = plays(vec![Reply::Waits(vec![think("Hm."), text("So far")])]);
        let client = ApiClient::new(config(service, &fake));
        let cancel = AtomicBool::new(false);
        let begun = Instant::now();
        let reply = client.complete_stream(&[Message::user("Hi")], &[], &cancel, &mut |piece| {
            if piece.contains("ar") || piece == "So far" {
                cancel.store(true, Ordering::Relaxed);
            }
        }, &mut |_| {}).unwrap();
        assert_eq!((reply.finish_reason, reply.content.as_str(), reply.provider_data), (FinishReason::Cancelled, "So far", None));
        assert!(begun.elapsed() < Duration::from_secs(3), "{service:?}");
    }
}

#[test]
fn a_turn_hears_that_a_silent_model_is_waited_for() {
    for (service, plays) in every() {
        let fake = plays(vec![Reply::Waits(vec![think("Hm.")])]);
        let cancel = AtomicBool::new(false);
        let mut thoughts = String::new();
        let reply = ApiClient::new(config(service, &fake)).complete_stream(&[Message::user("Hi")], &[], &cancel, &mut |_| {}, &mut |piece| {
            thoughts.push_str(piece);
            // The sign of life is an empty thought, and it comes about once a second.
            cancel.fetch_or(piece.is_empty() && !thoughts.is_empty(), Ordering::Relaxed);
        }).unwrap();
        assert_eq!((reply.finish_reason, thoughts.as_str(), reply.reasoning.as_deref()), (FinishReason::Cancelled, "Hm.", Some("Hm.")), "{service:?}");
    }
}

/// The service would write on, and count it, for as long as the connection is open.
#[test]
fn a_stop_ends_the_connection_at_once() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut config = config(Service::Anthropic, &Fake::claude_plays(Vec::new()));
    config.base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    config.timeout = Duration::from_secs(60);
    let cancel = std::sync::Arc::new(AtomicBool::new(false));
    let stop = std::sync::Arc::clone(&cancel);
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
        while stream.read(&mut [0; 4096]).is_ok_and(|read| read > 0) {}
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\nevent: ping\n").unwrap();
        stop.store(true, Ordering::Relaxed);
        let stopped = Instant::now();
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let _ = stream.read(&mut [0; 1]);
        stopped.elapsed()
    });
    let reply = ApiClient::new(config).complete_stream(&[Message::user("Hi")], &[], &cancel, &mut |_| {}, &mut |_| {}).unwrap();
    assert_eq!(reply.finish_reason, FinishReason::Cancelled);
    let open = server.join().unwrap();
    assert!(open < Duration::from_secs(2), "open for {open:?}");
}

#[test]
fn a_conversation_that_began_with_another_model_is_taken_over() {
    let call = |id: &str, data: Option<&str>| ToolCall { id: id.into(), name: "look".into(), arguments: "[1".into(), provider_data: data.map(String::from) };
    let messages = [
        Message::user("Look"),
        Message::assistant_with_provider_data("I look.", Some("Hm.".into()), vec![call("call 0", Some("c2lnbmVk"))], Some("c2lnbmVk".into())),
        Message::tool_result("call 0", "look", "", true),
        Message::assistant_with_provider_data("", None, vec![call("call 0", None)], Some(eva_harness::kept_for("elsewhere", "[]"))),
        Message::tool_result("call 0", "look", "here", false),
    ];
    for (service, plays) in every() {
        let fake = plays(vec![Reply::Says(vec![text("Yes.")])]);
        assert_eq!(ask(&ApiClient::new(config(service, &fake)), &messages, &tools()).reply.unwrap().content, "Yes.", "{service:?}");
        assert!(fake.seen().refused.is_empty());
        assert!(!fake.bodies()[0].to_string().contains("c2lnbmVk"), "what another service signed stays here");
    }
}
