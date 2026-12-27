//! Chat and routines work out the model's window in the same place and say which one they used.
use super::*;
use crate::fake_model;

fn setup(refusals: usize) -> (tempfile::TempDir, EvaConfig, EvaDb) {
    let dir = tempfile::tempdir().unwrap();
    let mut lane = make_openai_lane_cfg("demo", "Demo model", &fake_model::start(refusals));
    lane.api_key = String::new();
    lane.model = "demo-model".into();
    let mut cfg = EvaConfig { lanes: vec![lane], ..EvaConfig::default() };
    cfg.web.enabled = false;
    let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
    crate::approvals_exec::init_schema(&db).unwrap();
    (dir, cfg, db)
}

/// Give Eva the demo model and a working context set by the owner.
fn set_context(db: &EvaDb, tokens: usize) {
    let options = json!({
        "model": {"engine": "harness", "model": "lane:demo"}, "context_window": tokens
    });
    db.open_conn()
        .unwrap()
        .execute("INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options) VALUES('eva',1,'key',0,0,?1)", [options.to_string()])
        .unwrap();
}

fn learned(dir: &tempfile::TempDir) -> String {
    std::fs::read_to_string(dir.path().join(eva_turns::CONTEXT_WINDOWS_FILENAME)).unwrap_or_default()
}

#[test]
fn a_chat_record_says_which_window_was_used_and_who_said_so() {
    let (_dir, cfg, db) = setup(0);
    let (reply, _) = run_harness_turn(
        &cfg, &db, &dot_with_cap("eva", "read_only"), "eva", "", "turn-1", "owner", "Hello",
        &crate::router::no_progress, &|_| {}, &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(reply.content, "Done.");
    let record = db.list_audit(20).unwrap().into_iter().find(|a| a.action == "chat_dot").unwrap();
    assert!(
        record.detail.contains("context=\"32,768 tokens, as the server reports\""),
        "{}", record.detail
    );
}

#[test]
fn a_chat_answer_says_that_a_local_model_has_no_tools() {
    let (_dir, mut cfg, db) = setup(0);
    cfg.lanes[0].base_url = fake_model::start_without_tools();
    let (reply, _) = run_harness_turn(
        &cfg, &db, &dot_with_cap("eva", "read_only"), "eva", "", "turn-1", "owner", "Hello",
        &crate::router::no_progress, &|_| {}, &AtomicBool::new(false),
    )
    .unwrap();
    let said: Vec<_> = reply.notices.iter().filter(|n| n.text.contains("demo-model does not support tools")).collect();
    assert_eq!(said.len(), 1, "{:?}", reply.notices);
}

#[test]
fn a_routine_works_with_the_window_the_owner_set_for_its_agent() {
    let (dir, cfg, db) = setup(fake_model::EVERY_LENGTH);
    set_context(&db, 24_000);
    let done = run_routine_harness_turn(
        &cfg, &db, &dot_with_cap("eva", "read_only"), "", "run-1", "Hello", &[], 4, &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(done.answer, "Done.");
    // What the refusal taught is kept for this setting.
    assert!(learned(&dir).contains("set to 24000"), "{}", learned(&dir));
}

#[test]
fn a_worker_uses_and_keeps_the_same_knowledge_as_the_chat_that_sent_it() {
    let (dir, cfg, db) = setup(fake_model::EVERY_LENGTH);
    let lane = crate::local::native_lanes(&cfg, &db).remove(0);
    let hook = Arc::new(crate::secrets::DaemonToolSecretHook::new(&db, ""));
    let tool = tasks::for_chat(
        Arc::new(Mutex::new(Some(lane))), ModelPurpose::Reasoning, LaneModelOptions::default(), hook,
        mpsc::channel().0,
    )
    .with_windows(ContextWindowStore::for_turns(dir.path()));
    let workspace = Workspace::new(dir.path()).unwrap();
    let cancel = AtomicBool::new(false);
    let out = tool.run(json!({"tasks": ["Look around"]}), &ToolContext::new(&workspace, &cancel));
    assert!(!out.is_error && out.content.contains("Done."), "{}", out.content);
    let saved: HashMap<String, usize> = serde_json::from_str(&learned(&dir)).unwrap();
    assert!(saved.keys().next().unwrap().starts_with("[\"demo\",\"demo-model\","), "{saved:?}");
}
