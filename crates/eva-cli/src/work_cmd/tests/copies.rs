use super::*;
use crate::work_cmd::copies::{run, CleanupMode, CopiesAction};

fn listed() -> Value {
    let copy = |id: &str, state: &str, why: &str| {
        json!({ "id": id, "title": "Demo", "project_name": "demo-repo", "branch": "agent/fix", "size_bytes": 2_000_000,
            "ended_at": "2026-12-01T10:00:00Z", "state": state, "why": why, "stamp": "seen" })
    };
    json!({
        "copies": [copy("ws_done", "finished", "Everything in it is in main."),
            copy("ws_open", "in_use", "Its session is open."), copy("ws_new", "kept", "It has 1 unsaved change.")],
        "others": [], "removed": [], "total_bytes": 6_000_000,
        "finished": { "count": 1, "bytes": 2_000_000 }, "cleanup": { "mode": "ask", "days": 7, "remove_branch": false },
    })
}

fn go(action: CopiesAction, get: Value, post: Value) -> (ExitCode, Vec<(String, Option<Value>)>) {
    let api = FakeWorkApi::new();
    api.get_answers.lock().unwrap().push(Ok(get));
    api.post_answers.lock().unwrap().push(Ok(post));
    let code = run(&api, Some(action), false, false).unwrap();
    (code, posts(&api))
}

#[test]
fn removing_finished_copies_names_only_what_the_list_calls_finished() {
    let done = json!({ "removed": [{ "id": "ws_done" }], "kept": [], "freed_bytes": 2_000_000 });
    let all = CopiesAction::Remove { id: None, finished: true, yes: false };
    let (code, sent) = go(all, listed(), done.clone());
    assert_eq!(code, ExitCode::SUCCESS);
    let body = json!({ "ids": ["ws_done"], "pulls": false });
    assert_eq!(sent, [("/api/local/work-copies/remove-finished".to_string(), Some(body.clone()))]);
    let one = CopiesAction::Remove { id: Some("ws_done".into()), finished: false, yes: false };
    assert_eq!(go(one, listed(), done).1[0].1, Some(body));
}

#[test]
fn a_copy_that_is_not_finished_needs_yes_and_one_in_use_stays() {
    let remove = |id: &str, yes| CopiesAction::Remove { id: Some(id.into()), finished: false, yes };
    for (id, yes) in [("ws_new", false), ("ws_open", true), ("ws_missing", true)] {
        let (code, sent) = go(remove(id, yes), listed(), json!({ "ok": true }));
        assert_eq!((code, sent.len()), (ExitCode::from(1), 0), "{id}");
    }
    let (code, sent) = go(remove("ws_new", true), listed(), json!({ "ok": true }));
    assert_eq!(code, ExitCode::SUCCESS);
    assert_eq!(sent, [("/api/local/work-copies/ws_new/remove".to_string(), Some(json!({ "stamp": "seen" })))]);
}

#[test]
fn one_part_of_the_clean_up_choice_changes_alone() {
    let saved = json!({ "mode": "auto", "days": 30, "remove_branch": true });
    let only_mode = CopiesAction::Cleanup { mode: Some(CleanupMode::Ask), days: None, branches: None };
    let (_, sent) = go(only_mode, saved.clone(), saved.clone());
    assert_eq!(sent[0].1, Some(json!({ "mode": "ask", "days": 30, "remove_branch": true })));
    let look = CopiesAction::Cleanup { mode: None, days: None, branches: None };
    assert!(go(look, saved.clone(), saved).1.is_empty(), "looking changes nothing");
}

#[test]
fn the_command_line_reads_every_form() {
    use clap::Parser;
    for args in [
        "copies", "copies --pulls", "copies remove ws_1", "copies remove ws_1 --yes", "copies remove --finished --pulls",
        "copies undo ws_1", "copies cleanup", "copies cleanup auto --days 7 --branches yes", "copies cleanup --branches no",
    ] {
        let line = ["eva", "work"].into_iter().chain(args.split(' '));
        assert!(crate::Cli::try_parse_from(line).is_ok(), "{args}");
    }
    for args in ["copies remove", "copies remove ws_1 --finished", "copies cleanup always"] {
        let line = ["eva", "work"].into_iter().chain(args.split(' '));
        assert!(crate::Cli::try_parse_from(line).is_err(), "{args}");
    }
}
