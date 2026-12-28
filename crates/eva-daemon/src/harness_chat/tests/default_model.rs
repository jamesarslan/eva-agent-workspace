//! "Make Gemini my default" in a chat: one card, and nothing changes before the person says yes.
use super::*;
use crate::harness_chat::default_model::DefaultModel;

fn tool(dir: &std::path::Path) -> DefaultModel {
    let db = EvaDb::open(dir.join("eva.db")).unwrap();
    crate::approvals_exec::init_schema(&db).unwrap();
    let lane = |id: &str, label: &str| format!(
        "[[lanes]]\nid=\"{id}\"\nlabel=\"{label}\"\nkind=\"openai\"\nenabled=true\nbase_url=\"http://127.0.0.1:9/v1\"\nmodel=\"{id}\"\n");
    let cfg: EvaConfig = toml::from_str(&[lane("demo-one", "Demo One"), lane("demo-two", "Demo Two")].concat()).unwrap();
    DefaultModel {
        approvals: ApprovalContext {
            cfg: cfg.clone(),
            actor: "owner".into(),
            db: db.clone(),
            dot_id: "eva".into(),
            thread_id: String::new(),
            turn_id: format!("turn-{}", uuid::Uuid::new_v4().simple()),
            workspace_path: dir.to_path_buf(),
            wait_timeout: Duration::from_secs(20),
            cancel: Arc::new(AtomicBool::new(false)),
            ui_tx: mpsc::channel().0,
            notices: Default::default(),
            timed_out: Default::default(),
            state: Default::default(),
            lane_read_only: Default::default(),
            access: Default::default(),
            tg_override: None,
        },
        cfg,
        db,
        actor: "owner".into(),
        notices: Default::default(),
        lane_read_only: Default::default(),
        follows: true,
    }
}

fn run(tool: &DefaultModel, dir: &std::path::Path, args: Value) -> ToolOutput {
    let workspace = Workspace::new(dir).unwrap();
    let cancel = AtomicBool::new(false);
    tool.run(args, &ToolContext { output_limit: 0, ..ToolContext::new(&workspace, &cancel) })
}

fn answered(tool: &DefaultModel, dir: &std::path::Path, args: Value, approve: bool) -> (ToolOutput, crate::db::ApprovalCard) {
    std::thread::scope(|scope| {
        let turn = scope.spawn(|| run(tool, dir, args));
        let deadline = Instant::now() + Duration::from_secs(8);
        let card = loop {
            if let Some(card) = tool.db.list_approvals(9).unwrap().into_iter().find(|c| c.status == "pending") {
                break card;
            }
            if turn.is_finished() {
                panic!("it did not ask: {}", turn.join().unwrap().content);
            }
            assert!(Instant::now() < deadline, "no approval card appeared");
            std::thread::sleep(Duration::from_millis(20));
        };
        let who = crate::approvals_exec::Decider { actor: "owner".into(), via: "test".into() };
        crate::approvals_exec::decide(&tool.cfg, &tool.db, &card.id, approve, None, &who, None).unwrap();
        (turn.join().unwrap(), card)
    })
}

#[test]
fn a_new_default_waits_for_a_yes() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    let mut tool = tool(dir);
    let now = |tool: &DefaultModel| run(tool, dir, json!({"change":"show"})).content;
    assert!(now(&tool).starts_with("New chats start with Demo One"), "{}", now(&tool));

    let (out, card) = answered(&tool, dir, json!({"change":"default","model":"demo two"}), false);
    assert!(out.is_error && out.content.starts_with("Nothing was changed"), "{}", out.content);
    assert!(card.title.starts_with("Start new chats with Demo Two"), "{}", card.title);
    // The change lasts, so the button does not say "Allow once".
    let payload: Value = serde_json::from_str(&card.action_payload_json).unwrap();
    assert_eq!(payload["yes"], "Make it the default");
    assert!(now(&tool).starts_with("New chats start with Demo One"));

    // A no holds for the rest of that message.
    tool.approvals.state = Default::default();
    let (out, _) = answered(&tool, dir, json!({"change":"default","model":"demo two"}), true);
    assert!(!out.is_error && out.content.starts_with("Done"), "{}", out.content);
    assert!(now(&tool).starts_with("New chats start with Demo Two") && out.content.contains(&now(&tool)), "{}", out.content);
    // This chat follows the default, so nobody offers to switch it as well.
    assert!(out.content.contains("its next message goes to that model already"), "{}", out.content);
    tool.follows = false;
    tool.approvals.state = Default::default();
    let (out, _) = answered(&tool, dir, json!({"change":"default","model":"demo one"}), true);
    assert!(out.content.ends_with("This chat keeps the model in its message box."), "{}", out.content);
    tool.approvals.state = Default::default();
    answered(&tool, dir, json!({"change":"default","model":"demo two"}), true);

    // Asking for what is set already, or for a model that is not here, shows no card.
    for args in [json!({"change":"default","model":"demo-two"}), json!({"change":"take_over","model":"unknown"}), json!({"change":"other","model":"demo-one"})] {
        assert!(run(&tool, dir, args.clone()).is_error, "{args}");
    }
    assert_eq!(tool.db.list_approvals(9).unwrap().len(), 4);

    // Nobody said yet whether another provider may answer for an account. The page asks that under the
    // reply, so the saved line does not state it: one press would make it wrong.
    let line = |tool: &DefaultModel| tool.notices.lock().unwrap().pop().unwrap();
    assert_eq!((line(&tool).text.contains("take over"), line(&tool).data), (true, None));
    let account = crate::local::new_openrouter_sign_in("Router".into(), "studio/first".into(), "auto".into());
    crate::local::save_reviewed_provider(&tool.db, "owner", &account, "fake-key-value", false, true, None).unwrap();
    tool.approvals.state = Default::default();
    let (out, _) = answered(&tool, dir, json!({"change":"default","model":"router studio first"}), true);
    assert!(out.content.contains("no other model takes over yet. Under your reply the page asks"), "{}", out.content);
    let asks = line(&tool);
    let saved = crate::local::menu::wish::standing(&tool.cfg, &tool.db).unwrap();
    assert_eq!(asks.text, "New chats start with First.");
    assert!(!saved.chat.0.is_empty() && !saved.chat.1.is_empty());
    assert_eq!(asks.data, Some(json!({"asks": true, "account": saved.chat.0, "model": saved.chat.1})));

    // A backup model that may only read changes nothing.
    tool.lane_read_only.store(true, Ordering::Relaxed);
    assert!(run(&tool, dir, json!({"change":"only_default"})).content.contains("may only read"));
}
