use super::*;
use crate::activity::{self, TurnRecorder};
use eva_helpers::presets::{update, Change, Preset};

pub(super) fn with_preset(url: &str) -> (PathBuf, EvaConfig, EvaDb, DotProfile) {
    let lanes = ["first", "lead", "helper"]
        .into_iter()
        .map(|id| crate::tests::make_openai_lane(id, id, url, id, false))
        .collect();
    let (dir, cfg, db, dot) = setup_fallback_fixture("native-preset", lanes);
    let preset = Preset {
        name: "daily".into(),
        primary: "lead".into(),
        worker: Some("helper".into()),
        routes: [("reviewer".into(), "first".into()), ("read_file".into(), "first".into())].into(),
    };
    update(&db.data_dir(), Change::Add { preset }, |_| Ok(())).unwrap();
    update(
        &db.data_dir(),
        Change::Use {
            name: "daily".into(),
        },
        |_| Ok(()),
    )
    .unwrap();
    (dir, cfg, db, dot)
}

/// Same call and thread as an ordinary Telegram message. No desktop session,
/// route, project, helper directive, or messaging service is needed.
#[test]
fn native_bot_turns_share_the_preset_and_refuse_to_redirect_chat_history() {
    let (url, requests) = spawn_scripted_openai(vec![
        sse_tool_call("a", "task", r#"{"tasks":["Look for open items"]}"#),
        sse_text("Nothing due."),
        sse_text("No open items."),
        sse_text("Nothing else."),
    ]);
    let (dir, cfg, db, _) = with_preset(&url);
    activity::init_schema(&db).unwrap();
    crate::approvals_exec::init_schema(&db).unwrap();
    let send = |db: &EvaDb, text: &str| {
        let rec = TurnRecorder::start(db, "eva", "", Box::new(|_| {}));
        activity::run_turn_recorded(
            &cfg,
            db,
            "eva",
            "",
            "tg:777",
            text,
            &crate::router::no_progress,
            &rec,
        )
        .map(|(msg, _)| msg.content)
    };
    let mut stale = db.clone();
    stale.reviewed_native_preset = Some(None);
    assert!(send(&stale, "Do not send")
        .unwrap_err()
        .contains("preset changed"));
    let mut previous = eva_helpers::presets::selected(&db.data_dir(), None)
        .unwrap()
        .unwrap();
    previous.worker = None;
    stale.reviewed_native_preset = Some(Some(previous));
    assert!(send(&stale, "Wrong worker")
        .unwrap_err()
        .contains("preset changed"));
    assert!(requests.lock().unwrap().is_empty());
    assert_eq!(send(&db, "Review open items").unwrap(), "No open items.");
    let messages = db.list_messages_for_thread("eva", "", 10).unwrap();
    let question = messages.iter().find(|m| m.sender == "user").unwrap();
    assert!(question.route_model.is_none());
    assert_eq!(question.route_target.as_deref(), Some("lane:lead"));
    assert_eq!(send(&db, "What else?").unwrap(), "Nothing else.");
    update(&db.data_dir(), Change::Clear, |_| Ok(())).unwrap();
    assert_eq!(
        send(&db, "Do not forward").unwrap_err(),
        crate::chat_route::REVIEW
    );
    let log = requests.lock().unwrap();
    let models: Vec<_> = log.iter().map(|r| r["model"].as_str().unwrap()).collect();
    assert_eq!(models, ["lead", "helper", "lead", "lead"]);
    assert!(tool_names_in_request(&log[0]).contains("task"));
    let tools = tool_names_in_request(&log[1]);
    assert!(tools.contains("read_file"));
    for denied in ["run_shell", "write_file", "task", "use_plugin_tool"] {
        assert!(!tools.contains(denied), "{denied}");
    }
    assert!(log[3].to_string().contains("No open items."));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bot_routes_specialists_and_rejects_an_unreviewed_change() {
    let (url, requests) = spawn_scripted_openai(vec![
        sse_tool_call("a", "task", r#"{"tasks":[{"route":"reviewer","task":"Check the draft"}]}"#),
        sse_text("Checked the draft."),
        sse_text("Review complete."),
    ]);
    let (dir, cfg, mut db, _) = with_preset(&url);
    activity::init_schema(&db).unwrap();
    crate::approvals_exec::init_schema(&db).unwrap();
    let send = |db: &EvaDb| {
        let rec = TurnRecorder::start(db, "eva", "", Box::new(|_| {}));
        activity::run_turn_recorded(&cfg, db, "eva", "", "tg:777", "Review the draft", &crate::router::no_progress, &rec)
    };
    let mut stale = eva_helpers::presets::selected(&db.data_dir(), None).unwrap().unwrap();
    update(&db.data_dir(), Change::Clear, |_| Ok(())).unwrap();
    update(&db.data_dir(), Change::Pin { agent: "eva".into(), name: "daily".into() }, |_| Ok(())).unwrap();
    assert!(eva_helpers::presets::selected(&db.data_dir(), None).unwrap().is_none());
    stale.routes.clear();
    db.reviewed_native_preset = Some(Some(stale));
    assert!(matches!(send(&db), Err(why) if why.contains("preset changed")));
    assert!(requests.lock().unwrap().is_empty());
    db.reviewed_native_preset = None;
    assert!(send(&db).is_ok());
    let log = requests.lock().unwrap();
    assert_eq!(log[1]["model"], "first");
    assert!(log[1]["max_tokens"].as_u64().is_some_and(|n| n > 0 && n <= 2048));
    assert!(log[1]["messages"].to_string().contains("Independently check"));
    assert_eq!(log[2]["model"], "lead");
    let _ = std::fs::remove_dir_all(&dir);
}
