//! Adding, naming and removing another computer from the page "Computers".
//!
//! A password only ever arrives here from a browser on this computer. It goes on to OpenSSH
//! through a private socket, once, and is written down nowhere.
use super::{err, local_err, owner, plugin_desktop::same_computer, LocalState};
use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::Extension;
use eva_machines::signin::introduce::{Plan, Way};
use eva_machines::signin::{Request, State as Step, Yes};
use eva_machines::Secret;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::json;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Mutex;

const ELSEWHERE: &str = "Open Eva on the computer it runs on to add or change a computer.";
const BAD: &str = "Eva did not understand that request. Reload the page and try again.";

type Peer = Option<Extension<ConnectInfo<SocketAddr>>>;

/// Without `Debug`, so it can never end up in a message.
struct Password(Secret);

impl<'de> Deserialize<'de> for Password {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        String::deserialize(from).map(|text| Self(Secret::new(text)))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Connect {
    address: String,
    #[serde(default)]
    user: String,
    #[serde(default)]
    name: String,
    /// Sign in again to a saved computer: `address` is then its saved address.
    #[serde(default)]
    again: bool,
    /// The fingerprint the person compared and said yes to.
    #[serde(default)]
    confirmed: Option<String>,
    #[serde(default)]
    password: Option<Password>,
    /// Show the line to paste there instead.
    #[serde(default)]
    line: bool,
    /// Eva may add her own key over a sign-in that works: the yes to the question with this stamp.
    #[serde(default)]
    yes: Option<String>,
    /// The line may have been pasted there: look whether Eva's key works now.
    #[serde(default)]
    pasted: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Together {
    /// The yes to exactly the plan with this stamp. Without it Eva only looks.
    #[serde(default)]
    stamp: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rename {
    target: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Remove {
    target: String,
    /// Take Eva's key off that computer as well.
    #[serde(default)]
    key: bool,
}

/// Eva signs in to one computer at a time.
static ONE: Mutex<()> = Mutex::const_new(());
const BUSY: &str = "Eva is still signing in to a computer. Wait a moment, then try again.";

/// The owner, at this computer.
fn here(state: &LocalState, peer: Peer, headers: &HeaderMap) -> Result<String, Response> {
    let actor = owner(&state.cfg, headers)?;
    if !same_computer(peer.map(|Extension(ConnectInfo(addr))| addr), headers) {
        return Err(err(StatusCode::FORBIDDEN, "local_desktop", ELSEWHERE));
    }
    Ok(actor)
}

/// Read a request. A refusal never repeats what was in it, and its bytes are wiped.
fn read<T: DeserializeOwned>(body: Bytes) -> Result<T, Response> {
    let input = serde_json::from_slice(&body);
    if let Ok(mut bytes) = body.try_into_mut() {
        eva_machines::askpass::wipe(&mut bytes);
    }
    input.map_err(|_| err(StatusCode::BAD_REQUEST, "bad_request", BAD))
}

/// Eva's own program, which ssh starts to ask for the password.
fn helper() -> Option<PathBuf> {
    let program = std::env::current_exe().ok()?;
    if program.exists() {
        return Some(program);
    }
    // Linux says this when Eva was updated since it started. The new one does the same job.
    let updated = PathBuf::from(program.to_str()?.strip_suffix(" (deleted)")?);
    updated.exists().then_some(updated)
}

pub(super) async fn connect(
    State(state): State<LocalState>,
    peer: Peer,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let actor = match here(&state, peer, &headers) {
        Ok(actor) => actor,
        Err(e) => return e,
    };
    let input: Connect = match read(body) {
        Ok(input) => input,
        Err(e) => return e,
    };
    let Ok(turn) = ONE.try_lock() else {
        return err(StatusCode::CONFLICT, "busy", BUSY);
    };
    let tried = input.password.is_some();
    let again = input.again;
    let provider = Arc::clone(&state.provider);
    let done = tokio::task::spawn_blocking(move || {
        // The attempt goes on when the page is closed, and nobody starts a second one meanwhile.
        let _turn = turn;
        let program = helper();
        let step = provider.connect_computer(Request {
            address: &input.address,
            user: &input.user,
            name: &input.name,
            again: input.again,
            confirmed: input.confirmed.as_deref(),
            password: input.password.map(|p| p.0),
            line: input.line,
            helper: program.as_deref(),
            here: &crate::phone_pair::computer_name(),
            yes: input.yes.as_deref().map_or(Yes::No, Yes::To),
            pasted: input.pasted,
            terminal: false,
            tell: None,
        })?;
        let saved = provider.machines(true).machines;
        let machine = saved.into_iter().find(|m| m.target == step.target);
        Ok::<_, eva_local::LocalError>((step, machine))
    })
    .await;
    let (step, machine) = match done {
        Ok(Ok(done)) => done,
        Ok(Err(e)) => return local_err(e),
        Err(_) => return err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "The sign-in stopped. Try again."),
    };
    if let Some(db) = &state.db {
        // Which computer and which user stay out of the log, and so does the password.
        let way = if step.password_sent { "a password, once" } else { "a key" };
        match step.state {
            Step::Connected if again => db.append_audit(&actor, "machine_signed_in", &format!("Signed in again with {way}")),
            Step::Connected => db.append_audit(&actor, "machine_added", &format!("Signed in with {way}")),
            _ if tried => db.append_audit(&actor, "machine_sign_in_failed",
                if step.password_sent { "A password was tried once" } else { "Stopped before a password was sent" }),
            _ => {}
        }
    }
    let mut answer = json!(step);
    if step.state == Step::Connected {
        answer["machine"] = json!(machine);
    }
    Json(answer).into_response()
}

/// The plan the person looks at, until they say yes to it.
static SHOWN: std::sync::Mutex<Option<(String, std::time::Instant, Plan)>> = std::sync::Mutex::new(None);
const SHOWN_FOR: std::time::Duration = std::time::Duration::from_secs(600);

/// Which computers can sign in to each other, and after a yes the directions that are missing.
pub(super) async fn together(State(state): State<LocalState>, peer: Peer, headers: HeaderMap, body: Bytes) -> Response {
    let actor = match here(&state, peer, &headers) {
        Ok(actor) => actor,
        Err(e) => return e,
    };
    let input: Together = match read(body) {
        Ok(input) => input,
        Err(e) => return e,
    };
    let Ok(turn) = ONE.try_lock() else {
        return err(StatusCode::CONFLICT, "busy", BUSY);
    };
    let agreed = match input.stamp {
        None => None,
        Some(stamp) => {
            let shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner()).take();
            match shown.filter(|(known, at, _)| *known == stamp && at.elapsed() < SHOWN_FOR) {
                Some((_, _, plan)) => Some(plan),
                None => return err(StatusCode::CONFLICT, "changed", "This list is no longer up to date. Look at it again before you say yes."),
            }
        }
    };
    let (provider, db, made) = (Arc::clone(&state.provider), state.db.clone(), agreed.is_some());
    // It goes on when the page is closed.
    let done = tokio::task::spawn_blocking(move || {
        let _turn = turn;
        let plan = match agreed {
            None => provider.computers_together(&crate::phone_pair::computer_name()),
            Some(mut plan) => {
                let asked = plan.missing();
                provider.introduce_computers(&mut plan);
                if let Some(db) = &db {
                    let left = plan.links.iter().filter(|l| l.way != Way::Works).count();
                    db.append_audit(&actor, "computers_connected", &format!("{asked} directions asked for, {left} of all are missing now"));
                }
                plan
            }
        };
        let stamp = plan.stamp();
        let mut answer = json!(plan);
        answer["stamp"] = json!(stamp);
        answer["here"] = json!(plan.computers.first().map(|c| &c.name));
        answer["means"] = json!(Plan::MEANS);
        *SHOWN.lock().unwrap_or_else(|e| e.into_inner()) = (!made).then(|| (stamp, std::time::Instant::now(), plan));
        answer
    })
    .await;
    match done {
        Ok(answer) => Json(answer).into_response(),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Eva could not look at the computers."),
    }
}

/// Look again, now and then, for computers that did not answer. Each one has its own growing
/// pause, and one that needs the person is left alone.
pub(crate) fn keep_looking(data: PathBuf) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            let data = data.clone();
            let looked = tokio::task::spawn_blocking(move || {
                let saved = eva_machines::Machines::new(data, eva_machines::SystemHost::new());
                let due = saved.due();
                for host in &due {
                    let _ = saved.check(host);
                }
                !due.is_empty()
            });
            if looked.await.unwrap_or(false) {
                eva_local::invalidate_machines_cache();
            }
        }
    });
}

pub(super) async fn look(State(state): State<LocalState>, peer: Peer, headers: HeaderMap) -> Response {
    if let Err(e) = here(&state, peer, &headers) {
        return e;
    }
    let provider = Arc::clone(&state.provider);
    match tokio::task::spawn_blocking(move || provider.look_for_computers()).await {
        Ok(found) => Json(json!({"found": found})).into_response(),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Eva could not look for computers."),
    }
}

pub(super) async fn rename(
    State(state): State<LocalState>,
    peer: Peer,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let input: Rename = match here(&state, peer, &headers).and_then(|_| read(body)) {
        Ok(input) => input,
        Err(e) => return e,
    };
    let provider = Arc::clone(&state.provider);
    match tokio::task::spawn_blocking(move || provider.rename_computer(&input.target, &input.name)).await {
        Ok(Ok(())) => {
            state.db.iter().for_each(crate::other_evas::saved_changed);
            Json(json!({"ok": true})).into_response()
        }
        Ok(Err(e)) => local_err(e),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Eva could not save the name."),
    }
}

pub(super) async fn remove(
    State(state): State<LocalState>,
    peer: Peer,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let actor = match here(&state, peer, &headers) {
        Ok(actor) => actor,
        Err(e) => return e,
    };
    let input: Remove = match read(body) {
        Ok(input) => input,
        Err(e) => return e,
    };
    let mut told = None;
    if let Some(db) = &state.db {
        db.doors.end(&input.target).await;
        // Later there is no way to that computer any more.
        told = crate::other_evas::free::leave(db, &input.target).await;
    }
    let provider = Arc::clone(&state.provider);
    let (target, key) = (input.target.clone(), input.key);
    match tokio::task::spawn_blocking(move || provider.remove_computer(&input.target, input.key)).await {
        Ok(Ok(left)) => {
            if let Some(db) = &state.db {
                crate::other_evas::free::forget(db, &target);
                crate::other_evas::saved_changed(db);
                db.append_audit(&actor, "machine_removed", match (&left, key) {
                    (Some(_), _) => "Eva's key could not be taken off there",
                    (None, true) => "Eva's key was taken off there",
                    (None, false) => "Eva's key was left there",
                });
            }
            let notes: Vec<String> = left.into_iter().chain(told).collect();
            Json(json!({"ok": true, "note": (!notes.is_empty()).then(|| notes.join(" "))})).into_response()
        }
        Ok(Err(e)) => local_err(e),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Eva could not remove the computer."),
    }
}

#[cfg(test)]
mod tests;
