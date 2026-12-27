//! `core`: a short prompt and only the tools for work in a folder, with the switch on and off.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use eva_harness::{
    default_tools, ApprovalGate, AutoDeclineQuestionGate, ContextBudget, FinishReason, Harness, HarnessConfig,
    HarnessError, HarnessTuning, Message, Model, ModelReply, PromptSize, Session, TokenEstimator, Tool, ToolCall,
    ToolContext, ToolKind, ToolOutput, ToolSpec, Workspace,
};
use serde_json::{json, Value};

const CORE: [&str; 6] = ["read_file", "write_file", "edit_file", "list_dir", "search_files", "run_command"];

/// What [`full`] shows: a page reader and questions are there from the start as well.
const SHOWN: [&str; 9] = [
    "read_file", "write_file", "edit_file", "list_dir", "search_files", "run_command", "read_page", "load_tools", "ask_user",
];

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!("eva-core-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let folder = Self(std::env::temp_dir().join(name));
        std::fs::create_dir_all(folder.0.join("demo-repo/docs")).unwrap();
        std::fs::write(folder.0.join("demo-repo/notes.txt"), "Nothing.\n").unwrap();
        folder
    }

    fn harness(&self, tools: Vec<Box<dyn Tool>>, config: HarnessConfig) -> Harness {
        Harness::with_tools(Workspace::new(self.0.join("demo-repo")).unwrap(), tools, config)
    }

    /// A session with a first message, and the caller's prompt before it.
    fn session(&self, prompt: Option<&str>) -> Session {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = format!("talk-{}", NEXT.fetch_add(1, Ordering::Relaxed));
        let mut session = Session::create(self.0.join("sessions"), id).unwrap();
        if let Some(prompt) = prompt {
            session.append_message(Message::system(prompt)).unwrap();
        }
        session.append_message(Message::user("Hello")).unwrap();
        session
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Other(&'static str);

impl Tool for Other {
    fn name(&self) -> &str {
        self.0
    }
    fn description(&self) -> &str {
        "Something else."
    }
    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {"input": {"type": "string", "description": "What to use."}}})
    }
    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }
    fn run(&self, _: Value, _: &ToolContext<'_>) -> ToolOutput {
        ToolOutput::ok(format!("{} ran", self.0), "ran")
    }
}

/// Answers from a list and keeps the tools it was offered.
struct Script {
    replies: Mutex<Vec<ModelReply>>,
    offered: Mutex<Vec<Vec<ToolSpec>>>,
}

impl Script {
    fn calling(calls: &[&[(&str, Value)]]) -> Self {
        let reply = |calls: &[(&str, Value)]| ModelReply {
            content: if calls.is_empty() { "Done.".into() } else { String::new() },
            reasoning: None,
            finish_reason: if calls.is_empty() { FinishReason::Stop } else { FinishReason::ToolCalls },
            tool_calls: calls
                .iter()
                .enumerate()
                .map(|(n, (name, args))| ToolCall {
                    id: format!("c{n}_{name}"),
                    name: (*name).into(),
                    arguments: args.to_string(),
                    provider_data: None,
                })
                .collect(),
            usage: None,
            provider_data: None,
        };
        let replies = std::iter::once(reply(&[])).chain(calls.iter().rev().map(|calls| reply(calls))).collect();
        Self { replies: Mutex::new(replies), offered: Mutex::default() }
    }

    fn offered(&self, request: usize) -> Vec<String> {
        names(&self.offered.lock().unwrap()[request])
    }
}

impl Model for Script {
    fn complete(&self, _: &[Message], tools: &[ToolSpec], _: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
        self.offered.lock().unwrap().push(tools.to_vec());
        Ok(self.replies.lock().unwrap().pop().unwrap())
    }
}

/// What the tools answered.
fn run(harness: &Harness, session: &mut Session, script: &Script) -> Vec<(String, bool)> {
    harness
        .run_turn(script, session, "Go on", &mut ApprovalGate::allow_all(), &AtomicBool::new(false), &mut |_| {})
        .unwrap();
    session
        .messages()
        .iter()
        .filter_map(|message| match message {
            Message::Tool { content, is_error, .. } => Some((content.to_string(), *is_error)),
            _ => None,
        })
        .collect()
}

fn config(window: usize, tuning: &[&str]) -> HarnessConfig {
    HarnessConfig {
        context_budget: ContextBudget::default().with_window(window),
        tuning: HarnessTuning::named(tuning.iter().copied()).unwrap(),
        ..HarnessConfig::default()
    }
}

/// A session with everything a program can add: a page reader, a plugin tool, questions, a plan.
fn full(folder: &Folder, config: HarnessConfig) -> Harness {
    let mut harness =
        folder.harness(default_tools(), config).with_question_gate(Arc::new(AutoDeclineQuestionGate::new())).with_todo_tool();
    harness.register_tool(Box::new(Other("read_page")));
    harness.register_listed_tool(Box::new(Other("demo__echo")));
    harness
}

fn names(specs: &[ToolSpec]) -> Vec<String> {
    specs.iter().map(|spec| spec.name.clone()).collect()
}

fn shown(harness: &Harness, session: &Session) -> Vec<String> {
    names(&harness.active_tool_specs(session))
}

fn system(harness: &Harness, session: &Session) -> String {
    match harness.model_view(session).first() {
        Some(Message::System { content }) => content.to_string(),
        other => panic!("{other:?}"),
    }
}

fn load_text(harness: &Harness, session: &Session) -> String {
    harness.active_tool_specs(session).into_iter().find(|spec| spec.name == "load_tools").unwrap().description
}

#[test]
fn core_shows_the_tools_for_a_folder_and_names_the_others_in_one_line() {
    let folder = Folder::new();
    let session = folder.session(None);
    for window in [8_192, 32_768, 200_000] {
        let harness = full(&folder, config(window, &["core"]));
        assert_eq!(shown(&harness, &session), SHOWN, "{window}");
        assert_eq!(
            load_text(&harness, &session),
            "Get more tools for your next step: demo__echo, update_todo."
        );
        // A tool that a standing note tells to use is there at once.
        let told = full(&folder, config(window, &["core"])).with_standing_note("Keep a plan with `update_todo`.");
        assert!(shown(&told, &session).iter().any(|name| name == "update_todo"));
        // Nothing else in the request names a tool the model does not have.
        let mut specs = harness.active_tool_specs(&session);
        specs.retain(|spec| spec.name != "load_tools");
        let rest = format!("{}{}", system(&harness, &session), serde_json::to_string(&specs).unwrap());
        for waiting in ["demo__echo", "update_todo", "read_skill"] {
            assert!(!rest.contains(waiting), "{waiting}: {rest}");
        }

        let off = full(&folder, config(window, &[]));
        assert_eq!(
            shown(&off, &session),
            [
                "read_file", "write_file", "edit_file", "list_dir", "search_files", "run_command", "read_page",
                "load_tools", "ask_user", "update_todo"
            ]
        );
        let size = PromptSize::for_window(window);
        let read = &off.active_tool_specs(&session)[0];
        assert_eq!(read, &eva_harness::tools::ReadFileTool.spec_for(size));
    }
}

#[test]
fn the_first_request_of_core_is_short_and_the_same_in_every_window() {
    let folder = Folder::new();
    let session = folder.session(None);
    let request = |window, tuning: &[&str]| {
        let harness = full(&folder, config(window, tuning).with_builtin_instructions());
        (harness.model_view(&session), harness.active_tool_specs(&session))
    };
    let tokens = |(messages, specs): &(Vec<Message>, Vec<ToolSpec>)| TokenEstimator::raw_estimate_request(messages, specs);
    let small = request(8_192, &["core"]);
    assert_eq!(small, request(200_000, &["core"]));
    assert!(tokens(&small) < 1_020, "{}", tokens(&small));
    // With nothing to load, `load_tools` is not there either.
    let plain = folder.harness(default_tools(), config(8_192, &["core"]).with_builtin_instructions());
    let plain = tokens(&(plain.model_view(&session), plain.active_tool_specs(&session)));
    assert!(plain < 860, "{plain}");
    for window in [8_192, 32_768, 200_000] {
        // The short texts for a small window have no hint about servers on Windows, so there both sets are about as long.
        let spare = if cfg!(windows) && window == 8_192 { 10 } else { 0 };
        assert!(tokens(&small) < tokens(&request(window, &[])) + spare, "{window}");
    }
}

#[test]
fn waiting_tools_are_there_after_load_tools_and_not_named_again() {
    let folder = Folder::new();
    let mut session = folder.session(None);
    let harness = full(&folder, config(32_768, &["core"]));
    let script = Script::calling(&[
        &[("load_tools", json!({"names": ["demo__echo", "run_command", "nothing"]}))],
        &[("demo__echo", json!({}))],
        &[("load_tools", json!({"names": ["update_todo"]}))],
    ]);
    let answers = run(&harness, &mut session, &script);
    assert_eq!(
        answers[0],
        ("Loaded tools (available from the next step): demo__echo. Already available: run_command. Unknown tools: nothing.".into(), false)
    );
    assert_eq!(answers[1].0, "demo__echo ran", "{answers:?}");
    let second = script.offered(1);
    assert!(second.contains(&"demo__echo".into()), "{second:?}");
    assert!(!second.contains(&"update_todo".into()), "{second:?}");
    // Nothing is left to load.
    assert_eq!(script.offered(3).len(), CORE.len() + 4);
    assert!(!script.offered(3).contains(&"load_tools".into()));
}

#[test]
fn a_small_window_that_hides_tools_still_gets_the_whole_core_set() {
    let folder = Folder::new();
    let session = folder.session(None);
    let request = |window, tuning: &[&str]| {
        let harness = full(&folder, config(window, tuning).with_fewer_tools_when_small());
        (harness.model_view(&session), harness.active_tool_specs(&session))
    };
    assert_eq!(request(8_192, &["core"]), request(200_000, &["core"]));
    let names = names(&request(8_192, &["core"]).1);
    assert_eq!(names, SHOWN);
}

#[test]
fn a_tool_that_does_not_exist_is_unknown_with_and_without_core() {
    let folder = Folder::new();
    let answer = |tuning: &[&str], calls: (&str, Value)| {
        let harness = full(&folder, config(32_768, tuning));
        run(&harness, &mut folder.session(None), &Script::calling(&[&[calls]])).remove(0)
    };
    for tuning in [&[][..], &["core"]] {
        let (text, failed) = answer(tuning, ("press_button", json!({})));
        assert!(failed && text.starts_with("Unknown tool 'press_button'."), "{text}");
        let (text, failed) = answer(tuning, ("load_tools", json!({"names": ["press_button"]})));
        assert!(failed && text.starts_with("Unknown tools: press_button."), "{text}");
    }
    let (text, _) = answer(&["core"], ("ls", json!({})));
    assert!(text.contains("Use list_dir instead. Your tools:"), "{text}");
}

#[test]
fn a_waiting_tool_that_is_called_at_once_runs() {
    let folder = Folder::new();
    let harness = full(&folder, config(32_768, &["core"]));
    let script = Script::calling(&[&[
        ("read_page", json!({})),
        ("update_todo", json!({"items": [{"title": "Look"}]})),
    ]]);
    let answers = run(&harness, &mut folder.session(None), &script);
    assert!(answers.iter().all(|(_, failed)| !failed), "{answers:?}");
    assert!(answers[0].0 == "read_page ran" && answers[1].0.contains("Look"), "{answers:?}");
}

/// A local model loaded `list_dir` in 25 of 34 tasks before it did anything else. That is one step
/// more, and the server reads the whole request again because the list of tools has changed.
#[test]
fn a_plain_session_in_a_folder_has_every_tool_from_the_start_and_nothing_to_load() {
    let folder = Folder::new();
    let harness = folder.harness(default_tools(), config(32_768, &["core"]));
    assert_eq!(shown(&harness, &folder.session(None)), CORE);
}

#[test]
fn a_session_without_commands_can_still_list_a_folder() {
    let folder = Folder::new();
    let session = folder.session(None);
    let mut tools = default_tools();
    tools.retain(|tool| tool.kind() != ToolKind::Command);
    let harness = folder.harness(tools, config(32_768, &["core"]));
    assert_eq!(shown(&harness, &session), ["read_file", "write_file", "edit_file", "list_dir", "search_files"]);
    let text = system(&harness, &session);
    assert!(text.contains("You cannot run commands here"), "{text}");

    // The same when the command waits to be loaded.
    let mut tools = default_tools();
    let command = tools.pop().unwrap();
    let mut harness = folder.harness(tools, config(32_768, &["core"]));
    harness.register_listed_tool(command);
    let shown = shown(&harness, &session);
    assert!(shown.contains(&"list_dir".into()) && !shown.contains(&"run_command".into()), "{shown:?}");
    assert_eq!(load_text(&harness, &session), "Get more tools for your next step: run_command.");
}

#[test]
fn a_tool_the_callers_prompt_names_is_not_held_back() {
    let folder = Folder::new();
    let session = folder.session(Some("You are Ada. Call `read_page` for links and ask_user when a choice is open."));
    let harness = full(&folder, config(32_768, &["core"]));
    let shown = shown(&harness, &session);
    assert!(shown.contains(&"read_page".into()) && shown.contains(&"ask_user".into()), "{shown:?}");
    assert_eq!(load_text(&harness, &session), "Get more tools for your next step: demo__echo, update_todo.");
    let text = system(&harness, &session);
    assert!(text.starts_with("You are Ada.") && text.contains("How to work:") && !text.contains("You are Eva"), "{text}");
}

#[test]
fn a_tool_named_in_the_prompt_of_the_config_is_there_from_the_first_request() {
    let folder = Folder::new();
    let config = HarnessConfig { system_prompt: Some("Call read_page for links.".into()), ..config(32_768, &["core"]) };
    let harness = full(&folder, config);
    let mut session = Session::create(folder.0.join("sessions"), "from-config").unwrap();
    let script = Script::calling(&[]);
    run(&harness, &mut session, &script);
    let offered = script.offered(0);
    assert!(offered.contains(&"read_page".into()) && !offered.contains(&"demo__echo".into()), "{offered:?}");
    assert!(system(&harness, &session).starts_with("Call read_page for links."));
}

#[test]
fn nothing_is_held_back_where_it_could_not_be_loaded_or_no_folder_is_worked_in() {
    let folder = Folder::new();
    let session = folder.session(None);
    // A program with a `load_tools` of its own, for its plugins.
    let mut harness = folder.harness(default_tools(), config(32_768, &["core"]));
    harness.register_tool(Box::new(Other("load_tools")));
    let all = shown(&harness, &session);
    assert!(all.contains(&"list_dir".into()), "{all:?}");
    assert_eq!(all.iter().filter(|name| *name == "load_tools").count(), 1, "{all:?}");
    let answers = run(&harness, &mut folder.session(None), &Script::calling(&[&[("load_tools", json!({"input": "x"}))]]));
    assert_eq!(answers, [("load_tools ran".into(), false)]);

    let harness = folder.harness(vec![Box::new(Other("press_button"))], config(32_768, &["core"]));
    assert_eq!(shown(&harness, &session), ["press_button"]);
}

#[test]
fn an_answer_that_sends_the_model_to_a_waiting_tool_says_how_to_get_it() {
    let folder = Folder::new();
    // Eva shows `list_dir` from the start, unless the program that uses the harness lets it wait.
    let answer = |tuning: &[&str], waits: bool| {
        let (list, others) = default_tools().into_iter().partition(|tool| waits && tool.name() == "list_dir");
        let mut harness = folder.harness(others, config(32_768, tuning));
        list.into_iter().for_each(|tool| harness.register_listed_tool(tool));
        let script = Script::calling(&[&[("read_file", json!({"path": "docs"}))]]);
        run(&harness, &mut folder.session(None), &script).remove(0)
    };
    let plain = "'docs' is a directory, not a file. Use list_dir to list its entries.";
    assert_eq!(answer(&[], false), (plain.into(), true));
    assert_eq!(answer(&["core"], false), (plain.into(), true));
    assert_eq!(answer(&["core"], true), (format!("{plain} Call load_tools with {{\"names\": [\"list_dir\"]}} first."), true));
}

#[test]
fn core_replaces_the_built_in_text_and_keeps_work_context() {
    let folder = Folder::new();
    let session = folder.session(None);
    let builtin = |tuning: &[&str]| folder.harness(default_tools(), config(32_768, tuning).with_builtin_instructions());
    let (core, both) = (builtin(&["core"]), builtin(&["core", "work_context"]));
    assert!(!system(&core, &session).contains("Prefer small, focused edits"), "the built-in text is replaced");
    assert!(system(&both, &session).contains("How to work:") && system(&both, &session).contains("Where you work:"));
    assert_eq!(both.active_tool_specs(&session), core.active_tool_specs(&session));
}

#[test]
fn a_long_list_of_waiting_tools_leaves_room_in_a_small_window() {
    let folder = Folder::new();
    let session = folder.session(None);
    let load_text = |window| {
        let mut harness = folder.harness(default_tools(), config(window, &["core"]));
        for n in 0..300 {
            harness.register_listed_tool(Box::new(Other(Box::leak(format!("demo__action_{n}").into_boxed_str()))));
        }
        load_text(&harness, &session)
    };
    let small = load_text(8_192);
    assert!(small.len() / 4 <= 8_192 / 50, "{}", small.len());
    assert!(small.starts_with("Get more tools for your next step: demo__action_0, ") && small.ends_with(" more."), "{small}");
    assert!(load_text(200_000).ends_with(", demo__action_299."));
}

#[test]
fn load_tools_does_not_call_a_tool_of_the_session_unknown() {
    let folder = Folder::new();
    let harness = full(&folder, config(32_768, &[]));
    let script = Script::calling(&[&[("load_tools", json!({"names": ["ask_user", "update_todo"]}))]]);
    let answers = run(&harness, &mut folder.session(None), &script);
    assert_eq!(answers, [("Already available: ask_user, update_todo.".into(), false)]);
}
