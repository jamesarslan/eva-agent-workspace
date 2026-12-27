//! What only `eva` in a terminal asks for.
//!
//! These routes sit behind the same bearer token and owner check as the other Work routes.

mod commands;
pub(crate) mod details;
pub(crate) mod steps;

pub(crate) use commands::shortened;

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{header, HeaderMap};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use axum::Router;

use crate::config::EvaConfig;
use crate::work_sessions::WorkSessionManager;
use crate::work_sessions_api::{check_owner, map_err};

#[derive(Clone)]
struct Terminal {
    cfg: Arc<EvaConfig>,
    manager: Arc<WorkSessionManager>,
}

pub(crate) fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, manager: Arc<WorkSessionManager>) -> Router<S> {
    Router::new().route("/api/local/work-sessions/{id}/gauges", get(gauges)).merge(commands::routes()).with_state(Terminal { cfg, manager })
}

/// How full the conversation of a session is, what it used and how fast it goes.
async fn gauges(State(st): State<Terminal>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    if let Err(refused) = check_owner(&st.cfg, &headers) {
        return refused;
    }
    match st.manager.gauges(&id) {
        Ok(gauges) => ([(header::CACHE_CONTROL, "no-store")], Json(gauges)).into_response(),
        Err(e) => map_err(e),
    }
}
