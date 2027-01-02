//! Another Eva of the same owner, on a saved computer.
//!
//! This Eva asks it over the existing OpenSSH path while the owner looks at a page that shows it,
//! while a chat waits for a result there, or when they pressed Refresh. The last answer stays with
//! its age, so a slow computer never holds up a page.
pub(crate) mod answer;
pub(crate) mod free;
mod here;
mod hub;
pub(crate) mod late;
mod look_api;
pub(crate) mod names;
mod overview;
pub(crate) mod tools;
mod verbs;
mod words;
mod work_api;
mod work_words;
#[cfg(test)]
mod test_kit;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod work_tests;

use crate::agent_spaces::copy::{Bundle, No, Plan, Received};
use crate::custom_routines::SystemLocalClock;
use crate::db::{now_iso, EvaDb};
use crate::{agent_spaces, check_cf_access, remote_machines, AppState};
#[cfg(test)]
use answer::Asked;
use verbs::Refused;
use words::{refusal, HERE};
use axum::extract::rejection::JsonRejection;
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use eva_machines::other_eva::line::{self, Line, Lost};
use eva_machines::other_eva::{id_ok, Basics, Overview, Problem, Told};
use eva_machines::other_eva::{look::Look, work::Work};
use eva_machines::{MachineSummary, Machines, SystemHost};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A page that stays open asks again after this long at the earliest.
const RECENT: Duration = Duration::from_secs(180);
const OVERVIEW_WAIT: Duration = Duration::from_secs(20);
const REQUEST_WAIT: Duration = Duration::from_secs(45);
/// For a request that goes a second time, after its connection broke.
const ONCE_MORE: Duration = Duration::from_secs(12);
const BASICS_WAIT: Duration = Duration::from_secs(12);
/// Where a newer Eva comes from.
const RELEASES: &str = "https://github.com/jamesarslan/eva-agent-workspace/releases/latest";

/// The way to another computer, so that tests need none.
trait Link: Send + Sync {
    fn overview(&self, target: &str) -> Result<Overview, Problem>;
    fn request(&self, target: &str, body: &Value) -> Result<Value, Problem>;
    /// Hold a connection for many requests, if the Eva there can do that.
    fn open(&self, _target: &str) {}
    fn close(&self, _target: &str) {}
    /// Asked when there is no overview: which Eva is there, and does it run.
    fn basics(&self, _target: &str) -> Option<Basics> {
        None
    }
}

struct Ssh {
    home: PathBuf,
    lines: Arc<Lines>,
}

/// The open connections, by computer.
#[derive(Default)]
struct Lines(Mutex<HashMap<String, Arc<Line>>>);

impl Lines {
    fn open(&self, target: &str) -> Option<Arc<Line>> {
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|_, line| line.is_open());
        all.get(target).cloned()
    }
}

impl Link for Ssh {
    fn overview(&self, target: &str) -> Result<Overview, Problem> {
        machines(&self.home).eva_overview(target, OVERVIEW_WAIT)
    }
    fn request(&self, target: &str, body: &Value) -> Result<Value, Problem> {
        let mut wait = REQUEST_WAIT;
        if let Some(line) = self.lines.open(target) {
            match line.ask(body, REQUEST_WAIT) {
                Ok(answer) => return Ok(answer),
                Err(Lost::NoAnswer) if !may_repeat(body) => return Err(Problem::NotReachable),
                // Whoever waits for it has waited for a while.
                Err(Lost::NoAnswer) => wait = ONCE_MORE + Duration::from_secs(body["wait"].as_u64().unwrap_or(0)),
                Err(Lost::NotSent) => {}
            }
        }
        machines(&self.home).eva_request(target, body, wait)
    }
    fn open(&self, target: &str) {
        let saved = machines(&self.home);
        let can = saved.eva_told(target).is_some_and(|told| told.can.iter().any(|word| word == line::CAN));
        if !can || self.lines.open(target).is_some_and(|line| !line.is_old()) {
            return;
        }
        // Without it every request goes alone, as to an older Eva.
        if let Ok(line) = saved.eva_line(target, OVERVIEW_WAIT) {
            self.lines.0.lock().unwrap_or_else(|e| e.into_inner()).insert(target.into(), Arc::new(line));
        }
    }
    fn close(&self, target: &str) {
        self.lines.0.lock().unwrap_or_else(|e| e.into_inner()).remove(target);
    }
    fn basics(&self, target: &str) -> Option<Basics> {
        machines(&self.home).eva_basics(target, BASICS_WAIT).ok()
    }
}

/// Whether this can be sent again when nobody knows if it arrived: it changes nothing, or its
/// ticket makes sure that it is done once.
fn may_repeat(body: &Value) -> bool {
    body["ticket"].is_string()
        || matches!(serde_json::from_value::<Work>(body.clone()), Ok(ask) if !ask.changes())
        || body["do"].as_str().is_some_and(|word| Look::VERBS.contains(&word) || word == "agent_check")
}

fn machines(home: &std::path::Path) -> Machines {
    Machines::new(home, SystemHost::new())
}

#[derive(Clone, Default)]
struct Seen {
    overview: Option<Overview>,
    answered_at: Option<String>,
    asked: Option<Instant>,
    problem: Option<Problem>,
    /// What is known about an Eva that has no overview.
    basics: Option<Basics>,
    /// When it last answered anything.
    heard: Option<Instant>,
}

/// What this Eva remembers about the other computers until it stops. The database handle carries
/// it, because an agent's tool has nothing else, so the page, the terminal and the agents share it.
#[derive(Clone, Default)]
pub(crate) struct Memory {
    seen: Arc<Mutex<HashMap<String, Seen>>>,
    /// One question at a time for each computer. Its entry goes away when the owner stops asking
    /// that computer, and an answer that comes later is then not kept.
    turns: Arc<Mutex<HashMap<String, Turn>>>,
    /// The sessions of this computer, for an agent that works `here`.
    here: here::Kept,
    hub: Arc<hub::Hub>,
    lines: Arc<Lines>,
    /// The way a test takes instead of SSH.
    #[cfg(test)]
    link: Arc<Mutex<Option<Arc<dyn Link>>>>,
}

type Turn = Arc<tokio::sync::Mutex<()>>;

/// The saved computers and the Evas on them. For the page, the terminal and the agents of this Eva.
#[derive(Clone)]
pub(crate) struct Computers {
    db: EvaDb,
    link: Arc<dyn Link>,
    memory: Memory,
    freely: Freely,
}

/// Whether the owner said yes to this work at both computers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Freely {
    No,
    /// They did. `asked` is whether a person started it or was asked about it all the same.
    Yes { asked: bool },
}

impl Computers {
    /// With the memory that everybody here shares.
    pub(crate) fn of(db: &EvaDb) -> Self {
        let link: Arc<dyn Link> = Arc::new(Ssh { home: db.data_dir(), lines: Arc::clone(&db.computers.lines) });
        #[cfg(test)]
        let link = db.computers.link.lock().unwrap().clone().unwrap_or(link);
        Self { db: db.clone(), link, memory: db.computers.clone(), freely: Freely::No }
    }
}

/// A computer was removed or has another name now, so every page that shows them hears it.
pub(crate) fn saved_changed(db: &EvaDb) {
    Computers::of(db).list_changed();
}

/// The computers behind one of the two groups of routes.
#[derive(Clone)]
struct Fleet {
    st: AppState,
    /// Requests came through the owner-only socket of this computer. Its file permission is the
    /// check, as for the other routes there.
    computer: bool,
    computers: Computers,
}

/// For the web page and the sign-in token.
pub(super) fn routes<S: Clone + Send + Sync + 'static>(st: AppState) -> Router<S> {
    router(st, false)
}

/// For the `eva` command on this computer.
pub(super) fn computer_routes<S: Clone + Send + Sync + 'static>(st: AppState) -> Router<S> {
    router(st, true)
}

fn router<S: Clone + Send + Sync + 'static>(st: AppState, computer: bool) -> Router<S> {
    let computers = Computers::of(&st.db);
    Router::new()
        .route("/api/local/overview", get(own))
        .route("/api/local/other-eva", post(asked))
        .route("/api/local/other-evas", get(hub::list))
        .route("/api/local/hub", put(hub::set_groups))
        .route("/api/local/hub/names", post(names::names))
        .route("/api/local/other-evas/{name}", post(ask).delete(forget))
        .route("/api/local/other-evas/{name}/act", post(act))
        .route("/api/local/other-evas/{name}/names", put(names::set))
        .route("/api/local/other-evas/{name}/copy", post(copy))
        .route("/api/local/other-evas/{name}/look", post(look_api::look))
        .route("/api/local/other-evas/{name}/work", post(work_api::work))
        .with_state(Fleet { st, computer, computers })
}

fn refuse(status: StatusCode, code: impl serde::Serialize, text: impl Into<String>) -> Response {
    Refused::new(status, code, text).into_response()
}

fn fresh(value: Value) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}

const DOUBT: &str = " It may have been done all the same. Look again before you repeat it.";
const BAD: &str = "Eva did not understand that request. Reload the page and try again.";

impl Fleet {
    fn owner(&self, headers: &HeaderMap) -> Result<String, Response> {
        if self.computer {
            return Ok("local-socket".into());
        }
        check_cf_access(&self.st.cfg, headers).map_err(IntoResponse::into_response)
    }
}

impl Computers {
    /// By the name of a computer, or as `id:` and its address. A page that stays open names it by the
    /// address, because a name can move to another computer meanwhile.
    fn saved(&self, name: &str) -> Result<MachineSummary, Refused> {
        let dir = self.db.data_dir();
        let found = match name.strip_prefix("id:") {
            Some(id) => machines(&dir).list().into_iter().find(|m| m.target == id),
            None => remote_machines::folder_machine(&dir, name).ok(),
        };
        found.ok_or_else(|| Refused::new(StatusCode::NOT_FOUND, "no_computer", "There is no saved computer with that name. Add it under Computers or with eva machines add."))
    }

    fn seen(&self, target: &str) -> Seen {
        self.memory.seen.lock().unwrap_or_else(|e| e.into_inner()).get(target).cloned().unwrap_or_default()
    }

    fn card(&self, m: &MachineSummary, seen: &Seen) -> Value {
        let saved = machines(&self.db.data_dir());
        let record = saved.system(&m.target).unwrap_or_default();
        let earlier = || {
            let at = saved.eva_seen(&m.target)?;
            Some(chrono::DateTime::from_timestamp(at as i64, 0)?.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        };
        let told = saved.eva_told(&m.target);
        let chats = self.memory.hub.chats(&m.target);
        let overview = seen.overview.clone().map(|mut overview| {
            overview.can.retain(|word| self.named(m, word));
            overview
        });
        json!({
            "name": m.label,
            // The same as long as it is this computer, also under another name.
            "id": m.target,
            // Only of an Eva that shows its chats.
            "chats": chats,
            "address": m.port.map_or_else(|| m.target.clone(), |port| format!("{}:{port}", m.target)),
            "system": record.system,
            // What the owner calls it, and how a message names it.
            "nicknames": record.nicknames,
            "mention": eva_machines::identifier(&m.target).ok(),
            // Work without asking first, as that Eva said it herself. This Eva remembers it.
            "free_work": seen.overview.as_ref().map(|o| o.free_work).or(told.map(|t| t.free_work)).unwrap_or(false),
            "answered_at": seen.answered_at.clone().or_else(earlier),
            "problem": seen.problem.map(|p| json!({"code": p, "text": match &seen.basics {
                Some(basics) if p == Problem::TooOld => words::no_overview(&m.label, basics),
                _ => p.text(&m.label),
            }})),
            "basics": seen.basics.as_ref().map(|b| json!({"version": b.version, "running": b.running, "update": RELEASES})),
            "overview": overview,
            "no_work": (saved.windows(&m.target) && !self.named(m, eva_machines::other_eva::work::CAN))
                .then(|| words::not_on_windows(&m.label)),
            "chat_command": saved.eva_chat_command(&m.target).ok(),
        })
    }

    /// Ask now. `soft` keeps an answer, or a failure, that is only a few minutes old.
    async fn ask(&self, m: &MachineSummary, soft: bool) -> Seen {
        self.ask_within(m, if soft { RECENT } else { Duration::ZERO }).await
    }

    /// The last answer, or the last failure, when it is not older than this. Otherwise a new one.
    async fn ask_within(&self, m: &MachineSummary, within: Duration) -> Seen {
        let begun = Instant::now();
        let turn = {
            let mut turns = self.memory.turns.lock().unwrap_or_else(|e| e.into_inner());
            Arc::clone(turns.entry(m.target.clone()).or_default())
        };
        let held = Arc::clone(&turn).lock_owned().await;
        let before = self.seen(&m.target);
        let current = |at: Instant| at >= begun || at.elapsed() < within;
        if before.asked.is_some_and(current) {
            return before;
        }
        let (all, target, last) = (self.clone(), m.target.clone(), before.clone());
        let asked = tokio::task::spawn_blocking(move || {
            // What happens there from now on may be missing in the answer.
            let asked = Some(Instant::now());
            let after = match all.link.overview(&target) {
                Ok(overview) => Seen { overview: Some(overview), answered_at: Some(now_iso()), asked, problem: None, basics: None, heard: Some(Instant::now()) },
                // The last good answer stays, with its age.
                Err(problem) => {
                    let there = matches!(problem, Problem::TooOld | Problem::NotRestarted | Problem::NotRunning);
                    let basics = there.then(|| all.link.basics(&target)).flatten();
                    Seen { asked, problem: Some(problem), basics, ..last }
                }
            };
            all.keep(&target, &turn, &after);
            drop(held);
            after
        });
        asked.await.unwrap_or(Seen { problem: Some(Problem::Unreadable), ..before })
    }

    fn keep(&self, target: &str, turn: &Turn, after: &Seen) {
        let turns = self.memory.turns.lock().unwrap_or_else(|e| e.into_inner());
        if !turns.get(target).is_some_and(|now| Arc::ptr_eq(now, turn)) {
            return;
        }
        let saved = machines(&self.db.data_dir());
        let version = match (&after.overview, &after.basics, after.problem) {
            (Some(overview), _, None) => Some(Some(overview.version.as_str())),
            (_, Some(basics), _) => Some(Some(basics.version.as_str())),
            (_, _, Some(Problem::NoEva)) => Some(None),
            _ => None,
        };
        if let Some(version) = version {
            let _ = saved.set_eva_version(target, version);
        }
        if after.problem.is_none() {
            // Only the time of the last answer is kept, and what she said she can do. Both can be
            // written again next time.
            let _ = saved.set_eva_seen(target, true);
            free::answers(&self.db, target);
            if let Some(overview) = &after.overview {
                let _ = saved.set_eva_told(target, Told::from(overview));
            }
        }
        if after.problem.is_some() {
            // Whoever could not ask it now has no use for a connection from before.
            self.link.close(target);
        }
        self.memory.seen.lock().unwrap_or_else(|e| e.into_inner()).insert(target.into(), after.clone());
        self.memory.hub.changed();
    }

    /// Ask for one thing, and keep what that says about the way there.
    fn reached(&self, target: &str, body: &Value) -> Result<Value, Problem> {
        let begun = Instant::now();
        let answer = self.link.request(target, body);
        let problem = answer.as_ref().err().copied();
        let refused = matches!(problem, Some(Problem::NotSignedIn | Problem::HostKey));
        if refused {
            self.link.close(target);
        }
        let of_the_way = |problem: Problem| matches!(problem, Problem::NotReachable | Problem::NotSignedIn | Problem::HostKey);
        let mut all = self.memory.seen.lock().unwrap_or_else(|e| e.into_inner());
        // Nothing is kept of a computer that nobody asks for any more.
        let Some(seen) = all.get_mut(target) else { return answer };
        let before = seen.problem;
        match problem {
            None => {
                (seen.heard, seen.answered_at) = (Some(Instant::now()), Some(now_iso()));
                seen.problem = before.filter(|problem| !of_the_way(*problem));
            }
            // Something else was answered meanwhile, so it is there.
            Some(_) if seen.heard.is_some_and(|at| at > begun) => {}
            Some(problem) if of_the_way(problem) => seen.problem = Some(problem),
            Some(_) => {}
        }
        let changed = seen.problem != before;
        drop(all);
        if changed {
            self.memory.hub.changed();
            self.memory.hub.wake(target);
        }
        answer
    }

    /// Ask the other Eva for something that changes nothing there.
    async fn request(&self, m: &MachineSummary, body: Value) -> Result<Value, Refused> {
        accepted(m, self.send(m, body).await?)
    }

    /// The same without looking at what came back.
    async fn send(&self, m: &MachineSummary, body: Value) -> Result<Value, Refused> {
        let (all, target) = (self.clone(), m.target.clone());
        let answer = tokio::task::spawn_blocking(move || all.reached(&target, &body)).await.unwrap_or(Err(Problem::Unreadable));
        answer.map_err(|p| Refused::new(StatusCode::BAD_GATEWAY, p, p.text(&m.label)))
    }

    /// Ask the other Eva to change something, and write down how it went, also when the page that
    /// wanted it was closed in the meantime.
    async fn change(&self, m: &MachineSummary, body: Value, actor: &str, action: &'static str, what: String) -> Result<Value, Refused> {
        accepted(m, self.send_change(m, body, actor, action, what).await?)
    }

    /// The same without looking at what came back.
    async fn send_change(&self, m: &MachineSummary, mut body: Value, actor: &str, action: &'static str, what: String) -> Result<Value, Refused> {
        let mut freely = self.freely;
        loop {
            body[answer::FREELY] = json!(true);
            if freely == Freely::No {
                body.as_object_mut().map(|body| body.remove(answer::FREELY));
            }
            let answer = self.deliver(m, body.clone(), actor, action, what.clone()).await?;
            if answer["no"] != answer::ASKS_FIRST {
                return Ok(answer);
            }
            self.asks_first(&m.target);
            if freely != (Freely::Yes { asked: true }) {
                return Err(Refused::new(StatusCode::CONFLICT, answer::ASKS_FIRST, words::asks_first(&m.label)));
            }
            // A person wanted it, so it goes there as usual, and its risky steps ask.
            freely = Freely::No;
        }
    }

    async fn deliver(&self, m: &MachineSummary, body: Value, actor: &str, action: &'static str, what: String) -> Result<Value, Refused> {
        let (all, to, actor) = (self.clone(), m.clone(), actor.to_string());
        let answer = tokio::task::spawn_blocking(move || {
            let goes_on = body[answer::FREELY] == true && matches!(body["do"].as_str(), Some("session_start" | "session_continue" | "session_say"));
            if goes_on {
                free::may_go_on(&all.db, &to.target);
            }
            let answer = all.reached(&to.target, &body);
            // The owner took the yes back while this was on its way.
            if goes_on && !free::said_here(&all.db, &to.target) {
                free::may_go_on(&all.db, &to.target);
            }
            let result = match &answer {
                Ok(answer) => outcome(answer),
                Err(p) if unsure(*p) => "result=not known".into(),
                Err(_) => "result=not done".into(),
            };
            all.db.append_audit(&actor, action, &format!("computer={} {what} {result}", remote_machines::name_in_log(&to.label, &to.target)));
            answer
        });
        answer.await.unwrap_or(Err(Problem::Unreadable)).map_err(|p| {
            Refused::new(StatusCode::BAD_GATEWAY, p, p.text(&m.label) + if unsure(p) { DOUBT } else { "" })
        })
    }

    /// The owner took the yes back on that computer, and nobody here knew it yet.
    fn asks_first(&self, target: &str) {
        let saved = machines(&self.db.data_dir());
        if let Some(told) = saved.eva_told(target) {
            let _ = saved.set_eva_told(target, Told { free_work: false, ..told });
        }
        self.look_again_soon(target);
    }
}

/// How a request went, in the words of the activity log on both computers. A command that has to
/// ask first was not carried out. A session that was started is named.
fn outcome(answer: &Value) -> String {
    let result = match (answer["ok"] == true, answer["answer"]["state"].as_str()) {
        (true, Some("asks")) => "asks first",
        (true, Some("refused")) => "refused",
        (true, _) => "done",
        (false, _) => "not done",
    };
    match answer["answer"]["session"].as_str().filter(|id| id_ok(id)) {
        Some(id) => format!("result={result} started={id}"),
        None => format!("result={result}"),
    }
}

/// A connection that breaks after a request was sent says nothing about whether it was carried out.
fn unsure(problem: Problem) -> bool {
    matches!(problem, Problem::NotReachable | Problem::Unreadable)
}

/// The refusals of the other Eva are fixed codes.
fn accepted(m: &MachineSummary, answer: Value) -> Result<Value, Refused> {
    if answer["ok"] == true {
        return Ok(answer);
    }
    let no = serde_json::from_value(answer["no"].clone()).unwrap_or(No::Unreadable);
    Err(Refused::new(StatusCode::CONFLICT, no, refusal(no, &m.label)))
}

fn note_received(db: &EvaDb, actor: &str, got: &Received) {
    let id = got.id.as_deref().unwrap_or("not saved");
    db.append_audit(actor, "agent_copy_received", &format!("agent={id} unfinished={}", got.unfinished.len()));
}

async fn own(State(f): State<Fleet>, headers: HeaderMap) -> Response {
    if let Err(e) = f.owner(&headers) {
        return e;
    }
    let others = crate::watch::others().await;
    match tokio::task::spawn_blocking(move || overview::own(&f.st, others)).await {
        Ok(Ok(overview)) => fresh(json!(overview)),
        _ => refuse(StatusCode::INTERNAL_SERVER_ERROR, "failed", "Eva could not read what it has. Run eva doctor."),
    }
}

/// Another Eva asks, through `eva other-eva` on this computer.
async fn asked(State(f): State<Fleet>, headers: HeaderMap, body: Result<Json<Value>, JsonRejection>) -> Response {
    if let Err(e) = f.owner(&headers) {
        return e;
    }
    let Ok(Json(body)) = body else { return fresh(json!({"no": No::Unreadable})) };
    fresh(answer::received(f.st, body, f.computer).await)
}

/// Only the owner-only Windows pipe can call this, after checking the
/// connecting process. Never give that pipe access to unrelated requests.
#[cfg(windows)]
pub(crate) async fn work_from_pipe(st: AppState, body: Value) -> Value {
    if !body["do"].as_str().is_some_and(Work::uses_work_pipe) {
        return json!({"no": No::Unreadable});
    }
    answer::received(st, body, true).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AskNow {
    /// The page asks by itself, not the owner.
    #[serde(default)]
    soft: bool,
}

async fn ask(
    State(f): State<Fleet>,
    headers: HeaderMap,
    Path(name): Path<String>,
    body: Result<Json<AskNow>, JsonRejection>,
) -> Response {
    if let Err(e) = f.owner(&headers) {
        return e;
    }
    let Ok(Json(AskNow { soft })) = body else {
        return refuse(StatusCode::BAD_REQUEST, "bad_request", BAD);
    };
    let m = match f.computers.saved(&name) {
        Ok(m) => m,
        Err(e) => return e.into_response(),
    };
    let saved = machines(&f.st.db.data_dir());
    if soft && saved.eva_seen(&m.target).is_none() {
        return refuse(StatusCode::CONFLICT, "not_added", "Choose Look for Eva on this computer first.");
    }
    if !soft {
        // The owner wants it in the list again.
        let _ = saved.set_left_out(&m.target, false);
    }
    let seen = f.computers.ask(&m, soft).await;
    if seen.problem.is_none() {
        f.computers.memory.hub.wake(&m.target);
    }
    fresh(f.computers.card(&m, &seen))
}

/// Stop asking this computer. Nothing changes on it.
async fn forget(State(f): State<Fleet>, headers: HeaderMap, Path(name): Path<String>) -> Response {
    let m = match f.owner(&headers).and_then(|_| f.computers.saved(&name).map_err(Refused::into_response)) {
        Ok(m) => m,
        Err(e) => return e,
    };
    let memory = &f.computers.memory;
    let mut turns = memory.turns.lock().unwrap_or_else(|e| e.into_inner());
    turns.remove(&m.target);
    memory.seen.lock().unwrap_or_else(|e| e.into_inner()).remove(&m.target);
    f.computers.drop_kept(&m.target);
    let saved = machines(&f.st.db.data_dir());
    let forgotten = saved.set_eva_seen(&m.target, false).and_then(|()| saved.set_left_out(&m.target, true));
    memory.hub.forget(&m.target);
    match forgotten {
        Ok(()) => fresh(json!({"ok": true})),
        Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, "failed", e.to_string()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Act {
    #[serde(rename = "do")]
    what: Action,
    id: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    RoutineOn,
    RoutineOff,
    RoutineRun,
    SessionStop,
}

async fn act(
    State(f): State<Fleet>,
    headers: HeaderMap,
    Path(name): Path<String>,
    body: Result<Json<Act>, JsonRejection>,
) -> Response {
    let actor = match f.owner(&headers) {
        Ok(actor) => actor,
        Err(e) => return e,
    };
    let Ok(Json(Act { what, id })) = body else {
        return refuse(StatusCode::BAD_REQUEST, "bad_request", BAD);
    };
    let m = match f.computers.saved(&name) {
        Ok(m) => m,
        Err(e) => return e.into_response(),
    };
    // Only something the other Eva listed itself, so a page can never invent a target.
    let listed = f.computers.seen(&m.target).overview.is_some_and(|o| match what {
        Action::SessionStop => o.sessions.iter().any(|s| s.id == id),
        _ => o.routines.iter().any(|r| r.id == id),
    });
    if !id_ok(&id) || !listed {
        return refuse(StatusCode::CONFLICT, No::Gone, refusal(No::Gone, &m.label));
    }
    let written = format!("do={} id={id}", json!(what).as_str().unwrap_or_default());
    if let Err(e) = f.computers.change(&m, json!({"do": what, "id": id}), &actor, "other_eva_action", written).await {
        return e.into_response();
    }
    let seen = f.computers.ask(&m, false).await;
    fresh(f.computers.card(&m, &seen))
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum From {
    Here,
    There,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Copy {
    from: From,
    agent: String,
    /// From the review. Without it nothing changes and the answer is that review.
    #[serde(default)]
    stamp: Option<String>,
}

async fn copy(
    State(f): State<Fleet>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Path(name): Path<String>,
    body: Result<Json<Copy>, JsonRejection>,
) -> Response {
    let actor = match f.owner(&headers) {
        Ok(actor) => actor,
        Err(e) => return e,
    };
    if !f.computer && !agent_spaces::same_desktop(peer, &headers) {
        return refuse(StatusCode::FORBIDDEN, "local_desktop", "Open Eva on the computer running it to copy an agent.");
    }
    let Ok(Json(ask)) = body else {
        return refuse(StatusCode::BAD_REQUEST, "bad_request", BAD);
    };
    let m = match f.computers.saved(&name) {
        Ok(m) => m,
        Err(e) => return e.into_response(),
    };
    let done = match ask.from {
        From::Here => f.send_there(&m, &ask, &actor).await,
        From::There => f.bring_here(&m, &ask, &actor).await,
    };
    done.map_or_else(|e| e, fresh)
}

fn no_here(no: No) -> Response {
    refuse(StatusCode::CONFLICT, no, refusal(no, HERE))
}

impl Fleet {
    /// Work on this Eva's own database, away from the async threads.
    async fn here<T: Send + 'static>(
        &self,
        work: impl FnOnce(&AppState) -> Result<T, No> + Send + 'static,
    ) -> Result<T, Response> {
        let st = self.st.clone();
        tokio::task::spawn_blocking(move || work(&st)).await.unwrap_or(Err(No::Failed)).map_err(no_here)
    }

    async fn send_there(&self, m: &MachineSummary, ask: &Copy, actor: &str) -> Result<Value, Response> {
        let id = ask.agent.clone();
        let copy = self.here(move |st| Bundle::pack(&st.db, &id)).await?;
        let there = |no| refuse(StatusCode::CONFLICT, no, refusal(no, &m.label));
        let outline = copy.outline().map_err(no_here)?;
        // The stamp covers both sides, so a text edited here after the review never leaves either.
        let ours = format!(".{}", outline.digest().map_err(no_here)?);
        let Some(stamp) = &ask.stamp else {
            // Only names and fingerprints leave this computer before the owner confirms.
            let mut answer = self.computers.request(m, json!({"do": "agent_check", "outline": outline})).await?;
            let plan = Plan::read(answer["plan"].take()).map_err(there)?;
            if !plan.covers(&outline) {
                return Err(there(No::Unreadable));
            }
            let mut review = words::review(&copy, &plan, &m.label);
            review["stamp"] = json!(plan.stamp + &ours);
            return Ok(review);
        };
        let Some(theirs) = stamp.strip_suffix(&ours) else {
            return Err(no_here(No::Changed));
        };
        let name = copy.agent.name.clone();
        let body = json!({"do": "agent_receive", "copy": copy, "stamp": theirs});
        let mut answer = self.computers.change(m, body, actor, "agent_copy_sent", format!("agent={}", ask.agent)).await?;
        let received = Received::read(answer["received"].take())
            .map_err(|no| refuse(StatusCode::BAD_GATEWAY, no, refusal(no, &m.label) + DOUBT))?;
        Ok(words::received(&received, &name, &m.label))
    }

    async fn bring_here(&self, m: &MachineSummary, ask: &Copy, actor: &str) -> Result<Value, Response> {
        if !id_ok(&ask.agent) {
            return Err(refuse(StatusCode::CONFLICT, No::Gone, refusal(No::Gone, &m.label)));
        }
        let mut answer = self.computers.request(m, json!({"do": "agent_send", "id": ask.agent})).await?;
        let sent = answer["copy"].take();
        let db = self.st.db.clone();
        let copy = tokio::task::spawn_blocking(move || Bundle::read(&db, sent))
            .await
            .unwrap_or(Err(No::Failed))
            .map_err(|no| refuse(StatusCode::CONFLICT, no, refusal(no, &m.label)))?;
        let (stamp, actor) = (ask.stamp.clone(), actor.to_string());
        self.here(move |st| {
            let Some(stamp) = stamp else {
                let plan = copy.plan(&st.cfg, &st.db, &SystemLocalClock)?;
                return Ok(words::review(&copy, &plan, HERE));
            };
            let received = copy.receive(&st.cfg, &st.db, &SystemLocalClock, &stamp)?;
            note_received(&st.db, &actor, &received);
            Ok(words::received(&received, &copy.agent.name, HERE))
        })
        .await
    }
}
