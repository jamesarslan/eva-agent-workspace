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
