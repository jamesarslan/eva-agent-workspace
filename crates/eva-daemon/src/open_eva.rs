//! The whole Eva of another computer, opened on this one.
//!
//! A person at this computer asks for it. This Eva asks the other one over SSH for a one-time code,
//! opens a door to it (see [`door`]) and answers with the address, where that page signs itself in.
//! The other Eva's sign-in token goes to that page alone. It never comes by here.
mod door;
pub(crate) mod there;
#[cfg(test)]
mod tests;

pub(crate) use door::{Doors, PORTS};

use crate::local::plugin_desktop::same_computer;
use crate::{check_cf_access, remote_machines, AppState};
use axum::extract::rejection::JsonRejection;
use axum::extract::{ConnectInfo, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use eva_machines::eva_way::Door;
use eva_machines::other_eva::Problem;
use eva_machines::{MachineError, MachineSummary, Machines, SystemHost};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const ASK_WAIT: Duration = Duration::from_secs(30);
/// Eva can take a while to come up on a small computer.
const START_WAIT: Duration = Duration::from_secs(60);
const HERE: &str = "Open Eva on the computer you sit at to open the Eva of another one.";

/// The way to another computer, so that tests need none.
pub(crate) trait Way: Send + Sync {
    /// A port here that leads to port `there` on `target`, `near` when it is free.
    fn open(&self, target: &str, there: u16, near: u16) -> Result<u16, MachineError>;
    /// Whether that port still belongs to this way.
    fn holds(&self, target: &str, near: u16) -> bool;
    fn close(&self, target: &str);
    fn doors(&self) -> Vec<(String, Door)>;
    fn keep(&self, target: &str, door: Door) -> Result<(), MachineError>;
    fn saved(&self, target: &str) -> bool;
    /// Ask the Eva there for a code.
    fn ask(&self, target: &str) -> Result<Value, Problem>;
    /// Start the Eva there. Whether it worked.
    fn start(&self, target: &str) -> Result<bool, Problem>;
}

struct Ssh {
    home: PathBuf,
    /// One for each computer. It holds on to the ssh that it started and lets it go when it ended.
    each: Mutex<HashMap<String, Arc<Machines>>>,
}

impl Ssh {
    fn to(&self, target: &str) -> Arc<Machines> {
        let mut each = self.each.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(each.entry(target.into()).or_insert_with(|| Arc::new(machines(&self.home))))
    }
}

fn machines(home: &std::path::Path) -> Machines {
    Machines::new(home, SystemHost::new())
}

impl Way for Ssh {
    fn open(&self, target: &str, there: u16, near: u16) -> Result<u16, MachineError> {
        self.to(target).open_eva_way(target, there, near)
    }
    fn holds(&self, target: &str, near: u16) -> bool {
        self.to(target).eva_way_holds(target, near)
    }
    fn close(&self, target: &str) {
        if let Err(e) = self.to(target).close_eva_way(target) {
            eprintln!("open-eva: {e}");
        }
    }
    fn doors(&self) -> Vec<(String, Door)> {
        machines(&self.home).eva_doors()
    }
    fn keep(&self, target: &str, door: Door) -> Result<(), MachineError> {
        self.to(target).set_eva_door(target, door)
    }
    fn saved(&self, target: &str) -> bool {
        self.to(target).labels().contains_key(target)
    }
    fn ask(&self, target: &str) -> Result<Value, Problem> {
        self.to(target).ask_to_open(target, ASK_WAIT)
    }
    fn start(&self, target: &str) -> Result<bool, Problem> {
        self.to(target).start_eva(target, START_WAIT)
    }
}

#[derive(Clone)]
struct Opener {
    st: AppState,
    way: Arc<dyn Way>,
}

fn ssh(st: &AppState) -> Arc<dyn Way> {
    Arc::new(Ssh { home: st.db.data_dir(), each: Mutex::default() })
}

/// Pages that were open before Eva was started again find their way again.
pub(crate) fn restore(st: &AppState) {
    eva_approvals::opens_other_evas_on(PORTS);
    let (doors, way) = (st.db.doors.clone(), ssh(st));
    tokio::spawn(async move { doors.restore(way).await });
}

/// Only for the page and the app on this computer. The `eva` command opens that page.
pub(crate) fn routes<S: Clone + Send + Sync + 'static>(st: AppState) -> Router<S> {
    let way = ssh(&st);
    router(st, way)
}

fn router<S: Clone + Send + Sync + 'static>(st: AppState, way: Arc<dyn Way>) -> Router<S> {
    Router::new()
        .route("/api/local/open-eva", get(list).post(open))
        .route("/api/local/open-eva/start", post(start))
        .with_state(Opener { st, way })
}

fn refuse(status: StatusCode, code: impl serde::Serialize, text: impl Into<String>) -> Response {
    (status, Json(json!({"error": text.into(), "code": code}))).into_response()
}

fn fresh(value: Value) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}

type Peer = Option<Extension<ConnectInfo<SocketAddr>>>;

/// The port of an address like `127.0.0.1:4310`.
fn port_of(address: &str) -> Option<u16> {
    address.rsplit_once(':')?.1.parse().ok()
}

fn host(headers: &HeaderMap) -> &str {
    headers.get(header::HOST).and_then(|host| host.to_str().ok()).unwrap_or_default()
}

/// The person sits at this computer and looks at this Eva. A page that came here through a door or
/// another forward has another port in its address: that person sits somewhere else, and a door that
/// opened here would lead them nowhere.
fn at_this_eva(st: &AppState, headers: &HeaderMap) -> bool {
    port_of(host(headers)).is_some_and(|port| port_of(&st.cfg.server.bind) == Some(port))
}

impl Opener {
    fn person(&self, peer: Peer, headers: &HeaderMap) -> Result<String, Response> {
        let actor = check_cf_access(&self.st.cfg, headers).map_err(IntoResponse::into_response)?;
        if !same_computer(peer.map(|Extension(ConnectInfo(addr))| addr), headers) || !at_this_eva(&self.st, headers) {
            return Err(refuse(StatusCode::FORBIDDEN, "local_desktop", HERE));
        }
        Ok(actor)
    }

    fn computer(&self, which: Result<Json<Which>, JsonRejection>) -> Result<MachineSummary, Response> {
        let Ok(Json(Which { name })) = which else {
            return Err(refuse(StatusCode::BAD_REQUEST, "bad_request", "Eva did not understand that request. Reload the page and try again."));
        };
        remote_machines::folder_machine(&self.st.db.data_dir(), &name)
            .map_err(|_| refuse(StatusCode::NOT_FOUND, "no_computer", "There is no saved computer with that name. Add it under Computers."))
    }

    /// Ask the other computer something that takes a while.
    async fn ask<T: Send + 'static>(
        &self,
        m: &MachineSummary,
        what: impl FnOnce(&dyn Way, &str) -> Result<T, Problem> + Send + 'static,
    ) -> Result<T, Response> {
        let (way, target) = (Arc::clone(&self.way), m.target.clone());
        let answer = tokio::task::spawn_blocking(move || what(way.as_ref(), &target)).await.unwrap_or(Err(Problem::Unreadable));
        answer.map_err(|p| refuse(StatusCode::CONFLICT, p, p.text(&m.label)))
    }

    /// The address where the Eva on `m` opens, signed in. That page leads back to `home`.
    async fn open(&self, m: &MachineSummary, actor: &str, home: &str) -> Result<String, Response> {
        let answer = self.ask(m, |way, target| way.ask(target)).await?;
        let (code, there) = match there::read(&answer) {
            Ok(open) => open,
            Err(no) => return Err(refuse(StatusCode::CONFLICT, no.code(), no.text(&m.label))),
        };
        let door = self.st.db.doors.open(&self.way, &m.target, there).await.map_err(|why| match why {
            MachineError::PortClosed { .. } => refuse(StatusCode::CONFLICT, "closed", format!(
                "Nothing answers on port {there} of {}. Eva may be starting there, or its SSH does not allow forwarding.", m.label)),
            why => refuse(StatusCode::CONFLICT, "not_opened", why.message()),
        })?;
        self.st.db.append_audit(actor, "other_eva_opened", &format!("computer={}", remote_machines::name_in_log(&m.label, &m.target)));
        let link = eva_pair::browser_link(&format!("http://127.0.0.1:{}", door.port()), &code);
        Ok(format!("{link}&at={}&home={}", eva_pair::percent_encode(&m.label), eva_pair::percent_encode(home)))
    }
}

/// The computers to choose from. Asks nobody.
async fn list(State(o): State<Opener>, headers: HeaderMap) -> Response {
    if let Err(e) = check_cf_access(&o.st.cfg, &headers) {
        return e.into_response();
    }
    let here = at_this_eva(&o.st, &headers);
    let doors = o.st.db.doors.clone();
    let read = tokio::task::spawn_blocking(move || {
        let saved = machines(&o.st.db.data_dir()).list();
        saved.iter().map(|m| json!({"name": m.label, "address": m.target, "door": doors.state(&m.target),
            "answered": m.last_check.as_ref().map(|check| check.reachable)})).collect::<Vec<_>>()
    });
    match read.await {
        Ok(computers) => fresh(json!({"here": here, "computers": computers})),
        Err(_) => refuse(StatusCode::INTERNAL_SERVER_ERROR, "failed", "Could not read the saved computers."),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Which {
    name: String,
}

async fn open(State(o): State<Opener>, peer: Peer, headers: HeaderMap, which: Result<Json<Which>, JsonRejection>) -> Response {
    let opened = async {
        let actor = o.person(peer, &headers)?;
        let m = o.computer(which)?;
        let address = o.open(&m, &actor, host(&headers)).await?;
        Ok(fresh(json!({"name": m.label, "url": address})))
    };
    opened.await.unwrap_or_else(|refused: Response| refused)
}

/// Start the Eva that is installed there, with the command its owner would type.
async fn start(State(o): State<Opener>, peer: Peer, headers: HeaderMap, which: Result<Json<Which>, JsonRejection>) -> Response {
    let started = async {
        let actor = o.person(peer, &headers)?;
        let m = o.computer(which)?;
        let worked = o.ask(&m, |way, target| way.start(target)).await?;
        o.st.db.append_audit(&actor, "other_eva_started", &format!("computer={} result={}", remote_machines::name_in_log(&m.label, &m.target), if worked { "done" } else { "not done" }));
        if worked {
            return Ok(fresh(json!({"ok": true})));
        }
        Err(refuse(StatusCode::CONFLICT, "not_started", format!("Eva did not start on {}. Look there with eva service status.", m.label)))
    };
    started.await.unwrap_or_else(|refused: Response| refused)
}
