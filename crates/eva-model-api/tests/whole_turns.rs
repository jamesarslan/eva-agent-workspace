//! Whole turns of the harness with services that check whether the thinking they get back still
//! fits what stood before it.

mod fake;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use eva_harness::{
    ApprovalGate, CompactionAction, ContextBudget, Harness, HarnessConfig, HarnessEvent, HarnessTuning, Message, Session,
    StopReason, Workspace,
};
use eva_model_api::{ApiClient, ApiConfig, Memory, Service};
use fake::{call, text, think, Fake, Reply};
use serde_json::{json, Value};

/// A project folder with some files and a folder for sessions, gone when the test ends.
struct Place(PathBuf);

impl Place {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!("eva-api-turns-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let place = Self(std::env::temp_dir().join(name));
        std::fs::create_dir_all(place.0.join("project")).unwrap();
        for part in 0..40 {
            let text: String = (0..60).map(|n| format!("part {part} has a line of words,  and this is line {n}\n")).collect();
            std::fs::write(place.0.join(format!("project/part_{part}.txt")), text).unwrap();
        }
        place
    }

    fn session(&self) -> Session {
        Session::create(self.0.join("sessions"), "s").unwrap()
    }

    fn harness(&self, budget: ContextBudget, more: &[&str]) -> Harness {
        let tuning = HarnessTuning::in_a_folder().with_all(more.iter().copied()).unwrap();
        let config = HarnessConfig { max_steps: 100, context_budget: budget, tuning, retry_base_delay: Duration::ZERO, ..HarnessConfig::default() };
        Harness::new(Workspace::new(self.0.join("project")).unwrap(), config.with_builtin_instructions())
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn client(service: Service, fake: &Fake) -> ApiClient {
    ApiClient::new(ApiConfig {
        service,
        base_url: fake.url.clone(),
        relayed: false,
        model: "demo".into(),
        api_key: if service == Service::ChatGptPlan { "demo-token" } else { "demo-key" }.into(),
        tokens: None,
        timeout: Duration::from_secs(10),
        max_tokens: Some(4_000),
        effort: "high".into(),
        least_effort: None,
        adaptive: None,
        memory: Memory::default(),
    })
}

fn turn(harness: &Harness, model: &ApiClient, session: &mut Session, prompt: &str) -> Vec<HarnessEvent> {
    let mut events = Vec::new();
    let mut gate = ApprovalGate::allow_all();
    let done = harness.run_turn(model, session, prompt, &mut gate, &AtomicBool::new(false), &mut |event| events.push(event.clone())).unwrap();
    assert_eq!(done.stop_reason, StopReason::Completed, "{done:?}");
    events
}

/// Reads one part after the other and thinks before each. `other` replies in some steps instead.
fn reader(steps: usize, other: impl Fn(usize, &Value) -> Option<Reply> + Send + 'static) -> impl FnMut(&Value, usize) -> Reply + Send + 'static {
    let mut step = 0;
    move |body, _| {
        // A request for a summary has the question for it at its end, or no tools at all.
        let last = body["messages"].as_array().or(body["input"].as_array()).and_then(|all| all.last()).unwrap().to_string();
        if last.contains("Eva puts this summary in the place") || body.get("tools").is_none() || body.get("tool_choice").is_some() {
            return Reply::Says(vec![think("What was it?"), text("Some parts were read.")]);
        }
        step += 1;
        if let Some(reply) = other(step, body) {
            return reply;
        }
        if step % (steps + 1) == 0 {
            return Reply::Says(vec![think("That was the last."), text("All parts are read.")]);
        }
        let path = |n: usize| json!({ "path": format!("part_{}.txt", n % 40) });
        let mut parts = vec![think(&format!("Now part {step}."))];
        if step % 3 == 0 {
            parts.extend([text(&format!("I read part {step}.  ")), think("And the next.")]);
            parts.push(call("read_file", path(step + 20)));
        }
        parts.push(call("read_file", path(step)));
        Reply::Says(parts)
    }
}

fn wide() -> ContextBudget {
    ContextBudget::new(200_000, 4_000, 0.8)
}

fn every(script: impl Fn() -> Box<dyn FnMut(&Value, usize) -> Reply + Send>) -> [(Service, Fake); 3] {
    let (claude, gpt, plan) = (script(), script(), script());
    [(Service::Anthropic, Fake::claude(claude)), (Service::OpenAi, Fake::gpt(gpt)), (Service::ChatGptPlan, Fake::plan(plan))]
}

#[test]
fn a_long_turn_loses_none_of_its_thinking_and_reads_most_of_itself_from_the_cache() {
    for (service, fake) in every(|| Box::new(reader(12, |_, _| None))) {
        let place = Place::new();
        let (harness, model, mut session) = (place.harness(wide(), &[]), client(service, &fake), place.session());
        turn(&harness, &model, &mut session, "Read every part.");
        turn(&harness, &model, &mut session, "Read them again.");
        // The next turn begins in a program that was started anew.
        drop(session);
        let mut session = Session::load(place.0.join("sessions"), "s").unwrap();
        turn(&place.harness(wide(), &[]), &client(service, &fake), &mut session, "And once more.");
        let seen = fake.seen();
        assert_eq!(seen.refused, Vec::<String>::new(), "{service:?}");
        assert_eq!((seen.requests.len(), seen.dropped), (39, 0), "{service:?}");
        assert!(seen.read_again > 700, "{}", seen.read_again);
        let share = seen.cached * 100 / seen.tokens;
        println!("{service:?}: {} requests, thinking read again {} times, {share} % of {} tokens from the cache", seen.requests.len(), seen.read_again, seen.tokens);
        assert!(share >= 85, "{service:?}: only {share} % came from the cache");
    }
}

#[test]
fn a_plan_an_error_and_an_open_list_change_nothing_of_what_was_sent() {
    let other = |step: usize, _: &Value| match step {
        1 => Some(Reply::Says(vec![think("A plan first."), call("update_todo", json!({ "items": [
            { "title": "Read part 2", "status": "in_progress" }, { "title": "Read part 3", "status": "pending" }] }))])),
        3 => Some(Reply::Says(vec![think("It may be gone."), call("read_file", json!({ "path": "missing.txt" }))])),
        4 => Some(Reply::Says(vec![think("Wrong name."), call("look_at", json!({ "path": "part_1.txt" }))])),
        5 => Some(Reply::Says(vec![think("A command."), call("run_shell", json!({ "command": "ls | wc -l" }))])),
        _ => None,
    };
    for (service, fake) in every(|| Box::new(reader(9, other))) {
        let place = Place::new();
        let mut session = place.session();
        turn(&place.harness(wide(), &[]).with_todo_tool(), &client(service, &fake), &mut session, "Read every part.");
        let written = session.messages().iter().any(|m| matches!(m, Message::Tool { name, is_error: false, .. } if name == "update_todo"));
        assert!(written, "the plan stood open");
        let seen = fake.seen();
        assert_eq!((seen.refused.clone(), seen.dropped), (vec![], 0), "{service:?}");
        assert!(seen.read_again > 40, "{}", seen.read_again);
    }
}

/// What was done to make room while every part was read.
/// Opens the picture of the project, and then says what it saw.
fn looker() -> impl FnMut(&Value, usize) -> Reply + Send + 'static {
    let mut step = 0;
    move |_, _| {
        step += 1;
        match step % 3 {
            1 => Reply::Says(vec![think("A picture."), call("read_file", json!({ "path": "door.png" }))]),
            2 => Reply::Says(vec![think("And the text."), call("read_file", json!({ "path": "part_1.txt" }))]),
            _ => Reply::Says(vec![think("I saw it."), text("It is blue.")]),
        }
    }
}

const PICTURE: &str = "iVBORw0KGgpibHVl";

#[test]
fn a_picture_that_was_opened_goes_along_and_costs_no_thinking() {
    for (service, fake) in every(|| Box::new(looker())) {
        let place = Place::new();
        std::fs::write(place.0.join("project/door.png"), b"\x89PNG\r\n\x1a\nblue").unwrap();
        let mut session = place.session();
        turn(&place.harness(wide(), &[]), &client(service, &fake), &mut session, "What colour is the door?");
        // The conversation goes on in a program that was started anew.
        drop(session);
        let mut session = Session::load(place.0.join("sessions"), "s").unwrap();
        turn(&place.harness(wide(), &[]), &client(service, &fake), &mut session, "Are you sure?");
        let seen = fake.seen();
        assert_eq!((seen.refused.clone(), seen.dropped), (vec![], 0), "{service:?}");
        let with: Vec<usize> = seen.requests.iter().map(|request| request.body.to_string().matches(PICTURE).count()).collect();
        assert!(with[0] == 0 && with[1..].iter().all(|count| *count >= 1), "{service:?} {with:?}");
    }
}

/// A picture that the service does not take must not end the turn, and the model is not called blind.
#[test]
fn a_picture_that_a_service_does_not_take_is_left_out() {
    let own = [
        json!({ "type": "invalid_request_error", "message": "messages.2.content.0.tool_result.content.1.image.source.base64: image exceeds 10 MB maximum: 14 MB" }),
        json!({ "type": "invalid_request_error", "code": "image_parse_error", "param": "input", "message": "The image could not be parsed." }),
    ];
    // The relay of Eva says it in a sentence of its own.
    let relay = json!({ "message": eva_model_api::Trouble::Pictures.sentence() });
    for (at, error) in [(0, own[0].clone()), (1, own[1].clone()), (0, relay.clone()), (1, relay)] {
        let script = move || -> Box<dyn FnMut(&Value, usize) -> Reply + Send> {
            let (mut plays, error) = (looker(), error.clone());
            Box::new(move |body, n| match body.to_string().contains(PICTURE) {
                true => Reply::Refuses(400, "", json!({ "error": error })),
                false => plays(body, n),
            })
        };
        let (service, fake) = every(script).into_iter().nth(at).unwrap();
        let place = Place::new();
        std::fs::write(place.0.join("project/door.png"), b"\x89PNG\r\n\x1a\nblue").unwrap();
        let mut session = place.session();
        let events = turn(&place.harness(wide(), &[]), &client(service, &fake), &mut session, "What colour is the door?");
        let told: Vec<&str> = events.iter().filter_map(|event| if let HarnessEvent::Warning { message } = event { Some(message.as_str()) } else { None }).collect();
        assert!(matches!(told[..], [one] if one.contains("could not open a picture")), "{service:?} {told:?}");
        let last = fake.bodies().pop().unwrap().to_string();
        assert!(last.contains("Image door.png: it could not be opened") && !last.contains(PICTURE), "{last}");
    }
}

fn make_room(service: Service, fake: &Fake, budget: ContextBudget, before: &[Message]) -> Vec<CompactionAction> {
    let place = Place::new();
    let mut session = place.session();
    for message in before {
        session.append_message(message.clone()).unwrap();
    }
    let events = turn(&place.harness(budget, &[]), &client(service, fake), &mut session, "Read every part.");
    events.into_iter().filter_map(|event| match event {
        HarnessEvent::ContextCompacted { action, .. } => Some(action),
        _ => None,
    }).collect()
}

#[test]
fn a_shortened_conversation_goes_on_and_later_thinking_counts_again() {
    for (service, fake) in every(|| Box::new(reader(38, |_, _| None))) {
        let made = make_room(service, &fake, ContextBudget::new(24_000, 2_048, 0.8), &[]);
        assert!(made.contains(&CompactionAction::ShortenedToolResults), "{service:?} {made:?}");
        let seen = fake.seen();
        println!("{service:?}: room made {} times, thinking read again {} times, left out {} times", made.len(), seen.read_again, seen.dropped);
        assert_eq!(seen.refused, Vec::<String>::new(), "{service:?}");
        assert!(seen.read_again > 150 && seen.dropped > 0, "{} {}", seen.read_again, seen.dropped);
    }
}

#[test]
fn a_summary_takes_the_place_of_old_messages_and_the_turn_goes_on() {
    let before = [Message::user("The rules are in part 7. ".repeat(60)), Message::assistant("I will mind them. ".repeat(600), None, vec![])];
    for (service, fake) in every(|| Box::new(reader(12, |_, _| None))) {
        let made = make_room(service, &fake, ContextBudget::new(12_000, 2_048, 0.8), &before);
        assert!(made.iter().any(|action| *action != CompactionAction::ShortenedToolResults), "{service:?} {made:?}");
        let seen = fake.seen();
        assert_eq!(seen.refused, Vec::<String>::new(), "{service:?}");
        assert!(seen.read_again > 10, "{} {}", seen.read_again, seen.dropped);
    }
}

#[test]
fn a_busy_service_is_asked_again_and_a_wrong_key_is_not() {
    for (service, fake) in every(|| Box::new(reader(2, |step, _| match step {
        1 => Some(Reply::Refuses(529, "Retry-After: 0\r\n", json!({ "error": { "type": "overloaded_error", "code": "server_is_overloaded" } }))),
        2 => Some(Reply::Then(vec![], vec![json!({ "type": "error", "error": { "type": "overloaded_error" }, "code": "server_is_overloaded" })])),
        3 => Some(Reply::Says(vec![think("At last."), text("Hello.")])),
        _ => None,
    }))) {
        let place = Place::new();
        turn(&place.harness(wide(), &[]), &client(service, &fake), &mut place.session(), "Hello");
        assert_eq!(fake.seen().requests.len(), 3, "{service:?}");
    }
    let place = Place::new();
    let fake = Fake::claude(|_, _| Reply::Refuses(401, "", json!({ "error": { "type": "authentication_error", "message": "invalid x-api-key" } })));
    let error = place.harness(wide(), &[]).run_turn(&client(Service::Anthropic, &fake), &mut place.session(), "Hello",
        &mut ApprovalGate::allow_all(), &AtomicBool::new(false), &mut |_| {}).unwrap_err();
    assert_eq!((fake.seen().requests.len(), error.is_retryable()), (1, false), "{error}");
}
