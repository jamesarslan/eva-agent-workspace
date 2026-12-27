//! Owner-only operations on saved plugin accounts.
use super::{err, find_local_account_in_report, local_err, map_plugin_err, owner, LocalState};
use axum::extract::{rejection::JsonRejection, Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use eva_plugins::{ChainedVault, PluginStore};
use serde::{
    de::{value::MapAccessDeserializer, MapAccess, Visitor},
    Deserialize, Deserializer,
};
use serde_json::json;
use std::path::Path;

// Struct deserialization also accepts positional arrays. Require explicit
// scope names and let serde reject duplicated or missing fields.
pub(super) struct Named<T>(pub(super) T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Named<T> {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct Object<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Object<T> {
            type Value = Named<T>;
            fn expecting(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result {
                out.write_str("a named object")
            }
            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Named)
            }
        }
        input.deserialize_map(Object(std::marker::PhantomData))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LoginCheck {}

pub(super) async fn github_login(
    State(state): State<LocalState>,
    headers: HeaderMap,
    axum::extract::RawQuery(query): axum::extract::RawQuery,
    body: Result<Json<Named<LoginCheck>>, JsonRejection>,
) -> Response {
    if let Err(e) = owner(&state.cfg, &headers) {
        return e;
    }
    if body.is_err() || query.is_some() {
        return err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Check the current GitHub CLI login without any arguments.",
        );
    }
    match tokio::task::spawn_blocking(move || state.provider.github_login()).await {
        Ok(Ok(login)) => (
            [("cache-control", "no-store")],
            Json(json!({ "ok": true, "login": login })),
        )
            .into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Checking the GitHub CLI sign-in failed.",
        ),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NotionLoginCheck {
    #[serde(default)]
    workspace_id: String,
}

pub(super) async fn notion_login(
    State(state): State<LocalState>,
    headers: HeaderMap,
    axum::extract::RawQuery(query): axum::extract::RawQuery,
    body: Result<Json<Named<NotionLoginCheck>>, JsonRejection>,
) -> Response {
    if let Err(e) = owner(&state.cfg, &headers) {
        return e;
    }
    let (Ok(Json(Named(check))), None) = (body, query) else {
        return err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Check the Notion CLI sign-in with only an optional workspace ID.",
        );
    };
    match tokio::task::spawn_blocking(move || {
        let workspace = check.workspace_id.trim();
        state
            .provider
            .notion_login((!workspace.is_empty()).then_some(workspace))
    })
    .await
    {
        Ok(Ok(connection)) => (
            [("cache-control", "no-store")],
            Json(json!({
                "ok": true, "workspace_id":connection.workspace_id,
                "connection_id":connection.connection_id, "workspace_name":connection.workspace_name
            })),
        )
            .into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Checking the Notion CLI sign-in failed.",
        ),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Install {
    service: String,
    repair: bool,
}

pub(super) async fn install(
    State(state): State<LocalState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    axum::extract::RawQuery(query): axum::extract::RawQuery,
    body: Result<Json<Named<Install>>, JsonRejection>,
) -> Response {
    if let Err(e) = owner(&state.cfg, &headers) {
        return e;
    }
    let Ok(Json(Named(input))) = body else {
        return err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Select an adapter and an installation action.",
        );
    };
    if query.is_some() || input.service.trim().is_empty() {
        return err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Select one saved plugin account.",
        );
    }
    match tokio::task::spawn_blocking(move || {
        state
            .provider
            .install_plugin_adapter(&id, &input.service, input.repair)
    })
    .await
    {
        Ok(Ok(())) => Json(json!({ "ok": true, "installed": true })).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Installing the plugin adapter failed.",
        ),
    }
}

#[tokio::test]
async fn plugin_adapter_install_requires_owner_exact_account_and_explicit_action() {
    let home = tempfile::tempdir().unwrap();
    let store =
        PluginStore::with_default_catalog(home.path(), eva_plugins::MemoryVault::new()).unwrap();
    let id = store
        .save_unassigned_account(
            "playwright",
            "Demo",
            &Default::default(),
            &Default::default(),
        )
        .unwrap()
        .id;
    store.allow_tool(&id, "browser_snapshot").unwrap();
    let before = std::fs::read(store.store_path()).unwrap();
    // A blocked directory causes a predictable failure before any command runs.
    std::fs::write(home.path().join("plugin-adapters"), "fixture").unwrap();
    let mut cfg = crate::config::EvaConfig::default();
    cfg.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
    let app: axum::Router = super::routes_with_data_dir(cfg.into(), home.path().to_owned());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!(
        "http://{}/api/local/plugins",
        listener.local_addr().unwrap()
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    tokio::task::spawn_blocking(move || {
        let post = |path: &str, body: serde_json::Value, authorized: bool| {
            let mut req = ureq::post(&format!("{base}/{path}"));
            if authorized {
                req = req.set("cf-access-authenticated-user-email", "owner@example.com");
            }
            match req.send_json(body) {
                Ok(r) | Err(ureq::Error::Status(_, r)) => r.status(),
                Err(e) => panic!("{e}"),
            }
        };
        let action = json!({"service":"playwright","repair":false});
        let browser = format!("{id}/browser");
        // On a Mac every such account works in Eva's own browser, and there is no way to the person's.
        let own = cfg!(target_os = "macos");
        let choose = json!({"service":"playwright","action":"install","expected_managed":own});
        assert_eq!(post(&browser, choose.clone(), false), 403);
        assert_eq!(post("playwright/browser", choose.clone(), true), 404);
        assert_eq!(post(&format!("{browser}?action=install"), choose.clone(), true), 400);
        for invalid in [
            json!(["playwright", "install", false]),
            json!({"service":"playwright","action":"repair"}),
            json!({"service":"playwright","action":{"install":null},"expected_managed":false}),
            json!({"service":"playwright","action":"use","expected_managed":false,"path":"other"}),
            json!({"service":"blender","action":"use","expected_managed":false}),
        ] {
            assert_eq!(post(&browser, invalid, true), 400);
        }
        for stale in [
            json!({"service":"chrome-devtools","action":"install","expected_managed":own}),
            json!({"service":"playwright","action":"repair","expected_managed":!own}),
        ] {
            assert_eq!(post(&browser, stale, true), 409);
        }
        assert_eq!(post(&browser, choose, true), 400);
        let system = json!({"service":"playwright","action":"system","expected_managed":own});
        assert_eq!(post(&browser, system, true), if own { 400 } else { 200 });
        let path = format!("{id}/install");
        assert_eq!(post(&path, action.clone(), false), 403);
        assert_eq!(post("playwright/install", action.clone(), true), 404);
        assert_eq!(
            post(&path, json!({"service":"blender","repair":true}), true),
            409
        );
        for bad in [
            json!(["blender", true]),
            json!({"service":"blender"}),
            json!({"service":"blender","repair":true,"command":"other"}),
        ] {
            assert_eq!(post(&path, bad, true), 400);
        }
        assert_eq!(post(&path, action, true), 400);
        assert_eq!(
            post(
                "accounts",
                json!({"service":"playwright","label":"New","install_adapter":true}),
                true
            ),
            400
        );
        assert_eq!(std::fs::read(store.store_path()).unwrap(), before);
    })
    .await
    .unwrap();
    server.abort();
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ProjectChange {
    project_id: String,
    enabled: bool,
}

/// Resolve the saved ID here. The browser cannot supply a path or a list that
/// replaces all of the other projects.
pub(super) async fn project(
    State(state): State<LocalState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    axum::extract::RawQuery(query): axum::extract::RawQuery,
    body: Result<Json<Named<ProjectChange>>, JsonRejection>,
) -> Response {
    if let Err(e) = owner(&state.cfg, &headers) {
        return e;
    }
    let Ok(Json(Named(change))) = body else {
        return err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Select one saved project.",
        );
    };
    if query.is_some() || change.project_id.trim().is_empty() {
        return err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Select one saved project.",
        );
    }
    let Some(db) = state.db else {
        return err(
            StatusCode::SERVICE_UNAVAILABLE,
            "projects",
            "Project access is unavailable.",
        );
    };
    match tokio::task::spawn_blocking(move || set_project(&db, &id, change)).await {
        Ok(Ok(account)) => Json(json!({ "ok": true, "account": account })).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Could not update project access.",
        ),
    }
}

fn set_project(
    db: &crate::db::EvaDb,
    id: &str,
    change: ProjectChange,
) -> Result<eva_local::LocalPluginAccount, eva_local::LocalError> {
    use eva_local::LocalError;
    let project = crate::projects::get_project(db, &change.project_id)
        .map_err(|_| {
            LocalError::Conflict("Could not verify the project. Refresh and retry.".into())
        })?
        .ok_or_else(|| LocalError::NotFound("That project is no longer available.".into()))?;
    if change.enabled && (project.sandbox_enabled || !project.folder_exists) {
        return Err(LocalError::Conflict(
            "Choose an available project without a sandbox.".into(),
        ));
    }
    let dir = db.data_dir();
    let store = PluginStore::open_default(&dir).map_err(map_plugin_err)?;
    store
        .toggle_project(id, Path::new(&project.folder), change.enabled)
        .map_err(map_plugin_err)?;
    let report = eva_local::plugins_with_vault(&dir, ChainedVault::for_dir(&dir))?;
    find_local_account_in_report(&report, id)
        .ok_or_else(|| LocalError::NotFound("Updated account not found after save.".into()))
}

#[tokio::test]
async fn plugin_project_access_requires_owner_and_changes_only_one_saved_folder() {
    use crate::projects::{add_project_with_sandbox, canonicalize_clean, AddOutcome};
    use serde_json::Value;
    let home = tempfile::tempdir().unwrap();
    let (db, _) = crate::db::EvaDb::open_daemon(&home.path().join("store")).unwrap();
    let add = |name: &str, sandbox| {
        let path = home.path().join(name);
        std::fs::create_dir(&path).unwrap();
        let path = canonicalize_clean(path).unwrap();
        let AddOutcome::Added(project) =
            add_project_with_sandbox(&db, &path, None, sandbox).unwrap()
        else {
            panic!()
        };
        project
    };
    let one = add("first", false);
    let two = add("second", false);
    let sandboxed = add("sandboxed", true);
    let store =
        PluginStore::with_default_catalog(db.data_dir(), eva_plugins::MemoryVault::new()).unwrap();
    let id = store
        .save_unassigned_account("github", "Docs", &Default::default(), &Default::default())
        .unwrap()
        .id;
    let mut cfg = crate::config::EvaConfig::default();
    cfg.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
    let app: axum::Router = super::routes_with_db(cfg.into(), db);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!(
        "http://{}/api/local/plugins/{id}/project",
        listener.local_addr().unwrap()
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let outcome = tokio::task::spawn_blocking(move || {
        let post = |body: Value, owner: bool| {
            let mut req = ureq::post(&base);
            if owner {
                req = req.set("cf-access-authenticated-user-email", "owner@example.com");
            }
            let r = match req.send_json(body) {
                Ok(r) | Err(ureq::Error::Status(_, r)) => r,
                Err(e) => panic!("{e}"),
            };
            (r.status(), r.into_json::<Value>().unwrap())
        };
        let request = |id: &str, on: bool| json!({"project_id":id,"enabled":on});
        assert_eq!(post(request(&one.id, true), false).0, 403);
        assert_eq!(post(json!([one.id, true]), true).0, 400);
        assert_eq!(
            post(
                json!({"project_id":one.id,"enabled":true,"folder":two.folder}),
                true
            )
            .0,
            400
        );
        assert_eq!(post(request(&two.folder, true), true).0, 404);
        assert_eq!(post(request(&sandboxed.id, true), true).0, 409);
        assert_eq!(post(request(&one.id, true), true).0, 200);
        assert_eq!(post(request(&one.id, true), true).0, 409);
        let (status, data) = post(request(&two.id, true), true);
        assert_eq!(status, 200);
        let account = &data["account"];
        assert_eq!(account["enabled_projects"].as_array().unwrap().len(), 2);
        for field in [
            "allowed_tools",
            "omp_chat_tools",
            "pi_chat_tools",
            "codex_chat_tools",
            "claude_chat_tools",
            "enabled_harnesses",
        ] {
            assert_eq!(account[field], json!([]));
        }
        std::fs::remove_dir(&one.folder).unwrap();
        let (status, data) = post(request(&one.id, false), true);
        assert_eq!(status, 200);
        let saved = data["account"]["enabled_projects"].as_array().unwrap();
        assert_eq!(saved.len(), 1);
        assert!(saved[0].as_str().unwrap().ends_with("second"));
        assert_eq!(post(request(&one.id, true), true).0, 409);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&two.folder, &one.folder).unwrap();
            assert_eq!(post(request(&one.id, true), true).0, 409);
        }
    })
    .await;
    server.abort();
    outcome.unwrap();
}
