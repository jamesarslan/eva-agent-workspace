//! `GET` / `PUT /api/local/work-level`: the computer-wide ceiling on what Eva may do without
//! asking (Safe, Balanced, Turbo).
//!
//! The level lives in `<EVA_HOME>/work-level.json` (see `eva-worklevel`) and is read fresh on
//! every request, so `eva level` at the computer takes effect without restarting the daemon.
//! Over HTTP the level can only be kept or lowered: raising happens at the computer
//! (`eva level <name>` or `eva setup`), and Turbo also needs a typed confirmation there.

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use axum::Router;
use eva_worklevel::{ChangeError, SetFrom, WorkLevel};
use serde_json::{json, Value};

use crate::config::EvaConfig;

#[derive(Clone)]
pub struct WorkLevelState {
    cfg: Arc<EvaConfig>,
    home: PathBuf,
}

/// Mount `/api/local/work-level` for the daemon's data folder (`EVA_HOME`, the folder that
/// holds `eva.db`; the same folder `eva level` writes to).
pub fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, home: PathBuf) -> Router<S> {
    routes_with_state(WorkLevelState { cfg, home })
}

/// Mount `/api/local/work-level` with explicit state.
pub fn routes_with_state<S: Clone + Send + Sync + 'static>(state: WorkLevelState) -> Router<S> {
    Router::new()
        .route("/api/local/work-level", get(api_get).put(api_put))
        .with_state(state)
}

#[cfg(test)]
impl WorkLevelState {
    pub fn for_home(cfg: Arc<EvaConfig>, home: PathBuf) -> Self {
        Self { cfg, home }
    }
}

fn err(status: StatusCode, body: Value) -> Response {
    (status, Json(body)).into_response()
}

async fn api_get(State(st): State<WorkLevelState>, headers: HeaderMap) -> Response {
    if let Err(e) = crate::factories_api::owner(&st.cfg, &headers) {
        return e;
    }
    let home = st.home.clone();
    match tokio::task::spawn_blocking(move || eva_worklevel::status_json(&home)).await {
        Ok(body) => Json(body).into_response(),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "error": "Reading the safety level failed.", "code": "internal" }),
        ),
    }
}

async fn api_put(
    State(st): State<WorkLevelState>,
    headers: HeaderMap,
    body: Option<Json<Value>>,
) -> Response {
    if let Err(e) = crate::factories_api::owner(&st.cfg, &headers) {
        return e;
    }
    let raw = body
        .as_ref()
        .and_then(|Json(v)| v.get("level"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let to = match WorkLevel::parse(&raw) {
        Ok(l) => l,
        Err(msg) => {
            return err(
                StatusCode::BAD_REQUEST,
                json!({ "error": msg, "code": "unknown_level" }),
            )
        }
    };
    let home = st.home.clone();
    let res = tokio::task::spawn_blocking(move || {
        eva_worklevel::lower(&home, to, SetFrom::App).map(|_| eva_worklevel::status_json(&home))
    })
    .await;
    match res {
        Ok(Ok(body)) => Json(body).into_response(),
        Ok(Err(ChangeError::Raise { to })) => err(
            StatusCode::FORBIDDEN,
            json!({
                "error": eva_worklevel::raise_refusal_sentence(to),
                "code": "raise_on_computer",
                "command": to.raise_command(),
            }),
        ),
        Ok(Err(ChangeError::Io(msg))) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "error": msg, "code": "write_failed" }),
        ),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "error": "Changing the safety level failed.", "code": "internal" }),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::fs;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "eva-work-level-api-{prefix}-{}",
                uuid::Uuid::new_v4().simple()
            ));
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    async fn spawn_app(home: PathBuf) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app: Router =
            routes_with_state(WorkLevelState::for_home(Arc::new(EvaConfig::default()), home));
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        base
    }

    fn http_req(method: &str, url: &str, body: Option<Value>) -> (u16, Value) {
        let req = ureq::request(method, url);
        let res = match body {
            Some(v) => req.send_json(v),
            None => req.call(),
        };
        match res {
            Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
            Err(ureq::Error::Status(code, r)) => (code, r.into_json().unwrap_or(Value::Null)),
            Err(e) => panic!("{method} {url} failed: {e}"),
        }
    }

    #[tokio::test]
    async fn work_level_get_defaults_to_safe_and_lists_levels_in_contract_shape() {
        let home = TempDir::new("default");
        let base = spawn_app(home.0.clone()).await;
        tokio::task::spawn_blocking(move || {
            let (st, b) = http_req("GET", &format!("{base}/api/local/work-level"), None);
            assert_eq!(st, 200, "{b}");
            assert_eq!(b["level"], "safe");
            assert!(b["set_at"].is_null(), "never set: {b}");
            assert!(b["set_from"].is_null(), "never set: {b}");
            let ids: Vec<&str> = b["levels"]
                .as_array()
                .unwrap()
                .iter()
                .map(|l| l["id"].as_str().unwrap())
                .collect();
            assert_eq!(ids, ["safe", "balanced", "turbo"]);
            assert_eq!(b["levels"][0]["tagline"], "Eva asks first.");
            assert_eq!(b["levels"][2]["tagline"], "Workers can change or delete files without asking.");
            assert!(b["levels"][2]["summary"].as_str().unwrap().contains("Work sessions and Chat still follow their own approval rules."));
            assert_eq!(b["levels"][0]["factory_levels"], json!(["guarded"]));
            assert_eq!(
                b["levels"][2]["factory_levels"],
                json!(["guarded", "assisted", "autonomous"])
            );
            assert_eq!(
                b["raise_commands"],
                json!({ "balanced": "eva level balanced", "turbo": "eva level turbo" })
            );
            assert_eq!(b["history"], json!([]));
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn work_level_put_lowers_records_history_and_refuses_raising() {
        let home = TempDir::new("put");
        // Set at the computer first (what `eva level turbo` does).
        eva_worklevel::set(&home.0, WorkLevel::Turbo, SetFrom::Computer).unwrap();
        let base = spawn_app(home.0.clone()).await;
        let home_path = home.0.clone();
        tokio::task::spawn_blocking(move || {
            let url = format!("{base}/api/local/work-level");
            let (st, b) = http_req("GET", &url, None);
            assert_eq!(st, 200);
            assert_eq!(b["level"], "turbo");
            assert_eq!(b["set_from"], "computer");
            assert_eq!(b["raise_commands"], json!({}));

            // Lowering works and is recorded as coming from the app.
            let (st, b) = http_req("PUT", &url, Some(json!({ "level": "balanced" })));
            assert_eq!(st, 200, "{b}");
            assert_eq!(b["level"], "balanced");
            assert_eq!(b["set_from"], "app");
            assert_eq!(b["history"][0]["from"], "turbo");
            assert_eq!(b["history"][0]["to"], "balanced");
            assert_eq!(b["history"][0]["set_from"], "app");
            assert_eq!(b["raise_commands"], json!({ "turbo": "eva level turbo" }));

            // The same level is fine and records nothing.
            let (st, b) = http_req("PUT", &url, Some(json!({ "level": "balanced" })));
            assert_eq!(st, 200);
            assert_eq!(b["history"].as_array().unwrap().len(), 2);

            // Raising is refused with the command to run at the computer.
            let (st, b) = http_req("PUT", &url, Some(json!({ "level": "turbo" })));
            assert_eq!(st, 403, "{b}");
            assert_eq!(b["code"], "raise_on_computer");
            assert_eq!(b["command"], "eva level turbo");
            assert_eq!(
                b["error"],
                "A higher level can only be switched on at the computer Eva runs on. Run: eva level turbo"
            );
            assert_eq!(eva_worklevel::current_level(&home_path), WorkLevel::Balanced);

            // Unknown words and a missing level are refused.
            let (st, b) = http_req("PUT", &url, Some(json!({ "level": "loose" })));
            assert_eq!(st, 400, "{b}");
            assert_eq!(b["code"], "unknown_level");
            let (st, b) = http_req("PUT", &url, Some(json!({})));
            assert_eq!(st, 400, "{b}");
            assert_eq!(b["code"], "unknown_level");

            // Lowering to Safe from the app.
            let (st, b) = http_req("PUT", &url, Some(json!({ "level": "safe" })));
            assert_eq!(st, 200);
            assert_eq!(b["level"], "safe");
            assert_eq!(b["history"][0]["to"], "safe");
        })
        .await
        .unwrap();
    }
}
