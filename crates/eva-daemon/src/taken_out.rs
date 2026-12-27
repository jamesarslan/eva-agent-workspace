//! What still asks for the two abilities that were taken out of Eva: phone apps, which come apart
//! from her, for recordings, and a page of the version before that is still open for release plans.
//! Reading the recordings answers that there is nothing. Everything else is told in one sentence
//! that it is gone. What was saved before stays where it lies.

use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{any, get};
use axum::Router;
use futures_util::StreamExt;
use serde_json::{json, Value};

use crate::AppState;

/// The largest recording that an app could send.
const LARGEST: usize = 512 << 20;
/// How long the next piece of it may take.
const PATIENCE: Duration = Duration::from_secs(10);

pub(crate) fn routes() -> Router<AppState> {
    let recordings = |st, headers, body| gone(st, headers, body, "Eva no longer takes recordings from the phone. The ones she has stay in her data folder.");
    let plans = |st, headers, body| gone(st, headers, body, "Eva no longer has release plans, and the ones you made stay in her data folder. Reload this page.");
    Router::new()
        .route("/api/recordings", get(list))
        .route("/api/recordings/{*rest}", any(recordings))
        .route("/api/local/release-plans", any(plans))
        .route("/api/local/release-plans/{*rest}", any(plans))
}

/// `GET /api/recordings`, only for older phone apps.
async fn list(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(refused) = crate::check_cf_access(&st.cfg, &headers) {
        return refused.into_response();
    }
    Json(json!({ "recordings": [], "next_cursor": null })).into_response()
}

async fn gone(State(st): State<AppState>, headers: HeaderMap, body: Body, why: &'static str) -> Response {
    if let Err(refused) = crate::check_cf_access(&st.cfg, &headers) {
        return refused.into_response();
    }
    // An answer before the end of an upload can break the connection. The app would then see
    // trouble with the network in place of the sentence, so all of it is read and thrown away.
    let (mut parts, mut seen) = (body.into_data_stream(), 0);
    while let Ok(Some(Ok(part))) = tokio::time::timeout(PATIENCE, parts.next()).await {
        seen += part.len();
        if seen > LARGEST {
            break;
        }
    }
    (StatusCode::GONE, Json(json!({ "error": why, "code": "taken_out" }))).into_response()
}

/// `recordings` in `GET /api/overview`, only for older phone apps.
pub(crate) fn overview() -> Value {
    json!({
        "enabled": false,
        "total": 0,
        "in_progress": 0,
        "counts": {
            "uploaded": 0, "transcribing": 0, "transcribed": 0, "analysing": 0,
            "analysed": 0, "proposing": 0, "ready": 0, "failed": 0,
        },
        "waiting": null,
        "recent": [],
    })
}
