//! What a tool of Eva Native puts under its answer in Work.
use super::conversation::idle_after;
use super::*;
use crate::harness_chat::tests::{spawn_scripted_openai, sse_text, sse_tool_call};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_card_stands_under_the_answer_and_is_there_again_later() {
    let home = TestHome::new("work-card");
    let (_, db, project_id) = native_manager(&home);
    let (url, requests) = spawn_scripted_openai(vec![
        sse_text("Which app is it?"),
        sse_tool_call("one", "connect_app", r#"{"what":"Brave Search"}"#),
        sse_text("Press Connect on the card."),
    ]);
    let cfg: EvaConfig = toml::from_str(&format!(
        "[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n"
    ))
    .unwrap();
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone()));
    let key = crate::typed_keys::tests::made_up_brave_key();
    let request = CreateWorkSessionRequest { prompt: Some(format!("add brave with api key {key}")), ..native_request(&project_id) };
    let sid = mgr.create_session("owner", request).await.unwrap().id;
    idle_after(&mgr, &db, &sid, 1).await;
    mgr.send_input("owner", &sid, "queue", "Show me the card now", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 2).await;

    let events = all_events(&db, &sid);
    let at = |kind: &str| events.iter().rposition(|e| e.kind == kind).unwrap();
    assert!(at("assistant_text") < at("card") && at("card") < at("turn_end"), "the text is stored as one message by now");
    let card = &events[at("card")].payload;
    assert_eq!((card["kind"].as_str(), card["connect"].as_str()), (Some("connect_app"), Some("Brave Search")));
    let lock = card["data"]["keys"]["api_key"].as_str().unwrap();
    assert_eq!(db.secrets_vault.value(lock).as_deref(), Some(key.as_str()), "the key of the first message");
    let sent = serde_json::to_string(&*requests.lock().unwrap()).unwrap();
    assert!(!sent.contains(&key) && sent.contains("The key from the message is already in it"), "{sent}");
    assert_eq!(events.iter().filter(|e| e.kind == "card").count(), 1);
}
