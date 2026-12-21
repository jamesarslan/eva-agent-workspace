//! Only a direct, interactive request can start a desktop action. A Native
//! turn may ask for review, without ever receiving access to this adapter.
use super::{err, local_err, map_plugin_err, owner, plugin_sharing::Named, LocalState};
use axum::extract::{rejection::JsonRejection, ConnectInfo, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::Extension;
use eva_plugins::desktop;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::Path;
use tokio::sync::Mutex;

pub(crate) mod chat;
mod mcp;
mod process;
#[cfg(test)]
mod tests;

static ACTIVE: Mutex<()> = Mutex::const_new(());
const LOCAL: &str = "Open Eva directly on the computer running it to use the desktop.";
const BAD: &str = "Choose one action and enter the exact app name, without a path or extension.";
const BROKEN: &str =
    "Computer Use did not start as expected. Check Node.js and repair the installation.";
const FAILED: &str = "Check that the desktop is unlocked, the app name matches and DSH has the required system permissions.";
const DENIED: &str = "The request was declined or expired. No access was saved.";
const UNEXPECTED: &str =
    "The permission request did not match the chosen app and action. Eva refused it.";

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Input {
    Status {},
    Install {},
    Repair {},
    Remove {},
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
    fn parts(&self) -> (&str, &'static str) {
        match self {
            Self::Count(name) => (name, "Count open windows"),
            Self::Activate(name) => (name, "Bring to front"),
        }
    }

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

pub(crate) fn same_computer(peer: Option<SocketAddr>, headers: &HeaderMap) -> bool {
    if !peer.is_some_and(|p| p.ip().to_canonical().is_loopback())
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
    {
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
    let Ok(active) = ACTIVE.try_lock() else {
        return err(
            StatusCode::CONFLICT,
            "busy",
            "Finish the open desktop request first.",
        );
    };
    let home = db.data_dir();
    if matches!(
        input,
        Input::Status {} | Input::Install {} | Input::Repair {} | Input::Remove {}
    ) {
        // Keep the lock across disconnects while a publish is in progress.
        return match tokio::task::spawn_blocking(move || {
            let _guard = active;
            match input {
                Input::Install {} => desktop::install(&home, false)?,
                Input::Repair {} => desktop::install(&home, true)?,
                Input::Remove {} => desktop::remove(&home)?,
                _ => {}
            }
            Ok(desktop::setup(&home))
        })
        .await
        {
            Ok(Ok(setup)) => {
                Json(json!({"ok":true,"setup":setup,"model_review":true})).into_response()
            }
            Ok(Err(e)) => local_err(map_plugin_err(e)),
            Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "desktop_error", BROKEN),
        };
    }
    let action = match &input {
        Input::CountWindows { app } => Some(Action::Count(app)),
        Input::Activate { app } => Some(Action::Activate(app)),
        _ => None,
    };
    match perform(&home, action, &process::System(None)).await {
        Ok(value) => Json(value).into_response(),
        Err(reason) => err(StatusCode::BAD_REQUEST, "desktop_request", reason),
    }
}

async fn perform(
    home: &Path,
    action: Option<Action<'_>>,
    device: &impl process::Device,
) -> Result<Value, &'static str> {
    if action.is_some_and(|a| !a.valid()) {
        return Err(BAD);
    }
    let mut server = device.start(home).await?;
    let result = mcp::exchange(&mut server, action, device).await;
    server.close().await;
    result
}
