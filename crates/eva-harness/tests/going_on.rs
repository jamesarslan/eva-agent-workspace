//! End-of-turn checks, repeated-step stops, and going on after a blank or cut reply.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use eva_harness::{
    ApprovalDecision, ApprovalGate, ApprovalPolicy, ContextBudget, EmptyAnswerReason, FinishReason, Harness,
    HarnessConfig, HarnessError, HarnessEvent, HarnessTuning, LastAsk, Message, Model, ModelReply, Session, StopReason,
    TokenEstimator, Tool, ToolCall, ToolContext, ToolKind, ToolOutput, ToolSpec, TurnResult, Workspace,
};
use serde_json::{json, Value};

/// A folder that is removed at the end.
struct Folder(std::path::PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!("eva-going-on-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir_all(path.join("work")).unwrap();
        Self(path)
    }

    fn work(&self) -> std::path::PathBuf {
        self.0.join("work")
    }

    /// Another place for sessions in the same folder.
    fn other(&self) -> Self {
        Self(self.0.join("other"))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Plays replies in order and keeps every request.
struct Script {
    replies: Mutex<VecDeque<Result<ModelReply, HarnessError>>>,
    requests: Mutex<Vec<(Vec<Message>, usize)>>,
}

impl Script {
    fn new(replies: Vec<ModelReply>) -> Self {
        Self::with_errors(replies.into_iter().map(Ok).collect())
    }

    fn with_errors(replies: Vec<Result<ModelReply, HarnessError>>) -> Self {
        Self { replies: Mutex::new(replies.into()), requests: Mutex::new(Vec::new()) }
    }

    fn requests(&self) -> Vec<(Vec<Message>, usize)> {
        self.requests.lock().unwrap().clone()
    }

    /// What request `index` ends with, if that is text in the place of a person.
    fn last_note(&self, index: usize) -> String {
        match self.requests()[index].0.last() {
            Some(Message::User { content, .. }) => content.to_string(),
            other => panic!("request {index} ends with {other:?}"),
        }
    }
}

impl Model for Script {
    fn complete(&self, messages: &[Message], tools: &[ToolSpec], _: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
        self.requests.lock().unwrap().push((messages.to_vec(), tools.len()));
        self.replies.lock().unwrap().pop_front().expect("a reply for every request")
    }

    fn complete_stream(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        _cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
        _on_thinking: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        self.complete(messages, tools, on_text)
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

fn cut(reply: ModelReply) -> ModelReply {
    ModelReply { finish_reason: FinishReason::Length, ..reply }
}

fn calls(name: &str, args: Value) -> ModelReply {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = format!("call_{}", NEXT.fetch_add(1, Ordering::Relaxed));
    let call = ToolCall { id, name: name.into(), arguments: args.to_string(), provider_data: None };
    ModelReply { tool_calls: vec![call], finish_reason: FinishReason::ToolCalls, ..says("") }
}

fn writes(path: &str) -> ModelReply {
    calls("write_file", json!({ "path": path, "content": "x = 1\n" }))
}

fn reads(path: &str) -> ModelReply {
    calls("read_file", json!({ "path": path }))
}

fn runs(program: &str) -> ModelReply {
    calls("run_command", json!({ "program": program }))
}

/// Stands in for the command tool, so that the tests need no program: `fail` and `grep` end with 1.
struct FakeCommand;

impl Tool for FakeCommand {
    fn name(&self) -> &str {
        "run_command"
    }
    fn description(&self) -> &str {
        "Run a command."
    }
    fn parameters_schema(&self) -> Value {
        json!({ "type": "object", "properties": { "program": { "type": "string" }, "cwd": { "type": "string" } } })
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Command
    }
    fn summarize(&self, args: &Value) -> String {
        let place = args["cwd"].as_str().map_or("run".to_string(), |folder| format!("run in {folder}"));
        format!("{place}: {} --all", args["program"].as_str().unwrap_or_default())
    }
    fn run(&self, args: Value, _ctx: &ToolContext<'_>) -> ToolOutput {
        if ["fail", "grep"].contains(&args["program"].as_str().unwrap_or_default()) {
            return ToolOutput { summary: "exit 1".into(), ..ToolOutput::err("exit status: 1\n") };
        }
        ToolOutput::ok("exit status: 0\n", "exit 0")
    }
}

/// The switches that meet in the loop.
const ALL: &[&str] = &["keep_going", "explain_printed_calls"];

fn with(switches: &[&str]) -> HarnessConfig {
    HarnessConfig {
        tuning: HarnessTuning::named(switches.iter().copied()).unwrap(),
        max_steps: 40,
        ..HarnessConfig::default()
    }
}

fn config(switch: &str) -> HarnessConfig {
    with(&[switch])
}

/// A window in which nothing has to be shortened.
fn wide() -> ContextBudget {
    ContextBudget::default().with_window(200_000)
}

fn harness(folder: &Folder, config: HarnessConfig) -> Harness {
    let mut harness = Harness::new(Workspace::new(folder.work()).unwrap(), config);
    harness.register_tool(Box::new(FakeCommand));
    harness
}

fn session(folder: &Folder) -> Session {
    Session::create(folder.0.join("sessions"), "s").unwrap()
}

fn turn(harness: &Harness, session: &mut Session, script: &Script) -> TurnResult {
    turn_with(harness, session, script, &mut ApprovalGate::allow_all())
}

fn turn_with(harness: &Harness, session: &mut Session, script: &Script, gate: &mut ApprovalGate) -> TurnResult {
    harness.run_turn(script, session, "Go", gate, &AtomicBool::new(false), &mut |_| {}).unwrap()
}

#[test]
fn steering_keeps_all_tool_results_and_continues_a_streamed_answer_in_the_same_turn() {
    let folder = Folder::new();
    let harness = harness(&folder, with(ALL));
    let mut session = session(&folder);
    let mut both = runs("first");
    both.tool_calls.extend(runs("second").tool_calls);
    let script = Script::new(vec![both, says("The first answer."), says("The revised answer.")]);
    let cancel = eva_harness::Cancel::new();
    let mut events = Vec::new();
    let mut changes = ["Check both results.", "Keep it short."].into_iter();
    let result = harness.run_message_with_steering(
        &script, &mut session, Message::user("Start"), &mut ApprovalGate::allow_all(), &cancel,
        &mut |event| events.push(event.clone()),
        &mut |session| {
            let Some(text) = changes.next() else { return Ok(false) };
            session.append_message(Message::user(text))?;
            Ok(true)
        },
    ).unwrap();
    assert_eq!(result.answer, "The revised answer.");
    assert_eq!((result.steps, result.stop_reason), (3, StopReason::Completed));
    assert_eq!(events.iter().filter(|e| matches!(e, HarnessEvent::TurnFinished { .. })).count(), 1);
    assert!(!cancel.is_stopped());
    let requests = script.requests();
    let second = &requests[1].0;
    assert!(matches!(&second[second.len() - 4..], [
        Message::Assistant { tool_calls, .. },
        Message::Tool { tool_call_id: a, is_error: false, .. },
        Message::Tool { tool_call_id: b, is_error: false, .. },
        Message::User { content, .. },
    ] if tool_calls.len() == 2 && tool_calls[0].id == *a && tool_calls[1].id == *b && content.as_str() == "Check both results."), "{second:?}");
    assert_eq!(script.last_note(2), "Keep it short.");
    assert!(requests[2].0.iter().any(|m| matches!(m, Message::Assistant {content, ..} if content.as_str() == "The first answer.")));
    assert_eq!(session.asked().map(|(_, text)| text).collect::<Vec<_>>(), ["Start", "Check both results.", "Keep it short."]);
    assert!(!session.messages().iter().any(Message::is_stopped_note));
}

#[test]
fn steering_does_not_grant_permission_or_erase_a_refusal() {
    let folder = Folder::new();
    let harness = harness(&folder, with(ALL));
    let mut session = session(&folder);
    let script = Script::new(vec![runs("first"), runs("first"), runs("second"), says("No commands ran.")]);
    let asked = Arc::new(AtomicUsize::new(0));
    let seen = asked.clone();
    let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, move |_| {
        seen.fetch_add(1, Ordering::Relaxed);
        ApprovalDecision::Deny(None)
    });
    let mut pending = Some("Continue.");
    harness.run_message_with_steering(
        &script, &mut session, Message::user("Start"), &mut gate, &AtomicBool::new(false),
        &mut |_| {}, &mut |session| {
            let Some(text) = pending.take() else { return Ok(false) };
            session.append_message(Message::user(text))?;
            Ok(true)
        },
    ).unwrap();
    assert!(pending.is_none());
    assert_eq!(asked.load(Ordering::Relaxed), 2);
    assert_eq!(session.messages().iter().filter(|m| matches!(m, Message::Tool { is_error: true, .. })).count(), 3);
}

#[test]
fn steering_leaves_a_late_message_with_the_caller_at_the_step_limit() {
    let folder = Folder::new();
    let harness = harness(&folder, HarnessConfig { max_steps: 1, ..with(ALL) });
    let mut session = session(&folder);
    let script = Script::new(vec![says("Done.")]);
    let result = harness.run_message_with_steering(
        &script, &mut session, Message::user("Start"), &mut ApprovalGate::allow_all(), &AtomicBool::new(false),
        &mut |_| {}, &mut |_| panic!("no steps left for a correction"),
    ).unwrap();
    assert_eq!(result.answer, "Done.");
}

/// One turn in a new folder.
fn play(switch: &str, script: &Script) -> TurnResult {
    let folder = Folder::new();
    turn(&harness(&folder, config(switch)), &mut session(&folder), script)
}

fn warnings(session: &Session) -> Vec<&str> {
    session
        .events()
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::Warning { message } => Some(message.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_turn_that_only_repeats_one_step_ends_and_the_model_hears_so_before() {
    let folder = Folder::new();
    let mut session = session(&folder);
    let script = Script::new([vec![runs("date"); 30], vec![says("Stuck.")]].concat());
    let result = turn(&harness(&folder, with(&[])), &mut session, &script);
    assert_eq!((result.answer.as_str(), result.stop_reason, result.steps), ("Stuck.", StopReason::NoProgress, 30));
    let requests = script.requests();
    assert_eq!(requests[30].1, 0, "no tools for the summary");
    let heard = |request: &(Vec<Message>, usize)| {
        request.0.iter().any(|m| matches!(m, Message::User { content, .. } if content.contains("last 25 steps brought nothing new")))
    };
    assert_eq!(requests.iter().position(heard), Some(25));
}

// --- last_check -----------------------------------------------------------------------------

#[test]
fn the_first_answer_stands_when_the_check_brings_nothing() {
    let broken = || HarnessError::ModelHttp { status: 400, body: "no".into() };
    for nothing in [Ok(says("")), Err(broken())] {
        let folder = Folder::new();
        let script = Script::with_errors(vec![Ok(writes("a.py")), Ok(says("I set x to 1.")), nothing]);
        let result = turn(&harness(&folder, wants_links()), &mut session(&folder), &script);
        assert_eq!((result.answer.as_str(), result.stop_reason), ("I set x to 1.", StopReason::Completed));
        assert_eq!(result.empty_reason, None);
    }
}

#[test]
fn the_first_answer_stands_when_the_check_does_not_finish() {
    let private = || HarnessError::ModelHttp { status: 400, body: "projects/demo-project was refused".into() };
    let start = || vec![Ok(writes("a.py")), Ok(says("I set x to 1.")), Ok(runs("pytest"))];
    let play = |rest: Vec<Result<ModelReply, HarnessError>>, max_tool_calls| {
        let folder = Folder::new();
        let mut session = session(&folder);
        let config = HarnessConfig { max_steps: 6, ..wants_links() };
        let harness = harness(&folder, config).with_max_tool_calls(max_tool_calls);
        let script = Script::with_errors(start().into_iter().chain(rest).collect());
        let mut gate = ApprovalGate::allow_all();
        let result = harness.run_turn(&script, &mut session, "Go", &mut gate, &AtomicBool::new(false), &mut |_| {});
        (result, warnings(&session).join("\n"))
    };
    let checks = |count: usize| -> Vec<_> { (0..count).map(|_| Ok(runs("pytest"))).collect() };
    for (what, rest, max_tool_calls) in [
        ("an error", vec![Err(private())], None),
        ("a blank reply", vec![Ok(says(""))], None),
        ("a search without a match", vec![Ok(runs("grep")), Err(private())], None),
        ("the step limit", checks(3), None),
        ("the tool-call limit", checks(3), Some(4)),
    ] {
        let (result, warnings) = play(rest, max_tool_calls);
        let result = result.unwrap_or_else(|err| panic!("{what}: {err}"));
        assert_eq!((result.answer.as_str(), result.stop_reason), ("I set x to 1.", StopReason::Completed), "{what}");
        assert!(!result.limit_reached, "{what}");
        assert!(!warnings.contains("demo-project"), "{what}: {warnings}");
    }

    // After one more change, or a check that failed, the first answer is out of date.
    for outdated in [writes("b.py"), runs("fail")] {
        let (result, _) = play(vec![Ok(outdated.clone()), Err(private())], None);
        assert!(result.is_err(), "{outdated:?}");
        for (summary, answer) in [("Not done.", "Not done."), ("", "Reached the step limit (6 steps) before finishing.")] {
            let rest = vec![Ok(runs("pytest")), Ok(runs("cat")), Ok(outdated.clone()), Ok(says(summary))];
            let result = play(rest, None).0.unwrap();
            assert!(result.answer.starts_with(answer), "{outdated:?}: {}", result.answer);
            assert_eq!(result.stop_reason, StopReason::MaxSteps, "{outdated:?}");
        }
    }
}

#[test]
fn a_saved_warning_leaves_out_what_the_provider_wrote() {
    let refused = || HarnessError::ModelHttp { status: 400, body: "projects/demo-project was refused".into() };
    let lost = || HarnessError::Model("https://example.com/projects/demo-project: refused".into());
    for (max_steps, replies, said) in [
        (1, vec![Err(refused())], "final summary at the limit: the model server returned HTTP 400"),
        (1, vec![Err(lost())], "final summary at the limit: the connection to the model failed"),
        (9, vec![Ok(says("")), Err(refused())], "plain-language answer on retry: the model server returned HTTP 400"),
    ] {
        let folder = Folder::new();
        let mut session = session(&folder);
        let script = Script::with_errors([Ok(reads("a.py"))].into_iter().chain(replies).collect());
        turn(&harness(&folder, HarnessConfig { max_steps, ..HarnessConfig::default() }), &mut session, &script);
        let saved = warnings(&session).join("\n");
        assert!(saved.contains(said) && !saved.contains("demo-project"), "{saved}");
    }
}

#[test]
fn stopping_during_the_check_keeps_the_first_answer() {
    let stopped = |text: &str| ModelReply {
        reasoning: Some("Let me see".into()),
        finish_reason: FinishReason::Cancelled,
        ..says(text)
    };
    for replies in [vec![stopped("")], vec![stopped("I will now")], vec![runs("pytest"), stopped("It")]] {
        let folder = Folder::new();
        let script = Script::new([vec![writes("a.py"), says("I set x to 1.")], replies].concat());
        let result = turn(&harness(&folder, wants_links()), &mut session(&folder), &script);
        assert_eq!((result.answer.as_str(), result.stop_reason), ("I set x to 1.", StopReason::Cancelled));
    }
    let script = Script::new(vec![cut(says("One two")), stopped("two three")]);
    assert_eq!(play("keep_going", &script).answer, "One two three");
}

#[test]
fn a_note_keeps_its_place_in_the_turn_and_is_never_saved() {
    let folder = Folder::new();
    let harness = harness(&folder, wants_links());
    let mut session = session(&folder);
    let script = Script::new(vec![writes("a.py"), says("Done."), runs("pytest"), says("Tested."), says("See https://example.com.")]);
    turn(&harness, &mut session, &script);

    let requests = script.requests();
    let note = requests[2].0.last().unwrap();
    assert_eq!(requests[3].0[..requests[2].0.len()], requests[2].0[..], "a cached beginning stays usable");
    assert!(!session.messages().contains(note));

    turn(&harness, &mut session, &script);
    assert!(!script.requests()[4].0.contains(note), "the next turn starts without it");
}

/// The caller misses a link in the answer.
fn wants_links() -> HarnessConfig {
    let ask = |answer: &str| (!answer.contains("https://")).then(|| LastAsk { warning: "Adding the sources", note: "Add links.".into() });
    HarnessConfig { last_check: Some(Arc::new(ask)), ..with(&[]) }
}

#[test]
fn the_caller_can_ask_for_one_thing_more_before_the_answer_counts() {
    let folder = Folder::new();
    let harness = harness(&folder, wants_links());
    let mut session = session(&folder);
    let script = Script::new(vec![
        says("It is so."), writes("notes.md"), says("It is still so."), says("See https://example.com."), says("Nothing."), says(""),
    ]);
    let result = turn(&harness, &mut session, &script);
    assert_eq!((script.last_note(1).as_str(), result.answer.as_str()), ("Add links.", "It is still so."), "asked once, also after more work");
    assert_eq!(warnings(&session), ["Adding the sources"]);
    assert!(session.messages().iter().all(|message| !matches!(message, Message::User { content, .. } if content == "Add links.")));

    assert_eq!(turn(&harness, &mut session, &script).answer, "See https://example.com.");
    assert_eq!(turn(&harness, &mut session, &script).answer, "Nothing.", "the first answer stays when nothing comes after it");
}

#[test]
fn the_caller_does_not_push_after_a_no() {
    let folder = Folder::new();
    let script = Script::new(vec![writes("a.md"), says("I left it.")]);
    let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, |_| ApprovalDecision::Deny(None));
    assert_eq!(turn_with(&harness(&folder, wants_links()), &mut session(&folder), &script, &mut gate).answer, "I left it.");
}

// --- repeated steps -------------------------------------------------------------------------

#[test]
fn a_long_run_with_many_failures_goes_on_until_it_succeeds() {
    // Every kind of failure that goes on for a long time: a different error each time, the same
    // error for different tries, and the same call again and again, as when a server starts slowly.
    let attempt = |n: usize| match n {
        0..=49 => calls("edit_file", json!({ "path": "a.py", "old_text": format!("no such text {n}"), "new_text": "x" })),
        50..=99 => calls("run_command", json!({ "program": "fail", "cwd": n.to_string() })),
        100..=118 => runs("fail"),
        119 => writes("a.py"),
        120..=138 => runs("fail"),
        139 => reads("a.py"),
        _ => runs(["grep", "fail"][n % 2]),
    };
    for switches in [&[][..], ALL] {
        let folder = Folder::new();
        std::fs::write(folder.work().join("a.py"), "x = 0\n").unwrap();
        let steps = (0..149).map(attempt).chain([writes("done.py"), runs("pytest"), says("Solved.")]).collect();
        let script = Script::new(steps);
        let config = HarnessConfig { max_steps: 1_000, context_budget: wide(), ..with(switches) };
        let result = turn(&harness(&folder, config), &mut session(&folder), &script);
        assert_eq!((result.answer.as_str(), result.stop_reason, result.steps), ("Solved.", StopReason::Completed, 152), "{switches:?}");
        assert!(folder.work().join("done.py").exists());
    }
}

/// Saves what it is given and says the same every time.
struct Notebook;

impl Tool for Notebook {
    fn name(&self) -> &str {
        "remember"
    }
    fn description(&self) -> &str {
        "Save a fact."
    }
    fn parameters_schema(&self) -> Value {
        json!({ "type": "object", "properties": { "fact": { "type": "integer" } } })
    }
    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }
    fn run(&self, _: Value, _: &ToolContext<'_>) -> ToolOutput {
        ToolOutput::ok("Saved.", "saved")
    }
}

#[test]
fn different_actions_with_the_same_short_answer_are_not_a_circle() {
    let folder = Folder::new();
    let mut harness = harness(&folder, with(&[]));
    harness.register_tool(Box::new(Notebook));
    let remember = |fact: usize| calls("remember", json!({ "fact": fact }));
    let script = Script::new((0..35).map(remember).chain([says("All saved.")]).collect());
    let result = turn(&harness, &mut session(&folder), &script);
    assert_eq!((result.answer.as_str(), result.stop_reason), ("All saved.", StopReason::Completed));

    let script = Script::new((0..30).map(|_| remember(1)).chain([says("Saved it once.")]).collect());
    assert_eq!(turn(&harness, &mut session(&folder.other()), &script).stop_reason, StopReason::NoProgress);
}

#[test]
fn the_summary_of_a_stopped_turn_is_asked_for_with_true_words() {
    let folder = Folder::new();
    let script = Script::new((0..30).map(|_| runs("pytest")).chain([says("Stuck.")]).collect());
    let result = turn(&harness(&folder, with(&[])), &mut session(&folder), &script);
    assert_eq!((result.stop_reason, result.steps), (StopReason::NoProgress, 30));
    let request = script.last_note(30);
    assert!(!request.contains("changed no file") && !request.contains("showed nothing new"), "{request}");
    assert!(request.contains("only plans, and errors or results you already had"), "{request}");
}

// --- keep_going -----------------------------------------------------------------------------

#[test]
fn a_blank_reply_gets_another_request_with_tools() {
    let script = Script::new(vec![reads("a.py"), says(""), writes("a.py"), says(" "), says("Done.")]);
    let result = play("keep_going", &script);

    assert_eq!((result.answer.as_str(), result.steps, result.empty_reason), ("Done.", 5, None));
    for request in [2, 4] {
        assert!(script.last_note(request).starts_with("Your last reply had no answer and no tool call."), "{}", script.last_note(request));
        assert!(script.requests()[request].1 > 0, "the tools stay");
    }

    let script = Script::new(vec![reads("a.py"), says(""), says("Done.")]);
    assert_eq!(play("no_keep_going", &script).answer, "Done.");
    assert_eq!(script.requests()[2].1, 0, "without the switch the tools are gone");
}

#[test]
fn a_fourth_blank_reply_gets_the_request_without_tools() {
    let script = Script::new(vec![reads("a.py"), says(""), says(""), says(""), says(""), says("Found it.")]);
    let result = play("keep_going", &script);
    assert_eq!((result.answer.as_str(), result.steps), ("Found it.", 6));
    let tools: Vec<bool> = script.requests().iter().map(|(_, tools)| *tools > 0).collect();
    assert_eq!(tools, [true, true, true, true, true, false]);

    // A stream that ended before it began is nothing to stop for either.
    let script = Script::new(vec![says(""), says(""), writes("a.py"), says("Done.")]);
    assert_eq!(play("keep_going", &script).answer, "Done.");

    let failing = Err(HarnessError::ModelHttp { status: 400, body: "no".into() });
    let result = play("keep_going", &Script::with_errors(vec![Ok(reads("a.py")), Ok(says("")), failing]));
    assert_eq!((result.answer.as_str(), result.empty_reason), ("", Some(EmptyAnswerReason::ToolOnlyLastStep)));
}

#[test]
fn blank_replies_are_counted_until_something_new_happens() {
    let blanks = |count: usize| vec![says(""); count];
    let script = Script::new([blanks(3), vec![reads("a.py")], blanks(3), vec![writes("a.py")], blanks(3), vec![says("Done.")]].concat());
    let result = play("keep_going", &script);
    assert_eq!((result.answer.as_str(), result.steps), ("Done.", 12));
    assert!(script.requests().iter().all(|(_, tools)| *tools > 0));

    // The same read again is no reason to start counting again.
    let script = Script::new([vec![reads("a.py")], blanks(2), vec![reads("a.py")], blanks(2), vec![says("Done.")]].concat());
    play("keep_going", &script);
    assert_eq!(script.requests().last().unwrap().1, 0, "the fourth one gets the request without tools");
}

#[test]
fn a_request_that_was_too_long_does_not_use_up_the_question_after_a_blank_reply() {
    let too_long = HarnessError::ModelHttp { status: 400, body: "maximum context length exceeded".into() };
    let script = Script::with_errors(vec![
        Ok(reads("a.py")),
        Err(too_long),
        Ok(writes("a.py")),
        Ok(says("")),
        Ok(says("Done.")),
    ]);
    assert_eq!(play("no_keep_going", &script).answer, "Done.");
}

/// llama.cpp breaks a reply off when it cannot read the call that its model wrote.
#[test]
fn a_reply_that_broke_off_is_asked_for_again() {
    let broken = || Err(HarnessError::ModelCut("The provider stopped the reply before it was complete.".into()));
    let script = || Script::with_errors(vec![Ok(writes("a.py")), broken(), broken(), Ok(says("Done."))]);
    let folder = Folder::new();
    let quick = |switch| HarnessConfig { retry_base_delay: std::time::Duration::ZERO, ..config(switch) };
    let (on, mut talk) = (script(), session(&folder));
    assert_eq!(turn(&harness(&folder, quick("keep_going")), &mut talk, &on).answer, "Done.");
    let requests = on.requests();
    assert_eq!(requests.len(), 4);
    assert!(requests[1..].iter().all(|request| request.0 == requests[1].0), "the same step, and a.py is written once");

    let (off, mut talk) = (script(), session(&folder.other()));
    let ended = harness(&folder, quick("no_keep_going"))
        .run_turn(&off, &mut talk, "Go", &mut ApprovalGate::allow_all(), &AtomicBool::new(false), &mut |_| {});
    assert!(matches!(ended, Err(HarnessError::ModelCut(_))));
    assert_eq!(off.requests().len(), 2);
}

/// A model that is told what went wrong does not write the same broken call for ever.
#[test]
fn a_reply_that_the_server_could_not_read_twice_gets_a_note() {
    let broken = || Err(HarnessError::ModelCut("The model server could not read what its model wrote.".into()));
    let script = Script::with_errors(vec![broken(), broken(), Ok(says("Done."))]);
    let (folder, quick) = (Folder::new(), std::time::Duration::ZERO);
    let mut talk = session(&folder);
    let harness = harness(&folder, HarnessConfig { retry_base_delay: quick, ..config("keep_going") });
    assert_eq!(turn(&harness, &mut talk, &script).answer, "Done.");
    assert_eq!((script.last_note(1), script.last_note(2).contains("could not be read")), ("Go".into(), true));
    assert!(!talk.messages().iter().any(|message| format!("{message:?}").contains("could not be read")), "it is not saved");
}

#[test]
fn a_model_that_thinks_its_answer_away_is_asked_with_and_without_tools_once() {
    let thought = || ModelReply { reasoning: Some("Hm.".into()), ..cut(says("")) };
    let script = Script::new(vec![thought(), thought(), says("Done.")]);
    assert_eq!(play("keep_going", &script).answer, "Done.");
    let tools: Vec<bool> = script.requests().iter().map(|request| request.1 > 0).collect();
    assert_eq!(tools, [true, true, false]);
}

#[test]
fn a_cut_answer_is_completed_and_joined() {
    let script = Script::new(vec![cut(says("One two thr")), cut(says("three four")), says("four five.")]);
    let result = play("keep_going", &script);
    assert_eq!((result.answer.as_str(), result.stop_reason), ("One two three four five.", StopReason::Completed));
    assert!(script.last_note(1).contains("cut off") && script.requests()[1].1 > 0);

    let parts = ["One", "One two", "two three", "three four", "four five", "five six"];
    let result = play("keep_going", &Script::new(parts.map(|part| cut(says(part))).to_vec()));
    assert_eq!((result.answer.as_str(), result.stop_reason), ("One two three four five six", StopReason::LengthLimit));

    let result = play("no_keep_going", &Script::new(vec![cut(says("One"))]));
    assert_eq!((result.answer.as_str(), result.stop_reason), ("One", StopReason::LengthLimit));
}

#[test]
fn an_answer_written_again_after_a_check_is_not_joined_to_the_cut_one() {
    let folder = Folder::new();
    let mut config = wants_links();
    config.tuning = config.tuning.with("keep_going").unwrap();
    let script = Script::new(vec![writes("a.py"), cut(says("I set")), says("set x."), says("Not checked: I set x.")]);
    let result = turn(&harness(&folder, config), &mut session(&folder), &script);
    assert_eq!(result.answer, "Not checked: I set x.");
}

#[test]
fn a_cut_answer_stays_when_its_rest_does_not_come() {
    for nothing in [Ok(says("")), Err(HarnessError::ModelHttp { status: 400, body: "no".into() })] {
        let result = play("keep_going", &Script::with_errors(vec![Ok(cut(says("One two"))), nothing]));
        assert_eq!((result.answer.as_str(), result.stop_reason), ("One two", StopReason::LengthLimit));
    }
}

#[test]
fn text_before_more_work_is_not_part_of_the_answer() {
    let script = Script::new(vec![cut(says("First I will")), writes("a.py"), says("Done.")]);
    assert_eq!(play("keep_going", &script).answer, "Done.");
}

#[test]
fn a_call_that_was_cut_off_never_runs() {
    let play = |switch: &str| {
        let folder = Folder::new();
        let mut session = session(&folder);
        // Some servers close the brackets of a call that was cut off.
        let script = Script::new(vec![cut(writes("a.py")), says("Done.")]);
        turn(&harness(&folder, config(switch)), &mut session, &script);
        let result = session.messages().iter().find_map(|message| match message {
            Message::Tool { content, .. } => Some(content.clone()),
            _ => None,
        });
        (folder.work().join("a.py").exists(), result.unwrap())
    };
    let (written, result) = play("keep_going");
    assert!(!written && result.contains("did not run") && result.contains("several smaller calls"), "{result}");
    assert!(play("no_keep_going").0);
}

#[test]
fn a_cut_call_to_a_tool_of_the_loop_does_not_run_either() {
    let items = |text: &str| calls("update_todo", json!({ "items": [{ "content": text, "status": "pending" }] }));
    let planned = |switch: &str| {
        let folder = Folder::new();
        let mut session = session(&folder);
        let script = Script::new(vec![cut(items("Write the first half of the rep")), says("Done.")]);
        turn(&harness(&folder, config(switch)).with_todo_tool(), &mut session, &script);
        let result = session.messages()[2].clone();
        (session.events().iter().any(|event| matches!(event, HarnessEvent::TodoUpdated { .. })), result)
    };
    let (updated, result) = planned("keep_going");
    assert!(!updated && matches!(&result, Message::Tool { content, is_error: true, .. } if content.contains("did not run")), "{result:?}");
    assert!(planned("no_keep_going").0);
}

// --- all of them together -------------------------------------------------------------------

/// A call written as text.
fn printed(program: &str) -> ModelReply {
    says(&format!("Now I run it.\n<tool_call>{{\"name\": \"run_command\", \"arguments\": {{\"program\": \"{program}\"}}}}</tool_call>"))
}

fn plans(title: &str) -> ModelReply {
    calls("update_todo", json!({ "items": [{ "title": title }] }))
}

fn text_of(message: &Message) -> &str {
    match message {
        Message::System { content }
        | Message::User { content, .. }
        | Message::Assistant { content, .. }
        | Message::Tool { content, .. } => content,
    }
}

/// Many chat templates refuse two messages of the user or two replies of the model in a row.
fn assert_sides_alternate(script: &Script) {
    for (request, _) in script.requests() {
        let side = |message: &Message| match message {
            Message::User { .. } => 1,
            Message::Assistant { .. } => 2,
            _ => 0,
        };
        assert!(!request.windows(2).any(|pair| side(&pair[0]) > 0 && side(&pair[0]) == side(&pair[1])), "{request:#?}");
    }
}

#[test]
fn all_switches_help_in_one_turn_and_leave_the_next_one_in_order() {
    let folder = Folder::new();
    let config = HarnessConfig { context_budget: wide(), tuning: HarnessTuning::named(ALL.iter().copied()).unwrap(), ..wants_links() };
    let harness = harness(&folder, config).with_todo_tool();
    let mut session = session(&folder);
    let script = Script::new(vec![
        plans("Write a.py"),
        printed("pytest"),
        says(""),
        says(""),
        writes("a.py"),
        says(""),
        cut(says("I set x")),
        says("x to 1."),
        printed("pytest"),
        runs("pytest"),
        says("I set x to 1 and the tests pass."),
        says("You are welcome. https://example.com"),
        reads("a.py"),
        says("It says x = 1. https://example.com"),
    ]);
    let result = turn(&harness, &mut session, &script);
    assert_eq!((result.answer.as_str(), result.stop_reason), ("I set x to 1 and the tests pass.", StopReason::Completed));
    assert_eq!(turn(&harness, &mut session, &script).answer, "You are welcome. https://example.com");
    assert_eq!(turn(&harness, &mut session, &script).answer, "It says x = 1. https://example.com");
    assert!(script.requests().iter().all(|(_, tools)| *tools > 0));
    assert_sides_alternate(&script);
}

#[test]
fn a_call_written_as_text_during_the_check_keeps_the_answer() {
    let start = || vec![writes("a.py"), says("I set x to 1.")];
    for (what, rest) in [
        ("then nothing", vec![printed("pytest"), says("")]),
        ("then the step limit", vec![printed("pytest"); 38]),
        ("again and again", vec![printed("pytest"); 20]),
        ("then the check", vec![printed("pytest"), runs("pytest"), says("")]),
    ] {
        let folder = Folder::new();
        let max_steps = if what == "then the step limit" { 12 } else { 40 };
        let config = HarnessConfig { max_steps, tuning: HarnessTuning::named(["explain_printed_calls"]).unwrap(), ..wants_links() };
        let result = turn(&harness(&folder, config), &mut session(&folder), &Script::new([start(), rest].concat()));
        assert_eq!((result.answer.as_str(), result.stop_reason), ("I set x to 1.", StopReason::Completed), "{what}");
    }
}

#[test]
fn an_explanation_stays_when_a_note_stands_in_the_same_place() {
    let folder = Folder::new();
    let config = HarnessConfig { max_steps: 20, context_budget: wide(), ..with(&["explain_printed_calls"]) };
    // Two noes and a third not-asked call put a note right where the explanation stands.
    let steps = vec![writes("a.py"), writes("b.py"), writes("c.py"), printed("pytest"), runs("pytest"), says("Done.")];
    let script = Script::new(steps);
    let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, |_| ApprovalDecision::Deny(None));
    turn_with(&harness(&folder, config), &mut session(&folder), &script, &mut gate);
    let note = script.last_note(4);
    assert!(note.contains("with a real tool call now") && note.contains("approval was not asked"), "{note}");
    assert_sides_alternate(&script);
}

#[test]
fn a_call_written_as_text_and_cut_off_is_explained_once_it_is_whole() {
    let folder = Folder::new();
    let script = Script::new(vec![
        cut(says("<tool_call>{\"name\": \"write_file\", \"arguments\": {\"path\": \"a.py\", ")),
        says("\"content\": \"x = 1\"}}</tool_call>"),
        writes("a.py"),
        says("Done."),
    ]);
    let config = with(&["keep_going", "explain_printed_calls"]);
    let result = turn(&harness(&folder, config), &mut session(&folder), &script);
    assert_eq!((result.answer.as_str(), result.steps), ("Done.", 4));
    assert!(script.last_note(2).starts_with("You wrote a call to write_file as text"), "{}", script.last_note(2));
    assert_sides_alternate(&script);
}

#[test]
fn a_call_written_as_text_is_no_answer_when_the_tools_are_gone() {
    let folder = Folder::new();
    let config = HarnessConfig { max_steps: 1, ..with(&["explain_printed_calls"]) };
    let script = Script::new(vec![reads("a.py"), printed("pytest")]);
    let result = turn(&harness(&folder, config), &mut session(&folder), &script);
    assert!(result.answer.starts_with("Reached the step limit"), "{}", result.answer);

    let script = Script::new(vec![reads("a.py"), says(""), printed("pytest")]);
    let result = play("explain_printed_calls", &script);
    assert_eq!((result.answer.as_str(), result.empty_reason), ("", Some(EmptyAnswerReason::ToolOnlyLastStep)));
}

#[test]
fn what_eva_adds_leaves_room_for_the_reply_and_survives_a_shorter_window() {
    // Two noes, and then a call that nobody is asked about: from there on a sentence follows.
    let refused = |rest: Vec<Result<ModelReply, HarnessError>>| -> Vec<_> {
        let start = [plans("Write three files"), writes("a.py"), writes("b.py"), writes("c.py")];
        // Some more in case a summary is asked for.
        start.into_iter().map(Ok).chain(rest).chain((0..9).map(|_| Ok(says("Nothing is written.")))).collect()
    };
    let play = |config: HarnessConfig, replies| {
        let folder = Folder::new();
        std::fs::write(folder.work().join("long.txt"), "some text\n".repeat(500)).unwrap();
        let harness = harness(&folder, config).with_todo_tool();
        let mut session = session(&folder);
        let script = Script::with_errors(replies);
        let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, |_| ApprovalDecision::Deny(None));
        turn_with(&harness, &mut session, &script, &mut gate);
        (script, harness.active_tool_specs(&session))
    };
    let asks = "did not do because approval was not asked";

    let too_long = HarnessError::ModelHttp { status: 400, body: "maximum context length exceeded".into() };
    let config = HarnessConfig { context_budget: wide(), ..with(&[]) };
    let (script, _) = play(config, refused(vec![Err(too_long)]));
    let ends = |request: &(Vec<Message>, usize)| (request.1 > 0).then(|| text_of(request.0.last().unwrap()).contains(asks));
    let ends: Vec<bool> = script.requests().iter().filter_map(ends).collect();
    assert_eq!(ends, [false, false, false, false, true, true]);

    for lines in (20..320).step_by(4) {
        let budget = ContextBudget::new(3_000, 1_400, 1.0);
        let config = HarnessConfig { context_budget: budget.clone(), ..with(ALL) };
        let read = calls("read_file", json!({ "path": "long.txt", "end_line": lines }));
        let rest = [read, printed("pytest"), says(""), cut(says("Nothing is")), says("is written.")];
        let (script, specs) = play(config, refused(rest.into_iter().map(Ok).collect()));
        for (request, tools) in script.requests() {
            let tokens = TokenEstimator::raw_estimate_request(&request, &specs[..tools]);
            assert!(tokens <= budget.usable_tokens(), "{tokens} tokens after {lines} lines");
        }
    }
}
