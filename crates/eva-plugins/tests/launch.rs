//! Translated tests from `tests/test_integrations_launch.py`, adapted to pure-data launch planning,
//! plus security checks for secret redaction and non-serialisability.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use eva_plugins::{
    secret_env_var, AccountView, Harness, LaunchPlan, LaunchSecrets, MemoryVault, PluginStore,
    RowStatus, SecretString, Transport, VAULT_SERVICE,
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
fn omp_profile_entries_carry_references_and_session_carries_values() {
    let ctx = HarnessCtx::new();
    let wt = work_token();
    let (_, lab) = ctx.account("gitlab", "work", &wt, &[Harness::Omp], true);

    let entries = ctx.store.omp_entries(&ctx.work, &BTreeSet::new()).unwrap();
    assert_eq!(
        entries["gitlab-work"]
            .env
            .get("GITLAB_PERSONAL_ACCESS_TOKEN")
            .map(String::as_str),
        Some(format!("${{{lab}}}").as_str())
    );
    assert!(!serde_json::to_string(&entries).unwrap().contains(&wt));

    let taken: BTreeSet<String> = ["gitlab-work".to_string()].into_iter().collect();
    assert!(ctx.store.omp_entries(&ctx.work, &taken).unwrap().is_empty());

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
    let all = [Harness::Claude, Harness::Codex, Harness::Pi, Harness::Omp];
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
