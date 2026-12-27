//! A ChatGPT model through a made-up Codex: what is part of a conversation, tool calls, going on,
//! and everything that can go wrong.

mod fake;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use eva_harness::{is_context_too_long, FinishReason, HarnessError, Message, Model, ModelReply, ToolSpec};
use eva_model_codex::{CodexConfig, CodexModel, How, Login, Servers, SignIn};
use fake::{Codex, Kind, Step};
use serde_json::{json, Value};

const HOME: &str = r#"
approval_policy = "never"
[mcp_servers.demo-files]
command = "demo-files"
[mcp_servers.demo-browser]
command = "demo-browser"
[[hooks.SessionStart]]
command = "demo-hook"
"#;

fn servers(codex: &Codex) -> Arc<Servers> {
    Servers::new(codex.clone())
}

fn sign_in(home: Option<&std::path::Path>) -> SignIn {
    SignIn { program: "codex".into(), home: home.map(Into::into) }
}

fn model_of(servers: &Arc<Servers>) -> CodexModel {
    let config = CodexConfig { sign_in: sign_in(None), model: String::new(), effort: "max".into() };
    CodexModel::with_servers(config, Arc::clone(servers))
}

fn tools() -> Vec<ToolSpec> {
    let tool = |name: &str| ToolSpec {
        name: name.into(),
        description: "A demo tool.".into(),
        parameters_schema: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
    };
    vec![tool("read_file"), tool("run_command")]
}

fn system() -> Message {
    Message::System { content: "You are Eva.".into() }
}

fn user(text: &str) -> Message {
    Message::User { content: text.into(), images: Vec::new() }
}

fn assistant(reply: &ModelReply) -> Message {
    reply.clone().into_message()
}

fn result(id: &str, text: &str) -> Message {
    Message::Tool { tool_call_id: id.into(), name: "read_file".into(), content: text.into(), is_error: false, images: Vec::new() }
}

fn ask(model: &CodexModel, messages: &[Message]) -> Result<ModelReply, HarnessError> {
    model.complete(messages, &tools(), &mut |_| {})
}

fn read(path: &str) -> Value {
    json!({"path": path})
}

#[test]
fn only_evas_tools_are_part_of_a_conversation() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("config.toml"), HOME).unwrap();
    let ask_with = |kind| {
        let codex = Codex::new(kind, vec![Step::Says("Hello.")]);
        let config = CodexConfig { sign_in: sign_in(Some(home.path())), model: String::new(), effort: String::new() };
        let model = CodexModel::with_servers(config, servers(&codex));
        (ask(&model, &[system(), user("Hi")]), codex)
    };

    let (reply, codex) = ask_with(Kind::Isolates);
    assert_eq!(reply.unwrap().content, "Hello.");
    let started = &codex.got("thread/start")[0];
    assert_eq!(started["isolatedDynamicTools"], true);
    assert_eq!(started["environments"], json!([]));
    assert_eq!(started["approvalPolicy"], "untrusted");
    assert_eq!(started["sandbox"], "read-only");
    assert_eq!(started["baseInstructions"], "You are Eva.");
    let names: Vec<&Value> = started["dynamicTools"].as_array().unwrap().iter().map(|tool| &tool["name"]).collect();
    assert_eq!(names, ["read_file", "run_command"]);

    let (refused, codex) = ask_with(Kind::Leaks);
    let why = refused.unwrap_err().to_string();
    assert!(why.contains("the server demo-files and 2 more") && why.contains("did not start"), "{why}");
    assert!(codex.got("turn/start").is_empty(), "the model must not be asked");

    let (refused, codex) = ask_with(Kind::Old);
    let why = refused.unwrap_err().to_string();
    assert!(why.contains("(0.177.4) cannot keep") && why.contains("tried with Codex 0.180.0: update"), "{why}");
    assert!(codex.got("turn/start").is_empty(), "the model must not be asked");
}

#[test]
fn eva_stops_an_answer_in_which_codex_does_something_by_itself() {
    for step in [
        Step::Does("hook/started", json!({"run": {}})),
        Step::Does("item/started", json!({"item": {"type": "commandExecution"}})),
        Step::Does("item/started", json!({"item": {"type": "mcpToolCall"}})),
        Step::Does("rawResponseItem/completed", json!({"item": {"type": "web_search_call"}})),
        Step::Does("rawResponseItem/completed", json!({"item": {"type": "additional_tools", "tools": [{"name": "read_file"}, {"name": "exec"}]}})),
        Step::Does("rawResponseItem/completed", json!({"item": {"type": "additional_tools", "tools": [
            {"type": "namespace", "name": "functions", "tools": [{"name": "read_file"}, {"name": "exec"}]}
        ]}})),
        Step::AsksApproval,
    ] {
        let codex = Codex::new(Kind::Isolates, vec![step, Step::Says("Never heard")]);
        let error = ask(&model_of(&servers(&codex)), &[system(), user("Hi")]).unwrap_err();
        assert!(matches!(&error, HarnessError::ModelAccount(why) if why.contains("by itself") || why.contains("its own")), "{error}");
        wait_for(|| codex.got("turn/interrupt").len() == 1);
        assert!(codex.answers().iter().all(|answer| answer.get("result").is_none()), "nothing may be approved");
    }
}

#[test]
fn calls_and_their_results_belong_to_one_answer() {
    for calls in [Step::Calls, Step::CallsLate] {
        let steps = vec![
            calls(vec![("a", "read_file", read("a.txt")), ("b", "read_file", read("b.txt"))]),
            Step::Says("The sum is 42."),
            Step::Says("You are welcome."),
        ];
        let codex = Codex::new(Kind::Isolates, steps);
        let model = model_of(&servers(&codex));
        let mut messages = vec![system(), user("Add the numbers")];
        let reply = ask(&model, &messages).unwrap();
        assert_eq!(reply.finish_reason, FinishReason::ToolCalls);
        let made: Vec<_> = reply.tool_calls.iter().map(|call| (call.id.as_str(), call.arguments.as_str())).collect();
        assert_eq!(made, [("a", r#"{"path":"a.txt"}"#), ("b", r#"{"path":"b.txt"}"#)], "each call once");
        assert_eq!(reply.usage.as_ref().unwrap().cached_tokens, 60);

        messages.extend([assistant(&reply), result("a", "41"), result("b", "1")]);
        // The plan is under the last message of this request only.
        let mut request = messages.clone();
        *request.last_mut().unwrap() = result("b", "1\n\n[eva: your plan now, 1 of 2 steps done.]");
        let reply = ask(&model, &request).unwrap();
        assert_eq!(reply.content, "The sum is 42.");
        assert_eq!(reply.finish_reason, FinishReason::Stop);
        assert_eq!(reply.reasoning.as_deref(), Some("Thinking."));
        let given: Vec<Value> = codex.answers().iter().map(|a| a["result"]["contentItems"][0]["text"].clone()).collect();
        assert_eq!(given.len(), 2);
        assert!(given.contains(&json!("41")));

        messages.extend([assistant(&reply), user("Thanks")]);
        assert_eq!(ask(&model, &messages).unwrap().content, "You are welcome.");
        assert_eq!(codex.got("thread/start").len(), 1, "it is one conversation");
        let injected = codex.got("thread/inject_items");
        assert_eq!(injected.last().unwrap()["items"].as_array().unwrap().len(), 1, "only the new message is sent");
    }
}

#[test]
fn a_later_turn_goes_on_with_the_conversation_of_an_earlier_one() {
    let codex = Codex::new(Kind::Isolates, vec![Step::Says("One."), Step::Says("Two."), Step::Says("Other.")]);
    let servers = servers(&codex);
    let mut messages = vec![system(), user("First")];
    let reply = ask(&model_of(&servers), &messages).unwrap();
    messages.extend([assistant(&reply), user("Second")]);
    ask(&model_of(&servers), &messages).unwrap();
    assert_eq!(codex.got("thread/start").len(), 1);

    // An edited message makes another conversation of it.
    messages[1] = user("First, but edited");
    ask(&model_of(&servers), &messages).unwrap();
    assert_eq!(codex.got("thread/start").len(), 2);
    assert_eq!(codex.got("thread/inject_items")[2]["items"].as_array().unwrap().len(), 3, "with all that was said");
    assert_eq!(codex.starts(), 1, "Codex keeps running");
}

#[test]
fn a_shortened_conversation_starts_again_and_the_open_answer_ends() {
    let codex = Codex::new(
        Kind::Isolates,
        vec![Step::Calls(vec![("a", "read_file", read("a.txt"))]), Step::Says("Done.")],
    );
    let model = model_of(&servers(&codex));
    let reply = ask(&model, &[system(), user("Read it")]).unwrap();
    let shortened = [system(), user("[Summary] The person wants a.txt read."), assistant(&reply), result("a", "41")];
    let reply = ask(&model, &shortened).unwrap();
    assert_eq!(reply.content, "Done.");
    assert!(reply.tool_calls.is_empty(), "a call that is only part of the history is not run again");
    assert_eq!(codex.got("turn/interrupt").len(), 1);
    assert_eq!(codex.got("thread/start").len(), 2);
    let kinds: Vec<Value> = codex.got("thread/inject_items")[1]["items"].as_array().unwrap().iter().map(|i| i["type"].clone()).collect();
    assert_eq!(kinds, ["message", "function_call", "function_call_output"]);
}

#[test]
fn a_message_during_the_work_is_read_with_the_results() {
    let codex = Codex::new(
        Kind::Isolates,
        vec![Step::Calls(vec![("a", "read_file", read("a.txt"))]), Step::Says("Done.")],
    );
    let model = model_of(&servers(&codex));
    let mut messages = vec![system(), user("Read it")];
    let reply = ask(&model, &messages).unwrap();
    messages.extend([assistant(&reply), result("a", "41"), user("In German please")]);
    ask(&model, &messages).unwrap();
    assert_eq!(codex.got("thread/start").len(), 1);
    assert_eq!(codex.got("thread/inject_items")[1]["items"][0]["content"][0]["text"], "In German please");
}

#[test]
fn a_stopped_answer_ends_at_once() {
    let codex = Codex::new(Kind::Isolates, vec![Step::Waits]);
    let model = model_of(&servers(&codex));
    let cancel = AtomicBool::new(false);
    let reply = std::thread::scope(|scope| {
        scope.spawn(|| {
            wait_for(|| !codex.got("turn/start").is_empty());
            cancel.store(true, Ordering::Relaxed);
        });
        model.complete_stream(&[system(), user("Hi")], &tools(), &cancel, &mut |_| {}, &mut |_| {})
    });
    assert_eq!(reply.unwrap().finish_reason, FinishReason::Cancelled);
    wait_for(|| codex.got("turn/interrupt").len() == 1);
}

#[test]
fn a_codex_that_ended_is_started_again_with_the_whole_conversation() {
    let codex = Codex::new(
        Kind::Isolates,
        vec![Step::Calls(vec![("a", "read_file", read("a.txt"))]), Step::Dies, Step::Says("Done.")],
    );
    let model = model_of(&servers(&codex));
    let mut messages = vec![system(), user("Read it")];
    let reply = ask(&model, &messages).unwrap();
    messages.extend([assistant(&reply), result("a", "41")]);
    assert_eq!(ask(&model, &messages).unwrap().content, "Done.");
    assert_eq!(codex.starts(), 2);
    assert_eq!(codex.got("thread/inject_items").last().unwrap()["items"].as_array().unwrap().len(), 3);

    let codex = Codex::new(Kind::Isolates, vec![Step::Dies, Step::Dies]);
    let error = ask(&model_of(&servers(&codex)), &[system(), user("Hi")]).unwrap_err();
    assert!(matches!(error, HarnessError::ModelTransient { .. }), "another model may answer: {error}");
}

#[test]
fn trouble_with_the_account_is_told_in_plain_words() {
    let failing = |info: Value| vec![Step::Fails(json!({"message": "demo", "codexErrorInfo": info}))];
    let error_of = |codex: Codex| ask(&model_of(&servers(&codex)), &[system(), user("Hi")]).unwrap_err();

    let mut codex = Codex::new(Kind::Isolates, failing(json!("usageLimitExceeded")));
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    codex.limits = json!({"primary": {"usedPercent": 100, "resetsAt": now + 3 * 3_600}});
    let HarnessError::ModelAccount(why) = error_of(codex) else { panic!("the person has to know") };
    assert!(why.starts_with("The ChatGPT plan has reached its limit (5 hours) and starts again in about 3 hours."), "{why}");

    let HarnessError::ModelAccount(why) = error_of(Codex::new(Kind::Isolates, failing(json!("unauthorized")))) else {
        panic!("the person has to know")
    };
    assert!(why.starts_with("ChatGPT needs a sign-in."), "{why}");

    let mut codex = Codex::new(Kind::Isolates, vec![]);
    codex.account = Value::Null;
    assert!(matches!(error_of(codex.clone()), HarnessError::ModelAccount(why) if why.contains("sign-in")));
    assert!(codex.got("thread/start").is_empty());

    assert!(is_context_too_long(&error_of(Codex::new(Kind::Isolates, failing(json!("contextWindowExceeded"))))));
    let busy = error_of(Codex::new(Kind::Isolates, failing(json!({"httpConnectionFailed": {"httpStatusCode": 503}}))));
    assert!(matches!(busy, HarnessError::ModelTransient { .. }), "{busy}");
}

#[test]
fn the_nearest_effort_and_the_model_of_the_plan_are_sent() {
    let codex = Codex::new(Kind::Isolates, vec![Step::Says("Hello.")]);
    ask(&model_of(&servers(&codex)), &[system(), user("Hi")]).unwrap();
    assert_eq!(codex.got("thread/start")[0]["model"], "demo-large");
    assert_eq!(codex.got("turn/start")[0]["effort"], "high", "max is not a level of this model");
}

fn wait_for(done: impl Fn() -> bool) {
    for _ in 0..200 {
        if done() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("it did not happen");
}

fn begins(codex: &Codex, how: How) -> Login {
    servers(codex).sign_in(&sign_in(None), how).unwrap()
}

#[test]
fn codex_signs_in_and_eva_hears_only_whether_it_worked() {
    let mut codex = Codex::new(Kind::Isolates, vec![]);
    codex.login = Some(json!({"loginId": "demo-login", "success": true, "error": null}));
    let login = begins(&codex, How::Browser);
    assert_eq!(login.page().url, "https://auth.openai.com/oauth/authorize?state=demo");
    assert_eq!(login.page().code, None);
    assert!(matches!(login.wait(Duration::from_secs(5)), Some(Ok(()))));
    assert!(codex.got("account/login/start") == [json!({"type": "chatgpt"})]);

    codex.login = Some(json!({"loginId": "demo-login", "success": false, "error": "Access denied"}));
    let login = begins(&codex, How::Code);
    assert_eq!(login.page().code.as_deref(), Some("ABCD-1234"));
    let why = login.wait(Duration::from_secs(5)).unwrap().unwrap_err().to_string();
    assert!(why.contains("Codex says: Access denied."), "{why}");
}

#[test]
fn a_sign_in_that_is_left_is_cancelled() {
    let codex = Codex::new(Kind::Isolates, vec![]);
    let login = begins(&codex, How::Browser);
    assert!(login.wait(Duration::from_millis(20)).is_none(), "nobody confirmed it yet");
    drop(login);
    let told = || codex.got("account/login/cancel");
    for _ in 0..100 {
        if !told().is_empty() { break; }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(told(), [json!({"loginId": "demo-login"})]);
}

#[test]
fn a_missing_codex_says_that_it_is_missing() {
    let nowhere = SignIn { program: "/nowhere/codex".into(), home: None };
    let why = Servers::installed().sign_in(&nowhere, How::Browser).err().unwrap().to_string();
    assert!(why.contains("Codex is not on this computer"), "{why}");
}

#[test]
fn signing_out_ends_the_program_that_still_knew_the_account() {
    let codex = Codex::new(Kind::Isolates, vec![]);
    let servers = servers(&codex);
    servers.sign_out(&sign_in(None)).unwrap();
    assert_eq!(codex.got("account/logout").len(), 1);
}
