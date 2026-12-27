use super::*;
use eva_plugins::{FakeProgramLookup, MemoryVault};
use std::sync::Arc;

pub(super) struct Fixture {
    _home: tempfile::TempDir,
    pub(super) state: LocalState,
    pub(super) db: EvaDb,
}

pub(super) fn fixture() -> Fixture {
    let home = tempfile::tempdir().unwrap();
    let db = EvaDb::open(home.path().join("eva.db")).unwrap();
    let cfg = Arc::new(crate::config::EvaConfig::default());
    let provider = Arc::new(super::super::RealLocalProvider::with_data_dir(Arc::clone(&cfg), db.data_dir()));
    Fixture { state: LocalState { cfg, provider, db: Some(db.clone()) }, db, _home: home }
}

pub(super) fn store(f: &Fixture) -> PluginStore<MemoryVault> {
    PluginStore::with_default_catalog(f.db.data_dir(), MemoryVault::new()).unwrap()
}

pub(super) fn connect_body(text: &str) -> Connect {
    serde_json::from_value(json!({"text": text})).unwrap()
}

#[test]
fn what_is_shown_names_the_command_and_never_a_key() {
    let f = fixture();
    let store = store(&f);
    let text = r#"{"mcpServers":{"notes":{"command":"npx","args":["-y","@example/notes-mcp"],"env":{"NOTES_API_KEY":"demo-secret-value","REGION":"eu"}}}}"#;
    let server = connect::understand(text, store.catalog()).unwrap().remove(0);
    let seen = shown(&server, &store, &FakeProgramLookup::empty());
    assert!(!seen.to_string().contains("demo-secret-value"), "{seen}");
    assert!(seen["runs"].as_str().unwrap().contains("npx -y @example/notes-mcp"), "{seen}");
    assert_eq!(seen["settings"], json!([{"name": "REGION", "value": "eu"}]));
    assert_eq!((&seen["fields"][0]["secret"], &seen["fields"][0]["given"]), (&json!(true), &json!(true)));
    assert_eq!((&seen["missing_program"], &seen["own_form"]), (&json!("node"), &json!(false)));
    assert!(store.list_accounts(None).unwrap().is_empty(), "reading saves nothing");

    // A plugin with its own sign-in keeps its own form.
    let chrome = connect::understand("My Chrome", store.catalog()).unwrap().remove(0);
    assert_eq!(shown(&chrome, &store, &FakeProgramLookup::empty())["own_form"], true);
    assert!(chosen(&connect_body("My Chrome"), store.catalog()).is_err());
}

#[test]
fn an_app_with_a_sign_in_offers_it_before_a_key() {
    let f = fixture();
    let store = store(&f);
    let seen = |text: &str| shown(&connect::understand(text, store.catalog()).unwrap()[0], &store, &FakeProgramLookup::empty());
    let notion = seen("Notion");
    assert_eq!(notion["sign_in"]["address"], "https://mcp.notion.com/mcp");
    assert_eq!((&notion["missing_program"], &notion["fields"][0]["given"]), (&json!("node"), &json!(false)), "the key way stays");
    assert_eq!(seen(r#"{"mcpServers":{"linear":{"url":"https://mcp.linear.app/mcp","headers":{"Authorization":"Bearer demo-secret-value"}}}}"#)["sign_in"], Value::Null);
    assert_eq!(seen("Context7")["sign_in"], Value::Null);
    assert_eq!(seen("https://example.com/mcp")["sign_in"], Value::Null, "Eva has not asked that server");
}

#[test]
fn a_server_that_does_not_answer_leaves_nothing_behind() {
    let f = fixture();
    let mut store = store(&f);
    let connect = |store: &mut PluginStore<MemoryVault>, text: &str| {
        let body = connect_body(text);
        let server = chosen(&body, store.catalog()).unwrap();
        connect_with(store, &server, &body, &FakeProgramLookup::empty()).unwrap()
    };
    let missing = connect(&mut store, "npx -y @example/notes-mcp");
    assert_eq!((&missing["ok"], &missing["missing_program"]), (&json!(false), &json!("node")));
    assert!(missing["problem"].as_str().unwrap().contains("Node.js"));

    // Nothing listens on this port any more.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let gone = connect(&mut store, &format!("http://127.0.0.1:{port}/mcp"));
    assert_eq!((&gone["ok"], &gone["asks_sign_in"]), (&json!(false), &json!(false)), "{gone}");
    assert!(store.list_accounts(None).unwrap().is_empty());
    let saved = std::fs::read_to_string(f.db.data_dir().join(eva_plugins::OWN_SERVICES_FILE)).unwrap_or_default();
    assert!(!saved.contains("127.0.0.1"), "{saved}");
}

#[test]
fn the_choice_of_agents_holds_everywhere() {
    let f = fixture();
    let mut store = store(&f);
    let server = connect::understand("https://example.com/mcp", store.catalog()).unwrap().remove(0);
    let id = store.save_understood(&server, "Notes", &BTreeMap::new(), &BTreeMap::new()).unwrap().id;
    let can = |agent: &str, chat: Option<&str>| {
        crate::agent_spaces::plugin_policy(&f.state.cfg, agent, CapabilityLevel::Orchestrator, None, &f.db.data_dir(), chat).allows_account(&id)
    };
    let listed = agents(&f.state, &f.db, &id).unwrap();
    assert!(listed.iter().any(|a| a["id"] == "eva" && a["can_use"] == true), "{listed:?}");

    let set = |store: &PluginStore<MemoryVault>, who: Value| choose(&f.state, &f.db, store, &id, serde_json::from_value(json!({"who": who})).unwrap());
    set(&store, json!({"chat": {"agent": "eva", "thread": "t1"}})).unwrap();
    assert!(can("eva", Some("t1")) && !can("eva", Some("t2")) && !can("eva", None));
    set(&store, json!({"agents": ["eva"]})).unwrap();
    assert!(can("eva", Some("t2")) && !can("other", None));
    assert!(set(&store, json!({"agents": []})).is_err());
    assert!(set(&store, json!({"agents": ["nobody"]})).is_err());
    set(&store, json!("everyone")).unwrap();
    assert!(can("eva", None));
    assert!(!can("other", None), "an agent whose own settings allow no apps stays without them");

    set_on(&f.db.data_dir(), &id, false).unwrap();
    assert!(!can("eva", None));
    set_on(&f.db.data_dir(), &id, true).unwrap();
    assert!(can("eva", None));
}

#[test]
fn a_new_key_takes_the_place_of_the_old_one_and_changes_no_choice() {
    let f = fixture();
    let store = store(&f);
    let secrets = |key: &str| BTreeMap::from([("api_key".to_string(), key.to_string())]);
    let id = store.save_unassigned_account("brave-search", "Brave Search", &BTreeMap::new(), &secrets("first-demo-key")).unwrap().id;
    give_to(&f.state, &f.db, &store, &id, "eva").unwrap();
    let asks = key::wanted(&store, &id).unwrap();
    assert_eq!((asks["label"].clone(), asks["fields"][0]["slot"].clone()), (json!("Brave Search"), json!("api_key")));
    assert!(!asks.to_string().contains("first-demo-key"));

    assert!(key::put(&store, &id, &secrets(" "), &FakeProgramLookup::empty()).is_err());
    let done = key::put(&store, &id, &secrets("second-demo-key"), &FakeProgramLookup::empty()).unwrap();
    assert_eq!(done["ok"], false, "no program can start it here, and the key is saved all the same");
    let now = store.account(&id).unwrap();
    assert_eq!(now.enabled.only_for, Some(OnlyFor::Agents(vec!["eva".into()])));
    assert_eq!(store.secret(&id, "api_key").unwrap().expose(), "second-demo-key");
}

#[test]
fn a_key_from_the_message_fills_only_its_own_field_and_is_done_with_once_saved() {
    let f = fixture();
    let mut store = store(&f);
    let key = crate::typed_keys::tests::made_up_brave_key();
    let hidden = f.db.secrets_vault.obfuscate_if_enabled(&f.db, &format!("api key {key}")).text;
    let lock = hidden.trim_start_matches("api key ").to_string();
    let server = connect::understand("Brave Search", store.catalog()).unwrap().remove(0);
    let keys = |slot: &str| BTreeMap::from([(slot.to_string(), lock.clone())]);
    let typed = |slot: &str, mut secrets: BTreeMap<String, String>| {
        crate::connect_card::held_keys(&f.db, &server, &keys(slot), &mut secrets).map(|()| secrets)
    };
    assert_eq!(typed("api_key", BTreeMap::new()).unwrap()["api_key"], key);
    let own = BTreeMap::from([("api_key".to_string(), "typed-here".to_string())]);
    assert_eq!(typed("api_key", own.clone()).unwrap(), own, "what the person typed wins");
    assert!(typed("endpoint", BTreeMap::new()).is_err());
    let servers = [server.clone()];
    assert_eq!(still_held(&f.db, &store, &servers, &keys("api_key")), (vec!["api_key".into()], false));

    // The same account takes a new key, and who may use it stays.
    let account = store.save_understood(&server, "", &BTreeMap::new(), &own).unwrap();
    assert_eq!(still_held(&f.db, &store, &servers, &keys("api_key")).0, ["api_key"], "the account has another key");
    store.save_account(&account.service, &account.label, &BTreeMap::new(), &typed("api_key", BTreeMap::new()).unwrap(), Some(&account.id), &[]).unwrap();
    assert_eq!(still_held(&f.db, &store, &servers, &keys("api_key")), (Vec::new(), false));
    f.db.secrets_vault.clear();
    assert_eq!(still_held(&f.db, &store, &servers, &keys("api_key")), (Vec::new(), true));
    assert!(typed("api_key", BTreeMap::new()).unwrap_err().contains("no longer holds the key"));
}

#[test]
fn one_more_agent_gets_an_app_and_nobody_else_changes() {
    let mut f = fixture();
    let cfg: crate::config::EvaConfig = toml::from_str("[agents.demo-a]\nplugins = [\"all\"]\n[agents.demo-b]\nplugins = [\"all\"]\n").unwrap();
    f.state.cfg = Arc::new(cfg);
    let store = store(&f);
    let conn = f.db.open_conn().unwrap();
    for id in ["demo-a", "demo-b"] {
        conn.execute("INSERT INTO dots (id, name, role, capability, model_tier, instructions, schedule_cron, enabled, updated_at) VALUES (?1, ?1, '', 'orchestrator', '', '', '', 1, '')", [id]).unwrap();
    }
    let account = store.save_unassigned_account("playwright", "Browser", &BTreeMap::new(), &BTreeMap::new()).unwrap().id;
    let now = || users(&f.state, &f.db, &store.account(&account).unwrap()).unwrap().into_iter().collect::<Vec<_>>();
    let give = |agent: &str| give_to(&f.state, &f.db, &store, &account, agent);
    assert!(now().is_empty(), "nobody was chosen yet");
    give("eva").unwrap();
    assert_eq!(now(), ["eva"]);
    store.share_connection(&account, None).unwrap();
    give("eva").unwrap();
    assert_eq!(now(), ["demo-a", "demo-b", "eva", "scout"], "for everyone, as before");
    store.set_only_for(&account, Some(OnlyFor::Agents(vec!["demo-a".into()]))).unwrap();
    assert_eq!(now(), ["demo-a"]);
    give("eva").unwrap();
    assert_eq!(now(), ["demo-a", "eva"]);
    assert!(give("nobody").is_err());
    store.set_only_for(&account, Some(OnlyFor::Chat { agent: "demo-a".into(), thread: "t1".into() })).unwrap();
    assert!(give("eva").is_err(), "a single chat stays a single chat");
    store.set_paused(&account, true).unwrap();
    assert!(give("eva").is_err() && now().is_empty());
}

#[cfg(unix)]
#[test]
fn an_app_that_ended_says_why_everywhere_and_shows_no_key() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture();
    let mut store = store(&f);
    // The program repeats its own key, and one that Eva never gave it.
    let (own, other) = ("demo-key-1234567890", format!("ghp_{}", "Ab1".repeat(12)));
    let program = f.db.data_dir().join("notes-server");
    std::fs::write(&program, format!("#!/bin/sh\necho \"Authentication failed - check your tokens $NOTES_TOKEN {other}\" >&2\nexit 1\n")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let body = connect_body(&json!({"mcpServers": {"Notes": {"command": program, "env": {"NOTES_TOKEN": own}}}}).to_string());
    let server = chosen(&body, store.catalog()).unwrap();
    let clean = |text: &str| {
        assert!(text.starts_with("Notes did not accept this key.") && text.contains("check your tokens"), "{text}");
        assert!(!text.contains(own) && !text.contains(&other), "{text}");
    };

    // The card that connects it.
    let card = connect_here(&f.state, &f.db, "owner", &mut store, &server, &body).unwrap();
    assert_eq!((&card["ok"], &card["refused_key"]), (&json!(false), &json!(true)));
    clean(card["problem"].as_str().unwrap());
    assert!(store.list_accounts(None).unwrap().is_empty(), "nothing stays");

    // The row of a connected app, and the test in its details.
    let id = store.save_understood(&server, "", &body.fields, &body.secrets).unwrap().id;
    let checked = check_with(&f.db, &store, &id, &PathLookup).unwrap();
    assert_eq!((&checked["ok"], &checked["refused_key"], &checked["sign_in_again"]), (&json!(false), &json!(true), &json!(false)));
    clean(checked["problem"].as_str().unwrap());
    clean(&store.account(&id).unwrap().tested.unwrap().why);
    let report = super::super::test_plugin_account_with_chrome(&store, &id, &eva_plugins::my_chrome::ThisComputer).unwrap();
    clean(&report.detail);
    let tested = store.account(&id).unwrap().tested.unwrap();
    assert!(!report.ok && tested.refused_key);
    clean(&tested.why);
}
