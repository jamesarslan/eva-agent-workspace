//! Eva Native looks things up on the web in a Work session, and asks first where the mode says so.
use super::conversation::idle_after;
use super::*;
use crate::harness_chat::tests::{spawn_scripted_openai, sse_text, sse_tool_call};
use std::io::{Read, Write};
use std::sync::Mutex;

/// The owner's own search service, on this computer. It keeps the request lines.
pub(crate) fn search_service() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&asked);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = [0; 4096];
            let read = stream.read(&mut request).unwrap();
            let line = String::from_utf8_lossy(&request[..read]).lines().next().unwrap_or_default().to_owned();
            log.lock().unwrap().push(line);
            let body = r#"{"results":[{"url":"https://example.com/book","title":"The demo book","content":"All about it."}]}"#;
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    (url, asked)
}

/// A No counts the same when the tool asked and not the gate in front of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_no_to_a_look_on_the_web_nothing_goes_on_by_itself() {
    let home = TestHome::new("native-web-no");
    let (_, db, project_id) = native_manager(&home);
    let (service, asked) = search_service();
    eva_webtools::SearchChoice::new(eva_webtools::SearchUse::Own, &service).unwrap().save(&db.data_dir()).unwrap();
    let search = |id: &str, query: &str| sse_tool_call(id, "search_web", &json!({"query": query}).to_string());
    let list = sse_tool_call("a", "update_todo", r#"{"items":[{"id":"1","title":"Find the book","status":"in_progress"}]}"#);
    let (url, requests) = spawn_scripted_openai(vec![list, search("b", "demo book"), search("c", "other book"), sse_text("You said no.")]);
    let cfg: EvaConfig = toml::from_str(&format!("[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n")).unwrap();
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone()));
    let request = CreateWorkSessionRequest { trust_mode: Some("strict".into()), ..native_request(&project_id) };
    let sid = mgr.create_session("owner", request).await.unwrap().id;
    mgr.send_input("owner", &sid, "send", "Find the demo book", None).await.unwrap();
    for (n, decision) in ["allow", "deny"].into_iter().enumerate() {
        let cards = || all_events(&db, &sid).into_iter().filter(|e| e.kind == "approval_request").collect::<Vec<_>>();
        wait_until("the question", || cards().len() == n + 1).await;
        let id = cards()[n].payload["request_id"].as_str().unwrap().to_string();
        mgr.decide_approval("owner", &sid, &id, decision).await.unwrap();
    }
    idle_after(&mgr, &db, &sid, 1).await;
    assert_eq!((asked.lock().unwrap().len(), requests.lock().unwrap().len()), (1, 4));
    assert!(all_events(&db, &sid).iter().all(|e| e.payload["state"] != "going_on"));
    mgr.end_session("owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_native_session_searches_the_web_and_asks_first_only_in_ask_for_everything() {
    for (trust, decision) in [("strict", Some("deny")), ("strict", Some("allow")), ("ask", None), ("smart", None)] {
        let home = TestHome::new("native-web");
        let (_, db, project_id) = native_manager(&home);
        eva_worklevel::set(&db.data_dir(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        let (service, asked) = search_service();
        let own = eva_webtools::SearchChoice::new(eva_webtools::SearchUse::Own, &service).unwrap();
        own.save(&db.data_dir()).unwrap();
        let (url, requests) =
            spawn_scripted_openai(vec![sse_tool_call("a", "search_web", r#"{"query":"demo book"}"#), sse_text("Done.")]);
        let cfg: EvaConfig = toml::from_str(&format!(
            "[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n"
        ))
        .unwrap();
        let mgr = Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone()));
        let request = CreateWorkSessionRequest { trust_mode: Some(trust.into()), ..native_request(&project_id) };
        let sid = mgr.create_session("owner", request).await.unwrap().id;
        mgr.send_input("owner", &sid, "send", "Find the demo book", None).await.unwrap();
        if let Some(decision) = decision {
            wait_until("the question", || mgr.get_session(&sid).unwrap().pending_approvals_count == 1).await;
            assert!(asked.lock().unwrap().is_empty(), "searched before the answer");
            let card = all_events(&db, &sid).into_iter().rfind(|e| e.kind == "approval_request").unwrap().payload;
            assert_eq!(card["title"], "Look on the web");
            assert!(card["detail"].as_str().unwrap().contains("demo book"), "{card}");
            assert!(card["reason"].as_str().unwrap().contains("search"), "{card}");
            mgr.decide_approval("owner", &sid, card["request_id"].as_str().unwrap(), decision).await.unwrap();
        }
        idle_after(&mgr, &db, &sid, 1).await;
        let told = requests.lock().unwrap()[1]["messages"].to_string();
        let searched = asked.lock().unwrap().clone();
        if decision == Some("deny") {
            assert!(searched.is_empty() && told.contains("The user declined this action"), "{told}");
        } else {
            assert_eq!(searched, ["GET /search?q=demo+book&format=json HTTP/1.1"], "{trust}");
            assert!(told.contains("Source: SearXNG") && told.contains("https://example.com/book"), "{told}");
        }
        mgr.end_session("owner", &sid).await.unwrap();
    }
}
