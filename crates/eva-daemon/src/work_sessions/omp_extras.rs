//! What a person added to an OMP session: plugin tools and skills. Eva keeps the choice with the
//! session, so a resumed session gets them again after a new access check.
use super::omp_plugins::Choice;
use super::*;

const UNREADABLE: &str = "Eva could not read the plugin tools and skills of this session.";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Extras {
    /// Plugin tools that OMP has beside its own tools.
    pub(super) tools: Vec<Choice>,
    /// The model that was reviewed together with the tools.
    pub(super) tool_model: String,
    pub(super) skills: Vec<String>,
    /// The OMP session this one copies when it starts for the first time.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(super) copy_of: String,
}

pub(super) fn schema(conn: &Connection) -> Result<(), String> {
    if conn.prepare("SELECT omp_extras FROM work_sessions LIMIT 0").is_err() {
        conn.execute("ALTER TABLE work_sessions ADD COLUMN omp_extras TEXT NOT NULL DEFAULT ''", [])
            .map_err(|e| format!("Could not add the session's OMP tools and skills: {e}"))?;
    }
    Ok(())
}

impl Extras {
    pub(super) fn requested(req: &CreateWorkSessionRequest) -> Self {
        let full = req.omp_tools == omp_plugins::Reach::Full;
        Self {
            tools: if full { req.omp_plugins.clone() } else { Vec::new() },
            tool_model: req.omp_tool_model.clone().filter(|_| full).unwrap_or_default(),
            skills: req.omp_skills.clone(),
            copy_of: String::new(),
        }
    }

    fn is_empty(&self) -> bool {
        self.tools.is_empty() && self.skills.is_empty() && self.copy_of.is_empty()
    }

    pub(super) fn save(&self, db: &EvaDb, id: &str) -> Result<(), String> {
        let text = if self.is_empty() {
            String::new()
        } else {
            serde_json::to_string(self).map_err(|e| e.to_string())?
        };
        db.open_conn()?
            .execute("UPDATE work_sessions SET omp_extras = ?1 WHERE id = ?2", params![text, id])
            .map(|_| ())
            .map_err(|e| format!("Could not save the session's OMP tools and skills: {e}"))
    }

    pub(super) fn load(db: &EvaDb, id: &str) -> Result<Self, String> {
        let text: String = db
            .open_conn()?
            .query_row("SELECT omp_extras FROM work_sessions WHERE id = ?1", params![id], |r| r.get(0))
            .map_err(|_| UNREADABLE)?;
        if text.is_empty() {
            return Ok(Self::default());
        }
        serde_json::from_str(&text).map_err(|_| UNREADABLE.into())
    }
}
