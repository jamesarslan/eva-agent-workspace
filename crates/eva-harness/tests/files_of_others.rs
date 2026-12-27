//! The file tools lose nothing that somebody else put into a file, and nothing of what the file is.
//! Each of these went wrong in another terminal agent.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

use eva_harness::{
    ApprovalGate, ApprovalOutcome, ApprovalPolicy, FinishReason, Harness, HarnessConfig, HarnessError, Message, Model, ModelReply, Session, ToolCall, ToolSpec, Workspace,
};
use serde_json::{json, Value};

/// What a person or another program does before the model answers, and its answer.
type Step = (Box<dyn Fn(&Path) + Send>, ModelReply);

struct Script<'a>(Mutex<VecDeque<Step>>, &'a Path);

impl Model for Script<'_> {
    fn complete(&self, _: &[Message], _: &[ToolSpec], _: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
        let (meanwhile, reply) = self.0.lock().unwrap().pop_front().expect("a reply for every request");
        meanwhile(self.1);
        Ok(reply)
    }
}

fn says(text: &str) -> ModelReply {
    ModelReply { content: text.into(), reasoning: None, tool_calls: Vec::new(), finish_reason: FinishReason::Stop, usage: None, provider_data: None }
}

fn call(name: &str, args: Value) -> Step {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = format!("call_{}", NEXT.fetch_add(1, Ordering::Relaxed));
    let call = ToolCall { id, name: name.into(), arguments: args.to_string(), provider_data: None };
    (Box::new(|_| {}), ModelReply { tool_calls: vec![call], finish_reason: FinishReason::ToolCalls, ..says("") })
}

fn read(path: &str) -> Step {
    call("read_file", json!({ "path": path }))
}

fn write(path: &str, content: &str) -> Step {
    call("write_file", json!({ "path": path, "content": content }))
}

fn edit(path: &str, old: &str, new: &str) -> Step {
    call("edit_file", json!({ "path": path, "old_text": old, "new_text": new }))
}

/// The same step, after somebody added a line to the file.
fn after_a_person_adds(path: &'static str, (_, reply): Step) -> Step {
    let adds = move |folder: &Path| {
        let file = folder.join(path);
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(file, text + "PERSON\n").unwrap();
    };
    (Box::new(adds), reply)
}

struct Place(PathBuf);

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Place {
    fn new(files: &[(&str, &[u8])]) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!("eva-others-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let folder = std::env::temp_dir().join(name);
        std::fs::create_dir_all(folder.join("work")).unwrap();
        for (name, bytes) in files {
            std::fs::write(folder.join("work").join(name), bytes).unwrap();
        }
        Self(folder)
    }

    fn bytes(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.0.join("work").join(name)).unwrap()
    }

    fn text(&self, name: &str) -> String {
        String::from_utf8(self.bytes(name)).unwrap()
    }

    /// One message of the person. The session comes from its file each time, as after a restart.
    /// Returns what the tools answered.
    fn turn(&self, steps: Vec<Step>) -> Vec<String> {
        self.asking(steps, ApprovalGate::allow_all())
    }

    fn asking(&self, mut steps: Vec<Step>, mut gate: ApprovalGate) -> Vec<String> {
        steps.push((Box::new(|_| {}), says("Done.")));
        let work = self.0.join("work");
        let sessions = self.0.join("sessions");
        let mut session = Session::load(&sessions, "s").or_else(|_| Session::create(&sessions, "s")).unwrap();
        let known = session.messages().len();
        let mut config = HarnessConfig::default();
        config.tuning.edit_help = true;
        let harness = Harness::new(Workspace::new(&work).unwrap(), config);
        let script = Script(Mutex::new(steps.into()), &work);
        harness
            .run_turn(&script, &mut session, "Go", &mut gate, &AtomicBool::new(false), &mut |_| {})
            .unwrap();
        let answers = session.messages()[known..].iter();
        answers.filter_map(|message| if let Message::Tool { content, .. } = message { Some(content.to_string()) } else { None }).collect()
    }
}

#[test]
fn a_new_text_for_a_file_does_not_replace_what_came_in_since() {
    let place = Place::new(&[("a.txt", b"one\ntwo\n")]);
    let answers = place.turn(vec![read("a.txt"), after_a_person_adds("a.txt", write("a.txt", "one\nTWO\n"))]);
    assert_eq!(place.text("a.txt"), "one\ntwo\nPERSON\n");
    assert!(answers[1].contains("a.txt changed after you last read or wrote it") && answers[1].contains("Read it again"), "{}", answers[1]);

    // Between two messages there is the most time for it.
    let answers = place.turn(vec![write("a.txt", "one\n")]);
    assert_eq!(place.text("a.txt"), "one\ntwo\nPERSON\n", "{answers:?}");

    place.turn(vec![read("a.txt"), write("a.txt", "one\nTWO\nPERSON\n"), write("a.txt", "one\nPERSON\n")]);
    assert_eq!(place.text("a.txt"), "one\nPERSON\n", "after a new look it is written, and what Eva wrote herself she knows");

    place.turn(vec![after_a_person_adds("a.txt", write("a.txt", "gone\n"))]);
    assert_eq!(place.text("a.txt"), "one\nPERSON\nPERSON\n");
}

#[test]
fn an_edit_that_fits_is_made_beside_the_work_of_others() {
    let place = Place::new(&[("a.txt", b"one\ntwo\n")]);
    let edited = after_a_person_adds("a.txt", edit("a.txt", "two", "TWO"));
    let answers = place.turn(vec![read("a.txt"), edited, write("a.txt", "one\nTWO\nthree\n")]);
    assert_eq!(place.text("a.txt"), "one\nTWO\nPERSON\n", "the edit did not show the model what is new: {answers:?}");
}

#[cfg(unix)]
#[test]
fn what_a_command_of_the_model_changes_does_not_stop_it() {
    let place = Place::new(&[("a.txt", b"one\n")]);
    let command = call("run_command", json!({ "program": "sh", "args": ["-c", "echo two >>a.txt"] }));
    place.turn(vec![read("a.txt"), command, write("a.txt", "one\n2\n")]);
    assert_eq!(place.text("a.txt"), "one\n2\n");
}

#[test]
fn a_model_hears_that_it_wrote_over_a_file_it_never_read() {
    let place = Place::new(&[("a.txt", b"important work\n"), ("empty.txt", b"")]);
    let answers = place.turn(vec![write("a.txt", "x\n"), write("empty.txt", "x\n"), write("new.txt", "x\n"), write("a.txt", "y\n")]);
    assert!(answers[0].contains("was there already"), "{}", answers[0]);
    assert!(answers[1..].iter().all(|answer| !answer.contains("already")), "{answers:?}");
}

#[test]
fn a_file_that_is_not_utf_8_stays_whole() {
    for bytes in [&b"caf\xe9 one\n"[..], b"\x00\x01\x02PNG"] {
        let place = Place::new(&[("a.txt", bytes)]);
        let answers = place.turn(vec![write("a.txt", "cafe two\n")]);
        assert_eq!(place.bytes("a.txt"), bytes);
        assert!(answers[0].contains("not UTF-8 text") && answers[0].contains("nothing was written"), "{}", answers[0]);
    }
}

#[cfg(unix)]
#[test]
fn a_pipe_is_not_written_to() {
    let place = Place::new(&[]);
    assert!(std::process::Command::new("mkfifo").arg(place.0.join("work/p")).status().unwrap().success());
    let answers = place.turn(vec![write("p", "x"), read("p"), edit("p", "x", "y")]);
    assert!(answers.iter().all(|answer| answer.contains("not an ordinary file")), "{answers:?}");
}

#[test]
fn a_file_keeps_its_form() {
    let after = |before: &str, step: fn(&str) -> Step| {
        let place = Place::new(&[("a.txt", before.as_bytes())]);
        place.turn(vec![read("a.txt"), step("a.txt")]);
        place.text("a.txt")
    };
    assert_eq!(after("a\r\nb\nc\nd\n", |path| edit(path, "c", "c1\nc2")), "a\r\nb\nc1\nc2\nd\n");
    assert_eq!(after("a\r\nb\r\n", |path| edit(path, "a\nb", "a\nb\nc")), "a\r\nb\r\nc\r\n");
    assert_eq!(after("a\nb\n", |path| edit(path, "b", "b\r\nc")), "a\nb\nc\n");
    assert_eq!(after("a\nb\n", |path| edit(path, "b\n", "b")), "a\nb");
    assert_eq!(after("\u{feff}first\nsecond\n", |path| write(path, "FIRST\nsecond\n")), "\u{feff}FIRST\nsecond\n");
}

#[test]
fn a_line_that_only_stands_for_others_is_not_written() {
    let text = "fn a() { 0 }\nfn b() { 0 }\nfn c() { 0 }\n";
    let place = Place::new(&[("a.rs", text.as_bytes())]);
    let answers = place.turn(vec![
        read("a.rs"),
        write("a.rs", "fn a() { 1 }\n// ... rest of code unchanged ...\n"),
        write("a.rs", "fn a() { 1 }\n[... 2 more lines]\n"),
        edit("a.rs", "fn a() { 0 }", "<<<<<<< SEARCH\nfn a() { 0 }\n=======\nfn a() { 1 }\n>>>>>>> REPLACE"),
    ]);
    assert_eq!(place.text("a.rs"), text);
    assert!(answers[1].contains("stands for lines that were left out") && answers[2].contains("[... 2 more lines]"), "{answers:?}");
    assert!(answers[3].contains("a mark of another form of edits"), "{}", answers[3]);
}

#[test]
fn the_same_insertion_is_made_once() {
    let place = Place::new(&[("a.txt", b"let limit = 10;\n")]);
    let insert = || edit("a.txt", "let limit = 10;\n", "let limit = 10;\nlet step = 2;\n");
    let answers = place.turn(vec![insert(), insert()]);
    assert_eq!(place.text("a.txt").matches("step").count(), 1);
    assert!(answers[1].contains("already made in step 1") && answers[1].contains("send it once more"), "{}", answers[1]);
    place.turn(vec![insert(), insert(), insert()]);
    assert_eq!(place.text("a.txt").matches("step").count(), 3, "one of three was held back, and the next one is meant");
}

#[test]
fn a_text_that_overlaps_itself_is_not_one_place() {
    let place = Place::new(&[("a.txt", b"aaa\n")]);
    let answers = place.turn(vec![edit("a.txt", "aa", "b")]);
    assert!(answers[0].contains("matched 2 times"), "{}", answers[0]);
    place.turn(vec![call("edit_file", json!({ "path": "a.txt", "old_text": "aa", "new_text": "b", "replace_all": true }))]);
    assert_eq!(place.text("a.txt"), "ba\n");
}

#[test]
fn a_miss_names_the_form_that_the_text_came_in() {
    let place = Place::new(&[("a.txt", b"a\nb\nif (a < b && c) {}\n")]);
    for (old, why) in [
        ("a\\nb", "real line breaks"),
        ("if (a &lt; b &amp;&amp; c) {}", "&lt;"),
        ("-a\n+A", "the - and + of a patch"),
        ("nothing like it here", "close to it"),
    ] {
        let answers = place.turn(vec![edit("a.txt", old, "x")]);
        assert!(answers[0].contains(why) && answers[0].starts_with("refused to edit"), "{old}: {}", answers[0]);
    }
}

#[test]
fn a_reading_step_that_the_rule_names_is_asked_about() {
    let place = Place::new(&[(".env", b"KEY=only-here\n"), ("a.txt", b"one\n")]);
    let gate = ApprovalGate::with_outcome(ApprovalPolicy::AskAllChanges, |request| ApprovalOutcome::Declined(Some(format!("not {}", request.tool_name))))
        .with_asked_reads(Some(|request| request.arguments["path"] == ".env"));
    let answers = place.asking(vec![read(".env"), read("a.txt")], gate);
    assert!(answers[0].contains("not read_file") && !answers[0].contains("only-here"), "{}", answers[0]);
    assert!(answers[1].contains("one"), "{}", answers[1]);
}

#[test]
fn a_search_in_a_folder_leaves_out_what_it_would_ask_about() {
    let place = Place::new(&[(".env", b"KEY=only-here\n"), ("a.txt", b"KEY is read here\n")]);
    let search = |args: Value| call("search_files", args);
    let gate = |policy| {
        ApprovalGate::with_outcome(policy, |_| ApprovalOutcome::Allow)
            .with_asked_reads(Some(|request| request.arguments["path"] == ".env"))
    };
    let steps = vec![search(json!({ "query": "KEY" })), search(json!({ "query": "only-here", "path": "." })), search(json!({ "query": "KEY", "path": ".env" }))];
    let answers = place.asking(steps, gate(ApprovalPolicy::AskAllChanges));
    assert!(answers[0].contains("a.txt:1: KEY is read here") && !answers[0].contains("only-here"), "{}", answers[0]);
    assert!(answers[0].contains("not searched: .env") && answers[1].contains("not searched: .env"), "{} {}", answers[0], answers[1]);
    assert!(answers[2].contains(".env:1: KEY=only-here"), "after a yes: {}", answers[2]);
    let answers = place.asking(vec![search(json!({ "query": "KEY" }))], gate(ApprovalPolicy::AllowAll));
    assert!(answers[0].contains(".env:1: KEY=only-here"), "nothing is asked there: {}", answers[0]);
}

#[test]
fn only_a_no_without_a_reason_closes_the_other_ways() {
    let place = Place::new(&[]);
    let no = |why: Option<&'static str>| ApprovalGate::with_outcome(ApprovalPolicy::AskAllChanges, move |_| ApprovalOutcome::Declined(why.map(Into::into)));
    let bare = place.asking(vec![write("a.txt", "a\n")], no(None));
    assert!(bare[0].contains("Do not reach the same by another way or with another tool."), "{}", bare[0]);
    let with_a_reason = place.asking(vec![write("a.txt", "a\n")], no(Some("use cp for it")));
    assert!(with_a_reason[0].contains("use cp for it") && !with_a_reason[0].contains("another way"), "{}", with_a_reason[0]);
}

#[cfg(unix)]
#[test]
fn signs_for_the_terminal_do_not_reach_the_model() {
    let place = Place::new(&[]);
    let answers = place.turn(vec![call("run_command", json!({ "program": "printf", "args": ["\\033[31mred\\033[0m \\342\\200\\256evil"] }))]);
    assert!(answers[0].contains("red <U+202E>evil") && !answers[0].contains(['\u{1b}', '\u{202e}']), "{}", answers[0]);
}
