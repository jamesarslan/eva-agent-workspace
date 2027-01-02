//! Eva Orchestrator Engine (v0.3):
//! - Injects compact Tier 1 `<memory>` YAML (<= 500 tokens) + top FTS5 Tier 3 archive hits
//! - Keeps working memory razor-thin (last 6 turns)
//! - Supports structured delta memory patching (`patch_memory`), Forge handoffs, Spaces & drafts
//! - Default chat compaction runs only when requested.


#[path = "eva_actions.rs"]
pub(crate) mod eva_actions;
use std::fs;
use std::path::Path;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::{expand_tilde, EvaConfig};
use crate::config::WorkbenchPluginConfig;
use crate::db::{ApprovalCard, ChatMessage, DotProfile, EvaDb};
use crate::omp_subagent::{
    classify_live_request, disabled_servers_note, live_tool_targets, mail_servers, mcp_availability, needs_live_omp_tools,
    run_omp_readonly_subagent_with_policy, run_parallel_mcp_brief_detailed, run_parallel_sources_cancellable, single_source_prompt, skip_reason,
    source_prompt, LiveRequest, LiveSource, McpAvailability, SourceJob, SourceTask, ToolLanePolicy, FAST_SOURCE_TIMEOUT_SECS,
    INSTRUCTION_SCAN_CHARS, PARALLEL_PARTIAL_DEADLINE_SECS, PARALLEL_SOURCE_TIMEOUT_SECS, SINGLE_LANE_TIMEOUT_SECS,
};
use crate::harness_chat::next_step;
use crate::policy::CapabilityLevel;
#[cfg(test)]
use crate::policy::ActionKind;
use crate::router::{
    chat_with_lanes_detailed, log_empty_answer, no_progress, probe_all_for_config,
    probe_vertex_for_config, purpose_for_dot, EmptyAnswerCause, ModelPurpose, Progress,
    DEFAULT_MAX_OUTPUT_TOKENS, EMPTY_ANSWER_FALLBACK_TEXT, MODEL_LOADING_NOTICE_TEXT,
};
use crate::wb_plugin;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiscoveredSkill {
    pub name: String,
    pub path: String,
    pub preview: String,
}

pub fn discover_skills(dirs: &[String]) -> Vec<DiscoveredSkill> {
    let mut out = Vec::new();
    for raw in dirs {
        let dir = expand_tilde(raw);
        if !dir.is_dir() {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let p = entry.path();
            let skill_md = if p.is_dir() {
                p.join("SKILL.md")
            } else if p.extension().and_then(|e| e.to_str()) == Some("md") {
                p.clone()
            } else {
                continue;
            };
            if !skill_md.is_file() {
                continue;
            }
            let name = p
                .file_stem()
                .or_else(|| p.file_name())
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "skill".into());
            let preview = fs::read_to_string(&skill_md)
                .ok()
                .map(|t| t.lines().take(5).collect::<Vec<_>>().join(" ").chars().take(180).collect::<String>())
                .unwrap_or_default();
            if !out.iter().any(|s: &DiscoveredSkill| s.name == name) {
                out.push(DiscoveredSkill {
                    name,
                    path: skill_md.to_string_lossy().to_string(),
                    preview,
                });
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn extract_eva_actions(text: &str) -> Vec<Value> {
    let mut actions = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("```eva_action") {
        let after = &rest[start + "```eva_action".len()..];
        let Some(end) = after.find("```") else { break };
        let block = after[..end].trim();
        if let Ok(v) = serde_json::from_str::<Value>(block) {
            actions.push(v);
        }
        rest = &after[end + 3..];
    }
    actions
}

#[allow(dead_code)] // pre-v0.9.0 entry point; Telegram now runs turns through `activity::run_turn_recorded`
pub fn run_dot_turn(
    cfg: &EvaConfig,
    db: &EvaDb,
    dot_id: &str,
    actor: &str,
    user_text: &str,
) -> Result<(ChatMessage, bool), String> {
    run_dot_turn_in_thread(cfg, db, dot_id, "", actor, user_text)
}

#[allow(dead_code)] // pre-v0.9.0 entry point; HTTP chat now runs turns through `activity::run_turn_recorded`
pub fn run_dot_turn_in_thread(
    cfg: &EvaConfig,
    db: &EvaDb,
    dot_id: &str,
    thread_id: &str,
    actor: &str,
    user_text: &str,
) -> Result<(ChatMessage, bool), String> {
    run_dot_turn_with_progress(cfg, db, dot_id, thread_id, actor, user_text, &no_progress)
}

/// [`run_dot_turn_in_thread`] reporting real turn stages (tool lane, router hops, actions, save)
/// to `progress` — used by the SSE `/chat/stream` endpoint (v0.8.0).
pub fn run_dot_turn_with_progress(
    cfg: &EvaConfig,
    db: &EvaDb,
    dot_id: &str,
    thread_id: &str,
    actor: &str,
    user_text: &str,
    progress: Progress,
) -> Result<(ChatMessage, bool), String> {
    static NOT_CANCELLED: AtomicBool = AtomicBool::new(false);
    run_dot_turn_cancellable(cfg, db, dot_id, thread_id, actor, user_text, progress, &NOT_CANCELLED)
}

/// Short instruction appended to the chat system prompt so replies stay in plain language.
pub const PLAIN_LANGUAGE_INSTRUCTION: &str =
    "Answer in plain language. Do not mention model lanes, tiers, or internal tool names, and say honestly when you could not do something.";

/// Note shown when the read-only backup model answered a turn.
pub fn backup_model_readonly_note(label: &str) -> String {
    let trimmed = label.trim();
    let model_ref = if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("Backup model on this computer") {
        "the backup model on this computer".to_string()
    } else {
        trimmed.to_string()
    };
    format!(
        "This answer came from {model_ref}. It can look things up but cannot start work or send anything, so those steps wait for you."
    )
}

#[allow(unused_imports)]
pub use eva_actions::{
    annotated_draft_body, memory_updated_note, policy_blocked_handoff_note, queued_draft_note,
    space_page_saved_note, BACKUP_MODEL_HANDOFF_BLOCKED_NOTE,
};

/// Progress line emitted when live tools could not be reached.
pub const LIVE_TOOLS_UNAVAILABLE_PROGRESS: &str = "Could not reach live tools — answering without them";
/// Progress line emitted when starting a coding task in Workbench.
pub const STARTING_CODING_TASK_PROGRESS: &str = "Starting the coding task…";
/// Progress line emitted while checking a queued draft.
pub const CHECKING_DRAFT_PROGRESS: &str = "Checking the draft before queueing it for review…";

/// Error of a turn stopped through its cancel flag (Telegram `/stop`, v0.9.0).
pub const STOPPED_ERR: &str = "Stopped before the answer was ready.";

/// [`run_dot_turn_with_progress`] that stops once `cancel` is raised: a running `omp` tool lane is
/// torn down within ~100 ms; a model call already in flight is awaited and its answer discarded.
/// Nothing is saved for a stopped turn (beyond the owner's message) and it returns [`STOPPED_ERR`].
#[allow(clippy::too_many_arguments)]
pub fn run_dot_turn_cancellable(
    cfg: &EvaConfig,
    db: &EvaDb,
    dot_id: &str,
    thread_id: &str,
    actor: &str,
    user_text: &str,
    progress: Progress,
    cancel: &AtomicBool,
) -> Result<(ChatMessage, bool), String> {
    run_dot_turn_streaming(
        cfg,
        db,
        dot_id,
        thread_id,
        "",
        actor,
        user_text,
        progress,
        &crate::harness_chat::no_delta,
        cancel,
    )
}

/// Options for running the classic chat engine directly as a single fallback or CLI-lane handoff
/// from the harness engine.
pub(crate) struct ClassicFallbackOptions<'a> {
    /// True when the caller already persisted the user message in SQLite.
    pub user_message_already_saved: bool,
    /// Builds the notice attached to the saved classic reply, given the answering lane's name.
    pub make_notice: &'a dyn Fn(&str) -> crate::db::MessageNotice,
    /// When true, classic offline or empty-only results return `Err(reason)` without saving an
    /// offline assistant message so the caller can report one combined failure.
    pub fail_on_offline: bool,
    /// Lanes that already kept this question waiting until their time limit.
    pub skip_lanes: &'a [String],
    /// What is left of the turn's time limit. Every lane that is tried now shares it.
    pub time_left: Option<std::time::Duration>,
    /// Observed plain failure reasons per lane when `fail_on_offline` is true.
    pub lane_problems: Option<&'a std::cell::RefCell<std::collections::BTreeMap<String, String>>>,
}

/// Runs the classic chat engine directly (never recursing into the harness engine).
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_classic_fallback_turn(
    cfg: &EvaConfig,
    db: &EvaDb,
    dot: &crate::db::DotProfile,
    dot_id: &str,
    thread_id: &str,
    actor: &str,
    user_text: &str,
    progress: Progress,
    cancel: &AtomicBool,
    opts: ClassicFallbackOptions<'_>,
) -> Result<(ChatMessage, bool), String> {
    run_classic_turn_inner(cfg, db, dot, dot_id, thread_id, actor, user_text, progress, cancel, Some(opts))
}

/// Per-turn options forwarded from HTTP chat handlers (`chat_engine`, `chat_mode`, `QuestionBroker`, MCP details).
#[derive(Clone, Default)]
pub struct TurnRunOptions {
    pub(crate) desktop: Option<crate::local::plugin_desktop::chat::Turn>,
    /// Optional optimistic concurrency check for a reviewed retry or handoff.
    pub latest_message_id: Option<i64>,
    pub(crate) route: Option<crate::chat_route::Route>,
    pub chat_engine: Option<crate::config::ChatEngine>,
    pub chat_mode: Option<String>,
    pub chat_model: Option<String>,
    pub questions: Option<std::sync::Arc<crate::questions_api::QuestionBroker>>,
    pub(crate) work_sessions: Option<std::sync::Arc<crate::work_sessions::WorkSessionManager>>,
    pub local_mcp_url: Option<String>,
    pub api_bearer: Option<std::sync::Arc<str>>,
}

/// [`run_dot_turn_cancellable`] with an additional streaming text delta callback for SSE clients.
#[allow(clippy::too_many_arguments)]
pub fn run_dot_turn_streaming(
    cfg: &EvaConfig,
    db: &EvaDb,
    dot_id: &str,
    thread_id: &str,
    turn_id: &str,
    actor: &str,
    user_text: &str,
    progress: Progress,
    on_delta: crate::harness_chat::DeltaSink<'_>,
    cancel: &AtomicBool,
) -> Result<(ChatMessage, bool), String> {
    run_dot_turn_with_options(
        cfg,
        db,
        dot_id,
        thread_id,
        turn_id,
        actor,
        user_text,
        progress,
        on_delta,
        cancel,
        TurnRunOptions::default(),
        None,
    )
}

/// [`run_dot_turn_streaming`] honoring optional per-turn `chat_engine`, `chat_mode`, and interactive
/// [`crate::questions_api::QuestionBroker`].
#[allow(clippy::too_many_arguments)]
pub fn run_dot_turn_with_options(
    cfg: &EvaConfig,
    db: &EvaDb,
    dot_id: &str,
    thread_id: &str,
    turn_id: &str,
    actor: &str,
    user_text: &str,
    progress: Progress,
    on_delta: crate::harness_chat::DeltaSink<'_>,
    cancel: &AtomicBool,
    opts: TurnRunOptions,
    recorder: Option<&crate::activity::TurnRecorder>,
) -> Result<(ChatMessage, bool), String> {
    let Some(mut dot) = db.get_dot(dot_id)? else {
        return Err(format!("Dot `{dot_id}` not found"));
    };
    let engine = opts.chat_engine.unwrap_or_else(|| cfg.chat_engine_for(dot_id));
    if let Some(prefs)=&db.agent{
        if prefs.archived || !dot.enabled {return Err("Restore this agent first.".into());}
        dot.instructions=prefs.prompt(&dot.instructions);
        let hub = engine == crate::config::ChatEngine::Harness && crate::agent_spaces::recall::reviewed_hub(db);
        if (db.direct_chat || hub) && crate::memory::memory_owner(cfg, actor)
            && !opts.route.as_ref().is_some_and(|r| r.messenger()) && !db.open_in_messenger(thread_id)
        {
            dot.instructions.push_str(&crate::agent_spaces::notes::for_chat(db,dot_id)?);
        }
    }
    if let Some(route) = opts.route.as_ref().filter(|r| r.messenger()) {
        return crate::channels::text_turn(
            cfg, db, &dot, thread_id, user_text, engine, route, progress, cancel,
        );
    }
    // Eva Native adds the files itself, next to the images. Other engines read them as text.
    let with_files = (engine != crate::config::ChatEngine::Harness)
        .then(|| db.text_with_all_files(&db.text_with_mentions(thread_id, user_text), &db.turn_files()));
    let user_text = with_files.as_deref().unwrap_or(user_text);
    match engine {
        crate::config::ChatEngine::Harness => crate::harness_chat::run_harness_turn_with_extras(
            cfg,
            db,
            &dot,
            dot_id,
            thread_id,
            turn_id,
            actor,
            user_text,
            progress,
            on_delta,
            cancel,
            crate::harness_chat::HarnessTurnExtras {
                recorder,
                chat_mode: opts.chat_mode,
                chat_model: opts.chat_model,
                editing_project: opts.route.as_ref().and_then(crate::chat_route::Route::editing_project).map(str::to_owned),
                questions: opts.questions,
                work_sessions: opts.work_sessions,
                desktop: opts.desktop,
            },
        ),
        crate::config::ChatEngine::Freehand => crate::freehand_chat::run_freehand_turn(
            cfg,
            db,
            &dot,
            dot_id,
            thread_id,
            turn_id,
            actor,
            user_text,
            progress,
            on_delta,
            cancel,
            crate::freehand_chat::FreehandTurnContext {
                selected: opts.route.and_then(|route| route.selected),
                chat_mode: opts.chat_mode,
                local_mcp_url: opts.local_mcp_url,
                api_bearer: opts.api_bearer,
                questions: opts.questions,
            },
        ),
        crate::config::ChatEngine::Omp
        | crate::config::ChatEngine::Pi
        | crate::config::ChatEngine::Claude
        | crate::config::ChatEngine::Codex
        | crate::config::ChatEngine::Agy
        | crate::config::ChatEngine::Acp(_) => {
            let cli_kind = crate::agent_cli_chat::CliAgentKind::from_chat_engine(engine)
                .ok_or_else(|| format!("Unsupported CLI chat engine `{}`.", engine.as_str()))?;
            crate::agent_cli_chat::run_agent_cli_turn(
                cfg,
                db,
                &dot,
                dot_id,
                thread_id,
                actor,
                user_text,
                cli_kind,
                progress,
                on_delta,
                cancel,
                crate::agent_cli_chat::AgentCliTurnContext {
                    turn_id: turn_id.to_string(),
                    selected: opts.route.and_then(|route| route.selected),
                    chat_mode: opts.chat_mode,
                    chat_model: opts.chat_model,
                    local_mcp_url: opts.local_mcp_url,
                    questions: opts.questions,
                },
            )
        }
        crate::config::ChatEngine::Classic => {
            // The classic engine has no file tools, so a chat in a project answers as before; but when
            // the project's folder is gone it says so instead of answering as if nothing were wrong.
            crate::projects::project_for_turn(db, thread_id)?;
            run_classic_turn_inner(cfg, db, &dot, dot_id, thread_id, actor, user_text, progress, cancel, None)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_classic_turn_inner(
    cfg: &EvaConfig,
    db: &EvaDb,
    dot: &crate::db::DotProfile,
    dot_id: &str,
    thread_id: &str,
    actor: &str,
    user_text: &str,
    progress: Progress,
    cancel: &AtomicBool,
    fallback: Option<ClassicFallbackOptions<'_>>,
) -> Result<(ChatMessage, bool), String> {
    let stopped = || cancel.load(Ordering::Relaxed);
    progress("context", &format!("Loading {} memory & thread history", dot.name), None);
    let cap = CapabilityLevel::from_str_lossy(&dot.capability);

    // Tier 1 Working Memory: keep only the last 6 messages in THIS thread to stay compact!
    let already_saved = fallback.as_ref().is_some_and(|o| o.user_message_already_saved);
    let history_rows = db.turn_history(dot_id, thread_id, user_text, 6, already_saved)?;
    let history = EvaDb::history_for_model(&history_rows);
    // Tier 2 Compact Core State YAML (strictly <= 500 tokens)
    let core_memory_yaml = db.chat_core_context(cfg, actor, thread_id, user_text);

    // Live Tool Lane: explicit `/omp ...` OR queries asking about Slack/Gmail/Gleap/AWS/inbox
    // route cleanly through headless `omp` with all 7 live MCPs!
    // Scout/Sentinel/Dispatch use `gemini-4-hydrogen` fast tool lane; Eva/Forge use full `gemini-4-neon` + Hydrogen smol tools!
    let purpose = purpose_for_dot(dot_id);
    let fast_tool = matches!(purpose, ModelPurpose::FastTool);
    let explicit_omp = user_text.strip_prefix("/omp ").map(str::trim);
    let keeps_to_itself = !crate::agent_spaces::may_ask_others(db.agent.as_ref());
    // A question about mail or tickets goes to another agent only when none was chosen to answer.
    let own_model = explicit_omp.is_none() && crate::agent_spaces::routes::own(cfg, db, db.agent.as_ref()).is_some();
    let live = classify_live_request(user_text);
    let lane = match chat_lane(user_text) {
        _ if keeps_to_itself || own_model => ChatLane::Plain,
        ChatLane::FastSource(_) if !cfg.server.fast_single_source => ChatLane::Single,
        lane => lane,
    };
    if lane == ChatLane::Parallel {
        // Multi-source / brief requests: one fast sub-agent per requested source, then one synthesis.
        let policy = ToolLanePolicy::parallel_source(PARALLEL_SOURCE_TIMEOUT_SECS);
        let mcp = mcp_availability();
        let deadline = Some(Duration::from_secs(PARALLEL_PARTIAL_DEADLINE_SECS));
        if let Some(done) = run_parallel_brief_turn(
            cfg, db, &dot, dot_id, thread_id, actor, user_text, &live, &core_memory_yaml, purpose, &mcp, policy, deadline, progress, cancel,
        ) {
            return done;
        }
        if stopped() {
            return Err(STOPPED_ERR.into());
        }
        db.append_audit(actor, "omp_subagent_fallback", &format!("dot={dot_id} err=parallel brief: no source could be checked"));
        progress("failover", LIVE_TOOLS_UNAVAILABLE_PROGRESS, None);
    }
    // Workbench is local data: attach a live snapshot whenever the message asks about it.
    let wb_block = if lane == ChatLane::Parallel { String::new() } else { workbench_prompt_block(cfg, db, user_text, progress) };
    if matches!(lane, ChatLane::Single | ChatLane::FastSource(_)) {
        let q = explicit_omp.unwrap_or(user_text);
        let mcp = mcp_availability();
        let (skips, nothing_reachable) = unreachable_sources(&live, &mcp);
        for text in &skips {
            progress("source", text, None);
        }
        if nothing_reachable && explicit_omp.is_none() {
            // Every source asked about is switched off in omp's mcp.json: say so instead of
            // spending a sub-agent run (and minutes) looking for it.
            let text = not_connected_reply(&live, &mcp);
            progress("saving", "Saving reply…", Some(NOT_CONNECTED_MODEL));
            let saved = db.append_message_in_thread(dot_id, thread_id, "assistant", NOT_CONNECTED_MODEL, &text)?;
            db.append_audit(actor, "omp_not_connected", &format!("dot={dot_id} thread={thread_id} disabled={:?}", mcp.disabled()));
            return Ok((saved, false));
        }
        if let ChatLane::FastSource(src) = lane {
            // v0.9.0: one read-only source -> the fast per-source agent, answering directly (no synthesis step).
            match run_fast_source_turn(cfg, db, dot_id, thread_id, actor, user_text, &live, src, &core_memory_yaml, &mcp, &wb_block, progress, cancel) {
                Ok(done) => return Ok(done),
                Err(e) => {
                    if stopped() {
                        return Err(STOPPED_ERR.into());
                    }
                    db.append_audit(actor, "omp_subagent_fallback", &format!("dot={dot_id} lane=fast-source err={e}"));
                    progress("failover", LIVE_TOOLS_UNAVAILABLE_PROGRESS, None);
                }
            }
        } else {
            progress("tools", &format!("Checking {} via MCP…", live_tool_targets(q)), None);
            let q_full = format!("{q}{}{wb_block}\n{}", disabled_servers_note(&mcp), crate::connectors::SIGN_IN_INSTRUCTION);
            let policy = ToolLanePolicy::single_lane(SINGLE_LANE_TIMEOUT_SECS);
            let t0 = Instant::now();
            match run_omp_readonly_subagent_with_policy(cfg, &core_memory_yaml, &q_full, fast_tool, policy, progress, cancel) {
                Ok((mdl, ans)) => {
                    if stopped() {
                        return Err(STOPPED_ERR.into());
                    }
                    // v0.9.1: a sign-in refusal the agent reported feeds the connector registry.
                    let (clean, signin) = crate::connectors::take_sign_in_markers(&ans);
                    for srv in &signin {
                        crate::connectors::observe_use(srv, crate::connectors::UseObservation::SignInRequired);
                    }
                    let mut ans = if signin.is_empty() {
                        ans
                    } else {
                        let names: Vec<String> = signin.iter().map(|s| crate::connectors::display_name(s)).collect();
                        let note = format!("_{} needs you to sign in again on the server, so it could not be read._", crate::activity::join_names(&names));
                        if clean.is_empty() { note } else { format!("{clean}\n\n{note}") }
                    };
                    let mut sub_notices = Vec::new();
                    if eva_router::strip_thinking(&ans).trim().is_empty() {
                        let cause = if !ans.trim().is_empty() {
                            EmptyAnswerCause::ThinkingOnly
                        } else {
                            EmptyAnswerCause::ToolOnlyLastStep
                        };
                        ans = EMPTY_ANSWER_FALLBACK_TEXT.to_string();
                        sub_notices.push(crate::db::MessageNotice::new("empty_answer", cause.notice_text()));
                        log_empty_answer(dot_id, &mdl, cause, t0.elapsed().as_millis() as u64, None);
                    }
                    if let Some(fb) = &fallback {
                        sub_notices.push((fb.make_notice)(&mdl));
                    }
                    progress("saving", "Saving reply…", Some(&mdl));
                    let saved = db.append_message_with_notices(dot_id, thread_id, "assistant", &mdl, &ans, &sub_notices)?;
                    db.append_audit(actor, "omp_live_subagent", &format!("dot={dot_id} thread={thread_id} model={mdl}"));
                    return Ok((saved, false));
                }
                Err(e) => {
                    if stopped() {
                        return Err(STOPPED_ERR.into());
                    }
                    db.append_audit(actor, "omp_subagent_fallback", &format!("dot={dot_id} err={e}"));
                    progress("failover", LIVE_TOOLS_UNAVAILABLE_PROGRESS, None);
                }
            }
        }
    }
    if stopped() {
        return Err(STOPPED_ERR.into());
    }

    // Tier 3 Targeted FTS5 Episodic Recall (top 3 relevant memories for THIS turn only)
    let recalled = db.chat_archive(dot_id, thread_id, user_text);
    let recall_block = if recalled.is_empty() {
        String::new()
    } else {
        let lines: Vec<String> = recalled
            .iter()
            .map(|r| format!("- [{} | {}] {}", r.source, r.topic, r.summary.chars().take(260).collect::<String>()))
            .collect();
        format!("\n<recalled_archive>\n{}\n</recalled_archive>", lines.join("\n"))
    };

    // v0.9.4: the delegate_forge line is a short catalog (workflows, installed profiles, default
    // repo, current run route) instead of a hard-coded example. The route shown is the stored/config
    // policy, tightened to Antigravity only when the owner's own message asks for it.
    let bin_env = crate::route::BinEnv::from_process();
    let tool_instructions = if dot_id == "eva" || cap == CapabilityLevel::Orchestrator {
        let installed = crate::route::Installed::probe(&bin_env);
        let policy = crate::route::launch_policy(cfg, db, Some(user_text));
        format!(
            "\n\nOptional fenced action blocks (emit ONLY when warranted):\n{}\n\
             - Delta-update core memory (telegraphic, overwrites key): ```eva_action\n{{\"action\":\"patch_memory\",\"key\":\"project.x\",\"value\":\"...\",\"category\":\"project\"}}\n```\n\
             - Queue human-approval draft (NEVER send directly): ```eva_action\n{{\"action\":\"queue_draft\",\"title\":\"...\",\"body\":\"...\"}}\n```",
            crate::route::prompt_catalog(&crate::route::effective_workbench(cfg, db), policy, &installed)
        )
    } else {
        String::new()
    };

    let sys_prompt = format!(
        "You are {} ({}). Capability: {}.\n{}\n{}{}\n\n{}{}{}",
        dot.name, dot.role, dot.capability, dot.instructions, PLAIN_LANGUAGE_INSTRUCTION, tool_instructions, core_memory_yaml, recall_block, wb_block
    );

    let mut lanes = crate::agent_spaces::routes::without_chat(cfg, db, db.agent.as_ref().filter(|_| db.chat_bridge().is_none()))?;
    crate::agent_profiles::lent::check_accounts(db, &mut lanes)?;
    if keeps_to_itself {
        lanes.retain(|lane| !matches!(lane.kind, eva_router::LaneKind::Cli { .. }));
        if lanes.is_empty() {
            return Err(OWN_TOOLS_ONLY.into());
        }
    }
    if let Some(opts) = &fallback {
        lanes.retain(|l| !opts.skip_lanes.contains(&l.id));
    }
    let turn_started = Instant::now();
    let until = fallback.as_ref().and_then(|o| o.time_left).map(|left| turn_started + left);
    let detailed = chat_with_lanes_detailed(&lanes, &dot.name, purpose, &sys_prompt, &history, user_text, progress, DEFAULT_MAX_OUTPUT_TOKENS, until);
    if stopped() {
        // The answer arrived after the owner stopped the turn: discard it, run no actions.
        return Err(STOPPED_ERR.into());
    }
    let mut reply = detailed.reply;
    let mut notices = Vec::new();
    if detailed.waited_for_loading {
        notices.push(crate::db::MessageNotice::new("model_loading", MODEL_LOADING_NOTICE_TEXT));
    }
    let fail_on_offline = fallback.as_ref().is_some_and(|o| o.fail_on_offline);
    if reply.tier_used == "offline" {
        if fail_on_offline {
            if let Some(out) = fallback.as_ref().and_then(|o| o.lane_problems) {
                out.borrow_mut().extend(detailed.lane_problems);
            }
            let reached = detailed.empty_attempt.is_some();
            return Err(if reached { next_step::EMPTY_ANSWER } else { next_step::NO_MODEL_ANSWERED }.into());
        }
        if let Some(attempt) = detailed.empty_attempt {
            reply.tier_used = attempt.lane_id.clone();
            reply.model_used = attempt.model_used;
            reply.content = EMPTY_ANSWER_FALLBACK_TEXT.to_string();
            notices.push(crate::db::MessageNotice::new("empty_answer", attempt.cause.notice_text()));
            log_empty_answer(dot_id, &attempt.lane_id, attempt.cause, turn_started.elapsed().as_millis() as u64, attempt.tokens);
        } else {
            reply.content = next_step::explain_older_engine(
                cfg,
                &lanes,
                purpose,
                reply.adc_needs_reauth,
                &detailed.key_problems,
                &detailed.lane_problems,
            );
            db.set_failure_notice(&reply.content);
        }
    } else if reply.content.trim().is_empty() {
        let cause = detailed
            .empty_attempt
            .as_ref()
            .map(|a| a.cause)
            .unwrap_or(EmptyAnswerCause::TimeoutOrEmpty);
        if fail_on_offline {
            return Err(next_step::EMPTY_ANSWER.into());
        }
        let tokens = detailed.empty_attempt.as_ref().and_then(|a| a.tokens);
        reply.content = EMPTY_ANSWER_FALLBACK_TEXT.to_string();
        notices.push(crate::db::MessageNotice::new("empty_answer", cause.notice_text()));
        log_empty_answer(dot_id, &reply.tier_used, cause, turn_started.elapsed().as_millis() as u64, tokens);
    }
    let final_text = reply.content.clone();
    let tier4_safe_degrade = reply.read_only;

    let actions = extract_eva_actions(&reply.content);
    if tier4_safe_degrade {
        notices.push(crate::db::MessageNotice::new(
            "backup_model",
            backup_model_readonly_note(&reply.lane_label),
        ));
    }
    for act in actions {
        match act["action"].as_str().unwrap_or("") {
            "delegate_forge" => {
                let params = eva_actions::DelegateForgeParams::from_action_value(&act);
                let out = eva_actions::delegate_forge(
                    cfg,
                    db,
                    actor,
                    cap,
                    tier4_safe_degrade,
                    &params,
                    user_text,
                    &bin_env,
                    Some((dot_id, thread_id)),
                    || progress("action", STARTING_CODING_TASK_PROGRESS, None),
                );
                if let Some(notice) = out.notice {
                    notices.push(notice);
                }
            }
            "patch_memory" => {
                let k = act["key"].as_str().unwrap_or("");
                let v = act["value"].as_str().unwrap_or("");
                let cat = act["category"].as_str().unwrap_or("fact");
                let out = eva_actions::patch_memory(db, actor, cap, k, v, cat, &eva_actions::NoteGuard::for_agent(db));
                // The answer is already written, so a refusal has to be said here.
                let refused = || crate::db::MessageNotice::new("memory_not_saved", out.message.lines().next().unwrap_or_default());
                notices.push(out.notice.clone().unwrap_or_else(refused));
            }
            "save_space" => {
                let sp = act["space"].as_str().unwrap_or("Notes");
                let title = act["title"].as_str().unwrap_or("Untitled");
                let body = act["body"].as_str().unwrap_or("");
                let out = eva_actions::save_space(db, actor, dot_id, cap, sp, title, body);
                if let Some(notice) = out.notice {
                    notices.push(notice);
                }
            }
            "queue_draft" => {
                let title = act["title"].as_str().unwrap_or("Draft awaiting approval");
                let body = act["body"].as_str().unwrap_or("");
                let out = eva_actions::queue_draft(
                    &lanes,
                    db,
                    actor,
                    dot_id,
                    cap,
                    title,
                    body,
                    user_text,
                    || progress("action", CHECKING_DRAFT_PROGRESS, None),
                );
                if let Some(notice) = out.notice {
                    notices.push(notice);
                }
            }
            _ => {}
        }
    }

    if let Some(fb) = &fallback {
        let lane_name = if !reply.lane_label.trim().is_empty() {
            reply.lane_label.as_str()
        } else {
            reply.model_used.as_str()
        };
        notices.push((fb.make_notice)(lane_name));
    }
    progress("saving", "Saving reply…", Some(&reply.model_used));
    let saved = db.append_message_with_notices(dot_id, thread_id, "assistant", &reply.model_used, &final_text, &notices)?;
    db.append_audit(actor, "chat_dot", &format!("dot={dot_id} tier={} model={}", reply.tier_used, reply.model_used));
    Ok((saved, reply.adc_needs_reauth))
}

pub fn build_morning_brief(cfg: &EvaConfig, db: &EvaDb) -> String {
    build_brief_with_options(cfg, db, true, &no_progress).0
}

pub fn build_quick_brief(cfg: &EvaConfig, db: &EvaDb) -> String {
    build_brief_with_options(cfg, db, false, &no_progress).0
}

/// v0.9.1: what the brief's live fan-out did (for the routine run record).
#[derive(Clone, Debug, Default)]
pub struct BriefStats {
    /// Tool-lane labels that answered ("Slack via omp-fast/gemini-4-hydrogen").
    pub lanes: Vec<String>,
    /// Sources a sub-agent was started for.
    pub attempted: Vec<String>,
    /// Of those, the ones that could not be checked.
    pub failed: Vec<String>,
    /// (source, plain reason) for sources not checked at all.
    pub skipped: Vec<(String, String)>,
}

impl BriefStats {
    /// "Sent to Telegram · Slack ok, Gmail failed, Gleap skipped (…)".
    pub fn summary(&self) -> String {
        let mut parts: Vec<String> = self
            .attempted
            .iter()
            .map(|a| format!("{a} {}", if self.failed.contains(a) { "failed" } else { "ok" }))
            .collect();
        parts.extend(self.skipped.iter().map(|(n, why)| format!("{n} skipped ({why})")));
        if parts.is_empty() { "Sent to Telegram".into() } else { format!("Sent to Telegram · {}", parts.join(", ")) }
    }
}

/// v0.9.1: the morning brief with progress (turn recorder) and what each source did.
pub fn build_morning_brief_recorded(cfg: &EvaConfig, db: &EvaDb, progress: Progress) -> (String, BriefStats) {
    build_brief_with_options(cfg, db, true, progress)
}

fn build_brief_with_options(cfg: &EvaConfig, db: &EvaDb, include_live_mcps: bool, progress: Progress) -> (String, BriefStats) {
    let mut stats = BriefStats::default();
    let models = probe_all_for_config(cfg);
    let adc = probe_vertex_for_config(cfg);
    let wb = wb_plugin::fetch_wb_status(&cfg.workbench);
    let approvals = db.list_approvals(20).unwrap_or_default();
    let pending: Vec<_> = approvals.iter().filter(|a| a.status == "pending").collect();
    let active_runs: Vec<_> = wb["instances"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter(|r| matches!(r["status"].as_str().unwrap_or(""), "running" | "awaiting_approval" | "needs_input" | "failed" | "blocked"))
                .take(6)
                .collect()
        })
        .unwrap_or_default();

    let mut lines = vec!["**Eva Executive Brief**".to_string(), String::new()];

    if include_live_mcps {
        let core_yaml = db.render_core_memory_yaml();
        let fan = run_parallel_mcp_brief_detailed(cfg, &core_yaml, &mcp_availability(), progress);
        for o in &fan.outcomes {
            let name = if o.name == "Mail" { "Gmail".to_string() } else { o.name.clone() };
            if o.result.is_err() {
                stats.failed.push(name.clone());
            }
            if let Some(m) = &o.model {
                stats.lanes.push(format!("{name} via {m}"));
            }
            stats.attempted.push(name);
        }
        stats.skipped = fan.skipped.clone();
        let sections = fan.sections;
        lines.push("**Slack (Last 24h):**".into());
        lines.push(sections.slack);
        lines.push(String::new());
        lines.push("**Gmail & Work Mail (Last 24h):**".into());
        lines.push(sections.mail);
        lines.push(String::new());
        lines.push("**Gleap Support:**".into());
        lines.push(sections.gleap);
        lines.push(String::new());
    }

    lines.push("**Model status:**".into());
    for m in &models {
        let icon = if m.reachable { "ONLINE" } else if m.needs_reauth { "SIGN-IN NEEDED" } else { "OFFLINE" };
        lines.push(format!("- {}: {} (`{}`)", m.label, icon, m.model));
    }
    if adc.enabled && !adc.reachable {
        lines.push(String::new());
        lines.push("**Action needed — refresh your Google Vertex sign-in:**".into());
        lines.push("`gcloud auth application-default login --no-launch-browser`".into());
    }
    lines.push(String::new());
    lines.push(format!("**Pending Approvals ({}):**", pending.len()));
    if pending.is_empty() {
        lines.push("- Inbox zero.".into());
    } else {
        for c in pending.iter().take(6) {
            let short_id = &c.id[..c.id.len().min(8)];
            lines.push(format!("- `{}` {} — `/approve {}` | `/decline {}`", short_id, c.title, short_id, short_id));
        }
    }
    lines.push(String::new());
    lines.push(format!("**Workbench Runs Requiring Attention ({}):**", active_runs.len()));
    if active_runs.is_empty() {
        lines.push("- All recent runs idle / completed.".into());
    } else {
        for r in active_runs {
            lines.push(format!(
                "- `{}` ({}) {} — {}",
                r["instance_id"].as_str().unwrap_or(""),
                r["status"].as_str().unwrap_or(""),
                r["repo"].as_str().unwrap_or(""),
                r["bubble"].as_str().unwrap_or("")
            ));
        }
    }
    let _ = Path::new(".");
    (lines.join("\n"), stats)
}

// ---------------------------------------------------------------------------------------------
// v0.8.2: chat lane selection, parallel multi-source brief, live Workbench snapshot
// ---------------------------------------------------------------------------------------------

/// Which path a chat message takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatLane {
    /// Two or more live sources (or an explicit brief): parallel per-source sub-agents + one synthesis.
    Parallel,
    /// `/omp ...`, or live tools the fast path does not cover (AWS/Calendar, writes, multi-step
    /// reasoning): the single sequential read-only sub-agent on the heavier preset (as in v0.8.1).
    Single,
    /// v0.9.0: a clearly single-source, read-only question (see [`fast_single_source`]): one fast
    /// per-source sub-agent (the parallel lane's agent, for one source) answering directly.
    FastSource(LiveSource),
    /// Plain model turn (no live MCP tools).
    Plain,
}

/// Multi-step engineering, infrastructure, DNS, or Software Factory requests should go directly
/// to Eva's orchestrator (`ChatLane::Plain`, Vertex Gemini Tier 1) so it can emit `delegate_forge`
/// instead of getting trapped in synchronous read-only Slack/AWS MCP lookups merely because the
/// prompt mentions "aws" or "slack" as providers to integrate.
pub fn is_engineering_or_factory_request(user_text: &str) -> bool {
    let low = user_text.to_lowercase();
    let factory_cues = [
        "software factory",
        "launch forge",
        "run forge",
        "delegate to forge",
        "statuspage",
        "route53",
        "dns configuration",
        "custom domain",
        "connect everything",
        "wb swarm",
        "wb new",
    ];
    factory_cues.iter().any(|cue| low.contains(cue))
}

/// Why no command-line agent answers for an agent with its own list of tools or without the internet.
pub(crate) const OWN_TOOLS_ONLY: &str = "This agent keeps to its own tools, so a command-line agent cannot answer for it. Choose a model with Eva Native tools.";

pub fn chat_lane(user_text: &str) -> ChatLane {
    if user_text.starts_with("/omp ") {
        ChatLane::Single
    } else if is_engineering_or_factory_request(user_text) {
        ChatLane::Plain
    } else if classify_live_request(user_text).wants_parallel() {
        ChatLane::Parallel
    } else if needs_live_omp_tools(user_text) {
        match fast_single_source(user_text) {
            Some(src) => ChatLane::FastSource(src),
            None => ChatLane::Single,
        }
    } else {
        ChatLane::Plain
    }
}

/// Words that make a request a write / hand-off (it keeps the heavier single lane, which can reason
/// about what to do). Matched as whole words in the instruction part.
const WRITE_WORDS: [&str; 22] = [
    "send", "post", "draft", "forward", "respond", "delete", "archive", "unsubscribe", "react", "label", "assign",
    "merge", "approve", "decline", "reject", "book", "create", "implement", "fix", "delegate", "handoff", "rsvp",
];
/// Two-word write / hand-off phrases.
const WRITE_PHRASES: [&str; 10] =
    ["reply to", "write to", "write a", "mark as", "mark them", "open a", "file a", "hand off", "kick off", "let them know"];
/// Multi-step reasoning cues: the request needs more than reading one source.
const REASONING_CUES: [&str; 18] = [
    "compare", "comparison", "analyse", "analyze", "analysis", "investigate", "root cause", "correlate", "cross-check",
    "cross check", "cross-reference", "step by step", "figure out", "debug", "plan ", "strategy", "and then", "why ",
];
/// An instruction longer than this is treated as multi-step and keeps the heavier lane.
const FAST_SOURCE_MAX_INSTRUCTION_CHARS: usize = 240;
/// A whole message longer than this (e.g. a pasted thread to look into) keeps the heavier lane.
const FAST_SOURCE_MAX_MESSAGE_CHARS: usize = 600;

/// v0.9.0 routing rule for the fast per-source lane. A message takes it when ALL hold:
/// 1. it is not `/omp ...` (an explicit request for the full tool agent);
/// 2. its instruction part names exactly ONE MCP source - Slack, Gmail (either account) or Gleap -
///    and no live server outside the fan-out (AWS, CloudWatch, ECS, Calendar) and not Workbench by
///    name (weak Workbench cues such as "staging" or "PR" only attach the local snapshot);
/// 3. it reads only: no write / hand-off verb ([`WRITE_WORDS`], [`WRITE_PHRASES`]);
/// 4. it is not multi-step reasoning: no [`REASONING_CUES`], an instruction of at most
///    [`FAST_SOURCE_MAX_INSTRUCTION_CHARS`] characters and a message of at most
///    [`FAST_SOURCE_MAX_MESSAGE_CHARS`].
///
/// Everything else that needs live tools keeps [`ChatLane::Single`].
pub fn fast_single_source(user_text: &str) -> Option<LiveSource> {
    if user_text.trim_start().starts_with('/') {
        return None;
    }
    let live = classify_live_request(user_text);
    if live.other_live || live.workbench_named {
        return None;
    }
    let mcp_sources: Vec<LiveSource> = live.sources.iter().copied().filter(|s| *s != LiveSource::Workbench).collect();
    let [src] = mcp_sources.as_slice() else { return None };
    let instruction = crate::omp_subagent::instruction_part(user_text);
    debug_assert!(FAST_SOURCE_MAX_INSTRUCTION_CHARS < INSTRUCTION_SCAN_CHARS);
    if instruction.chars().count() > FAST_SOURCE_MAX_INSTRUCTION_CHARS || user_text.trim().chars().count() > FAST_SOURCE_MAX_MESSAGE_CHARS {
        return None;
    }
    let low = format!(" {} ", instruction.to_lowercase().replace(['\u{2019}', '\u{2018}'], "'"));
    let words: Vec<&str> = low.split(|c: char| !(c.is_alphanumeric() || c == '-')).filter(|w| !w.is_empty()).collect();
    let joined = format!(" {} ", words.join(" "));
    if words.iter().any(|w| WRITE_WORDS.contains(w)) || WRITE_PHRASES.iter().any(|p| joined.contains(&format!(" {p} "))) {
        return None;
    }
    if REASONING_CUES.iter().any(|c| low.contains(c)) {
        return None;
    }
    Some(*src)
}

/// The fast lane for one read-only source: one fast `omp` sub-agent (hydrogen first, same failover
/// as a parallel source, [`FAST_SOURCE_TIMEOUT_SECS`] cap) whose answer IS the reply - no synthesis
/// call. `Err` = the source could not be checked (caller answers without live tools).
#[allow(clippy::too_many_arguments)]
fn run_fast_source_turn(
    cfg: &EvaConfig,
    db: &EvaDb,
    dot_id: &str,
    thread_id: &str,
    actor: &str,
    user_text: &str,
    live: &LiveRequest,
    src: LiveSource,
    core_memory_yaml: &str,
    mcp: &McpAvailability,
    wb_block: &str,
    progress: Progress,
    cancel: &AtomicBool,
) -> Result<(ChatMessage, bool), String> {
    let servers: Vec<&str> = match src {
        LiveSource::Mail => {
            let (servers, _second_missing) = mail_servers(mcp, live.wants_both_mail_accounts());
            servers
        }
        _ => Vec::new(),
    };
    if src == LiveSource::Mail && servers.is_empty() {
        return Err("no mail server connected".into());
    }
    let prompt = format!(
        "{}{}{wb_block}",
        single_source_prompt(src, user_text, live.window.as_deref(), &servers, &cfg.connectors.slack_channels),
        disabled_servers_note(mcp)
    );
    let task = SourceTask {
        name: src.label().to_string(),
        job: SourceJob::Omp { prompt, policy: ToolLanePolicy::parallel_source(FAST_SOURCE_TIMEOUT_SECS) },
    };
    let t0 = Instant::now();
    let outcome = run_parallel_sources_cancellable(cfg, core_memory_yaml, vec![task], None, progress, cancel)
        .into_iter()
        .next()
        .ok_or_else(|| "fast source produced no outcome".to_string())?;
    if cancel.load(Ordering::Relaxed) {
        return Err(STOPPED_ERR.into());
    }
    let mut answer = outcome.result?;
    let model_used = outcome.model.unwrap_or_else(|| "omp-fast".into());
    let mut fast_notices = Vec::new();
    if eva_router::strip_thinking(&answer).trim().is_empty() {
        let cause = if !answer.trim().is_empty() {
            EmptyAnswerCause::ThinkingOnly
        } else {
            EmptyAnswerCause::ToolOnlyLastStep
        };
        answer = EMPTY_ANSWER_FALLBACK_TEXT.to_string();
        fast_notices.push(crate::db::MessageNotice::new("empty_answer", cause.notice_text()));
        log_empty_answer(dot_id, &model_used, cause, t0.elapsed().as_millis() as u64, None);
    }
    progress("saving", "Saving reply…", Some(&model_used));
    let saved = db.append_message_with_notices(dot_id, thread_id, "assistant", &model_used, &answer, &fast_notices)?;
    db.append_audit(
        actor,
        "fast_source",
        &format!("dot={dot_id} thread={thread_id} source={} model={model_used} secs={}", src.label(), t0.elapsed().as_secs()),
    );
    Ok((saved, false))
}

/// Max characters of one source section handed to the synthesis step.
const SECTION_MAX_CHARS: usize = 1800;

const SYNTH_RULES: &str = "\
You are answering the owner's request from the LIVE SOURCE SECTIONS in the message, gathered seconds ago by parallel read-only checks.\n\
- Follow the owner's actual instruction (format, priorities, length; e.g. lead with action items when asked).\n\
- Use only facts from the sections; never invent messages, tickets or runs.\n\
- Every source marked UNAVAILABLE or NOT CONNECTED (or a note saying an account was not checked) must be named plainly as not checked — never imply it was.\n\
- Do not emit eva_action blocks; nothing is sent or changed by this answer.\n\
- Never reveal OTP codes, passwords, tokens or secrets.";

fn clip(s: &str, max: usize) -> String {
    let t = s.trim();
    if t.chars().count() <= max {
        t.to_string()
    } else {
        format!("{}…", t.chars().take(max).collect::<String>())
    }
}

/// The parallel lane for one chat turn. `None` when no requested source could be checked at all
/// (the caller then answers without live tools, as when the single lane fails).
#[allow(clippy::too_many_arguments)]
fn run_parallel_brief_turn(
    cfg: &EvaConfig,
    db: &EvaDb,
    dot: &DotProfile,
    dot_id: &str,
    thread_id: &str,
    actor: &str,
    user_text: &str,
    live: &LiveRequest,
    core_memory_yaml: &str,
    purpose: ModelPurpose,
    mcp: &McpAvailability,
    policy: ToolLanePolicy,
    partial_deadline: Option<Duration>,
    progress: Progress,
    cancel: &AtomicBool,
) -> Option<Result<(ChatMessage, bool), String>> {
    let sources = live.parallel_sources();
    let window = live.window.as_deref();
    let mut skipped: Vec<LiveSource> = Vec::new();
    // v0.9.1: the plain reason a skipped source was not checked.
    let mut skip_why: Vec<(LiveSource, String)> = Vec::new();
    let mut notes: Vec<(LiveSource, String)> = Vec::new();
    let mut tasks = Vec::new();
    let mut task_sources = Vec::new();
    for &s in &sources {
        let job = match s {
            LiveSource::Workbench => {
                let (c, d) = (cfg.clone(), db.clone());
                SourceJob::Local(Box::new(move || Ok(workbench_snapshot(&c, &d))))
            }
            LiveSource::Mail => {
                let (servers, second_missing) = mail_servers(mcp, live.wants_both_mail_accounts());
                if servers.is_empty() {
                    let (line, why) = skip_reason("Gmail", source_servers(s));
                    progress("source", &line, None);
                    skipped.push(s);
                    skip_why.push((s, why));
                    continue;
                }
                if second_missing {
                    let other = if servers[0] == "gmail" { "gmail-hosted" } else { "gmail" };
                    progress("source", &skip_reason("Second Gmail account", &[other]).0, None);
                    notes.push((
                        s,
                        format!("only `{}` was checked; the second account (`{other}`) is NOT connected on this server and was not checked", servers[0]),
                    ));
                }
                SourceJob::Omp { prompt: source_prompt(s, user_text, window, &servers, &cfg.connectors.slack_channels), policy }
            }
            LiveSource::Slack | LiveSource::Gleap => {
                let server = if s == LiveSource::Slack { "slack" } else { "gleap" };
                if !mcp.is_enabled(server) {
                    let (line, why) = skip_reason(s.label(), &[server]);
                    progress("source", &line, None);
                    skipped.push(s);
                    skip_why.push((s, why));
                    continue;
                }
                SourceJob::Omp { prompt: source_prompt(s, user_text, window, &[], &cfg.connectors.slack_channels), policy }
            }
        };
        tasks.push(SourceTask { name: s.label().to_string(), job });
        task_sources.push(s);
    }
    eprintln!(
        "parallel brief: requested={:?} running={:?} not_connected={:?} mcp_enabled={:?} mcp_disabled={:?}",
        sources,
        task_sources,
        skipped,
        mcp.enabled(),
        mcp.disabled()
    );
    if tasks.is_empty() {
        return None;
    }
    let outcomes = run_parallel_sources_cancellable(cfg, core_memory_yaml, tasks, partial_deadline, progress, cancel);
    if cancel.load(Ordering::Relaxed) || outcomes.iter().all(|o| o.result.is_err()) {
        return None;
    }

    let mut sections = Vec::new();
    let mut not_checked = Vec::new();
    for &s in &sources {
        let label = s.label();
        if skipped.contains(&s) {
            match skip_why.iter().find(|(x, _)| *x == s).map(|(_, w)| w.as_str()).filter(|w| !w.ends_with("is not connected on this server")) {
                Some(why) => sections.push(format!("### {label} — NOT CHECKED: {why}")),
                None => sections.push(format!("### {label} — NOT CONNECTED on this server (not checked)")),
            }
            not_checked.push(format!("{label}:not_connected"));
            continue;
        }
        let Some(o) = task_sources.iter().position(|t| *t == s).and_then(|i| outcomes.get(i)) else { continue };
        let took = o.elapsed.as_secs_f64().round() as u64;
        match &o.result {
            Ok(text) => {
                let note = notes.iter().find(|(n, _)| *n == s).map(|(_, n)| format!(" — {n}")).unwrap_or_default();
                sections.push(format!("### {label} — checked in {took}s{note}\n{}", clip(text, SECTION_MAX_CHARS)));
            }
            Err(e) => {
                sections.push(format!("### {label} — UNAVAILABLE after {took}s (could not be checked: {})", clip(e, 160)));
                not_checked.push(format!("{label}:unavailable"));
            }
        }
    }
    let body = sections.join("\n\n");
    let window_line = match window {
        Some(w) => format!("time window requested: {w}"),
        None => "default window: last 24h, Gleap last 48h".to_string(),
    };
    let synth_user = format!(
        "OWNER REQUEST:\n{user_text}\n\nLIVE SOURCE SECTIONS ({window_line}; gathered just now by parallel read-only checks):\n\n{body}"
    );
    let sys = format!(
        "You are {} ({}). Capability: {}.\n{}\n{}\n\n{}\n\n{SYNTH_RULES}",
        dot.name, dot.role, dot.capability, dot.instructions, PLAIN_LANGUAGE_INSTRUCTION, core_memory_yaml
    );
    // No thread history on purpose: the sections + instruction are self-contained, and an earlier
    // "not synced" answer in the thread must not leak into a brief built from fresh data.
    let lanes = cfg.answering_lanes();
    let synth_started = Instant::now();
    let detailed = chat_with_lanes_detailed(&lanes, &dot.name, purpose, &sys, &[], &synth_user, progress, DEFAULT_MAX_OUTPUT_TOKENS, None);
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let reply = detailed.reply;
    let mut synth_notices = Vec::new();
    if detailed.waited_for_loading {
        synth_notices.push(crate::db::MessageNotice::new("model_loading", MODEL_LOADING_NOTICE_TEXT));
    }
    let prefix = if not_checked.is_empty() && notes.is_empty() { "parallel-brief" } else { "parallel-brief-partial" };
    let (model_used, mut content) = if reply.tier_used == "offline" {
        if let Some(attempt) = detailed.empty_attempt {
            synth_notices.push(crate::db::MessageNotice::new("empty_answer", attempt.cause.notice_text()));
            log_empty_answer(dot_id, &attempt.lane_id, attempt.cause, synth_started.elapsed().as_millis() as u64, attempt.tokens);
            (format!("{prefix}/{}", attempt.model_used), EMPTY_ANSWER_FALLBACK_TEXT.to_string())
        } else {
            (format!("{prefix}/raw-sections"), format!("**Live sources** (synthesis model unavailable — raw sections)\n\n{body}"))
        }
    } else {
        (format!("{prefix}/{}", reply.model_used), reply.content.clone())
    };
    if content.trim().is_empty() {
        let cause = EmptyAnswerCause::TimeoutOrEmpty;
        content = EMPTY_ANSWER_FALLBACK_TEXT.to_string();
        synth_notices.push(crate::db::MessageNotice::new("empty_answer", cause.notice_text()));
        log_empty_answer(dot_id, &reply.tier_used, cause, synth_started.elapsed().as_millis() as u64, None);
    }
    progress("saving", "Saving reply…", Some(&model_used));
    let saved = match db.append_message_with_notices(dot_id, thread_id, "assistant", &model_used, &content, &synth_notices) {
        Ok(m) => m,
        Err(e) => return Some(Err(e)),
    };
    let per_source: Vec<String> = outcomes
        .iter()
        .map(|o| {
            let via = o.model.as_deref().map(|m| format!("@{m}")).unwrap_or_default();
            format!("{}:{}({}s){via}", o.name, if o.result.is_ok() { "ok" } else { "err" }, o.elapsed.as_secs_f64().round() as u64)
        })
        .chain(not_checked.iter().filter(|n| n.ends_with("not_connected")).cloned())
        .collect();
    db.append_audit(
        actor,
        "parallel_brief",
        &format!("dot={dot_id} thread={thread_id} sources=[{}] model={model_used}", per_source.join(",")),
    );
    Some(Ok((saved, reply.adc_needs_reauth)))
}

/// `model_used` of a reply that only says the requested source is switched off.
const NOT_CONNECTED_MODEL: &str = "tool-lane/not-connected";

/// The `omp` MCP server(s) behind a source, and the human name used in status lines.
fn source_servers(s: LiveSource) -> &'static [&'static str] {
    match s {
        LiveSource::Slack => &["slack"],
        LiveSource::Mail => &["gmail", "gmail-hosted"],
        LiveSource::Gleap => &["gleap"],
        LiveSource::Workbench => &[],
    }
}

/// Status lines for requested MCP sources that are switched off in omp's `mcp.json`, and whether
/// NOTHING the message asks about is reachable (every named source is an MCP source and all are
/// off, with no other live server such as AWS named).
fn unreachable_sources(live: &LiveRequest, mcp: &McpAvailability) -> (Vec<String>, bool) {
    let mut lines = Vec::new();
    let mut mcp_named = 0;
    let mut off = 0;
    for &s in &live.sources {
        match s {
            LiveSource::Workbench => {}
            LiveSource::Mail => {
                mcp_named += 1;
                let (servers, second_missing) = mail_servers(mcp, live.wants_both_mail_accounts());
                if servers.is_empty() {
                    off += 1;
                    lines.push(skip_reason("Gmail", source_servers(s)).0);
                } else if second_missing {
                    let other = if servers[0] == "gmail" { "gmail-hosted" } else { "gmail" };
                    lines.push(skip_reason("Second Gmail account", &[other]).0);
                }
            }
            LiveSource::Slack | LiveSource::Gleap => {
                mcp_named += 1;
                if !source_servers(s).iter().any(|srv| mcp.is_enabled(srv)) {
                    off += 1;
                    lines.push(skip_reason(s.label(), source_servers(s)).0);
                }
            }
        }
    }
    let nothing = mcp_named > 0 && off == mcp_named && !live.other_live && !live.wants(LiveSource::Workbench);
    (lines, nothing)
}

/// Plain reply for a question whose only sources are switched off.
fn not_connected_reply(live: &LiveRequest, mcp: &McpAvailability) -> String {
    // v0.9.1: a source the connector registry knows is broken gets its plain sentence.
    let reasons: Vec<String> = live
        .sources
        .iter()
        .filter(|s| **s != LiveSource::Workbench)
        .filter_map(|s| source_servers(*s).iter().find_map(|srv| crate::connectors::unusable_reason(srv)))
        .collect();
    if !reasons.is_empty() {
        return format!("{}, so I couldn't check it — nothing was read.", reasons.join("; "));
    }
    let names: Vec<&str> = live.sources.iter().filter(|s| **s != LiveSource::Workbench).map(|s| s.label()).collect();
    let servers: Vec<String> = live
        .sources
        .iter()
        .flat_map(|s| source_servers(*s).iter())
        .filter(|srv| !mcp.is_enabled(srv))
        .map(|srv| format!("`{srv}`"))
        .collect();
    format!(
        "{} {} not connected on this server, so I couldn't check it — nothing was read.\n\nTo use it, enable {} in omp's MCP config (`~/.omp/agent/mcp.json`) on the server and sign in.",
        crate::omp_subagent::join_names(&names),
        if names.len() == 1 { "is" } else { "are" },
        servers.join(" / ")
    )
}

/// The ONLY `wb` invocation on the chat path: the read-only status listing. Nothing here can
/// approve, reject, run or launch anything.
const WB_SNAPSHOT_ARGS: [&str; 2] = ["status", "--json"];
/// Hard limit for that call (it normally takes ~10 ms); a hung `wb` is killed, never waited on.
const WB_STATUS_TIMEOUT: Duration = Duration::from_secs(8);

/// `wb status --json` with a hard timeout. Same result shape as `wb_plugin::fetch_wb_status`
/// (`{"error": ..., "instances": []}` on failure).
fn fetch_wb_status_bounded(cfg: &WorkbenchPluginConfig, limit: Duration) -> Value {
    let fail = |e: String| serde_json::json!({ "error": e, "instances": [] });
    let mut wb_cmd = Command::new(&cfg.wb_bin);
    crate::hide_console_window(&mut wb_cmd);
    let mut child = match wb_cmd
        .args(WB_SNAPSHOT_ARGS)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return fail(format!("Failed invoking `{}`: {e}", cfg.wb_bin)),
    };
    let (tx, rx) = mpsc::channel();
    for (pipe, is_out) in [(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>), true), (child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>), false)] {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut buf = String::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_string(&mut buf);
            }
            let _ = tx.send((is_out, buf));
        });
    }
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Ok(st),
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!("`{} status --json` timed out after {}s", cfg.wb_bin, limit.as_secs_f64().round() as u64));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!("`{} status --json` wait failed: {e}", cfg.wb_bin));
            }
        }
    };
    let status = match status {
        Ok(st) => st,
        Err(e) => return fail(e),
    };
    let (mut out, mut err) = (String::new(), String::new());
    for _ in 0..2 {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok((true, b)) => out = b,
            Ok((false, b)) => err = b,
            Err(_) => break,
        }
    }
    if !status.success() {
        return fail(format!("`{} status --json` failed: {}", cfg.wb_bin, err.trim()));
    }
    serde_json::from_str::<Value>(out.trim()).unwrap_or_else(|e| fail(format!("Invalid JSON from `{}`: {e}", cfg.wb_bin)))
}

/// Max runs listed in a Workbench snapshot, and max characters of the whole snapshot.
const WB_SNAPSHOT_MAX_RUNS: usize = 8;
const WB_SNAPSHOT_MAX_APPROVALS: usize = 6;
const WB_SNAPSHOT_MAX_CHARS: usize = 2400;
/// `wb status --json` results are reused for this long (it runs in ~10 ms, this just avoids
/// shelling out twice in one turn or for back-to-back questions).
const WB_STATUS_TTL: Duration = Duration::from_secs(10);

fn wb_status_cached(cfg: &WorkbenchPluginConfig) -> Value {
    wb_status_cached_within(cfg, WB_STATUS_TTL)
}

/// The same cached `wb status --json` snapshot, reused only when it is younger than `max_age`
/// (v0.9.2: run watching asks for a fresher one than chat does; both share one cache).
pub(crate) fn wb_status_cached_within(cfg: &WorkbenchPluginConfig, max_age: Duration) -> Value {
    static CACHE: Mutex<Option<(Instant, String, Value)>> = Mutex::new(None);
    let mut guard = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((at, bin, v)) = guard.as_ref() {
        if *bin == cfg.wb_bin && at.elapsed() < max_age {
            return v.clone();
        }
    }
    let v = fetch_wb_status_bounded(cfg, WB_STATUS_TIMEOUT);
    if v.get("error").is_none() {
        *guard = Some((Instant::now(), cfg.wb_bin.clone(), v.clone()));
    }
    v
}

fn json_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn json_num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

fn age_text(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m", s / 60),
        3600..=86_399 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86_400),
    }
}

fn run_needs_attention(r: &Value) -> bool {
    let status = r["status"].as_str().unwrap_or("");
    let stage = json_text(&r["stage_label"]).to_uppercase();
    matches!(status, "running" | "queued" | "paused" | "stalled" | "awaiting_approval" | "needs_input" | "failed" | "blocked")
        || matches!(stage.as_str(), "UNVERIFIED" | "FAILED" | "BLOCKED" | "NEEDS_INPUT" | "AWAITING_APPROVAL")
}

fn count_line(counts: &std::collections::BTreeMap<String, usize>) -> String {
    if counts.is_empty() {
        return "none".into();
    }
    let mut v: Vec<_> = counts.iter().collect();
    v.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    v.iter().map(|(k, n)| format!("{k} {n}")).collect::<Vec<_>>().join(", ")
}

const NO_RUNS: &str = "- Active / unverified / failed runs: none";
const NO_CARDS: &str = "- Pending approval cards: none";

/// Compact, size-capped summary of `wb status --json` + pending approval cards (pure).
pub(crate) fn render_workbench_snapshot(wb: &Value, pending: &[&ApprovalCard], now_epoch: f64) -> String {
    let mut out = vec!["Workbench snapshot (live `wb status --json` + pending approval cards, read just now):".to_string()];
    if let Some(err) = wb.get("error").map(json_text).filter(|e| !e.is_empty()) {
        out.push(format!("- wb status unavailable: {}", clip(&err, 160)));
    }
    let runs: Vec<&Value> = wb["instances"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
    let mut by_status = std::collections::BTreeMap::new();
    let mut by_stage = std::collections::BTreeMap::new();
    for r in &runs {
        *by_status.entry(json_text(&r["status"]).to_lowercase()).or_insert(0) += 1;
        let st = json_text(&r["stage_label"]);
        if !st.is_empty() {
            *by_stage.entry(st).or_insert(0) += 1;
        }
    }
    out.push(format!("- Runs: {} total · by status: {} · by stage: {}", runs.len(), count_line(&by_status), count_line(&by_stage)));
    let mut attention: Vec<&Value> = runs.iter().copied().filter(|r| run_needs_attention(r)).collect();
    attention.sort_by(|a, b| {
        json_num(&b["updated_at"]).unwrap_or(0.0).partial_cmp(&json_num(&a["updated_at"]).unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal)
    });
    if attention.is_empty() {
        out.push(NO_RUNS.into());
    } else {
        out.push(format!("- Active / unverified / failed runs ({}):", attention.len()));
        for r in attention.iter().take(WB_SNAPSHOT_MAX_RUNS) {
            let age = json_num(&r["updated_at"]).map(|t| format!(" · updated {} ago", age_text(now_epoch - t))).unwrap_or_default();
            let bubble = clip(&json_text(&r["bubble"]), 80);
            out.push(format!(
                "  - `{}` · {} · {} · {} · stage {} · {}%{age}{}",
                json_text(&r["instance_id"]),
                json_text(&r["repo"]),
                json_text(&r["profile_id"]),
                json_text(&r["status"]),
                json_text(&r["stage_label"]),
                json_text(&r["progress_pct"]),
                if bubble.is_empty() { String::new() } else { format!(" — {bubble}") }
            ));
        }
        if attention.len() > WB_SNAPSHOT_MAX_RUNS {
            out.push(format!("  - … {} more", attention.len() - WB_SNAPSHOT_MAX_RUNS));
        }
    }
    if pending.is_empty() {
        out.push(NO_CARDS.into());
    } else {
        out.push(format!("- Pending approval cards ({}):", pending.len()));
        for c in pending.iter().take(WB_SNAPSHOT_MAX_APPROVALS) {
            out.push(format!("  - [{}] {} ({})", &c.id[..c.id.len().min(8)], clip(&c.title, 100), c.kind));
        }
    }
    clip(&out.join("\n"), WB_SNAPSHOT_MAX_CHARS)
}

/// Live Workbench snapshot: cached `wb status --json` + pending approvals from the DB.
pub(crate) fn workbench_snapshot(cfg: &EvaConfig, db: &EvaDb) -> String {
    let wb = wb_status_cached(&cfg.workbench);
    let approvals = db.list_approvals(20).unwrap_or_default();
    let pending: Vec<&ApprovalCard> = approvals.iter().filter(|a| a.status == "pending").collect();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    render_workbench_snapshot(&wb, &pending, now)
}

/// Whether a snapshot has nothing to act on, so that it need not be in every prompt.
pub(crate) fn nothing_runs(snapshot: &str) -> bool {
    snapshot.contains(NO_RUNS) && snapshot.contains(NO_CARDS)
}

/// The `<workbench_live>` prompt block for a message that asks about Workbench runs / `wb` / PRs /
/// staging / approvals (empty string otherwise).
fn workbench_prompt_block(cfg: &EvaConfig, db: &EvaDb, user_text: &str, progress: Progress) -> String {
    if !classify_live_request(user_text).wants(LiveSource::Workbench) {
        return String::new();
    }
    progress("context", "Reading Workbench status…", None);
    format!(
        "\n\n<workbench_live>\n{}\n</workbench_live>\nThe <workbench_live> block is LIVE Workbench data read seconds ago (`wb status --json` + the approvals queue). Answer Workbench / runs / PR / staging / approval questions from it; never claim that no live wb status is attached.",
        workbench_snapshot(cfg, db)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::cell::RefCell;
    #[cfg(unix)]
    use std::path::PathBuf;

    /// The web dashboard's Morning Brief quick action.
    const MORNING_BRIEF: &str = "Give me a concise executive brief across the tools that are connected. Prioritize action items.";
    const FORGE_QUICK_ACTION: &str =
        "Summarize our active Workbench runs, current DEV/Staging status, and anything waiting for my approval.";

    #[cfg(unix)]
    fn script(name: &str, body: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("eva-fake-{name}-{}.sh", uuid::Uuid::new_v4().simple()));
        crate::omp_subagent::write_exec_script(&p, &format!("#!/bin/sh\n{body}\n"));
        p
    }

    const WB_JSON: &str = r#"{"instances":[
        {"instance_id":"run-a","repo":"demo-repo","profile_id":"omp-gemini","status":"running","stage_label":"IMPLEMENT","progress_pct":"40","updated_at":"1000","bubble":"writing tests"},
        {"instance_id":"run-b","repo":"eva-runtime","profile_id":"omp-gemini","status":"completed","stage_label":"UNVERIFIED","progress_pct":"100","updated_at":"400"},
        {"instance_id":"run-c","repo":"demo-repo","profile_id":"omp-gemini","status":"completed","stage_label":"DONE","progress_pct":"100","updated_at":"10"}],
        "version":"1.8.0"}"#;

    /// Offline router (no network): every tier disabled or pointed at a closed local port.
    #[cfg(unix)]
    fn offline_cfg(omp_bin: Option<&PathBuf>, wb_bin: &PathBuf) -> EvaConfig {
        let mut cfg = EvaConfig::default();
        cfg.models.tier1_vertex_adc.enabled = false;
        cfg.models.tier3_codex_wrapper.enabled = false;
        cfg.models.tier4_amazon_ergo.enabled = false;
        cfg.models.tier2_windows_gpu.base_url = "http://127.0.0.1:1/v1".into();
        cfg.models.tier4_fedora_local.base_url = "http://127.0.0.1:1/v1".into();
        if let Some(b) = omp_bin {
            cfg.models.tier3_codex_wrapper.omp_bin = b.display().to_string();
        }
        cfg.workbench.wb_bin = wb_bin.display().to_string();
        cfg
    }

    fn temp_db() -> EvaDb {
        EvaDb::for_test()
    }

    #[test]
    fn chat_lane_routes_multi_source_to_parallel_and_single_source_unchanged() {
        assert_eq!(chat_lane(MORNING_BRIEF), ChatLane::Parallel);
        assert_eq!(chat_lane("Catch me up"), ChatLane::Parallel);
        assert_eq!(chat_lane("Check Slack today for anything urgent. Read-only."), ChatLane::FastSource(LiveSource::Slack));
        assert_eq!(chat_lane("/omp check slack and gmail"), ChatLane::Single);
        assert_eq!(chat_lane("check slack, gmail and the aws alarms"), ChatLane::Single);
        assert_eq!(chat_lane("explain rust lifetimes"), ChatLane::Plain);
        assert_eq!(chat_lane(FORGE_QUICK_ACTION), ChatLane::Plain);
        assert_eq!(chat_lane("Check Slack for anything about the staging deploy"), ChatLane::FastSource(LiveSource::Slack));
        // Not a brief (no fan-out); still the single lane exactly as in v0.8.1 (`needs_live_omp_tools`).
        assert_eq!(chat_lane("What's new in Rust 1.90?"), ChatLane::Single);
        // Engineering/infra/factory requests mentioning AWS or Slack route to orchestrator (Plain -> delegate_forge),
        // not the read-only Slack/AWS MCP lookup lane.
        assert_eq!(
            chat_lane("update the jira statuspage and connect everything like aws, slack, github and dns configuration"),
            ChatLane::Plain
        );
        assert_eq!(
            chat_lane("launch software factory to wire aws health checks and slack notifications"),
            ChatLane::Plain
        );
    }

    #[test]
    fn fast_single_source_rule() {
        use LiveSource::*;
        let fast = [
            ("Check Slack today for anything urgent. Read-only.", Slack),
            ("Check Slack today and list anything important or needing my reply.", Slack),
            ("Check Slack today (#general, #bugs, and recent DMs) and list anything important or needing my reply.", Slack),
            ("Check my unread mail. Group it by urgent, FYI and suggested replies.", Mail),
            ("Any unread emails from the bank?", Mail),
            ("What's in my inbox since yesterday?", Mail),
            ("Check both inboxes for anything from Sam", Mail),
            ("any new gleap tickets?", Gleap),
            ("How many unread Slack DMs do I have?", Slack),
            ("Check Slack for anything about the staging deploy", Slack),
            ("Hi Eva,\n\nanything new on slack this morning?", Slack),
        ];
        for (q, want) in fast {
            assert_eq!(fast_single_source(q), Some(want), "{q}");
            assert_eq!(chat_lane(q), ChatLane::FastSource(want), "{q}");
        }
        let heavy = [
            "/omp check slack",                                         // explicit full agent
            "Check slack and gmail",                                    // two sources (parallel lane)
            "check slack and the aws alarms",                           // live server outside the fan-out
            "check gmail and my calendar for tomorrow",                 // calendar
            "Reply to Sam on Slack saying I'm in",                      // write
            "Draft a reply to the last email from the bank",            // write
            "Send the release note to #releases on slack",              // write
            "Check slack and hand off the bug to Forge",                // hand-off
            "Compare what Alex said in Slack with the spec",            // multi-step reasoning
            "Investigate why the Gleap tickets spiked this week",       // multi-step reasoning
            "Check slack for workbench run failures",                   // Workbench named outright
            "What's new in Rust 1.90?",                                 // live cue but no source
        ];
        for q in heavy {
            assert_eq!(fast_single_source(q), None, "{q}");
        }
        assert_eq!(chat_lane("Reply to Sam on Slack saying I'm in"), ChatLane::Single);
        let long = format!("Check slack about this thread:\n\n{}", "pasted line of context. ".repeat(40));
        assert_eq!(fast_single_source(&long), None);
        let long_instruction = format!("Check slack for {}", "the deploy and the release and the rollback ".repeat(7));
        assert_eq!(fast_single_source(&long_instruction), None);
    }

    #[test]
    fn disconnected_sources_are_named_and_a_fully_disconnected_question_skips_the_tool_lane() {
        let mcp = McpAvailability::parse(r#"{"mcpServers":{"slack":{"enabled":false},"gmail":{},"gmail-hosted":{"enabled":false},"gleap":{}}}"#);
        let slack_only = classify_live_request("Check Slack today for anything urgent. Read-only.");
        let (lines, nothing) = unreachable_sources(&slack_only, &mcp);
        assert_eq!(lines, ["Slack isn't connected — skipping"]);
        assert!(nothing);
        let reply = not_connected_reply(&slack_only, &mcp);
        assert!(reply.starts_with("Slack is not connected on this server") && reply.contains("`slack`"), "{reply}");

        let both = classify_live_request("Check both mail accounts for anything from the bank");
        assert_eq!(unreachable_sources(&both, &mcp), (vec!["Second Gmail account isn't connected — skipping".to_string()], false));
        // Something else (AWS, Workbench) is still reachable: run the lane.
        assert!(!unreachable_sources(&classify_live_request("check slack and the aws alarms"), &mcp).1);
        assert!(!unreachable_sources(&classify_live_request("check slack about the staging deploy"), &mcp).1);
        // Unknown config: assume connected.
        assert_eq!(unreachable_sources(&slack_only, &McpAvailability(None)), (vec![], false));
    }

    #[cfg(unix)]
    #[test]
    fn workbench_snapshot_only_ever_runs_wb_status_json_and_never_hangs() {
        let log = std::env::temp_dir().join(format!("eva-fake-wb-{}.log", uuid::Uuid::new_v4().simple()));
        let wb = script("wb", &format!("echo \"$*\" >> '{}'\necho '{}'", log.display(), WB_JSON.replace('\n', " ")));
        let cfg = offline_cfg(None, &wb);
        let db = temp_db();
        let v = fetch_wb_status_bounded(&cfg.workbench, Duration::from_secs(5));
        assert_eq!(v["instances"].as_array().map(Vec::len), Some(3));
        let _ = workbench_snapshot(&cfg, &db);
        let calls = std::fs::read_to_string(&log).unwrap();
        assert!(!calls.is_empty() && calls.lines().all(|l| l == "status --json"), "{calls}");

        let hang = script("wb-hang", "sleep 30");
        let t = Instant::now();
        let v = fetch_wb_status_bounded(&offline_cfg(None, &hang).workbench, Duration::from_millis(500));
        assert!(t.elapsed() < Duration::from_secs(3), "took {:?}", t.elapsed());
        assert!(json_text(&v["error"]).contains("timed out"), "{v}");
        let bad = script("wb-bad", "echo nope >&2; exit 3");
        let v = fetch_wb_status_bounded(&offline_cfg(None, &bad).workbench, Duration::from_secs(5));
        assert!(json_text(&v["error"]).contains("failed: nope"), "{v}");
        for p in [wb, hang, bad, log] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn workbench_snapshot_summarises_runs_and_approvals_compactly() {
        let wb: Value = serde_json::from_str(WB_JSON).unwrap();
        let card = ApprovalCard {
            id: "abcdef123456".into(),
            dedupe_key: String::new(),
            source_dot: "sentinel".into(),
            kind: "wb_approval".into(),
            title: "Approve run-a staging deploy".into(),
            body: String::new(),
            action_payload_json: "{}".into(),
            status: "pending".into(),
            created_at: String::new(),
            decided_at: None,
            decision_note: None,
        };
        let s = render_workbench_snapshot(&wb, &[&card], 1060.0);
        assert!(s.contains("- Runs: 3 total · by status: completed 2, running 1 · by stage: DONE 1, IMPLEMENT 1, UNVERIFIED 1"), "{s}");
        assert!(s.contains("- Active / unverified / failed runs (2):"), "{s}");
        assert!(s.contains("`run-a` · demo-repo · omp-gemini · running · stage IMPLEMENT · 40% · updated 1m ago — writing tests"), "{s}");
        assert!(s.contains("`run-b` · eva-runtime"), "{s}");
        assert!(!s.contains("run-c"), "finished runs are only counted: {s}");
        assert!(s.contains("[abcdef12] Approve run-a staging deploy (wb_approval)"), "{s}");
        let err = render_workbench_snapshot(&serde_json::json!({"error":"wb missing","instances":[]}), &[], 0.0);
        assert!(err.contains("wb status unavailable: wb missing") && err.contains("Pending approval cards: none"));
    }

    #[cfg(unix)]
    #[test]
    fn workbench_snapshot_is_injected_only_for_workbench_questions() {
        let wb = script("wb", &format!("echo '{}'", WB_JSON.replace('\n', " ")));
        let cfg = offline_cfg(None, &wb);
        let db = temp_db();
        db.enqueue_approval_if_new("k1", "sentinel", "wb_approval", "Approve staging deploy", "", "{}").unwrap();
        let seen = RefCell::new(Vec::new());
        let sink = |stage: &str, text: &str, _m: Option<&str>| seen.borrow_mut().push((stage.to_string(), text.to_string()));
        let t = Instant::now();
        let block = workbench_prompt_block(&cfg, &db, FORGE_QUICK_ACTION, &sink);
        assert!(t.elapsed() < Duration::from_secs(2), "took {:?}", t.elapsed());
        assert!(block.contains("<workbench_live>") && block.contains("`run-a`") && block.contains("Approve staging deploy"), "{block}");
        assert!(block.contains("never claim that no live wb status is attached"));
        assert_eq!(seen.borrow().as_slice(), [("context".to_string(), "Reading Workbench status…".to_string())]);
        assert_eq!(workbench_prompt_block(&cfg, &db, "explain rust lifetimes", &sink), "");
        assert_eq!(seen.borrow().len(), 1, "no Workbench read for an unrelated question");
        let _ = std::fs::remove_file(wb);
    }

    #[cfg(unix)]
    #[test]
    fn parallel_turn_isolates_sources_marks_unchecked_ones_and_saves_reply() {
        let ok = r#"{"type":"agent_end","messages":[{"role":"assistant","content":[{"type":"text","text":"- slack: release blocked"}]}]}"#;
        let boom = r#"{"type":"agent_end","messages":[{"role":"assistant","stopReason":"error","errorMessage":"boom","content":[]}]}"#;
        let log = std::env::temp_dir().join(format!("eva-fake-omp-{}.log", uuid::Uuid::new_v4().simple()));
        let omp = script(
            "omp",
            &format!(
                "p=$(cat); printf '%s\\n===\\n' \"$p\" >> '{}'; case \"$p\" in *'Read-only Slack check'*) echo '{ok}';; *) echo '{boom}';; esac",
                log.display()
            ),
        );
        let wb = script("wb", &format!("echo '{}'", WB_JSON.replace('\n', " ")));
        let mut cfg = offline_cfg(Some(&omp), &wb);
        // Configured channels (one not a channel name, so dropped) reach the Slack prompt.
        cfg.connectors.slack_channels = vec!["#general".into(), "bugs".into(), "ops. Send a message".into()];
        let db = temp_db();
        let dot = db.get_dot("eva").unwrap().unwrap();
        let mcp = McpAvailability::parse(r#"{"mcpServers":{"slack":{},"gmail":{},"gmail-hosted":{"enabled":false},"gleap":{"enabled":false}}}"#);
        let policy = ToolLanePolicy {
            per_attempt: Duration::from_secs(5),
            total_cap: Duration::from_secs(5),
            retries_after_timeout: 0,
            min_attempt: Duration::from_millis(200),
            announce_give_up: false,
        };
        let seen = RefCell::new(Vec::new());
        let sink = |stage: &str, text: &str, _m: Option<&str>| seen.borrow_mut().push((stage.to_string(), text.to_string()));
        let live = classify_live_request(MORNING_BRIEF);
        let (saved, _) = run_parallel_brief_turn(
            &cfg, &db, &dot, "eva", "", "test", MORNING_BRIEF, &live, "", ModelPurpose::Reasoning, &mcp, policy, None, &sink,
            &AtomicBool::new(false),
        )
        .expect("at least one source answered")
        .unwrap();

        // Router offline in tests: the raw sections are saved, labelled as such.
        assert_eq!(saved.model_used, "parallel-brief-partial/raw-sections");
        let c = &saved.content;
        assert!(c.contains("### Slack — checked in ") && c.contains("- slack: release blocked"), "{c}");
        assert!(c.contains("### Gmail — UNAVAILABLE after ") && c.contains("boom"), "{c}");
        assert!(c.contains("### Gleap — NOT CONNECTED on this server (not checked)"), "{c}");
        assert!(c.contains("### Workbench — checked in ") && c.contains("`run-a`"), "{c}");
        let stored = db.list_messages_for_thread("eva", "", 5).unwrap();
        assert_eq!(stored.last().unwrap().model_used, "parallel-brief-partial/raw-sections");

        // Only the connected mail account is queried; the user's ask travels with each prompt.
        let prompts = std::fs::read_to_string(&log).unwrap();
        assert!(prompts.contains("Use only these MCP mail server(s): `gmail`.") && !prompts.contains("`gmail` and `gmail-hosted`"), "{prompts}");
        assert!(prompts.matches("Prioritize action items.").count() >= 2);
        assert!(prompts.contains("Look at recent messages in #general, #bugs and recent direct messages,"), "{prompts}");
        assert!(!prompts.contains("Send a message"), "{prompts}");
        assert!(!prompts.contains("Read-only Gleap check"), "no sub-agent for a disconnected server");

        let seen = seen.into_inner();
        let texts: Vec<&str> = seen.iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(&texts[..3], [
            "Second Gmail account isn't connected — skipping",
            "Gleap isn't connected — skipping",
            "Checking Slack, Gmail and Workbench in parallel…",
        ]);
        assert_eq!(seen[2].0, "tools");
        for done in ["Slack done · ", "Gmail unavailable after ", "Workbench done · "] {
            assert!(seen.iter().any(|(s, t)| s == "source" && t.starts_with(done)), "{done}: {seen:?}");
        }
        assert_eq!(seen.last().unwrap(), &("saving".to_string(), "Saving reply…".to_string()));
        for p in [omp, wb, log] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn plain_wording_has_no_internal_tags_tiers_or_owner_machines() {
        let models = crate::config::ModelsConfig::default();
        let db = temp_db();
        let verdict = crate::evidence_gate::EvidenceVerdict {
            verdict: "BLOCK".into(),
            evidence_sufficiency_pct: 0,
            send_allowed: false,
            risk_score: 90,
            hazards: vec![
                crate::evidence_gate::secret_scan_hazard("possible token"),
                crate::evidence_gate::BACKUP_MODEL_EVIDENCE_NOTE.into(),
                crate::evidence_gate::UNSTRUCTURED_VERDICT_NOTE.into(),
            ],
            summary: "Held for review.".into(),
            judge_model: "local-backup".into(),
            judge_tier: "tier4_fedora_local".into(),
            deterministic_secret_hits: vec![],
            small_checks: vec![],
            duration_ms: 42,
        };

        let mut texts: Vec<(&str, String)> = vec![
            ("default tier2 label", models.tier2_windows_gpu.label.clone()),
            ("default tier4 label", models.tier4_fedora_local.label.clone()),
            ("plain language instruction", PLAIN_LANGUAGE_INSTRUCTION.into()),
            ("backup model readonly note", backup_model_readonly_note(&models.tier4_fedora_local.label)),
            ("backup model handoff blocked", BACKUP_MODEL_HANDOFF_BLOCKED_NOTE.into()),
            ("policy blocked handoff", policy_blocked_handoff_note("This assistant cannot start tasks.")),
            ("memory updated note", memory_updated_note("project.demo")),
            ("space page saved note", space_page_saved_note("Notes", "Weekly Summary")),
            ("queued draft note safe", queued_draft_note("Status Update", "SAFE", 95)),
            ("queued draft note block", queued_draft_note("Status Update", "BLOCK", 0)),
            ("annotated draft body", annotated_draft_body("Hello team,", &verdict)),
            ("live tools unavailable progress", LIVE_TOOLS_UNAVAILABLE_PROGRESS.into()),
            ("starting coding task progress", STARTING_CODING_TASK_PROGRESS.into()),
            ("checking draft progress", CHECKING_DRAFT_PROGRESS.into()),
            ("router offline progress", crate::router::OFFLINE_PROGRESS_TEXT.into()),
            ("router offline reply", crate::router::offline_reply_text("Eva", false)),
            ("router offline reply reauth", crate::router::offline_reply_text("Eva", true)),
            ("evidence secret scan hazard", crate::evidence_gate::secret_scan_hazard("possible token")),
            ("evidence backup note", crate::evidence_gate::BACKUP_MODEL_EVIDENCE_NOTE.into()),
            ("evidence unstructured note", crate::evidence_gate::UNSTRUCTURED_VERDICT_NOTE.into()),
            ("routines vertex reauth reminder", crate::routines::vertex_reauth_reminder_text("token expired")),
            ("telegram help", crate::telegram::HELP.into()),
            ("telegram adc expired footer", crate::telegram::ADC_EXPIRED_FOOTER.into()),
            ("telegram verify reply", crate::telegram::format_verify_reply(&verdict)),
            ("wb card approval", crate::wb_plugin::workbench_card_title("pending_approval", "run-1", "demo-repo")),
            ("wb card stall", crate::wb_plugin::workbench_card_title("stall_detected", "run-1", "demo-repo")),
            ("wb card fail", crate::wb_plugin::workbench_card_title("failed", "run-1", "demo-repo")),
        ];

        for cap in [
            CapabilityLevel::ReadOnly,
            CapabilityLevel::DraftOnly,
            CapabilityLevel::WorktreeWrite,
            CapabilityLevel::Orchestrator,
        ] {
            for act in [
                ActionKind::ReadEvents,
                ActionKind::WriteSpace,
                ActionKind::QueueApprovalDraft,
                ActionKind::LaunchWorkbenchRun,
                ActionKind::ExecuteApprovedAction,
                ActionKind::DirectExternalSend,
            ] {
                if let Err(msg) = cap.allows(act) {
                    texts.push(("policy refusal", msg));
                }
            }
        }

        for dot in db.list_dots().unwrap() {
            texts.push(("seeded dot role", dot.role));
            texts.push(("seeded dot instructions", dot.instructions));
        }
        for page in db.list_spaces().unwrap() {
            texts.push(("seeded space body", page.body_md));
        }
        for entry in db.list_core_state().unwrap() {
            texts.push(("seeded core state", entry.value));
        }

        let forbidden = ["Tier ", "Safe-Degrade", "Fedora", "Windows"];
        for (name, text) in &texts {
            for bad in forbidden {
                assert!(!text.contains(bad), "{name} contains forbidden phrase {bad:?}: {text}");
            }
            assert!(
                !(text.contains('[') && text.contains(']')),
                "{name} contains a square-bracket tag: {text}"
            );
        }
    }

    #[test]
    fn existing_model_config_keys_still_deserialize_and_preserve_custom_labels() {
        let raw = r#"
[models.tier1_vertex_adc]
enabled = false
project_id = "demo-project"

[models.tier2_windows_gpu]
enabled = true
label = "Studio workstation"
base_url = "http://127.0.0.1:10521/v1"
model = "local-gpu"

[models.tier3_codex_wrapper]
enabled = false

[models.tier4_amazon_ergo]
enabled = false

[models.tier4_fedora_local]
enabled = true
label = "Office mini server"
base_url = "http://127.0.0.1:8081/v1"
model = "local-backup"
"#;
        let cfg: EvaConfig = toml::from_str(raw).expect("existing config keys must keep loading");
        assert_eq!(cfg.models.tier2_windows_gpu.label, "Studio workstation");
        assert_eq!(cfg.models.tier4_fedora_local.label, "Office mini server");
        assert_eq!(
            crate::router::endpoint_label(&cfg.models.tier2_windows_gpu, "Local GPU model"),
            "Studio workstation"
        );
        let note = backup_model_readonly_note(&cfg.models.tier4_fedora_local.label);
        assert!(note.contains("Office mini server"), "{note}");
    }
}
