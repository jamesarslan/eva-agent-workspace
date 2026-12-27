//! HTTP routes exposing `eva-factory` and `eva-lookaround` under `/api/local/*`.
//!
//! All routes are mounted behind the daemon's bearer-auth layer (`require_api_bearer`) and
//! enforce Cloudflare Zero Trust Access when configured. Blocking filesystem and process work
//! runs on Tokio's blocking pool.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post, put};
use axum::Router;
use chrono::Utc;
use eva_factory::engine::run_baseline_checks;
use eva_factory::store::RunError;
use eva_factory::{
    build_graph_at_level, build_wb_run_plan, default_protected_paths, import_factory_from_folder,
    parse_wb_capabilities, validate_factory_name, DeliverConfig, DeliverMode, ExtraStages,
    FactoryError, FactoryHost, FactoryLevel, FactoryRecipe, FactoryState, FactoryStore,
    LimitsConfig, ProofConfig, RealFactoryHost, WbCapabilities, WorkLevel, WorkLevelRefusal,
    AUTONOMOUS_MARK,
    RECIPE_VERSION,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::{default_data_dir, EvaConfig};
use crate::remote_machines::{
    parse_machine_selection, MachineSelection, RemoteMachineClient, RemoteWarning,
    SshRemoteMachineClient,
};

mod batch;
pub(crate) use batch::Batches;

/// Default lifetime of a one-time creation confirmation id (5 minutes).
pub const DEFAULT_CONFIRM_TTL_SECS: u64 = 300;

/// How long a probed `wb run --help` answer is reused for graphs (one minute).
const WB_HELP_CACHE_SECS: u64 = 60;

/// A remembered `wb run --help` probe: when, for which wb, and what it said.
type WbHelpCache = Arc<Mutex<Option<(Instant, PathBuf, Option<WbCapabilities>)>>>;

#[derive(Debug, Clone)]
struct PendingFactory {
    recipe: FactoryRecipe,
    keep_in_folder: bool,
    created_at: Instant,
}

/// Shared state for factory and lookaround routes, with injectable seams for unit tests.
#[derive(Clone)]
pub struct FactoriesState {
    cfg: Arc<EvaConfig>,
    db: Option<crate::db::EvaDb>,
    eva_home: Option<PathBuf>,
    host: Arc<dyn FactoryHost + Send + Sync>,
    remote: Arc<dyn RemoteMachineClient>,
    clock: Arc<dyn Fn() -> Instant + Send + Sync>,
    pending_ttl: Duration,
    pending: Arc<Mutex<HashMap<String, PendingFactory>>>,
    wb_help_cache: WbHelpCache,
    batches: batch::Batches,
}

impl FactoriesState {
    pub fn new(cfg: Arc<EvaConfig>, db: Option<crate::db::EvaDb>) -> Self {
        Self {
            cfg,
            db,
            eva_home: None,
            host: Arc::new(RealFactoryHost),
            remote: Arc::new(SshRemoteMachineClient),
            clock: Arc::new(Instant::now),
            pending_ttl: Duration::from_secs(DEFAULT_CONFIRM_TTL_SECS),
            pending: Arc::new(Mutex::new(HashMap::new())),
            wb_help_cache: Arc::new(Mutex::new(None)),
            batches: batch::Batches::default(),
        }
    }

    #[cfg(test)]
    pub fn with_test_seams(
        cfg: Arc<EvaConfig>,
        eva_home: PathBuf,
        host: Arc<dyn FactoryHost + Send + Sync>,
        clock: Arc<dyn Fn() -> Instant + Send + Sync>,
        pending_ttl: Duration,
    ) -> Self {
        Self {
            cfg,
            db: None,
            eva_home: Some(eva_home),
            host,
            remote: Arc::new(SshRemoteMachineClient),
            clock,
            pending_ttl,
            pending: Arc::new(Mutex::new(HashMap::new())),
            wb_help_cache: Arc::new(Mutex::new(None)),
            batches: batch::Batches::default(),
        }
    }

    #[cfg(test)]
    pub fn with_remote_client(mut self, remote: Arc<dyn RemoteMachineClient>) -> Self {
        self.remote = remote;
        self
    }
    fn resolve_eva_home(&self) -> PathBuf {
        self.eva_home.clone().unwrap_or_else(default_data_dir)
    }

    fn wb_bin(&self) -> PathBuf {
        PathBuf::from(&self.cfg.workbench.wb_bin)
    }
}

/// The computer's safety level, read fresh from `<EVA_HOME>/work-level.json` (Safe when missing
/// or unreadable).
fn work_level(eva_home: &Path) -> WorkLevel {
    eva_worklevel::current_level(eva_home)
}

/// 409 `above_work_level` with the contract body.
fn refusal_response(r: WorkLevelRefusal) -> Response {
    (StatusCode::CONFLICT, Json(r.to_json())).into_response()
}

/// What the installed wb can do, probed like the CLI does and remembered for a minute so
/// opening graphs does not start wb every time. `None` when wb cannot be asked.
fn cached_wb_capabilities(
    host: &dyn FactoryHost,
    wb_bin: &Path,
    cache: &WbHelpCache,
    now: Instant,
) -> Option<WbCapabilities> {
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, bin, caps)) = guard.as_ref() {
            if bin == wb_bin && now.saturating_duration_since(*at) < Duration::from_secs(WB_HELP_CACHE_SECS) {
                return caps.clone();
            }
        }
    }
    let caps = host
        .probe_wb_run_help(wb_bin)
        .ok()
        .map(|help| parse_wb_capabilities(&help));
    *cache.lock().unwrap_or_else(|e| e.into_inner()) = Some((now, wb_bin.to_path_buf(), caps.clone()));
    caps
}

/// Mount `/api/local/look` and `/api/local/factories*` using the real host.
pub fn routes<S: Clone + Send + Sync + 'static>(
    cfg: Arc<EvaConfig>,
    db: crate::db::EvaDb,
    batches: Batches,
) -> Router<S> {
    routes_with_state(FactoriesState { batches, ..FactoriesState::new(cfg, Some(db)) })
}

/// Mount `/api/local/look` and `/api/local/factories*` with explicit [`FactoriesState`].
pub fn routes_with_state<S: Clone + Send + Sync + 'static>(state: FactoriesState) -> Router<S> {
    Router::new()
        .route("/api/local/look", get(api_look))
        .route("/api/local/factories", get(api_list_factories))
        .route("/api/local/factories/plan", post(api_plan_factory))
        .route("/api/local/factories/prepare", post(api_prepare_factory))
        .route("/api/local/factories/confirm", post(api_confirm_factory))
        .route("/api/local/factories/import", post(api_import_factory))
        .route(
            "/api/local/factories/{name}",
            get(api_get_factory).delete(api_delete_factory),
        )
        .route("/api/local/factories/{name}/graph", get(api_factory_graph))
        .route(
            "/api/local/factories/{name}/level",
            put(api_set_level).post(api_set_level),
        )
        .route("/api/local/factories/{name}/run", post(api_run_factory))
        .route("/api/local/factories/{name}/batch", get(batch::read).post(batch::change))
        .with_state(state)
}

// ------------------------------------------------------------------------------------------------
// Error & auth helpers
// ------------------------------------------------------------------------------------------------

fn err(status: StatusCode, code: &str, msg: impl Into<String>) -> Response {
    (
        status,
        Json(json!({ "error": msg.into(), "code": code })),
    )
        .into_response()
}

pub(crate) fn owner(cfg: &EvaConfig, headers: &HeaderMap) -> Result<String, Response> {
    let allowed = &cfg.server.cf_access_allowed_emails;
    if allowed.is_empty() {
        return Ok("local-owner".into());
    }
    let email = headers
        .get("cf-access-authenticated-user-email")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    if !email.is_empty() && allowed.iter().any(|a| a.eq_ignore_ascii_case(email)) {
        Ok(email.to_string())
    } else {
        Err(err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "Cloudflare Zero Trust Access header missing or email not allowlisted",
        ))
    }
}

fn factory_err_response(e: FactoryError) -> Response {
    let msg = e.0;
    if msg.contains("was not found.") {
        err(StatusCode::NOT_FOUND, "not_found", msg)
    } else {
        err(StatusCode::BAD_REQUEST, "invalid_request", msg)
    }
}

fn check_autonomous_confirm(name: &str, confirm: Option<&str>) -> Result<(), Response> {
    match confirm {
        Some(given) if given == name => Ok(()),
        Some(given) => Err(err(
            StatusCode::BAD_REQUEST,
            "autonomous_confirm_failed",
            format!(
                "Autonomous confirmation failed: expected factory name '{name}', got '{given}'."
            ),
        )),
        None => Err(err(
            StatusCode::BAD_REQUEST,
            "autonomous_confirm_required",
            format!(
                "Autonomous mode was not confirmed; type '{name}' or pass --confirm {name}."
            ),
        )),
    }
}

// ------------------------------------------------------------------------------------------------
// Wire types
// ------------------------------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
struct LookQuery {
    folder: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct ListFactoriesQuery {
    machine: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ImportFactoryRequest {
    folder: String,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct FactoryListItem {
    name: String,
    folder: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    batch_supported: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    batch: Option<serde_json::Value>,
    level: FactoryLevel,
    /// The level the factory really runs at on this computer (never above the safety level).
    #[serde(default)]
    effective_level: FactoryLevel,
    /// Plain note when `effective_level` is lower than the saved `level`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    level_note: Option<String>,
    autonomous: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    autonomous_mark: Option<String>,
    worker: String,
    checks: Vec<String>,
    checks_proven: bool,
    deliver: DeliverConfig,
    limits: LimitsConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    machine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    purpose: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    planner_model: Option<String>,
}
#[derive(Debug, Serialize, Deserialize)]
struct FactoryDetailResponse {
    recipe: FactoryRecipe,
    state: FactoryState,
    autonomous: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    autonomous_mark: Option<String>,
    /// The level the factory really runs at on this computer (never above the safety level).
    #[serde(default)]
    effective_level: FactoryLevel,
    /// Plain note when `effective_level` is lower than the saved level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    level_note: Option<String>,
}

impl FactoryDetailResponse {
    fn new(recipe: FactoryRecipe, state: FactoryState, work: WorkLevel) -> Self {
        let autonomous = recipe.level == FactoryLevel::Autonomous;
        Self {
            effective_level: recipe.level.capped(work),
            level_note: recipe.level.capped_note(work),
            recipe,
            state,
            autonomous,
            autonomous_mark: autonomous.then(|| AUTONOMOUS_MARK.to_string()),
        }
    }
}

fn default_worker() -> String {
    "auto".to_string()
}

#[derive(Debug, Deserialize)]
struct PrepareFactoryRequest {
    folder: String,
    name: String,
    checks: Vec<String>,
    #[serde(default = "default_worker")]
    worker: String,
    #[serde(default)]
    level: Option<String>,
    #[serde(default)]
    rules_file: Option<String>,
    #[serde(default)]
    repair_passes: Option<u32>,
    #[serde(default)]
    deliver: Option<DeliverConfig>,
    #[serde(default)]
    limits: Option<LimitsConfig>,
    #[serde(default)]
    plugins: Vec<String>,
    #[serde(default)]
    kits: Vec<String>,
    #[serde(default)]
    stages: Option<ExtraStages>,
    #[serde(default)]
    protected_paths: Option<Vec<String>>,
    #[serde(default)]
    proof: Option<ProofConfig>,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    purpose: Option<String>,
    #[serde(default)]
    planner_model: Option<String>,
    #[serde(default)]
    keep_in_folder: bool,
}

#[derive(Debug, Deserialize)]
struct PlanFactoryRequest {
    folder: String,
    #[serde(default)]
    purpose: Option<String>,
    #[serde(default)]
    planner_model: Option<String>,
}

#[derive(Debug, Serialize)]
struct PrepareFactoryResponse {
    confirm_id: String,
    expires_in_secs: u64,
    folder: String,
    recipe: FactoryRecipe,
    /// For the person to read before a yes, with every sign that a page would hide. The recipe has
    /// them as they run.
    checks_to_run: Vec<String>,
    keep_in_folder: bool,
    trust_required: bool,
    autonomous: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    autonomous_mark: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ConfirmFactoryRequest {
    confirm_id: String,
    #[serde(default)]
    trust: bool,
    #[serde(default)]
    confirm: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SetLevelRequest {
    level: String,
    #[serde(default)]
    confirm: Option<String>,
    #[serde(default)]
    minutes_per_run: Option<u32>,
    #[serde(default)]
    runs_at_once: Option<u32>,
    #[serde(default)]
    runs_per_day: Option<u32>,
    #[serde(default)]
    repair_passes: Option<u32>,
    #[serde(default)]
    merge_into: Option<String>,
    #[serde(default)]
    merge_to_main: Option<bool>,
}

#[derive(Debug, Serialize)]
struct SetLevelResponse {
    name: String,
    level: FactoryLevel,
    autonomous: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    autonomous_mark: Option<String>,
    limits: LimitsConfig,
    deliver: DeliverConfig,
    repair_passes: u32,
}

#[derive(Debug, Deserialize)]
struct RunFactoryRequest {
    task: String,
    #[serde(default)]
    expected_recipe_revision: Option<String>,
    #[serde(default)]
    dry_run: bool,
}

#[derive(Debug, Serialize)]
struct RunFactoryResponse {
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

// ------------------------------------------------------------------------------------------------
// Handlers
// ------------------------------------------------------------------------------------------------

async fn api_look(
    State(st): State<FactoriesState>,
    headers: HeaderMap,
    Query(q): Query<LookQuery>,
) -> Response {
    if let Err(e) = owner(&st.cfg, &headers) {
        return e;
    }
    let folder = match eva_local::validate_existing_folder(q.folder.as_deref().unwrap_or("")) {
        Ok(p) => p,
        Err(e) => return err(StatusCode::BAD_REQUEST, "invalid_folder", e.to_string()),
    };
    match tokio::task::spawn_blocking(move || eva_lookaround::look(&folder)).await {
        Ok(Ok(mut report)) => {
            remove_status_checks(&mut report.proposed_check);
            Json(report).into_response()
        }
        Ok(Err(e)) => err(StatusCode::BAD_REQUEST, "look_failed", e.to_string()),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Looking at folder failed.",
        ),
    }
}

fn sanitize_suggested_factory_name(raw: &str) -> String {
    let slug: String = raw
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let trimmed = slug.trim_matches('-');
    let collapsed: String = trimmed
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if collapsed.len() >= 2 && collapsed.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) {
        collapsed.chars().take(40).collect()
    } else {
        "project-factory".to_string()
    }
}

// A successful status listing says nothing about whether the project works.
fn status_only(command: &str) -> bool {
    command.split("&&").all(|part| {
        let mut words = part.split_whitespace();
        words.next() == Some("git")
            && words.next() == Some("status")
            && words.all(|arg| !arg.contains([';', '|', '&']))
    })
}

fn remove_status_checks(proposal: &mut eva_lookaround::ProposedCheck) {
    proposal.commands.retain(|cmd| !status_only(cmd));
    if proposal.commands.is_empty() {
        proposal.reason =
            "No project check found. Enter a test, lint or build command before saving.".into();
        proposal.evidence.clear();
    }
}

// Use the bounded walk's manifest prefix. Only fixed script names can enter a
// command, never the script body, arbitrary keys or the user's purpose text.
fn optional_node_checks(
    files: &eva_lookaround::walk::WalkResult,
    tools: &[eva_lookaround::BuildTool],
    baseline: &[String],
) -> Vec<String> {
    let Some(manager) = tools.iter().find(|t| {
        matches!(t.name.as_str(), "npm" | "yarn" | "pnpm" | "bun")
            && t.evidence.iter().any(|e| e == "package.json")
    }) else {
        return Vec::new();
    };
    let Some(manifest) = files
        .file_heads
        .get("package.json")
        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
    else {
        return Vec::new();
    };
    [
        "test:unit",
        "test:browser",
        "test:e2e",
        "test:integration",
        "typecheck",
        "lint",
    ]
    .into_iter()
    .filter(|key| {
        manifest["scripts"][*key]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
    })
    .map(|key| format!("{} run {key}", manager.name))
    .filter(|cmd| !baseline.contains(cmd))
    .collect()
}

fn validate_planner(st: &FactoriesState, planner: Option<&str>) -> Result<(), Response> {
    if planner.is_some_and(|id| crate::agent_profiles::chat_only_or_missing(st.db.as_ref(), id)) {
        return Err(err(StatusCode::BAD_REQUEST, "invalid_planner_model",
            "Choose a model available outside Chat or clear the preference."));
    }
    Ok(())
}

// A recipe or task can be written to disk and shown again after restart.
// Neither a credential nor a temporary chat lock belongs in that record.
fn validate_saved_text<'a>(
    st: &FactoriesState,
    fields: impl IntoIterator<Item = &'a String>,
) -> Result<(), Response> {
    if fields.into_iter().any(|text| match &st.db {
        Some(db) => db.secrets_vault.unsafe_for_memory(text),
        None => text.contains(":L$$") || !crate::evidence_gate::find_secret_spans(text).is_empty(),
    }) {
        return Err(err(StatusCode::BAD_REQUEST, "private_text",
            "Remove credentials and protected placeholders before continuing. Use Models or Plugins to sign in."));
    }
    Ok(())
}

async fn api_plan_factory(
    State(st): State<FactoriesState>,
    headers: HeaderMap,
    Json(req): Json<PlanFactoryRequest>,
) -> Response {
    if let Err(e) = owner(&st.cfg, &headers) {
        return e;
    }
    if let Err(e) = validate_saved_text(&st, req.purpose.iter().chain(&req.planner_model)) {
        return e;
    }
    if let Err(e) = validate_planner(&st, req.planner_model.as_deref()) {
        return e;
    }
    let folder = match eva_local::validate_existing_folder(&req.folder) {
        Ok(p) => p,
        Err(e) => return err(StatusCode::BAD_REQUEST, "invalid_folder", e.to_string()),
    };
    let purpose = req
        .purpose
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let planner_model = req
        .planner_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    match tokio::task::spawn_blocking(move || {
        // Reuse the same bounded inspection and check selection as /look,
        // keeping the manifest prefix only long enough to find optional tests.
        use eva_lookaround::{git, tools, walk, LookOptions, RealGitRunner};
        let files = walk::walk_folder(&folder, &LookOptions::default())?;
        let build_tools =
            tools::detect_build_tools(&files.all_files, &files.special_dirs, &files.file_heads);
        let ci = tools::extract_ci_files(&files.all_files, &files.file_heads);
        let mut proposed = tools::propose_check(&files.all_files, &ci, &build_tools);
        remove_status_checks(&mut proposed);
        let optional_checks = optional_node_checks(&files, &build_tools, &proposed.commands);
        let mut evidence = proposed.evidence;
        if !optional_checks.is_empty() && !evidence.iter().any(|file| file == "package.json") {
            evidence.push("package.json".to_string());
        }
        let suggested_checks = proposed.commands;
        let suggested_name = sanitize_suggested_factory_name(
            folder
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("factory"),
        );
        let suggested_rules_file = files.agent_rules.first().map(|r| r.path.clone());
        let mut suggested_protected_paths =
            default_protected_paths(&suggested_checks, suggested_rules_file.as_deref());
        for path in &evidence {
            if matches!(
                path.as_str(),
                "package.json"
                    | "package-lock.json"
                    | "yarn.lock"
                    | "pnpm-lock.yaml"
                    | "bun.lock"
                    | "bun.lockb"
            ) && !suggested_protected_paths.contains(path)
            {
                suggested_protected_paths.push(path.clone());
            }
        }
        let suggested_level = FactoryLevel::Guarded;
        let suggested_worker = "auto";
        let mut parts = vec![format!("{} files", files.size.files)];
        parts.extend(files.languages.iter().take(3).map(|l| l.name.clone()));
        parts.extend(build_tools.iter().take(3).map(|t| t.name.clone()));
        if let Some(rules) = &suggested_rules_file {
            parts.push(rules.clone());
        }
        if let Some(branch) = git::inspect_git(&folder, &RealGitRunner).branch {
            parts.push(format!("Branch {branch}"));
        }
        let context_summary = parts.join(" · ");
        let mut rationale = vec![proposed.reason];
        if !optional_checks.is_empty() {
            rationale.push("Other checks in package.json can be added before review.".to_string());
        }
        rationale.push(
            "Guarded mode pauses before edits. Review each command before allowing it to run."
                .to_string(),
        );

        Ok::<_, eva_lookaround::LookError>(json!({
            "folder": folder.display().to_string(),
            "purpose": purpose,
            "planner_model": planner_model,
            "suggested_name": suggested_name,
            "planning_method": "folder_inspection",
            "model_called": false,
            "check_evidence": evidence,
            "optional_checks": optional_checks,
            "suggested_checks": suggested_checks,
            "suggested_rules_file": suggested_rules_file,
            "suggested_level": suggested_level.as_str(),
            "suggested_worker": suggested_worker,
            "suggested_protected_paths": suggested_protected_paths,
            "context_summary": context_summary,
            "rationale": rationale,
        }))
    })
    .await
    {
        Ok(Ok(plan)) => Json(plan).into_response(),
        Ok(Err(e)) => err(StatusCode::BAD_REQUEST, "look_failed", e.to_string()),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Planning factory failed.",
        ),
    }
}

async fn api_list_factories(
    State(st): State<FactoriesState>,
    headers: HeaderMap,
    Query(q): Query<ListFactoriesQuery>,
) -> Response {
    if let Err(e) = owner(&st.cfg, &headers) {
        return e;
    }
    let eva_home = st.resolve_eva_home();
    let remote = Arc::clone(&st.remote);
    let machine_param = q.machine;

    let res = tokio::task::spawn_blocking(move || {
        let saved_machines = remote.list_saved_machines(&eva_home);
        let machine_labels: Vec<String> = saved_machines.iter().map(|m| m.label.clone()).collect();
        let selection = match parse_machine_selection(machine_param.as_deref(), &saved_machines) {
            Ok(sel) => sel,
            Err(msg) => return Err((StatusCode::BAD_REQUEST, "unknown_machine", msg)),
        };

        let mut items = Vec::new();
        let mut warnings = Vec::new();

        if matches!(selection, MachineSelection::Local | MachineSelection::All) {
            let work = work_level(&eva_home);
            let store = FactoryStore::new(&eva_home);
            let names = store.list_names().map_err(|e| {
                (
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    e.0,
                )
            })?;
            for name in names {
                if let Ok((recipe, state)) = store.load(&name) {
                    let autonomous = recipe.level == FactoryLevel::Autonomous;
                    items.push(FactoryListItem {
                        batch_supported: Some(true),
                        batch: st.batches.summary(&recipe),
                        name: recipe.name,
                        folder: recipe.folder,
                        level: recipe.level,
                        effective_level: recipe.level.capped(work),
                        level_note: recipe.level.capped_note(work),
                        autonomous,
                        autonomous_mark: autonomous.then(|| AUTONOMOUS_MARK.to_string()),
                        worker: recipe.worker,
                        checks: recipe.checks,
                        checks_proven: state.checks_proven,
                        deliver: recipe.deliver,
                        limits: recipe.limits,
                        machine: None,
                        source: Some("recipe".to_string()),
                        purpose: recipe.purpose,
                        planner_model: recipe.planner_model,
                    });
                }
            }
        }

        let remote_targets: Vec<&eva_machines::MachineSummary> = match &selection {
            MachineSelection::Local => Vec::new(),
            MachineSelection::All => saved_machines.iter().collect(),
            MachineSelection::Named(label) => saved_machines
                .iter()
                .filter(|m| m.label.eq_ignore_ascii_case(label))
                .collect(),
        };

        for target in remote_targets {
            match remote.list_remote_factories(target) {
                Ok(remote_items) => {
                    for r in remote_items {
                        let autonomous = r.level == FactoryLevel::Autonomous;
                        // The other computer's own safety level decides there; it is not known here.
                        items.push(FactoryListItem {
                            batch_supported: None,
                            batch: None,
                            name: r.name,
                            folder: r.folder,
                            level: r.level,
                            effective_level: r.level,
                            level_note: None,
                            autonomous,
                            autonomous_mark: autonomous.then(|| AUTONOMOUS_MARK.to_string()),
                            worker: r.worker,
                            checks: r.checks,
                            checks_proven: r.checks_proven,
                            deliver: DeliverConfig::own_branch(),
                            limits: LimitsConfig::default(),
                            machine: Some(r.machine),
                            source: Some(r.source),
                            purpose: None,
                            planner_model: None,
                        });
                    }
                }
                Err(msg) => {
                    warnings.push(RemoteWarning {
                        machine: target.label.clone(),
                        error: msg,
                    });
                }
            }
        }

        Ok(json!({
            "factories": items,
            "machine": selection.as_str(),
            "machines": machine_labels,
            "warnings": warnings,
        }))
    })
    .await;

    match res {
        Ok(Ok(body)) => Json(body).into_response(),
        Ok(Err((status, code, msg))) => err(status, code, msg),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Listing factories failed.",
        ),
    }
}

async fn api_import_factory(
    State(st): State<FactoriesState>,
    headers: HeaderMap,
    Json(req): Json<ImportFactoryRequest>,
) -> Response {
    if let Err(e) = owner(&st.cfg, &headers) {
        return e;
    }
    let folder = match eva_local::validate_existing_folder(&req.folder) {
        Ok(p) => p,
        Err(e) => return err(StatusCode::BAD_REQUEST, "invalid_folder", e.to_string()),
    };
    let eva_home = st.resolve_eva_home();
    let name_override = req.name;
    match tokio::task::spawn_blocking(move || {
        let store = FactoryStore::new(&eva_home);
        let recipe = import_factory_from_folder(&store, &folder, name_override.as_deref())?;
        let (recipe, state) = store.load(&recipe.name)?;
        Ok::<_, FactoryError>((recipe, state, work_level(&eva_home)))
    })
    .await
    {
        Ok(Ok((recipe, state, work))) => {
            Json(FactoryDetailResponse::new(recipe, state, work)).into_response()
        }
        Ok(Err(e)) => factory_err_response(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Importing factory failed.",
        ),
    }
}

// This identifies the parsed recipe and safety setting that will be used to
// build the command. History, claims and formatting never change the revision.
fn recipe_revision(recipe: &FactoryRecipe, work: WorkLevel) -> Result<String, FactoryError> {
    let source = format!("{}\n{}", work.as_str(), recipe.to_toml_string()?);
    Ok(eva_factory::store::sha256_hex(source.as_bytes()))
}

#[derive(Serialize)]
struct ActiveRun {
    id: String,
    status: eva_factory::RunStatus,
    started_at: chrono::DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    worker: Option<String>,
    task_summary: String,
}

fn active_runs(ledger: eva_factory::RunLedger) -> Vec<ActiveRun> {
    ledger.runs.into_iter()
        .filter(|run| run.status == eva_factory::RunStatus::Running)
        .map(|run| ActiveRun {
            id: run.id,
            status: run.status,
            started_at: run.started_at,
            worker: run.worker,
            task_summary: if crate::evidence_gate::scan_deterministic_secrets(&run.task).is_empty() {
                run.task.trim().lines().next().unwrap_or("").chars().take(100).collect()
            } else {
                "Task details hidden".to_owned()
            },
        }).collect()
}

// The factory command can finish while the Workbench run still needs review.
// Keep its record separate from Workbench IDs, prompts, output and proof.
#[derive(Serialize)]
struct LatestResult {
    id: String,
    status: eva_factory::RunStatus,
    finished_at: chrono::DateTime<Utc>,
}

fn latest_result(ledger: &eva_factory::RunLedger) -> Option<LatestResult> {
    use eva_factory::RunStatus::Running;

    // Concurrent commands can finish in a different order than they started.
    let row = ledger.runs.iter().filter(|r| r.status != Running).max_by_key(|r| r.finished_at)?;
    let end = row.finished_at?;
    // Incomplete or ambiguous history must not promote an older outcome.
    let valid_times = ledger.runs.iter().all(|r| match r.status {
        Running => r.finished_at.is_none(),
        _ => r.finished_at.is_some_and(|t| t >= r.started_at),
    });
    let matches = ledger.runs.iter().filter(|r| r.id == row.id || r.finished_at == Some(end));
    if !valid_times || matches.count() != 1 {
        return None;
    }
    // Only expose the generated record ID, never arbitrary saved text.
    let prefix = format!("run-{}-", row.started_at.timestamp_millis());
    let seq = row.id.strip_prefix(&prefix)?;
    if seq.starts_with(['0', '+']) || seq.parse::<u64>().is_err() {
        return None;
    }
    Some(LatestResult { id: row.id.clone(), status: row.status, finished_at: end })
}

#[derive(Serialize)]
struct FactoryInspection {
    #[serde(flatten)]
    detail: FactoryDetailResponse,
    recipe_revision: String,
    active_runs: Option<Vec<ActiveRun>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    latest_result: Option<LatestResult>,
}

async fn api_get_factory(
    State(st): State<FactoriesState>,
    headers: HeaderMap,
    AxumPath(name): AxumPath<String>,
) -> Response {
    if let Err(e) = owner(&st.cfg, &headers) {
        return e;
    }
    let eva_home = st.resolve_eva_home();
    match tokio::task::spawn_blocking(move || {
        let store = FactoryStore::new(&eva_home);
        let (recipe, state) = store.load(&name)?;
        let work = work_level(&eva_home);
        let ledger = store.load_runs(&name).ok();
        Ok::<_, FactoryError>(FactoryInspection {
            recipe_revision: recipe_revision(&recipe, work)?,
            latest_result: ledger.as_ref().and_then(latest_result),
            active_runs: ledger.map(active_runs),
            detail: FactoryDetailResponse::new(recipe, state, work),
        })
    })
    .await
    {
        Ok(Ok(detail)) => ([(axum::http::header::CACHE_CONTROL, "no-store")], Json(detail)).into_response(),
        Ok(Err(e)) => factory_err_response(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Loading factory failed.",
        ),
    }
}

async fn api_factory_graph(
    State(st): State<FactoriesState>,
    headers: HeaderMap,
    AxumPath(name): AxumPath<String>,
) -> Response {
    if let Err(e) = owner(&st.cfg, &headers) {
        return e;
    }
    let eva_home = st.resolve_eva_home();
    let host = Arc::clone(&st.host);
    let wb_bin = st.wb_bin();
    let cache = Arc::clone(&st.wb_help_cache);
    let now = (st.clock)();
    match tokio::task::spawn_blocking(move || {
        let store = FactoryStore::new(&eva_home);
        let (recipe, state) = store.load(&name)?;
        // Ask wb what it can do (like `eva factory show`), so `protection_enforced` is true
        // when the installed wb really keeps protected paths.
        let caps = cached_wb_capabilities(host.as_ref(), &wb_bin, &cache, now);
        Ok::<_, FactoryError>(build_graph_at_level(
            &recipe,
            &state,
            caps.as_ref(),
            work_level(&eva_home),
        ))
    })
    .await
    {
        Ok(Ok(graph)) => Json(graph).into_response(),
        Ok(Err(e)) => factory_err_response(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Building factory graph failed.",
        ),
    }
}

async fn api_prepare_factory(
    State(st): State<FactoriesState>,
    headers: HeaderMap,
    Json(req): Json<PrepareFactoryRequest>,
) -> Response {
    if let Err(e) = owner(&st.cfg, &headers) {
        return e;
    }
    let fields = req.purpose.iter().chain(&req.notes).chain(&req.planner_model)
        .chain(&req.checks).chain(req.proof.iter().flat_map(|proof| &proof.browser_urls));
    if let Err(e) = validate_saved_text(&st, fields) {
        return e;
    }
    if let Err(e) = validate_planner(&st, req.planner_model.as_deref()) {
        return e;
    }

    if crate::agent_profiles::chat_only_or_missing(st.db.as_ref(), &req.worker) {
        return err(StatusCode::BAD_REQUEST, "invalid_worker",
            "Choose a worker available outside Chat.");
    }

    let folder = match eva_local::validate_existing_folder(&req.folder) {
        Ok(p) => p,
        Err(e) => return err(StatusCode::BAD_REQUEST, "invalid_folder", e.to_string()),
    };

    if let Err(e) = validate_factory_name(&req.name) {
        return factory_err_response(e);
    }

    if !req.checks.is_empty() && req.checks.iter().all(|cmd| status_only(cmd)) {
        return err(
            StatusCode::BAD_REQUEST,
            "check_required",
            "Git status only lists changes. Add a test, lint or build command that fails when something breaks.",
        );
    }

    let level = match req.level.as_deref() {
        Some(raw) if !raw.trim().is_empty() => match FactoryLevel::parse(raw) {
            Ok(l) => l,
            Err(e) => return factory_err_response(e),
        },
        _ => FactoryLevel::Guarded,
    };
    if let Err(r) = level.check_allowed(work_level(&st.resolve_eva_home())) {
        return refusal_response(r);
    }

    let worker = if req.worker.trim().is_empty() {
        default_worker()
    } else {
        req.worker.trim().to_string()
    };

    let rules_file = req
        .rules_file
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let protected_paths = req
        .protected_paths
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| default_protected_paths(&req.checks, rules_file.as_deref()));

    let recipe = FactoryRecipe {
        version: RECIPE_VERSION,
        name: req.name.trim().to_string(),
        folder: folder.display().to_string(),
        rules_file,
        checks: req.checks,
        worker,
        level,
        repair_passes: req
            .repair_passes
            .unwrap_or_else(|| level.default_repair_passes()),
        deliver: req.deliver.unwrap_or_else(DeliverConfig::own_branch),
        limits: req.limits.unwrap_or_default(),
        plugins: req.plugins,
        kits: req.kits,
        stages: req.stages.unwrap_or_default(),
        protected_paths,
        proof: req.proof.unwrap_or_default(),
        notes: req
            .notes
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        purpose: req
            .purpose
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        planner_model: req
            .planner_model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    };

    if let Err(e) = recipe.validate() {
        return factory_err_response(e);
    }

    // Validate merge guard and wb capabilities if Autonomous or merge delivery is requested.
    // Never runs any folder check commands here.
    let needs_merge_guard = recipe.deliver.merge_target().is_some();
    let needs_wb_caps =
        recipe.level == FactoryLevel::Autonomous || recipe.deliver.merge_target().is_some();
    if needs_merge_guard || needs_wb_caps {
        let host = Arc::clone(&st.host);
        let wb_bin = st.wb_bin();
        let recipe_check = recipe.clone();
        let check_res = tokio::task::spawn_blocking(move || {
            if needs_merge_guard {
                let main_branch = host.detect_main_branch(Path::new(&recipe_check.folder));
                recipe_check.check_main_branch_guard(main_branch.as_deref())?;
            }
            if needs_wb_caps {
                let help = host.probe_wb_run_help(&wb_bin)?;
                let caps = parse_wb_capabilities(&help);
                if recipe_check.level == FactoryLevel::Autonomous {
                    caps.require_autonomous_or_merge("Creating an Autonomous factory")?;
                }
                if recipe_check.deliver.merge_target().is_some() {
                    caps.require_autonomous_or_merge("Using a merge target")?;
                }
            }
            Ok::<(), FactoryError>(())
        })
        .await;
        match check_res {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return factory_err_response(e),
            Err(_) => {
                return err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal",
                    "Preparing factory failed.",
                )
            }
        }
    }

    let now = (st.clock)();
    let ttl = st.pending_ttl;
    let confirm_id = uuid::Uuid::new_v4().to_string();
    {
        let mut guard = st.pending.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|_, v| now.saturating_duration_since(v.created_at) <= ttl);
        guard.insert(
            confirm_id.clone(),
            PendingFactory {
                recipe: recipe.clone(),
                keep_in_folder: req.keep_in_folder,
                created_at: now,
            },
        );
    }

    let autonomous = recipe.level == FactoryLevel::Autonomous;
    let checks_to_run = recipe.checks.iter().map(|check| eva_approvals::visible_command(check)).collect();
    let folder_str = recipe.folder.clone();
    Json(PrepareFactoryResponse {
        confirm_id,
        expires_in_secs: ttl.as_secs(),
        folder: folder_str,
        recipe,
        checks_to_run,
        keep_in_folder: req.keep_in_folder,
        trust_required: true,
        autonomous,
        autonomous_mark: autonomous.then(|| AUTONOMOUS_MARK.to_string()),
    })
    .into_response()
}

async fn api_confirm_factory(
    State(st): State<FactoriesState>,
    headers: HeaderMap,
    Json(req): Json<ConfirmFactoryRequest>,
) -> Response {
    if let Err(e) = owner(&st.cfg, &headers) {
        return e;
    }

    let now = (st.clock)();
    let ttl = st.pending_ttl;

    // Look up entry first so we can distinguish expired vs unknown vs untrusted without
    // burning a valid id on trust: false or missing autonomous confirmation.
    let pending_entry = {
        let mut guard = st.pending.lock().unwrap_or_else(|e| e.into_inner());
        match guard.get(&req.confirm_id) {
            None => {
                return err(
                    StatusCode::NOT_FOUND,
                    "confirm_not_found",
                    "Unknown or already-used confirmation id.",
                );
            }
            Some(entry) if now.saturating_duration_since(entry.created_at) > ttl => {
                guard.remove(&req.confirm_id);
                return err(
                    StatusCode::GONE,
                    "confirm_expired",
                    "This confirmation id has expired. Prepare the factory again to get a new one.",
                );
            }
            Some(entry) => {
                // The level may have been lowered since prepare: check the ceiling again.
                if let Err(r) = entry.recipe.level.check_allowed(work_level(&st.resolve_eva_home())) {
                    guard.remove(&req.confirm_id);
                    return refusal_response(r);
                }
                if !req.trust {
                    return err(
                        StatusCode::BAD_REQUEST,
                        "trust_required",
                        "Folder commands were not trusted; pass trust: true to run the checks and save the factory.",
                    );
                }
                if entry.recipe.level == FactoryLevel::Autonomous {
                    if let Err(resp) =
                        check_autonomous_confirm(&entry.recipe.name, req.confirm.as_deref())
                    {
                        return resp;
                    }
                }
                // Consume atomically so the id is strictly single-use.
                guard.remove(&req.confirm_id).expect("checked present")
            }
        }
    };

    let eva_home = st.resolve_eva_home();
    let host = Arc::clone(&st.host);
    let recipe = pending_entry.recipe;
    let keep_in_folder = pending_entry.keep_in_folder;

    enum ConfirmOutcome {
        Saved(FactoryRecipe, FactoryState),
        ChecksFailed { failed_command: String, output_tail: String },
        Error(FactoryError),
    }

    let result = tokio::task::spawn_blocking(move || {
        let store = FactoryStore::new(&eva_home);
        let folder = Path::new(&recipe.folder);

        let mut trust = match store.load_trust() {
            Ok(t) => t,
            Err(e) => return ConfirmOutcome::Error(e),
        };
        trust.record_trust(folder, &recipe.checks, Utc::now());
        if let Err(e) = store.save_trust(&trust) {
            return ConfirmOutcome::Error(e);
        }

        if let Err((failed_command, output_tail)) =
            run_baseline_checks(host.as_ref(), folder, &recipe.checks)
        {
            return ConfirmOutcome::ChecksFailed {
                failed_command,
                output_tail,
            };
        }

        let mut state = FactoryState {
            checks_proven: true,
            keep_in_folder,
            folder_checksum: None,
        };
        if let Err(e) = store.save(&recipe, &mut state) {
            return ConfirmOutcome::Error(e);
        }
        ConfirmOutcome::Saved(recipe, state)
    })
    .await;

    match result {
        Ok(ConfirmOutcome::Saved(recipe, state)) => {
            let work = work_level(&st.resolve_eva_home());
            (
                StatusCode::CREATED,
                Json(FactoryDetailResponse::new(recipe, state, work)),
            )
                .into_response()
        }
        Ok(ConfirmOutcome::ChecksFailed {
            failed_command,
            output_tail,
        }) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({
                "error": format!("Baseline check failed: {failed_command}"),
                "code": "checks_failed",
                "failed_command": failed_command,
                "output_tail": output_tail,
            })),
        )
            .into_response(),
        Ok(ConfirmOutcome::Error(e)) => factory_err_response(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Confirming factory failed.",
        ),
    }
}

async fn api_set_level(
    State(st): State<FactoriesState>,
    headers: HeaderMap,
    AxumPath(name): AxumPath<String>,
    Json(req): Json<SetLevelRequest>,
) -> Response {
    if let Err(e) = owner(&st.cfg, &headers) {
        return e;
    }

    let new_level = match FactoryLevel::parse(&req.level) {
        Ok(l) => l,
        Err(e) => return factory_err_response(e),
    };

    let eva_home = st.resolve_eva_home();
    if let Err(r) = new_level.check_allowed(work_level(&eva_home)) {
        return refusal_response(r);
    }
    let host = Arc::clone(&st.host);
    let wb_bin = st.wb_bin();

    enum LevelOutcome {
        Saved(SetLevelResponse),
        Refused { code: &'static str, msg: String },
        NotFound(String),
        Error(FactoryError),
    }

    let result = tokio::task::spawn_blocking(move || {
        let store = FactoryStore::new(&eva_home);
        let (mut recipe, state) = match store.load(&name) {
            Ok(loaded) => loaded,
            Err(e) if e.0.contains("was not found.") => return LevelOutcome::NotFound(e.0),
            Err(e) => return LevelOutcome::Error(e),
        };

        if let Some(m) = req.minutes_per_run {
            recipe.limits.minutes_per_run = Some(m);
        }
        if let Some(c) = req.runs_at_once {
            recipe.limits.runs_at_once = Some(c);
        }
        if let Some(d) = req.runs_per_day {
            recipe.limits.runs_per_day = Some(d);
        }
        if let Some(r) = req.repair_passes {
            recipe.repair_passes = r;
        } else {
            recipe.repair_passes = new_level.default_repair_passes();
        }
        if let Some(branch) = req
            .merge_into
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            recipe.deliver = DeliverConfig {
                mode: DeliverMode::Merge,
                target_branch: Some(branch.to_string()),
                merge_to_main: req.merge_to_main.unwrap_or(false),
            };
        } else if let Some(merge_to_main) = req.merge_to_main {
            recipe.deliver.merge_to_main = merge_to_main;
        }

        if recipe.deliver.merge_target().is_some() {
            let main_branch = host.detect_main_branch(Path::new(&recipe.folder));
            if let Err(e) = recipe.check_main_branch_guard(main_branch.as_deref()) {
                return LevelOutcome::Refused {
                    code: "main_branch_guard",
                    msg: e.0,
                };
            }
        }

        if new_level == FactoryLevel::Autonomous {
            if !state.checks_proven {
                return LevelOutcome::Refused {
                    code: "checks_not_proven",
                    msg: format!(
                        "Factory '{}' cannot be set to Autonomous because its checks are not proven.",
                        recipe.name
                    ),
                };
            }
            if !recipe.limits.is_complete_for_autonomous() {
                return LevelOutcome::Refused {
                    code: "limits_required",
                    msg: "Autonomous factories require minutes_per_run, runs_at_once, and runs_per_day limits."
                        .to_string(),
                };
            }
            let help_text = match host.probe_wb_run_help(&wb_bin) {
                Ok(h) => h,
                Err(e) => return LevelOutcome::Error(e),
            };
            let caps = parse_wb_capabilities(&help_text);
            if let Err(e) = caps.require_autonomous_or_merge("Setting Autonomous level") {
                return LevelOutcome::Refused {
                    code: "wb_capability_missing",
                    msg: e.0,
                };
            }
            match req.confirm.as_deref() {
                Some(given) if given == recipe.name => {}
                Some(given) => {
                    return LevelOutcome::Refused {
                        code: "autonomous_confirm_failed",
                        msg: format!(
                            "Autonomous confirmation failed: expected factory name '{}', got '{given}'.",
                            recipe.name
                        ),
                    };
                }
                None => {
                    return LevelOutcome::Refused {
                        code: "autonomous_confirm_required",
                        msg: format!(
                            "Autonomous mode was not confirmed; type '{}' or pass --confirm {}.",
                            recipe.name, recipe.name
                        ),
                    };
                }
            }
        } else if recipe.deliver.merge_target().is_some() {
            recipe.deliver = DeliverConfig::own_branch();
        }

        recipe.level = new_level;
        if let Err(e) = store.save_eva_only(&recipe, &state) {
            return LevelOutcome::Error(e);
        }

        let autonomous = recipe.level == FactoryLevel::Autonomous;
        LevelOutcome::Saved(SetLevelResponse {
            name: recipe.name,
            level: recipe.level,
            autonomous,
            autonomous_mark: autonomous.then(|| AUTONOMOUS_MARK.to_string()),
            limits: recipe.limits,
            deliver: recipe.deliver,
            repair_passes: recipe.repair_passes,
        })
    })
    .await;

    match result {
        Ok(LevelOutcome::Saved(resp)) => Json(resp).into_response(),
        Ok(LevelOutcome::Refused { code, msg }) => err(StatusCode::BAD_REQUEST, code, msg),
        Ok(LevelOutcome::NotFound(msg)) => err(StatusCode::NOT_FOUND, "not_found", msg),
        Ok(LevelOutcome::Error(e)) => factory_err_response(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Updating factory level failed.",
        ),
    }
}

async fn api_run_factory(
    State(st): State<FactoriesState>,
    headers: HeaderMap,
    AxumPath(name): AxumPath<String>,
    Json(req): Json<RunFactoryRequest>,
) -> Response {
    if let Err(e) = owner(&st.cfg, &headers) {
        return e;
    }
    if let Err(e) = validate_saved_text(&st, [&req.task]) {
        return e;
    }

    let eva_home = st.resolve_eva_home();
    let host = Arc::clone(&st.host);
    let wb_bin = st.wb_bin();

    enum RunOutcome {
        Ok(RunFactoryResponse),
        Busy,
        NotFound(String),
        Rejected(RunError),
        BadRequest(String),
        Failed(String),
    }

    let result = tokio::task::spawn_blocking(move || {
        let store = FactoryStore::new(&eva_home);
        let (recipe, _state) = match store.load(&name) {
            Ok(loaded) => loaded,
            Err(e) if e.0.contains("was not found.") => return RunOutcome::NotFound(e.0),
            Err(e) => return RunOutcome::BadRequest(e.0),
        };

        let work = work_level(&eva_home);
        if let Some(expected) = &req.expected_recipe_revision {
            match recipe_revision(&recipe, work) {
                Ok(current) if &current == expected => {}
                Ok(_) => return RunOutcome::Rejected(RunError::Changed),
                Err(e) => return RunOutcome::Failed(e.0),
            }
        }
        let _claim = if req.dry_run {
            None
        } else if let Some(claim) = st.batches.single(&recipe) {
            Some(claim)
        } else {
            return RunOutcome::Busy;
        };
        let help_text = match host.probe_wb_run_help(&wb_bin) {
            Ok(h) => h,
            Err(e) => return RunOutcome::Failed(e.0),
        };
        let caps = parse_wb_capabilities(&help_text);
        let main_branch = if recipe.deliver.merge_target().is_some() {
            host.detect_main_branch(Path::new(&recipe.folder))
        } else {
            None
        };

        let plan = match build_wb_run_plan(
            &wb_bin,
            &recipe,
            &req.task,
            &caps,
            main_branch.as_deref(),
            work,
        ) {
            Ok(p) => p,
            Err(e) => return RunOutcome::BadRequest(e.0),
        };

        let output = match store.run_checked(&recipe, &req.task, work, req.dry_run, || {
            host.run_wb(&wb_bin, &plan.args)
        }) {
            Ok(out) => out,
            Err(e) => return RunOutcome::Rejected(e),
        };
        let autonomous = recipe.level == FactoryLevel::Autonomous;
        let command_line = plan.command_line();
        let Some(out) = output else {
            return RunOutcome::Ok(RunFactoryResponse {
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
        };
        let eva_factory::CommandOutput { exit_code, stdout, stderr, .. } = out;

        RunOutcome::Ok(RunFactoryResponse {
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
        })
    })
    .await;

    match result {
        Ok(RunOutcome::Ok(resp)) => Json(resp).into_response(),
        Ok(RunOutcome::Busy) => err(
            StatusCode::CONFLICT, "batch_active", "Wait for the active task list in this folder to finish.",
        ),
        Ok(RunOutcome::NotFound(msg)) => err(StatusCode::NOT_FOUND, "not_found", msg),
        Ok(RunOutcome::Rejected(RunError::Limit(e))) => {
            err(StatusCode::TOO_MANY_REQUESTS, "limit_reached", e.0)
        }
        Ok(RunOutcome::Rejected(RunError::Changed)) => {
            err(StatusCode::CONFLICT, "recipe_changed", RunError::Changed.into_error().0)
        }
        Ok(RunOutcome::Rejected(RunError::Active { run_id, message })) => {
            active_conflict("task_in_progress", run_id, message)
        }
        Ok(RunOutcome::Rejected(RunError::Failed(e))) => err(StatusCode::BAD_GATEWAY, "run_failed", e.0),
        Ok(RunOutcome::BadRequest(msg)) => err(StatusCode::BAD_REQUEST, "invalid_request", msg),
        Ok(RunOutcome::Failed(msg)) => err(StatusCode::BAD_GATEWAY, "run_failed", msg),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Running factory failed.",
        ),
    }
}

fn active_conflict(code: &str, run_id: String, message: String) -> Response {
    (
        StatusCode::CONFLICT,
        Json(json!({ "code": code, "active_run_id": run_id, "error": message })),
    ).into_response()
}

async fn api_delete_factory(
    State(st): State<FactoriesState>,
    headers: HeaderMap,
    AxumPath(name): AxumPath<String>,
) -> Response {
    if let Err(e) = owner(&st.cfg, &headers) {
        return e;
    }
    let eva_home = st.resolve_eva_home();
    let name_for_resp = name.clone();
    if st.batches.active(&name) {
        return err(StatusCode::CONFLICT, "batch_active", "Stop the task list and wait for its current task before removing this factory.");
    }
    match tokio::task::spawn_blocking(move || {
        let store = FactoryStore::new(&eva_home);
        store.remove(&name)
    })
    .await
    {
        Ok(Ok(())) => Json(json!({ "removed": true, "name": name_for_resp })).into_response(),
        Ok(Err(RunError::Active { run_id, message })) => active_conflict("factory_active", run_id, message),
        Ok(Err(e)) => factory_err_response(e.into_error()),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Removing factory failed.",
        ),
    }
}

// ------------------------------------------------------------------------------------------------
// Tests
// ------------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    use eva_factory::CommandOutput;
    use serde_json::Value;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "eva-factories-api-{prefix}-{}",
                uuid::Uuid::new_v4().simple()
            ));
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct StubHost {
        wb_help: String,
    }

    impl FactoryHost for StubHost {
        fn probe_wb_run_help(&self, _wb_bin: &Path) -> Result<String, FactoryError> {
            Ok(self.wb_help.clone())
        }

        fn run_shell_check(&self, folder: &Path, command: &str) -> Result<CommandOutput, FactoryError> {
            RealFactoryHost.run_shell_check(folder, command)
        }

        fn run_wb(&self, wb_bin: &Path, args: &[String]) -> Result<CommandOutput, FactoryError> {
            RealFactoryHost.run_wb(wb_bin, args)
        }

        fn detect_main_branch(&self, _folder: &Path) -> Option<String> {
            Some("main".to_string())
        }
    }

    async fn spawn_app(state: FactoriesState) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app: Router = routes_with_state(state);
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        base
    }

    fn http_req(method: &str, url: &str, body: Option<Value>) -> (u16, Value) {
        let req = ureq::request(method, url);
        let res = match body {
            Some(v) => req.send_json(v),
            None => req.call(),
        };
        match res {
            Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
            Err(ureq::Error::Status(code, r)) => (code, r.into_json().unwrap_or(Value::Null)),
            Err(e) => panic!("{method} {url} failed: {e}"),
        }
    }

    fn write_standin_wb(dir: &Path, marker_file: &Path, with_autonomous_flags: bool) -> PathBuf {
        let extra = if with_autonomous_flags {
            "--merge-into <branch> --protect <path> --critic --reviewers --negative-test"
        } else {
            "--mode <mode>"
        };
        let unix_script = format!(
            "if [ \"$1\" = \"run\" ] && [ \"$2\" = \"--help\" ]; then\n\
               echo \"wb run --repo <dir> --workflow <w> --profile <p> --mode <m> --max-loops <n> --verify-cmd <c> {extra}\"\n\
               exit 0\n\
             fi\n\
             echo \"$*\" >> \"{}\"\n\
             echo \"standin-wb-ran: $*\"\n\
             exit 0",
            marker_file.display()
        );
        let win_extra = if with_autonomous_flags {
            "--merge-into branch --protect path --critic --reviewers --negative-test"
        } else {
            "--mode mode"
        };
        let win_script = format!(
            "if \"%~1\"==\"run\" if \"%~2\"==\"--help\" (\n\
               echo wb run --repo dir --workflow w --profile p --mode m --max-loops n --verify-cmd c {win_extra}\n\
               exit /b 0\n\
             )\n\
             echo %*>> \"{}\"\n\
             echo standin-wb-ran: %*\n\
             exit /b 0",
            marker_file.display()
        );
        crate::omp_subagent::write_test_script(dir, "wb", &unix_script, &win_script)
    }

    #[tokio::test]
    async fn two_call_create_never_runs_on_prepare_and_enforces_trust_single_use_ttl_and_check_failure() {
        let home = TempDir::new("home");
        let repo = TempDir::new("repo");
        let marker = repo.0.join("check-ran.marker");

        let base_instant = Instant::now();
        let offset_secs = Arc::new(AtomicU64::new(0));
        let offset_clone = Arc::clone(&offset_secs);
        let clock: Arc<dyn Fn() -> Instant + Send + Sync> =
            Arc::new(move || base_instant + Duration::from_secs(offset_clone.load(Ordering::SeqCst)));

        let state = FactoriesState::with_test_seams(
            Arc::new(EvaConfig::default()),
            home.0.clone(),
            Arc::new(RealFactoryHost),
            clock,
            Duration::from_secs(60),
        );
        let base = spawn_app(state).await;

        #[cfg(windows)]
        let mark_cmd = format!("type nul > \"{}\"", marker.display());
        #[cfg(not(windows))]
        let mark_cmd = format!("touch \"{}\"", marker.display());

        let repo_str = repo.0.display().to_string();
        let base1 = base.clone();
        let marker1 = marker.clone();
        let mark_cmd1 = mark_cmd.clone();

        tokio::task::spawn_blocking(move || {
            // 1. Prepare returns exact recipe + checks_to_run + confirm_id and runs NOTHING.
            let (st, prep) = http_req(
                "POST",
                &format!("{base1}/api/local/factories/prepare"),
                Some(json!({
                    "folder": repo_str,
                    "name": "demo-app",
                    "checks": [mark_cmd1],
                    "worker": "auto",
                    "level": "guarded"
                })),
            );
            assert_eq!(st, 200, "prepare body: {prep}");
            assert!(!marker1.exists(), "prepare MUST NOT run any folder command");
            assert_eq!(prep["recipe"]["name"], "demo-app");
            assert_eq!(prep["checks_to_run"][0], mark_cmd);
            assert_eq!(prep["trust_required"], true);
            let confirm_id = prep["confirm_id"].as_str().unwrap().to_string();
            // The page shows what would run, also a sign that it would hide.
            let hidden = "echo ok\u{200b} a\u{202e}b";
            let (st, shown) = http_req("POST", &format!("{base1}/api/local/factories/prepare"), Some(json!({"folder": repo_str, "name": "demo-signs", "checks": [hidden]})));
            assert_eq!((st, &shown["checks_to_run"][0], &shown["recipe"]["checks"][0]), (200, &json!("echo ok<U+200B> a<U+202E>b"), &json!(hidden)), "{shown}");

            // 2. Confirm with trust: false is refused and runs NOTHING.
            let (st_no, no_body) = http_req(
                "POST",
                &format!("{base1}/api/local/factories/confirm"),
                Some(json!({ "confirm_id": confirm_id, "trust": false })),
            );
            assert_eq!(st_no, 400, "trust=false body: {no_body}");
            assert_eq!(no_body["code"], "trust_required");
            assert!(!marker1.exists(), "trust=false MUST NOT run any folder command");

            // 3. Confirm with trust: true runs the check and saves the factory.
            let (st_ok, ok_body) = http_req(
                "POST",
                &format!("{base1}/api/local/factories/confirm"),
                Some(json!({ "confirm_id": confirm_id, "trust": true })),
            );
            assert_eq!(st_ok, 201, "confirm body: {ok_body}");
            assert!(marker1.exists(), "confirm with trust=true must run the check");
            assert_eq!(ok_body["recipe"]["name"], "demo-app");
            assert_eq!(ok_body["state"]["checks_proven"], true);

            // 4. Reusing the same confirm_id fails.
            let (st_reuse, reuse_body) = http_req(
                "POST",
                &format!("{base1}/api/local/factories/confirm"),
                Some(json!({ "confirm_id": confirm_id, "trust": true })),
            );
            assert_eq!(st_reuse, 404, "reuse body: {reuse_body}");
            assert_eq!(reuse_body["code"], "confirm_not_found");

            // 5. Expired confirm_id fails with 410.
            let (st_p2, prep2) = http_req(
                "POST",
                &format!("{base1}/api/local/factories/prepare"),
                Some(json!({
                    "folder": repo_str,
                    "name": "demo-expired",
                    "checks": ["echo ok"],
                    "worker": "auto",
                    "level": "guarded"
                })),
            );
            assert_eq!(st_p2, 200);
            let expired_id = prep2["confirm_id"].as_str().unwrap().to_string();
            offset_secs.store(120, Ordering::SeqCst);
            let (st_exp, exp_body) = http_req(
                "POST",
                &format!("{base1}/api/local/factories/confirm"),
                Some(json!({ "confirm_id": expired_id, "trust": true })),
            );
            assert_eq!(st_exp, 410, "expired body: {exp_body}");
            assert_eq!(exp_body["code"], "confirm_expired");

            // 6. Failing check returns output_tail and does NOT save the factory.
            #[cfg(windows)]
            let fail_cmd = "echo baseline-boom-line && exit /b 1";
            #[cfg(not(windows))]
            let fail_cmd = "echo baseline-boom-line >&2; exit 1";
            let (st_p3, prep3) = http_req(
                "POST",
                &format!("{base1}/api/local/factories/prepare"),
                Some(json!({
                    "folder": repo_str,
                    "name": "demo-fail",
                    "checks": [fail_cmd],
                    "worker": "auto",
                    "level": "guarded"
                })),
            );
            assert_eq!(st_p3, 200);
            let fail_id = prep3["confirm_id"].as_str().unwrap().to_string();
            let (st_fail, fail_body) = http_req(
                "POST",
                &format!("{base1}/api/local/factories/confirm"),
                Some(json!({ "confirm_id": fail_id, "trust": true })),
            );
            assert_eq!(st_fail, 422, "fail body: {fail_body}");
            assert_eq!(fail_body["code"], "checks_failed");
            assert!(
                fail_body["output_tail"]
                    .as_str()
                    .unwrap_or("")
                    .contains("baseline-boom-line"),
                "expected output_tail to include check output: {fail_body}"
            );
            let (st_get_fail, _) = http_req("GET", &format!("{base1}/api/local/factories/demo-fail"), None);
            assert_eq!(st_get_fail, 404, "failed factory must not be saved");
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn autonomous_refusals_match_cli_wording() {
        let home = TempDir::new("auto-home");
        let repo = TempDir::new("auto-repo");
        // Autonomous needs the Turbo safety level on this computer.
        eva_worklevel::set(&home.0, WorkLevel::Turbo, eva_worklevel::SetFrom::Computer).unwrap();

        // Pre-seed a factory with checks_proven = false first.
        let store = FactoryStore::new(&home.0);
        let recipe = FactoryRecipe {
            version: RECIPE_VERSION,
            name: "demo-auto".into(),
            folder: repo.0.display().to_string(),
            rules_file: None,
            checks: vec!["echo ok".into()],
            worker: "auto".into(),
            level: FactoryLevel::Guarded,
            repair_passes: 1,
            deliver: DeliverConfig::own_branch(),
            limits: LimitsConfig::default(),
            plugins: vec![],
            kits: vec![],
            stages: ExtraStages::default(),
            protected_paths: default_protected_paths(&["echo ok".into()], None),
            proof: ProofConfig::default(),
            notes: None,
            purpose: None,
            planner_model: None,
        };
        let mut unproven = FactoryState {
            checks_proven: false,
            keep_in_folder: false,
            folder_checksum: None,
        };
        store.save(&recipe, &mut unproven).unwrap();

        // Host WITHOUT --merge-into / --protect first.
        let state_no_caps = FactoriesState::with_test_seams(
            Arc::new(EvaConfig::default()),
            home.0.clone(),
            Arc::new(StubHost {
                wb_help: "wb run --mode <m>".into(),
            }),
            Arc::new(Instant::now),
            Duration::from_secs(300),
        );
        let base_no_caps = spawn_app(state_no_caps).await;

        let home_path = home.0.clone();
        tokio::task::spawn_blocking(move || {
            // 1. Unproven checks refused with exact CLI sentence.
            let (st, b) = http_req(
                "PUT",
                &format!("{base_no_caps}/api/local/factories/demo-auto/level"),
                Some(json!({
                    "level": "autonomous",
                    "minutes_per_run": 20,
                    "runs_at_once": 1,
                    "runs_per_day": 5,
                    "confirm": "demo-auto"
                })),
            );
            assert_eq!(st, 400);
            assert_eq!(
                b["error"],
                "Factory 'demo-auto' cannot be set to Autonomous because its checks are not proven."
            );

            // Mark checks proven.
            let store = FactoryStore::new(&home_path);
            let (r, mut s) = store.load("demo-auto").unwrap();
            s.checks_proven = true;
            store.save_eva_only(&r, &s).unwrap();

            // 2. Missing limits refused with exact CLI sentence.
            let (st, b) = http_req(
                "PUT",
                &format!("{base_no_caps}/api/local/factories/demo-auto/level"),
                Some(json!({
                    "level": "autonomous",
                    "confirm": "demo-auto"
                })),
            );
            assert_eq!(st, 400);
            assert_eq!(
                b["error"],
                "Autonomous factories require minutes_per_run, runs_at_once, and runs_per_day limits."
            );

            // 3. Missing wb capabilities refused with exact crate sentence.
            let (st, b) = http_req(
                "PUT",
                &format!("{base_no_caps}/api/local/factories/demo-auto/level"),
                Some(json!({
                    "level": "autonomous",
                    "minutes_per_run": 20,
                    "runs_at_once": 1,
                    "runs_per_day": 5,
                    "confirm": "demo-auto"
                })),
            );
            assert_eq!(st, 400);
            assert_eq!(
                b["error"],
                "Setting Autonomous level requires a wb engine that supports both --merge-into and --protect, which this wb does not have yet."
            );
        })
        .await
        .unwrap();

        // Now with full wb capabilities.
        let state_caps = FactoriesState::with_test_seams(
            Arc::new(EvaConfig::default()),
            home.0.clone(),
            Arc::new(StubHost {
                wb_help: "wb run --merge-into <branch> --protect <path>".into(),
            }),
            Arc::new(Instant::now),
            Duration::from_secs(300),
        );
        let base_caps = spawn_app(state_caps).await;

        tokio::task::spawn_blocking(move || {
            // 4. Missing confirm refused with exact CLI sentence.
            let (st, b) = http_req(
                "PUT",
                &format!("{base_caps}/api/local/factories/demo-auto/level"),
                Some(json!({
                    "level": "autonomous",
                    "minutes_per_run": 20,
                    "runs_at_once": 1,
                    "runs_per_day": 5
                })),
            );
            assert_eq!(st, 400);
            assert_eq!(
                b["error"],
                "Autonomous mode was not confirmed; type 'demo-auto' or pass --confirm demo-auto."
            );

            // 5. Wrong confirm refused with exact CLI sentence.
            let (st, b) = http_req(
                "PUT",
                &format!("{base_caps}/api/local/factories/demo-auto/level"),
                Some(json!({
                    "level": "autonomous",
                    "minutes_per_run": 20,
                    "runs_at_once": 1,
                    "runs_per_day": 5,
                    "confirm": "wrong-name"
                })),
            );
            assert_eq!(st, 400);
            assert_eq!(
                b["error"],
                "Autonomous confirmation failed: expected factory name 'demo-auto', got 'wrong-name'."
            );

            // 6. Correct confirm succeeds.
            let (st, b) = http_req(
                "PUT",
                &format!("{base_caps}/api/local/factories/demo-auto/level"),
                Some(json!({
                    "level": "autonomous",
                    "minutes_per_run": 20,
                    "runs_at_once": 1,
                    "runs_per_day": 5,
                    "confirm": "demo-auto"
                })),
            );
            assert_eq!(st, 200, "autonomous ok body: {b}");
            assert_eq!(b["level"], "autonomous");
            assert_eq!(b["autonomous"], true);
            assert_eq!(b["autonomous_mark"], AUTONOMOUS_MARK);
        })
        .await
        .unwrap();
    }

    #[test]
    fn latest_factory_result_uses_completion_order_and_omits_ambiguous_history() {
        let at = |s: i64| chrono::DateTime::from_timestamp(1_700_000_000 + s, 0).unwrap();
        let mut ledger = eva_factory::RunLedger::default();
        let first = ledger.start_run("Earlier start", at(0));
        let next = ledger.start_run("Later start", at(1));
        ledger.start_run("Still active", at(2));
        assert!(latest_result(&ledger).is_none());
        ledger.finish_run(&next, true, at(3));
        assert_eq!(latest_result(&ledger).unwrap().id, next);
        ledger.finish_run(&first, false, at(4));
        let result = serde_json::to_value(latest_result(&ledger)).unwrap();
        assert_eq!(result, json!({ "id": first, "status": "failed", "finished_at": at(4) }));
        for invalid in [None, Some(at(-1)), Some(at(3))] {
            ledger.runs[0].finished_at = invalid;
            assert!(latest_result(&ledger).is_none());
        }
        ledger.runs[0].finished_at = Some(at(4));
        ledger.runs[2].id = first;
        assert!(latest_result(&ledger).is_none());
        ledger.runs[0].id = "extra text".into();
        assert!(latest_result(&ledger).is_none());
    }

    #[tokio::test]
    async fn private_factory_text_is_refused_before_planning_recording_or_running() {
        let home = TempDir::new("private");
        let mut state = FactoriesState::with_test_seams(
            Arc::new(EvaConfig::default()), home.0.clone(),
            Arc::new(StubHost { wb_help: String::new() }),
            Arc::new(Instant::now), Duration::from_secs(300),
        );
        let db = crate::db::EvaDb::open(home.0.join("eva.db")).unwrap();
        state.db = Some(db.clone());
        let pending = state.pending.clone();
        let base = spawn_app(state).await;
        tokio::task::spawn_blocking(move || {
            let value = ["synthetic", "private", "fixture"].join("-");
            let input = format!("Before\n{{\"api_key\":\n\"{value}\"}}\nAfter");
            let prepare = |cmd: &str| json!({"folder":home.0, "name":"demo", "checks":[cmd]});
            let mut notes = prepare("cargo test");
            notes["notes"] = json!(input);
            for (endpoint, body) in [
                ("plan", json!({"folder":home.0, "purpose":input})),
                ("prepare", notes),
                ("prepare", prepare(&format!("echo 'Authorization: Bearer {value}'"))),
                ("demo/run", json!({"task":input,"dry_run":true})),
                ("demo/run", json!({"task":input,"dry_run":false})),
                ("demo/run", json!({"task":"Use $$API_KEY_ABCD1234:L$$"})),
            ] {
                let url = format!("{base}/api/local/factories/{endpoint}");
                let (status, response) = http_req("POST", &url, Some(body));
                assert_eq!(status, 400);
                assert!(response["code"] == "private_text");
                assert!(!response.to_string().contains(&value));
            }
            assert!(pending.lock().unwrap().is_empty());
            assert_eq!(db.secrets_vault.count(), 0);
            let url = format!("{base}/api/local/factories/prepare");
            let mut clean = prepare("cargo test");
            clean["purpose"] = json!("Test the fixture with api_key=$EXAMPLE_KEY");
            assert_eq!(http_req("POST", &url, Some(clean)).0, 200);
        }).await.unwrap();
    }

    #[tokio::test]
    async fn active_run_details_are_scoped_to_the_owner_and_current_claim() {
        let home = TempDir::new("claim-detail");
        seed_factory(&home.0, &home.0, "demo", FactoryLevel::Guarded);
        let state = |cfg| FactoriesState::with_test_seams(
            Arc::new(cfg), home.0.clone(),
            Arc::new(StubHost { wb_help: "wb run --safety <level>".into() }),
            Arc::new(Instant::now), Duration::from_secs(300),
        );
        let mut restricted = EvaConfig::default();
        restricted.server.cf_access_allowed_emails = vec!["operator@example.com".into()];
        let denied = spawn_app(state(restricted)).await;
        let base = spawn_app(state(EvaConfig::default())).await;
        tokio::task::spawn_blocking(move || {
            let store = FactoryStore::new(&home.0);
            let recipe = store.load("demo").unwrap().0;
            let path = "/api/local/factories/demo";
            let url = format!("{base}{path}");
            let task = format!("{}\nextra notes", "X".repeat(150));
            store.run_checked(&recipe, &task, WorkLevel::Safe, false, || {
                let (code, body) = http_req("GET", &format!("{denied}{path}"), None);
                assert_eq!(code, 403);
                assert!(body.get("active_runs").is_none());
                assert!(body.get("latest_result").is_none());
                let (code, body) = http_req("GET", &url, None);
                assert_eq!(code, 200);
                let row = &body["active_runs"][0];
                assert_eq!(row["worker"], "auto");
                assert_eq!(row["task_summary"], "X".repeat(100));
                assert!(row.get("task").is_none());
                Ok(CommandOutput {
                    success: true, exit_code: Some(0), stdout: String::new(), stderr: String::new()
                })
            }).unwrap();
            let done = http_req("GET", &url, None).1;
            assert_eq!(done["active_runs"], json!([]));
            assert_eq!(done["latest_result"]["status"], "finished");
            assert_eq!(done["latest_result"]["id"], store.load_runs("demo").unwrap().runs[0].id);
            assert!(done["latest_result"].get("task_summary").is_none());
            assert!(http_req("GET", &format!("{denied}{path}"), None).1.get("latest_result").is_none());
            fs::write(store.runs_path("demo"), "broken [").unwrap();
            let (code, body) = http_req("GET", &url, None);
            assert_eq!(code, 200);
            assert_eq!(body["active_runs"], Value::Null);
            assert!(body.get("latest_result").is_none());
        }).await.unwrap();
    }

    #[tokio::test]
    async fn run_and_dry_run_with_standin_wb_and_limits() {
        let home = TempDir::new("run-home");
        let repo = TempDir::new("run-repo");
        // Assisted needs at least the Balanced safety level.
        eva_worklevel::set(&home.0, WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        let bin_dir = TempDir::new("run-bin");
        let wb_marker = bin_dir.0.join("wb-invoked.log");
        let wb_bin = write_standin_wb(&bin_dir.0, &wb_marker, true);

        let mut cfg = EvaConfig::default();
        cfg.workbench.wb_bin = wb_bin.display().to_string();

        let store = FactoryStore::new(&home.0);
        let recipe = FactoryRecipe {
            version: RECIPE_VERSION,
            name: "demo-run".into(),
            folder: repo.0.display().to_string(),
            rules_file: None,
            checks: vec!["cargo test".into()],
            worker: "auto".into(),
            level: FactoryLevel::Assisted,
            repair_passes: 2,
            deliver: DeliverConfig::own_branch(),
            limits: LimitsConfig {
                minutes_per_run: Some(15),
                runs_at_once: Some(1),
                runs_per_day: Some(1),
            },
            plugins: vec![],
            kits: vec![],
            stages: ExtraStages::default(),
            protected_paths: default_protected_paths(&["cargo test".into()], None),
            proof: ProofConfig::default(),
            notes: None,
            purpose: None,
            planner_model: None,
        };
        let mut state_rec = FactoryState::default();
        store.save(&recipe, &mut state_rec).unwrap();

        let state = FactoriesState::with_test_seams(
            Arc::new(cfg),
            home.0.clone(),
            Arc::new(RealFactoryHost),
            Arc::new(Instant::now),
            Duration::from_secs(300),
        );
        let base = spawn_app(state).await;
        let home_path = home.0.clone();

        tokio::task::spawn_blocking(move || {
            let detail = format!("{base}/api/local/factories/demo-run");
            let run = format!("{detail}/run");
            let (st, before) = http_req("GET", &detail, None);
            assert_eq!(st, 200);
            assert_eq!(before["active_runs"], json!([]));
            let original = before["recipe_revision"].as_str().unwrap();
            assert_eq!(original.len(), 64);
            let store = FactoryStore::new(&home_path);
            let (mut current, _) = store.load("demo-run").unwrap();
            assert_ne!(recipe_revision(&current, WorkLevel::Safe).unwrap(), original);
            current.worker = "demo-worker".into();
            store.save(&current, &mut FactoryState::default()).unwrap();
            for dry_run in [true, false] {
                let (st, body) = http_req("POST", &run, Some(json!({
                    "task": "Review", "dry_run": dry_run, "expected_recipe_revision": original
                })));
                assert_eq!(st, 409);
                assert_eq!(body["code"], "recipe_changed");
            }
            assert!(!wb_marker.exists() && !store.runs_path("demo-run").exists());
            let revision = http_req("GET", &detail, None).1["recipe_revision"].clone();
            assert_ne!(revision, original);

            // 1. Dry run returns exact command and does NOT invoke wb.
            let (st, dry) = http_req(
                "POST",
                &format!("{base}/api/local/factories/demo-run/run"),
                Some(json!({ "task": "Add unit tests", "dry_run": true, "expected_recipe_revision": revision })),
            );
            assert_eq!(st, 200, "dry body: {dry}");
            assert_eq!(dry["dry_run"], true);
            assert!(dry["command_line"].as_str().unwrap().contains("Add unit tests"));
            assert!(dry.get("exit_code").is_none());
            assert!(!wb_marker.exists(), "dry_run must not invoke wb");

            // 2. Real run invokes stand-in wb and records completion.
            let (st, live) = http_req(
                "POST",
                &format!("{base}/api/local/factories/demo-run/run"),
                Some(json!({ "task": "Add unit tests", "dry_run": false, "expected_recipe_revision": revision })),
            );
            assert_eq!(st, 200, "live body: {live}");
            assert_eq!(live["dry_run"], false);
            assert_eq!(live["exit_code"], 0);
            assert!(live["stdout"].as_str().unwrap().contains("standin-wb-ran:"));
            assert!(wb_marker.exists(), "real run must invoke wb");

            // 3. Second run hits runs_per_day = 1 limit.
            let (st_lim, lim) = http_req(
                "POST",
                &format!("{base}/api/local/factories/demo-run/run"),
                Some(json!({ "task": "Another task", "dry_run": false })),
            );
            assert_eq!(st_lim, 429, "limit body: {lim}");
            assert_eq!(lim["code"], "limit_reached");
            assert!(lim["error"].as_str().unwrap().contains("runs_per_day"));

            // 4. Active run hits runs_at_once = 1 limit.
            let mut ledger = store.load_runs("demo-run").unwrap();
            let id = ledger.start_run("in-flight\nextra context", Utc::now());
            fs::write(store.runs_path("demo-run"), toml::to_string(&ledger).unwrap()).unwrap();
            let (_, inspect) = http_req("GET", &detail, None);
            assert_eq!(inspect["recipe_revision"], revision);
            let records = inspect["active_runs"].as_array().unwrap();
            assert_eq!(records.len(), 1);
            let active = &records[0];
            assert_eq!(active["id"], id);
            assert_eq!(active["status"], "running");
            assert!(active["started_at"].is_string());
            assert_eq!(active["task_summary"], "in-flight");
            assert!(active.get("worker").is_none());
            assert!(!inspect.to_string().contains("extra context"));
            let marker = fs::read(&wb_marker).unwrap();
            let (status, dup) = http_req("POST", &run, Some(json!({
                "task": " in-flight\nextra context ", "dry_run": false, "expected_recipe_revision": revision
            })));
            assert_eq!(status, 409);
            assert_eq!(dup["code"], "task_in_progress");
            assert_eq!(dup["active_run_id"], id);
            assert_eq!(fs::read(&wb_marker).unwrap(), marker);
            let (status, conflict) = http_req("DELETE", &detail, None);
            assert_eq!(status, 409);
            assert_eq!(conflict["code"], "factory_active");
            assert_eq!(conflict["active_run_id"], id);
            let (st_conc, conc) = http_req(
                "POST",
                &format!("{base}/api/local/factories/demo-run/run"),
                Some(json!({ "task": "Concurrent task", "dry_run": true })),
            );
            assert_eq!(st_conc, 429, "conc body: {conc}");
            assert_eq!(conc["code"], "limit_reached");
            assert!(conc["error"].as_str().unwrap().contains("runs_at_once"));
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn graph_matches_crate_and_list_get_delete_work() {
        let home = TempDir::new("graph-home");
        let repo = TempDir::new("graph-repo");
        let store = FactoryStore::new(&home.0);
        let recipe = FactoryRecipe {
            version: RECIPE_VERSION,
            name: "demo-graph".into(),
            folder: repo.0.display().to_string(),
            rules_file: Some("AGENTS.md".into()),
            checks: vec!["cargo test".into()],
            worker: "auto".into(),
            level: FactoryLevel::Guarded,
            repair_passes: 1,
            deliver: DeliverConfig::own_branch(),
            limits: LimitsConfig::default(),
            plugins: vec![],
            kits: vec![],
            stages: ExtraStages::default(),
            protected_paths: default_protected_paths(&["cargo test".into()], Some("AGENTS.md")),
            proof: ProofConfig::default(),
            notes: Some("Demo factory".into()),
            purpose: None,
            planner_model: None,
        };
        let mut fstate = FactoryState::default();
        store.save(&recipe, &mut fstate).unwrap();
        // The graph asks wb what it can do, like `eva factory show` does.
        let wb_help = "wb run --mode <m> --protect <path> --safety <level>";
        let expected_graph = serde_json::to_value(build_graph_at_level(
            &recipe,
            &fstate,
            Some(&parse_wb_capabilities(wb_help)),
            WorkLevel::Safe,
        ))
        .unwrap();
        assert_eq!(expected_graph["protection_enforced"], true);

        let state = FactoriesState::with_test_seams(
            Arc::new(EvaConfig::default()),
            home.0.clone(),
            Arc::new(StubHost {
                wb_help: wb_help.into(),
            }),
            Arc::new(Instant::now),
            Duration::from_secs(300),
        );
        let base = spawn_app(state).await;

        tokio::task::spawn_blocking(move || {
            let (st_list, list) = http_req("GET", &format!("{base}/api/local/factories"), None);
            assert_eq!(st_list, 200);
            assert_eq!(list["factories"].as_array().unwrap().len(), 1);
            assert_eq!(list["factories"][0]["name"], "demo-graph");

            let (st_get, detail) =
                http_req("GET", &format!("{base}/api/local/factories/demo-graph"), None);
            assert_eq!(st_get, 200);
            assert_eq!(detail["recipe"]["name"], "demo-graph");

            let (st_graph, graph) = http_req(
                "GET",
                &format!("{base}/api/local/factories/demo-graph/graph"),
                None,
            );
            assert_eq!(st_graph, 200);
            assert_eq!(graph, expected_graph);
            // Verify all three guidance texts exist on every node.
            for node in graph["nodes"].as_array().unwrap() {
                assert!(!node["summary"].as_str().unwrap_or("").is_empty());
                assert!(!node["why"].as_str().unwrap_or("").is_empty());
                assert!(!node["risk"].as_str().unwrap_or("").is_empty());
            }

            let (st_del, del) = http_req(
                "DELETE",
                &format!("{base}/api/local/factories/demo-graph"),
                None,
            );
            assert_eq!(st_del, 200);
            assert_eq!(del["removed"], true);

            let (st_after, _) =
                http_req("GET", &format!("{base}/api/local/factories/demo-graph"), None);
            assert_eq!(st_after, 404);
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn look_route_reports_secret_file_path_only() {
        let home = TempDir::new("look-home");
        let repo = TempDir::new("look-repo");
        let secret_sentinel = "dummy-value-must-never-appear-in-response-98765";
        fs::write(repo.0.join(".env"), format!("EXAMPLE_TOKEN={secret_sentinel}\n")).unwrap();
        fs::write(repo.0.join("Cargo.toml"), "[package]\nname = \"demo-repo\"\nversion = \"0.1.0\"\n").unwrap();

        let state = FactoriesState::with_test_seams(
            Arc::new(EvaConfig::default()),
            home.0.clone(),
            Arc::new(RealFactoryHost),
            Arc::new(Instant::now),
            Duration::from_secs(300),
        );
        let base = spawn_app(state).await;
        let folder_q = repo.0.display().to_string();

        tokio::task::spawn_blocking(move || {
            let url = format!("{base}/api/local/look?folder={folder_q}");
            let (st, report) = http_req("GET", &url, None);
            assert_eq!(st, 200, "look report: {report}");
            let raw = report.to_string();
            assert!(
                !raw.contains(secret_sentinel),
                "look response MUST NEVER contain secret file contents"
            );
            let risks = report["risks"].as_array().unwrap();
            assert!(
                risks.iter().any(|r| {
                    r["kind"] == "secret_file"
                        && r["evidence"]
                            .as_array()
                            .is_some_and(|ev| ev.iter().any(|v| v == ".env"))
                }),
                "expected .env in secret_file risk evidence: {risks:?}"
            );
        })
        .await
        .unwrap();
    }
    struct MockRemoteClient {
        machines: Vec<eva_machines::MachineSummary>,
        factories: HashMap<String, Result<Vec<crate::remote_machines::RemoteFactoryItem>, String>>,
    }

    impl RemoteMachineClient for MockRemoteClient {
        fn list_saved_machines(&self, _eva_home: &Path) -> Vec<eva_machines::MachineSummary> {
            self.machines.clone()
        }

        fn list_remote_factories(
            &self,
            machine: &eva_machines::MachineSummary,
        ) -> Result<Vec<crate::remote_machines::RemoteFactoryItem>, String> {
            self.factories
                .get(&machine.label)
                .cloned()
                .unwrap_or_else(|| Ok(Vec::new()))
        }

        fn list_remote_runs(
            &self,
            _machine: &eva_machines::MachineSummary,
        ) -> Result<Vec<serde_json::Value>, String> {
            Ok(Vec::new())
        }
    }

    fn mock_machine(label: &str) -> eva_machines::MachineSummary {
        eva_machines::MachineSummary {
            label: label.to_string(),
            target: "user@192.0.2.10".to_string(),
            port: None,
            os: None,
            require_pq_kex: false,
            checked: None,
            last_check: None,
        }
    }

    #[tokio::test]
    async fn list_factories_supports_local_named_all_unknown_and_offline_remote() {
        let home = TempDir::new("remote-fac-home");
        let repo = TempDir::new("remote-fac-repo");
        fs::write(repo.0.join("factory.yaml"), "name: local-app\nchecks:\n  - cargo test\n").unwrap();
        let store = FactoryStore::new(&home.0);
        import_factory_from_folder(&store, &repo.0, None).unwrap();

        let mut factories_map = HashMap::new();
        factories_map.insert(
            "fedora".to_string(),
            Ok(vec![crate::remote_machines::RemoteFactoryItem {
                name: "remote-api".to_string(),
                folder: "/home/user/remote-api".to_string(),
                level: FactoryLevel::Assisted,
                source: "recipe".to_string(),
                machine: "fedora".to_string(),
                checks: vec!["cargo test".to_string()],
                worker: "auto".to_string(),
                checks_proven: true,
            }]),
        );
        factories_map.insert(
            "offline-box".to_string(),
            Err("Could not reach 'offline-box': Connection timed out".to_string()),
        );

        let mock = Arc::new(MockRemoteClient {
            machines: vec![mock_machine("fedora"), mock_machine("offline-box")],
            factories: factories_map,
        });
        let state = FactoriesState::with_test_seams(
            Arc::new(EvaConfig::default()),
            home.0.clone(),
            Arc::new(RealFactoryHost),
            Arc::new(Instant::now),
            Duration::from_secs(300),
        )
        .with_remote_client(mock);
        let base = spawn_app(state).await;

        tokio::task::spawn_blocking(move || {
            // Default (local only)
            let (st_local, body_local) = http_req("GET", &format!("{base}/api/local/factories"), None);
            assert_eq!(st_local, 200);
            assert_eq!(body_local["machine"], "local");
            assert_eq!(body_local["factories"].as_array().unwrap().len(), 1);
            assert_eq!(body_local["factories"][0]["name"], "local-app");
            assert_eq!(body_local["machines"], json!(["fedora", "offline-box"]));
            assert_eq!(body_local["warnings"].as_array().unwrap().len(), 0);

            // Specific paired machine
            let (st_fed, body_fed) =
                http_req("GET", &format!("{base}/api/local/factories?machine=fedora"), None);
            assert_eq!(st_fed, 200);
            assert_eq!(body_fed["machine"], "fedora");
            assert_eq!(body_fed["factories"].as_array().unwrap().len(), 1);
            assert_eq!(body_fed["factories"][0]["name"], "remote-api");
            assert_eq!(body_fed["factories"][0]["machine"], "fedora");

            // All merged view (includes local + fedora + warning for offline-box without 500)
            let (st_all, body_all) =
                http_req("GET", &format!("{base}/api/local/factories?machine=all"), None);
            assert_eq!(st_all, 200);
            assert_eq!(body_all["machine"], "all");
            assert_eq!(body_all["factories"].as_array().unwrap().len(), 2);
            assert_eq!(body_all["warnings"].as_array().unwrap().len(), 1);
            assert_eq!(body_all["warnings"][0]["machine"], "offline-box");

            // Offline machine specifically -> 200 with warning, not 500
            let (st_off, body_off) = http_req(
                "GET",
                &format!("{base}/api/local/factories?machine=offline-box"),
                None,
            );
            assert_eq!(st_off, 200);
            assert_eq!(body_off["factories"].as_array().unwrap().len(), 0);
            assert_eq!(body_off["warnings"].as_array().unwrap().len(), 1);

            // Unknown machine -> 400
            let (st_bad, body_bad) = http_req(
                "GET",
                &format!("{base}/api/local/factories?machine=user@192.0.2.99"),
                None,
            );
            assert_eq!(st_bad, 400);
            assert_eq!(body_bad["code"], "unknown_machine");
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn import_factory_endpoint_creates_recipe_and_rejects_duplicate() {
        let home = TempDir::new("import-api-home");
        let repo = TempDir::new("import-api-repo");
        fs::write(
            repo.0.join("factory.yaml"),
            "checks:\n  - cargo test --locked\n",
        )
        .unwrap();

        let state = FactoriesState::with_test_seams(
            Arc::new(EvaConfig::default()),
            home.0.clone(),
            Arc::new(RealFactoryHost),
            Arc::new(Instant::now),
            Duration::from_secs(300),
        );
        let base = spawn_app(state).await;
        let folder_str = repo.0.display().to_string();

        tokio::task::spawn_blocking(move || {
            let (st, body) = http_req(
                "POST",
                &format!("{base}/api/local/factories/import"),
                Some(json!({ "folder": folder_str, "name": "imported-demo" })),
            );
            assert_eq!(st, 200, "import response: {body}");
            assert_eq!(body["recipe"]["name"], "imported-demo");
            assert_eq!(body["recipe"]["level"], "guarded");
            assert_eq!(body["recipe"]["checks"], json!(["cargo test --locked"]));
            assert_eq!(body["state"]["checks_proven"], false);

            // Duplicate fails cleanly with 400
            let (st_dup, _) = http_req(
                "POST",
                &format!("{base}/api/local/factories/import"),
                Some(json!({ "folder": folder_str, "name": "imported-demo" })),
            );
            assert_eq!(st_dup, 400);
        })
        .await
        .unwrap();
    }

    fn seed_factory(home: &Path, folder: &Path, name: &str, level: FactoryLevel) {
        let store = FactoryStore::new(home);
        let recipe = FactoryRecipe {
            version: RECIPE_VERSION,
            name: name.into(),
            folder: folder.display().to_string(),
            rules_file: None,
            checks: vec!["echo ok".into()],
            worker: "auto".into(),
            level,
            repair_passes: level.default_repair_passes(),
            deliver: DeliverConfig::own_branch(),
            limits: LimitsConfig {
                minutes_per_run: Some(20),
                runs_at_once: Some(1),
                runs_per_day: Some(5),
            },
            plugins: vec![],
            kits: vec![],
            stages: ExtraStages::default(),
            protected_paths: default_protected_paths(&["echo ok".into()], None),
            proof: ProofConfig::default(),
            notes: None,
            purpose: None,
            planner_model: None,
        };
        let mut state = FactoryState {
            checks_proven: true,
            keep_in_folder: false,
            folder_checksum: None,
        };
        store.save(&recipe, &mut state).unwrap();
    }

    #[tokio::test]
    async fn work_level_ceiling_refuses_factory_levels_and_caps_stored_ones() {
        let home = TempDir::new("ceiling-home");
        let repo = TempDir::new("ceiling-repo");
        // Stored before the computer was lowered: an Autonomous factory.
        seed_factory(&home.0, &repo.0, "demo-capped", FactoryLevel::Autonomous);

        let state = FactoriesState::with_test_seams(
            Arc::new(EvaConfig::default()),
            home.0.clone(),
            Arc::new(StubHost {
                wb_help: "wb run --mode <m> --merge-into <b> --protect <p> --safety <level>".into(),
            }),
            Arc::new(Instant::now),
            Duration::from_secs(300),
        );
        let base = spawn_app(state).await;
        let home_path = home.0.clone();
        let repo_str = repo.0.display().to_string();

        tokio::task::spawn_blocking(move || {
            // No level file: Safe. Creating above Guarded is refused with the contract body.
            let prepare = |level: &str, name: &str| {
                http_req(
                    "POST",
                    &format!("{base}/api/local/factories/prepare"),
                    Some(json!({
                        "folder": repo_str, "name": name, "checks": ["echo ok"], "level": level,
                        "limits": { "minutes_per_run": 20, "runs_at_once": 1, "runs_per_day": 5 }
                    })),
                )
            };
            let (st, b) = prepare("assisted", "demo-a");
            assert_eq!(st, 409, "{b}");
            assert_eq!(b["code"], "above_work_level");
            assert_eq!(b["work_level"], "safe");
            assert_eq!(b["needs"], "balanced");
            assert_eq!(b["command"], "eva level balanced");
            assert_eq!(
                b["error"],
                "An Assisted factory needs the Balanced level, but this computer is at the Safe level. A higher level can only be switched on at the computer Eva runs on: eva level balanced"
            );
            let (st, b) = prepare("autonomous", "demo-b");
            assert_eq!(st, 409, "{b}");
            assert_eq!(b["needs"], "turbo");
            assert_eq!(b["command"], "eva level turbo");
            let (st, b) = prepare("guarded", "demo-c");
            assert_eq!(st, 200, "{b}");

            // Prepared at Balanced, then lowered to Safe before confirming: confirm is refused.
            eva_worklevel::set(&home_path, WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
            let (st, b) = prepare("assisted", "demo-d");
            assert_eq!(st, 200, "{b}");
            let confirm_id = b["confirm_id"].as_str().unwrap().to_string();
            eva_worklevel::lower(&home_path, WorkLevel::Safe, eva_worklevel::SetFrom::App).unwrap();
            let (st, b) = http_req(
                "POST",
                &format!("{base}/api/local/factories/confirm"),
                Some(json!({ "confirm_id": confirm_id, "trust": true })),
            );
            assert_eq!(st, 409, "{b}");
            assert_eq!(b["code"], "above_work_level");

            // The level route refuses going above the ceiling.
            let (st, b) = http_req(
                "PUT",
                &format!("{base}/api/local/factories/demo-capped/level"),
                Some(json!({ "level": "assisted" })),
            );
            assert_eq!(st, 409, "{b}");
            assert_eq!(b["needs"], "balanced");

            // The stored Autonomous factory runs as Guarded and list, detail and graph say so.
            let note = "Saved as Autonomous but runs as Guarded because this computer is at the Safe level.";
            let (st, list) = http_req("GET", &format!("{base}/api/local/factories"), None);
            assert_eq!(st, 200);
            let item = &list["factories"][0];
            assert_eq!(item["level"], "autonomous");
            assert_eq!(item["effective_level"], "guarded");
            assert_eq!(item["level_note"], note);
            let (_, detail) = http_req("GET", &format!("{base}/api/local/factories/demo-capped"), None);
            assert_eq!(detail["effective_level"], "guarded");
            assert_eq!(detail["level_note"], note);
            let (_, graph) = http_req("GET", &format!("{base}/api/local/factories/demo-capped/graph"), None);
            assert_eq!(graph["level"], "autonomous");
            assert_eq!(graph["effective_level"], "guarded");
            assert_eq!(graph["level_note"], note);
            assert_eq!(graph["protection_enforced"], true);

            // A dry run uses the capped level and passes --safety safe to wb.
            let (st, dry) = http_req(
                "POST",
                &format!("{base}/api/local/factories/demo-capped/run"),
                Some(json!({ "task": "Add a test", "dry_run": true })),
            );
            assert_eq!(st, 200, "{dry}");
            assert_eq!(dry["level"], "autonomous");
            assert_eq!(dry["effective_level"], "guarded");
            let args: Vec<&str> = dry["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()).collect();
            assert!(args.windows(2).any(|w| w == ["--safety", "safe"]), "{args:?}");
            assert!(args.windows(2).any(|w| w == ["--mode", "hands-on"]), "{args:?}");
            assert!(
                dry["notices"].as_array().unwrap().iter().any(|n| n == note),
                "{dry}"
            );

            // Once the computer is at Turbo the note goes away.
            eva_worklevel::set(&home_path, WorkLevel::Turbo, eva_worklevel::SetFrom::Computer).unwrap();
            let (_, detail) = http_req("GET", &format!("{base}/api/local/factories/demo-capped"), None);
            assert_eq!(detail["effective_level"], "autonomous");
            assert!(detail.get("level_note").is_none(), "{detail}");
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn safe_factory_run_is_refused_when_wb_has_no_safety_option() {
        let home = TempDir::new("old-wb-home");
        let repo = TempDir::new("old-wb-repo");
        seed_factory(&home.0, &repo.0, "demo-old-wb", FactoryLevel::Guarded);
        let state = FactoriesState::with_test_seams(
            Arc::new(EvaConfig::default()),
            home.0.clone(),
            Arc::new(StubHost {
                wb_help: "wb run --mode <m> --protect <p>".into(),
            }),
            Arc::new(Instant::now),
            Duration::from_secs(300),
        );
        let base = spawn_app(state).await;
        tokio::task::spawn_blocking(move || {
            let (st, b) = http_req(
                "POST",
                &format!("{base}/api/local/factories/demo-old-wb/run"),
                Some(json!({ "task": "Add a test", "dry_run": true })),
            );
            assert_eq!(st, 400, "{b}");
            assert!(
                b["error"].as_str().unwrap().contains("no --safety option"),
                "{b}"
            );
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn folder_checks_use_manifest_evidence_without_running_scripts_or_guessing_from_labels() {
        let home = TempDir::new("context-home");
        let project = TempDir::new("context-project");
        fs::write(
            project.0.join("package.json"),
            r#"{
            "scripts": {
                "test": "echo hidden-body > unexpected-file",
                "test:browser": "node tests/browser.mjs",
                "test:unit": "",
                "test:browser && other": "ignored",
                "start": "node server.mjs"
            }
        }"#,
        )
        .unwrap();
        fs::write(project.0.join("package-lock.json"), "{}").unwrap();
        fs::write(project.0.join("Orbit.py"), "# scene generator").unwrap();

        let state = FactoriesState::with_test_seams(
            Arc::new(EvaConfig::default()),
            home.0.clone(),
            Arc::new(RealFactoryHost),
            Arc::new(Instant::now),
            Duration::from_secs(300),
        );
        let base = spawn_app(state).await;
        tokio::task::spawn_blocking(move || {
            let folder = project.0.display().to_string();
            let (st, look) = http_req("GET",&format!("{base}/api/local/look?folder={folder}"),None);
            assert_eq!(st, 200);
            assert_eq!(look["proposed_check"]["commands"], json!(["npm test"]));
            let url = format!("{base}/api/local/factories/plan");
            let (st, plan) = http_req("POST",&url,Some(json!({
                "folder": folder, "purpose": "Prefer other tools", "planner_model": "saved-model"
            })));
            assert_eq!(st, 200);
            assert_eq!(plan["planning_method"], "folder_inspection");
            assert_eq!(plan["model_called"], false);
            assert_eq!(plan["suggested_checks"], look["proposed_check"]["commands"]);
            assert_eq!(plan["optional_checks"], json!(["npm run test:browser"]));
            for path in ["package.json", "package-lock.json"] {
                for key in ["check_evidence", "suggested_protected_paths"] {
                    assert!(plan[key].as_array().unwrap().iter().any(|entry| entry == path));
                }
            }
            assert!(!plan.to_string().contains("hidden-body"));
            let (_, plain) = http_req("POST", &url, Some(json!({"folder":folder})));
            for key in ["suggested_checks","optional_checks","rationale"] {
                assert_eq!(plan[key], plain[key]);
            }
            assert!(!project.0.join("unexpected-file").exists());
        }).await.unwrap();
    }

    #[tokio::test]
    async fn no_fallback_to_git_status_when_a_project_has_no_tests() {
        let home = TempDir::new("empty-home");
        let project = TempDir::new("empty-project");
        let state = FactoriesState::with_test_seams(
            Arc::new(EvaConfig::default()),
            home.0.clone(),
            Arc::new(RealFactoryHost),
            Arc::new(Instant::now),
            Duration::from_secs(300),
        );
        let base = spawn_app(state).await;
        tokio::task::spawn_blocking(move || {
            let folder = project.0.display().to_string();
            let (st, plan) = http_req(
                "POST",
                &format!("{base}/api/local/factories/plan"),
                Some(json!({"folder":folder})),
            );
            assert_eq!(st, 200);
            assert_eq!(plan["suggested_checks"], json!([]));
            assert_eq!(plan["optional_checks"], json!([]));
            let ci = project.0.join(".github/workflows");
            fs::create_dir_all(&ci).unwrap();
            fs::write(ci.join("ci.yml"), "steps:\n  - run: git status --short\n").unwrap();
            let (st, look) = http_req(
                "GET",
                &format!("{base}/api/local/look?folder={folder}"),
                None,
            );
            assert_eq!(st, 200);
            assert_eq!(look["proposed_check"]["commands"], json!([]));
            for checks in [
                json!(["git status --short"]),
                json!(["git status && git status --porcelain"]),
            ] {
                let (st, result) = http_req(
                    "POST",
                    &format!("{base}/api/local/factories/prepare"),
                    Some(json!({
                        "folder":folder, "name":"project", "checks": checks
                    })),
                );
                assert_eq!(st, 400);
                assert_eq!(result["code"], "check_required");
            }
        })
        .await
        .unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pi_sign_in_cannot_be_saved_as_a_factory_planner() {
        let home = TempDir::new("pi-plan");
        let db = crate::db::EvaDb::open(home.0.join("eva.db")).unwrap();
        let id = "vp_88888888888888888888888888888888";
        crate::agent_profiles::seed_test(&db, id, "pi", "openai-codex", id);
        let state = FactoriesState::new(Arc::new(EvaConfig::default()), Some(db));
        let base = spawn_app(state).await;
        tokio::task::spawn_blocking(move || {
            for path in ["plan", "prepare"] {
                for planner in [id.to_owned(), format!("vendor_profile:{id}")] {
                    let (status, response) = http_req("POST",
                        &format!("{base}/api/local/factories/{path}"),
                        Some(json!({"folder":home.0, "name":"project", "checks":["cargo test"], "planner_model":planner})));
                    assert_eq!(status, 400);
                    assert_eq!(response["code"], "invalid_planner_model");
                }
            }
            let (status, response) = http_req("POST",
                &format!("{base}/api/local/factories/prepare"),
                Some(json!({"folder":home.0, "name":"project", "checks":["cargo test"], "worker":id})));
            assert_eq!(status, 400);
            assert_eq!(response["code"], "invalid_worker");
        }).await.unwrap();
    }

    #[tokio::test]
    async fn plan_and_prepare_factory_preserves_purpose_and_planner_model() {
        let home = TempDir::new("plan-home");
        let repo = TempDir::new("plan-repo");
        std::fs::write(
            repo.0.join("Cargo.toml"),
            "[package]\nname = \"demo-plan\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        std::fs::write(repo.0.join("AGENTS.md"), "# Demo rules\n").unwrap();

        let state = FactoriesState::with_test_seams(
            Arc::new(EvaConfig::default()),
            home.0.clone(),
            Arc::new(RealFactoryHost),
            Arc::new(Instant::now),
            Duration::from_secs(300),
        );
        let base = spawn_app(state).await;
        let folder_str = repo.0.display().to_string();

        tokio::task::spawn_blocking(move || {
            let (st, plan) = http_req(
                "POST",
                &format!("{base}/api/local/factories/plan"),
                Some(json!({
                    "folder": folder_str,
                    "purpose": "Keep tests green and verify changes",
                    "planner_model": "vendor_profile:vp_demo"
                })),
            );
            assert_eq!(st, 200, "{plan}");
            assert_eq!(plan["suggested_level"], "guarded");
            assert_eq!(plan["planner_model"], "vendor_profile:vp_demo");
            assert!(
                plan["suggested_checks"]
                    .as_array()
                    .map(|a| !a.is_empty())
                    .unwrap_or(false),
                "{plan}"
            );

            let (st_prep, prep) = http_req(
                "POST",
                &format!("{base}/api/local/factories/prepare"),
                Some(json!({
                    "folder": plan["folder"],
                    "name": plan["suggested_name"],
                    "checks": ["echo ok"],
                    "purpose": "Keep tests green and verify changes",
                    "planner_model": "vendor_profile:vp_demo"
                })),
            );
            assert_eq!(st_prep, 200, "{prep}");
            assert_eq!(
                prep["recipe"]["purpose"],
                "Keep tests green and verify changes"
            );
            assert_eq!(prep["recipe"]["planner_model"], "vendor_profile:vp_demo");

            let (st_conf, conf) = http_req(
                "POST",
                &format!("{base}/api/local/factories/confirm"),
                Some(json!({ "confirm_id": prep["confirm_id"], "trust": true })),
            );
            assert_eq!(st_conf, 201, "{conf}");
            assert_eq!(
                conf["recipe"]["purpose"],
                "Keep tests green and verify changes"
            );
            assert_eq!(conf["recipe"]["planner_model"], "vendor_profile:vp_demo");

            let (st_list, list) = http_req("GET", &format!("{base}/api/local/factories"), None);
            assert_eq!(st_list, 200, "{list}");
            let first = &list["factories"].as_array().unwrap()[0];
            assert_eq!(first["purpose"], "Keep tests green and verify changes");
            assert_eq!(first["planner_model"], "vendor_profile:vp_demo");
        })
        .await
        .unwrap();
    }
}
