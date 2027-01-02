//! Files that a person sends to a Work session with Eva Native.
use super::conversation::idle_after;
use super::*;
use crate::harness_chat::tests::{spawn_scripted_openai, sse_text, sse_tool_call};
use crate::sent_files::{keep_bytes, Place, SentFile};
use crate::work_files;

pub(super) fn upload(db: &EvaDb, session: &str, name: &str, bytes: &[u8]) -> SentFile {
    let dir = work_files::folder(&db.data_dir(), session);
    let arrived = keep_bytes(db, &dir, name, Place::Work, bytes).unwrap();
    arrived.keep(|file| db.add_work_file(session, file)).unwrap()
}

fn manager(db: &EvaDb, url: &str) -> Arc<WorkSessionManager> {
    eva_worklevel::set(&db.data_dir(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let cfg: EvaConfig =
        toml::from_str(&format!("[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n")).unwrap();
    Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone()))
}

fn smart(project: &str) -> CreateWorkSessionRequest {
    CreateWorkSessionRequest { trust_mode: Some("smart".into()), ..native_request(project) }
}

fn code<T: std::fmt::Debug>(result: Result<T, WorkSessionError>) -> &'static str {
    match result.unwrap_err() {
        WorkSessionError::BadRequest { code, .. } | WorkSessionError::Conflict { code, .. } => code,
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_work_attaches_a_pdf_even_in_strict_mode_without_writing_the_project() {
    let home = TestHome::new("native-visual");
    let (_, db, project) = native_manager(&home);
    let (url, requests) = spawn_scripted_openai(vec![
        sse_tool_call("a", "eva_create_visual", r#"{"kind":"pdf","title":"Checklist","text":"Check totals."}"#),
        sse_text("Your checklist."),
    ]);
    let mgr = manager(&db, &url);
    let request = CreateWorkSessionRequest { trust_mode: Some("strict".into()), ..native_request(&project) };
    let session = mgr.create_session("owner", request).await.unwrap();
    mgr.send_input("owner", &session.id, "send", "Make a PDF checklist", None).await.unwrap();
    idle_after(&mgr, &db, &session.id, 1).await;
    let events = all_events(&db, &session.id);
    assert!(!events.iter().any(|e| e.kind == "approval_request"));
    let text = events.iter().filter(|e| e.kind == "assistant_text")
        .filter_map(|e| e.payload["text"].as_str()).collect::<String>();
    assert_eq!(text.matches("[Checklist](/api/files/artifact?path=").count(), 1, "{events:?}");
    assert!(requests.lock().unwrap()[0]["tools"].to_string().contains("eva_create_visual"));
    assert!(!std::fs::read_dir(&session.cwd).unwrap().any(|entry| entry.unwrap().path().extension().is_some_and(|ext| ext == "pdf")));
    mgr.end_session("owner", &session.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_agent_reads_an_attached_file_and_copies_it_into_the_project() {
    let home = TestHome::new("attached");
    let (_, db, project) = native_manager(&home);
    let (url, requests) = spawn_scripted_openai(vec![
        sse_tool_call("a", "read_file", r#"{"path":"attached/sales.csv","start_line":2}"#),
        sse_tool_call("b", "save_attached", r#"{"file":"attached/sales.csv","to":"data/sales.csv"}"#),
        sse_text("It is there."),
        sse_text("Nothing new."),
    ]);
    let mgr = manager(&db, &url);
    let session = mgr.create_session("owner", smart(&project)).await.unwrap();
    let other = mgr.create_session("owner", smart(&project)).await.unwrap();
    let long = format!("day,sum\nMonday,12\n{}", "Friday,1\n".repeat(9_000));
    let file = upload(&db, &session.id, "sales.csv", long.as_bytes());
    let same = upload(&db, &session.id, "sales.csv", b"day,sum\n");
    assert_eq!(same.name, "sales-2.csv", "no two files of a session have one name");
    let send = |id: &str, message: &'static str, files: Vec<String>| {
        let (mgr, id) = (Arc::clone(&mgr), id.to_string());
        async move { mgr.send_input_with("owner", &id, "send", message, None, With { files: &files, ..With::default() }).await }
    };
    assert_eq!(code(send(&other.id, "Look", vec![file.id.clone()]).await), "attached_file", "a file of another session");
    assert_eq!(code(send(&session.id, "Look", vec![file.id.clone(), file.id.clone()]).await), "attached_file");
    assert_eq!(code(send(&session.id, " ", vec![]).await), "empty_message");

    // Files alone are a message too.
    send(&session.id, "", vec![file.id.clone()]).await.unwrap();
    idle_after(&mgr, &db, &session.id, 1).await;
    assert_eq!(code(send(&session.id, "Again", vec![file.id.clone()]).await), "attached_file", "a file belongs to one message");
    let asked = requests.lock().unwrap().clone();
    let first = asked[0]["messages"].to_string();
    assert!(first.contains("The person attached files to this session") && first.contains("Attached file attached/sales.csv"), "{first}");
    assert!(first.contains("Read on with read_file, path attached/sales.csv") && first.len() < 90_000, "{}", first.len());
    assert!(asked[1]["messages"].to_string().contains("Monday,12"));
    let folder = std::path::PathBuf::from(&session.cwd);
    assert_eq!(std::fs::read_to_string(folder.join("data/sales.csv")).unwrap(), long);
    let events = all_events(&db, &session.id);
    let sent = events.iter().find(|e| e.kind == "user_message").unwrap();
    assert_eq!((sent.payload["files"][0]["name"].as_str(), sent.payload["files"][0]["kind"].as_str()), (Some("sales.csv"), Some("text")));
    assert_eq!(mgr.get_session(&session.id).unwrap().title, "sales.csv");

    // A session without files hears nothing about them, and has no tool for them.
    send(&other.id, "Hello", vec![]).await.unwrap();
    idle_after(&mgr, &db, &other.id, 1).await;
    let plain = requests.lock().unwrap().last().unwrap().to_string();
    assert!(plain.contains("Hello") && !plain.contains("attached files to this session"), "{plain}");
    assert!(!plain.contains("save_attached"), "{plain}");

    // They go with their session, and only with it.
    let kept = upload(&db, &other.id, "kept.txt", b"kept");
    mgr.end_session("owner", &session.id).await.unwrap();
    mgr.delete_session("owner", &session.id).await.unwrap();
    assert!(!work_files::folder(&db.data_dir(), &session.id).exists() && db.work_file(&session.id, &file.id).is_none());
    assert!(work_files::folder(&db.data_dir(), &other.id).join(&kept.id).is_file());
    mgr.end_session("owner", &other.id).await.unwrap();
}

/// The agent hears "the user refused" only when the person said no. The copy of a file is judged as the
/// write that it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_step_that_a_rule_refuses_is_not_told_as_a_no_of_the_person() {
    let home = TestHome::new("attached-rule");
    let (_, db, project) = native_manager(&home);
    let (url, requests) = spawn_scripted_openai(vec![
        sse_tool_call("a", "save_attached", r#"{"file":"attached/notes.md","to":"/srv/user/.eva-runtime/eva.toml"}"#),
        sse_text("That is not allowed."),
    ]);
    let mgr = manager(&db, &url);
    let id = mgr.create_session("owner", smart(&project)).await.unwrap().id;
    let file = upload(&db, &id, "notes.md", b"Notes");
    mgr.send_input_with("owner", &id, "send", "Copy it", None, With { files: std::slice::from_ref(&file.id), ..With::default() }).await.unwrap();
    idle_after(&mgr, &db, &id, 1).await;
    let told = requests.lock().unwrap().last().unwrap()["messages"].to_string();
    assert!(told.contains("Refused ") && told.contains("Do not try another way") && !told.contains("user refused"), "{told}");
    assert!(mgr.decisions(&id).unwrap()["decisions"].to_string().contains("Not allowed in any mode"));
    mgr.end_session("owner", &id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_message_keeps_its_files_and_gives_them_back_when_it_is_removed() {
    let home = TestHome::new("attached-queue");
    let (_, db, project) = native_manager(&home);
    let (url, _) = spawn_scripted_openai(vec![sse_tool_call("a", "write_file", r#"{"path":"a.txt","content":"a"}"#), sse_text("Done.")]);
    let mgr = manager(&db, &url);
    let request = CreateWorkSessionRequest { trust_mode: Some("strict".into()), ..native_request(&project) };
    let id = mgr.create_session("owner", request).await.unwrap().id;
    mgr.send_input("owner", &id, "send", "Write a file", None).await.unwrap();
    // The question holds the turn, so the next message waits.
    wait_until("the question", || mgr.get_session(&id).unwrap().pending_approvals_count == 1).await;
    let file = upload(&db, &id, "notes.md", b"Notes");
    let (_, _, queue) = mgr.send_input_with("owner", &id, "queue", "Read it", None, With { files: std::slice::from_ref(&file.id), ..With::default() }).await.unwrap();
    assert_eq!(queue[0].files, [file.clone()]);
    let saved: QueuedMessage = serde_json::from_value(json!(queue[0])).unwrap();
    assert_eq!(saved.files, [file.clone()], "a restart reads it back");
    let older: QueuedMessage = serde_json::from_value(json!({"id":"1","mode":"queue","message":"Hi","created_at":""})).unwrap();
    assert!(older.files.is_empty());
    assert_eq!(db.work_files(&id).len(), 1);
    mgr.remove_queued(&id, &queue[0].id).await.unwrap();
    assert!(db.work_files(&id).is_empty() && db.work_file(&id, &file.id).is_some());
    mgr.end_session("owner", &id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_that_were_never_sent_and_those_of_lost_sessions_are_swept() {
    let home = TestHome::new("attached-sweep");
    let (_, db, project) = native_manager(&home);
    let mgr = manager(&db, "http://127.0.0.1:9");
    let id = mgr.create_session("owner", smart(&project)).await.unwrap().id;
    let (old, new) = (upload(&db, &id, "old.txt", b"old"), upload(&db, &id, "new.txt", b"new"));
    let lost = upload(&db, "ws_lost", "lost.txt", b"lost");
    let conn = db.open_conn().unwrap();
    conn.execute("UPDATE work_session_files SET created=0 WHERE id=?1", [&old.id]).unwrap();
    db.purge_deleted_threads(0).unwrap();
    let there = |session: &str, file: &SentFile| work_files::folder(&db.data_dir(), session).join(&file.id).exists();
    assert_eq!((there(&id, &old), there(&id, &new), there("ws_lost", &lost)), (false, true, false));
    // A video of a session keeps its notes when the chats are cleaned up.
    crate::video::keep_note(&db.data_dir(), &new.id);
    db.purge_deleted_threads(0).unwrap();
    assert_eq!(std::fs::read_dir(db.data_dir().join("video-notes")).unwrap().count(), 1);
    mgr.end_session("owner", &id).await.unwrap();
}
