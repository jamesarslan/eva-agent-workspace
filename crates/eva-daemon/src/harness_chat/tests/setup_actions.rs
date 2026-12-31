//! What people ask next about a saved routine: test it, sign in, pause, delete.
use super::*;
use crate::agent_spaces::steps;
use crate::custom_routines::{create_routine, get_record, list_runs, RoutineSchedule, ScheduleKind, SystemLocalClock, ValidatedRoutine};
use crate::harness_chat::setup_actions::SetupActionTool;

struct Fixture {
    dir: tempfile::TempDir,
    cfg: EvaConfig,
    db: EvaDb,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        crate::approvals_exec::init_schema(&db).unwrap();
        let mut cfg = EvaConfig::default();
        cfg.models.tier1_vertex_adc.enabled = false;
        cfg.models.tier2_windows_gpu.enabled = false;
        cfg.models.tier3_codex_wrapper.enabled = false;
        cfg.models.tier4_amazon_ergo.enabled = false;
        cfg.models.tier4_fedora_local.enabled = false;
        Self { dir, cfg, db }
    }

    fn routine(&self, name: &str) -> String {
        let v = ValidatedRoutine {
            name: name.into(),
            prompt: "Say what is new.".into(),
            agent: "eva".into(),
            model: None,
            schedule: RoutineSchedule { kind: ScheduleKind::Daily, time: Some("07:00".into()), hours: None, when: None, on: None },
            enabled: true,
            plugins: Vec::new(),
            sites: Vec::new(),
            browser: Default::default(),
            send_result: None,
            free_search: None,
            apps_only: None,
        };
        create_routine(&self.db, v, &SystemLocalClock).unwrap().id
    }

    fn tool(&self) -> SetupActionTool {
        SetupActionTool {
            cfg: self.cfg.clone(),
            db: self.db.clone(),
            dot_id: "eva".into(),
            thread_id: String::new(),
            actor: "owner".into(),
            approvals: ApprovalContext {
                cfg: self.cfg.clone(),
                actor: "owner".into(),
                db: self.db.clone(),
                dot_id: "eva".into(),
                thread_id: String::new(),
                turn_id: format!("turn-{}", uuid::Uuid::new_v4().simple()),
                workspace_path: self.dir.path().to_path_buf(),
                wait_timeout: Duration::from_secs(10),
                cancel: Arc::new(AtomicBool::new(false)),
                ui_tx: mpsc::channel().0,
                notices: Default::default(),
                timed_out: Default::default(),
                state: Default::default(),
                lane_read_only: Default::default(),
                access: Default::default(),
                tg_override: None,
            },
            notices: Default::default(),
            lane_read_only: Default::default(),
            outside: Default::default(),
            read_only: false,
            wrong: Default::default(),
        }
    }

    fn run(&self, tool: &SetupActionTool, args: Value) -> ToolOutput {
        let workspace = Workspace::new(self.dir.path()).unwrap();
        let cancel = AtomicBool::new(false);
        let ctx = ToolContext { output_limit: 0, ..ToolContext::new(&workspace, &cancel) };
        tool.run(args, &ctx)
    }

    fn cards(&self) -> Vec<crate::db::ApprovalCard> {
        self.db.list_approvals(50).unwrap()
    }

    /// Run a call that has to ask, and answer its card.
    fn answered(&self, tool: &SetupActionTool, args: Value, approve: bool) -> (ToolOutput, crate::db::ApprovalCard) {
        std::thread::scope(|scope| {
            let turn = scope.spawn(|| self.run(tool, args));
            let deadline = Instant::now() + Duration::from_secs(8);
            let card = loop {
                if let Some(card) = self.cards().into_iter().find(|c| c.status == "pending") {
                    break card;
                }
                assert!(Instant::now() < deadline, "no approval card appeared");
                std::thread::sleep(Duration::from_millis(20));
            };
            let who = crate::approvals_exec::Decider { actor: "owner".into(), via: "test".into() };
            crate::approvals_exec::decide(&self.cfg, &self.db, &card.id, approve, None, &who, None).unwrap();
            (turn.join().unwrap(), card)
        })
    }
}

#[test]
fn can_we_test_it_now_is_one_call_and_a_real_run() {
    let fx = Fixture::new();
    let brief = fx.routine("Morning brief");
    let tool = fx.tool();
    // No name is needed: this chat has one routine. No model is set up here, so the run fails.
    let out = fx.run(&tool, json!({"op":"run"}));
    assert!(out.is_error && out.content.contains("Morning brief ran but did not finish"), "{}", out.content);
    assert_eq!(list_runs(&fx.db, &brief, 5).len(), 1);
    assert!(fx.cards().is_empty(), "the button next to it does not ask either");
}

#[test]
fn it_is_the_routine_whose_chat_this_is() {
    let fx = Fixture::new();
    let brief = fx.routine("Morning brief");
    let other = fx.routine("Tender watch");
    let out = fx.run(&fx.tool(), json!({"op":"pause"}));
    assert!(out.is_error && out.content.contains("say which one"), "{}", out.content);
    let mut tool = fx.tool();
    tool.thread_id = get_record(&fx.db, &brief).unwrap().unwrap().thread_id;
    assert_eq!(fx.run(&tool, json!({"op":"pause"})).content.trim(), "Morning brief is paused now.");
    assert!(get_record(&fx.db, &other).unwrap().unwrap().enabled);
    let told = steps::prompt_block(&fx.db, "eva", &tool.thread_id).0;
    assert!(told.contains("This is the chat of the routine \"Morning brief\"") && told.contains("Say what is new."), "{told}");
}

#[test]
fn a_missing_step_comes_back_with_its_button() {
    let fx = Fixture::new();
    let brief = fx.routine("Morning brief");
    steps::need(&fx.db, "eva", "", "sign_in", &["mail.example.com".into()]).unwrap();
    crate::custom_routines::set_sites(&fx.db, &brief, &["mail.example.com".into()]).unwrap();
    let tool = fx.tool();
    let out = fx.run(&tool, json!({"op":"missing","name":"morning BRIEF"}));
    assert!(out.content.contains("Still missing: sign in to mail.example.com."), "{}", out.content);
    let notices = tool.notices.lock().unwrap().clone();
    assert_eq!((notices[0].kind.as_str(), notices[0].setup.clone()), ("setup_needed", Some(format!("eva/{brief}"))));
}

#[test]
fn a_chat_never_connects_to_the_persons_chrome_for_a_routine() {
    let fx = Fixture::new();
    let brief = fx.routine("Morning brief");
    crate::custom_routines::set_sites(&fx.db, &brief, &["mail.example.com".into()]).unwrap();
    fx.db.open_conn().unwrap().execute("UPDATE custom_routines SET browser='my_chrome'", []).unwrap();
    steps::browser_chosen(&fx.db, &get_record(&fx.db, &brief).unwrap().unwrap()).unwrap();
    let tool = fx.tool();
    let out = fx.run(&tool, json!({"op":"sign_in"}));
    assert!(out.content.contains("the person's own Chrome") && out.content.contains("Nothing was opened."), "{}", out.content);
    // The button under the reply does it, and testing it says what is missing.
    assert_eq!(tool.notices.lock().unwrap()[0].setup, Some(format!("eva/{brief}")));
    let out = fx.run(&tool, json!({"op":"run"}));
    assert!(out.is_error && out.content.contains("This routine waits for My Chrome to be shared with Eva"), "{}", out.content);
    assert!(list_runs(&fx.db, &brief, 5).is_empty() && fx.cards().is_empty());
}

#[test]
fn pausing_is_direct_until_text_of_others_was_read_and_deleting_always_asks() {
    let fx = Fixture::new();
    let brief = fx.routine("Morning brief");
    let on = || get_record(&fx.db, &brief).unwrap().unwrap().enabled;
    let tool = fx.tool();
    assert!(!fx.run(&tool, json!({"op":"pause"})).is_error);
    assert!(!on() && fx.cards().is_empty());

    // A page could have asked for this, so now the person decides.
    tool.outside.store(true, Ordering::Relaxed);
    let (out, card) = fx.answered(&tool, json!({"op":"resume"}), false);
    assert!(out.is_error && !on(), "{}", out.content);
    assert_eq!(card.title, "Resume the routine Morning brief");
    assert!(fx.answered(&fx.tool(), json!({"op":"delete"}), false).0.is_error);
    assert!(get_record(&fx.db, &brief).unwrap().is_some());
    assert!(!fx.answered(&fx.tool(), json!({"op":"delete"}), true).0.is_error);
    assert!(get_record(&fx.db, &brief).unwrap().is_none());
}

#[test]
fn a_read_only_model_or_agent_changes_nothing_by_itself() {
    let fx = Fixture::new();
    let brief = fx.routine("Morning brief");
    let mut tool = fx.tool();
    tool.lane_read_only.store(true, Ordering::Relaxed);
    for op in ["run", "sign_in", "pause", "delete"] {
        assert!(fx.run(&tool, json!({"op":op})).content.contains("may only read"), "{op}");
    }
    assert!(!fx.run(&tool, json!({"op":"missing"})).is_error);
    assert!(list_runs(&fx.db, &brief, 5).is_empty() && fx.cards().is_empty());
    tool = fx.tool();
    tool.read_only = true;
    assert!(fx.answered(&tool, json!({"op":"pause"}), false).0.is_error);
    assert!(get_record(&fx.db, &brief).unwrap().unwrap().enabled);
}

#[test]
fn a_wrong_name_is_answered_with_the_right_ones() {
    let fx = Fixture::new();
    fx.routine("Morning brief");
    fx.routine("News");
    let out = fx.run(&fx.tool(), json!({"op":"run","name":"Evening brief"}));
    assert!(out.content.contains("name: there is no routine or agent named 'Evening brief'"), "{}", out.content);
    for part in ["Morning brief", "News", r#"Example: {"op":"run","name":""#] {
        assert!(out.content.contains(part), "{part}: {}", out.content);
    }
    // The same wrong call a second time gets a form to copy.
    let tool = fx.tool();
    let wrong = || fx.run(&tool, json!({"op":"run","name":"Evening brief"})).content;
    let (first, second) = (wrong(), wrong());
    assert!(!first.contains("third time") && second.contains(&first), "{second}");
    assert!(second.contains("Do not send it a third time. Copy this form"), "{second}");
    // Two routines: it asks which one instead of guessing.
    assert!(fx.run(&fx.tool(), json!({"op":"run"})).content.starts_with("name: say which one"));
    // The agent has no routine of its own and reads no site.
    assert!(fx.run(&fx.tool(), json!({"op":"sign_in","name":"News"})).content.contains("reads no site"));
}

#[test]
fn a_result_is_passed_on_whole_and_not_only_its_beginning() {
    let fx = Fixture::new();
    let rec = get_record(&fx.db, &fx.routine("Morning brief")).unwrap().unwrap();
    let answer = format!("Rain today. {}\nLast line: https://example.com/news", "More news. ".repeat(60));
    let said = |text: &str| fx.db.append_message_in_thread("eva", &rec.thread_id, "assistant", "demo", text).unwrap().created_at;
    said("An older answer.");
    std::thread::sleep(Duration::from_millis(1100));
    let at = said(&answer);
    let run = crate::custom_routines::CustomRoutineRun {
        id: "run-1".into(), routine_id: rec.id.clone(), scheduled_for: None, trigger: None, started_at: at.clone(), finished_at: Some(at),
        outcome: "done".into(), summary: "Rain today.…".into(), thread_id: rec.thread_id.clone(), tools_used: Vec::new(), refused: Vec::new(), phone: String::new(),
    };
    let tool = fx.tool();
    assert_eq!(tool.answer("eva", &run), answer.trim());
    // A card for a follow-up stands in the routine's chat, so the reply elsewhere leads there.
    assert_eq!(tool.proposal("eva", &run), "");
    fx.db.open_conn().unwrap().execute("UPDATE messages SET notices='[{\"kind\":\"agent_setup\",\"text\":\"\"}]' WHERE created_at=?1", [&run.started_at]).unwrap();
    assert!(tool.proposal("eva", &run).contains(&format!("(#/chat/eva/{})", rec.thread_id)));
    // Nothing of that time stands in the chat, for example because the person deleted it.
    let gone = crate::custom_routines::CustomRoutineRun { started_at: "2020-01-01T00:00:00Z".into(), finished_at: Some("2020-01-01T00:00:09Z".into()), ..run };
    assert_eq!(tool.answer("eva", &gone), "Rain today.…");
}

#[test]
fn an_app_is_turned_off_by_its_name_and_only_the_person_turns_it_on() {
    let fx = Fixture::new();
    let mut store = eva_plugins::PluginStore::open_default(fx.db.data_dir()).unwrap();
    let notes = eva_plugins::connect::understand("https://example.com/mcp", store.catalog()).unwrap().remove(0);
    let id = store.save_understood(&notes, "Team notes", &Default::default(), &Default::default()).unwrap().id;
    let off = || eva_plugins::PluginStore::open_default(fx.db.data_dir()).unwrap().account(&id).unwrap().enabled.paused;
    let out = fx.run(&fx.tool(), json!({"op":"resume","name":"team"}));
    assert!(out.content.contains("Call connect_app") && !off(), "{}", out.content);
    let out = fx.run(&fx.tool(), json!({"op":"pause","name":"Team"}));
    assert!(!out.is_error && off() && out.content.starts_with("Team notes is off now for every agent."), "{}", out.content);
    assert!(fx.run(&fx.tool(), json!({"op":"resume","name":"Team notes"})).content.contains("Call connect_app") && off());
    assert!(fx.run(&fx.tool(), json!({"op":"delete","name":"Team"})).is_error);
    assert!(fx.run(&fx.tool(), json!({"op":"pause","name":"Te"})).content.contains("there is no routine or agent named 'Te'"));

    // A page could have asked for this, so now the person decides.
    store.set_paused(&id, false).unwrap();
    let tool = fx.tool();
    tool.outside.store(true, Ordering::Relaxed);
    let (out, card) = fx.answered(&tool, json!({"op":"pause","name":"Team"}), false);
    assert!(out.is_error && !off(), "{}", out.content);
    assert_eq!(card.title, "Turn off the app Team notes");
}

#[test]
fn a_test_of_a_team_ends_with_the_answer_of_its_last_member() {
    let fx = Fixture::new();
    let names = ["Researcher", "Writer", "Checker"];
    let ids: Vec<String> = names.iter().map(|name| fx.routine(name)).collect();
    let sql = |text: &str| fx.db.open_conn().unwrap().execute_batch(text).unwrap();
    for (at, id) in ids.iter().enumerate() {
        sql(&format!(
            "INSERT INTO custom_routine_runs(id,routine_id,started_at,finished_at,outcome,summary,seq)
             VALUES('run-{at}','{id}','2026-01-05T07:00:00Z','2026-01-05T07:01:00Z','done','Note of {}',{at})",
            names[at]
        ));
        if at > 0 {
            sql(&format!("UPDATE custom_routines SET schedule_kind='after_routine',schedule_time=NULL,schedule_on='{}' WHERE id='{id}'", ids[at - 1]));
            sql(&format!(
                "INSERT INTO routine_handovers(source_run,follower,source,source_name,text,state,at,run_id)
                 VALUES('run-{}','{id}','{}','{}','','started','2026-01-05T07:01:00Z','run-{at}')",
                at - 1, ids[at - 1], names[at - 1]
            ));
        }
    }
    let workspace = Workspace::new(fx.dir.path()).unwrap();
    let cancel = AtomicBool::new(false);
    let ctx = ToolContext { output_limit: 0, ..ToolContext::new(&workspace, &cancel) };
    let tool = fx.tool();
    let follow = |at: usize| tool.follow(&get_record(&fx.db, &ids[at]).unwrap().unwrap(), list_runs(&fx.db, &ids[at], 1).remove(0), &ctx);
    let out = follow(0).unwrap();
    assert!(out.content.starts_with("Researcher, then Writer, then Checker ran one after the other and finished."), "{}", out.content);
    assert!(out.content.contains("Note of Checker") && !out.content.contains("Note of Researcher") && tool.outside.load(Ordering::Relaxed));
    assert!(follow(2).is_none(), "nobody waits for the last one");

    sql("UPDATE routine_handovers SET state='skipped',reason='Checker was switched off.',run_id='' WHERE source_run='run-1'");
    let out = follow(0).unwrap();
    assert!(out.is_error && out.content.contains("Researcher, then Writer finished, but Checker did not start: Checker was switched off."), "{}", out.content);
}
