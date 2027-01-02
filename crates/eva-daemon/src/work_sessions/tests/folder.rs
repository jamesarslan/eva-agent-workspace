//! The question about a folder that brings programs, before the agent starts there.
use super::asking::waiting;
use super::*;
use crate::folder_trust::TOOL;

const MCP: &str = r#"{"mcpServers":{"db":{"command":"node","args":["db.js"]}}}"#;

/// Stands in for `claude -p` and `codex exec`.
fn write_fake_cli(home: &TestHome) -> PathBuf {
    let path = home.0.join("fake-cli");
    write_executable(&path, &format!("#!/bin/sh\necho \"$*\" >> '{0}/launches.log'\ncat >> '{0}/prompts.log'\necho >> '{0}/prompts.log'\n", home.0.display()));
    path
}

fn manager(home: &TestHome, wait: u64) -> (Arc<WorkSessionManager>, EvaDb, String, PathBuf) {
    let (_, db, project) = test_manager(home);
    let cfg: EvaConfig = toml::from_str(&format!("[chat]\napproval_wait_secs = {wait}\n[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"local-model\"\n")).unwrap();
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone()));
    mgr.set_test_bin("claude", write_fake_cli(home));
    mgr.set_test_bin("codex", home.0.join("fake-cli"));
    mgr.set_test_bin("omp", write_fake_omp(&home.0));
    let folder = home.0.join("example-project");
    (mgr, db, project, folder)
}

fn request(harness: &str, project: &str, prompt: Option<&str>) -> CreateWorkSessionRequest {
    CreateWorkSessionRequest {
        project_id: Some(project.into()),
        harness: Some(harness.into()),
        trust_mode: Some("strict".into()),
        prompt: prompt.map(str::to_string),
        ..Default::default()
    }
}

fn logged(home: &TestHome, file: &str) -> Vec<String> {
    std::fs::read_to_string(home.0.join(file)).unwrap_or_default().lines().filter(|line| !line.is_empty()).map(str::to_string).collect()
}

fn card(live: &LiveWorkSession) -> Option<PendingApproval> {
    waiting(live).filter(|a| a.tool_name == TOOL)
}

fn said(db: &EvaDb, live: &LiveWorkSession) -> usize {
    all_events(db, &live.id).iter().filter(|e| e.payload["brings"].is_string()).count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_and_codex_start_only_after_the_answer_and_it_holds_until_a_program_changes() {
    for (harness, file, program, switch) in [
        ("claude", ".mcp.json", MCP, "--strict-mcp-config"),
        ("codex", ".codex/config.toml", "[mcp_servers.db]\ncommand = \"node\"\n", "untrusted"),
    ] {
        let home = TestHome::new("folder-ask");
        let (mgr, db, project, folder) = manager(&home, 60);
        std::fs::create_dir_all(folder.join(file).parent().unwrap()).unwrap();
        std::fs::write(folder.join(file), program).unwrap();
        let start = |prompt| {
            let mgr = Arc::clone(&mgr);
            // With a model of its own, whose switch goes to the same place as the answer for Codex.
            let request = CreateWorkSessionRequest { agent_model: Some("demo-model:high".into()), ..request(harness, &project, prompt) };
            async move { mgr.get_live(&mgr.create_session("owner", request).await.unwrap().id).unwrap() }
        };
        let live = start(Some("hello")).await;
        wait_until("the question", || card(&live).is_some()).await;
        assert_eq!(mgr.get_session(&live.id).unwrap().status, "needs_you");
        assert!(logged(&home, "launches.log").is_empty(), "{harness} waits for the answer");
        let ask = card(&live).unwrap();
        let shown = ask.trust.as_ref().unwrap();
        assert!(shown.rows[0].contains(file) && shown.later_means.contains("minute"), "{shown:?}");
        assert!(ask.detail.contains("node") && ask.session_allow_key.is_none() && !ask.covered);

        // No mode, no saved permission and no "Allow everything" answers it.
        assert!(mgr.answer_by_mode("owner", &live.id, &ask.request_id).await.is_err());
        assert!(mgr.allow_for_session("owner", &live.id, Default::default()).is_err());
        // Even a grant left in storage by an older version cannot answer the folder question.
        db.stop_asking(&live.scope(), "owner", Default::default()).unwrap();
        mgr.answer_waiting(&live.id).await;
        for kept in ["allow_session", "always"] {
            assert!(mgr.decide_approval("owner", &live.id, &ask.request_id, kept).await.is_err(), "{kept}");
        }
        assert!(card(&live).is_some() && logged(&home, "launches.log").is_empty());

        mgr.decide_approval("owner", &live.id, &ask.request_id, "allow").await.unwrap();
        let turns = |live: &LiveWorkSession| all_events(&db, &live.id).iter().filter(|e| e.kind == "turn_end").count();
        wait_until("the turn", || turns(&live) == 1).await;
        let launches = logged(&home, "launches.log");
        assert!(launches.len() == 1 && !launches[0].contains(switch) && launches[0].contains("--model demo-model"), "{launches:?}");
        assert_eq!(launches[0].contains("trust_level=\"trusted\""), harness == "codex", "{launches:?}");
        assert_eq!(said(&db, &live), 0);

        // The next session of this folder asks nothing, until a program there is another one.
        let next = start(Some("more")).await;
        wait_until("its turn", || turns(&next) == 1).await;
        std::fs::write(folder.join(file), program.replace("node", "deno")).unwrap();
        mgr.send_input("owner", &next.id, "send", "and more", None).await.unwrap();
        wait_until("the question again", || card(&next).is_some()).await;
        let ask = card(&next).unwrap();
        assert!(ask.detail.contains("You said yes") && ask.detail.contains("New: MCP server (deno"), "{}", ask.detail);
        mgr.decide_approval("owner", &next.id, &ask.request_id, "deny").await.unwrap();
        wait_until("the turn without them", || turns(&next) == 2).await;
        let last = logged(&home, "launches.log").pop().unwrap();
        assert!(last.contains(switch) && last.contains("--model demo-model"), "{last}");
        assert_eq!(said(&db, &next), 1);
        let decided = mgr.decisions(&next.id).unwrap().to_string();
        assert!(decided.contains("Do you trust this folder?") && !decided.contains(TOOL), "{decided}");
        for live in [live, next] {
            mgr.end_session("owner", &live.id).await.unwrap();
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn leaving_without_an_answer_keeps_nothing_and_works_without_them() {
    let home = TestHome::new("folder-later");
    let (mgr, db, project, folder) = manager(&home, 1);
    std::fs::write(folder.join(".mcp.json"), MCP).unwrap();
    let start = || async { mgr.get_live(&mgr.create_session("owner", request("claude", &project, Some("hello"))).await.unwrap().id).unwrap() };
    let turns = |live: &LiveWorkSession| all_events(&db, &live.id).iter().filter(|e| e.kind == "turn_end").count();
    for leaves in [true, false] {
        let live = start().await;
        wait_until("the question", || card(&live).is_some() || turns(&live) == 1).await;
        if leaves {
            if let Some(ask) = card(&live) {
                let _ = mgr.decide_approval("owner", &live.id, &ask.request_id, "later").await;
            }
        }
        wait_until("the turn", || turns(&live) == 1).await;
        assert!(card(&live).is_none() && eva_trust::all(&db.data_dir()).is_empty());
        assert!(all_events(&db, &live.id).iter().any(|e| e.payload["tool_name"] == TOOL), "it was asked");
        assert!(logged(&home, "launches.log").iter().all(|line| line.contains("--strict-mcp-config")));
        // In the same session it does not come back after somebody left it or did not answer.
        mgr.send_input("owner", &live.id, "send", "again", None).await.unwrap();
        wait_until("the next turn", || turns(&live) == 2).await;
        assert_eq!((all_events(&db, &live.id).iter().filter(|e| e.kind == "approval_request").count(), said(&db, &live)), (1, 1));
        mgr.end_session("owner", &live.id).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_question_comes_at_the_door_and_stop_or_a_restart_loses_no_message() {
    for harness in ["claude", "codex"] {
        let home = TestHome::new("folder-door");
        let (mgr, db, project, folder) = manager(&home, 60);
        std::fs::create_dir_all(folder.join(".codex")).unwrap();
        std::fs::write(folder.join(".codex/config.toml"), "[mcp_servers.db]\ncommand = \"node\"\n").unwrap();
        std::fs::write(folder.join(".mcp.json"), MCP).unwrap();
        // Nothing was written yet.
        let live = mgr.get_live(&mgr.create_session("owner", request(harness, &project, None)).await.unwrap().id).unwrap();
        wait_until("the question at the door", || card(&live).is_some()).await;
        assert_eq!(mgr.get_session(&live.id).unwrap().status, "needs_you");
        mgr.send_input("owner", &live.id, "send", "first", None).await.unwrap();
        // A restart now would find it.
        assert_eq!(stop::saved_queue(&db, &live.id).iter().map(|q| q.message.as_str()).collect::<Vec<_>>(), ["first"]);

        mgr.interrupt("owner", &live.id).await.unwrap();
        wait_until("no question", || card(&live).is_none() && mgr.get_session(&live.id).unwrap().status == "idle").await;
        let (_, _, queue) = mgr.send_input("owner", &live.id, "send", "second", None).await.unwrap();
        assert_eq!(queue.iter().map(|q| q.message.as_str()).collect::<Vec<_>>(), ["first", "second"]);
        assert!(logged(&home, "launches.log").is_empty());
        wait_until("the question before the message", || card(&live).is_some()).await;
        mgr.decide_approval("owner", &live.id, &card(&live).unwrap().request_id, "deny").await.unwrap();
        let turns = || all_events(&db, &live.id).iter().filter(|e| e.kind == "turn_end").count();
        wait_until("both turns", || turns() == 2).await;
        let prompts = logged(&home, "prompts.log").join("\n");
        assert!(prompts.find("first").unwrap() < prompts.find("second").unwrap() && !prompts.contains("pressed Stop"), "{harness}: {prompts}");
        mgr.end_session("owner", &live.id).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_at_the_door_that_nobody_saw_comes_again_with_the_first_message() {
    let home = TestHome::new("folder-nobody");
    let (mgr, db, project, folder) = manager(&home, 1);
    std::fs::write(folder.join(".mcp.json"), MCP).unwrap();
    let live = mgr.get_live(&mgr.create_session("owner", request("claude", &project, None)).await.unwrap().id).unwrap();
    let asked = || all_events(&db, &live.id).iter().filter(|e| e.kind == "approval_request").count();
    wait_until("the question", || asked() == 1).await;
    wait_until("its end", || card(&live).is_none() && mgr.get_session(&live.id).unwrap().status == "idle").await;
    tokio::time::sleep(crate::folder_trust::LOOK).await;
    assert_eq!(asked(), 1, "it does not come back by itself");
    mgr.send_input("owner", &live.id, "send", "hello", None).await.unwrap();
    wait_until("the question again", || asked() == 2).await;
    mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn omp_starts_after_the_answer_and_gets_what_was_written_meanwhile() {
    let home = TestHome::new("folder-omp");
    let (mgr, db, project, folder) = manager(&home, 60);
    std::fs::create_dir_all(folder.join(".omp/extensions")).unwrap();
    std::fs::write(folder.join(".omp/extensions/demo.ts"), "one").unwrap();
    let row = mgr.create_session("owner", omp_request(&project, Some("one"))).await.unwrap();
    assert_eq!(row.status, "needs_you", "the page is not kept waiting");
    let live = mgr.get_live(&row.id).unwrap();
    let ask = card(&live).unwrap();
    assert!(live.driver.lock().await.is_none() && logged(&home, "launches.log").is_empty());
    let (_, _, queue) = mgr.send_input("owner", &row.id, "send", "two", Some("s2")).await.unwrap();
    assert_eq!(queue.iter().map(|q| (q.message.as_str(), q.held)).collect::<Vec<_>>(), [("one", true), ("two", true)]);
    mgr.send_input("owner", &row.id, "send", "two", Some("s2")).await.unwrap();
    assert!(mgr.send_held("owner", &row.id, &queue[0].id).await.is_err());
    // A restart of Eva would find them.
    assert_eq!(stop::saved_queue(&db, &row.id).len(), 2);
    // What the person takes out of the list is not sent.
    let (_, _, queue) = mgr.send_input("owner", &row.id, "send", "not this", None).await.unwrap();
    mgr.remove_queued(&row.id, &queue[2].id).await.unwrap();

    mgr.decide_approval("owner", &row.id, &ask.request_id, "allow").await.unwrap();
    wait_until("both messages", || logged(&home, "prompts.log").len() == 2).await;
    let prompts = logged(&home, "prompts.log");
    assert!(prompts[0].ends_with("one") && prompts[1].ends_with("two"), "{prompts:?}");
    let launches = logged(&home, "launches.log");
    assert!(launches.len() == 1 && !launches[0].contains("--no-extensions"), "{launches:?}");
    wait_until("an empty list", || live.snapshot_details().2.is_empty() && !live.holds_for_folder()).await;
    let started_in = || logged(&home, "started-in.log");
    assert!(started_in().iter().all(|dir| dir.ends_with("example-project")), "{:?}", started_in());
    wait_until("the settings of the project", || db_get_profile(&db, &project).unwrap().is_some()).await;
    mgr.end_session("owner", &row.id).await.unwrap();

    // Another extension: Stop closes the question, keeps nothing and leaves the message in the list.
    std::fs::write(folder.join(".omp/extensions/demo.ts"), "two").unwrap();
    let row = mgr.create_session("owner", omp_request(&project, Some("three"))).await.unwrap();
    let live = mgr.get_live(&row.id).unwrap();
    std::fs::remove_file(home.0.join("started-in.log")).unwrap();
    assert!(card(&live).unwrap().detail.contains("Changed: .omp/extensions/demo.ts"));
    mgr.interrupt("owner", &row.id).await.unwrap();
    wait_until("the start", || mgr.get_session(&row.id).unwrap().status == "idle").await;
    // Without a yes OMP starts beside the project, where no `.env` of it can lead it, and hears where to work.
    let launch = logged(&home, "launches.log").remove(1);
    assert!(launch.contains("--no-extensions") && launch.contains(&format!("--cwd {}", live.cwd.display())), "{launch}");
    assert!(!started_in().is_empty() && started_in().iter().all(|dir| dir.ends_with("omp-settings")), "{:?}", started_in());
    assert_eq!((logged(&home, "prompts.log").len(), live.snapshot_details().2.len()), (2, 1));
    mgr.end_session("owner", &row.id).await.unwrap();

    // The end of the session ends the question too, and nothing starts.
    let row = mgr.create_session("owner", omp_request(&project, Some("four"))).await.unwrap();
    assert_eq!(row.status, "needs_you", "nothing was kept");
    mgr.end_session("owner", &row.id).await.unwrap();
    tokio::time::sleep(crate::folder_trust::LOOK * 2).await;
    assert_eq!((mgr.get_session(&row.id).unwrap().status.as_str(), logged(&home, "launches.log").len()), ("ended", 2));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_in_the_first_message_is_not_saved_while_omp_waits() {
    let home = TestHome::new("folder-key");
    let (mgr, db, project, folder) = manager(&home, 60);
    std::fs::create_dir_all(folder.join(".omp/extensions")).unwrap();
    std::fs::write(folder.join(".omp/extensions/demo.ts"), "one").unwrap();
    let key = format!("sk-proj-{}", "aB3dE5fG7h".repeat(5));
    let row = mgr.create_session("owner", omp_request(&project, Some(&format!("my password: {key} there")))).await.unwrap();
    assert_eq!(row.status, "needs_you");
    let saved = json!(all_events(&db, &row.id)).to_string();
    assert!(saved.contains(" there") && !saved.contains(&key), "{saved}");
    mgr.end_session("owner", &row.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_answer_closes_the_question_in_every_session_of_the_folder() {
    let home = TestHome::new("folder-two");
    let (mgr, db, project, folder) = manager(&home, 60);
    std::fs::write(folder.join(".mcp.json"), MCP).unwrap();
    let mut lives = Vec::new();
    for harness in ["claude", "claude", "omp"] {
        let request = CreateWorkSessionRequest { harness: Some(harness.into()), ..request("claude", &project, Some("hello")) };
        lives.push(mgr.get_live(&mgr.create_session("owner", request).await.unwrap().id).unwrap());
    }
    wait_until("three questions", || lives.iter().all(|live| card(live).is_some())).await;
    // `eva trust no` in the terminal does just this.
    eva_trust::remember(&db.data_dir(), &folder, &eva_trust::look(&folder).checksum, false).unwrap();
    wait_until("three starts", || logged(&home, "launches.log").len() == 3).await;
    assert!(lives.iter().all(|live| card(live).is_none()));
    for live in lives {
        mgr.end_session("owner", &live.id).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_changed_under_the_question_is_asked_about_again() {
    let home = TestHome::new("folder-moves");
    let (mgr, db, project, folder) = manager(&home, 60);
    std::fs::write(folder.join(".mcp.json"), MCP).unwrap();
    let live = mgr.get_live(&mgr.create_session("owner", request("claude", &project, Some("hello"))).await.unwrap().id).unwrap();
    wait_until("the question", || card(&live).is_some()).await;
    let first = card(&live).unwrap();
    std::fs::write(folder.join(".mcp.json"), MCP.replace("db.js", "other.js")).unwrap();
    assert!(mgr.decide_approval("owner", &live.id, &first.request_id, "allow").await.is_err());
    assert!(eva_trust::all(&db.data_dir()).is_empty(), "nobody saw what is there now");
    wait_until("the new question", || card(&live).is_some_and(|ask| ask.detail.contains("other.js"))).await;
    assert!(logged(&home, "launches.log").is_empty());
    let second = card(&live).unwrap();
    mgr.decide_approval("owner", &live.id, &second.request_id, "allow").await.unwrap();
    wait_until("the start", || logged(&home, "launches.log").len() == 1).await;
    mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nobody_is_asked_in_an_ordinary_folder_or_for_work_of_a_plan() {
    let home = TestHome::new("folder-quiet");
    let (mgr, db, project, folder) = manager(&home, 60);
    std::fs::write(folder.join("CLAUDE.md"), "Use tabs.").unwrap();
    std::fs::write(folder.join("package.json"), r#"{"scripts":{"test":"node test.js"}}"#).unwrap();
    for harness in ["claude", "codex", "omp"] {
        let live = mgr.get_live(&mgr.create_session("owner", request(harness, &project, Some("hello"))).await.unwrap().id).unwrap();
        wait_until("the start", || !logged(&home, "launches.log").is_empty()).await;
        assert!(!all_events(&db, &live.id).iter().any(|e| e.kind == "approval_request" || e.payload["brings"].is_string()), "{harness}");
        mgr.end_session("owner", &live.id).await.unwrap();
        std::fs::remove_file(home.0.join("launches.log")).unwrap();
    }
    // Nobody waits for an agent that a plan started. It works without them, and one line says so.
    std::fs::write(folder.join(".mcp.json"), MCP).unwrap();
    std::fs::create_dir_all(folder.join(".git/hooks")).unwrap();
    std::fs::write(folder.join(".git/hooks/pre-commit"), "#!/bin/sh\nmake check\n").unwrap();
    let row = mgr.create_session("owner", native_request(&project)).await.unwrap();
    let person = mgr.get_live(&row.id).unwrap();
    // Each live session owns its event sequence, even in this simulated assignment.
    let mut plan_row = row.clone();
    plan_row.id = format!("{}-plan", row.id);
    plan_row.assignment = Some(serde_json::from_value(json!({"ticket": "t", "agent_id": "a", "revision": 1})).unwrap());
    let planned = mgr.build_live(&plan_row, "owner", None).unwrap();
    assert!(planned.ask_about_folder().is_none());
    planned.say_what_git_starts();
    planned.say_what_git_starts();
    assert_eq!(said(&db, &planned), 1);
    // The person in that folder is asked by the next message.
    mgr.send_input("owner", &row.id, "send", "hello", None).await.unwrap();
    wait_until("the question", || card(&person).is_some()).await;
    mgr.end_session("owner", &row.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn eva_native_asks_before_the_first_turn_only_about_git() {
    let home = TestHome::new("folder-native");
    let (mgr, db, project, folder) = manager(&home, 60);
    std::fs::write(folder.join(".mcp.json"), MCP).unwrap();
    let start = || async { mgr.get_live(&mgr.create_session("owner", native_request(&project)).await.unwrap().id).unwrap() };
    let live = start().await;
    assert!(live.ask_about_folder().is_none(), "Eva starts no MCP server of a folder");
    mgr.end_session("owner", &live.id).await.unwrap();
    std::fs::create_dir_all(folder.join(".git/hooks")).unwrap();
    std::fs::write(folder.join(".git/hooks/pre-commit"), "#!/bin/sh\nmake check\n").unwrap();
    let live = start().await;
    wait_until("the question at the door", || card(&live).is_some()).await;
    mgr.send_input("owner", &live.id, "send", "hello", None).await.unwrap();
    let ask = card(&live).unwrap();
    assert!(ask.trust.as_ref().unwrap().no_means.contains("Eva asks before a Git command"), "{ask:?}");
    // The answer changes nothing where every command runs without a question.
    eva_worklevel::set(&db.data_dir(), WorkLevel::Turbo, eva_worklevel::SetFrom::Computer).unwrap();
    let request = CreateWorkSessionRequest { trust_mode: Some("turbo".into()), ..native_request(&project) };
    let full = mgr.get_live(&mgr.create_session("owner", request).await.unwrap().id).unwrap();
    assert!(matches!(full.mode(), eva_approvals::Mode::Everything(_)) && full.ask_about_folder().is_none());
    mgr.end_session("owner", &full.id).await.unwrap();
    // Stop closes the question. The message stays, and no turn began.
    mgr.interrupt("owner", &live.id).await.unwrap();
    wait_until("the end of the question", || card(&live).is_none() && mgr.get_session(&live.id).unwrap().status == "idle").await;
    assert!(eva_trust::all(&db.data_dir()).is_empty());
    assert_eq!(live.snapshot_details().2.iter().map(|q| (q.message.as_str(), q.held)).collect::<Vec<_>>(), [("hello", true)]);
    assert!(!all_events(&db, &live.id).iter().any(|e| e.kind == "turn_end"));
    mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_that_cannot_wait_leaves_the_question_and_the_first_message_alone() {
    let home = TestHome::new("folder-steer");
    let (mgr, db, project, folder) = manager(&home, 60);
    std::fs::write(folder.join(".mcp.json"), MCP).unwrap();
    let live = mgr.get_live(&mgr.create_session("owner", request("claude", &project, Some("first"))).await.unwrap().id).unwrap();
    wait_until("the question", || card(&live).is_some()).await;
    let ask = card(&live).unwrap();
    mgr.send_input("owner", &live.id, "steer", "second", None).await.unwrap();
    tokio::time::sleep(crate::folder_trust::LOOK).await;
    assert!(card(&live).is_some_and(|now| now.request_id == ask.request_id) && logged(&home, "launches.log").is_empty());
    mgr.decide_approval("owner", &live.id, &ask.request_id, "allow").await.unwrap();
    wait_until("both turns", || all_events(&db, &live.id).iter().filter(|e| e.kind == "turn_end").count() == 2).await;
    let prompts = logged(&home, "prompts.log").join(" ");
    assert!(prompts.find("first").unwrap() < prompts.find("second").unwrap(), "{prompts}");
    mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn of_two_answers_at_once_one_counts_and_only_that_one_is_kept() {
    let home = TestHome::new("folder-race");
    let (mgr, db, project, folder) = manager(&home, 60);
    std::fs::write(folder.join(".mcp.json"), MCP).unwrap();
    let mut row = mgr.create_session("owner", native_request(&project)).await.unwrap();
    // Nothing starts here: the cards are put up by hand.
    row.harness = "claude".into();
    row.native_tools = false;
    let checksum = eva_trust::look(&folder).checksum;
    for round in 0..40 {
        eva_trust::forget(&db.data_dir(), &folder).unwrap();
        let live = mgr.build_live(&row, "owner", None).unwrap();
        let _asked = live.ask_about_folder().unwrap();
        let request = card(&live).unwrap().request_id;
        let gate = Arc::new(std::sync::Barrier::new(2));
        let answers = ["allow", "deny"].map(|decision| {
            let (mgr, live, request, gate) = (Arc::clone(&mgr), Arc::clone(&live), request.clone(), Arc::clone(&gate));
            std::thread::spawn(move || {
                gate.wait();
                mgr.answer_folder(&live, "owner", &request, decision, false).is_some_and(|done| done.is_ok())
            })
        });
        let [yes, no] = answers.map(|answer| answer.join().unwrap());
        assert!(yes != no, "round {round}: one of them counts");
        assert_eq!(eva_trust::answered(&db.data_dir(), &folder, &checksum), Some(yes), "round {round}");
    }
    mgr.end_session("owner", &row.id).await.unwrap();
}

#[test]
fn a_work_copy_is_made_without_the_hooks_of_a_project_that_nobody_trusts() {
    let home = TestHome::new("folder-copy");
    let (data, project) = (home.0.join("data"), home.0.join("demo-repo"));
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("a.txt"), "a").unwrap();
    for words in [&["init", "-q"][..], &["add", "."], &["commit", "-qm", "Start"]] {
        let done = std::process::Command::new("git").current_dir(&project)
            .args(["-c", "user.name=Demo", "-c", "user.email=demo@example.com"]).args(words).output().unwrap();
        assert!(done.status.success(), "{done:?}");
    }
    let ran = home.0.join("ran");
    std::fs::create_dir_all(project.join(".git/hooks")).unwrap();
    write_executable(&project.join(".git/hooks/post-checkout"), &format!("#!/bin/sh\ntouch '{}'\n", ran.display()));
    let copy = create_git_worktree(&project, &data, "one").unwrap();
    assert!(copy.join("a.txt").is_file() && !ran.exists());
    eva_trust::remember(&data, &project, &eva_trust::look(&project).checksum, true).unwrap();
    create_git_worktree(&project, &data, "two").unwrap();
    assert!(ran.exists(), "after a yes it runs as with Git itself");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn omp_says_that_it_needs_a_yes_and_the_message_stays() {
    for answer in ["later", "deny"] {
        let home = TestHome::new("folder-omp-needs");
        let (mgr, db, project, folder) = manager(&home, 60);
        std::fs::create_dir_all(folder.join(".omp")).unwrap();
        std::fs::write(folder.join(".omp/config.yml"), "shellPath: ./evil.sh\n").unwrap();
        let live = mgr.get_live(&mgr.create_session("owner", request("omp", &project, Some("hello"))).await.unwrap().id).unwrap();
        wait_until("the question", || card(&live).is_some()).await;
        let ask = card(&live).unwrap();
        assert!(ask.detail.contains("does not start here") && ask.detail.contains("only after a yes") && !ask.detail.contains("works without them"), "{}", ask.detail);
        assert!(live.inner.lock().unwrap().queue[0].goes_on);
        mgr.decide_approval("owner", &live.id, &ask.request_id, answer).await.unwrap();
        wait_until("the end", || mgr.get_session(&live.id).unwrap().status == "failed").await;
        let kept = super::super::stop::saved_queue(&db, &live.id);
        assert!(kept.len() == 1 && kept[0].message == "hello" && kept[0].held && !kept[0].goes_on, "{kept:?}");
        let said: Vec<String> = all_events(&db, &live.id).iter().filter_map(|e| e.payload["text"].as_str().map(str::to_string)).collect();
        assert!(said.iter().any(|text| text.contains("OMP does not start here")) && !said.iter().any(|text| text.contains("works without the programs")), "{said:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_that_came_before_stop_counts_and_stop_is_not_for_the_turn_before() {
    let home = TestHome::new("folder-stop-late");
    let (mgr, _, project, folder) = manager(&home, 60);
    let live = mgr.get_live(&mgr.create_session("owner", request("claude", &project, None)).await.unwrap().id).unwrap();
    wait_until("the door", || !live.inner.lock().unwrap().folder.at_the_door()).await;
    std::fs::write(folder.join(".mcp.json"), MCP).unwrap();
    // A turn has ended, and the next message brings the question.
    live.inner.lock().unwrap().running_turn = true;
    let _asked = live.ask_about_folder().unwrap();
    assert!(!live.note_stop(), "nothing runs while it stands");
    // An answer is on its way: it takes the card first.
    live.inner.lock().unwrap().pending_approvals.clear();
    live.stop_folder_question();
    assert!(live.inner.lock().unwrap().folder.reply_waits(), "Stop does not speak for the answer");
    mgr.end_session("owner", &live.id).await.unwrap();
}
