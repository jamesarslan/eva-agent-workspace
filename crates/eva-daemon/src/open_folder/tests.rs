use super::session::{self, Press};
use super::*;
use crate::harness_chat::tests::{spawn_scripted_openai, sse_text};
use crate::projects::{self, AddOutcome};
use crate::work_sessions::WorkSessionManager;
use crate::AppState;
use eva_harness::Workspace;
use std::fs;
use std::time::Duration;

struct Desk {
    _dir: tempfile::TempDir,
    home: Home,
    root: PathBuf,
    st: AppState,
    thread: String,
    asked: Arc<Mutex<Vec<Value>>>,
}

/// An Eva at the Balanced level with a home folder of its own and a model that says `answers`.
fn desk(answers: &[&str]) -> Desk {
    let dir = tempfile::tempdir().unwrap();
    let root = projects::canonicalize_clean(dir.path()).unwrap().join("home");
    fs::create_dir_all(&root).unwrap();
    let (url, asked) = spawn_scripted_openai(answers.iter().map(|text| sse_text(text)).collect());
    let cfg: EvaConfig = toml::from_str(&format!(
        "[[lanes]]\nid=\"router\"\nlabel=\"Demo Large\"\nkind=\"openai\"\nbase_url=\"https://openrouter.ai/api/v1\"\nmodel=\"demo/large\"\napi_key=\"demo\"\n\
         [[lanes]]\nid=\"desk\"\nlabel=\"Desk Model\"\nkind=\"openai\"\nbase_url=\"{url}\"\nmodel=\"demo-model\"\n"
    ))
    .unwrap();
    let db = EvaDb::open(root.join(".eva-runtime/eva.db")).unwrap();
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let thread = db.create_thread_in_project("eva", "Film plans", None).unwrap().id;
    let cfg = Arc::new(cfg);
    let st = AppState {
        cfg: Arc::clone(&cfg),
        db: db.clone(),
        health_cache: Default::default(),
        api_bearer: None,
        local_socket: false,
        auth_limiter: Default::default(),
        phone: Default::default(),
        questions: Arc::new(crate::questions_api::QuestionBroker::new()),
        terminal: Arc::new(eva_terminal::TerminalManager::new(eva_terminal::TerminalConfig::default())),
        work_sessions: Some(Arc::new(WorkSessionManager::new(cfg, db))),
    };
    Desk { _dir: dir, home: Home::new(root.clone()), root, st, thread, asked }
}

impl Desk {
    fn tool(&self) -> OpenFolder {
        let lanes = self.st.cfg.effective_lanes();
        OpenFolder {
            db: self.st.db.clone(),
            cfg: (*self.st.cfg).clone(),
            dot: "eva".into(),
            thread: self.thread.clone(),
            actor: "local-owner".into(),
            home: self.home.clone(),
            lane: Arc::new(Mutex::new(lanes.iter().find(|lane| lane.id == "desk").cloned())),
            notices: Default::default(),
            outside: Default::default(),
            chat_mode: None,
            work_sessions: None,
            runtime: None,
        }
    }
    fn cards(&self) -> Vec<Row> {
        let conn = self.st.db.open_conn().unwrap();
        let mut found = conn.prepare(&format!("{COLUMNS} ORDER BY created_at")).unwrap();
        let rows = found.query_map([], row).unwrap();
        rows.map(Result::unwrap).collect()
    }
    fn card(&self) -> Row {
        self.cards().pop().unwrap()
    }
    async fn press(&self, task: &str, everything: bool) -> Result<(), String> {
        let press = Press { task: task.into(), model: None, everything: crate::asking_off::Everything(everything.then(Default::default)) };
        session::start(&self.st, self.home.clone(), "local-owner", self.card(), press).await.map_err(|r| r.why)
    }
    async fn finished(&self, session: &str) {
        for _ in 0..200 {
            if session::view(&self.st.db, session)["state"] == "finished" {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{:?}", session::view(&self.st.db, session));
    }
}

fn run(tool: &OpenFolder, args: Value) -> ToolOutput {
    let folder = tempfile::tempdir().unwrap();
    let (workspace, cancel) = (Workspace::new(folder.path()).unwrap(), AtomicBool::new(false));
    tool.run(args, &ToolContext::new(&workspace, &cancel))
}

#[tokio::test]
async fn the_agent_only_puts_one_card_under_its_reply() {
    let desk = desk(&[]);
    fs::create_dir(desk.root.join("films")).unwrap();
    fs::write(desk.root.join("films/private-name.mp4"), "x").unwrap();
    let tool = desk.tool();
    let first = run(&tool, json!({"folder":"video-lab","task":"Edit the film."}));
    assert!(!first.is_error && first.content.contains("it will be created") && first.content.contains("Demo Model"), "{}", first.content);
    let second = run(&tool, json!({"folder":"~/films","task":"Describe the film.","model":"demo large","level":"extra high","full_access":true}));
    assert!(second.content.contains("1 video, 1 byte") && second.content.contains("Model: Large, Extra high"), "{}", second.content);
    assert!(!second.content.contains("private-name"), "the names of files stay out");
    let cards = desk.cards();
    assert_eq!(cards.len(), 1, "one card for one reply");
    assert_eq!((cards[0].state.as_str(), cards[0].card.create, cards[0].card.full_access), ("open", false, true));
    let notices = tool.notices.lock().unwrap().clone();
    assert_eq!(notices.iter().map(|n| n.kind.clone()).collect::<Vec<_>>(), [format!("{NOTICE}{}", cards[0].id)]);
    assert!(!desk.root.join("video-lab").exists() && projects::list_projects(&desk.st.db).unwrap().is_empty(), "nothing has started");
    assert!(run(&tool, json!({"folder":"films"})).is_error, "a card needs a task");
    // Text from outside, such as a web page, is not what chooses full access.
    tool.outside.store(true, Ordering::Relaxed);
    run(&tool, json!({"folder":"~/films","task":"Describe the film.","full_access":true}));
    assert!(!desk.card().card.full_access);
}

#[tokio::test]
async fn the_model_and_level_follow_the_words_of_the_person() {
    let desk = desk(&[]);
    let lanes = desk.st.cfg.effective_lanes();
    let lane = lanes.iter().find(|lane| lane.id == "desk");
    let pick = |model: &str, level: &str| {
        let (choice, note) = chosen(&desk.st.cfg, &desk.st.db, lane, model, level);
        (choice.name, choice.effort, note)
    };
    let is = |name: &str, effort: &str| (name.to_string(), effort.to_string(), String::new());
    assert_eq!(pick("", ""), is("Demo Model", ""), "the model of the chat, by its name on the Models page");
    assert_eq!(pick("desk model", ""), is("Demo Model", ""), "its name in the settings file finds it too");
    assert_eq!(pick("demo large", "xhigh"), is("Large", "xhigh"));
    assert_eq!(pick("Demo Large max", ""), is("Large", "max"));
    let (name, effort, note) = pick("a model from nowhere", "");
    assert_eq!((name.as_str(), effort.as_str()), ("Demo Model", ""));
    assert!(note.contains("a model from nowhere"), "{note}");
    assert!(pick("demo large", "as clever as you can").2.contains("did not know that level"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn start_makes_the_folder_sends_the_task_and_brings_the_result_back() {
    let desk = desk(&["The cut is ready in `cut.md`.", "Another answer."]);
    let db = &desk.st.db;
    db.append_message_in_thread("eva", &desk.thread, "user", "", "Our mascot is a heron.").unwrap();
    let recall = "INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options) VALUES('eva',1,'eva',0,0,'{\"recall\":true}')";
    db.open_conn().unwrap().execute(recall, []).unwrap();
    run(&desk.tool(), json!({"folder":"video-lab","task":"Cut the film.","full_access":true}));
    let (sent_file, waiting) = (db.save_chat_file("eva", &desk.thread, "scenes.csv", b"scene,seconds\nharbour,12\n").unwrap(),
        db.save_chat_file("eva", &desk.thread, "draft.txt", b"not sent yet").unwrap());
    db.open_conn().unwrap().execute("UPDATE chat_files SET message_id=1 WHERE id=?1", [&sent_file.id]).unwrap();
    assert_eq!(db.files_for_work("eva", &desk.thread), [sent_file.clone()], "{} was not sent", waiting.name);
    desk.press("Cut the film in two.", true).await.unwrap();
    let folder = desk.root.join("video-lab");
    assert!(folder.is_dir());
    let row = desk.card();
    let session = crate::work_sessions::db_get_session(db, &row.session).unwrap().unwrap();
    assert_eq!((session.cwd.as_str(), session.trust_mode.as_str(), session.native_tools), (folder.to_str().unwrap(), "experienced_engineer", true));
    assert!(db.asking_is_off(&crate::asking_off::Scope::Work(row.session.clone())), "chosen on the card");
    desk.finished(&row.session).await;
    // The session read the task with the chat behind it.
    let sent = desk.asked.lock().unwrap()[0]["messages"].to_string();
    assert!(sent.contains("Cut the film in two.") && sent.contains("heron") && sent.contains("Film plans"), "{sent}");
    // A task that says "make the folder" does not lead to a folder of that name inside itself.
    assert!(sent.contains("already made the new folder") && sent.contains("video-lab"), "{sent}");
    // The file of the chat is there as a copy of its own.
    assert!(sent.contains("Attached file attached/scenes.csv") && sent.contains("harbour,12"), "{sent}");
    let copies = db.work_files(&row.session);
    assert!(copies.len() == 1 && copies[0].name == "scenes.csv" && copies[0].id != sent_file.id);
    // It can read on in that chat, and search the chats of its project.
    let tools = desk.asked.lock().unwrap()[0]["tools"].to_string();
    assert!(tools.contains("read_chat") && tools.contains("search_chats"), "{tools}");
    let events = crate::work_sessions::db_list_events(db, &row.session, 0, 100).unwrap();
    let asked = events.iter().find(|e| e.kind == "user_message").unwrap().payload["message"].as_str().unwrap().to_string();
    assert!(!asked.contains("heron") && !asked.contains("already made"), "the page shows the task and not the whole chat: {asked}");
    // Its result is a message of the chat, so the card does not say it again. A later one stands on the card.
    assert_eq!(session::view(db, &row.session)["text"], "");
    let work = desk.st.work_sessions.as_ref().unwrap();
    work.send_input("local-owner", &row.session, "send", "Go on.", None).await.unwrap();
    for _ in 0..100 {
        if desk.asked.lock().unwrap().len() == 2 { break; }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    desk.finished(&row.session).await;
    assert_eq!(session::view(db, &row.session)["text"], "Another answer.");
    // It is in the chat once, and the chat's model hears about it.
    let told: Vec<_> = db.list_messages_for_thread("eva", &desk.thread, 20).unwrap().into_iter()
        .filter(|m| m.notices.iter().any(|n| n.kind == session::RESULT_NOTICE)).collect();
    assert_eq!(told.len(), 1);
    assert!(told[0].content.contains("The cut is ready") && told[0].content.contains(&format!("#/work/s/{}", row.session)));
    let stands = standing(db, "eva", &desk.thread);
    assert!(stands.contains("Another answer.") && stands.contains("finished"), "{stands}");
    assert!(!standing(db, "eva", "another-chat").contains("folder_sessions>\nWork"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_appeared_meanwhile_is_shown_before_it_is_used() {
    let desk = desk(&["Done."]);
    run(&desk.tool(), json!({"folder":"video-lab","task":"Cut the film."}));
    fs::create_dir(desk.root.join("video-lab")).unwrap();
    fs::write(desk.root.join("video-lab/mine.txt"), "mine").unwrap();
    let why = desk.press("Cut the film.", false).await.unwrap_err();
    assert!(why.contains("is there now"), "{why}");
    let row = desk.card();
    assert!(!row.card.create && row.session.is_empty());
    desk.press("Cut the film.", false).await.unwrap();
    let row = desk.card();
    assert!(!desk.st.db.asking_is_off(&crate::asking_off::Scope::Work(row.session.clone())), "nobody chose it");
    assert_eq!(fs::read_to_string(desk.root.join("video-lab/mine.txt")).unwrap(), "mine");
    // The same folder twice is one project.
    assert_eq!(projects::list_projects(&desk.st.db).unwrap().len(), 1);
    desk.finished(&row.session).await;
    let sent = desk.asked.lock().unwrap()[0]["messages"].to_string();
    assert!(sent.contains("Cut the film.") && !sent.contains("already made"), "the folder was there before: {sent}");
}

#[tokio::test]
async fn at_the_safe_level_nothing_starts_without_questions() {
    let desk = desk(&["Done."]);
    eva_worklevel::set(&desk.st.db.data_dir(), WorkLevel::Safe, eva_worklevel::SetFrom::Computer).unwrap();
    let out = run(&desk.tool(), json!({"folder":"video-lab","task":"Cut the film.","full_access":true}));
    assert!(out.content.contains("Safe level"), "{}", out.content);
    let why = desk.press("Cut the film.", true).await.unwrap_err();
    assert!(why.contains("eva level balanced"), "{why}");
    assert!(desk.card().session.is_empty());
    // The folder that this press made is used by the next one.
    desk.press("Cut the film.", false).await.unwrap();
    let session = crate::work_sessions::db_get_session(&desk.st.db, &desk.card().session).unwrap().unwrap();
    assert_eq!(session.trust_mode, "strict");
}

/// A model that was added on the page answers a chat under the ID of its connection, `shared:…`.
fn added_on_the_page(desk: &Desk) -> Lane {
    let LaneKind::OpenAi { base_url, .. } = &desk.st.cfg.effective_lanes().iter().find(|lane| lane.id == "desk").unwrap().kind.clone() else { unreachable!() };
    let saved: crate::local::SharedProviderRecord = serde_json::from_value(json!({
        "id":"small-model-4f96", "label":"small-model", "provider":"openai_compat", "model":"demo-model", "base_url":base_url,
        "enabled":true, "keyless":true, "vault_slot":"", "reasoning_effort":"", "created_at":""
    })).unwrap();
    crate::local::save_shared_provider(&desk.st.db, "local-owner", &saved, "", true, false).unwrap();
    Lane { id: saved.connection_id(), ..crate::local::shared_provider_to_lane(&desk.st.db, &saved).unwrap() }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_card_starts_with_a_model_that_was_added_on_the_page() {
    let desk = desk(&["Done."]);
    let tool = OpenFolder { lane: Arc::new(Mutex::new(Some(added_on_the_page(&desk)))), ..desk.tool() };
    run(&tool, json!({"folder":"video-lab","task":"Cut the film."}));
    let model = desk.card().card.model;
    assert_eq!((model.preset.as_str(), model.row.is_some()), ("lane:small-model-4f96", true), "{model:?}");
    desk.press("Cut the film.", false).await.unwrap();
    desk.finished(&desk.card().session).await;
    // A card from before this was repaired holds the other name of the same model.
    let old = Card { model: Choice { row: None, preset: "lane:shared:small-model-4f96".into(), ..model }, ..desk.card().card };
    run(&tool, json!({"folder":"video-lab","task":"Cut it again."}));
    save(&desk.st.db, &desk.card().id, &Card { create: false, ..old }).unwrap();
    desk.press("Cut it again.", false).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_that_fails_leaves_nothing_behind_and_can_be_pressed_again() {
    let desk = desk(&["Done."]);
    fs::create_dir(desk.root.join("notes")).unwrap();
    fs::write(desk.root.join("notes/todo.md"), "milk").unwrap();
    for folder in ["notes", "video-lab"] {
        run(&desk.tool(), json!({"folder":folder,"task":"Read it."}));
        let row = desk.card();
        let gone = Choice { row: None, preset: "lane:gone".into(), ..row.card.model.clone() };
        save(&desk.st.db, &row.id, &Card { model: gone, ..row.card.clone() }).unwrap();
        let why = desk.press("Read it.", false).await.unwrap_err();
        assert!(why.contains("unavailable"), "{why}");
        assert!(projects::list_projects(&desk.st.db).unwrap().is_empty(), "{folder} became a project");
        assert_eq!(desk.root.join(folder).exists(), folder == "notes", "{folder}");
        save(&desk.st.db, &row.id, &row.card).unwrap();
        desk.press("Read it.", false).await.unwrap();
        let session = crate::work_sessions::db_get_session(&desk.st.db, &desk.card().session).unwrap().unwrap();
        assert!(session.native_tools, "it may work in the folder");
        projects::remove_project(&desk.st.db, session.project_id.as_deref().unwrap()).unwrap();
    }
    assert_eq!(fs::read_to_string(desk.root.join("notes/todo.md")).unwrap(), "milk");
    // A project that was switched off is only switched off again.
    let AddOutcome::Added(own) = projects::add_project(&desk.st.db, &desk.root.join("notes"), None).unwrap() else { panic!() };
    projects::update_project(&desk.st.db, &own.id, None, Some(false)).unwrap();
    run(&desk.tool(), json!({"folder":"notes","task":"Read it."}));
    let row = desk.card();
    save(&desk.st.db, &row.id, &Card { model: Choice { row: None, preset: "lane:gone".into(), ..row.card.model.clone() }, ..row.card }).unwrap();
    desk.press("Read it.", false).await.unwrap_err();
    assert!(!projects::get_project(&desk.st.db, &own.id).unwrap().unwrap().shown);
}
