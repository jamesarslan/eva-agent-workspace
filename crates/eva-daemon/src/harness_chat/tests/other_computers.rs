//! Work on another computer, as a turn in Chat asks about it. Nothing runs here.
use super::*;
use crate::agent_spaces::access::Access;
use crate::asking_off::Scope;
use crate::approvals_exec::Decider;
use crate::other_evas::free;
use eva_approvals::{reason, Boxes, Kind, Step};

struct Asked {
    answer: ApprovalOutcome,
    /// The card, when there was one. It was refused.
    card: Option<Value>,
}

/// One question of the tool about work on `computer`.
fn ask(db: &EvaDb, thread: &str, read_only: bool, computer: &str, step: Step) -> Asked {
    let (ui_tx, ui) = mpsc::channel();
    let approvals = ApprovalContext {
        cfg: EvaConfig::default(),
        actor: "local-owner".into(),
        db: db.clone(),
        dot_id: "eva".into(),
        thread_id: thread.into(),
        turn_id: format!("t-{}", uuid::Uuid::new_v4().simple()),
        workspace_path: db.data_dir(),
        wait_timeout: Duration::from_secs(20),
        cancel: Default::default(),
        ui_tx,
        notices: Default::default(),
        timed_out: Default::default(),
        state: Default::default(),
        lane_read_only: Arc::new(AtomicBool::new(read_only)),
        access: db.project_access,
        tg_override: None,
    };
    let clock = Arc::new(clock::Clock::for_lanes(&[]));
    let request = ApprovalRequest {
        tool_name: "work_on_computer".into(),
        kind: ToolKind::Command,
        summary: String::new(),
        arguments: json!({"computer": computer, "do": "run", "command": "echo hi"}),
    };
    let asked = std::thread::spawn(move || approvals.for_steps(clock, Duration::from_secs(60))(&request, step));
    let card = ui.iter().find_map(|said| match said {
        UiMsg::Progress(stage, _, Some(id)) if stage == "approval" => Some(id),
        _ => None,
    });
    let card = card.map(|id| {
        let who = Decider { actor: "owner".into(), via: "test".into() };
        crate::approvals_exec::decide(&EvaConfig::default(), db, &id, false, None, &who, None).unwrap();
        let card = db.get_approval(&id).unwrap().unwrap();
        serde_json::from_str(&card.action_payload_json).unwrap()
    });
    Asked { answer: asked.join().unwrap(), card }
}

#[test]
fn work_on_a_computer_that_is_free_goes_on_where_allow_everything_would() {
    let home = tempfile::tempdir().unwrap();
    let mut db = EvaDb::open(home.path().join("eva.db")).unwrap();
    crate::approvals_exec::init_schema(&db).unwrap();
    db.direct_chat = true;
    db.project_access = Access::Ask;
    at_balanced(&db);
    let computers = eva_machines::Machines::new(db.data_dir(), eva_machines::SystemHost::new());
    computers.save("gpu-box", "demo@192.0.2.10").unwrap();
    computers.save("laptop", "demo@192.0.2.11").unwrap();
    let step = || Step::new(Kind::Acts).with(Some(reason::OTHER_AGENTS));
    let asks = |db: &EvaDb, read_only, computer: &str, step| ask(db, &uuid::Uuid::new_v4().to_string(), read_only, computer, step);

    let before = asks(&db, false, "gpu-box", step());
    let card = before.card.expect("Eva asks as long as nobody allowed it");
    assert!(before.answer != ApprovalOutcome::Allow && card["summary"].as_str() == Some("Work on gpu-box"), "{card}");
    assert!(card.to_string().contains("echo hi"), "{card}");
    // One yes counts for both computers, so the card has every reason. The title says where it is.
    let reasons = [reason::DELETE_OUTSIDE, reason::EVERY_TIME, reason::REMOTE, reason::SECRET_VALUE];
    let all = reasons.into_iter().fold(Step::new(Kind::Acts), |step, reason| step.with(Some(reason)));
    let card = asks(&db, false, "gpu-box", all).card.unwrap().to_string();
    assert_eq!(reasons.map(|reason| card.contains(reason)), [true, false, false, true], "{card}");

    free::tests::allow(&db, "demo@192.0.2.10", Boxes::default());
    let seen = ask(&db, "one", false, "gpu-box", step());
    assert!(seen.answer == ApprovalOutcome::Allow && seen.card.is_none());
    let kept = db.asking_state(&Scope::chat("eva", "one")).unwrap();
    assert_eq!(kept["allowed_count"], 1, "it is on the list of what ran without a question: {kept}");

    // Each of these still asks.
    let mut elsewhere = db.clone();
    elsewhere.direct_chat = false;
    for (why, seen) in [
        ("another computer", asks(&db, false, "laptop", step())),
        ("a turn from a phone", asks(&elsewhere, false, "gpu-box", step())),
        ("a backup model that only reads", asks(&db, true, "gpu-box", step())),
        ("a step that is asked about every time", asks(&db, false, "gpu-box", step().with(Some(reason::EVERY_TIME)))),
    ] {
        assert!(seen.answer != ApprovalOutcome::Allow && seen.card.is_some(), "{why}");
    }
    let wipe = asks(&db, false, "gpu-box", step().with(Some(reason::WIPE)));
    assert!(wipe.answer != ApprovalOutcome::Allow && wipe.card.is_none(), "wiping is refused without a card");
}

#[test]
fn a_routine_has_no_way_to_another_computer_also_where_work_there_is_free() {
    let mut f = project_fixture("routine-other-computers");
    crate::approvals_exec::init_schema(&f.db).unwrap();
    f.db.direct_chat = false;
    at_balanced(&f.db);
    let computers = eva_machines::Machines::new(f.db.data_dir(), eva_machines::SystemHost::new());
    computers.save("gpu-box", "demo@192.0.2.10").unwrap();
    free::tests::allow(&f.db, "demo@192.0.2.10", Boxes::default());
    let (url, asked) = spawn_scripted_openai(vec![
        sse_tool_call("c0", "work_on_computer", r#"{"computer":"gpu-box","do":"run","command":"echo hi"}"#),
        sse_text("Finished."),
    ]);
    let cfg = make_test_cfg(&url, &f.ws, &f.dir.join("no-workbench"), &f.repo);
    run_routine_harness_turn_with_env(
        &cfg, &f.db, &dot_with_cap("eva", "orchestrator"), "one", "run-1", "Go", "", &[], Reading::default(), 6,
        &AtomicBool::new(false), None, &BinEnv::default(),
    )
    .unwrap();
    let asked = asked.lock().unwrap();
    assert!(!asked[0].to_string().contains("on_computer"), "it is not even offered");
    let answer = asked[1]["messages"].as_array().unwrap().last().unwrap().to_string();
    assert!(answer.contains("work_on_computer") && answer.to_lowercase().contains("unknown"), "{answer}");
    assert!(f.db.list_approvals(5).unwrap().is_empty());
}
