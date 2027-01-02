use super::*;

struct Home {
    root: tempfile::TempDir,
    cfg: EvaConfig,
    db: EvaDb,
    chat: Chat,
}

impl Home {
    fn new(mode: dream::Mode) -> Self {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        std::fs::create_dir(&data).unwrap();
        let mut db = EvaDb::open(data.join("eva.db")).unwrap();
        let cfg: EvaConfig = toml::from_str(r#"
            [[lanes]]
            id="cloud"
            kind="vertex"
            project_id="demo"
            location="global"
            model="gemini-4-neon"
            thinking_level="low"
            [[lanes]]
            id="local"
            kind="openai"
            base_url="http://127.0.0.1:9/v1"
            model="muse-glimmer"
        "#).unwrap();
        let change = serde_json::from_value(json!({"revision":0,"dream":true,"set_dream":mode})).unwrap();
        dream::configure(&cfg, &db, "eva", change).unwrap();
        db.direct_chat = true;
        db.mentions = true;
        db.reviewed_agent_revision = Some(1);
        let chat = ("eva".into(), db.create_thread("eva", "Examples").unwrap().id);
        Self { root, cfg, db, chat }
    }

    fn turn(&self, id: &str, question: &str) -> EvaDb {
        let (dot, thread) = &self.chat;
        let turn = self.db.claim_turn(dot, thread, id, question, None, ChatEngine::Harness, None).unwrap();
        turn.append_message_in_thread(dot, thread, "assistant", "demo", "Do not repeat this reply").unwrap();
        turn.finish_question("done").unwrap();
        turn
    }

    fn pending(&self) -> Pending {
        let turn = self.turn("first", "I prefer short answers.");
        remember(&turn, &self.chat, "", Reason::Wish).unwrap()
    }
}

#[test]
fn automatic_dream_queues_only_finished_signals_without_attachments() {
    let mut home = Home::new(dream::Mode::Muse);
    let queue = Arc::clone(&home.db.learning);
    queue.wait_only(Duration::ZERO);
    let active = queue.chat_started("another", "busy");
    let finish = |turn: EvaDb, text: &str, outcome: &str| {
        turn.trace.dream("");
        after_turn(&EvaConfig::default(), &turn, "eva", &home.chat.1, "local-owner", text, outcome);
    };
    finish(home.turn("ordinary", "Show the list."), "Show the list.", "done");
    let wish = "Always show one example.";
    finish(home.turn("stopped", wish), wish, "stopped");
    let file = home.db.save_chat_file("eva", &home.chat.1, "notes.txt", b"sample").unwrap();
    home.db.files.push(file.id);
    finish(home.turn("with-file", wish), wish, "done");
    home.db.files.clear();
    assert!(recovered(&home.db).unwrap().is_empty());
    finish(home.turn("eligible", wish), wish, "done");
    assert_eq!(recovered(&home.db).unwrap().len(), 1);
    // Revoke while another chat is active. No provider is configured for this worker.
    own_skills::api::choose(&home.db, Learning::Off);
    drop(active);
    let (state, _) = queue.changed.wait_timeout_while(queue.state(), Duration::from_secs(3), |s| !s.dreams.is_empty()).unwrap();
    assert!(state.dreams.is_empty() && state.running.is_none());
    drop(state);
    assert!(recovered(&home.db).unwrap().is_empty());
}

#[test]
fn automatic_dream_waits_for_all_chats_and_work_then_resumes_once_after_restart() {
    let home = Home::new(dream::Mode::Neon);
    let chat = &home.chat;
    home.pending();
    let correction = home.turn("second", "No, give details instead.");
    remember(&correction, chat, "", Reason::Corrected).unwrap();
    // An ordinary or ineligible follow-up neither displaces the evidence nor becomes part of it.
    home.turn("third", "Unrelated question.");
    let db = EvaDb::open(home.root.path().join("data").join("eva.db")).unwrap();
    db.learning.state().dreams.extend(recovered(&db).unwrap());
    let other = db.learning.chat_started("scout", "different");
    let work = db.learning.work_started("eva", "editor");
    let blocked = || !db.learning.state().next_dream(Instant::now() + IDLE).unwrap().1.is_zero();
    assert!(blocked());
    drop(other);
    assert!(blocked());
    drop(work);
    {
        let state = db.learning.state();
        let due = state.quiet_since + IDLE;
        assert_eq!(state.next_dream(due - Duration::from_secs(1)).unwrap().1, Duration::from_secs(1));
        assert_eq!(state.next_dream(due).unwrap(), (chat, Duration::ZERO));
    }
    db.learning.wait_only(Duration::ZERO);
    let mut calls = 0;
    run(&db, |job, target, stop| {
        assert_eq!(target, chat);
        assert!(dream::current(&db, "eva", "").unwrap().is_empty());
        job.review(&home.cfg, &db, target, stop, |lane, purpose, request| {
            calls += 1;
            assert_eq!(lane.effort(), "high");
            assert!(matches!(purpose, ModelPurpose::Reasoning));
            let data: serde_json::Value = serde_json::from_str(request).unwrap();
            assert_eq!(data, json!({"signal":Reason::Corrected.text(),"current":[],"requests":["I prefer short answers.","No, give details instead."]}));
            if calls == 1 {
                let _turn = db.learning.chat_started("other", "another");
                assert!(stop.load(Ordering::Relaxed));
                return Some((r#"{"choices":["brief"]}"#.into(), lane.id.clone()));
            }
            Some((r#"{"choices":["detail"]}"#.into(), lane.id.clone()))
        })
    });
    assert_eq!(calls, 2);
    assert_eq!(dream::current(&db, "eva", "").unwrap(), ["detail"]);
    assert!(dream::current(&db, "scout", "").unwrap().is_empty());
    assert!(dream::current(&db, "eva", "another").unwrap().is_empty());
    assert!(remember(&correction, chat, "", Reason::Corrected).is_none());
    let reopened = EvaDb::open(home.root.path().join("data").join("eva.db")).unwrap();
    assert!(recovered(&reopened).unwrap().is_empty());
    let completed: usize = reopened.open_conn().unwrap().query_row(
        "SELECT COUNT(*) FROM learning_runs WHERE through_message>0", [], |r| r.get(0)).unwrap();
    assert_eq!(completed, 1);
}

#[test]
fn automatic_dream_preserves_spacing_expiry_and_daily_limits_on_restart() {
    let home = Home::new(dream::Mode::Neon);
    let chat = &home.chat;
    let pending = home.pending();
    let stop = AtomicBool::new(false);
    pending.review(&home.cfg, &home.db, chat, &stop, |lane, _, _| {
        Some((r#"{"choices":[]}"#.into(), lane.id.clone()))
    }).unwrap();
    let turn = home.turn("steps", "Check the results.");
    remember(&turn, chat, "", Reason::ManySteps).unwrap();
    let db = EvaDb::open(home.root.path().join("data").join("eva.db")).unwrap();
    let (_, job) = recovered(&db).unwrap().pop().unwrap();
    assert!(job.ready > Instant::now() + IDLE);
    let turn = home.turn("wish", "I prefer short examples.");
    let urgent = remember(&turn, chat, "", Reason::Wish).unwrap();
    assert!(urgent.ready <= Instant::now());
    let mut c = db.open_conn().unwrap();
    let tx = c.transaction().unwrap();
    for _ in 0..DAILY_LIMIT {
        tx.execute("INSERT INTO learning_runs(dot_id,thread_id,through_message,model,drafts,created)
                    VALUES('eva','other',0,'demo',0,unixepoch())", []).unwrap();
    }
    tx.commit().unwrap();
    assert!(urgent.review(&home.cfg, &db, chat, &stop, |_,_,_| panic!("over budget")).is_none());
    c.execute("UPDATE dream_pending SET created=unixepoch()-?1", [GIVE_UP.as_secs()]).unwrap();
    assert!(recovered(&db).unwrap().is_empty());
}

#[test]
fn automatic_dream_rechecks_consent_scope_and_past_phone_links_before_sending() {
    let home = Home::new(dream::Mode::Neon);
    let (db, chat) = (&home.db, &home.chat);
    let never_send = |job: Pending| {
        assert!(job.review(&home.cfg, db, chat, &AtomicBool::new(false), |_,_,_| panic!("ineligible review")).is_none());
    };
    let job = home.pending();
    own_skills::api::choose(db, Learning::Ask);
    own_skills::api::choose(db, Learning::On);
    never_send(job);

    let folder = home.root.path().join("project");
    std::fs::create_dir(&folder).unwrap();
    let folder = crate::projects::canonicalize_clean(&folder).unwrap();
    let crate::projects::AddOutcome::Added(project) = crate::projects::add_project(db, &folder, None).unwrap() else { panic!() };
    let turn = home.turn("move", "Always show examples.");
    let job = remember(&turn, chat, "", Reason::Wish).unwrap();
    crate::projects::set_thread_project(db, &chat.1, Some(&project.id)).unwrap();
    assert!(remember(&turn, chat, "", Reason::Wish).is_none());
    crate::projects::set_thread_project(db, &chat.1, None).unwrap();
    never_send(job);

    let turn = home.turn("phone", "I prefer a numbered list.");
    let job = remember(&turn, chat, "", Reason::Wish).unwrap();
    let c = db.open_conn().unwrap();
    c.execute("INSERT INTO messaging_chats(link,number,thread,agent,project,selected) VALUES('paired',1,?1,'eva','',1)", [&chat.1]).unwrap();
    c.execute("DELETE FROM messaging_chats WHERE link='paired'", []).unwrap();
    assert!(!dream::unlinked(db, &chat.1));
    assert!(remember(&turn, chat, "", Reason::Wish).is_none());
    never_send(job);
}

#[test]
fn automatic_dream_honors_revocation_during_local_review_and_limits_interruptions() {
    let home = Home::new(dream::Mode::Muse);
    let (db, chat) = (&home.db, &home.chat);
    let job = home.pending();
    let mut asked = false;
    let result = job.review(&home.cfg, db, chat, &AtomicBool::new(false), |lane, _, _| {
        asked = true;
        assert_eq!(lane.id, "local");
        own_skills::api::choose(db, Learning::Off);
        own_skills::api::choose(db, Learning::On);
        Some((r#"{"choices":["brief"]}"#.into(), lane.id.clone()))
    });
    assert!(asked && result.is_none());
    assert!(dream::current(db, "eva", "").unwrap().is_empty());
    assert!(recovered(db).unwrap().is_empty());

    let turn = home.turn("again", "Always lead with the decision.");
    remember(&turn, chat, "", Reason::Wish).unwrap();
    db.learning.state().dreams.extend(recovered(db).unwrap());
    db.learning.wait_only(Duration::ZERO);
    let mut calls = 0;
    run(db, |job, target, stop| {
        job.review(&home.cfg, db, target, stop, |_,_,_| {
            calls += 1;
            let _foreground = db.learning.work_started("other", "task");
            None
        })
    });
    assert_eq!(calls, ATTEMPTS);
    assert!(db.learning.settled());
    assert!(recovered(db).unwrap().is_empty());
}
