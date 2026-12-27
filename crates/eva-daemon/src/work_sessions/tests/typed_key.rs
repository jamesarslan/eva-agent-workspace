//! A key somebody types into a Work session is hidden before anything is named, saved or sent.
use super::conversation::idle_after;
use super::*;
use crate::harness_chat::tests::{spawn_scripted_openai, sse_text};

/// Files below `folder` that hold `value`.
pub(super) fn holding(folder: &Path, value: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(holding(&path, value));
        } else if std::fs::read(&path).unwrap_or_default().windows(value.len()).any(|w| w == value.as_bytes()) {
            found.push(path);
        }
    }
    found
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_typed_key_is_in_no_name_no_file_and_no_request_of_a_work_session() {
    let home = TestHome::new("typed-key");
    let (_, db, project_id) = native_manager(&home);
    let (url, requests) = spawn_scripted_openai(vec![sse_text("One."), sse_text("Two.")]);
    let cfg: EvaConfig = toml::from_str(&format!(
        "[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n"
    ))
    .unwrap();
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone()));
    let key = crate::typed_keys::tests::made_up_brave_key();
    let other = ["q7Rk2mZx9L", "p4Vn8Ty3Bw6H"].concat();
    let request = CreateWorkSessionRequest {
        prompt: Some(format!("add brave mcp with api key {key}")),
        ..native_request(&project_id)
    };
    let sid = mgr.create_session("owner", request).await.unwrap().id;
    idle_after(&mgr, &db, &sid, 1).await;
    mgr.send_input("owner", &sid, "queue", &format!("and the key for tavily is {other}"), None).await.unwrap();
    idle_after(&mgr, &db, &sid, 2).await;

    assert_eq!(mgr.get_session(&sid).unwrap().title, "add brave mcp with api key (hidden key)");
    let sent = serde_json::to_string(&*requests.lock().unwrap()).unwrap();
    assert!(sent.contains("add brave mcp with api key $$API_KEY_") && sent.contains("tavily is $$API_KEY_"), "{sent}");
    let said: Vec<_> = all_events(&db, &sid).into_iter().filter(|e| e.kind == "user_message").collect();
    assert!(said.iter().all(|e| e.payload["message"].as_str().unwrap().ends_with(":L$$")), "{said:?}");
    db.open_conn().unwrap().execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    for value in [&key, &other] {
        assert!(!sent.contains(value.as_str()));
        assert_eq!(holding(&home.0, value), Vec::<PathBuf>::new());
    }
}
