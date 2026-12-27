//! Which agents may use one connected app. Only agents with their own list of tools need a
//! choice here: every other agent follows the sharing settings of the app itself.
use super::*;
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Choice {
    account: String,
    agents: BTreeSet<String>,
}

const BUSY: &str = "One of these agents is answering. Wait for it to finish or stop its message first.";

/// Puts `account` on the lists of exactly the agents in `wanted`. Agents without their own list
/// and archived agents stay as they are.
pub(crate) fn choose(db: &EvaDb, account: &str, wanted: &BTreeSet<String>, wait_for_busy: bool) -> Result<(), String> {
    let mut c = db.open_conn()?;
    let t = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|_| STORE)?;
    let ids = {
        let mut q = t.prepare("SELECT dot_id FROM agent_settings").map_err(|_| STORE)?;
        let ids = q.query_map([], |r| r.get::<_, String>(0)).map_err(|_| STORE)?;
        ids.collect::<Result<Vec<_>, _>>().map_err(|_| STORE)?
    };
    for id in ids {
        let Some(mut prefs) = read(&t, &id)? else { continue };
        let on = wanted.contains(&id);
        // Taking an app away also cleans archived agents. Giving one never changes them.
        if on && prefs.archived {
            continue;
        }
        let Some(tools) = &mut prefs.options.tools else { continue };
        if tools.accounts.iter().any(|a| a == account) == on {
            continue;
        }
        let busy = t
            .query_row("SELECT EXISTS(SELECT 1 FROM messages WHERE dot_id=?1 AND turn_outcome='running')", [&id], |r| r.get::<_, bool>(0))
            .map_err(|_| STORE)?;
        if busy && wait_for_busy {
            return Err(BUSY.into());
        }
        tools.accounts.retain(|a| a != account);
        if on {
            tools.accounts.push(account.to_owned());
        }
        if !tools.valid_selection() {
            return Err("This agent already uses as many apps as it can.".into());
        }
        saved::change(&t, &id, &prefs.options)?;
    }
    t.commit().map_err(|_| STORE.to_string())
}

/// A removed app leaves no unknown entry behind in the agents that used it.
pub(crate) fn forget(db: &EvaDb, account: &str) -> Result<(), String> {
    choose(db, account, &BTreeSet::new(), false)
}

pub(crate) async fn set(
    State(st): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    body: Result<Json<Choice>, JsonRejection>,
) -> Response {
    let actor = match crate::check_cf_access(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e.into_response(),
    };
    if !same_desktop(peer, &headers) {
        return (StatusCode::FORBIDDEN, Json(json!({"error":"Open Eva on the computer running it to change what agents may use."}))).into_response();
    }
    let known = |id: &str| {
        eva_plugins::PluginStore::open_default(&st.db.data_dir()).is_ok_and(|store| store.account(id).is_ok())
    };
    let Ok(Json(choice)) = body else {
        return (StatusCode::BAD_REQUEST, Json(json!({"error":"Choose the agents again."}))).into_response();
    };
    if !known(&choice.account) {
        return (StatusCode::BAD_REQUEST, Json(json!({"error":"This app is no longer connected. Refresh the page."}))).into_response();
    }
    match choose(&st.db, &choice.account, &choice.agents, true) {
        Ok(()) => {
            st.db.append_audit(&actor, "choose_app_agents", &format!("account={} agents={}", choice.account, choice.agents.len()));
            Json(json!({"ok":true})).into_response()
        }
        Err(e) => (StatusCode::CONFLICT, Json(json!({"error":e}))).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn an_app_goes_to_chosen_agents_and_leaves_no_trace_when_it_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let agent = |name: &str, tools: Value| {
            apply(&db, serde_json::from_value(json!({"name":name,"read_only":true,"options":{"tools":tools}})).unwrap()).unwrap()
        };
        let own = |app: &str| json!({"accounts":[app],"servers":[],"skills":[]});
        let (first, second, open) = (agent("First", own("0f0e0d0c0b0a0908")), agent("Second", own("d73447d841fbf90a")), agent("Open", Value::Null));
        let apps = |id: &str| load(&db, id).unwrap().unwrap().options.tools.map(|t| t.accounts);

        choose(&db, "d73447d841fbf90a", &BTreeSet::from([first.clone(), open.clone()]), true).unwrap();
        assert_eq!(apps(&first).unwrap(), ["0f0e0d0c0b0a0908", "d73447d841fbf90a"]);
        assert!(apps(&second).unwrap().is_empty());
        assert!(apps(&open).is_none(), "an agent without its own list follows the app's sharing");
        let before = load(&db, &first).unwrap().unwrap().revision;
        forget(&db, "d73447d841fbf90a").unwrap();
        assert_eq!(apps(&first).unwrap(), ["0f0e0d0c0b0a0908"]);
        assert_eq!(load(&db, &first).unwrap().unwrap().revision, before + 1, "an open editor notices the change");
    }
}
