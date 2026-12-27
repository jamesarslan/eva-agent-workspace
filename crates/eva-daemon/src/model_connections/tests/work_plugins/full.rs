//! All of OMP with the selected plugin tools, and what Eva adds to such a session. Each test runs
//! with the frames of OMP 19.8.6 and of 19.8.7.
use super::*;
use work_sessions::WorkSessionError;

const PIN: &str = "openai-codex/basic";

impl Lab {
    fn full(newer: bool) -> Self {
        let lab = Self::new();
        lab.share();
        lab.drivers(false);
        if newer {
            fs::write(lab.folder.join("omp-19.8.7"), "").unwrap();
        }
        lab
    }

    fn full_body(&self) -> Value {
        let mut body = self.body();
        body["model_connection"] = json!("");
        body["preset"] = json!("review");
        body["omp_tool_model"] = json!(PIN);
        body["omp_tools"] = json!("full");
        body
    }

    async fn start(&self, body: &Value) -> Result<String, WorkSessionError> {
        let request = serde_json::from_value(body.clone()).unwrap();
        self.mgr.create_session("owner", request).await.map(|s| s.id)
    }

    fn arguments(&self) -> Vec<String> {
        fs::read_to_string(self._scratch.0.join("omp-args")).unwrap().lines().map(str::to_owned).collect()
    }

    fn states(&self, id: &str, state: &str) -> Vec<Value> {
        self.mgr.list_events(id, 0, 500).unwrap().into_iter()
            .filter(|e| e.kind == "status" && e.payload["state"] == state).map(|e| e.payload).collect()
    }

    async fn until(&self, what: &str, done: impl Fn() -> bool) {
        tokio::time::timeout(Duration::from_secs(60), async {
            while !done() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.unwrap_or_else(|_| panic!("{what} did not happen"));
    }

    async fn idle(&self, id: &str) {
        self.until("the end of the turn", || self.mgr.get_session(id).unwrap().status == "idle").await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn all_of_omp_keeps_its_tools_and_a_resumed_session_gets_the_checked_plugin_tools_again() {
    for newer in [false, true] {
        let lab = Lab::full(newer);
        let mgr = &lab.mgr;
        let mut body = lab.full_body();
        body["advisor"] = json!(true);
        let id = lab.start(&body).await.unwrap();
        assert!(lab.arguments().iter().any(|a| a == "--advisor"));
        assert_eq!(lab.states(&id, "omp_plugins")[0]["full"], true);
        // The person's own approval still decides each plugin call.
        mgr.send_input("owner", &id, "send", "Inspect", None).await.unwrap();
        let item = lab.pending(&id).await;
        assert_eq!((item.tool_name.as_str(), lab.calls()), (NAME, 0));
        mgr.decide_approval("owner", &id, &item.request_id, "allow").await.unwrap();
        portable::wait_for_replies(mgr, &id, 1).await;
        assert_eq!(lab.calls(), 1);
        // OMP's own commands work. The model that was reviewed with the tools stays.
        mgr.send_input("owner", &id, "send", "/plan", None).await.unwrap();
        for refused in ["/model other/basic", "/move /tmp"] {
            assert!(mgr.send_input("owner", &id, "send", refused, None).await.is_err(), "{refused}");
        }
        for (tools, restored) in [(vec!["list_pods".to_owned()], 2), (vec![], 2)] {
            lab.store.set_omp_chat_tools(&lab.account, &tools).unwrap();
            mgr.simulate_daemon_stop().await;
            work_sessions::recover_interrupted(mgr.db()).unwrap();
            assert!(mgr.resume_session("owner", &id).await.unwrap().live);
            assert_eq!(lab.states(&id, "omp_plugins").len(), restored);
        }
        assert!(lab.states(&id, "warn").iter().any(|p| p["text"].as_str().unwrap().contains("without its plugin tools")));
        mgr.end_session("owner", &id).await.unwrap();
    }
}

/// OMP can go on by itself after a turn. A plugin tool answers only a person's own message, so
/// the call is refused, and the agent is told so and does not wait for ever.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plugin_call_that_omp_makes_by_itself_gets_an_answer() {
    for asks in [true, false] {
        let lab = Lab::full(true);
        let mgr = &lab.mgr;
        if !asks {
            fs::write(lab.folder.join("unapproved"), "").unwrap();
        }
        let id = lab.start(&lab.full_body()).await.unwrap();
        mgr.send_input("owner", &id, "send", "Later", None).await.unwrap();
        let told = || lab.states(&id, "warn").iter().any(|p| p["text"].as_str().unwrap().contains("after the end of its turn"));
        lab.until("the reason", told).await;
        let answered = || mgr.list_events(&id, 0, 500).unwrap().iter().any(|e| e.kind == "tool_end");
        lab.until("the answer to OMP", answered).await;
        lab.idle(&id).await;
        // Nobody was asked about a step that Eva would refuse anyway.
        assert!(!mgr.list_events(&id, 0, 500).unwrap().iter().any(|e| e.kind == "approval_request"));
        assert_eq!(lab.calls(), 0);
        mgr.end_session("owner", &id).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn all_of_omp_can_work_in_a_separate_worktree_but_never_with_a_shared_account() {
    let lab = Lab::full(false);
    for args in [&["init", "-q"][..], &["-c", "user.name=Demo", "-c", "user.email=demo@example.com",
        "commit", "-q", "--allow-empty", "-m", "Start"][..]] {
        assert!(std::process::Command::new("git").current_dir(&lab.folder).args(args).status().unwrap().success());
    }
    let mut body = lab.full_body();
    body["worktree"] = json!(true);
    let id = lab.start(&body).await.unwrap();
    let row = lab.mgr.get_session(&id).unwrap();
    assert!(row.worktree && row.cwd != lab.folder.to_string_lossy());
    lab.mgr.send_input("owner", &id, "send", "Inspect", None).await.unwrap();
    let item = lab.pending(&id).await;
    lab.mgr.decide_approval("owner", &id, &item.request_id, "allow").await.unwrap();
    lab.until("the plugin call", || lab.calls() == 1).await;
    lab.mgr.end_session("owner", &id).await.unwrap();
    // A client that does not name the choice reviewed the short list.
    body["omp_tools"].take();
    body.as_object_mut().unwrap().remove("omp_tools");
    assert!(lab.start(&body).await.is_err());
    let mut shared = lab.body();
    shared["omp_tools"] = json!("full");
    assert!(lab.start(&shared).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_is_shown_whole_and_only_the_approve_answer_starts_the_work() {
    for newer in [false, true] {
        let lab = Lab::full(newer);
        let mgr = &lab.mgr;
        let id = lab.start(&lab.full_body()).await.unwrap();
        mgr.send_input("owner", &id, "send", "/plan", None).await.unwrap();
        for (answer, planning) in [("Refine plan", true), ("Approve and execute", false)] {
            mgr.send_input("owner", &id, "send", "Plan", None).await.unwrap();
            let open = || mgr.get_live(&id).unwrap().snapshot_details().1;
            lab.until("the plan question", || !open().is_empty()).await;
            let question = open().remove(0);
            assert_eq!(question.plan, Some(json!({"text":"# The whole plan\n\nLast line", "whole":true})));
            assert_eq!(question.text, "Approve plan \"notes\" and start implementation?");
            assert!(!json!(question).to_string().contains("plan.md"));
            mgr.answer_question("owner", &id, &question.request_id, &json!({"value":answer})).await.unwrap();
            lab.idle(&id).await;
            lab.until("the planning state", || lab.states(&id, "omp_state").last()
                .is_some_and(|s| s["planning"] == planning)).await;
        }
        mgr.end_session("owner", &id).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_omp_settlement_cannot_end_the_next_prompt_or_skip_its_approval() {
    let lab = Lab::full(true);
    let mgr = &lab.mgr;
    let id = lab.start(&lab.full_body()).await.unwrap();
    // The peer sends agent_end now and its two confirmations only when it
    // receives the next prompt. Eva has already told the person it is idle.
    mgr.send_input("owner", &id, "send", "Late", None).await.unwrap();
    lab.idle(&id).await;
    mgr.send_input("owner", &id, "send", "Inspect", None).await.unwrap();
    lab.until("the end or approval of the next prompt", || {
        mgr.get_session(&id).unwrap().status != "running"
    }).await;
    let events = mgr.list_events(&id, 0, 500).unwrap();
    let sent = events.iter().rposition(|e| e.kind == "user_message").unwrap();
    let next = &events[sent + 1..];
    assert!(next.iter().any(|e| e.kind == "turn_end" && e.payload["event"] == "session_settled"));
    assert!(!next.iter().any(|e| e.kind == "session_status" && e.payload["status"] == "idle"));
    let item = lab.pending(&id).await;
    assert_eq!((item.tool_name.as_str(), lab.calls()), (NAME, 0));
    mgr.decide_approval("owner", &id, &item.request_id, "allow").await.unwrap();
    lab.idle(&id).await;
    assert_eq!(lab.calls(), 1);
    mgr.end_session("owner", &id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn images_helpers_commands_and_a_shorter_history_work_in_one_session() {
    for newer in [false, true] {
        let lab = Lab::full(newer);
        let mgr = &lab.mgr;
        let id = lab.start(&lab.full_body()).await.unwrap();
        let image = serde_json::from_value(json!({"type":"image/png", "data":"iVBORw0KGgo="})).unwrap();
        mgr.send_input_with("owner", &id, "send", "Look", None, crate::work_sessions::With { images: &[image], ..Default::default() }).await.unwrap();
        lab.idle(&id).await;
        lab.until("the usage", || lab.states(&id, "omp_usage").len() >= 2).await;
        assert_eq!(lab.states(&id, "omp_usage")[0]["context"]["percent"], 25.0);
        // A page that opens later gets the same numbers, and the conversation keeps no full image.
        let now = mgr.omp_now(&id).unwrap();
        assert_eq!((&now["images"], &now["usage"]["cost"]), (&json!(true), &json!(0.02)));
        // The status line in a terminal gets the same ones, and says that OMP only guesses the cost.
        let gauges = mgr.gauges(&id).unwrap();
        let context = gauges.context.unwrap();
        assert_eq!((context.used * 100 / context.room, context.of), (25, eva_turns::gauges::Of::Window));
        let cost = gauges.cost.unwrap();
        assert_eq!((cost.kind, cost.dollars), (eva_turns::gauges::CostKind::About, 0.02));
        assert!(!json!(mgr.list_events(&id, 0, 500).unwrap()).to_string().contains("iVBORw0KGgo"));
        let commands = mgr.omp_commands(&id).await.unwrap();
        let names: Vec<_> = commands["commands"].as_array().unwrap().iter().map(|c| c["name"].clone()).collect();
        assert_eq!(names, ["plan", "skill:notes"]);

        mgr.send_input("owner", &id, "send", "Helpers", None).await.unwrap();
        lab.until("the helper", || lab.states(&id, "helper_start").len() == 1).await;
        let record = mgr.omp_helper(&id, "Reader", 0).await.unwrap();
        assert_eq!(record["items"], json!([{"who":"task","text":"Read the notes"}, {"tool":"read","text":"notes.md"}]));
        mgr.tell_omp_helper("owner", &id, "Reader", "Be brief").await.unwrap();
        assert!(mgr.tell_omp_helper("owner", &id, "Other", "Be brief").await.is_err());
        // Shortening waits for the turn.
        assert!(mgr.shorten_history("owner", &id).await.is_err());
        mgr.stop_omp_helper("owner", &id, "Reader").await.unwrap();
        lab.idle(&id).await;
        assert_eq!(lab.states(&id, "helper_message")[0]["detail"]["to"], "Reader");

        mgr.send_input("owner", &id, "send", "/compact", None).await.unwrap();
        lab.idle(&id).await;
        let said = mgr.list_events(&id, 0, 500).unwrap();
        assert!(said.iter().any(|e| e.payload["text"].as_str().is_some_and(|t| t.starts_with("The history is shorter now"))));
        assert!(!said.iter().any(|e| e.payload.to_string().contains("private")));
        assert!(mgr.export_omp_session(&id).await.unwrap().ends_with(b"page"));
        mgr.end_session("owner", &id).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_starts_from_the_first_session_once_and_skills_stay_in_a_private_folder() {
    let lab = Lab::full(true);
    let mgr = &lab.mgr;
    let skill = mgr.omp_skill_choices(&lab.project)["skills"][0]["name"].clone();
    let mut body = lab.full_body();
    body["omp_skills"] = json!([skill]);
    body["omp_plugins"] = json!([]);
    body.as_object_mut().unwrap().remove("omp_tool_model");
    let id = lab.start(&body).await.unwrap();
    let folder = |arguments: Vec<String>| {
        let at = arguments.iter().position(|a| a == "--skill").unwrap();
        PathBuf::from(&arguments[at + 1])
    };
    let written = folder(lab.arguments());
    assert!(written.join("SKILL.md").is_file() && written.starts_with(mgr.db().data_dir()));
    assert_eq!(lab.states(&id, "omp_skills")[0]["skills"], json!([skill]));
    body["omp_skills"] = json!(["not-allowed"]);
    assert!(lab.start(&body).await.is_err());

    assert!(mgr.copy_omp_session("owner", &id).await.is_err());
    mgr.send_input("owner", &id, "send", "Hello", None).await.unwrap();
    portable::wait_for_replies(mgr, &id, 1).await;
    let first = mgr.get_session(&id).unwrap();
    let copy = mgr.copy_omp_session("owner", &id).await.unwrap();
    assert_ne!(copy.harness_session_id, first.harness_session_id);
    let forked = |arguments: &[String]| arguments.windows(2).any(|p| p[0] == "--fork" && Some(&p[1]) == first.harness_session_id.as_ref());
    assert!(forked(&lab.arguments()));
    assert!(mgr.list_events(&copy.id, 0, 500).unwrap().iter().any(|e| e.payload["message"] == "Hello"));
    mgr.simulate_daemon_stop().await;
    lab.until("the removal of the skills", || !written.exists()).await;
    work_sessions::recover_interrupted(mgr.db()).unwrap();
    mgr.resume_session("owner", &copy.id).await.unwrap();
    assert!(!forked(&lab.arguments()) && folder(lab.arguments()).join("SKILL.md").is_file());
    mgr.end_session("owner", &copy.id).await.unwrap();

    // A copy that cannot be made leaves no second session in the list.
    let sessions = || mgr.db().open_conn().unwrap()
        .query_row("SELECT COUNT(*) FROM work_sessions", [], |r| r.get::<_, i64>(0)).unwrap();
    mgr.db().open_conn().unwrap()
        .execute("UPDATE work_sessions SET omp_extras = 'not json' WHERE id = ?1", [&id]).unwrap();
    let before = sessions();
    assert!(mgr.copy_omp_session("owner", &id).await.is_err());
    assert_eq!(sessions(), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn access_for_one_session_does_not_reach_its_copy() {
    let lab = Lab::full(true);
    let mgr = &lab.mgr;
    let from_computer = eva_worklevel::SetFrom::Computer;
    eva_worklevel::set(&mgr.db().data_dir(), eva_worklevel::WorkLevel::Balanced, from_computer).unwrap();
    let mut body = lab.full_body();
    body["omp_plugins"] = json!([]);
    body.as_object_mut().unwrap().remove("omp_tool_model");
    // The project keeps Strict. The second session has more access, for itself only.
    let kept = lab.start(&body).await.unwrap();
    body["trust_mode"] = json!("experienced_engineer_once");
    let once = lab.start(&body).await.unwrap();
    for (id, first, copied) in [(&kept, "strict", "strict"), (&once, "experienced_engineer", "strict")] {
        mgr.send_input("owner", id, "send", "Hello", None).await.unwrap();
        portable::wait_for_replies(mgr, id, 1).await;
        lab.idle(id).await;
        assert_eq!(mgr.get_session(id).unwrap().trust_mode, first);
        let copy = mgr.copy_omp_session("owner", id).await.unwrap();
        assert_eq!(copy.trust_mode, copied);
        let told = lab.states(&copy.id, "info").iter().any(|e| e["text"].as_str().unwrap().contains("for that session only"));
        assert_eq!(told, first != copied);
        mgr.end_session("owner", &copy.id).await.unwrap();
    }
}
