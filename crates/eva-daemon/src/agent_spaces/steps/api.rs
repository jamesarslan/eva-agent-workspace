//! `GET` and `POST /api/agents/setup`: the steps on every page, and the buttons next to them.
use super::*;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    /// Look again whether the missing apps are connected.
    Check,
    /// Get an agent ready for a sign-in. The window itself opens through its screen.
    SignIn { agent: String },
    /// Open the chat in which this was made, to change it by talking.
    Discuss {
        agent: String,
        #[serde(default)]
        routine: String,
    },
    /// Connect to the person's Chrome while they are there to choose Allow.
    Chrome,
    /// Open the websites of a routine in their Chrome and look at each sign-in.
    ChromeSites { routine: String },
    /// Choose the browser of a routine, or end reading in Chrome with `ended`.
    Browser { routine: String, browser: Browser },
}

/// What every page shows about setups. Reading changes nothing.
pub(crate) async fn show(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = crate::check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    let read = move || {
        let mut now = overview(&st.db)?;
        // Without a Chrome that Eva can connect to, no page offers it.
        let loader = crate::harness_chat::default_plugin_loader(&st.db.data_dir());
        now["has_chrome"] = json!(loader.is_some_and(|loader| loader.has_chrome()));
        Ok(now)
    };
    answer(tokio::task::spawn_blocking(read).await)
}

pub(crate) async fn act(
    State(st): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(body): Json<Request>,
) -> Response {
    let actor = match crate::check_cf_access(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e.into_response(),
    };
    if !same_desktop(peer, &headers) || !crate::memory::memory_owner(&st.cfg, &actor) {
        let text = "Finish a setup on the computer running Eva.";
        return (StatusCode::FORBIDDEN, Json(json!({"error":text}))).into_response();
    }
    answer(
        tokio::task::spawn_blocking(move || match body {
            Request::Check => {
                let loader = crate::harness_chat::default_plugin_loader(&st.db.data_dir());
                connect_apps(&st.db, loader.as_deref(), true);
                chrome::settle_all(&st.db, loader.as_deref());
                overview(&st.db)
            }
            Request::Chrome | Request::ChromeSites { .. } | Request::Browser { .. } => {
                let loader = crate::harness_chat::default_plugin_loader(&st.db.data_dir());
                let loader = loader.ok_or("Eva could not open its plugins. Restart Eva and try again.")?;
                let done = match body {
                    Request::ChromeSites { routine } => chrome::check_sites(&st.db, &loader, &routine),
                    Request::Browser { routine, browser } => chrome::choose(&st.db, &loader, &routine, browser, &actor),
                    _ => st.db.chrome.connect(&loader).map(|_| ()),
                };
                chrome::settle_all(&st.db, Some(loader.as_ref()));
                done.and_then(|()| overview(&st.db))
            }
            Request::SignIn { agent } => allow_sign_in(&st.db, &agent).map(|revision| json!({"revision": revision})),
            Request::Discuss { agent, routine } => discuss(&st.db, &agent, &routine),
        })
        .await,
    )
}

fn answer(result: Result<Result<Value, String>, tokio::task::JoinError>) -> Response {
    match result {
        Ok(Ok(value)) => ([(axum::http::header::CACHE_CONTROL, "no-store")], Json(value)).into_response(),
        Ok(Err(e)) => (StatusCode::CONFLICT, Json(json!({"error":e}))).into_response(),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error":STORE}))).into_response(),
    }
}
