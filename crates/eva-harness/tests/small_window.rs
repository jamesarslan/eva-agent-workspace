//! What a small window gets in place of the whole system prompt and all tools.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

use eva_harness::{
    default_tools, ApprovalGate, ContextBudget, FinishReason, Harness, HarnessConfig, HarnessError, HarnessTuning, Message, Model,
    ModelReply, Session, SmallWindow, Tool, ToolCall, ToolContext, ToolKind, ToolOutput, ToolSpec, WaitingTools, Workspace,
};
use serde_json::{json, Value};

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let folder = Self(std::env::temp_dir().join(format!("eva-small-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))));
        std::fs::create_dir_all(folder.0.join("demo-repo")).unwrap();
        folder
    }

    fn harness(&self, tools: Vec<Box<dyn Tool>>, window: usize) -> Harness {
        let waiting = |tools: &[&str], purpose: &str, guide: &str| WaitingTools {
            tools: tools.iter().map(|tool| tool.to_string()).collect(),
            purpose: purpose.into(),
            guide: guide.into(),
        };
        let config = HarnessConfig {
            context_budget: ContextBudget::default().with_window(window),
            tuning: HarnessTuning::everywhere(),
            system_prompt: Some("The whole prompt.".into()),
            small_window: Some(SmallWindow {
                system_prompt: "The short prompt.".into(),
                tools: vec!["read_file".into(), "ask_user".into()],
                waiting: vec![
                    waiting(&["set_up", "show_setup"], "routines and agents", "How to set up a routine."),
                    waiting(&["not_here"], "nothing", "Never said."),
                ],
            }),
            ..HarnessConfig::default()
        };
        Harness::with_tools(Workspace::new(self.0.join("demo-repo")).unwrap(), tools, config)
    }

    fn session(&self) -> Session {
        Session::create(self.0.join("sessions"), "talk").unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Other(&'static str, &'static str);

impl Tool for Other {
    fn name(&self) -> &str {
        self.0
    }
    fn description(&self) -> &str {
        self.1
    }
    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {"names": {"type": "array", "items": {"type": "string"}}}})
    }
    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }
    fn run(&self, _: Value, _: &ToolContext<'_>) -> ToolOutput {
        ToolOutput::ok(format!("{} ran", self.0), "ran")
    }
}

fn tools(own_load_tools: bool) -> Vec<Box<dyn Tool>> {
    let mut tools: Vec<Box<dyn Tool>> = default_tools();
    tools.retain(|tool| tool.name() == "read_file");
    tools.push(Box::new(Other("set_up", "Prepare a routine.")));
    tools.push(Box::new(Other("show_setup", "Show the routines.")));
    tools.push(Box::new(Other("check_eva", "Check Eva.")));
    if own_load_tools {
        tools.push(Box::new(Other("load_tools", "Load the tools of an app.")));
    }
    tools
}

type Request = (String, Vec<ToolSpec>);

/// Answers from a list and keeps what it was sent: the system prompt, the tools and all text.
struct Script {
    replies: Mutex<Vec<Vec<(&'static str, Value)>>>,
    seen: Mutex<Vec<Request>>,
    texts: Mutex<Vec<String>>,
}

impl Script {
    /// Each step is the calls of one reply. After the last one it answers with text.
    fn of(steps: &[(&'static str, Value)]) -> Self {
        let replies = std::iter::once(Vec::new()).chain(steps.iter().rev().map(|step| vec![step.clone()])).collect();
        Self { replies: Mutex::new(replies), seen: Mutex::default(), texts: Mutex::default() }
    }

    fn names(&self, request: usize) -> Vec<String> {
        self.seen.lock().unwrap()[request].1.iter().map(|spec| spec.name.clone()).collect()
    }

    fn prompt(&self, request: usize) -> String {
        self.seen.lock().unwrap()[request].0.clone()
    }

    fn load_text(&self, request: usize) -> String {
        self.seen.lock().unwrap()[request].1.iter().find(|spec| spec.name == "load_tools").unwrap().description.clone()
    }
}

impl Model for Script {
    fn complete(&self, messages: &[Message], tools: &[ToolSpec], _: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
        let Some(Message::System { content }) = messages.first() else { panic!("no system prompt") };
        let mut seen = self.seen.lock().unwrap();
        seen.push((content.to_string(), tools.to_vec()));
        self.texts.lock().unwrap().push(serde_json::to_string(messages).unwrap());
        let calls = self.replies.lock().unwrap().pop().unwrap_or_default();
        Ok(ModelReply {
            content: if calls.is_empty() { "Done.".into() } else { String::new() },
            reasoning: None,
            finish_reason: if calls.is_empty() { FinishReason::Stop } else { FinishReason::ToolCalls },
            tool_calls: calls
                .iter()
                .map(|(name, args)| ToolCall {
                    id: format!("c{}_{name}", seen.len()),
                    name: (*name).into(),
                    arguments: args.to_string(),
                    provider_data: None,
                })
                .collect(),
            usage: None,
            provider_data: None,
        })
    }
}

fn say(harness: &Harness, session: &mut Session, steps: &[(&'static str, Value)]) -> Script {
    let script = Script::of(steps);
    harness
        .run_turn(&script, session, "Go on", &mut ApprovalGate::allow_all(), &AtomicBool::new(false), &mut |_| {})
        .unwrap();
    script
}

fn last_answer(session: &Session) -> String {
    let answers = session.messages().iter().rev();
    answers.filter_map(|m| if let Message::Tool { content, .. } = m { Some(content.to_string()) } else { None }).next().unwrap()
}

#[test]
fn only_a_small_window_gets_the_short_form_and_the_session_keeps_the_whole_prompt() {
    let folder = Folder::new();
    let mut session = folder.session();
    let small = say(&folder.harness(tools(false), 8_192), &mut session, &[]);
    assert_eq!(small.prompt(0), "The short prompt.");
    assert_eq!(small.names(0), ["read_file", "load_tools"]);
    assert_eq!(small.load_text(0), "Get more tools for your next step, by name:\nset_up, show_setup: routines and agents\ncheck_eva");
    assert_eq!(session.messages()[0], Message::system("The whole prompt."));

    // The same chat, now with a model that has room.
    let large = say(&folder.harness(tools(false), 32_768), &mut session, &[]);
    assert_eq!(large.prompt(0), "The whole prompt.");
    assert_eq!(large.names(0), ["read_file", "set_up", "show_setup", "check_eva"]);
}

#[test]
fn the_words_about_a_tool_come_with_it_and_both_leave_when_they_are_not_needed() {
    let folder = Folder::new();
    let harness = folder.harness(tools(false), 8_192);
    let mut session = folder.session();
    let first = say(&harness, &mut session, &[("load_tools", json!({"names": ["set_up"]})), ("set_up", json!({}))]);
    assert_eq!(first.prompt(1), "The short prompt.\n\nHow to set up a routine.");
    assert_eq!(first.names(1), ["read_file", "set_up", "load_tools"]);
    assert!(first.load_text(1).contains("\nshow_setup: routines and agents"), "{}", first.load_text(1));

    // The next message may still be about it. The one after that is about something else.
    let next = say(&harness, &mut session, &[]);
    assert!(next.names(0).contains(&"set_up".into()) && next.prompt(0).contains("How to"), "{:?}", next.names(0));
    let later = say(&harness, &mut session, &[("load_tools", json!({"names": ["set_up"]}))]);
    assert_eq!((later.prompt(0).as_str(), later.names(0)), ("The short prompt.", vec!["read_file".to_string(), "load_tools".into()]));
    // It comes back the same way.
    assert!(later.names(1).contains(&"set_up".into()), "{:?}", later.names(1));
}

#[test]
fn a_waiting_tool_that_is_called_at_once_runs() {
    let folder = Folder::new();
    let mut session = folder.session();
    say(&folder.harness(tools(false), 8_192), &mut session, &[("check_eva", json!({}))]);
    assert_eq!(last_answer(&session), "check_eva ran");
}

#[test]
fn a_caller_with_its_own_load_tools_shares_the_name() {
    let folder = Folder::new();
    let harness = folder.harness(tools(true), 8_192);
    let mut session = folder.session();
    let script = say(&harness, &mut session, &[("load_tools", json!({"names": ["demo-app"]})), ("load_tools", json!({"names": ["set_up", "demo-app"]}))]);
    assert_eq!(script.names(0), ["read_file", "load_tools"]);
    let text = script.load_text(0);
    assert!(text.starts_with("Load the tools of an app.") && text.contains("set_up, show_setup: routines and agents"), "{text}");
    let answers: Vec<&Message> = session.messages().iter().filter(|m| matches!(m, Message::Tool { .. })).collect();
    assert!(matches!(answers[0], Message::Tool { content, .. } if content == "load_tools ran"), "{answers:?}");
    let last = last_answer(&session);
    assert!(last.contains("Loaded tools (available from the next step): set_up.") && last.contains("An app needs a call of its own."), "{last}");
    assert!(script.names(2).contains(&"set_up".into()));
}

#[test]
fn a_summary_has_a_length_only_where_the_window_is_smallest() {
    for window in [8_192, 16_384, 32_768] {
        let folder = Folder::new();
        let harness = folder.harness(tools(false), window);
        let mut session = folder.session();
        session.append_message(Message::system("The whole prompt.")).unwrap();
        for turn in 0..window / 160 {
            session.append_message(Message::user(format!("Question {turn}: {}", "what about bread ".repeat(20)))).unwrap();
            session.append_message(Message::assistant("It is baked on Friday. ".repeat(15), None, Vec::new())).unwrap();
        }
        let script = say(&harness, &mut session, &[]);
        let texts = script.texts.lock().unwrap();
        let summary = texts.iter().find(|text| text.contains("factual summary")).expect("a summary was asked for");
        assert_eq!(summary.contains("At most 200 words"), window == 8_192);
        // The answer after it knows that the summary is not all there was.
        assert_eq!(texts.last().unwrap().contains("read the file or page again"), window <= 16_384);
    }
}
