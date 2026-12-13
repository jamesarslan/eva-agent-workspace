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
                let state = runs::state_of(r["status"].as_str()?).0;
                let stage = r["stage_id"].as_str().unwrap_or_default();
                Some(json!({"id": id, "state": state, "stage": stage}))
            })
            .collect()
    });
    (age, rows)
}

fn read_snapshot(st: &AppState) -> Value {
    let approvals = st.db.pending_approval_summary().ok();
    let sessions = st.work_sessions.as_ref().and_then(|m| {
        let sessions = m.list_sessions(50).ok()?;
        Some(
            sessions
                .iter()
                .map(|s| {
                    json!({
                        "id": s.id, "status": s.status, "live": s.live,
                        "project_name": s.project_name, "harness": s.harness
                    })
                })
                .collect::<Vec<_>>(),
        )
    });
    let requests = st.work_sessions.as_ref().map(|m| {
        m.list_needs_you()
            .iter()
            .map(|n| json!({"session_id": n.session_id, "kind": n.kind}))
            .collect::<Vec<_>>()
    });
    let (age, runs) = st
        .health_cache
        .read()
        .map(|c| recent_runs(&c))
        .unwrap_or_default();
    json!({
        "pending": approvals.as_ref().map(|(count, _)| count),
        "approval_threads": approvals.as_ref().map(|(_, threads)| threads),
        "sessions": sessions, "needs_you": requests,
        "question_threads": st.questions.pending_threads(),
        "runs": runs, "runs_age_seconds": age,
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
                json!({"id":"one","state":"waiting","stage":"spec"}),
                json!({"id":"two","state":"done","stage":""})
            ]
        );
    }
}
