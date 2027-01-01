//! Workbench CLI (`wb v1.8.0+`) Plugin Adapter.
//!
//! Clean, decoupled integration over `wb`'s read-only JSON surfaces (`wb status --json`,
//! `wb watch-events --once --json`, `wb doctor --json`) and explicit owner-approved actions
//! (`wb run --bg`; `wb approve` / `wb reject` via `approvals_exec`).

use std::process::{Command, Stdio};

use eva_worklevel::WorkLevel;
use serde_json::{json, Value};

use crate::config::WorkbenchPluginConfig;
use crate::db::EvaDb;

fn run_wb_json(wb_bin: &str, args: &[&str]) -> Result<Value, String> {
    let mut cmd = Command::new(wb_bin);
    crate::hide_console_window(&mut cmd);
    let out = cmd
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Failed invoking `{wb_bin}`: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("`{wb_bin} {}` failed: {err}", args.join(" ")));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str::<Value>(stdout.trim())
        .map_err(|e| format!("Invalid JSON from `{wb_bin}`: {e}"))
}

pub fn fetch_wb_status(cfg: &WorkbenchPluginConfig) -> Value {
    match run_wb_json(&cfg.wb_bin, &["status", "--json"]) {
        Ok(v) => v,
        Err(e) => json!({ "error": e, "instances": [] }),
    }
}

/// `can_recheck` of one run in `wb status <id> --json`: wb can check its finished work again and
/// deliver it without building. False when wb does not say so (an older wb) or cannot be asked.
fn wb_can_recheck(wb_bin: &str, run_id: &str) -> bool {
    run_wb_json(wb_bin, &["status", run_id, "--json"]).is_ok_and(|v| v["instance"]["can_recheck"].as_bool() == Some(true))
}

pub fn fetch_wb_doctor(cfg: &WorkbenchPluginConfig, profile: &str) -> Value {
    match run_wb_json(&cfg.wb_bin, &["doctor", "--profile", profile, "--json"]) {
        Ok(v) => v,
        Err(e) => json!({ "error": e }),
    }
}

/// Plain title for a Workbench inbox card.
pub fn workbench_card_title(category: &str, run_id: &str, repo: &str) -> String {
    let prefix = match category {
        "pending_approval" => "Approval needed",
        "stall_detected" => "Run stalled",
        _ => "Run failed",
    };
    if repo.trim().is_empty() {
        format!("{prefix}: {run_id}")
    } else {
        format!("{prefix}: {run_id} ({repo})")
    }
}

fn clean_one_line_reason(reason: &str) -> String {
    let trimmed = reason.trim();
    let stripped = if let Some(rest) = trimmed.strip_prefix('[') {
        rest.find(']').map(|i| rest[i + 1..].trim()).unwrap_or(trimmed)
    } else {
        trimmed
    };
    let one_line = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.is_empty() {
        return "the check did not pass.".to_string();
    }
    if !crate::evidence_gate::scan_deterministic_secrets(&one_line).is_empty() {
        return "details hidden because the output may contain a secret; inspect the run locally.".to_string();
    }
    let cleaned = one_line
        .replace("terminal failure", "failure")
        .replace("Terminal failure", "Failure")
        .replace("TERMINAL FAILURE", "failure");
    cleaned.chars().take(200).collect()
}

/// Plain-language body for a failed Workbench run card and notice (never says "terminal failure").
pub fn format_failure_card_body(run_id: &str, repo: &str, reason: &str) -> String {
    let where_part = if repo.trim().is_empty() {
        format!("Run {run_id}")
    } else {
        format!("Run {run_id} in {repo}")
    };
    let one_line = clean_one_line_reason(reason);
    format!(
        "{where_part} ended without delivering.\nReason: {one_line}\nInspect with `wb status {run_id}` or resume with `wb resume {run_id} --approve`."
    )
}

fn close_resolved_failure_cards(db: &EvaDb, pending_ids: &[String], instances: &[Value]) -> Result<(), String> {
    if pending_ids.is_empty() {
        return Ok(());
    }
    for inst in instances {
        let Some(id) = inst.get("instance_id").and_then(|v| v.as_str()) else {
            continue;
        };
        if !pending_ids.iter().any(|p| p == id) {
            continue;
        }
        let st = inst.get("status").and_then(|v| v.as_str()).unwrap_or("");
        if matches!(st, "completed" | "merged") {
            let note = format!("Closed automatically: run {id} has since {st}.");
            if db.close_pending_wb_failure_cards(id, &note)? > 0 {
                db.append_audit("sentinel", "close_wb_failure_card", &format!("{id}: {note}"));
            }
        }
    }
    Ok(())
}

// ------------------------------------------------------------------------------------------------
// "Job finished" notices for jobs Eva launched
// ------------------------------------------------------------------------------------------------

/// The line a "job finished" notice ends with, before the run id: where to look at the result.
pub const FINISHED_LOOK_HINT: &str = "Open Runs in the Eva app to see what it did.";
/// Notice kind of the chat message posted when a job Eva launched has finished.
pub const TASK_FINISHED_KIND: &str = "task_finished";
/// Launches older than this are not paired with wb's runs any more.
pub(crate) const FINISHED_NOTICE_MAX_AGE_DAYS: i64 = 7;
/// A wb run is the job of a launch record only when it started this close to the record (guards
/// against a reused process id).
const LAUNCH_START_TOLERANCE_SECS: f64 = 300.0;
/// Characters of the task shown in a notice.
const FINISHED_TASK_CHARS: usize = 80;

/// One launch Eva recorded (see `route::record_launch`): for the "job finished" notice,
/// `check_runs` and `send_file`.
#[derive(Clone, Debug, Default)]
pub(crate) struct LaunchRecord {
    pub id: String,
    pub created: f64,
    pub pid: Option<i64>,
    /// The folder the run was started in, as recorded (wb's own `repo` field is a name only).
    pub repo: String,
    pub dot_id: Option<String>,
    pub thread_id: Option<String>,
    /// wb's instance id, stored the first time the launch was paired with its run. From then on
    /// the run is found by this id, also after `wb resume` or `wb approve` moved it to a new process.
    pub run_id: Option<String>,
}

impl LaunchRecord {
    /// The wb run this launch started, if wb still lists it: by the stored run id when there is
    /// one, else by process id and start time (see [`run_for_pid_at`]).
    pub(crate) fn run<'a>(&self, instances: &'a [Value]) -> Option<&'a Value> {
        match self.run_id.as_deref().filter(|r| !r.is_empty()) {
            Some(run_id) => instances.iter().find(|i| i["instance_id"].as_str() == Some(run_id)),
            None => self.pid.and_then(|pid| run_for_pid_at(pid, self.created, instances)),
        }
    }
}

const LAUNCH_COLS: &str = "id, created_at, pid, repo, dot_id, thread_id, run_id";

fn launch_from(r: &rusqlite::Row) -> rusqlite::Result<LaunchRecord> {
    Ok(LaunchRecord {
        id: r.get(0)?,
        created: crate::runs::parse_iso(&r.get::<_, String>(1)?).unwrap_or(0.0),
        pid: r.get(2)?,
        repo: r.get(3)?,
        dot_id: r.get(4)?,
        thread_id: r.get(5)?,
        run_id: r.get(6)?,
    })
}

fn launches_since_cutoff(db: &EvaDb, filter: &str, order: &str) -> Result<Vec<LaunchRecord>, String> {
    let conn = db.open_conn()?;
    let cutoff = (chrono::Utc::now() - chrono::Duration::days(FINISHED_NOTICE_MAX_AGE_DAYS))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let mut stmt = conn
        .prepare(&format!("SELECT {LAUNCH_COLS} FROM run_launches WHERE created_at >= ?1 {filter} ORDER BY {order}"))
        .map_err(|e| format!("reading launch records failed: {e}"))?;
    let rows = stmt.query_map([cutoff], launch_from).map_err(|e| format!("reading launch records failed: {e}"))?;
    Ok(rows.flatten().collect())
}

/// Launch records of the last [`FINISHED_NOTICE_MAX_AGE_DAYS`] days that can be paired with a
/// run (a process id or a run id) and have no finished notice yet.
fn open_launches(db: &EvaDb) -> Result<Vec<LaunchRecord>, String> {
    launches_since_cutoff(db, "AND finished_notice_at IS NULL AND (pid IS NOT NULL OR run_id IS NOT NULL)", "created_at")
}

/// Launches recorded in the last [`FINISHED_NOTICE_MAX_AGE_DAYS`] days, newest first, whether or
/// not their finished notice went out.
pub(crate) fn recent_launches(db: &EvaDb) -> Result<Vec<LaunchRecord>, String> {
    launches_since_cutoff(db, "", "created_at DESC, rowid DESC")
}

/// Stores the run id of each launch paired with its run for the first time (by process id and
/// start time), so later pairings no longer depend on the process id. Updates `launches` too.
pub(crate) fn remember_run_ids(db: &EvaDb, launches: &mut [LaunchRecord], instances: &[Value]) {
    for launch in launches.iter_mut().filter(|l| l.run_id.is_none()) {
        let Some(run_id) = launch.run(instances).and_then(|i| i["instance_id"].as_str()).filter(|r| !r.is_empty()) else {
            continue;
        };
        let run_id = run_id.to_string();
        if remember_run_id(db, &launch.id, &run_id) {
            launch.run_id = Some(run_id);
        }
    }
}

pub(crate) fn remember_run_id(db: &EvaDb, key: &str, run_id: &str) -> bool {
    let stored = db.open_conn().and_then(|c| {
        c.execute("UPDATE run_launches SET run_id = ?1 WHERE id = ?2 AND run_id IS NULL", rusqlite::params![run_id, key])
            .map_err(|e| e.to_string())
    });
    match stored {
        Ok(_) => true,
        Err(e) => {
            eprintln!("eva-d: storing the run id of launch {key} failed: {e}");
            false
        }
    }
}

/// Marks a launch's finished notice as settled; `true` only for the one caller that changed it,
/// so a second poll (or a restart) never delivers the same notice again.
fn settle_launch(db: &EvaDb, launch_id: &str) -> Result<bool, String> {
    let conn = db.open_conn()?;
    let n = conn
        .execute(
            "UPDATE run_launches SET finished_notice_at = ?1 WHERE id = ?2 AND finished_notice_at IS NULL",
            rusqlite::params![crate::db::now_iso(), launch_id],
        )
        .map_err(|e| format!("marking the launch record failed: {e}"))?;
    Ok(n == 1)
}

/// Marks every other open record of the same run as settled, so a run with several records
/// (one per `wb resume`) is announced once.
fn settle_other_launches_of_run(db: &EvaDb, run_id: &str) {
    if run_id.is_empty() {
        return;
    }
    if let Ok(conn) = db.open_conn() {
        let _ = conn.execute(
            "UPDATE run_launches SET finished_notice_at = ?1 WHERE run_id = ?2 AND finished_notice_at IS NULL",
            rusqlite::params![crate::db::now_iso(), run_id],
        );
    }
}

pub(crate) fn json_secs(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

/// The wb run started by process `pid` closest to `created` (epoch seconds), within
/// [`LAUNCH_START_TOLERANCE_SECS`]. How a launch is paired with its run before its run id is known.
pub(crate) fn run_for_pid_at(pid: i64, created: f64, instances: &[Value]) -> Option<&Value> {
    instances
        .iter()
        .filter(|i| i["pid"].as_i64().or_else(|| json_secs(&i["pid"]).map(|p| p as i64)) == Some(pid))
        .filter_map(|i| json_secs(&i["started_at"]).map(|s| (i, (s - created).abs())))
        .filter(|(_, gap)| *gap <= LAUNCH_START_TOLERANCE_SECS)
        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(i, _)| i)
}

/// The id of the run that was just started. It exists a moment after the program that works on it,
/// so this waits for it a little.
pub fn id_of_started(wb_bin: &str, output: &str) -> Option<String> {
    if let Some(id) = extract_run_id(output) {
        return Some(id);
    }
    let (pid, started) = (crate::route::pid_of(output)?, crate::runs::now_epoch());
    for _ in 0..12 {
        let listed = run_wb_json(wb_bin, &["status", "--json"]).ok()?;
        if let Some(run) = run_for_pid_at(pid, started, listed["instances"].as_array()?) {
            return run["instance_id"].as_str().map(str::to_string);
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    None
}

/// The task as one short line: first non-empty line, at most [`FINISHED_TASK_CHARS`] characters.
/// Empty when there is no task or the line may hold a secret.
pub(crate) fn task_line(task: &str) -> String {
    let first = task.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let line = first.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() || !crate::evidence_gate::scan_deterministic_secrets(&line).is_empty() {
        return String::new();
    }
    if line.chars().count() <= FINISHED_TASK_CHARS {
        line
    } else {
        format!("{}…", line.chars().take(FINISHED_TASK_CHARS).collect::<String>().trim_end())
    }
}

/// How a finished run was checked (the same reading as the Runs view's verification label).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Checked {
    Passed,
    /// The run ended without a check having run (`stage_label` "UNVERIFIED" or `check=not_run`).
    NotRun,
    Failed,
    /// wb reported no check result.
    Unknown,
}

pub(crate) fn checked_of(inst: &Value) -> Checked {
    let label = inst["stage_label"].as_str().unwrap_or("");
    if label.trim().eq_ignore_ascii_case("UNVERIFIED") {
        return Checked::NotRun;
    }
    let tag = crate::runs::parse_distil_tag(inst["bubble"].as_str().unwrap_or(""));
    match crate::runs::verification("done", label, tag.as_ref())["state"].as_str() {
        Some("verified") => Checked::Passed,
        Some("failed") => Checked::Failed,
        _ if tag.as_ref().is_some_and(|t| t.check == "not_run") => Checked::NotRun,
        _ => Checked::Unknown,
    }
}

/// One sentence on how a finished run was checked (the "job finished" notice and `check_runs`).
pub(crate) fn checks_sentence(checked: Checked) -> &'static str {
    match checked {
        Checked::Passed => "Its checks passed.",
        Checked::NotRun => "No check ran before it ended, so look over the result before you use it.",
        Checked::Failed => "Its check did not pass, so look over the result before you use it.",
        Checked::Unknown => "Eva could not tell whether its checks ran, so look over the result before you use it.",
    }
}

/// The notice of a finished job: (message text, short notice line). Plain words first, the run id
/// last as a reference. Never contains paths, addresses or environment values: the folder is shown
/// by its name only.
pub fn finished_notice_text(inst: &Value, launch_repo: &str) -> (String, String) {
    let repo_src = if launch_repo.trim().is_empty() { inst["repo"].as_str().unwrap_or("") } else { launch_repo };
    let folder = crate::route::repo_name(repo_src);
    let run_id = inst["instance_id"].as_str().unwrap_or("");
    let checked = checked_of(inst);
    let merged = inst["status"].as_str() == Some("merged");
    let task = task_line(inst["task"].as_str().unwrap_or(""));
    let took = match (json_secs(&inst["started_at"]), json_secs(&inst["updated_at"])) {
        (Some(s), Some(u)) if u > s => Some(crate::runs::duration_words((u - s) as u64)),
        _ => None,
    };

    let where_part = if folder.is_empty() { String::new() } else { format!(" in {folder}") };
    let state_part = match checked {
        Checked::Passed | Checked::Unknown => "has finished",
        Checked::NotRun => "has finished, not checked",
        Checked::Failed => "has finished, but its check did not pass",
    };
    let mut head = format!("The job{where_part} {state_part}");
    if task.is_empty() {
        head.push('.');
    } else {
        head.push_str(": ");
        head.push_str(&task);
    }
    let mut sentences: Vec<String> = Vec::new();
    if let Some(t) = &took {
        sentences.push(format!("It took {t}."));
    }
    sentences.push(checks_sentence(checked).to_string());
    if merged {
        sentences.push("The change was merged.".to_string());
    }
    let detail = sentences.join(" ");
    let mut text = format!("{head}\n{detail}\n{FINISHED_LOOK_HINT}");
    if !run_id.is_empty() {
        text.push_str(&format!("\nRun: {run_id}"));
    }
    let short = match checked {
        Checked::Passed | Checked::Unknown => format!("Job finished{where_part}."),
        Checked::NotRun => format!("Job finished{where_part}, not checked."),
        Checked::Failed => format!("Job finished{where_part}, check did not pass."),
    };
    (text, short)
}

/// For each open launch whose wb run has ended: a run that completed or merged gets one message
/// in the chat it was started from (when known) and one Telegram note (returned); a run that
/// failed or stopped is settled silently (failures raise their own cards). Runs still going are
/// left for a later poll.
/// With `pictures` (the private folders, given only when Telegram is set up), a job that made
/// pictures also gets one card offering them (see `job_files::offer_job_pictures`); its notes come
/// back second.
fn post_finished_notices(db: &EvaDb, open: &[LaunchRecord], instances: &[Value], pictures: Option<&[String]>) -> Result<(Vec<String>, Vec<String>), String> {
    let mut notes = Vec::new();
    let mut picture_notes = Vec::new();
    for launch in open {
        let Some(inst) = launch.run(instances) else {
            continue;
        };
        let status = inst["status"].as_str().unwrap_or("");
        match crate::runs::state_of(status).0 {
            "done" => {}
            "failed" | "stopped" => {
                settle_launch(db, &launch.id)?;
                continue;
            }
            _ => continue,
        }
        // Settle first: a crash after this point loses one notice rather than repeating it.
        if !settle_launch(db, &launch.id)? {
            continue;
        }
        let run_id = inst["instance_id"].as_str().unwrap_or("");
        // A run that was resumed has one record per process. One notice covers them all.
        settle_other_launches_of_run(db, run_id);
        let (text, short) = finished_notice_text(inst, &launch.repo);
        let mut posted_in = String::from("none");
        if let Some(dot) = launch.dot_id.as_deref().filter(|d| !d.is_empty()) {
            let thread = launch.thread_id.as_deref().unwrap_or("");
            let thread_ok = thread.is_empty() || db.get_thread(thread).ok().flatten().is_some_and(|t| t.dot_id == dot);
            if thread_ok {
                let mut notice = crate::db::MessageNotice::new(TASK_FINISHED_KIND, short);
                if crate::runs::valid_run_id(run_id) {
                    notice.data = Some(serde_json::json!({"run_id": run_id}));
                }
                match db.append_message_with_notices(dot, thread, "assistant", "", &text, &[notice]) {
                    Ok(_) => posted_in = format!("dot={dot} thread={thread}"),
                    Err(e) => eprintln!("eva-d: posting the finished notice of {run_id} failed: {e}"),
                }
            }
        }
        db.append_audit("sentinel", "wb_job_finished_notice", &format!("run={run_id} launch={} chat={posted_in}", launch.id));
        notes.push(text);
        if let Some(private) = pictures {
            picture_notes.extend(crate::job_files::offer_job_pictures(db, launch, inst, private));
        }
    }
    Ok((notes, picture_notes))
}

/// What one Sentinel poll produced: Telegram notes for new inbox cards, for finished jobs and for
/// the cards that offer a finished job's pictures.
#[derive(Clone, Debug, Default)]
pub struct WorkbenchPoll {
    pub cards: Vec<String>,
    pub finished: Vec<String>,
    pub pictures: Vec<String>,
}

impl WorkbenchPoll {
    /// Every note: cards first, then finished jobs, then the picture cards that follow them.
    pub fn notes(&self) -> Vec<String> {
        self.cards.iter().chain(self.finished.iter()).chain(self.pictures.iter()).cloned().collect()
    }
}

/// The watcher's poll: [`poll_workbench_into_inbox`], and when Telegram is set up, one card per
/// finished job that made pictures, offering to send them.
pub fn poll_workbench(cfg: &crate::config::EvaConfig, db: &EvaDb) -> Result<WorkbenchPoll, String> {
    let telegram_ready = cfg.telegram.enabled && cfg.telegram.owner_chat_id != 0 && crate::telegram::telegram_token().is_some();
    poll_workbench_with(&cfg.workbench, db, telegram_ready.then_some(cfg.runs.private_folders.as_slice()))
}

/// [`poll_workbench_with`] without picture cards (as when Telegram is not set up).
#[cfg(test)]
pub fn poll_workbench_into_inbox(cfg: &WorkbenchPluginConfig, db: &EvaDb) -> Result<WorkbenchPoll, String> {
    poll_workbench_with(cfg, db, None)
}

/// Strictly read-only Sentinel poll: invokes `wb watch-events --once --json` and converts
/// actionable items into deduplicated Eva Inbox Approval Cards, then announces jobs Eva launched that
/// have finished (see [`post_finished_notices`]; `pictures` as there). Returns the new
/// notifications, cards and finished jobs apart. Calls `wb status --json` at most once, and only
/// when a failure card is pending or a launch record still waits for its finished notice.
fn poll_workbench_with(cfg: &WorkbenchPluginConfig, db: &EvaDb, pictures: Option<&[String]>) -> Result<WorkbenchPoll, String> {
    let stall_s = cfg.stall_secs.to_string();
    let rep = run_wb_json(
        &cfg.wb_bin,
        &[
            "watch-events",
            "--watcher-id",
            &cfg.watcher_id,
            "--once",
            "--stall-secs",
            &stall_s,
            "--json",
        ],
    )?;
    let empty: Vec<Value> = Vec::new();
    let items = rep.get("digest").and_then(|d| d.as_array()).unwrap_or(&empty);
    let mut added = Vec::new();
    for item in items {
        let dedupe_key = item["dedupe_key"].as_str().unwrap_or("");
        let category = item["category"].as_str().unwrap_or("info");
        let run_id = item["run_id"].as_str().unwrap_or("");
        let repo = item["repo"].as_str().unwrap_or("");
        let reason = item["reason"].as_str().unwrap_or("");
        if dedupe_key.is_empty() || run_id.is_empty() {
            continue;
        }
        let kind = match category {
            "pending_approval" => "wb_approval",
            "stall_detected" => "wb_stall",
            "terminal_failure" | "failed" | "blocked" => "wb_failure",
            _ => continue,
        };
        if kind == "wb_failure" && db.has_wb_failure_card_for_run(run_id)? {
            continue;
        }
        let title = workbench_card_title(category, run_id, repo);
        let held_back = category == "blocked" || crate::runs::is_guard_event_reason(reason);
        // A held-back run whose finished work wb can check again gets the "Check again and
        // deliver" action; an older wb that does not say so keeps the card as it was.
        let recheck = kind == "wb_failure" && held_back && wb_can_recheck(&cfg.wb_bin, run_id);
        let body = if recheck {
            crate::runs::guard_detail_with_recheck(reason)
        } else if held_back {
            crate::runs::guard_detail(reason)
        } else if kind == "wb_failure" {
            format_failure_card_body(run_id, repo, reason)
        } else {
            reason.to_string()
        };
        let mut payload = json!({ "wb_run_id": run_id, "category": category });
        if recheck {
            payload["recheck"] = json!(true);
        }
        let payload = payload.to_string();
        if db.enqueue_approval_if_new(dedupe_key, "sentinel", kind, &title, &body, &payload)? {
            // v0.9.1: the exact argv a decision would run is stored with the card now.
            crate::approvals_exec::ensure_plan_by_dedupe(db, dedupe_key, &cfg.wb_bin);
            db.append_audit("sentinel", "enqueue_wb_card", &format!("{title}: {body}"));
            added.push(format!("{title}\n{body}\nOpen the Eva dashboard or send /inbox"));
        }
    }
    let pending_ids = db.list_pending_wb_failure_run_ids()?;
    let mut open = open_launches(db)?;
    let (mut finished, mut picture_notes) = (Vec::new(), Vec::new());
    if !pending_ids.is_empty() || !open.is_empty() {
        let status_val = fetch_wb_status(cfg);
        let instances = status_val.get("instances").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        close_resolved_failure_cards(db, &pending_ids, &instances)?;
        remember_run_ids(db, &mut open, &instances);
        (finished, picture_notes) = post_finished_notices(db, &open, &instances, pictures)?;
    }
    Ok(WorkbenchPoll { cards: added, finished, pictures: picture_notes })
}

// v0.9.1: `wb approve` / `wb reject` run only through `approvals_exec` (claim, single execution,
// `uncertain` on interruption); the v0.9.0 direct executor was removed.

/// Dispatch a detached SWE run via Workbench CLI (`wb run --bg`) under a run route `policy`
/// (v0.9.4, `crate::route`): under `agy-only` the profile is always `agy-cli`, `--policy agy-only`
/// is passed only when the installed wb advertises it, and nothing is launched when `agy` is missing.
///
/// The run gets `--safety <safety level>` (the computer's safety level, see `eva-worklevel`).
///
/// Extract a Workbench run ID (`run-YYYYMMDD-HHMMSS-<alnum>`) from `wb run` stdout if present.
pub fn extract_run_id(output: &str) -> Option<String> {
    let mut rest = output;
    while let Some(idx) = rest.find("run-") {
        let cand = &rest[idx..];
        let token: String = cand
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect();
        let parts: Vec<&str> = token.split('-').collect();
        if parts.len() == 4
            && parts[0] == "run"
            && parts[1].len() == 8
            && parts[1].chars().all(|c| c.is_ascii_digit())
            && parts[2].len() == 6
            && parts[2].chars().all(|c| c.is_ascii_digit())
            && !parts[3].is_empty()
            && parts[3].chars().all(|c| c.is_ascii_alphanumeric())
        {
            return Some(token);
        }
        rest = &rest[idx + 4..];
    }
    None
}

/// `repo` must be a folder a run may start in (`crate::run_folders::check`); the real path of
/// that folder is what `wb` gets as `--repo`. `scratch` means the scratch folder.
pub fn launch_wb_task(
    cfg: &WorkbenchPluginConfig,
    repo: &str,
    profile: &str,
    workflow: &str,
    task: &str,
    policy: &str,
    work: WorkLevel,
) -> Result<String, String> {
    launch_wb_task_with(cfg, repo, profile, workflow, task, policy, &crate::route::BinEnv::from_process(), work)
}

/// The sentence used when a swarm is asked for at Safe.
pub fn safe_refuses_swarm() -> String {
    format!(
        "This computer is at the Safe level, and a swarm runs several workers that cannot be held to it, so Eva did not start it. Run one task instead, or raise the level at the computer with `{}`.",
        WorkLevel::Balanced.raise_command()
    )
}

/// The sentence used when the computer is at Safe but the installed wb has no `--safety`.
pub const SAFE_NEEDS_NEWER_WB: &str = "This computer is at the Safe level, but the installed wb cannot keep its workers to that level (it has no --safety option). Update wb, then run again.";

/// The `--safety` arguments for the computer's safety level. An older wb without `--safety` runs
/// as it always did (Balanced); at Safe that is not enough, so the launch is refused.
pub fn safety_launch_args(cfg: &WorkbenchPluginConfig, work: WorkLevel) -> Result<Vec<String>, String> {
    if crate::route::wb_knows_safety(&cfg.wb_bin) {
        return Ok(vec!["--safety".to_string(), work.as_str().to_string()]);
    }
    if work == WorkLevel::Safe {
        return Err(SAFE_NEEDS_NEWER_WB.to_string());
    }
    Ok(Vec::new())
}

/// The profile and extra `wb run` arguments a launch under `policy` and the computer's work
/// level uses; `Err` (a plain sentence) when the policy or level forbids launching at all.
pub fn policy_launch_args(
    cfg: &WorkbenchPluginConfig,
    profile: &str,
    policy: &str,
    env: &crate::route::BinEnv,
    work: WorkLevel,
) -> Result<(String, Vec<String>), String> {
    let safety = safety_launch_args(cfg, work)?;
    if policy != crate::route::POLICY_AGY_ONLY {
        return Ok((profile.to_string(), safety));
    }
    if env.resolve("agy").is_none() {
        return Err(crate::route::AGY_MISSING.to_string());
    }
    let mut extra = if crate::route::wb_knows_agy_only(&cfg.wb_bin) {
        vec!["--policy".to_string(), crate::route::POLICY_AGY_ONLY.to_string()]
    } else {
        Vec::new()
    };
    extra.extend(safety);
    Ok((crate::route::AGY_PROFILE.to_string(), extra))
}

#[allow(clippy::too_many_arguments)]
pub fn launch_wb_task_with(
    cfg: &WorkbenchPluginConfig,
    repo: &str,
    profile: &str,
    workflow: &str,
    task: &str,
    policy: &str,
    env: &crate::route::BinEnv,
    work: WorkLevel,
) -> Result<String, String> {
    // The folder limit (`crate::run_folders`): checked here, for every caller, before anything runs.
    let folder = crate::run_folders::check(cfg, repo).map_err(|r| r.sentence())?;
    let repo = folder.to_string_lossy();
    let (profile, extra) = policy_launch_args(cfg, profile, policy, env, work)?;
    let mut args: Vec<String> = ["run", "--repo", &repo, "--profile", &profile, "--workflow", workflow].iter().map(|s| s.to_string()).collect();
    args.extend(extra);
    args.push("--bg".into());
    args.push(task.to_string());
    let mut cmd = Command::new(&cfg.wb_bin);
    crate::hide_console_window(&mut cmd);
    let out = cmd
        .args(&args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Failed launching `wb run`: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if out.status.success() {
        Ok(if text.is_empty() { "Detached wb run spawned.".into() } else { text })
    } else {
        // The workbench says itself what failed.
        Err([err, text].join(" ").trim().to_string())
    }
}

/// Launch a bounded 2-builder + verifier swarm via `wb swarm run <manifest> --repo <repo> --json`.
///
/// `wb swarm` has no `--safety`, so a swarm is not started at the Safe level. `repo` is held to
/// the same folder limit as a single run.
pub fn launch_wb_swarm(
    cfg: &WorkbenchPluginConfig,
    repo: &str,
    manifest_json: &str,
    work: WorkLevel,
) -> Result<Value, String> {
    if work == WorkLevel::Safe {
        return Err(safe_refuses_swarm());
    }
    // The same folder limit as a single run (`crate::run_folders`).
    let folder = crate::run_folders::check(cfg, repo).map_err(|r| r.sentence())?;
    let repo = folder.to_string_lossy();
    let tmp = std::env::temp_dir().join(format!("eva-swarm-{}.json", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp, manifest_json).map_err(|e| format!("Failed writing swarm manifest: {e}"))?;
    let mut cmd = Command::new(&cfg.wb_bin);
    crate::hide_console_window(&mut cmd);
    let out = cmd
        .args(["swarm", "run", &tmp.to_string_lossy(), "--repo", &repo, "--json"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Failed launching `wb swarm`: {e}"))?;
    let _ = std::fs::remove_file(&tmp);
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if let Ok(v) = serde_json::from_str::<Value>(&stdout) {
        return Ok(v);
    }
    if out.status.success() {
        Ok(json!({ "ok": true, "output": stdout }))
    } else {
        Err(format!("wb swarm failed: {stderr} {stdout}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watcher_blocked_approvals_use_plain_guard_detail_and_hide_secrets() {
        let dir = std::env::temp_dir().join(format!("eva-wb-guard-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let planted = format!("{}{}", "AKIA", "9999888877776666");
        let digest = json!({
            "digest": [
                {
                    "dedupe_key": "k-secret",
                    "category": "blocked",
                    "run_id": "run-20261204-100010-0001",
                    "repo": "demo-repo",
                    "reason": format!("[GUARD] Run blocked: guardrails found 1 security issue(s) in the changes. [1 findings (tracked+untracked), main_ref_ok=true] {planted}")
                },
                {
                    "dedupe_key": "k-commit",
                    "category": "failed",
                    "run_id": "run-20261204-100011-0002",
                    "repo": "demo-repo",
                    "reason": format!("git commit failed (rc=Some(1)): rejected {planted}")
                },
                {
                    "dedupe_key": "k-merge",
                    "category": "blocked",
                    "run_id": "run-20261204-100012-0003",
                    "repo": "demo-repo",
                    "reason": "Merge conflict/failure (aborted cleanly on target repo): CONFLICT"
                },
                {
                    "dedupe_key": "k-missing",
                    "category": "blocked",
                    "run_id": "run-20261204-100013-0004",
                    "repo": "demo-repo",
                    "reason": "Verification command `pytest` exited without status"
                },
                {
                    "dedupe_key": "k-timeout",
                    "category": "blocked",
                    "run_id": "run-20261204-100014-0005",
                    "repo": "demo-repo",
                    "reason": "Verification command `cargo test` timed out after 120s."
                }
            ]
        });
        let out_file = dir.join("watch.json");
        std::fs::write(&out_file, digest.to_string()).unwrap();
        let wb = crate::omp_subagent::write_test_script(
            &dir,
            "fake-wb",
            &format!("cat '{}'", out_file.display()),
            &format!("type \"{}\"", out_file.display()),
        );

        let mut cfg = WorkbenchPluginConfig::default();
        cfg.wb_bin = wb.display().to_string();
        let notes = poll_workbench_into_inbox(&cfg, &db).unwrap().notes();
        assert_eq!(notes.len(), 5);
        for n in &notes {
            assert!(!n.contains(&planted), "notification leaked secret: {n}");
            assert!(!n.contains("[GUARD]"), "notification kept raw [GUARD] line: {n}");
        }

        let cards = db.list_approvals(50).unwrap();
        let body_of = |key: &str| {
            cards
                .iter()
                .find(|c| c.dedupe_key == key)
                .map(|c| c.body.clone())
                .expect("card exists")
        };
        assert_eq!(
            body_of("k-secret"),
            "Held back: the check before delivery found 1 possible secret or hidden character in the changes. Nothing was committed. `wb status` with the run's id names the file and line. Remove it, then resume the run."
        );
        assert_eq!(
            body_of("k-commit"),
            "Held back: saving the changes with git commit failed. Open the run's folder to check the git status, then retry."
        );
        assert_eq!(
            body_of("k-merge"),
            "Held back: merging the run's branch into the main branch failed. The work is kept on the run's branch and needs to be merged by hand."
        );
        assert_eq!(
            body_of("k-missing"),
            "Held back: the check command `pytest` was not found on this computer. Nothing was committed."
        );
        assert_eq!(
            body_of("k-timeout"),
            "Held back: the check command `cargo test` timed out before it finished. Nothing was committed."
        );
        for c in &cards {
            assert!(!c.body.contains(&planted), "approval card leaked secret");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn daemon_failure_notice_is_single_plain_and_closes_when_run_recovers() {
        let dir = std::env::temp_dir().join(format!("eva-wb-fail-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        crate::approvals_exec::init_schema(&db).unwrap();

        let watch_file = dir.join("watch.json");
        let status_file = dir.join("status.json");

        // Poll 1: two failure items for the same failed run (e.g. legacy pair), zero for a repaired run.
        let watch1 = json!({
            "digest": [
                {
                    "dedupe_key": "sentinel:run-20261204-120000-aaaa:1:terminal_failure:1",
                    "category": "terminal_failure",
                    "run_id": "run-20261204-120000-aaaa",
                    "repo": "demo-repo",
                    "reason": "[GATE 3/3] `gates/run.sh` FAILED — test_parser failed"
                },
                {
                    "dedupe_key": "sentinel:run-20261204-120000-aaaa:1:run_failed:2",
                    "category": "terminal_failure",
                    "run_id": "run-20261204-120000-aaaa",
                    "repo": "demo-repo",
                    "reason": "[DISTIL] FAILED"
                }
            ]
        });
        let status1 = json!({
            "instances": [
                { "instance_id": "run-20261204-120000-aaaa", "status": "failed" },
                { "instance_id": "run-20261204-120001-bbbb", "status": "completed" }
            ]
        });
        std::fs::write(&watch_file, watch1.to_string()).unwrap();
        std::fs::write(&status_file, status1.to_string()).unwrap();

        let wb = crate::omp_subagent::write_test_script(
            &dir,
            "fake-wb",
            &format!(
                "if [ \"$1\" = \"status\" ]; then cat '{}'; else cat '{}'; fi",
                status_file.display(),
                watch_file.display()
            ),
            &format!(
                "if \"%~1\"==\"status\" (\n  type \"{}\"\n) else (\n  type \"{}\"\n)",
                status_file.display(),
                watch_file.display()
            ),
        );

        let mut cfg = WorkbenchPluginConfig::default();
        cfg.wb_bin = wb.display().to_string();

        let notes1 = poll_workbench_into_inbox(&cfg, &db).unwrap().notes();
        assert_eq!(notes1.len(), 1, "expected exactly 1 notice for 1 failed run: {notes1:?}");
        let notice = &notes1[0];
        assert!(!notice.to_ascii_lowercase().contains("terminal failure"), "notice must not say terminal failure: {notice}");
        assert!(notice.contains("run-20261204-120000-aaaa"), "notice missing run id: {notice}");
        assert!(notice.contains("demo-repo"), "notice missing repo: {notice}");
        assert!(notice.contains("ended without delivering"), "notice missing plain outcome: {notice}");
        assert!(notice.contains("test_parser failed"), "notice missing check reason: {notice}");
        assert!(notice.contains("wb status run-20261204-120000-aaaa"), "notice missing next action: {notice}");

        let cards1 = db.list_approvals(50).unwrap();
        assert_eq!(cards1.len(), 1);
        assert_eq!(cards1[0].status, "pending");

        // Poll 2: run is later completed (e.g. re-run or restore under the same id) -> card closes with a sentence.
        std::fs::write(&watch_file, json!({ "digest": [] }).to_string()).unwrap();
        std::fs::write(
            &status_file,
            json!({
                "instances": [
                    { "instance_id": "run-20261204-120000-aaaa", "status": "completed" }
                ]
            })
            .to_string(),
        )
        .unwrap();

        let notes2 = poll_workbench_into_inbox(&cfg, &db).unwrap().notes();
        assert!(notes2.is_empty(), "closing a card should not send a failure notice: {notes2:?}");
        let cards2 = db.list_approvals(50).unwrap();
        assert_eq!(cards2.len(), 1);
        assert_eq!(cards2[0].status, "closed");
        let note = cards2[0].decision_note.as_deref().unwrap_or("");
        assert!(
            note.contains("run-20261204-120000-aaaa") && note.contains("completed"),
            "expected closing sentence, got: {note}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- "job finished" notices -------------------------------------------------------------

    const LAMP_TASK: &str = "Make a 3D model of a desk lamp and export it as an STL file\nKeep it printable without supports.";

    /// A temp database, a fake wb whose `status` answer is `status.json` (each call is logged to
    /// `calls.log`) and whose `watch-events` digest is empty.
    struct FinishedFixture {
        dir: std::path::PathBuf,
        db: EvaDb,
        cfg: WorkbenchPluginConfig,
        status_file: std::path::PathBuf,
        calls_file: std::path::PathBuf,
    }

    impl FinishedFixture {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("eva-wb-finished-{tag}-{}", uuid::Uuid::new_v4().simple()));
            std::fs::create_dir_all(&dir).unwrap();
            Self::with_db(dir.clone(), EvaDb::open(dir.join("eva.db")).unwrap())
        }

        fn with_db(dir: std::path::PathBuf, db: EvaDb) -> Self {
            crate::approvals_exec::init_schema(&db).unwrap();
            let watch_file = dir.join("watch.json");
            let status_file = dir.join("status.json");
            let calls_file = dir.join("calls.log");
            std::fs::write(&watch_file, json!({ "digest": [] }).to_string()).unwrap();
            std::fs::write(&status_file, json!({ "instances": [] }).to_string()).unwrap();
            let wb = crate::omp_subagent::write_test_script(
                &dir,
                "fake-wb",
                &format!(
                    "if [ \"$1\" = \"status\" ]; then echo status >> '{}'; cat '{}'; else cat '{}'; fi",
                    calls_file.display(),
                    status_file.display(),
                    watch_file.display()
                ),
                &format!(
                    "if \"%~1\"==\"status\" (\n  echo status>>\"{}\"\n  type \"{}\"\n) else (\n  type \"{}\"\n)",
                    calls_file.display(),
                    status_file.display(),
                    watch_file.display()
                ),
            );
            let cfg = WorkbenchPluginConfig { wb_bin: wb.display().to_string(), ..Default::default() };
            Self { dir, db, cfg, status_file, calls_file }
        }

        fn set_instances(&self, instances: Vec<Value>) {
            std::fs::write(&self.status_file, json!({ "instances": instances }).to_string()).unwrap();
        }

        fn status_calls(&self) -> usize {
            std::fs::read_to_string(&self.calls_file).map(|s| s.lines().count()).unwrap_or(0)
        }

        fn launch(&self, pid: i64, chat: Option<(&str, &str)>) {
            let out = format!("Detached background factory spawned (pid={pid}, workflow=sdlc, profile=claude-cli, ram_guard>=2GB).");
            crate::route::record_launch(&self.db, "chat", "owner", "/work/demo-repo", "claude-cli", "sdlc", "default", LAMP_TASK, &out, chat);
        }
    }

    impl Drop for FinishedFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn run_instance(id: &str, pid: i64, started_at: f64, status: &str, stage_label: &str, bubble: &str) -> Value {
        json!({
            "instance_id": id,
            "pid": pid,
            "repo": "/work/demo-repo",
            "status": status,
            "stage_label": stage_label,
            "task": LAMP_TASK,
            "started_at": started_at,
            "updated_at": started_at + 660.0,
            "cost_usd": 0.42,
            "bubble": bubble,
        })
    }

    const CHECKED_TEXT: &str = "The job in demo-repo has finished: Make a 3D model of a desk lamp and export it as an STL file\nIt took 11 min. Its checks passed.\nOpen Runs in the Eva app to see what it did.\nRun: run-20261206-101500-abcd";
    const UNCHECKED_TEXT: &str = "The job in demo-repo has finished, not checked: Make a 3D model of a desk lamp and export it as an STL file\nIt took 11 min. No check ran before it ended, so look over the result before you use it.\nOpen Runs in the Eva app to see what it did.\nRun: run-20261206-101500-abcd";

    #[test]
    fn chat_launch_that_completes_posts_one_message_and_one_note_once() {
        let f = FinishedFixture::new("chat");
        let thread = f.db.create_thread("eva", "3D model").unwrap();
        f.launch(4242, Some(("eva", &thread.id)));
        let started = crate::runs::now_epoch();

        // Still running: nothing yet.
        f.set_instances(vec![run_instance("run-20261206-101500-abcd", 4242, started, "running", "BUILD", "")]);
        let p0 = poll_workbench_into_inbox(&f.cfg, &f.db).unwrap();
        assert!(p0.finished.is_empty() && p0.cards.is_empty(), "{p0:?}");
        assert!(f.db.list_messages_for_thread("eva", &thread.id, 20).unwrap().is_empty());

        // Completed and checked: exactly one thread message and one note, with the same text.
        f.set_instances(vec![run_instance(
            "run-20261206-101500-abcd",
            4242,
            started,
            "completed",
            "VERIFIED",
            "Delivered. [check=pass, state=verified, commit=abc1234]",
        )]);
        let p1 = poll_workbench_into_inbox(&f.cfg, &f.db).unwrap();
        assert_eq!(p1.finished, vec![CHECKED_TEXT.to_string()]);
        assert_eq!(poll_workbench_into_inbox(&f.cfg, &f.db).unwrap().notes(), Vec::<String>::new(), "second poll repeated the notice");
        let msgs = f.db.list_messages_for_thread("eva", &thread.id, 20).unwrap();
        assert_eq!(msgs.len(), 1, "{msgs:?}");
        assert_eq!(msgs[0].sender, "assistant");
        assert_eq!(msgs[0].content, CHECKED_TEXT);
        assert_eq!(msgs[0].notices, vec![crate::db::MessageNotice::card(
            "task_finished", "Job finished in demo-repo.", serde_json::json!({"run_id": "run-20261206-101500-abcd"})
        )]);
        for text in [&msgs[0].content, &p1.finished[0]] {
            assert!(!text.contains("/work/"), "notice shows a path: {text}");
        }

        // A restart (the database opened again) does not repeat it either, and with no open launch
        // left the poll does not ask wb for its status at all.
        let calls = f.status_calls();
        let reopened = EvaDb::open(f.dir.join("eva.db")).unwrap();
        assert!(poll_workbench_into_inbox(&f.cfg, &reopened).unwrap().finished.is_empty());
        assert_eq!(f.status_calls(), calls, "wb status was called without an open launch");
        assert_eq!(f.db.list_messages_for_thread("eva", &thread.id, 20).unwrap().len(), 1);

        // Telegram gets the note as it is (no inbox hint, no address added).
        assert_eq!(crate::telegram::format_workbench_notice(CHECKED_TEXT, Some("https://eva.example.com")), CHECKED_TEXT);
    }

    #[test]
    fn unverified_job_says_it_was_not_checked() {
        let f = FinishedFixture::new("unverified");
        f.launch(4343, Some(("eva", "")));
        f.set_instances(vec![run_instance(
            "run-20261206-101500-abcd",
            4343,
            crate::runs::now_epoch(),
            "completed",
            "UNVERIFIED",
            "Implemented. [check=not_run, state=unverified, commit=]",
        )]);
        let p = poll_workbench_into_inbox(&f.cfg, &f.db).unwrap();
        assert_eq!(p.finished, vec![UNCHECKED_TEXT.to_string()]);
        let msgs = f.db.list_messages_for_thread("eva", "", 20).unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].content, UNCHECKED_TEXT);
        assert_eq!(msgs[0].notices[0].text, "Job finished in demo-repo, not checked.");
        assert!(!UNCHECKED_TEXT.contains("checks passed") && !UNCHECKED_TEXT.to_lowercase().contains("verified"));
    }

    #[test]
    fn pid_match_with_a_far_off_start_time_is_ignored() {
        let f = FinishedFixture::new("pid-reuse");
        f.launch(4444, Some(("eva", "")));
        // Same pid, but the run started an hour before Eva's launch: an older job that had this pid.
        f.set_instances(vec![run_instance(
            "run-20261206-091500-old1",
            4444,
            crate::runs::now_epoch() - 3600.0,
            "completed",
            "VERIFIED",
            "[check=pass, state=verified, commit=abc1234]",
        )]);
        assert!(poll_workbench_into_inbox(&f.cfg, &f.db).unwrap().finished.is_empty());
        assert!(f.db.list_messages_for_thread("eva", "", 20).unwrap().is_empty());
        // The launch stays open: when its own run finishes, the notice still comes.
        f.set_instances(vec![
            run_instance("run-20261206-091500-old1", 4444, crate::runs::now_epoch() - 3600.0, "completed", "VERIFIED", ""),
            run_instance("run-20261206-101500-abcd", 4444, crate::runs::now_epoch(), "completed", "UNVERIFIED", ""),
        ]);
        let p = poll_workbench_into_inbox(&f.cfg, &f.db).unwrap();
        assert_eq!(p.finished.len(), 1);
        assert!(p.finished[0].ends_with("Run: run-20261206-101500-abcd"), "{}", p.finished[0]);
    }

    // ---- a held-back run: check again and deliver ------------------------------------------

    #[cfg(unix)]
    #[test]
    fn held_back_card_offers_check_again_only_when_wb_says_so_and_approving_resumes_and_keeps_following() {
        let dir = std::env::temp_dir().join(format!("eva-wb-recheck-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        crate::approvals_exec::init_schema(&db).unwrap();
        let (can, cannot, older) = ("run-20261207-010000-aaaa", "run-20261207-010000-bbbb", "run-20261207-010000-cccc");
        let guard = "[GUARD] Run blocked: guardrails found 1 security issue(s) in the changes. [1 findings (tracked+untracked), main_ref_ok=true]";
        let digest: Vec<Value> = [can, cannot, older]
            .iter()
            .map(|r| json!({ "dedupe_key": format!("k-{r}"), "category": "blocked", "run_id": r, "repo": "demo-repo", "reason": guard }))
            .collect();
        std::fs::write(dir.join("watch.json"), json!({ "digest": digest }).to_string()).unwrap();
        std::fs::write(dir.join("list.json"), json!({ "instances": [] }).to_string()).unwrap();
        std::fs::write(dir.join(format!("status-{can}.json")), json!({ "instance": { "instance_id": can, "status": "blocked", "can_recheck": true } }).to_string()).unwrap();
        std::fs::write(dir.join(format!("status-{cannot}.json")), json!({ "instance": { "instance_id": cannot, "status": "blocked", "can_recheck": false } }).to_string()).unwrap();
        // An older wb says nothing about it.
        std::fs::write(dir.join(format!("status-{older}.json")), json!({ "instance": { "instance_id": older, "status": "blocked" } }).to_string()).unwrap();
        let calls = dir.join("calls.log");
        let wb = crate::omp_subagent::write_test_script(
            &dir,
            "fake-wb",
            &format!(
                "D='{}'\necho \"$*\" >> \"$D/calls.log\"\ncase \"$1\" in\n  status) if [ \"$2\" = \"--json\" ]; then cat \"$D/list.json\"; else cat \"$D/status-$2.json\"; fi;;\n  resume) echo \"Detached resume spawned for \\`$2\\` (pid=6161). Watch live in \\`wb\\` or \\`wb list\\`.\";;\n  *) cat \"$D/watch.json\";;\nesac",
                dir.display()
            ),
            "",
        );
        let mut cfg = crate::config::EvaConfig::default();
        cfg.workbench.wb_bin = wb.display().to_string();

        // Eva started the run that can be checked again, from a chat; it was paired and settled
        // when it was held back.
        let thread = db.create_thread("eva", "lamp").unwrap();
        crate::route::record_launch(&db, "chat", "owner", "/work/demo-repo", "claude-cli", "sdlc", "default", LAMP_TASK, "pid=4141", Some(("eva", &thread.id)));
        db.open_conn()
            .unwrap()
            .execute("UPDATE run_launches SET run_id = ?1, finished_notice_at = ?2", rusqlite::params![can, crate::db::now_iso()])
            .unwrap();

        poll_workbench_into_inbox(&cfg.workbench, &db).unwrap();
        let cards = db.list_approvals(50).unwrap();
        assert_eq!(cards.len(), 3);
        let card_of = |run: &str| cards.iter().find(|c| c.dedupe_key == format!("k-{run}")).unwrap().clone();
        let plain = crate::runs::guard_detail(guard);
        assert!(plain.ends_with("Remove it, then resume the run."), "{plain}");

        let with = card_of(can);
        assert!(crate::approvals_exec::is_recheck_card(&with));
        assert_eq!(
            with.body,
            "Held back: the check before delivery found 1 possible secret or hidden character in the changes. Nothing was committed. `wb status` with the run's id names the file and line. Remove it if it is real. Check again and deliver runs the checks again on the finished work, without building again. If the finding is still there, the run is held back again and nothing is delivered."
        );
        let plan = crate::approvals_exec::plan_for_card(&with, &cfg.workbench.wb_bin);
        assert_eq!(plan.approve, vec![cfg.workbench.wb_bin.clone(), "resume".into(), can.into(), "--approve".into(), "--recheck".into(), "--bg".into()]);
        assert!(plan.decline.is_empty(), "dismissing runs nothing");
        let fx = crate::telegram::card_effect(&with);
        assert_eq!((fx.approve_label.as_str(), fx.decline_label.as_str()), ("Check again and deliver", "Dismiss"));
        assert!(crate::telegram::confirm_view(&with, false, 0).is_none(), "dismissing needs no confirm step");

        for run in [cannot, older] {
            let c = card_of(run);
            assert!(!crate::approvals_exec::is_recheck_card(&c), "{run}");
            assert_eq!(c.body, plain, "{run}");
            assert!(crate::approvals_exec::plan_for_card(&c, &cfg.workbench.wb_bin).is_empty(), "{run}");
            assert_eq!(crate::telegram::card_effect(&c).approve_label, "Mark handled", "{run}");
        }

        // Approving the card without the action runs nothing.
        let who = crate::approvals_exec::Decider { actor: "owner".into(), via: "test".into() };
        let before = std::fs::read_to_string(&calls).unwrap();
        let d = crate::approvals_exec::decide(&cfg, &db, &card_of(cannot).id, true, None, &who, None).unwrap();
        assert!(matches!(d, crate::approvals_exec::Decided::Recorded(_)), "{d:?}");
        assert_eq!(std::fs::read_to_string(&calls).unwrap(), before);

        // Approving the card with the action runs exactly `wb resume <id> --approve --recheck --bg`.
        let d = crate::approvals_exec::decide(&cfg, &db, &with.id, true, None, &who, None).unwrap();
        let crate::approvals_exec::Decided::Ran(_, row) = d else { panic!("expected the command to run: {d:?}") };
        assert_eq!(row.state, "done", "{row:?}");
        let log = std::fs::read_to_string(&calls).unwrap();
        let resumes: Vec<&str> = log.lines().filter(|l| l.starts_with("resume")).collect();
        assert_eq!(resumes, vec![format!("resume {can} --approve --recheck --bg").as_str()]);

        // The new process is recorded under the run id, with the chat it was asked from.
        let (pid, run_id, dot): (Option<i64>, Option<String>, Option<String>) = db
            .open_conn()
            .unwrap()
            .query_row("SELECT pid, run_id, dot_id FROM run_launches WHERE source = 'card'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        assert_eq!((pid, run_id.as_deref(), dot.as_deref()), (Some(6161), Some(can), Some("eva")));

        // When the resumed run is delivered, the finished notice comes in that chat.
        std::fs::write(dir.join("watch.json"), json!({ "digest": [] }).to_string()).unwrap();
        let mut done = run_instance(can, 6161, crate::runs::now_epoch() - 7200.0, "completed", "VERIFIED", "Delivered. [check=pass, state=verified, commit=abc1234]");
        done["updated_at"] = json!(crate::runs::now_epoch());
        std::fs::write(dir.join("list.json"), json!({ "instances": [done] }).to_string()).unwrap();
        let p = poll_workbench_into_inbox(&cfg.workbench, &db).unwrap();
        assert_eq!(p.finished.len(), 1, "{p:?}");
        assert!(p.finished[0].ends_with(&format!("Run: {can}")), "{}", p.finished[0]);
        assert_eq!(db.list_messages_for_thread("eva", &thread.id, 20).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- pictures of a finished job ---------------------------------------------------------

    fn write_at(path: &std::path::Path, data: &[u8], epoch: f64) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
        let f = std::fs::File::options().write(true).open(path).unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs_f64(epoch)).unwrap();
    }

    /// A finished job in `<dir>/demo-repo` launched from a chat; `files` are written into that
    /// folder while the job ran. Returns the fixture and the folder.
    fn finished_job_with_files(tag: &str, files: &[(&str, &[u8])]) -> (FinishedFixture, std::path::PathBuf) {
        let f = FinishedFixture::new(tag);
        let repo = f.dir.join("demo-repo");
        let started = crate::runs::now_epoch() - 120.0;
        write_at(&repo.join("README.md"), b"old", started - 86_400.0);
        write_at(&repo.join("old-render.png"), b"old picture", started - 86_400.0);
        for (n, (rel, data)) in files.iter().enumerate() {
            write_at(&repo.join(rel), data, started + 10.0 + n as f64);
        }
        let out = "Detached background factory spawned (pid=4848, workflow=sdlc, profile=claude-cli, ram_guard>=2GB).";
        crate::route::record_launch(&f.db, "chat", "owner", &repo.display().to_string(), "claude-cli", "sdlc", "default", LAMP_TASK, out, Some(("eva", "")));
        f.set_instances(vec![run_instance("run-20261206-101500-abcd", 4848, started, "completed", "VERIFIED", "[check=pass, state=verified, commit=abc1234]")]);
        (f, repo)
    }

    fn picture_cards(db: &EvaDb) -> Vec<crate::db::ApprovalCard> {
        db.list_approvals(50).unwrap().into_iter().filter(|c| c.kind == crate::job_files::JOB_PICTURES_KIND).collect()
    }

    fn telegram_cfg(f: &FinishedFixture) -> crate::config::EvaConfig {
        let mut cfg = crate::config::EvaConfig { workbench: f.cfg.clone(), ..Default::default() };
        cfg.telegram.enabled = true;
        cfg.telegram.owner_chat_id = 777;
        cfg
    }

    const PNG_BYTES: &[u8] = &[0x89, b'P', b'N', b'G', 0, 1, 2, 3];
    const JPG_BYTES: &[u8] = &[0xFF, 0xD8, 0xFF, 0, 9, 8, 7];

    #[test]
    fn a_finished_job_with_two_pictures_gets_one_card_and_approving_sends_exactly_those() {
        let (f, _repo) = finished_job_with_files(
            "pictures",
            &[("out/lamp.png", PNG_BYTES), ("out/notes.txt", b"plain notes"), ("out/credentials.png", PNG_BYTES), ("out/lamp-side.jpg", JPG_BYTES)],
        );
        let private = crate::config::default_private_folders();
        let p = poll_workbench_with(&f.cfg, &f.db, Some(&private)).unwrap();
        assert_eq!(p.finished.len(), 1, "{p:?}");
        assert_eq!(p.pictures.len(), 1, "{p:?}");
        let cards = picture_cards(&f.db);
        assert_eq!(cards.len(), 1);
        let card = &cards[0];
        assert_eq!(card.title, "Pictures from the job in demo-repo");
        assert_eq!(
            card.body,
            "The job made 2 pictures that Eva can send you on Telegram:\n- out/lamp-side.jpg (7 B)\n- out/lamp.png (8 B)\nNothing is sent unless you say yes.\nRun: run-20261206-101500-abcd"
        );
        assert!(p.pictures[0].starts_with(&card.title), "the note must carry the card's buttons on Telegram");
        assert_eq!(p.notes().last(), Some(&p.pictures[0]), "the picture card follows the finished notice");
        for n in p.notes() {
            assert!(!n.contains("credentials") && !n.contains("notes.txt") && !n.contains("old-render"), "{n}");
            assert!(!n.contains(&f.dir.display().to_string()), "a note shows a path: {n}");
        }
        // Nothing was sent before the approval, and later polls make no second card.
        let sent = crate::job_files::test_uploads::record();
        assert!(poll_workbench_with(&f.cfg, &f.db, Some(&private)).unwrap().pictures.is_empty());
        assert_eq!(picture_cards(&f.db).len(), 1);
        assert!(sent.lock().unwrap().is_empty());

        // On Telegram the card's buttons say what they do.
        let fx = crate::telegram::card_effect(card);
        assert_eq!((fx.approve_label.as_str(), fx.decline_label.as_str()), ("Send them here", "No thanks"));
        assert!(fx.commands.is_none());

        let who = crate::approvals_exec::Decider { actor: "owner".into(), via: "test".into() };
        let d = crate::approvals_exec::decide(&telegram_cfg(&f), &f.db, &card.id, true, None, &who, None).unwrap();
        let crate::approvals_exec::Decided::Recorded(after) = d else { panic!("expected a recorded decision: {d:?}") };
        assert_eq!(after.status, "approved");
        assert_eq!(after.decision_note.as_deref(), Some("Sent 2 pictures to you on Telegram: lamp-side.jpg, lamp.png."));
        let sent = sent.lock().unwrap().clone();
        assert_eq!(
            sent,
            vec![("demo-repo/out/lamp-side.jpg".to_string(), JPG_BYTES.to_vec()), ("demo-repo/out/lamp.png".to_string(), PNG_BYTES.to_vec())]
        );
        assert_eq!(f.db.list_audit(50).unwrap().iter().filter(|a| a.action == "send_job_picture").count(), 2);
    }

    #[test]
    fn declining_the_pictures_card_sends_nothing() {
        let (f, _repo) = finished_job_with_files("pictures-no", &[("render.webp", PNG_BYTES)]);
        let private = crate::config::default_private_folders();
        assert_eq!(poll_workbench_with(&f.cfg, &f.db, Some(&private)).unwrap().pictures.len(), 1);
        let card = picture_cards(&f.db).remove(0);
        let sent = crate::job_files::test_uploads::record();
        let who = crate::approvals_exec::Decider { actor: "owner".into(), via: "test".into() };
        let d = crate::approvals_exec::decide(&telegram_cfg(&f), &f.db, &card.id, false, None, &who, None).unwrap();
        assert!(matches!(&d, crate::approvals_exec::Decided::Recorded(c) if c.status == "declined"), "{d:?}");
        assert!(sent.lock().unwrap().is_empty());
        // A second answer changes nothing.
        let again = crate::approvals_exec::decide(&telegram_cfg(&f), &f.db, &card.id, true, None, &who, None).unwrap();
        assert!(matches!(again, crate::approvals_exec::Decided::Lost(..)), "{again:?}");
        assert!(sent.lock().unwrap().is_empty());
    }

    #[test]
    fn a_job_without_pictures_or_without_telegram_gets_no_pictures_card() {
        let (f, _repo) = finished_job_with_files("pictures-none", &[("out/model.glb", &[1, 0, 2]), ("out/secrets.png", PNG_BYTES), ("out/id_rsa.jpg", JPG_BYTES)]);
        let p = poll_workbench_with(&f.cfg, &f.db, Some(&crate::config::default_private_folders())).unwrap();
        assert_eq!(p.finished.len(), 1);
        assert!(p.pictures.is_empty() && picture_cards(&f.db).is_empty(), "{p:?}");

        // Telegram not set up: no card, even for a job with pictures.
        let (g, _repo) = finished_job_with_files("pictures-no-tg", &[("out/lamp.png", PNG_BYTES)]);
        let p = poll_workbench_into_inbox(&g.cfg, &g.db).unwrap();
        assert_eq!(p.finished.len(), 1);
        assert!(p.pictures.is_empty() && picture_cards(&g.db).is_empty());
    }

    fn stored_run_id(db: &EvaDb) -> Option<String> {
        db.open_conn().unwrap().query_row("SELECT run_id FROM run_launches", [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn a_launch_keeps_its_run_when_the_run_moves_to_a_new_process() {
        let f = FinishedFixture::new("resumed");
        let thread = f.db.create_thread("eva", "lamp").unwrap();
        f.launch(4646, Some(("eva", &thread.id)));
        let started = crate::runs::now_epoch();
        let ours = "run-20261206-101500-abcd";
        let other = "run-20261206-101600-eeee";

        // First pairing by process id and start time stores the run id.
        f.set_instances(vec![run_instance(ours, 4646, started, "running", "BUILD", "")]);
        assert!(poll_workbench_into_inbox(&f.cfg, &f.db).unwrap().finished.is_empty());
        assert_eq!(stored_run_id(&f.db).as_deref(), Some(ours));

        // `wb resume` moved our run to a new process, and another run that started close to the
        // launch now has the old process id. It is not taken for ours.
        f.set_instances(vec![
            run_instance(ours, 7777, started, "running", "BUILD", ""),
            run_instance(other, 4646, started + 60.0, "completed", "VERIFIED", "[check=pass, state=verified, commit=abc1234]"),
        ]);
        assert!(poll_workbench_into_inbox(&f.cfg, &f.db).unwrap().finished.is_empty(), "the other run was taken for ours");
        assert!(f.db.list_messages_for_thread("eva", &thread.id, 20).unwrap().is_empty());
        let eva_cfg = crate::config::EvaConfig { workbench: f.cfg.clone(), ..Default::default() };
        let listed = crate::job_files::check_runs_text(&eva_cfg, &f.db, &crate::job_files::ChatJobs::new("eva", &thread.id), None);
        assert!(listed.contains(&format!("Run: {ours}")) && listed.contains("still running"), "{listed}");
        assert!(!listed.contains(other), "{listed}");

        // When our run finishes under its new process, the notice still comes, once.
        f.set_instances(vec![
            run_instance(ours, 7777, started, "completed", "VERIFIED", "Delivered. [check=pass, state=verified, commit=abc1234]"),
            run_instance(other, 4646, started + 60.0, "completed", "VERIFIED", "[check=pass, state=verified, commit=abc1234]"),
        ]);
        // A second record of the same run (a resume pressed from a card) does not double it.
        crate::route::record_resume(&f.db, "owner", ours, "pid=7777");
        assert_eq!(poll_workbench_into_inbox(&f.cfg, &f.db).unwrap().finished, vec![CHECKED_TEXT.to_string()]);
        assert!(poll_workbench_into_inbox(&f.cfg, &f.db).unwrap().finished.is_empty());
        assert_eq!(f.db.list_messages_for_thread("eva", &thread.id, 20).unwrap().len(), 1);
    }

    #[test]
    fn a_stored_run_id_that_wb_no_longer_lists_does_not_fall_back_to_the_process_id() {
        let f = FinishedFixture::new("gone");
        f.launch(4747, Some(("eva", "")));
        let started = crate::runs::now_epoch();
        f.set_instances(vec![run_instance("run-20261206-101500-abcd", 4747, started, "running", "BUILD", "")]);
        poll_workbench_into_inbox(&f.cfg, &f.db).unwrap();
        assert_eq!(stored_run_id(&f.db).as_deref(), Some("run-20261206-101500-abcd"));
        // Our run is gone from wb's list; a later run reuses the process id within the window.
        f.set_instances(vec![run_instance("run-20261206-101700-ffff", 4747, started + 120.0, "completed", "VERIFIED", "[check=pass, state=verified, commit=abc1234]")]);
        assert!(poll_workbench_into_inbox(&f.cfg, &f.db).unwrap().finished.is_empty());
        assert_eq!(stored_run_id(&f.db).as_deref(), Some("run-20261206-101500-abcd"));
    }

    #[test]
    fn launches_recorded_before_the_upgrade_do_not_fire() {
        let dir = std::env::temp_dir().join(format!("eva-wb-finished-upgrade-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        // A database from before this change: `run_launches` without the new columns, one launch
        // whose job has long finished.
        {
            let conn = rusqlite::Connection::open(dir.join("eva.db")).unwrap();
            conn.execute_batch(
                "CREATE TABLE run_launches (
                    id TEXT PRIMARY KEY, created_at TEXT NOT NULL, source TEXT NOT NULL,
                    actor TEXT NOT NULL DEFAULT '', repo TEXT NOT NULL, profile TEXT NOT NULL,
                    workflow TEXT NOT NULL DEFAULT '', policy TEXT NOT NULL, pid INTEGER,
                    task_chars INTEGER NOT NULL, output TEXT NOT NULL DEFAULT '');",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO run_launches (id, created_at, source, actor, repo, profile, workflow, policy, pid, task_chars, output)
                 VALUES ('old-1', ?1, 'chat', 'owner', '/work/demo-repo', 'claude-cli', 'sdlc', 'default', 5151, 10, 'pid=5151')",
                [crate::db::now_iso()],
            )
            .unwrap();
        }
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let f = FinishedFixture::with_db(dir, db);
        let now = crate::runs::now_epoch();
        f.set_instances(vec![run_instance("run-20261206-080000-old1", 5151, now, "completed", "VERIFIED", "[check=pass, state=verified, commit=abc1234]")]);
        assert!(poll_workbench_into_inbox(&f.cfg, &f.db).unwrap().finished.is_empty(), "an old launch fired after the upgrade");
        assert_eq!(f.status_calls(), 0, "old launches should not even cost a wb status call");

        // A launch recorded after the upgrade is announced (no chat: the Telegram note only).
        f.launch(5252, None);
        f.set_instances(vec![
            run_instance("run-20261206-080000-old1", 5151, now, "completed", "VERIFIED", "[check=pass, state=verified, commit=abc1234]"),
            run_instance("run-20261206-101500-abcd", 5252, now, "completed", "VERIFIED", "[check=pass, state=verified, commit=abc1234]"),
        ]);
        let p = poll_workbench_into_inbox(&f.cfg, &f.db).unwrap();
        assert_eq!(p.finished, vec![CHECKED_TEXT.to_string()]);
        assert!(f.db.list_messages_for_thread("eva", "", 20).unwrap().is_empty(), "a launch without a chat posted a chat message");
    }

    /// A `wb` that writes the arguments of `run` and `swarm`, one per line after their count, to
    /// `<dir>/<command>.args`, and knows `--safety`.
    #[cfg(unix)]
    fn recording_wb(dir: &std::path::Path) -> std::path::PathBuf {
        let d = dir.display();
        crate::omp_subagent::write_test_script(
            dir,
            "wb",
            &format!(
                "if [ \"$1 $2\" = \"run --help\" ]; then echo '--safety <LEVEL>  safe | balanced | turbo'; exit 0; fi\ncase \"$1\" in\n  run|swarm) {{ printf '%s\\n' \"$#\"; for a in \"$@\"; do printf '%s\\n' \"$a\"; done; }} > '{d}'/\"$1\".args;;\n  *) echo \"refused $*\" >&2; exit 9;;\nesac\nif [ \"$1\" = swarm ]; then echo '{{\"ok\":true}}'; else echo 'Detached background factory spawned (pid=4242, workflow=x, profile=y).'; fi"
            ),
            "",
        )
    }

    /// The folder limit is enforced inside the launch itself, for a single run and for a swarm:
    /// a folder outside the allowed ones starts nothing, and wb gets the real path that was checked.
    #[cfg(unix)]
    #[test]
    fn launch_starts_only_in_allowed_folders_and_hands_wb_the_real_path() {
        let dir = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("eva-wb-folders-{}", uuid::Uuid::new_v4().simple()));
        let (repo, work, other, scratch) = (dir.join("demo-repo"), dir.join("work"), dir.join("other"), dir.join("one-off"));
        for d in [&repo, &work.join("api"), &other] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::os::unix::fs::symlink(&other, work.join("shortcut")).unwrap();
        let wb = recording_wb(&dir);
        let cfg = WorkbenchPluginConfig {
            wb_bin: wb.display().to_string(),
            default_repo: repo.display().to_string(),
            scratch_repo: scratch.display().to_string(),
            run_folders: vec![work.display().to_string()],
            ..Default::default()
        };
        let env = crate::route::BinEnv::from_process();
        let launch = |folder: &str| launch_wb_task_with(&cfg, folder, "omp-gemini", "explain-loop", "Fix the login test", crate::route::POLICY_DEFAULT, &env, WorkLevel::Balanced);
        let run_args = || std::fs::read_to_string(dir.join("run.args")).unwrap_or_default();
        const LIMIT: &str = "Eva starts runs only in her default folder, the scratch folder, the folders of projects that are switched on, and the folders listed under `[workbench] run_folders` in eva.toml.";

        // Outside, through `..`, and through a link that leaves a listed folder: nothing starts.
        for outside in [other.display().to_string(), format!("{}/../other", work.display()), work.join("shortcut").display().to_string()] {
            let refused = launch(&outside).unwrap_err();
            assert_eq!(refused, format!("{LIMIT} Add {} to that list and restart Eva, or add it as a project.", other.display()), "{outside}");
        }
        assert!(launch(&dir.join("nowhere").display().to_string()).unwrap_err().contains("does not exist on the server"));
        assert_eq!(launch(" ").unwrap_err(), "Name the folder the run should start in.");
        assert_eq!(run_args(), "", "a refused launch must not call wb");

        // The default folder, and a folder inside a listed one written with `..`.
        launch(&repo.display().to_string()).unwrap();
        assert_eq!(run_args(), format!("11\nrun\n--repo\n{}\n--profile\nomp-gemini\n--workflow\nexplain-loop\n--safety\nbalanced\n--bg\nFix the login test\n", repo.display()));
        launch(&format!("{}/api/../api/", work.display())).unwrap();
        assert!(run_args().contains(&format!("--repo\n{}\n--profile", work.join("api").display())), "{}", run_args());

        // `scratch` is the scratch folder, made on first use.
        assert!(!scratch.exists());
        launch("scratch").unwrap();
        assert!(scratch.is_dir());
        assert!(run_args().contains(&format!("--repo\n{}\n", scratch.display())), "{}", run_args());

        // A swarm obeys the same limit.
        let refused = launch_wb_swarm(&cfg, &other.display().to_string(), "{}", WorkLevel::Balanced).unwrap_err();
        assert!(refused.starts_with(LIMIT), "{refused}");
        assert!(!dir.join("swarm.args").exists(), "a refused swarm must not call wb");
        assert_eq!(launch_wb_swarm(&cfg, &work.display().to_string(), "{}", WorkLevel::Balanced).unwrap(), json!({ "ok": true }));
        let swarm = std::fs::read_to_string(dir.join("swarm.args")).unwrap();
        assert!(swarm.ends_with(&format!("--repo\n{}\n--json\n", work.display())), "{swarm}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_job_gets_no_finished_notice() {
        let f = FinishedFixture::new("failed");
        let thread = f.db.create_thread("eva", "lamp").unwrap();
        f.launch(4545, Some(("eva", &thread.id)));
        f.set_instances(vec![run_instance("run-20261206-101500-abcd", 4545, crate::runs::now_epoch(), "failed", "FAILED", "")]);
        let p = poll_workbench_into_inbox(&f.cfg, &f.db).unwrap();
        assert!(p.finished.is_empty(), "{p:?}");
        assert!(f.db.list_messages_for_thread("eva", &thread.id, 20).unwrap().is_empty());
        // The launch is settled: later polls do not ask wb again for it.
        let calls = f.status_calls();
        assert!(poll_workbench_into_inbox(&f.cfg, &f.db).unwrap().finished.is_empty());
        assert_eq!(f.status_calls(), calls);
    }

    #[test]
    fn extract_run_id_parses_wb_run_identifiers() {
        assert_eq!(
            extract_run_id("Spawned run-20261207-220000-ab12 in background (pid=42)."),
            Some("run-20261207-220000-ab12".to_string())
        );
        assert_eq!(extract_run_id("no run id here (run-short)"), None);
    }
}
