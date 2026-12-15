//! Explicit, owner-only browser installation and per-account selection.
use super::{err, local_err, owner, plugin_sharing::Named, LocalState};
use axum::extract::{rejection::JsonRejection, Path as AxumPath, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use eva_plugins::BrowserAction;
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Input {
    service: String,
    action: String,
    expected_managed: bool,
}

pub(super) async fn choose(
    State(state): State<LocalState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    RawQuery(query): RawQuery,
    body: Result<Json<Named<Input>>, JsonRejection>,
) -> Response {
    if let Err(e) = owner(&state.cfg, &headers) {
        return e;
    }
    let Ok(Json(Named(input))) = body else {
        return err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Choose a browser action for one saved account.",
        );
    };
    if query.is_some() || !matches!(input.service.as_str(), "playwright" | "chrome-devtools") {
        return err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Choose a saved Playwright or Chrome DevTools account.",
        );
    }
    let action = match input.action.as_str() {
        "install" => BrowserAction::Install,
        "use" => BrowserAction::Use,
        "repair" => BrowserAction::Repair,
        "system" => BrowserAction::System,
        _ => {
            return err(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "Choose a supported browser action.",
            )
        }
    };
    let managed = action != BrowserAction::System;
    match tokio::task::spawn_blocking(move || {
        state
            .provider
            .choose_plugin_browser(&id, &input.service, input.expected_managed, action)
    })
    .await
    {
        Ok(Ok(installed)) => {
            Json(json!({ "ok": true, "managed_browser": managed, "browser_installed":installed }))
                .into_response()
        }
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Choosing the browser failed.",
        ),
    }
}
