//! The sandbox and the access mode that a new Work session cannot leave behind. A folder brings
//! those of the project it belongs to, and a conversation those of the Work session it was in. Every
//! caller of `create_session` passes here, so none of them has to know this.
use super::{db_get_profile, TrustMode};
use crate::db::EvaDb;
use crate::projects;
use rusqlite::{Connection, OptionalExtension};
use std::path::Path;

#[cfg(test)]
mod tests;

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Bounds {
    pub(super) sandbox: bool,
    /// The access that the project of the folder starts with.
    pub(super) usual: Option<TrustMode>,
    /// The access of the earlier session. The new one may ask more often, and never less.
    pub(super) earlier: Option<TrustMode>,
}

impl Bounds {
    /// `folder` is the one that the request names. A project that it names instead has its own
    /// settings.
    pub(super) fn of(db: &EvaDb, folder: Option<&Path>, conversation: Option<&str>) -> Result<Self, String> {
        let around = folder.map_or_else(|| Ok(Vec::new()), |folder| projects::projects_around(db, folder))?;
        let usual = match around.first() {
            Some(project) => db_get_profile(db, &project.id)?.and_then(|saved| TrustMode::parse(&saved.trust_mode).ok()),
            None => None,
        };
        let earlier = earlier(&db.open_conn()?, conversation.unwrap_or_default().trim()).map_err(|e| e.to_string())?;
        Ok(Self {
            sandbox: around.iter().any(|project| project.sandbox_enabled) || earlier.as_ref().is_some_and(|(sandbox, _)| *sandbox),
            usual,
            earlier: earlier.map(|(_, access)| access),
        })
    }
}

/// The sandbox and the access of the last Work session with this conversation, also when it ended.
fn earlier(conn: &Connection, conversation: &str) -> rusqlite::Result<Option<(bool, TrustMode)>> {
    let sql = "SELECT sandbox_enabled, trust_mode FROM work_sessions WHERE harness_session_id=?1 AND ?1<>'' ORDER BY updated_at DESC, rowid DESC LIMIT 1";
    // An access that this Eva does not know is the one that asks most.
    let read = |r: &rusqlite::Row<'_>| Ok((r.get(0)?, TrustMode::parse(&r.get::<_, String>(1)?)
        .unwrap_or(TrustMode::Strict).min(TrustMode::ExperiencedEngineer)));
    conn.query_row(sql, [conversation], read).optional()
}
