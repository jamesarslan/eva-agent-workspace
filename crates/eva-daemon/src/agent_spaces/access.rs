//! Permissions for a direct, explicitly routed Native project turn. The
//! browser can ask for less access, never more than the computer and agent grant.
use super::{Preferences, WorkLevel};
use crate::{db::EvaDb, directory::Directory, projects};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Default)]
pub(crate) enum Access {
    #[default]
    Ask,
    Smart,
    Full,
}

impl Access {
    pub(crate) fn parse(text: Option<&str>) -> Self {
        match text {
            Some("smart") => Self::Smart,
            Some("full") => Self::Full,
            _ => Self::Ask,
        }
    }

    pub(crate) fn limited(
        self,
        direct: bool,
        agent: Option<&Preferences>,
        project: &str,
        level: WorkLevel,
    ) -> Self {
        if !direct
            || project.is_empty()
            || level == WorkLevel::Safe
            || agent.is_some_and(|p| p.archived || p.options.ask_changes)
        {
            return Self::Ask;
        }
        match self {
            Self::Full if agent.is_some_and(|p| p.trusted(project, level)) => Self::Full,
            Self::Smart => Self::Smart,
            _ => Self::Ask,
        }
    }
}

const CHANGED: &str =
    "The project, agent or permission level changed. Review access before continuing.";

pub(crate) struct Guard {
    db: EvaDb,
    project: String,
    agent: String,
    access: Access,
    path: PathBuf,
    folder: Directory,
}

impl Guard {
    pub(crate) fn new(
        db: &EvaDb,
        agent: &str,
        project: &str,
        path: &Path,
        access: Access,
    ) -> Result<Self, String> {
        let guard = Self {
            db: db.clone(),
            project: project.to_string(),
            agent: agent.to_string(),
            access,
            path: path.to_owned(),
            folder: Directory::open(path).ok_or(CHANGED)?,
        };
        guard.check()?;
        Ok(guard)
    }

    pub(crate) fn check(&self) -> Result<(), String> {
        let Some(p) = projects::get_project(&self.db, &self.project)? else {
            return Err(CHANGED.into());
        };
        // A stored Windows path may have an extended prefix. The turn
        // always gets the cleaned version, so compare like with like.
        if !p.shown
            || p.sandbox_enabled
            || !projects::is_canonical_folder(Path::new(&p.folder))
            || projects::canonicalize_clean(&p.folder).ok().as_ref() != Some(&self.path)
            || !self.folder.matches(&self.path)
        {
            return Err(CHANGED.into());
        }
        let current = super::load(&self.db, &self.agent)?;
        let level = eva_worklevel::current_level(&self.db.data_dir());
        if self.db.agent.as_ref().map(|p| p.revision) != current.as_ref().map(|p| p.revision)
            || self
                .access
                .limited(self.db.direct_chat, current.as_ref(), &self.project, level)
                != self.access
        {
            return Err(CHANGED.into());
        }
        if self.access == Access::Full && current.is_some_and(|p| !p.options.full) {
            let valid:bool=self.db.open_conn()?.query_row(
                "SELECT EXISTS(SELECT 1 FROM agent_full_folders WHERE dot_id=?1 AND project_id=?2 AND folder=?3 AND identity=?4)",
                rusqlite::params![self.agent,self.project,p.folder,self.folder.key()],|r|r.get(0)
            ).map_err(|_|CHANGED)?;
            if !valid {
                return Err("This folder has changed. Remove its full access in Agents and review it again.".into());
            }
        }
        Ok(())
    }
}

/// Save only newly confirmed folder grants. An unrelated profile edit must
/// never silently renew access for a replacement at a previously trusted path.
pub(super) fn save_folders(
    t: &rusqlite::Transaction<'_>,
    id: &str,
    old: Option<&super::Options>,
    new: &super::Options,
) -> Result<(), String> {
    let active = |p: &String| new.full_projects.contains(p);
    for project in old
        .into_iter()
        .flat_map(|o| o.full_projects.iter())
        .filter(|p| !active(p))
    {
        t.execute(
            "DELETE FROM agent_full_folders WHERE dot_id=?1 AND project_id=?2",
            [id, project.as_str()],
        )
        .map_err(|_| super::STORE)?;
    }
    for project in new
        .full_projects
        .iter()
        .filter(|p| !old.is_some_and(|o| o.full_projects.contains(p)))
    {
        let path: String = t
            .query_row(
                "SELECT folder FROM projects WHERE id=?1 AND shown=1 AND sandbox_enabled=0",
                [project],
                |row| row.get(0),
            )
            .map_err(|_| CHANGED)?;
        let folder = Directory::open(Path::new(&path))
            .ok_or("Open this local project before granting full access.")?;
        if !projects::is_canonical_folder(Path::new(&path)) {
            return Err(CHANGED.into());
        }
        t.execute("INSERT INTO agent_full_folders(dot_id,project_id,folder,identity) VALUES (?1,?2,?3,?4)",
            rusqlite::params![id,project,path,folder.key()]).map_err(|_|super::STORE)?;
    }
    Ok(())
}
