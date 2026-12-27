//! A ChatGPT plan answers over the same interface as a key, and takes less.

mod fake;

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eva_harness::{HarnessError, Message, Model, ModelReply, ToolSpec};
use eva_model_api::{ApiClient, ApiConfig, Memory, Service, Tokens, Trouble};
use fake::{call, text, think, Fake, Reply};
use serde_json::{json, Value};

/// Gives these tokens one after the other and keeps what it was asked.
struct Line(Mutex<(Vec<&'static str>, Vec<Option<String>>)>);

impl Tokens for Line {
    fn token(&self, refused: Option<&str>) -> Result<String, HarnessError> {
        let mut line = self.0.lock().unwrap();
        line.1.push(refused.map(str::to_string));
        if line.0.is_empty() {
            return Err(HarnessError::ModelAccount("Sign in again.".into()));
        }
        Ok(line.0.remove(0).into())
    }
}

fn line(tokens: &[&'static str]) -> Arc<Line> {
    Arc::new(Line(Mutex::new((tokens.to_vec(), Vec::new()))))
}

fn client(service: Service, fake: &Fake, tokens: Option<Arc<Line>>) -> ApiClient {
    ApiClient::new(ApiConfig {
        service,
        base_url: fake.url.clone(),
        relayed: false,
        model: "demo".into(),
        api_key: "demo-key".into(),
        tokens: tokens.map(|tokens| tokens as Arc<dyn Tokens>),
        timeout: Duration::from_secs(5),
        max_tokens: Some(4_000),
        effort: "high".into(),
        least_effort: None,
        adaptive: None,
        memory: Memory::default(),
    })
}

fn tools() -> Vec<ToolSpec> {
    vec![ToolSpec { name: "look".into(), description: "Looks.".into(), parameters_schema: json!({ "type": "object", "properties": {} }) }]
}

fn ask(client: &ApiClient, messages: &[Message]) -> Result<ModelReply, HarnessError> {
    client.complete_stream(messages, &tools(), &AtomicBool::new(false), &mut |_| {}, &mut |_| {})
}

fn as_message(reply: &ModelReply) -> Message {
    Message::Assistant {
        content: reply.content.clone().into(),
        reasoning: reply.reasoning.clone().map(Into::into),
        tool_calls: reply.tool_calls.clone(),
        provider_data: reply.provider_data.clone(),
    }
}

#[test]
fn a_chat_goes_from_a_key_to_a_plan_and_back() {
    let answers = || vec![
        Reply::Says(vec![think("Hm."), call("look", json!({}))]), Reply::Says(vec![think("So."), text("Seen."), call("look", json!({}))]),
        Reply::Says(vec![think("Now."), text("Done.")]),
    ];
    let (key, plan) = (Fake::gpt_plays(answers()), Fake::plan_plays(answers()));
    let with_key = client(Service::OpenAi, &key, None);
    let with_plan = client(Service::ChatGptPlan, &plan, Some(line(&["demo-token"; 3])));
    let mut messages = vec![Message::system("Be brief."), Message::user("Go")];
    for (round, client) in [&with_key, &with_plan, &with_plan, &with_key, &with_plan, &with_key].into_iter().enumerate() {
        let reply = ask(client, &messages).unwrap_or_else(|error| panic!("round {round}: {error}"));
        messages.push(as_message(&reply));
        messages.extend(reply.tool_calls.iter().map(|call| Message::tool_result(&call.id, "look", "Something.", false)));
        messages.push(Message::user("Go on"));
    }
    for fake in [&key, &plan] {
        assert!(fake.seen().refused.is_empty(), "{:?}", fake.seen().refused);
        assert!(fake.seen().read_again > 0, "each reads its own thinking again");
    }
    let bodies = plan.bodies();
    assert!(bodies.iter().all(|body| body["store"] == false && body["stream"] == true && body.get("max_output_tokens").is_none()));
    assert!(bodies.iter().all(|body| body["input"][0]["role"] == "developer"), "a plan takes no system message");
}

#[test]
fn a_refused_token_is_renewed_once_and_then_the_person_is_asked() {
    let refuse = || Reply::Refuses(401, "", json!({ "error": { "code": "subscription_sharing_invalid_user", "message": "private" } }));
    let fake = Fake::plan_plays(vec![refuse(), Reply::Says(vec![text("Hello.")])]);
    let good = line(&["demo-token", "demo-token"]);
    assert_eq!(ask(&client(Service::ChatGptPlan, &fake, Some(good.clone())), &[Message::user("Hi")]).unwrap().content, "Hello.");
    assert_eq!(good.0.lock().unwrap().1, [None, Some("demo-token".into())]);

    let fake = Fake::plan_plays(vec![refuse(), refuse()]);
    let error = ask(&client(Service::ChatGptPlan, &fake, Some(line(&["demo-token", "demo-token"]))), &[Message::user("Hi")]).unwrap_err();
    assert!(matches!(&error, HarnessError::ModelAccount(why) if why.contains("Sign in to ChatGPT again")), "{error}");
    assert_eq!(fake.bodies().len(), 2);

    let fake = Fake::plan_plays(vec![refuse()]);
    let error = ask(&client(Service::ChatGptPlan, &fake, Some(line(&["demo-token"]))), &[Message::user("Hi")]).unwrap_err();
    assert!(matches!(&error, HarnessError::ModelAccount(why) if why == "Sign in again."), "{error}");
}

#[test]
fn a_used_up_plan_is_said_in_one_sentence_wherever_the_error_comes() {
    let limit = json!({ "code": "subscription_sharing_usage_limit_exceeded", "message": "private words" });
    let ways: Vec<fn(Value) -> Reply> = vec![
        |error| Reply::Refuses(429, "", json!({ "error": error })),
        |error| Reply::Then(vec![], vec![json!({ "type": "response.failed", "response": { "error": error } })]),
        |error| Reply::Then(vec![text("Well, ")], vec![json!({ "type": "response.failed", "response": { "error": error } })]),
    ];
    for way in ways {
        let fake = Fake::plan_plays(vec![way(limit.clone())]);
        let error = ask(&client(Service::ChatGptPlan, &fake, Some(line(&["demo-token"]))), &[Message::user("Hi")]).unwrap_err();
        let HarnessError::ModelAccount(why) = &error else { panic!("{error:?}") };
        assert!(why.contains("chatgpt.com/settings/usage") && !why.contains("private") && Trouble::is_account(why), "{why}");
        assert!(!error.is_retryable() && fake.bodies().len() == 1);
    }
}

#[test]
fn a_plan_that_cannot_be_checked_now_is_asked_again_later() {
    let away = json!({ "code": "subscription_sharing_usage_unavailable", "message": "private" });
    for reply in [
        Reply::Refuses(503, "", json!({ "detail": "private" })), Reply::Refuses(503, "", json!({ "error": away })),
        Reply::Then(vec![], vec![json!({ "type": "response.failed", "response": { "error": away } })]),
    ] {
        let fake = Fake::plan_plays(vec![reply]);
        let error = ask(&client(Service::ChatGptPlan, &fake, Some(line(&["demo-token"]))), &[Message::user("Hi")]).unwrap_err();
        assert!(matches!(error, HarnessError::ModelHttp { status: 503, .. }) && error.is_retryable(), "{error:?}");
    }
}
