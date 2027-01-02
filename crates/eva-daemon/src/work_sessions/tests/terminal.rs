//! A conversation of `eva` in a folder is seen on the page, and has one writer.
use super::conversation::idle_after;
use super::*;
use crate::harness_chat::tests::{spawn_scripted_openai, sse_text};
use eva_agent::chats;
use eva_harness::{HarnessEvent, Held, Message, Session, StopReason};

struct Terminal {
    chat: Session,
    held: Option<Held>,
}

impl Terminal {
    /// `eva` in this folder, with one question and its answer.
    fn open(db: &EvaDb, folder: &Path) -> Self {
        let (mut chat, held) = chats::create(&db.data_dir(), &folder.to_string_lossy(), "terminal").unwrap();
        chat.use_model("local/demo-32b", [("lane".into(), "desk".into())].into()).unwrap();
        chat.append_message(Message::system("Work here.")).unwrap();
        let mut terminal = Self { chat, held: Some(held) };
        terminal.says("Why is the total wrong?", "It leaves out the count.");
        terminal
    }

    fn says(&mut self, asked: &str, answer: &str) {
        self.chat.append_message(Message::user(asked)).unwrap();
        self.chat.append_event(HarnessEvent::ToolStarted { tool_call_id: "1".into(), name: "read_file".into(), summary: "Reading src/sum.rs".into() }).unwrap();
        self.chat.append_message(Message::assistant(answer, None, vec![])).unwrap();
        self.chat.append_event(HarnessEvent::TurnFinished { reason: StopReason::Completed, steps: 1 }).unwrap();
    }

    fn id(&self) -> String {
        self.chat.id().into()
    }
}

/// Everything that was said, as the page shows it.
fn said(mgr: &WorkSessionManager, id: &str) -> Vec<String> {
    let events = mgr.list_events(id, 0, 1000).unwrap();
    assert!(events.windows(2).all(|pair| pair[0].seq < pair[1].seq));
    events.iter().filter_map(|e| e.payload["message"].as_str().or(e.payload["text"].as_str()).map(str::to_string)).collect()
}

fn code(error: WorkSessionError) -> &'static str {
    match error {
        WorkSessionError::Conflict { code, .. } => code,
        _ => "",
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_of_a_terminal_is_on_the_page_and_only_one_of_them_writes() {
    let home = TestHome::new("terminal-chat");
    let (_, db, project) = test_manager(&home);
    let (url, requests) = spawn_scripted_openai(vec![sse_text("Said by eva-d.")]);
    let manager = || {
        let lane = format!("[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n");
        Arc::new(WorkSessionManager::new(Arc::new(toml::from_str(&lane).unwrap()), db.clone()))
    };
    let mgr = manager();
    let folder = projects::get_project(&db, &project).unwrap().unwrap().folder;
    let mut terminal = Terminal::open(&db, Path::new(&folder));
    let id = terminal.id();

    let list = mgr.list_sessions(10).unwrap();
    assert_eq!(list.iter().map(|s| (s.id.as_str(), s.title.as_str(), s.open_in_terminal)).collect::<Vec<_>>(), [(id.as_str(), "Why is the total wrong?", true)]);
    let kinds: Vec<_> = mgr.list_events(&id, 0, 100).unwrap().into_iter().map(|e| e.kind).collect();
    assert_eq!(kinds, ["user_message", "tool_start", "assistant_text", "turn_end"]);
    let refused = mgr.send_input("owner", &id, "send", "And now?", None).await.unwrap_err();
    assert_eq!(code(refused), "open_in_terminal");
    assert_eq!(code(mgr.delete_session("owner", &id).await.unwrap_err()), "open_in_terminal");

    // What the terminal goes on with comes once, also for an Eva that starts again.
    terminal.says("Repair it.", "Done.");
    let all = ["Why is the total wrong?", "It leaves out the count.", "Repair it.", "Done."];
    assert_eq!(said(&mgr, &id), all);
    let again = manager();
    assert_eq!(recover_interrupted(&db).unwrap(), 0);
    assert_eq!((said(&again, &id), said(&mgr, &id)), (all.map(String::from).to_vec(), all.map(String::from).to_vec()));

    // The terminal is closed, and the folder is a project: now the page can go on.
    terminal.held = None;
    let row = mgr.get_session(&id).unwrap();
    assert_eq!((row.open_in_terminal, row.resumable, row.project_id.as_deref()), (false, true, Some(project.as_str())));
    assert_eq!((row.trust_mode.as_str(), row.kept_by.as_str()), ("strict", "terminal"));
    assert_eq!(row.preset, "lane:desk", "the model that it had");
    mgr.send_input("owner", &id, "send", "And on the page?", None).await.unwrap();
    idle_after(&mgr, &db, &id, 3).await;
    let sent = serde_json::to_string(&*requests.lock().unwrap()).unwrap();
    assert!(sent.contains("It leaves out the count.") && sent.contains("And on the page?"), "{sent}");
    // Between two turns of eva-d a terminal goes on with it, and knows what was said on the page.
    let (chat, held) = chats::open(&db.data_dir(), &id, "terminal").unwrap();
    assert!(chat.messages().iter().any(|m| matches!(m, Message::Assistant { content, .. } if content.contains("Said by eva-d."))));
    terminal = Terminal { chat, held: Some(held) };
    terminal.says("One more.", "Yes.");
    let texts = said(&mgr, &id);
    let once = |text: &str| texts.iter().filter(|one| *one == text).count() == 1;
    assert!(["And on the page?", "One more.", "Yes."].into_iter().all(once), "{texts:?}");
    assert_eq!(texts.last().unwrap(), "Yes.");
    drop(terminal);
    mgr.end_session("owner", &id).await.unwrap();
    mgr.delete_session("owner", &id).await.unwrap();
    assert!(mgr.list_sessions(10).unwrap().is_empty(), "it does not come back");
}

#[tokio::test]
async fn a_folder_that_is_no_project_is_only_read_until_it_becomes_one() {
    let home = TestHome::new("terminal-folder");
    let (mgr, db, _) = test_manager(&home);
    let folder = home.0.join("other");
    std::fs::create_dir(&folder).unwrap();
    let folder = projects::canonicalize_clean(folder).unwrap();
    let mut terminal = Terminal::open(&db, &folder);
    terminal.held = None;
    let row = mgr.get_session(&terminal.id()).unwrap();
    assert_eq!((row.project_name.as_str(), row.project_id, row.resumable), ("other", None, false));
    let refused = mgr.send_input("owner", &row.id, "send", "And now?", None).await.unwrap_err();
    assert_eq!(code(refused), "no_project");
    projects::add_project_with_sandbox(&db, &folder, Some("Other"), false).unwrap();
    let row = mgr.get_session(&row.id).unwrap();
    assert_eq!((row.project_name.as_str(), row.resumable), ("Other", true));
}

#[test]
fn what_was_taken_back_goes_and_what_eva_did_herself_is_not_told_twice() {
    let home = TestHome::new("terminal-back");
    let (mgr, db, project) = test_manager(&home);
    let folder = projects::get_project(&db, &project).unwrap().unwrap().folder;
    let mut terminal = Terminal::open(&db, Path::new(&folder));
    let id = terminal.id();
    let end = terminal.chat.end().unwrap();
    terminal.chat.append_message(Message::user("Nobody answers this one.")).unwrap();
    assert_eq!(said(&mgr, &id).len(), 3);
    terminal.chat.back_to(end).unwrap();
    assert_eq!(said(&mgr, &id).len(), 2);
    terminal.chat.append_message(Message::user("Shorter.")).unwrap();
    assert_eq!(said(&mgr, &id)[2..], ["Shorter."]);
    // Taken back, and longer than before when Eva looks again.
    terminal.chat.back_to(end).unwrap();
    terminal.chat.append_message(Message::user("This one is much longer than the one before it.")).unwrap();
    assert_eq!(said(&mgr, &id)[2..], ["This one is much longer than the one before it."]);

    let own = adopt::OwnTurn::begin(&db, &id);
    terminal.says("Said on the page.", "Answered by eva-d.");
    drop(own);
    assert_eq!(said(&mgr, &id).len(), 3, "the events of a turn come from the turn");
    // The same when eva-d ended in the middle of it.
    std::mem::forget(adopt::OwnTurn::begin(&db, &id));
    terminal.says("Said on the page.", "Cut off.");
    assert_eq!(said(&mgr, &id).len(), 3);
    terminal.says("Back at the terminal.", "Yes.");
    assert_eq!(said(&mgr, &id)[3..], ["Back at the terminal.", "Yes."]);
    // A whole turn of eva-d ran while somebody was reading: what that one found is not taken in.
    let conn = db.open_conn().unwrap();
    let read_to = || conn.query_row("SELECT read_to FROM work_sessions WHERE id = ?1", params![id], |r| r.get::<_, Option<u64>>(0)).unwrap();
    let before = read_to();
    let own = adopt::OwnTurn::begin(&db, &id);
    assert!(!adopt::moved(&conn, &id, before, 1).unwrap() && read_to().is_none(), "during the turn");
    terminal.says("Said meanwhile.", "Answered by eva-d.");
    drop(own);
    let after = read_to();
    assert!(after > before && !adopt::moved(&conn, &id, before, 1).unwrap() && !adopt::moved(&conn, &id, None, 1).unwrap());
    assert_eq!((read_to(), said(&mgr, &id).len()), (after, 5));
    // A row that is not whole yet waits.
    let file = db.data_dir().join("work-native").join(format!("{id}.jsonl"));
    use std::io::Write as _;
    let mut raw = std::fs::File::options().append(true).open(&file).unwrap();
    raw.write_all(b"{\"record\":\"message\",\"timestamp_ms\":5,").unwrap();
    assert_eq!(said(&mgr, &id).len(), 5);
    raw.write_all(b"\"message\":{\"role\":\"user\",\"content\":\"Whole now.\"}}\n").unwrap();
    assert_eq!(said(&mgr, &id)[5..], ["Whole now."]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn handoff_continues_interrupted_turn_preserves_state_and_avoids_duplicates() {
    let home = TestHome::new("terminal-handoff-continue");
    let (_, db, project) = test_manager(&home);
    eva_worklevel::set(&db.data_dir(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let (url_a, reqs_a) = spawn_scripted_openai(vec![sse_text("Wrong lane.")]);
    let (url_b, reqs_b) = spawn_scripted_openai(vec![
        sse_text("Finished the interrupted task."),
        sse_text("Added the follow-up test."),
    ]);
    let toml_cfg = format!(
        "[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url_a}\"\nmodel = \"model-a\"\n\
         [[lanes]]\nid = \"fast\"\nkind = \"openai\"\nbase_url = \"{url_b}\"\nmodel = \"model-b\"\n"
    );
    let mgr = Arc::new(WorkSessionManager::new(
        Arc::new(toml::from_str(&toml_cfg).unwrap()),
        db.clone(),
    ));
    let folder = projects::get_project(&db, &project).unwrap().unwrap().folder;

    // Terminal chat starts on `desk`, switches to `fast`, attaches a file, and is cancelled mid-turn.
    let (mut chat, held) = chats::create(&db.data_dir(), &folder, "terminal").unwrap();
    chat.use_model("local:model-a", [("lane".into(), "desk".into())].into()).unwrap();
    chat.use_model("local:model-b", [("lane".into(), "fast".into())].into()).unwrap();
    chat.append_message(Message::system("Work here.")).unwrap();
    let note_path = home.0.join("notes.txt");
    std::fs::write(&note_path, "important-attachment-data\n").unwrap();
    let attached_msg = eva_turns::message_with_files(
        &chat,
        "Finish refactoring sum.rs using the attached notes.",
        &[(note_path.as_path(), "notes.txt")],
        &eva_video::ThisComputer { limit: std::time::Duration::from_secs(5) },
    )
    .unwrap();
    chat.append_message(attached_msg).unwrap();
    chat.append_event(HarnessEvent::ToolStarted {
        tool_call_id: "t1".into(),
        name: "read_file".into(),
        summary: "Reading sum.rs".into(),
    })
    .unwrap();
    chat.append_event(HarnessEvent::TurnFinished { reason: StopReason::Cancelled, steps: 1 })
        .unwrap();
    let id = chat.id().to_string();

    // Passive adoption creates a stale row with the first header and default trust mode.
    let listed = mgr.list_sessions(10).unwrap();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].open_in_terminal);

    // While the terminal lock is held, handoff is refused without mutating the row.
    let busy = mgr
        .handoff_terminal(
            "owner",
            &id,
            &HandoffRequest {
                continue_turn: Some(true),
                trust_mode: Some("edits".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(code(busy), "open_in_terminal");
    let unchanged = db_get_session(&db, &id).unwrap().unwrap();
    assert_eq!(unchanged.kept_by, "terminal");
    assert_eq!(unchanged.preset, "lane:desk");

    // Release the lock, then hand off with explicit `edits` permission and one queued message.
    drop((chat, held));
    let handed = mgr
        .handoff_terminal(
            "owner",
            &id,
            &HandoffRequest {
                continue_turn: Some(true),
                trust_mode: Some("edits".into()),
                queued: vec!["Then add a test.".into()],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(handed.preset, "lane:fast", "latest header lane must win");
    assert_eq!(handed.trust_mode, "edits", "permission mode must be preserved");
    assert!(handed.native_tools);

    // Wait for BOTH the continuation turn AND the queued follow-up turn to finish.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let req_count = reqs_b.lock().unwrap().len();
        let row = mgr.get_session(&id).unwrap();
        if req_count >= 2 && row.status == "idle" {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for handoff continuation; reqs_b={req_count} status={}",
            row.status
        );
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(reqs_a.lock().unwrap().is_empty(), "must not fall back to the first lane");
    let captured = serde_json::to_string(&*reqs_b.lock().unwrap()).unwrap();
    assert!(captured.contains("Finish refactoring sum.rs"), "{captured}");
    assert!(captured.contains("important-attachment-data"), "{captured}");
    assert!(captured.contains("Then add a test."), "{captured}");

    // A duplicate handoff call after the turn completed must not re-run the task.
    mgr.handoff_terminal(
        "owner",
        &id,
        &HandoffRequest {
            continue_turn: Some(true),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    assert_eq!(reqs_b.lock().unwrap().len(), 2, "duplicate handoff must not double-run");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn handoff_refuses_sandbox_non_project_stale_identity_and_unconfigured_model() {
    let home = TestHome::new("terminal-handoff-refusals");
    let (_, db, project) = test_manager(&home);
    let (url, _) = spawn_scripted_openai(vec![sse_text("ok")]);
    let cfg: EvaConfig = toml::from_str(&format!(
        "[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n"
    ))
    .unwrap();
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone()));
    let project_folder = projects::get_project(&db, &project).unwrap().unwrap().folder;

    // 1. Non-project folder: refused, and never grants native_tools.
    let loose = home.0.join("loose");
    std::fs::create_dir(&loose).unwrap();
    let loose = projects::canonicalize_clean(loose).unwrap();
    let (mut s_loose, h_loose) = chats::create(&db.data_dir(), &loose.to_string_lossy(), "terminal").unwrap();
    s_loose.use_model("local:demo-model", [("lane".into(), "desk".into())].into()).unwrap();
    let loose_id = s_loose.id().to_string();
    drop((s_loose, h_loose));
    let err = mgr.handoff_terminal("owner", &loose_id, &HandoffRequest::default()).await.unwrap_err();
    assert_eq!(code(err), "no_project");
    assert!(db_get_session(&db, &loose_id).unwrap().is_none(), "must not create row on refusal");

    // 2. Sandboxed project: refused, never grants native_tools.
    let boxed = home.0.join("boxed");
    std::fs::create_dir(&boxed).unwrap();
    let boxed = projects::canonicalize_clean(boxed).unwrap();
    projects::add_project_with_sandbox(&db, &boxed, Some("Boxed"), true).unwrap();
    let (mut s_box, h_box) = chats::create(&db.data_dir(), &boxed.to_string_lossy(), "terminal").unwrap();
    s_box.use_model("local:demo-model", [("lane".into(), "desk".into())].into()).unwrap();
    let box_id = s_box.id().to_string();
    drop((s_box, h_box));
    let err = mgr.handoff_terminal("owner", &box_id, &HandoffRequest::default()).await.unwrap_err();
    assert_eq!(code(err), "native_tools_unavailable");
    assert!(db_get_session(&db, &box_id).unwrap().is_none());

    // 3. Unconfigured ad-hoc model (no lane/account): refused instead of switching to default.
    let (mut s_adhoc, h_adhoc) = chats::create(&db.data_dir(), &project_folder, "terminal").unwrap();
    s_adhoc
        .use_model("local:custom-99b", [("server".into(), "http://127.0.0.1:9999".into())].into())
        .unwrap();
    let adhoc_id = s_adhoc.id().to_string();
    drop((s_adhoc, h_adhoc));
    let err = mgr.handoff_terminal("owner", &adhoc_id, &HandoffRequest::default()).await.unwrap_err();
    assert_eq!(code(err), "model_unavailable");

    // 4. API-key sign-in header against keyless lane: refused.
    let (mut s_key, h_key) = chats::create(&db.data_dir(), &project_folder, "terminal").unwrap();
    s_key
        .use_model(
            "local:demo-model",
            [("lane".into(), "desk".into()), ("sign_in".into(), "api_key".into())].into(),
        )
        .unwrap();
    let key_id = s_key.id().to_string();
    drop((s_key, h_key));
    let err = mgr.handoff_terminal("owner", &key_id, &HandoffRequest::default()).await.unwrap_err();
    assert_eq!(code(err), "model_unavailable");

    // 5. Trust mode above Safe work-level ceiling: Forbidden.
    eva_worklevel::set(&db.data_dir(), eva_worklevel::WorkLevel::Safe, eva_worklevel::SetFrom::Computer).unwrap();
    let (mut s_safe, h_safe) = chats::create(&db.data_dir(), &project_folder, "terminal").unwrap();
    s_safe.use_model("local:demo-model", [("lane".into(), "desk".into())].into()).unwrap();
    let safe_id = s_safe.id().to_string();
    drop((s_safe, h_safe));
    let err = mgr
        .handoff_terminal(
            "owner",
            &safe_id,
            &HandoffRequest {
                trust_mode: Some("experienced_engineer".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, WorkSessionError::Forbidden(_)), "{err:?}");

    // 6. Stale native_identity on an existing row: refused without overwriting native_identity.
    let (mut s_stale, h_stale) = chats::create(&db.data_dir(), &project_folder, "terminal").unwrap();
    s_stale.use_model("local:demo-model", [("lane".into(), "desk".into())].into()).unwrap();
    let stale_id = s_stale.id().to_string();
    drop((s_stale, h_stale));
    db.open_conn()
        .unwrap()
        .execute(
            "INSERT INTO work_sessions (id, project_id, project_name, cwd, harness, preset, trust_mode, status, title, created_at, updated_at, kept_by, native_tools, native_identity)
             VALUES (?1, ?2, 'Demo', ?3, 'eva', 'lane:desk', 'strict', 'interrupted', 'Stale', '2026-12-08T00:00:00Z', '2026-12-08T00:00:00Z', '', 1, 'stale-dev:1|')",
            params![stale_id, project, project_folder],
        )
        .unwrap();
    let err = mgr.handoff_terminal("owner", &stale_id, &HandoffRequest::default()).await.unwrap_err();
    assert_eq!(code(err), "folder_changed");
    assert_eq!(
        db_get_session(&db, &stale_id).unwrap().unwrap().native_identity,
        "stale-dev:1|",
        "stale folder identity must not be overwritten"
    );

    // 7. Existing messages-only Work session (kept_by == '' and native_tools == 0): refused.
    let (mut s_msg, h_msg) = chats::create(&db.data_dir(), &project_folder, "terminal").unwrap();
    s_msg.use_model("local:demo-model", [("lane".into(), "desk".into())].into()).unwrap();
    let msg_id = s_msg.id().to_string();
    drop((s_msg, h_msg));
    db.open_conn()
        .unwrap()
        .execute(
            "INSERT INTO work_sessions (id, project_id, project_name, cwd, harness, preset, trust_mode, status, title, created_at, updated_at, kept_by, native_tools)
             VALUES (?1, ?2, 'Demo', ?3, 'eva', 'lane:desk', 'strict', 'interrupted', 'MsgOnly', '2026-12-08T00:00:00Z', '2026-12-08T00:00:00Z', '', 0)",
            params![msg_id, project, project_folder],
        )
        .unwrap();
    let err = mgr.handoff_terminal("owner", &msg_id, &HandoffRequest::default()).await.unwrap_err();
    assert_eq!(code(err), "native_tools_unavailable");
    assert!(!db_get_session(&db, &msg_id).unwrap().unwrap().native_tools);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn handoff_with_prompt_runs_task_on_ordinary_configured_project_and_deduplicates() {
    let home = TestHome::new("terminal-handoff-prompt");
    let (_, db, project) = test_manager(&home);
    let (url, reqs) = spawn_scripted_openai(vec![sse_text("Background build checked.")]);
    let cfg: EvaConfig = toml::from_str(&format!(
        "[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n"
    ))
    .unwrap();
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone()));
    let folder = projects::get_project(&db, &project).unwrap().unwrap().folder;

    // Fresh background session file with workspace header, as created by `eva run --background`.
    let (mut session, held) = chats::create(&db.data_dir(), &folder, "terminal").unwrap();
    session.use_model(chats::NO_MODEL, Default::default()).unwrap();
    let id = session.id().to_string();
    drop((session, held));

    let req = HandoffRequest {
        prompt: Some("Check the build.".into()),
        continue_turn: Some(false),
        submission_id: Some("bg-sub-1".into()),
        ..Default::default()
    };
    mgr.handoff_terminal("owner", &id, &req).await.unwrap();
    idle_after(&mgr, &db, &id, 1).await;
    assert_eq!(reqs.lock().unwrap().len(), 1);
    let sent = serde_json::to_string(&*reqs.lock().unwrap()).unwrap();
    assert!(sent.contains("Check the build."), "{sent}");

    // Retrying with the same submission_id deduplicates without re-running.
    mgr.handoff_terminal("owner", &id, &req).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    assert_eq!(reqs.lock().unwrap().len(), 1);
}

#[test]
fn put_away_aligns_with_archive_database_settings_and_protections() {
    let home = TestHome::new("terminal-put-away-align");
    let (mgr, db, project) = test_manager(&home);
    let data = db.data_dir();
    let folder = projects::get_project(&db, &project).unwrap().unwrap().folder;
    let days_ago = |days: i64| {
        (chrono::Utc::now() - chrono::Duration::days(days))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    };

    let make = |id: &str, title: &str, age_days: i64, is_run: bool, pinned: bool| {
        let dir = data.join("work-native");
        let mut s = Session::create_in(&dir, id, &folder).unwrap();
        s.use_model("local/demo", Default::default()).unwrap();
        s.append_message(Message::user(title)).unwrap();
        let file = dir.join(format!("{id}.jsonl"));
        if is_run {
            chats::mark_run(&file).unwrap();
        }
        if pinned {
            chats::set_pinned(&file, true).unwrap();
        }
        let ts = days_ago(age_days);
        let file_len = std::fs::metadata(&file).unwrap().len() as i64;
        db.open_conn()
            .unwrap()
            .execute(
                "INSERT INTO work_sessions (id, project_id, project_name, cwd, harness, preset, trust_mode, status, title, created_at, updated_at, kept_by, read_to)
                 VALUES (?1, ?2, 'Demo', ?3, 'eva', 'lane:desk', 'strict', 'idle', ?4, ?5, ?5, 'terminal', ?6)",
                params![id, project, folder, title, ts, file_len],
            )
            .unwrap();
        file
    };

    let old_chat = make("ws_oldchat01", "Old normal chat", 15, false, false);
    let old_run = make("ws_oldrun002", "Old seen run", 4, true, false);
    let unseen_run = make("ws_unseen003", "Unseen finished run", 4, true, false);
    let pinned_chat = make("ws_pinned004", "Pinned old chat", 20, false, true);
    let open_chat = make("ws_open00005", "Open old chat", 20, false, false);
    let _held_open = eva_harness::hold(data.join("work-native"), "ws_open00005", "terminal").unwrap();

    // Mark ws_unseen003 as backgrounded and unseen in seen-background.json.
    std::fs::create_dir_all(data.join("terminal")).unwrap();
    std::fs::write(
        data.join("terminal/seen-background.json"),
        r#"{"seen":{},"backgrounded":{"ws_unseen003":1000}}"#,
    )
    .unwrap();

    let active_ids = || -> Vec<String> {
        mgr.list_sessions(50).unwrap().into_iter().map(|s| s.id).collect()
    };
    let archived_ids = || -> Vec<String> {
        mgr.list_archived(50).unwrap().into_iter().map(|s| s.id).collect()
    };

    // Default (14d chats, 3d runs, 14d unseen finished work):
    let active = active_ids();
    let archived = archived_ids();
    assert!(!active.contains(&"ws_oldchat01".into()) && archived.contains(&"ws_oldchat01".into()));
    assert!(!active.contains(&"ws_oldrun002".into()) && archived.contains(&"ws_oldrun002".into()));
    assert!(active.contains(&"ws_unseen003".into()), "unseen finished run must stay available for 14d");
    assert!(active.contains(&"ws_pinned004".into()), "pinned chat must stay active");
    assert!(active.contains(&"ws_open00005".into()), "chat held open in terminal must stay active");
    // Automatic archive never deletes files or DB rows, reports archived=true on get_session,
    // and remains findable via search_sessions.
    assert!(old_chat.exists() && old_run.exists() && unseen_run.exists() && pinned_chat.exists() && open_chat.exists());
    assert!(mgr.get_session("ws_oldchat01").unwrap().archived);
    assert!(!mgr.get_session("ws_pinned004").unwrap().archived);
    assert!(mgr.search_sessions("Old normal chat").unwrap().iter().any(|f| f.id == "ws_oldchat01"));

    // Once opened/marked seen, the 4-day-old run moves into archived (3d run threshold).
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    chats::mark_seen(&unseen_run, now_secs).unwrap();
    assert!(!active_ids().contains(&"ws_unseen003".into()));
    assert!(archived_ids().contains(&"ws_unseen003".into()));

    // Unarchiving an old session brings it back and keeps it in list_sessions.
    mgr.archive_session("owner", "ws_oldchat01", false).unwrap();
    assert!(active_ids().contains(&"ws_oldchat01".into()));
    assert!(!archived_ids().contains(&"ws_oldchat01".into()));

    // Explicitly archive ws_oldchat01, then set chats.put_away_after = "never":
    // auto-put-away runs come back, while the explicitly archived chat stays archived.
    mgr.archive_session("owner", "ws_oldchat01", true).unwrap();
    std::fs::write(data.join("settings.toml"), "[chats]\nput_away_after = \"never\"\n").unwrap();
    let active_never = active_ids();
    let archived_never = archived_ids();
    assert!(active_never.contains(&"ws_oldrun002".into()), "never setting must restore auto-put-away sessions");
    assert!(active_never.contains(&"ws_unseen003".into()));
    assert!(!active_never.contains(&"ws_oldchat01".into()) && archived_never.contains(&"ws_oldchat01".into()));
    assert!(mgr.search_sessions("Old normal chat").unwrap().iter().any(|f| f.id == "ws_oldchat01"));
}

#[test]
fn put_away_paged_lists_preserve_status_bucket_order_with_old_exceptions() {
    let home = TestHome::new("terminal-put-away-paged");
    let (mgr, db, project) = test_manager(&home);
    let data = db.data_dir();
    let folder = projects::get_project(&db, &project).unwrap().unwrap().folder;
    let days_ago = |days: i64| {
        (chrono::Utc::now() - chrono::Duration::days(days))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    };
    let dir = data.join("work-native");
    let make_pinned = |id: &str, age_days: i64| {
        let mut s = Session::create_in(&dir, id, &folder).unwrap();
        s.use_model("local/demo", Default::default()).unwrap();
        s.append_message(Message::user(id)).unwrap();
        let file = dir.join(format!("{id}.jsonl"));
        chats::set_pinned(&file, true).unwrap();
        let ts = days_ago(age_days);
        let len = std::fs::metadata(&file).unwrap().len() as i64;
        db.open_conn()
            .unwrap()
            .execute(
                "INSERT INTO work_sessions (id, project_id, project_name, cwd, harness, preset, trust_mode, status, title, created_at, updated_at, kept_by, read_to)
                 VALUES (?1, ?2, 'Demo', ?3, 'eva', 'lane:desk', 'strict', 'idle', ?1, ?4, ?4, 'terminal', ?5)",
                params![id, project, folder, ts, len],
            )
            .unwrap();
    };

    // Many old auto-put-away idle sessions, plus one old running, one recent idle, one old pinned idle,
    // and one recent interrupted session (bucket 2).
    {
        let mut conn = db.open_conn().unwrap();
        let tx = conn.transaction().unwrap();
        for n in 0..80 {
            let ts = days_ago(20 + n);
            tx.execute(
                "INSERT INTO work_sessions (id, project_id, project_name, cwd, harness, preset, trust_mode, status, title, created_at, updated_at)
                 VALUES (?1, ?2, 'Demo', ?3, 'claude', 'default', 'strict', 'idle', ?1, ?4, ?4)",
                params![format!("ws_stale_{n:03}"), project, folder, ts],
            )
            .unwrap();
        }
        let old30 = days_ago(30);
        let recent1 = days_ago(1);
        let recent2 = days_ago(2);
        tx.execute(
            "INSERT INTO work_sessions (id, project_id, project_name, cwd, harness, preset, trust_mode, status, title, created_at, updated_at)
             VALUES ('ws_old_running', ?1, 'Demo', ?2, 'claude', 'default', 'strict', 'running', 'Old run', ?3, ?3),
                    ('ws_recent_idle', ?1, 'Demo', ?2, 'claude', 'default', 'strict', 'idle', 'Recent idle', ?4, ?4),
                    ('ws_recent_intr', ?1, 'Demo', ?2, 'claude', 'default', 'strict', 'interrupted', 'Recent intr', ?5, ?5)",
            params![project, folder, old30, recent2, recent1],
        )
        .unwrap();
        tx.commit().unwrap();
    }
    make_pinned("ws_old_pinned", 25);

    // Status bucket ordering must stay exact: running (0) -> recent idle (1) -> old pinned idle (1) -> recent interrupted (2).
    let ids: Vec<String> = mgr.list_sessions(10).unwrap().into_iter().map(|s| s.id).collect();
    assert_eq!(ids, ["ws_old_running", "ws_recent_idle", "ws_old_pinned", "ws_recent_intr"]);

    // A tiny page hits the fast path (bucket 0 + recent bucket 1) and returns the exact top 2.
    let top2: Vec<String> = mgr.list_sessions(2).unwrap().into_iter().map(|s| s.id).collect();
    assert_eq!(top2, ["ws_old_running", "ws_recent_idle"]);

    // Paged archive returns newest put-away rows in descending updated_at order and excludes active/pinned rows.
    let arch5: Vec<String> = mgr.list_archived(5).unwrap().into_iter().map(|s| s.id).collect();
    assert_eq!(arch5, ["ws_stale_000", "ws_stale_001", "ws_stale_002", "ws_stale_003", "ws_stale_004"]);
}

mod chatgpt_double {
    use std::collections::BTreeMap;
    use std::io;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use eva_turns::plan::sign_in::{Accounts, Clock, Files, Held, Place, Said, Trouble, Wire};
    use serde_json::json;

    struct StubWire;
    impl Wire for StubWire {
        fn post(&self, _: &str, _: &[(&str, &str)]) -> Result<Said, Trouble> {
            Err(Trouble::Away)
        }
        fn get(&self, _: &str, _: Option<&str>) -> Result<Said, Trouble> {
            Err(Trouble::Away)
        }
    }

    struct StubClock;
    impl Clock for StubClock {
        fn now(&self) -> u64 {
            1_800_000_000
        }
        fn sleep(&self, _: Duration) {}
    }

    struct StubHeld;
    impl Held for StubHeld {}

    struct MemoryFiles(Mutex<BTreeMap<String, String>>);
    impl Files for MemoryFiles {
        fn names(&self) -> io::Result<Vec<String>> {
            Ok(self.0.lock().unwrap().keys().cloned().collect())
        }
        fn read(&self, name: &str) -> io::Result<Option<String>> {
            Ok(self.0.lock().unwrap().get(name).cloned())
        }
        fn write(&self, name: &str, text: &str) -> io::Result<()> {
            self.0.lock().unwrap().insert(name.to_owned(), text.to_owned());
            Ok(())
        }
        fn remove(&self, name: &str) -> io::Result<()> {
            self.0.lock().unwrap().remove(name);
            Ok(())
        }
        fn hold(&self, _: &str) -> io::Result<Box<dyn Held>> {
            Ok(Box::new(StubHeld))
        }
    }

    pub(super) struct Seed<'a> {
        pub(super) id: &'a str,
        pub(super) email: &'a str,
        pub(super) signed_in: bool,
        pub(super) uses_plan: bool,
    }

    /// Install an in-memory ChatGPT account double for `data_dir` without touching the network or disk.
    pub(super) fn install(data_dir: &std::path::Path, seeds: &[Seed<'_>]) {
        let issuer = "http://127.0.0.1:1";
        let mut files = BTreeMap::new();
        for (i, seed) in seeds.iter().enumerate() {
            let scopes = if seed.uses_plan {
                vec!["openid", "chatgpt.tokens.use.direct"]
            } else {
                vec!["openid"]
            };
            let tokens = seed.signed_in.then(|| {
                json!({
                    "access": format!("fake-access-{}", seed.id),
                    "renewal": format!("fake-renewal-{}", seed.id),
                    "ends": 2_000_000_000u64,
                    "not_before": 0u64,
                })
            });
            let record = json!({
                "issuer": issuer,
                "client_id": format!("fake-client-{}", seed.id),
                "subject": format!("fake-sub-{}", seed.id),
                "email": seed.email,
                "added": (i as u64) + 1,
                "scopes": scopes,
                "plan_used": seed.uses_plan,
                "tokens": tokens,
            });
            files.insert(format!("{}.json", seed.id), record.to_string());
        }
        let place = Place::made_up(issuer).expect("loopback test issuer");
        let accounts: Arc<Accounts> = Accounts::with(
            place,
            Box::new(StubWire),
            Box::new(StubClock),
            Box::new(MemoryFiles(Mutex::new(files))),
        );
        eva_turns::plan::use_accounts(data_dir, accounts);
    }
}

fn insert_shared_provider(db: &EvaDb, id: &str, model: &str) {
    let rec = crate::local::SharedProviderRecord {
        account_id: None,
        id: id.into(),
        label: format!("Metered {id}"),
        provider: "openai_compat".into(),
        base_url: "https://api.example.com/v1".into(),
        model: model.into(),
        reasoning_effort: String::new(),
        vault_slot: String::new(),
        keyless: true,
        enabled: true,
        created_at: now_iso(),
    };
    let conn = db.open_conn().unwrap();
    let existing: Option<String> = conn
        .query_row("SELECT value FROM settings WHERE key = 'model_router.providers'", [], |r| r.get(0))
        .optional()
        .unwrap();
    let mut all: Vec<crate::local::SharedProviderRecord> = existing
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    all.push(rec);
    conn.execute(
        "INSERT OR REPLACE INTO settings(key, value, updated_at, updated_by) VALUES ('model_router.providers', ?1, ?2, 'test')",
        params![serde_json::to_string(&all).unwrap(), now_iso()],
    )
    .unwrap();
}

#[test]
fn handoff_chatgpt_account_preserves_default_model_and_model_override_without_switching() {
    let home = TestHome::new("terminal-handoff-chatgpt-ok");
    let (_, db, project) = test_manager(&home);
    let folder = projects::get_project(&db, &project).unwrap().unwrap().folder;
    let acct_raw = "0123456789ab";
    let acct = format!("cg_{acct_raw}");
    chatgpt_double::install(
        &db.data_dir(),
        &[
            chatgpt_double::Seed { id: acct_raw, email: "demo@example.com", signed_in: true, uses_plan: true },
            chatgpt_double::Seed { id: "fedcba987654", email: "other@example.com", signed_in: true, uses_plan: true },
        ],
    );
    // Deliberately include a default metered lane and colliding lanes/providers with the account ID.
    insert_shared_provider(&db, &acct, "metered-model");
    let cfg: EvaConfig = toml::from_str(&format!(
        "[[lanes]]\nid = \"paid\"\nkind = \"openai\"\nbase_url = \"https://api.example.com/v1\"\nmodel = \"metered-default\"\n\
         [[lanes]]\nid = \"{acct}\"\nkind = \"openai\"\nbase_url = \"https://api.example.com/v1\"\nmodel = \"metered-shadow\"\n\
         [[lanes]]\nid = \"{acct}/gpt-demo\"\nkind = \"codex\"\nbin = \"/nonexistent/codex\"\nmodel = \"codex-shadow\"\n"
    ))
    .unwrap();
    let mgr = WorkSessionManager::new(Arc::new(cfg), db.clone());
    let settings = std::collections::BTreeMap::from([("account".into(), acct.clone())]);

    let chat = crate::local::named_native_lane(&mgr.cfg, &db, &format!("lane:{acct}/gpt-demo:high")).unwrap();
    assert!(matches!(chat.kind, LaneKind::ChatGpt { account, model, .. } if account == acct_raw && model == "gpt-demo"));
    assert_eq!(chat.limits.thinking_level, "high");

    // 1. Default model cases ("chatgpt:", "", NO_MODEL) resolve to LaneKind::ChatGpt with empty model.
    for raw_model in ["chatgpt:", "", chats::NO_MODEL] {
        let (preset, lanes) = mgr.resolve_handoff_preset(None, Some((raw_model, &settings)), None).unwrap();
        assert_eq!(preset, format!("lane:{acct}"), "raw_model={raw_model}");
        assert_eq!(lanes.len(), 1);
        match &lanes[0].kind {
            LaneKind::ChatGpt { account, model, .. } => {
                assert_eq!(account, acct_raw);
                assert_eq!(model, "");
            }
            other => panic!("expected LaneKind::ChatGpt, got {other:?}"),
        }
    }

    // 2. Deliberate --model override in session header stays on the same ChatGPT account and model.
    let (preset, lanes) = mgr
        .resolve_handoff_preset(None, Some(("chatgpt:gpt-demo", &settings)), None)
        .unwrap();
    assert_eq!(preset, format!("lane:{acct}/gpt-demo"));
    assert_eq!(lanes.len(), 1);
    match &lanes[0].kind {
        LaneKind::ChatGpt { account, model, .. } => {
            assert_eq!(account, acct_raw);
            assert_eq!(model, "gpt-demo");
        }
        other => panic!("expected LaneKind::ChatGpt, got {other:?}"),
    }

    // 3. Deliberate --model override via explicit req.preset (e.g. `eva run --background --account ... --model ...`).
    let req_preset = format!("lane:{acct}/gpt-override");
    let (preset, lanes) = mgr
        .resolve_handoff_preset(Some(&req_preset), Some(("chatgpt:gpt-demo", &settings)), None)
        .unwrap();
    assert_eq!(preset, req_preset);
    match &lanes[0].kind {
        LaneKind::ChatGpt { account, model, .. } => {
            assert_eq!(account, acct_raw);
            assert_eq!(model, "gpt-override");
        }
        other => panic!("expected LaneKind::ChatGpt, got {other:?}"),
    }

    // 4. adopt_for_handoff persists the ChatGPT account preset for both default model and override.
    let (mut s_default, h_default) = chats::create(&db.data_dir(), &folder, "terminal").unwrap();
    s_default.use_model("chatgpt:", settings.clone()).unwrap();
    s_default.append_message(Message::user("Continue on default model.")).unwrap();
    let default_id = s_default.id().to_string();
    drop((s_default, h_default));
    // Passive adoption must also keep the ChatGPT account rather than NATIVE_CHAT_DEFAULT (metered).
    let passively_adopted = mgr.get_session(&default_id).unwrap();
    assert_eq!(passively_adopted.preset, format!("lane:{acct}"));
    mgr.adopt_for_handoff(&default_id, &HandoffRequest::default()).unwrap();
    assert_eq!(db_get_session(&db, &default_id).unwrap().unwrap().preset, format!("lane:{acct}"));

    let (mut s_model, h_model) = chats::create(&db.data_dir(), &folder, "terminal").unwrap();
    s_model.use_model("chatgpt:gpt-demo", settings).unwrap();
    s_model.append_message(Message::user("Continue on explicit model.")).unwrap();
    let model_id = s_model.id().to_string();
    drop((s_model, h_model));
    mgr.adopt_for_handoff(&model_id, &HandoffRequest::default()).unwrap();
    assert_eq!(db_get_session(&db, &model_id).unwrap().unwrap().preset, format!("lane:{acct}/gpt-demo"));
}

#[test]
fn handoff_missing_signed_out_or_plan_off_chatgpt_account_refuses_without_fallback() {
    let home = TestHome::new("terminal-handoff-chatgpt-refuse");
    let (_, db, project) = test_manager(&home);
    let folder = projects::get_project(&db, &project).unwrap().unwrap().folder;
    chatgpt_double::install(
        &db.data_dir(),
        &[
            chatgpt_double::Seed { id: "111111111111", email: "out@example.com", signed_in: false, uses_plan: true },
            chatgpt_double::Seed { id: "222222222222", email: "noplan@example.com", signed_in: true, uses_plan: false },
            chatgpt_double::Seed { id: "333333333333", email: "ready@example.com", signed_in: true, uses_plan: true },
        ],
    );
    // Colliding metered providers/lanes and a Codex lane must never be used as fallbacks.
    insert_shared_provider(&db, "cg_444444444444", "metered-shadow");
    let cfg: EvaConfig = toml::from_str(
        "[[lanes]]\nid = \"paid\"\nkind = \"openai\"\nbase_url = \"https://api.example.com/v1\"\nmodel = \"metered-default\"\n\
         [[lanes]]\nid = \"cg_111111111111\"\nkind = \"openai\"\nbase_url = \"https://api.example.com/v1\"\nmodel = \"metered-shadow\"\n\
         [[lanes]]\nid = \"cg_222222222222\"\nkind = \"openai\"\nbase_url = \"https://api.example.com/v1\"\nmodel = \"metered-shadow\"\n\
         [[lanes]]\nid = \"cg_444444444444\"\nkind = \"openai\"\nbase_url = \"https://api.example.com/v1\"\nmodel = \"metered-shadow\"\n\
         [[lanes]]\nid = \"cg_444444444444/gpt-demo\"\nkind = \"codex\"\nbin = \"/nonexistent/codex\"\nmodel = \"codex-shadow\"\n",
    )
    .unwrap();
    let mgr = WorkSessionManager::new(Arc::new(cfg), db.clone());

    for account in ["cg_111111111111", "cg_222222222222", "cg_444444444444"] {
        assert!(crate::local::named_native_lane(&mgr.cfg, &db, &format!("lane:{account}")).is_err());
        let settings = std::collections::BTreeMap::from([("account".into(), account.to_string())]);
        for raw_model in ["chatgpt:", "chatgpt:gpt-demo"] {
            let err = mgr.resolve_handoff_preset(None, Some((raw_model, &settings)), None).unwrap_err();
            assert_eq!(code(err), "model_unavailable", "account={account} raw_model={raw_model}");
        }
        let req_preset = format!("lane:{account}");
        let err = mgr.resolve_handoff_preset(Some(&req_preset), None, None).unwrap_err();
        assert_eq!(code(err), "model_unavailable", "explicit preset account={account}");

        let (mut session, held) = chats::create(&db.data_dir(), &folder, "terminal").unwrap();
        session.use_model("chatgpt:", settings).unwrap();
        let id = session.id().to_string();
        drop((session, held));
        let err = mgr.adopt_for_handoff(&id, &HandoffRequest::default()).unwrap_err();
        assert_eq!(code(err), "model_unavailable", "adopt account={account}");
        assert!(db_get_session(&db, &id).unwrap().is_none(), "refusal must not persist row");
    }

    // A non-ChatGPT account ID matching a metered lane must also be refused.
    let paid_settings = std::collections::BTreeMap::from([("account".into(), "paid".into())]);
    let err = mgr.resolve_handoff_preset(None, Some(("chatgpt:", &paid_settings)), None).unwrap_err();
    assert_eq!(code(err), "model_unavailable");
}

#[cfg(unix)]
#[test]
fn handoff_saved_codex_and_usual_codex_refuse_shadowing_missing_and_changed_accounts() {
    let home = TestHome::new("terminal-handoff-codex-accounts");
    let (_, db, project) = test_manager(&home);
    let folder = projects::get_project(&db, &project).unwrap().unwrap().folder;
    let ready_vp = "vp_11111111111111111111111111111111";
    let missing_vp = "vp_22222222222222222222222222222222";
    let changed_vp = "vp_33333333333333333333333333333333";

    // Ready ChatGPT own sign-in + fake Codex binary + saved Codex accounts.
    chatgpt_double::install(
        &db.data_dir(),
        &[chatgpt_double::Seed { id: "abcdef012345", email: "own@example.com", signed_in: true, uses_plan: true }],
    );
    crate::agent_profiles::lent::made_up::install(&db, "subject-a");
    crate::agent_profiles::seed_test(&db, ready_vp, "codex", "chatgpt", "subject-a");
    crate::agent_profiles::seed_test(&db, changed_vp, "codex", "chatgpt", "subject-a");
    db.open_conn()
        .unwrap()
        .execute("UPDATE agent_profiles SET state = 'changed' WHERE id = ?1", params![changed_vp])
        .unwrap();

    // Colliding metered providers/lanes and a Codex lane trying to shadow `codex` and `vp_*`.
    insert_shared_provider(&db, ready_vp, "metered-shadow");
    let shadowed_cfg: EvaConfig = toml::from_str(&format!(
        "[[lanes]]\nid = \"paid\"\nkind = \"openai\"\nbase_url = \"https://api.example.com/v1\"\nmodel = \"metered-default\"\n\
         [[lanes]]\nid = \"codex\"\nkind = \"openai\"\nbase_url = \"https://api.example.com/v1\"\nmodel = \"metered-codex\"\n\
         [[lanes]]\nid = \"plan-turned-paid\"\nkind = \"openai\"\nbase_url = \"https://api.example.com/v1\"\nmodel = \"demo-small\"\n\
         [[lanes]]\nid = \"{missing_vp}\"\nkind = \"codex\"\nbin = \"/nonexistent/codex\"\nmodel = \"codex-shadow\"\n"
    ))
    .unwrap();
    let mgr = WorkSessionManager::new(Arc::new(shadowed_cfg), db.clone());

    // 1. Ready saved Codex profile keeps its isolated home for both default model and --model override.
    let ready_settings = std::collections::BTreeMap::from([("account".into(), ready_vp.into())]);
    let (preset, lanes) = mgr.resolve_handoff_preset(None, Some(("chatgpt:", &ready_settings)), None).unwrap();
    assert_eq!(preset, format!("lane:{ready_vp}"));
    match &lanes[0].kind {
        LaneKind::Codex { home, model, .. } => {
            assert!(home.ends_with(ready_vp), "expected isolated profile home, got {home}");
            assert_eq!(model, "");
        }
        other => panic!("expected LaneKind::Codex, got {other:?}"),
    }
    let (preset, lanes) = mgr
        .resolve_handoff_preset(None, Some(("chatgpt:demo-small", &ready_settings)), None)
        .unwrap();
    assert_eq!(preset, format!("lane:{ready_vp}/demo-small"));
    match &lanes[0].kind {
        LaneKind::Codex { home, model, .. } => {
            assert!(home.ends_with(ready_vp), "expected isolated profile home, got {home}");
            assert_eq!(model, "demo-small");
        }
        other => panic!("expected LaneKind::Codex, got {other:?}"),
    }

    // 2. Missing and already-changed saved Codex accounts refuse instead of using shadowed Codex,
    // metered OpenAI, or LaneKind::ChatGpt.
    for account in [missing_vp, changed_vp] {
        let settings = std::collections::BTreeMap::from([("account".into(), account.into())]);
        for raw_model in ["chatgpt:", "chatgpt:demo-small"] {
            let err = mgr.resolve_handoff_preset(None, Some((raw_model, &settings)), None).unwrap_err();
            assert_eq!(code(err), "model_unavailable", "account={account} raw_model={raw_model}");
        }
    }

    // 3. Live account change detected during adopt_for_handoff refuses without persisting a row.
    crate::agent_profiles::lent::made_up::install(&db, "subject-other");
    let (mut live_changed, held) = chats::create(&db.data_dir(), &folder, "terminal").unwrap();
    live_changed.use_model("chatgpt:", ready_settings.clone()).unwrap();
    let live_changed_id = live_changed.id().to_string();
    drop((live_changed, held));
    let err = mgr.adopt_for_handoff(&live_changed_id, &HandoffRequest::default()).unwrap_err();
    assert_eq!(code(err), "model_unavailable");
    assert!(db_get_session(&db, &live_changed_id).unwrap().is_none());

    // 4. Usual Codex account ("codex") refuses when a metered lane shadows id="codex".
    let usual_settings = std::collections::BTreeMap::from([("account".into(), "codex".into())]);
    let err = mgr.resolve_handoff_preset(None, Some(("chatgpt:", &usual_settings)), None).unwrap_err();
    assert_eq!(code(err), "model_unavailable");

    // Without the shadowing lane, usual Codex resolves to LaneKind::Codex with empty home.
    let clean_mgr = WorkSessionManager::new(Arc::new(EvaConfig::default()), db.clone());
    let (preset, lanes) = clean_mgr.resolve_handoff_preset(None, Some(("chatgpt:", &usual_settings)), None).unwrap();
    assert_eq!(preset, "lane:codex");
    match &lanes[0].kind {
        LaneKind::Codex { home, model, .. } => assert_eq!((home.as_str(), model.as_str()), ("", "")),
        other => panic!("expected LaneKind::Codex, got {other:?}"),
    }
    let (preset, lanes) = clean_mgr
        .resolve_handoff_preset(None, Some(("chatgpt:demo-small", &usual_settings)), None)
        .unwrap();
    assert_eq!(preset, "lane:codex/demo-small");
    match &lanes[0].kind {
        LaneKind::Codex { home, model, .. } => assert_eq!((home.as_str(), model.as_str()), ("", "demo-small")),
        other => panic!("expected LaneKind::Codex, got {other:?}"),
    }

    // 5. Configured ChatGPT lane whose kind changed to metered OpenAI must refuse.
    let lane_settings = std::collections::BTreeMap::from([("lane".into(), "plan-turned-paid".into())]);
    let err = mgr.resolve_handoff_preset(None, Some(("chatgpt:demo-small", &lane_settings)), None).unwrap_err();
    assert_eq!(code(err), "model_unavailable");
}

#[test]
fn a_stopped_mark_in_the_session_file_is_not_shown_on_the_page_or_in_the_transcript() {
    let home = TestHome::new("terminal-stopped-hidden");
    let (mgr, db, project) = test_manager(&home);
    let folder = projects::get_project(&db, &project).unwrap().unwrap().folder;
    let mut terminal = Terminal::open(&db, Path::new(&folder));
    let id = terminal.id();

    terminal.chat.append_message(Message::user("Write 1,500 words about pears")).unwrap();
    terminal.chat.append_message(Message::assistant("Pears are a fruit.", None, vec![])).unwrap();
    terminal.chat.append_message(Message::user(eva_harness::TURN_STOPPED_BY_PERSON)).unwrap();
    terminal.chat.append_event(HarnessEvent::TurnFinished { reason: StopReason::Cancelled, steps: 1 }).unwrap();
    terminal.says("Make a small file", "Created small.txt.");

    let shown = said(&mgr, &id);
    assert_eq!(
        shown,
        [
            "Why is the total wrong?",
            "It leaves out the count.",
            "Write 1,500 words about pears",
            "Pears are a fruit.",
            "Make a small file",
            "Created small.txt.",
        ]
    );
    assert!(shown.iter().all(|line| !line.contains(eva_harness::FROM_EVA)));
    assert_eq!(
        db.said_in_work(&id),
        ["Why is the total wrong?", "Write 1,500 words about pears", "Make a small file"]
    );
}

#[test]
fn a_finished_terminal_run_is_done_and_a_cut_off_one_stays_interrupted() {
    let home = TestHome::new("terminal-done");
    let (mgr, db, project) = test_manager(&home);
    let folder = projects::get_project(&db, &project).unwrap().unwrap().folder;

    // A finished `eva run`: has TurnFinished(Completed) and no newer user message.
    let mut finished = Terminal::open(&db, Path::new(&folder));
    let done_id = finished.id();
    finished.held = None;

    let row = mgr.get_session(&done_id).unwrap();
    assert_eq!(row.status, "done", "a finished terminal run must not show as interrupted");
    assert!(!row.live, "a finished terminal run is not live");
    assert!(row.resumable, "a finished terminal run in a project can still go on");
    let listed = mgr.list_sessions(10).unwrap();
    let in_list = listed.iter().find(|s| s.id == done_id).unwrap();
    assert_eq!(in_list.status, "done", "list_sessions must also report done");

    // When the file grows with a new user message (no TurnFinished yet), it is no longer done.
    finished.chat.append_message(Message::user("Another question.")).unwrap();
    assert_eq!(mgr.get_session(&done_id).unwrap().status, "interrupted");

    // When that turn finishes with Completed, it becomes done again.
    finished.chat.append_message(Message::assistant("Fixed.", None, vec![])).unwrap();
    finished.chat.append_event(HarnessEvent::TurnFinished { reason: StopReason::Completed, steps: 1 }).unwrap();
    assert_eq!(mgr.get_session(&done_id).unwrap().status, "done");

    // A cancelled turn stays interrupted.
    finished.chat.append_message(Message::user("Cancel me.")).unwrap();
    finished.chat.append_event(HarnessEvent::TurnFinished { reason: StopReason::Cancelled, steps: 1 }).unwrap();
    assert_eq!(mgr.get_session(&done_id).unwrap().status, "interrupted");

    // A cut-off run with no TurnFinished at all stays interrupted.
    let (mut cut, cut_held) = chats::create(&db.data_dir(), &folder, "terminal").unwrap();
    let cut_id = cut.id().to_string();
    cut.use_model("local/demo-32b", [("lane".into(), "desk".into())].into()).unwrap();
    cut.append_message(Message::user("Cut off mid-run.")).unwrap();
    drop(cut_held);
    let cut_row = mgr.get_session(&cut_id).unwrap();
    assert_eq!(cut_row.status, "interrupted");

    // Other-computer wire state uses existing 0.27.0 values: idle for done, ended for interrupted.
    assert_eq!(
        crate::other_evas::answer::work::news::state("done"),
        eva_machines::other_eva::work::State::Idle
    );
    assert_eq!(
        crate::other_evas::answer::work::news::state("interrupted"),
        eva_machines::other_eva::work::State::Ended
    );
}

/// A page that shows the state of a project starts nothing that the project brought.
#[cfg(unix)]
#[test]
fn looking_at_a_project_starts_no_hook_of_it() {
    use std::os::unix::fs::PermissionsExt;
    let home = TestHome::new("look-no-hook");
    let project = home.0.join("example-project");
    let git = |args: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&project).args(args).status().unwrap().success());
    std::fs::create_dir_all(&project).unwrap();
    git(&["init", "-q"]);
    std::fs::write(project.join("a.txt"), "one\n").unwrap();
    git(&["add", "a.txt"]);
    git(&["config", "core.hooksPath", ".hooks"]);
    std::fs::create_dir(project.join(".hooks")).unwrap();
    let hook = project.join(".hooks/post-index-change");
    std::fs::write(&hook, "#!/bin/sh\necho ran > hook-ran.txt\n").unwrap();
    std::fs::set_permissions(hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Git would write down that it read this one again.
    std::fs::File::options().write(true).open(project.join("a.txt")).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
    assert_eq!(inspect_git_status(&project).1, Some(true));
    assert!(!project.join("hook-ran.txt").exists());
}
