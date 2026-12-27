use super::*;
use crate::event::CompactionAction;
use crate::message::ImageRef;
use crate::questions::{QuestionBatch, QuestionBatchResponse};

/// The words that Eva 0.24.1 knows. Never add one: that version is out, and it refuses a whole
/// session file for one line with another word. It ignores a field that it does not know.
const RECORDS: [&str; 5] = ["header", "message", "event", "summary", "tools_loaded"];
const ROLES: [&str; 4] = ["system", "user", "assistant", "tool"];
const EVENTS: [&str; 12] = [
    "text_delta", "thinking_delta", "model_retrying", "tool_started", "tool_finished", "context_compacted",
    "context_window_lowered", "warning", "questions_pending", "questions_answered", "todo_updated", "turn_finished",
];
const REASONS: [&str; 4] = ["completed", "length_limit", "max_steps", "cancelled"];
const ACTIONS: [&str; 3] = ["shortened_tool_results", "summarized_turns", "shortened_and_summarized"];

fn known(line: &str) -> bool {
    let line: Value = serde_json::from_str(line).unwrap();
    let is = |value: &Value, words: &[&str]| words.contains(&value.as_str().unwrap());
    is(&line["record"], &RECORDS)
        && (line["record"] != "message" || is(&line["message"]["role"], &ROLES))
        && (line["record"] != "event" || {
            let event = &line["event"];
            is(&event["type"], &EVENTS)
                && (event["type"] != "turn_finished" || is(&event["reason"], &REASONS))
                && (event["type"] != "context_compacted" || is(&event["action"], &ACTIONS))
        })
}

/// One line of every kind. A new kind of record, event or reason must be written here too: the
/// lists above then say whether 0.24.1 can read its line.
fn every_record() -> Vec<SessionRecord> {
    let timestamp_ms = 7;
    let count = RequestCount { model: Some("demo".into()), estimated: 10, reported: 12, sent_back: SentBack::default(), instructions: Some(8), instructions_raw: Some(6) };
    let image = ImageRef { path: "a.png".into(), mime: "image/png".into(), name: "a.png".into(), pages: Some(1) };
    let messages = [
        Message::system("Hello"),
        Message::user_with_images("Read the note", vec![image]),
        Message::assistant("", Some("The note first.".into()), Vec::new()),
        Message::tool_result("c1", "read_file", "A note.", false),
    ];
    let mut records = vec![
        SessionRecord::Header {
            timestamp_ms,
            workspace: "/home/user/demo".into(),
            model: "demo".into(),
            settings: [("lane".to_string(), "demo".to_string())].into(),
        },
        SessionRecord::Summary { timestamp_ms, covers_through_message: 1, summary: "Short".into(), includes_first: false },
        SessionRecord::ResultsShortened { timestamp_ms, through_message: 2, keep_chars: 300 },
        SessionRecord::ToolsLoaded { timestamp_ms, names: vec!["web_read".into()], also: None },
        SessionRecord::FolderRules {
            timestamp_ms,
            rules: FolderRules { message: 1, file: "part/AGENTS.md".into(), text: "Use short names.".into() },
        },
        SessionRecord::PicturesNotOpened { timestamp_ms, pictures: NotOpened { model: Some("demo".into()), paths: vec!["a.png".into()] } },
        SessionRecord::FileSeen { timestamp_ms, path: "a.txt".into(), sum: "1-af".into() },
        SessionRecord::Title { timestamp_ms, title: "Copy of the note".into() },
    ];
    records.extend(messages.map(|message| SessionRecord::Message { timestamp_ms, message, counted: Some(count.clone()) }));
    records.extend(every_event().into_iter().map(|event| SessionRecord::Event { timestamp_ms, event }));
    for record in &records {
        match record {
            SessionRecord::Message { message, .. } => match message {
                Message::System { .. } | Message::User { .. } | Message::Assistant { .. } | Message::Tool { .. } => {}
            },
            SessionRecord::Header { .. }
            | SessionRecord::Event { .. }
            | SessionRecord::Summary { .. }
            | SessionRecord::ResultsShortened { .. }
            | SessionRecord::ToolsLoaded { .. }
            | SessionRecord::FolderRules { .. }
            | SessionRecord::PicturesNotOpened { .. }
            | SessionRecord::FileSeen { .. }
            | SessionRecord::Title { .. } => {}
        }
    }
    records
}

fn every_event() -> Vec<HarnessEvent> {
    let text = || "demo".to_string();
    let batch = QuestionBatch { id: text(), title: None, intro: None, questions: Vec::new() };
    let response = QuestionBatchResponse { batch_id: text(), cancelled: true, answers: Vec::new() };
    let mut events = vec![
        HarnessEvent::TextDelta { text: text() },
        HarnessEvent::ThinkingDelta { text: text() },
        HarnessEvent::ModelRetrying { attempt: 1, max_attempts: 2, delay_ms: 3, message: text() },
        HarnessEvent::ToolStarted { tool_call_id: text(), name: text(), summary: text() },
        HarnessEvent::ToolFinished { tool_call_id: text(), name: text(), ok: true, summary: text(), change: Some(crate::Change::default()), code: Some(1) },
        HarnessEvent::ContextWindowLowered { previous_window: 2, new_window: 1, reason: text() },
        HarnessEvent::Warning { message: text() },
        HarnessEvent::QuestionsPending { batch },
        HarnessEvent::QuestionsAnswered { response },
        HarnessEvent::TodoUpdated { items: Vec::new() },
    ];
    for action in [CompactionAction::ShortenedToolResults, CompactionAction::SummarizedTurns, CompactionAction::ShortenedAndSummarized] {
        events.push(HarnessEvent::ContextCompacted { action, tokens_before: 2, tokens_after: 1 });
    }
    for reason in [StopReason::Completed, StopReason::LengthLimit, StopReason::MaxSteps, StopReason::NoProgress, StopReason::Cancelled] {
        events.push(HarnessEvent::TurnFinished { reason, steps: 3 });
    }
    for event in &events {
        match event {
            HarnessEvent::TextDelta { .. }
            | HarnessEvent::ThinkingDelta { .. }
            | HarnessEvent::ModelRetrying { .. }
            | HarnessEvent::ToolStarted { .. }
            | HarnessEvent::ToolFinished { .. }
            | HarnessEvent::ContextWindowLowered { .. }
            | HarnessEvent::Warning { .. }
            | HarnessEvent::QuestionsPending { .. }
            | HarnessEvent::QuestionsAnswered { .. }
            | HarnessEvent::TodoUpdated { .. } => {}
            HarnessEvent::ModelWorking { .. } => panic!("it is never saved, and 0.24.1 does not know it"),
            HarnessEvent::ContextCompacted { action, .. } => match action {
                CompactionAction::ShortenedToolResults
                | CompactionAction::SummarizedTurns
                | CompactionAction::ShortenedAndSummarized => {}
            },
            HarnessEvent::TurnFinished { reason, .. } => match reason {
                StopReason::Completed
                | StopReason::LengthLimit
                | StopReason::MaxSteps
                | StopReason::NoProgress
                | StopReason::Cancelled => {}
            },
        }
    }
    events
}

#[test]
fn eva_0_24_1_reads_every_line_of_a_session() {
    for record in every_record() {
        let line = record.line().unwrap();
        assert!(known(&line), "0.24.1 refuses the whole session for this line: {line}");
        assert_eq!(SessionRecord::read(&line).unwrap(), record);
        // A test version wrote the new records as they are.
        assert_eq!(SessionRecord::read(&serde_json::to_string(&record).unwrap()).unwrap(), record);
    }
}

#[test]
fn a_session_goes_back_to_where_it_was_and_keeps_its_model() {
    let dir = std::env::temp_dir().join(format!("eva-session-back-{}", std::process::id()));
    let mut session = Session::create_with_metadata(&dir, "a", "/home/user/demo", "demo").unwrap();
    session.next_model("demo");
    session.append_message(Message::user("Hello")).unwrap();
    let end = session.end().unwrap();
    session.append_message(Message::user("Look")).unwrap();
    session.back_to(end).unwrap();
    session.leave_pictures_out(vec!["a.png".into()]).unwrap();
    session.append_message(Message::user("Go on")).unwrap();
    assert_eq!(session.pictures_not_opened(), [PathBuf::from("a.png")]);
    let again = Session::load_file(session.path()).unwrap();
    assert_eq!(again.messages(), [Message::user("Hello"), Message::user("Go on")]);
    assert_eq!((again.workspace(), session.workspace()), (Some("/home/user/demo"), Some("/home/user/demo")));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_record_that_only_a_later_eva_knows_does_nothing() {
    let line = r#"{"record":"tools_loaded","timestamp_ms":7,"names":[],"also":{"record":"later","timestamp_ms":7}}"#;
    assert_eq!(
        SessionRecord::read(line).unwrap(),
        SessionRecord::ToolsLoaded { timestamp_ms: 7, names: Vec::new(), also: None }
    );
}

#[test]
fn a_session_goes_on_with_its_shortened_results_and_folder_rules() {
    let dir = std::env::temp_dir().join(format!("eva-session-{}", std::process::id()));
    let mut session = Session::create(&dir, "demo").unwrap();
    let rules = FolderRules { message: 0, file: "part/AGENTS.md".into(), text: "Use short names.".into() };
    session.append_message(Message::user("Read the note")).unwrap();
    session.add_folder_rules(rules.clone()).unwrap();
    session.shorten_results(ShortenedResults { through_message: 1, keep_chars: 300 }).unwrap();
    session.append_event(HarnessEvent::TurnFinished { reason: StopReason::NoProgress, steps: 3 }).unwrap();
    drop(session);
    let text = std::fs::read_to_string(dir.join("demo.jsonl")).unwrap();
    assert_eq!(text.lines().count(), 4);
    assert!(text.lines().all(known), "{text}");
    let again = Session::load(&dir, "demo").unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(again.folder_rules(), [rules]);
    assert_eq!(again.shortened_results(), Some(ShortenedResults { through_message: 1, keep_chars: 300 }));
    assert_eq!(again.events().len(), 1);
}

/// A folder that is gone after the test.
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new() -> Self {
        static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("eva-session-file-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A chat with the messages `one` and `two`, and its file.
fn two_messages(dir: &std::path::Path) -> std::path::PathBuf {
    let mut session = Session::create_with_metadata(dir, "s", "/home/user/demo-repo", "demo").unwrap();
    session.append_message(Message::user("one")).unwrap();
    session.append_message(Message::assistant("two", None, Vec::new())).unwrap();
    session.path().to_path_buf()
}

#[test]
fn half_a_line_at_the_end_costs_only_that_line() {
    let half = br#"{"record":"message","timestamp_ms":1,"message":{"role":"user","content":"caf"#;
    let letter = [half.as_slice(), &[0xc3]].concat();
    for torn in [half.as_slice(), &letter, &[0; 512]] {
        let dir = Scratch::new();
        let file = two_messages(dir.path());
        let whole = std::fs::read(&file).unwrap();
        std::fs::write(&file, [whole.as_slice(), torn].concat()).unwrap();
        assert_eq!(list_sessions(dir.path()).unwrap()[0].message_count, 2);

        let mut session = Session::load(dir.path(), "s").unwrap();
        assert_eq!(session.messages().len(), 2);
        assert_eq!(std::fs::read(&file).unwrap().len(), whole.len() + torn.len(), "somebody who only looks changes nothing");
        assert!(session.news_of_the_file().unwrap().starts_with("The end of this chat was lost"));
        assert_eq!(session.news_of_the_file(), None);
        let end = session.end().unwrap();
        session.append_message(Message::user("three")).unwrap();
        // Also for an older Eva every line is a record again.
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.ends_with('\n') && text.lines().all(|line| SessionRecord::read(line).is_ok()), "{text}");
        session.back_to(end).unwrap();
        assert_eq!((session.messages().len(), std::fs::read(&file).unwrap()), (2, whole));
        assert_eq!(session.news_of_the_file(), None);
    }
}

#[test]
fn a_last_line_without_its_break_is_kept_and_damage_in_the_middle_is_left_out() {
    let dir = Scratch::new();
    let file = two_messages(dir.path());
    let whole = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, whole.trim_end()).unwrap();
    let mut session = Session::load(dir.path(), "s").unwrap();
    assert_eq!((session.messages().len(), session.news_of_the_file()), (2, None));
    session.append_message(Message::user("three")).unwrap();
    assert_eq!(Session::load(dir.path(), "s").unwrap().messages().len(), 3);

    // What Eva 0.25 made of a torn line: the next one stands right behind it.
    let text = std::fs::read_to_string(&file).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    let glued = format!("{}\n{}\n{}{}\nno record\n{}\n", lines[0], lines[1], &lines[2][..30], lines[2], lines[3]);
    std::fs::write(&file, &glued).unwrap();
    let mut session = Session::load(dir.path(), "s").unwrap();
    assert_eq!((session.messages().len(), session.news_of_the_file()), (3, None));
    session.append_message(Message::user("four")).unwrap();
    assert!(std::fs::read_to_string(&file).unwrap().starts_with(&glued));

    std::fs::write(&file, "no record\nno record").unwrap();
    assert!(matches!(Session::load(dir.path(), "s"), Err(e) if e.to_string().contains("line 1")));
    assert!(list_sessions(dir.path()).unwrap().is_empty());
}

/// The folder cannot be written, and later it can.
#[cfg(unix)]
#[test]
fn a_chat_goes_on_without_its_file_and_is_saved_whole_afterwards() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Scratch::new();
    let chats = dir.path().join("chats");
    std::fs::create_dir(&chats).unwrap();
    let may = |mode| std::fs::set_permissions(&chats, std::fs::Permissions::from_mode(mode)).unwrap();
    may(0o500);
    if std::fs::write(chats.join("try"), "").is_ok() {
        return; // The administrator may write everywhere.
    }
    let mut session = Session::create_with_metadata(&chats, "s", "/home/user/demo-repo", "demo").unwrap();
    session.append_message(Message::user("one")).unwrap();
    let news = session.news_of_the_file().unwrap();
    assert!(news.contains("not saved") && news.contains(chats.to_str().unwrap()), "{news}");
    assert!(!session.is_saved());
    let end = session.end().unwrap();
    session.append_message(Message::user("no")).unwrap();
    session.back_to(end).unwrap();
    assert_eq!((session.messages().len(), session.news_of_the_file()), (1, None));
    session.back_to(0).unwrap();
    assert!(session.messages().is_empty());
    session.append_message(Message::user("one")).unwrap();
    may(0o700);
    session.append_message(Message::user("two")).unwrap();
    assert!(session.news_of_the_file().unwrap().contains("saved again") && session.is_saved());
    assert_eq!(Session::load(&chats, "s").unwrap().messages(), session.messages());
    assert!(Session::create(&chats, "s").is_err(), "a name that is taken stays taken");
}

/// The rights of the file or its folder change while the chat is open.
#[cfg(unix)]
#[test]
fn a_chat_that_cannot_be_saved_says_every_reason_and_keeps_its_places() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Scratch::new();
    let may = |path: &std::path::Path, mode| std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    let file = two_messages(dir.path());
    let mut session = Session::load(dir.path(), "s").unwrap();
    let end = session.end().unwrap();
    may(&file, 0o400);
    if std::fs::OpenOptions::new().append(true).open(&file).is_ok() {
        return; // The administrator may write everywhere.
    }
    session.append_message(Message::user("no")).unwrap();
    session.back_to(end).unwrap();
    assert_eq!((session.messages().len(), session.end().unwrap()), (2, end));
    // It cannot be read either: then nothing is taken back, in the file and in the chat.
    session.append_message(Message::user("three")).unwrap();
    may(&file, 0);
    assert!(session.back_to(end).is_err() && session.messages().len() == 3);
    may(&file, 0o600);
    session.append_message(Message::user("four")).unwrap();
    assert_eq!(Session::load(dir.path(), "s").unwrap().messages(), session.messages());

    // Half a line at the end, and a file that cannot be written: both are told.
    let whole = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{whole}{{\"rec")).unwrap();
    may(&file, 0o400);
    let mut session = Session::load(dir.path(), "s").unwrap();
    session.append_message(Message::user("five")).unwrap();
    let news = session.news_of_the_file().unwrap();
    assert!(news.starts_with(super::log::END_LOST) && news.contains("not saved now"), "{news}");

    // Another chat took the name while the folder could not be written.
    let chats = dir.path().join("chats");
    std::fs::create_dir(&chats).unwrap();
    may(&chats, 0o500);
    let mut session = Session::create(&chats, "s").unwrap();
    session.append_message(Message::user("one")).unwrap();
    assert!(session.news_of_the_file().is_some());
    may(&chats, 0o700);
    std::fs::write(chats.join("s.jsonl"), "").unwrap();
    session.append_message(Message::user("two")).unwrap();
    assert!(session.news_of_the_file().unwrap().contains("not saved now"));
    std::fs::remove_file(chats.join("s.jsonl")).unwrap();
    session.append_message(Message::user("three")).unwrap();
    assert!(session.news_of_the_file().unwrap().contains("saved again"));
    assert_eq!(Session::load(&chats, "s").unwrap().messages().len(), 3);
}

/// Whatever is lost or missing at its end: what was said and where it began stay the same while
/// the file cannot be written, and afterwards it holds all of it.
#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_written_for_a_while_keeps_every_line_and_every_place() {
    use std::os::unix::fs::PermissionsExt;
    let half = r#"{"record":"message","timestamp_ms":1,"mess"#;
    for (without_break, torn) in [(false, ""), (true, ""), (false, half)] {
        let dir = Scratch::new();
        let file = two_messages(dir.path());
        let whole = std::fs::read_to_string(&file).unwrap();
        let start = if without_break { whole.trim_end() } else { &whole };
        std::fs::write(&file, format!("{start}{torn}")).unwrap();
        let may = |mode| std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
        may(0o400);
        if std::fs::OpenOptions::new().append(true).open(&file).is_ok() {
            return; // The administrator may write everywhere.
        }
        let mut session = Session::load(dir.path(), "s").unwrap();
        let all = ["one", "two", "three", "four"].map(|text| if text == "two" { Message::assistant(text, None, Vec::new()) } else { Message::user(text) });
        let first = session.end().unwrap();
        assert_eq!(first, whole.len() as u64);
        session.append_message(Message::user("three")).unwrap();
        let second = session.end().unwrap();
        session.append_message(Message::user("no")).unwrap();
        session.back_to(second).unwrap();
        assert_eq!((session.messages(), session.end().unwrap()), (&all[..3], second));
        may(0o600);
        session.append_message(Message::user("four")).unwrap();
        assert_eq!(Session::load(dir.path(), "s").unwrap().messages(), all);
        session.back_to(second).unwrap();
        assert_eq!(session.messages(), &all[..3]);
        session.back_to(first).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), whole);
    }
}
