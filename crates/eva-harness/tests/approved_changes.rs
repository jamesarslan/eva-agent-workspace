//! A yes counts for the file the person saw. When it changed since, nothing is written, the model
//! hears why, and the person is asked again.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use eva_harness::{
    ApprovalDecision, ApprovalGate, ApprovalPolicy, FinishReason, Harness, HarnessConfig, HarnessError,
    HarnessEvent, Message, Model, ModelReply, Session, ToolCall, ToolSpec, TurnResult, Workspace,
};
use serde_json::{json, Value};

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!("eva-approved-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let folder = Self(std::env::temp_dir().join(name));
        std::fs::create_dir_all(folder.work()).unwrap();
        folder
    }

    fn work(&self) -> PathBuf {
        self.0.join("work")
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.work().join(name)).unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Script(Mutex<VecDeque<ModelReply>>);

impl Model for Script {
    fn complete(&self, _: &[Message], _: &[ToolSpec], _: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
        Ok(self.0.lock().unwrap().pop_front().expect("a reply for every request"))
    }
}

/// One reply with these calls.
fn calls(sent: &[(&str, Value)]) -> ModelReply {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let tool_calls = sent
        .iter()
        .map(|(name, args)| ToolCall {
            id: format!("call_{}", NEXT.fetch_add(1, Ordering::Relaxed)),
            name: (*name).into(),
            arguments: args.to_string(),
            provider_data: None,
        })
        .collect();
    ModelReply { tool_calls, finish_reason: FinishReason::ToolCalls, ..says("") }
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

fn write(path: &str) -> (&'static str, Value) {
    ("write_file", json!({ "path": path, "content": "new\n" }))
}

fn edit(path: &str) -> (&'static str, Value) {
    ("edit_file", json!({ "path": path, "old_text": "one", "new_text": "two" }))
}

struct Played {
    result: TurnResult,
    /// The text of each tool result, and whether it was an error.
    results: Vec<(String, bool)>,
    events: Vec<HarnessEvent>,
    asked: usize,
}

/// One turn in which the person always says yes. `meanwhile` happens while question `n` is open.
fn play(folder: &Folder, replies: Vec<ModelReply>, meanwhile: impl Fn(usize, &Path) + Send + 'static) -> Played {
    let asked = Arc::new(AtomicUsize::new(0));
    let (count, work) = (Arc::clone(&asked), folder.work());
    let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, move |_| {
        meanwhile(count.fetch_add(1, Ordering::Relaxed) + 1, &work);
        ApprovalDecision::Allow
    });
    let harness = Harness::new(Workspace::new(folder.work()).unwrap(), HarnessConfig::default());
    let mut session = Session::create(folder.0.join("sessions"), "s").unwrap();
    let mut events = Vec::new();
    let script = Script(Mutex::new(replies.into()));
    let result = harness
        .run_turn(&script, &mut session, "Go", &mut gate, &AtomicBool::new(false), &mut |e| events.push(e.clone()))
        .unwrap();
    let results = session
        .messages()
        .iter()
        .filter_map(|message| match message {
            Message::Tool { content, is_error, .. } => Some((content.to_string(), *is_error)),
            _ => None,
        })
        .collect();
    Played { result, results, events, asked: asked.load(Ordering::Relaxed) }
}

#[test]
fn an_approved_change_is_asked_again_when_the_file_changed_meanwhile() {
    for call in [write("a.txt"), edit("a.txt")] {
        let folder = Folder::new();
        std::fs::write(folder.work().join("a.txt"), "one\n").unwrap();
        let replies = vec![calls(&[call.clone()]), calls(&[call.clone()]), says("Done.")];
        let played = play(&folder, replies, |n, work| {
            if n == 1 {
                std::fs::write(work.join("a.txt"), "one, and newer work\n").unwrap();
            }
        });
        let (refusal, is_error) = &played.results[0];
        assert!(*is_error && refusal.contains("a.txt changed after the user was asked"), "{refusal}");
        assert!(refusal.contains("nothing was written") && refusal.contains("Read it again"), "{refusal}");
        assert!(!played.results[1].1, "the second yes counts: {}", played.results[1].0);
        assert_eq!((played.asked, played.result.answer.as_str()), (2, "Done."), "{}", call.0);
        let shown = played.events.iter().find_map(|event| match event {
            HarnessEvent::ToolFinished { ok: false, summary, .. } => Some(summary.clone()),
            _ => None,
        });
        assert!(shown.unwrap().contains("changed after you were asked"));
    }
}

#[test]
fn the_newer_work_stays_when_the_model_does_not_ask_again() {
    let folder = Folder::new();
    std::fs::write(folder.work().join("a.txt"), "one\n").unwrap();
    let played = play(&folder, vec![calls(&[write("a.txt")]), says("Not done.")], |_, work| {
        std::fs::write(work.join("a.txt"), "newer work\n").unwrap();
    });
    assert_eq!((played.asked, folder.read("a.txt").as_str()), (1, "newer work\n"));
}

#[test]
fn a_file_that_appeared_or_went_away_is_a_change() {
    let folder = Folder::new();
    let played = play(&folder, vec![calls(&[write("sub/new.txt")]), says("Not done.")], |_, work| {
        std::fs::create_dir(work.join("sub")).unwrap();
        std::fs::write(work.join("sub/new.txt"), "from somebody else\n").unwrap();
    });
    assert!(played.results[0].0.contains("sub/new.txt was created after the user was asked"), "{}", played.results[0].0);
    assert_eq!(folder.read("sub/new.txt"), "from somebody else\n");

    let folder = Folder::new();
    std::fs::write(folder.work().join("a.txt"), "one\n").unwrap();
    let played = play(&folder, vec![calls(&[write("a.txt")]), says("Not done.")], |_, work| {
        std::fs::rename(work.join("a.txt"), work.join("b.txt")).unwrap();
    });
    assert!(played.results[0].0.contains("a.txt was moved or removed after the user was asked"), "{}", played.results[0].0);
    assert!(!folder.work().join("a.txt").exists());
}

#[test]
fn a_folder_that_was_moved_away_is_a_change() {
    let folder = Folder::new();
    std::fs::create_dir(folder.work().join("sub")).unwrap();
    let played = play(&folder, vec![calls(&[write("sub/new.txt")]), says("Not done.")], |_, work| {
        std::fs::rename(work.join("sub"), work.join("elsewhere")).unwrap();
    });
    assert!(played.results[0].1 && played.results[0].0.contains("The folder of sub/new.txt changed"), "{}", played.results[0].0);
    assert!(!folder.work().join("sub").exists());
}

#[cfg(unix)]
#[test]
fn a_yes_for_a_link_counts_for_the_file_it_led_to() {
    let folder = Folder::new();
    for name in ["a.txt", "b.txt"] {
        std::fs::write(folder.work().join(name), "one\n").unwrap();
    }
    let link = folder.work().join("current.txt");
    std::os::unix::fs::symlink("a.txt", &link).unwrap();
    let played = play(&folder, vec![calls(&[edit("current.txt")]), says("Not done.")], |_, work| {
        std::fs::remove_file(work.join("current.txt")).unwrap();
        std::os::unix::fs::symlink("b.txt", work.join("current.txt")).unwrap();
    });
    // The question named that file, and not the link.
    assert!(played.results[0].0.starts_with("Edited a.txt"), "{}", played.results[0].0);
    assert_eq!((folder.read("a.txt").as_str(), folder.read("b.txt").as_str()), ("two\n", "one\n"));
}

#[test]
fn what_did_not_change_the_file_does_not_ask_again() {
    let folder = Folder::new();
    std::fs::write(folder.work().join("a.txt"), "one\n").unwrap();
    // Saved again with the same text, and another file changed.
    let same = |_: usize, work: &Path| {
        let text = std::fs::read_to_string(work.join("a.txt")).unwrap();
        std::fs::write(work.join("a.txt"), text).unwrap();
        std::fs::write(work.join("b.txt"), "other\n").unwrap();
    };
    let twice = calls(&[edit("a.txt"), ("edit_file", json!({ "path": "a.txt", "old_text": "two", "new_text": "three" }))]);
    let played = play(&folder, vec![twice, says("Done.")], same);
    assert!(played.results.iter().all(|(_, is_error)| !is_error), "{:?}", played.results);
    assert_eq!((played.asked, folder.read("a.txt").as_str()), (2, "three\n"));
}

/// Opening a file in an app or changing who may read it moves the time that the system keeps.
#[cfg(unix)]
#[test]
fn a_large_file_that_was_only_looked_at_does_not_ask_again() {
    use std::os::unix::fs::PermissionsExt;
    let folder = Folder::new();
    let large = format!("one\\n{}", "a line of a large file\\n".repeat(4_000));
    std::fs::write(folder.work().join("a.txt"), &large).unwrap();
    let looked_at = |_: usize, work: &Path| {
        std::fs::set_permissions(work.join("a.txt"), std::fs::Permissions::from_mode(0o600)).unwrap();
    };
    let played = play(&folder, vec![calls(&[edit("a.txt")]), says("Done.")], looked_at);
    assert!(!played.results[0].1, "{:?}", played.results);
    assert_eq!((played.asked, folder.read("a.txt")), (1, large.replacen("one", "two", 1)));
}

#[test]
fn a_file_that_keeps_changing_is_never_held_against_the_call() {
    let folder = Folder::new();
    std::fs::write(folder.work().join("a.txt"), "one\n").unwrap();
    let replies = (0..5).map(|_| calls(&[write("a.txt")])).chain([says("Done.")]).collect();
    let played = play(&folder, replies, |n, work| {
        if n < 5 {
            std::fs::write(work.join("a.txt"), format!("newer work {n}\n")).unwrap();
        }
    });
    assert_eq!((played.asked, folder.read("a.txt").as_str()), (5, "new\n"));
    assert_eq!(played.result.repeated_failures, 0);
}

/// The person, the record and the tool all read one name of a file, however the model wrote it.
#[test]
fn a_file_has_one_name_in_the_question_and_in_the_record() {
    let folder = Folder::new();
    let whole = |name: &str| folder.work().join(name).display().to_string();
    let replies = vec![
        calls(&[write(&whole("made/a.txt"))]),
        calls(&[edit(&whole("../outside.txt"))]),
        calls(&[("read_file", json!({ "path": "made/a.txt" })), ("list_dir", json!({ "path": whole("") }))]),
        says("Done."),
    ];
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, move |request| {
        log.lock().unwrap().push(request.arguments["path"].clone());
        ApprovalDecision::Allow
    });
    let harness = Harness::new(Workspace::new(folder.work()).unwrap(), HarnessConfig::default());
    let mut session = Session::create(folder.0.join("sessions"), "s").unwrap();
    let mut events = Vec::new();
    let script = Script(Mutex::new(replies.into()));
    harness
        .run_turn(&script, &mut session, "Go", &mut gate, &AtomicBool::new(false), &mut |e| events.push(e.clone()))
        .unwrap();
    assert_eq!(folder.read("made/a.txt"), "new\n");
    // Nobody is asked about a path outside, because a yes would change nothing.
    assert_eq!(*seen.lock().unwrap(), ["made/a.txt"]);
    let started: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::ToolStarted { summary, .. } => Some(summary.as_str()),
            _ => None,
        })
        .collect();
    let work = folder.work().display().to_string();
    let inside: Vec<_> = started.iter().filter(|summary| !summary.starts_with("Editing ")).collect();
    assert_eq!(inside.len(), 3, "{started:?}");
    assert!(inside.iter().all(|summary| !summary.contains(&work)), "{started:?}");
}

/// Whoever judges a call reads which file it is about. A link, another spelling of the folder and a
/// reply that was cut off hide nothing.
#[cfg(unix)]
#[test]
fn a_link_and_a_cut_reply_do_not_hide_which_file_is_meant() {
    use std::os::unix::fs::symlink;
    let folder = Folder::new();
    let work = folder.work();
    std::fs::create_dir_all(work.join(".git/hooks")).unwrap();
    std::fs::write(work.join(".env"), "KEY=1\n").unwrap();
    std::fs::write(folder.0.join("outside.txt"), "one\n").unwrap();
    symlink(&work, folder.0.join("other")).unwrap();
    symlink(".env", work.join("link-env")).unwrap();
    symlink(".git/hooks/post-commit", work.join("link-new")).unwrap();
    symlink(".git", work.join("dir")).unwrap();
    symlink("../outside.txt", work.join("out")).unwrap();
    let other = |name: &str| folder.0.join("other").join(name).display().to_string();
    let reads = calls(&[("read_file", json!({ "path": "link-env" }))]);
    let cut = |name: &str| ModelReply { finish_reason: FinishReason::Length, ..calls(&[write(name), write("last.txt")]) };
    let names = [other(".git/hooks/one"), "link-env".into(), "link-new".into(), "dir/hooks/two".into(), "out".into(), "plain.txt".into()];
    let replies = std::iter::once(reads).chain(names.iter().map(|name| cut(name))).chain([says("Done.")]).collect::<VecDeque<_>>();

    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, move |request| {
        log.lock().unwrap().push(request.arguments["path"].as_str().unwrap().to_string());
        ApprovalDecision::Allow
    });
    let harness = Harness::new(Workspace::new(&work).unwrap(), HarnessConfig::default());
    let mut session = Session::create(folder.0.join("sessions"), "s").unwrap();
    harness
        .run_turn(&Script(Mutex::new(replies)), &mut session, "Go", &mut gate, &AtomicBool::new(false), &mut |event| {
            if let HarnessEvent::ToolStarted { name, summary, .. } = event {
                assert!(name != "read_file" || summary.ends_with(" .env"), "{summary}");
            }
        })
        .unwrap();
    let mut seen = seen.lock().unwrap().clone();
    seen.retain(|name| name != "last.txt");
    assert_eq!(seen, [".git/hooks/one", ".env", ".git/hooks/post-commit", ".git/hooks/two", "out", "plain.txt"]);
    assert_eq!(std::fs::read_to_string(folder.0.join("outside.txt")).unwrap(), "one\n");
}
