//! Multi-lane harness turn runner with pre-output failover, role filtering, and context learning.

use std::borrow::Cow;
use std::cell::Cell;
use std::fmt;

use std::sync::atomic::Ordering;
use std::sync::Arc;

use eva_harness::{
    ApprovalGate, Harness, HarnessConfig, HarnessError, HarnessEvent, ImageRef, Message, Model, Session, SkillRegistry, Tool,
    TurnResult, Workspace,
};
use eva_model_vertex::is_reauth_error;
use eva_router::{Lane, LaneKind, ModelPurpose};
use serde::{Deserialize, Serialize};

use crate::context_store::ContextWindowStore;
use crate::effort::Effort;
use crate::event::{LaneEvent, TurnEvent};
use crate::failure::Later;
use crate::fitted::prepare_lane;
use crate::images;
use crate::pdfs::{self, Files, Room};
use crate::lane_model::{LaneModelError, LaneModelOptions};
use crate::phrases::plain_denial_phrase;
use crate::roles::{
    backup_model_readonly_notice, effective_role, filter_tools_for_role, tools_for_role, ToolRole,
    TurnNotice,
};
use crate::skills::{MergedSkills, SkillPromptModel, SkillSource};
use crate::window::Window;
use crate::wrappers::{PlainTool, SharedTool};

/// Input parameters for running a single chat turn across ordered model lanes.
pub struct TurnRequest<'a> {
    /// Ordered lanes to consider (enabled + matching `purpose`).
    pub lanes: &'a [Lane],
    /// Purpose of this turn (used to filter lanes and pick Vertex main vs fast model).
    pub purpose: ModelPurpose,
    /// Workspace directory confining file and command tools.
    pub workspace: Workspace,
    /// Maximum tool capability permitted for this turn (further narrowed if a lane is read-only).
    pub role: ToolRole,
    /// Base harness configuration (system prompt, step limit, skill folders, base context budget).
    pub harness_config: HarnessConfig,
    /// User message for this turn.
    pub user_input: String,
    /// Images sent with that message.
    pub images: Vec<ImageRef>,
    /// Options for constructing lane models (token source, test base URL, default answer budget).
    pub lane_options: LaneModelOptions,
    /// Optional additional tools beyond the built-in harness tools (also filtered by role).
    pub extra_tools: Vec<Box<dyn Tool>>,
    /// Optional caller-supplied skills (name, one-line description, lazy reader), merged with
    /// `harness_config.skill_dirs` and read on demand through `read_skill`.
    pub extra_skills: Vec<SkillSource>,
}

/// A command-line lane that was skipped because CLI lanes cannot run harness tool loops.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedCliLane {
    pub lane_id: String,
    pub label: String,
    pub reason: String,
}

/// Record of a lane attempt that failed before answering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaneFailure {
    pub lane_id: String,
    pub label: String,
    pub message: String,
    /// Eva's own text, separate from the provider diagnostic.
    #[serde(skip)]
    pub notice: Option<Cow<'static, str>>,
    #[serde(skip)]
    pub later: Later,
}

/// Outcome of a completed harness turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnOutcome {
    /// Underlying harness turn result (answer, reasoning, stop reason, steps, usage).
    pub turn: TurnResult,
    /// Stable ID of the lane that answered.
    pub lane_id: String,
    /// Human-readable label of the lane that answered.
    pub lane_label: String,
    /// Model identifier used on the answering lane.
    pub model_used: String,
    /// The working context of that model at the start of the turn.
    pub window: Window,
    /// How hard that model was asked to think, when it runs on a person's own server.
    pub effort: Option<Effort>,
    /// Whether the turn moved from a failed lane to another lane before answering.
    pub lane_changed: bool,
    /// Whether the answering lane was a same-model Google API-key stand-in after `gcloud` failed.
    pub google_key_fallback: bool,
    /// The lanes that were asked before the one that answered, in order.
    pub failed: Vec<LaneFailure>,
    /// Whether the answering lane is marked read-only.
    pub read_only: bool,
    /// Plain-language notices attached to this turn (e.g. `backup_model` for read-only lanes).
    pub notices: Vec<TurnNotice>,
    /// Any enabled, purpose-matching CLI lanes skipped because they cannot run harness tools.
    pub skipped_cli_lanes: Vec<SkippedCliLane>,
}

/// Errors returned by [`run_turn`].
#[derive(Debug)]
pub enum TurnError {
    /// No enabled lane for this purpose could answer the turn.
    NoUsableLane {
        attempted: Vec<LaneFailure>,
        skipped_cli_lanes: Vec<SkippedCliLane>,
        adc_needs_reauth: bool,
    },
    /// A lane failed after it had already emitted text, thinking, or a tool call.
    ///
    /// Output has already reached the caller, so the turn is never retried on another lane.
    FailedAfterOutput {
        lane_id: String,
        label: String,
        source: HarnessError,
    },
    /// The turn was cancelled before a lane started.
    Cancelled,
    /// A local (non-model) harness or session error occurred.
    Harness(HarnessError),
    /// An I/O error occurred while snapshotting or restoring the session file.
    Io(std::io::Error),
}

impl fmt::Display for TurnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TurnError::NoUsableLane {
                attempted,
                skipped_cli_lanes,
                adc_needs_reauth,
            } => {
                if *adc_needs_reauth {
                    write!(
                        f,
                        "No model lane could answer because Google sign-in expired and no backup lane answered."
                    )
                } else if attempted.is_empty() && !skipped_cli_lanes.is_empty() {
                    let labels: Vec<&str> = skipped_cli_lanes
                        .iter()
                        .map(|s| s.label.as_str())
                        .collect();
                    write!(
                        f,
                        "No harness-capable model lane is available; skipped command-line lane(s): {}.",
                        labels.join(", ")
                    )
                } else if attempted.is_empty() {
                    write!(f, "No enabled model lane is configured for this purpose.")
                } else {
                    let summary: Vec<String> = attempted
                        .iter()
                        .map(|a| format!("{} ({})", a.label, a.message))
                        .collect();
                    write!(f, "All model lanes failed: {}", summary.join("; "))
                }
            }
            TurnError::FailedAfterOutput { label, source, .. } => {
                write!(f, "{label} failed after output started: {source}")
            }
            TurnError::Cancelled => write!(f, "The turn was cancelled."),
            TurnError::Harness(err) => write!(f, "{err}"),
            TurnError::Io(err) => write!(f, "I/O error: {err}"),
        }
    }
}

impl std::error::Error for TurnError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            TurnError::FailedAfterOutput { source, .. } => Some(source),
            TurnError::Harness(err) => Some(err),
            TurnError::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<HarnessError> for TurnError {
    fn from(err: HarnessError) -> Self {
        TurnError::Harness(err)
    }
}

impl From<std::io::Error> for TurnError {
    fn from(err: std::io::Error) -> Self {
        TurnError::Io(err)
    }
}

/// Run one chat turn through the harness over the configured model lanes with pre-output failover.
///
/// - Only enabled lanes matching `request.purpose` are considered.
/// - Command-line lanes cannot run harness tools; they are skipped and reported in
///   [`TurnOutcome::skipped_cli_lanes`] or [`TurnError::NoUsableLane::skipped_cli_lanes`].
/// - If a lane fails before any text, thinking, or tool call has reached the caller, the session
///   is restored to its pre-attempt state, a `LaneChanged` event is emitted with one plain
///   sentence, and the next lane is tried.
/// - Once any text or tool call has reached the caller, the turn is never switched to another lane;
///   a failure is returned as [`TurnError::FailedAfterOutput`]. Thoughts alone are no answer yet.
pub fn run_turn<'a>(
    request: TurnRequest<'_>,
    session: &mut Session,
    context_store: &ContextWindowStore,
    approval: &mut ApprovalGate,
    cancel: impl Into<eva_harness::CancelRef<'a>>,
    on_event: &mut dyn FnMut(&TurnEvent),
) -> Result<TurnOutcome, TurnError> {
    run_turn_with_steering(request, session, context_store, approval, cancel, on_event, &mut |_| Ok(false))
}

/// Run a turn that can take another message from the person at a step boundary.
/// See [`Harness::run_message_with_steering`] for the callback contract.
pub fn run_turn_with_steering<'a>(
    request: TurnRequest<'_>,
    session: &mut Session,
    context_store: &ContextWindowStore,
    approval: &mut ApprovalGate,
    cancel: impl Into<eva_harness::CancelRef<'a>>,
    on_event: &mut dyn FnMut(&TurnEvent),
    steer: &mut dyn FnMut(&mut Session) -> Result<bool, HarnessError>,
) -> Result<TurnOutcome, TurnError> {
    let cancel = cancel.into();
    let mut skipped_cli_lanes = Vec::new();
    let mut candidates: Vec<Cow<'_, Lane>> = Vec::new();

    for lane in request.lanes {
        if !lane.enabled || !lane.matches_purpose(request.purpose) {
            continue;
        }
        if matches!(lane.kind, LaneKind::Cli { .. }) {
            let label = lane.display_label(&lane.id).to_string();
            skipped_cli_lanes.push(SkippedCliLane {
                lane_id: lane.id.clone(),
                label: label.clone(),
                reason: format!("{label} is a command-line tool and cannot run harness tools."),
            });
            continue;
        }
        candidates.push(Cow::Borrowed(lane));
    }

    let shared_extra_tools: Vec<Arc<dyn Tool>> =
        request.extra_tools.into_iter().map(Arc::from).collect();

    let disk_skills = if request.harness_config.skill_dirs.is_empty() {
        SkillRegistry::default()
    } else {
        SkillRegistry::load(&request.harness_config.skill_dirs)
    };
    for warning in disk_skills.warnings() {
        on_event(&TurnEvent::Harness(HarnessEvent::Warning {
            message: warning.clone(),
        }));
    }
    let merged_skills = MergedSkills::new(request.extra_skills, disk_skills);

    let mut attempted: Vec<LaneFailure> = Vec::new();
    let mut previous_failed: Option<(String, String, Option<Cow<'static, str>>)> = None;
    let question = Message::user_with_images(request.user_input, request.images.clone());
    let mut adc_needs_reauth = false;
    let mut tried_ids: Vec<String> = Vec::new();
    let mut google_key_switch: Option<&'static str> = None;

    let mut at = 0usize;
    while at < candidates.len() {
        let switched_to_google_key = google_key_switch.take();
        let lane = candidates[at].as_ref();
        tried_ids.push(lane.id.clone());
        if cancel.is_stopped() {
            if previous_failed.is_none() {
                return Err(TurnError::Cancelled);
            }
            return Err(TurnError::NoUsableLane {
                attempted,
                skipped_cli_lanes,
                adc_needs_reauth,
            });
        }

        let label = lane.display_label(&lane.id).to_string();

        let ready = match prepare_lane(
            lane,
            request.purpose,
            &request.lane_options,
            &request.harness_config.context_budget,
            context_store,
        ) {
            Ok(r) => r,
            Err(LaneModelError::UnsupportedCli { lane_id, label }) => {
                skipped_cli_lanes.push(SkippedCliLane {
                    lane_id,
                    label: label.clone(),
                    reason: format!("{label} is a command-line tool and cannot run harness tools."),
                });
                at += 1;
                continue;
            }
            Err(err) => {
                if let LaneModelError::Vertex(ref verr) = err {
                    if verr.is_reauth_required() {
                        adc_needs_reauth = true;
                    }
                }
                let message = err.to_string();
                let lane_id = lane.id.clone();
                on_event(&TurnEvent::Lane(LaneEvent::LaneFailed {
                    lane_id: lane_id.clone(),
                    label: label.clone(),
                    message: message.clone(),
                }));
                attempted.push(LaneFailure {
                    lane_id: lane_id.clone(),
                    label: label.clone(),
                    message,
                    notice: Some(crate::failure::setup_notice(&err)),
                    later: Later::No,
                });
                google_key_switch = try_google_key_stand_in(
                    &mut candidates,
                    at,
                    request.purpose,
                    &request.lane_options.google_key_lanes,
                    &tried_ids,
                    crate::google_key::setup_notice(&err),
                );
                previous_failed = Some((lane_id, label, None));
                at += 1;
                continue;
            }
        };

        // Snapshot the session JSONL byte length so we can roll back cleanly if this lane fails
        // before any output reaches the caller.
        let saved = session.end()?;

        let mut lane_config = request.harness_config.clone();
        // Disk and caller-supplied skills are merged below into one `read_skill` tool so
        // `Harness` does not register a duplicate or emit duplicate warnings.
        lane_config.skill_dirs.clear();
        lane_config.context_budget = ready.context.budget.clone();
        lane_config.another_model_waits = at + 1 < candidates.len();
        let window_tokens = ready.context.budget.window_tokens;
        let skills = merged_skills.for_window(window_tokens);
        let skills_block = skills.block_for(window_tokens);

        // Narrow tools by caller role and lane read-only flag.
        let role_for_lane = effective_role(request.role, lane.read_only);
        let mut tools = tools_for_role(role_for_lane);
        if !shared_extra_tools.is_empty() {
            let extra: Vec<Box<dyn Tool>> = shared_extra_tools
                .iter()
                .map(|t| Box::new(SharedTool(Arc::clone(t))) as Box<dyn Tool>)
                .collect();
            tools.extend(filter_tools_for_role(extra, role_for_lane));
        }
        if !skills.is_empty() {
            tools.extend(filter_tools_for_role(
                vec![skills.build_tool()],
                role_for_lane,
            ));
        }
        let tools: Vec<Box<dyn Tool>> = tools
            .into_iter()
            .map(|t| Box::new(PlainTool(t)) as Box<dyn Tool>)
            .collect();

        let harness = Harness::with_tools(request.workspace.clone(), tools, lane_config);

        let mut google_key_turn_notice: Option<&'static str> = None;
        if let Some((from_id, from_label, reason)) = &previous_failed {
            if let Some(msg) = switched_to_google_key {
                let first_time = request
                    .lane_options
                    .google_key_noticed
                    .as_ref()
                    .map_or(true, |flag| !flag.load(Ordering::Acquire));
                if first_time {
                    google_key_turn_notice = Some(msg);
                    on_event(&TurnEvent::Lane(LaneEvent::LaneChanged {
                        from_lane_id: from_id.clone(),
                        from_label: from_label.clone(),
                        to_lane_id: lane.id.clone(),
                        to_label: label.clone(),
                        message: msg.to_string(),
                    }));
                }
            } else {
                on_event(&TurnEvent::Lane(LaneEvent::LaneChanged {
                    from_lane_id: from_id.clone(),
                    from_label: from_label.clone(),
                    to_lane_id: lane.id.clone(),
                    to_label: label.clone(),
                    message: lane_changed_message(from_label, &label, reason.as_deref()),
                }));
            }
        }

        on_event(&TurnEvent::Lane(LaneEvent::LaneStarted {
            lane_id: lane.id.clone(),
            label: label.clone(),
            model: ready.model_id.clone(),
            read_only: lane.read_only,
            window: Some(ready.context.window),
            room: ready.context.budget.compact_threshold(),
            effort: Some(ready.effort.clone()),
        }));

        let output_started = Cell::new(false);
        let mut bridge = |ev: &HarnessEvent| {
            match ev {
                HarnessEvent::TextDelta { .. }
                | HarnessEvent::ToolStarted { .. }
                | HarnessEvent::QuestionsPending { .. }
                | HarnessEvent::QuestionsAnswered { .. }
                | HarnessEvent::TodoUpdated { .. } => {
                    output_started.set(true);
                }
                HarnessEvent::ContextWindowLowered { .. } => {
                    if let Err(err) = context_store.learn(&ready.context.place, ev) {
                        on_event(&TurnEvent::Harness(HarnessEvent::Warning {
                            message: format!(
                                "Could not save learned context window for {}: {err}",
                                lane.id
                            ),
                        }));
                    }
                }
                _ => {}
            }
            let rewritten = match ev {
                HarnessEvent::ToolFinished {
                    tool_call_id,
                    name,
                    ok: false,
                    summary,
                    ..
                } => plain_denial_phrase(summary).map(|plain| HarnessEvent::ToolFinished {
                    tool_call_id: tool_call_id.clone(),
                    name: name.clone(),
                    ok: false,
                    summary: plain,
                    change: None,
                    code: None,
                }),
                _ => None,
            };
            on_event(&TurnEvent::Harness(rewritten.unwrap_or_else(|| ev.clone())));
        };

        let mut ask = |model: &dyn Model, session: &mut Session| {
            let message = question.clone();
            // Once a message has been accepted, even a blank first reply may not
            // cause a rollback to another lane that would lose it.
            let mut hear = |session: &mut Session| {
                let accepted = steer(session)?;
                if accepted {
                    output_started.set(true);
                }
                Ok(accepted)
            };
            // The window was just decided for this lane. What an earlier turn found, perhaps with
            // another model, is in the store.
            session.next_model(&ready.model_id);
            match skills_block {
                Some(ref block) => {
                    let wrapped_model = SkillPromptModel::new(model, block.clone());
                    harness.run_message_with_steering(&wrapped_model, session, message, approval, cancel, &mut bridge, &mut hear)
                }
                None => harness.run_message_with_steering(model, session, message, approval, cancel, &mut bridge, &mut hear),
            }
        };
        let mut takes = pdfs::takes_pdf(lane);
        let room = Room::of(lane, &ready.model_id);
        let mut result = ask(&Files::new(ready.model.as_ref(), takes, room), session);
        // A file that the model cannot read must not end the chat. Its text is there as well.
        if takes && !output_started.get() && result.as_ref().is_err_and(|error| pdfs::refused(error, session.messages())) {
            takes = false;
            session.back_to(saved)?;
            result = ask(&Files::new(ready.model.as_ref(), takes, room), session);
        }
        // Images from earlier in the chat must not lock it to models that can see, and all files
        // together must not end it.
        let has_files = session.messages().iter().any(|m| !m.images().is_empty());
        let why = result.as_ref().err().and_then(|error| match error {
            // Without a file the same request would only go out a second time.
            _ if images::too_large(error) => has_files.then_some(images::LEFT_OUT),
            _ if images::refused(error) => Some(images::CANNOT_SEE_IT),
            _ => None,
        });
        if let Some(why) = why.filter(|_| request.images.iter().all(ImageRef::is_pdf) && !output_started.get()) {
            session.back_to(saved)?;
            let model = &images::WithoutImages { model: ready.model.as_ref(), why };
            result = ask(&Files::new(model, false, room), session);
        }

        match result {
            Ok(turn) => {
                let mut notices = Vec::new();
                if let Some(msg) = google_key_turn_notice {
                    if let Some(flag) = &request.lane_options.google_key_noticed {
                        flag.store(true, Ordering::Release);
                    }
                    notices.push(TurnNotice {
                        kind: crate::google_key::NOTICE_KIND.to_string(),
                        message: msg.to_string(),
                    });
                }
                if lane.read_only {
                    notices.push(backup_model_readonly_notice(&label));
                }
                return Ok(TurnOutcome {
                    turn,
                    lane_id: lane.id.clone(),
                    lane_label: label,
                    model_used: ready.model_id,
                    window: ready.context.window,
                    effort: Some(ready.effort),
                    lane_changed: previous_failed.is_some(),
                    google_key_fallback: switched_to_google_key.is_some(),
                    failed: attempted,
                    read_only: lane.read_only,
                    notices,
                    skipped_cli_lanes,
                });
            }
            Err(err) => {
                let message = err.to_string();
                let lane_id = lane.id.clone();
                if is_reauth_error(&err) {
                    adc_needs_reauth = true;
                }

                on_event(&TurnEvent::Lane(LaneEvent::LaneFailed {
                    lane_id: lane_id.clone(),
                    label: label.clone(),
                    message: message.clone(),
                }));

                if output_started.get() {
                    return Err(TurnError::FailedAfterOutput {
                        lane_id,
                        label,
                        source: err,
                    });
                }

                if cancel.is_stopped() || !is_failover_error(&err) {
                    return Err(TurnError::Harness(err));
                }

                // Restore the session file to its pre-attempt length so the next lane sees
                // the exact same session state without a duplicated user message.
                session.back_to(saved)?;

                attempted.push(LaneFailure {
                    lane_id: lane_id.clone(),
                    label: label.clone(),
                    message,
                    notice: crate::failure::notice(&err),
                    later: Later::of(&err),
                });
                google_key_switch = try_google_key_stand_in(
                    &mut candidates,
                    at,
                    request.purpose,
                    &request.lane_options.google_key_lanes,
                    &tried_ids,
                    crate::google_key::notice(&err),
                );
                previous_failed = Some((lane_id, label, crate::failure::notice(&err)));
            }
        }
        at += 1;
    }

    Err(TurnError::NoUsableLane {
        attempted,
        skipped_cli_lanes,
        adc_needs_reauth,
    })
}

fn lane_changed_message(from_label: &str, to_label: &str, reason: Option<&str>) -> String {
    let message = format!("{from_label} could not answer, so switching to {to_label}.");
    match reason.and_then(|r| r.split_inclusive('.').next()) {
        Some(reason) => format!("{message} {reason}"),
        None => message,
    }
}

/// If `notice` signals a dead Google personal sign-in and an enabled, usable same-model API-key
/// stand-in exists, place the adjusted stand-in immediately at `at + 1`, replacing any existing
/// candidate with the same ID and removing later duplicates.
fn try_google_key_stand_in<'a>(
    candidates: &mut Vec<Cow<'a, Lane>>,
    at: usize,
    purpose: ModelPurpose,
    key_lanes: &[Lane],
    tried_ids: &[String],
    notice: Option<&'static str>,
) -> Option<&'static str> {
    let msg = notice?;
    let excluded: Vec<&str> = tried_ids.iter().map(String::as_str).collect();
    let mut key_lane =
        crate::google_key::stand_in(candidates[at].as_ref(), purpose, key_lanes, &excluded)?;
    let next = at + 1;
    if candidates[next..]
        .iter()
        .any(|cand| cand.id == key_lane.id && cand.read_only)
    {
        key_lane.read_only = true;
    }
    if candidates
        .get(next)
        .is_some_and(|cand| cand.id == key_lane.id)
    {
        candidates[next] = Cow::Owned(key_lane);
    } else {
        candidates.insert(next, Cow::Owned(key_lane));
    }
    let mut pos = next + 1;
    while pos < candidates.len() {
        if candidates[pos].id == candidates[next].id {
            candidates.remove(pos);
        } else {
            pos += 1;
        }
    }
    Some(msg)
}

fn is_failover_error(err: &HarnessError) -> bool {
    matches!(
        err,
        HarnessError::Model(_)
            | HarnessError::ModelCut(_)
            | HarnessError::ModelTransient { .. }
            | HarnessError::ModelAccount(_)
            | HarnessError::ModelHttp { .. }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_model_vertex::{TokenError, VertexError};
    use eva_router::{ApiKey, LaneLimits};

    fn vertex_lane(id: &str, key: Option<&str>, read_only: bool, limits: LaneLimits) -> Lane {
        Lane {
            id: id.into(),
            label: id.into(),
            enabled: true,
            kind: LaneKind::Vertex {
                project_id: if key.is_some() {
                    String::new()
                } else {
                    "demo-project".into()
                },
                location: "global".into(),
                model: "gemini-4-neon".into(),
                fast_model: String::new(),
                api_key: key.map(ApiKey::new), credentials_file: None,
            },
            purposes: Vec::new(),
            limits,
            read_only,
        }
    }

    fn openai_backup(id: &str) -> Lane {
        Lane {
            id: id.into(),
            label: id.into(),
            enabled: true,
            kind: LaneKind::OpenAi {
                base_url: "http://127.0.0.1:8080/v1".into(),
                model: "demo-local".into(),
                api_key: String::new(),
                service: String::new(),
            },
            purposes: Vec::new(),
            limits: LaneLimits::default(),
            read_only: false,
        }
    }

    #[test]
    fn google_key_stand_in_replaces_existing_next_candidate_for_setup_and_runtime_failures() {
        let adc = vertex_lane(
            "vertex-adc",
            None,
            true,
            LaneLimits {
                timeout_secs: 180,
                max_output_tokens: Some(1024),
                thinking_headroom_tokens: 512,
                thinking_level: "low".into(),
            },
        );
        let key = vertex_lane(
            "vertex-key",
            Some("demo-key-1"),
            false,
            LaneLimits {
                timeout_secs: 240,
                max_output_tokens: Some(4096),
                thinking_headroom_tokens: 8192,
                thinking_level: "xhigh".into(),
            },
        );
        let backup = openai_backup("backup");

        // Setup failure (GcloudMissing) with `vertex-key` already at `at + 1`:
        // must replace the unadjusted next candidate with the adjusted owned stand-in.
        let mut candidates = vec![
            Cow::Borrowed(&adc),
            Cow::Borrowed(&key),
            Cow::Borrowed(&backup),
        ];
        let setup_err = LaneModelError::Vertex(VertexError::GcloudMissing);
        let msg = try_google_key_stand_in(
            &mut candidates,
            0,
            ModelPurpose::Reasoning,
            std::slice::from_ref(&key),
            &["vertex-adc".into()],
            crate::google_key::setup_notice(&setup_err),
        );
        assert_eq!(msg, Some(crate::google_key::GCLOUD_MISSING_STAND_IN));
        assert_eq!(
            candidates.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            ["vertex-adc", "vertex-key", "backup"]
        );
        assert!(matches!(candidates[1], Cow::Owned(_)));
        assert!(candidates[1].read_only);
        assert_eq!(candidates[1].limits.timeout_secs, 180);
        assert_eq!(candidates[1].limits.max_output_tokens, Some(1024));
        assert_eq!(candidates[1].limits.thinking_headroom_tokens, 512);
        assert_eq!(candidates[1].limits.thinking_level, "low");

        // Setup failure via TokenError::AuthExpired also triggers stand-in.
        let mut candidates_reauth = vec![Cow::Borrowed(&adc), Cow::Borrowed(&key)];
        let setup_reauth = LaneModelError::Vertex(VertexError::Token(TokenError::AuthExpired));
        let msg = try_google_key_stand_in(
            &mut candidates_reauth,
            0,
            ModelPurpose::Reasoning,
            std::slice::from_ref(&key),
            &["vertex-adc".into()],
            crate::google_key::setup_notice(&setup_reauth),
        );
        assert_eq!(msg, Some(crate::google_key::REAUTH_STAND_IN));
        assert!(candidates_reauth[1].read_only);
        assert_eq!(candidates_reauth[1].limits.thinking_level, "low");

        // Pre-output runtime failure with `vertex-key` later in the candidate list:
        // promotes adjusted stand-in to `at + 1`, removes later duplicate, keeps other provider.
        let mut candidates_later = vec![
            Cow::Borrowed(&adc),
            Cow::Borrowed(&backup),
            Cow::Borrowed(&key),
        ];
        let runtime_err: HarnessError = VertexError::AuthExpired.into();
        let msg = try_google_key_stand_in(
            &mut candidates_later,
            0,
            ModelPurpose::Reasoning,
            std::slice::from_ref(&key),
            &["vertex-adc".into()],
            crate::google_key::notice(&runtime_err),
        );
        assert_eq!(msg, Some(crate::google_key::REAUTH_STAND_IN));
        assert_eq!(
            candidates_later
                .iter()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>(),
            ["vertex-adc", "vertex-key", "backup"]
        );
        assert!(candidates_later[1].read_only);
        assert_eq!(candidates_later[1].limits.thinking_level, "low");

        // Existing read-only candidate at `at + 1` stays read-only even when `adc` is writable.
        let writable_adc = vertex_lane("vertex-adc", None, false, LaneLimits::default());
        let readonly_key = vertex_lane("vertex-key", Some("demo-key-1"), true, LaneLimits::default());
        let mut candidates_ro = vec![Cow::Borrowed(&writable_adc), Cow::Borrowed(&readonly_key)];
        let msg = try_google_key_stand_in(
            &mut candidates_ro,
            0,
            ModelPurpose::Reasoning,
            std::slice::from_ref(&key),
            &["vertex-adc".into()],
            crate::google_key::notice(&runtime_err),
        );
        assert_eq!(msg, Some(crate::google_key::REAUTH_STAND_IN));
        assert!(candidates_ro[1].read_only);

        // Ordinary setup or runtime errors must never alter candidates.
        let mut untouched = vec![Cow::Borrowed(&adc), Cow::Borrowed(&backup)];
        let cfg_err = LaneModelError::Vertex(VertexError::Config("bad".into()));
        assert_eq!(
            try_google_key_stand_in(
                &mut untouched,
                0,
                ModelPurpose::Reasoning,
                std::slice::from_ref(&key),
                &["vertex-adc".into()],
                crate::google_key::setup_notice(&cfg_err),
            ),
            None
        );
        let rate_err = HarnessError::ModelHttp {
            status: 429,
            body: String::new(),
        };
        assert_eq!(
            try_google_key_stand_in(
                &mut untouched,
                0,
                ModelPurpose::Reasoning,
                std::slice::from_ref(&key),
                &["vertex-adc".into()],
                crate::google_key::notice(&rate_err),
            ),
            None
        );
        assert_eq!(
            untouched.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            ["vertex-adc", "backup"]
        );
    }
}

