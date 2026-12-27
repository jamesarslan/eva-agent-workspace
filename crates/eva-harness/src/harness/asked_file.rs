//! What a file was when a person was asked about a change to it.
//!
//! A question can stay open for hours. Meanwhile the person, a build or another agent may change
//! the file, and a yes to the old one must not overwrite the newer work.

use std::path::PathBuf;

use serde_json::Value;

use super::repeats::FileFingerprint;
use crate::workspace::Workspace;

pub(super) struct AskedFile {
    /// Where the change would go, with every link followed.
    path: PathBuf,
    folder_is_there: bool,
    file: Option<FileFingerprint>,
}

impl AskedFile {
    /// Look at the file that a call would change. `None` for a path that no file tool accepts.
    pub(super) fn look(workspace: &Workspace, args: &Value) -> Option<Self> {
        let path = workspace.resolve_for_write(args["path"].as_str()?).ok()?;
        let folder_is_there = path.parent().is_some_and(|folder| folder.is_dir());
        Some(Self { folder_is_there, file: FileFingerprint::capture(&path), path })
    }

    /// What to tell the model when the file is no longer the one the person was asked about.
    pub(super) fn changed(asked: Option<&Self>, workspace: &Workspace, args: &Value) -> Option<String> {
        const READ: &str = "Read it again";
        const LOOK: &str = "Look at the folder again";
        let now = Self::look(workspace, args);
        let name = args["path"].as_str().unwrap_or_default().trim();
        let (what, first) = match (asked, now.as_ref()) {
            (None, None) => return None,
            (Some(asked), Some(now)) if asked.path == now.path => match (&asked.file, &now.file) {
                (Some(before), Some(after)) if before.same_text(after) => return None,
                (Some(_), Some(_)) => (format!("{name} changed"), READ),
                (Some(_), None) => (format!("{name} was moved or removed"), LOOK),
                (None, Some(_)) => (format!("{name} was created"), READ),
                (None, None) if asked.folder_is_there && !now.folder_is_there => {
                    (format!("The folder of {name} changed"), LOOK)
                }
                (None, None) => return None,
            },
            _ => (format!("What {name} leads to changed"), LOOK),
        };
        Some(format!(
            "{what} after the user was asked about this step, so nothing was written. {first}, then send the change that fits it now; the user may be asked again."
        ))
    }
}
