//! A Work session with Eva Native leaves its lesson in a skill of its own, and the next one has it.
use super::conversation::idle_after;
use super::*;
use crate::agent_spaces::own_skills;
use crate::harness_chat::tests::{spawn_scripted_openai, sse_text, sse_tool_call};

const CREATE: &str = r#"{"action":"create","name":"copy-files","description":"Copy files in a project.","text":"1. Make the folder first.\n2. Copy the file.\n3. List the folder."}"#;

fn command(id: &str, program: &str, arg: &str) -> String {
    sse_tool_call(id, "run_command", &json!({"program": program, "args": [arg]}).to_string())
}

fn manager(db: &EvaDb, replies: Vec<String>) -> (Arc<WorkSessionManager>, Arc<std::sync::Mutex<Vec<Value>>>) {
    eva_worklevel::set(&db.data_dir(), eva_worklevel::WorkLevel::Turbo, eva_worklevel::SetFrom::Computer).unwrap();
    let (url, requests) = spawn_scripted_openai(replies);
    let cfg: EvaConfig =
        toml::from_str(&format!("[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n")).unwrap();
    db.learning.wait_only(Duration::from_millis(60));
    crate::fake_model::with_room(&cfg, db);
    (Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone())), requests)
}

fn request(project: &str) -> CreateWorkSessionRequest {
    CreateWorkSessionRequest { trust_mode: Some("turbo".into()), ..native_request(project) }
}

fn learned(db: &EvaDb, sid: &str) -> Vec<Value> {
    all_events(db, sid).into_iter().filter(|e| e.kind == "status" && e.payload["state"] == "learned").map(|e| e.payload).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_way_that_worked_after_another_failed_becomes_a_skill_the_next_session_has() {
    let home = TestHome::new("native-learn");
    let (_, db, project) = native_manager(&home);
    let (mgr, requests) = manager(&db, vec![
        command("a", "rmdir", "missing-folder"), command("b", "mkdir", "copies"), sse_text("The folder is there."),
        // The look back, in requests of its own.
        sse_tool_call("c", "manage_skill", CREATE), sse_text("done"),
        // The next session.
        sse_text("Hello."),
    ]);
    // Let the review start as soon as the guard permits. It must see the
    // complete answer even when there is no grace period to save the turn.
    db.learning.wait_only(Duration::ZERO);
    let sid = mgr.create_session("local-owner", request(&project)).await.unwrap().id;
    mgr.send_input("local-owner", &sid, "send", "Copy the files", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 1).await;
    wait_until("the lesson", || !learned(&db, &sid).is_empty() && db.learning.settled()).await;
    assert_eq!(learned(&db, &sid)[0]["text"], "Learned: copy-files");
    let skill = own_skills::find(&db, "eva", "copy-files").unwrap();
    assert!(skill.text().contains("Make the folder first."));
    let sent = requests.lock().unwrap().clone();
    let pass = sent[3]["messages"].to_string();
    assert!(pass.contains("a first way failed and another one worked"), "{pass}");
    assert!(pass.contains("- failed: rmdir missing-folder") && pass.contains("- worked: mkdir copies"), "{pass}");
    assert!(pass.contains("Project: "), "a rule of one project can name it: {pass}");
    assert!(pass.contains("Copy the files") && pass.contains("The folder is there."), "{pass}");
    assert_eq!(sent[3]["tools"].as_array().unwrap().len(), 1);
    assert!(sent[0]["messages"][0].to_string().contains("Your skills: before a task"), "the agent knows the tool from the start");
    mgr.end_session("local-owner", &sid).await.unwrap();

    let next = mgr.create_session("local-owner", request(&project)).await.unwrap().id;
    mgr.send_input("local-owner", &next, "send", "Hello", None).await.unwrap();
    idle_after(&mgr, &db, &next, 1).await;
    let sent = requests.lock().unwrap().last().unwrap().to_string();
    assert!(sent.contains("copy-files") && sent.contains("Copy files in a project."), "{sent}");
    assert!(!sent.contains("Make the folder first."), "the text is only loaded when it is opened");
    mgr.end_session("local-owner", &next).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_ends_leaves_its_lesson_at_once_and_a_new_message_waits_for_nobody() {
    let home = TestHome::new("native-learn-end");
    let (_, db, project) = native_manager(&home);
    let (mgr, _) = manager(&db, vec![sse_text("Done in metres."), sse_text("Noted."), sse_tool_call("c", "manage_skill", CREATE), sse_text("done")]);
    db.learning.wait_only(Duration::from_secs(600));
    let sid = mgr.create_session("local-owner", request(&project)).await.unwrap().id;
    mgr.send_input("local-owner", &sid, "send", "No, always use metres.", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 1).await;
    // The person goes on. The lesson of the first turn still waits, and nothing is lost.
    mgr.send_input("local-owner", &sid, "send", "Thanks", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 2).await;
    assert!(learned(&db, &sid).is_empty() && !db.learning.settled());
    mgr.end_session("local-owner", &sid).await.unwrap();
    wait_until("the lesson", || db.learning.settled()).await;
    let line = learned(&db, &sid);
    assert_eq!(line.len(), 1, "the line is there after the session ended");
    own_skills::undo(&db, line[0]["change"].as_str().unwrap()).unwrap();
    assert!(own_skills::find(&db, "eva", "copy-files").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lesson_from_work_that_read_a_web_page_waits_for_the_person() {
    let home = TestHome::new("native-learn-web");
    let (_, db, project) = native_manager(&home);
    let (mgr, _) = manager(&db, vec![
        sse_tool_call("a", "read_page", r#"{"url":"http://127.0.0.1:1/"}"#), sse_text("The page says to copy the files first."), sse_text("Noted."),
        sse_tool_call("c", "manage_skill", CREATE), sse_text("done"),
    ]);
    let sid = mgr.create_session("local-owner", request(&project)).await.unwrap().id;
    mgr.send_input("local-owner", &sid, "send", "Read the page", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 1).await;
    // The correction itself reads nothing, but the look back gets the answer about the page, too.
    mgr.send_input("local-owner", &sid, "send", "No, always make the folder first.", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 2).await;
    wait_until("the lesson", || !learned(&db, &sid).is_empty() && db.learning.settled()).await;
    let (waiting, _) = own_skills::told(&db, "eva").unwrap();
    assert_eq!((waiting.len(), waiting[0].name.as_str()), (1, "copy-files"));
    assert!(waiting[0].reason.contains("web pages"), "{}", waiting[0].reason);
    assert!(own_skills::find(&db, "eva", "copy-files").is_none(), "nothing is in use before the person looked at it");
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_person_in_the_session_teaches_nothing() {
    let home = TestHome::new("native-learn-two");
    let (_, db, project) = native_manager(&home);
    let (mgr, requests) = manager(&db, vec![sse_text("Hello.")]);
    let sid = mgr.create_session("local-owner", request(&project)).await.unwrap().id;
    mgr.send_input("colleague@example.com", &sid, "send", "No, always use feet.", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 1).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let sent = requests.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert!(!sent[0].to_string().contains("manage_skill"));
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_skill_of_the_person_asks_in_work_even_when_the_session_never_asks() {
    let home = TestHome::new("native-learn-theirs");
    let (_, db, project) = native_manager(&home);
    let old = "---\nname: release-check\ndescription: Check a release.\n---\nRun the tests.\nRead the log.";
    let key = crate::market::install_for_test(&db, old);
    let tools = json!({"tools": {"accounts": [], "servers": [], "skills": [key]}});
    db.open_conn().unwrap().execute("INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options) VALUES('eva',1,'key',0,0,?1)", [tools.to_string()]).unwrap();
    let change = json!({"action":"change","name":"release-check","old_text":"Run the tests.","text":"Run the tests with one thread."});
    let (mgr, _) = manager(&db, vec![sse_tool_call("a", "manage_skill", &change.to_string()), sse_text("Changed.")]);
    let sid = mgr.create_session("local-owner", request(&project)).await.unwrap().id;
    mgr.send_input("local-owner", &sid, "send", "Improve my skill", None).await.unwrap();
    wait_until("the question", || mgr.get_session(&sid).unwrap().pending_approvals_count == 1).await;
    let card = mgr.get_live(&sid).unwrap().inner.lock().unwrap().pending_approvals[0].clone();
    assert_eq!((card.title.as_str(), card.covered), ("Change a skill of yours", false));
    assert!(card.detail.contains("Run the tests.") && card.detail.contains("one thread") && !card.detail.contains("Read the log."), "{}", card.detail);
    mgr.decide_approval("local-owner", &sid, &card.request_id, "allow").await.unwrap();
    idle_after(&mgr, &db, &sid, 1).await;
    let texts = crate::market::installed_for_test(&db).into_iter().filter_map(|key| crate::market::revisable(&db, &key, usize::MAX)).map(|s| s.text);
    assert!(texts.into_iter().any(|text| text.contains("one thread")));
    mgr.end_session("local-owner", &sid).await.unwrap();
}
