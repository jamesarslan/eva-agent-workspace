//! Save account approval and the two independent Chat selections together.
use super::{
    err, find_local_account_in_report, local_err, map_plugin_err, owner,
    probe_plugin_tools_with_store, LocalState,
};
use axum::extract::{rejection::JsonRejection, Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use eva_plugins::{ChainedVault, PathLookup, PluginStore, ToolSharing};
use serde::{
    de::{value::MapAccessDeserializer, MapAccess, Visitor},
    Deserialize, Deserializer,
};
use serde_json::json;
use std::path::Path;

// Struct deserialization also accepts positional arrays. Require explicit
// scope names and let serde reject duplicated or missing fields.
pub(super) struct Named<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Named<T> {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct Object<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Object<T> {
            type Value = Named<T>;
            fn expecting(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result {
                out.write_str("a permissions object")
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
pub(super) struct Input {
    expected: Named<ToolSharing>,
    next: Named<ToolSharing>,
}

pub(super) async fn save(
    State(state): State<LocalState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Result<Json<Named<Input>>, JsonRejection>,
) -> Response {
    if let Err(e) = owner(&state.cfg, &headers) {
        return e;
    }
    let Ok(Json(Named(input))) = body else {
        return err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Send the previous and new permissions for the account, OMP and Pi.",
        );
    };
    match tokio::task::spawn_blocking(move || {
        state
            .provider
            .set_plugin_sharing(&id, input.expected.0, input.next.0)
    })
    .await
    {
        Ok(Ok(account)) => Json(json!({ "ok": true, "account": account })).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Saving plugin permissions failed.",
        ),
    }
}

pub(super) fn save_in_dir(
    dir: &Path,
    id: &str,
    expected: ToolSharing,
    next: ToolSharing,
) -> Result<eva_local::LocalPluginAccount, eva_local::LocalError> {
    let store = PluginStore::open_default(dir).map_err(map_plugin_err)?;
    store
        .set_tool_sharing(id, expected, next, || {
            let listing = probe_plugin_tools_with_store(&store, id, &PathLookup).ok()?;
            (listing.reachable && listing.account_id == id)
                .then(|| listing.tools.into_iter().map(|t| t.name).collect())
        })
        .map_err(map_plugin_err)?;
    let report = eva_local::plugins_with_vault(dir, ChainedVault::for_dir(dir))?;
    find_local_account_in_report(&report, id).ok_or_else(|| {
        eva_local::LocalError::NotFound("Updated account not found after save.".into())
    })
}

#[tokio::test]
async fn plugin_sharing_batch_route_requires_owner_and_current_permissions() {
    use serde_json::Value;
    let home = tempfile::tempdir().unwrap();
    let store =
        PluginStore::with_default_catalog(home.path(), eva_plugins::MemoryVault::new()).unwrap();
    // A keyless GitHub account cannot contact a server. Revocation still has to work.
    let id = store
        .save_unassigned_account("github", "Docs", &Default::default(), &Default::default())
        .unwrap()
        .id;
    let tool = "get_file_contents";
    store.allow_tool(&id, tool).unwrap();
    store.set_omp_chat_tools(&id, &[tool.into()]).unwrap();
    store.set_pi_chat_tools(&id, &[tool.into()]).unwrap();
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
        let header = "cf-access-authenticated-user-email";
        let owner = "owner@example.com";
        let read = || {
            let r: Value = ureq::get(&base)
                .set(header, owner)
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            let plugin = r["plugins"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["id"] == "github")
                .unwrap();
            plugin["accounts"][0].clone()
        };
        let post = |account: &str, body: Value, authorized: bool| {
            let mut req = ureq::post(&format!("{base}/{account}/sharing"));
            if authorized {
                req = req.set(header, owner);
            }
            let r = match req.send_json(body) {
                Ok(r) | Err(ureq::Error::Status(_, r)) => r,
                Err(e) => panic!("{e}"),
            };
            (r.status(), r.into_json::<Value>().unwrap())
        };
        let full = json!({"allowed_tools":[tool],"omp_chat_tools":[tool],"pi_chat_tools":[tool]});
        let empty = json!({"allowed_tools":[],"omp_chat_tools":[],"pi_chat_tools":[]});
        let revoke = json!({"expected":full,"next":empty});
        assert_eq!(read()["pi_chat_tools"], json!([tool]));
        assert_eq!(post(&id, revoke.clone(), false).0, 403);
        assert_eq!(post("github", revoke.clone(), true).0, 404);
        for bad in [
            json!({"expected":full,"next":{"allowed_tools":[]}}),
            json!({"expected":full,"next":empty,"secrets":{"key":"unexpected-value"}}),
            json!({"expected":full,"next":[[],[],[]]}),
            json!([full, empty]),
        ] {
            let (status, error) = post(&id, bad, true);
            assert_eq!(status, 400);
            assert!(!error.to_string().contains("unexpected-value"));
        }
        let (code, result) = post(&id, revoke.clone(), true);
        assert_eq!(code, 200);
        let account = &result["account"];
        assert_eq!(account["id"], id);
        assert_eq!(account["needs_key"], true);
        assert_eq!(account["allowed_tools"], json!([]));
        assert_eq!(account["omp_chat_tools"], json!([]));
        assert_eq!(account["pi_chat_tools"], json!([]));
        assert_eq!(read()["pi_chat_tools"], json!([]));
        assert_eq!(post(&id, revoke, true).0, 409);
        let (code, error) = post(&id, json!({"expected":empty,"next":full}), true);
        assert_eq!(code, 409);
        assert_eq!(error["code"], "conflict");
        assert!(!error.to_string().contains("token"));
        assert!(store.allowed_tools(&id).unwrap().is_empty());
    })
    .await
    .unwrap();
    server.abort();
}
