//! What the chats of other programs get of an account: only what runs without a question.

use eva_plugins::{Harness, MemoryVault, PluginStore, Program};
use serde_json::{json, Value};
use tempfile::TempDir;

fn fixture() -> (TempDir, PluginStore<MemoryVault>, String) {
    let dir = tempfile::tempdir().unwrap();
    let store = PluginStore::with_default_catalog(dir.path(), MemoryVault::new()).unwrap();
    let id = store.save_unassigned_account("playwright", "Demo", &Default::default(), &Default::default()).unwrap().id;
    (dir, store, id)
}

fn has(store: &PluginStore<MemoryVault>, id: &str, program: Program) -> Vec<String> {
    store.account(id).unwrap().enabled.program_tools(program).to_vec()
}

#[test]
fn a_program_gets_what_runs_alone_with_names_it_can_take() {
    let (_dir, store, id) = fixture();
    for harness in [Harness::Codex, Harness::Claude] {
        store.set_enabled(&id, Some(harness), None, true, false).unwrap();
    }
    let long = "a".repeat(38);
    store.set_allowed_tools(&id, &["-snapshot", "read.page", "read_page", "read*", &long]).unwrap();
    assert!(store.codex_chat_accounts().unwrap().is_empty(), "nothing goes there before the person says so");
    for program in Program::ALL {
        store.set_program(&id, program, true).unwrap();
    }
    assert_eq!(has(&store, &id, Program::Codex), ["-snapshot", "read_page"]);
    assert_eq!(has(&store, &id, Program::Claude), ["-snapshot", "read_page"]);
    assert_eq!(has(&store, &id, Program::Omp), ["-snapshot", long.as_str(), "read.page", "read_page"]);
    assert!(!has(&store, &id, Program::Pi).contains(&"read*".to_string()));
    assert!(store.codex_chat_accounts().unwrap()[0].allows_chat_project(None));

    // One program off leaves the others alone, and a tool that asks again leaves them all.
    store.set_program(&id, Program::Omp, false).unwrap();
    store.disallow_tool(&id, "read_page").unwrap();
    assert!(has(&store, &id, Program::Omp).is_empty());
    assert_eq!(has(&store, &id, Program::Codex), ["-snapshot"]);
    store.set_allowed_tools(&id, &[]).unwrap();
    assert!(store.claude_chat_accounts().unwrap().is_empty());
}

#[test]
fn an_older_choice_of_some_tools_only_shrinks() {
    let (_dir, store, id) = fixture();
    store.set_allowed_tools(&id, &["click", "read"]).unwrap();
    store.set_codex_chat_tools(&id, &["read".into()]).unwrap();
    store.allow_tool(&id, "hover").unwrap();
    assert_eq!(has(&store, &id, Program::Codex), ["read"]);
    store.disallow_tool(&id, "read").unwrap();
    store.allow_tool(&id, "read").unwrap();
    assert!(has(&store, &id, Program::Codex).is_empty(), "it does not come back by itself");
    assert!(store.set_codex_chat_tools(&id, &["other".into()]).is_err(), "only what runs without a question");
}

#[test]
fn scoped_chat_revokes_on_scope_widening_without_changing_other_engines() {
    let (first, store, id) = fixture();
    let second = tempfile::tempdir().unwrap();
    store.allow_tool(&id, "read").unwrap();
    store.set_program(&id, Program::Omp, true).unwrap();
    let share = || {
        store.set_program(&id, Program::Codex, true).unwrap();
        store.set_program(&id, Program::Claude, true).unwrap();
    };
    let revoked = || {
        // Another choice for a tool does not bring them back either.
        store.disallow_tool(&id, "click").unwrap();
        assert!(store.codex_chat_accounts().unwrap().is_empty());
        assert!(store.claude_chat_accounts().unwrap().is_empty());
        assert_eq!(store.omp_chat_accounts().unwrap().len(), 1);
    };
    let first = first.path().canonicalize().unwrap();
    share();
    store.toggle_project(&id, &first, true).unwrap();
    let row = store.codex_chat_accounts().unwrap().pop().unwrap();
    assert!(!row.allows_chat_project(None));
    assert!(row.allows_chat_project(Some(&first)));
    assert!(!row.allows_chat_project(Some(second.path())));
    store.set_enabled(&id, None, Some(second.path()), true, false).unwrap();
    revoked();
    share();
    store.set_enabled(&id, None, Some(second.path()), false, false).unwrap();
    assert_eq!(store.claude_chat_accounts().unwrap().len(), 1);
    store.toggle_project(&id, &first, false).unwrap();
    revoked();
    share();
    store.set_read_only(&id, !row.read_only).unwrap();
    assert!(store.codex_chat_accounts().unwrap().is_empty());
    assert!(store.claude_chat_accounts().unwrap().is_empty());
}

#[test]
fn scoped_chat_ignores_damaged_grants_and_project_maps() {
    let (_dir, store, id) = fixture();
    store.allow_tool(&id, "read").unwrap();
    store.set_claude_chat_tools(&id, &["read".into()]).unwrap();
    let path = store.store_path();
    let mut file: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for projects in [json!({"old":false}), json!(null), json!([])] {
        file["accounts"][&id]["enabled"]["projects"] = projects;
        std::fs::write(&path, file.to_string()).unwrap();
        assert!(store.claude_chat_accounts().unwrap().is_empty());
    }
    file["accounts"][&id]["enabled"]["projects"] = json!({});
    for malformed in [json!([" read"]), json!(["read", "read"]), json!(["read", null]), json!(["read", "new"])] {
        file["accounts"][&id]["enabled"]["codex_chat_tools"] = malformed;
        std::fs::write(&path, file.to_string()).unwrap();
        assert!(store.codex_chat_accounts().unwrap().is_empty());
        assert_eq!(store.claude_chat_accounts().unwrap().len(), 1);
    }
}
