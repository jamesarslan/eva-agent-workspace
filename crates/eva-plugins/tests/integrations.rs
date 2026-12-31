//! Translated tests from `tests/test_integrations.py` (CatalogTest, VaultTest, AccountTest, DeliveryTest, copy_to_project).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use eva_plugins::{
    harnesses, is_headless_vault_error, split_chunks, AccountView, Catalog, ChainedVault,
    ErrorKind, FakeProgramLookup, FileVault, Harness, MemoryVault, PluginStore, RowStatus,
    ServerTemplate, Transport, UnavailableVault, Vault, VaultError, DEFAULT_CATALOG_JSON,
    FILE_VAULT_NAME, VAULT_SERVICE,
};
use serde_json::{json, Value};
use tempfile::TempDir;

fn test_token() -> String {
    format!("hub-token-{}-integration-test-7d1f", "Q".repeat(8))
}

fn long_secret() -> String {
    let mut s = String::from("long-val-");
    for i in 0..5200 {
        s.push((b'A' + ((i * 7) % 26) as u8) as char);
    }
    s.push_str("-end-of-long-secret");
    s
}

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

fn make_store() -> (TempDir, PathBuf, PluginStore<MemoryVault>) {
    let dir = TempDir::new().unwrap();
    let data = dir.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let store = PluginStore::with_default_catalog(&data, MemoryVault::new()).unwrap();
    (dir, data, store)
}

fn make_folder(dir: &TempDir, name: &str) -> PathBuf {
    let p = dir.path().join(name);
    fs::create_dir_all(&p).unwrap();
    fs::canonicalize(&p).unwrap()
}

#[test]
fn an_app_is_named_for_what_it_does_and_not_for_how_it_is_built() {
    let (_temp, _, store) = make_store();
    for entry in store.catalog().entries() {
        let shown = format!("{} {}", entry.label, entry.summary).to_lowercase();
        for word in ["built-in", "script", "rust", "sqlite", "workbench", "eva host", "dead-letter"] {
            let found = shown.split(|c: char| !c.is_alphanumeric() && c != '-').any(|part| part == word);
            assert!(!found && !(word.contains(' ') && shown.contains(word)), "{word}: {shown}");
        }
    }
}

#[test]
fn omp_chat_requires_separate_account_and_tool_permissions() {
    let (_temp, _, store) = make_store();
    let account = store
        .save_unassigned_account("playwright", "Browser", &map(&[]), &map(&[]))
        .unwrap();
    let id = account.id.as_str();
    let initial = store.account(id).unwrap();
    assert_eq!(initial.enabled.eva, Some(false));
    assert!(!initial.enabled.freehand_chat_enabled());
    assert!(initial.enabled.harnesses.is_empty());
    store.set_harness_enabled(id, Harness::Omp, true).unwrap();
    store.allow_tool(id, "inspect_page").unwrap();
    assert!(store.omp_chat_accounts().unwrap().is_empty());
    assert!(store.set_omp_chat_tools(id, &["inspect".into()]).is_err());
    let allowed = vec!["inspect_page".to_owned()];
    store.set_omp_chat_tools(id, &allowed).unwrap();
    store.allow_tool(id, "click").unwrap();
    assert_eq!(store.omp_chat_accounts().unwrap()[0].enabled.omp_chat_tools, allowed);
    store.disallow_tool(id, "inspect_page").unwrap();
    store.allow_tool(id, "inspect_page").unwrap();
    assert!(store.omp_chat_accounts().unwrap().is_empty());
    store.set_omp_chat_tools(id, &allowed).unwrap();
    store.set_allowed_tools(id, &["click"]).unwrap();
    assert!(store.omp_chat_accounts().unwrap().is_empty());
    assert_eq!(store.allowed_tools(id).unwrap(), ["click"]);
    assert!(store.set_omp_chat_tools("playwright", &[]).is_err());
}

#[test]
fn native_pi_tools_never_inherit_project_or_omp_selection() {
    let (_temp, _, store) = make_store();
    let account = store
        .save_unassigned_account("playwright", "Orbit", &map(&[]), &map(&[]))
        .unwrap();
    let id = account.id.as_str();
    store.set_harness_enabled(id, Harness::Pi, true).unwrap();
    store.set_allowed_tools(id, &["inspect", "open", "*", "list.pages", "list-pages"]).unwrap();
    store.set_omp_chat_tools(id, &["open".into()]).unwrap();
    assert!(store.pi_chat_accounts().unwrap().is_empty());
    for rejected in [vec!["*".into()], vec!["unknown".into()], vec!["list.pages".into(), "list-pages".into()]] {
        assert!(store.set_pi_chat_tools(id, &rejected).is_err());
    }
    store.set_pi_chat_tools(id, &["inspect".into(), "inspect".into()]).unwrap();
    let pi = store.pi_chat_accounts().unwrap();
    assert_eq!(pi.len(), 1);
    assert_eq!(pi[0].enabled.pi_chat_tools, ["inspect"]);
    assert_eq!(pi[0].enabled.omp_chat_tools, ["open"]);
    store.disallow_tool(id, "inspect").unwrap();
    store.allow_tool(id, "inspect").unwrap();
    assert!(store.pi_chat_accounts().unwrap().is_empty());
    assert_eq!(store.omp_chat_accounts().unwrap().len(), 1);
    store.set_pi_chat_tools(id, &["inspect".into()]).unwrap();
    store.set_allowed_tools(id, &["open"]).unwrap();
    assert!(store.pi_chat_accounts().unwrap().is_empty());
    assert_eq!(store.omp_chat_accounts().unwrap().len(), 1);
}

#[test]
fn omp_chat_does_not_transfer_a_grant_to_another_identity() {
    let (_temp, _, store) = make_store();
    let account = save_github(&store, "Demo", &test_token());
    let id = account.id.as_str();
    store.allow_tool(id, "list_issues").unwrap();
    store.set_omp_chat_tools(id, &["list_issues".into()]).unwrap();
    store.set_pi_chat_tools(id, &["list_issues".into()]).unwrap();
    store.rename_account(id, "Demo renamed").unwrap();
    assert_eq!(store.omp_chat_accounts().unwrap().len(), 1);
    assert_eq!(store.pi_chat_accounts().unwrap().len(), 1);
    store.save_account("github", "Demo renamed", &map(&[]), &map(&[("token", "new-value")]), Some(id), &[]).unwrap();
    assert!(store.omp_chat_accounts().unwrap().is_empty());
    assert!(store.pi_chat_accounts().unwrap().is_empty());
}

fn save_github(store: &PluginStore<MemoryVault>, label: &str, token: &str) -> AccountView {
    store
        .save_account("github", label, &map(&[]), &map(&[("token", token)]), None, &[])
        .unwrap()
}

fn save_gitlab(store: &PluginStore<MemoryVault>, label: &str, token: &str) -> AccountView {
    store
        .save_account(
            "gitlab",
            label,
            &map(&[("api_url", "https://gitlab.com/api/v4")]),
            &map(&[("token", token)]),
            None,
            &[],
        )
        .unwrap()
}

fn demo_entry_json() -> Value {
    json!({
        "id": "demo",
        "label": "Demo service",
        "category": "test",
        "publisher": "Tests",
        "summary": "A local stdio server used by the tests.",
        "transport": "stdio",
        "auth": "token",
        "server": {
            "command": "npx",
            "args": ["-y", "demo-pkg@1.0.0"],
            "env": {"DEMO_TOKEN": "{token}", "DEMO_SCENARIO": "{scenario}", "DEMO_MODE": "write"}
        },
        "fields": [
            {"slot": "scenario", "label": "Scenario", "secret": false, "required": true, "kind": "text",
             "default": "ok", "help": "How the demo server behaves.", "placeholder": "ok"},
            {"slot": "token", "label": "Demo token", "secret": true, "required": true, "kind": "text",
             "help": "Any value.", "placeholder": ""}
        ],
        "setup": ["Nothing to do."],
        "scopes_note": "",
        "read_only_option": {"env": {"DEMO_MODE": "read"}, "note": "Starts the demo in read mode."},
        "docs_url": "https://github.com/modelcontextprotocol/servers",
        "licence": "MIT",
        "version": "1.0.0",
        "requires": [],
        "network": "None.",
        "warning": "",
        "triggers": false
    })
}

// ===========================================================================
// CatalogTest
// ===========================================================================

#[test]
fn catalog_shipped_is_complete_and_pinned() {
    let cat = Catalog::default_shipped().unwrap();
    let services = cat.services();
    assert!(services.len() >= 25);
    let ids: BTreeSet<&str> = services.iter().map(|s| s.entry.id.as_str()).collect();
    assert_eq!(ids.len(), services.len());

    for svc in &services {
        for step in &svc.entry.setup {
            assert!(!step.contains('!'), "service {} setup has !", svc.entry.id);
            let low = step.to_lowercase();
            assert!(!low.contains("simply"));
            assert!(!low.contains("seamless"));
            assert!(!low.contains("effortless"));
        }
        if svc.entry.transport == Transport::Stdio {
            let Some(ServerTemplate::Stdio { command, args, .. }) = &svc.entry.server else {
                panic!("expected stdio server for {}", svc.entry.id);
            };
            assert!(["npx", "uvx", "docker", "python", "eva"].contains(&command.as_str()));
            if command == "eva" {
                let expected = if svc.entry.id == "firecrawl-local" { "0.1.1" } else { "builtin" };
                assert_eq!(svc.entry.version, expected);
                match svc.entry.id.as_str() {
                    "eva-browser" => assert_eq!(args, &["mcp", "browser"]),
                    "gmail-read" | "gmail-imap-read" | "outlook-read" | "icloud-read" => assert_eq!(args, &["mcp", "inbox", svc.entry.id.as_str()]),
                    "github-cli" => assert_eq!(args, &["mcp", "github"]),
                    "notion-cli" => assert_eq!(args, &["mcp", "notion"]),
                    "neptune-memory" => assert_eq!(args, &["mcp", "neptune"]),
                    "firecrawl-local" => assert_eq!(args, &["mcp", "firecrawl-local"]),
                    _ => panic!("unexpected built-in plugin"),
                }
            } else if command == "python" {
                assert_eq!(svc.entry.version, "builtin");
                assert!(args[0].starts_with("native_plugins/") && args[0].ends_with(".py"));
            } else {
                let pkg = args.iter().find(|a| !a.starts_with('-')).unwrap();
                let (_, ver) = pkg.rsplit_once('@').expect("pinned version");
                // Blender's release commit avoids resolving a moving tag at startup.
                let ver = ver.split_once('#').map_or(ver, |(tag, _)| tag);
                if svc.entry.id == "blender" {
                    assert_eq!(svc.entry.version, "v1.0.3");
                    assert_eq!(ver, "2cea8d566dde07fbac28a61d698909d69724e853");
                } else {
                    assert_eq!(svc.entry.version, ver);
                }
            }
            assert!(!serde_json::to_string(args).unwrap().contains('{'));
        }
        if svc.entry.transport == Transport::Http {
            let Some(ServerTemplate::Http { url, .. }) = &svc.entry.server else {
                panic!("expected http server for {}", svc.entry.id);
            };
            assert!(url.starts_with("https://"));
            assert_eq!(svc.entry.version, "hosted");
        }
    }

    let low = DEFAULT_CATALOG_JSON.to_lowercase();
    for tracker in [
        "posthog",
        "sentry",
        "google-analytics",
        "googletagmanager",
        "mixpanel",
        "amplitude",
        "bugsnag",
        "datadoghq",
    ] {
        assert!(!low.contains(tracker), "tracker {tracker} in catalog");
    }
}

#[test]
fn catalog_names_a_sign_in_only_where_the_hosted_server_takes_one() {
    let cat = Catalog::default_shipped().unwrap();
    let with: BTreeSet<&str> = cat.entries().iter().filter(|e| e.sign_in.is_some()).map(|e| e.id.as_str()).collect();
    assert_eq!(with, BTreeSet::from(["atlassian", "cloudflare", "huggingface", "linear", "notion", "stripe", "vapi"]));
    for id in with {
        let entry = cat.for_account(id, true).unwrap();
        assert_eq!((entry.transport, entry.fields.len(), entry.read_only_enforced()), (Transport::Http, 1, false), "{id}");
        assert!(entry.requires.is_empty() && entry.sign_in.as_ref().unwrap().starts_with("https://"), "{id}");
        assert_eq!(cat.for_account(id, false), cat.get(id));
    }
    // A service without one stays as it is, whatever an account says.
    assert_eq!(cat.for_account("github", true), cat.get("github"));

    let mut wrong = demo_entry_json();
    wrong["sign_in"] = json!("http://mcp.example.com/mcp");
    assert_eq!(Catalog::from_json_str(&json!({"schema": 1, "services": [wrong]}).to_string()).unwrap_err().kind(), ErrorKind::BadCatalog);
}

#[test]
fn catalog_trigger_services_expose_expected_slots() {
    let cat = Catalog::default_shipped().unwrap();
    let by_id: BTreeMap<String, _> = cat
        .services()
        .into_iter()
        .map(|s| (s.entry.id.clone(), s))
        .collect();
    assert!(by_id["slack"].entry.triggers);
    assert!(by_id["slack"].secret_slots.contains(&"bot_token".to_string()));
    assert!(by_id["imap"].entry.triggers);
    assert_eq!(by_id["imap"].entry.transport, Transport::None);
    let imap_slots: Vec<&str> = by_id["imap"]
        .entry
        .fields
        .iter()
        .map(|f| f.slot.as_str())
        .collect();
    assert_eq!(imap_slots, ["host", "port", "username", "folder", "password"]);
    assert_eq!(by_id["imap"].secret_slots, ["password"]);
    assert!(by_id.values().any(|s| s.entry.category == "voice"));
}

#[test]
fn catalog_rejects_secret_in_args_extra_key_or_non_secret_http_header() {
    // 1. Secret placeholder in args
    let mut broken = demo_entry_json();
    broken["server"]["args"] = json!(["--key", "{token}"]);
    let err = Catalog::from_json_str(&json!({"schema": 1, "services": [broken]}).to_string())
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::BadCatalog);
    assert!(err.message().contains("catalogue"));

    // 2. Extra unknown key
    let mut extra = demo_entry_json();
    extra["surprise"] = json!(true);
    let err = Catalog::from_json_str(&json!({"schema": 1, "services": [extra]}).to_string())
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::BadCatalog);

    // 3. Non-secret slot in HTTP header
    let mut plain = demo_entry_json();
    plain["server"] = json!({"url": "https://mcp.example.com/mcp", "headers": {"X-Key": "{scenario}"}});
    plain["transport"] = json!("http");
    plain["read_only_option"] = json!(null);
    let err = Catalog::from_json_str(&json!({"schema": 1, "services": [plain]}).to_string())
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::BadCatalog);

    // 4. Wrong schema version
    let err = Catalog::from_json_str(&json!({"schema": 2, "services": []}).to_string()).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::BadCatalog);
}

#[test]
fn catalog_harness_list_reports_delivery_support() {
    let list = harnesses();
    let ids: Vec<Harness> = list.iter().map(|h| h.id).collect();
    assert_eq!(ids, Harness::ALL);
    let by_id: BTreeMap<Harness, _> = list.into_iter().map(|h| (h.id, h)).collect();
    assert!(by_id[&Harness::Claude].delivers);
    assert!(by_id[&Harness::Codex].delivers);
    assert!(by_id[&Harness::Omp].delivers);
    assert!(by_id[&Harness::Pi].delivers);
    assert!(by_id[&Harness::Freehand].delivers);
    assert!(!by_id[&Harness::Hermes].delivers);
    assert!(!by_id[&Harness::Opencode].delivers);
    assert_eq!(Harness::parse("freehand").unwrap(), Harness::Freehand);
    assert_eq!(Harness::parse("FreeHand").unwrap(), Harness::Freehand);
    assert_eq!(Harness::Freehand.id(), "freehand");
    assert_eq!(Harness::Freehand.label(), "FreeHand");
}

// ===========================================================================
// VaultTest
// ===========================================================================

#[test]
fn vault_short_values_are_kept_whole() {
    let (_dir, _data, store) = make_store();
    let tok = test_token();
    let view = save_github(&store, "work", &tok);
    let items = store.vault().items();
    assert_eq!(
        items.get(&(VAULT_SERVICE.to_string(), format!("integration:{}:token", view.id))),
        Some(&tok)
    );
    assert_eq!(store.secret(&view.id, "token").unwrap().expose(), tok);
}

#[test]
fn vault_long_values_are_split_to_fit_windows_entries() {
    let (_dir, _data, store) = make_store();
    store.vault().set_utf16_limit(Some(2560));
    let long = long_secret();
    let view = store
        .save_account(
            "postgres",
            "big",
            &map(&[]),
            &map(&[("database_uri", &long)]),
            None,
            &[],
        )
        .unwrap();
    let user = format!("integration:{}:database_uri", view.id);
    let items = store.vault().items();
    let head = items
        .get(&(VAULT_SERVICE.to_string(), user.clone()))
        .unwrap();
    assert!(head.starts_with("aw-split:"));
    let parts: Vec<&str> = head.split(':').collect();
    assert_eq!(parts.len(), 3);
    let count: usize = parts[1].parse().unwrap();
    assert!(count > 1);
    assert_eq!(parts[2].len(), 16);
    for idx in 1..=count {
        let part = items
            .get(&(VAULT_SERVICE.to_string(), format!("{user}#{idx}")))
            .unwrap();
        assert!(part.encode_utf16().count() * 2 <= 2560);
    }
    assert_eq!(store.secret(&view.id, "database_uri").unwrap().expose(), long);

    // Shrinking back to a short value cleans up all stale parts.
    store
        .save_account(
            "postgres",
            "big",
            &map(&[]),
            &map(&[("database_uri", "postgresql://short")]),
            Some(&view.id),
            &[],
        )
        .unwrap();
    let remaining: Vec<String> = store
        .vault()
        .items()
        .into_keys()
        .map(|(_, u)| u)
        .collect();
    assert_eq!(remaining, vec![user]);
    assert_eq!(
        store.secret(&view.id, "database_uri").unwrap().expose(),
        "postgresql://short"
    );
}

#[test]
fn vault_wide_characters_are_counted_as_utf16() {
    let (_dir, _data, store) = make_store();
    store.vault().set_utf16_limit(Some(2560));
    let wide: String = std::iter::repeat('\u{1F511}').take(1500).collect();
    let view = store
        .save_account(
            "postgres",
            "wide",
            &map(&[]),
            &map(&[("database_uri", &wide)]),
            None,
            &[],
        )
        .unwrap();
    assert_eq!(store.secret(&view.id, "database_uri").unwrap().expose(), wide);
}

#[test]
fn vault_damaged_split_value_is_refused() {
    let (_dir, _data, store) = make_store();
    let long = long_secret();
    let view = store
        .save_account(
            "postgres",
            "big",
            &map(&[]),
            &map(&[("database_uri", &long)]),
            None,
            &[],
        )
        .unwrap();
    let user = format!("integration:{}:database_uri", view.id);
    store
        .vault()
        .raw_set(VAULT_SERVICE, &format!("{user}#2"), "tampered");
    let err = store.secret(&view.id, "database_uri").unwrap_err();
    assert!(err.message().contains("credential vault refused"));

    store.vault().raw_remove(VAULT_SERVICE, &format!("{user}#2"));
    let err = store.secret(&view.id, "database_uri").unwrap_err();
    assert!(err.message().contains("credential vault refused"));
}

#[test]
fn vault_deleting_account_removes_every_part() {
    let (_dir, _data, store) = make_store();
    let long = long_secret();
    let big = store
        .save_account(
            "postgres",
            "big",
            &map(&[]),
            &map(&[("database_uri", &long)]),
            None,
            &[],
        )
        .unwrap();
    let other = save_github(&store, "work", &test_token());
    let res = store.delete_account(&big.id).unwrap();
    assert!(res.removed && res.secrets_removed);
    let keys: Vec<String> = store
        .vault()
        .items()
        .into_keys()
        .map(|(_, u)| u)
        .collect();
    assert_eq!(keys, vec![format!("integration:{}:token", other.id)]);
    let listed: Vec<String> = store
        .list_accounts(None)
        .unwrap()
        .into_iter()
        .map(|a| a.id)
        .collect();
    assert_eq!(listed, vec![other.id]);
}

#[test]
fn vault_bad_secrets_refused_before_anything_is_kept() {
    let (_dir, data, store) = make_store();
    let too_long = "x".repeat(20000);
    for bad in ["two\nlines", "aw-split:2:0000000000000000", too_long.as_str()] {
        assert!(store
            .save_account("github", "work", &map(&[]), &map(&[("token", bad)]), None, &[])
            .is_err());
    }
    assert!(store.vault().items().is_empty());
    assert!(!data.join("integrations.json").exists());
}

#[test]
fn vault_unavailable_never_keeps_secret_anywhere() {
    let dir = TempDir::new().unwrap();
    let data = dir.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let store = PluginStore::with_default_catalog(&data, UnavailableVault).unwrap();
    let tok = test_token();
    let err = store
        .save_account("github", "work", &map(&[]), &map(&[("token", &tok)]), None, &[])
        .unwrap_err();
    assert!(err.message().contains("no usable system credential vault"));

    // Secret-free service still works without a vault.
    let view = store
        .save_account("free-search", "browser", &map(&[]), &map(&[]), None, &[])
        .unwrap();
    assert!(view.ready);
    let on_disk = fs::read_to_string(data.join("integrations.json")).unwrap();
    assert!(!on_disk.contains(&tok));
}

#[test]
fn vault_refusing_rolls_back_new_account() {
    struct RefusingVault {
        inner: MemoryVault,
    }
    impl Vault for RefusingVault {
        fn put(&self, service: &str, account: &str, value: &str) -> Result<(), VaultError> {
            if account.ends_with(":client_secret") {
                return Err(VaultError::Backend(format!("refused {value}")));
            }
            self.inner.put(service, account, value)
        }
        fn get(&self, service: &str, account: &str) -> Result<Option<String>, VaultError> {
            self.inner.get(service, account)
        }
        fn delete(&self, service: &str, account: &str) -> Result<(), VaultError> {
            self.inner.delete(service, account)
        }
        fn has(&self, service: &str, account: &str) -> Result<bool, VaultError> {
            self.inner.has(service, account)
        }
    }

    let dir = TempDir::new().unwrap();
    let data = dir.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let store = PluginStore::with_default_catalog(
        &data,
        RefusingVault {
            inner: MemoryVault::new(),
        },
    )
    .unwrap();
    let tok = test_token();
    let err = store
        .save_account(
            "google-workspace",
            "mail",
            &map(&[("client_id", "123.apps.googleusercontent.com")]),
            &map(&[("client_secret", &tok)]),
            None,
            &[],
        )
        .unwrap_err();
    assert!(err.message().contains("refused the request"));
    assert!(!err.message().contains(&tok));
    assert!(store.list_accounts(None).unwrap().is_empty());
}

// ===========================================================================
// AccountTest
// ===========================================================================

#[test]
fn account_keeps_only_flags_and_settings_on_disk() {
    let (_dir, data, store) = make_store();
    let tok = test_token();
    let view = save_gitlab(&store, "work", &tok);
    assert_eq!(view.name, "gitlab-work");
    assert_eq!(view.has.get("token"), Some(&true));
    assert!(view.ready && !view.read_only && view.read_only_enforced);
    assert_eq!(view.fields, map(&[("api_url", "https://gitlab.com/api/v4")]));
    let on_disk = fs::read_to_string(data.join("integrations.json")).unwrap();
    assert!(!on_disk.contains(&tok));
    assert!(view.created.ends_with('Z') && view.created.len() == 20);
}

#[test]
fn account_several_named_per_service_and_rename() {
    let (_dir, _data, store) = make_store();
    let tok = test_token();
    let work = save_github(&store, "work", &tok);
    let home = save_github(&store, "Home Lab", &format!("{tok}2"));
    assert_eq!(work.name, "github-work");
    assert_eq!(home.name, "github-home-lab");

    let dup = store
        .save_account("github", "WORK", &map(&[]), &map(&[("token", &tok)]), None, &[])
        .unwrap_err();
    assert!(dup.message().contains("already have a GitHub account named work"));

    let renamed = store.rename_account(&work.id, "office").unwrap();
    assert_eq!(renamed.name, "github-office");
    assert_eq!(store.secret(&work.id, "token").unwrap().expose(), tok);

    let clash = store
        .save_account(
            "gitlab",
            "office",
            &map(&[("api_url", "https://gitlab.com/api/v4")]),
            &map(&[]),
            None,
            &[],
        )
        .unwrap();
    assert_eq!(clash.name, "gitlab-office");
    assert!(!clash.ready);
    assert_eq!(clash.missing, vec!["token"]);
}

#[test]
fn account_editing_keeps_or_forgets_secrets() {
    let (_dir, _data, store) = make_store();
    let view = save_github(&store, "work", &test_token());
    let kept = store
        .save_account("github", "work", &map(&[]), &map(&[("token", "")]), Some(&view.id), &[])
        .unwrap();
    assert_eq!(kept.has.get("token"), Some(&true));

    let gone = store
        .save_account("github", "work", &map(&[]), &map(&[]), Some(&view.id), &["token"])
        .unwrap();
    assert!(gone.has.is_empty());
    assert_eq!(gone.missing, vec!["token"]);
    assert!(store.vault().items().is_empty());

    let err = store
        .save_account(
            "gitlab",
            "work",
            &map(&[("api_url", "https://gitlab.com/api/v4")]),
            &map(&[]),
            Some(&view.id),
            &[],
        )
        .unwrap_err();
    assert!(err.message().contains("cannot move to another service"));
}

#[test]
fn account_settings_and_secrets_are_checked() {
    let (_dir, data, store) = make_store();
    let tok = test_token();
    let cases = [
        (
            map(&[("api_url", "https://gitlab.com/api/v4?private_token=x")]),
            map(&[]),
            "API address is not valid",
        ),
        (
            map(&[("api_url", "http://gitlab.internal/api/v4")]),
            map(&[]),
            "API address is not valid",
        ),
        (
            map(&[("api_url", "https://gitlab.com/api/v4"), ("token", &tok)]),
            map(&[]),
            "secret box",
        ),
        (
            map(&[("api_url", "https://gitlab.com/api/v4"), ("colour", "red")]),
            map(&[]),
            "no setting named colour",
        ),
        (
            map(&[("api_url", "https://gitlab.com/api/v4")]),
            map(&[("password", "x")]),
            "no secret named password",
        ),
    ];
    for (fields, secrets, expected) in cases {
        let err = store
            .save_account("gitlab", "work", &fields, &secrets, None, &[])
            .unwrap_err();
        assert!(
            err.message().contains(expected),
            "expected '{expected}', got '{}'",
            err.message()
        );
    }

    let err = store
        .save_account("nope", "work", &map(&[]), &map(&[]), None, &[])
        .unwrap_err();
    assert!(err.message().contains("Choose a service"));

    let err = store
        .save_account("github", "\u{202e}work", &map(&[]), &map(&[]), None, &[])
        .unwrap_err();
    assert!(err.message().contains("at most 60 characters"));

    let defaults = store
        .save_account("aws", "main", &map(&[]), &map(&[]), None, &[])
        .unwrap();
    assert_eq!(
        defaults.fields,
        map(&[("profile", "default"), ("region", "us-east-1")])
    );
    let on_disk = fs::read_to_string(data.join("integrations.json")).unwrap();
    assert!(!on_disk.contains("private_token"));
}

#[test]
fn account_switches_per_agent_and_per_project() {
    let (dir, _data, store) = make_store();
    let view = save_github(&store, "work", &test_token());
    let project = make_folder(&dir, "shop");

    let on = store
        .set_enabled(&view.id, Some(Harness::parse("Claude Code").unwrap()), None, true, false)
        .unwrap();
    assert_eq!(on.enabled.harnesses.get("claude"), Some(&true));

    let on = store
        .set_enabled(&view.id, Some(Harness::Codex), Some(&project), true, false)
        .unwrap();
    assert_eq!(on.enabled.harnesses.len(), 2);
    assert_eq!(on.project_on, Some(true));
    assert_eq!(on.projects.len(), 1);
    assert!(on.projects[0].exists);

    let off = store
        .set_enabled(&view.id, Some(Harness::Claude), None, false, false)
        .unwrap();
    assert_eq!(off.enabled.harnesses.len(), 1);
    assert_eq!(off.enabled.harnesses.get("codex"), Some(&true));

    let off = store
        .set_enabled(&view.id, None, Some(&project), false, false)
        .unwrap();
    assert!(off.enabled.projects.is_empty());

    let listed = store.list_accounts(Some(&project)).unwrap();
    assert_eq!(listed[0].project_on, Some(false));

    assert!(Harness::parse("vim").unwrap_err().message().contains("supported agent"));
    assert!(store
        .set_enabled(&view.id, None, None, true, false)
        .unwrap_err()
        .message()
        .contains("agent or a project folder"));
    assert!(store
        .set_enabled(&view.id, None, Some(&dir.path().join("missing")), true, false)
        .unwrap_err()
        .message()
        .contains("existing project folder"));
    assert!(store
        .set_enabled(&"0".repeat(16), Some(Harness::Claude), None, true, false)
        .unwrap_err()
        .message()
        .contains("no longer exists"));
    assert!(!store.set_read_only(&view.id, false).unwrap().read_only);
}

#[test]
fn account_damaged_list_is_reported_and_never_overwritten() {
    let (_dir, data, store) = make_store();
    save_github(&store, "work", &test_token());
    let path = data.join("integrations.json");
    fs::write(&path, "{broken").unwrap();

    assert!(store.list_accounts(None).unwrap_err().message().contains("integrations.json"));
    assert!(store
        .save_account("github", "other", &map(&[]), &map(&[("token", &test_token())]), None, &[])
        .unwrap_err()
        .message()
        .contains("integrations.json"));
    assert_eq!(fs::read_to_string(&path).unwrap(), "{broken");
}

#[test]
fn account_secret_lookup_for_triggers() {
    let (_dir, _data, store) = make_store();
    let bot_tok = format!("bot-token-{}", "1".repeat(20));
    let view = store
        .save_account("slack", "team", &map(&[]), &map(&[("bot_token", &bot_tok)]), None, &[])
        .unwrap();
    assert_eq!(store.secret(&view.id, "bot_token").unwrap().expose(), bot_tok);
    assert!(store
        .secret(&view.id, "folder")
        .unwrap_err()
        .message()
        .contains("no secret named folder"));

    let mail = store
        .save_account(
            "imap",
            "inbox",
            &map(&[("host", "imap.mail.test"), ("username", "me")]),
            &map(&[]),
            None,
            &[],
        )
        .unwrap();
    assert_eq!(mail.fields.get("port").map(String::as_str), Some("993"));
    assert!(store
        .secret(&mail.id, "password")
        .unwrap_err()
        .message()
        .contains("Save the App password"));
    assert_eq!(
        store.account(&mail.id).unwrap().fields.get("folder").map(String::as_str),
        Some("INBOX")
    );
}

#[test]
fn account_copy_between_projects() {
    let (dir, _data, store) = make_store();
    let first = make_folder(&dir, "one");
    let second = make_folder(&dir, "two");
    let tok = test_token();
    let a = save_github(&store, "a", &tok);
    let b = save_github(&store, "b", &format!("{tok}b"));
    store.set_enabled(&a.id, None, Some(&first), true, false).unwrap();

    let result = store.copy_to_project(None, &first, &second).unwrap();
    assert_eq!(result.copied, vec!["github-a"]);
    assert_eq!(result.skipped.len(), 1);
    assert_eq!(result.skipped[0].name, "github-b");
    assert_eq!(result.skipped[0].reason, "Not switched on in the first folder.");

    let a_view = store.account(&a.id).unwrap();
    assert_eq!(
        a_view.enabled.projects.get(&second.to_string_lossy().to_string()),
        Some(&true)
    );
    assert!(store
        .copy_to_project(None, &first, &first)
        .unwrap_err()
        .message()
        .contains("two different"));
    let only_b = store.copy_to_project(Some(&[&b.id]), &first, &second).unwrap();
    assert!(only_b.copied.is_empty());
}

// ===========================================================================
// DeliveryTest (from test_integrations.py)
// ===========================================================================

#[test]
fn delivery_stdio_secrets_are_references_resolved_only_at_launch() {
    let (dir, _data, store) = make_store();
    let project = make_folder(&dir, "shop");
    let tok = test_token();
    let view = save_gitlab(&store, "work", &tok);
    store
        .set_enabled(&view.id, Some(Harness::Codex), Some(&project), true, false)
        .unwrap();

    let reads_before = store.vault().reads();
    let servers = store
        .servers_for(&project, Harness::parse("Codex").unwrap())
        .unwrap();
    assert_eq!(store.vault().reads(), reads_before);

    let server = &servers["gitlab-work"];
    let var = format!("AW_I_{}_TOKEN", view.id.to_uppercase());
    assert_eq!(server.env_ref, map(&[("GITLAB_PERSONAL_ACCESS_TOKEN", &var)]));
    assert_eq!(
        server.env,
        map(&[
            ("GITLAB_API_URL", "https://gitlab.com/api/v4"),
            ("GITLAB_DISABLE_VERSION_CHECK", "true"),
            ("GITLAB_PERMISSION_MODE", "readonly"),
        ])
    );
    assert_eq!(server.args, vec!["-y", "@zereight/mcp-gitlab@3.0.0"]);
    assert!(!serde_json::to_string(&servers).unwrap().contains(&tok));

    let env = store.launch_env(servers.values()).unwrap();
    assert_eq!(env.get(&var).unwrap().expose(), tok);

    store.set_read_only(&view.id, false).unwrap();
    let servers_rw = store.servers_for(&project, Harness::Codex).unwrap();
    assert!(!servers_rw["gitlab-work"].env.contains_key("GITLAB_PERMISSION_MODE"));
}

#[test]
fn delivery_http_tokens_travel_as_bearer_references() {
    let (dir, _data, store) = make_store();
    let project = make_folder(&dir, "shop");
    let view = save_github(&store, "work", &test_token());
    store
        .set_enabled(&view.id, Some(Harness::Claude), Some(&project), true, false)
        .unwrap();

    let server = &store.servers_for(&project, Harness::Claude).unwrap()["github-work"];
    assert_eq!(server.bearer_env, format!("AW_I_{}_TOKEN", view.id.to_uppercase()));
    assert_eq!(server.url, "https://api.githubcopilot.com/mcp/readonly");

    store.set_read_only(&view.id, false).unwrap();
    let server_rw = &store.servers_for(&project, Harness::Claude).unwrap()["github-work"];
    assert_eq!(server_rw.url, "https://api.githubcopilot.com/mcp/");

    let optional = store
        .save_account("context7", "docs", &map(&[]), &map(&[]), None, &[])
        .unwrap();
    store
        .set_enabled(&optional.id, Some(Harness::Claude), Some(&project), true, false)
        .unwrap();
    let opt_srv = &store.servers_for(&project, Harness::Claude).unwrap()["context7-docs"];
    assert!(opt_srv.bearer_env.is_empty());
    assert!(opt_srv.headers.is_empty());
    assert!(opt_srv.needs.is_empty());
}

#[test]
fn delivery_write_option_applies_when_read_only_is_off() {
    let (dir, _data, store) = make_store();
    let project = make_folder(&dir, "shop");
    let bot_tok = format!("bot-token-{}", "2".repeat(20));
    let view = store
        .save_account("slack", "team", &map(&[]), &map(&[("bot_token", &bot_tok)]), None, &[])
        .unwrap();
    store
        .set_enabled(&view.id, Some(Harness::Pi), Some(&project), true, false)
        .unwrap();
    let servers = store.servers_for(&project, Harness::Pi).unwrap();
    let server = &servers["slack-team"];
    assert!(!server.env.contains_key("SLACK_MCP_ADD_MESSAGE_TOOL"));
    assert!(server.args.ends_with(&[
        "--no-cache".into(),
        "--enabled-tools".into(),
        "channels_me,conversations_history,conversations_replies".into(),
    ]));
    store.set_read_only(&view.id, false).unwrap();
    assert_eq!(
        store.servers_for(&project, Harness::Pi).unwrap()["slack-team"].env,
        map(&[("SLACK_MCP_ADD_MESSAGE_TOOL", "true")])
    );
}

#[test]
fn delivery_rows_report_why_an_account_is_not_sent() {
    let (dir, _data, store) = make_store();
    let project = make_folder(&dir, "shop");
    let other = make_folder(&dir, "blog");
    let tok = test_token();

    let ready = save_github(&store, "work", &tok);
    let empty = store
        .save_account("github", "spare", &map(&[]), &map(&[]), None, &[])
        .unwrap();
    let quiet = save_github(&store, "quiet", &format!("{tok}q"));
    let taken = save_github(&store, "taken", &format!("{tok}t"));
    let elsewhere = save_github(&store, "elsewhere", &format!("{tok}e"));

    for v in [&ready, &empty, &taken] {
        store
            .set_enabled(&v.id, Some(Harness::Claude), Some(&project), true, false)
            .unwrap();
    }
    store.set_enabled(&quiet.id, None, Some(&project), true, false).unwrap();
    store
        .set_enabled(&elsewhere.id, Some(Harness::Claude), Some(&other), true, false)
        .unwrap();

    let reads = store.vault().reads();
    let taken_set: BTreeSet<String> = ["github-taken".to_string()].into_iter().collect();
    let rows = store.rows(&project, Harness::Claude, &taken_set).unwrap();
    assert_eq!(store.vault().reads(), reads);

    let by_name: BTreeMap<String, _> = rows
        .into_iter()
        .map(|r| (r.server.name.clone(), r))
        .collect();
    let names: Vec<&str> = by_name.keys().map(String::as_str).collect();
    assert_eq!(names, ["github-quiet", "github-spare", "github-taken", "github-work"]);
    assert_eq!(by_name["github-quiet"].status, RowStatus::Off);
    assert_eq!(by_name["github-spare"].status, RowStatus::Skipped);
    assert!(by_name["github-spare"]
        .reason
        .contains("Save the Personal access token of github-spare"));
    assert!(by_name["github-taken"]
        .reason
        .contains("registered server github-taken"));
    assert_eq!(by_name["github-work"].status, RowStatus::Sent);

    let (_, secrets) = store
        .rows_resolved(&project, Harness::Claude, &BTreeSet::new())
        .unwrap();
    let var = format!("AW_I_{}_TOKEN", ready.id.to_uppercase());
    assert_eq!(secrets.get(&var).unwrap().expose(), tok);

    // Missing from vault skips only that account.
    store
        .vault()
        .raw_remove(VAULT_SERVICE, &format!("integration:{}:token", ready.id));
    let (rows_after, _) = store
        .rows_resolved(&project, Harness::Claude, &BTreeSet::new())
        .unwrap();
    let work_row = rows_after
        .iter()
        .find(|r| r.server.name == "github-work")
        .unwrap();
    assert_eq!(work_row.status, RowStatus::Skipped);
    assert!(work_row
        .reason
        .contains("missing from the system credential vault"));

    // Non-existent project folder returns empty rows.
    assert!(store
        .rows(&dir.path().join("gone"), Harness::Claude, &BTreeSet::new())
        .unwrap()
        .is_empty());
}

#[test]
fn delivery_trigger_only_accounts_are_never_servers() {
    let (dir, _data, store) = make_store();
    let project = make_folder(&dir, "shop");
    let mail = store
        .save_account(
            "imap",
            "inbox",
            &map(&[("host", "imap.mail.test"), ("username", "me")]),
            &map(&[("password", "app-password-1")]),
            None,
            &[],
        )
        .unwrap();
    store
        .set_enabled(&mail.id, Some(Harness::Claude), Some(&project), true, false)
        .unwrap();
    assert!(store
        .rows(&project, Harness::Claude, &BTreeSet::new())
        .unwrap()
        .is_empty());
}

#[test]
fn split_chunks_handles_empty_and_long() {
    assert!(split_chunks("").is_empty());
    assert_eq!(split_chunks("short"), vec!["short"]);
}

#[test]
fn vault_has_and_has_secret_do_not_read_values() {
    let (_dir, _data, store) = make_store();
    let tok = test_token();
    let gh = save_github(&store, "work", &tok);

    // Also test a split secret
    store.vault().set_utf16_limit(Some(2560));
    let long = long_secret();
    let pg = store
        .save_account(
            "postgres",
            "big",
            &map(&[]),
            &map(&[("database_uri", &long)]),
            None,
            &[],
        )
        .unwrap();

    let reads_before = store.vault().reads();
    assert!(store.has_secret(&gh.id, "token").unwrap());
    assert!(!store.has_secret(&gh.id, "missing_slot").unwrap());
    assert!(store.has_secret(&pg.id, "database_uri").unwrap());
    assert!(store
        .vault()
        .has(VAULT_SERVICE, &format!("integration:{}:token", gh.id))
        .unwrap());
    assert!(!store
        .vault()
        .has(VAULT_SERVICE, "integration:nonexistent:token")
        .unwrap());
    // Neither Vault::has nor PluginStore::has_secret increments reads()
    assert_eq!(store.vault().reads(), reads_before);
}

#[test]
fn list_plugins_and_accounts_report_needs_key_from_vault_without_reading() {
    let (_dir, _data, store) = make_store();
    let tok = test_token();
    let gh = save_github(&store, "work", &tok);
    let pw = store
        .save_account("free-search", "browser", &map(&[]), &map(&[]), None, &[])
        .unwrap();
    assert!(!gh.needs_key);
    assert!(gh.ready);
    assert!(!pw.needs_key);
    assert!(pw.ready);

    let reads_before = store.vault().reads();
    let plugins = store.list_plugins().unwrap();
    assert_eq!(store.vault().reads(), reads_before);

    let by_id: BTreeMap<String, _> = plugins.into_iter().map(|p| (p.id.clone(), p)).collect();
    assert!(by_id["github"].added);
    assert!(!by_id["github"].needs_key);
    assert_eq!(by_id["github"].accounts.len(), 1);
    assert!(!by_id["github"].accounts[0].needs_key);

    assert!(by_id["free-search"].added);
    assert!(!by_id["free-search"].needs_key);

    // Unadded service that requires a token reports added=false, needs_key=true
    assert!(!by_id["gitlab"].added);
    assert!(by_id["gitlab"].needs_key);

    // Removing the secret directly from the vault (while integrations.json still has has.token=true)
    // causes both list_accounts and list_plugins to report needs_key=true without reading any value.
    store
        .vault()
        .raw_remove(VAULT_SERVICE, &format!("integration:{}:token", gh.id));

    let reads_before_missing = store.vault().reads();
    let accounts = store.list_accounts(None).unwrap();
    let gh_view = accounts.iter().find(|a| a.id == gh.id).unwrap();
    assert!(gh_view.needs_key);
    assert!(!gh_view.ready);
    assert_eq!(gh_view.missing, vec!["token"]);
    assert!(gh_view.has.is_empty());

    let plugins_after = store.list_plugins().unwrap();
    let gh_plugin = plugins_after.iter().find(|p| p.id == "github").unwrap();
    assert!(gh_plugin.added);
    assert!(gh_plugin.needs_key);
    assert!(gh_plugin.accounts[0].needs_key);
    assert_eq!(store.vault().reads(), reads_before_missing);
}

#[test]
fn unavailable_vault_falls_back_to_record_flags_when_listing() {
    let dir = TempDir::new().unwrap();
    let data = dir.path().join("data");
    fs::create_dir_all(&data).unwrap();

    // First save an account using MemoryVault so integrations.json has has.token=true
    let mem_store = PluginStore::with_default_catalog(&data, MemoryVault::new()).unwrap();
    let gh = save_github(&mem_store, "work", &test_token());

    // Now open the same data_dir with UnavailableVault
    let store = PluginStore::with_default_catalog(&data, UnavailableVault).unwrap();
    assert_eq!(
        store.has_secret(&gh.id, "token").unwrap_err().kind(),
        ErrorKind::NoVault
    );
    let listed = store.list_accounts(None).unwrap();
    assert_eq!(listed.len(), 1);
    assert!(!listed[0].needs_key);
    assert!(listed[0].ready);

    let plugins = store.list_plugins().unwrap();
    let gh_plugin = plugins.iter().find(|p| p.id == "github").unwrap();
    assert!(gh_plugin.added);
    assert!(!gh_plugin.needs_key);
}

// ===========================================================================
// Headless FileVault, ChainedVault, Lookup, and CRUD helpers
// ===========================================================================

#[test]
fn file_vault_stores_secrets_separately_and_never_in_integrations_json() {
    let dir = TempDir::new().unwrap();
    let data = dir.path().join("data");
    fs::create_dir_all(&data).unwrap();

    let tok = test_token();
    let long = long_secret();
    let vault = FileVault::in_dir(&data);
    assert_eq!(vault.path(), data.join(FILE_VAULT_NAME));

    let store = PluginStore::with_default_catalog(&data, vault.clone()).unwrap();
    let gh = store
        .save_account("github", "work", &map(&[]), &map(&[("token", &tok)]), None, &[])
        .unwrap();
    let pg = store
        .save_account(
            "postgres",
            "db",
            &map(&[]),
            &map(&[("database_uri", &long)]),
            None,
            &[],
        )
        .unwrap();

    assert!(gh.ready);
    assert!(!gh.needs_key);
    assert!(pg.ready);
    assert_eq!(store.secret(&gh.id, "token").unwrap().expose(), tok);
    assert_eq!(store.secret(&pg.id, "database_uri").unwrap().expose(), long);
    assert!(store.has_secret(&gh.id, "token").unwrap());
    assert!(data.join(FILE_VAULT_NAME).is_file());

    // Secrets must NEVER appear in integrations.json.
    let integrations_raw = fs::read_to_string(data.join("integrations.json")).unwrap();
    assert!(!integrations_raw.contains(&tok));
    assert!(!integrations_raw.contains(&long));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(data.join(FILE_VAULT_NAME))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "plugin-secrets.json must be owner-only 0600");
    }

    // Deleting removes all chunks from plugin-secrets.json.
    let del = store.delete_account(&pg.id).unwrap();
    assert!(del.removed && del.secrets_removed);
    assert!(!store.has_secret(&pg.id, "database_uri").unwrap());
    assert_eq!(store.secret(&gh.id, "token").unwrap().expose(), tok);
}

#[test]
fn chained_vault_falls_back_on_headless_errors_and_reads_both_backends() {
    struct HeadlessDbusVault;
    impl Vault for HeadlessDbusVault {
        fn put(&self, _s: &str, _a: &str, _v: &str) -> Result<(), VaultError> {
            Err(VaultError::Backend(
                "Platform secure storage failure: D-Bus session bus unavailable".to_string(),
            ))
        }
        fn get(&self, _s: &str, _a: &str) -> Result<Option<String>, VaultError> {
            Err(VaultError::Backend(
                "org.freedesktop.secrets: cannot autolaunch D-Bus".to_string(),
            ))
        }
        fn delete(&self, _s: &str, _a: &str) -> Result<(), VaultError> {
            Err(VaultError::Backend(
                "Secret Service collection is locked".to_string(),
            ))
        }
        fn has(&self, _s: &str, _a: &str) -> Result<bool, VaultError> {
            Err(VaultError::Backend(
                "zbus I/O error: No such file or directory".to_string(),
            ))
        }
    }

    assert!(is_headless_vault_error(&VaultError::Unavailable));
    assert!(is_headless_vault_error(&VaultError::Backend(
        "Platform secure storage failure: dbus".to_string()
    )));
    assert!(!is_headless_vault_error(&VaultError::NotFound));
    assert!(!is_headless_vault_error(&VaultError::Backend(
        "quota exceeded".to_string()
    )));

    // 1. Unavailable primary falls back seamlessly to FileVault.
    let dir1 = TempDir::new().unwrap();
    let chained_unavail = ChainedVault::new(UnavailableVault, FileVault::in_dir(dir1.path()));
    let store1 = PluginStore::with_default_catalog(dir1.path(), chained_unavail).unwrap();
    let tok = test_token();
    let gh1 = store1
        .save_account("github", "headless", &map(&[]), &map(&[("token", &tok)]), None, &[])
        .unwrap();
    assert!(gh1.ready && !gh1.needs_key);
    assert_eq!(store1.secret(&gh1.id, "token").unwrap().expose(), tok);
    assert!(dir1.path().join(FILE_VAULT_NAME).is_file());
    assert!(!fs::read_to_string(dir1.path().join("integrations.json"))
        .unwrap()
        .contains(&tok));

    // 2. Headless D-Bus Backend error also falls back seamlessly to FileVault.
    let dir2 = TempDir::new().unwrap();
    let chained_dbus = ChainedVault::new(HeadlessDbusVault, FileVault::in_dir(dir2.path()));
    let store2 = PluginStore::with_default_catalog(dir2.path(), chained_dbus).unwrap();
    let gh2 = store2
        .save_account("github", "ssh", &map(&[]), &map(&[("token", &tok)]), None, &[])
        .unwrap();
    assert!(gh2.ready && !gh2.needs_key);
    assert_eq!(store2.secret(&gh2.id, "token").unwrap().expose(), tok);
    let del2 = store2.delete_account(&gh2.id).unwrap();
    assert!(del2.removed && del2.secrets_removed);

    // 3. Lookups check BOTH primary and fallback (e.g. saved headless, later read from desktop).
    let dir3 = TempDir::new().unwrap();
    let file_vault = FileVault::in_dir(dir3.path());
    file_vault
        .put(VAULT_SERVICE, "integration:aaaaaaaaaaaaaaaa:token", "from-file-secret")
        .unwrap();
    let mem_primary = MemoryVault::new();
    let chained_both = ChainedVault::new(mem_primary, file_vault.clone());
    assert!(chained_both
        .has(VAULT_SERVICE, "integration:aaaaaaaaaaaaaaaa:token")
        .unwrap());
    assert_eq!(
        chained_both
            .get(VAULT_SERVICE, "integration:aaaaaaaaaaaaaaaa:token")
            .unwrap()
            .as_deref(),
        Some("from-file-secret")
    );

    // Writing when primary is healthy stores in primary and clears stale fallback copy.
    chained_both
        .put(VAULT_SERVICE, "integration:aaaaaaaaaaaaaaaa:token", "updated-primary")
        .unwrap();
    assert_eq!(
        chained_both
            .get(VAULT_SERVICE, "integration:aaaaaaaaaaaaaaaa:token")
            .unwrap()
            .as_deref(),
        Some("updated-primary")
    );
    assert!(!file_vault
        .has(VAULT_SERVICE, "integration:aaaaaaaaaaaaaaaa:token")
        .unwrap());

    // Delete clears entry across both backends.
    chained_both
        .delete(VAULT_SERVICE, "integration:aaaaaaaaaaaaaaaa:token")
        .unwrap();
    assert!(!chained_both
        .has(VAULT_SERVICE, "integration:aaaaaaaaaaaaaaaa:token")
        .unwrap());

    // PluginStore::open_default opens cleanly against a temp dir.
    let dir4 = TempDir::new().unwrap();
    let default_store = PluginStore::open_default(dir4.path()).unwrap();
    assert!(default_store.list_accounts(None).unwrap().is_empty());
}

#[test]
fn find_account_any_resolves_id_name_and_unique_service() {
    let (_dir, _data, store) = make_store();
    let tok = test_token();
    let gh1 = save_github(&store, "work", &tok);
    let gl = save_gitlab(&store, "team", &format!("{tok}2"));

    // Exact 16-hex ID
    assert_eq!(store.find_account_any(&gh1.id).unwrap().id, gh1.id);
    // Exact account name
    assert_eq!(store.find_account_any("github-work").unwrap().id, gh1.id);
    // Unique service slug
    assert_eq!(store.find_account_any("github").unwrap().id, gh1.id);
    assert_eq!(store.find_account_any("gitlab").unwrap().id, gl.id);

    // Adding a second GitHub account makes service slug "github" ambiguous.
    let gh2 = save_github(&store, "personal", &format!("{tok}3"));
    let err = store.find_account_any("github").unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Validation);
    assert!(err.message().contains("github-personal"));
    assert!(err.message().contains("github-work"));
    // ID and account name still resolve unambiguously.
    assert_eq!(store.find_account_any(&gh2.id).unwrap().id, gh2.id);
    assert_eq!(store.find_account_any("github-personal").unwrap().id, gh2.id);

    // Unknown or empty query returns NoAccount.
    assert_eq!(
        store.find_account_any("nonexistent").unwrap_err().kind(),
        ErrorKind::NoAccount
    );
    assert_eq!(
        store.find_account_any("   ").unwrap_err().kind(),
        ErrorKind::NoAccount
    );
}

#[test]
fn cli_disable_does_not_restore_freehand_when_the_last_harness_is_removed() {
    let (_dir, _data, store) = make_store();
    let id = "0123456789abcdef";
    for (choices, before, disable) in [
        (json!({}), true, Harness::Freehand),
        (json!({"freehand": true}), true, Harness::Freehand),
        (json!({"freehand": false}), false, Harness::Freehand),
        (json!({"omp": true}), false, Harness::Omp),
    ] {
        let legacy = json!({"version":1, "accounts":{(id):{
            "id":id, "name":"playwright-demo", "label":"Demo", "service":"playwright",
            "enabled":{"harnesses":choices, "projects":{}}
        }}});
        fs::write(store.store_path(), legacy.to_string()).unwrap();
        assert_eq!(store.account(id).unwrap().enabled.freehand_chat_enabled(), before);
        store.set_harness_enabled(id, disable, false).unwrap();
        let disabled = store.account(id).unwrap();
        assert!(!disabled.enabled.freehand_chat_enabled());
        assert_eq!(disabled.enabled.eva, Some(true));
        store.set_harness_enabled(id, Harness::Freehand, true).unwrap();
        let selected = store.account(id).unwrap();
        assert!(selected.enabled.freehand_chat_enabled());
        assert!(!selected.enabled.freehand_chat_only);
    }
}

#[test]
fn set_harness_enabled_and_test_account_ready_helpers() {
    let (_dir, _data, store) = make_store();
    let tok = test_token();
    let gh = save_github(&store, "work", &tok);
    let gl = save_gitlab(&store, "team", &format!("{tok}2"));
    let gh_empty = store
        .save_account("github", "empty", &map(&[]), &map(&[]), None, &[])
        .unwrap();
    let mail = store
        .save_account(
            "imap",
            "inbox",
            &map(&[("host", "imap.example.com"), ("username", "demo")]),
            &map(&[("password", "app-pass-1234")]),
            None,
            &[],
        )
        .unwrap();

    // Toggle FreeHand on/off using ID and unique service slug.
    let enabled = store
        .set_harness_enabled(&gh.id, Harness::Freehand, true)
        .unwrap();
    assert_eq!(enabled.enabled.harnesses.get("freehand"), Some(&true));
    assert_eq!(enabled.harnesses.get("freehand"), Some(&true));

    let enabled_gl = store
        .set_harness_enabled("gitlab", Harness::Freehand, true)
        .unwrap();
    assert_eq!(enabled_gl.enabled.harnesses.get("freehand"), Some(&true));

    let disabled = store
        .set_harness_enabled(&gh.id, Harness::Freehand, false)
        .unwrap();
    assert!(disabled.enabled.harnesses.get("freehand").is_none());

    // Readiness checks:
    let no_progs = FakeProgramLookup::empty();
    let with_node = FakeProgramLookup::new(&["node", "npx"]);

    let gh_ready = store.test_account_ready(&gh.id, &no_progs).unwrap();
    assert!(gh_ready.ready);
    assert!(gh_ready.issues.is_empty());
    assert_eq!(gh_ready.transport, Transport::Http);

    let gh_missing = store.test_account_ready(&gh_empty.id, &no_progs).unwrap();
    assert!(!gh_missing.ready);
    assert_eq!(gh_missing.missing_secrets, vec!["token"]);
    assert!(!gh_missing.issues.is_empty());

    let gl_no_node = store.test_account_ready("gitlab", &no_progs).unwrap();
    assert!(!gl_no_node.ready);
    assert_eq!(gl_no_node.missing_programs, vec!["node"]);

    let gl_ok = store.test_account_ready("gitlab", &with_node).unwrap();
    assert!(gl_ok.ready);
    assert_eq!(gl_ok.account_id, gl.id);
    assert!(gl_ok.missing_programs.is_empty());

    let mail_ok = store.test_account_ready(&mail.id, &no_progs).unwrap();
    assert!(mail_ok.ready);
    assert_eq!(mail_ok.transport, Transport::None);

    // Record live test timestamp & tool count.
    let tested = store.record_tested(&gh.id, true, 12).unwrap();
    let info = tested.tested.expect("tested metadata stored");
    assert!(info.ok);
    assert_eq!(info.count, 12);
    assert!(!info.at.is_empty());
}

#[test]
fn first_connection_collision_keeps_the_winner_and_allows_separate_manual_accounts() {
    use std::sync::{Arc, Barrier};
    let (_dir, data, store) = make_store();
    let gate = Arc::new(Barrier::new(3));
    let jobs = ["Left", "Right"].map(|label| {
        let data = data.clone();
        let gate = gate.clone();
        std::thread::spawn(move || {
            let client = PluginStore::with_default_catalog(data, MemoryVault::new()).unwrap();
            gate.wait();
            client.add_first_connection("playwright", label, &map(&[]))
        })
    });
    gate.wait();
    let rows = jobs.map(|job| job.join().unwrap());
    assert_eq!(rows.iter().filter(|r| r.is_ok()).count(), 1);
    let err = rows.iter().find_map(|r| r.as_ref().err()).unwrap();
    assert_eq!(err.kind(), eva_plugins::ErrorKind::Conflict);
    let persisted = store.account_records().unwrap();
    assert_eq!(persisted.len(), 1);
    assert_eq!(persisted[0].enabled.eva, Some(false));
    assert!(persisted[0].allowed_tools.is_empty());
    store.save_unassigned_account("playwright", "Manual", &map(&[]), &map(&[])).unwrap();
    assert_eq!(store.account_records().unwrap().len(), 2);
}
