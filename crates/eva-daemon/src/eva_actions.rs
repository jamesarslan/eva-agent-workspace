//! Shared Eva domain actions used by both the classic chat engine (`agent.rs`) and the
//! Rust harness chat engine (`harness_chat.rs`).
//!
//! Each action takes plain values plus the state it needs (`EvaConfig`, `EvaDb`, actor,
//! capability level) and returns a structured outcome with the user-facing `MessageNotice`
//! so both engines preserve identical database writes, evidence checks, and audit lines.

use serde_json::{json, Value};

use crate::config::EvaConfig;
use crate::db::{EvaDb, MessageNotice};
use crate::evidence_gate::{self, EvidenceCheckInput, EvidenceVerdict};
use crate::policy::{ActionKind, CapabilityLevel};
use crate::route::{self, BinEnv, Delegation, Installed};

/// Note shown when a coding task handoff is blocked because the read-only backup model answered.
pub const BACKUP_MODEL_HANDOFF_BLOCKED_NOTE: &str =
    "The coding task was not started because the backup model is read-only. Try again once your main model is available.";

/// Note shown when a coding task handoff is blocked by capability policy.
pub fn policy_blocked_handoff_note(reason: &str) -> String {
    format!("The coding task was not started. {reason}")
}

/// Note shown when an agent updates a key in core memory.
pub fn memory_updated_note(key: &str) -> String {
    format!("Saved a note to memory ({key}).")
}

/// Note shown when an agent saves a Space page.
pub fn space_page_saved_note(space: &str, title: &str) -> String {
    format!("Saved the page \"{title}\" in {space}.")
}

/// Note shown when an agent queues an outbound draft for review.
pub fn queued_draft_note(title: &str, verdict: &str, evidence_pct: u8) -> String {
    let check = match verdict {
        "SAFE" => format!("ready for review, {evidence_pct}% evidence"),
        "WARN" => format!("flagged for a closer look, {evidence_pct}% evidence"),
        _ => format!("held for manual review, {evidence_pct}% evidence"),
    };
    format!("Saved draft \"{title}\" for your review ({check}). Nothing has been sent.")
}

/// Body stored on a queued approval draft card with its automatic check summary.
pub fn annotated_draft_body(body: &str, verdict: &EvidenceVerdict) -> String {
    let status = match verdict.verdict.as_str() {
        "SAFE" if verdict.send_allowed => "Passed automatic check and is ready for your approval.",
        "WARN" => "Flagged for your review before sending.",
        _ => "Held for your manual review before sending.",
    };
    let issues = if verdict.hazards.is_empty() {
        "No issues found.".to_string()
    } else {
        format!("Issues found: {}", verdict.hazards.join(" "))
    };
    format!(
        "{body}\n\n---\nDraft check: {status} ({}% evidence)\n{issues}\nSummary: {}",
        verdict.evidence_sufficiency_pct, verdict.summary
    )
}

/// Plain parameters for starting a Workbench (`wb`) run.
#[derive(Clone, Debug, Default)]
pub struct DelegateForgeParams {
    pub task: String,
    pub repo: Option<String>,
    pub profile: Option<String>,
    pub workflow: Option<String>,
    pub policy: Option<String>,
    /// Only the approval handler can supply the destination seen by the owner.
    pub reviewed: Option<Delegation>,
}

impl DelegateForgeParams {
    /// Extract parameters from a classic `eva_action` JSON object.
    pub fn from_action_value(act: &Value) -> Self {
        let opt_str = |k: &str| {
            act.get(k)
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        Self {
            task: act
                .get("task")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            repo: opt_str("repo"),
            profile: opt_str("profile"),
            workflow: opt_str("workflow"),
            policy: opt_str("policy"),
            reviewed: None,
        }
    }

    pub(crate) fn to_action_value(&self) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("action".into(), json!("delegate_forge"));
        map.insert("task".into(), json!(self.task));
        if let Some(r) = &self.repo {
            map.insert("repo".into(), json!(r));
        }
        if let Some(p) = &self.profile {
            map.insert("profile".into(), json!(p));
        }
        if let Some(w) = &self.workflow {
            map.insert("workflow".into(), json!(w));
        }
        if let Some(pol) = &self.policy {
            map.insert("policy".into(), json!(pol));
        }
        Value::Object(map)
    }
}

/// Outcome of attempting to start a Workbench run.
#[derive(Clone, Debug)]
pub struct DelegateOutcome {
    pub started: bool,
    pub notice: Option<MessageNotice>,
    pub message: String,
}

/// Resolve repo, profile, workflow, and policy for a Workbench delegation without launching it.
/// `chat` is `(dot_id, thread_id)` of the chat asking for it: a chat in a project starts its runs
/// in the project's folder, exactly as [`delegate_forge`] will.
pub fn preview_delegation(
    cfg: &EvaConfig,
    db: &EvaDb,
    params: &DelegateForgeParams,
    user_text: &str,
    env: &BinEnv,
    chat: Option<(&str, &str)>,
) -> Delegation {
    let installed = Installed::probe(env);
    let stored = route::stored_policy(db).map(|(p, _)| p);
    let action_val = params.to_action_value();
    let project = chat.and_then(|(_, thread)| crate::projects::project_for_runs(db, thread));
    route::preview_delegation_in(&route::effective_workbench(cfg, db), stored, &action_val, user_text, &installed, project.as_ref())
}

/// Start a Workbench (`wb`) run after checking read-only lane and capability policy. `chat` is
/// `(dot_id, thread_id)` of the chat asking for it, so the "job finished" notice can go back there.
#[allow(clippy::too_many_arguments)]
pub fn delegate_forge(
    cfg: &EvaConfig,
    db: &EvaDb,
    actor: &str,
    cap: CapabilityLevel,
    read_only_lane: bool,
    params: &DelegateForgeParams,
    user_text: &str,
    env: &BinEnv,
    chat: Option<(&str, &str)>,
    on_starting: impl FnOnce(),
) -> DelegateOutcome {
    if read_only_lane {
        let notice = MessageNotice::new("task_not_started", BACKUP_MODEL_HANDOFF_BLOCKED_NOTE);
        return DelegateOutcome {
            started: false,
            message: notice.text.clone(),
            notice: Some(notice),
        };
    }
    if let Err(e) = cap.allows(ActionKind::LaunchWorkbenchRun) {
        let notice = MessageNotice::new("task_not_started", policy_blocked_handoff_note(&e));
        return DelegateOutcome {
            started: false,
            message: notice.text.clone(),
            notice: Some(notice),
        };
    }
    if params.task.trim().is_empty() {
        return DelegateOutcome {
            started: false,
            notice: None,
            message: "No task description was provided.".to_string(),
        };
    }

    on_starting();
    let action_val = params.to_action_value();
    let notice = route::delegate_from_chat_notice(cfg, db, actor, &action_val, user_text, env, chat, params.reviewed.as_ref());
    let started = notice
        .as_ref()
        .is_some_and(|n| n.kind == "task_started");
    let message = notice
        .as_ref()
        .map(|n| n.text.clone())
        .unwrap_or_else(|| "The run did not start.".to_string());
    DelegateOutcome {
        started,
        notice,
        message,
    }
}

/// Outcome of a simple domain write action (`patch_memory`, `save_space`).
#[derive(Clone, Debug)]
pub struct ActionOutcome {
    pub ok: bool,
    pub notice: Option<MessageNotice>,
    pub message: String,
}

/// Set or replace one key in Eva's core memory, writing the `memory_delta_patch` audit line.
///
/// Core notes reach every chat. The note becomes a draft for the owner when the
/// agent keeps its own notes, or when the turn read text that others wrote.
pub fn patch_memory(
    db: &EvaDb,
    actor: &str,
    cap: CapabilityLevel,
    key: &str,
    value: &str,
    category: &str,
    guard: &NoteGuard,
) -> ActionOutcome {
    let refuse = |message: String| ActionOutcome { ok: false, notice: None, message };
    if let Err(e) = cap.allows(ActionKind::WriteSpace) {
        return refuse(e);
    }
    let category = if category.trim().eq_ignore_ascii_case("rule") { "constraint" } else { category };
    if let Some(reason) = guard.reason() {
        return match guard.drafts.as_ref().map(|drafts| drafts.stage_note(db, key, value, category)) {
            Some(Ok(())) => ActionOutcome {
                ok: true,
                notice: None,
                message: format!("Drafted {key} for the person to review. It is not saved yet. {reason}"),
            },
            Some(Err(e)) => refuse(format!("The note was not saved. {e}")),
            None => refuse(format!("The note was not saved. {reason}")),
        };
    }
    // Say this before the note counts against the room that is left.
    if let Err(e) = crate::memory::core_note_fits(key, value) {
        return refuse(e);
    }
    if let Some(full) = db.core_notes_full(key, value, category) {
        return refuse(full);
    }
    match db.save_core_note(key, value, category, crate::memory::Origin::Agent) {
        Ok(undo) => {
            db.append_audit(actor, "memory_delta_patch", "Saved a core note");
            let note = memory_updated_note(key);
            ActionOutcome {
                ok: true,
                message: note.clone(),
                notice: Some(MessageNotice { undo, ..MessageNotice::new("memory_saved", note) }),
            }
        }
        Err(e) => refuse(format!("Could not update memory: {e}")),
    }
}

/// Decides whether an agent may save a core note in this turn.
#[derive(Clone, Default)]
pub struct NoteGuard {
    /// The agent keeps its own notes and never writes the shared ones.
    pub separate: bool,
    /// Set once the turn has read files, web pages, tool results or other text
    /// that the owner may not have written.
    pub outside: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Where drafts wait for the owner. `None` when nobody can review them.
    pub drafts: Option<crate::agent_spaces::suggestions::Pending>,
}

impl NoteGuard {
    pub fn for_agent(db: &EvaDb) -> Self {
        Self {
            separate: db.agent.as_ref().is_some_and(|p| !p.options.shared_memory),
            // Someone else may have written a file that came with the question.
            outside: std::sync::Arc::new((!db.turn_files().is_empty()).into()),
            drafts: None,
        }
    }

    fn reason(&self) -> Option<&'static str> {
        if self.separate {
            Some("This agent keeps its own notes apart from the shared ones.")
        } else if self.outside.load(std::sync::atomic::Ordering::Relaxed) {
            Some("This answer read files, web pages or tool results, so a person has to check the note first.")
        } else {
            None
        }
    }
}

/// Tools whose results can hold text written by someone other than the owner.
/// A project file counts too, and so does a worker that reads files for the agent.
pub fn reads_outside_content(tool: &str) -> bool {
    matches!(tool, "read_page" | "search_web" | "use_plugin_tool" | "live_lookup" | "agent_screen" | "remote_sessions"
        | "run_command" | "read_file" | "search_files" | "list_dir" | "task" | "watch_video" | "look_on_computer" | "work_on_computer")
}

/// Save or update a Space page, writing the `eva_save_space` audit line.
pub fn save_space(
    db: &EvaDb,
    actor: &str,
    dot_id: &str,
    cap: CapabilityLevel,
    space: &str,
    title: &str,
    body: &str,
) -> ActionOutcome {
    if let Err(e) = cap.allows(ActionKind::WriteSpace) {
        return ActionOutcome {
            ok: false,
            notice: None,
            message: e,
        };
    }
    match db.upsert_space_page(None, space, title, body, dot_id) {
        Ok(_) => {
            db.append_audit(actor, "eva_save_space", &format!("{space}/{title}"));
            let note = space_page_saved_note(space, title);
            ActionOutcome {
                ok: true,
                message: note.clone(),
                notice: Some(MessageNotice::new("page_saved", note)),
            }
        }
        Err(e) => ActionOutcome {
            ok: false,
            notice: None,
            message: format!("Could not save space page: {e}"),
        },
    }
}

/// Outcome of queueing an outbound draft through the evidence gate.
#[derive(Clone, Debug)]
pub struct DraftOutcome {
    pub queued: bool,
    pub blocked: bool,
    pub dedupe_key: Option<String>,
    #[allow(dead_code)]
    pub verdict: Option<EvidenceVerdict>,
    pub notice: Option<MessageNotice>,
    pub message: String,
}

/// Queue an outbound draft for human review after running the evidence gate. Never sends directly.
/// `lanes` are the models of the turn that wrote it: no other one gets to read the text.
#[allow(clippy::too_many_arguments)]
pub fn queue_draft(
    lanes: &[eva_router::Lane],
    db: &EvaDb,
    actor: &str,
    dot_id: &str,
    cap: CapabilityLevel,
    title: &str,
    body: &str,
    execution_log: &str,
    on_checking: impl FnOnce(),
) -> DraftOutcome {
    if let Err(e) = cap.allows(ActionKind::QueueApprovalDraft) {
        return DraftOutcome {
            queued: false,
            blocked: false,
            dedupe_key: None,
            verdict: None,
            notice: None,
            message: e,
        };
    }
    let ev_in = EvidenceCheckInput {
        title: title.to_string(),
        diff_or_artifact: String::new(),
        execution_log: execution_log.to_string(),
        proposed_message: body.to_string(),
        run_id: None,
    };
    on_checking();
    let verdict = evidence_gate::run_evidence_gate_lanes(lanes, &ev_in);
    crate::runs::store_evidence_check(db, &verdict, title, "chat", actor, None, None);
    let annotated_body = annotated_draft_body(body, &verdict);
    let key = format!("draft:{}:{}", dot_id, uuid::Uuid::new_v4().simple());
    let blocked = verdict.verdict == "BLOCK" || !verdict.send_allowed;
    if db
        .enqueue_approval_if_new(&key, dot_id, "email_draft", title, &annotated_body, "{}")
        .unwrap_or(false)
    {
        db.append_audit(
            actor,
            "eva_queue_draft",
            &format!(
                "{title} gate={}({}%)",
                verdict.verdict, verdict.evidence_sufficiency_pct
            ),
        );
        let note = queued_draft_note(title, &verdict.verdict, verdict.evidence_sufficiency_pct);
        DraftOutcome {
            queued: true,
            blocked,
            dedupe_key: Some(key),
            verdict: Some(verdict),
            message: note.clone(),
            notice: Some(MessageNotice::new("draft_saved", note)),
        }
    } else {
        DraftOutcome {
            queued: false,
            blocked,
            dedupe_key: None,
            verdict: Some(verdict),
            notice: None,
            message: "Could not queue the draft for review.".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db(tag: &str) -> (std::path::PathBuf, EvaDb) {
        let dir = std::env::temp_dir().join(format!(
            "eva-actions-{tag}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        (dir, db)
    }

    #[test]
    fn patch_memory_writes_state_and_audit_and_enforces_capability() {
        let (dir, db) = temp_db("mem");

        let denied = patch_memory(
            &db,
            "owner",
            CapabilityLevel::ReadOnly,
            "timezone",
            "UTC",
            "fact",
            &NoteGuard::default(),
        );
        assert!(!denied.ok);
        assert!(denied.notice.is_none());

        // A note that is too long is refused, never cut. The agent hears why.
        let rule = format!("{} NEVER release without the owner saying go.", "Check every step. ".repeat(12));
        let long = patch_memory(&db, "owner", CapabilityLevel::DraftOnly, "release", &rule, "rule", &NoteGuard::default());
        assert!(!long.ok && long.notice.is_none() && long.message.contains("not saved") && long.message.contains("240"));
        assert!(!db.render_core_memory_yaml().contains("release:"));

        let res = patch_memory(
            &db,
            "owner",
            CapabilityLevel::DraftOnly,
            "timezone",
            "UTC",
            "fact",
            &NoteGuard::default(),
        );
        assert!(res.ok);
        assert_eq!(res.notice.as_ref().unwrap().kind, "memory_saved");
        assert!(db.render_core_memory_yaml().contains("timezone"));
        db.undo_core_note(res.notice.unwrap().undo.as_deref().unwrap()).unwrap();
        assert!(!db.render_core_memory_yaml().contains("timezone"));
        let audit = db.list_audit(10).unwrap();
        assert!(audit
            .iter()
            .any(|a| a.action == "memory_delta_patch" && a.detail == "Saved a core note"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_space_writes_page_and_audit_and_enforces_capability() {
        let (dir, db) = temp_db("space");

        let denied = save_space(
            &db,
            "owner",
            "eva",
            CapabilityLevel::ReadOnly,
            "Notes",
            "Weekly",
            "Body",
        );
        assert!(!denied.ok);
        assert!(denied.notice.is_none());

        let res = save_space(
            &db,
            "owner",
            "eva",
            CapabilityLevel::Orchestrator,
            "Notes",
            "Weekly",
            "Body text",
        );
        assert!(res.ok);
        assert_eq!(res.notice.as_ref().unwrap().kind, "page_saved");
        let audit = db.list_audit(10).unwrap();
        assert!(audit
            .iter()
            .any(|a| a.action == "eva_save_space" && a.detail == "Notes/Weekly"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn queue_draft_runs_evidence_gate_and_blocks_secret_hit() {
        let (dir, db) = temp_db("draft");
        let denied = queue_draft(
            &[],
            &db,
            "owner",
            "eva",
            CapabilityLevel::ReadOnly,
            "Status update",
            "All clear.",
            "user asked for update",
            || {},
        );
        assert!(!denied.queued);

        // Include an inline password literal so the deterministic scanner forces BLOCK.
        let res = queue_draft(
            &[],
            &db,
            "owner",
            "eva",
            CapabilityLevel::DraftOnly,
            "Credentials draft",
            "Use password=example-not-real to log in.",
            "user asked to draft login note",
            || {},
        );
        assert!(res.queued);
        assert!(res.blocked);
        let verdict = res.verdict.as_ref().unwrap();
        assert_eq!(verdict.verdict, "BLOCK");
        assert!(!verdict.send_allowed);
        assert!(res
            .notice
            .as_ref()
            .unwrap()
            .text
            .contains("held for manual review"));
        let approvals = db.list_approvals(10).unwrap();
        assert_eq!(approvals.len(), 1);
        assert_eq!(approvals[0].kind, "email_draft");
        assert!(approvals[0].body.contains("Held for your manual review"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delegate_forge_blocks_readonly_lane_and_low_capability() {
        let (dir, db) = temp_db("delegate");
        let cfg = EvaConfig::default();
        let params = DelegateForgeParams {
            task: "Add unit test".into(),
            ..Default::default()
        };
        let env = BinEnv::default();

        let ro = delegate_forge(
            &cfg,
            &db,
            "owner",
            CapabilityLevel::Orchestrator,
            true,
            &params,
            "start a run",
            &env,
            None,
            || {},
        );
        assert!(!ro.started);
        assert_eq!(ro.notice.as_ref().unwrap().text, BACKUP_MODEL_HANDOFF_BLOCKED_NOTE);

        let denied = delegate_forge(
            &cfg,
            &db,
            "owner",
            CapabilityLevel::DraftOnly,
            false,
            &params,
            "start a run",
            &env,
            None,
            || {},
        );
        assert!(!denied.started);
        assert_eq!(denied.notice.as_ref().unwrap().kind, "task_not_started");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
