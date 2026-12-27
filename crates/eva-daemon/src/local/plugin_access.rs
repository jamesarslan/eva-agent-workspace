//! What an app may do: its three groups and their tools, read and changed by the page. Reading
//! starts nothing. It shows the list the app gave last.

use eva_plugins::access::App;
use eva_plugins::known::AccessChange;
use eva_plugins::Program;

use super::*;

pub(super) fn routes() -> Router<LocalState> {
    Router::new()
        .route("/api/local/plugins/{account}/tools", get(read))
        .route("/api/local/plugins/{account}/access", post(change))
        .route("/api/local/plugins/{account}/program", post(program))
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
