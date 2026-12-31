//! Tests for bridging `eva-plugins` accounts and vault secrets to `eva-mcp`,
//! per-account tool permissions, read-only hints, and model-facing catalogue lines.

use std::collections::BTreeMap;
use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use eva_mcp::{McpToolDef, SecretValue, TransportConfig};
use eva_plugins::{
    model_catalogue_line, Catalog, ErrorKind,
    FakeProgramLookup, MemoryVault, PluginStore, ServiceReach, Vault, VaultError,
};
use serde_json::json;
use tempfile::TempDir;

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

/// Vault wrapper that counts `get()` calls so tests can prove an operation never reads secrets.
struct CountingVault {
    inner: MemoryVault,
    gets: Arc<AtomicUsize>,
}

impl CountingVault {
    fn new() -> Self {
        Self {
            inner: MemoryVault::new(),
            gets: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn get_count(&self) -> usize {
        self.gets.load(Ordering::SeqCst)
    }
}

impl Vault for CountingVault {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, VaultError> {
        self.gets.fetch_add(1, Ordering::SeqCst);
        self.inner.get(service, account)
    }

    fn put(&self, service: &str, account: &str, secret: &str) -> Result<(), VaultError> {
        self.inner.put(service, account, secret)
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), VaultError> {
        self.inner.delete(service, account)
    }

    fn has(&self, service: &str, account: &str) -> Result<bool, VaultError> {
        self.inner.has(service, account)
    }
}

#[test]
fn catalogue_entries_classify_reachability_and_needs() {
    let catalog = Catalog::default_shipped().expect("shipped catalog");
    assert_eq!(catalog.entries().len(), 45);

    let mut hosted = 0usize;
    let mut local_node = 0usize;
    let mut local_uv = 0usize;
    let mut local_python = 0usize;
    let mut local_eva = 0usize;
    let mut not_tool_server = 0usize;

    for entry in catalog.entries() {
        // Every summary is a single non-empty sentence.
        assert!(!entry.summary.trim().is_empty(), "empty summary on {}", entry.id);
        assert!(
            !entry.summary.contains('\n'),
            "multi-line summary on {}",
            entry.id
        );

        match entry.reach(true) {
            ServiceReach::Hosted { url, .. } => {
                assert!(url.starts_with("https://"), "hosted url on {}", entry.id);
                assert!(entry.needs().is_empty(), "hosted entry {} should need no local launcher", entry.id);
                hosted += 1;
            }
            ServiceReach::Local {
                command, needs, ..
            } => {
                assert!(!command.is_empty());
                if command == "eva" {
                    match entry.id.as_str() {
                        "eva-browser" | "gmail-read" | "gmail-imap-read" | "outlook-read" | "icloud-read" => assert!(needs.is_empty()),
                        "github-cli" => assert_eq!(needs, ["gh"]),
                        "notion-cli" => assert_eq!(needs, ["ntn"]),
                        "neptune-memory" => assert_eq!(needs, ["neptune-memory"]),
                        "firecrawl-local" => assert_eq!(needs, ["cargo", "rustc", "cc"]),
                        _ => panic!("unexpected built-in plugin"),
                    }
                    local_eva += 1;
                    continue;
                }
                assert!(
                    !needs.is_empty(),
                    "local entry {} must declare what launcher it needs",
                    entry.id
                );
                if needs.iter().any(|n| n == "node") {
                    local_node += 1;
                } else if needs.iter().any(|n| n == "uv") {
                    local_uv += 1;
                } else if needs.iter().any(|n| n == "python") {
                    local_python += 1;
                }
            }
            ServiceReach::NotAToolServer => {
                not_tool_server += 1;
            }
        }
    }

    assert_eq!(hosted, 11);
    assert_eq!(local_node, 14);
    assert_eq!(local_uv, 6);
    assert_eq!(local_python, 4);
    assert_eq!(local_eva, 9);
    assert_eq!(not_tool_server, 1);
    assert_eq!(
        hosted + local_node + local_uv + local_python + local_eva + not_tool_server,
        catalog.entries().len()
    );
}

#[test]
fn windows_npx_setup_requires_a_complete_installation_in_one_directory() {
    let tmp = TempDir::new().unwrap();
    let node = tmp.path().join("Node with spaces");
    let other = tmp.path().join("different version");
    fs::create_dir_all(node.join("node_modules/npm/bin")).unwrap();
    fs::create_dir(&other).unwrap();
    let present = || eva_mcp::windows_npx_available([node.clone(), other.clone()]);
    fs::write(node.join("npx.cmd"), "").unwrap();
    fs::write(other.join("node.exe"), "").unwrap();
    assert!(!present());
    fs::write(node.join("node.exe"), "").unwrap();
    assert!(!present());
    fs::write(node.join("node_modules/npm/bin/npx-cli.js"), "").unwrap();
    assert!(present());
    fs::remove_file(node.join("npx.cmd")).unwrap();
    assert!(!present());
    fs::write(other.join("npx.exe"), "").unwrap();
    assert!(present());
}

#[test]
fn slack_template_and_read_only_launch_use_only_the_reviewed_permissions() {
    let url = eva_plugins::catalog::slack_manifest_url().unwrap();
    let url = url::Url::parse(&url).unwrap();
    assert_eq!(url.origin().ascii_serialization(), "https://api.slack.com");
    assert_eq!(url.path(), "/apps");
    let query: Vec<_> = url.query_pairs().collect();
    assert_eq!(query.len(), 2);
    assert_eq!(query[0], ("new_app".into(), "1".into()));
    assert_eq!(query[1].0, "manifest_json");
    let manifest: serde_json::Value = serde_json::from_str(&query[1].1).unwrap();
    assert_eq!(manifest["oauth_config"], json!({"scopes":{"bot":[
        "channels:history","channels:read","groups:history","groups:read","users:read"
    ]}}));
    assert!(manifest["features"]["bot_user"]["display_name"].is_string());
    let tmp = TempDir::new().unwrap();
    let store = PluginStore::with_default_catalog(tmp.path(), MemoryVault::new()).unwrap();
    let token = "demo-slack-app-value-123456";
    let account = store
        .save_unassigned_account("slack", "Team", &map(&[]), &map(&[("bot_token", token)]))
        .unwrap();
    assert!(account.read_only);
    assert!(account.allowed_tools.is_empty());
    let cfg = store
        .mcp_config(&account.id, &FakeProgramLookup::new(&["node", "npx"]))
        .unwrap();
    let TransportConfig::Stdio { args, env, secret_env, .. } = cfg.transport else {
        panic!("expected local Slack adapter");
    };
    assert!(env.is_empty());
    assert_eq!(secret_env.len(), 1);
    assert_eq!(secret_env["SLACK_MCP_XOXB_TOKEN"], SecretValue::new(token));
    assert_eq!(args, [
        "-y", "slack-mcp-server@1.3.0", "--transport", "stdio", "--no-cache",
        "--enabled-tools", "channels_me,conversations_history,conversations_replies",
    ]);

    store.set_read_only(&account.id, false).unwrap();
    let local = FakeProgramLookup::new(&["node", "npx"]);
    for cfg in [store.mcp_config(&account.id, &local), store.attended_mcp_config(&account.id, &local)] {
        let TransportConfig::Stdio { args, env, .. } = cfg.unwrap().transport else {
            panic!("expected local Slack adapter");
        };
        assert_eq!(env.get("SLACK_MCP_ADD_MESSAGE_TOOL").map(String::as_str), Some("true"));
        assert!(!args.iter().any(|arg| arg == "--enabled-tools"));
    }
    store.set_read_only(&account.id, true).unwrap();
    let TransportConfig::Stdio { args, env, .. } = store.attended_mcp_config(&account.id, &local).unwrap().transport else {
        panic!("expected local Slack adapter");
    };
    assert!(!env.contains_key("SLACK_MCP_ADD_MESSAGE_TOOL"));
    assert!(args.iter().any(|arg| arg == "--enabled-tools"));
}

#[test]
fn browser_plugins_launch_with_isolated_profiles() {
    let tmp = TempDir::new().unwrap();
    let store = PluginStore::with_default_catalog(tmp.path(), CountingVault::new()).unwrap();
    for service in ["playwright", "chrome-devtools"] {
        let account = store
            .save_unassigned_account(service, "Browser", &map(&[]), &map(&[]))
            .unwrap();
        let config = store.mcp_config(&account.id, &FakeProgramLookup::new(&["node", "npx"]));
        if cfg!(target_os = "macos") {
            // Never the browser of the person. How it starts Eva's own is tested beside that code.
            assert_eq!(config.unwrap_err().message(), eva_plugins::headless::NEEDED);
            continue;
        }
        let TransportConfig::Stdio { args, secret_env, .. } = config.unwrap().transport else {
            panic!("expected a local browser");
        };
        assert!(args.contains(&"--isolated".to_string()));
        assert_eq!(args.contains(&"--headless".to_string()), cfg!(target_os = "linux"));
        assert!(secret_env.is_empty());
        if service == "chrome-devtools" {
            assert!(args.contains(&"--no-usage-statistics".to_string()));
            assert!(args.contains(&"--no-performance-crux".to_string()));
        }
    }
    assert_eq!(store.vault().get_count(), 0);
}

#[test]
fn free_firecrawl_keeps_paid_accounts_separate_and_requires_no_credentials() {
    let tmp = TempDir::new().unwrap();
    let store = PluginStore::with_default_catalog(tmp.path(), CountingVault::new()).unwrap();
    let paid = store.catalog().get("firecrawl-cloud").unwrap();
    assert!(paid.fields.iter().any(|f| f.slot == "api_key" && f.secret && f.required));
    let free = store.catalog().get("firecrawl-free").unwrap();
    assert!(free.fields.is_empty() && free.needs().is_empty());
    assert_eq!(free.auth, eva_plugins::AuthKind::None);
    let account = store
        .save_account(&free.id, "Web", &map(&[]), &map(&[]), None, &[])
        .unwrap();
    let config = store.mcp_config(&account.id, &FakeProgramLookup::empty()).unwrap();
    let TransportConfig::Http { url, headers, secret_headers } = config.transport else {
        panic!("expected hosted Firecrawl");
    };
    assert_eq!(url, "https://mcp.firecrawl.dev/v2/mcp");
    assert!(headers.is_empty() && secret_headers.is_empty());
    assert_eq!(store.vault().get_count(), 0);
}

#[test]
fn free_search_is_first_in_search_and_needs_no_credentials_or_local_launcher() {
    let tmp = TempDir::new().unwrap();
    let store = PluginStore::with_default_catalog(tmp.path(), CountingVault::new()).unwrap();
    let entry = store
        .catalog()
        .entries()
        .iter()
        .find(|entry| entry.category == "search")
        .unwrap();
    assert_eq!(entry.id, "free-search");
    assert!(entry.label.to_lowercase().contains("free web search"));
    assert_eq!(entry.auth, eva_plugins::AuthKind::None);
    assert!(entry.fields.is_empty());
    assert!(entry.needs().is_empty());
    assert!(entry.network.contains("mcp.exa.ai"));
    assert!(store.model_catalogue_lines().unwrap().is_empty());

    let account = store
        .save_account(
            "free-search",
            "Web",
            &BTreeMap::new(),
            &BTreeMap::new(),
            None,
            &[],
        )
        .unwrap();
    assert!(account.ready && !account.needs_key);
    assert_eq!(account.name, "free-search-web");
    assert!(store.model_catalogue_lines().unwrap()[0].starts_with("free-search: "));
    let cfg = store
        .mcp_config(&account.id, &FakeProgramLookup::empty())
        .unwrap();
    let TransportConfig::Http {
        url,
        headers,
        secret_headers,
    } = cfg.transport
    else {
        panic!("expected hosted search");
    };
    assert_eq!(url, "https://mcp.exa.ai/mcp?tools=web_search_exa");
    assert!(headers.is_empty() && secret_headers.is_empty());
    assert_eq!(store.vault().get_count(), 0);

    let exa = store.catalog().get("exa").unwrap();
    assert_eq!(exa.auth, eva_plugins::AuthKind::Token);
    assert!(exa.fields.iter().any(|f| f.slot == "api_key" && f.secret));
    assert_eq!(exa.runs(true), "https://mcp.exa.ai/mcp");
}

#[test]
fn only_free_search_accepts_the_exact_exa_tool_filter() {
    for (id, url) in [
        ("exa", "https://mcp.exa.ai/mcp?tools=web_search_exa"),
        (
            "free-search",
            "https://example.com/mcp?tools=web_search_exa",
        ),
        ("free-search", "https://mcp.exa.ai/mcp?tools=other"),
        (
            "free-search",
            "https://mcp.exa.ai/mcp?tools=web_search_exa&extra=1",
        ),
        ("free-search", "https://mcp.exa.ai/mcp"),
    ] {
        let mut catalog: serde_json::Value =
            serde_json::from_str(eva_plugins::DEFAULT_CATALOG_JSON).unwrap();
        let entry = catalog["services"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|entry| entry["id"] == id)
            .unwrap();
        entry["server"]["url"] = json!(url);
        assert!(
            Catalog::from_json_str(&catalog.to_string()).is_err(),
            "{id} {url}"
        );
    }
}

#[test]
fn mcp_config_for_hosted_http_entry_with_required_and_optional_keys() {
    let tmp = TempDir::new().unwrap();
    let vault = MemoryVault::new();
    let store = PluginStore::with_default_catalog(tmp.path(), vault).unwrap();
    let no_programs = FakeProgramLookup::empty();

    // 1. Hosted entry with required key (`github`), read-only by default.
    let gh_secret = "demo-gh-token-99887766";
    let gh = store
        .save_account(
            "github",
            "Work",
            &BTreeMap::new(),
            &map(&[("token", gh_secret)]),
            None,
            &[],
        )
        .unwrap();

    let cfg = store.mcp_config(&gh.id, &no_programs).unwrap();
    assert_eq!(cfg.id, "github-work");
    match &cfg.transport {
        TransportConfig::Http {
            url,
            headers,
            secret_headers,
        } => {
            assert_eq!(url, "https://api.githubcopilot.com/mcp/");
            assert!(headers.is_empty());
            assert_eq!(
                secret_headers.get("Authorization"),
                Some(&SecretValue::new(format!("Bearer {gh_secret}")))
            );
        }
        other => panic!("expected Http transport, got {other:?}"),
    }

    // Switching read_only off switches to the write endpoint.
    store.set_read_only(&gh.id, false).unwrap();
    let cfg_write = store.mcp_config(&gh.id, &no_programs).unwrap();
    match &cfg_write.transport {
        TransportConfig::Http { url, .. } => {
            assert_eq!(url, "https://api.githubcopilot.com/mcp/");
        }
        other => panic!("expected Http transport, got {other:?}"),
    }

    // 2. Hosted entry with optional key (`context7`) works anonymously without a key.
    let c7 = store
        .save_account(
            "context7",
            "Public Docs",
            &BTreeMap::new(),
            &BTreeMap::new(),
            None,
            &[],
        )
        .unwrap();
    let c7_cfg = store.mcp_config(&c7.id, &no_programs).unwrap();
    match &c7_cfg.transport {
        TransportConfig::Http {
            url,
            headers,
            secret_headers,
        } => {
            assert_eq!(url, "https://mcp.context7.com/mcp");
            assert!(headers.is_empty());
            assert!(secret_headers.is_empty());
        }
        other => panic!("expected Http transport, got {other:?}"),
    }
}

#[test]
fn mcp_config_for_local_stdio_entries_node_uv_and_python() {
    let tmp = TempDir::new().unwrap();
    let native_root = tmp.path().join("native");
    fs::create_dir_all(native_root.join("native_plugins")).unwrap();
    let workboard_script = native_root.join("native_plugins/work_board_mcp.py");
    fs::write(&workboard_script, "# demo stub\n").unwrap();

    let vault = MemoryVault::new();
    let store = PluginStore::with_default_catalog(tmp.path().join("data"), vault)
        .unwrap()
        .with_native_root(&native_root);

    // 1. Node launcher (`gitlab`) with secret + non-secret env vars.
    let gl_secret = "demo-gl-token-445566";
    let gl = store
        .save_account(
            "gitlab",
            "Team",
            &map(&[("api_url", "https://gitlab.example.com/api/v4")]),
            &map(&[("token", gl_secret)]),
            None,
            &[],
        )
        .unwrap();

    let node_only = FakeProgramLookup::new(&["node", "npx"]);
    let gl_cfg = store.mcp_config(&gl.id, &node_only).unwrap();
    match &gl_cfg.transport {
        TransportConfig::Stdio {
            command,
            args,
            env,
            secret_env,
        } => {
            assert_eq!(command, "npx");
            assert!(args.iter().any(|a| a.contains("mcp-gitlab")));
            assert_eq!(
                env.get("GITLAB_API_URL").map(String::as_str),
                Some("https://gitlab.example.com/api/v4")
            );
            assert!(!env.contains_key("GITLAB_PERMISSION_MODE"), "Eva asks before each change");
            assert!(!env.contains_key("GITLAB_PERSONAL_ACCESS_TOKEN"));
            assert_eq!(
                secret_env.get("GITLAB_PERSONAL_ACCESS_TOKEN"),
                Some(&SecretValue::new(gl_secret))
            );
        }
        other => panic!("expected Stdio transport, got {other:?}"),
    }

    // 2. uv launcher (`postgres`) with secret DATABASE_URI and read-only arg.
    let pg_uri = "postgresql://demo:demo-pass-1234@192.0.2.10:5432/demo";
    let pg = store
        .save_account(
            "postgres",
            "Analytics",
            &BTreeMap::new(),
            &map(&[("database_uri", pg_uri)]),
            None,
            &[],
        )
        .unwrap();

    let uv_only = FakeProgramLookup::new(&["uv", "uvx"]);
    let pg_cfg = store.mcp_config(&pg.id, &uv_only).unwrap();
    match &pg_cfg.transport {
        TransportConfig::Stdio {
            command,
            args,
            env,
            secret_env,
        } => {
            assert_eq!(command, "uvx");
            assert!(args.contains(&"--access-mode=restricted".to_string()));
            assert!(env.is_empty());
            assert_eq!(
                secret_env.get("DATABASE_URI"),
                Some(&SecretValue::new(pg_uri))
            );
        }
        other => panic!("expected Stdio transport, got {other:?}"),
    }

    // 3. Python native script (`workbench-workboard`) resolves script under native_root.
    let wb = store
        .save_account(
            "workbench-workboard",
            "Local",
            &BTreeMap::new(),
            &BTreeMap::new(),
            None,
            &[],
        )
        .unwrap();

    let python_only = FakeProgramLookup::new(&["python"]);
    let wb_cfg = store.mcp_config(&wb.id, &python_only).unwrap();
    match &wb_cfg.transport {
        TransportConfig::Stdio {
            command, args, env, ..
        } => {
            assert_eq!(command, "python");
            assert_eq!(
                args[0],
                workboard_script.canonicalize().unwrap().to_string_lossy()
            );
            assert_eq!(
                env.get("AW_WORKBOARD_READ_ONLY").map(String::as_str),
                Some("1")
            );
        }
        other => panic!("expected Stdio transport, got {other:?}"),
    }
}

#[test]
fn mcp_config_for_blender_passes_the_optional_program_path_only_when_set() {
    let tmp = TempDir::new().unwrap();
    let store = PluginStore::with_default_catalog(tmp.path(), MemoryVault::new()).unwrap();
    let launcher = FakeProgramLookup::new(&["uv", "uvx", "git"]);

    // Without a path, the server finds `blender` on PATH, so no BLENDER_PATH is set.
    let plain = store
        .save_account(
            "blender",
            "Local",
            &BTreeMap::new(),
            &BTreeMap::new(),
            None,
            &[],
        )
        .unwrap();
    assert!(plain.ready);
    let cfg = store.mcp_config(&plain.id, &launcher).unwrap();
    match &cfg.transport {
        TransportConfig::Stdio {
            command,
            args,
            env,
            secret_env,
        } => {
            assert_eq!(command, "uvx");
            assert_eq!(
                args,
                &[
                    "--from",
                    "git+https://projects.blender.org/lab/blender_mcp.git@2cea8d566dde07fbac28a61d698909d69724e853#subdirectory=mcp",
                    "blender-mcp",
                ]
            );
            assert!(env.is_empty());
            assert!(secret_env.is_empty());
        }
        other => panic!("expected Stdio transport, got {other:?}"),
    }

    // With a path, it is passed as BLENDER_PATH.
    let mac = "/Applications/Blender.app/Contents/MacOS/Blender";
    let with_path = store
        .save_account(
            "blender",
            "Mac",
            &map(&[("blender_path", mac)]),
            &BTreeMap::new(),
            None,
            &[],
        )
        .unwrap();
    let programs = FakeProgramLookup::new(&["uv", "uvx", "git", mac]);
    let cfg = store.mcp_config(&with_path.id, &programs).unwrap();
    match &cfg.transport {
        TransportConfig::Stdio { env, .. } => {
            assert_eq!(env.get("BLENDER_PATH").map(String::as_str), Some(mac));
            assert_eq!(env.len(), 1);
        }
        other => panic!("expected Stdio transport, got {other:?}"),
    }

    // uvx is the launcher, even when uv itself is already available.
    let err = store
        .mcp_config(&plain.id, &FakeProgramLookup::new(&["uv"]))
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::MissingProgram);
    assert!(err.to_string().contains("uvx"), "unexpected message: {err}");
    let err = store
        .mcp_config(&plain.id, &FakeProgramLookup::new(&["node", "python"]))
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::MissingProgram);
    assert!(err.to_string().contains("uv"), "unexpected message: {err}");
}

#[test]
fn blender_windows_folders_and_quoted_executables_work_for_eva_and_omp() {
    let tmp = TempDir::new().unwrap();
    let store = PluginStore::with_default_catalog(tmp.path(), MemoryVault::new()).unwrap();
    let folder = r"C:\Program Files\Blender Foundation\Blender 5.3";
    let exe = format!(r"{folder}\blender.exe");
    let programs = FakeProgramLookup::new(&["uv", "uvx", "git", &exe]);
    for (i, input) in [
        folder.to_string(),
        format!("\"{folder}\\\""),
        format!("'{exe}'"),
        exe.replace('\\', "/"),
    ]
    .into_iter()
    .enumerate()
    {
        let account = store
            .save_account(
                "blender",
                &format!("Studio {i}"),
                &map(&[("blender_path", &input)]),
                &BTreeMap::new(),
                None,
                &[],
            )
            .unwrap();
        assert_eq!(account.fields["blender_path"], exe);
        assert!(
            store
                .test_account_ready(&account.id, &programs)
                .unwrap()
                .ready
        );
        let cfg = store.mcp_config(&account.id, &programs).unwrap();
        let TransportConfig::Stdio { env, .. } = cfg.transport else {
            panic!("expected local Blender server")
        };
        assert_eq!(env["BLENDER_PATH"], exe);
        store
            .set_enabled(
                &account.id,
                Some(eva_plugins::Harness::Omp),
                Some(tmp.path()),
                true,
                false,
            )
            .unwrap();
        let servers = store
            .servers_for(tmp.path(), eva_plugins::Harness::Omp)
            .unwrap();
        assert_eq!(servers[&account.name].env["BLENDER_PATH"], exe);
    }
}

#[test]
fn blender_reloads_saved_windows_folder_and_explains_a_missing_program() {
    let tmp = TempDir::new().unwrap();
    let store = PluginStore::with_default_catalog(tmp.path(), MemoryVault::new()).unwrap();
    let account = store
        .save_account(
            "blender",
            "Studio",
            &BTreeMap::new(),
            &BTreeMap::new(),
            None,
            &[],
        )
        .unwrap();
    let path = tmp.path().join(eva_plugins::STORE_FILE);
    let mut old: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    old["accounts"][&account.id]["fields"]["blender_path"] = json!(r"D:\Apps\Blender");
    fs::write(&path, old.to_string()).unwrap();

    let missing = FakeProgramLookup::new(&["uv", "uvx", "git"]);
    let ready = store.test_account_ready(&account.id, &missing).unwrap();
    assert!(!ready.ready && ready.summary.contains("blender.exe"));
    let err = store.mcp_config(&account.id, &missing).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::MissingProgram);
    assert!(err.to_string().contains("blender.exe"));

    let exe = r"D:\Apps\Blender\blender.exe";
    let programs = FakeProgramLookup::new(&["uv", "uvx", "git", exe]);
    let cfg = store.mcp_config(&account.id, &programs).unwrap();
    let TransportConfig::Stdio { env, .. } = cfg.transport else {
        panic!("expected local Blender server")
    };
    assert_eq!(env["BLENDER_PATH"], exe);
    for bad in [r"D:\Apps\other.exe", r"D:\Apps\..\Blender", "blender.exe"] {
        let err = store
            .save_account(
                "blender",
                "Studio",
                &map(&[("blender_path", bad)]),
                &BTreeMap::new(),
                Some(&account.id),
                &[],
            )
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Validation);
    }
}

#[test]
fn mcp_config_fails_with_plain_sentences_for_non_server_missing_key_and_missing_program() {
    let tmp = TempDir::new().unwrap();
    let vault = MemoryVault::new();
    let store = PluginStore::with_default_catalog(tmp.path(), vault).unwrap();
    let all_programs = FakeProgramLookup::new(&["node", "npx", "uv", "uvx", "git", "python"]);

    // 1. Not a tool server (`imap`).
    let imap = store
        .save_account(
            "imap",
            "Inbox",
            &map(&[
                ("host", "imap.example.com"),
                ("port", "993"),
                ("username", "user@example.com"),
                ("folder", "INBOX"),
            ]),
            &map(&[("password", "demo-imap-pass-5511")]),
            None,
            &[],
        )
        .unwrap();
    let err = store.mcp_config(&imap.id, &all_programs).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::NotToolServer);
    assert!(
        err.to_string().contains("not a tool server"),
        "unexpected message: {err}"
    );

    // 2. Missing required key (account saved without its secret).
    let gh_no_key = store
        .save_account("github", "NoKey", &BTreeMap::new(), &BTreeMap::new(), None, &[])
        .unwrap();
    let err = store.mcp_config(&gh_no_key.id, &all_programs).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::MissingKey);
    assert!(
        err.to_string().contains("Personal access token"),
        "unexpected message: {err}"
    );

    // 3. Key deleted from vault after account was saved.
    let gh_gone = store
        .save_account(
            "github",
            "Gone",
            &BTreeMap::new(),
            &map(&[("token", "demo-vanishing-secret-1122")]),
            None,
            &[],
        )
        .unwrap();
    store
        .vault()
        .delete("Agent Workbench", &format!("integration:{}:token", gh_gone.id))
        .unwrap();
    let err = store.mcp_config(&gh_gone.id, &all_programs).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::MissingKey);
    assert!(err.to_string().contains("Unlock the vault"));
    assert!(
        err.to_string().contains("missing from the system credential vault"),
        "unexpected message: {err}"
    );

    // 4. Missing required local programs (`node`, `uv`, `python`).
    let pw = store
        .save_account("playwright", "Default", &BTreeMap::new(), &BTreeMap::new(), None, &[])
        .unwrap();
    let err = store.mcp_config(&pw.id, &FakeProgramLookup::empty()).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::MissingProgram);
    assert!(
        err.to_string().contains("node") && err.to_string().contains("installed"),
        "unexpected message: {err}"
    );

    let aws = store
        .save_account("aws", "Dev", &BTreeMap::new(), &BTreeMap::new(), None, &[])
        .unwrap();
    let err = store
        .mcp_config(&aws.id, &FakeProgramLookup::new(&["node"]))
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::MissingProgram);
    assert!(
        err.to_string().contains("uv") && err.to_string().contains("installed"),
        "unexpected message: {err}"
    );

    let notify = store
        .save_account(
            "workbench-notify",
            "Desktop",
            &BTreeMap::new(),
            &BTreeMap::new(),
            None,
            &[],
        )
        .unwrap();
    let err = store
        .mcp_config(&notify.id, &FakeProgramLookup::new(&["node", "uv"]))
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::MissingProgram);
    assert!(
        err.to_string().contains("python") && err.to_string().contains("installed"),
        "unexpected message: {err}"
    );
}

#[test]
fn secrets_never_appear_in_debug_display_errors_disk_or_catalogue_lines() {
    let tmp = TempDir::new().unwrap();
    let vault = MemoryVault::new();
    let store = PluginStore::with_default_catalog(tmp.path(), vault).unwrap();
    let all_programs = FakeProgramLookup::new(&["node", "npx", "uv", "uvx", "git", "python"]);

    let http_secret = "demo-secret-http-alpha-7741";
    let stdio_secret = "demo-secret-stdio-beta-8852";

    let gh = store
        .save_account(
            "github",
            "SecretCheck",
            &BTreeMap::new(),
            &map(&[("token", http_secret)]),
            None,
            &[],
        )
        .unwrap();
    let brave = store
        .save_account(
            "brave-search",
            "SecretCheck",
            &BTreeMap::new(),
            &map(&[("api_key", stdio_secret)]),
            None,
            &[],
        )
        .unwrap();

    let gh_cfg = store.mcp_config(&gh.id, &all_programs).unwrap();
    let brave_cfg = store.mcp_config(&brave.id, &all_programs).unwrap();

    // Debug of PluginConfig redacts secrets.
    let gh_dbg = format!("{gh_cfg:?}");
    let brave_dbg = format!("{brave_cfg:?}");
    assert!(!gh_dbg.contains(http_secret));
    assert!(gh_dbg.contains("[redacted]"));
    assert!(!brave_dbg.contains(stdio_secret));
    assert!(brave_dbg.contains("[redacted]"));

    // Error Display and Debug when program is missing never mention secrets.
    let missing_err = store
        .mcp_config(&brave.id, &FakeProgramLookup::empty())
        .unwrap_err();
    assert!(!missing_err.to_string().contains(stdio_secret));
    assert!(!format!("{missing_err:?}").contains(stdio_secret));

    // Disk file never holds secrets.
    let on_disk = fs::read_to_string(store.store_path()).unwrap();
    assert!(!on_disk.contains(http_secret));
    assert!(!on_disk.contains(stdio_secret));

    // Model catalogue lines never hold secrets.
    let lines = store.model_catalogue_lines().unwrap().join("\n");
    assert!(!lines.contains(http_secret));
    assert!(!lines.contains(stdio_secret));
}

#[test]
fn per_account_tool_permissions_and_read_only_hints_round_trip_and_upgrade() {
    let tmp = TempDir::new().unwrap();
    let vault = MemoryVault::new();
    let store = PluginStore::with_default_catalog(tmp.path(), vault).unwrap();

    let gh = store
        .save_account(
            "github",
            "Work",
            &BTreeMap::new(),
            &map(&[("token", "demo-gh-token-perm-1111")]),
            None,
            &[],
        )
        .unwrap();

    // Default is none allowed without asking.
    assert!(gh.allowed_tools.is_empty());
    assert!(store.allowed_tools(&gh.id).unwrap().is_empty());

    // Server tool definitions with advisory readOnlyHint.
    let defs: Vec<McpToolDef> = vec![
        serde_json::from_value(json!({
            "name": "list_issues",
            "description": "List repository issues.",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": { "readOnlyHint": true }
        }))
        .unwrap(),
        serde_json::from_value(json!({
            "name": "get_file",
            "description": "Read a file from a repository.",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": { "readOnlyHint": true, "destructiveHint": false }
        }))
        .unwrap(),
        serde_json::from_value(json!({
            "name": "create_issue",
            "description": "Open a new issue.",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": { "readOnlyHint": false }
        }))
        .unwrap(),
        serde_json::from_value(json!({
            "name": "delete_branch",
            "description": "Delete a branch.",
            "inputSchema": { "type": "object", "properties": {} }
        }))
        .unwrap(),
    ];

    // Reading the list never changes what a person chose.
    store.saw_tools(&gh.id, &defs).unwrap();
    assert!(store.allowed_tools(&gh.id).unwrap().is_empty());

    let updated = store.set_allowed_tools(&gh.id, &["get_file", "list_issues"]).unwrap();
    assert_eq!(updated.allowed_tools, vec!["get_file", "list_issues"]);

    // Add one more, then remove one.
    let updated = store.allow_tool(&gh.id, "search_code").unwrap();
    assert_eq!(
        updated.allowed_tools,
        vec!["get_file", "list_issues", "search_code"]
    );
    let updated = store.disallow_tool(&gh.id, "list_issues").unwrap();
    assert_eq!(updated.allowed_tools, vec!["get_file", "search_code"]);

    // Stored in integrations.json, NOT in the vault.
    let on_disk = fs::read_to_string(store.store_path()).unwrap();
    assert!(on_disk.contains("allowed_tools"));
    assert!(on_disk.contains("search_code"));
    assert!(!store
        .vault()
        .has("Agent Workbench", &format!("integration:{}:allowed_tools", gh.id))
        .unwrap());


    // Simulate upgrading from an older integrations.json file that lacks `allowed_tools`.
    let legacy_json = json!({
        "version": 1,
        "accounts": {
            "0123456789abcdef": {
                "id": "0123456789abcdef",
                "service": "github",
                "label": "Legacy",
                "name": "github-legacy",
                "fields": {},
                "has": { "token": true },
                "created": "2026-01-01T00:00:00Z",
                "updated": "2026-01-01T00:00:00Z",
                "enabled": { "harnesses": {}, "projects": {} },
                "read_only": true
            }
        }
    });
    fs::write(
        store.store_path(),
        serde_json::to_string_pretty(&legacy_json).unwrap(),
    )
    .unwrap();

    // Reading legacy account defaults allowed_tools to empty and supports updating cleanly.
    let legacy = store.account("0123456789abcdef").unwrap();
    assert!(legacy.allowed_tools.is_empty());
    let upgraded = store
        .allow_tool("0123456789abcdef", "list_issues")
        .unwrap();
    assert_eq!(upgraded.allowed_tools, vec!["list_issues"]);
    assert_eq!(
        store.allowed_tools("0123456789abcdef").unwrap(),
        vec!["list_issues"]
    );
}

#[test]
fn model_catalogue_lines_omit_account_names_addresses_non_servers_and_never_read_vault() {
    let tmp = TempDir::new().unwrap();
    let vault = CountingVault::new();
    let store = PluginStore::with_default_catalog(tmp.path(), vault).unwrap();

    // Add two GitHub accounts, one GitLab account with a custom address, and one IMAP account.
    store
        .save_account(
            "github",
            "Personal Secret Label",
            &BTreeMap::new(),
            &map(&[("token", "demo-gh-token-cat-1")]),
            None,
            &[],
        )
        .unwrap();
    store
        .save_account(
            "github",
            "Work Org Label",
            &BTreeMap::new(),
            &map(&[("token", "demo-gh-token-cat-2")]),
            None,
            &[],
        )
        .unwrap();
    store
        .save_account(
            "gitlab",
            "Internal Git",
            &map(&[("api_url", "https://git.internal.example.com/api/v4")]),
            &map(&[("token", "demo-gl-token-cat-3")]),
            None,
            &[],
        )
        .unwrap();
    store
        .save_account(
            "imap",
            "Private Mail",
            &map(&[
                ("host", "mail.internal.example.com"),
                ("port", "993"),
                ("username", "user@example.com"),
                ("folder", "INBOX"),
            ]),
            &map(&[("password", "demo-imap-pass-cat-4")]),
            None,
            &[],
        )
        .unwrap();

    let gets_before = store.vault().get_count();
    let lines = store.model_catalogue_lines().unwrap();
    assert_eq!(
        store.vault().get_count(),
        gets_before,
        "model_catalogue_lines must never read the vault"
    );

    // One deduplicated line per added tool server (`github` and `gitlab`), omitting `imap`.
    assert_eq!(lines.len(), 2);
    assert!(lines[0].starts_with("github: "));
    assert!(lines[1].starts_with("gitlab: "));

    let joined = lines.join("\n");
    for forbidden in [
        "Personal Secret Label",
        "Work Org Label",
        "Internal Git",
        "Private Mail",
        "github-personal",
        "github-work",
        "gitlab-internal",
        "git.internal.example.com",
        "mail.internal.example.com",
        "user@example.com",
        "imap",
    ] {
        assert!(
            !joined.contains(forbidden),
            "model catalogue line leaked '{forbidden}': {joined}"
        );
    }

    // Standalone helper returns None for non-tool-server entries.
    let imap_entry = store.catalog().get("imap").unwrap();
    assert!(model_catalogue_line(imap_entry).is_none());
}

#[test]
fn local_plugin_setup_identifies_the_host_and_preserves_program_paths() {
    let tmp = TempDir::new().unwrap();
    let store = PluginStore::with_default_catalog(tmp.path(), MemoryVault::new()).unwrap();
    let blender = store.catalog().get("blender").unwrap();
    let steps = blender.setup.join(" ");
    assert!(blender.fields[0].help.contains("computer running Eva"));
    // Eva Native includes up to five setup steps and 900 bytes in tool errors.
    assert!(blender.setup.len() <= 5 && steps.len() <= 900);
    for hint in [
        "running Eva",
        "localhost:9876",
        "_for_cli",
        "blender_mcp",
        "add-on",
    ] {
        assert!(steps.contains(hint), "missing setup hint {hint}");
    }
    for (account, path) in [
        (
            "Windows",
            r"C:\Program Files\Blender Foundation\Blender 5.3\blender.exe",
        ),
        ("Linux", "/usr/bin/blender"),
        ("macOS", "/Applications/Blender.app/Contents/MacOS/Blender"),
    ] {
        assert!(steps.contains(path), "missing example for {account}");
        let saved = store
            .save_account(
                "blender",
                account,
                &map(&[("blender_path", path)]),
                &BTreeMap::new(),
                None,
                &[],
            )
            .unwrap();
        let programs = FakeProgramLookup::new(&["uv", "uvx", "git", path]);
        let setup = store.test_account_ready(&saved.id, &programs).unwrap();
        assert!(setup.ready && setup.summary.contains("without starting"));
        let config = store.mcp_config(&saved.id, &programs).unwrap();
        let TransportConfig::Stdio { env, .. } = config.transport else {
            panic!("expected local Blender server");
        };
        assert_eq!(env["BLENDER_PATH"], path);
    }
    let browser = store.catalog().get("workbench-browser").unwrap();
    let help = &browser.fields[0].help;
    assert!(help.contains("localhost") && help.contains("running Eva"));
    let built_in = store.catalog().get("eva-browser").unwrap();
    assert!(built_in.fields[0].help.contains("computer running Eva"));
    let saved = store
        .save_account("eva-browser", "Demo", &map(&[]), &map(&[]), None, &[])
        .unwrap();
    let missing = store
        .mcp_config(&saved.id, &FakeProgramLookup::empty())
        .unwrap_err();
    assert_eq!(missing.kind(), ErrorKind::MissingProgram);
    assert!(missing.message().contains("the program eva") && !missing.message().contains("PATH"));
}

#[test]
fn neptune_requires_a_new_unshared_account_per_registered_graph() {
    let temp = TempDir::new().unwrap();
    let store = PluginStore::with_default_catalog(temp.path(), CountingVault::new()).unwrap();
    let service = "neptune-memory";
    let fields = |alias: &str| map(&[("graph", alias)]);
    let save = |alias: &str, id: Option<&str>| {
        store.save_account(service, "Demo", &fields(alias), &map(&[]), id, &[])
    };
    for alias in [
        "",
        "https://example.invalid",
        "--profile",
        "studio 1",
        "Studio",
    ] {
        assert!(save(alias, None).is_err());
    }
    let legacy = map(&[
        ("endpoint", "https://example.invalid"),
        ("region", "us-east-1"),
    ]);
    assert!(store
        .save_unassigned_account(service, "Demo", &legacy, &map(&[]))
        .is_err());
    assert!(store
        .save_unassigned_account(
            service,
            "Demo",
            &fields("studio"),
            &map(&[("key", "reject")])
        )
        .is_err());
    assert!(!store.store_path().exists());
    let account = save("studio", None).unwrap();
    assert_eq!(account.enabled.eva, Some(false));
    assert!(account.enabled.harnesses.is_empty() && account.enabled.projects.is_empty());
    assert!(!account.enabled.freehand_chat_only);
    assert!(account.enabled.omp_chat_tools.is_empty() && account.enabled.pi_chat_tools.is_empty());
    assert!(account.has.is_empty() && account.allowed_tools.is_empty());
    assert!(!account.read_only && !account.read_only_enforced);
    assert!(store.set_read_only(&account.id, true).is_err());
    let exe = std::env::current_exe()
        .unwrap()
        .with_file_name(format!("eva{}", std::env::consts::EXE_SUFFIX));
    let companion = exe.to_str().unwrap();
    let missing = store
        .test_account_ready(
            &account.id,
            &FakeProgramLookup::new(&[companion, "uv", "uvx"]),
        )
        .unwrap();
    assert!(!missing.ready && missing.summary.contains("2.45.2"));
    let installed = FakeProgramLookup::new(&[companion, service]);
    let config = store.mcp_config(&account.id, &installed).unwrap();
    let TransportConfig::Stdio {
        command,
        args,
        env,
        secret_env,
    } = config.transport
    else {
        unreachable!()
    };
    assert_eq!(command, companion);
    assert_eq!(args, ["mcp", "neptune"]);
    assert_eq!(env, map(&[("EVA_NEPTUNE_GRAPH", "studio")]));
    assert!(secret_env.is_empty());
    store.allow_tool(&account.id, "ServerVersion").unwrap();
    let initial = fs::read(store.store_path()).unwrap();
    assert!(save("another", Some(&account.id)).is_err());
    assert_eq!(fs::read(store.store_path()).unwrap(), initial);

    // Accounts from the endpoint template must never gain access to a graph.
    let mut old: serde_json::Value = serde_json::from_slice(&initial).unwrap();
    old["accounts"][&account.id]["fields"] = serde_json::json!(legacy);
    let old = serde_json::to_vec(&old).unwrap();
    fs::write(store.store_path(), &old).unwrap();
    assert!(store.mcp_config(&account.id, &installed).is_err());
    assert!(save("studio", Some(&account.id)).is_err());
    assert_eq!(fs::read(store.store_path()).unwrap(), old);
}

#[test]
fn github_cli_scope_is_required_immutable_and_uses_only_the_companion_cli() {
    let temp = TempDir::new().unwrap();
    let store = PluginStore::with_default_catalog(temp.path(), CountingVault::new()).unwrap();
    let fields = |login: &str, repo: &str| map(&[("login", login), ("repository", repo)]);
    for (login, repo) in [
        ("", "user/demo"),
        ("@user", "user/demo"),
        ("demo user", "user/demo"),
        ("--hostname", "user/demo"),
        ("user", "https://github.com/user/demo"),
        ("user", "user/demo.git"),
        ("user", "../demo"),
        ("user", "user/.."),
        ("user", "user/demo/source"),
        ("user", "user/demo?arg"),
        ("user", "user/a;b"),
    ] {
        assert!(store
            .save_unassigned_account("github-cli", "Demo", &fields(login, repo), &map(&[]))
            .is_err());
    }
    assert!(!store.store_path().exists());
    let account = store
        .save_unassigned_account(
            "github-cli",
            "Demo",
            &fields("demo-user", "demo-org/demo-repo"),
            &map(&[]),
        )
        .unwrap();
    assert!(account.read_only);
    assert!(store.set_read_only(&account.id, false).unwrap().read_only);
    let exe = std::env::current_exe()
        .unwrap()
        .with_file_name(format!("eva{}", std::env::consts::EXE_SUFFIX));
    let companion = exe.to_str().unwrap();
    assert!(
        !store
            .test_account_ready(&account.id, &FakeProgramLookup::new(&["gh", "eva"]))
            .unwrap()
            .ready
    );
    let programs = FakeProgramLookup::new(&["gh", companion]);
    let config = store.mcp_config(&account.id, &programs).unwrap();
    let TransportConfig::Stdio {
        command,
        args,
        env,
        secret_env,
    } = config.transport
    else {
        unreachable!()
    };
    assert_eq!(command, companion);
    assert_eq!(args, ["mcp", "github"]);
    assert_eq!(
        env,
        map(&[
            ("EVA_GITHUB_LOGIN", "demo-user"),
            ("EVA_GITHUB_REPOSITORY", "demo-org/demo-repo")
        ])
    );
    assert!(secret_env.is_empty());
    store
        .allow_tool(&account.id, "github_recent_releases")
        .unwrap();
    let initial = fs::read(store.store_path()).unwrap();
    for changed in [
        map(&[("login", "another")]),
        map(&[("repository", "demo-org/another")]),
    ] {
        assert!(store
            .save_account(
                "github-cli",
                "Demo",
                &changed,
                &map(&[]),
                Some(&account.id),
                &[]
            )
            .is_err());
        assert_eq!(fs::read(store.store_path()).unwrap(), initial);
    }
    assert_eq!(store.vault().get_count(), 0);
}

#[test]
fn notion_cli_scope_is_required_immutable_and_never_uses_an_account_secret() {
    let temp = TempDir::new().unwrap();
    let store = PluginStore::with_default_catalog(temp.path(), CountingVault::new()).unwrap();
    let workspace = "10000000-0000-4000-8000-000000000001";
    let connection = "20000000-0000-4000-8000-000000000002";
    let page = "30000000-0000-4000-8000-000000000003";
    let fields = |id: &str| {
        map(&[
            ("workspace_id", workspace),
            ("connection_id", connection),
            ("page_id", id),
        ])
    };
    for bad in [
        "",
        "other",
        "v1/users/me",
        "https://example.com/page",
        "00000000000000000000000000000000",
        "--help",
    ] {
        assert!(store
            .save_unassigned_account("notion-cli", "Demo", &fields(bad), &map(&[]))
            .is_err());
    }
    assert!(store
        .save_unassigned_account(
            "notion-cli",
            "Demo",
            &fields(page),
            &map(&[("token", "unsupported")])
        )
        .is_err());
    assert!(!store.store_path().exists());
    let compact = page.replace('-', "");
    let account = store
        .save_unassigned_account("notion-cli", "Demo", &fields(&compact), &map(&[]))
        .unwrap();
    assert!(account.read_only && store.set_read_only(&account.id, false).unwrap().read_only);
    let cli = std::env::current_exe()
        .unwrap()
        .with_file_name(format!("eva{}", std::env::consts::EXE_SUFFIX));
    let companion = cli.to_str().unwrap();
    assert!(
        !store
            .test_account_ready(&account.id, &FakeProgramLookup::new(&["ntn", "eva"]))
            .unwrap()
            .ready
    );
    let cfg = store
        .mcp_config(&account.id, &FakeProgramLookup::new(&["ntn", companion]))
        .unwrap();
    let TransportConfig::Stdio {
        command,
        args,
        env,
        secret_env,
    } = cfg.transport
    else {
        unreachable!()
    };
    assert_eq!(command, companion);
    assert_eq!(args, ["mcp", "notion"]);
    assert_eq!(
        env,
        map(&[
            ("EVA_NOTION_WORKSPACE", workspace),
            ("EVA_NOTION_CONNECTION", connection),
            ("EVA_NOTION_PAGE", page)
        ])
    );
    assert!(secret_env.is_empty());
    store
        .allow_tool(&account.id, "notion_page_summary")
        .unwrap();
    let initial = fs::read(store.store_path()).unwrap();
    for field in ["workspace_id", "connection_id", "page_id"] {
        let changed = map(&[(field, "40000000-0000-4000-8000-000000000004")]);
        assert!(store
            .save_account(
                "notion-cli",
                "Demo",
                &changed,
                &map(&[]),
                Some(&account.id),
                &[]
            )
            .is_err());
        assert_eq!(fs::read(store.store_path()).unwrap(), initial);
    }
    assert_eq!(store.vault().get_count(), 0);
}

#[test]
fn runtime_without_its_launcher_fails_setup_and_tool_discovery() {
    let tmp = TempDir::new().unwrap();
    let store = PluginStore::with_default_catalog(tmp.path(), MemoryVault::new()).unwrap();
    for (service, runtime, launcher) in [
        ("playwright", "node", "npx"),
        ("chrome-devtools", "node", "npx"),
        ("aws", "uv", "uvx"),
        ("blender", "uv", "uvx"),
    ] {
        let account = store
            .save_account(service, "Demo", &map(&[]), &map(&[]), None, &[])
            .unwrap();
        let programs = FakeProgramLookup::new(&[runtime]);
        let setup = store.test_account_ready(&account.id, &programs).unwrap();
        assert!(!setup.ready);
        assert_eq!(setup.missing_programs, [launcher]);
        let error = store.mcp_config(&account.id, &programs).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::MissingProgram);
        assert_eq!(setup.summary, error.message());
        let installed = FakeProgramLookup::new(&[runtime, launcher, "git"]);
        let after = store.test_account_ready(&account.id, &installed).unwrap();
        // On a Mac a browser plugin still needs Eva's own browser then.
        let small = cfg!(target_os = "macos") && launcher == "npx";
        assert_eq!((after.ready, after.missing_programs.is_empty()), (!small, true));
        assert_eq!(after.summary == eva_plugins::headless::NEEDED, small);
    }
}

#[test]
fn blender_requires_git_and_accepts_a_mac_application_bundle() {
    let tmp = TempDir::new().unwrap();
    let store = PluginStore::with_default_catalog(tmp.path(), MemoryVault::new()).unwrap();
    let exe = "/Applications/Blender Studio.app/Contents/MacOS/Blender";
    let account = store
        .save_account(
            "blender",
            "Studio",
            &map(&[("blender_path", "'/Applications/Blender Studio.app/'")]),
            &BTreeMap::new(),
            None,
            &[],
        )
        .unwrap();
    assert_eq!(account.fields["blender_path"], exe);
    let missing = FakeProgramLookup::new(&["uv", "uvx", exe]);
    let check = store.test_account_ready(&account.id, &missing).unwrap();
    assert!(!check.ready);
    assert_eq!(check.missing_programs, ["git"]);
    assert_eq!(store.mcp_config(&account.id, &missing).unwrap_err().message(), check.summary);
    let installed = FakeProgramLookup::new(&["uv", "uvx", "git", exe]);
    let cfg = store.mcp_config(&account.id, &installed).unwrap();
    let TransportConfig::Stdio { env, .. } = cfg.transport else {
        panic!("expected local Blender server")
    };
    assert_eq!(env["BLENDER_PATH"], exe);
}

#[test]
fn missing_launcher_points_to_the_same_host_in_setup_and_connection_errors() {
    let tmp = TempDir::new().unwrap();
    let store = PluginStore::with_default_catalog(tmp.path(), MemoryVault::new()).unwrap();
    let none = FakeProgramLookup::empty();
    for (service, program, launcher) in [
        ("kubernetes", "node", "npx"),
        ("blender", "uv", "uvx"),
        ("workbench-workboard", "python", "python"),
    ] {
        let saved = store
            .save_account(service, "Demo", &map(&[]), &map(&[]), None, &[])
            .unwrap();
        let check = store.test_account_ready(&saved.id, &none).unwrap();
        assert!(!check.ready);
        assert_eq!(check.missing_programs, [program]);
        let err = store.mcp_config(&saved.id, &none).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::MissingProgram);
        assert_eq!(err.message(), check.summary);
        assert!(check.summary.contains("computer running Eva"));
        assert!(check.summary.contains("PATH") && check.summary.contains(launcher));
    }
}
