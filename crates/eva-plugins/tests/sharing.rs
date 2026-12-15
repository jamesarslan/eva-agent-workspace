use eva_plugins::{ErrorKind, Harness, MemoryVault, PluginStore, ToolSharing};
use tempfile::TempDir;

fn fixture() -> (TempDir, PluginStore<MemoryVault>, String) {
    let dir = tempfile::tempdir().unwrap();
    let store = PluginStore::with_default_catalog(dir.path(), MemoryVault::new()).unwrap();
    let id = store
        .save_unassigned_account(
            "playwright",
            "Demo",
            &Default::default(),
            &Default::default(),
        )
        .unwrap()
        .id;
    (dir, store, id)
}

fn names(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn grants(base: &[&str], omp: &[&str], pi: &[&str]) -> ToolSharing {
    ToolSharing {
        allowed_tools: names(base),
        omp_chat_tools: names(omp),
        pi_chat_tools: names(pi),
        ..ToolSharing::default()
    }
}

#[test]
fn plugin_sharing_batch_preserves_hidden_and_separate_grants() {
    let (dir, store, id) = fixture();
    let empty = ToolSharing::default();
    let initial = grants(&["old", "hidden"], &["hidden"], &["old"]);
    store
        .set_enabled(&id, Some(Harness::Codex), Some(dir.path()), true, false)
        .unwrap();
    store
        .set_tool_sharing(&id, empty, initial.clone(), || {
            Some(names(&["old", "hidden"]))
        })
        .unwrap();
    let before = store.account(&id).unwrap();
    let next = grants(
        &["old", "inspect", "hidden", "open", "scroll"],
        &["inspect", "hidden"],
        &["old", "scroll"],
    );
    store
        .set_tool_sharing(&id, initial, next.clone(), || {
            Some(names(&["inspect", "open", "scroll"]))
        })
        .unwrap();
    let saved = store.account(&id).unwrap();
    assert_eq!(
        saved.allowed_tools,
        ["hidden", "inspect", "old", "open", "scroll"]
    );
    assert_eq!(saved.enabled.omp_chat_tools, ["hidden", "inspect"]);
    assert_eq!(saved.enabled.pi_chat_tools, ["old", "scroll"]);
    assert_eq!(saved.enabled.harnesses, before.enabled.harnesses);
    assert_eq!(saved.enabled.projects, before.enabled.projects);
    assert_eq!(saved.enabled.eva, Some(false));

    let mut hidden_added = next.clone();
    hidden_added.pi_chat_tools.push("hidden".into());
    let error = store
        .set_tool_sharing(&id, next.clone(), hidden_added, || Some(names(&["scroll"])))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict);
    assert_eq!(store.account(&id).unwrap(), saved);
    store
        .set_tool_sharing(&id, next, ToolSharing::default(), || {
            panic!("offline revoke")
        })
        .unwrap();
    assert!(store.allowed_tools(&id).unwrap().is_empty());
    assert!(store.omp_chat_accounts().unwrap().is_empty());
    assert!(store.pi_chat_accounts().unwrap().is_empty());
}

#[test]
fn plugin_sharing_batch_validates_exact_names_before_discovery() {
    let (_dir, store, id) = fixture();
    let before = std::fs::read(store.store_path()).unwrap();
    for invalid in [
        grants(&["*"], &[], &[]),
        grants(&["read*"], &["read*"], &[]),
        grants(&[" read"], &[], &[]),
        grants(&["read", "read"], &[], &[]),
        grants(&["read"], &["write"], &[]),
        grants(&["read"], &[], &["write"]),
        grants(&["open/file"], &[], &["open/file"]),
        grants(
            &["read.file", "read-file"],
            &[],
            &["read.file", "read-file"],
        ),
    ] {
        let e = store
            .set_tool_sharing(&id, ToolSharing::default(), invalid, || {
                panic!("invalid input")
            })
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Validation);
    }
    for listing in [
        None,
        Some(names(&["other"])),
        Some(names(&["read", "read"])),
    ] {
        let e = store
            .set_tool_sharing(
                &id,
                ToolSharing::default(),
                grants(&["read"], &[], &[]),
                || listing,
            )
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Conflict);
    }
    assert_eq!(std::fs::read(store.store_path()).unwrap(), before);
}

#[test]
fn plugin_sharing_batch_rechecks_competing_writes() {
    let (dir, store, id) = fixture();
    let other = PluginStore::with_default_catalog(dir.path(), MemoryVault::new()).unwrap();
    store.allow_tool(&id, "read").unwrap();
    store.set_omp_chat_tools(&id, &names(&["read"])).unwrap();
    let old = grants(&["read"], &["read"], &[]);
    let next = grants(&["read"], &["read"], &["read"]);
    let e = store
        .set_tool_sharing(&id, old.clone(), next.clone(), || {
            other.set_omp_chat_tools(&id, &[]).unwrap();
            Some(names(&["read"]))
        })
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Conflict);
    let stale = store
        .set_tool_sharing(&id, old, next, || panic!("stale tab"))
        .unwrap_err();
    assert_eq!(stale.kind(), ErrorKind::Conflict);
    assert!(other.omp_chat_accounts().unwrap().is_empty());
    assert!(other.pi_chat_accounts().unwrap().is_empty());

    // Both tabs finish discovery against the same starting permissions.
    let ready = std::sync::Barrier::new(2);
    let save = |target: &PluginStore<MemoryVault>, omp: bool| {
        let shared = if omp {
            grants(&["read"], &["read"], &[])
        } else {
            grants(&["read"], &[], &["read"])
        };
        target.set_tool_sharing(&id, grants(&["read"], &[], &[]), shared, || {
            ready.wait();
            Some(names(&["read"]))
        })
    };
    let (a, b) = std::thread::scope(|s| {
        let t = s.spawn(|| save(&other, false));
        (save(&store, true), t.join().unwrap())
    });
    assert_ne!(a.is_ok(), b.is_ok());
    assert_eq!(a.err().or(b.err()).unwrap().kind(), ErrorKind::Conflict);
    let account = store.account(&id).unwrap();
    assert_ne!(
        account.enabled.omp_chat_tools.is_empty(),
        account.enabled.pi_chat_tools.is_empty()
    );
}

#[test]
fn scoped_chat_sharing_is_literal_independent_and_compare_and_set() {
    let (dir, store, id) = fixture();
    for harness in [Harness::Codex, Harness::Claude] {
        store
            .set_enabled(&id, Some(harness), None, true, false)
            .unwrap();
    }
    let empty = ToolSharing {
        codex_chat_tools: Some(vec![]),
        claude_chat_tools: Some(vec![]),
        enabled_projects: Some(vec![]),
        ..Default::default()
    };
    let next = ToolSharing {
        codex_chat_tools: Some(names(&["-snapshot"])),
        claude_chat_tools: Some(names(&["read_page"])),
        ..grants(&["-snapshot", "read_page"], &[], &[])
    };
    assert!(store.codex_chat_accounts().unwrap().is_empty());
    assert!(store.claude_chat_accounts().unwrap().is_empty());
    for name in [
        "read.page",
        "read__page",
        "read*",
        "bad name",
        &"a".repeat(38),
    ] {
        let mut bad = next.clone();
        bad.codex_chat_tools = Some(names(&[name]));
        assert!(store
            .set_tool_sharing(&id, empty.clone(), bad, || panic!("invalid"))
            .is_err());
    }
    let mut stale = empty.clone();
    stale.enabled_projects = Some(vec![dir.path().to_string_lossy().into_owned()]);
    for old in [
        stale,
        ToolSharing {
            enabled_projects: None,
            ..empty.clone()
        },
    ] {
        let err = store
            .set_tool_sharing(&id, old, next.clone(), || panic!("stale"))
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Conflict);
    }
    store
        .set_tool_sharing(&id, empty.clone(), next.clone(), || {
            Some(next.allowed_tools.clone())
        })
        .unwrap();
    let codex = store.codex_chat_accounts().unwrap().pop().unwrap();
    assert_eq!(codex.enabled.codex_chat_tools, ["-snapshot"]);
    assert_eq!(codex.enabled.claude_chat_tools, ["read_page"]);
    assert!(codex.allows_chat_project(None));
    let old = grants(&["-snapshot", "read_page"], &[], &[]);
    store
        .set_tool_sharing(&id, old.clone(), old, || panic!("legacy"))
        .unwrap();
    assert_eq!(store.claude_chat_accounts().unwrap(), [codex]);
    assert!(store
        .set_tool_sharing(&id, empty, next, || panic!("stale"))
        .is_err());
    store.disallow_tool(&id, "-snapshot").unwrap();
    assert!(store.codex_chat_accounts().unwrap().is_empty());
    assert_eq!(store.claude_chat_accounts().unwrap().len(), 1);
    store.set_allowed_tools(&id, &[]).unwrap();
    assert!(store.claude_chat_accounts().unwrap().is_empty());
}

#[test]
fn scoped_chat_revokes_on_scope_widening_without_changing_other_engines() {
    let (first, store, id) = fixture();
    let second = tempfile::tempdir().unwrap();
    let names = names(&["read"]);
    store.allow_tool(&id, "read").unwrap();
    store.set_omp_chat_tools(&id, &names).unwrap();
    let share = || {
        store.set_codex_chat_tools(&id, &names).unwrap();
        store.set_claude_chat_tools(&id, &names).unwrap();
    };
    let revoked = || {
        assert!(store.codex_chat_accounts().unwrap().is_empty());
        assert!(store.claude_chat_accounts().unwrap().is_empty());
        assert_eq!(store.omp_chat_accounts().unwrap().len(), 1);
    };
    share();
    store
        .toggle_project(&id, &first.path().canonicalize().unwrap(), true)
        .unwrap();
    let row = store.codex_chat_accounts().unwrap().pop().unwrap();
    assert!(!row.allows_chat_project(None));
    assert!(row.allows_chat_project(Some(&first.path().canonicalize().unwrap())));
    assert!(!row.allows_chat_project(Some(second.path())));
    store
        .set_enabled(&id, None, Some(second.path()), true, false)
        .unwrap();
    revoked();
    share();
    store
        .set_enabled(&id, None, Some(second.path()), false, false)
        .unwrap();
    assert_eq!(store.claude_chat_accounts().unwrap().len(), 1);
    store
        .toggle_project(&id, &first.path().canonicalize().unwrap(), false)
        .unwrap();
    revoked();
    share();
    store.set_read_only(&id, !row.read_only).unwrap();
    assert!(store.codex_chat_accounts().unwrap().is_empty());
    assert!(store.claude_chat_accounts().unwrap().is_empty());
}

#[test]
fn scoped_chat_ignores_damaged_grants_and_project_maps() {
    use serde_json::{json, Value};
    let (_dir, store, id) = fixture();
    store.allow_tool(&id, "read").unwrap();
    store.set_claude_chat_tools(&id, &names(&["read"])).unwrap();
    let path = store.store_path();
    let mut file: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for projects in [json!({"old":false}), json!(null), json!([])] {
        file["accounts"][&id]["enabled"]["projects"] = projects;
        std::fs::write(&path, file.to_string()).unwrap();
        assert!(store.claude_chat_accounts().unwrap().is_empty());
    }
    file["accounts"][&id]["enabled"]["projects"] = json!({});
    for malformed in [
        json!([" read"]),
        json!(["read", "read"]),
        json!(["read", null]),
        json!(["read", "new"]),
    ] {
        file["accounts"][&id]["enabled"]["codex_chat_tools"] = malformed;
        std::fs::write(&path, file.to_string()).unwrap();
        assert!(store.codex_chat_accounts().unwrap().is_empty());
        assert_eq!(store.claude_chat_accounts().unwrap().len(), 1);
    }
}
