//! What Eva 0.24.1 finds in `integrations.json` after somebody went back to it.

use std::collections::BTreeMap;
use std::fs;

use eva_plugins::access::{Access, Own, Rule};
use eva_plugins::known::AccessChange;
use eva_plugins::sort::Group;
use eva_plugins::{AccountEnabled, AccountRecord, Harness, MemoryVault, OnlyFor, PluginStore, Program, TestedInfo};
use serde_json::{json, Map, Value};
use tempfile::TempDir;

type Store = PluginStore<MemoryVault>;

/// The names 0.24.1 knows. Never add one: that version is out, and it drops every other name.
const ACCOUNT: [&str; 14] = [
    "id", "service", "label", "name", "fields", "has", "created", "updated", "enabled", "native_revision",
    "managed_browser", "read_only", "allowed_tools", "tested",
];
const ENABLED: [&str; 8] = [
    "eva", "freehand_chat_only", "omp_chat_tools", "pi_chat_tools", "codex_chat_tools", "claude_chat_tools",
    "harnesses", "projects",
];
/// Later names. Each says less in 0.24.1 than here, or `AccountRecord::enabled_before` closes the
/// app there for it. A new name needs the same thought before it is added.
const LATER_ACCOUNT: [&str; 2] = ["access", "direct_read_only"];
const LATER_ENABLED: [&str; 5] = ["follows", "native_only", "omp_all_folders", "only_for", "paused"];

/// An app that Eva, Claude Code and a project launch may use.
fn fixture() -> (TempDir, Store, String) {
    let dir = tempfile::tempdir().unwrap();
    let store = PluginStore::with_default_catalog(dir.path(), MemoryVault::new()).unwrap();
    let id = store.save_unassigned_account("playwright", "Demo", &Default::default(), &Default::default()).unwrap().id;
    store.set_enabled(&id, Some(Harness::Codex), None, true, false).unwrap();
    store.share_connection(&id, None).unwrap();
    store.set_allowed_tools(&id, &["read_page"]).unwrap();
    store.set_program(&id, Program::Claude, true).unwrap();
    (dir, store, id)
}

fn saved(store: &Store, id: &str) -> Value {
    let file: Value = serde_json::from_slice(&fs::read(store.store_path()).unwrap()).unwrap();
    file["accounts"][id].clone()
}

fn known(value: &Value, names: &[&str]) -> Map<String, Value> {
    value.as_object().unwrap().clone().into_iter().filter(|(name, _)| names.contains(&name.as_str())).collect()
}

/// 0.24.1 saves the file: it writes what it knows and nothing else.
fn saved_by_0_24_1(store: &Store, id: &str) {
    let mut account = known(&saved(store, id), &ACCOUNT);
    account["enabled"] = json!(known(&account["enabled"], &ENABLED));
    fs::write(store.store_path(), json!({"version": 1, "accounts": {id: account}}).to_string()).unwrap();
}

fn closed(enabled: &Value) -> bool {
    enabled["eva"] == json!(false)
        && enabled["freehand_chat_only"] == json!(false)
        && enabled["harnesses"] == json!({})
        && ENABLED.iter().filter(|name| name.ends_with("_chat_tools")).all(|name| enabled[*name].is_null())
}

#[test]
fn an_app_with_a_limit_that_0_24_1_does_not_know_is_closed_there() {
    let off = |group| AccessChange { groups: [(group, Rule::Off)].into(), ..Default::default() };
    let one_tool = AccessChange { tools: [("delete_page".to_string(), Some(Rule::Off))].into(), ..Default::default() };
    type Limit<'a> = (&'a str, Box<dyn Fn(&Store, &str) + 'a>);
    let limits: [Limit; 5] = [
        ("turned off", Box::new(|store, id| store.set_paused(id, true).unwrap())),
        ("one agent", Box::new(|store, id| store.set_only_for(id, Some(OnlyFor::Agents(vec!["demo".into()]))).unwrap())),
        ("one chat", Box::new(|store, id| {
            store.set_only_for(id, Some(OnlyFor::Chat { agent: "eva".into(), thread: "t1".into() })).unwrap();
        })),
        ("a row on Off", Box::new(|store, id| drop(store.change_access(id, &off(Group::Danger)).unwrap()))),
        ("a tool on Off", Box::new(|store, id| drop(store.change_access(id, &one_tool).unwrap()))),
    ];
    for (name, limit) in limits {
        let (_dir, store, id) = fixture();
        assert!(!closed(&saved(&store, &id)["enabled"]), "open before");
        limit(&store, &id);
        assert_eq!(store.account(&id).unwrap().enabled.eva, Some(true), "{name}: nothing is lost here");
        assert!(closed(&saved(&store, &id)["enabled"]), "{name}: {}", saved(&store, &id));

        // Saved there and opened here again: closed until somebody opens it, never open to more.
        saved_by_0_24_1(&store, &id);
        let back = store.account(&id).unwrap().enabled;
        assert_eq!(back, AccountEnabled { eva: Some(false), ..Default::default() }, "{name}");
    }
}

#[test]
fn an_app_that_a_test_version_left_open_is_closed_once() {
    let (_dir, store, id) = fixture();
    store.set_paused(&id, true).unwrap();
    let mut file: Value = serde_json::from_slice(&fs::read(store.store_path()).unwrap()).unwrap();
    let account = &mut file["accounts"][&id];
    account["enabled"] = account["enabled_now"].take();
    account.as_object_mut().unwrap().remove("enabled_now");
    fs::write(store.store_path(), file.to_string()).unwrap();
    let before = store.account(&id).unwrap();
    store.close_for_older_versions().unwrap();
    assert!(closed(&saved(&store, &id)["enabled"]));
    assert_eq!(store.account(&id).unwrap().enabled, before.enabled);
    // Nothing to do the second time: the file is not touched.
    let text = format!("{}\n", fs::read_to_string(store.store_path()).unwrap());
    fs::write(store.store_path(), &text).unwrap();
    store.close_for_older_versions().unwrap();
    assert_eq!(fs::read_to_string(store.store_path()).unwrap(), text);
}

#[test]
fn an_app_without_such_a_limit_is_the_same_in_0_24_1() {
    let (_dir, store, id) = fixture();
    let account = saved(&store, &id);
    assert!(account["enabled_now"].is_null());
    assert_eq!(account["enabled"]["eva"], json!(true));
    assert_eq!(account["enabled"]["harnesses"], json!({"codex": true}));
    assert_eq!(account["allowed_tools"], json!(["read_page"]));
    // The limit goes away again, and with it the second list.
    store.set_paused(&id, true).unwrap();
    store.set_paused(&id, false).unwrap();
    assert_eq!(saved(&store, &id)["enabled"], account["enabled"]);
    assert!(saved(&store, &id)["enabled_now"].is_null());
}

#[test]
fn a_server_that_only_reads_elsewhere_is_not_handed_over_there() {
    let (_dir, store, id) = fixture();
    let mut file: Value = serde_json::from_slice(&fs::read(store.store_path()).unwrap()).unwrap();
    file["accounts"][&id]["direct_read_only"] = json!(true);
    file["accounts"][&id]["access"] = json!(Access::reading());
    fs::write(store.store_path(), file.to_string()).unwrap();
    store.rename_account(&id, "Demo two").unwrap();
    assert_eq!(saved(&store, &id)["enabled"]["harnesses"], json!({}));
    assert_eq!(saved(&store, &id)["enabled"]["eva"], json!(true));
    assert!(store.account(&id).unwrap().enabled.harnesses["codex"]);
}

/// Every field is named and none has the value it starts with, so a new one must be written here
/// before this compiles, and its name then stands in what is saved.
#[test]
fn every_name_that_is_saved_was_thought_through_for_0_24_1() {
    let names = || vec!["read_page".to_string()];
    let yes = || BTreeMap::from([("demo".to_string(), true)]);
    let enabled = AccountEnabled {
        eva: Some(true),
        native_only: true,
        freehand_chat_only: true,
        omp_chat_tools: names(),
        omp_all_folders: true,
        pi_chat_tools: names(),
        codex_chat_tools: names(),
        claude_chat_tools: names(),
        only_for: Some(OnlyFor::Agents(vec!["demo".into()])),
        paused: true,
        follows: Program::ALL.into(),
        harnesses: yes(),
        projects: yes(),
    };
    let account = AccountRecord {
        id: "0123456789abcdef".into(),
        service: "playwright".into(),
        label: "Demo".into(),
        name: "demo".into(),
        fields: BTreeMap::from([("demo".to_string(), "demo".to_string())]),
        has: yes(),
        created: "2026-12-23T08:00:00Z".into(),
        updated: "2026-12-23T08:00:00Z".into(),
        enabled,
        native_revision: Some("0123456789abcdef".into()),
        managed_browser: true,
        read_only: true,
        direct_read_only: true,
        access: Access {
            reads: Rule::Allow,
            changes: Rule::Off,
            danger: Rule::Off,
            tools: BTreeMap::from([("read_page".to_string(), Own::Off)]),
        },
        allowed_tools: names(),
        tested: Some(TestedInfo { at: "demo".into(), ok: true, count: 1, why: "demo".into(), refused_key: true }),
    };
    let account = json!(account);
    let later = |value: &Value, known: &[&str]| -> Vec<String> {
        value.as_object().unwrap().keys().filter(|name| !known.contains(&name.as_str())).cloned().collect()
    };
    assert_eq!(later(&account, &ACCOUNT), LATER_ACCOUNT, "0.24.1 ignores these names of an account");
    assert_eq!(later(&account["enabled"], &ENABLED), LATER_ENABLED, "0.24.1 ignores these names in enabled");
}
