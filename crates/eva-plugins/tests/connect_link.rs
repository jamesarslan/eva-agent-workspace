//! Connecting a server in one step, against a small server on this computer.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};

use eva_plugins::connect::{understand, Trouble, Understood};
use eva_plugins::access::{Access, Rule};
use eva_plugins::known::AccessChange;
use eva_plugins::sort::Group;
use eva_plugins::{is_own_service, FakeProgramLookup, MemoryVault, OnlyFor, PluginStore, Program, OWN_SERVICES_FILE};
use serde_json::{json, Value};

const KEY: &str = "demo-key-1234567890";

/// Answers `initialize` and `tools/list`. With `key`, only to requests that carry it.
fn server(key: Option<&'static str>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || answer(stream, key));
        }
    });
    url
}

fn answer(mut stream: TcpStream, key: Option<&str>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let (mut line, mut length, mut allowed) = (String::new(), 0, key.is_none());
    while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
        let lower = line.to_lowercase();
        if let Some(n) = lower.strip_prefix("content-length:") {
            length = n.trim().parse().unwrap();
        }
        allowed |= key.is_some_and(|k| line.trim_end().ends_with(&format!("Bearer {k}")));
        line.clear();
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let ask: Value = serde_json::from_slice(&body).unwrap_or_default();
    let result = match ask["method"].as_str() {
        Some("initialize") => json!({"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}, "serverInfo": {"name": "demo", "version": "1"}}),
        Some("tools/list") => json!({"tools": [
            {"name": "find_note", "description": "Find a note", "inputSchema": {"type": "object"}, "annotations": {"readOnlyHint": true}},
            {"name": "delete_note", "description": "Delete a note", "inputSchema": {"type": "object"}}]}),
        Some("tools/call") => json!({"isError": true, "content": [{"type": "text", "text": "HTTP 401: invalid api key"}]}),
        _ => json!({}),
    };
    let (status, extra) = if allowed { ("200 OK", "") } else { ("401 Unauthorized", "WWW-Authenticate: Bearer realm=\"demo\"\r\n") };
    let text = json!({"jsonrpc": "2.0", "id": ask["id"], "result": result}).to_string();
    let _ = write!(stream, "HTTP/1.1 {status}\r\n{extra}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
}

fn read(text: &str, store: &PluginStore<MemoryVault>) -> Understood {
    understand(text, store.catalog()).unwrap().remove(0)
}

fn save(store: &mut PluginStore<MemoryVault>, server: &Understood, secrets: &[(&str, &str)]) -> String {
    let secrets = secrets.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    store.save_understood(server, "", &BTreeMap::new(), &secrets).unwrap().id
}

#[test]
fn a_pasted_address_connects_and_nobody_can_use_it_before_a_choice() {
    let home = tempfile::tempdir().unwrap();
    let mut store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
    let url = server(None);
    let pasted = read(&url, &store);
    let id = save(&mut store, &pasted, &[]);
    let account = store.account(&id).unwrap();
    assert!(is_own_service(&account.service) && account.enabled.eva == Some(false) && account.allowed_tools.is_empty());

    let tools = store.check_connection(&id, &FakeProgramLookup::empty()).unwrap();
    assert_eq!(tools.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["find_note", "delete_note"]);
    let account = store.account(&id).unwrap();
    assert!(account.tested.as_ref().is_some_and(|t| t.ok && t.count == 2));
    assert_eq!(store.account(&id).unwrap().enabled.eva, Some(false), "a check gives nobody access");

    // Sharing alone lets no tool run without a question.
    let chat = OnlyFor::Chat { agent: "eva".into(), thread: "t1".into() };
    store.share_connection(&id, Some(chat.clone())).unwrap();
    let account = store.account(&id).unwrap();
    assert!(account.enabled.eva == Some(true) && account.allowed_tools.is_empty() && account.enabled.omp_chat_tools.is_empty());
    assert_eq!(account.enabled.only_for, Some(chat));

    // A pasted server starts with everything on Ask, open to all of Eva's agents.
    let app = store.open_connection(&id).unwrap();
    assert_eq!((app.account.enabled.eva, &app.account.enabled.only_for), (Some(true), &None));
    assert_eq!(app.account.access, Access::default());
    assert_eq!(app.known.tools.iter().map(|t| (t.name.as_str(), t.fresh())).collect::<Vec<_>>(), [("find_note", false), ("delete_note", false)]);
    let reads = AccessChange { groups: BTreeMap::from([(Group::Reads, Rule::Allow)]), ..AccessChange::default() };
    let account = store.change_access(&id, &reads).unwrap().account;
    assert_eq!(account.allowed_tools, ["find_note"], "one press lets the tools that only look run");
    assert!(account.enabled.codex_chat_tools.is_empty(), "no other program gets it by that");

    // Pasting it again shows that it is there. Another address is another server.
    assert_eq!(store.connected_to(&read(&url, &store)).unwrap().len(), 1);
    assert!(store.connected_to(&read("https://example.com/mcp", &store)).unwrap().is_empty());
}

#[test]
fn an_app_of_the_catalogue_starts_reading_alone_and_chrome_waits_for_the_person() {
    let home = tempfile::tempdir().unwrap();
    let store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
    let none = BTreeMap::new();
    let id = store.save_unassigned_account("context7", "Docs", &none, &none).unwrap().id;
    let app = store.open_connection(&id).unwrap();
    assert_eq!((app.account.enabled.eva, app.account.access), (Some(true), Access::reading()));
    let chrome = store.save_unassigned_account("my-chrome", "Mine", &none, &none).unwrap().id;
    let app = store.open_connection(&chrome).unwrap();
    assert_eq!((app.account.enabled.eva, app.account.access), (Some(false), Access::default()));
}

#[test]
fn a_switched_off_account_keeps_its_choices_and_does_not_start() {
    let home = tempfile::tempdir().unwrap();
    let mut store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
    let pasted = read(&server(None), &store);
    let id = save(&mut store, &pasted, &[]);
    store.share_connection(&id, Some(OnlyFor::Agents(vec!["demo".into()]))).unwrap();
    store.allow_tool(&id, "find_note").unwrap();
    store.set_program(&id, Program::Codex, true).unwrap();
    assert_eq!(store.codex_chat_accounts().unwrap().len(), 1);

    store.set_paused(&id, true).unwrap();
    let refused = store.mcp_config(&id, &FakeProgramLookup::empty()).unwrap_err().to_string();
    assert!(refused.contains("is off"), "{refused}");
    assert!(store.codex_chat_accounts().unwrap().is_empty());
    assert!(store.check_connection(&id, &FakeProgramLookup::empty()).is_ok(), "the owner can still test it");

    store.set_paused(&id, false).unwrap();
    let account = store.account(&id).unwrap();
    assert_eq!(account.enabled.only_for, Some(OnlyFor::Agents(vec!["demo".into()])));
    assert_eq!(account.enabled.codex_chat_tools, ["find_note"]);
    assert!(store.mcp_config(&id, &FakeProgramLookup::empty()).is_ok());
}

#[test]
fn a_server_that_wants_a_key_says_so_and_the_key_stays_in_the_vault() {
    let home = tempfile::tempdir().unwrap();
    let mut store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
    let mut wanted = read(&server(Some(KEY)), &store);
    let id = save(&mut store, &wanted, &[]);
    let trouble = store.check_connection(&id, &FakeProgramLookup::empty()).unwrap_err();
    assert!(matches!(&trouble, Trouble::SignIn(said) if said.contains("demo")), "{trouble:?}");
    store.delete_account(&id).unwrap();
    assert!(!std::fs::read_to_string(home.path().join(OWN_SERVICES_FILE)).unwrap_or_default().contains("127.0.0.1"), "nothing stays");

    wanted.ask_for_key();
    let id = save(&mut store, &wanted, &[("access_key", "wrong-key-000000")]);
    let trouble = store.check_connection(&id, &FakeProgramLookup::empty()).unwrap_err();
    assert!(trouble.text(true).contains("did not accept the key"));
    store.delete_account(&id).unwrap();

    let id = save(&mut store, &wanted, &[("access_key", KEY)]);
    assert_eq!(store.check_connection(&id, &FakeProgramLookup::empty()).unwrap().len(), 2);
    for file in std::fs::read_dir(home.path()).unwrap().flatten().filter(|f| f.path().is_file()) {
        assert!(!std::fs::read_to_string(file.path()).unwrap_or_default().contains(KEY), "{:?}", file.path());
    }
}

#[cfg(unix)]
#[test]
fn a_program_that_ends_says_why_and_the_reason_is_kept_without_the_key() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let program = home.path().join("notes-server");
    std::fs::write(&program, "#!/bin/sh\necho \"Authentication failed for $NOTES_TOKEN - check your tokens\" >&2\nexit 1\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
    let pasted = read(&json!({"mcpServers": {"Notes": {"command": program, "env": {"NOTES_TOKEN": KEY}}}}).to_string(), &store);
    let id = save(&mut store, &pasted, &[]);

    let trouble = store.check_connection(&id, &eva_plugins::PathLookup).unwrap_err();
    assert!(trouble.refused_key(true) && !trouble.refused_key(false), "{trouble:?}");
    let said = trouble.text(true);
    assert!(said.starts_with("Notes did not accept this key.") && said.contains("check your tokens"), "{said}");
    assert!(!said.contains(KEY), "{said}");

    // The reason stays with the account until the next test.
    assert_eq!(store.account(&id).unwrap().tested.unwrap().why, "");
    store.record_trouble(&id, &said, true).unwrap();
    let tested = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap().account(&id).unwrap().tested.unwrap();
    assert_eq!((tested.ok, tested.why.as_str(), tested.refused_key), (false, said.as_str(), true));
    store.record_tested(&id, true, 2).unwrap();
    store.record_trouble(&id, "too late", true).unwrap();
    let tested = store.account(&id).unwrap().tested.unwrap();
    assert_eq!((tested.why.as_str(), tested.refused_key), ("", false));
}

#[test]
fn a_server_that_lists_its_tools_with_a_wrong_key_is_found_out_by_its_first_read() {
    let home = tempfile::tempdir().unwrap();
    let open = || PluginStore::with_default_catalog(home.path(), eva_plugins::FileVault::in_dir(home.path())).unwrap();
    let mut store = open();
    let config = json!({"mcpServers": {"Notes": {"url": server(None), "headers": {"Authorization": format!("Bearer {KEY}")}}}});
    let pasted = understand(&config.to_string(), store.catalog()).unwrap().remove(0);
    let id = store.save_understood(&pasted, "", &BTreeMap::new(), &BTreeMap::new()).unwrap().id;
    assert!(store.check_connection(&id, &FakeProgramLookup::empty()).is_ok(), "nothing names a read for this one");

    // The same app with a read that the catalogue names.
    let file = home.path().join(OWN_SERVICES_FILE);
    let mut own: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let entry = own.pointer_mut("/services/0").unwrap();
    entry["key_check"] = json!({"tool": "find_note", "args": {"query": "weather"}});
    std::fs::write(&file, own.to_string()).unwrap();
    let store = open();
    let trouble = store.check_connection(&id, &FakeProgramLookup::empty()).unwrap_err();
    assert_eq!((trouble.text(true).as_str(), trouble.refused_key(true)), ("Notes refused this key. Copy it again, or paste another one.", true));
    assert!(!store.account(&id).unwrap().tested.unwrap().ok);
}

#[test]
fn full_app_access_is_for_new_apps_only_and_respects_browser_limits() {
    use eva_plugins::access::Rule;
    let home = tempfile::tempdir().unwrap();
    let store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
    let none = BTreeMap::new();
    let id = store.save_unassigned_account("context7", "Docs", &none, &none).unwrap().id;
    let app = store.open_new_connection(&id, true).unwrap();
    let access = app.account.access;
    assert_eq!((access.reads, access.changes, access.danger), (Rule::Allow, Rule::Allow, Rule::Allow));
    assert!(store.open_new_connection(&id, true).is_err());
    let chrome = store.save_unassigned_account("my-chrome", "Browser", &none, &none).unwrap().id;
    let app = store.open_new_connection(&chrome, true).unwrap();
    assert_eq!((app.account.enabled.eva, app.account.access), (Some(false), Access::default()));
    for reader in ["gmail-read", "gmail-imap-read", "icloud-read", "slack", "notion-cli"] {
        assert!(!eva_plugins::connect::offers_full_access(reader));
    }
}
