//! Terminal harness commands: `eva run`, `eva chat`, and `eva sessions`.

use std::env;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use clap::{Args, Subcommand, ValueEnum};
use eva_endpoints::{AuthState, DescribedEndpoint};
use eva_harness::{
    find_latest_session, list_sessions as harness_list_sessions, ApprovalDecision, ApprovalGate,
    ApprovalPolicy, ApprovalRequest, Harness, HarnessConfig, HarnessEvent, Model, OpenAiClient,
    OpenAiConfig, QuestionAnswer, QuestionBatch, QuestionBatchResponse, QuestionFuture,
    QuestionGate, Session, SessionInfo, StopReason, TodoItem, TodoStatus, ToolKind, Workspace,
    ASK_USER_NAME, UPDATE_TODO_NAME,
};
use eva_model_vertex::{VertexClient, VertexConfig};
use eva_webtools::{FirecrawlConfig, WebConfig};
use serde::Serialize;

use crate::plugin_bridge::{PluginBridge, CALL_PLUGIN_TOOL, LOAD_PLUGIN_TOOL};
use crate::settings_cmd::{load_settings, EffectiveSettings, Provider, SettingsOverrides};
use crate::{
    emit_error, eva_data_dir, format_models, out_line, out_str, plural, print_json, Style,
    ENDPOINT_KEY_ENV,
};

const DEFAULT_MAX_STEPS: usize = 20;
const VERTEX_BASE_URL_ENV: &str = "EVA_VERTEX_BASE_URL";
const EXIT_AUTH_ERROR: u8 = 3;

const NO_SERVER_FOUND_MSG: &str =
    "No running model server was found; start a local server (for example, Ollama or llama.cpp) or point to one with --server <address>.";

#[derive(Subcommand)]
pub(crate) enum SessionsAction {
    /// List saved harness sessions.
    List,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum AllowArg {
    /// Allow file writes and edits without asking; still ask before commands.
    Files,
    /// Allow all file changes and commands without asking.
    All,
}

#[derive(Args, Debug, Clone)]
pub struct HarnessCommonArgs {
    /// Folder to work in (defaults to the current folder).
    #[arg(long)]
    pub workspace: Option<PathBuf>,

    /// Model provider to use (overrides settings.toml).
    #[arg(long, value_enum)]
    pub provider: Option<Provider>,

    /// Google Cloud project ID for Vertex AI (overrides settings.toml).
    #[arg(long)]
    pub project: Option<String>,

    /// Vertex AI location, e.g. "global" or "europe-west4" (overrides settings.toml).
    #[arg(long)]
    pub location: Option<String>,

    /// Model server address (for example: http://127.0.0.1:8080).
    #[arg(long)]
    pub server: Option<String>,

    /// Model name to request from the server or provider.
    #[arg(long)]
    pub model: Option<String>,

    /// Thinking level for Vertex AI models: low, medium, high, xhigh, max, or default (overrides settings.toml).
    #[arg(long)]
    pub thinking: Option<String>,

    /// Skip approval prompts for files or for everything.
    #[arg(long, value_enum)]
    pub allow: Option<AllowArg>,

    /// Pick up the latest saved session for this workspace.
    #[arg(long = "continue")]
    pub continue_session: bool,

    /// Resume a specific saved session by ID (from `eva sessions`, `eva import`, or `eva history carry`).
    #[arg(long)]
    pub session: Option<String>,

    /// Show model thinking text when available.
    #[arg(long)]
    pub show_thinking: bool,

    /// Maximum number of model steps in one turn.
    #[arg(long, default_value_t = DEFAULT_MAX_STEPS)]
    pub max_steps: usize,

    /// Turn off web tools (`read_page`, `search_web`) for this run.
    #[arg(long)]
    pub no_web: bool,

    /// Offer skills from this starter kit by ID (may be repeated).
    #[arg(long = "kit")]
    pub kits: Vec<String>,

    /// Turn off starter-kit skills for this run.
    #[arg(long)]
    pub no_kits: bool,

    /// Enable a saved plugin account for this run (may be repeated).
    #[arg(long = "plugin", value_name = "ACCOUNT")]
    pub plugins: Vec<String>,

    /// Enable all saved plugin accounts for this run.
    #[arg(long = "plugins")]
    pub all_plugins: bool,

    /// Allow a plugin tool to run without asking (format: <account>:<tool>, may be repeated).
    #[arg(long = "allow-tool", value_name = "ACCOUNT:TOOL")]
    pub allow_tools: Vec<String>,
}

#[derive(Serialize)]
struct SessionListItem {
    id: String,
    workspace: Option<String>,
    provider: Option<String>,
    model: Option<String>,
    messages: usize,
    started_ms: Option<u64>,
    last_used_ms: u64,
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    carried_from: Option<String>,
}

impl SessionListItem {
    fn from_info(info: SessionInfo, carried_from: Option<String>) -> Self {
        let (provider, model) = match info.model.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => {
                let (p, m) = decode_session_model(raw);
                (Some(p.as_str().to_string()), Some(m.to_string()))
            }
            None => (None, None),
        };
        Self {
            id: info.id,
            workspace: info.workspace,
            provider,
            model,
            messages: info.message_count,
            started_ms: info.started_ms,
            last_used_ms: info.last_used_ms,
            title: info.title,
            carried_from,
        }
    }
}

fn detect_carried_from(dir: &Path, id: &str) -> Option<String> {
    if !id.starts_with("carry-") {
        return None;
    }
    let session = Session::load(dir, id).ok()?;
    for msg in session.messages() {
        if let eva_harness::Message::System { content } = msg {
            if let Some(rest) = content.strip_prefix("Carried over from ") {
                let tool = rest.split(" (id: ").next()?.trim();
                if !tool.is_empty() {
                    return Some(tool.to_string());
                }
            }
        }
    }
    None
}

pub(crate) fn encode_session_model(provider: Provider, model: &str) -> String {
    format!("{}:{model}", provider.as_str())
}

pub(crate) fn decode_session_model(raw: &str) -> (Provider, &str) {
    if let Some(m) = raw.strip_prefix("vertex:") {
        (Provider::Vertex, m)
    } else if let Some(m) = raw.strip_prefix("local:") {
        (Provider::Local, m)
    } else {
        (Provider::Local, raw)
    }
}

#[derive(Serialize)]
struct SessionsOutput {
    sessions_dir: String,
    sessions: Vec<SessionListItem>,
}

struct CtrlcState {
    cancel: Arc<AtomicBool>,
    in_turn: Arc<AtomicBool>,
    presses: Arc<AtomicUsize>,
}

impl CtrlcState {
    fn install(on_exit: Option<Arc<dyn Fn() + Send + Sync>>) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let in_turn = Arc::new(AtomicBool::new(false));
        let presses = Arc::new(AtomicUsize::new(0));

        let c_cancel = Arc::clone(&cancel);
        let c_in_turn = Arc::clone(&in_turn);
        let c_presses = Arc::clone(&presses);

        let _ = ctrlc::set_handler(move || {
            let count = c_presses.fetch_add(1, Ordering::SeqCst) + 1;
            if count == 1 && c_in_turn.load(Ordering::SeqCst) {
                c_cancel.store(true, Ordering::SeqCst);
                let _ = writeln!(
                    io::stderr(),
                    "\nStopping current step (press Ctrl-C again to exit)..."
                );
            } else {
                if let Some(ref cleanup) = on_exit {
                    cleanup();
                }
                std::process::exit(130);
            }
        });

        Self {
            cancel,
            in_turn,
            presses,
        }
    }

    fn begin_turn(&self) {
        self.cancel.store(false, Ordering::SeqCst);
        self.presses.store(0, Ordering::SeqCst);
        self.in_turn.store(true, Ordering::SeqCst);
    }

    fn end_turn(&self) {
        self.in_turn.store(false, Ordering::SeqCst);
        self.presses.store(0, Ordering::SeqCst);
    }
}

struct PreparedRun {
    session: Session,
    model_client: Box<dyn Model>,
    model_name: String,
    target_label: String,
    settings: EffectiveSettings,
}

fn prepare_run(
    args: &HarnessCommonArgs,
    workspace: &Workspace,
    json: bool,
    style: Style,
) -> Result<PreparedRun, String> {
    let dir = sessions_dir();
    let existing_session = if let Some(raw_id) = args.session.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(Session::load(&dir, raw_id).map_err(|e| e.to_string())?)
    } else if args.continue_session {
        let ws_str = workspace.root().to_string_lossy().into_owned();
        let latest = find_latest_session(&dir, workspace.root()).map_err(|e| e.to_string())?;
        let Some(latest) = latest else {
            return Err(format!(
                "No previous session found for workspace '{ws_str}'."
            ));
        };
        Some(Session::load(&dir, &latest.id).map_err(|e| e.to_string())?)
    } else {
        None
    };

    let (session_provider, session_model) = match existing_session
        .as_ref()
        .and_then(Session::model)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => {
            let (p, m) = decode_session_model(raw);
            (Some(p), Some(m.to_string()))
        }
        None => (None, None),
    };

    let settings = load_settings(&SettingsOverrides {
        provider: args.provider,
        project: args.project.clone(),
        location: args.location.clone(),
        model: args.model.clone(),
        thinking: args.thinking.clone(),
        session_provider,
        session_model: session_model.clone(),
    })?;

    let provider = settings.provider.value;

    let (model_client, model_name, target_label): (Box<dyn Model>, String, String) = match provider
    {
        Provider::Local => {
            let effective_model_arg = args.model.as_deref().or_else(|| {
                if session_provider == Some(Provider::Local) {
                    session_model.as_deref()
                } else {
                    None
                }
            });
            let (server, model, api_key) =
                resolve_endpoint_and_model(args.server.as_deref(), effective_model_arg)?;
            let client = build_client(&server, &model, api_key);
            (Box::new(client), model, server)
        }
        Provider::Vertex => {
            let project = settings.vertex_project.value.clone().unwrap_or_default();
            let model = settings.vertex_model.value.clone().unwrap_or_default();
            let location = settings.vertex_location.value.clone();
            let mut cfg = VertexConfig::new(project.clone(), model.clone())
                .with_location(location.clone())
                .with_thinking_level(settings.vertex_thinking_level.value)
                .with_thinking_room_tokens(settings.vertex_thinking_room_tokens.value);

            let base_url = args
                .server
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| {
                    env::var(VERTEX_BASE_URL_ENV)
                        .ok()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                });
            if let Some(url) = base_url {
                cfg = cfg.with_base_url(url);
            }

            let client = VertexClient::with_default_gcloud(cfg)
                .map_err(|e| e.to_string())?
                .with_on_notice(move |msg| {
                    if json {
                        let ev = HarnessEvent::Warning {
                            message: msg.to_string(),
                        };
                        if let Ok(line) = serde_json::to_string(&ev) {
                            let _ = out_line(&line);
                        }
                    } else {
                        let _ = out_line(&style.dim(&format!("Note: {msg}")));
                    }
                });

            let label = format!("Vertex AI ({project}/{location})");
            (Box::new(client), model, label)
        }
    };

    let session = match existing_session {
        Some(s) => s,
        None => {
            let encoded = encode_session_model(provider, &model_name);
            create_new_session(&dir, workspace, &encoded)?
        }
    };

    Ok(PreparedRun {
        session,
        model_client,
        model_name,
        target_label,
        settings,
    })
}

fn configure_harness(
    workspace: Workspace,
    args: &HarnessCommonArgs,
    settings: &EffectiveSettings,
    session: &mut Session,
    plugin_bridge: Option<&Arc<PluginBridge>>,
    question_gate: Option<Arc<dyn QuestionGate>>,
    enable_todo: bool,
) -> Result<Harness, String> {
    let system_prompt = plugin_bridge.and_then(|b| b.catalogue_prompt_section());
    let mut harness = Harness::new(
        workspace,
        HarnessConfig {
            max_steps: args.max_steps,
            system_prompt,
            ..HarnessConfig::default()
        },
    );

    if let Some(gate) = question_gate {
        harness = harness.with_question_gate(gate);
    }
    if enable_todo {
        harness = harness.with_todo_tool();
    }

    if let Some(bridge) = plugin_bridge {
        for tool in bridge.harness_tools() {
            harness.register_tool(tool);
        }
    }

    if !args.no_web {
        let mut web_cfg = WebConfig::default();
        web_cfg.allowed_hosts = settings.web_allow_hosts.value.clone();
        if let Some(url) = settings.web_reader_url.value.as_deref() {
            let mut fc = FirecrawlConfig::new(url);
            if let Some(key_env) = settings.web_reader_key_env.value.as_deref() {
                if let Ok(key) = env::var(key_env) {
                    fc = fc.with_api_key(key);
                }
            }
            web_cfg.firecrawl = Some(fc);
        }
        for tool in eva_webtools::build_tools(web_cfg) {
            harness.register_tool(tool);
        }
    }

    if !args.no_kits {
        let kit_ids = resolve_kit_ids(harness.workspace().root(), &args.kits)?;
        let mut offered = Vec::new();
        for kit_id in &kit_ids {
            let dirs = materialize_kit_skills(kit_id)?;
            for dir in dirs {
                harness.add_skill_dir(dir);
            }
            offered.push(kit_id.clone());
        }
        if !offered.is_empty() {
            let note = format!("Offered starter kits: {}", offered.join(", "));
            let already_recorded = session.events().iter().any(|ev| {
                matches!(ev, HarnessEvent::Warning { message } if message == &note)
            });
            if !already_recorded {
                session
                    .append_event(HarnessEvent::Warning { message: note })
                    .map_err(|e| format!("Could not record starter kits in session: {e}"))?;
            }
        }
    }

    Ok(harness)
}

fn resolve_kit_ids(workspace_root: &Path, explicit: &[String]) -> Result<Vec<String>, String> {
    if !explicit.is_empty() {
        let mut ids = Vec::new();
        for raw in explicit {
            let id = raw.trim();
            if id.is_empty() {
                continue;
            }
            eva_kits::load_kit(id).map_err(|e| format!("Unknown starter kit '{id}': {e}"))?;
            if !ids.iter().any(|existing: &String| existing == id) {
                ids.push(id.to_string());
            }
        }
        return Ok(ids);
    }

    match eva_kits::detect(workspace_root) {
        Ok(det) if !det.suggested.trim().is_empty() => Ok(vec![det.suggested]),
        Ok(_) => Ok(Vec::new()),
        Err(_) => Ok(Vec::new()),
    }
}

fn materialize_kit_skills(kit_id: &str) -> Result<Vec<PathBuf>, String> {
    let skills = eva_kits::list_skills(kit_id)
        .map_err(|e| format!("Could not list skills for kit '{kit_id}': {e}"))?;
    let base = eva_data_dir().join("kit-skills").join(kit_id);
    let mut dirs = Vec::new();
    for summary in skills {
        let data = eva_kits::load_skill(kit_id, &summary.name)
            .map_err(|e| format!("Could not load skill '{}' from kit '{kit_id}': {e}", summary.name))?;
        let skill_dir = base.join(&data.name);
        fs::create_dir_all(&skill_dir).map_err(|e| {
            format!(
                "Could not prepare skill folder '{}': {e}",
                skill_dir.display()
            )
        })?;
        for (rel, content) in &data.files {
            let dest = skill_dir.join(rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|e| {
                    format!("Could not prepare skill subfolder '{}': {e}", parent.display())
                })?;
            }
            fs::write(&dest, content)
                .map_err(|e| format!("Could not write skill file '{}': {e}", dest.display()))?;
        }
        dirs.push(skill_dir);
    }
    Ok(dirs)
}

/// The safety level is a ceiling for `--allow`: `files` needs Balanced, `all` needs Turbo.
fn check_allow_ceiling(allow: Option<AllowArg>) -> Result<(), String> {
    let (word, what) = match allow {
        None => return Ok(()),
        Some(AllowArg::Files) => ("files", "`--allow files`"),
        Some(AllowArg::All) => ("all", "`--allow all`"),
    };
    let needs = eva_worklevel::needs_for_chat_allow(Some(word));
    let work = eva_worklevel::current_level(&crate::factory_cmd::resolve_eva_home());
    eva_worklevel::check_ceiling(work, needs, what).map_err(|r| r.error)
}

pub fn run_task(
    task: &str,
    args: &HarnessCommonArgs,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    if args.max_steps == 0 {
        return emit_error("--max-steps must be at least 1.", json, 2);
    }
    if let Err(msg) = check_allow_ceiling(args.allow) {
        return emit_error(&msg, json, 2);
    }
    if task.trim().is_empty() {
        return emit_error("Task must not be empty.", json, 2);
    }

    let workspace = match resolve_workspace(args.workspace.as_deref()) {
        Ok(ws) => ws,
        Err(msg) => return emit_error(&msg, json, 1),
    };

    let mut prepared = match prepare_run(args, &workspace, json, *style) {
        Ok(p) => p,
        Err(msg) => return emit_error(&msg, json, 1),
    };

    let plugin_bridge = match PluginBridge::from_cli(
        eva_data_dir(),
        &args.plugins,
        args.all_plugins,
        &args.allow_tools,
    ) {
        Ok(b) => b,
        Err(msg) => return emit_error(&msg, json, 1),
    };

    let harness = match configure_harness(
        workspace,
        args,
        &prepared.settings,
        &mut prepared.session,
        plugin_bridge.as_ref(),
        None,
        false,
    ) {
        Ok(h) => h,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let mut approval = build_approval_gate(args.allow, plugin_bridge.clone(), ApprovalMode::Run);
    let cleanup: Option<Arc<dyn Fn() + Send + Sync>> = plugin_bridge.as_ref().map(|b| {
        let b = Arc::clone(b);
        Arc::new(move || b.shutdown_all()) as Arc<dyn Fn() + Send + Sync>
    });
    let ctrlc = CtrlcState::install(cleanup);

    let exit = execute_turn(
        &harness,
        prepared.model_client.as_ref(),
        &mut prepared.session,
        task,
        &mut approval,
        &ctrlc,
        json,
        args.show_thinking,
        style,
    );

    if let Some(ref bridge) = plugin_bridge {
        bridge.shutdown_all();
    }

    exit
}

pub fn run_chat(args: &HarnessCommonArgs, json: bool, style: &Style) -> io::Result<ExitCode> {
    if args.max_steps == 0 {
        return emit_error("--max-steps must be at least 1.", json, 2);
    }
    if let Err(msg) = check_allow_ceiling(args.allow) {
        return emit_error(&msg, json, 2);
    }

    let workspace = match resolve_workspace(args.workspace.as_deref()) {
        Ok(ws) => ws,
        Err(msg) => return emit_error(&msg, json, 1),
    };

    let mut prepared = match prepare_run(args, &workspace, json, *style) {
        Ok(p) => p,
        Err(msg) => return emit_error(&msg, json, 1),
    };

    let plugin_bridge = match PluginBridge::from_cli(
        eva_data_dir(),
        &args.plugins,
        args.all_plugins,
        &args.allow_tools,
    ) {
        Ok(b) => b,
        Err(msg) => return emit_error(&msg, json, 1),
    };

    let question_gate: Option<Arc<dyn QuestionGate>> = if !json {
        Some(Arc::new(TerminalQuestionGate))
    } else {
        None
    };

    let harness = match configure_harness(
        workspace,
        args,
        &prepared.settings,
        &mut prepared.session,
        plugin_bridge.as_ref(),
        question_gate,
        !json,
    ) {
        Ok(h) => h,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let mut approval = build_approval_gate(args.allow, plugin_bridge.clone(), ApprovalMode::Chat);
    let cleanup: Option<Arc<dyn Fn() + Send + Sync>> = plugin_bridge.as_ref().map(|b| {
        let b = Arc::clone(b);
        Arc::new(move || b.shutdown_all()) as Arc<dyn Fn() + Send + Sync>
    });
    let ctrlc = CtrlcState::install(cleanup);
    let interactive = io::stdin().is_terminal() && io::stderr().is_terminal();

    if interactive && !json {
        let _ = writeln!(
            io::stderr(),
            "Chatting with {} on {} (session {}). Type /quit or press Ctrl-D to exit.",
            prepared.model_name,
            prepared.target_label,
            prepared.session.id()
        );
    }

    let stdin = io::stdin();
    let mut line = String::new();
    let mut exit_code = ExitCode::SUCCESS;

    loop {
        if interactive && !json {
            let mut err = io::stderr().lock();
            let _ = write!(err, "> ");
            let _ = err.flush();
        }

        line.clear();
        let bytes = {
            let mut reader = stdin.lock();
            reader.read_line(&mut line)?
        };
        if bytes == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "/quit" {
            break;
        }

        let code = execute_turn(
            &harness,
            prepared.model_client.as_ref(),
            &mut prepared.session,
            trimmed,
            &mut approval,
            &ctrlc,
            json,
            args.show_thinking,
            style,
        )?;
        if code == ExitCode::from(EXIT_AUTH_ERROR) || (code != ExitCode::SUCCESS && !interactive) {
            exit_code = code;
            break;
        }
    }

    if let Some(ref bridge) = plugin_bridge {
        bridge.shutdown_all();
    }

    Ok(exit_code)
}

pub fn run_sessions(json: bool, style: &Style) -> io::Result<ExitCode> {
    let dir = sessions_dir();
    let items: Vec<SessionListItem> = match harness_list_sessions(&dir) {
        Ok(list) => list
            .into_iter()
            .map(|info| {
                let carried_from = detect_carried_from(&dir, &info.id);
                SessionListItem::from_info(info, carried_from)
            })
            .collect(),
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    if json {
        return print_json(&SessionsOutput {
            sessions_dir: dir.to_string_lossy().into_owned(),
            sessions: items,
        });
    }

    if items.is_empty() {
        out_line("No saved sessions.")?;
        return Ok(ExitCode::SUCCESS);
    }

    let id_w = items.iter().map(|s| s.id.len()).max().unwrap_or(0);
    for item in &items {
        let ws = item.workspace.as_deref().unwrap_or("unknown");
        let model_label = match (item.provider.as_deref(), item.model.as_deref()) {
            (Some(p), Some(m)) => format!("{p}/{m}"),
            (None, Some(m)) => m.to_string(),
            _ => "unknown".to_string(),
        };
        let msgs = plural(item.messages, "message", "messages");
        let origin = item
            .carried_from
            .as_deref()
            .map(|src| format!(" [from {src}]"))
            .unwrap_or_default();
        if let Some(title) = item.title.as_deref() {
            out_line(&format!(
                "{:<id_w$}  {:<12}  {}  {}  {}{}",
                item.id,
                msgs,
                style.dim(&model_label),
                ws,
                style.dim(title),
                origin
            ))?;
        } else {
            out_line(&format!(
                "{:<id_w$}  {:<12}  {}  {}{}",
                item.id,
                msgs,
                style.dim(&model_label),
                ws,
                origin
            ))?;
        }
    }

    Ok(ExitCode::SUCCESS)
}

#[allow(clippy::too_many_arguments)]
fn execute_turn(
    harness: &Harness,
    client: &dyn Model,
    session: &mut Session,
    prompt: &str,
    approval: &mut ApprovalGate,
    ctrlc: &CtrlcState,
    json: bool,
    show_thinking: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let mut at_line_start = true;
    let mut in_thinking = false;
    let mut broken_pipe = false;
    let cancel_for_cb = Arc::clone(&ctrlc.cancel);

    ctrlc.begin_turn();
    let result = harness.run_turn(
        client,
        session,
        prompt,
        approval,
        &ctrlc.cancel,
        &mut |event| {
            if broken_pipe {
                return;
            }
            let write_res = if json {
                match serde_json::to_string(event) {
                    Ok(line) => out_line(&line),
                    Err(_) => Ok(()),
                }
            } else {
                render_event(
                    event,
                    show_thinking,
                    style,
                    &mut at_line_start,
                    &mut in_thinking,
                )
            };
            if let Err(err) = write_res {
                if err.kind() == io::ErrorKind::BrokenPipe {
                    broken_pipe = true;
                    cancel_for_cb.store(true, Ordering::SeqCst);
                }
            }
        },
    );
    ctrlc.end_turn();

    if broken_pipe {
        return Err(io::Error::new(io::ErrorKind::BrokenPipe, "broken pipe"));
    }

    match result {
        Ok(_turn) => Ok(ExitCode::SUCCESS),
        Err(err) => {
            if eva_model_vertex::is_reauth_error(&err) {
                emit_error(eva_model_vertex::REAUTH_MESSAGE, json, EXIT_AUTH_ERROR)
            } else if eva_model_vertex::is_gcloud_missing_error(&err) {
                emit_error(
                    eva_model_vertex::GCLOUD_MISSING_MESSAGE,
                    json,
                    EXIT_AUTH_ERROR,
                )
            } else {
                emit_error(&err.to_string(), json, 1)
            }
        }
    }
}

fn render_event(
    event: &HarnessEvent,
    show_thinking: bool,
    style: &Style,
    at_line_start: &mut bool,
    in_thinking: &mut bool,
) -> io::Result<()> {
    match event {
        HarnessEvent::ThinkingDelta { text } => {
            if show_thinking && !text.is_empty() {
                if !*in_thinking {
                    if !*at_line_start {
                        out_line("")?;
                    }
                    out_line(&style.dim("Thinking:"))?;
                    *in_thinking = true;
                    *at_line_start = true;
                }
                out_str(&style.dim(text))?;
                *at_line_start = text.ends_with('\n');
            }
        }
        HarnessEvent::TextDelta { text } => {
            if !text.is_empty() {
                if *in_thinking {
                    if !*at_line_start {
                        out_line("")?;
                    }
                    *in_thinking = false;
                    *at_line_start = true;
                }
                out_str(text)?;
                *at_line_start = text.ends_with('\n');
            }
        }
        HarnessEvent::ModelRetrying { message, .. } => {
            *in_thinking = false;
            if !*at_line_start {
                out_line("")?;
            }
            out_line(&style.dim(message))?;
            *at_line_start = true;
        }
        HarnessEvent::ToolStarted { name, summary, .. } => {
            *in_thinking = false;
            if !*at_line_start {
                out_line("")?;
            }
            let line = format_tool_started(name, summary);
            out_line(&style.dim(&line))?;
            *at_line_start = true;
        }
        HarnessEvent::ToolFinished { ok, summary, .. } => {
            *in_thinking = false;
            if !*at_line_start {
                out_line("")?;
            }
            let mark = if *ok {
                style.green("[ok]")
            } else {
                style.red("[fail]")
            };
            out_line(&format!("{mark} {summary}"))?;
            *at_line_start = true;
        }
        HarnessEvent::ContextCompacted {
            tokens_before,
            tokens_after,
            ..
        } => {
            *in_thinking = false;
            if !*at_line_start {
                out_line("")?;
            }
            out_line(&style.dim(&format!(
                "Made room in the conversation: about {tokens_before} tokens down to {tokens_after}."
            )))?;
            *at_line_start = true;
        }
        HarnessEvent::ContextWindowLowered {
            previous_window,
            new_window,
            ..
        } => {
            *in_thinking = false;
            if !*at_line_start {
                out_line("")?;
            }
            out_line(&style.dim(&format!(
                "The model holds less than expected: now counting on {new_window} tokens instead of {previous_window}."
            )))?;
            *at_line_start = true;
        }
        HarnessEvent::Warning { message } => {
            *in_thinking = false;
            if !*at_line_start {
                out_line("")?;
            }
            out_line(&style.dim(&format!("Note: {message}")))?;
            *at_line_start = true;
        }
        HarnessEvent::QuestionsPending { batch } => {
            *in_thinking = false;
            if !*at_line_start {
                out_line("")?;
            }
            let heading = batch
                .title
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Clarifying questions");
            out_line(&style.dim(&format!(
                "{heading} ({})",
                plural(batch.questions.len(), "question", "questions")
            )))?;
            *at_line_start = true;
        }
        HarnessEvent::QuestionsAnswered { response } => {
            *in_thinking = false;
            if !*at_line_start {
                out_line("")?;
            }
            if response.cancelled {
                out_line(&style.dim("Questions skipped."))?;
            } else {
                out_line(&style.dim(&format!(
                    "Recorded {}.",
                    plural(response.answers.len(), "answer", "answers")
                )))?;
            }
            *at_line_start = true;
        }
        HarnessEvent::TodoUpdated { items } => {
            *in_thinking = false;
            if !*at_line_start {
                out_line("")?;
            }
            for line in format_todo_lines(items, style) {
                out_line(&line)?;
            }
            *at_line_start = true;
        }
        HarnessEvent::TurnFinished { reason, steps } => {
            *in_thinking = false;
            if !*at_line_start {
                out_line("")?;
            }
            out_line(&style.dim(&format_turn_finished(reason, *steps)))?;
            *at_line_start = true;
        }
    }
    Ok(())
}

fn strip_leading_verb<'a>(text: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    let trimmed = text.trim();
    for prefix in prefixes {
        if trimmed.len() >= prefix.len()
            && trimmed
                .get(..prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
        {
            let rest = &trimmed[prefix.len()..];
            if rest.is_empty() {
                return Some("");
            }
            if let Some(after_colon) = rest.strip_prefix(':') {
                return Some(after_colon.trim_start());
            }
            if rest.starts_with(char::is_whitespace) {
                return Some(rest.trim_start());
            }
        }
    }
    None
}

fn with_verb_once(verb: &str, summary: &str, prefixes: &[&str]) -> String {
    let rest = strip_leading_verb(summary, prefixes).unwrap_or(summary.trim());
    if rest.is_empty() {
        verb.to_string()
    } else {
        format!("{verb} {rest}")
    }
}

fn format_tool_started(name: &str, summary: &str) -> String {
    match name {
        "read_file" => with_verb_once("Reading", summary, &["reading", "read"]),
        "write_file" => with_verb_once("Writing", summary, &["writing", "write"]),
        "edit_file" => with_verb_once("Editing", summary, &["editing", "edit"]),
        "list_dir" => with_verb_once("Listing", summary, &["listing", "list"]),
        "search_files" => with_verb_once("Searching", summary, &["searching", "search"]),
        "run_command" => with_verb_once("Running", summary, &["running", "run"]),
        "read_page" => {
            let rest = strip_leading_verb(
                summary,
                &["reading page", "read page", "reading", "read"],
            )
            .unwrap_or(summary.trim());
            if rest.is_empty() {
                return "Reading page".to_string();
            }
            let first = rest.split_whitespace().next().unwrap_or(rest);
            if first.contains("://") || !rest.contains(char::is_whitespace) {
                let host = extract_url_host(first).unwrap_or(first);
                format!("Reading {host}")
            } else {
                format!("Reading {rest}")
            }
        }
        "search_web" => {
            if let Some(rest) = strip_leading_verb(
                summary,
                &[
                    "searching the web for",
                    "searching the web",
                    "search web for",
                    "search web",
                    "searching for",
                    "searching",
                    "search",
                ],
            ) {
                if rest.is_empty() {
                    "Searching the web".to_string()
                } else {
                    format!("Searching the web for {rest}")
                }
            } else {
                let trimmed = summary.trim();
                if trimmed.is_empty() {
                    "Searching the web".to_string()
                } else {
                    format!("Searching the web for {trimmed}")
                }
            }
        }
        LOAD_PLUGIN_TOOL => with_verb_once("Loading", summary, &["loading", "load"]),
        CALL_PLUGIN_TOOL => {
            with_verb_once("Running", summary, &["running", "run", "calling", "call"])
        }
        ASK_USER_NAME => with_verb_once("Asking", summary, &["asking", "ask"]),
        UPDATE_TODO_NAME => with_verb_once("Updating", summary, &["updating", "update"]),
        _ => {
            let rest = strip_leading_verb(summary, &["running", "run"]).unwrap_or(summary.trim());
            if rest.is_empty() {
                format!("Running {name}")
            } else {
                format!("Running {name}: {rest}")
            }
        }
    }
}

pub(crate) fn extract_url_host(raw_url: &str) -> Option<&str> {
    let trimmed = raw_url.trim();
    let without_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    let authority = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, after)| after)
        .unwrap_or(authority);
    if host_port.is_empty() {
        return None;
    }
    if let Some(rest) = host_port.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = &rest[..end];
        if host.is_empty() {
            None
        } else {
            Some(host)
        }
    } else {
        let host = host_port.split(':').next().unwrap_or("");
        if host.is_empty() {
            None
        } else {
            Some(host)
        }
    }
}

fn format_todo_lines(items: &[TodoItem], style: &Style) -> Vec<String> {
    if items.is_empty() {
        return vec![style.dim("Tasks cleared.")];
    }
    let done = items
        .iter()
        .filter(|i| matches!(i.status, TodoStatus::Done))
        .count();
    let mut lines = Vec::with_capacity(items.len() + 1);
    lines.push(style.dim(&format!("Tasks ({done}/{}):", items.len())));
    for item in items {
        let line = match item.status {
            TodoStatus::Pending => format!("  [ ] {}", item.title),
            TodoStatus::InProgress => format!("  {} {}", style.yellow("[>]"), item.title),
            TodoStatus::Done => format!("  {} {}", style.green("[x]"), item.title),
            TodoStatus::Skipped => style.dim(&format!("  [-] {}", item.title)),
        };
        lines.push(line);
    }
    lines
}

/// Interactive terminal [`QuestionGate`] for `eva chat` that renders multi-question batches on
/// stderr and reads user choices from stdin.
struct TerminalQuestionGate;

impl QuestionGate for TerminalQuestionGate {
    fn ask(&self, batch: QuestionBatch) -> QuestionFuture<'_> {
        let result = {
            let stdin = io::stdin();
            let mut reader = stdin.lock();
            let mut stderr = io::stderr().lock();
            prompt_question_batch(&batch, &mut reader, &mut stderr)
        };
        Box::pin(async move { result })
    }
}

fn prompt_question_batch<R: BufRead, W: Write>(
    batch: &QuestionBatch,
    reader: &mut R,
    writer: &mut W,
) -> Result<QuestionBatchResponse, String> {
    let title = batch
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Questions from Eva");
    let _ = writeln!(writer, "\n{title}");
    if let Some(intro) = batch
        .intro
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let _ = writeln!(writer, "{intro}");
    }

    let total = batch.questions.len();
    let mut answers = Vec::with_capacity(total);
    let mut line = String::new();

    for (idx, q) in batch.questions.iter().enumerate() {
        let heading = match q.header.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(h) => format!("{h}: {}", q.prompt),
            None => q.prompt.clone(),
        };
        let _ = writeln!(writer, "\n[{}/{}] {heading}", idx + 1, total);

        if q.options.is_empty() {
            if let Some(ph) = q
                .placeholder
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let _ = writeln!(writer, "  (e.g. {ph})");
            }
            let _ = write!(writer, "Answer (or /cancel to skip): ");
            let _ = writer.flush();

            line.clear();
            let n = reader
                .read_line(&mut line)
                .map_err(|e| format!("Could not read answer: {e}"))?;
            if n == 0 {
                let _ = writeln!(writer);
                return Ok(QuestionBatchResponse {
                    batch_id: batch.id.clone(),
                    cancelled: true,
                    answers: Vec::new(),
                });
            }
            let trimmed = line.trim();
            if trimmed.eq_ignore_ascii_case("/cancel") || trimmed.eq_ignore_ascii_case("/skip") {
                return Ok(QuestionBatchResponse {
                    batch_id: batch.id.clone(),
                    cancelled: true,
                    answers: Vec::new(),
                });
            }
            answers.push(QuestionAnswer {
                question_id: q.id.clone(),
                selected: Vec::new(),
                custom_text: (!trimmed.is_empty()).then(|| trimmed.to_string()),
            });
            continue;
        }

        let mut recommended_ids = Vec::new();
        for (opt_idx, opt) in q.options.iter().enumerate() {
            if opt.recommended {
                recommended_ids.push(opt.id.clone());
            }
            let rec_tag = if opt.recommended { " (recommended)" } else { "" };
            match opt
                .description
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(desc) => {
                    let _ = writeln!(
                        writer,
                        "  {}. {}{} — {}",
                        opt_idx + 1,
                        opt.label,
                        rec_tag,
                        desc
                    );
                }
                None => {
                    let _ = writeln!(writer, "  {}. {}{}", opt_idx + 1, opt.label, rec_tag);
                }
            }
        }

        let mut hint_parts = Vec::new();
        if q.multi_select {
            hint_parts.push(format!("1-{} (comma-separated)", q.options.len()));
        } else {
            hint_parts.push(format!("1-{}", q.options.len()));
        }
        if !recommended_ids.is_empty() {
            hint_parts.push("Enter for recommended".to_string());
        }
        if q.allow_other {
            hint_parts.push("or type your own".to_string());
        }
        hint_parts.push("/cancel to skip".to_string());
        let prompt_label = format!("Choose [{}]: ", hint_parts.join(", "));

        let mut resolved_answer: Option<QuestionAnswer> = None;
        for _attempt in 0..3 {
            let _ = write!(writer, "{prompt_label}");
            let _ = writer.flush();

            line.clear();
            let n = reader
                .read_line(&mut line)
                .map_err(|e| format!("Could not read answer: {e}"))?;
            if n == 0 {
                let _ = writeln!(writer);
                return Ok(QuestionBatchResponse {
                    batch_id: batch.id.clone(),
                    cancelled: true,
                    answers: Vec::new(),
                });
            }
            let trimmed = line.trim();
            if trimmed.eq_ignore_ascii_case("/cancel") || trimmed.eq_ignore_ascii_case("/skip") {
                return Ok(QuestionBatchResponse {
                    batch_id: batch.id.clone(),
                    cancelled: true,
                    answers: Vec::new(),
                });
            }

            if trimmed.is_empty() {
                if !recommended_ids.is_empty() {
                    let selected = if q.multi_select {
                        recommended_ids.clone()
                    } else {
                        vec![recommended_ids[0].clone()]
                    };
                    resolved_answer = Some(QuestionAnswer {
                        question_id: q.id.clone(),
                        selected,
                        custom_text: None,
                    });
                    break;
                }
                if q.allow_other {
                    resolved_answer = Some(QuestionAnswer {
                        question_id: q.id.clone(),
                        selected: Vec::new(),
                        custom_text: None,
                    });
                    break;
                }
                let _ = writeln!(writer, "Please pick a number from 1 to {}.", q.options.len());
                continue;
            }

            if q.multi_select {
                let mut selected = Vec::new();
                let mut custom_parts = Vec::new();
                for token in trimmed.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    if let Ok(num) = token.parse::<usize>() {
                        if num >= 1 && num <= q.options.len() {
                            let id = q.options[num - 1].id.clone();
                            if !selected.contains(&id) {
                                selected.push(id);
                            }
                            continue;
                        }
                    }
                    if let Some(opt) = q
                        .options
                        .iter()
                        .find(|o| o.id.eq_ignore_ascii_case(token) || o.label.eq_ignore_ascii_case(token))
                    {
                        if !selected.contains(&opt.id) {
                            selected.push(opt.id.clone());
                        }
                        continue;
                    }
                    if q.allow_other {
                        custom_parts.push(token.to_string());
                    }
                }
                let custom_text = if custom_parts.is_empty() {
                    None
                } else {
                    Some(custom_parts.join(", "))
                };
                if !selected.is_empty() || custom_text.is_some() {
                    resolved_answer = Some(QuestionAnswer {
                        question_id: q.id.clone(),
                        selected,
                        custom_text,
                    });
                    break;
                }
                let _ = writeln!(
                    writer,
                    "Please enter comma-separated numbers between 1 and {}.",
                    q.options.len()
                );
            } else {
                if let Ok(num) = trimmed.parse::<usize>() {
                    if num >= 1 && num <= q.options.len() {
                        resolved_answer = Some(QuestionAnswer {
                            question_id: q.id.clone(),
                            selected: vec![q.options[num - 1].id.clone()],
                            custom_text: None,
                        });
                        break;
                    }
                }
                if let Some(opt) = q
                    .options
                    .iter()
                    .find(|o| o.id.eq_ignore_ascii_case(trimmed) || o.label.eq_ignore_ascii_case(trimmed))
                {
                    resolved_answer = Some(QuestionAnswer {
                        question_id: q.id.clone(),
                        selected: vec![opt.id.clone()],
                        custom_text: None,
                    });
                    break;
                }
                if q.allow_other {
                    resolved_answer = Some(QuestionAnswer {
                        question_id: q.id.clone(),
                        selected: Vec::new(),
                        custom_text: Some(trimmed.to_string()),
                    });
                    break;
                }
                let _ = writeln!(writer, "Please pick a number from 1 to {}.", q.options.len());
            }
        }

        match resolved_answer {
            Some(ans) => answers.push(ans),
            None => {
                return Ok(QuestionBatchResponse {
                    batch_id: batch.id.clone(),
                    cancelled: true,
                    answers: Vec::new(),
                });
            }
        }
    }

    Ok(QuestionBatchResponse {
        batch_id: batch.id.clone(),
        cancelled: false,
        answers,
    })
}

fn format_turn_finished(reason: &StopReason, steps: usize) -> String {
    let step_text = plural(steps, "step", "steps");
    match reason {
        StopReason::Completed => format!("Done in {step_text}."),
        StopReason::MaxSteps => format!("Stopped at the step limit after {step_text}."),
        StopReason::Cancelled => "Stopped by you.".to_string(),
        StopReason::LengthLimit => format!("Stopped at the output length limit after {step_text}."),
    }
}

fn resolve_workspace(workspace_override: Option<&Path>) -> Result<Workspace, String> {
    let dir = match workspace_override {
        Some(p) => p.to_path_buf(),
        None => env::current_dir()
            .map_err(|e| format!("Could not determine current folder: {e}"))?,
    };
    Workspace::new(&dir).map_err(|e| e.to_string())
}

fn resolve_endpoint_and_model(
    server_arg: Option<&str>,
    model_arg: Option<&str>,
) -> Result<(String, String, Option<String>), String> {
    let data_dir = eva_data_dir();
    let api_key = env::var(ENDPOINT_KEY_ENV)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if let Some(server) = server_arg {
        let server = server.trim().to_string();
        if server.is_empty() {
            return Err("Server address must not be empty.".to_string());
        }
        let effective_key = api_key
            .or_else(|| crate::serve_cmd::managed_server_key_for_url(&data_dir, &server));
        if let Some(model) = model_arg.map(str::trim).filter(|m| !m.is_empty()) {
            return Ok((server, model.to_string(), effective_key));
        }
        let key_str = effective_key.as_deref().unwrap_or("");
        let ep = eva_endpoints::probe(&server, key_str).map_err(|e| e.to_string())?;
        let model = pick_first_model(&ep)?;
        return Ok((ep.base, model, effective_key));
    }

    let mut scan = eva_endpoints::scan(None);
    crate::serve_cmd::enrich_scan_with_managed_server(&data_dir, &mut scan);
    if scan.endpoints.is_empty() {
        return Err(NO_SERVER_FOUND_MSG.to_string());
    }
    if scan.endpoints.len() > 1 {
        let mut msg = String::from(
            "More than one model server is running on this computer. Pick one with --server <address>:\n",
        );
        for ep in &scan.endpoints {
            let kind = if ep.label.is_empty() {
                ep.kind.as_str()
            } else {
                ep.label.as_str()
            };
            let models = format_models(&ep.models, ep.auth);
            msg.push_str(&format!("  {}  {}  models: {}\n", ep.base, kind, models));
        }
        return Err(msg.trim_end().to_string());
    }

    let ep = &scan.endpoints[0];
    let effective_key = api_key
        .or_else(|| crate::serve_cmd::managed_server_key_for_url(&data_dir, &ep.base));
    let model = match model_arg.map(str::trim).filter(|m| !m.is_empty()) {
        Some(m) => m.to_string(),
        None => pick_first_model(ep)?,
    };
    Ok((ep.base.clone(), model, effective_key))
}

fn pick_first_model(ep: &DescribedEndpoint) -> Result<String, String> {
    if let Some(first) = ep.models.first() {
        return Ok(first.id.clone());
    }
    match ep.auth {
        AuthState::Required => Err(crate::serve_cmd::SERVER_KEY_REQUIRED_MSG.to_string()),
        AuthState::Rejected => Err(format!(
            "The server at {} rejected {ENDPOINT_KEY_ENV}. Check the key and retry.",
            ep.base
        )),
        AuthState::None | AuthState::Accepted => Err(format!(
            "The server at {} did not list any models. Pass --model <name> to choose one.",
            ep.base
        )),
    }
}

fn build_client(server: &str, model: &str, api_key: Option<String>) -> OpenAiClient {
    let mut cfg = OpenAiConfig::new(server, model);
    if let Some(key) = api_key {
        cfg = cfg.with_api_key(key);
    }
    OpenAiClient::new(cfg)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ApprovalMode {
    Run,
    Chat,
}

fn build_approval_gate(
    allow: Option<AllowArg>,
    plugin_bridge: Option<Arc<PluginBridge>>,
    mode: ApprovalMode,
) -> ApprovalGate {
    if plugin_bridge.is_none() && matches!(allow, Some(AllowArg::All)) {
        return ApprovalGate::allow_all();
    }

    let policy = if plugin_bridge.is_some() {
        ApprovalPolicy::AskAllChanges
    } else {
        match allow {
            None => ApprovalPolicy::AskAllChanges,
            Some(AllowArg::Files) => ApprovalPolicy::AllowFilesAskCommands,
            Some(AllowArg::All) => unreachable!("handled above"),
        }
    };

    let mut always_files = false;
    let mut always_commands = false;

    ApprovalGate::new(policy, move |req: &ApprovalRequest| {
        if req.tool_name == CALL_PLUGIN_TOOL {
            if let Some(ref bridge) = plugin_bridge {
                let Some(resolved) = bridge.resolve_call(&req.arguments) else {
                    return ApprovalDecision::Allow;
                };
                if bridge.is_tool_allowed(&resolved.account_id, &resolved.tool_name) {
                    return ApprovalDecision::Allow;
                }
                match mode {
                    ApprovalMode::Run => {
                        return ApprovalDecision::Deny(Some(format!(
                            "pass --allow-tool {}:{}",
                            resolved.account_name,
                            resolved.tool_name,
                        )));
                    }
                    ApprovalMode::Chat => {
                        let mut stderr = io::stderr().lock();
                        let stdin = io::stdin();
                        let mut reader = stdin.lock();
                        let mut input = String::new();
                        loop {
                            let _ = write!(
                                stderr,
                                "\nAllow {}: {}? [y]es once / [n]o / [a]lways for this tool: ",
                                resolved.plugin_label, resolved.tool_title
                            );
                            let _ = stderr.flush();

                            input.clear();
                            match reader.read_line(&mut input) {
                                Ok(0) => {
                                    let _ = writeln!(stderr);
                                    return ApprovalDecision::Deny(Some("no response".to_string()));
                                }
                                Ok(_) => match input.trim().to_ascii_lowercase().as_str() {
                                    "y" | "yes" => return ApprovalDecision::Allow,
                                    "a" | "always" => {
                                        if let Err(err) = bridge.allow_tool_always(
                                            &resolved.account_id,
                                            &resolved.tool_name,
                                        ) {
                                            let _ = writeln!(
                                                stderr,
                                                "Could not save choice ({err}); allowing once."
                                            );
                                        }
                                        return ApprovalDecision::Allow;
                                    }
                                    "n" | "no" | "" => return ApprovalDecision::Deny(None),
                                    _ => {
                                        let _ = writeln!(
                                            stderr,
                                            "Please answer y (yes once), n (no), or a (always for this tool)."
                                        );
                                    }
                                },
                                Err(_) => {
                                    return ApprovalDecision::Deny(Some(
                                        "could not read answer".to_string(),
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }

        if matches!(allow, Some(AllowArg::All)) {
            return ApprovalDecision::Allow;
        }
        if matches!(allow, Some(AllowArg::Files)) && req.kind == ToolKind::FileWrite {
            return ApprovalDecision::Allow;
        }

        match req.kind {
            ToolKind::ReadOnly => return ApprovalDecision::Allow,
            ToolKind::FileWrite if always_files => return ApprovalDecision::Allow,
            ToolKind::Command if always_commands => return ApprovalDecision::Allow,
            _ => {}
        }

        if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            return ApprovalDecision::Deny(Some(
                "output is not a terminal; pass --allow files or --allow all to permit this"
                    .to_string(),
            ));
        }

        let detail = format_approval_detail(req);
        let mut stderr = io::stderr().lock();
        let stdin = io::stdin();
        let mut reader = stdin.lock();
        let mut input = String::new();

        loop {
            let _ = write!(
                stderr,
                "\nAllow {detail}? [y]es / [n]o / [a]lways for this session: "
            );
            let _ = stderr.flush();

            input.clear();
            match reader.read_line(&mut input) {
                Ok(0) => {
                    let _ = writeln!(stderr);
                    return ApprovalDecision::Deny(Some("no response".to_string()));
                }
                Ok(_) => match input.trim().to_ascii_lowercase().as_str() {
                    "y" | "yes" => return ApprovalDecision::Allow,
                    "a" | "always" => {
                        match req.kind {
                            ToolKind::FileWrite => always_files = true,
                            ToolKind::Command => always_commands = true,
                            ToolKind::ReadOnly => {}
                        }
                        return ApprovalDecision::Allow;
                    }
                    "n" | "no" | "" => return ApprovalDecision::Deny(None),
                    _ => {
                        let _ = writeln!(
                            stderr,
                            "Please answer y (yes), n (no), or a (always for this session)."
                        );
                    }
                },
                Err(_) => {
                    return ApprovalDecision::Deny(Some("could not read answer".to_string()));
                }
            }
        }
    })
}

fn format_approval_detail(req: &ApprovalRequest) -> String {
    match req.kind {
        ToolKind::FileWrite => {
            if let Some(path) = req.arguments.get("path").and_then(|v| v.as_str()) {
                match req.tool_name.as_str() {
                    "write_file" => format!("writing file '{path}'"),
                    "edit_file" => format!("editing file '{path}'"),
                    _ => format!("{} on '{path}'", req.tool_name),
                }
            } else {
                req.summary.clone()
            }
        }
        ToolKind::Command => {
            if let Some(rest) = req.summary.strip_prefix("run: ") {
                format!("running command: {rest}")
            } else if let Some(rest) = req.summary.strip_prefix("run ") {
                format!("running command {rest}")
            } else {
                format!("running command: {}", req.summary)
            }
        }
        ToolKind::ReadOnly => req.summary.clone(),
    }
}

pub(crate) fn sessions_dir() -> PathBuf {
    eva_data_dir().join("sessions")
}

fn create_new_session(
    dir: &Path,
    workspace: &Workspace,
    encoded_model: &str,
) -> Result<Session, String> {
    let ws_str = workspace.root().to_string_lossy().into_owned();

    let now = now_ms();
    let pid = std::process::id();
    let mut attempt = 0u32;
    loop {
        let id = if attempt == 0 {
            format!("session-{now}-{pid}")
        } else {
            format!("session-{now}-{pid}-{attempt}")
        };
        match Session::create_with_metadata(dir, &id, &ws_str, encoded_model) {
            Ok(session) => return Ok(session),
            Err(_) if attempt < 16 => {
                attempt += 1;
            }
            Err(err) => return Err(err.to_string()),
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_finished_messages_read_naturally() {
        assert_eq!(
            format_turn_finished(&StopReason::Completed, 1),
            "Done in 1 step."
        );
        assert_eq!(
            format_turn_finished(&StopReason::Completed, 7),
            "Done in 7 steps."
        );
        assert_eq!(
            format_turn_finished(&StopReason::MaxSteps, 20),
            "Stopped at the step limit after 20 steps."
        );
        assert_eq!(
            format_turn_finished(&StopReason::Cancelled, 3),
            "Stopped by you."
        );
        assert_eq!(
            format_turn_finished(&StopReason::LengthLimit, 1),
            "Stopped at the output length limit after 1 step."
        );
    }

    #[test]
    fn no_server_message_is_one_sentence_with_start_and_flag_hint() {
        assert!(NO_SERVER_FOUND_MSG.contains("--server"));
        assert!(NO_SERVER_FOUND_MSG.to_ascii_lowercase().contains("start"));
        // One sentence: ends with a period and has no sentence-splitting ". " inside.
        assert!(NO_SERVER_FOUND_MSG.ends_with('.'));
        assert!(!NO_SERVER_FOUND_MSG.contains(". "));
    }

    #[test]
    fn format_tool_started_prints_verb_once_across_tools_and_cases() {
        // read_file
        assert_eq!(
            format_tool_started("read_file", "Reading notes.txt"),
            "Reading notes.txt"
        );
        assert_eq!(
            format_tool_started("read_file", "reading notes.txt"),
            "Reading notes.txt"
        );
        assert_eq!(
            format_tool_started("read_file", "READ notes.txt"),
            "Reading notes.txt"
        );
        assert_eq!(
            format_tool_started("read_file", "readme.md"),
            "Reading readme.md"
        );

        // write_file
        assert_eq!(
            format_tool_started("write_file", "Writing out.txt"),
            "Writing out.txt"
        );
        assert_eq!(
            format_tool_started("write_file", "writing out.txt"),
            "Writing out.txt"
        );
        assert_eq!(
            format_tool_started("write_file", "write out.txt"),
            "Writing out.txt"
        );

        // run_command
        assert_eq!(
            format_tool_started("run_command", "Running cargo test"),
            "Running cargo test"
        );
        assert_eq!(
            format_tool_started("run_command", "running cargo test"),
            "Running cargo test"
        );
        assert_eq!(
            format_tool_started("run_command", "run: cargo test"),
            "Running cargo test"
        );

        // edit_file, list_dir, search_files, read_page, search_web
        assert_eq!(
            format_tool_started("edit_file", "EDITING src/main.rs"),
            "Editing src/main.rs"
        );
        assert_eq!(
            format_tool_started("list_dir", "Listing src"),
            "Listing src"
        );
        assert_eq!(
            format_tool_started("search_files", "searching for needle"),
            "Searching for needle"
        );
        assert_eq!(
            format_tool_started("read_page", "Reading https://example.com/docs"),
            "Reading example.com"
        );
        assert_eq!(
            format_tool_started("search_web", "Searching the web for rust docs"),
            "Searching the web for rust docs"
        );
        assert_eq!(
            format_tool_started(ASK_USER_NAME, "Asking 2 clarifying questions"),
            "Asking 2 clarifying questions"
        );
        assert_eq!(
            format_tool_started(UPDATE_TODO_NAME, "Updating task checklist"),
            "Updating task checklist"
        );
    }

    #[test]
    fn format_todo_lines_renders_counts_and_statuses() {
        let style = Style { color: false };
        let empty = format_todo_lines(&[], &style);
        assert_eq!(empty, vec!["Tasks cleared."]);

        let items = vec![
            TodoItem {
                id: "1".into(),
                title: "Read AGENTS.md".into(),
                status: TodoStatus::Done,
            },
            TodoItem {
                id: "2".into(),
                title: "Wire CLI commands".into(),
                status: TodoStatus::InProgress,
            },
            TodoItem {
                id: "3".into(),
                title: "Run tests".into(),
                status: TodoStatus::Pending,
            },
            TodoItem {
                id: "4".into(),
                title: "Skip legacy path".into(),
                status: TodoStatus::Skipped,
            },
        ];
        let lines = format_todo_lines(&items, &style);
        assert_eq!(lines[0], "Tasks (1/4):");
        assert_eq!(lines[1], "  [x] Read AGENTS.md");
        assert_eq!(lines[2], "  [>] Wire CLI commands");
        assert_eq!(lines[3], "  [ ] Run tests");
        assert_eq!(lines[4], "  [-] Skip legacy path");
    }

    #[test]
    fn prompt_question_batch_handles_recommended_multi_select_custom_and_cancel() {
        use eva_harness::{QuestionItem, QuestionOption};
        use std::io::Cursor;

        let batch = QuestionBatch {
            id: "qb-1".into(),
            title: Some("Before we start".into()),
            intro: Some("Pick how to proceed.".into()),
            questions: vec![
                QuestionItem {
                    id: "scope".into(),
                    header: Some("Scope".into()),
                    prompt: "Which target should we update?".into(),
                    options: vec![
                        QuestionOption {
                            id: "cli".into(),
                            label: "CLI only".into(),
                            description: Some("Keep changes in eva-cli".into()),
                            recommended: true,
                        },
                        QuestionOption {
                            id: "all".into(),
                            label: "All crates".into(),
                            description: None,
                            recommended: false,
                        },
                    ],
                    multi_select: false,
                    allow_other: true,
                    placeholder: None,
                },
                QuestionItem {
                    id: "checks".into(),
                    header: Some("Checks".into()),
                    prompt: "Which checks should run?".into(),
                    options: vec![
                        QuestionOption {
                            id: "unit".into(),
                            label: "Unit tests".into(),
                            description: None,
                            recommended: true,
                        },
                        QuestionOption {
                            id: "clippy".into(),
                            label: "Clippy".into(),
                            description: None,
                            recommended: false,
                        },
                    ],
                    multi_select: true,
                    allow_other: true,
                    placeholder: None,
                },
                QuestionItem {
                    id: "note".into(),
                    header: None,
                    prompt: "Any extra note?".into(),
                    options: Vec::new(),
                    multi_select: false,
                    allow_other: true,
                    placeholder: Some("Optional".into()),
                },
            ],
        };

        // Enter (accepts recommended "cli"), "1,2" (selects both), "keep output concise"
        let mut reader = Cursor::new(b"\n1,2\nkeep output concise\n".as_slice());
        let mut writer = Vec::new();
        let resp = prompt_question_batch(&batch, &mut reader, &mut writer).expect("prompt ok");
        assert!(!resp.cancelled);
        assert_eq!(resp.batch_id, "qb-1");
        assert_eq!(resp.answers.len(), 3);
        assert_eq!(resp.answers[0].selected, vec!["cli"]);
        assert_eq!(resp.answers[1].selected, vec!["unit", "clippy"]);
        assert_eq!(
            resp.answers[2].custom_text.as_deref(),
            Some("keep output concise")
        );

        // Cancel with /cancel
        let mut reader_cancel = Cursor::new(b"/cancel\n".as_slice());
        let mut writer_cancel = Vec::new();
        let resp_cancel =
            prompt_question_batch(&batch, &mut reader_cancel, &mut writer_cancel).expect("cancel");
        assert!(resp_cancel.cancelled);
        assert!(resp_cancel.answers.is_empty());
    }
}
