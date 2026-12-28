//! What an app may do: its three groups and their tools, read and changed by the page. Reading
//! starts nothing. It shows the list the app gave last.

use eva_plugins::access::App;
use eva_plugins::known::AccessChange;
use eva_plugins::Program;

use super::*;

pub(super) fn routes() -> Router<LocalState> {
    Router::new()
        .route("/api/local/plugins/enable-native", post(enable_native))
        .route("/api/local/plugins/{account}/tools", get(read))
        .route("/api/local/plugins/{account}/access", post(change))
        .route("/api/local/plugins/{account}/program", post(program))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddNative {
    accounts: BTreeSet<String>,
}

/// The owner selected the connections shown on the Tools page. A new
/// connection, a newly paused account or a narrower agent list must win.
async fn enable_native(State(state): State<LocalState>, headers: HeaderMap, Json(body): Json<AddNative>) -> Response {
    answer(state, headers, move |state, db, actor| {
        let unavailable = || bad("Check Eva’s agent access and refresh Tools.");
        let agent = db.get_dot("eva").map_err(|_| unavailable())?.filter(|a| a.enabled).ok_or_else(unavailable)?;
        let prefs = crate::agent_spaces::load(db, "eva").map_err(|_| unavailable())?;
        let cap = CapabilityLevel::from_str_lossy(&agent.capability);
        let policy = crate::agent_spaces::agent_policy(&state.cfg, "eva", cap, prefs.as_ref());
        let store = PluginStore::open_default(db.data_dir()).map_err(map_plugin_err)?;
        let enabled = store.enable_native(|a| body.accounts.contains(&a.id) && policy.allows_account(&a.id)
            && (a.service != "firecrawl-local" || state.cfg.web.enabled)).map_err(map_plugin_err)?;
        if enabled != 0 {
            db.append_audit(actor, "plugin_enable_native", &format!("enabled={enabled}"));
        }
        state.provider.plugins_changed();
        Ok(json!({"enabled": enabled}))
    }).await
}

/// The account by its id, its name, or its service where that has one account.
fn find<V: eva_plugins::Vault>(store: &PluginStore<V>, account: &str) -> Result<String, eva_local::LocalError> {
    Ok(store.find_account_any(account).map_err(map_plugin_err)?.id)
}

/// The groups, the tools, and which other programs may use the app.
pub(super) fn shown(app: &App) -> Value {
    json!(app.report())
}

async fn read(State(state): State<LocalState>, headers: HeaderMap, AxumPath(account): AxumPath<String>) -> Response {
    answer(state, headers, move |_, db, _| {
        let store = PluginStore::open_default(db.data_dir()).map_err(map_plugin_err)?;
        let account = find(&store, &account)?;
        Ok(shown(&store.app(&account).map_err(map_plugin_err)?))
    }).await
}

async fn change(State(state): State<LocalState>, headers: HeaderMap, AxumPath(account): AxumPath<String>, Json(body): Json<AccessChange>) -> Response {
    answer(state, headers, move |state, db, actor| {
        let store = PluginStore::open_default(db.data_dir()).map_err(map_plugin_err)?;
        let account = find(&store, &account)?;
        let app = store.change_access(&account, &body).map_err(map_plugin_err)?;
        if !body.groups.is_empty() || !body.tools.is_empty() {
            db.append_audit(actor, "plugin_access", &format!("account={account} groups={} tools={}", json!(body.groups), json!(body.tools)));
        }
        state.provider.plugins_changed();
        Ok(shown(&app))
    }).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Other {
    program: Program,
    on: bool,
}

async fn program(State(state): State<LocalState>, headers: HeaderMap, AxumPath(account): AxumPath<String>, Json(body): Json<Other>) -> Response {
    answer(state, headers, move |state, db, actor| {
        let store = PluginStore::open_default(db.data_dir()).map_err(map_plugin_err)?;
        let account = find(&store, &account)?;
        store.set_program(&account, body.program, body.on).map_err(map_plugin_err)?;
        db.append_audit(actor, "plugin_program", &format!("account={account} program={} on={}", body.program.label(), body.on));
        state.provider.plugins_changed();
        Ok(shown(&store.app(&account).map_err(map_plugin_err)?))
    }).await
}

#[cfg(test)]
mod tests {
    use super::super::tests::{fixture, store};
    use super::*;

    #[tokio::test]
    async fn only_the_owner_can_add_the_shown_active_connections_to_native() {
        let mut f = fixture();
        let store = store(&f);
        let add = |name| {
            let saved = store.save_unassigned_account("context7", name, &BTreeMap::new(), &BTreeMap::new()).unwrap();
            store.set_account_engines(&saved.id, false, &[eva_plugins::Harness::Codex].into()).unwrap();
            saved.id
        };
        let (one, paused, later) = (add("One"), add("Paused"), add("Later"));
        let selected = AddNative { accounts: [one.clone(), paused.clone()].into() };
        store.set_paused(&paused, true).unwrap();
        std::sync::Arc::make_mut(&mut f.state.cfg).server.cf_access_allowed_emails = vec!["owner@example.com".into()];
        let denied = enable_native(State(f.state.clone()), HeaderMap::new(), Json(AddNative { accounts: selected.accounts.clone() })).await;
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        assert!(store.account(&one).unwrap().can_add_native());
        let mut headers = HeaderMap::new();
        headers.insert("cf-access-authenticated-user-email", "owner@example.com".parse().unwrap());
        let reply = enable_native(State(f.state), headers, Json(selected)).await;
        assert_eq!(reply.status(), StatusCode::OK);
        let body = axum::body::to_bytes(reply.into_body(), 256).await.unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), json!({"enabled": 1}));
        assert_eq!(store.account(&one).unwrap().enabled.eva, Some(true));
        for other in [paused, later] {
            assert_eq!(store.account(&other).unwrap().enabled.eva, Some(false));
        }
    }
}
