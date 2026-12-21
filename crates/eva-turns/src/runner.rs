//! Multi-lane harness turn runner with pre-output failover, role filtering, and context learning.

use std::fmt;
use std::fs::OpenOptions;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use eva_harness::{
    ApprovalGate, Harness, HarnessConfig, HarnessError, HarnessEvent, Session, SkillRegistry, Tool,
    ToolContext, ToolKind, ToolOutput, TurnResult, Workspace,
};
use eva_model_vertex::is_reauth_error;
use eva_router::{Lane, LaneKind, ModelPurpose};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::context_store::ContextWindowStore;
use crate::event::{LaneEvent, TurnEvent};
use crate::lane_model::{lane_to_model, LaneModelError, LaneModelOptions};
use crate::phrases::{plain_denial_phrase, PlainTool};
use crate::roles::{
    backup_model_readonly_notice, effective_role, filter_tools_for_role, tools_for_role, ToolRole,
    TurnNotice,
};
use crate::skills::{MergedSkills, SkillPromptModel, SkillSource};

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
    /// Fixed local text, separate from the provider diagnostic.
    #[serde(skip)]
    pub notice: Option<&'static str>,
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
    /// Whether the turn moved from a failed lane to another lane before answering.
    pub lane_changed: bool,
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
/// - Once any text, thinking, or tool call has reached the caller, the turn is never switched to
///   another lane; a failure is returned as [`TurnError::FailedAfterOutput`].
pub fn run_turn(
    request: TurnRequest<'_>,
    session: &mut Session,
    context_store: &ContextWindowStore,
    approval: &mut ApprovalGate,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(&TurnEvent),
) -> Result<TurnOutcome, TurnError> {
    let mut skipped_cli_lanes = Vec::new();
    let mut candidates: Vec<&Lane> = Vec::new();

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
        candidates.push(lane);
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
    let skills_block = merged_skills.system_block();

    let mut attempted: Vec<LaneFailure> = Vec::new();
    let mut previous_failed: Option<(String, String)> = None;
    let mut adc_needs_reauth = false;

    for lane in candidates {
        if cancel.load(Ordering::Relaxed) {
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

        let built = match lane_to_model(lane, request.purpose, &request.lane_options) {
            Ok(b) => b,
            Err(LaneModelError::UnsupportedCli { lane_id, label }) => {
                skipped_cli_lanes.push(SkippedCliLane {
                    lane_id,
                    label: label.clone(),
                    reason: format!("{label} is a command-line tool and cannot run harness tools."),
                });
                continue;
            }
            Err(err) => {
                if let LaneModelError::Vertex(ref verr) = err {
                    if verr.is_reauth_required() {
                        adc_needs_reauth = true;
                    }
                }
                let message = err.to_string();
                on_event(&TurnEvent::Lane(LaneEvent::LaneFailed {
                    lane_id: lane.id.clone(),
                    label: label.clone(),
                    message: message.clone(),
                }));
                attempted.push(LaneFailure {
                    lane_id: lane.id.clone(),
                    label: label.clone(),
                    message,
                    notice: None,
                });
                previous_failed = Some((lane.id.clone(), label));
                continue;
            }
        };

        // Snapshot the session JSONL byte length so we can roll back cleanly if this lane fails
        // before any output reaches the caller.
        let session_path = session.path().to_path_buf();
        let saved_len = std::fs::metadata(&session_path)?.len();

        // Apply any previously learned context window for this lane.
        let mut lane_config = request.harness_config.clone();
        // Disk and caller-supplied skills are merged below into one `read_skill` tool so
        // `Harness` does not register a duplicate or emit duplicate warnings.
        lane_config.skill_dirs.clear();
        lane_config.context_budget = request.lane_options.context_for(
            lane,
            &lane_config.context_budget,
            context_store.get(&lane.id),
        );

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
        if !merged_skills.is_empty() {
            tools.extend(filter_tools_for_role(
                vec![merged_skills.build_tool()],
                role_for_lane,
            ));
        }
        let tools: Vec<Box<dyn Tool>> = tools
            .into_iter()
            .map(|t| Box::new(PlainTool(t)) as Box<dyn Tool>)
            .collect();

        let harness = Harness::with_tools(request.workspace.clone(), tools, lane_config);

        if let Some((ref from_id, ref from_label)) = previous_failed {
            on_event(&TurnEvent::Lane(LaneEvent::LaneChanged {
                from_lane_id: from_id.clone(),
                from_label: from_label.clone(),
                to_lane_id: lane.id.clone(),
                to_label: label.clone(),
                message: lane_changed_message(from_label, &label),
            }));
        }

        on_event(&TurnEvent::Lane(LaneEvent::LaneStarted {
            lane_id: lane.id.clone(),
            label: label.clone(),
            model: built.model_id.clone(),
            read_only: lane.read_only,
        }));

        let mut output_started = false;
        let lane_id_for_cb = lane.id.clone();
        let mut bridge = |ev: &HarnessEvent| {
            match ev {
                HarnessEvent::TextDelta { .. }
                | HarnessEvent::ThinkingDelta { .. }
                | HarnessEvent::ToolStarted { .. }
                | HarnessEvent::QuestionsPending { .. }
                | HarnessEvent::QuestionsAnswered { .. }
                | HarnessEvent::TodoUpdated { .. } => {
                    output_started = true;
                }
                HarnessEvent::ContextWindowLowered { new_window, .. } => {
                    if let Err(err) = context_store.record(&lane_id_for_cb, *new_window) {
                        on_event(&TurnEvent::Harness(HarnessEvent::Warning {
                            message: format!(
                                "Could not save learned context window for {lane_id_for_cb}: {err}"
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
                } => plain_denial_phrase(summary).map(|plain| HarnessEvent::ToolFinished {
                    tool_call_id: tool_call_id.clone(),
                    name: name.clone(),
                    ok: false,
                    summary: plain,
                }),
                _ => None,
            };
            on_event(&TurnEvent::Harness(rewritten.unwrap_or_else(|| ev.clone())));
        };

        let result = if let Some(ref block) = skills_block {
            let wrapped_model = SkillPromptModel::new(built.model.as_ref(), block.clone());
            harness.run_turn(
                &wrapped_model,
                session,
                request.user_input.clone(),
                approval,
                cancel,
                &mut bridge,
            )
        } else {
            harness.run_turn(
                built.model.as_ref(),
                session,
                request.user_input.clone(),
                approval,
                cancel,
                &mut bridge,
            )
        };

        match result {
            Ok(turn) => {
                let mut notices = Vec::new();
                if lane.read_only {
                    notices.push(backup_model_readonly_notice(&label));
                }
                return Ok(TurnOutcome {
                    turn,
                    lane_id: lane.id.clone(),
                    lane_label: label,
                    model_used: built.model_id,
                    lane_changed: previous_failed.is_some(),
                    read_only: lane.read_only,
                    notices,
                    skipped_cli_lanes,
                });
            }
            Err(err) => {
                let message = err.to_string();
                if is_reauth_error(&err) {
                    adc_needs_reauth = true;
                }

                on_event(&TurnEvent::Lane(LaneEvent::LaneFailed {
                    lane_id: lane.id.clone(),
                    label: label.clone(),
                    message: message.clone(),
                }));

                if output_started {
                    return Err(TurnError::FailedAfterOutput {
                        lane_id: lane.id.clone(),
                        label,
                        source: err,
                    });
                }

                if cancel.load(Ordering::Relaxed) || !is_failover_error(&err) {
                    return Err(TurnError::Harness(err));
                }

                // Restore the session file to its pre-attempt length so the next lane sees
                // the exact same session state without a duplicated user message.
                restore_session(&session_path, saved_len, session)?;

                attempted.push(LaneFailure {
                    lane_id: lane.id.clone(),
                    label: label.clone(),
                    message,
                    notice: crate::failure::notice(&err),
                });
                previous_failed = Some((lane.id.clone(), label));
            }
        }
    }

    Err(TurnError::NoUsableLane {
        attempted,
        skipped_cli_lanes,
        adc_needs_reauth,
    })
}

fn lane_changed_message(from_label: &str, to_label: &str) -> String {
    format!("{from_label} could not answer, so switching to {to_label}.")
}

fn is_failover_error(err: &HarnessError) -> bool {
    matches!(
        err,
        HarnessError::Model(_)
            | HarnessError::ModelTransient { .. }
            | HarnessError::ModelHttp { .. }
    )
}

fn restore_session(
    path: &std::path::Path,
    saved_len: u64,
    session: &mut Session,
) -> Result<(), TurnError> {
    let file = OpenOptions::new().write(true).open(path)?;
    file.set_len(saved_len)?;
    drop(file);
    *session = Session::load_file(path)?;
    Ok(())
}

/// Thin wrapper allowing caller-supplied `extra_tools` to be reused across failover attempts.
struct SharedTool(Arc<dyn Tool>);

impl Tool for SharedTool {
    fn name(&self) -> &str {
        self.0.name()
    }

    fn description(&self) -> &str {
        self.0.description()
    }

    fn parameters_schema(&self) -> Value {
        self.0.parameters_schema()
    }

    fn kind(&self) -> ToolKind {
        self.0.kind()
    }

    fn summarize(&self, args: &Value) -> String {
        self.0.summarize(args)
    }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        self.0.run(args, ctx)
    }
}
