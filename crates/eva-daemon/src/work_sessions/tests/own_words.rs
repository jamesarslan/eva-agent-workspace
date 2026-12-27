//! What the person writes about the model counts in a Work session, and research shows its sources.
use super::conversation::idle_after;
use super::native_web::search_service;
use super::*;
use crate::harness_chat::tests::{spawn_scripted_openai, sse_text, sse_tool_call};

async fn session(home: &TestHome, lanes: &str, preset: Option<&str>) -> (Arc<WorkSessionManager>, EvaDb, String) {
    let (_, db, project_id) = native_manager(home);
    eva_worklevel::set(&db.data_dir(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(toml::from_str(lanes).unwrap()), db.clone()));
    let mut request = CreateWorkSessionRequest { trust_mode: Some("smart".into()), ..native_request(&project_id) };
    request.preset = preset.map(Into::into).or(request.preset);
    let sid = mgr.create_session("owner", request).await.unwrap().id;
    (mgr, db, sid)
}

fn lane(id: &str, url: &str, model: &str) -> String {
    format!("[[lanes]]\nid = \"{id}\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"{model}\"\n")
}

fn with_state(db: &EvaDb, sid: &str, state: &str) -> Vec<Value> {
    all_events(db, sid).into_iter().map(|e| e.payload).filter(|p| p["state"] == state).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_level_in_the_message_counts_from_this_turn_on_and_can_be_undone() {
    let home = TestHome::new("own-level");
    let (url, levels) = crate::fake_model::start_with_levels(None);
    let (mgr, db, sid) = session(&home, &lane("desk", &url, "demo-model-7"), Some("lane:desk")).await;
    let sent = |at: usize| levels.lock().unwrap()[at].clone();

    mgr.send_input("owner", &sid, "send", "with demo-model-7 xhigh as main orchestrator: sort the notes", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 1).await;
    assert_eq!(sent(0).as_deref(), Some("xhigh"));
    let lines = with_state(&db, &sid, "model_selected");
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["text"], "Thinking: Extra high, as you wrote");
    assert!(lines[0]["as_written"] == true && lines[0]["effort"] == "xhigh");
    assert_eq!(lines[0]["before"], json!({"preset": "lane:desk", "agent_model": ""}));
    assert_eq!(mgr.get_session(&sid).unwrap().model_effort, "xhigh");

    // "Undo" is the choice from before, taken through the model menu.
    let change: session_choice::Change = serde_json::from_value(json!({"harness": "eva", "preset": "lane:desk", "agent_model": ""})).unwrap();
    mgr.change_model("owner", &sid, &change).unwrap();
    // Words that ask for nothing, or for what is set already, change nothing.
    for (turn, message) in ["The video quality is medium and the prices are low.", "use low effort", "think at low effort please", "use max thinking"]
        .into_iter()
        .enumerate()
    {
        mgr.send_input("owner", &sid, "send", message, None).await.unwrap();
        idle_after(&mgr, &db, &sid, turn + 2).await;
    }
    let asked: Vec<Option<String>> = levels.lock().unwrap()[1..].to_vec();
    // Undo restores the supported High default. Only an explicit request can exceed it.
    assert_eq!(asked, [Some("high".into()), Some("low".into()), Some("low".into()), Some("xhigh".into())]);
    let told: Vec<String> = with_state(&db, &sid, "model_selected").iter().filter_map(|p| p["text"].as_str().map(Into::into)).collect();
    assert_eq!(told, [
        "Thinking: Extra high, as you wrote",
        "Thinking: Low, as you wrote",
        "Thinking: Extra high, because Demo Model 7 does not take Max",
    ]);
    mgr.end_session("owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_level_keeps_evas_usual_order_of_models() {
    let home = TestHome::new("own-level-auto");
    let (url, levels) = crate::fake_model::start_with_levels(None);
    let (mgr, db, sid) = session(&home, &lane("desk", &url, "demo-model-7"), Some(NATIVE_CHAT_DEFAULT)).await;
    let before = mgr.get_session(&sid).unwrap().preset;
    mgr.send_input("owner", &sid, "send", "Use high thinking. Sort the notes.", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 1).await;
    assert_eq!(levels.lock().unwrap()[0].as_deref(), Some("high"));
    assert_eq!(mgr.get_session(&sid).unwrap().preset, before);
    mgr.end_session("owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_model_in_the_message_is_named_and_never_switched_to_silently() {
    let home = TestHome::new("own-model");
    let (url, _) = crate::fake_model::start_with_levels(None);
    let lanes = lane("desk", &url, "demo-model-7") + &lane("cloud", &url, "sample-9");
    let (mgr, db, sid) = session(&home, &lanes, Some("lane:desk")).await;
    mgr.send_input("owner", &sid, "send", "with sample-9 high as main orchestrator: sort the notes", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 1).await;
    let lines = with_state(&db, &sid, "model_named");
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["text"], "You named Sample 9. This session uses Demo Model 7.");
    assert_eq!(lines[0]["switch_to"]["name"], "Sample 9");
    assert_eq!(lines[0]["switch_to"]["model"], "cloud", "the row of the menu that the button switches to");
    assert_eq!(mgr.get_session(&sid).unwrap().preset, "lane:desk");
    assert!(with_state(&db, &sid, "model_selected").is_empty());
    mgr.end_session("owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn research_without_a_link_is_asked_once_to_name_its_sources() {
    let write = |text: &str| sse_tool_call("w", "write_file", &json!({"path": "research.md", "content": text}).to_string());
    let search = || sse_tool_call("s", "search_web", r#"{"query":"demo book"}"#);
    for (message, replies, asked, unseen) in [
        // The model adds a page that Eva saw and one that it did not.
        ("Fact check the claims in idea.md and write research.md", vec![
            search(), write("It is so."), sse_text("Done."),
            write("It is so ([book](https://example.com/book), [more](https://example.org/made-up))."), sse_text("Now with sources."),
        ], 1, json!(["https://example.org/made-up"])),
        // It does not: Eva asks no second time.
        ("Fact check the claims in idea.md and write research.md", vec![search(), write("It is so."), sse_text("Done."), sse_text("Still done.")], 1, json!([])),
        ("Add a function that greets the reader", vec![search(), write("It is so."), sse_text("Done.")], 0, json!([])),
    ] {
        let home = TestHome::new("own-sources");
        let count = replies.len();
        let (url, requests) = spawn_scripted_openai(replies);
        let (mgr, db, sid) = session(&home, &lane("desk", &url, "demo-model"), None).await;
        let (service, _) = search_service();
        eva_webtools::SearchChoice::new(eva_webtools::SearchUse::Own, &service).unwrap().save(&db.data_dir()).unwrap();
        mgr.send_input("owner", &sid, "send", message, None).await.unwrap();
        idle_after(&mgr, &db, &sid, 1).await;

        assert_eq!(requests.lock().unwrap().len(), count, "{message}");
        let system = requests.lock().unwrap()[0]["messages"][0]["content"].as_str().unwrap().to_string();
        assert!(system.contains("Put the link of the page beside each claim, in files as well"), "{system}");
        let steps = with_state(&db, &sid, "adding_sources");
        assert_eq!(steps.len(), asked, "{message}");
        assert!(steps.iter().all(|step| step["text"] == "Adding the sources"));
        let events = all_events(&db, &sid);
        let last = events.iter().rposition(|e| e.kind.starts_with("assistant_")).unwrap();
        let list = events.iter().position(|e| e.payload["state"] == "sources").unwrap();
        let end = events.iter().position(|e| e.kind == "turn_end").unwrap();
        assert!(last < list && list < end, "the list stands under the answer");
        let list = &events[list].payload;
        assert_eq!(list["pages"], json!([{"url": "https://example.com/book", "title": "The demo book", "opened": false}]));
        assert_eq!(list["unseen"], unseen);
        assert!(list["text"].as_str().unwrap().starts_with("Sources: 1 page, 0 opened"));
        mgr.end_session("owner", &sid).await.unwrap();
    }
}
