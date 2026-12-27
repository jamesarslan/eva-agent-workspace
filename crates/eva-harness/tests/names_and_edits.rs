//! Calls that use the argument names of other agent programs, and what `edit_file` answers,
//! through the whole loop: what a person is asked, what runs and what the model reads.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eva_harness::{
    tools::EditFileTool, ApprovalDecision, ApprovalGate, ApprovalPolicy, ContextBudget, FinishReason, Harness, HarnessConfig,
    HarnessError, HarnessTuning, Message, Model, ModelReply, Session, Tool, ToolCall, ToolSecretHook, ToolSpec, Workspace,
};
use serde_json::{json, Value};

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!("eva-names-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&path).unwrap();
        Self(std::fs::canonicalize(path).unwrap())
    }

    fn with(self, name: &str, content: &str) -> Self {
        std::fs::write(self.0.join(name), content).unwrap();
        self
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Makes one call in each step, then answers. Keeps what it was offered.
struct Script {
    calls: Mutex<VecDeque<(&'static str, Value)>>,
    offered: Mutex<Vec<ToolSpec>>,
}

impl Model for Script {
    fn complete(&self, _: &[Message], tools: &[ToolSpec], _: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
        *self.offered.lock().unwrap() = tools.to_vec();
        let next = self.calls.lock().unwrap().pop_front();
        let tool_calls: Vec<ToolCall> = next
            .into_iter()
            .map(|(name, args)| ToolCall { id: "c1".into(), name: name.into(), arguments: args.to_string(), provider_data: None })
            .collect();
        let (content, finish_reason) =
            if tool_calls.is_empty() { ("Done.", FinishReason::Stop) } else { ("", FinishReason::ToolCalls) };
        Ok(ModelReply { content: content.into(), reasoning: None, tool_calls, finish_reason, usage: None, provider_data: None })
    }
}

/// What came out of one turn.
struct Turn {
    /// The arguments a person was asked about.
    asked: Vec<Value>,
    /// The results, and whether they are errors.
    results: Vec<(String, bool)>,
    offered: Vec<ToolSpec>,
}

impl Turn {
    /// The only result, which has to be good.
    fn ok(&self) -> &str {
        assert!(!self.results[0].1, "{}", self.results[0].0);
        &self.results[0].0
    }

    /// The first result, which has to be an error.
    fn error(&self) -> &str {
        assert!(self.results[0].1, "{}", self.results[0].0);
        &self.results[0].0
    }

    fn spec(&self, name: &str) -> &ToolSpec {
        self.offered.iter().find(|spec| spec.name == name).unwrap()
    }
}

fn with(names: &[&str]) -> HarnessConfig {
    window(200_000, names)
}

fn window(tokens: usize, names: &[&str]) -> HarnessConfig {
    HarnessConfig {
        tuning: HarnessTuning::named(names.iter().copied()).unwrap(),
        context_budget: ContextBudget::new(tokens, 1_024, 0.80),
        retry_base_delay: Duration::ZERO,
        ..HarnessConfig::default()
    }
}

fn turn(dir: &Folder, config: HarnessConfig, calls: Vec<(&'static str, Value)>) -> Turn {
    let harness = Harness::new(Workspace::new(dir.path()).unwrap(), config);
    let sessions = Folder::new();
    let mut session = Session::create(sessions.path(), "s").unwrap();
    let model = Script { calls: Mutex::new(calls.into()), offered: Mutex::default() };
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, move |request| {
        seen.lock().unwrap().push(request.arguments.clone());
        ApprovalDecision::Allow
    });
    harness.run_turn(&model, &mut session, "Go", &mut gate, &AtomicBool::new(false), &mut |_| {}).unwrap();
    let results = session.messages().iter().filter_map(|message| match message {
        Message::Tool { content, is_error, .. } => Some((content.to_string(), *is_error)),
        _ => None,
    });
    let asked = asked.lock().unwrap().clone();
    Turn { asked, results: results.collect(), offered: model.offered.into_inner().unwrap() }
}

// Names

#[test]
fn a_change_under_other_names_is_approved_and_made_under_eva_s_names() {
    for (sent, wanted) in [
        (json!({"file_path": "a.txt", "old_string": "one", "new_string": "two"}), json!({"path": "a.txt", "old_text": "one", "new_text": "two"})),
        (json!({"path": "a.txt", "old_str": "one", "new_str": "two"}), json!({"path": "a.txt", "old_text": "one", "new_text": "two"})),
        (
            json!({"filename": "a.txt", "oldText": "one", "newText": "two", "replaceAll": true}),
            json!({"path": "a.txt", "old_text": "one", "new_text": "two", "replace_all": true}),
        ),
    ] {
        let dir = Folder::new().with("a.txt", "one\n");
        let turn = turn(&dir, with(&[]), vec![("edit_file", sent.clone())]);
        assert!(turn.ok().starts_with("Edited a.txt."), "{sent}");
        assert_eq!(turn.asked, [wanted], "{sent}");
        assert_eq!(dir.read("a.txt"), "two\n", "{sent}");
    }
}

#[test]
fn files_folders_and_searches_are_understood_under_other_names() {
    let dir = Folder::new().with("a.txt", "one\ntwo\nthree\n");
    for (tool, sent, wanted) in [
        ("read_file", json!({"file_path": "a.txt", "startLine": 2, "endLine": 2}), "two\n[eva: lines 2-2 of 3]\n"),
        ("read_file", json!({"filename": "a.txt", "start_line": 3}), "three\n[eva: lines 3-3 of 3]\n"),
        ("list_dir", json!({"directory": "."}), "a.txt"),
        ("search_files", json!({"pattern": "two", "dir_path": "."}), "a.txt:2: two\nFound 1 match across 1 file (all shown)."),
    ] {
        assert_eq!(turn(&dir, with(&[]), vec![(tool, sent.clone())]).ok(), wanted, "{sent}");
    }
    let sent = json!({"file": "b.txt", "contents": "new\n"});
    let turn = turn(&dir, with(&[]), vec![("write_file", sent)]);
    assert_eq!(turn.asked, [json!({"path": "b.txt", "content": "new\n"})]);
    assert_eq!(dir.read("b.txt"), "new\n");
}

#[cfg(unix)]
#[test]
fn a_command_under_other_names_is_approved_as_it_runs() {
    let dir = Folder::new();
    for sent in [
        json!({"command": "echo", "arguments": ["hi"], "timeout": 5}),
        json!({"cmd": "echo", "args": ["hi"], "timeout_seconds": 5}),
    ] {
        let turn = turn(&dir, with(&[]), vec![("run_command", sent.clone())]);
        assert!(turn.ok().contains("hi"), "{sent}");
        assert_eq!(turn.asked, [json!({"program": "echo", "args": ["hi"], "timeout_secs": 5})], "{sent}");
    }
}

#[test]
fn a_whole_command_line_is_not_taken_for_a_program() {
    let turn = turn(&Folder::new(), with(&[]), vec![("run_command", json!({"command": "echo hi"}))]);
    assert_eq!(
        turn.error(),
        "Invalid arguments for run_command: missing required field 'program'. It does not take 'command'. \
         run_command takes: program (string, required), args (array of strings), cwd (string), timeout_secs (integer). \
         Call run_command with {\"program\": \"git\", \"args\": [\"status\"]} and optional \"cwd\" or \"timeout_secs\". \
         Pass the executable in program and each argument separately in args (no shell)."
    );
    assert!(turn.asked.is_empty(), "nobody is asked about a call that cannot run");
}

#[test]
fn a_name_is_never_guessed_from_two_or_changed_when_the_right_one_is_there() {
    let dir = Folder::new().with("a.txt", "one\n").with("b.txt", "two\n");
    for sent in [
        json!({"file_path": "a.txt", "filename": "b.txt"}),
        json!({"path": "a.txt", "file_path": "b.txt"}),
        json!({"path": "a.txt", "limit": 5}),
    ] {
        let turn = turn(&dir, with(&[]), vec![("read_file", sent.clone())]);
        assert!(turn.error().starts_with("Invalid arguments for read_file: "), "{sent}: {}", turn.error());
    }
}

/// Puts a secret back where the daemon does, only in the arguments of a command, and hides it and
/// a private key from its first to its last line.
struct Secrets;

const PASSWORD: &str = "correct horse 4711";
const BEGIN: &str = concat!("-----BEGIN ", "PRIVATE KEY-----");
const END: &str = concat!("-----END ", "PRIVATE KEY-----");

impl ToolSecretHook for Secrets {
    fn restore_args(&self, tool: &str, mut args: Value) -> Value {
        if tool == "run_command" {
            for arg in args["args"].as_array_mut().into_iter().flatten() {
                *arg = arg.as_str().unwrap().replace("LOCK", PASSWORD).into();
            }
        }
        args
    }

    fn scrub_output(&self, text: &str) -> String {
        let mut safe = text.replace(PASSWORD, "LOCK");
        while let (Some(from), Some(to)) = (safe.find(BEGIN), safe.find(END)) {
            safe.replace_range(from..to + END.len(), "[REDACTED]");
        }
        safe
    }
}

#[cfg(unix)]
#[test]
fn a_secret_under_another_name_is_handled_like_under_the_right_one() {
    let dir = Folder::new();
    let answers = ["args", "arguments"].map(|name| {
        let config = HarnessConfig { secret_hook: Some(Arc::new(Secrets)), ..with(&[]) };
        let sent = json!({"program": "sh", name: ["-c", "printf %s \"$0\" | wc -c; echo \"$0\"", "LOCK"]});
        let turn = turn(&dir, config, vec![("run_command", sent)]);
        assert!(!turn.asked[0].to_string().contains(PASSWORD), "the person is asked without the secret");
        turn.ok().to_string()
    });
    assert_eq!(answers[0], answers[1]);
    assert!(answers[0].contains("18") && answers[0].contains("LOCK"), "the command got the real value: {}", answers[0]);
}

// Missing arguments

#[test]
fn a_missing_argument_gets_one_answer_with_all_arguments() {
    let dir = Folder::new().with("a.txt", "one\n");
    let list = "edit_file takes: path (string, required), old_text (string, required), new_text (string, required), replace_all (boolean).";
    let missing = turn(&dir, with(&[]), vec![("edit_file", json!({"path": "a.txt"}))]);
    assert!(
        missing.error().starts_with(&format!(
            "Invalid arguments for edit_file: missing required fields 'old_text' and 'new_text'. {list} Call edit_file with "
        )),
        "{}",
        missing.error()
    );
    let small = turn(&dir, window(8_000, &[]), vec![("edit_file", json!({"path": "a.txt", "old": "one", "with": "two"}))]);
    assert_eq!(
        small.error(),
        format!("Invalid arguments for edit_file: missing required field 'new_text'. It does not take 'with'. {list}"),
        "a small window gets the whole list and no more"
    );
}

#[test]
fn an_argument_of_the_wrong_kind_and_one_that_is_gone_are_named() {
    let dir = Folder::new().with("a.txt", "one\n");
    let turn = turn(&dir, with(&[]), vec![("read_file", json!({"path": "a.txt", "start_line": "one"}))]);
    assert_eq!(
        turn.error(),
        "Invalid arguments for read_file: field 'start_line': expected integer, got string. Call read_file with \
         {\"path\": \"relative/file.txt\"}, optional 1-based integers start_line <= end_line, and optional numbered: true."
    );
    let turn = self::turn(&dir, with(&[]), vec![("read_file", json!({"path": "a.txt", "lines": "1-2,5-6"}))]);
    assert!(turn.error().contains("lines") && turn.error().contains("start_line <= end_line"), "never the whole file: {}", turn.error());
}

// An edit that fits in several places

fn edit(old: &str, new: &str) -> Value {
    json!({"path": "a.txt", "old_text": old, "new_text": new})
}

#[test]
fn lines_in_the_wrong_order_and_an_emptied_file_are_named() {
    let dir = Folder::new().with("a.txt", "one\ntwo\n");
    let read = turn(&dir, HarnessConfig::default(), vec![("read_file", json!({"path": "a.txt", "start_line": 9, "end_line": 3}))]);
    assert!(read.error().contains("end_line (3) cannot be smaller than start_line (9)"), "{}", read.error());
    let emptied = turn(&dir, HarnessConfig::default(), vec![("edit_file", edit("one\ntwo\n", ""))]);
    assert_eq!(emptied.ok(), "Edited a.txt.\n(file is now empty)");
}

/// The answer to an edit that does not fit, in a large and in a small window.
fn refused(dir: &Folder, names: &[&str], args: Value) -> String {
    let answers = [200_000, 8_000].map(|tokens| {
        let config = HarnessConfig { secret_hook: Some(Arc::new(Secrets)), ..window(tokens, names) };
        turn(dir, config, vec![("edit_file", args.clone())]).error().to_string()
    });
    assert_eq!(answers[0], answers[1], "a small window gets the whole answer");
    answers[0].clone()
}

#[test]
fn an_edit_that_fits_in_two_places_shows_both() {
    let dir = Folder::new().with("a.txt", "fn a() {\n\tx = 1;\n}\n\nfn b() {\n\tx = 1;\n}\n");
    let answer = refused(&dir, &[], edit("\tx = 1;", "\tx = 2;"));
    assert_eq!(
        answer,
        "refused to edit 'a.txt': old_text matched 2 times (lines 2, 6); pass replace_all: true to replace every occurrence, \
         or provide more surrounding context so it matches once. The places:\n\
         [eva: lines 1-3]\nfn a() {\n\tx = 1;\n}\n[eva: lines 5-7]\nfn b() {\n\tx = 1;\n}"
    );
    // What is shown can be copied, also with the line above it.
    let copied = edit("[eva: lines 5-7]\nfn b() {\n\tx = 1;\n}", "fn b() {\n\tx = 2;\n}");
    turn(&dir, with(&[]), vec![("edit_file", copied)]).ok();
    assert_eq!(dir.read("a.txt"), "fn a() {\n\tx = 1;\n}\n\nfn b() {\n\tx = 2;\n}\n");
}

#[test]
fn places_with_the_same_neighbours_are_shown_with_more_lines_until_they_differ() {
    let block = |name: &str| format!("{name}:\n  on:\n    run: x\n  off\n");
    let dir = Folder::new().with("a.txt", &format!("{}{}", block("one"), block("two")));
    let answer = refused(&dir, &[], edit("run: x", "run: y"));
    assert!(answer.contains("The places:\n[eva: lines 1-5]\none:\n  on:\n    run: x\n  off\ntwo:\n[eva: lines 5-8]\ntwo:\n"), "{answer}");

    let dir = Folder::new().with("a.txt", &"a\nb\nc\nx\nd\ne\nf\n".repeat(5));
    let answer = refused(&dir, &[], edit("x", "y"));
    assert!(answer.ends_with("so it matches once. The 3 lines before and after are the same in several places, so read further around them with read_file."), "{answer}");
}

#[test]
fn of_many_places_or_a_long_text_only_a_part_is_shown() {
    let text: String = (1..=30).map(|n| format!("name {n}\nvalue\n")).collect();
    let answer = refused(&Folder::new().with("a.txt", &text), &[], edit("value", "other"));
    assert!(answer.contains("matched 30 times") && answer.contains("The first 3 places:\n[eva: lines 1-3]\nname 1\nvalue\nname 2\n[eva: "), "{answer}");
    assert_eq!(answer.matches("[eva: lines").count(), 3, "{answer}");

    let long: String = (1..=20).map(|n| format!("row {n}\n")).collect();
    let dir = Folder::new().with("a.txt", &format!("one\n{long}two\n{long}three\n"));
    let answer = refused(&dir, &[], edit(&long, "none\n"));
    let first = "[eva: lines 1-22]\none\nrow 1\n[eva: 18 lines of old_text]\nrow 20\ntwo\n";
    assert!(answer.contains(first), "{answer}");

    let wide = format!("{}\nsame\n", "wide ".repeat(300)).repeat(3);
    let answer = refused(&Folder::new().with("a.txt", &format!("{wide}end\n")), &[], edit("same", "other"));
    assert!(answer.len() < 1_500, "{answer}");
}

fn key() -> String {
    format!("{BEGIN}\n{}{END}\n", "Zq9Zq9Zq9Zq9\n".repeat(20))
}

#[test]
fn a_part_of_a_secret_is_never_shown_as_a_neighbour() {
    let dir = Folder::new().with("a.txt", &format!("first\nname\n{}name\nlast {PASSWORD}\n", key()));
    let answer = refused(&dir, &[], edit("name", "other"));
    assert!(answer.contains("matched 2 times (lines 2, 25)"), "{answer}");
    assert!(!answer.contains("PRIVATE") && !answer.contains("Zq9") && !answer.contains("4711"), "{answer}");

    let dir = Folder::new().with("a.txt", &format!("name\nlast {PASSWORD}\nname\n"));
    let answer = refused(&dir, &[], edit("name", "other"));
    assert!(answer.contains("[eva: lines 1-2]\nname\nlast LOCK\n"), "{answer}");

    // The closest lines to a text that is not there are only a part of the key too.
    let dir = Folder::new().with("a.txt", &format!("first\n{}last\n", key()));
    let answer = refused(&dir, &["edit_help"], edit("  Zq9Zq9Zq9Zq9\n  Zq9Zq9Zq9Zq9\n", "other"));
    assert!(answer.contains("only in spaces or tabs") && !answer.contains("\nZq9"), "{answer}");
}

#[test]
fn an_edit_is_offered_in_its_single_form_and_answered_with_its_new_lines() {
    let ten = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\n";
    let dir = Folder::new().with("a.txt", ten);
    let plain = turn(&dir, with(&[]), vec![("edit_file", edit("three", "3"))]);
    assert_eq!(plain.ok(), "Edited a.txt.\n3");
    assert_eq!(*plain.spec("edit_file"), EditFileTool.spec());
    let list = turn(&dir, with(&[]), vec![("edit_file", json!({"path": "a.txt", "edits": [{"old_text": "two", "new_text": "2"}]}))]);
    assert!(list.error().contains("It does not take 'edits'. edit_file takes: path (string, required), old_text"), "{}", list.error());
}
