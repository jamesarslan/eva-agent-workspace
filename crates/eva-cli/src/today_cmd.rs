//! A read-only overview. Both output formats use the same small set of fields.

use std::io;
use std::process::ExitCode;

use chrono::DateTime;
use serde::Serialize;
use serde_json::Value;

use crate::daemon_client::{DaemonClient, DaemonError};
use crate::{emit_error, out_line, plural, print_json, Style};

#[derive(Default, PartialEq, Serialize)]
struct Requests {
    questions: usize,
    approvals: usize,
}

#[derive(Default, PartialEq, Serialize)]
struct Sessions {
    starting: usize,
    running: usize,
    waiting: usize,
    idle: usize,
}

#[derive(Default, PartialEq, Serialize)]
struct Runs {
    waiting: usize,
    running: usize,
    failed: usize,
    done: usize,
    stopped: usize,
    unknown: usize,
}

#[derive(Default, PartialEq, Serialize)]
struct Proofs {
    failed: usize,
    unproven: usize,
    verified: usize,
}

#[derive(Default, Serialize)]
struct Routines {
    total: usize,
    enabled: usize,
    running: usize,
    problems: usize,
    next_run_at: Option<String>,
}

#[derive(Default, Serialize)]
struct Today {
    chat_questions: Option<usize>,
    pending_approvals: Option<u64>,
    work_requests: Option<Requests>,
    live_sessions: Option<Sessions>,
    runs: Option<Runs>,
    runs_age_seconds: Option<u64>,
    proofs: Option<Proofs>,
    custom_routines_enabled: Option<bool>,
    routines: Option<Routines>,
    next_commands: Vec<&'static str>,
}

trait TodayApi {
    fn get(&self, path: &str) -> Result<Value, DaemonError>;
}

impl TodayApi for DaemonClient {
    fn get(&self, path: &str) -> Result<Value, DaemonError> {
        self.get_json(path)
    }
}

fn thread_questions(threads: &Value) -> Option<usize> {
    threads
        .as_array()?
        .iter()
        .try_fold(0usize, |total, thread| {
            total.checked_add(usize::try_from(thread["count"].as_u64()?).ok()?)
        })
}

fn legacy_questions(body: &Value) -> Option<usize> {
    body["batches"]
        .as_array()?
        .iter()
        .try_fold(0, |total, batch| {
            Some(total + batch["questions"].as_array()?.len())
        })
}

fn requests(rows: &Value) -> Option<Requests> {
    let mut counts = Requests::default();
    for row in rows.as_array()? {
        match row["kind"].as_str()? {
            "question" => counts.questions += 1,
            "approval" => counts.approvals += 1,
            _ => return None,
        }
    }
    Some(counts)
}

fn sessions(rows: &Value) -> Option<Sessions> {
    let mut counts = Sessions::default();
    for row in rows.as_array()? {
        if !row["live"].as_bool()? {
            continue;
        }
        match row["status"].as_str()? {
            "starting" => counts.starting += 1,
            "running" => counts.running += 1,
            "needs_you" => counts.waiting += 1,
            "idle" => counts.idle += 1,
            _ => return None,
        }
    }
    Some(counts)
}

fn runs(rows: &Value) -> Option<Runs> {
    let mut counts = Runs::default();
    for row in rows.as_array()? {
        match row["state"].as_str()? {
            "waiting" => counts.waiting += 1,
            "running" if row["status"] == "queued" => counts.waiting += 1,
            "running" => counts.running += 1,
            "failed" => counts.failed += 1,
            "done" => counts.done += 1,
            "stopped" => counts.stopped += 1,
            _ => counts.unknown += 1,
        }
    }
    Some(counts)
}

fn proofs(body: &Value) -> Option<Proofs> {
    let mut counts = Proofs::default();
    for row in body["proofs"].as_array()? {
        match row["status"].as_str()? {
            "failed" => counts.failed += 1,
            "unproven" => counts.unproven += 1,
            "verified" => counts.verified += 1,
            _ => return None,
        }
    }
    Some(counts)
}

fn routines(body: &Value) -> Option<Routines> {
    let mut counts = Routines::default();
    let mut next = None;
    for row in body["routines"].as_array()? {
        counts.total += 1;
        if row["enabled"].as_bool()? {
            counts.enabled += 1;
            if !row["next_run_at"].is_null() {
                let at = DateTime::parse_from_rfc3339(row["next_run_at"].as_str()?).ok()?;
                next = Some(next.map_or(at, |prev| at.min(prev)));
            }
        }
        if !row["last_run"].is_null() {
            match row["last_run"]["outcome"].as_str()? {
                "running" => counts.running += 1,
                "failed" | "interrupted" | "missed" => counts.problems += 1,
                _ => {}
            }
        }
    }
    counts.next_run_at = next.map(|at| at.to_rfc3339());
    Some(counts)
}

// Keep independent parts useful on older daemons. Never retry a refused
// request or fall back to listing cards and runs, which can do housekeeping.
fn load(api: &dyn TodayApi) -> Result<Today, DaemonError> {
    let (snapshot, mut first_error) = match api.get("/api/today") {
        Ok(body) if body.is_object() && body["available"] != false && body["error"].is_null() => {
            (body, None)
        }
        Ok(_) => return Err(DaemonError::InvalidJson(String::new())),
        Err(e @ DaemonError::NotFound { .. }) => (Value::Null, Some(e)),
        Err(e) => return Err(e),
    };
    let mut get = |path| match api.get(path) {
        Ok(body) if body["available"] == false || !body["error"].is_null() => Ok(Value::Null),
        Ok(body) => Ok(body),
        Err(
            e @ (DaemonError::Unauthorized
            | DaemonError::HttpStatus {
                status: 403 | 429, ..
            }),
        ) => Err(e),
        Err(e) => {
            first_error.get_or_insert(e);
            Ok(Value::Null)
        }
    };
    let mut today = Today {
        pending_approvals: snapshot["pending"].as_u64(),
        work_requests: requests(&snapshot["needs_you"]),
        live_sessions: sessions(&snapshot["sessions"]),
        runs: runs(&snapshot["runs"]),
        runs_age_seconds: snapshot["runs_age_seconds"].as_u64(),
        custom_routines_enabled: snapshot["custom_routines_enabled"].as_bool(),
        ..Today::default()
    };
    // Only a 404 sets snapshot to null above. Missing fields in a successful
    // response never justify fetching full questions, proof bundles or prompts.
    if snapshot.is_null() {
        today.chat_questions = legacy_questions(&get("/api/questions")?);
        today.proofs = proofs(&get("/api/local/proofs?limit=20")?);
        today.routines = routines(&get("/api/routines/custom")?);
    } else {
        today.chat_questions = thread_questions(&snapshot["question_threads"]);
        let details = get("/api/today/details")?;
        today.proofs = proofs(&details);
        today.custom_routines_enabled = details["custom_routines_enabled"]
            .as_bool()
            .or(today.custom_routines_enabled);
        if today.custom_routines_enabled != Some(false) {
            today.routines = routines(&details);
        }
    }
    // Stored routines can have a calculated time even with scheduling off.
    if today.custom_routines_enabled != Some(true) {
        if let Some(routines) = &mut today.routines {
            routines.next_run_at = None;
        }
    }
    if today.chat_questions.is_none()
        && today.pending_approvals.is_none()
        && today.work_requests.is_none()
        && today.live_sessions.is_none()
        && today.runs.is_none()
        && today.proofs.is_none()
        && today.routines.is_none()
        && today.custom_routines_enabled != Some(false)
    {
        return Err(first_error.unwrap_or_else(|| DaemonError::InvalidJson(String::new())));
    }
    if has_counts(&today.chat_questions)
        || has_counts(&today.pending_approvals)
        || has_counts(&today.runs)
        || has_counts(&today.proofs)
    {
        today.next_commands.push("eva open");
    }
    if has_counts(&today.work_requests) {
        today.next_commands.push("eva work");
    } else if has_counts(&today.live_sessions) {
        today.next_commands.push("eva session ls");
    }
    if today.routines.as_ref().is_some_and(|r| r.total > 0) {
        today.next_commands.push("eva routines list");
    }
    if snapshot.is_null() {
        today.next_commands.push("eva service status");
    }
    Ok(today)
}

fn has_counts<T: Default + PartialEq>(section: &Option<T>) -> bool {
    section
        .as_ref()
        .is_some_and(|counts| *counts != T::default())
}

pub(crate) fn run_today(json: bool, style: &Style) -> io::Result<ExitCode> {
    match DaemonClient::connect_local().and_then(|client| load(&client)) {
        Err(error) => emit_error(connection_message(&error), json, 1),
        Ok(today) if json => print_json(&today),
        Ok(today) => {
            out_line(&today.render(style))?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn counts(values: &[(usize, &str)], empty: &str) -> String {
    let parts: Vec<_> = values
        .iter()
        .filter(|(count, _)| *count != 0)
        .map(|(count, label)| format!("{count} {label}"))
        .collect();
    if parts.is_empty() {
        empty.to_owned()
    } else {
        parts.join(", ")
    }
}

impl Today {
    fn render(&self, style: &Style) -> String {
        let mut lines = vec!["Today".to_owned()];
        let mut row = |label: &str, value: Option<String>| {
            let value = value.unwrap_or_else(|| style.yellow("unavailable"));
            lines.push(format!("  {label:<19}{value}"));
        };
        row(
            "Chat questions",
            self.chat_questions.map(|n| format!("{n} pending")),
        );
        row(
            "Approval cards",
            self.pending_approvals.map(|n| format!("{n} pending")),
        );
        row(
            "Work requests",
            self.work_requests.as_ref().map(|w| {
                let questions = plural(w.questions, "question", "questions");
                let approvals = plural(w.approvals, "approval", "approvals");
                match (w.questions, w.approvals) {
                    (0, 0) => "none pending".to_owned(),
                    (0, _) => approvals,
                    (_, 0) => questions,
                    _ => format!("{questions}, {approvals}"),
                }
            }),
        );
        row(
            "Live sessions",
            self.live_sessions.as_ref().map(|w| {
                counts(
                    &[
                        (w.waiting, "waiting"),
                        (w.running, "working"),
                        (w.starting, "starting"),
                        (w.idle, "idle"),
                    ],
                    "none",
                )
            }),
        );
        row(
            "Recent local runs",
            self.runs.as_ref().map(|r| {
                let mut summary = counts(
                    &[
                        (r.waiting, "waiting"),
                        (r.running, "running"),
                        (r.failed, "failed"),
                        (r.done, "done"),
                        (r.stopped, "stopped"),
                        (r.unknown, "unknown"),
                    ],
                    "none",
                );
                if let Some(age) = self.runs_age_seconds {
                    summary.push_str(&format!(" (checked {age}s ago)"));
                }
                summary
            }),
        );
        row(
            "Recent proofs",
            self.proofs.as_ref().map(|p| {
                counts(
                    &[
                        (p.failed, "failed"),
                        (p.unproven, "unproven"),
                        (p.verified, "verified"),
                    ],
                    "none recorded",
                )
            }),
        );
        if self.custom_routines_enabled == Some(false) {
            row("Custom routines", Some("off".into()));
        } else {
            row(
                "Custom routines",
                self.routines.as_ref().map(|r| {
                    let mut line = format!("{} of {} enabled", r.enabled, r.total);
                    if self.custom_routines_enabled.is_none() {
                        line.push_str(" in settings, scheduler status unknown");
                    }
                    if r.running > 0 {
                        line.push_str(&format!(", {} running", r.running));
                    }
                    if r.problems > 0 {
                        line.push_str(&format!(", {} with problems", r.problems));
                    }
                    line
                }),
            );
            if let Some(next) = self
                .routines
                .as_ref()
                .and_then(|r| r.next_run_at.as_deref())
                .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
            {
                row(
                    "Next scheduled",
                    Some(next.format("%b %-d at %H:%M %:z").to_string()),
                );
            }
        }
        if !self.next_commands.is_empty() {
            lines.push(String::new());
            lines.push("See details".to_owned());
            for command in &self.next_commands {
                let hint = match *command {
                    "eva open" => "Review chat, approvals, runs and proofs",
                    "eva work" => "Review pending Work requests",
                    "eva session ls" => "Find a live session",
                    "eva routines list" => "Check schedules and last results",
                    "eva service status" => "Check the daemon and its version",
                    _ => "",
                };
                lines.push(format!("  {command:<22}{hint}"));
            }
        }
        lines.join("\n")
    }
}

// Daemon errors can include the response body, a folder or a URL. Never include
// those in the overview, even if a different service answered the request.
fn connection_message(error: &DaemonError) -> &'static str {
    match error {
        DaemonError::OtherCopy(_) => "Another copy of Eva answered. Check `eva service status`.",
        DaemonError::NotRunning(_) | DaemonError::Transport(_) => {
            "Eva is not answering. Check `eva service status`."
        }
        DaemonError::Config(_) => "Check this installation's settings with `eva doctor`.",
        DaemonError::Unauthorized | DaemonError::HttpStatus { status: 403, .. } => {
            "Eva denied access to Today. Check this installation's sign-in settings."
        }
        DaemonError::NotFound { .. } => "Today is unavailable on this daemon. Check `eva update`.",
        _ => "Eva could not load Today. Check `eva service status`.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Fake<F: Fn(&str) -> Result<Value, DaemonError>>(F);

    impl<F: Fn(&str) -> Result<Value, DaemonError>> TodayApi for Fake<F> {
        fn get(&self, path: &str) -> Result<Value, DaemonError> {
            (self.0)(path)
        }
    }

    #[test]
    fn explicit_queue_status_is_waiting_while_older_run_states_still_work() {
        let counts = runs(&json!([
            {"state":"running","status":"queued"},
            {"state":"waiting","status":"paused"},
            {"state":"waiting"},
            {"state":"running"}
        ]))
        .unwrap();
        assert_eq!((counts.waiting, counts.running), (3, 1));
    }

    #[test]
    fn empty_is_distinct_from_unavailable_and_switched_off() {
        let today = load(&Fake(|path| match path {
            "/api/today" => Ok(json!({
                "pending": 0, "needs_you": [], "sessions": [], "question_threads": [],
                "runs": null, "runs_age_seconds": 108,
                "custom_routines_enabled": false
            })),
            "/api/today/details" => {
                Ok(json!({"proofs": [], "routines": null, "custom_routines_enabled": false}))
            }
            _ => panic!("unexpected request for {path}"),
        }))
        .unwrap();
        let doc = serde_json::to_value(&today).unwrap();
        assert_eq!(doc["pending_approvals"], 0);
        assert_eq!(doc["chat_questions"], 0);
        assert_eq!(doc["proofs"]["verified"], 0);
        assert_eq!(doc["runs"], Value::Null);
        assert_eq!(doc["custom_routines_enabled"], false);
        assert_eq!(doc["routines"], Value::Null);
        assert!(today.next_commands.is_empty());
        let text = today.render(&Style::plain());
        assert!(text.contains("none pending"));
        assert!(text.contains("none recorded"));
        assert!(text
            .lines()
            .any(|line| line.contains("Recent local runs") && line.ends_with("unavailable")));
        assert!(text
            .lines()
            .any(|line| line.contains("Custom routines") && line.ends_with("off")));
    }

    #[test]
    fn older_daemons_keep_the_sections_they_support_without_echoing_errors() {
        let today = load(&Fake(|path| match path {
            "/api/today" => Err(DaemonError::NotFound {
                message: Some("private detail".into()),
            }),
            "/api/questions" => {
                Ok(json!({"batches": [{"questions": [{}]}, {"questions": [{}, {}]}]}))
            }
            "/api/local/proofs?limit=20" => Ok(json!({"available": false, "proofs": []})),
            "/api/routines/custom" => Ok(json!({"routines": []})),
            _ => panic!("unexpected fallback to {path}"),
        }))
        .unwrap();
        assert_eq!(today.chat_questions, Some(3));
        assert!(today.pending_approvals.is_none());
        assert!(today.proofs.is_none());
        assert_eq!(today.routines.as_ref().unwrap().total, 0);
        assert_eq!(today.next_commands, ["eva open", "eva service status"]);
        assert!(!today.render(&Style::plain()).contains("private detail"));
        assert!(!serde_json::to_string(&today)
            .unwrap()
            .contains("private detail"));
    }

    fn assert_unknown_scheduler(today: &Today) {
        let doc = serde_json::to_value(today).unwrap();
        assert_eq!(doc["custom_routines_enabled"], Value::Null);
        assert_eq!(doc["routines"]["enabled"], 1);
        assert_eq!(doc["routines"]["next_run_at"], Value::Null);
        assert!(!doc.to_string().contains("private detail"));
        let text = today.render(&Style::plain());
        assert!(text.contains("scheduler status unknown"));
        assert!(!text.contains("Next scheduled"));
        assert!(!text.contains("private detail"));
    }

    #[test]
    fn partial_snapshots_only_read_compact_details() {
        for snapshot in [
            json!({"pending": 2}),
            json!({"pending": 2, "question_threads": null}),
            json!({"pending": 2, "question_threads": [{"count": "private detail"}]}),
        ] {
            let today = load(&Fake(|path| match path {
                "/api/today" => Ok(snapshot.clone()),
                "/api/today/details" => Ok(json!({
                    "proofs": [{"status": "verified"}],
                    "routines": [{"enabled": true, "next_run_at": "2026-12-10T09:00:00Z"}]
                })),
                _ => panic!("unexpected fallback to {path}"),
            }))
            .unwrap();
            assert_eq!(today.pending_approvals, Some(2));
            assert!(today.chat_questions.is_none());
            assert_eq!(today.proofs.as_ref().unwrap().verified, 1);
            assert_unknown_scheduler(&today);
        }
    }

    #[test]
    fn invalid_snapshot_bodies_fail_without_requesting_more_data() {
        for body in [
            Value::Null,
            json!([]),
            json!({"available": false, "pending": 0}),
            json!({"error": "private detail"}),
        ] {
            let result = load(&Fake(|path| {
                assert_eq!(path, "/api/today");
                Ok(body.clone())
            }));
            assert!(matches!(result, Err(DaemonError::InvalidJson(_))));
        }
    }

    #[test]
    fn legacy_routine_rows_do_not_confirm_the_scheduler_is_on() {
        let today = load(&Fake(|path| match path {
            "/api/today" => Err(DaemonError::NotFound { message: None }),
            "/api/questions" => Ok(json!({"batches": []})),
            "/api/local/proofs?limit=20" => Ok(json!({"proofs": []})),
            "/api/routines/custom" => Ok(json!({"routines": [{
                "enabled": true, "next_run_at": "2026-12-10T09:00:00Z", "prompt": "private detail"
            }]})),
            _ => panic!("unexpected request for {path}"),
        }))
        .unwrap();
        assert_unknown_scheduler(&today);
    }

    #[test]
    fn partial_counts_never_hide_a_refused_details_request() {
        let result = load(&Fake(|path| match path {
            "/api/today" => Ok(json!({"pending": 2})),
            "/api/today/details" => Err(DaemonError::Unauthorized),
            _ => panic!("unexpected fallback to {path}"),
        }));
        assert!(matches!(result, Err(DaemonError::Unauthorized)));
    }

    #[test]
    fn failed_details_preserve_counts_without_fetching_full_records() {
        let today = load(&Fake(|path| match path {
            "/api/today" => Ok(json!({
                "pending": 1,
                "question_threads": [{"count": 2}, {"count": 3}],
                "runs": [{"state": "running"}]
            })),
            "/api/today/details" => Err(DaemonError::NotFound {
                message: Some("private detail".into()),
            }),
            _ => panic!("unexpected fallback to {path}"),
        }))
        .unwrap();
        assert_eq!(today.chat_questions, Some(5));
        assert_eq!(today.pending_approvals, Some(1));
        assert_eq!(today.runs.as_ref().unwrap().running, 1);
        assert!(today.proofs.is_none());
        assert!(today.routines.is_none());
        assert!(!today.render(&Style::plain()).contains("private detail"));
    }

    #[test]
    fn unavailable_snapshot_does_not_trigger_bulk_requests() {
        let error = load(&Fake(|path| {
            assert_eq!(path, "/api/today");
            Err(DaemonError::HttpStatus {
                status: 503,
                message: "private detail".into(),
            })
        }))
        .err()
        .unwrap();
        assert!(!connection_message(&error).contains("private detail"));
    }

    #[test]
    fn malformed_fields_never_turn_into_false_empty_lists_or_proof() {
        assert!(thread_questions(&json!([{"count": u64::MAX}, {"count": 1}])).is_none());
        assert!(thread_questions(&json!([{"count": -1}])).is_none());
        assert!(thread_questions(&json!([{}])).is_none());
        assert!(legacy_questions(&json!({"batches": [{}]})).is_none());
        assert!(requests(&json!([{"kind": "other"}])).is_none());
        assert!(sessions(&json!([{"status": "idle"}])).is_none());
        assert!(proofs(&json!({"proofs": [{"status": "done"}]})).is_none());
        assert!(
            routines(&json!({"routines": [{"enabled": true, "next_run_at": "bad time"}]}))
                .is_none()
        );
        assert!(load(&Fake(|_| Ok(json!({})))).is_err());
    }

    #[test]
    fn earliest_schedule_uses_absolute_time_and_only_enabled_routines() {
        let summary = routines(&json!({"routines": [
            {"enabled": true, "next_run_at": "2026-12-10T07:30:00Z"},
            {"enabled": true, "next_run_at": "2026-12-10T08:00:00+01:00", "last_run": {"outcome": "running"}},
            {"enabled": false, "next_run_at": "2026-12-10T06:00:00Z"},
            {"enabled": true, "last_run": {"outcome": "missed"}}
        ]})).unwrap();
        assert_eq!(summary.total, 4);
        assert_eq!(summary.enabled, 3);
        assert_eq!(summary.running, 1);
        assert_eq!(summary.problems, 1);
        assert_eq!(
            summary.next_run_at.as_deref(),
            Some("2026-12-10T08:00:00+01:00")
        );
    }
}
