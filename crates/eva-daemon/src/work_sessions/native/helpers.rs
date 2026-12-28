//! Helpers of a Work session with Eva Native. They read files and look things up side by side, with
//! the web and the apps of the session under its own approvals. Only the session edits and runs
//! commands. Each helper is a step of its own in the session.
use super::*;
use crate::harness_chat::tasks::{CurrentLane, Step, TaskTool, WAITS};
use eva_harness::ToolSecretHook;
use std::sync::{MutexGuard, TryLockError};

pub(super) fn tool(
    live: &Arc<LiveWorkSession>,
    cfg: &Arc<EvaConfig>,
    (plugins, pages, online): (&Option<Arc<WorkPlugins>>, &Arc<Pages>, bool),
    limit: Duration,
    lane: &CurrentLane,
    options: LaneModelOptions,
    secrets: &Arc<dyn ToolSecretHook>,
) -> TaskTool {
    let turn = Uuid::new_v4().simple().to_string();
    let shown = Arc::clone(live);
    let report = move |step: Step<'_>| {
        if shown.is_live() {
            let (kind, event) = event(&turn, &step, |text| shown.db.secrets_vault.scrub_output(text));
            shown.append_event(kind, event);
        }
    };
    let (live, cfg, plugins) = (Arc::clone(live), Arc::clone(cfg), plugins.clone());
    let pages = Arc::clone(pages);
    let steps = cfg.harness.max_steps;
    let named = plugins.as_ref().map(|plugins| plugins.prompt()).unwrap_or_default();
    TaskTool::reporting(Arc::clone(lane), ModelPurpose::Reasoning, options, Arc::clone(secrets), report).with_look_up(named, move |stop| {
        let apps = plugins.as_ref().map(|plugins| plugins.tools()).unwrap_or_default();
        web::tools(&live, &cfg, online, limit, stop, &pages).into_iter().chain(pages.watch(apps)).collect()
    }).with_turn_steps(steps)
}

/// What the session shows of one helper: a step that runs until the helper is done.
fn event(turn: &str, step: &Step<'_>, safe: impl Fn(&str) -> String) -> (&'static str, Value) {
    let task = crate::work_sessions::truncate_title(&safe(&eva_router::strip_thinking(step.task)), 120);
    let id = format!("helper_{turn}_{}", step.n);
    let text = match step.done {
        None if step.waits == Some(true) => format!("Helper {} {WAITS}: {task}", step.n),
        None => format!("Helper {}: {task}", step.n),
        Some(true) if step.incomplete => format!("Helper {} reached the step limit: {task}", step.n),
        Some(true) => format!("Helper {} is done: {task}", step.n),
        Some(false) => format!("Helper {} stopped without a result: {task}", step.n),
    };
    let mut event = json!({"tool_call_id": id, "tool_name": "task", "summary": text, "title": text, "model": step.model});
    crate::harness_chat::tasks::details(&mut event, step, safe);
    let Some(ok) = step.done else {
        return (if step.waits.is_some() || step.advanced() { "tool_update" } else { "tool_start" }, event);
    };
    event["is_error"] = json!(!ok);
    event["ok"] = json!(ok);
    if ok && step.incomplete {
        event["incomplete"] = json!(true);
    }
    event["text"] = json!(text);
    ("tool_end", event)
}

#[test]
fn a_partial_report_is_distinct_from_a_completed_or_failed_task() {
    let mut step = Step {
        n: 1, name: "", task: "private details", model: "local",
        waits: None, done: Some(true), incomplete: true, calls: 3, report: Some("private details"),
    };
    let read = |step: &Step<'_>| event("turn", step, |_| "Check the build".into());
    let (kind, partial) = read(&step);
    assert_eq!(kind, "tool_end");
    assert_eq!(partial["summary"], "Helper 1 reached the step limit: Check the build");
    assert!(!partial.to_string().contains("private details"));
    assert_eq!(partial["incomplete"], true);
    assert_eq!(partial["helper_report"], "Check the build");
    assert_eq!(partial["helper_calls"], 3);
    assert_eq!(partial["ok"], true);
    step.incomplete = false;
    let (_, complete) = read(&step);
    assert!(complete.get("incomplete").is_none());
    assert_eq!(complete["ok"], true);
    step.done = Some(false);
    let (_, stopped) = read(&step);
    assert_eq!(stopped["is_error"], true);
    assert!(stopped.get("incomplete").is_none());
    assert!(stopped.get("helper_report").is_none());
    step.done = None;
    let (kind, update) = read(&step);
    assert_eq!(kind, "tool_update");
    assert_eq!(update["helper_calls"], 3);
    assert!(update.get("helper_report").is_none());
}

/// Wait until no other question of this session stands. Waiting takes nothing from the time to
/// answer. `None` when the turn stopped meanwhile.
pub(super) fn my_turn<'a>(live: &'a LiveWorkSession, cancel: &AtomicBool) -> Option<MutexGuard<'a, ()>> {
    loop {
        if cancel.load(Ordering::Acquire) || !live.is_live() {
            return None;
        }
        match live.one_question.try_lock() {
            Ok(turn) => return Some(turn),
            Err(TryLockError::Poisoned(turn)) => return Some(turn.into_inner()),
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}
