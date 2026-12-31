//! Small, read-only snapshot for the web and CLI. Don't prepare approval
//! plans, inspect project folders, or launch wb on a dashboard refresh.
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use serde_json::{json, Value};

use crate::{check_cf_access, custom_routines, proof_api, runs, AppState, CachedSystemHealth};

// The health worker refreshes every 20s plus probe time. Report a missed
// refresh as unavailable instead of leaving a stuck run looking live.
const MAX_AGE_SECONDS: u64 = 90;

fn recent_runs(cache: &CachedSystemHealth) -> (Option<u64>, Option<Vec<Value>>) {
    let age = cache.refreshed_at.map(|t| t.elapsed().as_secs());
    let wb = &cache.workbench;
    if !matches!(age, Some(0..=MAX_AGE_SECONDS)) || !wb["error"].is_null() {
        return (age, None);
    }
    let rows = wb["instances"].as_array().and_then(|items| {
        items
            .iter()
            .map(|r| {
                let id = r["instance_id"].as_str().filter(|s| !s.is_empty())?;
                let status = r["status"].as_str()?;
                let state = runs::state_of(status).0;
                let stage = r["stage_id"].as_str().unwrap_or_default();
                let mut row = json!({"id": id, "state": state, "stage": stage});
                // Keep the shared state machine. Only disambiguate states that
                // change the next step, never copy a task, path or log message.
                if matches!(
                    status,
                    "queued" | "paused" | "awaiting_approval" | "needs_input" | "blocked"
                ) {
                    row["status"] = json!(status);
                }
                if let Some(at) = r["updated_at"].as_f64().filter(|n| *n > 0.0) {
                    let stamp = runs::iso(at);
                    if !stamp.is_empty() {
                        row["updated_at"] = json!(stamp);
                    }
                }
                if let Some(name) = r["harness"].as_str() {
                    let worker = name.to_ascii_lowercase();
                    if matches!(
                        worker.as_str(),
                        "omp" | "codex" | "agy" | "claude" | "deepseek" | "pi+qwen"
                    ) {
                        row["harness"] = json!(worker);
                    }
                }
                Some(row)
            })
            .collect()
    });
    (age, rows)
}

/// Local runs that ask the owner for an answer or an approval.
pub(super) fn runs_for_owner(st: &AppState) -> usize {
    let asks = |r: &&Value| matches!(r["status"].as_str(), Some("awaiting_approval" | "needs_input"));
    let runs = st.health_cache.read().ok().and_then(|c| recent_runs(&c).1);
    runs.map_or(0, |rows| rows.iter().filter(asks).count())
}

fn read_snapshot(st: &AppState) -> Value {
    let approvals = st.db.pending_approval_summary().ok();
    let mut open_work = None;
    let sessions = st.work_sessions.as_ref().and_then(|m| {
        let sessions = m.list_sessions(50).ok()?;
        let mut open = json!(m.open_work(&sessions, &m.list_needs_you()));
        st.db.secrets_vault.scrub_event(&mut open);
        open_work = Some(open);
        Some(
            sessions
                .iter()
                .map(|s| {
                    json!({
                        "id": s.id, "status": s.status, "live": s.live,
                        "project_name": s.project_name, "harness": s.harness,
                        "updated_at": s.updated_at
                    })
                })
                .collect::<Vec<_>>(),
        )
    });
    let requests = st.work_sessions.as_ref().map(|m| {
        m.list_needs_you()
            .iter()
            .map(|n| {
                json!({
                    "session_id": n.session_id, "kind": n.kind,
                    "harness": n.harness, "created_at": n.created_at
                })
            })
            .collect::<Vec<_>>()
    });
    let (age, runs) = st
        .health_cache
        .read()
        .map(|c| recent_runs(&c))
        .unwrap_or_default();
    // Show the destination, never message text, prompts, app names or tool results.
    let routine_runs = st.cfg.routines.custom_enabled.then(|| {
        custom_routines::list_all_runs(&st.db, 5, None)
            .0
            .iter()
            .map(|r| {
                let mut value = json!({"id":r.run.id, "name":r.routine_name, "outcome":r.run.outcome});
                if matches!(r.run.outcome.as_str(), "done" | "failed" | "interrupted") {
                    value["routine_id"] = json!(r.run.routine_id);
                    value["finished_at"] = json!(r.run.finished_at);
                    if r.run.outcome == "done" {
                        // An edited routine may now belong to a different assistant.
                        if let Ok(Some(thread)) = st.db.get_thread(&r.run.thread_id) {
                            if thread.archived_at.is_none() {
                                value["thread_id"] = json!(thread.id);
                                value["agent"] = json!(thread.dot_id);
                            }
                        }
                    }
                }
                value
            })
            .collect::<Vec<_>>()
    });
    json!({
        "pending": approvals.as_ref().map(|(count, _)| count),
        "approval_threads": approvals.as_ref().map(|(_, threads)| threads),
        "sessions": sessions, "needs_you": requests, "open_work": open_work,
        "question_threads": st.questions.pending_threads(),
        "runs": runs, "runs_age_seconds": age, "routine_runs": routine_runs,
        "custom_routines_enabled": st.cfg.routines.custom_enabled
    })
}

// Read the more expensive sections separately. Only return fields that the
// dashboard needs, never a proof body, command output or a routine's prompt.
pub(super) fn read_details(st: &AppState, artifacts: &std::path::Path) -> Value {
    let proofs = proof_api::list_combined_proofs(&st.db, artifacts, None, None, 20)
        .ok()
        .map(|items| {
            items
                .into_iter()
                .map(|p| {
                    json!({
                        "id":p.id, "status":p.status, "candidate_sha":p.candidate_sha,
                        "stage":p.stage, "created_at":p.created_at
                    })
                })
                .collect::<Vec<_>>()
        });
    let enabled = st.cfg.routines.custom_enabled;
    let routines = if enabled {
        custom_routines::list_records(&st.db).ok().map(|records| {
            records
                .iter()
                .map(|r| {
                    let view =
                        custom_routines::build_view(&st.db, r, &custom_routines::SystemLocalClock);
                    json!({
                        "id":view.id, "name":view.name, "enabled":view.enabled, "next_run_at":view.next_run_at,
                        "last_run":view.last_run.map(|run| json!({"outcome":run.outcome}))
                    })
                })
                .collect::<Vec<_>>()
        })
    } else {
        None
    };
    json!({"proofs": proofs, "routines": routines, "custom_routines_enabled": enabled})
}

pub(super) async fn snapshot(State(st): State<AppState>, headers: HeaderMap) -> Response {
    respond(st, headers, read_snapshot).await
}

pub(super) async fn details(State(st): State<AppState>, headers: HeaderMap) -> Response {
    respond(st, headers, |st| {
        read_details(st, &proof_api::default_wb_artifacts_dir())
    })
    .await
}

async fn respond(st: AppState, headers: HeaderMap, read: fn(&AppState) -> Value) -> Response {
    if let Err(e) = check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    match tokio::task::spawn_blocking(move || read(&st)).await {
        Ok(v) => ([(header::CACHE_CONTROL, "no-store")], Json(v)).into_response(),
        Err(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "Could not read the workspace right now."})),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn today_distinguishes_empty_stale_and_unavailable_runs() {
        let mut cache = CachedSystemHealth {
            workbench: json!({"instances":[]}),
            ..Default::default()
        };
        assert_eq!(recent_runs(&cache), (None, None));
        cache.refreshed_at = Some(Instant::now());
        assert_eq!(recent_runs(&cache).1, Some(vec![]));
        cache.refreshed_at = Some(Instant::now() - Duration::from_secs(MAX_AGE_SECONDS + 1));
        assert!(recent_runs(&cache).1.is_none());
        cache.refreshed_at = Some(Instant::now());
        cache.workbench = json!({"error":"unavailable","instances":[]});
        assert!(recent_runs(&cache).1.is_none());
        cache.workbench = json!({"instances":[{"status":"running"}]});
        assert!(recent_runs(&cache).1.is_none());
    }

    #[test]
    fn today_uses_the_run_state_machine_and_omits_prompts_and_paths() {
        let cache = CachedSystemHealth {
            workbench: json!({"instances":[
                {"instance_id":"one", "status":"needs_input", "stage_id":"spec",
                 "task":"hidden task", "cwd":"hidden folder"},
                {"instance_id":"two","status":"merged"}
            ]}),
            refreshed_at: Some(Instant::now()),
            ..Default::default()
        };
        assert_eq!(
            recent_runs(&cache).1.unwrap(),
            vec![
                json!({"id":"one","state":"waiting","status":"needs_input","stage":"spec"}),
                json!({"id":"two","state":"done","stage":""})
            ]
        );
    }

    #[test]
    fn today_distinguishes_direct_requests_from_paused_and_queued_runs() {
        let cache = CachedSystemHealth {
            workbench: json!({"instances":[
                {"instance_id":"a", "status":"awaiting_approval", "updated_at":60.5, "harness":"OMP"},
                {"instance_id":"b", "status":"paused", "updated_at":0, "harness":"hidden label"},
                {"instance_id":"c", "status":"queued", "updated_at":"unavailable"},
                {"instance_id":"d", "status":"blocked"},
                {"instance_id":"e", "status":"unknown detail"}
            ]}),
            refreshed_at: Some(Instant::now()),
            ..Default::default()
        };
        let rows = recent_runs(&cache).1.unwrap();
        assert_eq!(
            rows[0],
            json!({
                "id":"a","state":"waiting","status":"awaiting_approval","stage":"",
                "updated_at":"1970-01-01T00:01:00Z","harness":"omp"
            })
        );
        assert_eq!(
            rows[1],
            json!({"id":"b","state":"waiting","status":"paused","stage":""})
        );
        assert_eq!(
            rows[2],
            json!({"id":"c","state":"running","status":"queued","stage":""})
        );
        assert_eq!(
            rows[3],
            json!({"id":"d","state":"failed","status":"blocked","stage":""})
        );
        assert_eq!(rows[4], json!({"id":"e","state":"unknown","stage":""}));
    }
}
