//! Native sessions with explicitly reviewed project access. This adapter shares
//! the Rust tool loop with Chat and uses Work's own queue, decisions and log.
use super::{projects, LiveWorkSession, PendingApproval, TrustMode};
use crate::{
    config::EvaConfig,
    db::now_iso,
    router::ModelPurpose,
    work_policy::{self, ApprovalSubject},
};
use eva_harness::{
    ApprovalDecision, ApprovalGate, ApprovalPolicy, ApprovalRequest, HarnessConfig, HarnessEvent,
    StopReason, ToolKind, Workspace,
};
use eva_turns::{
    run_turn, ContextWindowStore, LaneEvent, LaneModelOptions, ToolRole, TurnError, TurnEvent,
    TurnRequest,
};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub(super) const REVIEW:&str="Choose a ready Eva Native model and a saved local project without an OS sandbox for project tools. You can also use messages only.";
const MOVED: &str =
    "The project folder or its access changed. Check the project and start a new session.";
const CANCELLED: &str = "This Work session stopped before the tool ran.";

pub(super) fn check_folder(path: &Path) -> Result<(), String> {
    if !projects::is_canonical_folder(path) || !path.is_dir() {
        return Err(MOVED.into());
    }
    Ok(())
}

#[derive(Debug)]
pub(super) struct Roots {
    project: crate::directory::Directory,
    tree: Option<crate::directory::Directory>,
}

impl Roots {
    pub(super) fn open(base: &Path, tree: Option<&Path>) -> Result<Self, String> {
        let open = |p: &Path| {
            check_folder(p)?;
            crate::directory::Directory::open(p).ok_or_else(|| MOVED.to_string())
        };
        Ok(Self {
            project: open(base)?,
            tree: tree.map(open).transpose()?,
        })
    }

    pub(super) fn key(&self) -> String {
        format!(
            "{}|{}",
            self.project.key(),
            self.tree.as_ref().map(|d| d.key()).unwrap_or_default()
        )
    }

    pub(super) fn reopen(db: &crate::db::EvaDb, row: &super::WorkSession) -> Result<Self, String> {
        let id = row.project_id.as_deref().ok_or(MOVED)?;
        let project = projects::get_project(db, id).ok().flatten().ok_or(MOVED)?;
        let roots = Self::open(
            Path::new(&project.folder),
            row.worktree.then(|| Path::new(&row.cwd)),
        )?;
        if row.native_identity != roots.key() {
            return Err(MOVED.into());
        }
        Ok(roots)
    }
}

pub(super) fn check_assignment_folder(live: &LiveWorkSession) -> Result<(), String> {
    let roots = live.native_roots.as_ref().ok_or(MOVED)?;
    let id = live.project_id.as_deref().ok_or(MOVED)?;
    let project = projects::get_project(&live.db, id)
        .ok()
        .flatten()
        .ok_or(MOVED)?;
    if !project.shown
        || project.sandbox_enabled != live.sandbox_enabled
        || live.advisor
        || live.worktree
        || live.cwd != project.folder
        || !roots.project.matches(&live.cwd)
    {
        return Err(MOVED.into());
    }
    check_folder(&live.cwd)
}

pub(super) fn check_project(live: &LiveWorkSession) -> Result<(), String> {
    let roots = live.native_roots.as_ref().ok_or(MOVED)?;
    let Some(id) = live.project_id.as_deref() else {
        return Err(MOVED.into());
    };
    let project = projects::get_project(&live.db, id)
        .ok()
        .flatten()
        .ok_or(MOVED)?;
    if !project.shown
        || project.sandbox_enabled
        || live.sandbox_enabled
        || !live.native_tools
        || live.advisor
    {
        return Err(MOVED.into());
    }
    let base = Path::new(&project.folder);
    check_folder(base)?;
    if !roots.project.matches(base) {
        return Err(MOVED.into());
    }
    if live.worktree {
        // A worktree lives in Eva's own folder and may only be this session's.
        if live.cwd != live.db.data_dir().join("worktrees").join(&live.id)
            || !live.cwd.join(".git").is_file()
        {
            return Err(MOVED.into());
        }
        check_folder(&live.cwd)?;
        if !roots
            .tree
            .as_ref()
            .is_some_and(|tree| tree.matches(&live.cwd))
        {
            return Err(MOVED.into());
        }
    } else if base != live.cwd {
        return Err(MOVED.into());
    }
    Ok(())
}

pub(super) struct Pending {
    id: String,
    reply: mpsc::SyncSender<bool>,
}

impl Pending {
    pub(super) fn resolve(self, id: &str, allow: bool) -> bool {
        id == self.id && self.reply.try_send(allow).is_ok()
    }
}

fn trusted_words(request: &ApprovalRequest) -> Option<String> {
    // Native commands are argv, not shell text. Evaluate only the plain subset
    // we can translate losslessly, otherwise ask about the exact arguments.
    let a = &request.arguments;
    let program = a.get("program")?.as_str()?;
    if program.contains(['/', '\\', ':']) || program.starts_with(['.', '-']) {
        return None;
    }
    let mut parts = vec![program];
    if let Some(args) = a.get("args") {
        for arg in args.as_array()? {
            parts.push(arg.as_str()?);
        }
    }
    if a.get("cwd").is_some_and(|s| s.as_str() != Some("."))
        || parts.iter().any(|s| {
            s.is_empty()
                || s.len() > 512
                || !s
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-/:=+@".contains(&c))
        })
    {
        return None;
    }
    Some(parts.join(" "))
}

pub(crate) fn smart_reason(
    req: &ApprovalRequest,
    folder: &Path,
    mode: TrustMode,
) -> Option<(String, bool)> {
    if mode == TrustMode::Turbo {
        return None;
    }
    if mode == TrustMode::Strict {
        return Some(("Ask before every change and command.".into(), false));
    }
    let args = &req.arguments;
    let mut subject = ApprovalSubject::default();
    match (req.tool_name.as_str(), req.kind) {
        ("write_file" | "edit_file", ToolKind::FileWrite) => {
            let Some(path) = args
                .get("path")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty() && s.trim() == *s && !s.contains(['\n', '\r']))
            else {
                return Some(("Review the file path.".into(), false));
            };
            subject.paths.push(path.to_string());
            if req.tool_name == "write_file"
                && args
                    .get("content")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty())
            {
                return Some(("This could clear the file.".into(), true));
            }
        }
        ("run_command", ToolKind::Command) => {
            subject.command = trusted_words(req);
            if subject.command.is_none() {
                return Some((
                    "Review the program, arguments and working folder.".into(),
                    false,
                ));
            }
        }
        _ => return Some(("Review this tool before it runs.".into(), false)),
    }
    let assessment = work_policy::assess(&req.tool_name, &subject, folder);
    if let Some(f) = assessment
        .findings
        .iter()
        .find(|f| f.irreversible)
        .or_else(|| assessment.findings.first())
    {
        return Some((f.reason.to_string(), f.irreversible));
    }
    match req.kind {
        ToolKind::FileWrite if mode == TrustMode::ExperiencedEngineer => None,
        ToolKind::Command if assessment.recognised_safe => None,
        ToolKind::Command => Some((
            "This command is outside recognised project checks.".into(),
            false,
        )),
        _ => Some(("Ask before editing a file.".into(), false)),
    }
}

// The file preview lives only with a pending decision. Never copy a file
// body into the Work event feed, replay, or audit trail.
fn change_preview(req: &ApprovalRequest) -> String {
    fn excerpt(value: &str) -> String {
        let mut sample: String = value.chars().take(4000).collect();
        if sample.len() < value.len() {
            sample.push_str("\n… (excerpt)");
        }
        if sample.is_empty() {
            "(empty)".into()
        } else {
            sample
        }
    }
    let text = |key: &str| {
        req.arguments
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
    };
    if req.tool_name == "edit_file" {
        format!(
            "Replace\n{}\n\nWith\n{}",
            excerpt(text("old_text")),
            excerpt(text("new_text"))
        )
    } else {
        let value = text("content");
        format!("File contents ({} bytes)\n{}", value.len(), excerpt(value))
    }
}

fn permit(live: &LiveWorkSession, cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) || !live.is_live() {
        return Err(CANCELLED.into());
    }
    super::assignment::check(live)?;
    check_project(live)
}

pub(super) fn approve(
    live: &LiveWorkSession,
    req: &ApprovalRequest,
    cancel: &AtomicBool,
) -> ApprovalDecision {
    let deny = |why: &str| ApprovalDecision::Deny(Some(why.into()));
    if let Err(m) = permit(live, cancel) {
        return deny(&m);
    }
    let level = eva_worklevel::current_level(&live.db.data_dir());
    let mode = live.trust_mode.clamped_to(level);
    let review = smart_reason(req, &live.cwd, mode);
    let safe = |s: &str| live.db.secrets_vault.scrub_output(s);
    let raw = req.arguments.to_string();
    let review = if mode != TrustMode::Turbo && live.db.secrets_vault.unsafe_for_memory(&raw) {
        Some(("This request may use a secret.".into(), false))
    } else {
        review
    };
    let Some((reason, irreversible)) = review else {
        live.append_event(
            "status",
            json!({"state":"auto_allowed","tool_name":req.tool_name,
            "text":format!("Allowed {} under the session’s access settings.",req.tool_name)}),
        );
        return ApprovalDecision::Allow;
    };

    let id = format!("native_{}", Uuid::new_v4().simple());
    let command = (req.kind == ToolKind::Command).then(|| safe(&raw));
    let path = req.arguments.get("path").and_then(Value::as_str).map(safe);
    // Keep an approval useful without putting a whole file into the event log.
    let detail = if req.kind == ToolKind::Command {
        if raw.len() > 8192 {
            return deny("Use a smaller command so the full arguments can be reviewed.");
        }
        safe(&raw)
    } else {
        safe(&req.summary)
    };
    let mut pa = PendingApproval {
        request_id: id.clone(),
        tool_name: req.tool_name.clone(),
        title: "Review a project action".into(),
        summary: safe(&req.summary),
        detail,
        command,
        path,
        reason,
        irreversible,
        options: vec!["Allow once".into(), "Deny".into()],
        outside_folder: false,
        grant: None,
        session_allow_key: None,
        created_at: now_iso(),
    };
    let event = json!(pa);
    if req.kind == ToolKind::FileWrite {
        pa.detail = if live.db.secrets_vault.unsafe_for_memory(&raw) {
            "Preview hidden because the change may contain a secret.".into()
        } else {
            safe(&change_preview(req))
        };
    }
    let (reply, receiver) = mpsc::sync_channel(1);
    {
        let mut inner = live.inner.lock().unwrap_or_else(|p| p.into_inner());
        if cancel.load(Ordering::Acquire)
            || inner.status != "running"
            || inner.native_decision.is_some()
        {
            return deny(CANCELLED);
        }
        inner.native_decision = Some(Pending {
            id: id.clone(),
            reply,
        });
        inner.pending_approvals.push(pa.clone());
        live.apply_status(&mut inner, "needs_you", None, None);
        live.append_event("approval_request", event);
    }
    let started = Instant::now();
    loop {
        match receiver.recv_timeout(Duration::from_millis(100)) {
            Ok(false) => return deny("The user declined this action"),
            Ok(true) => {
                return match permit(live, cancel) {
                    Ok(()) => ApprovalDecision::Allow,
                    Err(m) => deny(&m),
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return deny(CANCELLED),
            Err(mpsc::RecvTimeoutError::Timeout)
                if !cancel.load(Ordering::Acquire)
                    && live.is_live()
                    && started.elapsed() < Duration::from_secs(900) =>
            {
                continue
            }
            _ => {
                live.expire_pending("the approval expired or the session stopped");
                live.refresh_status_from_pending();
                return deny("The approval timed out or the session stopped.");
            }
        }
    }
}

const SYSTEM:&str = "You are Eva Native in a project Work session. Use the available file and command tools to inspect the project, do the work, and verify it. Start by reading the relevant files and project instructions. Keep user changes intact. Use only the capabilities actually provided. Never invent tool results, assume permission, or retry a declined action by another route. When finished, describe the changes, checks you ran, and any unresolved issues.";

fn turn(
    live: Arc<LiveWorkSession>,
    cfg: Arc<EvaConfig>,
    prompt: String,
    cancel: Arc<AtomicBool>,
) -> Result<String, String> {
    permit(&live, &cancel)?;
    let dir = live.db.data_dir();
    let lanes = super::native_tool_lanes(&cfg, &live.db, &live.preset)?;
    let purpose = ModelPurpose::Reasoning;
    let workspace = Workspace::new(&live.cwd).map_err(|_| MOVED.to_string())?;
    let named = live
        .assignment
        .as_ref()
        .map(|a| a.role(&live.db))
        .transpose()?
        .flatten();
    let mut system = format!(
        "{SYSTEM}\n\n{}",
        crate::harness_chat::UNTRUSTED_CONTENT_INSTRUCTION
    );
    let dot = live
        .assignment
        .as_ref()
        .map(|a| a.agent_id.as_str())
        .filter(|id| !id.is_empty())
        .unwrap_or("eva");
    let (agent, role, cap) = if let Some(spec) = named {
        system.push_str("\n\n");
        system.push_str(&spec.prompt);
        if spec.role == ToolRole::ReadOnly {
            system.push_str(
                "\nThis assignment is read-only. Report findings without attempting changes.",
            );
        }
        (Some(spec.prefs), spec.role, spec.cap)
    } else {
        let prefs = crate::agent_spaces::load(&live.db, "eva")
            .map_err(|_| "Could not check the agent’s skill settings. Refresh and try again.")?;
        (
            prefs,
            ToolRole::FullAccess,
            crate::policy::CapabilityLevel::Orchestrator,
        )
    };
    let scope = crate::agent_spaces::effective_scope(agent.as_ref(), None, None);
    // Session ids are generated by Work and never accepted from a launch.
    let mut session = crate::harness_chat::open_or_replay_session(
        &dir.join("work-native"),
        &live.id,
        &live.cwd,
        &system,
        &[],
    )
    .map_err(|_| "Could not open this Work session’s conversation. Check the data folder.")?;
    let store = ContextWindowStore::open(&dir).unwrap_or_else(|_| ContextWindowStore::in_memory());
    let ask = Arc::clone(&live);
    let stop = Arc::clone(&cancel);
    let check = Arc::clone(&live);
    let stopped = Arc::clone(&cancel);
    let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, move |request| {
        approve(&ask, request, &stop)
    })
    .with_scope_check(move || permit(&check, &stopped));
    let meter = crate::agent_usage::Meter::default();
    let mut skills = crate::market::available_skills(
        &cfg,
        &live.db,
        dot,
        cap,
        &live.cwd,
        scope.as_ref().map(|s| s.skills.as_slice()),
        agent.as_ref(),
        false,
    );
    meter.track(&mut skills);
    let request = TurnRequest {
        lanes: &lanes,
        purpose,
        workspace,
        role,
        harness_config: HarnessConfig {
            max_steps: 48,
            system_prompt: Some(system),
            secret_hook: Some(Arc::new(crate::secrets::DaemonToolSecretHook::new(
                &live.db, &prompt,
            ))),
            usage_observer: Some(meter.observer()),
            ..Default::default()
        },
        user_input: prompt,
        lane_options: LaneModelOptions {
            default_answer_budget: 8192,
            context_window: agent.as_ref().and_then(|p| p.context_window()),
            ..Default::default()
        },
        extra_tools: Vec::new(),
        extra_skills: skills,
    };
    let mut running = String::new();
    let mut emit = |ev: &TurnEvent| {
        if cancel.load(Ordering::Acquire) || !live.is_live() {
            return;
        }
        let (kind, payload) = match ev {
            TurnEvent::Lane(LaneEvent::LaneStarted {
                model, read_only, ..
            }) => {
                running.clear();
                (
                    "status",
                    json!({"state":"routing","text":format!("Using {model}{}",if *read_only{" · Read only"}else{""}),"model":model}),
                )
            }
            TurnEvent::Lane(LaneEvent::LaneChanged { message, .. })
            | TurnEvent::Harness(HarnessEvent::ModelRetrying { message, .. }) => {
                ("status", json!({"state":"retrying","text":message}))
            }
            TurnEvent::Harness(HarnessEvent::ToolStarted {
                tool_call_id,
                name,
                summary,
            }) => {
                // Save whole messages so redaction never splits a secret over two deltas.
                if !running.trim().is_empty() {
                    live.append_event(
                        "text_delta",
                        json!({"delta":format!("{}\n\n",running.trim())}),
                    );
                }
                running.clear();
                (
                    "tool_start",
                    json!({"tool_call_id":tool_call_id,"tool_name":name,"summary":summary,"title":summary}),
                )
            }
            TurnEvent::Harness(HarnessEvent::ToolFinished {
                tool_call_id,
                name,
                summary,
                ok,
            }) => (
                "tool_end",
                json!({"tool_call_id":tool_call_id,"tool_name":name,"is_error":!ok,"ok":ok,"summary":summary,"text":summary}),
            ),
            TurnEvent::Harness(HarnessEvent::TextDelta { text }) => {
                running.push_str(text);
                return;
            }
            TurnEvent::Harness(HarnessEvent::ContextCompacted { .. }) => (
                "status",
                json!({"state":"compacted","text":"Shortened the working context to keep going. The session history is still here."}),
            ),
            _ => return,
        };
        live.append_event(kind, payload);
    };
    let result = run_turn(request, &mut session, &store, &mut gate, &cancel, &mut emit);
    meter.finish(&live.db, dot);
    permit(&live, &cancel)?;
    let response=result.map_err(|e|{
        if let TurnError::FailedAfterOutput{..}=e {
            let hint=e.model_notice().unwrap_or("The model stopped responding.");
            return format!("{hint} Check the work already done before continuing.");
        }
        e.model_notice().unwrap_or(match e{
            TurnError::NoUsableLane{..}=>"The selected model did not answer. Check the model and its connection in Models.",
            TurnError::Cancelled=>CANCELLED,
            _=>"Could not finish this Work turn. Check the project and the session folder.",
        }).to_string()
    })?;
    if response.turn.stop_reason == StopReason::Cancelled {
        return Err(CANCELLED.into());
    }
    let text = &response.turn.answer;
    if !text.trim().is_empty() {
        live.append_event(
            "text_delta",
            json!({"delta":text,"model":response.model_used}),
        );
    }
    if response.turn.limit_reached || response.turn.stop_reason != StopReason::Completed {
        return Err(
            "The model reached this turn’s limit. Ask Eva to continue from its last step.".into(),
        );
    }
    if text.trim().is_empty() {
        return Err(
            "The model ended without an answer. Review the tool results before continuing.".into(),
        );
    }
    Ok(response.model_used)
}

// Interrupting must stop the actual harness and expire any pending approval
// before the next queued turn opens the same transcript.
pub(super) async fn run(
    live: &Arc<LiveWorkSession>,
    cfg: &Arc<EvaConfig>,
    prompt: String,
    interrupts: &mut tokio::sync::mpsc::UnboundedReceiver<()>,
    stop: &mut tokio::sync::mpsc::UnboundedReceiver<()>,
) -> bool {
    let cancel = Arc::new(AtomicBool::new(false));
    let handle = Arc::clone(&cancel);
    let session = Arc::clone(live);
    let cfg = Arc::clone(cfg);
    let mut worker = tokio::task::spawn_blocking(move || turn(session, cfg, prompt, handle));
    let stopped = tokio::select! {
        result=&mut worker=>{
            if live.is_live(){
                match result{
                    Ok(Ok(model))=>{live.append_event("turn_end",json!({"status":"completed","model":model}));}
                    _=>{
                        let msg=result.ok().and_then(Result::err).unwrap_or_else(||"The project tool loop stopped unexpectedly.".into());
                        live.append_event("error",json!({"message":msg}));
                        live.append_event("turn_end",json!({"status":"error"}));
                    }
                }
            }
            return !live.is_live();
        }
        _=interrupts.recv()=>false,
        _=stop.recv()=>true,
    };
    cancel.store(true, Ordering::Release);
    live.expire_pending("the turn was stopped");
    let _ = worker.await;
    if live.is_live() {
        live.append_event("turn_end", json!({"status":"aborted"}));
    }
    stopped || !live.is_live()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn smart_project_choices_consider_exact_paths_and_argv() {
        let temp = std::env::temp_dir().join(format!("eva-policy-{}", Uuid::new_v4().simple()));
        std::fs::create_dir(&temp).unwrap();
        let base = projects::canonicalize_clean(&temp).unwrap();
        let file = |path: &str, content: &str| ApprovalRequest {
            tool_name: "write_file".into(),
            kind: ToolKind::FileWrite,
            summary: String::new(),
            arguments: json!({"path":path,"content":content}),
        };
        let cmd = |program: &str, args: &[&str]| ApprovalRequest {
            tool_name: "run_command".into(),
            kind: ToolKind::Command,
            summary: String::new(),
            arguments: json!({"program":program,"args":args}),
        };
        let smart = |r: &ApprovalRequest| smart_reason(r, &base, TrustMode::ExperiencedEngineer);
        let write = file("project.txt", "Hello");
        let test = cmd("cargo", &["test"]);
        assert!(smart(&write).is_none());
        assert_eq!(smart(&test), None);
        for risky in [
            file("../outside.txt", "Text"),
            file(".env", "Text"),
            file("src.rs", "  "),
            cmd("git", &["push"]),
            cmd("npm", &["install"]),
            cmd("./cargo", &["test"]),
            cmd("node", &["-e", "x()"]),
            cmd("cargo", &["test", "--", "two words"]),
            cmd("unknown", &[]),
            cmd("git", &["status", "&&", "git", "push"]),
        ] {
            assert!(smart(&risky).is_some(), "{:?}", risky.arguments);
        }
        assert!(smart_reason(&write, &base, TrustMode::Ask).is_some());
        assert!(smart_reason(&test, &base, TrustMode::Strict).is_some());
        assert!(smart_reason(&write, &base, TrustMode::Turbo).is_none());
        assert_eq!(
            TrustMode::parse("smart").unwrap(),
            TrustMode::ExperiencedEngineer
        );
        std::fs::remove_dir(temp).unwrap();
    }
}
