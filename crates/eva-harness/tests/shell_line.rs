//! `shell_line`: the model has one line for the shell, and everybody else sees the command that
//! the line stands for.
#![cfg(unix)]

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eva_harness::{
    ApprovalDecision, ApprovalGate, ApprovalPolicy, ApprovalRequest, ContextBudget, FinishReason, Harness, HarnessConfig,
    HarnessError, HarnessEvent, HarnessTuning, Message, Model, ModelReply, Session, TokenEstimator, ToolCall,
    ToolSecretHook, ToolSpec, Workspace,
};
use serde_json::{json, Value};

/// A project folder and a folder for sessions, gone when the test ends.
struct Place(PathBuf);

impl Place {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!("eva-shell-line-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let place = Self(std::env::temp_dir().join(name));
        std::fs::create_dir_all(place.0.join("project/sub")).unwrap();
        std::fs::write(place.0.join("project/log.txt"), "one\nrun_command two\n").unwrap();
        place
    }

    fn session(&self) -> Session {
        Session::create(self.0.join("sessions"), "s").unwrap()
    }

    fn harness(&self, config: HarnessConfig) -> Harness {
        Harness::new(Workspace::new(self.0.join("project")).unwrap(), config)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Answers from a list and keeps what it was sent.
#[derive(Default)]
struct Script {
    replies: Mutex<VecDeque<ModelReply>>,
    sent: Mutex<Vec<(Vec<Message>, Vec<ToolSpec>)>>,
}

impl Script {
    /// Each call is a step of its own.
    fn new(calls: &[(&str, &str)]) -> Self {
        let steps = calls.iter().enumerate().map(|(n, (name, arguments))| {
            let call = ToolCall {
                id: format!("c{n}"),
                name: name.to_string(),
                arguments: arguments.to_string(),
                provider_data: Some(format!("signature {n}")),
            };
            ModelReply { tool_calls: vec![call], finish_reason: FinishReason::ToolCalls, ..says("") }
        });
        Self { replies: Mutex::new(steps.chain([says("Done.")]).collect()), sent: Mutex::default() }
    }

    fn sent(&self) -> Vec<(Vec<Message>, Vec<ToolSpec>)> {
        self.sent.lock().unwrap().clone()
    }

    fn last_messages(&self) -> Vec<Message> {
        self.sent().pop().unwrap().0
    }

    fn all_text(&self) -> String {
        serde_json::to_string(&self.sent()).unwrap()
    }
}

impl Model for Script {
    fn complete(&self, messages: &[Message], tools: &[ToolSpec], _: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
        self.sent.lock().unwrap().push((messages.to_vec(), tools.to_vec()));
        Ok(self.replies.lock().unwrap().pop_front().expect("the script has no reply left"))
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

fn with(names: &str) -> HarnessConfig {
    let tuning = HarnessTuning::named(names.split(' ').filter(|name| !name.is_empty())).unwrap();
    HarnessConfig { tuning, retry_base_delay: Duration::ZERO, ..HarnessConfig::default() }
}

/// What everybody but the model sees of a turn.
#[derive(Debug, PartialEq)]
struct Seen {
    asked: Vec<ApprovalRequest>,
    events: Vec<HarnessEvent>,
    messages: Vec<Message>,
}

fn play_in(place: &Place, config: HarnessConfig, script: &Script) -> Seen {
    let (asked, mut events) = (Arc::new(Mutex::new(Vec::new())), Vec::new());
    let heard = Arc::clone(&asked);
    let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, move |request| {
        heard.lock().unwrap().push(request.clone());
        let is_refused = request.arguments.to_string().contains("refuse me");
        if is_refused { ApprovalDecision::Deny(Some("not now".into())) } else { ApprovalDecision::Allow }
    });
    let mut session = place.session();
    let harness = place.harness(config);
    harness
        .run_turn(script, &mut session, "Look", &mut gate, &AtomicBool::new(false), &mut |event| events.push(event.clone()))
        .unwrap();
    let messages = session.messages().to_vec();
    let saved = Session::load_file(session.path()).unwrap();
    assert_eq!(saved.messages(), messages, "a saved session is read as it was written");
    let asked = asked.lock().unwrap().clone();
    Seen { asked, events, messages }
}

fn line(command: &str) -> (&'static str, String) {
    ("run_shell", json!({ "command": command }).to_string())
}

fn shell_name() -> &'static str {
    use std::os::unix::fs::PermissionsExt;
    let found = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).any(|dir| {
        dir.is_absolute() && dir.join("bash").metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    });
    if found { "bash" } else { "sh" }
}

/// The command a line stands for: the program itself where a shell would change nothing.
fn stands_for(line: &str) -> serde_json::Value {
    match line {
        "ls" => json!({ "program": "ls", "args": [] }),
        "ls missing.txt" => json!({ "program": "ls", "args": ["missing.txt"] }),
        _ => json!({ "program": shell_name(), "args": ["-c", line] }),
    }
}

fn command(line: &str) -> (&'static str, String) {
    ("run_command", stands_for(line).to_string())
}

const LINES: &[&str] = &[
    "ls",
    "cat log.txt | wc -l && echo done > out.txt; cat out.txt",
    "printf '%s\\n' \"it's $((1 + 1))\" 'a \"b\"' \\\\",
    "cat <<'E' > new.txt\nfirst $HOME\nE\ncat new.txt",
    "echo refuse me",
    "exit 3",
    "ls missing.txt",
];

#[test]
fn a_line_is_asked_about_run_shown_and_saved_as_the_command_it_stands_for() {
    let (with_line, without) = (Place::new(), Place::new());
    let lines: Vec<_> = LINES.iter().map(|text| line(text)).collect();
    let commands: Vec<_> = LINES.iter().map(|text| command(text)).collect();
    let script = |calls: &[(&'static str, String)]| Script::new(&calls.iter().map(|(name, args)| (*name, args.as_str())).collect::<Vec<_>>());
    let (new, old) = (script(&lines), script(&commands));
    let (seen, seen_before) = (play_in(&with_line, with("shell_line"), &new), play_in(&without, with(""), &old));
    assert_eq!(seen, seen_before);
    assert_eq!(seen.asked.len(), LINES.len());
    for (request, line) in seen.asked.iter().zip(LINES) {
        assert_eq!((request.tool_name.as_str(), &request.arguments), ("run_command", &stands_for(line)));
    }
    assert_eq!(std::fs::read_to_string(with_line.0.join("project/new.txt")).unwrap(), "first $HOME\n");

    // The model gets its own calls back, signatures included, and what the program printed as it is.
    let messages = new.last_messages();
    let made: Vec<&ToolCall> = messages
        .iter()
        .filter_map(|message| match message {
            Message::Assistant { tool_calls, .. } => tool_calls.first(),
            _ => None,
        })
        .collect();
    for (n, (call, (name, arguments))) in made.iter().zip(&lines).enumerate() {
        assert_eq!((call.name.as_str(), &call.arguments), (*name, arguments));
        assert_eq!(call.provider_data, Some(format!("signature {n}")));
    }
    assert_eq!(made.len(), LINES.len());
    assert!(!new.all_text().contains("run_command") && !new.all_text().contains("\\\"program\\\""), "{}", new.all_text());
    assert!(!old.all_text().contains("run_shell"));
}

#[test]
fn folder_and_time_stay_with_the_line() {
    let place = Place::new();
    let script = Script::new(&[("run_shell", r#"{"command": "pwd; sleep 9", "cwd": "sub", "timeout_secs": 1}"#)]);
    let seen = play_in(&place, with("shell_line"), &script);
    assert_eq!(seen.asked[0].arguments, json!({ "program": shell_name(), "args": ["-c", "pwd; sleep 9"], "cwd": "sub", "timeout_secs": 1 }));
    let Some(Message::Tool { content, is_error: true, .. }) = script.last_messages().pop() else { panic!() };
    assert!(content.starts_with("Command timed out after 1s and was stopped.") && content.contains("project/sub\n"), "{content}");
    for window in [8_000, 200_000] {
        let config = HarnessConfig { context_budget: ContextBudget::default().with_window(window), ..with("shell_line") };
        let specs = place.harness(config).active_tool_specs(&Place::new().session());
        let spec = specs.iter().find(|spec| spec.name == "run_shell").unwrap();
        let times = &spec.parameters_schema["properties"]["timeout_secs"]["description"];
        assert_eq!(times, "Seconds it may run. 120 if left out, 600 at most. Set 20 when it may never end.");
        assert!(spec.description.contains("To start a server, end the line with > server.log 2>&1 &"));
    }
}

/// Everything Eva says to the model about commands, in one place.
#[test]
fn nothing_the_model_reads_names_a_tool_it_does_not_have() {
    let all = "shell_line repair_arguments explain_printed_calls edit_help";
    let calls = [
        ("run_shell", r#"{"line": "ls"}"#),
        ("run_shell", r#"{"command": "ls"#),
        ("run_shell", r#"{"command": " "}"#),
        ("run_shell", r#"{"command": ["ls", "-la"]}"#),
        ("run_shell", r#"{"command": "echo refuse me"}"#),
        ("run_shell", r#"{"command": "cd sub"}"#),
        ("run_shell", r#"{"command": "sleep 5 & echo started"}"#),
        ("bash", r#"{"command": "ls"}"#),
        ("load_tools", r#"{"names": ["run_shell", "nothing"]}"#),
        ("write_file", r#"{"path": "a.py", "content": "x = 1\n"}"#),
    ];
    for window in [8_000, 200_000] {
        for names in ["shell_line", all] {
            let place = Place::new();
            let config = HarnessConfig { context_budget: ContextBudget::default().with_window(window), ..with(names) };
            let script = Script::new(&calls);
            script.replies.lock().unwrap().push_back(says("Done."));
            play_in(&place, config.with_builtin_instructions().with_fewer_tools_when_small(), &script);
            let text = script.all_text();
            assert!(text.contains("run_shell"), "{text}");
            for wrong in ["run_command", "'program'", r#"\"program\""#] {
                let at = text.find(wrong).map(|at| text[at.saturating_sub(300)..].chars().take(500).collect::<String>());
                assert_eq!(at, None, "{names} in {window}: {wrong}");
            }
            for right in [
                "missing required field 'command'",
                "field 'command': must not be empty",
                "Call run_shell with {",
                "refused to run run_shell",
                "Use run_shell instead",
                "kill -TERM -- -",
                "so cd changes nothing",
            ] {
                assert!(text.contains(&right.replace('"', "\\\"")), "{names} in {window}: {right}: {text}");
            }
        }
    }
}

#[test]
fn a_call_that_was_cut_off_is_named_as_the_model_knows_it() {
    let place = Place::new();
    let script = Script::new(&[("run_shell", r#"{"command": "cat <<E > a\nfirst"#)]);
    script.replies.lock().unwrap()[0].finish_reason = FinishReason::Length;
    let seen = play_in(&place, with("shell_line"), &script);
    assert!(seen.asked.is_empty(), "half a line never runs");
    let text = script.all_text();
    assert!(text.contains("The call to run_shell was cut off") && !text.contains("run_command"), "{text}");
}

#[test]
fn small_mistakes_are_corrected_before_anybody_approves_the_line() {
    let place = Place::new();
    let sent = r#"{"command": "echo hi", "timeout_secs": "5", "cwd": null}"#;
    let script = Script::new(&[("run_shell", sent)]);
    let seen = play_in(&place, with("shell_line repair_arguments"), &script);
    assert_eq!(seen.asked[0].arguments, json!({ "program": shell_name(), "args": ["-c", "echo hi"], "timeout_secs": 5 }));
    let Some(Message::Tool { content, .. }) = script.last_messages().pop() else { panic!() };
    assert!(content.contains("hi\n[eva: corrected the arguments of this call: "), "{content}");
    let script = Script::new(&[("run_shell", sent)]);
    assert!(play_in(&Place::new(), with("shell_line"), &script).asked.is_empty(), "without the other switch it is refused");
}

/// A model that sends the arguments of the other tool gets what it means.
#[test]
fn a_program_with_arguments_is_still_run_as_one() {
    let place = Place::new();
    let call = r#"{"program": "echo", "args": ["a b"]}"#;
    let script = Script::new(&[("run_shell", call), ("run_command", call), ("run_command", r#"{"command": "echo c"}"#)]);
    let seen = play_in(&place, with("shell_line"), &script);
    let asked: Vec<&Value> = seen.asked.iter().map(|request| &request.arguments).collect();
    let echo = json!({ "program": "echo", "args": ["a b"] });
    assert_eq!(asked, [&echo, &echo, &json!({ "program": shell_name(), "args": ["-c", "echo c"] })]);
    assert!(script.all_text().contains("echo 'a b'"), "the model gets it back as a line");
}

struct Locks;

impl ToolSecretHook for Locks {
    fn restore_args(&self, tool: &str, args: Value) -> Value {
        assert_eq!(tool, "run_command", "secrets are for this tool only");
        serde_json::from_str(&args.to_string().replace("$$KEY:L$$", "open sesame")).unwrap()
    }

    fn scrub_output(&self, text: &str) -> String {
        text.replace("open sesame", "$$KEY:L$$")
    }
}

#[test]
fn a_secret_is_put_in_for_the_run_only_and_taken_out_of_what_it_prints() {
    let place = Place::new();
    let config = HarnessConfig { secret_hook: Some(Arc::new(Locks)), ..with("shell_line") };
    let script = Script::new(&[("run_shell", r#"{"command": "echo '$$KEY:L$$' | tee key | wc -c; cat key"}"#)]);
    let seen = play_in(&place, config, &script);
    assert_eq!(std::fs::read_to_string(place.0.join("project/key")).unwrap(), "open sesame\n");
    let shown = format!("{:?} {}", seen, script.all_text());
    assert!(shown.contains("12\\n$$KEY:L$$") && !shown.contains("open sesame"), "{shown}");
}

#[test]
fn a_session_goes_on_with_and_without_the_switch() {
    let place = Place::new();
    let path = {
        let mut session = place.session();
        let mut gate = ApprovalGate::allow_all();
        for (names, call) in [("shell_line", line("echo 'one  two'")), ("", command("echo three"))] {
            let script = Script::new(&[(call.0, call.1.as_str())]);
            let harness = place.harness(with(names));
            harness.run_turn(&script, &mut session, "Go on", &mut gate, &AtomicBool::new(false), &mut |_| {}).unwrap();
        }
        session.path().to_path_buf()
    };
    let read = |names: &str| {
        let mut session = Session::load_file(&path).unwrap();
        let script = Script::new(&[]);
        let harness = place.harness(with(names));
        harness.run_turn(&script, &mut session, "And", &mut ApprovalGate::allow_all(), &AtomicBool::new(false), &mut |_| {}).unwrap();
        script.all_text()
    };
    let (on, off) = (read("shell_line"), read(""));
    assert!(on.contains(r#"{\"command\":\"echo 'one  two'\"}"#) && on.contains(r#"{\"command\":\"echo three\"}"#), "{on}");
    assert!(!on.contains("run_command") && !off.contains("run_shell"), "{off}");

    // One that was saved under the other name is read as if it had been this one.
    let saved = std::fs::read_to_string(&path).unwrap();
    let call = r#"{\"args\":[\"-c\",\"echo 'one  two'\"],\"program\":\"sh\"}"#;
    let call = call.replace("sh", shell_name());
    assert!(saved.contains(&call), "{saved}");
    let other = saved.replace(&call, r#"{\"command\":\"echo 'one  two'\"}"#).replace("run_command", "run_shell");
    let other_path = path.with_file_name("other.jsonl");
    std::fs::write(&other_path, other).unwrap();
    let (session, renamed) = (Session::load_file(&path).unwrap(), Session::load_file(&other_path).unwrap());
    assert_eq!(renamed.messages()[..4], session.messages()[..4]);
    assert_eq!(renamed.events(), session.events());
}

#[test]
fn on_a_computer_without_a_shell_the_switch_changes_nothing() {
    // The place where programs are looked for is one for all tests, so this one runs on its own.
    if std::env::var_os("EVA_TEST_NO_SHELL").is_none() {
        let mut alone = std::process::Command::new(std::env::current_exe().unwrap());
        alone.args(["--exact", "on_a_computer_without_a_shell_the_switch_changes_nothing"]);
        let ended = alone.env("EVA_TEST_NO_SHELL", "1").env("PATH", "").output().unwrap();
        assert!(ended.status.success(), "{}", String::from_utf8_lossy(&ended.stdout));
        return;
    }
    let sent = |names: &str| {
        let script = Script::new(&[("run_command", r#"{"program": "/bin/echo", "args": ["hi"]}"#), ("run_shell", r#"{"command": "ls"}"#)]);
        let mut gate = ApprovalGate::allow_all();
        let place = Place::new();
        let harness = place.harness(with(names));
        harness.run_turn(&script, &mut place.session(), "Look", &mut gate, &AtomicBool::new(false), &mut |_| {}).unwrap();
        script.all_text()
    };
    assert_eq!(sent("shell_line"), sent(""));
}

#[test]
fn without_the_switch_the_model_has_only_run_command() {
    let place = Place::new();
    let script = Script::new(&[("run_shell", r#"{"command": "ls"}"#)]);
    let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, |request| panic!("{request:?}"));
    let harness = place.harness(with(""));
    harness.run_turn(&script, &mut place.session(), "Look", &mut gate, &AtomicBool::new(false), &mut |_| {}).unwrap();
    let (messages, tools) = script.sent().pop().unwrap();
    assert!(tools.iter().any(|tool| tool.name == "run_command") && !tools.iter().any(|tool| tool.name == "run_shell"));
    let Some(Message::Tool { content, .. }) = messages.last() else { panic!() };
    assert!(content.starts_with("Unknown tool 'run_shell'. Use run_command instead."), "{content}");
}

#[test]
fn unix_prefers_bash_when_available() {
    if shell_name() != "bash" {
        return;
    }
    let (place, cmd) = (Place::new(), r#"time ls && a=(one two); printf '%s:%s\n' "${BASH_VERSION:+bash}" "${a[1]}""#);
    let call = line(cmd);
    let script = Script::new(&[(call.0, call.1.as_str())]);
    let seen = play_in(&place, with("shell_line"), &script);
    assert_eq!((seen.asked.len(), seen.asked[0].tool_name.as_str(), &seen.asked[0].arguments), (1, "run_command", &json!({ "program": "bash", "args": ["-c", cmd] })));
    let last = script.last_messages();
    let Some(Message::Assistant { tool_calls, .. }) = last.iter().find(|m| matches!(m, Message::Assistant { tool_calls, .. } if !tool_calls.is_empty())) else { panic!() };
    assert_eq!((tool_calls[0].name.as_str(), tool_calls[0].arguments.as_str()), (call.0, call.1.as_str()));
    let Some(Message::Tool { content, is_error: false, .. }) = last.last() else { panic!("{last:?}") };
    assert!(content.contains("log.txt") && content.contains("bash:two"), "{content}");
}

#[test]
fn unix_falls_back_to_sh_when_bash_is_not_on_path() {
    if std::env::var_os("EVA_TEST_SH_ONLY").is_none() {
        let place = Place::new();
        let bin = place.0.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink("/bin/sh", bin.join("sh")).unwrap();
        let ended = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "unix_falls_back_to_sh_when_bash_is_not_on_path"])
            .env("EVA_TEST_SH_ONLY", "1").env("PATH", &bin).output().unwrap();
        assert!(ended.status.success(), "{}{}", String::from_utf8_lossy(&ended.stdout), String::from_utf8_lossy(&ended.stderr));
        return;
    }
    let (place, cmd) = (Place::new(), "echo fallback && echo ok");
    let call = line(cmd);
    let script = Script::new(&[(call.0, call.1.as_str())]);
    let seen = play_in(&place, with("shell_line"), &script);
    assert_eq!((seen.asked.len(), seen.asked[0].tool_name.as_str(), &seen.asked[0].arguments), (1, "run_command", &json!({ "program": "sh", "args": ["-c", cmd] })));
    let Some(Message::Tool { content, is_error: false, .. }) = script.last_messages().pop() else { panic!() };
    assert!(content.contains("fallback\nok"), "{content}");
}

#[test]
fn old_saved_sh_history_shows_same_line_and_prompt_is_no_longer() {
    let (place, saved_line) = (Place::new(), "echo 'one  two' | wc -w");
    let path = {
        let mut s = place.session();
        s.append_message(Message::user("Earlier")).unwrap();
        s.append_message(Message::assistant("", None, vec![ToolCall {
            id: "old1".into(), name: "run_command".into(),
            arguments: json!({ "program": "sh", "args": ["-c", saved_line], "cwd": "sub" }).to_string(), provider_data: None,
        }])).unwrap();
        s.append_message(Message::tool_result("old1", "run_command", "exit status: 0\n2\n", false)).unwrap();
        s.append_message(Message::assistant("Done.", None, Vec::new())).unwrap();
        s.path().to_path_buf()
    };
    let (mut reloaded, script) = (Session::load_file(&path).unwrap(), Script::new(&[]));
    place.harness(with("shell_line")).run_turn(&script, &mut reloaded, "Continue", &mut ApprovalGate::allow_all(), &AtomicBool::new(false), &mut |_| {}).unwrap();
    let sent = script.last_messages();
    let Some(Message::Assistant { tool_calls, .. }) = sent.iter().find(|m| matches!(m, Message::Assistant { tool_calls, .. } if !tool_calls.is_empty())) else { panic!("{sent:?}") };
    assert_eq!((tool_calls[0].name.as_str(), serde_json::from_str::<Value>(&tool_calls[0].arguments).unwrap()), ("run_shell", json!({ "command": saved_line, "cwd": "sub" })));

    let prompt_place = Place::new();
    let session = prompt_place.session();
    for (on, off, window, max_tok) in [("shell_line", "", 8_000usize, 120usize), ("shell_line", "", 200_000, 160), ("core shell_line", "core", 200_000, 120)] {
        let view_and_specs = |names: &str| {
            let h = place.harness(HarnessConfig { context_budget: ContextBudget::default().with_window(window), ..with(names) }.with_builtin_instructions());
            (h.model_view(&session), h.active_tool_specs(&session))
        };
        let ((shell_view, shell_specs), (cmd_view, _)) = (view_and_specs(on), view_and_specs(off));
        assert_eq!(shell_view, cmd_view, "{on} adds no system prompt text at window {window}");
        let spec = shell_specs.iter().find(|s| s.name == "run_shell").unwrap();
        assert!(TokenEstimator::raw_estimate_tool(spec) <= max_tok, "{on} spec grew at {window}: {}", TokenEstimator::raw_estimate_tool(spec));
    }
}

#[test]
fn the_shell_looked_up_before_approval_is_the_one_that_runs() {
    if shell_name() != "bash" {
        return;
    }
    if std::env::var_os("EVA_TEST_SHELL_LOOKUP").is_none() {
        let path = std::env::join_paths(std::iter::once(PathBuf::from(".")).chain(
            std::env::split_paths(&std::env::var_os("PATH").unwrap()).filter(|p| p.is_absolute())
        )).unwrap();
        let ended = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "the_shell_looked_up_before_approval_is_the_one_that_runs"])
            .env("EVA_TEST_SHELL_LOOKUP", "1").env("PATH", path).output().unwrap();
        assert!(ended.status.success(), "{}{}", String::from_utf8_lossy(&ended.stdout), String::from_utf8_lossy(&ended.stderr));
        return;
    }
    let place = Place::new();
    std::os::unix::fs::symlink("/bin/echo", place.0.join("project/bash")).unwrap();
    let call = line("printf '%s%s' s elected");
    let script = Script::new(&[(call.0, call.1.as_str())]);
    let seen = play_in(&place, with("shell_line"), &script);
    assert_eq!(seen.asked[0].arguments["program"], "bash");
    let Some(Message::Tool { content, is_error: false, .. }) = script.last_messages().pop() else {
        panic!("the selected shell did not run");
    };
    assert!(content.contains("selected"), "{content}");
}
