//! Only a direct, interactive request can start a desktop action. A Native
//! turn may ask for review, without ever receiving access to this adapter.
use super::{err, local_err, map_plugin_err, owner, plugin_sharing::Named, LocalState};
use axum::extract::{rejection::JsonRejection, ConnectInfo, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::Extension;
use cause::{Cause, Permission};
use eva_plugins::desktop;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use tokio::sync::Mutex;

mod apps;
mod cause;
pub(crate) mod chat;
mod mcp;
mod process;
mod question;
pub(super) mod setup;
#[cfg(test)]
mod tests;

static ACTIVE: Mutex<()> = Mutex::const_new(());
const LOCAL: &str = "Open Eva directly on the computer running it to use the desktop.";
const BAD: &str = "Choose one action and one app, without a path or extension.";
const BROKEN: &str =
    "Computer Use did not start as expected. Check Node.js and repair the installation.";
const UNREADABLE: &str = "Computer Use gave an answer that Eva could not read. Try again.";
const LOCKED: &str = "This computer is locked. Unlock it, then try again.";
const INSTALLING: &str = "Computer Use is still being installed.";
const BUSY: &str = "Finish the open desktop request first.";
const DENIED: &str = "The request was declined or expired. No access was saved.";
const UNEXPECTED: &str =
    "The permission request did not match the chosen app and action. Eva refused it.";

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Input {
    Status {},
    Install {},
    Repair {},
    Cancel {},
    Remove {},
    Apps {},
    OpenSettings {
        page: Permission,
    },
    Check {},
    CountWindows {
        app: String,
    },
    Activate {
        app: String,
    },
    Respond {
        request_id: String,
        proposal: chat::Proposal,
        approve: bool,
    },
}

#[derive(Clone, Copy)]
enum Action<'a> {
    Count(&'a str),
    Activate(&'a str),
}

impl Action<'_> {
    /// The same action on the app that Eva found for the name.
    fn on(self, name: &str) -> Action<'_> {
        match self {
            Self::Count(_) => Action::Count(name),
            Self::Activate(_) => Action::Activate(name),
        }
    }

    fn parts(&self) -> (&str, &'static str) {
        match self {
            Self::Count(name) => (name, "Count open windows"),
            Self::Activate(name) => (name, "Bring to front"),
        }
    }

    /// For a name that somebody typed or a model proposed. Names from Eva's own list can be others.
    fn valid(&self) -> bool {
        let name = self.parts().0;
        name.starts_with(char::is_alphabetic)
            && name.trim() == name
            && name.chars().count() <= 48
            && name
                .chars()
                .all(|c| c.is_alphabetic() || c.is_ascii_digit() || matches!(c, ' ' | '-'))
            && !name.to_ascii_lowercase().starts_with("sk-")
            && crate::evidence_gate::find_secret_spans(name).is_empty()
    }
}

// A tunnel's daemon-side TCP peer can itself be loopback. Also require the
// browser's matching loopback Host, Origin and fetch metadata. These checks
// supplement the owner's API authentication and the real desktop prompt.
fn direct(peer: Option<SocketAddr>, headers: &HeaderMap) -> bool {
    same_computer(peer,headers) && headers.get_all("x-eva-local-desktop").iter().count() == 1
        && headers.get("x-eva-local-desktop").is_some_and(|v| v=="review")
}

/// The request shows signs of a phone, a proxy or another computer. A program of this computer,
/// such as `eva work`, shows none.
pub(crate) fn from_elsewhere(peer: Option<SocketAddr>, headers: &HeaderMap) -> bool {
    !peer.is_some_and(|p| p.ip().to_canonical().is_loopback())
        || headers
            .get_all("sec-ch-ua-mobile")
            .iter()
            .any(|v| v != "?0")
        || headers.get_all("user-agent").iter().any(|value| {
            let agent = value.to_str().unwrap_or("").to_ascii_lowercase();
            ["android", "iphone", "ipad", "ipod", "mobile"]
                .iter()
                .any(|part| agent.contains(part))
        })
        || headers.keys().any(|key| {
            let name = key.as_str();
            name.starts_with("cf-")
                || name.starts_with("x-forwarded")
                || matches!(name, "via" | "forwarded" | "x-real-ip" | "x-client-ip")
        })
}

pub(crate) fn same_computer(peer: Option<SocketAddr>, headers: &HeaderMap) -> bool {
    if from_elsewhere(peer, headers) {
        return false;
    }
    let one = |key| {
        let mut values = headers.get_all(key).iter();
        let value = values.next()?.to_str().ok()?;
        values.next().is_none().then_some(value)
    };
    let (Some(host), Some(origin)) = (one("host"), one("origin")) else {
        return false;
    };
    let Ok(authority) = host.parse::<axum::http::uri::Authority>() else {
        return false;
    };
    matches!(authority.host(), "localhost" | "127.0.0.1" | "[::1]")
        && !host.contains('@')
        && (origin.strip_prefix("http://") == Some(host)
            || origin.strip_prefix("https://") == Some(host))
        && one("sec-fetch-site") == Some("same-origin")
}

pub(super) async fn handle(
    State(state): State<LocalState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
    body: Result<Json<Named<Input>>, JsonRejection>,
) -> Response {
    if let Err(e) = owner(&state.cfg, &headers) {
        return e;
    }
    if !direct(peer.map(|Extension(ConnectInfo(addr))| addr), &headers) {
        return err(StatusCode::FORBIDDEN, "local_desktop", LOCAL);
    }
    let Some(db) = state.db else {
        return err(StatusCode::FORBIDDEN, "local_desktop", LOCAL);
    };
    let (Ok(Json(Named(input))), None) = (body, query) else {
        return err(StatusCode::BAD_REQUEST, "bad_request", BAD);
    };
    if let Input::Respond {
        request_id,
        proposal,
        approve,
    } = input
    {
        return chat::respond(&db, request_id, proposal, approve).await;
    }
    let home = db.data_dir();
    let ended = || err(StatusCode::SERVICE_UNAVAILABLE, "desktop_error", BROKEN);
    let status = |home: PathBuf| async move {
        match tokio::task::spawn_blocking(move || setup::status(&home)).await {
            Ok(status) => Json(status).into_response(),
            Err(_) => ended(),
        }
    };
    // None of these waits for an installation or another request.
    match &input {
        Input::Install {} | Input::Repair {} if setup::running(&home) => return status(home).await,
        Input::Status {} => return status(home).await,
        Input::Cancel {} => {
            setup::cancel(&home);
            return status(home).await;
        }
        Input::Apps {} => {
            let row = |app: &apps::App| json!({"name": app.name, "running": app.running});
            let apps = apps::list().await.map(|apps| apps.iter().map(row).collect::<Vec<_>>());
            return Json(json!({"ok": true, "apps": apps})).into_response();
        }
        Input::OpenSettings { page } => {
            return if process::open_settings(*page).await {
                Json(json!({"ok": true})).into_response()
            } else {
                err(StatusCode::BAD_REQUEST, "desktop_request", "Eva could not open System Settings. Open Privacy & Security there yourself.")
            };
        }
        _ => {}
    }
    let Ok(active) = ACTIVE.try_lock() else {
        let reason = if setup::running(&home) { INSTALLING } else { BUSY };
        return err(StatusCode::CONFLICT, "busy", reason);
    };
    match input {
        Input::Install {} | Input::Repair {} => {
            let repair = matches!(input, Input::Repair {});
            setup::start(home.clone(), active, move |home, progress| desktop::install(home, repair, progress).map_err(|e| e.to_string()));
            return status(home).await;
        }
        Input::Remove {} => {
            let folder = home.clone();
            let removed = tokio::task::spawn_blocking(move || desktop::remove(&folder)).await;
            return match removed {
                Ok(Ok(())) => {
                    setup::forget(&home);
                    status(home).await
                }
                Ok(Err(e)) => local_err(map_plugin_err(e)),
                Err(_) => ended(),
            };
        }
        _ => {}
    }
    let action = match &input {
        Input::CountWindows { app } => Some(Action::Count(app)),
        Input::Activate { app } => Some(Action::Activate(app)),
        _ => None,
    };
    match perform(&home, action, &process::System(None)).await {
        Ok(value) => Json(value).into_response(),
        Err(cause) => err(StatusCode::BAD_REQUEST, cause.code(), &cause.text()),
    }
}

/// One action and the app it is for.
struct Request<'a> {
    action: Action<'a>,
    target: apps::Target,
}

async fn perform(
    home: &Path,
    action: Option<Action<'_>>,
    device: &impl process::Device,
) -> Result<Value, Cause> {
    let request = match action {
        None => None,
        Some(action) => {
            let (name, plain, apps) = (action.parts().0.to_owned(), action.valid(), device.apps().await);
            // Reads the description of the app from the disk.
            let choice = tokio::task::spawn_blocking(move || apps::choose(&name, plain, apps.as_deref()));
            Some(Request { action, target: choice.await.map_err(|_| BROKEN)?? })
        }
    };
    let mut server = device.start(home).await?;
    let result = mcp::exchange(&mut server, request.as_ref(), device).await;
    server.close().await;
    result
}
