//! The model's thinking in a tool loop: what goes back to which server, with the switch
//! `reasoning_back` on and off.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eva_harness::{
    ApprovalGate, ContextBudget, Harness, HarnessConfig, HarnessError, HarnessTuning, OpenAiClient, OpenAiConfig, Session,
    TurnResult, Workspace,
};
use serde_json::{json, Value};

/// A model server of the test's own. `refuses` gives the text of an HTTP 400.
struct Server {
    url: String,
    taken: Arc<Mutex<Vec<Value>>>,
    refused: Arc<AtomicUsize>,
}

impl Server {
    /// Answers with one message of `replies` after the other.
    fn new(replies: Vec<Value>, refuses: impl Fn(&Value) -> Option<&'static str> + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let (taken, refused) = (Arc::new(Mutex::new(Vec::new())), Arc::new(AtomicUsize::new(0)));
        let (log, count) = (Arc::clone(&taken), Arc::clone(&refused));
        std::thread::spawn(move || {
            let mut replies = replies.into_iter();
            while let Ok((mut sock, _)) = listener.accept() {
                let Some(body) = read_body(&mut sock) else { continue };
                let (status, reply) = match refuses(&body) {
                    Some(why) => {
                        count.fetch_add(1, Ordering::Relaxed);
                        (400, json!({ "error": { "message": why } }))
                    }
                    None => {
                        log.lock().unwrap().push(body);
                        let Some(message) = replies.next() else { return };
                        (200, json!({ "choices": [{ "message": message, "finish_reason": "stop" }] }))
                    }
                };
                let reply = reply.to_string();
                let _ = write!(
                    sock,
                    "HTTP/1.1 {status} Demo\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
            }
        });
        Self { url, taken, refused }
    }

    fn requests(&self) -> Vec<Value> {
        self.taken.lock().unwrap().clone()
    }

    fn refusals(&self) -> usize {
        self.refused.load(Ordering::Relaxed)
    }
}

fn read_body(sock: &mut impl Read) -> Option<Value> {
    let (mut raw, mut chunk) = (Vec::new(), [0u8; 8192]);
    loop {
        let n = sock.read(&mut chunk).ok().filter(|n| *n > 0)?;
        raw.extend_from_slice(&chunk[..n]);
        let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
        let head = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
        let length: usize = head.lines().find_map(|l| l.strip_prefix("content-length:"))?.trim().parse().ok()?;
        if raw.len() >= end + 4 + length {
            return serde_json::from_slice(&raw[end + 4..end + 4 + length]).ok();
        }
    }
}

/// A folder with a file, and one conversation in it.
struct Chat {
    folder: PathBuf,
    session: Session,
    window: usize,
    tuning: HarnessTuning,
}

impl Chat {
    fn new(switches: &[&str]) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let folder = std::env::temp_dir().join(format!("eva-reasoning-back-{}-{n}", std::process::id()));
        std::fs::create_dir_all(folder.join("work")).unwrap();
        std::fs::write(folder.join("work/a.txt"), "the first file\n").unwrap();
        let session = Session::create(folder.join("sessions"), "s1").unwrap();
        let tuning = HarnessTuning::named(switches.iter().copied()).unwrap();
        Self { folder, session, window: 32_768, tuning }
    }

    /// One turn with a client of its own, as in Chat and Work.
    fn turn(&mut self, config: OpenAiConfig, question: &str) -> Result<TurnResult, HarnessError> {
        let harness = Harness::new(
            Workspace::new(self.folder.join("work")).unwrap(),
            HarnessConfig {
                retry_base_delay: Duration::from_millis(1),
                context_budget: ContextBudget::default().with_window(self.window),
                tuning: self.tuning.clone(),
                ..Default::default()
            },
        );
        harness.run_turn(
            &OpenAiClient::new(config),
            &mut self.session,
            question,
            &mut ApprovalGate::allow_all(),
            &AtomicBool::new(false),
            &mut |_| {},
        )
    }
}

impl Drop for Chat {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// `message` with a call that reads some lines of the file, each time others.
fn with_call(mut message: Value, line: usize) -> Value {
    let arguments = json!({ "path": "a.txt", "start_line": line }).to_string();
    message["tool_calls"] =
        json!([{ "id": format!("call_{line}"), "type": "function", "function": { "name": "read_file", "arguments": arguments } }]);
    message
}

fn assistants(request: &Value) -> Vec<Value> {
    request["messages"].as_array().unwrap().iter().filter(|m| m["role"] == "assistant").cloned().collect()
}

/// Two calls and an answer, then one call and an answer, all with thinking in `field`.
fn two_turns(field: &str) -> Vec<Value> {
    let thinks = |text: &str, content: &str| json!({ "content": content, field: text });
    vec![
        with_call(thinks("first thought", ""), 1),
        with_call(thinks("second thought", ""), 2),
        thinks("third thought", "One."),
        with_call(thinks("fourth thought", ""), 3),
        thinks("fifth thought", "Two."),
    ]
}

/// The thinking of every reply in each request, in order. `-` stands for none.
fn thoughts(requests: &[Value], field: &str) -> Vec<Vec<String>> {
    let thought = |m: &Value| m.get(field).map_or("-".to_string(), |t| t.as_str().unwrap().to_string());
    requests.iter().map(|request| assistants(request).iter().map(thought).collect()).collect()
}

const FIELDS: [&str; 3] = ["reasoning_content", "reasoning", "reasoning_text"];

#[test]
fn thinking_goes_back_under_the_name_it_came_with_and_only_while_the_turn_runs() {
    for field in FIELDS {
        let server = Server::new(two_turns(field), |_| None);
        let mut chat = Chat::new(&["reasoning_back"]);
        for (question, answer) in [("Read it.", "One."), ("Again.", "Two.")] {
            assert_eq!(chat.turn(OpenAiConfig::new(&server.url, "names"), question).unwrap().answer, answer);
        }
        let expected: [&[&str]; 5] = [
            &[],
            &["first thought"],
            &["first thought", "second thought"],
            &["-", "-", "-"],
            &["-", "-", "-", "fourth thought"],
        ];
        assert_eq!(thoughts(&server.requests(), field), expected, "{field}");
        for other in FIELDS.into_iter().filter(|other| *other != field) {
            assert!(thoughts(&server.requests(), other).concat().iter().all(|t| t == "-"), "{field}: {other}");
        }
    }
}

#[test]
fn without_the_switch_a_request_does_not_show_that_the_model_thought() {
    let requests = |field: &str, switches: &[&str]| {
        let server = Server::new(two_turns(field), |_| None);
        let mut chat = Chat::new(switches);
        for question in ["Read it.", "Again."] {
            chat.turn(OpenAiConfig::new(&server.url, "off"), question).unwrap();
        }
        server.requests().iter().map(Value::to_string).collect::<Vec<_>>()
    };
    // Under a name nobody uses the thinking is not read at all.
    let without = requests("unknown_name", &[]);
    for field in FIELDS {
        assert_eq!(requests(field, &[]), without, "{field}");
    }
    assert_eq!(requests("unknown_name", &["reasoning_back"]), without, "the switch alone changes nothing");
}

#[test]
fn a_note_in_the_request_does_not_end_the_turn() {
    // The blank reply is answered with a note from Eva, which looks like a message of the person.
    let mut replies = two_turns("reasoning");
    replies.insert(2, json!({ "content": "", "reasoning": "blank thought" }));
    let server = Server::new(replies, |_| None);
    let mut chat = Chat::new(&["reasoning_back", "keep_going"]);
    assert_eq!(chat.turn(OpenAiConfig::new(&server.url, "note"), "Read it.").unwrap().answer, "One.");
    let last = server.requests().pop().unwrap();
    assert_eq!(last["messages"].as_array().unwrap().last().unwrap()["role"], "user");
    assert_eq!(thoughts(&[last], "reasoning"), [["first thought", "second thought", "blank thought"]]);
}

#[test]
fn a_server_that_refuses_the_field_is_asked_once_more_without_it_and_never_gets_it_again() {
    // The second server does not say what it refuses.
    for (model, why) in [
        ("named", "messages.1.assistant.reasoning: Extra inputs are not permitted"),
        ("unnamed", "Bad request"),
    ] {
        let has_it = |body: &Value| assistants(body).iter().any(|m| m.get("reasoning").is_some());
        let server = Server::new(two_turns("reasoning"), move |body| has_it(body).then_some(why));
        let mut chat = Chat::new(&["reasoning_back"]);
        for (question, answer) in [("Read it.", "One."), ("Again.", "Two.")] {
            assert_eq!(chat.turn(OpenAiConfig::new(&server.url, model), question).unwrap().answer, answer, "{model}");
        }
        assert_eq!(server.refusals(), 1, "{model}");
        assert_eq!(server.requests().len(), 5, "{model}");
    }
}

#[test]
fn a_refusal_for_another_reason_stays_an_error_and_teaches_nothing() {
    let server = Server::new(two_turns("reasoning"), |body| {
        let bad = body["messages"].to_string().contains("Bad question") && assistants(body).len() == 1;
        bad.then_some("tools.0.parameters: invalid schema")
    });
    let err = Chat::new(&["reasoning_back"]).turn(OpenAiConfig::new(&server.url, "other"), "Bad question.").unwrap_err();
    assert!(err.to_string().contains("400"), "{err}");
    assert_eq!(server.refusals(), 2, "once with the thinking and once without");
    Chat::new(&["reasoning_back"]).turn(OpenAiConfig::new(&server.url, "other"), "Read it.").unwrap();
    assert_eq!(thoughts(&server.requests(), "reasoning").pop().unwrap(), ["second thought"]);
}

#[test]
fn a_server_that_needs_the_thinking_gets_it_without_the_switch_too() {
    let missing = |body: &Value| {
        let missing = assistants(body).iter().any(|m| m.get("reasoning_content").is_none());
        missing.then_some("The `reasoning_content` in the thinking mode must be passed back to the API.")
    };
    for switches in [&[][..], &["reasoning_back"]] {
        let server = Server::new(two_turns("reasoning_content"), missing);
        let mut chat = Chat::new(switches);
        for (question, answer) in [("Read it.", "One."), ("Again.", "Two.")] {
            assert_eq!(chat.turn(OpenAiConfig::new(&server.url, "needs"), question).unwrap().answer, answer);
        }
        assert_eq!(server.refusals(), 1, "{switches:?}");
        let sent = thoughts(&server.requests(), "reasoning_content");
        assert_eq!(sent[4], ["first thought", "second thought", "third thought", "fourth thought"], "{switches:?}");
    }
}

#[test]
fn services_that_document_it_always_get_the_whole_reply_back() {
    for service in ["https://api.deepseek.com/v1", "https://api.moonshot.ai/v1", "https://api.minimax.io/v1"] {
        let mut replies = two_turns("reasoning_content");
        // A reply without thinking, as from another model.
        replies[1].as_object_mut().unwrap().remove("reasoning_content");
        let server = Server::new(replies, |_| None);
        let mut chat = Chat::new(&[]);
        for question in ["Read it.", "Again."] {
            chat.turn(OpenAiConfig::new(&server.url, "vendor").with_service(service), question).unwrap();
        }
        let none = if service.contains("deepseek") { "" } else { "-" };
        assert_eq!(
            thoughts(&server.requests(), "reasoning_content")[4],
            ["first thought", none, "third thought", "fourth thought"],
            "{service}"
        );
        assert_eq!(server.refusals(), 0);
    }
}

#[test]
fn thinking_in_the_answer_stays_while_the_turn_runs_and_goes_when_it_is_over() {
    let replies = || {
        let thinks = |thought: &str, text: &str| json!({ "content": format!("<think>{thought}</think>\n\n{text}") });
        vec![with_call(thinks("one", "Reading."), 1), thinks("two", "Done."), json!({ "content": "Again." })]
    };
    let sent = |switches: &[&str]| {
        let server = Server::new(replies(), |_| None);
        let mut chat = Chat::new(switches);
        for question in ["Read it.", "And?"] {
            chat.turn(OpenAiConfig::new(&server.url, "tags"), question).unwrap();
        }
        let texts = |request: &Value| -> Vec<String> {
            assistants(request).iter().map(|m| m["content"].as_str().unwrap().to_string()).collect()
        };
        let requests = server.requests();
        (texts(&requests[1]), texts(&requests[2]))
    };
    let whole = ["<think>one</think>\n\nReading.", "<think>two</think>\n\nDone."];
    let (running, next) = sent(&["reasoning_back"]);
    assert_eq!(running, whole[..1]);
    assert_eq!(next, ["Reading.", "Done."]);
    let (running, next) = sent(&[]);
    assert_eq!(running, whole[..1]);
    assert_eq!(next, whole);
}

#[test]
fn thinking_never_takes_more_than_a_quarter_of_a_small_window() {
    let steps = 14;
    let long = "I look at the next line. ".repeat(60);
    let mut replies: Vec<Value> =
        (0..steps).map(|n| with_call(json!({ "content": "", "reasoning": format!("{n}: {long}") }), n + 1)).collect();
    replies.push(json!({ "content": "Done." }));
    let server = Server::new(replies, |_| None);
    let mut chat = Chat::new(&["reasoning_back"]);
    chat.window = 8_192;
    assert_eq!(chat.turn(OpenAiConfig::new(&server.url, "small"), "Read it.").unwrap().answer, "Done.");
    let sent = thoughts(&server.requests(), "reasoning");
    assert_eq!(sent.len(), steps + 1);
    for (step, thoughts) in sent.iter().enumerate().skip(1) {
        let kept: Vec<_> = thoughts.iter().filter(|t| *t != "-").collect();
        let tokens: usize = kept.iter().map(|t| t.len() / 4).sum();
        assert!(tokens <= 8_192 / 4, "step {step}: {tokens}");
        assert!(kept.last().is_some_and(|t| t.starts_with(&format!("{}: ", step - 1))), "step {step}: the newest is there");
    }
    // Nothing else was given up for it.
    assert_eq!(chat.session.summaries().len(), 0);
}
