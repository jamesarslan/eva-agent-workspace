//! Ideas behind a switch of `HarnessTuning`, each with the switch on and off.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eva_harness::{
    ApprovalDecision, ApprovalGate, ApprovalPolicy, ApprovalRequest, ContextBudget, FinishReason, Harness,
    HarnessConfig, HarnessError, HarnessEvent, HarnessTuning, Message, Model, ModelReply, Session, StopReason,
    TokenEstimator, Tool, ToolCall, ToolContext, ToolKind, ToolOutput, ToolSecretHook, ToolSpec, TurnResult, Workspace,
};
use serde_json::{json, Value};

/// A project folder and a folder for sessions, gone when the test ends.
struct Place(PathBuf);

impl Place {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!("eva-measured-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let place = Self(std::env::temp_dir().join(name));
        std::fs::create_dir_all(place.project()).unwrap();
        place
    }

    fn project(&self) -> PathBuf {
        self.0.join("project")
    }

    fn sessions(&self) -> PathBuf {
        self.0.join("sessions")
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.project().join(name), text).unwrap();
    }

    fn session(&self, id: &str) -> Session {
        Session::create(self.sessions(), id).unwrap()
    }

    fn harness(&self, config: HarnessConfig) -> Harness {
        Harness::new(Workspace::new(self.project()).unwrap(), config)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Answers from a list and keeps what it was asked.
struct Script {
    replies: Mutex<VecDeque<Result<ModelReply, HarnessError>>>,
    requests: Mutex<Vec<Vec<Message>>>,
}

impl Script {
    fn new(replies: Vec<ModelReply>) -> Self {
        Self::with_errors(replies.into_iter().map(Ok).collect())
    }

    fn with_errors(replies: Vec<Result<ModelReply, HarnessError>>) -> Self {
        Self { replies: Mutex::new(replies.into()), requests: Mutex::default() }
    }

    fn requests(&self) -> Vec<Vec<Message>> {
        self.requests.lock().unwrap().clone()
    }

    /// The last message of each request.
    fn ends(&self) -> Vec<String> {
        self.requests().iter().map(|request| text_of(request.last().unwrap()).to_string()).collect()
    }
}

impl Model for Script {
    fn complete(
        &self,
        messages: &[Message],
        _tools: &[ToolSpec],
        _on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        self.requests.lock().unwrap().push(messages.to_vec());
        self.replies.lock().unwrap().pop_front().expect("the script has no reply left")
    }
}

fn text_of(message: &Message) -> &str {
    match message {
        Message::System { content }
        | Message::User { content, .. }
        | Message::Assistant { content, .. }
        | Message::Tool { content, .. } => content,
    }
}

fn says(text: &str) -> ModelReply {
    ModelReply {
        content: text.into(),
        reasoning: None,
        tool_calls: Vec::new(),
        finish_reason: FinishReason::Stop,
        usage: None,
        provider_data: None,
    }
}

fn calls(sent: &[(&str, &str)]) -> ModelReply {
    let tool_calls = sent
        .iter()
        .enumerate()
        .map(|(n, (name, arguments))| ToolCall {
            id: format!("c{n}"),
            name: name.to_string(),
            arguments: arguments.to_string(),
            provider_data: None,
        })
        .collect();
    ModelReply { tool_calls, finish_reason: FinishReason::ToolCalls, ..says("") }
}

fn with(names: &[&str]) -> HarnessConfig {
    let tuning = names.iter().try_fold(HarnessTuning::default(), |tuning, name| tuning.with(name)).unwrap();
    HarnessConfig {
        tuning,
        max_steps: 60,
        retry_base_delay: Duration::ZERO,
        context_budget: ContextBudget::default().with_window(200_000),
        ..HarnessConfig::default()
    }
}

fn run(harness: &Harness, model: &Script, session: &mut Session) -> (TurnResult, Vec<HarnessEvent>) {
    run_with(harness, model, session, &mut ApprovalGate::allow_all())
}

fn run_with(
    harness: &Harness,
    model: &Script,
    session: &mut Session,
    gate: &mut ApprovalGate,
) -> (TurnResult, Vec<HarnessEvent>) {
    let mut events = Vec::new();
    let stop = AtomicBool::new(false);
    let result = harness.run_turn(model, session, "Do it", gate, &stop, &mut |e| events.push(e.clone())).unwrap();
    (result, events)
}

fn results(session: &Session) -> Vec<(String, bool)> {
    session
        .messages()
        .iter()
        .filter_map(|message| match message {
            Message::Tool { content, is_error, .. } => Some((content.to_string(), *is_error)),
            _ => None,
        })
        .collect()
}

/// Takes the place of `run_command`, because no program prints the same on every computer.
struct Prints(String);

impl Tool for Prints {
    fn name(&self) -> &str {
        "run_command"
    }

    fn description(&self) -> &str {
        "Test tool that prints a fixed text."
    }

    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Command
    }

    fn run(&self, _args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let content = self.0[..self.0.len().min(ctx.output_limit)].to_string();
        let is_error = !content.starts_with("exit status: 0\n");
        ToolOutput { content, is_error, summary: "done".into(), pictures: Vec::new(), change: None }
    }
}

fn harness_that_prints(place: &Place, config: HarnessConfig, text: String) -> Harness {
    let mut harness = place.harness(config);
    harness.register_tool(Box::new(Prints(text)));
    harness
}

fn command() -> ModelReply {
    calls(&[("run_command", "{}")])
}

const CORRECTED: &str = "[eva: corrected the arguments of this call: ";

#[test]
fn a_corrected_call_is_the_one_that_is_approved_and_run() {
    let place = Place::new();
    let content = "\"5\"\r\ntrue null ```é🦊";
    let args = json!({"path": "a.txt", "old_text": "one", "new_text": content, "replace_all": "true"});
    place.write("a.txt", "one one\r\n");
    let model = Script::new(vec![calls(&[("edit_file", &json!(args.to_string()).to_string())]), says("Done.")]);
    let asked: Arc<Mutex<Vec<ApprovalRequest>>> = Arc::default();
    let seen = Arc::clone(&asked);
    let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, move |request: &ApprovalRequest| {
        seen.lock().unwrap().push(request.clone());
        ApprovalDecision::Allow
    });
    let mut session = place.session("s");
    run_with(&place.harness(with(&["repair_arguments"])), &model, &mut session, &mut gate);

    let mut wanted = args.clone();
    wanted["replace_all"] = json!(true);
    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].arguments, wanted, "the person sees what runs");
    assert_eq!(std::fs::read_to_string(place.project().join("a.txt")).unwrap(), format!("{content} {content}\r\n"));
    let (result, failed) = &results(&session)[0];
    assert!(!failed && result.starts_with("Edited a.txt"), "{result}");
    assert!(result.ends_with(&format!(
        "{CORRECTED}the arguments are a JSON object, not text; replace_all is true, not text. Send them like this next time.]\n"
    )), "{result}");
}

#[test]
fn without_the_switch_the_same_calls_are_answered_as_before() {
    let place = Place::new();
    place.write("a.txt", "one\ntwo\n");
    let sent = r#"{"path": "a.txt", "start_line": "2"}"#;
    let model = Script::new(vec![calls(&[("read_file", sent)]), says("Done.")]);
    let mut session = place.session("s");
    run(&place.harness(with(&[])), &model, &mut session);
    let (result, failed) = &results(&session)[0];
    assert!(*failed && result.starts_with("Invalid arguments for read_file: field 'start_line': expected integer, got string"));
}

#[test]
fn an_ordinary_turn_sends_the_same_requests_with_switches_on_and_off() {
    let place = Place::new();
    place.write("a.txt", "one\ntwo\n");
    let requests = |names: &[&str], id: &str| {
        let model = Script::new(vec![
            calls(&[("read_file", r#"{ "path":"a.txt" }"#), ("read_file", r#"{"file": "a.txt"}"#)]),
            calls(&[("run_command", r#"{"program": "echo", "args": "hello"}"#)]),
            says("Done."),
        ]);
        run(&place.harness(with(names)), &model, &mut place.session(id));
        model.requests()
    };
    let all = ["repair_arguments", "explain_printed_calls"];
    assert_eq!(requests(&all, "on"), requests(&[], "off"));
}

#[test]
fn a_call_cut_off_at_the_output_limit_is_not_corrected() {
    let place = Place::new();
    place.write("a.txt", "one\ntwo\n");
    let cut = ModelReply {
        finish_reason: FinishReason::Length,
        ..calls(&[("read_file", r#"{"path": "a.txt", "start_line": "2"}"#)])
    };
    let mut session = place.session("s");
    run(&place.harness(with(&["repair_arguments"])), &Script::new(vec![cut, says("Done.")]), &mut session);
    assert!(results(&session)[0].1);
}

#[test]
fn calls_the_harness_answers_itself_are_corrected_too() {
    let place = Place::new();
    let config = HarnessConfig {
        prompt_size: Some(eva_harness::PromptSize::Compact),
        hide_tools_when_small: true,
        ..with(&["repair_arguments"])
    };
    let harness = place.harness(config).with_todo_tool();
    let plan = json!({"items": "[{\"title\": \"Look\"}]"}).to_string();
    let model = Script::new(vec![
        calls(&[("load_tools", r#"{"names": "write_file"}"#), ("update_todo", &plan)]),
        says("Done."),
    ]);
    let mut session = place.session("s");
    let (_, events) = run(&harness, &model, &mut session);
    let results = results(&session);
    assert!(results.iter().all(|(text, failed)| !failed && text.contains(CORRECTED)), "{results:?}");
    assert!(session.loaded_tools().contains("write_file"));
    assert!(events.iter().any(|e| matches!(e, HarnessEvent::TodoUpdated { items } if items[0].title == "Look")));
}

#[test]
fn a_corrected_call_that_is_repeated_is_still_noticed() {
    let place = Place::new();
    place.write("a.txt", "needle\n");
    let sent = r#"{"query": "needle", "max_matches": "5"}"#;
    let call = || calls(&[("search_files", sent)]);
    let model = Script::new(vec![call(), call(), call(), says("Done.")]);
    let mut session = place.session("s");
    let (result, _) = run(&place.harness(with(&["repair_arguments"])), &model, &mut session);
    assert_eq!(result.repeated_reads, 2);
    let third = &results(&session)[2].0;
    assert!(third.starts_with("You already have this search result from step 2"), "{third}");
}

#[test]
fn a_corrected_numbered_read_is_remembered_in_the_next_turn() {
    let as_text = json!(r#"{"path": "a.txt", "numbered": true}"#).to_string();
    for sent in [r#"{"path": "a.txt", "numbered": true}"#, r#"{"path": "a.txt", "numbered": "true"}"#, &as_text] {
        let place = Place::new();
        place.write("a.txt", "one\ntwo\n");
        let harness = place.harness(with(&["repair_arguments"]));
        let mut session = place.session("s");
        run(&harness, &Script::new(vec![calls(&[("read_file", sent)]), says("Done.")]), &mut session);
        let shown = results(&session)[0].0.clone();
        let copied: Vec<&str> = shown.lines().take(2).collect();
        assert!(copied[0].contains("1") && copied[0].ends_with("one"), "{shown}");

        let mut session = Session::load(place.sessions(), "s").unwrap();
        let write = json!({"path": "b.txt", "content": copied.join("\n")}).to_string();
        run(&harness, &Script::new(vec![calls(&[("write_file", &write)]), says("Done.")]), &mut session);
        assert_eq!(std::fs::read_to_string(place.project().join("b.txt")).unwrap(), "one\ntwo", "{sent}");
    }
}

#[test]
fn what_eva_adds_to_a_result_is_not_written_into_a_file() {
    let place = Place::new();
    place.write("a.txt", "one\n");
    let harness = place.harness(with(&["repair_arguments"]));
    let read = calls(&[("read_file", r#"{"path": "a.txt", "start_line": "1"}"#)]);
    let model = Script::new(vec![read, says("Done.")]);
    let mut session = place.session("s");
    run(&harness, &model, &mut session);
    let seen = model.ends().pop().unwrap();
    assert!(seen.contains("corrected the arguments"), "{seen}");

    let write = json!({"path": "b.txt", "content": seen}).to_string();
    run(&harness, &Script::new(vec![calls(&[("write_file", &write)]), says("Done.")]), &mut session);
    assert_eq!(std::fs::read_to_string(place.project().join("b.txt")).unwrap().trim_end(), "one");
}

#[test]
fn the_explanation_leaves_the_room_for_the_reply_alone() {
    for bytes in (1_000..6_000).step_by(100) {
        let place = Place::new();
        place.write("a.txt", &"some text\n".repeat(bytes / 10));
        place.write("b.txt", &"more text\n".repeat(bytes / 10));
        let budget = ContextBudget::new(3_000, 600, 0.8);
        let config = HarnessConfig { context_budget: budget.clone(), ..with(&["explain_printed_calls"]) };
        let harness = place.harness(config);
        let both = calls(&[("read_file", r#"{"path": "a.txt"}"#), ("read_file", r#"{"path": "b.txt"}"#)]);
        for (id, read) in [("one", read_a()), ("two", both)] {
            // One more answer in case a summary is asked for.
            let model = Script::new(vec![read, says(PRINTED), says("Done."), says("Done.")]);
            let mut session = place.session(id);
            run(&harness, &model, &mut session);
            let specs = harness.active_tool_specs(&session);
            for request in model.requests() {
                let tokens = TokenEstimator::raw_estimate_request(&request, &specs);
                assert!(tokens <= budget.usable_tokens(), "{tokens} tokens after reading {id} of {bytes} bytes");
            }
        }
    }
}

const PRINTED: &str = "I will look.\n<tool_call>\n{\"name\": \"read_file\", \"arguments\": {\"path\": \"a.txt\"}}\n</tool_call>";

const PRINTED_NOTE: &str = "You wrote a call to read_file as text, so it did not run. Call read_file with a real tool call now. If you only wanted to show that text to the user, send it again with a sentence after it.";

fn read_a() -> ModelReply {
    calls(&[("read_file", r#"{"path": "a.txt"}"#)])
}

/// Many chat templates refuse a request with two replies of the model in a row.
fn assert_no_two_replies_in_a_row(requests: &[Vec<Message>]) {
    for request in requests {
        let reply = |message: &Message| matches!(message, Message::Assistant { .. });
        assert!(!request.windows(2).any(|pair| reply(&pair[0]) && reply(&pair[1])), "{request:#?}");
    }
}

#[test]
fn a_printed_call_is_explained_and_the_real_one_runs() {
    let place = Place::new();
    place.write("a.txt", "9142\n");
    let harness = place.harness(with(&["explain_printed_calls"]));
    let model = Script::new(vec![says(PRINTED), read_a(), says("It is 9142.")]);
    let mut session = place.session("s");
    let (result, events) = run(&harness, &model, &mut session);
    assert_eq!((result.answer.as_str(), result.stop_reason), ("It is 9142.", StopReason::Completed));
    assert!(events.iter().any(|e| matches!(e, HarnessEvent::Warning { message } if message.contains("did not run"))));
    let requests = model.requests();
    let explained = [Message::user("Do it"), Message::assistant(PRINTED, None, vec![]), Message::user(PRINTED_NOTE)];
    assert_eq!(requests[1], explained);
    assert_eq!((&requests[2][..3], requests[2].len()), (&explained[..], 5));
    assert!(session.messages().iter().all(|m| text_of(m) != PRINTED_NOTE), "the person did not say it");

    // The next turn of the reloaded session, too.
    let mut session = Session::load(place.sessions(), "s").unwrap();
    let model = Script::new(vec![says("Yes.")]);
    run(&harness, &model, &mut session);
    assert_eq!(model.requests()[0][..3], explained);
    assert_no_two_replies_in_a_row(&requests);
    assert_no_two_replies_in_a_row(&model.requests());
}

#[test]
fn only_twenty_printed_calls_in_a_row_end_the_turn_with_what_to_check() {
    let place = Place::new();
    place.write("a.txt", "9142\n");
    let harness = place.harness(with(&["explain_printed_calls"]));
    let printed = |count: usize| vec![says(PRINTED); count];

    let model = Script::new([printed(19), vec![read_a()], printed(19), vec![says("It is 9142.")]].concat());
    assert_eq!(run(&harness, &model, &mut place.session("late")).0.answer, "It is 9142.");
    assert_no_two_replies_in_a_row(&model.requests());

    let mut session = place.session("s");
    let (result, events) = run(&harness, &Script::new(printed(20)), &mut session);
    assert_eq!((result.stop_reason, result.steps), (StopReason::Completed, 20));
    assert!(result.answer.contains("20 times in a row") && result.answer.contains("--jinja"), "{}", result.answer);
    let notes: Vec<bool> = events
        .iter()
        .filter_map(|e| match e {
            HarnessEvent::Warning { message } => Some(message.contains("--jinja")),
            _ => None,
        })
        .collect();
    assert_eq!((notes.len(), &notes[..3], notes[19]), (20, &[false, true, false][..], true), "the person knows early");
    assert!(events.contains(&HarnessEvent::Warning { message: result.answer.clone() }));
    assert!(results(&session).is_empty());
    assert_eq!(text_of(session.messages().last().unwrap()), PRINTED);

    // Real calls ran before these, so the server is not to blame.
    let model = Script::new([vec![read_a()], printed(20)].concat());
    let (result, _) = run(&harness, &model, &mut session);
    assert!(result.answer.contains("did not run") && !result.answer.contains("server"), "{}", result.answer);
    assert_no_two_replies_in_a_row(&model.requests());
    // One for each printed call that the model went on from, and none before what the person said.
    let last = model.requests().pop().unwrap();
    assert_eq!(last.iter().filter(|message| text_of(message) == PRINTED_NOTE).count(), 19 + 19);
}

#[test]
fn a_model_that_prints_a_call_now_and_then_may_go_on() {
    let place = Place::new();
    place.write("a.txt", "9142\n");
    let model = Script::new(vec![says(PRINTED), read_a(), says(PRINTED), read_a(), says("It is 9142.")]);
    let (result, _) = run(&place.harness(with(&["explain_printed_calls"])), &model, &mut place.session("s"));
    assert_eq!((result.answer.as_str(), result.steps), ("It is 9142.", 5));
    let notes = |request: &Vec<Message>| request.iter().filter(|m| text_of(m) == PRINTED_NOTE).count();
    assert_eq!(model.requests().iter().map(notes).collect::<Vec<_>>(), [0, 1, 1, 2, 2]);
    assert_no_two_replies_in_a_row(&model.requests());
}

#[test]
fn a_model_without_tools_is_not_told_to_call_one() {
    let place = Place::new();
    let config = HarnessConfig { max_steps: 1, ..with(&["explain_printed_calls"]) };
    let model = Script::new(vec![says(PRINTED), says("Nothing is done.")]);
    let (result, _) = run(&place.harness(config), &model, &mut place.session("s"));
    assert_eq!(result.answer, "Nothing is done.");
    let requests = model.requests();
    assert!(requests[1].iter().all(|m| text_of(m) != PRINTED_NOTE), "{:?}", requests[1]);
    assert_no_two_replies_in_a_row(&requests);
}

#[test]
fn a_printed_call_is_never_the_answer_at_the_step_limit() {
    let place = Place::new();
    let config = HarnessConfig { max_steps: 1, ..with(&["explain_printed_calls"]) };
    let model = Script::new(vec![says(PRINTED), says("")]);
    let (result, _) = run(&place.harness(config), &model, &mut place.session("s"));
    assert!(result.answer.starts_with("Reached the step limit"), "{}", result.answer);
}

#[test]
fn the_explanation_stays_in_a_request_that_was_too_long() {
    let place = Place::new();
    let too_long = HarnessError::ModelHttp { status: 400, body: "maximum context length exceeded".into() };
    let model = Script::with_errors(vec![Ok(says(PRINTED)), Err(too_long), Ok(says("I cannot."))]);
    run(&place.harness(with(&["explain_printed_calls"])), &model, &mut place.session("s"));
    assert_eq!(model.ends()[1..], [PRINTED_NOTE, PRINTED_NOTE]);
}

#[test]
fn an_example_of_a_call_and_a_model_without_the_switch_are_left_alone() {
    let place = Place::new();
    let example = "```json\n{\"name\": \"read_file\", \"arguments\": {\"path\": \"a.txt\"}}\n```\nThat is how a call looks.";
    for (id, names, reply) in [("on", &["explain_printed_calls"][..], example), ("off", &[][..], PRINTED)] {
        let model = Script::new(vec![says(reply)]);
        let mut session = place.session(id);
        let (result, _) = run(&place.harness(with(names)), &model, &mut session);
        assert_eq!((result.answer.as_str(), result.steps), (reply, 1));
    }
}

/// 3,002 lines: the exit status, `line 1` to `line 3000` and the end.
fn long_output(status: &str, end: &str) -> String {
    let lines: String = (1..=3000).map(|n| format!("line {n}\n")).collect();
    format!("exit status: {status}\n{lines}{end}")
}

fn handle_in(text: &str) -> String {
    text.split_once("path \"").unwrap().1.split_once('"').unwrap().0.to_string()
}

#[test]
fn long_command_output_is_shortened_and_the_rest_can_be_read() {
    let place = Place::new();
    let harness = harness_that_prints(&place, with(&[]), long_output("0", "needle\n"));
    let mut session = place.session("s");
    run(&harness, &Script::new(vec![command(), says("Done.")]), &mut session);
    let short = results(&session)[0].0.clone();
    assert!(short.len() < 16 * 1024 + 200, "{}", short.len());
    assert!(short.starts_with("exit status: 0\nline 1\n") && short.trim_end().ends_with("line 3000\nneedle"), "{short}");
    let handle = handle_in(&short);
    assert_eq!(handle, "output:2");
    let missing: usize = short.split_once("(lines ").unwrap().1.split_once('-').unwrap().0.parse().unwrap();

    // Also after the session was opened again.
    let mut session = Session::load(place.sessions(), "s").unwrap();
    let read = |from: usize, to: usize| json!({"path": handle, "start_line": from, "end_line": to}).to_string();
    let model = Script::new(vec![calls(&[("read_file", &read(missing, missing + 1))]), says("Done.")]);
    run(&harness, &model, &mut session);
    let (text, failed) = &results(&session)[1];
    // The exit status is the first line of the kept text.
    let (one, two) = (missing - 1, missing);
    assert_eq!((text.as_str(), *failed), (format!("line {one}\nline {two}\n[eva: lines {missing}-{} of 3002]\n", missing + 1).as_str(), false));

    let mut other = place.session("other");
    run(&harness, &Script::new(vec![calls(&[("read_file", &read(1, 2))]), says("Done.")]), &mut other);
    let (text, failed) = &results(&other)[0];
    assert!(*failed && text.starts_with("output:2 is not kept in this session. Run the command again"), "{text}");
    assert_eq!(std::fs::read_dir(place.project()).unwrap().count(), 0, "nothing is written to the project");
}

#[test]
fn output_is_shown_up_to_its_limit_and_the_rest_can_be_read() {
    let place = Place::new();
    let model = Script::new(vec![
        calls(&[("run_command", "{}"), ("read_file", r#"{"path": "output:2"}"#)]),
        says("Done."),
    ]);
    let mut session = place.session("s");
    let text = long_output("0", "needle\n");
    run(&harness_that_prints(&place, with(&[]), text.clone()), &model, &mut session);
    let results = results(&session);
    assert!((12 * 1024..16 * 1024).contains(&results[0].0.len()), "{}", results[0].0.len());
    assert_eq!(handle_in(&results[0].0), "output:2");
    assert!(results[1].0.starts_with("exit status: 0\nline 1\n"), "{}", results[1].0);
    let kept = std::fs::read_to_string(place.sessions().join("s.outputs/2.txt")).unwrap();
    assert_eq!(kept, text);
}

#[test]
fn a_diff_gets_more_room_and_says_which_files_are_missing() {
    let place = Place::new();
    let file = |name: &str| format!("diff --git a/{name} b/{name}\n{}", "+one more line of the change\n".repeat(700));
    let diff = |files: &[&str]| format!("exit status: 0\n{}", files.iter().map(|name| file(name)).collect::<String>());
    let shown = |id: &str, text: String| {
        let mut session = place.session(id);
        run(&harness_that_prints(&place, with(&[]), text), &Script::new(vec![command(), says("Done.")]), &mut session);
        results(&session)[0].0.clone()
    };
    let two = diff(&["a.rs", "b.rs"]);
    assert_eq!(shown("two", two.clone()), two, "{} bytes", two.len());
    let four = shown("four", diff(&["a.rs", "b.rs", "c.rs", "d.rs"]));
    let named = four.split_once("[eva: in those lines: ").unwrap().1.split_once("]\n").unwrap().0;
    assert!(named.starts_with("a.rs (lines ") && named.contains(", b.rs (lines 703-1403), c.rs (lines "), "{named}");
}

#[test]
fn a_long_failure_shows_its_end_and_a_repeat_is_still_noticed() {
    let place = Place::new();
    let model = Script::new(vec![command(), command(), command(), says("Done.")]);
    let mut session = place.session("s");
    let text = long_output("1", "[stderr]\nthe reason\n");
    let (result, _) = run(&harness_that_prints(&place, with(&[]), text), &model, &mut session);
    let results = results(&session);
    let notice = "This exact call already failed the same way";
    assert!(results[0].0.starts_with("exit status: 1\n") && results[0].0.ends_with("[stderr]\nthe reason\n"), "{}", results[0].0);
    assert!(results[1].0.contains("the reason\n") && results[1].0.lines().last().unwrap().starts_with(notice));
    assert_ne!(handle_in(&results[0].0), handle_in(&results[1].0));
    assert!(results[2].0.starts_with(notice), "the third time it does not run");
    assert_eq!(result.repeated_failures, 2);
    let kept = std::fs::read_to_string(place.sessions().join("s.outputs/4.txt")).unwrap();
    assert!(kept.trim_end().ends_with("the reason"), "the notice is not part of the output");
}

#[test]
fn reading_the_same_kept_lines_again_is_noticed() {
    let place = Place::new();
    let harness = harness_that_prints(&place, with(&[]), long_output("0", ""));
    let read = |line: usize| calls(&[("read_file", &json!({"path": "output:2", "start_line": line, "end_line": line}).to_string())]);
    let model = Script::new(vec![command(), read(900), read(900), read(900), read(901), says("Done.")]);
    let mut session = place.session("s");
    let (result, _) = run(&harness, &model, &mut session);
    let results = results(&session);
    assert!(results[2].0.starts_with("line 899\n") && results[2].0.contains("[note: unchanged since step 2]"), "{}", results[2].0);
    assert_eq!(results[3].0, "You already have output:2 from step 3 and it has not changed; answer now or do a different step.");
    assert!(results[4].0.starts_with("line 900\n"), "{}", results[4].0);
    assert_eq!(result.repeated_reads, 2);
}

#[test]
fn every_part_of_a_very_long_line_can_be_read() {
    let place = Place::new();
    let line = format!("{}needle{}", "é🦊".repeat(5_000), "x".repeat(30_000));
    let harness = harness_that_prints(&place, with(&[]), format!("exit status: 0\n{line}\nlast\n"));
    let mut session = place.session("s");
    run(&harness, &Script::new(vec![command(), says("Done.")]), &mut session);
    let short = results(&session)[0].0.clone();
    let note = short.lines().find(|line| line.starts_with("[eva: ")).unwrap();
    assert!(note.ends_with("start_line and end_line to see them; long lines are broken up]"), "{note}");
    let total: usize = note.split_once(" of ").unwrap().1.split_once(')').unwrap().0.parse().unwrap();

    let parts = (2..total).map(|at| {
        let args = json!({"path": handle_in(&short), "start_line": at, "end_line": at}).to_string();
        run(&harness, &Script::new(vec![calls(&[("read_file", &args)]), says("Done.")]), &mut session);
        let part = results(&session).pop().unwrap().0;
        part.strip_suffix(&format!("\n[eva: lines {at}-{at} of {total}]\n")).unwrap().to_string()
    });
    assert_eq!(parts.collect::<String>(), line);
}

/// Windows does not allow a colon in a file name.
#[cfg(unix)]
#[test]
fn a_project_file_with_such_a_name_can_still_be_read() {
    let place = Place::new();
    place.write("output:7", "mine\n");
    let mut session = place.session("s");
    let model = Script::new(vec![calls(&[("read_file", r#"{"path": "output:7"}"#)]), says("Done.")]);
    run(&place.harness(with(&[])), &model, &mut session);
    assert!(results(&session)[0].0.starts_with("mine\n"), "{:?}", results(&session));
}

struct HideSecret;

impl ToolSecretHook for HideSecret {
    fn restore_args(&self, _tool: &str, args: Value) -> Value {
        args
    }

    fn scrub_output(&self, text: &str) -> String {
        text.replace("line 1500\n", "[hidden]\n")
    }
}

#[test]
fn only_filtered_output_is_kept() {
    let place = Place::new();
    let config = HarnessConfig { secret_hook: Some(Arc::new(HideSecret)), ..with(&[]) };
    let mut session = place.session("s");
    let harness = harness_that_prints(&place, config, long_output("0", ""));
    run(&harness, &Script::new(vec![command(), says("Done.")]), &mut session);
    let kept = std::fs::read_to_string(place.sessions().join("s.outputs/2.txt")).unwrap();
    assert!(kept.contains("line 1499\n[hidden]\nline 1501\n"));
}

#[test]
fn output_is_not_kept_for_a_model_that_cannot_read_files() {
    let place = Place::new();
    let tools: Vec<Box<dyn Tool>> = vec![Box::new(Prints(long_output("0", "")))];
    let harness = Harness::with_tools(Workspace::new(place.project()).unwrap(), tools, with(&[]));
    let mut session = place.session("s");
    run(&harness, &Script::new(vec![command(), says("Done.")]), &mut session);
    let text = &results(&session)[0].0;
    assert!(text.contains("bytes left out here (lines ") && !text.contains("read_file"), "{text}");
    assert!(!folder_exists(&place.sessions()));
}

fn folder_exists(sessions: &Path) -> bool {
    std::fs::read_dir(sessions).unwrap().flatten().any(|entry| entry.path().is_dir())
}
