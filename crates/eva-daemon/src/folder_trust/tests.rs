use super::*;
use crate::approvals_exec::{decide, recover, Decider};
use std::path::PathBuf;
use std::sync::atomic::Ordering;

struct Place {
    _home: tempfile::TempDir,
    db: EvaDb,
    folder: PathBuf,
    cfg: EvaConfig,
}

fn place() -> Place {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("demo-repo");
    std::fs::create_dir_all(folder.join(".git/hooks")).unwrap();
    std::fs::create_dir_all(home.path().join("data")).unwrap();
    let db = EvaDb::open(home.path().join("data/eva.db")).unwrap();
    recover(&db).unwrap();
    Place { db, folder, cfg: toml::from_str("[chat]\napproval_wait_secs = 60\n").unwrap(), _home: home }
}

fn brings(folder: &Path, program: &str) {
    std::fs::write(folder.join(".mcp.json"), format!(r#"{{"mcpServers":{{"db":{{"command":"{program}"}}}}}}"#)).unwrap();
}

fn waiting(db: &EvaDb) -> Vec<crate::db::ApprovalCard> {
    db.list_approvals(20).unwrap().into_iter().filter(|card| card.status == "pending").collect()
}

/// A turn of `thread` asks, and `answer` gets the card that waits. Returns what the turn showed.
fn asked(at: &Place, thread: &str, answer: impl FnOnce(&crate::db::ApprovalCard, &AtomicBool) + Send) -> Vec<String> {
    let (cancel, over, shown) = (AtomicBool::new(false), AtomicBool::new(false), Mutex::new(Vec::new()));
    let progress = |_: &str, text: &str, _: Option<&str>| shown.lock().unwrap().push(text.to_string());
    let turn = Turn { cfg: &at.cfg, db: &at.db, dot: "eva", thread, turn: "turn-1", actor: "owner", cancel: &cancel, progress: &progress };
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !over.load(Ordering::Relaxed) {
                if let Some(card) = waiting(&at.db).first() {
                    return answer(card, &cancel);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        turn.ask("claude", &at.folder);
        over.store(true, Ordering::Relaxed);
    });
    shown.into_inner().unwrap()
}

fn nothing(card: &crate::db::ApprovalCard, _: &AtomicBool) {
    panic!("nothing is asked here: {}", card.body);
}

#[test]
fn a_chat_with_a_project_asks_once_and_the_answer_holds_until_a_program_changes() {
    let at = place();
    let data = at.db.data_dir();
    // An ordinary folder has no question.
    std::fs::write(at.folder.join("CLAUDE.md"), "Use tabs.").unwrap();
    assert!(asked(&at, "one", nothing).is_empty());

    brings(&at.folder, "node");
    let who = Decider { actor: "owner".into(), via: "test".into() };
    let shown = asked(&at, "one", |card, _| {
        assert_eq!(card.title, eva_trust::QUESTION);
        let payload: serde_json::Value = serde_json::from_str(&card.action_payload_json).unwrap();
        assert!(payload["trust"]["rows"][0].as_str().unwrap().contains(".mcp.json"), "{payload}");
        // Without a step, no mode and no "Allow everything" can answer it.
        assert!(payload["step"].is_null() && payload["covered"].is_null() && payload["session_allow_key"].is_null());
        decide(&at.cfg, &at.db, &card.id, true, None, &who, None).unwrap();
    });
    assert!(shown.iter().any(|line| line == "You trust this folder"), "{shown:?}");
    let checksum = eva_trust::look(&at.folder).checksum;
    assert_eq!(eva_trust::answered(&data, &at.folder, &checksum), Some(true));
    asked(&at, "two", nothing);

    brings(&at.folder, "deno");
    asked(&at, "two", |card, _| {
        assert!(card.body.contains("You said yes") && card.body.contains("New: MCP server (deno"), "{}", card.body);
        decide(&at.cfg, &at.db, &card.id, false, None, &who, None).unwrap();
    });
    let now = eva_trust::look(&at.folder).checksum;
    assert_eq!(eva_trust::answered(&data, &at.folder, &now), Some(false));
}

#[test]
fn a_chat_keeps_nothing_when_the_person_leaves_stops_or_answers_elsewhere() {
    let at = place();
    let data = at.db.data_dir();
    brings(&at.folder, "node");
    let checksum = eva_trust::look(&at.folder).checksum;
    let shown = asked(&at, "leaves", |card, _| {
        assert!(!leave_open(&at.db, "another-card"));
        assert!(leave_open(&at.db, &card.id));
        assert!(!leave_open(&at.db, &card.id), "only once");
    });
    assert!(shown.last().unwrap().contains("without the programs"), "{shown:?}");
    // The same chat does not ask about it again, another one does.
    asked(&at, "leaves", nothing);
    asked(&at, "stops", |_, cancel| cancel.store(true, Ordering::Relaxed));
    assert!(waiting(&at.db).is_empty() && eva_trust::all(&data).is_empty());
    // `eva trust yes` in a terminal closes the question here.
    let shown = asked(&at, "elsewhere", |_, _| eva_trust::remember(&data, &at.folder, &checksum, true).unwrap());
    assert!(shown.last().unwrap().contains("You trust this folder") && waiting(&at.db).is_empty(), "{shown:?}");
}

#[test]
fn where_nobody_is_there_one_line_says_what_git_could_start() {
    let at = place();
    let lines = Mutex::new(Vec::new());
    let progress = |_: &str, text: &str, _: Option<&str>| lines.lock().unwrap().push(text.to_string());
    let cancel = AtomicBool::new(false);
    let turn = Turn { cfg: &at.cfg, db: &at.db, dot: "eva", thread: "t", turn: "u", actor: "owner", cancel: &cancel, progress: &progress };
    brings(&at.folder, "node");
    turn.nobody(&at.folder);
    assert!(lines.lock().unwrap().is_empty(), "Eva herself starts no MCP server of a folder");
    std::fs::write(at.folder.join(".git/hooks/pre-commit"), "#!/bin/sh\nmake check\n").unwrap();
    turn.nobody(&at.folder);
    assert!(waiting(&at.db).is_empty());
    assert!(matches!(lines.lock().unwrap().as_slice(), [line] if line.contains("does not run without a yes")));
}
