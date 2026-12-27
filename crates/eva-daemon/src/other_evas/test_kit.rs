//! Other Evas for tests, reached without SSH, and an Eva whose routes a test can call.
use super::*;
use crate::custom_routines::{self, RoutineInput};
use crate::tests::offline_state;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};

pub(super) const BOX: &str = "demo@192.0.2.10";

/// Another Eva that gives prepared answers and remembers what it was asked.
#[derive(Default)]
pub(super) struct Fake {
    pub overviews: Mutex<VecDeque<Result<Overview, Problem>>>,
    pub answers: Mutex<VecDeque<Result<Value, Problem>>>,
    pub asked: AtomicUsize,
    pub requests: Mutex<Vec<Value>>,
    pub basics: Mutex<Option<Basics>>,
    pub closed: AtomicUsize,
}

impl Link for Fake {
    fn close(&self, _: &str) {
        self.closed.fetch_add(1, Ordering::SeqCst);
    }
    fn basics(&self, _: &str) -> Option<Basics> {
        self.basics.lock().unwrap().clone()
    }
    fn overview(&self, target: &str) -> Result<Overview, Problem> {
        assert_eq!(target, BOX);
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.overviews.lock().unwrap().pop_front().unwrap_or(Err(Problem::NotReachable))
    }
    fn request(&self, target: &str, body: &Value) -> Result<Value, Problem> {
        assert_eq!(target, BOX);
        self.requests.lock().unwrap().push(body.clone());
        self.answers.lock().unwrap().pop_front().unwrap_or(Err(Problem::NotReachable))
    }
}

/// A real second Eva, reached without SSH.
pub(super) struct Beside {
    pub st: AppState,
    pub runtime: tokio::runtime::Handle,
    pub requests: Mutex<Vec<String>>,
}

impl Link for Beside {
    fn overview(&self, _: &str) -> Result<Overview, Problem> {
        let mut there = overview::own(&self.st, Vec::new()).unwrap();
        // It stands for a computer that takes work, also when the tests run on Windows.
        there.can.extend(["work", "run", "work_whole"].map(String::from));
        Overview::read(json!(there))
    }
    fn request(&self, _: &str, body: &Value) -> Result<Value, Problem> {
        self.requests.lock().unwrap().push(body.to_string());
        Ok(self.runtime.block_on(answer::received(self.st.clone(), body.clone(), true)))
    }
}

pub(super) struct Page {
    _dir: tempfile::TempDir,
    pub st: AppState,
    pub base: String,
}

pub(super) fn eva() -> (tempfile::TempDir, AppState) {
    let dir = tempfile::tempdir().unwrap();
    let st = offline_state(dir.path());
    eva_worklevel::set(&st.db.data_dir(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    st.db.computers.sessions_are(&st.cfg, st.work_sessions.as_ref().unwrap());
    (dir, st)
}

pub(super) async fn page(link: Arc<dyn Link>, computer: bool) -> Page {
    let (dir, st) = eva();
    serve(dir, st, link, computer).await
}

/// Save `gpu-box` and reach it this way from now on: from a page, the terminal and an agent.
pub(super) fn connect(st: &AppState, link: Arc<dyn Link>) {
    machines(&st.db.data_dir()).save("gpu-box", BOX).unwrap();
    *st.db.computers.link.lock().unwrap() = Some(link);
}

pub(super) async fn serve(dir: tempfile::TempDir, st: AppState, link: Arc<dyn Link>, computer: bool) -> Page {
    connect(&st, link);
    listen(dir, st, computer).await
}

pub(super) async fn listen(dir: tempfile::TempDir, st: AppState, computer: bool) -> Page {
    let app: Router = router(st.clone(), computer);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Page { _dir: dir, st, base }
}

impl Page {
    pub async fn call(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        let request = ureq::request(method, &format!("{}{path}", self.base)).set("Content-Type", "application/json");
        // Without a body there is nothing to send, as from a page. A body that nobody reads makes the
        // server close the connection early, and on a busy Mac the answer is then lost now and then.
        let send = move || if body.is_null() { request.call() } else { request.send_string(&body.to_string()) };
        let sent = tokio::task::spawn_blocking(move || match send() {
            Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
            Err(ureq::Error::Status(code, r)) => (code, r.into_json().unwrap_or(Value::Null)),
            Err(e) => panic!("{e}"),
        });
        sent.await.unwrap()
    }

    pub fn audit(&self) -> String {
        audit(&self.st)
    }
}

pub(super) fn audit(st: &AppState) -> String {
    let c = st.db.open_conn().unwrap();
    let mut q = c.prepare("SELECT actor || ' ' || action || ' ' || detail FROM audit_log ORDER BY id").unwrap();
    let rows = q.query_map([], |r| r.get::<_, String>(0)).unwrap();
    rows.map(Result::unwrap).collect::<Vec<_>>().join("\n")
}

pub(super) fn agent(st: &AppState, name: &str, instructions: &str) -> String {
    let id = format!("agent-{}", name.to_lowercase());
    st.db.open_conn().unwrap().execute(
        "INSERT INTO dots(id,name,role,capability,model_tier,instructions,schedule_cron,enabled,updated_at)
         VALUES(?1,?2,'Reviewer','orchestrator','tier0_local_gpu',?3,'',1,'2026-01-01T00:00:00Z')",
        [&id, name, instructions]).unwrap();
    id
}

pub(super) fn routine(st: &AppState, agent: &str) -> String {
    let schedule = serde_json::from_value(json!({"kind": "daily", "time": "09:00"})).unwrap();
    let input = RoutineInput::of("Morning check", "Private request words.", agent, &schedule);
    let checked = custom_routines::validate_input(&st.db, &input, None).unwrap();
    custom_routines::create_routine(&st.db, checked, &SystemLocalClock).unwrap().id
}

/// What an Eva answers that is older than the questions of `look` and the work of `work`.
pub(super) fn answer_with(routines: &[&str], sessions: &[&str]) -> Overview {
    Overview::read(json!({
        "format": "eva-overview-1", "version": "0.24.1", "web_address": "https://eva.example.com",
        "made_at": "2026-01-02T03:04:05Z", "agents": [],
        "routines": routines.iter().map(|id| json!({"id": id, "name": "Morning check", "schedule": "Every day at 09:00", "on": true, "next_run": null, "last_result": "done"})).collect::<Vec<_>>(),
        "sessions": sessions.iter().map(|id| json!({"id": id, "agent": "Reviewer", "project": "demo-repo", "state": "running"})).collect::<Vec<_>>(),
        "needs_you": 2, "left_out": {"agents": 0, "routines": 0, "sessions": 0}
    }))
    .unwrap()
}
