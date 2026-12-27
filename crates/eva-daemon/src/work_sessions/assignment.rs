//! A reviewed Work brief can use a named agent's instructions. Native can
//! also read its permitted skills. Private notes, access and credentials
//! stay separate. External agents need an explicit role selection.
//! The launch ticket belongs to one job and survives browser reconnects.
use super::*;
use crate::{agent_spaces, policy::CapabilityLevel};

const INVALID: &str = "Review this job’s project, model, agent and access before starting.";
const CHANGED: &str = "This agent changed or is unavailable. Choose it again in a new Work plan.";
const STORE: &str =
    "Could not verify the Work assignment. Check the session list before trying again.";

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Assignment {
    pub ticket: String,
    #[serde(default)]
    pub agent_id: String,
    #[serde(default)]
    pub revision: i64,
}

/// Native turns and the review of those turns share the same agent.
pub(super) fn agent(assignment: Option<&Assignment>) -> &str {
    assignment.map(|a| a.agent_id.as_str()).filter(|id| !id.is_empty()).unwrap_or("eva")
}

pub(super) fn schema(conn: &rusqlite::Connection) -> Result<(), String> {
    for (name, def) in [
        ("launch_ticket", "TEXT NOT NULL DEFAULT ''"),
        ("assigned_agent", "TEXT NOT NULL DEFAULT ''"),
        ("assigned_revision", "INTEGER NOT NULL DEFAULT 0"),
        ("assigned_name", "TEXT NOT NULL DEFAULT ''"),
    ] {
        if conn
            .prepare(&format!("SELECT {name} FROM work_sessions LIMIT 0"))
            .is_err()
        {
            conn.execute(
                &format!("ALTER TABLE work_sessions ADD COLUMN {name} {def}"),
                [],
            )
            .map_err(|e| format!("Could not store Work assignments: {e}"))?;
        }
    }
    conn.execute("CREATE UNIQUE INDEX IF NOT EXISTS work_ticket ON work_sessions(launch_ticket) WHERE launch_ticket!=''",[])
       .map(|_|()).map_err(|e|format!("Could not index Work assignments: {e}"))
}

pub(super) fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Option<Assignment>> {
    let ticket: String = row.get(23)?;
    if ticket.is_empty() {
        return Ok(None);
    }
    Ok(Some(Assignment {
        ticket,
        agent_id: row.get(24)?,
        revision: row.get(25)?,
    }))
}

impl Assignment {
    fn valid(&self) -> bool {
        self.ticket.len() == 34
            && self
                .ticket
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            && self.agent_id.len() <= 128
            && self.revision >= 0
            && (!self.agent_id.is_empty() || self.revision == 0)
    }

    pub(crate) fn previous(
        &self,
        manager: &WorkSessionManager,
    ) -> Result<Option<WorkSession>, WorkSessionError> {
        if !self.valid() {
            return Err(WorkSessionError::bad_request("bad_assignment", INVALID));
        }
        let conn = manager.db.open_conn().map_err(WorkSessionError::Internal)?;
        let result = conn.query_row(
            "SELECT id FROM work_sessions WHERE launch_ticket=?1",
            [&self.ticket],
            |r| r.get::<_, String>(0),
        );
        match result {
            Ok(id) => manager.get_session(&id).map(Some),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(_) => Err(WorkSessionError::Internal(STORE.into())),
        }
    }

    // Only named profiles saved in Agents can populate the role. The API
    // accepts an ID and revision, never arbitrary system messages.
    pub(super) fn role(&self, db: &EvaDb) -> Result<Option<Role>, String> {
        if self.agent_id.is_empty() {
            return Ok(None);
        }
        let c = db.open_conn().map_err(|_| STORE)?;
        let dot = c
            .query_row(
                "SELECT name,role,capability,instructions FROM dots WHERE id=?1 AND enabled=1",
                [&self.agent_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                },
            )
            .map_err(|_| CHANGED)?;
        let prefs = agent_spaces::read(&c, &self.agent_id)?
            .filter(|p| !p.archived && p.revision == self.revision)
            .ok_or(CHANGED)?;
        let cap = CapabilityLevel::from_str_lossy(&dot.2);
        let role = match cap {
            CapabilityLevel::Orchestrator => eva_turns::ToolRole::FullAccess,
            CapabilityLevel::WorktreeWrite => eva_turns::ToolRole::WorkspaceWrite,
            _ => eva_turns::ToolRole::ReadOnly,
        };
        let prompt = prefs.prompt(&format!(
            "Assigned agent: {}\nSpecialty: {}\n{}",
            dot.0, dot.1, dot.3
        ));
        if db.secrets_vault.unsafe_for_memory(&prompt) {
            return Err("Review the assigned agent’s instructions for private values.".into());
        }
        Ok(Some(Role {
            prefs,
            role,
            cap,
            prompt,
        }))
    }

    pub(super) fn review(
        &self,
        cfg: &crate::config::EvaConfig,
        db: &EvaDb,
        req: &CreateWorkSessionRequest,
        project: Option<&Project>,
        trust: TrustMode,
    ) -> Result<(), WorkSessionError> {
        if !self.valid()
            || !req.session_only
            || req.cwd.is_some()
            || req.resume_session_id.is_some()
            || !project.is_some_and(|p| p.shown && req.project_id.as_ref() == Some(&p.id))
            || req.harness.is_none()
            || req.trust_mode.is_none()
            || req.preset.is_none()
            || req.model_connection.is_none()
            || req.worktree != Some(false)
            || req.advisor != Some(false)
            || trust == TrustMode::Turbo
            || req
                .prompt
                .as_deref()
                .is_none_or(|t| t.trim().is_empty() || t.trim_start().starts_with(['/', '!']))
            || req.omp_role
                && (self.agent_id.is_empty()
                    || req.native_tools
                    || req.harness.as_deref() != Some("omp"))
            || !self.agent_id.is_empty()
                && !req.omp_role
                && (!req.native_tools || req.harness.as_deref() != Some("eva"))
        {
            return Err(WorkSessionError::bad_request("bad_assignment", INVALID));
        }
        let role = self
            .role(db)
            .map_err(|m| WorkSessionError::conflict("assignment_changed", m))?;
        if let Some(spec) = role.as_ref().filter(|_| req.omp_role) {
            // OMP has its own file/command tools. A read-only or
            // file-only profile must never become a command runner.
            if !spec.prefs.custom || spec.cap != CapabilityLevel::Orchestrator {
                return Err(WorkSessionError::bad_request(
                    "restricted_role",
                    "Use Eva Native for this role. OMP requires a custom agent with project tools.",
                ));
            }
            let policy =
                agent_spaces::plugin_policy(cfg, &self.agent_id, spec.cap, Some(&spec.prefs), &db.data_dir(), None);
            if req
                .omp_plugins
                .iter()
                .any(|choice| !policy.allows_account(&choice.account_id))
            {
                return Err(WorkSessionError::bad_request(
                    "role_plugins",
                    "Choose only apps available to this agent and project.",
                ));
            }
        }
        if role.is_some_and(|r| r.prefs.options.ask_changes)
            && matches!(trust, TrustMode::Edits | TrustMode::ExperiencedEngineer)
        {
            return Err(WorkSessionError::bad_request(
                "agent_asks",
                "This agent asks before changes. Choose Ask before starting.",
            ));
        }
        Ok(())
    }
}

pub(super) struct Role {
    pub prefs: agent_spaces::Preferences,
    pub role: eva_turns::ToolRole,
    pub cap: CapabilityLevel,
    pub prompt: String,
}

pub(super) fn named_omp(live: &LiveWorkSession) -> bool {
    live.harness == HarnessKind::Omp
        && live
            .assignment
            .as_ref()
            .is_some_and(|a| !a.agent_id.is_empty())
}

pub(super) fn check_omp(live: &LiveWorkSession) -> Result<(), String> {
    if named_omp(live) {
        check(live)?;
        native::check_assignment_folder(live)?;
    }
    Ok(())
}

// The role goes in the prompt body. Never use process arguments or
// environment variables for instructions. The ordinary Work transcript
// records the user's task and a snapshot of the specialist's public name.
pub(super) fn for_delivery(live: &LiveWorkSession) -> Result<Option<Role>, WorkSessionError> {
    let checked = || -> Result<Option<Role>, String> {
        check_omp(live)?;
        if let Some(a) = &live.assignment {
            a.role(&live.db)
        } else {
            Ok(None)
        }
    };
    checked().map_err(|why| WorkSessionError::conflict("assignment_changed", why))
}

pub(super) fn prompt(live: &LiveWorkSession, role: Option<&Role>, message: &str) -> Option<String> {
    let instructions = role.filter(|_| named_omp(live)).map(|r| r.prompt.as_str());
    let notes = if role.is_none_or(|r| r.prefs.options.shared_memory) {
        live.db.render_scoped_for_request(Some(&live.cwd), message)
    } else {
        None
    };
    if instructions.is_none() && notes.is_none() {
        return None;
    }
    let mut parts = Vec::new();
    if let Some(text) = instructions {
        parts.push(text);
    }
    if let Some(text) = &notes {
        parts.push(text);
    }
    parts.push(message);
    Some(parts.join("\n\n"))
}

pub(super) fn check(live: &LiveWorkSession) -> Result<(), String> {
    if let Some(a) = live.assignment.as_ref().filter(|a| !a.agent_id.is_empty()) {
        let c = live.db.open_conn().map_err(|_| STORE)?;
        let valid = c
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM agent_settings s JOIN dots d ON d.id=s.dot_id
             WHERE s.dot_id=?1 AND s.revision=?2 AND s.archived=0 AND d.enabled=1)",
                params![a.agent_id, a.revision],
                |r| r.get::<_, bool>(0),
            )
            .map_err(|_| STORE)?;
        if !valid {
            return Err(CHANGED.into());
        }
    }
    Ok(())
}
