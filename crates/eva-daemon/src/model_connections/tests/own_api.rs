//! Whole turns of Eva Native with a saved key of Anthropic or OpenAI, through Eva's relay, against
//! made-up services that check what they get.
use super::*;
use eva_harness::{ApprovalGate, HarnessConfig, HarnessTuning, Session, Workspace};
use eva_model_api::Service;
use eva_turns::{run_turn, ContextWindowStore, LaneModelOptions, ToolRole, TurnRequest};
use fake::{call, text, think, Fake, Reply};

#[path = "../../../../eva-model-api/tests/fake/mod.rs"]
mod fake;

const KEY: &str = "demo-key";
const PICTURE: &[u8] = b"\x89PNG\r\n\x1a\nblue";

/// Sends the requests for a service to a made-up one on this computer.
struct Elsewhere(String);

impl Provider for Elsewhere {
    fn check(&self, _: &str) -> Result<()> { Ok(()) }
    fn exchange(&self, _: &str, _: &str) -> Result<String> { panic!("unexpected exchange") }
    fn chat(&self, _: &str, _: Value) -> ChatResult { panic!("unexpected OpenRouter request") }
    fn compatible_chat(
        &self,
        _: &crate::local::SharedProviderRecord,
        _: &str,
        _: Value,
        _: Option<&str>,
    ) -> ChatResult {
        panic!("Eva Native uses the interface of the service")
    }
    fn own_address(&self, _: &crate::local::SharedProviderRecord, service: Service) -> ureq::Request {
        ureq::post(&format!("{}{}", self.0, service.path()))
    }
}

/// Saves a key of the service at `base_url` and gives the ID of the account.
fn save(accounts: &Accounts, base_url: &str) -> String {
    let id = Uuid::new_v4().simple().to_string();
    let rec = crate::local::SharedProviderRecord {
        account_id: None, vault_slot: format!("lane:{id}"), label: format!("Demo {}", &id[..4]), id,
        provider: "openai_compat".into(), model: "demo-model".into(), base_url: base_url.into(),
        reasoning_effort: "high".into(), created_at: String::new(), keyless: false, enabled: true,
    };
    crate::local::save_shared_provider(&accounts.db, "owner", &rec, KEY, false, false).unwrap();
    rec.id
}

async fn bridge(scratch: &Scratch, fake: &Fake, base_url: &str, engine: crate::config::ChatEngine) -> Bridge {
    bridge_to(scratch, &fake.url, base_url, engine).await
}

/// A relay for a key of the service at `base_url`, whose requests go to `url`.
pub(super) async fn bridge_to(scratch: &Scratch, url: &str, base_url: &str, engine: crate::config::ChatEngine) -> Bridge {
    let (mut accounts, _) = scratch.accounts(0);
    Arc::get_mut(&mut accounts).unwrap().provider = Arc::new(Elsewhere(url.into()));
    let id = save(&accounts, base_url);
    Bridge::chat(accounts, &format!("shared:{id}"), engine).await.unwrap()
}

struct Done {
    answer: std::result::Result<String, String>,
    /// What the relay says about it.
    reason: Option<&'static str>,
}

/// One turn with a key of the service at `base_url`.
async fn turn(fake: &Fake, base_url: &str) -> Done {
    let scratch = Scratch::new();
    let bridge = bridge(&scratch, fake, base_url, crate::config::ChatEngine::Harness).await;
    bridge.pin_native_chat().unwrap();
    let lane = crate::local::bridge_lane(&bridge);
    let folder = scratch.0.clone();
    for part in 1..5 {
        std::fs::write(folder.join(format!("part_{part}.txt")), format!("Part {part}  has words.\n").repeat(50)).unwrap();
    }
    std::fs::write(folder.join("door.png"), PICTURE).unwrap();
    let answer = tokio::task::spawn_blocking(move || {
        let request = TurnRequest {
            lanes: &[lane],
            purpose: ModelPurpose::Reasoning,
            workspace: Workspace::new(&folder).unwrap(),
            role: ToolRole::ReadOnly,
            harness_config: HarnessConfig { tuning: HarnessTuning::everywhere(), retry_base_delay: Duration::ZERO, ..Default::default() },
            user_input: "Read every part.".into(),
            images: Vec::new(),
            lane_options: LaneModelOptions::default(),
            extra_tools: Vec::new(),
            extra_skills: Vec::new(),
        };
        let mut session = Session::create(folder.join("chats"), "s1").unwrap();
        let store = ContextWindowStore::for_turns(folder.join("state"));
        run_turn(request, &mut session, &store, &mut ApprovalGate::allow_all(), &std::sync::atomic::AtomicBool::new(false), &mut |_| {})
            .map(|outcome| outcome.turn.answer)
            .map_err(|failure| failure.to_string())
    });
    Done { answer: answer.await.unwrap(), reason: bridge.native_failure() }
}

pub(super) const ANTHROPIC: &str = "https://api.anthropic.com/v1";
pub(super) const OPENAI: &str = "https://api.openai.com/v1";

fn both(replies: fn() -> Vec<Reply>) -> [(&'static str, Fake); 2] {
    [(ANTHROPIC, Fake::claude_plays(replies())), (OPENAI, Fake::gpt_plays(replies()))]
}

fn read(part: usize) -> Reply {
    Reply::Says(vec![think(&format!("Now part {part}.")), text("I read on."), call("read_file", json!({ "path": format!("part_{part}.txt") }))])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_key_uses_the_interface_of_its_service_and_keeps_the_thinking() {
    for (address, fake) in both(|| vec![read(1), read(2), read(3), Reply::Says(vec![think("All."), text("Four parts.")])]) {
        let done = turn(&fake, address).await;
        assert_eq!((done.answer.as_deref(), done.reason), (Ok("Four parts."), None), "{address}");
        let seen = fake.seen();
        assert_eq!((seen.refused.clone(), seen.dropped, seen.read_again), (vec![], 0, 6), "{address}");
        assert!(seen.cached > 0);
        let first = &seen.requests[0];
        let level = if address == ANTHROPIC { &first.body["output_config"]["effort"] } else { &first.body["reasoning"]["effort"] };
        assert_eq!(level, "high", "{}", first.body);
    }
}

/// The relay passes a request on as it came. A picture that a tool showed stands in a result there,
/// and what the service says about it comes back in Eva's words.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picture_that_a_tool_showed_goes_through_the_relay() {
    const WRITTEN: &str = "iVBORw0KGgpibHVl";
    fn look() -> Reply {
        Reply::Says(vec![think("The door."), call("read_file", json!({ "path": "door.png" }))])
    }
    for (address, fake) in both(|| vec![look(), read(1), Reply::Says(vec![text("It is blue.")])]) {
        let done = turn(&fake, address).await;
        assert_eq!((done.answer.as_deref(), done.reason), (Ok("It is blue."), None), "{address}");
        let seen = fake.seen();
        assert_eq!((seen.refused.clone(), seen.dropped), (vec![], 0), "{address}");
        let body = &seen.requests[2].body;
        let result = if address == ANTHROPIC { &body["messages"][2]["content"][0]["content"] } else {
            &body["input"].as_array().unwrap().iter().find(|item| item["type"] == "function_call_output").unwrap()["output"]
        };
        assert!(result.is_array() && result.to_string().contains(WRITTEN), "{address} {body}");
    }
    for (address, fake) in both(|| vec![
        look(), Reply::Refuses(400, "", json!({ "error": { "message": format!("{MARKER} image exceeds 10 MB maximum") } })),
        Reply::Says(vec![text("I could not see it.")]),
    ]) {
        assert_eq!(turn(&fake, address).await.answer.as_deref(), Ok("I could not see it."), "{address}");
        let bodies: Vec<String> = fake.bodies().iter().map(Value::to_string).collect();
        assert_eq!(bodies.iter().map(|body| body.contains(WRITTEN)).collect::<Vec<_>>(), [false, true, false], "{address}");
        assert!(bodies[2].contains("could not be opened") && !bodies[2].contains("cannot see pictures"), "{}", bodies[2]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_busy_service_and_a_broken_answer_do_not_end_the_turn() {
    let overloaded = || json!({ "type": "error", "error": { "type": "overloaded_error", "code": "server_is_overloaded", "message": MARKER } });
    for (address, fake) in [
        (ANTHROPIC, Fake::claude_plays(vec![
            Reply::Refuses(529, "Retry-After: 0\r\n", overloaded()), Reply::Then(vec![], vec![overloaded()]), read(1),
            Reply::Breaks(vec![think("Hm."), text("It")]), Reply::Says(vec![text(" is done.")]), Reply::Says(vec![text("Done.")]),
        ])),
        (OPENAI, Fake::gpt_plays(vec![
            Reply::Refuses(503, "", overloaded()), Reply::Then(vec![], vec![overloaded()]), read(1),
            Reply::Breaks(vec![think("Hm."), text("It")]), Reply::Says(vec![text(" is done.")]), Reply::Says(vec![text("Done.")]),
        ])),
    ] {
        let done = turn(&fake, address).await;
        assert!(done.answer.as_ref().is_ok_and(|text| text.contains("done")), "{address} {:?} {:?}", done.answer, done.reason);
        assert!(fake.seen().requests.len() >= 5 && fake.seen().refused.is_empty(), "{address} {:?}", fake.seen().refused);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_without_credit_and_a_wrong_key_are_told_once_and_plainly() {
    let error = |kind: &str, code: &str| json!({ "error": { "type": kind, "code": code, "message": MARKER } });
    for (address, status, body, words) in [
        (ANTHROPIC, 402, error("billing_error", ""), "Your Anthropic account has no credit left"),
        (ANTHROPIC, 401, error("authentication_error", ""), "rejected access. Check this connection in Models"),
        (OPENAI, 429, error("insufficient_quota", "insufficient_quota"), "Your OpenAI account has no credit left"),
        (OPENAI, 401, error("invalid_request_error", "invalid_api_key"), "rejected access. Check this connection in Models"),
    ] {
        let replies = vec![Reply::Refuses(status, "Retry-After: 1\r\n", body)];
        let fake = if address == ANTHROPIC { Fake::claude_plays(replies) } else { Fake::gpt_plays(replies) };
        let done = turn(&fake, address).await;
        assert!(done.answer.is_err_and(|told| !told.contains(MARKER)));
        assert!(done.reason.is_some_and(|told| told.contains(words) && cannot_answer(told) && repair(told).is_some()), "{:?}", done.reason);
        assert_eq!(fake.seen().requests.len(), 1, "{address} {status}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_field_is_left_out_through_the_relay_too() {
    for (address, message, gone) in [
        (ANTHROPIC, "This model does not support the effort parameter.", "output_config"),
        (OPENAI, "Unsupported parameter: 'reasoning.summary'", "summary"),
    ] {
        let replies = vec![Reply::Refuses(400, "", json!({ "error": { "message": message } })), Reply::Says(vec![text("Yes.")])];
        let fake = if address == ANTHROPIC { Fake::claude_plays(replies) } else { Fake::gpt_plays(replies) };
        assert_eq!(turn(&fake, address).await.answer.as_deref(), Ok("Yes."));
        let bodies = fake.bodies();
        assert!(bodies[0].to_string().contains(gone) && !bodies[1].to_string().contains(&format!("\"{gone}\"")), "{address}");
    }
}

/// The words for a window that is full would make Eva count on a smaller one from then on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn too_many_bytes_are_not_told_as_a_full_window() {
    for (address, plays) in [(ANTHROPIC, Fake::claude_plays as fn(Vec<Reply>) -> Fake), (OPENAI, Fake::gpt_plays)] {
        let fake = plays(vec![Reply::Refuses(413, "", json!({ "error": { "type": "request_too_large", "message": MARKER } }))]);
        let told = turn(&fake, address).await.answer.unwrap_err();
        assert!(told.contains(eva_model_api::Trouble::Large.sentence()) && !told.contains(MARKER), "{told}");
        assert!(!eva_harness::is_context_too_long(&eva_harness::HarnessError::Model(told)), "{address}");
        assert_eq!(fake.seen().requests.len(), 1, "{address}");
    }
}

/// Work and routines need no relay. They hold the key themselves and ask the service at its own
/// address, by which a turn knows how to ask.
#[test]
fn work_asks_the_service_itself() {
    let scratch = Scratch::new();
    let (accounts, _) = scratch.accounts(0);
    for (address, service) in [(ANTHROPIC, Service::Anthropic), (OPENAI, Service::OpenAi)] {
        let choice = format!("lane:{}", save(&accounts, address));
        let lanes = crate::work_sessions::chosen_lanes(&accounts.cfg, &accounts.db, &choice).unwrap();
        let [lane] = &lanes[..] else { panic!("{lanes:?}") };
        assert_eq!(Service::at(lane.kind.service_url()), Some(service));
        let eva_router::LaneKind::OpenAi { base_url, api_key, .. } = &lane.kind else { panic!("{lane:?}") };
        assert_eq!((base_url.as_str(), api_key.as_str(), lane.effort().as_str()), (address, KEY, "high"));
    }
}

/// A request as Eva Native writes it for Anthropic.
fn question(words: &str) -> Value {
    let content = json!([{ "type": "text", "text": words }]);
    json!({ "model": "demo-model", "max_tokens": 5, "stream": true, "messages": [{ "role": "user", "content": content }] })
}

/// Only Eva Native may use it. OMP and Pi keep the route that they were given.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_other_agent_program_gets_this_route() {
    let scratch = Scratch::new();
    let fake = Fake::claude_plays(vec![]);
    let bridge = bridge(&scratch, &fake, ANTHROPIC, crate::config::ChatEngine::Omp).await;
    bridge.pin_omp_work(None).unwrap();
    let body = question("Hi");
    let (status, _) = post_model(&format!("{}/messages", bridge.base), body).await;
    assert_eq!((status, fake.seen().requests.len()), (400, 0));
}

/// The client decides whether it waits as long as the service asks for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_that_the_service_asks_for_is_passed_on() {
    let scratch = Scratch::new();
    let limit = json!({ "error": { "type": "rate_limit_error", "message": MARKER } });
    let fake = Fake::claude_plays(vec![Reply::Refuses(429, "Retry-After: 7\r\n", limit)]);
    let bridge = bridge(&scratch, &fake, ANTHROPIC, crate::config::ChatEngine::Harness).await;
    bridge.pin_native_chat().unwrap();
    let url = format!("{}/messages", bridge.base);
    let body = question("Hi");
    let answer = tokio::task::spawn_blocking(move || ureq::post(&url).send_json(body)).await.unwrap();
    let Err(ureq::Error::Status(429, response)) = answer else { panic!("{answer:?}") };
    assert_eq!(response.header("retry-after"), Some("7"));
    assert!(!response.into_string().unwrap().contains(MARKER));
}

/// The largest PDFs that Eva sends as they are need more room than other requests.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_with_large_files_is_read() {
    let scratch = Scratch::new();
    let fake = Fake::claude_plays(vec![]);
    let bridge = bridge(&scratch, &fake, ANTHROPIC, crate::config::ChatEngine::Harness).await;
    bridge.pin_native_chat().unwrap();
    let url = format!("{}/messages", bridge.base);
    let answer = tokio::task::spawn_blocking(move || {
        ureq::post(&url).set("Content-Type", "application/json").send_bytes(&vec![b'x'; 33 * 1024 * 1024])
    });
    // This is no request at all, and only something that was read can be called wrong.
    assert!(matches!(answer.await.unwrap(), Err(ureq::Error::Status(400, _))));
}
