//! Another key for an app that is connected already, for example after the app refused the old one.
//! Who may use the app stays as it is.

use super::*;

pub(super) fn routes() -> Router<LocalState> {
    Router::new().route("/api/local/plugins/{account}/key", get(asks).post(change))
}

/// The private fields to fill in. An app with a sign-in in the browser has none.
pub(super) fn wanted<V: Vault>(store: &PluginStore<V>, account: &str) -> Outcome {
    let saved = store.account(account).map_err(map_plugin_err)?;
    let entry = saved.entry(store.catalog()).ok_or_else(|| bad("Eva no longer knows this app. Remove it in Plugins and connect it again."))?;
    let fields: Vec<Value> = entry.fields.iter().filter(|f| f.secret && !saved.signed_in)
        .map(|f| json!({"slot": f.slot, "label": f.label, "required": f.required, "help": f.help})).collect();
    Ok(json!({"label": saved.label, "signed_in": saved.signed_in, "fields": fields, "docs_url": entry.docs_url}))
}

pub(super) fn put<V: Vault>(store: &PluginStore<V>, account: &str, secrets: &BTreeMap<String, String>, programs: &dyn ProgramLookup) -> Outcome {
    let saved = store.account(account).map_err(map_plugin_err)?;
    if saved.signed_in || !secrets.values().any(|key| !key.trim().is_empty()) {
        return Err(bad("Paste the new key first."));
    }
    store.save_account(&saved.service, &saved.label, &saved.fields, secrets, Some(&saved.id), &[]).map_err(map_plugin_err)?;
    // Some servers look at the key only when a tool runs, so an answer here is not proof of it.
    Ok(match store.check_connection(&saved.id, programs) {
        Ok(_) => json!({"ok": true, "label": saved.label}),
        Err(trouble) => json!({"ok": false, "label": saved.label, "problem": trouble.text(true)}),
    })
}

async fn asks(State(state): State<LocalState>, headers: HeaderMap, AxumPath(account): AxumPath<String>) -> Response {
    answer(state, headers, move |_, db, _| wanted(&PluginStore::open_default(db.data_dir()).map_err(map_plugin_err)?, &account)).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Keys {
    /// Go to the system credential vault. Nothing sends them back.
    secrets: BTreeMap<String, String>,
}

async fn change(State(state): State<LocalState>, headers: HeaderMap, AxumPath(account): AxumPath<String>, Json(body): Json<Keys>) -> Response {
    answer(state, headers, move |state, db, actor| {
        let store = PluginStore::open_default(db.data_dir()).map_err(map_plugin_err)?;
        let mut done = put(&store, &account, &body.secrets, &PathLookup)?;
        // A server may repeat what it was given.
        if let Some(problem) = done["problem"].as_str() {
            let clean = body.secrets.values().filter(|key| !key.is_empty()).fold(problem.to_string(), |text, key| text.replace(key.as_str(), "(your key)"));
            done["problem"] = json!(clean);
        }
        db.append_audit(actor, "plugin_key", &format!("account={account}"));
        state.provider.plugins_changed();
        Ok(done)
    }).await
}
