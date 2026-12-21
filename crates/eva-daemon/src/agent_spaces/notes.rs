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
    let Some(approved) = db.agent.as_ref().filter(|_| db.direct_chat) else {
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

pub(crate) async fn inspect(
    State(st): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Response {
    let actor = match crate::check_cf_access(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e.into_response(),
    };
    if !same_desktop(peer, &headers) || !crate::memory::memory_owner(&st.cfg, &actor) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error":"Open memory on the computer running Eva."})),
        )
            .into_response();
    }
    let read = || -> Result<_, String> {
        let mut c = st.db.open_conn()?;
        let t = c.transaction().map_err(|_| STORE)?;
        let revision = super::read(&t, &id)?.map_or(0, |p| p.revision);
        let book = Notebook::read(&t, &id)?;
        Ok(json!({"revision":revision,"memory":book}))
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
