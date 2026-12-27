//! What a person does with a conversation between two messages, without a turn: look at what fills
//! it, make it shorter, take back what was changed, and ask something on the side.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use eva_harness::{
    glance, hold, Back, FinishReason, Harness, HarnessConfig, HarnessError, Held, Kept, LastChange, Message, Model, ModelReply, Session, Shortened, ToolSpec, Workspace,
};
use eva_router::{Lane, ModelPurpose};
use serde_json::{json, Value};

use crate::work_sessions::WorkSessionError;

static ACTIVE_UNDOS: LazyLock<Mutex<HashMap<String, usize>>> = LazyLock::new(Mutex::default);

/// Marks an undo or redo as under way until dropped (including on unwind).
pub(crate) struct UndoGuard {
    key: String,
}

impl UndoGuard {
    pub(crate) fn begin(key: impl Into<String>) -> Self {
        let key = key.into();
        let mut map = ACTIVE_UNDOS.lock().unwrap_or_else(|p| p.into_inner());
        *map.entry(key.clone()).or_insert(0) += 1;
        Self { key }
    }
}

impl Drop for UndoGuard {
    fn drop(&mut self) {
        let mut map = ACTIVE_UNDOS.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(count) = map.get_mut(&self.key) {
            if *count <= 1 {
                map.remove(&self.key);
            } else {
                *count -= 1;
            }
        }
    }
}

pub(crate) fn undo_in_progress(key: &str) -> bool {
    ACTIVE_UNDOS.lock().unwrap_or_else(|p| p.into_inner()).contains_key(key)
}

/// While a turn or another of these runs.
pub(crate) const BUSY: &str = "Eva is at work here. Try again when she is done.";
pub(crate) const OTHER_CHANGE: &str = "Eva changed files again since then. Look at the newest change.";
const NOTHING: &str = "Nothing was said here yet.";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum UndoError {
    Busy,
    OpenInTerminal,
    OtherChange,
    NotNow(String),
}

impl From<UndoError> for WorkSessionError {
    fn from(err: UndoError) -> Self {
        match err {
            UndoError::Busy => WorkSessionError::conflict("busy", BUSY),
            UndoError::OpenInTerminal => WorkSessionError::conflict("open_in_terminal", crate::work_sessions::adopt::OPEN),
            UndoError::OtherChange => WorkSessionError::conflict("other_change", OTHER_CHANGE),
            UndoError::NotNow(why) => WorkSessionError::conflict("not_now", why),
        }
    }
}

pub(crate) struct UndoDone {
    pub(crate) body: Value,
    pub(crate) changed_files: usize,
    pub(crate) change: Option<LastChange>,
}
const NO_MODEL: &str = "The model did not answer. Nothing was changed.";
const ASIDE: &str = "\n\nThe person asks a short question on the side. Answer it briefly from what you know and from this conversation. You have no tools for it. The question and your answer are not kept, so do not promise to do anything.";

/// Asks a model with a system text, what was said before, and the question.
pub(crate) type Answers<'a> = &'a (dyn Fn(&str, &[(String, String)], &str) -> Option<String> + Sync);

/// One saved conversation of Eva Native.
pub(crate) struct Quiet {
    dir: PathBuf,
    id: String,
    /// The folder Eva worked in, when the conversation does not say it itself.
    root: Option<PathBuf>,
}

impl Quiet {
    pub(crate) fn work(data: &Path, id: &str, root: &Path) -> Self {
        Self { dir: data.join("work-native"), id: id.into(), root: Some(root.into()) }
    }

    /// The conversation that Eva Native goes on with in this chat. It has a new file after the
    /// settings of the agent changed or another program answered; the newest is the one in use.
    pub(crate) fn chat(data: &Path, agent: &str, thread: &str) -> Option<Self> {
        let newest = crate::chat_history::session_files(data, agent, thread).into_iter().next()?;
        let dir = newest.parent()?.to_path_buf();
        let id = newest.file_stem()?.to_str()?.to_string();
        Some(Self { dir, id, root: None })
    }

    fn session_path(&self) -> PathBuf {
        self.dir.join(format!("{}.jsonl", self.id))
    }

    fn load(&self) -> Result<Session, String> {
        Session::load(&self.dir, &self.id).map_err(|_| NOTHING.to_string())
    }

    fn root(&self, session: &Session) -> Result<PathBuf, String> {
        self.root.clone().or_else(|| session.workspace().map(PathBuf::from)).ok_or_else(|| "This conversation has no folder.".to_string())
    }

    fn hold(&self) -> Result<Held, String> {
        hold(&self.dir, &self.id, "eva-d").map_err(|_| BUSY.to_string())
    }

    fn hold_for_undo(&self) -> Result<Held, UndoError> {
        match hold(&self.dir, &self.id, "eva-d") {
            Ok(held) => Ok(held),
            Err(used) if used.by == "eva-d" => Err(UndoError::Busy),
            Err(_) => Err(UndoError::OpenInTerminal),
        }
    }

    /// Current change summary (and optionally diff rows), scrubbed for secrets. Takes no lock, except
    /// to finish what an Eva that was killed left.
    pub(crate) fn change(&self, lines: bool, safe: impl Fn(&str) -> String) -> Option<LastChange> {
        let path = self.session_path();
        let root = self
            .root
            .clone()
            .or_else(|| glance(&path).and_then(|info| info.workspace).map(PathBuf::from))?;
        let kept = Kept::beside(&path);
        if kept.was_cut_off() {
            // Only with the right to write: somebody else may be at work in this conversation.
            let _ = self.hold().map(|_held| kept.finish_cut_off());
        }
        let change = kept.last_change(&self.id, &root, lines)?;
        Some(scrub_change(change, safe))
    }

    /// Take the changes of the last message back, or with `redo` the last undo. With `look` only say
    /// what would happen. When `expected` is set, act only on that change id.
    pub(crate) fn undo(
        &self,
        redo: bool,
        look: bool,
        expected: Option<&str>,
        also: &[String],
        safe: impl Fn(&str) -> String,
    ) -> Result<UndoDone, UndoError> {
        let _held = self.hold_for_undo()?;
        let session = match self.load() {
            Ok(session) => session,
            Err(why) => return Err(if expected.is_some() { UndoError::OtherChange } else { UndoError::NotNow(why) }),
        };
        let root = self.root(&session).map_err(UndoError::NotNow)?;
        let kept = Kept::beside(session.path());
        kept.finish_cut_off();
        if let Some(expected) = expected {
            let Some(current) = kept.last_change(&self.id, &root, false) else {
                return Err(UndoError::OtherChange);
            };
            if current.id != expected {
                return Err(UndoError::OtherChange);
            }
            if (!redo && current.undone) || (redo && !current.undone) {
                let change = scrub_change(current, &safe);
                return Ok(UndoDone {
                    body: json!({
                        "already": true,
                        "files": [],
                        "commands": [],
                        "later_commands": [],
                        "change": change,
                    }),
                    changed_files: 0,
                    change: Some(change),
                });
            }
        }
        let turn = kept.last_turn();
        let rounds = turn.filter(|_| !redo).map_or(1, |turn| session.rounds(turn));
        let later_commands: Vec<String> = if redo {
            Vec::new()
        } else {
            kept.later_commands(&session).into_iter().map(|line| safe(&line)).collect()
        };
        let files = if redo {
            kept.redo(&root, look)
        } else {
            kept.undo(&root, None, look, &|path| also.iter().any(|p| p == path))
        };
        let mut files: Vec<Back> = files.map_err(|why| UndoError::NotNow(format!("Eva could not do that: {why}")))?;
        let commands: Vec<String> = turn
            .filter(|_| !redo && !files.is_empty())
            .map(|turn| kept.undo_commands(&session, turn, &files).into_iter().map(|line| safe(&line)).collect())
            .unwrap_or_default();
        for back in &mut files {
            back.path = safe(&back.path);
            back.stays = safe(&back.stays);
        }
        let changed_files = if look {
            0
        } else {
            files.iter().filter(|back| back.stays.is_empty()).count()
        };
        let change = kept.last_change(&self.id, &root, false).map(|c| scrub_change(c, &safe));
        Ok(UndoDone {
            body: json!({
                "files": files,
                "commands": commands,
                "later_commands": later_commands,
                "rounds": rounds,
                "change": change,
            }),
            changed_files,
            change,
        })
    }

    /// The parts of the conversation in tokens, as Eva counts them.
    pub(crate) fn parts(&self) -> Result<Value, String> {
        let parts = self.load()?.parts();
        Ok(json!({"instructions": parts.instructions, "conversation": parts.conversation}))
    }

    pub(crate) fn shorten(&self, answers: Answers<'_>, focus: Option<&str>) -> Result<Option<Shortened>, String> {
        let _held = self.hold()?;
        let mut session = self.load()?;
        let root = self.root(&session)?;
        let workspace = Workspace::new(&root).map_err(|_| format!("There is no folder {} any more.", root.display()))?;
        let harness = Harness::new(workspace, HarnessConfig::default());
        let failed = AtomicBool::new(false);
        let model = Plain { answers, failed: &failed };
        let done = harness.shorten_now_with(&model, &mut session, focus, &AtomicBool::new(false)).map_err(|e| e.to_string())?;
        match done {
            None if failed.load(Ordering::Acquire) => Err(NO_MODEL.into()),
            done => Ok(done),
        }
    }

    /// An answer that is not kept. It also works while a turn runs.
    pub(crate) fn aside(&self, question: &str, answers: Answers<'_>) -> Result<String, String> {
        let session = self.load()?;
        let mut view = session.view();
        view.push(Message::user(question));
        let (system, history, asked) = flat(&view);
        answers(&format!("{system}{ASIDE}"), &history, &asked).ok_or_else(|| NO_MODEL.to_string())
    }
}

pub(crate) fn scrub_change(mut change: LastChange, safe: impl Fn(&str) -> String) -> LastChange {
    change.tests.line = safe(&change.tests.line);
    for line in &mut change.missed {
        *line = safe(line);
    }
    for file in &mut change.files {
        file.path = safe(&file.path);
        file.note = safe(&file.note);
        file.stays = safe(&file.stays);
        if !file.rows.is_empty() {
            let count = file.rows.len();
            let rows = crate::shown_change::without_secrets(std::mem::take(&mut file.rows), &safe).unwrap_or_default();
            file.more += count - rows.len();
            file.rows = rows;
        }
    }
    change
}

/// Wait until what a person does with the conversation is over, then keep it for a turn. A program
/// other than Eva keeps it for as long as it likes, so there is no waiting for that.
pub(crate) fn keep(dir: &Path, id: &str, cancel: &AtomicBool) -> Result<Held, &'static str> {
    loop {
        match hold(dir, id, "eva-d") {
            Ok(held) => return Ok(held),
            Err(used) if used.by == "eva-d" && !cancel.load(Ordering::Acquire) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => return Err(crate::work_sessions::adopt::OPEN),
        }
    }
}

/// Ask these models, in their order, without tools.
pub(crate) fn ask(lanes: &[Lane], agent: &str, system: &str, history: &[(String, String)], asked: &str) -> Option<String> {
    let reply = crate::router::chat_with_lanes(
        lanes, agent, ModelPurpose::Reasoning, system, history, asked, &crate::router::no_progress, crate::router::DEFAULT_MAX_OUTPUT_TOKENS,
    );
    let said = eva_router::strip_thinking(&reply.content).trim().to_string();
    (reply.tier_used != "offline" && !said.is_empty()).then_some(said)
}

/// A model that only reads and writes text, which every kind of model can.
struct Plain<'a> {
    answers: Answers<'a>,
    failed: &'a AtomicBool,
}

impl Model for Plain<'_> {
    fn complete(&self, messages: &[Message], _: &[ToolSpec], on_text: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
        let (system, history, asked) = flat(messages);
        let Some(said) = (self.answers)(&system, &history, &asked) else {
            self.failed.store(true, Ordering::Release);
            return Err(HarnessError::Model(NO_MODEL.into()));
        };
        on_text(&said);
        Ok(ModelReply { content: said, reasoning: None, tool_calls: Vec::new(), finish_reason: FinishReason::Stop, usage: None, provider_data: None })
    }
}

fn flat(messages: &[Message]) -> (String, Vec<(String, String)>, String) {
    let (mut system, mut rest) = (Vec::new(), Vec::<(String, String)>::new());
    for message in messages {
        let (who, text) = match message {
            Message::System { content } => {
                system.push(content.to_string());
                continue;
            }
            Message::User { content, .. } => ("user", content.to_string()),
            Message::Assistant { content, tool_calls, .. } => {
                let calls = tool_calls.iter().map(|call| format!("[Called {} with {}]", call.name, call.arguments));
                ("assistant", std::iter::once(content.to_string()).chain(calls).filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n"))
            }
            Message::Tool { content, name, .. } => ("user", format!("[Result of {name}]\n{content}")),
        };
        match rest.last_mut().filter(|last| last.0 == who) {
            Some(last) => last.1 = format!("{}\n\n{text}", last.1),
            None => rest.push((who.into(), text)),
        }
    }
    let asked = if rest.last().is_some_and(|last| last.0 == "user") { rest.pop().map(|last| last.1).unwrap_or_default() } else { String::new() };
    (system.join("\n\n"), rest, asked)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("eva-quiet-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("demo-repo")).unwrap();
        dir.canonicalize().unwrap()
    }

    #[test]
    fn the_newest_conversation_of_a_chat_is_looked_at_and_shortened() {
        let data = folder("chat");
        let root = data.join("demo-repo");
        let start = super::super::session_id_for_thread("eva", "t1");
        assert!(Quiet::chat(&data, "eva", "t1").is_none());
        for id in [start.clone(), format!("{start}_agent_2")] {
            let mut session = Session::create_with_metadata(data.join("harness-sessions"), &id, &root.display().to_string(), "demo").unwrap();
            session.append_message(Message::system("You are Eva.")).unwrap();
            for n in 0..8 {
                session.append_message(Message::user(format!("Question {n}"))).unwrap();
                session.append_message(Message::assistant(format!("Answer {n} of {id}. ").repeat(200), None, vec![])).unwrap();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let quiet = Quiet::chat(&data, "eva", "t1").unwrap();
        assert!(quiet.id.ends_with("_agent_2"));

        let answer = quiet.aside("What is this?", &|system, history, asked| {
            assert!(system.starts_with("You are Eva.") && system.contains("on the side") && history.len() == 16 && asked == "What is this?");
            Some("A test.".into())
        });
        assert_eq!(answer.unwrap(), "A test.");
        assert_eq!(quiet.load().unwrap().messages().len(), 17, "nothing of it is kept");

        assert_eq!(quiet.shorten(&|_, _, _| None, None).unwrap_err(), NO_MODEL);
        let before = quiet.parts().unwrap()["conversation"].as_u64().unwrap();
        let done = quiet.shorten(&|_, _, _| Some("They asked eight questions.".into()), Some("keep the names")).unwrap().unwrap();
        assert!(done.after < done.before && quiet.parts().unwrap()["conversation"].as_u64().unwrap() < before / 2);

        let held = keep(&quiet.dir, &quiet.id, &AtomicBool::new(false)).unwrap();
        assert_eq!(quiet.shorten(&|_, _, _| None, None).unwrap_err(), BUSY);
        assert_eq!(quiet.undo(false, true, None, &[], |s| s.to_string()).err(), Some(UndoError::Busy));
        drop(held);
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn an_undo_names_the_files_and_the_commands_of_the_message() {
        let data = folder("undo");
        let root = data.join("demo-repo");
        let mut session = Session::create(data.join("work-native"), "ws_1").unwrap();
        session.append_message(Message::user("Write it and test it")).unwrap();
        let run = eva_harness::ToolCall { id: "a".into(), name: "run_command".into(), arguments: r#"{"program":"cargo","args":["test"]}"#.into(), provider_data: None };
        session.append_message(Message::assistant("", None, vec![run])).unwrap();
        Kept::beside(session.path()).write(1, "b", &root.join("new.rs"), "new.rs", "one\n").unwrap();
        let quiet = Quiet::work(&data, "ws_1", &root);
        let plain = |s: &str| s.to_string();
        let look = quiet.undo(false, true, None, &[], plain).unwrap().body;
        assert_eq!((&look["files"][0]["path"], &look["commands"][0]), (&json!("new.rs"), &json!("cargo test")));
        assert!(root.join("new.rs").exists(), "looking changes nothing");
        assert_eq!(look["rounds"], 1);
        // After a check that failed Eva goes on by herself with the same job.
        session.append_message(Message::user(format!("{} You are not done yet.", eva_turns::FROM_EVA))).unwrap();
        Kept::beside(session.path()).write(1, "c", &root.join("more.rs"), "more.rs", "two\n").unwrap();
        let look = quiet.undo(false, true, None, &[], plain).unwrap().body;
        assert_eq!((look["files"].as_array().unwrap().len(), &look["rounds"]), (2, &json!(2)));
        quiet.undo(false, false, None, &[], plain).unwrap();
        assert!(!root.join("new.rs").exists() && !root.join("more.rs").exists() && quiet.undo(false, true, None, &[], plain).unwrap().body["files"] == json!([]));
        assert_eq!(quiet.undo(true, false, None, &[], plain).unwrap().body["files"][0]["path"], "new.rs");
        assert!(root.join("new.rs").exists());
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn chat_uses_strict_session_files_ignoring_loose_names() {
        let data = folder("strict");
        let root = data.join("demo-repo");
        let dir = data.join("harness-sessions");
        let start = super::super::session_id_for_thread("eva", "t2");
        Session::create_with_metadata(&dir, &format!("{start}_agent_2"), &root.display().to_string(), "demo").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        // A non-numeric or unrelated suffix must not be mistaken for a newer version of the chat.
        Session::create_with_metadata(&dir, &format!("{start}_agent_extra"), &root.display().to_string(), "demo").unwrap();
        let quiet = Quiet::chat(&data, "eva", "t2").unwrap();
        assert_eq!(quiet.id, format!("{start}_agent_2"));
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn undo_by_change_id_is_idempotent_refuses_other_id_and_scrubs_secrets() {
        let data = folder("by-id");
        let root = data.join("demo-repo");
        let mut session = Session::create_with_metadata(data.join("work-native"), "ws_2", &root.display().to_string(), "demo").unwrap();
        session.append_message(Message::user("Turn 1")).unwrap();
        Kept::beside(session.path()).for_answer("10").write(1, "a", &root.join("first.rs"), "first.rs", "one\n").unwrap();
        session.append_message(Message::user("Turn 2")).unwrap();
        let cmd = eva_harness::ToolCall {
            id: "r1".into(),
            name: "run_command".into(),
            arguments: r#"{"program":"sh","args":["-c","TOKEN=SECRET_VAL cargo test"]}"#.into(),
            provider_data: None,
        };
        session.append_message(Message::assistant("", None, vec![cmd])).unwrap();
        let kept = Kept::beside(session.path()).for_answer("20");
        kept.write(2, "b", &root.join("second.rs"), "dir/SECRET_VAL.rs", "line1\nSECRET_VAL\nmulti_a\nmulti_b\n").unwrap();
        kept.saw_command(
            2,
            "r1",
            &json!({"program": "sh", "args": ["-c", "KEY=SECRET_VAL cargo test"]}),
            &eva_harness::ToolOutput::ok("exit status: 0\nrunning 1 test\ntest result: ok. 1 passed; 0 failed\n", "exit 0"),
        );

        let hide = |text: &str| text.replace("SECRET_VAL", "[hidden]").replace("multi_a\nmulti_b", "[hidden]");
        let quiet = Quiet::work(&data, "ws_2", &root);

        let shown = quiet.change(true, hide).unwrap();
        let id = shown.id.clone();
        assert_eq!(shown.answer, "20");
        assert!(!shown.undone);
        assert_eq!(shown.files[0].path, "dir/[hidden].rs");
        assert_eq!(shown.tests.line, "cargo test");
        // Multi-line secret collapsed lines so without_secrets dropped the rows and counted them in `more`.
        assert!(shown.files[0].rows.is_empty() && shown.files[0].more == 4, "{:?}", shown.files[0]);

        // Wrong id is refused.
        assert_eq!(quiet.undo(false, false, Some("0000000000000000"), &[], hide).err(), Some(UndoError::OtherChange));
        assert!(root.join("second.rs").exists());

        // First undo with id undoes turn 2 and scrubs commands.
        let done = quiet.undo(false, false, Some(&id), &[], hide).unwrap();
        assert_eq!(done.changed_files, 1);
        assert!(!root.join("second.rs").exists());
        assert_eq!(done.body["commands"], json!(["TOKEN=[hidden] cargo test"]));
        assert_eq!(done.body["change"]["id"], json!(id));
        assert_eq!(done.body["change"]["undone"], json!(true));

        // Second undo with the same id is a no-op and never touches turn 1.
        let again = quiet.undo(false, false, Some(&id), &[], hide).unwrap();
        assert_eq!(again.changed_files, 0);
        assert_eq!(again.body["already"], json!(true));
        assert_eq!(again.body["files"], json!([]));
        assert_eq!(again.body["change"]["id"], json!(id));
        assert_eq!(again.body["change"]["undone"], json!(true));
        assert!(root.join("first.rs").exists(), "turn 1 must remain untouched");

        // Redo with the same id brings turn 2 back; second redo is a no-op.
        let redone = quiet.undo(true, false, Some(&id), &[], hide).unwrap();
        assert_eq!(redone.changed_files, 1);
        assert!(root.join("second.rs").exists());
        assert_eq!(redone.body["change"]["id"], json!(id));
        assert_eq!(redone.body["change"]["undone"], json!(false));

        let redone_again = quiet.undo(true, false, Some(&id), &[], hide).unwrap();
        assert_eq!(redone_again.changed_files, 0);
        assert_eq!(redone_again.body["already"], json!(true));
        assert_eq!(redone_again.body["files"], json!([]));

        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn undo_guard_tracks_in_progress_undos_and_frees_on_drop_and_panic() {
        let key = "test:undo-guard-panic";
        assert!(!undo_in_progress(key));
        {
            let g1 = UndoGuard::begin(key);
            assert!(undo_in_progress(key));
            {
                let _g2 = UndoGuard::begin(key);
                assert!(undo_in_progress(key));
            }
            assert!(undo_in_progress(key), "still held by g1");
            drop(g1);
        }
        assert!(!undo_in_progress(key));

        let panicked = std::panic::catch_unwind(|| {
            let _g = UndoGuard::begin(key);
            assert!(undo_in_progress(key));
            panic!("boom");
        });
        assert!(panicked.is_err());
        assert!(!undo_in_progress(key), "freed after panic");
    }

    #[test]
    fn scrub_change_also_scrubs_missed_sentences() {
        let change = LastChange {
            missed: vec!["Could not keep SECRET_VAL/big.bin.".into()],
            ..LastChange::default()
        };
        let cleaned = scrub_change(change, |s| s.replace("SECRET_VAL", "[hidden]"));
        assert_eq!(cleaned.missed, vec!["Could not keep [hidden]/big.bin."]);
    }

    #[cfg(unix)]
    #[test]
    fn undo_omits_read_only_and_fully_undone_commands() {
        use eva_harness::kept::StepOf;
        use eva_harness::tool::{Tool, ToolContext};
        use eva_harness::tools::RunCommandTool;

        let data = folder("undo-cmds");
        let root = data.join("demo-repo");
        std::fs::create_dir_all(root.join("notes")).unwrap();
        std::fs::write(root.join("notes/n1.txt"), "one\n").unwrap();
        std::fs::write(root.join("notes/n2.txt"), "two\n").unwrap();

        let mut session = Session::create_with_metadata(data.join("work-native"), "ws_cmds", &root.display().to_string(), "demo").unwrap();
        let kept = Kept::beside(session.path());
        let ws = Workspace::new(&root).unwrap();
        let cancel = AtomicBool::new(false);
        let run = |turn: u64, id: &str, prog: &str, args: &[&str]| {
            let mut ctx = ToolContext::new(&ws, &cancel);
            ctx.step = Some(StepOf { kept: &kept, turn, call: id });
            let out = RunCommandTool.run(json!({"program": prog, "args": args}), &ctx);
            assert!(!out.is_error, "{}", out.content);
            eva_harness::ToolCall {
                id: id.into(),
                name: "run_command".into(),
                arguments: json!({"program": prog, "args": args}).to_string(),
                provider_data: None,
            }
        };

        // Turn 1: only `ls -la` (read-only) and `rm notes/n2.txt` (all changes come back) -> commands empty.
        session.append_message(Message::user("Remove n2 and list")).unwrap();
        let calls = vec![
            run(1, "c1", "ls", &["-la"]),
            run(1, "c2", "rm", &["notes/n2.txt"]),
        ];
        session.append_message(Message::assistant("Done.", None, calls)).unwrap();
        let quiet = Quiet::work(&data, "ws_cmds", &root);
        let look = quiet.undo(false, true, None, &[], |s| s.to_string()).unwrap().body;
        assert_eq!(look["files"][0]["path"], json!("notes/n2.txt"));
        assert_eq!(look["commands"], json!([]), "read-only and fully undone commands must be omitted: {look}");

        // Turn 2: `rm notes/n1.txt`, `ls -la`, AND `cargo --version` (may stay) -> only `cargo --version` listed.
        session.append_message(Message::user("Remove n1 and run other")).unwrap();
        let calls2 = vec![
            run(2, "c3", "ls", &["-la"]),
            run(2, "c4", "rm", &["notes/n1.txt"]),
            eva_harness::ToolCall {
                id: "c5".into(),
                name: "run_command".into(),
                arguments: json!({"program": "sh", "args": ["-c", "git status"]}).to_string(),
                provider_data: None,
            },
            eva_harness::ToolCall {
                id: "c6".into(),
                name: "run_command".into(),
                arguments: json!({"program": "cargo", "args": ["test"]}).to_string(),
                provider_data: None,
            },
        ];
        session.append_message(Message::assistant("Done.", None, calls2)).unwrap();
        let look2 = quiet.undo(false, true, None, &[], |s| s.to_string()).unwrap().body;
        assert_eq!(look2["commands"], json!(["cargo test"]), "{look2}");

        // If the deleted file cannot come back (recreated by person), `rm` stays named.
        std::fs::write(root.join("notes/n1.txt"), "recreated by person\n").unwrap();
        let look3 = quiet.undo(false, true, None, &[], |s| s.to_string()).unwrap().body;
        assert_eq!(look3["commands"], json!(["rm notes/n1.txt", "cargo test"]), "{look3}");

        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn undo_omits_refused_commands_and_keeps_failed_stopped_and_good_in_commands_and_later_commands() {
        let data = folder("undo-refused");
        let root = data.join("demo-repo");
        std::fs::create_dir_all(&root).unwrap();

        let mut session = Session::create_with_metadata(data.join("work-native"), "ws_refused", &root.display().to_string(), "demo").unwrap();
        let kept = Kept::beside(session.path());
        let call = |id: &str, line: &str| eva_harness::ToolCall {
            id: id.into(),
            name: "run_command".into(),
            arguments: json!({"program": "sh", "args": ["-c", line]}).to_string(),
            provider_data: None,
        };
        let result = |id: &str, text: &str, is_error: bool| Message::tool_result(id, "run_command", text, is_error);

        // Turn 1: file change with refused, failed, stopped and good commands.
        session.append_message(Message::user("Change a.txt")).unwrap();
        kept.write(1, "w1", &root.join("a.txt"), "a.txt", "one\n").unwrap();
        session.append_message(Message::assistant("Done.", None, vec![
            call("c_refused", "rm -rf dist"),
            call("c_rule", "curl https://example.com"),
            call("c_failed", "make build"),
            call("c_stopped", "npm run migrate"),
            call("c_good", "git tag v1"),
        ])).unwrap();
        for msg in [
            result("c_refused", "The user refused to run run_command (run: sh -c \"rm -rf dist\").", true),
            result("c_rule", "Running curl https://example.com is not allowed here. Use another way.", true),
            result("c_failed", "exit status: 1\nfailed\n", true),
            result("c_stopped", "Command cancelled.\n", true),
            result("c_good", "exit status: 0\n", false),
        ] {
            session.append_message(msg).unwrap();
        }

        // Turn 2: later commands with refused, failed, stopped and good commands.
        session.append_message(Message::user("Later step")).unwrap();
        session.append_message(Message::assistant("Done.", None, vec![
            call("l_refused", "rm -rf out"),
            call("l_failed", "npm run deploy"),
            call("l_stopped", "npm run seed"),
            call("l_good", "mkdir -p cache"),
        ])).unwrap();
        for msg in [
            result("l_refused", "Refused running rm -rf out: Eva's judge, a second model, thinks this goes further than you asked, or could do harm.", true),
            result("l_failed", "exit status: 2\n", true),
            result("l_stopped", "Command timed out after 10s and was stopped.\n", true),
            result("l_good", "exit status: 0\n", false),
        ] {
            session.append_message(msg).unwrap();
        }

        let quiet = Quiet::work(&data, "ws_refused", &root);
        let look = quiet.undo(false, true, None, &[], |s| s.to_string()).unwrap().body;
        assert_eq!(look["commands"], json!(["make build", "npm run migrate", "git tag v1"]), "{look}");
        assert_eq!(look["later_commands"], json!(["npm run deploy", "npm run seed", "mkdir -p cache"]), "{look}");

        std::fs::remove_dir_all(&data).unwrap();
    }
}
