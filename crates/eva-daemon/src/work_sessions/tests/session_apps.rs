//! The apps of a running Work session of Eva Native.
use super::conversation::idle_after;
use super::*;
use crate::harness_chat::tests::{spawn_scripted_openai, sse_text};
use eva_plugins::{connect, PluginStore};
use std::collections::BTreeMap;

/// Notes, without a key and without anybody who may use it. Nothing in these tests calls it.
fn notes(dir: &Path) -> String {
    let mut store = PluginStore::open_default(dir).unwrap();
    let server = connect::understand("https://example.com/mcp", store.catalog()).unwrap().remove(0);
    store.save_understood(&server, "Notes", &BTreeMap::new(), &BTreeMap::new()).unwrap().id
}

fn share(dir: &Path, id: &str, who: &str) {
    let file = dir.join(eva_plugins::STORE_FILE);
    let mut whole: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let enabled = &mut whole["accounts"][id]["enabled"];
    assert!(enabled.is_object());
    *enabled = serde_json::from_str(who).unwrap();
    std::fs::write(file, whole.to_string()).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_app_shared_with_the_agent_works_from_the_next_message_of_a_running_session() {
    let home = TestHome::new("work-app-later");
    let (_, db, project_id) = native_manager(&home);
    let (url, requests) = spawn_scripted_openai(vec![sse_text("Hello."), sse_text("I have Notes now.")]);
    let cfg: EvaConfig = toml::from_str(&format!(
        "[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n"
    ))
    .unwrap();
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone()));
    let request = CreateWorkSessionRequest { prompt: Some("hello".into()), ..native_request(&project_id) };
    let sid = mgr.create_session("owner", request).await.unwrap().id;
    idle_after(&mgr, &db, &sid, 1).await;
    let listed = || mgr.session_apps(&sid).unwrap()["apps"].clone();
    assert_eq!((&listed()["apps"], &listed()["can_add"], &listed()["agent"]["id"]), (&json!([]), &json!(true), &json!("eva")));

    let id = notes(&db.data_dir());
    let app = listed()["apps"][0].clone();
    assert_eq!((&app["label"], &app["usable"], &app["fix"]), (&json!("Notes"), &json!(false), &json!("allow")), "{app}");
    share(&db.data_dir(), &id, r#"{"eva": true, "only_for": {"agents": ["eva"]}}"#);
    assert_eq!(listed()["apps"][0]["usable"], true, "{}", listed());

    mgr.send_input("owner", &sid, "queue", "Which apps do you have?", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 2).await;
    let asked = requests.lock().unwrap().clone();
    let talks: Vec<&Value> = asked.iter().filter(|r| r["stream"] == true).collect();
    let (before, after) = (talks[0].to_string(), talks[1].to_string());
    assert!(before.contains("You have no connected app in this session.") && !before.contains("use_plugin_tool"), "{before}");
    assert!(after.contains("Apps you can use now: Notes.") && after.contains("use_plugin_tool"), "{after}");
    assert!(after.contains("Never tell the person to put a key or an app for you into an environment variable"), "{after}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_app_the_agent_may_not_use_is_listed_with_the_reason() {
    let home = TestHome::new("work-app-reasons");
    let (mgr, db, project_id) = native_manager(&home);
    let sid = mgr.create_session("owner", native_request(&project_id)).await.unwrap().id;
    let id = notes(&db.data_dir());
    for (saved, why, fix) in [
        (r#"{"eva": false}"#, "Nobody may use it yet", "allow"),
        (r#"{"eva": false, "harnesses": {"codex": true}}"#, "Only other programs may use it", "who"),
        (r#"{"eva": true, "only_for": {"agents": ["someone"]}}"#, "Only for someone", "allow"),
        (r#"{"eva": true, "only_for": {"chat": {"agent": "eva", "thread": "t1"}}}"#, "Only one chat may use it", "who"),
        (r#"{"eva": true, "paused": true}"#, "Switched off for everyone", "turn_on"),
    ] {
        share(&db.data_dir(), &id, saved);
        let app = mgr.session_apps(&sid).unwrap()["apps"]["apps"][0].clone();
        assert_eq!((&app["usable"], &app["why"], &app["fix"]), (&json!(false), &json!(why), &json!(fix)), "{saved}");
    }
    // Nobody gave this account a name.
    share(&db.data_dir(), &id, r#"{"eva": true}"#);
    let file = db.data_dir().join(eva_plugins::STORE_FILE);
    let mut whole: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    whole["accounts"][&id]["service"] = json!("brave-search");
    whole["accounts"][&id]["label"] = json!("default");
    std::fs::write(&file, whole.to_string()).unwrap();
    assert_eq!(mgr.session_apps(&sid).unwrap()["apps"]["apps"][0]["label"], json!("Brave Search"));

    // Brave Search without its key.
    whole["accounts"][&id]["has"] = json!({"api_key": false});
    std::fs::write(file, whole.to_string()).unwrap();
    share(&db.data_dir(), &id, r#"{"eva": true}"#);
    let app = mgr.session_apps(&sid).unwrap()["apps"]["apps"][0].clone();
    assert_eq!((&app["usable"], &app["why"], &app["fix"]), (&json!(false), &json!("Something is missing, such as its key"), &json!("open")), "{app}");

    let other = mgr.create_session("owner", CreateWorkSessionRequest { native_tools: false, ..native_request(&project_id) }).await.unwrap().id;
    assert_eq!(mgr.session_apps(&other).unwrap()["apps"], Value::Null, "a session without Eva's tools has no such line");
}
