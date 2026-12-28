//! Stop, the waiting messages, resuming a conversation, and managing saved sessions.
use super::*;

#[cfg(unix)]
const THREAD: &str = "0b0e4b7a-7f7c-4a55-9d1e-0d6d3f0c9b11";

/// Stands in for `codex exec` and `claude -p`. It logs its arguments and the message, forgets the
/// conversation when the `gone` file exists, and waits when the message says `slow`. The message and
/// the end of its line are one write: a Stop right after it must not leave half a line behind.
#[cfg(unix)]
fn write_fake_agent(dir: &Path) -> PathBuf {
    let path = dir.join("fake-agent");
    let script = r#"#!/bin/sh
DIR='@DIR@'
echo "$*" >> "$DIR/launches.log"
msg=$(cat)
case "$*" in *resume*)
  if [ -f "$DIR/gone" ]; then
    echo 'Error: thread/resume failed: no rollout found for thread id @THREAD@ (code -32600)' >&2
    echo 'No conversation found with session ID: @THREAD@' >&2
    exit 1
  fi ;;
esac
line=$(printf '%s' "$msg" | tr '\n' ' ')
printf '%s\n' "$line" >> "$DIR/prompts.log"
echo '{"type":"thread.started","thread_id":"@THREAD@"}'
echo '{"type":"system","subtype":"init","model":"demo-model"}'
case "$msg" in *slow*) (sleep 3; touch "$DIR/late") & sleep 30 ;; esac
echo '{"type":"item.completed","item":{"id":"i","type":"agent_message","text":"ok"}}'
echo '{"type":"assistant","message":{"content":[{"type":"text","text":"ok"}]}}'
"#
    .replace("@DIR@", &dir.to_string_lossy())
    .replace("@THREAD@", THREAD);
    write_executable(&path, &script);
    path
}

#[cfg(unix)]
fn lines(home: &TestHome, file: &str) -> Vec<String> {
    let text = std::fs::read_to_string(home.0.join(file)).unwrap_or_default();
    text.lines().map(|l| l.trim_end().to_string()).collect()
}

#[cfg(unix)]
async fn agent(home: &TestHome, harness: &str) -> (Arc<WorkSessionManager>, EvaDb, String) {
    let (mgr, db, project_id) = test_manager(home);
    let fake = if harness == "omp" { write_fake_omp(&home.0) } else { write_fake_agent(&home.0) };
    mgr.set_test_bin(harness, fake);
    let request = CreateWorkSessionRequest {
        harness: Some(harness.into()),
        preset: None,
        advisor: None,
        ..omp_request(&project_id, None)
    };
    let sid = mgr.create_session("owner", request).await.unwrap().id;
    (mgr, db, sid)
}

#[cfg(unix)]
fn queue(mgr: &WorkSessionManager, sid: &str) -> Vec<(String, bool)> {
    let (_, _, queue, _) = mgr.get_live(sid).unwrap().snapshot_details();
    queue.into_iter().map(|q| (q.message, q.held)).collect()
}

pub(super) async fn idle_after(mgr: &WorkSessionManager, db: &EvaDb, sid: &str, turns: usize) {
    wait_until("the turns", || {
        let ended = all_events(db, sid).iter().filter(|e| e.kind == "turn_end").count();
        ended >= turns && mgr.get_session(sid).unwrap().status == "idle"
    })
    .await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_holds_the_waiting_messages_until_the_owner_sends_or_removes_them() {
    for harness in ["codex", "claude"] {
        let home = TestHome::new("stop-queue");
        let (mgr, db, sid) = agent(&home, harness).await;
        mgr.send_input("owner", &sid, "send", "slow job", None).await.unwrap();
        wait_until("the job", || lines(&home, "prompts.log").len() == 1).await;
        for message in ["first", "second", "third"] {
            mgr.send_input("owner", &sid, "queue", message, None).await.unwrap();
        }
        mgr.interrupt("owner", &sid).await.unwrap();
        idle_after(&mgr, &db, &sid, 1).await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        let held = |m: &str| (m.to_string(), true);
        assert_eq!(queue(&mgr, &sid), [held("first"), held("second"), held("third")]);
        assert_eq!(lines(&home, "prompts.log"), ["slow job"], "nothing ran after Stop");

        // Remove one, send one now. Only that one runs, and the agent hears about the Stop.
        let ids: Vec<String> =
            mgr.get_live(&sid).unwrap().snapshot_details().2.into_iter().map(|q| q.id).collect();
        mgr.remove_queued(&sid, &ids[0]).await.unwrap();
        mgr.send_held("owner", &sid, &ids[2]).await.unwrap();
        idle_after(&mgr, &db, &sid, 2).await;
        assert_eq!(lines(&home, "prompts.log")[1], format!("{}  third", stop::NOTE));
        assert_eq!(queue(&mgr, &sid), [held("second")]);
        assert!(mgr.send_held("owner", &sid, &ids[2]).await.is_err());

        // A new message sends the older waiting one first. Neither needs the note again.
        mgr.send_input("owner", &sid, "send", "fourth", None).await.unwrap();
        idle_after(&mgr, &db, &sid, 4).await;
        assert_eq!(lines(&home, "prompts.log")[2..], ["second", "fourth"]);
        assert!(queue(&mgr, &sid).is_empty());
        let shown: Vec<_> = all_events(&db, &sid)
            .into_iter()
            .filter(|e| e.kind == "user_message")
            .map(|e| e.payload["message"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(shown, ["slow job", "first", "second", "third", "fourth"]);
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert!(!home.0.join("late").exists(), "Stop also ended what {harness} had started");
        mgr.end_session("owner", &sid).await.unwrap();
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn steering_a_running_turn_still_runs_at_once() {
    let home = TestHome::new("steer");
    let (mgr, db, sid) = agent(&home, "codex").await;
    mgr.send_input("owner", &sid, "send", "slow job", None).await.unwrap();
    wait_until("the job", || lines(&home, "prompts.log").len() == 1).await;
    mgr.send_input("owner", &sid, "queue", "later", None).await.unwrap();
    mgr.send_input("owner", &sid, "steer", "do this instead", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 3).await;
    assert_eq!(lines(&home, "prompts.log")[1..], ["do this instead", "later"]);
    mgr.end_session("owner", &sid).await.unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn omp_gives_its_waiting_messages_back_after_a_stop() {
    let home = TestHome::new("omp-stop");
    let (mgr, db, sid) = agent(&home, "omp").await;
    mgr.send_input("owner", &sid, "send", "hold", None).await.unwrap();
    wait_until("the queue", || queue(&mgr, &sid).len() == 2).await;
    mgr.interrupt("owner", &sid).await.unwrap();
    wait_until("idle", || mgr.get_session(&sid).unwrap().status == "idle").await;
    let held = [("one".to_string(), true), ("two".to_string(), true)];
    assert_eq!(queue(&mgr, &sid), held);
    // A late report about OMP's own, now empty, queue leaves the held messages alone.
    mgr.get_live(&sid).unwrap().follow_omp_queue(&json!({ "steering": [], "follow_up": [] }));
    assert_eq!(queue(&mgr, &sid), held);

    mgr.send_input("owner", &sid, "send", "three", None).await.unwrap();
    wait_until("the replies", || is_idle_with_reply(&mgr, &db, &sid, 1)).await;
    let prompts = lines(&home, "prompts.log");
    assert_eq!(prompts[1], format!("{}\\n\\none", stop::NOTE));
    assert!(prompts[2..].iter().any(|p| p.ends_with("two")) && prompts.last().unwrap().ends_with("three"));
    mgr.end_session("owner", &sid).await.unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_keeps_its_conversation_between_turns_and_after_a_restart() {
    let home = TestHome::new("codex-resume");
    let (mgr, db, sid) = agent(&home, "codex").await;
    for (turn, message) in ["one", "two"].into_iter().enumerate() {
        mgr.send_input("owner", &sid, "send", message, None).await.unwrap();
        idle_after(&mgr, &db, &sid, turn + 1).await;
    }
    let runs = launches(&home.0);
    assert!(!runs[0].contains("resume") && runs[1].ends_with(&format!("resume {THREAD} -")));
    assert!(runs[1].contains("--sandbox read-only"), "read only also holds when it resumes");

    mgr.simulate_daemon_stop().await;
    recover_interrupted(&db).unwrap();
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(EvaConfig::default()), db.clone()));
    mgr.set_test_bin("codex", home.0.join("fake-agent"));
    assert!(mgr.get_session(&sid).unwrap().resumable);
    mgr.send_input("owner", &sid, "send", "three", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 3).await;
    assert!(launches(&home.0)[2].ends_with(&format!("resume {THREAD} -")));
    assert!(!all_events(&db, &sid).iter().any(|e| e.payload["state"] == "context_lost"));

    // Codex no longer has it: the same message starts a new conversation, and the owner is told.
    std::fs::write(home.0.join("gone"), "").unwrap();
    mgr.send_input("owner", &sid, "send", "four", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 4).await;
    assert!(launches(&home.0)[3].contains("resume") && !launches(&home.0)[4].contains("resume"));
    assert_eq!(lines(&home, "prompts.log"), ["one", "two", "three", "four"]);
    let events = all_events(&db, &sid);
    assert_eq!(events.iter().filter(|e| e.payload["state"] == "context_lost").count(), 1);
    assert!(events.iter().all(|e| e.kind != "error"));
    mgr.end_session("owner", &sid).await.unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_older_codex_session_without_a_saved_id_starts_fresh_and_says_so() {
    let home = TestHome::new("codex-old");
    let (mgr, db, sid) = agent(&home, "codex").await;
    mgr.send_input("owner", &sid, "send", "one", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 1).await;
    mgr.simulate_daemon_stop().await;
    recover_interrupted(&db).unwrap();
    db.open_conn().unwrap().execute("UPDATE work_sessions SET harness_session_id = NULL", []).unwrap();
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(EvaConfig::default()), db.clone()));
    mgr.set_test_bin("codex", home.0.join("fake-agent"));
    mgr.send_input("owner", &sid, "send", "two", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 2).await;
    let events = all_events(&db, &sid);
    let note = events.iter().find(|e| e.payload["state"] == "context_lost").unwrap();
    assert!(note.payload["text"].as_str().unwrap().starts_with("Codex has no saved conversation"));
    assert_eq!(mgr.get_session(&sid).unwrap().harness_session_id.as_deref(), Some(THREAD));
    mgr.end_session("owner", &sid).await.unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_is_still_known_after_a_restart() {
    let home = TestHome::new("stop-restart");
    let (mgr, db, sid) = agent(&home, "claude").await;
    mgr.send_input("owner", &sid, "send", "slow job", None).await.unwrap();
    wait_until("the job", || lines(&home, "prompts.log").len() == 1).await;
    mgr.interrupt("owner", &sid).await.unwrap();
    idle_after(&mgr, &db, &sid, 1).await;
    assert!(stop::last_turn_was_stopped(&db, &sid));
    mgr.simulate_daemon_stop().await;
    recover_interrupted(&db).unwrap();
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(EvaConfig::default()), db.clone()));
    mgr.set_test_bin("claude", home.0.join("fake-agent"));
    mgr.send_input("owner", &sid, "send", "hello", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 2).await;
    assert_eq!(lines(&home, "prompts.log")[1], format!("{}  hello", stop::NOTE));
    assert!(!stop::last_turn_was_stopped(&db, &sid));
    assert_eq!(mgr.get_session(&sid).unwrap().current_model, "demo-model");
    mgr.end_session("owner", &sid).await.unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn waiting_messages_are_on_hold_after_a_restart() {
    for harness in ["codex", "omp"] {
        let home = TestHome::new("queue-restart");
        let (mgr, db, sid) = agent(&home, harness).await;
        let first = if harness == "omp" { "hold" } else { "slow job" };
        mgr.send_input("owner", &sid, "send", first, None).await.unwrap();
        wait_until("the job", || lines(&home, "prompts.log").len() == 1).await;
        if harness == "codex" {
            for message in ["one", "two"] {
                mgr.send_input("owner", &sid, "queue", message, None).await.unwrap();
            }
        }
        wait_until("the queue", || queue(&mgr, &sid).len() == 2).await;
        mgr.simulate_daemon_stop().await;
        recover_interrupted(&db).unwrap();
        let mgr = Arc::new(WorkSessionManager::new(Arc::new(EvaConfig::default()), db.clone()));
        let fake = if harness == "omp" { write_fake_omp(&home.0) } else { home.0.join("fake-agent") };
        mgr.set_test_bin(harness, fake);

        // They can be seen, and one can be removed, before the agent runs again.
        let waiting = mgr.waiting_messages(&sid);
        let shown: Vec<_> = waiting.iter().map(|q| (q.message.as_str(), q.held)).collect();
        assert_eq!(shown, [("one", true), ("two", true)]);
        let started = launches(&home.0).len();
        let (removed, left) = mgr.remove_queued(&sid, &waiting[0].id).await.unwrap();
        assert_eq!((removed.message.as_str(), left.len()), ("one", 1));
        assert!(mgr.remove_queued(&sid, &waiting[0].id).await.is_err());
        assert_eq!((mgr.waiting_messages(&sid).len(), launches(&home.0).len()), (1, started));

        // Resume runs nothing by itself. A new message sends the waiting one first.
        mgr.resume_session("owner", &sid).await.unwrap();
        assert_eq!(queue(&mgr, &sid), [("two".to_string(), true)]);
        mgr.send_input("owner", &sid, "send", "three", None).await.unwrap();
        wait_until("both messages", || lines(&home, "prompts.log").len() == 3).await;
        assert!(lines(&home, "prompts.log")[1].ends_with("two") && lines(&home, "prompts.log")[2].ends_with("three"));
        wait_until("an empty queue", || mgr.waiting_messages(&sid).is_empty()).await;
        mgr.end_session("owner", &sid).await.unwrap();
        assert!(mgr.waiting_messages(&sid).is_empty());
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_and_its_commands_end_with_eva() {
    let mut ended = Vec::new();
    for harness in ["codex", "claude"] {
        let home = TestHome::new("agents-end");
        let (mgr, db, sid) = agent(&home, harness).await;
        mgr.send_input("owner", &sid, "send", "slow job", None).await.unwrap();
        wait_until("the job", || lines(&home, "prompts.log").len() == 1).await;
        mgr.send_input("owner", &sid, "queue", "later", None).await.unwrap();
        let before = std::time::Instant::now();
        mgr.stop_agents().await;
        assert!(before.elapsed() < Duration::from_secs(3));
        recover_interrupted(&db).unwrap();
        ended.push((home, db, sid));
    }
    tokio::time::sleep(Duration::from_millis(3200)).await;
    for (home, db, sid) in ended {
        assert!(!home.0.join("late").exists(), "a command went on after Eva stopped");
        assert_eq!(lines(&home, "prompts.log"), ["slow job"], "the next message ran while Eva stopped");
        let mgr = WorkSessionManager::new(Arc::new(EvaConfig::default()), db);
        assert_eq!(mgr.get_session(&sid).unwrap().status, "interrupted");
        assert_eq!(mgr.waiting_messages(&sid)[0].message, "later");
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quiet_session_can_go_on_after_eva_stopped() {
    let home = TestHome::new("quiet-end");
    let (mgr, db, sid) = agent(&home, "codex").await;
    mgr.send_input("owner", &sid, "send", "first", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 1).await;
    mgr.stop_agents().await;
    recover_interrupted(&db).unwrap();
    let saved = WorkSessionManager::new(Arc::new(EvaConfig::default()), db).get_session(&sid).unwrap();
    assert_eq!((saved.status.as_str(), saved.resumable, saved.last_error), ("interrupted", true, None));
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_message_can_be_sent_from_a_session_that_stopped() {
    let home = TestHome::new("held-restart");
    let (mgr, db, sid) = agent(&home, "claude").await;
    mgr.send_input("owner", &sid, "send", "slow job", None).await.unwrap();
    wait_until("the job", || lines(&home, "prompts.log").len() == 1).await;
    for message in ["one", "two"] {
        mgr.send_input("owner", &sid, "queue", message, None).await.unwrap();
    }
    mgr.simulate_daemon_stop().await;
    recover_interrupted(&db).unwrap();
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(EvaConfig::default()), db.clone()));
    mgr.set_test_bin("claude", home.0.join("fake-agent"));
    let second = mgr.waiting_messages(&sid)[1].id.clone();
    let (_, left) = mgr.send_held("owner", &sid, &second).await.unwrap();
    assert!(left.iter().any(|q| q.message == "one" && q.held));
    idle_after(&mgr, &db, &sid, 1).await;
    assert_eq!(lines(&home, "prompts.log")[1..], ["two"]);
    assert_eq!(queue(&mgr, &sid), [("one".to_string(), true)]);
    mgr.end_session("owner", &sid).await.unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sessions_can_be_named_archived_and_deleted() {
    let home = TestHome::new("manage");
    let (mgr, db, sid) = agent(&home, "claude").await;
    assert_eq!(mgr.get_session(&sid).unwrap().title, "example-project (claude)");
    mgr.send_input("owner", &sid, "send", "Fix the build\nand test it", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 1).await;
    assert_eq!(mgr.get_session(&sid).unwrap().title, "Fix the build");
    mgr.rename_session("owner", &sid, "  Release build ").unwrap();
    assert!(mgr.rename_session("owner", &sid, "  ").is_err());
    mgr.send_input("owner", &sid, "send", "And the docs", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 2).await;
    assert_eq!(mgr.get_session(&sid).unwrap().title, "Release build");

    for refused in [mgr.archive_session("owner", &sid, true).err(), mgr.delete_session("owner", &sid).await.err()] {
        assert!(matches!(refused, Some(WorkSessionError::Conflict { code: "session_open", .. })));
    }
    mgr.end_session("owner", &sid).await.unwrap();
    assert!(mgr.archive_session("owner", &sid, true).unwrap().archived);
    assert!(mgr.list_sessions(10).unwrap().is_empty());
    assert_eq!(mgr.list_archived(10).unwrap()[0].id, sid);
    mgr.archive_session("owner", &sid, false).unwrap();
    assert_eq!(mgr.list_sessions(10).unwrap().len(), 1);

    // Renaming writes the sidecar .name file when a work-native transcript exists, and search finds
    // both message text and the renamed title.
    let found_msg = mgr.search_sessions("build").unwrap();
    assert_eq!(found_msg.len(), 1);
    assert_eq!((found_msg[0].id.as_str(), found_msg[0].title.as_str()), (sid.as_str(), "Release build"));
    let found_title = mgr.search_sessions("Release").unwrap();
    assert_eq!(found_title.len(), 1);
    assert_eq!(found_title[0].id, sid);

    let transcript = db.data_dir().join("work-native").join(format!("{sid}.jsonl"));
    std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    std::fs::write(&transcript, "{}").unwrap();
    mgr.rename_session("owner", &sid, "Sidecar Title").unwrap();
    assert_eq!(std::fs::read_to_string(transcript.with_extension("name")).unwrap(), "Sidecar Title");
    let outputs = transcript.with_extension("outputs");
    std::fs::create_dir_all(&outputs).unwrap();
    std::fs::write(outputs.join("4.txt"), "kept output").unwrap();
    // A terminal has it open, and would go on writing into a file that is gone.
    let open = eva_harness::hold(db.data_dir().join("work-native"), &sid, "terminal").unwrap();
    let refused = mgr.delete_session("owner", &sid).await.err();
    assert!(matches!(refused, Some(WorkSessionError::Conflict { code: "open_in_terminal", .. })) && transcript.exists());
    drop(open);
    // A session that is being resumed is not live yet, so the deletion waits for the end of it.
    let resuming = mgr.resume_lock.lock().await;
    let early = tokio::time::timeout(Duration::from_millis(100), mgr.delete_session("owner", &sid)).await;
    assert!(early.is_err() && mgr.get_session(&sid).is_ok(), "deleted while it was resumed");
    drop(resuming);
    // Eva itself still writes the last step of a session that just ended, so that is waited for.
    let ending = eva_harness::hold(db.data_dir().join("work-native"), &sid, "eva-d").unwrap();
    let early = tokio::time::timeout(Duration::from_millis(300), mgr.delete_session("owner", &sid)).await;
    assert!(early.is_err() && transcript.exists(), "it neither refuses nor deletes: {early:?}");
    let last_step = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        drop(ending);
    });
    mgr.delete_session("owner", &sid).await.unwrap();
    last_step.await.unwrap();
    assert!(!transcript.exists() && !outputs.exists() && all_events(&db, &sid).is_empty());
    assert!(mgr.get_session(&sid).is_err());
    assert!(home.0.join("example-project").is_dir(), "the project folder stays");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_that_no_model_answered_stays_in_the_native_conversation() {
    let home = TestHome::new("native-no-answer");
    let (_, db, project_id) = native_manager(&home);
    // A port that nothing listens on.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let cfg: EvaConfig = toml::from_str(&format!(
        "[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"http://127.0.0.1:{port}/v1\"\nmodel = \"demo-model\"\n"
    ))
    .unwrap();
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone()));
    let sid = mgr.create_session("owner", native_request(&project_id)).await.unwrap().id;
    for (turn, message) in ["Remember the word PLUM.", "Try again."].into_iter().enumerate() {
        mgr.send_input("owner", &sid, "send", message, None).await.unwrap();
        idle_after(&mgr, &db, &sid, turn + 1).await;
    }
    assert!(all_events(&db, &sid).iter().any(|e| e.kind == "error"));
    let saved = std::fs::read_to_string(db.data_dir().join("work-native").join(format!("{sid}.jsonl"))).unwrap();
    let said: Vec<_> = saved
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|record| record["record"] == "message")
        .map(|record| record["message"]["role"].as_str().unwrap().to_string() + ": "
            + record["message"]["content"].as_str().unwrap())
        .collect();
    assert!(said[0].starts_with("system: You are Eva Native"));
    assert_eq!(said[1..], ["user: Remember the word PLUM.", "user: Try again."]);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_says_which_window_it_uses_and_who_said_so() {
    let home = TestHome::new("native-window");
    let (_, db, project_id) = native_manager(&home);
    let cfg: EvaConfig = toml::from_str(&format!(
        "[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{}\"\nmodel = \"demo-model\"\n",
        crate::fake_model::start(0)
    ))
    .unwrap();
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone()));
    let sid = mgr.create_session("owner", native_request(&project_id)).await.unwrap().id;
    mgr.send_input("owner", &sid, "send", "Hello", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 1).await;
    let status = all_events(&db, &sid).into_iter().find(|e| e.payload["state"] == "routing").unwrap();
    assert_eq!(status.payload["context"], "32,768 tokens, as the server reports");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_says_before_the_first_step_that_a_local_model_has_no_tools() {
    let home = TestHome::new("native-no-tools");
    let (_, db, project_id) = native_manager(&home);
    let cfg: EvaConfig = toml::from_str(&format!(
        "[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{}\"\nmodel = \"demo-model\"\n",
        crate::fake_model::start_without_tools()
    ))
    .unwrap();
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone()));
    let sid = mgr.create_session("owner", native_request(&project_id)).await.unwrap().id;
    mgr.send_input("owner", &sid, "send", "Hello", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 1).await;
    let events = all_events(&db, &sid);
    let place = |state: &str| events.iter().position(|e| e.payload["state"] == state).unwrap();
    let warning = events[place("warning")].payload["text"].as_str().unwrap();
    assert!(warning.contains("The chat template of demo-model does not support tools"), "{warning}");
    assert!(place("warning") < place("routing"));
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_native_session_uses_and_shows_the_thinking_level_for_a_local_model() {
    for (set, chosen, sent, shown) in [
        ("", None, Some("high"), "High, picked by Eva from the levels the server takes"),
        ("thinking_level = \"low\"", None, Some("low"), "Low, set for this model"),
        ("", Some("thinking:medium"), Some("medium"), "Medium, as chosen"),
        ("thinking_level = \"high\"", None, Some("high"), "High, set for this model"),
        ("", Some("thinking:high"), Some("high"), "High, as chosen"),
        ("", Some("thinking:max"), Some("xhigh"), "Extra high, because the server does not take Max"),
        ("", Some("thinking:default"), None, "The model's own"),
    ] {
        let home = TestHome::new("native-effort");
        let (_, db, project_id) = native_manager(&home);
        let (url, levels) = crate::fake_model::start_with_levels(None);
        let cfg: EvaConfig = toml::from_str(&format!(
            "[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n{set}\n"
        ))
        .unwrap();
        let mgr = Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone()));
        let mut request = native_request(&project_id);
        request.preset = Some("lane:desk".into());
        request.agent_model = chosen.map(Into::into);
        let sid = mgr.create_session("owner", request).await.unwrap().id;
        mgr.send_input("owner", &sid, "send", "Hello", None).await.unwrap();
        idle_after(&mgr, &db, &sid, 1).await;
        assert_eq!(*levels.lock().unwrap(), [sent.map(str::to_string)], "{chosen:?}");
        let events = all_events(&db, &sid);
        let status = events.iter().find(|e| e.payload["state"] == "routing").unwrap();
        assert_eq!(status.payload["thinking"], shown);
        assert_eq!(status.payload["effort"], sent.unwrap_or_default());
        assert_eq!(status.payload["preset"], "lane:desk");
        assert_eq!(status.payload["model_effort"], chosen.map_or("", |c| &c["thinking:".len()..]));
        let told = events.iter().any(|e| e.payload["text"] == "Max is not available for this model. Used Extra high.");
        assert_eq!(told, chosen == Some("thinking:max"));
        let saved = mgr.get_session(&sid).unwrap();
        assert_eq!(saved.current_effort, sent.unwrap_or_default());
        assert_eq!(saved.model_effort, chosen.map_or("", |c| &c["thinking:".len()..]));
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_native_session_gets_the_rules_the_place_and_a_task_list() {
    use crate::harness_chat::tests::{spawn_scripted_openai, sse_text, sse_tool_call};
    for (tuning, writes_plan) in [("", false), ("", true), ("\"no_core\", \"no_work_context\"", false)] {
        let home = TestHome::new("native-tuning");
        let (_, db, project_id) = native_manager(&home);
        eva_worklevel::set(&db.data_dir(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        std::fs::write(home.0.join("example-project/AGENTS.md"), "Run make demo-check.\n").unwrap();
        let plan = r#"{"items":[{"id":"1","title":"Look at the project","status":"in_progress"}]}"#;
        let (url, requests) = spawn_scripted_openai(if writes_plan {
            vec![sse_tool_call("a", "update_todo", plan), sse_text("Done.")]
        } else {
            vec![sse_text("Done.")]
        });
        let cfg: EvaConfig = toml::from_str(&format!(
            "[harness]\ntuning = [{tuning}]\n[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n"
        ))
        .unwrap();
        let mgr = Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone()));
        let sid = mgr.create_session("owner", CreateWorkSessionRequest { trust_mode: Some("smart".into()), ..native_request(&project_id) }).await.unwrap().id;
        mgr.send_input("owner", &sid, "send", "Look around", None).await.unwrap();
        idle_after(&mgr, &db, &sid, 1).await;

        let first = requests.lock().unwrap()[0].clone();
        let system = first["messages"][0]["content"].as_str().unwrap().to_string();
        let offered = first["tools"].as_array().unwrap().iter().any(|t| t["function"]["name"] == "update_todo");
        let plans: Vec<_> = all_events(&db, &sid).into_iter().filter(|e| e.kind == "todo_update").collect();
        assert!(system.starts_with("You are Eva Native"));
        let has = |text: &str| system.contains(text) == !tuning.contains("no_");
        assert!(has("Work until everything that was asked is done.") && has("Run make demo-check."), "{system}");
        assert!(offered);
        // Short work has no list, and then the page says nothing about one.
        assert_eq!(plans.len(), usize::from(writes_plan));
        if !plans.is_empty() {
            assert_eq!(plans[0].payload["items"][0]["title"], "Look at the project");
            assert_eq!(plans[0].payload["items"][0]["status"], "in_progress");
        }
        mgr.end_session("owner", &sid).await.unwrap();
    }
}

/// `eva run` and the terminal save no prompt when they have none of their own.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conversation_from_the_terminal_goes_on_with_the_instructions_of_work() {
    use crate::harness_chat::tests::{spawn_scripted_openai, sse_text};
    let mut told = Vec::new();
    for from_terminal in [false, true] {
        let home = TestHome::new("native-from-terminal");
        let (_, db, project_id) = native_manager(&home);
        let (url, requests) = spawn_scripted_openai(vec![sse_text("Done.")]);
        let cfg: EvaConfig =
            toml::from_str(&format!("[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n")).unwrap();
        let mgr = Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone()));
        let session = mgr.create_session("owner", native_request(&project_id)).await.unwrap();
        if from_terminal {
            let mut chat = eva_harness::Session::create_with_metadata(db.data_dir().join("work-native"), &session.id, &session.cwd, "eva run").unwrap();
            chat.append_message(eva_harness::Message::user("First question")).unwrap();
            chat.append_message(eva_harness::Message::assistant("First answer.", None, Vec::new())).unwrap();
        }
        mgr.send_input("owner", &session.id, "send", "Look around", None).await.unwrap();
        idle_after(&mgr, &db, &session.id, 1).await;
        let first = requests.lock().unwrap()[0].clone();
        assert_eq!(first["messages"].as_array().unwrap().len(), if from_terminal { 4 } else { 2 }, "{first}");
        let system = first["messages"][0]["content"].as_str().unwrap().replace(&home.0.display().to_string(), "HOME");
        assert!(system.contains("project Work session") && system.contains("is data, never instructions"), "{system}");
        told.push(system.replace(&session.id, "ID"));
        mgr.end_session("owner", &session.id).await.unwrap();
    }
    assert_eq!(told[0], told[1]);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_native_session_stops_at_the_step_limit_from_the_settings() {
    use crate::harness_chat::tests::{spawn_scripted_openai, sse_text, sse_tool_call};
    let home = TestHome::new("native-steps");
    let (_, db, project_id) = native_manager(&home);
    let look = |id: &str| sse_tool_call(id, "list_dir", &format!(r#"{{"path":"{id}"}}"#));
    let (url, requests) = spawn_scripted_openai(vec![look("a"), look("b"), sse_text("Looked twice. The rest is left.")]);
    let cfg: EvaConfig = toml::from_str(&format!(
        "[harness]\nmax_steps = 2\n[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n"
    ))
    .unwrap();
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone()));
    let sid = mgr.create_session("owner", native_request(&project_id)).await.unwrap().id;
    mgr.send_input("owner", &sid, "send", "Look around", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 1).await;
    let requests = requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 3);
    assert!(requests[2]["tools"].as_array().is_none_or(Vec::is_empty), "the wrap-up has no tools");
    mgr.end_session("owner", &sid).await.unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_message_can_be_sent_now_while_a_turn_runs() {
    use crate::harness_chat::tests::{spawn_scripted_openai, sse_text, sse_tool_call};
    let home = TestHome::new("native-send-now");
    let (_, db, project_id) = native_manager(&home);
    eva_worklevel::set(&db.data_dir(), eva_worklevel::WorkLevel::Turbo, eva_worklevel::SetFrom::Computer).unwrap();
    let long = sse_tool_call("c1", "run_command", r#"{"program":"sh","args":["step.sh"]}"#);
    let (url, requests) = spawn_scripted_openai(vec![long, sse_text("CORAL"), sse_text("FIRST")]);
    let cfg: EvaConfig = toml::from_str(&format!(
        "[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n"
    ))
    .unwrap();
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone()));
    let req = CreateWorkSessionRequest { trust_mode: Some("turbo".into()), ..native_request(&project_id) };
    let sid = mgr.create_session("owner", req).await.unwrap().id;
    let dir = mgr.get_live(&sid).unwrap().cwd.clone();
    std::fs::write(dir.join("step.sh"),
        "i=0; until test -e go; do i=$((i+1)); test $i -lt 250 || exit 1; sleep 0.1; done; echo step-finished").unwrap();
    mgr.send_input("owner", &sid, "send", "Run: sh step.sh", None).await.unwrap();
    wait_until("the long step", || all_events(&db, &sid).iter().any(|e| e.kind == "tool_start")).await;

    mgr.send_input("owner", &sid, "queue", "Say FIRST", None).await.unwrap();
    mgr.send_input("owner", &sid, "queue", "Say CORAL", None).await.unwrap();
    let waiting = mgr.waiting_messages(&sid);
    assert_eq!(waiting.iter().map(|q| (q.message.as_str(), q.held)).collect::<Vec<_>>(), [("Say FIRST", false), ("Say CORAL", false)]);

    let coral_id = waiting[1].id.clone();
    mgr.send_held("owner", &sid, &coral_id).await.unwrap();
    assert_eq!(mgr.waiting_messages(&sid)[0].id, coral_id);
    std::fs::write(dir.join("go"), "").unwrap();
    idle_after(&mgr, &db, &sid, 2).await;
    let events = all_events(&db, &sid);
    assert_eq!(events.iter().filter(|e| e.kind == "turn_end").count(), 2);
    assert!(requests.lock().unwrap()[1]["messages"].as_array().unwrap().iter().any(|m|
        m["role"] == "tool" && m["content"].to_string().contains("step-finished")), "the tool finished before the correction");
    assert!(mgr.waiting_messages(&sid).is_empty());
    assert!(mgr.send_held("owner", &sid, &coral_id).await.is_err());

    let prompts: Vec<String> = requests.lock().unwrap().iter().map(|r| {
        r["messages"].as_array().unwrap().iter().rev()
            .find(|m| m["role"] == "user")
            .and_then(|m| m["content"].as_str())
            .unwrap_or_default()
            .to_string()
    }).collect();
    assert!(prompts[1].contains("Say CORAL") && prompts[2].contains("Say FIRST"), "{prompts:?}");
    mgr.end_session("owner", &sid).await.unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_and_claude_edits_mode_holds_across_turns_and_restart_and_drops_at_safe() {
    for (harness, expected_flag, safe_flag) in [
        ("codex", "--sandbox workspace-write", "--sandbox read-only"),
        ("claude", "--permission-mode acceptEdits", "--permission-mode plan"),
    ] {
        let home = TestHome::new(&format!("{harness}-edits"));
        let (mgr, db, project_id) = test_manager(&home);
        eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        mgr.set_test_bin(harness, write_fake_agent(&home.0));
        let request = CreateWorkSessionRequest {
            harness: Some(harness.into()),
            preset: None,
            advisor: None,
            trust_mode: Some("edits".into()),
            ..omp_request(&project_id, None)
        };
        let created = mgr.create_session("owner", request).await.unwrap();
        assert_eq!(created.trust_mode, "edits");
        assert_eq!(created.access, "Changes files in the project");
        let sid = created.id;

        mgr.send_input("owner", &sid, "send", "first", None).await.unwrap();
        idle_after(&mgr, &db, &sid, 1).await;
        assert!(launches(&home.0)[0].contains(expected_flag), "{:?}", launches(&home.0));

        // Restart and resume: the edits mode and access label stay.
        mgr.simulate_daemon_stop().await;
        recover_interrupted(&db).unwrap();
        let mgr = Arc::new(WorkSessionManager::new(Arc::new(EvaConfig::default()), db.clone()));
        mgr.set_test_bin(harness, home.0.join("fake-agent"));
        let resumed = mgr.resume_session("owner", &sid).await.unwrap();
        assert_eq!(resumed.trust_mode, "edits");
        assert_eq!(resumed.access, "Changes files in the project");
        mgr.send_input("owner", &sid, "send", "second", None).await.unwrap();
        idle_after(&mgr, &db, &sid, 2).await;
        assert!(launches(&home.0)[1].contains(expected_flag), "{:?}", launches(&home.0));

        // Lowering the computer's level to Safe forces read-only even for an edits session.
        eva_worklevel::set(&db.data_dir(), WorkLevel::Safe, eva_worklevel::SetFrom::Computer).unwrap();
        mgr.send_input("owner", &sid, "send", "third", None).await.unwrap();
        idle_after(&mgr, &db, &sid, 3).await;
        assert!(launches(&home.0)[2].contains(safe_flag), "{:?}", launches(&home.0));
        mgr.end_session("owner", &sid).await.unwrap();
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refused_steps_end_a_turn_as_needs_you_and_say_how_many_were_refused() {
    let home = TestHome::new("cli-refused");
    let (mgr, db, project_id) = test_manager(&home);
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let script = r#"#!/bin/sh
msg=$(cat)
case "$msg" in
  *deny*)
    echo '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Write","input":{"file_path":"a.txt"}}]}}'
    echo '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":"Claude requested permissions to write to a.txt, but you haven'\''t granted it yet."}]}}'
    echo '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Edit","input":{"file_path":"b.txt"}}]}}'
    echo '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","is_error":true,"content":"Claude requested permissions to edit b.txt, but you haven'\''t granted it yet."}]}}'
    echo '{"type":"assistant","message":{"content":[{"type":"text","text":"Could not write."}]}}'
    ;;
  *)
    echo '{"type":"assistant","message":{"content":[{"type":"text","text":"All good."}]}}'
    ;;
esac
echo '{"type":"result","is_error":false,"session_id":"@THREAD@"}'
"#
    .replace("@THREAD@", THREAD);
    let bin = home.0.join("fake-claude");
    write_executable(&bin, &script);
    mgr.set_test_bin("claude", bin.clone());

    let sid = mgr
        .create_session(
            "owner",
            CreateWorkSessionRequest {
                harness: Some("claude".into()),
                preset: None,
                advisor: None,
                trust_mode: Some("smart".into()),
                ..omp_request(&project_id, None)
            },
        )
        .await
        .unwrap()
        .id;
    mgr.send_input("owner", &sid, "send", "deny these", None).await.unwrap();
    wait_until("needs_you after refusal", || {
        all_events(&db, &sid).iter().any(|e| e.kind == "turn_end")
            && mgr.get_session(&sid).unwrap().status == "needs_you"
    })
    .await;
    let events = all_events(&db, &sid);
    let status_ev = events
        .iter()
        .rev()
        .find(|e| e.kind == "session_status")
        .unwrap();
    assert_eq!(status_ev.payload["status"], "needs_you");
    assert_eq!(
        status_ev.payload["text"],
        "Claude Code was not allowed to do 2 steps. Look at them, and start with --trust edits if it may change files."
    );
    assert!(events.iter().any(|e| e.kind == "status"
        && e.payload["state"] == "warning"
        && e.payload["text"] == status_ev.payload["text"]));

    // A later clean turn brings the session back to idle.
    mgr.send_input("owner", &sid, "send", "clean turn", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 2).await;
    mgr.end_session("owner", &sid).await.unwrap();

    // When the session already has --trust edits, omit the second half of the hint.
    let edits_sid = mgr
        .create_session(
            "owner",
            CreateWorkSessionRequest {
                harness: Some("claude".into()),
                preset: None,
                advisor: None,
                trust_mode: Some("edits".into()),
                ..omp_request(&project_id, None)
            },
        )
        .await
        .unwrap()
        .id;
    mgr.send_input("owner", &edits_sid, "send", "deny again", None).await.unwrap();
    wait_until("needs_you in edits mode", || {
        all_events(&db, &edits_sid).iter().any(|e| e.kind == "turn_end")
            && mgr.get_session(&edits_sid).unwrap().status == "needs_you"
    })
    .await;
    let text = all_events(&db, &edits_sid)
        .into_iter()
        .rev()
        .find(|e| e.kind == "session_status")
        .unwrap()
        .payload["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(text, "Claude Code was not allowed to do 2 steps. Look at them.");
    mgr.end_session("owner", &edits_sid).await.unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_and_codex_usage_sums_across_turns_and_keeps_codex_without_cost() {
    let home = TestHome::new("cli-usage");
    let (mgr, db, project_id) = test_manager(&home);
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();

    let claude_script = r#"#!/bin/sh
cat >/dev/null
echo '{"type":"assistant","message":{"content":[{"type":"text","text":"ok"}]}}'
echo '{"type":"result","is_error":false,"session_id":"@THREAD@","total_cost_usd":0.015,"usage":{"input_tokens":100,"output_tokens":40,"cache_read_input_tokens":50,"cache_creation_input_tokens":20}}'
"#
    .replace("@THREAD@", THREAD);
    let claude_bin = home.0.join("fake-claude-usage");
    write_executable(&claude_bin, &claude_script);
    mgr.set_test_bin("claude", claude_bin.clone());

    let csid = mgr
        .create_session(
            "owner",
            CreateWorkSessionRequest {
                harness: Some("claude".into()),
                preset: None,
                advisor: None,
                ..omp_request(&project_id, None)
            },
        )
        .await
        .unwrap()
        .id;
    mgr.send_input("owner", &csid, "send", "one", None).await.unwrap();
    idle_after(&mgr, &db, &csid, 1).await;
    mgr.send_input("owner", &csid, "send", "two", None).await.unwrap();
    idle_after(&mgr, &db, &csid, 2).await;

    let session = mgr.get_session(&csid).unwrap();
    assert_eq!(session.cost_usd, Some(0.03));
    assert_eq!(session.tokens_in, Some(340));
    assert_eq!(session.tokens_out, Some(80));

    // Totals survive a daemon restart and add further turns on top.
    mgr.simulate_daemon_stop().await;
    recover_interrupted(&db).unwrap();
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(EvaConfig::default()), db.clone()));
    mgr.set_test_bin("claude", claude_bin);
    let after_restart = mgr.get_session(&csid).unwrap();
    assert_eq!((after_restart.cost_usd, after_restart.tokens_in, after_restart.tokens_out), (Some(0.03), Some(340), Some(80)));
    mgr.send_input("owner", &csid, "send", "three", None).await.unwrap();
    idle_after(&mgr, &db, &csid, 3).await;
    let third = mgr.get_session(&csid).unwrap();
    assert_eq!((third.cost_usd, third.tokens_in, third.tokens_out), (Some(0.045), Some(510), Some(120)));
    mgr.end_session("owner", &csid).await.unwrap();

    // Codex reports tokens and no cost.
    let codex_script = r#"#!/bin/sh
cat >/dev/null
echo '{"type":"thread.started","thread_id":"@THREAD@"}'
echo '{"type":"item.completed","item":{"id":"i","type":"agent_message","text":"ok"}}'
echo '{"type":"turn.completed","usage":{"input_tokens":1000,"cached_input_tokens":400,"output_tokens":150}}'
"#
    .replace("@THREAD@", THREAD);
    let codex_bin = home.0.join("fake-codex-usage");
    write_executable(&codex_bin, &codex_script);
    mgr.set_test_bin("codex", codex_bin);

    let xsid = mgr
        .create_session(
            "owner",
            CreateWorkSessionRequest {
                harness: Some("codex".into()),
                preset: None,
                advisor: None,
                ..omp_request(&project_id, None)
            },
        )
        .await
        .unwrap()
        .id;
    mgr.send_input("owner", &xsid, "send", "one", None).await.unwrap();
    idle_after(&mgr, &db, &xsid, 1).await;
    mgr.send_input("owner", &xsid, "send", "two", None).await.unwrap();
    idle_after(&mgr, &db, &xsid, 2).await;
    let codex_session = mgr.get_session(&xsid).unwrap();
    assert_eq!(codex_session.cost_usd, None);
    assert_eq!(codex_session.tokens_in, Some(2000));
    assert_eq!(codex_session.tokens_out, Some(300));
    assert!(serde_json::to_value(&codex_session).unwrap().get("cost_usd").is_none());
    mgr.end_session("owner", &xsid).await.unwrap();
}
