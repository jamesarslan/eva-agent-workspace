//! Routes that keep Work tidy: what is left in a session, handovers and work copies.
//!
//! They sit behind the same bearer token and owner check as the other Work routes.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use axum::Router;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::watch;

use crate::config::EvaConfig;
use crate::work_sessions::handover::{Notes, ASK_FOR_NOTES, MAX_NOTE};
use crate::work_sessions::work_copy::cleanup::Cleanup;
use crate::work_sessions::{WorkSessionError, WorkSessionManager};
use crate::work_sessions_api::{check_owner, map_err};

/// How long a listing request waits before telling the person that Eva is still looking.
const LOOK_LIMIT: Duration = Duration::from_secs(8);
/// Asking GitHub about pull requests can take longer than reading local folders alone.
const PULLS_LOOK_LIMIT: Duration = Duration::from_secs(60);

#[cfg(target_os = "macos")]
const STILL_LOOKING: &str = "Eva is still waiting for your project folders. macOS may be asking on this computer whether Eva may read a folder. Answer that question, then try again.";

#[cfg(not(target_os = "macos"))]
const STILL_LOOKING: &str = "Eva is still waiting for your project folders. A folder may be on a drive or a computer that does not answer. Try again in a moment.";

type ListCopies = Arc<dyn Fn(&WorkSessionManager, bool) -> Value + Send + Sync>;

struct ActiveLook {
    pulls: bool,
    done: watch::Receiver<Option<Value>>,
}

/// One work-copies look at a time. A running look is left alone when a request gives up, and frees
/// its place once it returns or panics.
#[derive(Clone, Default)]
struct CopiesLook {
    active: Arc<Mutex<Option<ActiveLook>>>,
}

/// Frees the place when the look is over, and says what it found. A panic leaves nothing to say.
struct LookGuard {
    active: Arc<Mutex<Option<ActiveLook>>>,
    tx: watch::Sender<Option<Value>>,
    found: Option<Value>,
}

impl Drop for LookGuard {
    fn drop(&mut self) {
        *self.active.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if let Some(found) = self.found.take() {
            let _ = self.tx.send(Some(found));
        }
    }
}

#[derive(Clone)]
struct Tidy {
    cfg: Arc<EvaConfig>,
    manager: Arc<WorkSessionManager>,
    copies_look: CopiesLook,
    list_copies: ListCopies,
    look_limit: Duration,
    pulls_look_limit: Duration,
}

impl Tidy {
    fn new(cfg: Arc<EvaConfig>, manager: Arc<WorkSessionManager>) -> Self {
        Self {
            cfg,
            manager,
            copies_look: CopiesLook::default(),
            list_copies: Arc::new(|m, pulls| protected(m, m.work_copies(pulls))),
            look_limit: LOOK_LIMIT,
            pulls_look_limit: PULLS_LOOK_LIMIT,
        }
    }
}

pub(crate) fn routes<S: Clone + Send + Sync + 'static>(
    cfg: Arc<EvaConfig>,
    manager: Arc<WorkSessionManager>,
) -> Router<S> {
    routes_with(Tidy::new(cfg, manager))
}

fn routes_with<S: Clone + Send + Sync + 'static>(state: Tidy) -> Router<S> {
    Router::new()
        .route("/api/local/work-sessions/{id}/left", get(left))
        .route("/api/local/work-sessions/{id}/handover", get(draft).post(preview))
        .route("/api/local/work-copies", get(copies))
        .route("/api/local/work-copies/finished", get(finished))
        .route("/api/local/work-copies/cleanup", get(setting).post(cleanup))
        .route("/api/local/work-copies/remove-finished", post(remove_finished))
        .route("/api/local/work-copies/{id}/remove", post(remove))
        .route("/api/local/work-copies/{id}/undo", post(undo))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .with_state(state)
}

fn internal_error() -> Response {
    map_err(WorkSessionError::Internal("Eva could not finish this. Try again.".into()))
}

fn still_looking() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({ "error": STILL_LOOKING, "code": "still_looking" })),
    )
        .into_response()
}

/// Run `work` off the async threads, because it reads the database, folders and Git.
async fn answer(
    st: Tidy,
    work: impl FnOnce(&WorkSessionManager) -> Result<Value, WorkSessionError> + Send + 'static,
) -> Response {
    match tokio::task::spawn_blocking(move || work(&st.manager)).await {
        Ok(Ok(body)) => ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response(),
        Ok(Err(e)) => map_err(e),
        Err(_) => internal_error(),
    }
}

/// Run at most one work-copies listing at a time and wait up to `limit` for the answer.
async fn look_copies(
    looks: &CopiesLook,
    pulls: bool,
    limit: Duration,
    work: impl FnOnce() -> Value + Send + 'static,
) -> Response {
    let deadline = tokio::time::Instant::now() + limit;
    let mut rx = loop {
        let mut other = {
            let mut active = looks.active.lock().unwrap_or_else(|e| e.into_inner());
            let existing = active.as_ref().map(|running| (running.pulls, running.done.clone()));
            match existing {
                Some((same, rx)) if same == pulls => break rx,
                Some((_, rx)) => rx,
                None => {
                    let (tx, rx) = watch::channel(None);
                    *active = Some(ActiveLook { pulls, done: rx.clone() });
                    drop(active);
                    let mut guard = LookGuard { active: Arc::clone(&looks.active), tx, found: None };
                    tokio::task::spawn_blocking(move || {
                        let guard = &mut guard;
                        guard.found = Some(work());
                    });
                    break rx;
                }
            }
        };
        if tokio::time::timeout_at(deadline, other.wait_for(|v| v.is_some())).await.is_err() {
            return still_looking();
        }
    };
    let found = match tokio::time::timeout_at(deadline, rx.wait_for(|v| v.is_some())).await {
        Ok(found) => found.ok().and_then(|found| found.clone()),
        Err(_) => return still_looking(),
    };
    found.map_or_else(internal_error, |body| ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response())
}

fn protected(manager: &WorkSessionManager, value: impl serde::Serialize) -> Value {
    let mut public = json!(value);
    manager.db().secrets_vault.scrub_event(&mut public);
    public
}

async fn left(State(st): State<Tidy>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    answer(st, move |m| {
        let mut body = protected(m, m.left(&id)?);
        body["work_copy"] = json!(m.kept_copy(&id));
        Ok(body)
    })
    .await
}

async fn draft(State(st): State<Tidy>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    answer(st, move |m| {
        let mut body = json!(m.handover(&id, None)?);
        body["ask"] = json!(ASK_FOR_NOTES);
        Ok(body)
    })
    .await
}

async fn preview(
    State(st): State<Tidy>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(notes): Json<Notes>,
) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    if [&notes.goal, &notes.decisions, &notes.next].iter().any(|n| n.chars().count() > MAX_NOTE) {
        return map_err(WorkSessionError::bad_request(
            "handover_too_long",
            format!("Keep each field under {MAX_NOTE} characters."),
        ));
    }
    answer(st, move |m| Ok(json!(m.handover(&id, Some(notes))?))).await
}

#[derive(Deserialize)]
struct Look {
    /// Also ask GitHub, through `gh`, whether pull requests are merged.
    #[serde(default)]
    pulls: bool,
}

async fn copies(State(st): State<Tidy>, headers: HeaderMap, Query(look): Query<Look>) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    let limit = if look.pulls { st.pulls_look_limit } else { st.look_limit };
    let manager = Arc::clone(&st.manager);
    let list = Arc::clone(&st.list_copies);
    look_copies(&st.copies_look, look.pulls, limit, move || list(&manager, look.pulls)).await
}

/// How many copies were finished when Eva last looked. Reads no folder.
async fn finished(State(st): State<Tidy>, headers: HeaderMap) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    answer(st, |m| Ok(m.copies.hint())).await
}

async fn setting(State(st): State<Tidy>, headers: HeaderMap) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    answer(st, |m| Ok(json!(m.copies.setting()))).await
}

async fn cleanup(State(st): State<Tidy>, headers: HeaderMap, Json(chosen): Json<Cleanup>) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    answer(st, move |m| Ok(json!(m.copies.set(&actor, chosen)?))).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoveFinished {
    /// The finished copies the person was shown.
    ids: Vec<String>,
    #[serde(default)]
    pulls: bool,
}

async fn remove_finished(State(st): State<Tidy>, headers: HeaderMap, Json(body): Json<RemoveFinished>) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    answer(st, move |m| Ok(protected(m, m.copies.remove_all_finished(&actor, &body.ids, body.pulls)))).await
}

async fn undo(State(st): State<Tidy>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    answer(st, move |m| Ok(json!({ "text": m.copies.undo(&actor, &id)? }))).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Remove {
    /// The `stamp` of the copy the person looked at.
    stamp: String,
}

async fn remove(
    State(st): State<Tidy>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<Remove>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    answer(st, move |m| {
        m.remove_work_copy(&actor, &id, &body.stamp)?;
        Ok(json!({ "ok": true }))
    })
    .await
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Condvar;

    use super::*;
    use crate::db::EvaDb;

    struct Gate {
        open: Mutex<bool>,
        ready: Condvar,
    }

    impl Gate {
        fn closed() -> Arc<Self> {
            Arc::new(Self { open: Mutex::new(false), ready: Condvar::new() })
        }

        fn wait(&self) {
            let mut open = self.open.lock().unwrap();
            while !*open {
                open = self.ready.wait(open).unwrap();
            }
        }

        fn release(&self) {
            *self.open.lock().unwrap() = true;
            self.ready.notify_all();
        }
    }

    /// Always open the gate when a test leaves scope, so a background look never blocks shutdown.
    struct Release(Arc<Gate>);

    impl Drop for Release {
        fn drop(&mut self) {
            self.0.release();
        }
    }

    struct Server {
        _dir: tempfile::TempDir,
        url: String,
        looks: CopiesLook,
    }

    async fn spawn_copies(
        look_limit: Duration,
        pulls_look_limit: Duration,
        list: impl Fn(&WorkSessionManager, bool) -> Value + Send + Sync + 'static,
    ) -> Server {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let cfg = Arc::new(EvaConfig::default());
        let manager = Arc::new(WorkSessionManager::new(Arc::clone(&cfg), db));
        let looks = CopiesLook::default();
        let state = Tidy {
            cfg,
            manager,
            copies_look: looks.clone(),
            list_copies: Arc::new(list),
            look_limit,
            pulls_look_limit,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/local/work-copies", listener.local_addr().unwrap());
        let app: Router = routes_with(state);
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Server { _dir: dir, url, looks }
    }

    async fn req_get(url: String) -> (u16, Option<String>, Value) {
        tokio::task::spawn_blocking(move || {
            let response = match ureq::get(&url).call() {
                Ok(r) | Err(ureq::Error::Status(_, r)) => r,
                Err(e) => panic!("GET {url} failed: {e}"),
            };
            let status = response.status();
            let cache = response.header("Cache-Control").map(str::to_string);
            let body = response
                .into_json()
                .unwrap_or_else(|e| panic!("GET {url} returned {status}, failed to read JSON: {e}"));
            (status, cache, body)
        })
        .await
        .unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_slow_work_copies_look_answers_503_after_the_limit_and_recovers_once_it_ends() {
        let gate = Gate::closed();
        let _release = Release(Arc::clone(&gate));
        let calls = Arc::new(AtomicUsize::new(0));
        let server = spawn_copies(Duration::from_millis(40), Duration::from_millis(40), {
            let gate = Arc::clone(&gate);
            let calls = Arc::clone(&calls);
            move |_, _| {
                let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
                if n == 1 {
                    gate.wait();
                }
                json!({ "look": n })
            }
        })
        .await;

        let started = std::time::Instant::now();
        let (status, _, body) = req_get(server.url.clone()).await;
        assert_eq!(status, 503, "{body}");
        assert_eq!(body["code"], "still_looking", "{body}");
        assert_eq!(body["error"], STILL_LOOKING, "{body}");
        assert!(started.elapsed() < Duration::from_secs(2), "took {:?}", started.elapsed());

        let mut running = server.looks.active.lock().unwrap().as_ref().expect("look still running").done.clone();
        gate.release();
        running.wait_for(|v| v.is_some()).await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(server.looks.active.lock().unwrap().is_none());

        let (status, cache, body) = req_get(server.url).await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(cache.as_deref(), Some("no-store"));
        assert_eq!(body, json!({ "look": 2 }));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ten_concurrent_work_copies_requests_start_only_one_look() {
        let gate = Gate::closed();
        let _release = Release(Arc::clone(&gate));
        let calls = Arc::new(AtomicUsize::new(0));
        let server = spawn_copies(Duration::from_millis(50), Duration::from_millis(50), {
            let gate = Arc::clone(&gate);
            let calls = Arc::clone(&calls);
            move |_, _| {
                let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
                if n == 1 {
                    gate.wait();
                }
                json!({ "look": n })
            }
        })
        .await;

        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..10 {
            let url = server.url.clone();
            tasks.spawn(async move { req_get(url).await });
        }
        let mut results = Vec::new();
        while let Some(res) = tasks.join_next().await {
            results.push(res.unwrap());
        }
        assert_eq!(results.len(), 10);
        for (status, _, body) in results {
            assert_eq!(status, 503, "{body}");
            assert_eq!(body["code"], "still_looking", "{body}");
            assert_eq!(body["error"], STILL_LOOKING, "{body}");
        }

        let mut running = server.looks.active.lock().unwrap().as_ref().expect("look still running").done.clone();
        gate.release();
        running.wait_for(|v| v.is_some()).await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let (status, _, body) = req_get(server.url).await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body, json!({ "look": 2 }));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn ten_concurrent_work_copies_looks_share_one_result_when_it_finishes_in_time() {
        let gate = Gate::closed();
        let _release = Release(Arc::clone(&gate));
        let entered = Arc::new(tokio::sync::Notify::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let looks = CopiesLook::default();

        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..10 {
            let looks = looks.clone();
            let gate = Arc::clone(&gate);
            let entered = Arc::clone(&entered);
            let calls = Arc::clone(&calls);
            tasks.spawn(async move {
                let response = look_copies(&looks, false, Duration::from_secs(2), move || {
                    let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
                    entered.notify_one();
                    gate.wait();
                    json!({ "look": n })
                })
                .await;
                let status = response.status().as_u16();
                let cache = response
                    .headers()
                    .get(header::CACHE_CONTROL)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024).await.unwrap();
                let body: Value = serde_json::from_slice(&bytes).unwrap();
                (status, cache, body)
            });
        }

        entered.notified().await;
        for _ in 0..2 {
            tokio::task::yield_now().await;
        }
        gate.release();

        let mut results = Vec::new();
        while let Some(res) = tasks.join_next().await {
            results.push(res.unwrap());
        }
        assert_eq!(results.len(), 10);
        for (status, cache, body) in results {
            assert_eq!(status, 200, "{body}");
            assert_eq!(cache.as_deref(), Some("no-store"));
            assert_eq!(body, json!({ "look": 1 }));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let next = look_copies(&looks, false, Duration::from_secs(2), {
            let calls = Arc::clone(&calls);
            move || {
                let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
                json!({ "look": n })
            }
        })
        .await;
        assert_eq!(next.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(next.into_body(), 64 * 1024).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body, json!({ "look": 2 }));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_panic_in_the_work_copies_look_frees_the_place_for_the_next_request() {
        let calls = Arc::new(AtomicUsize::new(0));
        let server = spawn_copies(Duration::from_secs(2), Duration::from_secs(2), {
            let calls = Arc::clone(&calls);
            move |_, _| {
                let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
                if n == 1 {
                    panic!("simulated look panic");
                }
                json!({ "look": n })
            }
        })
        .await;

        let (status, _, body) = req_get(server.url.clone()).await;
        assert_eq!(status, 500, "{body}");
        assert_eq!(body["code"], "internal", "{body}");
        assert!(server.looks.active.lock().unwrap().is_none());

        let (status, _, body) = req_get(server.url).await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body, json!({ "look": 2 }));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pulls_uses_its_own_limit_and_never_starts_a_second_look_while_one_runs() {
        assert_eq!(LOOK_LIMIT, Duration::from_secs(8));
        assert_eq!(PULLS_LOOK_LIMIT, Duration::from_secs(60));

        // `pulls=true` gets its own longer limit, beyond the plain listing limit.
        let gate1 = Gate::closed();
        let _release1 = Release(Arc::clone(&gate1));
        let entered1 = Arc::new(tokio::sync::Notify::new());
        let server1 = spawn_copies(Duration::from_millis(25), Duration::from_secs(2), {
            let gate = Arc::clone(&gate1);
            let entered = Arc::clone(&entered1);
            move |_, pulls| {
                entered.notify_one();
                gate.wait();
                json!({ "pulls": pulls })
            }
        })
        .await;

        let pulls_req = tokio::spawn(req_get(format!("{}?pulls=true", server1.url)));
        entered1.notified().await;
        tokio::time::sleep(Duration::from_millis(75)).await;
        gate1.release();
        let (status, _, body) = pulls_req.await.unwrap();
        assert_eq!(status, 200, "{body}");
        assert_eq!(body, json!({ "pulls": true }));

        // While a plain look is still running, a `pulls=true` request never starts a second look.
        let gate2 = Gate::closed();
        let _release2 = Release(Arc::clone(&gate2));
        let entered2 = Arc::new(tokio::sync::Notify::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let server2 = spawn_copies(Duration::from_millis(40), Duration::from_millis(40), {
            let gate = Arc::clone(&gate2);
            let entered = Arc::clone(&entered2);
            let calls = Arc::clone(&calls);
            move |_, pulls| {
                let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
                if n == 1 {
                    entered.notify_one();
                    gate.wait();
                }
                json!({ "pulls": pulls, "look": n })
            }
        })
        .await;

        let plain_req = tokio::spawn(req_get(server2.url.clone()));
        entered2.notified().await;
        let (status, _, body) = req_get(format!("{}?pulls=true", server2.url)).await;
        assert_eq!(status, 503, "{body}");
        assert_eq!(body["code"], "still_looking", "{body}");
        let (plain_status, _, plain_body) = plain_req.await.unwrap();
        assert_eq!(plain_status, 503, "{plain_body}");
        assert_eq!(plain_body["code"], "still_looking", "{plain_body}");

        let mut running = server2.looks.active.lock().unwrap().as_ref().expect("look still running").done.clone();
        gate2.release();
        running.wait_for(|v| v.is_some()).await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let (status, _, body) = req_get(format!("{}?pulls=true", server2.url)).await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body, json!({ "pulls": true, "look": 2 }));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}
