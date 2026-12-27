//! A file that the model still has is not sent a second time, and it is one call away.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use eva_harness::{ApprovalGate, FinishReason, Harness, HarnessConfig, HarnessError, Message, Model, ModelReply, Session, ToolCall, ToolSpec, Workspace};
use serde_json::{json, Value};

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!("eva-again-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(path.join("work")).unwrap();
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Makes these calls one after the other. A call named "outside" stands for somebody else who
/// writes a.txt, and the call after it follows at once. "in secret" gives the file its old time back.
struct Script {
    file: PathBuf,
    calls: Vec<(&'static str, Value)>,
    next: AtomicUsize,
}

impl Model for Script {
    fn complete(&self, _: &[Message], _: &[ToolSpec], _: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
        let mut call = self.calls.get(self.next.fetch_add(1, Ordering::Relaxed));
        if let Some((who @ ("outside" | "in secret"), text)) = call {
            let time = std::fs::metadata(&self.file).and_then(|file| file.modified());
            std::fs::write(&self.file, text.as_str().unwrap()).unwrap();
            if *who == "in secret" {
                std::fs::File::options().write(true).open(&self.file).unwrap().set_modified(time.unwrap()).unwrap();
            }
            call = self.calls.get(self.next.fetch_add(1, Ordering::Relaxed));
        }
        let calls = call.map(|(name, args)| ToolCall { id: "call".into(), name: (*name).into(), arguments: args.to_string(), provider_data: None });
        Ok(ModelReply {
            content: if calls.is_none() { "Done.".into() } else { String::new() },
            reasoning: None,
            finish_reason: if calls.is_none() { FinishReason::Stop } else { FinishReason::ToolCalls },
            tool_calls: calls.into_iter().collect(),
            usage: None,
            provider_data: None,
        })
    }
}

/// What the model gets to read after each call.
fn results(calls: Vec<(&'static str, Value)>) -> Vec<String> {
    let folder = Folder::new();
    let work = folder.0.join("work");
    let mut session = Session::create(folder.0.join("sessions"), "s").unwrap();
    let harness = Harness::new(Workspace::new(&work).unwrap(), HarnessConfig { max_steps: 40, ..HarnessConfig::default() });
    let model = Script { file: work.join("a.txt"), calls, next: AtomicUsize::new(0) };
    harness.run_turn(&model, &mut session, "Go", &mut ApprovalGate::allow_all(), &AtomicBool::new(false), &mut |_| {}).unwrap();
    let results = session.messages().iter().filter_map(|message| match message {
        Message::Tool { content, .. } => Some(content.to_string()),
        _ => None,
    });
    results.collect()
}

fn rows(from: usize, to: usize) -> String {
    (from..=to).map(|n| format!("row {n} of a file that is long enough\n")).collect()
}

fn read(args: Value) -> (&'static str, Value) {
    let mut args = args;
    args["path"] = json!("a.txt");
    ("read_file", args)
}

const AGAIN: &str = "; go on with that text, or send this call once more to get it again.";

#[test]
fn lines_that_the_model_has_are_named_in_one_line_and_come_when_it_asks_once_more() {
    let part = || read(json!({"start_line": 10, "end_line": 180}));
    let results = results(vec![
        ("outside", json!(rows(1, 200))),
        read(json!({})),
        read(json!({})),
        part(),
        part(),
        read(json!({"start_line": 3, "end_line": 5})),
        ("outside", json!(rows(2, 201))),
        part(),
    ]);
    let whole = format!("{}[eva: lines 1-200 of 200]\n", rows(1, 200));
    assert_eq!(results[0], whole);
    assert_eq!(results[1], format!("You already have a.txt from step 1 and it has not changed{AGAIN}"));
    assert_eq!(results[2], format!("You already have a.txt, lines 10-180, from step 1 and it has not changed{AGAIN}"));
    assert!(results[3].starts_with(&rows(10, 180)), "{}", results[3]);
    assert!(results[4].starts_with(&rows(3, 5)), "a few lines cost less than another step: {}", results[4]);
    assert!(results[5].starts_with(&rows(11, 181)), "somebody changed the file: {}", results[5]);
}

#[test]
fn a_file_that_the_model_wrote_is_not_sent_back_until_it_changes() {
    let write = |text: String| ("write_file", json!({"path": "a.txt", "content": text}));
    let results = results(vec![
        write(rows(1, 100)),
        read(json!({})),
        read(json!({})),
        read(json!({"numbered": true})),
        ("edit_file", json!({"path": "a.txt", "old_text": "row 7 of", "new_text": "row seven of"})),
        read(json!({})),
    ]);
    assert_eq!(results[1], format!("You already have a.txt from step 1 and it has not changed{AGAIN}"));
    assert!(results[2].starts_with(&rows(1, 100)), "{}", results[2]);
    assert!(results[3].contains("   7\t| row 7 of"), "numbers are new: {}", results[3]);
    assert!(results[5].contains("\nrow seven of a file"), "the model has no text of the whole file any more: {}", results[5]);
}

#[test]
fn a_notebook_that_the_model_wrote_is_shown_as_its_cells() {
    let text = json!({"cells": [{"cell_type": "code", "metadata": {}, "outputs": [], "source": rows(1, 100)}], "metadata": {}, "nbformat": 4}).to_string();
    let read = ("read_file", json!({"path": "a.ipynb"}));
    let results = results(vec![("write_file", json!({"path": "a.ipynb", "content": text})), read.clone(), read]);
    assert!(results[1].starts_with("[eva: read from a notebook.") && results[1].contains(&rows(1, 100)), "{}", results[1]);
    assert!(results[2].starts_with("You already have a.ipynb from step 2"), "{}", results[2]);
}

#[test]
fn lines_that_did_not_fit_count_as_not_seen() {
    let results = results(vec![("outside", json!(rows(1, 900))), read(json!({})), read(json!({"start_line": 800, "end_line": 900}))]);
    assert!(results[0].contains("; truncated, call read_file with start_line="), "{}", &results[0][results[0].len() - 200..]);
    assert!(results[1].starts_with(&rows(800, 900)), "{}", results[1]);
}

/// Eva does not read a large file a second time to compare it, and a program can give a file its
/// old time back.
#[test]
fn a_large_file_that_changed_and_kept_its_size_and_time_is_sent_again() {
    let before = rows(1, 2_500);
    let after = before.replace("row 50 of", "ROW 50 of");
    let part = |from: usize, to: usize| read(json!({"start_line": from, "end_line": to}));
    let results = results(vec![
        ("outside", json!(before)),
        part(1, 100),
        ("in secret", json!(after)),
        part(1, 100),
        ("in secret", json!(before)),
        part(20, 90),
        part(20, 90),
    ]);
    assert!(results[1].contains("\nROW 50 of"), "{}", results[1]);
    // Windows does not tell Eva when a file was really changed, so only the second call shows it there.
    if cfg!(unix) {
        assert!(results[2].contains("\nrow 50 of"), "{}", results[2]);
        assert!(results[3].starts_with("You already have a.txt, lines 20-90,"), "nothing changed here: {}", results[3]);
    } else {
        assert!(results[3].contains("\nrow 50 of"), "{}", results[3]);
    }
}
