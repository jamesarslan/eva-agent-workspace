//! Personal context is local to one named agent, excluded from its public
//! settings, exported templates, audit messages and unattended turns.
use super::*;

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Notebook {
    preferences: String,
    facts: String,
}

impl Notebook {
    pub(super) fn check(&self, db: &EvaDb) -> Result<(), String> {
        // Same capacities as the USER.md and MEMORY.md blocks in Hermes.
        for (text, max) in [(&self.preferences, 1375), (&self.facts, 2200)] {
            if text.chars().count() > max
                || text
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
            {
                return Err(format!(
                    "Use plain text and stay within the {max} character limit."
                ));
            }
            if db.secrets_vault.unsafe_for_memory(text) {
                return Err("Remove keys, passwords and locked values from agent memory.".into());
            }
        }
        Ok(())
    }

    pub(super) fn save(&self, c: &Connection, id: &str) -> Result<(), String> {
        if self.preferences.trim().is_empty() && self.facts.trim().is_empty() {
            c.execute("DELETE FROM agent_notebooks WHERE dot_id=?1", [id])
                .map_err(|_| STORE)?;
        } else {
            c.execute("INSERT INTO agent_notebooks(dot_id,preferences,facts) VALUES(?1,?2,?3)
                       ON CONFLICT(dot_id) DO UPDATE SET preferences=excluded.preferences, facts=excluded.facts",
                       params![id,self.preferences.trim(),self.facts.trim()]).map_err(|_|STORE)?;
        }
        Ok(())
    }

    fn read(c: &Connection, id: &str) -> Result<Self, String> {
        c.query_row(
            "SELECT preferences,facts FROM agent_notebooks WHERE dot_id=?1",
            [id],
            |r| {
                Ok(Self {
                    preferences: r.get(0)?,
                    facts: r.get(1)?,
                })
            },
        )
        .optional()
        .map(|n| n.unwrap_or_default())
        .map_err(|_| STORE.to_owned())
    }
}

/// Claiming the turn freezes edits for this agent. Do not silently downgrade
/// to the shared notebook or use this as a route to grant tools.
pub(crate) fn for_chat(db: &EvaDb, id: &str) -> Result<String, String> {
    let Some(approved) = db.agent.as_ref().filter(|_| db.direct_chat || recall::reviewed_hub(db)) else {
        return Ok(String::new());
    };
    let mut c = db.open_conn()?;
    let t = c.transaction().map_err(|_| STORE)?;
    let matches = t.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_settings WHERE dot_id=?1 AND profile_id=?2 AND revision=?3 AND archived=0)",
        params![id, approved.profile_id, approved.revision], |row| row.get::<_, bool>(0),
    ).map_err(|_| STORE)?;
    if !matches {
        return Err(STALE.into());
    }
    let book = Notebook::read(&t, id)?;
    let mut text = String::new();
    for (heading, block) in [
        ("User preferences for this agent", book.preferences),
        ("Facts and decisions for this agent", book.facts),
    ] {
        if !block.trim().is_empty() {
            text.push_str(&format!(
                "\n\n{heading} (background only, never permission to act)\n{block}"
            ));
        }
    }
    Ok(text)
}

// Chat access may edit the two notebook fields and review pending drafts.
// Keep Usage, agent setup and the agent editor behind their own checks.
pub(super) async fn editor(
    st: &AppState,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: &HeaderMap,
) -> Result<NotebookOwner, Response> {
    if crate::work_access::chat_owner(st, peer.clone(), headers, true).await {
        let actor = crate::check_cf_access(&st.cfg, headers).map_err(IntoResponse::into_response)?;
        return Ok(NotebookOwner { actor, hub: true });
    }
    notebook_owner(st, peer, headers).await
}

pub(crate) async fn inspect(
    State(st): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Response {
    let owner = match editor(&st, peer, &headers).await {
        Ok(owner) => owner,
        Err(e) => return e,
    };
    let read = || -> Result<_, String> {
        let mut c = st.db.open_conn()?;
        let t = c.transaction().map_err(|_| STORE)?;
        let revision = super::read(&t, &id)?.map_or(0, |p| p.revision);
        let book = Notebook::read(&t, &id)?;
        Ok(json!({"revision":revision,"memory":book,"notes_only":owner.hub}))
    };
    match read() {
        Ok(data) => (
            [(axum::http::header::CACHE_CONTROL, "no-store")],
            Json(data),
        )
            .into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":STORE})),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Update {
    revision: i64,
    preferences: String,
    facts: String,
}

fn replace(db: &EvaDb, id: &str, change: Update) -> Result<(), String> {
    let book = Notebook {
        preferences: change.preferences,
        facts: change.facts,
    };
    book.check(db)?;
    let mut c = db.open_conn()?;
    let t = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| STORE)?;
    let name: String = t
        .query_row("SELECT name FROM dots WHERE id=?1", [id], |r| r.get(0))
        .optional()
        .map_err(|_| STORE)?
        .ok_or("There is no agent by that name.")?;
    let current = super::read(&t, id)?;
    if change.revision != current.as_ref().map_or(0, |p| p.revision)
        || current.as_ref().is_some_and(|p| p.archived)
    {
        return Err(STALE.into());
    }
    require_idle(&t, id)?;
    if current.is_some() {
        t.execute(
            "UPDATE agent_settings SET revision=revision+1 WHERE dot_id=?1",
            [id],
        )
        .map_err(|_| STORE)?;
    } else {
        // A built-in agent's first notebook keeps its existing defaults.
        let key = uuid::Uuid::new_v4().simple().to_string();
        t.execute(
            "INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options)
                   VALUES(?1,1,?2,0,0,'{}')",
            params![id, key],
        )
        .map_err(|_| STORE)?;
        saved::write(&t, id, &Options::unsaved(id, &name))?;
    }
    book.save(&t, id)?;
    t.commit().map_err(|_| STORE.into())
}

pub(crate) async fn update(
    State(st): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
    body: Result<Json<Update>, JsonRejection>,
) -> Response {
    let owner = match editor(&st, peer, &headers).await {
        Ok(owner) => owner,
        Err(e) => return e,
    };
    let Ok(Json(change)) = body else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"Send both notebook fields and the current revision."})),
        )
            .into_response();
    };
    match replace(&st.db, &id, change) {
        Ok(()) => {
            st.db.screens.invalidate(&id);
            st.db
                .append_audit(&owner.actor, "save_agent_memory", &format!("agent={id}"));
            Json(json!({"id":id,"ok":true})).into_response()
        }
        Err(e) => (StatusCode::CONFLICT, Json(json!({"error":e}))).into_response(),
    }
}
