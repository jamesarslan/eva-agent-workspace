//! Translated tests from `tests/test_integrations_launch.py`, adapted to pure-data launch planning,
//! plus security checks for secret redaction and non-serialisability.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::path::PathBuf;

use eva_plugins::{
    freehand_acp_entry_from_config, render_mcp_dialect_json, secret_env_var, AccountView,
    FakeProgramLookup, FreehandAcpServer, FreehandNameValue, Harness, LaunchPlan, LaunchSecrets,
    McpDialect, MemoryVault, PluginStore, RowStatus, SecretString, Transport, VAULT_SERVICE,
};
use tempfile::TempDir;

fn work_token() -> String {
    format!("lab-token-{}-launch-work", "W".repeat(14))
}

fn home_token() -> String {
    format!("lab-token-{}-launch-home", "H".repeat(14))
}

fn hub_token() -> String {
    format!("hub-token-{}-launch", "B".repeat(18))
}

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

struct HarnessCtx {
    _dir: TempDir,
    data: PathBuf,
    work: PathBuf,
    store: PluginStore<MemoryVault>,
}

impl HarnessCtx {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let data = dir.path().join("data");
        let work = dir.path().join("work");
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(&work).unwrap();
        let work = fs::canonicalize(&work).unwrap();
        let store = PluginStore::with_default_catalog(&data, MemoryVault::new()).unwrap();
        Self {
            _dir: dir,
            data,
            work,
            store,
        }
    }

    fn account(
        &self,
        service: &str,
        label: &str,
        token: &str,
        harnesses: &[Harness],
        read_only: bool,
    ) -> (AccountView, String) {
        let fields = if service == "gitlab" {
            map(&[("api_url", "https://gitlab.com/api/v4")])
        } else {
            map(&[])
        };
        let view = self
            .store
            .save_account(service, label, &fields, &map(&[("token", token)]), None, &[])
            .unwrap();
        for &h in harnesses {
            self.store
                .set_enabled(&view.id, Some(h), Some(&self.work), true, false)
                .unwrap();
        }
        if !read_only {
            self.store.set_read_only(&view.id, false).unwrap();
        }
        let var = secret_env_var(&view.id, "token");
        (view, var)
    }
}

#[test]
fn claude_code_gets_references_and_session_gets_values() {
    let ctx = HarnessCtx::new();
    let wt = work_token();
    let ht = hub_token();
    let (_, lab) = ctx.account("gitlab", "work", &wt, &[Harness::Claude], true);
    let (_, hub) = ctx.account("github", "work", &ht, &[Harness::Claude], true);

    let plan = ctx
        .store
        .plan_launch(&ctx.work, Harness::Claude, &BTreeSet::new(), true)
        .unwrap();
    assert_eq!(plan.servers, vec!["github-work", "gitlab-work"]);

    let gl = &plan.mcp_servers["gitlab-work"];
    assert_eq!(gl.transport, Some(Transport::Stdio));
    assert_eq!(gl.command.as_deref(), Some("npx"));
    assert_eq!(gl.args, vec!["-y", "@zereight/mcp-gitlab@3.0.0"]);
    assert_eq!(
        gl.env,
        map(&[
            ("GITLAB_API_URL", "https://gitlab.com/api/v4"),
            ("GITLAB_DISABLE_VERSION_CHECK", "true"),
            ("GITLAB_PERMISSION_MODE", "readonly"),
            ("GITLAB_PERSONAL_ACCESS_TOKEN", &format!("${{{lab}}}")),
        ])
    );

    let gh = &plan.mcp_servers["github-work"];
    assert_eq!(gh.transport, Some(Transport::Http));
    assert_eq!(
        gh.url.as_deref(),
        Some("https://api.githubcopilot.com/mcp/readonly")
    );
    assert_eq!(
        gh.headers,
        map(&[("Authorization", &format!("Bearer ${{{hub}}}"))])
    );

    assert_eq!(plan.env.len(), 2);
    assert_eq!(plan.env.get(&lab).unwrap().expose(), wt);
    assert_eq!(plan.env.get(&hub).unwrap().expose(), ht);

    let serialized = serde_json::to_string(&plan.mcp_servers).unwrap();
    assert!(!serialized.contains(&wt));
    assert!(!serialized.contains(&ht));
}

#[test]
fn two_accounts_of_one_service_reach_claude_under_their_own_variables() {
    let ctx = HarnessCtx::new();
    let wt = work_token();
    let ht = home_token();
    let (_, work) = ctx.account("gitlab", "work", &wt, &[Harness::Claude], true);
    let (_, home) = ctx.account("gitlab", "home", &ht, &[Harness::Claude], true);

    let plan = ctx
        .store
        .plan_launch(&ctx.work, Harness::Claude, &BTreeSet::new(), true)
        .unwrap();
    assert_eq!(plan.servers, vec!["gitlab-home", "gitlab-work"]);
    assert_eq!(plan.env.get(&work).unwrap().expose(), wt);
    assert_eq!(plan.env.get(&home).unwrap().expose(), ht);
}

#[test]
fn codex_receives_variable_names_and_values_only_in_its_environment() {
    let ctx = HarnessCtx::new();
    let wt = work_token();
    let ht = hub_token();
    let (_, _lab) = ctx.account("gitlab", "work", &wt, &[Harness::Codex], true);
    let (_, hub) = ctx.account("github", "work", &ht, &[Harness::Codex], false);

    let plan = ctx
        .store
        .plan_launch(&ctx.work, Harness::Codex, &BTreeSet::new(), true)
        .unwrap();
    assert_eq!(plan.servers, vec!["github-work", "gitlab-work"]);

    let flags: Vec<&str> = plan
        .argv
        .chunks(2)
        .map(|pair| {
            assert_eq!(pair[0], "-c");
            pair[1].as_str()
        })
        .collect();
    assert!(flags.contains(&r#"mcp_servers.gitlab-work.env_vars=["GITLAB_PERSONAL_ACCESS_TOKEN"]"#));
    assert!(flags.contains(&r#"mcp_servers.gitlab-work.env.GITLAB_PERMISSION_MODE="readonly""#));
    assert!(flags.contains(&r#"mcp_servers.github-work.url="https://api.githubcopilot.com/mcp/""#));
    assert!(flags.contains(&format!(r#"mcp_servers.github-work.bearer_token_env_var="{hub}""#).as_str()));

    let joined = plan.argv.join(" ");
    assert!(!joined.contains(&wt));
    assert!(!joined.contains(&ht));
    assert_eq!(plan.env.get("GITLAB_PERSONAL_ACCESS_TOKEN").unwrap().expose(), wt);
    assert_eq!(plan.env.get(&hub).unwrap().expose(), ht);
}

#[test]
fn codex_takes_only_one_account_per_variable() {
    let ctx = HarnessCtx::new();
    let wt = work_token();
    let ht = home_token();
    ctx.account("gitlab", "work", &wt, &[Harness::Codex], true);
    ctx.account("gitlab", "home", &ht, &[Harness::Codex], true);

    let plan = ctx
        .store
        .plan_launch(&ctx.work, Harness::Codex, &BTreeSet::new(), true)
        .unwrap();
    assert_eq!(plan.servers, vec!["gitlab-home"]);
    assert_eq!(plan.env.get("GITLAB_PERSONAL_ACCESS_TOKEN").unwrap().expose(), ht);
    assert_eq!(plan.skipped.len(), 1);
    assert_eq!(plan.skipped[0].name, "gitlab-work");
    assert_eq!(
        plan.skipped[0].reason,
        "Codex cannot receive gitlab-work because its variable GITLAB_PERSONAL_ACCESS_TOKEN conflicts with this session."
    );
}

#[test]
fn pi_gets_references_without_type_field() {
    let ctx = HarnessCtx::new();
    let wt = work_token();
    let (_, lab) = ctx.account("gitlab", "work", &wt, &[Harness::Pi], true);

    let plan = ctx
        .store
        .plan_launch(&ctx.work, Harness::Pi, &BTreeSet::new(), true)
        .unwrap();
    assert_eq!(plan.servers, vec!["gitlab-work"]);
    let entry = &plan.mcp_servers["gitlab-work"];
    assert_eq!(entry.transport, None);
    let json = serde_json::to_value(entry).unwrap();
    assert!(json.get("type").is_none());
    assert_eq!(
        entry.env.get("GITLAB_PERSONAL_ACCESS_TOKEN").map(String::as_str),
        Some(format!("${{{lab}}}").as_str())
    );
    assert_eq!(plan.env.get(&lab).unwrap().expose(), wt);
}

#[test]
fn omp_launch_entries_run_evas_server_for_shared_accounts_without_a_key() {
    let ctx = HarnessCtx::new();
    let wt = work_token();
    let (id, _) = {
        let (view, var) = ctx.account("gitlab", "work", &wt, &[Harness::Omp], true);
        (view.id, var)
    };
    let eva = Path::new("/home/user/bin/eva");
    let entries = |name: &str| ctx.store.omp_launch_entries(&[name.to_string()], eva);

    // Turning the account on for OMP projects is not the same as sharing tools with OMP Chat.
    let error = entries("gitlab").unwrap_err();
    assert!(error.message().contains("No 'gitlab' account is shared with OMP."));

    ctx.store.set_allowed_tools(&id, &["list_issues"]).unwrap();
    ctx.store.set_omp_chat_tools(&id, &["list_issues".to_string()]).unwrap();
    for name in [id.as_str(), "GitLab", "work"] {
        let made = entries(name).unwrap();
        assert_eq!(made.keys().collect::<Vec<_>>(), ["gitlab"], "{name}");
        assert_eq!(made["gitlab"].command.as_deref(), Some("/home/user/bin/eva"));
        assert_eq!(made["gitlab"].args, ["mcp", "serve", "--plugins-only", &id]);
        assert_eq!(made["gitlab"].env["EVA_HOME"], ctx.data.to_string_lossy());
        assert!(!serde_json::to_string(&made).unwrap().contains(&wt));
    }
}

#[test]
fn omp_finds_shared_computer_and_project_tools_and_honors_revocation() {
    let ctx = HarnessCtx::new();
    let token = work_token();
    let (project, _) = ctx.account("gitlab", "Project", &token, &[Harness::Omp], true);
    let (global, _) = ctx.account("github", "Shared", &hub_token(), &[], true);
    let other = ctx.data.canonicalize().unwrap();
    let launch = |folder: &Path| ctx.store.omp_folder_entries(folder, Path::new("/home/user/bin/eva")).unwrap();
    assert!(launch(&ctx.work).is_empty());
    ctx.store.set_read_only(&project.id, true).unwrap();
    for account in [&project, &global] {
        ctx.store.set_allowed_tools(&account.id, &["list_issues"]).unwrap();
        ctx.store.set_program(&account.id, eva_plugins::Program::Omp, true).unwrap();
    }
    assert_eq!(launch(&ctx.work).len(), 1);
    assert!(ctx.store.set_omp_all_folders(&project.id, true).is_err());
    ctx.store.set_omp_all_folders(&global.id, true).unwrap();
    let entries = launch(&ctx.work);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries["gitlab"].args[4], format!("--omp-folder={}", ctx.work.display()));
    assert!(entries["gitlab"].args.contains(&"--read-only".into()));
    assert!(!serde_json::to_string(&entries).unwrap().contains(&token));
    assert_eq!(launch(&other).keys().collect::<Vec<_>>(), ["github"]);
    ctx.store.set_enabled(&project.id, Some(Harness::Omp), Some(&ctx.work), false, false).unwrap();
    ctx.store.set_paused(&global.id, true).unwrap();
    assert!(launch(&ctx.work).is_empty());
    assert!(launch(&other).is_empty());
    ctx.store.set_paused(&global.id, false).unwrap();
    ctx.store.toggle_project(&global.id, &ctx.work, true).unwrap();
    ctx.store.toggle_project(&global.id, &ctx.work, false).unwrap();
    assert!(launch(&other).is_empty());
    assert_eq!(ctx.store.omp_chat_accounts().unwrap().len(), 2);
    ctx.store.set_only_for(&global.id, Some(eva_plugins::OnlyFor::Agents(vec!["demo".into()]))).unwrap();
    assert!(ctx.store.omp_launch_entries(&[global.id], Path::new("/home/user/bin/eva")).is_err());
}

#[test]
fn omp_session_carries_values_apart_from_its_entries() {
    let ctx = HarnessCtx::new();
    let wt = work_token();
    let (_, lab) = ctx.account("gitlab", "work", &wt, &[Harness::Omp], true);
    let plan = ctx
        .store
        .plan_launch(&ctx.work, Harness::Omp, &BTreeSet::new(), true)
        .unwrap();
    assert!(plan.argv.is_empty());
    assert_eq!(plan.servers, vec!["gitlab-work"]);
    assert_eq!(plan.env.get(&lab).unwrap().expose(), wt);
}

#[test]
fn agents_that_take_no_servers_never_read_the_vault() {
    let ctx = HarnessCtx::new();
    let wt = work_token();
    for h in [Harness::Hermes, Harness::Opencode, Harness::Omp, Harness::Pi] {
        ctx.account("gitlab", h.id(), &format!("{wt}{}", h.id()), &[h], true);
    }
    let reads = ctx.store.vault().reads();
    for (h, isolated) in [
        (Harness::Hermes, true),
        (Harness::Opencode, true),
        (Harness::Omp, false),
        (Harness::Pi, false),
    ] {
        let plan = ctx
            .store
            .plan_launch(&ctx.work, h, &BTreeSet::new(), isolated)
            .unwrap();
        assert!(plan.servers.is_empty());
        assert!(plan.env.is_empty());
        assert!(!plan.skipped.is_empty());
    }
    assert_eq!(ctx.store.vault().reads(), reads);
}

#[test]
fn review_shows_accounts_without_reading_secrets() {
    let ctx = HarnessCtx::new();
    let wt = work_token();
    let ht = hub_token();
    ctx.account("gitlab", "work", &wt, &[Harness::Claude], true);
    ctx.account("github", "quiet", &ht, &[Harness::Codex], true);
    let empty = ctx
        .store
        .save_account("github", "empty", &map(&[]), &map(&[]), None, &[])
        .unwrap();
    ctx.store
        .set_enabled(&empty.id, Some(Harness::Claude), Some(&ctx.work), true, false)
        .unwrap();

    let reads = ctx.store.vault().reads();
    let rows = ctx
        .store
        .rows(&ctx.work, Harness::Claude, &BTreeSet::new())
        .unwrap();
    assert_eq!(ctx.store.vault().reads(), reads);

    let by_name: BTreeMap<String, _> = rows
        .into_iter()
        .map(|r| (r.server.name.clone(), r))
        .collect();
    assert_eq!(by_name["gitlab-work"].server.origin, "integration");
    assert_eq!(by_name["gitlab-work"].status, RowStatus::Sent);
    assert_eq!(by_name["github-quiet"].status, RowStatus::Off);
    assert_eq!(by_name["github-empty"].status, RowStatus::Skipped);
    assert!(by_name["github-empty"]
        .reason
        .contains("Save the Personal access token of github-empty"));
    assert!(!serde_json::to_string(&by_name).unwrap().contains(&wt));
}

#[test]
fn registered_server_name_wins_over_plugin_account() {
    let ctx = HarnessCtx::new();
    let wt = work_token();
    let ht = hub_token();
    ctx.account("gitlab", "work", &wt, &[Harness::Claude], true);
    ctx.account("github", "work", &ht, &[Harness::Claude], true);

    let taken: BTreeSet<String> = ["gitlab-work".to_string()].into_iter().collect();
    let plan = ctx
        .store
        .plan_launch(&ctx.work, Harness::Claude, &taken, true)
        .unwrap();
    assert_eq!(plan.servers, vec!["github-work"]);
    assert_eq!(plan.skipped.len(), 1);
    assert_eq!(plan.skipped[0].name, "gitlab-work");
    assert!(plan.skipped[0]
        .reason
        .contains("registered server gitlab-work is used instead of the Plugins account"));
    // Secret of the skipped account is never included in env.
    assert!(plan.env.iter().all(|(_, v)| v.expose() != wt));
}

#[test]
fn secret_missing_from_vault_skips_only_that_server() {
    let ctx = HarnessCtx::new();
    let wt = work_token();
    let ht = hub_token();
    let (view, _lab) = ctx.account("gitlab", "work", &wt, &[Harness::Claude], true);
    let (_, hub) = ctx.account("github", "work", &ht, &[Harness::Claude], true);
    ctx.store
        .vault()
        .raw_remove(VAULT_SERVICE, &format!("integration:{}:token", view.id));

    let plan = ctx
        .store
        .plan_launch(&ctx.work, Harness::Claude, &BTreeSet::new(), true)
        .unwrap();
    assert_eq!(plan.servers, vec!["github-work"]);
    assert_eq!(plan.env.len(), 1);
    assert_eq!(plan.env.get(&hub).unwrap().expose(), ht);
    assert!(plan.skipped[0]
        .reason
        .contains("missing from the system credential vault"));
}

#[test]
fn damaged_list_stops_launch_planning() {
    let ctx = HarnessCtx::new();
    ctx.account("gitlab", "work", &work_token(), &[Harness::Claude], true);
    fs::write(ctx.data.join("integrations.json"), "{broken").unwrap();
    let err = ctx
        .store
        .plan_launch(&ctx.work, Harness::Claude, &BTreeSet::new(), true)
        .unwrap_err();
    assert!(err.message().contains("integrations.json"));
}

#[test]
fn folders_without_plugins_accounts_plan_empty() {
    let ctx = HarnessCtx::new();
    let other = ctx._dir.path().join("other");
    fs::create_dir_all(&other).unwrap();
    let (view, _) = ctx.account("gitlab", "work", &work_token(), &[Harness::Claude], true);
    ctx.store
        .set_enabled(&view.id, None, Some(&ctx.work), false, false)
        .unwrap();
    ctx.store
        .set_enabled(&view.id, None, Some(&other), true, false)
        .unwrap();

    let plan = ctx
        .store
        .plan_launch(&ctx.work, Harness::Claude, &BTreeSet::new(), true)
        .unwrap();
    assert!(plan.argv.is_empty());
    assert!(plan.env.is_empty());
    assert!(plan.servers.is_empty());
    assert!(plan.skipped.is_empty());

    fs::remove_file(ctx.data.join("integrations.json")).unwrap();
    let codex = ctx
        .store
        .plan_launch(&ctx.work, Harness::Codex, &BTreeSet::new(), true)
        .unwrap();
    assert!(codex.servers.is_empty());
}

#[test]
fn no_file_under_data_folder_holds_a_secret_and_debug_redacts_secrets() {
    let ctx = HarnessCtx::new();
    let wt = work_token();
    let ht = hub_token();
    let all = [
        Harness::Claude,
        Harness::Codex,
        Harness::Pi,
        Harness::Omp,
        Harness::Freehand,
    ];
    ctx.account("gitlab", "work", &wt, &all, true);
    ctx.account("github", "work", &ht, &all, true);

    for h in Harness::ALL {
        let plan: LaunchPlan = ctx
            .store
            .plan_launch(&ctx.work, h, &BTreeSet::new(), true)
            .unwrap();
        let dbg = format!("{plan:?}");
        assert!(!dbg.contains(&wt), "Debug of LaunchPlan leaked work token for {h:?}");
        assert!(!dbg.contains(&ht), "Debug of LaunchPlan leaked hub token for {h:?}");
        if !plan.env.is_empty() {
            assert!(dbg.contains("[redacted]"));
        }
    }

    // Direct Debug checks on SecretString and LaunchSecrets.
    let ss = SecretString::new(wt.clone());
    assert_eq!(format!("{ss:?}"), "[redacted]");
    let mut ls = LaunchSecrets::new();
    ls.insert("AW_I_TEST_TOKEN".to_string(), ss);
    let ls_dbg = format!("{ls:?}");
    assert!(!ls_dbg.contains(&wt));
    assert!(ls_dbg.contains("AW_I_TEST_TOKEN"));
    assert!(ls_dbg.contains("[redacted]"));

    // Check every file under data_dir for UTF-8 and UTF-16LE encodings of the tokens.
    let wt_u16: Vec<u8> = wt.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let ht_u16: Vec<u8> = ht.encode_utf16().flat_map(u16::to_le_bytes).collect();
    for entry in fs::read_dir(&ctx.data).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            let raw = fs::read(&path).unwrap();
            assert!(!raw.windows(wt.len()).any(|w| w == wt.as_bytes()));
            assert!(!raw.windows(ht.len()).any(|w| w == ht.as_bytes()));
            assert!(!raw.windows(wt_u16.len()).any(|w| w == wt_u16.as_slice()));
            assert!(!raw.windows(ht_u16.len()).any(|w| w == ht_u16.as_slice()));
        }
    }
}

#[test]
fn freehand_acp_and_config_dialects_render_stdio_and_http_safely() {
    let ctx = HarnessCtx::new();
    let wt = work_token();
    let ht = hub_token();
    let (gl_view, lab_var) = ctx.account("gitlab", "work", &wt, &[Harness::Freehand], true);
    let (gh_view, hub_var) = ctx.account("github", "work", &ht, &[Harness::Freehand], true);

    // Vault is never read by freehand_config_entries / freehand_acp_entries.
    let reads_before = ctx.store.vault().reads();
    let fh_cfg = ctx
        .store
        .freehand_config_entries(&ctx.work, &BTreeSet::new())
        .unwrap();
    let fh_acp_tpl = ctx
        .store
        .freehand_acp_entries(&ctx.work, &BTreeSet::new())
        .unwrap();
    assert_eq!(ctx.store.vault().reads(), reads_before);
    assert_eq!(fh_cfg.len(), 2);
    assert_eq!(fh_acp_tpl.len(), 2);

    // Config entries omit `type` and hold `${VAR}` references (never secrets).
    let gl_cfg_entry = &fh_cfg["gitlab-work"];
    assert_eq!(gl_cfg_entry.transport, None);
    assert_eq!(gl_cfg_entry.command.as_deref(), Some("npx"));
    assert_eq!(
        gl_cfg_entry
            .env
            .get("GITLAB_PERSONAL_ACCESS_TOKEN")
            .map(String::as_str),
        Some(format!("${{{lab_var}}}").as_str())
    );
    assert!(!serde_json::to_string(&fh_cfg).unwrap().contains(&wt));
    assert!(!serde_json::to_string(&fh_cfg).unwrap().contains(&ht));

    // plan_launch delivers both servers to FreeHand cleanly.
    let plan = ctx
        .store
        .plan_launch(&ctx.work, Harness::Freehand, &BTreeSet::new(), false)
        .unwrap();
    assert_eq!(plan.servers, vec!["github-work", "gitlab-work"]);
    assert_eq!(plan.env.get(&lab_var).unwrap().expose(), wt);
    assert_eq!(plan.env.get(&hub_var).unwrap().expose(), ht);

    // FreeHand config JSON wrapper uses `mcp_servers` and contains zero raw secrets.
    let cfg_json = plan.freehand_config_json();
    assert!(cfg_json["mcp_servers"]["github-work"]["url"]
        .as_str()
        .is_some());
    assert!(!cfg_json.to_string().contains(&wt));
    assert!(!cfg_json.to_string().contains(&ht));

    // FreeHand ACP template entries use exact `{name, type, ...}` with `{name, value}` lists.
    let specs: Vec<_> = plan.rows.iter().map(|r| r.server.clone()).collect();
    let (acp_json, skipped_acp) = render_mcp_dialect_json(&specs, McpDialect::FreehandAcp);
    assert!(skipped_acp.is_empty());
    let acp_list = acp_json["mcpServers"].as_array().unwrap();
    assert_eq!(acp_list.len(), 2);
    assert_eq!(acp_list[0]["name"], "github-work");
    assert_eq!(acp_list[0]["type"], "http");
    assert_eq!(
        acp_list[0]["headers"][0],
        serde_json::json!({"name": "Authorization", "value": format!("Bearer ${{{hub_var}}}")})
    );
    assert_eq!(acp_list[1]["name"], "gitlab-work");
    assert_eq!(acp_list[1]["type"], "stdio");
    assert_eq!(acp_list[1]["command"], "npx");
    assert!(acp_list[1]["env"].as_array().unwrap().iter().any(|kv| {
        kv["name"] == "GITLAB_PERSONAL_ACCESS_TOKEN" && kv["value"] == format!("${{{lab_var}}}")
    }));
    assert!(!acp_json.to_string().contains(&wt));
    assert!(!acp_json.to_string().contains(&ht));

    let (config_dialect_json, skipped_cfg) =
        render_mcp_dialect_json(&specs, McpDialect::FreehandConfig);
    assert!(skipped_cfg.is_empty());
    assert!(config_dialect_json.get("mcp_servers").is_some());

    // Resolved ACP servers substitute secrets for private in-memory ACP stdio piping.
    let resolved = plan.freehand_acp_servers_resolved();
    assert_eq!(resolved.len(), 2);
    assert_eq!(
        resolved[0],
        FreehandAcpServer::Http {
            name: "github-work".to_string(),
            url: "https://api.githubcopilot.com/mcp/readonly".to_string(),
            headers: vec![FreehandNameValue {
                name: "Authorization".to_string(),
                value: format!("Bearer {ht}"),
            }],
        }
    );
    match &resolved[1] {
        FreehandAcpServer::Stdio {
            name,
            command,
            args,
            env,
        } => {
            assert_eq!(name, "gitlab-work");
            assert_eq!(command, "npx");
            assert!(!args.is_empty());
            assert!(env.contains(&FreehandNameValue {
                name: "GITLAB_PERSONAL_ACCESS_TOKEN".to_string(),
                value: wt.clone(),
            }));
        }
        other => panic!("expected Stdio ACP entry, got {other:?}"),
    }

    // Conversion from `eva_mcp::PluginConfig` matches identical ACP shape.
    let gh_plugin_cfg = ctx
        .store
        .direct_mcp_config(&gh_view.id, &FakeProgramLookup::empty())
        .unwrap();
    let gl_plugin_cfg = ctx
        .store
        .direct_mcp_config(&gl_view.id, &FakeProgramLookup::new(&["node", "npx"]))
        .unwrap();
    assert_eq!(freehand_acp_entry_from_config(&gh_plugin_cfg), resolved[0]);
    assert_eq!(freehand_acp_entry_from_config(&gl_plugin_cfg), resolved[1]);
}
