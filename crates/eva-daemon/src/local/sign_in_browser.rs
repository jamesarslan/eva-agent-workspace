//! The browser for the window in which the person signs in for an agent on a Mac, and its download
//! after their yes. Why a Mac needs it says `eva_plugins::sign_in_browser`.
use super::{err, owner, plugin_desktop::{same_computer, setup::Jobs}, LocalState};
use crate::agent_screen::shows_sign_ins;
use axum::extract::{rejection::JsonRejection, ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::Extension;
use eva_plugins::sign_in_browser;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::Path;

static JOBS: Jobs = Jobs::new("The download ended without an answer. Try again.");

/// What a sign-in window of this Mac would show. Null on every other system, where a clicked link
/// never goes to it. `usual` says whether the person can go on without the download.
fn state(home: &Path) -> Value {
    let setup = sign_in_browser::setup(home);
    if !setup.supported {
        return Value::Null;
    }
    let shows = shows_sign_ins(home);
    json!({"installed": shows == Some(true), "usual": shows.is_some(), "megabytes": setup.megabytes, "job": JOBS.now(home)})
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Input {
    Status {},
    /// The person's yes to the download.
    Get {},
    Cancel {},
}

/// Only for a page on this computer: the window opens here, and no agent or program answers for
/// the person.
pub(super) async fn handle(
    State(app): State<LocalState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    body: Result<Json<Input>, JsonRejection>,
) -> Response {
    let actor = match owner(&app.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e,
    };
    if !same_computer(peer.map(|Extension(ConnectInfo(addr))| addr), &headers) {
        return err(StatusCode::FORBIDDEN, "forbidden", "Open Eva on the computer where she runs to get this browser.");
    }
    let Ok(Json(input)) = body else {
        return err(StatusCode::BAD_REQUEST, "bad_request", "Choose status, get or cancel.");
    };
    let Some(db) = app.db else {
        return err(StatusCode::SERVICE_UNAVAILABLE, "unavailable", "Eva's data folder is not available here.");
    };
    let home = db.data_dir();
    match input {
        Input::Get {} if cfg!(target_os = "macos") && !JOBS.running(&home) => {
            db.append_audit(&actor, "sign_in_browser", "download");
            JOBS.start(home.clone(), (), |home, progress| sign_in_browser::install(home, progress).map_err(|e| e.to_string()));
        }
        Input::Cancel {} => JOBS.cancel(&home),
        _ => {}
    }
    match tokio::task::spawn_blocking(move || state(&home)).await {
        Ok(state) => Json(state).into_response(),
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable", "Eva could not look for the browser."),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};
    use std::net::SocketAddr;

    #[tokio::test]
    async fn only_a_page_on_this_computer_gets_the_browser_for_signing_in() {
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = crate::build_router(crate::tests::state_with_token(dir.path(), "t0k")).into_make_service_with_connect_info::<SocketAddr>();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let folder = dir.path().to_owned();
        tokio::task::spawn_blocking(move || {
            let send = |headers: &[(&str, &str)], body: Value| {
                let request = headers.iter().fold(ureq::post(&format!("{base}/api/local/sign-in-browser")), |r, (key, value)| r.set(key, value));
                match request.send_json(body) {
                    Ok(answer) => (answer.status(), answer.into_json::<Value>().unwrap()),
                    Err(ureq::Error::Status(code, _)) => (code, Value::Null),
                    Err(e) => panic!("{e}"),
                }
            };
            let signed = ("Authorization", "Bearer t0k");
            let page = [signed, ("Origin", base.as_str()), ("Sec-Fetch-Site", "same-origin")];
            let get = || json!({"action": "get"});
            // Without the sign-in, a program with it, another site, and a page behind a tunnel.
            assert_eq!(send(&page[1..], get()).0, 401);
            for headers in [
                vec![signed],
                vec![signed, ("Origin", "https://example.com"), ("Sec-Fetch-Site", "cross-site")],
                [page.as_slice(), &[("X-Forwarded-For", "192.0.2.10")]].concat(),
            ] {
                assert_eq!(send(&headers, get()).0, 403, "{headers:?}");
            }
            assert_eq!(send(&page, json!({"action": "get", "address": "https://example.com"})).0, 400);
            let (code, now) = send(&page, json!({"action": "status"}));
            assert_eq!((code, now.is_object()), (200, cfg!(target_os = "macos")), "{now}");
            if cfg!(target_os = "macos") {
                assert!(now["megabytes"].as_u64() > Some(180) && now["job"].is_null(), "{now}");
            }
            assert!(!folder.join("plugin-adapters").exists(), "nothing began");
        })
        .await
        .unwrap();
    }
}
