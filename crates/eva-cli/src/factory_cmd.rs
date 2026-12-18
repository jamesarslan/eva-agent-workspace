//! Code factory subcommands (`eva factory`, `new`, `list`, `show`, `runs`, `remove`, `level`, `run`).

mod runs;

use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use chrono::Utc;
use eva_factory::store::RunError;
use clap::{Args, Subcommand};
use eva_factory::{
    build_graph_at_level, build_wb_run_plan, default_protected_paths,
    engine::run_baseline_checks, import_factory_from_folder, parse_wb_capabilities, render_tree,
    DeliverConfig, DeliverMode, ExtraStages, FactoryHost, FactoryLevel, FactoryRecipe,
    FactoryState, FactoryStore, FolderDiff, FolderSyncStatus, LimitsConfig, ProofConfig,
    RealFactoryHost, WbCapabilities, WorkLevel, WorkLevelRefusal, AUTONOMOUS_MARK, RECIPE_VERSION,
};
use eva_machines::{MachineSummary, Machines, SystemHost, PQ_KEX_OPTION};
use serde::Serialize;

use crate::{emit_error, out_line, print_json, program_lookup, setup_cmd, Style};

#[derive(Subcommand)]
pub(crate) enum FactoryAction {
    /// Create and save a new code factory recipe after checking the untouched folder.
    New(NewFactoryArgs),

    /// List saved code factories (local by default, or on a paired machine).
    List {
        /// Show factories on a paired machine (`local`, `all`, or a saved machine name).
        #[arg(long)]
        machine: Option<String>,
    },

    /// Import an existing code factory or Git repository folder into Eva.
    Import {
        /// Path to the existing factory or Git repository folder.
        folder: PathBuf,

        /// Optional custom name for the imported factory.
        #[arg(long)]
        name: Option<String>,
    },
    /// Show a factory's pipeline steps as a tree (or node/link graph with --json).
    Show {
        /// Factory name.
        name: String,

        /// Include why each step exists and what can go wrong.
        #[arg(long)]
        explain: bool,
    },

    /// Inspect local runs marked active, or one saved run by ID. Never starts or clears work.
    Runs {
        /// Saved local factory name.
        name: String,

        /// Factory run ID from a conflict or list. Workbench IDs are separate.
        run_id: Option<String>,
    },

    /// Remove a saved factory recipe (never removes the code folder or any branch).
    Remove {
        /// Factory name.
        name: String,

        /// Skip the removal confirmation prompt.
        #[arg(long)]
        yes: bool,
    },

    /// Change a factory's autonomy level (guarded, assisted, or autonomous).
    Level(LevelArgs),

    /// Build and start a `wb run` from a saved factory recipe.
    Run {
        /// Factory name.
        name: String,

        /// Task description to run.
        task: String,

        /// Print the `wb run` command without starting it.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Args)]
pub(crate) struct NewFactoryArgs {
    /// Path to the code folder.
    #[arg(long)]
    folder: PathBuf,

    /// Short unique name for this factory.
    #[arg(long)]
    name: String,

    /// Check command that proves work (repeat for multiple checks; at least one required).
    #[arg(long = "check")]
    checks: Vec<String>,

    /// Worker profile name passed to `wb run --profile`.
    #[arg(long, default_value = "auto")]
    worker: String,

    /// Autonomy level: guarded, assisted, or autonomous.
    #[arg(long, default_value = "guarded")]
    level: String,

    /// Optional rules file path (relative to the code folder or absolute).
    #[arg(long)]
    rules: Option<String>,

    /// Maximum repair passes on check failure.
    #[arg(long)]
    repair_passes: Option<u32>,

    /// Optional target branch to merge passing work into (requires engine --merge-into and --protect).
    #[arg(long)]
    merge_into: Option<String>,

    /// Explicitly allow merging into the folder's main branch.
    #[arg(long)]
    merge_to_main: bool,

    /// Maximum minutes per run.
    #[arg(long)]
    minutes_per_run: Option<u32>,

    /// Maximum concurrent runs allowed for this factory.
    #[arg(long)]
    runs_at_once: Option<u32>,

    /// Maximum runs allowed per day for this factory.
    #[arg(long)]
    runs_per_day: Option<u32>,

    /// Plugin name associated with this factory (may be repeated).
    #[arg(long = "plugin")]
    plugins: Vec<String>,

    /// Kit name associated with this factory (may be repeated).
    #[arg(long = "kit")]
    kits: Vec<String>,

    /// Enable the critic extra stage.
    #[arg(long)]
    critic: bool,

    /// Enable the reviewers extra stage.
    #[arg(long)]
    reviewers: bool,

    /// Enable the negative-test extra stage.
    #[arg(long)]
    negative_test: bool,

    /// Optional human notes stored with the recipe.
    #[arg(long)]
    notes: Option<String>,

    /// Also write team-shareable fields to `<folder>/.eva/factory.toml`.
    #[arg(long)]
    keep_in_folder: bool,

    /// Confirm trusting and running the check commands in this folder.
    #[arg(long)]
    trust_folder: bool,

    /// Save without proving baseline checks (marks factory "checks not proven" and blocks Autonomous).
    #[arg(long)]
    skip_baseline: bool,

    /// Confirm setting Autonomous level by repeating the factory name.
    #[arg(long)]
    confirm: Option<String>,

    /// Skip the recipe save confirmation prompt (never answers the folder trust prompt).
    #[arg(long)]
    yes: bool,
}

#[derive(Args)]
pub(crate) struct LevelArgs {
    /// Factory name.
    name: String,

    /// New level: guarded, assisted, or autonomous.
    level: String,

    /// Confirm Autonomous level by repeating the factory name.
    #[arg(long)]
    confirm: Option<String>,

    /// Set or update minutes per run limit.
    #[arg(long)]
    minutes_per_run: Option<u32>,

    /// Set or update concurrent runs limit.
    #[arg(long)]
    runs_at_once: Option<u32>,

    /// Set or update daily runs limit.
    #[arg(long)]
    runs_per_day: Option<u32>,

    /// Set or update repair passes.
    #[arg(long)]
    repair_passes: Option<u32>,

    /// Set or update target branch to merge into.
    #[arg(long)]
    merge_into: Option<String>,

    /// Explicitly allow merging into the folder's main branch.
    #[arg(long)]
    merge_to_main: bool,
}

#[derive(Serialize)]
struct FactoryListItem {
    name: String,
    level: FactoryLevel,
    /// The level the factory really runs at on this computer (never above the safety level).
    effective_level: FactoryLevel,
    /// Plain note when `effective_level` is lower than the saved level.
    #[serde(skip_serializing_if = "Option::is_none")]
    level_note: Option<String>,
    autonomous: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    autonomous_mark: Option<String>,
    folder: String,
    worker: String,
    checks: usize,
    checks_proven: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    status_note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    machine: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
}

#[derive(Serialize)]
struct FactoryListOutput {
    factories: Vec<FactoryListItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    machine: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    warnings: Vec<serde_json::Value>,
}
#[derive(Serialize)]
struct FactorySavedOutput {
    saved: bool,
    name: String,
    level: FactoryLevel,
    autonomous: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    autonomous_mark: Option<String>,
    checks_proven: bool,
    keep_in_folder: bool,
    recipe_path: String,
}

#[derive(Serialize)]
struct FactoryRemovedOutput {
    removed: bool,
    name: String,
}

#[derive(Serialize)]
struct FactoryLevelOutput {
    name: String,
    level: FactoryLevel,
    autonomous: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    autonomous_mark: Option<String>,
    limits: LimitsConfig,
}

#[derive(Serialize)]
struct FactoryRunOutput {
    name: String,
    level: FactoryLevel,
    /// The level this run really uses (never above the computer's safety level).
    effective_level: FactoryLevel,
    autonomous: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    autonomous_mark: Option<String>,
    dry_run: bool,
    program: String,
    args: Vec<String>,
    command_line: String,
    notices: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stdout: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stderr: Option<String>,
}

pub(crate) fn run_factory(
    action: Option<FactoryAction>,
    json: bool,
    _style: &Style,
) -> io::Result<ExitCode> {
    let eva_home = resolve_eva_home();
    let store = FactoryStore::new(&eva_home);
    let host = RealFactoryHost;

    match action {
        None => run_list(&eva_home, &store, None, true, json),
        Some(FactoryAction::List { machine }) => {
            run_list(&eva_home, &store, machine.as_deref(), false, json)
        }
        Some(FactoryAction::Import { folder, name }) => {
            run_import(&store, &folder, name.as_deref(), json)
        }
        Some(FactoryAction::New(args)) => run_new(&eva_home, &store, &host, args, json),
        Some(FactoryAction::Show { name, explain }) => {
            run_show(&eva_home, &store, &host, &name, explain, json)
        }
        Some(FactoryAction::Runs { name, run_id }) => {
            runs::inspect(&store, &name, run_id.as_deref(), json)
        }
        Some(FactoryAction::Remove { name, yes }) => run_remove(&store, &name, yes, json),
        Some(FactoryAction::Level(args)) => run_level(&eva_home, &store, &host, args, json),
        Some(FactoryAction::Run {
            name,
            task,
            dry_run,
        }) => run_execute(&eva_home, &store, &host, &name, &task, dry_run, json),
    }
}

/// The computer's safety level, read fresh (Safe when never set or unreadable).
fn work_level(eva_home: &Path) -> WorkLevel {
    eva_worklevel::current_level(eva_home)
}

/// Print a refusal caused by the safety level (exit 2). JSON gets the same body the daemon's 409 has.
fn emit_refusal(r: WorkLevelRefusal, json: bool) -> io::Result<ExitCode> {
    if json {
        let _ = print_json(&r.to_json())?;
    } else {
        let _ = writeln!(io::stderr(), "{}", r.error);
    }
    Ok(ExitCode::from(2))
}

pub(crate) fn resolve_eva_home() -> PathBuf {
    let host = eva_setup::RealHost::new();
    setup_cmd::daemon_data_dir(&eva_setup::SetupHost::home_dir(&host))
}

/// Locate the `wb` engine binary using the same conventions as `eva-daemon` and `eva-cli`.
///
/// Order:
/// 1. `[workbench].wb_bin` in `<EVA_HOME>/eva.toml`, if configured.
/// 2. Sibling `wb` / `wb.exe` next to the running `eva` executable (unless `EVA_NO_FIXED_PATHS=1`).
/// 3. `wb` on `PATH` via `program_lookup::find_program`.
fn read_wb_bin_from_config(eva_home: &Path) -> Result<Option<String>, String> {
    let eva_toml = eva_home.join("eva.toml");
    if !eva_toml.is_file() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&eva_toml)
        .map_err(|e| format!("Could not read config file '{}': {e}", eva_toml.display()))?;
    let val = toml::from_str::<toml::Value>(&raw)
        .map_err(|e| crate::settings_cmd::format_toml_parse_error(&eva_toml, &raw, &e))?;
    Ok(val
        .get("workbench")
        .and_then(|w| w.get("wb_bin"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string))
}

fn resolve_wb_bin(eva_home: &Path) -> Result<PathBuf, String> {
    // 1. Check `<EVA_HOME>/eva.toml` for `[workbench].wb_bin`.
    if let Some(wb_str) = read_wb_bin_from_config(eva_home)? {
        let candidate = PathBuf::from(&wb_str);
        if wb_str.contains('/') || wb_str.contains('\\') {
            if candidate.is_file() {
                return Ok(candidate);
            }
            return Err(format!(
                "Configured wb binary '{}' in eva.toml does not exist.",
                candidate.display()
            ));
        }
        if let Some(found) = program_lookup::find_program(&wb_str) {
            return Ok(found);
        }
    }

    // 2. Sibling `wb` next to `eva` (only when fixed paths are not disabled for tests).
    if !program_lookup::fixed_paths_disabled() {
        let bin_name = if cfg!(windows) { "wb.exe" } else { "wb" };
        if let Ok(exe) = env::current_exe() {
            if let Some(dir) = exe.parent() {
                let sibling = dir.join(bin_name);
                if sibling.is_file() {
                    return Ok(sibling);
                }
            }
        }
    }

    // 3. `wb` on PATH.
    program_lookup::find_program("wb").ok_or_else(|| {
        "Could not find the 'wb' engine binary beside eva, in eva.toml, or on PATH.".to_string()
    })
}

fn probe_wb_capabilities_if_available(
    eva_home: &Path,
    host: &dyn FactoryHost,
) -> Result<Option<WbCapabilities>, String> {
    // Validate eva.toml first so an unparseable settings file always fails cleanly.
    let _ = read_wb_bin_from_config(eva_home)?;
    let Ok(wb_bin) = resolve_wb_bin(eva_home) else {
        return Ok(None);
    };
    let Ok(help_text) = host.probe_wb_run_help(&wb_bin) else {
        return Ok(None);
    };
    Ok(Some(parse_wb_capabilities(&help_text)))
}

fn prompt_line(prompt: &str) -> io::Result<String> {
    let mut err = io::stderr().lock();
    write!(err, "{prompt}")?;
    err.flush()?;
    drop(err);

    let mut line = String::new();
    let stdin = io::stdin();
    let mut handle = stdin.lock();
    let _ = handle.read_line(&mut line)?;
    Ok(line.trim().to_string())
}

fn prompt_yes_no(prompt: &str) -> io::Result<bool> {
    let ans = prompt_line(prompt)?;
    Ok(matches!(ans.to_ascii_lowercase().as_str(), "y" | "yes"))
}

fn confirm_autonomous(
    name: &str,
    folder: &str,
    limits: &LimitsConfig,
    cli_confirm: Option<&str>,
) -> Result<(), String> {
    if let Some(given) = cli_confirm {
        if given == name {
            return Ok(());
        }
        return Err(format!(
            "Autonomous confirmation failed: expected factory name '{name}', got '{given}'."
        ));
    }

    let prompt = format!(
        "Autonomous mode will run without asking on folder '{folder}' with limits ({}).\nType the factory name '{name}' to confirm: ",
        limits.summary()
    );
    let typed = prompt_line(&prompt).map_err(|e| format!("Could not read confirmation: {e}."))?;
    if typed == name {
        Ok(())
    } else {
        Err(format!(
            "Autonomous mode was not confirmed; type '{name}' or pass --confirm {name}."
        ))
    }
}

/// Check `<folder>/.eva/factory.toml` for external edits. If changed, show the diff (and any
/// ignored restricted keys) and ask before adopting shareable fields.
fn sync_folder_if_changed(
    store: &FactoryStore,
    recipe: &mut FactoryRecipe,
    state: &mut FactoryState,
    json: bool,
) -> Result<(), String> {
    let status = store
        .check_folder_sync(recipe, state)
        .map_err(|e| e.0)?;
    if let FolderSyncStatus::Changed(diff) = status {
        report_folder_diff(&diff, json);
        let accept = prompt_yes_no(
            "Use the updated shareable settings from .eva/factory.toml? [y/N]: ",
        )
        .unwrap_or(false);
        if accept {
            recipe.apply_shared(&diff.new_shared).map_err(|e| e.0)?;
            state.folder_checksum = Some(diff.new_checksum);
            store.save_eva_only(recipe, state).map_err(|e| e.0)?;
        }
    }
    Ok(())
}

fn report_folder_diff(diff: &FolderDiff, _json: bool) {
    let mut err = io::stderr().lock();
    let _ = writeln!(
        err,
        "Notice: '{}' changed outside Eva.",
        diff.folder_file
    );
    if !diff.ignored_restricted_keys.is_empty() {
        let _ = writeln!(
            err,
            "Ignored restricted field(s) in code folder (only Eva's copy controls freedom): {}.",
            diff.ignored_restricted_keys.join(", ")
        );
    }
    if diff.shareable_changes.is_empty() {
        let _ = writeln!(err, "No shareable fields changed.");
    } else {
        let _ = writeln!(err, "Shareable differences:");
        for line in &diff.shareable_changes {
            let _ = writeln!(err, "  {line}");
        }
    }
}

fn run_import(
    store: &FactoryStore,
    folder: &Path,
    name: Option<&str>,
    json: bool,
) -> io::Result<ExitCode> {
    let recipe = match import_factory_from_folder(store, folder, name) {
        Ok(r) => r,
        Err(err) => return emit_error(&err.0, json, 1),
    };
    let recipe_path = store.recipe_path(&recipe.name);
    if json {
        return print_json(&FactorySavedOutput {
            saved: true,
            name: recipe.name,
            level: recipe.level,
            autonomous: false,
            autonomous_mark: None,
            checks_proven: false,
            keep_in_folder: false,
            recipe_path: recipe_path.display().to_string(),
        });
    }
    out_line(&format!(
        "Imported factory '{}' from {} ({}, {} check(s)).",
        recipe.name,
        recipe.folder,
        recipe.level.display_name(),
        recipe.checks.len()
    ))?;
    out_line(&format!("Saved to {}", recipe_path.display()))?;
    Ok(ExitCode::SUCCESS)
}

fn validate_cli_machine_arg(
    raw: &str,
    saved: &[MachineSummary],
) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("local") {
        return Ok("local".to_string());
    }
    if trimmed.eq_ignore_ascii_case("all") {
        return Ok("all".to_string());
    }
    if let Some(m) = saved
        .iter()
        .find(|m| m.label.eq_ignore_ascii_case(trimmed))
    {
        return Ok(m.label.clone());
    }
    Err(format!(
        "Unknown machine '{trimmed}'; pair it first or choose 'local' or 'all'."
    ))
}

fn run_list(
    eva_home: &Path,
    store: &FactoryStore,
    machine: Option<&str>,
    include_first_hint: bool,
    json: bool,
) -> io::Result<ExitCode> {
    if let Some(raw_machine) = machine.map(str::trim).filter(|s| !s.is_empty()) {
        let saved = Machines::new(eva_home, SystemHost::new()).list();
        let resolved = match validate_cli_machine_arg(raw_machine, &saved) {
            Ok(m) => m,
            Err(msg) => return emit_error(&msg, json, 1),
        };
        if resolved != "local" {
            return run_list_remote(store, &saved, &resolved, json);
        }
    }

    let names = match store.list_names() {
        Ok(n) => n,
        Err(err) => return emit_error(&err.0, json, 1),
    };

    let work = work_level(eva_home);
    let mut items = Vec::with_capacity(names.len());
    for name in &names {
        match store.load(name) {
            Ok((recipe, state)) => {
                let autonomous = recipe.level == FactoryLevel::Autonomous;
                items.push(FactoryListItem {
                    name: recipe.name,
                    level: recipe.level,
                    effective_level: recipe.level.capped(work),
                    level_note: recipe.level.capped_note(work),
                    autonomous,
                    autonomous_mark: autonomous.then(|| AUTONOMOUS_MARK.to_string()),
                    folder: recipe.folder,
                    worker: recipe.worker,
                    checks: recipe.checks.len(),
                    checks_proven: state.checks_proven,
                    status_note: (!state.checks_proven).then(|| "checks not proven".to_string()),
                    machine: None,
                    source: Some("recipe".to_string()),
                });
            }
            Err(err) => {
                return emit_error(&err.0, json, 1);
            }
        }
    }

    let hint_text =
        "Create your first factory with: eva factory new --folder <PATH> --name <NAME> --check \"<CMD>\"";

    if json {
        return print_json(&FactoryListOutput {
            hint: (include_first_hint && items.is_empty()).then(|| hint_text.to_string()),
            factories: items,
            machine: None,
            warnings: Vec::new(),
        });
    }

    if items.is_empty() {
        out_line("No factories saved yet.")?;
        if include_first_hint {
            out_line(hint_text)?;
        }
        return Ok(ExitCode::SUCCESS);
    }

    let name_w = items.iter().map(|i| i.name.len()).max().unwrap_or(0);
    for item in &items {
        let mark = if item.autonomous {
            format!(" {AUTONOMOUS_MARK}")
        } else {
            String::new()
        };
        let note = item
            .status_note
            .as_deref()
            .into_iter()
            .chain(item.level_note.as_deref())
            .map(|n| format!(" ({n})"))
            .collect::<String>();
        out_line(&format!(
            "{:<name_w$}  {}{}  {}  {} check(s){}",
            item.name,
            item.level.display_name(),
            mark,
            item.folder,
            item.checks,
            note
        ))?;
    }
    if include_first_hint {
        out_line("")?;
        out_line(hint_text)?;
    }
    Ok(ExitCode::SUCCESS)
}

fn run_list_remote(
    store: &FactoryStore,
    saved: &[MachineSummary],
    machine: &str,
    json: bool,
) -> io::Result<ExitCode> {
    if let Ok(client) = crate::daemon_client::DaemonClient::connect_local() {
        let path = format!("/api/local/factories?machine={machine}");
        if let Ok(val) = client.get_json::<serde_json::Value>(&path) {
            if json {
                return print_json(&val);
            }
            return render_remote_list_value(&val);
        }
    }

    // Direct read-only SSH fallback when the daemon is not running.
    let mut items = Vec::new();
    let mut warnings = Vec::new();

    if machine == "all" {
        if let Ok(names) = store.list_names() {
            for name in names {
                if let Ok((recipe, state)) = store.load(&name) {
                    let autonomous = recipe.level == FactoryLevel::Autonomous;
                    let work = work_level(&resolve_eva_home());
                    items.push(FactoryListItem {
                        name: recipe.name,
                        level: recipe.level,
                        effective_level: recipe.level.capped(work),
                        level_note: recipe.level.capped_note(work),
                        autonomous,
                        autonomous_mark: autonomous.then(|| AUTONOMOUS_MARK.to_string()),
                        folder: recipe.folder,
                        worker: recipe.worker,
                        checks: recipe.checks.len(),
                        checks_proven: state.checks_proven,
                        status_note: (!state.checks_proven)
                            .then(|| "checks not proven".to_string()),
                        machine: None,
                        source: Some("recipe".to_string()),
                    });
                }
            }
        }
    }

    let targets: Vec<&MachineSummary> = if machine == "all" {
        saved.iter().collect()
    } else {
        saved
            .iter()
            .filter(|m| m.label.eq_ignore_ascii_case(machine))
            .collect()
    };

    for target in targets {
        match probe_remote_factories_ssh(target) {
            Ok(remote_items) => items.extend(remote_items),
            Err(err_msg) => warnings.push(serde_json::json!({
                "machine": target.label,
                "error": err_msg,
            })),
        }
    }

    if json {
        return print_json(&FactoryListOutput {
            factories: items,
            hint: None,
            machine: Some(machine.to_string()),
            warnings,
        });
    }

    for w in &warnings {
        let m = w["machine"].as_str().unwrap_or("remote");
        let e = w["error"].as_str().unwrap_or("unreachable");
        out_line(&format!("Warning ({m}): {e}"))?;
    }
    if items.is_empty() {
        out_line("No factories found.")?;
        return Ok(ExitCode::SUCCESS);
    }
    let name_w = items.iter().map(|i| i.name.len()).max().unwrap_or(0);
    for item in &items {
        let badge = item
            .machine
            .as_deref()
            .map(|m| format!(" [{m}]"))
            .unwrap_or_default();
        out_line(&format!(
            "{:<name_w$}{}  {}  {}  {} check(s)",
            item.name,
            badge,
            item.level.display_name(),
            item.folder,
            item.checks
        ))?;
    }
    Ok(ExitCode::SUCCESS)
}

fn render_remote_list_value(val: &serde_json::Value) -> io::Result<ExitCode> {
    if let Some(warnings) = val.get("warnings").and_then(|v| v.as_array()) {
        for w in warnings {
            let m = w["machine"].as_str().unwrap_or("remote");
            let e = w["error"].as_str().unwrap_or("unreachable");
            out_line(&format!("Warning ({m}): {e}"))?;
        }
    }
    let factories = val
        .get("factories")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if factories.is_empty() {
        out_line("No factories found.")?;
        return Ok(ExitCode::SUCCESS);
    }
    let name_w = factories
        .iter()
        .filter_map(|f| f["name"].as_str().map(str::len))
        .max()
        .unwrap_or(0);
    for f in &factories {
        let name = f["name"].as_str().unwrap_or("");
        let level = f["level"].as_str().unwrap_or("guarded");
        let folder = f["folder"].as_str().unwrap_or("");
        let checks = f["checks"].as_array().map(Vec::len).unwrap_or(0);
        let badge = f["machine"]
            .as_str()
            .map(|m| format!(" [{m}]"))
            .unwrap_or_default();
        out_line(&format!(
            "{:<name_w$}{}  {}  {}  {} check(s)",
            name, badge, level, folder, checks
        ))?;
    }
    Ok(ExitCode::SUCCESS)
}

const CLI_REMOTE_FACTORIES_PROBE: &str = r#"sh -c '
for base in "$HOME/.eva/factories" "$HOME/.eva-runtime/factories"; do
  [ -d "$base" ] || continue
  for d in "$base"/*; do
    [ -d "$d" ] || continue
    for f in "$d/factory.toml" "$d/recipe.toml"; do
      if [ -f "$f" ]; then
        printf "===EVA_RECIPE===%s\n" "$f"
        cat "$f"
        printf "\n===EVA_END===\n"
        break
      fi
    done
  done
done
for d in "$HOME"/*-factory; do
  [ -d "$d" ] || continue
  printf "===EVA_DISCOVERED===%s\n" "$d"
  printf "===EVA_END===\n"
done
'"#;

fn probe_remote_factories_ssh(machine: &MachineSummary) -> Result<Vec<FactoryListItem>, String> {
    eva_machines::identity::target(&machine.target)
        .map_err(|e| format!("Invalid saved SSH target for '{}': {e}", machine.label))?;
    let mut cmd = std::process::Command::new("ssh");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.args([
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=5",
        "-o",
        "StrictHostKeyChecking=yes",
    ]);
    if machine.require_pq_kex {
        cmd.args(["-o", PQ_KEX_OPTION]);
    }
    if let Some(port) = machine.port {
        cmd.args(["-p", &port.to_string()]);
    }
    cmd.args(["--", &machine.target, CLI_REMOTE_FACTORIES_PROBE]);
    let out = cmd
        .output()
        .map_err(|e| format!("Could not start ssh for '{}': {e}", machine.label))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("ssh exited with status {}", out.status)
        } else {
            stderr.lines().next().unwrap_or(&stderr).to_string()
        });
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut items = Vec::new();
    let mut mode: Option<&str> = None;
    let mut header = String::new();
    let mut body = String::new();
    for line in stdout.lines() {
        if let Some(p) = line.strip_prefix("===EVA_RECIPE===") {
            mode = Some("recipe");
            header = p.trim().to_string();
            body.clear();
        } else if let Some(p) = line.strip_prefix("===EVA_DISCOVERED===") {
            mode = Some("discovered");
            header = p.trim().to_string();
            body.clear();
        } else if line == "===EVA_END===" {
            if mode == Some("recipe") {
                if let Ok(recipe) = FactoryRecipe::from_toml_str(&body) {
                    let autonomous = recipe.level == FactoryLevel::Autonomous;
                    // The other computer's own safety level decides there; it is not known here.
                    items.push(FactoryListItem {
                        name: recipe.name,
                        level: recipe.level,
                        effective_level: recipe.level,
                        level_note: None,
                        autonomous,
                        autonomous_mark: autonomous.then(|| AUTONOMOUS_MARK.to_string()),
                        folder: recipe.folder,
                        worker: recipe.worker,
                        checks: recipe.checks.len(),
                        checks_proven: true,
                        status_note: None,
                        machine: Some(machine.label.clone()),
                        source: Some("recipe".to_string()),
                    });
                }
            } else if mode == Some("discovered") && !header.is_empty() {
                let name = Path::new(&header)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("factory")
                    .to_string();
                items.push(FactoryListItem {
                    name,
                    level: FactoryLevel::Guarded,
                    effective_level: FactoryLevel::Guarded,
                    level_note: None,
                    autonomous: false,
                    autonomous_mark: None,
                    folder: header.clone(),
                    worker: "auto".to_string(),
                    checks: 0,
                    checks_proven: false,
                    status_note: Some("discovered".to_string()),
                    machine: Some(machine.label.clone()),
                    source: Some("discovered".to_string()),
                });
            }
            mode = None;
            header.clear();
            body.clear();
        } else if mode.is_some() {
            body.push_str(line);
            body.push('\n');
        }
    }
    Ok(items)
}

fn run_new(
    eva_home: &Path,
    store: &FactoryStore,
    host: &dyn FactoryHost,
    args: NewFactoryArgs,
    json: bool,
) -> io::Result<ExitCode> {
    if args.checks.is_empty() || args.checks.iter().all(|c| c.trim().is_empty()) {
        return emit_error(
            "A factory recipe must have at least one check command.",
            json,
            2,
        );
    }
    if !args.folder.is_dir() {
        return emit_error(
            &format!(
                "Code folder '{}' does not exist or is not a directory.",
                args.folder.display()
            ),
            json,
            2,
        );
    }

    let level = match FactoryLevel::parse(&args.level) {
        Ok(l) => l,
        Err(e) => return emit_error(&e.0, json, 2),
    };
    if let Err(r) = level.check_allowed(work_level(eva_home)) {
        return emit_refusal(r, json);
    }

    if level == FactoryLevel::Autonomous && args.skip_baseline {
        return emit_error(
            "A factory with unproven checks (--skip-baseline) cannot be set to Autonomous.",
            json,
            2,
        );
    }

    let deliver = match args.merge_into.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(branch) => DeliverConfig {
            mode: DeliverMode::Merge,
            target_branch: Some(branch.to_string()),
            merge_to_main: args.merge_to_main,
        },
        None => DeliverConfig::own_branch(),
    };

    let limits = LimitsConfig {
        minutes_per_run: args.minutes_per_run,
        runs_at_once: args.runs_at_once,
        runs_per_day: args.runs_per_day,
    };

    let folder_str = eva_factory::clean_canonical_path(&args.folder)
        .to_string_lossy()
        .into_owned();

    let protected_paths = default_protected_paths(&args.checks, args.rules.as_deref());
    let recipe = FactoryRecipe {
        version: RECIPE_VERSION,
        name: args.name.clone(),
        folder: folder_str,
        rules_file: args.rules,
        checks: args.checks,
        worker: args.worker,
        level,
        repair_passes: args
            .repair_passes
            .unwrap_or_else(|| level.default_repair_passes()),
        deliver,
        limits,
        plugins: args.plugins,
        kits: args.kits,
        stages: ExtraStages {
            critic: args.critic,
            reviewers: args.reviewers,
            negative_test: args.negative_test,
        },
        protected_paths,
        proof: ProofConfig::default(),
        notes: args.notes,
        purpose: None,
        planner_model: None,
    };

    if let Err(err) = recipe.validate() {
        return emit_error(&err.0, json, 2);
    }

    // Main-branch merge guard.
    let main_branch = host.detect_main_branch(Path::new(&recipe.folder));
    if let Err(err) = recipe.check_main_branch_guard(main_branch.as_deref()) {
        return emit_error(&err.0, json, 2);
    }

    // If Autonomous or merge_into is requested, verify wb capabilities right away.
    if recipe.level == FactoryLevel::Autonomous || recipe.deliver.merge_target().is_some() {
        let wb_bin = match resolve_wb_bin(eva_home) {
            Ok(p) => p,
            Err(e) => return emit_error(&e, json, 1),
        };
        let help_text = match host.probe_wb_run_help(&wb_bin) {
            Ok(h) => h,
            Err(e) => return emit_error(&e.0, json, 1),
        };
        let caps = parse_wb_capabilities(&help_text);
        if recipe.level == FactoryLevel::Autonomous {
            if let Err(e) = caps.require_autonomous_or_merge("Setting Autonomous level") {
                return emit_error(&e.0, json, 2);
            }
        }
        if recipe.deliver.merge_target().is_some() {
            if let Err(e) = caps.require_autonomous_or_merge("Using a merge target") {
                return emit_error(&e.0, json, 2);
            }
        }
    }

    // Autonomous confirmation (repeats folder + limits, requires typing name or --confirm NAME).
    if recipe.level == FactoryLevel::Autonomous {
        if let Err(err) = confirm_autonomous(
            &recipe.name,
            &recipe.folder,
            &recipe.limits,
            args.confirm.as_deref(),
        ) {
            return emit_error(&err, json, 2);
        }
    }

    // Show recipe preview and ask once (unless --yes).
    if !args.yes {
        let preview = recipe.to_toml_string().unwrap_or_default();
        let mut err = io::stderr().lock();
        let _ = writeln!(err, "Recipe to save:\n{preview}");
        drop(err);
        if !prompt_yes_no("Save this factory recipe? [y/N]: ")? {
            return emit_error("Factory creation cancelled.", json, 1);
        }
    }

    // Baseline check on the untouched folder (unless --skip-baseline).
    let checks_proven = if args.skip_baseline {
        false
    } else {
        let mut trust = match store.load_trust() {
            Ok(t) => t,
            Err(e) => return emit_error(&e.0, json, 1),
        };
        let folder_path = Path::new(&recipe.folder);
        if !trust.is_trusted(folder_path, &recipe.checks) {
            if args.trust_folder {
                trust.record_trust(folder_path, &recipe.checks, Utc::now());
                if let Err(e) = store.save_trust(&trust) {
                    return emit_error(&e.0, json, 1);
                }
            } else {
                let mut err = io::stderr().lock();
                let _ = writeln!(err, "Folder: {}", recipe.folder);
                let _ = writeln!(err, "Check command(s) to run:");
                for cmd in &recipe.checks {
                    let _ = writeln!(err, "  {cmd}");
                }
                drop(err);
                if !prompt_yes_no("run these here? [y/N]: ")? {
                    return emit_error(
                        "Folder check commands were not trusted; factory was not saved.",
                        json,
                        2,
                    );
                }
                trust.record_trust(folder_path, &recipe.checks, Utc::now());
                if let Err(e) = store.save_trust(&trust) {
                    return emit_error(&e.0, json, 1);
                }
            }
        }

        if let Err((failed_cmd, tail)) = run_baseline_checks(host, folder_path, &recipe.checks) {
            if !tail.is_empty() && !json {
                let _ = writeln!(io::stderr(), "{tail}");
            }
            let msg = if tail.is_empty() {
                format!(
                    "Check '{failed_cmd}' failed on the untouched folder; the checks must pass on the untouched folder first."
                )
            } else if json {
                format!(
                    "Check '{failed_cmd}' failed on the untouched folder ({tail}); the checks must pass on the untouched folder first."
                )
            } else {
                format!(
                    "Check '{failed_cmd}' failed; the checks must pass on the untouched folder first."
                )
            };
            return emit_error(&msg, json, 1);
        }
        true
    };

    let mut state = FactoryState {
        checks_proven,
        keep_in_folder: args.keep_in_folder,
        folder_checksum: None,
    };
    if let Err(err) = store.save(&recipe, &mut state) {
        return emit_error(&err.0, json, 1);
    }

    let autonomous = recipe.level == FactoryLevel::Autonomous;
    if json {
        return print_json(&FactorySavedOutput {
            saved: true,
            name: recipe.name.clone(),
            level: recipe.level,
            autonomous,
            autonomous_mark: autonomous.then(|| AUTONOMOUS_MARK.to_string()),
            checks_proven,
            keep_in_folder: state.keep_in_folder,
            recipe_path: store.recipe_path(&recipe.name).display().to_string(),
        });
    }

    let mark = if autonomous {
        format!(" {AUTONOMOUS_MARK}")
    } else {
        String::new()
    };
    let unproven = if checks_proven {
        ""
    } else {
        " (checks not proven)"
    };
    out_line(&format!(
        "Saved factory '{}' [{}]{mark}{unproven} -> {}",
        recipe.name,
        recipe.level.display_name(),
        store.recipe_path(&recipe.name).display()
    ))?;
    Ok(ExitCode::SUCCESS)
}

fn run_show(
    eva_home: &Path,
    store: &FactoryStore,
    host: &dyn FactoryHost,
    name: &str,
    explain: bool,
    json: bool,
) -> io::Result<ExitCode> {
    let caps = match probe_wb_capabilities_if_available(eva_home, host) {
        Ok(c) => c,
        Err(err) => return emit_error(&err, json, 1),
    };

    let (mut recipe, mut state) = match store.load(name) {
        Ok(loaded) => loaded,
        Err(err) => return emit_error(&err.0, json, 1),
    };

    if let Err(err) = sync_folder_if_changed(store, &mut recipe, &mut state, json) {
        return emit_error(&err, json, 1);
    }

    let graph = build_graph_at_level(&recipe, &state, caps.as_ref(), work_level(eva_home));
    if json {
        return print_json(&graph);
    }

    let text = render_tree(&graph, explain);
    crate::out_str(&text)?;
    Ok(ExitCode::SUCCESS)
}

fn run_remove(
    store: &FactoryStore,
    name: &str,
    yes: bool,
    json: bool,
) -> io::Result<ExitCode> {
    if !store.recipe_path(name).is_file() {
        return emit_error(&format!("Factory '{name}' was not found."), json, 1);
    }
    if !yes
        && !prompt_yes_no(&format!(
            "Remove saved factory recipe '{name}' (code folder and branches are kept)? [y/N]: "
        ))?
    {
        return emit_error("Removal cancelled.", json, 1);
    }
    if let Err(err) = store.remove(name) {
        return emit_run_error(err, "factory_active", name, json);
    }
    if json {
        return print_json(&FactoryRemovedOutput {
            removed: true,
            name: name.to_string(),
        });
    }
    out_line(&format!(
        "Removed factory recipe '{name}' (code folder untouched)."
    ))?;
    Ok(ExitCode::SUCCESS)
}

fn run_level(
    eva_home: &Path,
    store: &FactoryStore,
    host: &dyn FactoryHost,
    args: LevelArgs,
    json: bool,
) -> io::Result<ExitCode> {
    let new_level = match FactoryLevel::parse(&args.level) {
        Ok(l) => l,
        Err(e) => return emit_error(&e.0, json, 2),
    };
    if let Err(r) = new_level.check_allowed(work_level(eva_home)) {
        return emit_refusal(r, json);
    }

    let (mut recipe, mut state) = match store.load(&args.name) {
        Ok(loaded) => loaded,
        Err(e) => return emit_error(&e.0, json, 1),
    };

    if let Err(err) = sync_folder_if_changed(store, &mut recipe, &mut state, json) {
        return emit_error(&err, json, 1);
    }

    if let Some(m) = args.minutes_per_run {
        recipe.limits.minutes_per_run = Some(m);
    }
    if let Some(c) = args.runs_at_once {
        recipe.limits.runs_at_once = Some(c);
    }
    if let Some(d) = args.runs_per_day {
        recipe.limits.runs_per_day = Some(d);
    }
    if let Some(r) = args.repair_passes {
        recipe.repair_passes = r;
    } else {
        recipe.repair_passes = new_level.default_repair_passes();
    }
    if let Some(branch) = args.merge_into.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        recipe.deliver = DeliverConfig {
            mode: DeliverMode::Merge,
            target_branch: Some(branch.to_string()),
            merge_to_main: args.merge_to_main,
        };
    }

    // Main-branch guard if merge target is configured.
    let main_branch = host.detect_main_branch(Path::new(&recipe.folder));
    if let Err(err) = recipe.check_main_branch_guard(main_branch.as_deref()) {
        return emit_error(&err.0, json, 2);
    }

    if new_level == FactoryLevel::Autonomous {
        if !state.checks_proven {
            return emit_error(
                &format!(
                    "Factory '{}' cannot be set to Autonomous because its checks are not proven.",
                    recipe.name
                ),
                json,
                2,
            );
        }
        if !recipe.limits.is_complete_for_autonomous() {
            return emit_error(
                "Autonomous factories require minutes_per_run, runs_at_once, and runs_per_day limits.",
                json,
                2,
            );
        }

        let wb_bin = match resolve_wb_bin(eva_home) {
            Ok(p) => p,
            Err(e) => return emit_error(&e, json, 1),
        };
        let help_text = match host.probe_wb_run_help(&wb_bin) {
            Ok(h) => h,
            Err(e) => return emit_error(&e.0, json, 1),
        };
        let caps = parse_wb_capabilities(&help_text);
        if let Err(e) = caps.require_autonomous_or_merge("Setting Autonomous level") {
            return emit_error(&e.0, json, 2);
        }

        if let Err(err) = confirm_autonomous(
            &recipe.name,
            &recipe.folder,
            &recipe.limits,
            args.confirm.as_deref(),
        ) {
            return emit_error(&err, json, 2);
        }
    } else if recipe.deliver.merge_target().is_some() {
        // Guarded and Assisted land on their own branch.
        recipe.deliver = DeliverConfig::own_branch();
    }

    recipe.level = new_level;
    if let Err(err) = store.save_eva_only(&recipe, &state) {
        return emit_error(&err.0, json, 1);
    }

    let autonomous = recipe.level == FactoryLevel::Autonomous;
    if json {
        return print_json(&FactoryLevelOutput {
            name: recipe.name,
            level: recipe.level,
            autonomous,
            autonomous_mark: autonomous.then(|| AUTONOMOUS_MARK.to_string()),
            limits: recipe.limits,
        });
    }

    let mark = if autonomous {
        format!(" {AUTONOMOUS_MARK}")
    } else {
        String::new()
    };
    out_line(&format!(
        "Factory '{}' is now {}{mark}.",
        recipe.name,
        recipe.level.display_name()
    ))?;
    Ok(ExitCode::SUCCESS)
}

fn emit_run_error(error: RunError, conflict: &str, name: &str, json: bool) -> io::Result<ExitCode> {
    match error {
        RunError::Active { run_id, message } => {
            if eva_factory::validate_factory_name(name).is_err() || !runs::valid_id(&run_id) {
                return emit_error(runs::INCONSISTENT, json, 1);
            }
            let separator = if name.starts_with('-') { "-- " } else { "" };
            let inspect = format!("eva factory runs {separator}{name} {run_id}");
            if !json {
                return emit_error(&format!("{message}\n{inspect}"), false, 2);
            }
            let _ = print_json(&serde_json::json!({
                "code": conflict, "active_run_id": run_id, "error": message,
                "inspect_command": inspect
            }))?;
            Ok(ExitCode::from(2))
        }
        RunError::Failed(e) => emit_error(&e.0, json, 1),
        other => emit_error(&other.into_error().0, json, 2),
    }
}

fn run_execute(
    eva_home: &Path,
    store: &FactoryStore,
    host: &dyn FactoryHost,
    name: &str,
    task: &str,
    dry_run: bool,
    json: bool,
) -> io::Result<ExitCode> {
    let (mut recipe, mut state) = match store.load(name) {
        Ok(loaded) => loaded,
        Err(e) => return emit_error(&e.0, json, 1),
    };

    if let Err(err) = sync_folder_if_changed(store, &mut recipe, &mut state, json) {
        return emit_error(&err, json, 1);
    }

    let wb_bin = match resolve_wb_bin(eva_home) {
        Ok(p) => p,
        Err(e) => return emit_error(&e, json, 1),
    };
    let help_text = match host.probe_wb_run_help(&wb_bin) {
        Ok(h) => h,
        Err(e) => return emit_error(&e.0, json, 1),
    };
    let caps = parse_wb_capabilities(&help_text);
    let main_branch = host.detect_main_branch(Path::new(&recipe.folder));

    let work = work_level(eva_home);
    let plan = match build_wb_run_plan(&wb_bin, &recipe, task, &caps, main_branch.as_deref(), work) {
        Ok(p) => p,
        Err(e) => return emit_error(&e.0, json, 2),
    };

    let result = match store.run_checked(&recipe, task, work, dry_run, || {
        host.run_wb(&wb_bin, &plan.args)
    }) {
        Ok(out) => out,
        Err(e) => return emit_run_error(e, "task_in_progress", name, json),
    };

    let autonomous = recipe.level == FactoryLevel::Autonomous;
    let command_line = plan.command_line();
    let Some(out) = result else {
        if json {
            return print_json(&FactoryRunOutput {
                effective_level: recipe.level.capped(work),
                name: recipe.name,
                level: recipe.level,
                autonomous,
                autonomous_mark: autonomous.then(|| AUTONOMOUS_MARK.to_string()),
                dry_run: true,
                program: plan.program,
                args: plan.args,
                command_line,
                notices: plan.notices,
                exit_code: None,
                stdout: None,
                stderr: None,
            });
        }
        if autonomous {
            out_line(&format!("{AUTONOMOUS_MARK} Factory '{}'", recipe.name))?;
        }
        for notice in &plan.notices {
            out_line(notice)?;
        }
        out_line(&command_line)?;
        return Ok(ExitCode::SUCCESS);
    };
    let eva_factory::CommandOutput { success, exit_code, stdout, stderr } = out;

    if json {
        let code = if success { 0 } else { 1 };
        let _ = print_json(&FactoryRunOutput {
            effective_level: recipe.level.capped(work),
            name: recipe.name,
            level: recipe.level,
            autonomous,
            autonomous_mark: autonomous.then(|| AUTONOMOUS_MARK.to_string()),
            dry_run: false,
            program: plan.program,
            args: plan.args,
            command_line,
            notices: plan.notices,
            exit_code,
            stdout: Some(stdout),
            stderr: Some(stderr),
        })?;
        return Ok(ExitCode::from(code));
    }

    if autonomous {
        out_line(&format!("{AUTONOMOUS_MARK} Factory '{}'", recipe.name))?;
    }
    for notice in &plan.notices {
        out_line(notice)?;
    }
    if !stdout.is_empty() {
        crate::out_str(&stdout)?;
    }
    if !stderr.is_empty() {
        let _ = write!(io::stderr(), "{stderr}");
    }
    if success {
        Ok(ExitCode::SUCCESS)
    } else {
        Ok(ExitCode::from(exit_code.unwrap_or(1).clamp(1, 255) as u8))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(1);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let n = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "eva-cli-factory-{prefix}-{}-{n}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn validate_cli_machine_arg_accepts_saved_and_rejects_raw_ssh_targets() {
        let saved = vec![MachineSummary {
            label: "fedora".to_string(),
            target: "user@192.0.2.10".to_string(),
            port: None,
            os: None,
            require_pq_kex: false,
            checked: None,
            last_check: None,
        }];
        assert_eq!(validate_cli_machine_arg("local", &saved).unwrap(), "local");
        assert_eq!(validate_cli_machine_arg("all", &saved).unwrap(), "all");
        assert_eq!(validate_cli_machine_arg("FEDORA", &saved).unwrap(), "fedora");
        assert!(validate_cli_machine_arg("user@192.0.2.99", &saved).is_err());
    }

    #[test]
    fn run_import_creates_recipe_and_rejects_duplicate() {
        let home = TempDir::new("import-home");
        let repo = TempDir::new("import-repo");
        fs::write(
            repo.0.join("factory.yaml"),
            "name: cli-demo\nchecks:\n  - cargo test\n",
        )
        .unwrap();
        let store = FactoryStore::new(&home.0);
        let code = run_import(&store, &repo.0, None, true).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let (recipe, _) = store.load("cli-demo").unwrap();
        assert_eq!(recipe.checks, vec!["cargo test"]);

        let dup = run_import(&store, &repo.0, None, true).unwrap();
        assert_ne!(dup, ExitCode::SUCCESS);
    }
}
