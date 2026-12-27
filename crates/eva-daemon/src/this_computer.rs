//! The computer that Eva runs on: what its system lets her do, and what waits for the person.
//! The state may be read from anywhere. Only somebody who sits here can make the system ask,
//! because its question appears on this screen.
use std::net::SocketAddr;

use axum::extract::{ConnectInfo, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use axum::{Extension, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::local::plugin_desktop::{from_elsewhere, same_computer};
use crate::{check_cf_access, waiting, AppState};

const ELSEWHERE: &str = "Open Eva on the computer she runs on. Its system asks there.";
const UNREADABLE: &str = "Eva could not read this computer's permissions right now.";

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/this-computer/permissions", get(permissions))
        .route("/api/this-computer/permissions/ask", post(ask))
        .route("/api/this-computer/waiting", get(what_waits))
}

async fn permissions(State(st): State<AppState>, peer: Option<Extension<ConnectInfo<SocketAddr>>>, headers: HeaderMap) -> Response {
    if let Err(e) = check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    let here = !from_elsewhere(peer.map(|peer| peer.0 .0), &headers);
    let home = st.db.data_dir();
    let read = tokio::task::spawn_blocking(move || {
        let mut all = eva_permissions::list();
        if eva_plugins::desktop::program(&home).is_some() {
            all.extend(eva_permissions::computer_use());
        }
        all
    });
    match read.await {
        Ok(all) => answer(show(all, here)),
        Err(_) => (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "error": UNREADABLE }))).into_response(),
    }
}

fn show(mut all: Vec<eva_permissions::Permission>, here: bool) -> Value {
    if !here {
        all.iter_mut().for_each(|one| one.button = None);
    }
    json!({ "permissions": all, "at_first_use": eva_permissions::at_first_use(), "here": here })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    id: String,
}

async fn ask(State(st): State<AppState>, peer: Option<Extension<ConnectInfo<SocketAddr>>>, headers: HeaderMap, Json(wanted): Json<Ask>) -> Response {
    if let Err(e) = check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    if !same_computer(peer.map(|peer| peer.0 .0), &headers) {
        return (StatusCode::FORBIDDEN, Json(json!({ "error": ELSEWHERE }))).into_response();
    }
    match tokio::task::spawn_blocking(move || eva_permissions::ask(&wanted.id)).await {
        Ok(Ok(())) => answer(json!({ "ok": true })),
        Ok(Err(why)) => (StatusCode::CONFLICT, Json(json!({ "error": why }))).into_response(),
        Err(_) => (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "error": UNREADABLE }))).into_response(),
    }
}

/// For the menu of the Mac app.
async fn what_waits(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    let rows = tokio::task::spawn_blocking(move || waiting::list(&st)).await.unwrap_or_default();
    let rows: Vec<_> = rows.iter().map(|one| json!({ "title": one.title, "text": one.text, "page": one.page })).collect();
    answer(json!({ "waiting": rows }))
}

fn answer(body: Value) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_permissions::{Permission, State as Is};

    #[test]
    fn another_computer_sees_the_state_and_no_button() {
        let one = || vec![Permission { id: "notifications", name: "Notifications", why: "Why.", state: Is::NotAsked, needed: true, button: Some("Allow") }];
        assert_eq!(show(one(), true)["permissions"][0]["button"], "Allow");
        let there = show(one(), false);
        assert_eq!((&there["permissions"][0]["button"], &there["permissions"][0]["state"], &there["here"]), (&Value::Null, &json!("not_asked"), &json!(false)));
    }

    #[tokio::test]
    async fn only_a_signed_in_page_on_this_computer_may_ask() {
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let state = crate::tests::state_with_token(dir.path(), "t0k");
        let app = crate::build_router(state).into_make_service_with_connect_info::<SocketAddr>();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let got = tokio::task::spawn_blocking(move || {
            let send = |method: &str, path: &str, headers: &[(&str, &str)], body: Option<&str>| {
                let mut request = ureq::request(method, &format!("{base}{path}"));
                for (key, value) in headers {
                    request = request.set(key, value);
                }
                let done = match body {
                    Some(body) => request.set("Content-Type", "application/json").send_string(body),
                    None => request.call(),
                };
                match done {
                    Ok(answer) => (answer.status(), answer.into_string().unwrap()),
                    Err(ureq::Error::Status(code, answer)) => (code, answer.into_string().unwrap()),
                    Err(e) => panic!("{e}"),
                }
            };
            let signed = ("Authorization", "Bearer t0k");
            let page = [signed, ("Origin", base.as_str()), ("Sec-Fetch-Site", "same-origin")];
            let unknown = Some(r#"{"id":"nothing_of_this_name"}"#);
            let ask = "/api/this-computer/permissions/ask";
            vec![
                send("GET", "/api/this-computer/permissions", &[], None),
                send("GET", "/api/this-computer/waiting", &[], None),
                send("GET", "/api/this-computer/waiting", &[signed], None),
                send("POST", ask, &page[1..], unknown),
                // Signed in, but no page of Eva: a program, another site, a phone behind a tunnel.
                send("POST", ask, &[signed], unknown),
                send("POST", ask, &[signed, ("Origin", "https://example.com"), ("Sec-Fetch-Site", "cross-site")], unknown),
                send("POST", ask, &[page[0], page[1], page[2], ("X-Forwarded-For", "192.0.2.10")], unknown),
                // The page here gets through to the system, which knows no such permission.
                send("POST", ask, &page, unknown),
            ]
        })
        .await
        .unwrap();
        assert_eq!(got.iter().map(|(code, _)| *code).collect::<Vec<_>>(), [401, 401, 200, 401, 403, 403, 403, 409]);
        assert_eq!(got[2].1, r#"{"waiting":[]}"#);
        assert!(got[7].1.contains("nothing_of_this_name"), "{}", got[7].1);
    }
}
