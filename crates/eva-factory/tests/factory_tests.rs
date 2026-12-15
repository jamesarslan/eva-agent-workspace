//! Unit and integration tests for `eva-factory`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::Utc;
use eva_factory::{
    build_graph, build_graph_with_capabilities, build_wb_run_plan, default_protected_paths,
    parse_wb_capabilities, render_tree, CommandOutput, DeliverConfig, DeliverMode, ExtraStages,
    FactoryError, FactoryHost, FactoryLevel, FactoryRecipe, FactoryState, FactoryStore,
    FolderSyncStatus, LimitsConfig, ProofConfig, RunLedger, SharedFolderRecipe, TrustStore,
    WbCapabilities, WorkLevel, AUTONOMOUS_MARK, RECIPE_VERSION,
};

static COUNTER: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "eva-factory-test-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sample_recipe(folder: &Path) -> FactoryRecipe {
    let checks = vec!["cargo test".to_string(), "gates/run.sh".to_string()];
    let rules = Some("AGENTS.md".to_string());
    let protected_paths = default_protected_paths(&checks, rules.as_deref());
    FactoryRecipe {
        version: RECIPE_VERSION,
        name: "demo".to_string(),
        folder: folder.display().to_string(),
        rules_file: rules,
        checks,
        worker: "auto".to_string(),
        level: FactoryLevel::Guarded,
        repair_passes: 1,
        deliver: DeliverConfig::own_branch(),
        limits: LimitsConfig {
            minutes_per_run: Some(30),
            runs_at_once: Some(2),
            runs_per_day: Some(10),
        },
        plugins: vec!["git".to_string()],
        kits: vec!["rust".to_string()],
        stages: ExtraStages::default(),
        protected_paths,
        proof: ProofConfig::default(),
        notes: Some("Demo factory".to_string()),
        purpose: None,
        planner_model: None,
    }
}

#[test]
fn save_load_list_remove_and_default_protected_paths() {
    let tmp = TempDir::new("crud");
    let eva_home = tmp.path().join("eva-home");
    let repo = tmp.path().join("demo-repo");
    fs::create_dir_all(&repo).unwrap();

    let store = FactoryStore::new(&eva_home);
    let recipe = sample_recipe(&repo);
    assert!(recipe.protected_paths.contains(&".eva/".to_string()));
    assert!(recipe.protected_paths.contains(&"AGENTS.md".to_string()));
    assert!(recipe.protected_paths.contains(&"gates/run.sh".to_string()));
    assert!(recipe
        .protected_paths
        .contains(&".github/workflows/".to_string()));

    let mut state = FactoryState::default();
    store.save(&recipe, &mut state).unwrap();

    assert_eq!(store.list_names().unwrap(), vec!["demo".to_string()]);
    let (loaded, loaded_state) = store.load("demo").unwrap();
    assert_eq!(loaded, recipe);
    assert!(loaded_state.checks_proven);

    store.remove("demo").unwrap();
    assert!(store.list_names().unwrap().is_empty());
    assert!(repo.is_dir(), "removing factory must never delete code folder");
}

#[test]
fn zero_checks_refused_on_save_and_hand_edited_load() {
    let tmp = TempDir::new("no-checks");
    let eva_home = tmp.path().join("eva-home");
    let repo = tmp.path().join("demo-repo");
    fs::create_dir_all(&repo).unwrap();

    let store = FactoryStore::new(&eva_home);
    let mut recipe = sample_recipe(&repo);
    recipe.checks.clear();
    let mut state = FactoryState::default();
    let err = store.save(&recipe, &mut state).unwrap_err();
    assert!(err.0.contains("at least one check"));

    // Save a valid one, then hand-edit factory.toml to remove checks.
    recipe.checks = vec!["cargo test".to_string()];
    store.save(&recipe, &mut state).unwrap();
    let raw = fs::read_to_string(store.recipe_path("demo")).unwrap();
    let edited = raw.replace("checks = [\"cargo test\"]", "checks = []");
    fs::write(store.recipe_path("demo"), edited).unwrap();

    let load_err = store.load("demo").unwrap_err();
    assert!(load_err.0.contains("at least one check"));
}

#[test]
fn newer_recipe_version_is_refused_in_one_sentence() {
    let raw = r#"
version = 99
name = "future"
folder = "/home/user/demo-repo"
checks = ["cargo test"]
future_only_field = { nested = true }
"#;
    let err = FactoryRecipe::from_toml_str(raw).unwrap_err();
    assert!(err.0.contains("99"));
    assert!(err.0.contains("newer"));
    assert!(!err.0.contains('\n'));
}

#[test]
fn keep_in_folder_tamper_ignores_level_and_limits_and_reports_diff() {
    let tmp = TempDir::new("tamper");
    let eva_home = tmp.path().join("eva-home");
    let repo = tmp.path().join("demo-repo");
    fs::create_dir_all(&repo).unwrap();

    let store = FactoryStore::new(&eva_home);
    let mut recipe = sample_recipe(&repo);
    recipe.level = FactoryLevel::Guarded;
    let mut state = FactoryState {
        checks_proven: true,
        keep_in_folder: true,
        folder_checksum: None,
    };
    store.save(&recipe, &mut state).unwrap();

    let folder_file = FactoryStore::folder_recipe_path(&repo);
    assert!(folder_file.is_file());
    let written = fs::read_to_string(&folder_file).unwrap();
    assert!(!written.contains("level"));
    assert!(!written.contains("limits"));

    // Someone tampers with .eva/factory.toml in the code folder to try to raise freedom.
    let tampered = format!(
        "level = \"autonomous\"\n{}\n[limits]\nruns_per_day = 999\n",
        written.replace("worker = \"auto\"", "worker = \"codex\"")
    );
    fs::write(&folder_file, tampered).unwrap();

    match store.check_folder_sync(&recipe, &state).unwrap() {
        FolderSyncStatus::Changed(diff) => {
            assert!(diff.ignored_restricted_keys.contains(&"level".to_string()));
            assert!(diff.ignored_restricted_keys.contains(&"limits".to_string()));
            assert!(diff
                .shareable_changes
                .iter()
                .any(|c| c.contains("worker")));

            let mut updated = recipe.clone();
            updated.apply_shared(&diff.new_shared).unwrap();
            assert_eq!(updated.worker, "codex");
            assert_eq!(updated.level, FactoryLevel::Guarded);
            assert_eq!(updated.limits, recipe.limits);
        }
        other => panic!("expected Changed, got {other:?}"),
    }
}

#[test]
fn trust_store_invalidates_when_command_changes() {
    let tmp = TempDir::new("trust");
    let repo = tmp.path().join("demo-repo");
    fs::create_dir_all(&repo).unwrap();

    let mut trust = TrustStore::default();
    let cmds1 = vec!["cargo test".to_string()];
    let cmds2 = vec!["cargo test --all".to_string()];

    assert!(!trust.is_trusted(&repo, &cmds1));
    trust.record_trust(&repo, &cmds1, Utc::now());
    assert!(trust.is_trusted(&repo, &cmds1));
    assert!(!trust.is_trusted(&repo, &cmds2));
}

#[test]
fn list_baseline_requires_explicit_evidence_for_the_trusted_commands() {
    let tmp = TempDir::new("batch-trust");
    let repo = tmp.path().join("demo-repo");
    fs::create_dir(&repo).unwrap();
    let store = FactoryStore::new(&tmp.path().join("demo-home"));
    let mut recipe = sample_recipe(&repo);
    store.save(&recipe, &mut FactoryState::default()).unwrap();
    assert!(store.trusted_baseline(&recipe).unwrap().is_none());
    let mut trust = TrustStore::default();
    trust.record_trust(&repo, &recipe.checks, Utc::now());
    store.save_trust(&trust).unwrap();
    assert!(store.trusted_baseline(&recipe).unwrap().is_some());
    recipe.checks.reverse();
    assert!(store.trusted_baseline(&recipe).unwrap().is_none());
    recipe.checks.reverse();
    fs::write(store.state_path("demo"), "keep_in_folder = false\n").unwrap();
    assert!(store.load("demo").unwrap().1.checks_proven);
    assert!(store.trusted_baseline(&recipe).unwrap().is_none());
}

#[test]
fn limits_enforced_for_concurrency_and_daily_count() {
    let mut ledger = RunLedger::default();
    let limits = LimitsConfig {
        minutes_per_run: Some(20),
        runs_at_once: Some(1),
        runs_per_day: Some(2),
    };
    let now = Utc::now();

    assert!(ledger.check_limits("demo", &limits, now).is_ok());
    let id1 = ledger.start_run("task 1", now);
    let err_conc = ledger.check_limits("demo", &limits, now).unwrap_err();
    assert!(err_conc.0.contains("runs_at_once"));

    ledger.finish_run(&id1, true, now);
    assert!(ledger.check_limits("demo", &limits, now).is_ok());

    let id2 = ledger.start_run("task 2", now);
    ledger.finish_run(&id2, true, now);
    let err_day = ledger.check_limits("demo", &limits, now).unwrap_err();
    assert!(err_day.0.contains("runs_per_day"));
}

#[test]
fn wb_capabilities_and_command_plan_never_emit_plain_merge() {
    let tmp = TempDir::new("plan");
    let repo = tmp.path().join("demo-repo");
    fs::create_dir_all(&repo).unwrap();

    let old_help = "Usage: wb run <TASK> --repo <REPO> --mode <MODE> --max-loops <N> --verify-cmd <CMD> --merge";
    let old_caps = parse_wb_capabilities(old_help);
    assert!(!old_caps.merge_into);
    assert!(!old_caps.protect);
    assert!(!old_caps.critic);

    let new_help = "Usage: wb run <TASK> --merge-into <BRANCH> --protect <PATH> --critic --reviewers --negative-test --safety <LEVEL>";
    let new_caps = parse_wb_capabilities(new_help);
    assert!(new_caps.merge_into);
    assert!(new_caps.protect);
    assert!(new_caps.critic);
    assert!(new_caps.reviewers);
    assert!(new_caps.negative_test);

    // Guarded with extra stages on old wb: works, emits notices, never --merge.
    let mut recipe = sample_recipe(&repo);
    recipe.stages.critic = true;
    let plan = build_wb_run_plan(Path::new("wb"), &recipe, "Fix bug", &old_caps, Some("main"), WorkLevel::Turbo).unwrap();
    assert!(!plan.args.iter().any(|a| a == "--merge"));
    assert!(plan.args.windows(2).any(|w| w == ["--mode", "hands-on"]));
    assert!(plan.args.windows(2).any(|w| w == ["--max-loops", "1"]));
    assert!(plan
        .args
        .windows(2)
        .any(|w| w == ["--verify-cmd", "cargo test && gates/run.sh"]));
    assert_eq!(plan.notices.len(), 2, "{:?}", plan.notices);
    assert!(plan.notices[0].contains("--safety"));
    assert!(plan.notices[1].contains("critic"));

    // Autonomous on old wb: refused.
    recipe.level = FactoryLevel::Autonomous;
    recipe.deliver = DeliverConfig {
        mode: DeliverMode::Merge,
        target_branch: Some("staging".to_string()),
        merge_to_main: false,
    };
    let err = build_wb_run_plan(Path::new("wb"), &recipe, "Fix bug", &old_caps, Some("main"), WorkLevel::Turbo)
        .unwrap_err();
    assert!(err.0.contains("--merge-into") && err.0.contains("--protect"));

    // Autonomous on new wb: passes --merge-into, --protect, --critic, never plain --merge.
    let auto_plan =
        build_wb_run_plan(Path::new("wb"), &recipe, "Fix bug", &new_caps, Some("main"), WorkLevel::Turbo).unwrap();
    assert!(!auto_plan.args.iter().any(|a| a == "--merge"));
    assert!(auto_plan
        .args
        .windows(2)
        .any(|w| w == ["--merge-into", "staging"]));
    assert!(auto_plan.args.iter().any(|a| a == "--protect"));
    assert!(auto_plan.args.iter().any(|a| a == "--critic"));
    assert!(auto_plan.args.windows(2).any(|w| w == ["--safety", "turbo"]));
    assert!(auto_plan.notices.is_empty());

    // Merge to main branch refused without merge_to_main = true.
    recipe.deliver.target_branch = Some("main".to_string());
    let main_err =
        build_wb_run_plan(Path::new("wb"), &recipe, "Fix bug", &new_caps, Some("main"), WorkLevel::Turbo)
            .unwrap_err();
    assert!(main_err.0.contains("main"));
}

#[test]
fn work_level_caps_the_run_passes_safety_and_refuses_safe_on_old_wb() {
    let tmp = TempDir::new("worklevel");
    let repo = tmp.path().join("demo-repo");
    fs::create_dir_all(&repo).unwrap();
    let caps = parse_wb_capabilities(
        "wb run --merge-into <B> --protect <P> --critic --reviewers --negative-test --safety <L>",
    );
    assert!(caps.safety);
    let old_caps = parse_wb_capabilities("wb run --merge-into <B> --protect <P>");
    assert!(!old_caps.safety);

    let mut recipe = sample_recipe(&repo);
    recipe.level = FactoryLevel::Autonomous;
    recipe.limits = LimitsConfig {
        minutes_per_run: Some(10),
        runs_at_once: Some(1),
        runs_per_day: Some(3),
    };

    // Stored Autonomous on a Balanced computer: runs as Assisted (mode default), says so.
    let plan = build_wb_run_plan(Path::new("wb"), &recipe, "Fix bug", &caps, Some("main"), WorkLevel::Balanced).unwrap();
    assert!(plan.args.windows(2).any(|w| w == ["--mode", "default"]), "{:?}", plan.args);
    assert!(plan.args.windows(2).any(|w| w == ["--safety", "balanced"]));
    assert!(plan.notices[0].contains("runs as Assisted"), "{:?}", plan.notices);

    // On a Safe computer: runs as Guarded (hands-on), one repair pass.
    let plan = build_wb_run_plan(Path::new("wb"), &recipe, "Fix bug", &caps, Some("main"), WorkLevel::Safe).unwrap();
    assert!(plan.args.windows(2).any(|w| w == ["--mode", "hands-on"]));
    assert!(plan.args.windows(2).any(|w| w == ["--max-loops", "1"]));
    assert!(plan.args.windows(2).any(|w| w == ["--safety", "safe"]));

    // A wb without --safety cannot keep to Safe: refused, never run with wider permissions.
    let err = build_wb_run_plan(Path::new("wb"), &recipe, "Fix bug", &old_caps, Some("main"), WorkLevel::Safe).unwrap_err();
    assert!(err.0.contains("Safe level") && err.0.contains("--safety"), "{}", err.0);

    // Choosing a level above the ceiling is refused with the command that allows it.
    let refusal = FactoryLevel::Autonomous.check_allowed(WorkLevel::Balanced).unwrap_err();
    assert_eq!(refusal.needs, WorkLevel::Turbo);
    assert_eq!(refusal.command(), "eva level turbo");
    assert!(FactoryLevel::Assisted.check_allowed(WorkLevel::Balanced).is_ok());
    assert!(FactoryLevel::Assisted.check_allowed(WorkLevel::Safe).is_err());

    // The graph keeps the saved level but shows the steps and level it really runs with.
    let state = FactoryState { checks_proven: true, keep_in_folder: false, folder_checksum: None };
    let g = eva_factory::build_graph_at_level(&recipe, &state, Some(&caps), WorkLevel::Safe);
    assert_eq!(g.level, FactoryLevel::Autonomous);
    assert_eq!(g.effective_level, FactoryLevel::Guarded);
    assert!(g.nodes.iter().any(|n| n.id == "approval"), "capped graph shows the approval step");
    assert!(g.level_note.as_deref().unwrap_or("").contains("Safe level"));
    let g = eva_factory::build_graph_at_level(&recipe, &state, Some(&caps), WorkLevel::Turbo);
    assert_eq!(g.effective_level, FactoryLevel::Autonomous);
    assert!(g.level_note.is_none());
}

#[test]
fn graph_invariants_across_levels() {
    let tmp = TempDir::new("graph");
    let repo = tmp.path().join("demo-repo");
    fs::create_dir_all(&repo).unwrap();

    let mut recipe = sample_recipe(&repo);
    recipe.stages.critic = true;
    let state = FactoryState::default();

    // Guarded has Approval.
    let guarded = build_graph(&recipe, &state);
    assert!(guarded.nodes.iter().any(|n| n.id == "approval"));
    assert!(!guarded.nodes.iter().find(|n| n.id == "check").unwrap().removable);
    assert!(!guarded.nodes.iter().find(|n| n.id == "guard").unwrap().removable);
    assert!(guarded.nodes.iter().any(|n| n.id == "critic"));
    assert_eq!(guarded.links.len(), guarded.nodes.len() - 1);

    // Assisted does not have Approval.
    recipe.level = FactoryLevel::Assisted;
    let assisted = build_graph(&recipe, &state);
    assert!(!assisted.nodes.iter().any(|n| n.id == "approval"));

    // Autonomous carries visible mark.
    recipe.level = FactoryLevel::Autonomous;
    let auto_graph = build_graph(&recipe, &state);
    assert!(auto_graph.autonomous);
    assert_eq!(auto_graph.autonomous_mark.as_deref(), Some(AUTONOMOUS_MARK));
    let tree = render_tree(&auto_graph, true);
    assert!(tree.contains(AUTONOMOUS_MARK));
    assert!(tree.contains("Why:"));
    assert!(tree.contains("Risk:"));
}

struct FakeHost;
impl FactoryHost for FakeHost {
    fn probe_wb_run_help(&self, _wb_bin: &Path) -> Result<String, FactoryError> {
        Ok("wb run --help".into())
    }
    fn run_shell_check(&self, _folder: &Path, _cmd: &str) -> Result<CommandOutput, FactoryError> {
        Ok(CommandOutput {
            success: true,
            exit_code: Some(0),
            stdout: "ok".into(),
            stderr: String::new(),
        })
    }
    fn run_wb(&self, _wb_bin: &Path, _args: &[String]) -> Result<CommandOutput, FactoryError> {
        Ok(CommandOutput {
            success: true,
            exit_code: Some(0),
            stdout: "done".into(),
            stderr: String::new(),
        })
    }
    fn detect_main_branch(&self, _folder: &Path) -> Option<String> {
        Some("main".into())
    }
}

#[test]
fn fake_host_trait_compiles_and_runs_baseline() {
    let host = FakeHost;
    let res = eva_factory::engine::run_baseline_checks(
        &host,
        Path::new("."),
        &["true".to_string()],
    );
    assert!(res.is_ok());
    assert_eq!(
        SharedFolderRecipe::parse_and_detect_restricted("version = 1\nchecks = [\"true\"]\n")
            .unwrap()
            .1,
        Vec::<String>::new()
    );
}

#[test]
fn graph_guard_and_notice_reflect_protection_capability_and_limits() {
    let tmp = TempDir::new("graph-honesty");
    let repo = tmp.path().join("demo-repo");
    fs::create_dir_all(&repo).unwrap();

    let mut recipe = sample_recipe(&repo);
    recipe.limits = LimitsConfig::default();
    let state = FactoryState::default();

    // 1. Engine without --protect, and no limits set.
    let old_caps = WbCapabilities::default();
    let g_old = build_graph_with_capabilities(&recipe, &state, Some(&old_caps));
    assert!(!g_old.protection_enforced);
    let guard_old = g_old.nodes.iter().find(|n| n.id == "guard").unwrap();
    assert!(
        guard_old
            .summary
            .contains("this engine can not yet stop a run from changing these files; they are listed so you can look at them in the result")
    );
    assert!(
        guard_old
            .why
            .contains("this engine can not yet stop a run from changing these files; they are listed so you can look at them in the result")
    );
    let notice_no_limits = g_old.nodes.iter().find(|n| n.id == "notice").unwrap();
    assert!(notice_no_limits.summary.contains("no limits set"));
    assert!(!notice_no_limits.why.to_ascii_lowercase().contains("enforces"));

    // 2. Engine with --protect, and limits set.
    recipe.limits = LimitsConfig {
        minutes_per_run: Some(30),
        runs_at_once: Some(1),
        runs_per_day: Some(5),
    };
    let new_caps = WbCapabilities {
        protect: true,
        ..WbCapabilities::default()
    };
    let g_new = build_graph_with_capabilities(&recipe, &state, Some(&new_caps));
    assert!(g_new.protection_enforced);
    let guard_new = g_new.nodes.iter().find(|n| n.id == "guard").unwrap();
    assert!(guard_new
        .summary
        .contains("Verify checks passed and protected paths were untouched"));
    let notice_with_limits = g_new.nodes.iter().find(|n| n.id == "notice").unwrap();
    assert!(notice_with_limits.summary.contains("30 min/run"));
    assert!(notice_with_limits.why.contains("enforces"));
}

#[test]
fn proof_config_yaml_and_toml_roundtrip_and_legacy_defaults() {
    let tmp = TempDir::new("proof-yaml");
    let repo = tmp.path().join("demo-repo");
    fs::create_dir_all(&repo).unwrap();

    // 1. Legacy YAML omitting `proof:` defaults cleanly to disabled (full backwards compatibility).
    let legacy_yaml = format!(
        "version: 1\nname: legacy-demo\nfolder: \"{}\"\nchecks:\n  - \"cargo test --locked\"\nlevel: guarded\n",
        repo.display().to_string().replace('\\', "\\\\")
    );
    let legacy = FactoryRecipe::from_yaml_str(&legacy_yaml).expect("legacy yaml parses");
    assert_eq!(legacy.proof, ProofConfig::default());
    assert!(!legacy.proof.enabled);
    assert!(!legacy.proof.is_active());

    // 2. Legacy TOML omitting `[proof]` also defaults cleanly to disabled.
    let legacy_toml = legacy.to_toml_string().expect("legacy toml");
    assert!(!legacy_toml.contains("[proof]"));
    let legacy_from_toml = FactoryRecipe::from_toml_str(&legacy_toml).expect("legacy toml parses");
    assert_eq!(legacy_from_toml, legacy);

    // 3. New proof-checked preset has `enabled: true` and `fresh_verifier: true`.
    let standard = ProofConfig::standard();
    assert!(standard.enabled);
    assert!(standard.fresh_verifier);
    assert!(standard.is_active());

    // 4. Full ProofConfig round-trips identically through YAML and TOML.
    let mut recipe = sample_recipe(&repo);
    recipe.stages.negative_test = true;
    recipe.stages.reviewers = true;
    recipe.proof = ProofConfig {
        enabled: true,
        require_artifacts: true,
        browser_urls: vec![
            "http://127.0.0.1:4310/".to_string(),
            "http://localhost:3000/health".to_string(),
        ],
        fresh_verifier: true,
        protected_paths: vec![".env".to_string(), "Cargo.lock".to_string()],
    };

    let yaml = recipe.to_yaml_string().expect("serialize yaml");
    assert!(yaml.contains("proof:\n"));
    assert!(yaml.contains("require_artifacts: true"));
    assert!(yaml.contains("fresh_verifier: true"));
    let roundtrip_yaml = FactoryRecipe::from_yaml_str(&yaml).expect("parse yaml");
    assert_eq!(roundtrip_yaml, recipe);

    let toml_text = recipe.to_toml_string().expect("serialize toml");
    assert!(toml_text.contains("[proof]"));
    let roundtrip_toml = FactoryRecipe::from_toml_str(&toml_text).expect("parse toml");
    assert_eq!(roundtrip_toml, recipe);

    // 5. Non-loopback browser URL is rejected by validation.
    let mut bad = recipe;
    bad.proof.browser_urls = vec!["https://example.com/dashboard".to_string()];
    let err = bad.validate().unwrap_err();
    assert!(err.0.contains("loopback"), "unexpected error: {}", err.0);
}

#[test]
fn graph_inserts_proof_verify_node_between_checks_and_review_or_deliver() {
    let tmp = TempDir::new("proof-graph");
    let repo = tmp.path().join("demo-repo");
    fs::create_dir_all(&repo).unwrap();
    let state = FactoryState::default();

    // Omitted proof config -> no proof_verify node.
    let base_recipe = sample_recipe(&repo);
    let base_graph = build_graph(&base_recipe, &state);
    assert!(!base_graph.nodes.iter().any(|n| n.id == "proof_verify"));

    // Enabled proof config with negative_test + reviewers -> strictly between them.
    let mut recipe = sample_recipe(&repo);
    recipe.stages.negative_test = true;
    recipe.stages.reviewers = true;
    recipe.proof = ProofConfig {
        enabled: true,
        require_artifacts: true,
        browser_urls: vec!["http://127.0.0.1:3000/".to_string()],
        fresh_verifier: true,
        protected_paths: vec![".env".to_string()],
    };
    let graph = build_graph(&recipe, &state);
    let ids: Vec<&str> = graph.nodes.iter().map(|n| n.id.as_str()).collect();
    let check_pos = ids.iter().position(|&id| id == "check").unwrap();
    let neg_pos = ids.iter().position(|&id| id == "negative_test").unwrap();
    let proof_pos = ids.iter().position(|&id| id == "proof_verify").unwrap();
    let rev_pos = ids.iter().position(|&id| id == "reviewers").unwrap();
    let guard_pos = ids.iter().position(|&id| id == "guard").unwrap();
    let deliver_pos = ids.iter().position(|&id| id == "deliver").unwrap();

    assert!(check_pos < neg_pos && neg_pos < proof_pos);
    assert!(proof_pos < rev_pos && rev_pos < guard_pos && guard_pos < deliver_pos);

    let proof_node = &graph.nodes[proof_pos];
    assert_eq!(proof_node.kind, "proof");
    assert!(!proof_node.removable);
    assert_eq!(
        proof_node.summary,
        "Prove it works: bind command outputs, diff scope, runtime artifacts, and independent verdict to this commit"
    );
    assert!(graph
        .links
        .iter()
        .any(|l| l.from == "negative_test" && l.to == "proof_verify"));
    assert!(graph
        .links
        .iter()
        .any(|l| l.from == "proof_verify" && l.to == "reviewers"));

    // Also activates when `enabled` is false but `fresh_verifier`, `require_artifacts`, or `browser_urls` is set.
    let mut partial = sample_recipe(&repo);
    partial.proof.require_artifacts = true;
    assert!(build_graph(&partial, &state)
        .nodes
        .iter()
        .any(|n| n.id == "proof_verify"));

    let mut partial2 = sample_recipe(&repo);
    partial2.proof.fresh_verifier = true;
    assert!(build_graph(&partial2, &state)
        .nodes
        .iter()
        .any(|n| n.id == "proof_verify"));

    let mut partial3 = sample_recipe(&repo);
    partial3.proof.browser_urls = vec!["http://localhost:8080/".to_string()];
    assert!(build_graph(&partial3, &state)
        .nodes
        .iter()
        .any(|n| n.id == "proof_verify"));
}

#[test]
fn wb_run_plan_forwards_proof_flags_and_notices_old_wb() {
    let tmp = TempDir::new("proof-plan");
    let repo = tmp.path().join("demo-repo");
    fs::create_dir_all(&repo).unwrap();

    let caps_with_proof = parse_wb_capabilities(
        "wb run --merge-into <B> --protect <P> --safety <L> --proof-verify --proof-require-artifacts --proof-url <U> --proof-fresh-verifier --proof-protected <P>",
    );
    assert!(caps_with_proof.proof_verify);

    let caps_without_proof = parse_wb_capabilities("wb run --merge-into <B> --protect <P> --safety <L>");
    assert!(!caps_without_proof.proof_verify);

    let mut recipe = sample_recipe(&repo);
    recipe.proof = ProofConfig {
        enabled: true,
        require_artifacts: true,
        browser_urls: vec![
            "http://127.0.0.1:4310/".to_string(),
            "http://localhost:3000/status".to_string(),
        ],
        fresh_verifier: true,
        protected_paths: vec![".env".to_string(), "Cargo.lock".to_string()],
    };

    let plan = build_wb_run_plan(
        Path::new("wb"),
        &recipe,
        "Add proof checks",
        &caps_with_proof,
        Some("main"),
        WorkLevel::Balanced,
    )
    .expect("plan builds");
    assert!(plan.args.iter().any(|a| a == "--proof-verify"));
    assert!(plan.args.iter().any(|a| a == "--proof-require-artifacts"));
    assert!(plan.args.iter().any(|a| a == "--proof-fresh-verifier"));
    assert!(plan
        .args
        .windows(2)
        .any(|w| w == ["--proof-url", "http://127.0.0.1:4310/"]));
    assert!(plan
        .args
        .windows(2)
        .any(|w| w == ["--proof-url", "http://localhost:3000/status"]));
    assert!(plan
        .args
        .windows(2)
        .any(|w| w == ["--proof-protected", ".env"]));
    assert!(plan
        .args
        .windows(2)
        .any(|w| w == ["--proof-protected", "Cargo.lock"]));
    assert!(plan.notices.is_empty(), "unexpected notices: {:?}", plan.notices);

    // Old wb without --proof-verify omits proof flags and emits a plain notice.
    let old_plan = build_wb_run_plan(
        Path::new("wb"),
        &recipe,
        "Add proof checks",
        &caps_without_proof,
        Some("main"),
        WorkLevel::Balanced,
    )
    .expect("old plan builds");
    assert!(!old_plan.args.iter().any(|a| a.starts_with("--proof")));
    assert!(old_plan
        .notices
        .iter()
        .any(|n| n.contains("--proof-verify")));
}

mod run_claims {
    use super::*;
    use eva_factory::{store::RunError, RunStatus};
    use std::process::Command;
    use std::time::{Duration, Instant};

    fn output() -> Result<CommandOutput, FactoryError> {
        Ok(CommandOutput {
            success: true,
            exit_code: Some(0),
            stdout: String::new(),
            stderr: String::new(),
        })
    }

    fn wait_for(file: &Path) {
        let until = Instant::now() + Duration::from_secs(15);
        while !file.exists() {
            assert!(Instant::now() < until, "timed out waiting for {file:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    // Re-enter this test binary in separate processes so a process-local
    // mutex cannot accidentally satisfy the concurrency test.
    #[test]
    fn child() {
        let Some(home) = std::env::var_os("EVA_FACTORY_TEST_HOME") else { return };
        let home = PathBuf::from(home);
        assert!(home.starts_with(std::env::temp_dir()));
        let index = std::env::var("EVA_FACTORY_TEST_INDEX").unwrap();
        let store = FactoryStore::new(&home);
        let recipe = store.load("demo").unwrap().0;
        let task = match index.as_str() {
            "0" => " same task ",
            "1" => "\tsame task\n",
            "2" => "same  task",
            "3" => "interrupted",
            _ => panic!("unexpected worker"),
        };
        fs::write(home.join(format!("ready-{index}")), "").unwrap();
        wait_for(&home.join("start"));
        let signal = home.join(format!("decision-{index}"));
        let result = store.run_checked(&recipe, task, WorkLevel::Safe, false, || {
            if index == "3" {
                std::process::exit(73);
            }
            fs::write(&signal, "claimed").unwrap();
            wait_for(&home.join(format!("finish-{index}")));
            output()
        });
        match result {
            Ok(Some(_)) => {}
            Err(RunError::Active { run_id, .. }) => fs::write(&signal, run_id).unwrap(),
            other => panic!("unexpected decision {other:?}"),
        }
    }

    #[test]
    fn processes_claim_one_copy_allow_distinct_work_and_keep_both_results() {
        let tmp = TempDir::new("claims");
        let home = tmp.path();
        let store = FactoryStore::new(home);
        let recipe = sample_recipe(home);
        store.save(&recipe, &mut FactoryState::default()).unwrap();
        let spawn = |index: i32| {
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "run_claims::child"])
                .stdout(std::process::Stdio::null())
                .env("EVA_FACTORY_TEST_HOME", home)
                .env("EVA_FACTORY_TEST_INDEX", index.to_string())
                .spawn().unwrap()
        };
        let mut children = [spawn(0), spawn(1), spawn(2)];
        for i in 0..3 {
            wait_for(&home.join(format!("ready-{i}")));
        }
        fs::write(home.join("start"), "").unwrap();
        for i in 0..3 {
            wait_for(&home.join(format!("decision-{i}")));
        }
        let ledger = store.load_runs("demo").unwrap();
        assert_eq!(ledger.active_count(), 2);
        let id = &ledger.runs.iter().find(|r| r.task.trim() == "same task").unwrap().id;
        let mut decisions: Vec<_> = (0..2).map(|i| {
            fs::read_to_string(home.join(format!("decision-{i}"))).unwrap()
        }).collect();
        decisions.sort();
        assert_eq!(decisions, ["claimed", id.as_str()]);
        assert!(matches!(
            store.run_checked(&recipe, "third", WorkLevel::Safe, false, || panic!("over limit")),
            Err(RunError::Limit(_))
        ));
        assert!(matches!(store.remove("demo"), Err(RunError::Active { .. })));
        // Finish a different task first. A stale whole-ledger write would
        // either erase its peer or put a finished task back in Running.
        for i in [2, 1, 0] {
            fs::write(home.join(format!("finish-{i}")), "").unwrap();
            assert!(children[i].wait().unwrap().success());
        }
        let finished = store.load_runs("demo").unwrap();
        assert_eq!(finished.runs.len(), 2);
        assert!(finished.runs.iter().all(|r| r.status == RunStatus::Finished && r.finished_at.is_some()));
        assert_ne!(finished.runs[0].id, finished.runs[1].id);
        store.run_checked(&recipe, "same task", WorkLevel::Safe, false, output).unwrap();
        assert_eq!(store.load_runs("demo").unwrap().runs.len(), 3);

        // A terminated caller must leave a visible claim. Never expire it
        // merely because that caller has exited.
        assert_eq!(spawn(3).wait().unwrap().code(), Some(73));
        let held = store.load_runs("demo").unwrap();
        assert_eq!(held.active_count(), 1);
        assert!(matches!(
            store.run_checked(&recipe, "interrupted", WorkLevel::Safe, false, || panic!("restarted")),
            Err(RunError::Active { run_id, .. }) if run_id == held.runs.last().unwrap().id
        ));
    }

    #[test]
    fn feedback_requires_the_original_active_record_and_a_readable_ledger() {
        let tmp = TempDir::new("feedback");
        let store = FactoryStore::new(tmp.path());
        let recipe = sample_recipe(tmp.path());
        store.save(&recipe, &mut FactoryState::default()).unwrap();
        let path = store.runs_path("demo");
        store.run_checked(&recipe, "dry", WorkLevel::Safe, true, || panic!("launched")).unwrap();
        assert!(!path.exists());
        let failure = store.run_checked(&recipe, "first", WorkLevel::Safe, false, || {
            Err(FactoryError::new("stand-in failed"))
        }).unwrap_err();
        assert_eq!(failure.into_error().0, "stand-in failed");
        assert_eq!(store.load_runs("demo").unwrap().runs[0].status, RunStatus::Failed);

        let error = store.run_checked(&recipe, "second", WorkLevel::Safe, false, || {
            let mut rows = store.load_runs("demo").unwrap();
            rows.runs[1].status = RunStatus::Failed;
            fs::write(&path, toml::to_string(&rows).unwrap()).unwrap();
            output()
        }).unwrap_err();
        assert!(error.into_error().0.contains("could not record the result"));
        assert_eq!(store.load_runs("demo").unwrap().runs[1].status, RunStatus::Failed);
        for bad in ["", "broken ["] {
            fs::write(&path, bad).unwrap();
            assert!(store.run_checked(&recipe, "third", WorkLevel::Safe, false, || panic!("overwrote")).is_err());
            assert!(store.remove("demo").is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), bad);
        }
    }

    #[test]
    fn changed_recipe_or_safety_setting_prevents_launch() {
        let tmp = TempDir::new("revision");
        let store = FactoryStore::new(tmp.path());
        let original = sample_recipe(tmp.path());
        let mut changed = original.clone();
        changed.worker = "other".into();
        store.save(&changed, &mut FactoryState::default()).unwrap();
        for (recipe, level) in [(&original, WorkLevel::Safe), (&changed, WorkLevel::Balanced)] {
            for dry in [false, true] {
                assert!(matches!(
                    store.run_checked(recipe, "task", level, dry, || panic!("stale plan")),
                    Err(RunError::Changed)
                ));
            }
        }
        assert!(!store.runs_path("demo").exists());
    }
}
