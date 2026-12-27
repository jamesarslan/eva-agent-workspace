//! What a file was when the model last read or wrote it, so that a new text for the whole file does
//! not take away what somebody else put there since. The session remembers it: between two messages
//! the person has the most time to work in the same files.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::repeats::fnv1a_64;
use crate::session::Session;
use crate::stamp::Stamp;
use crate::workspace::Workspace;
use crate::HarnessError;

/// For a model that wrote over a file without having read it.
pub(super) const WAS_THERE: &str = "A file with other text was there already, and this took its place.";

/// A larger file is not remembered.
const LARGEST: u64 = 8 * 1024 * 1024;

/// The length and a checksum of what a file holds.
fn sum(path: &Path) -> Option<String> {
    let about = std::fs::metadata(path).ok()?;
    if !about.is_file() || about.len() > LARGEST {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    Some(format!("{:x}-{:016x}", bytes.len(), fnv1a_64(&bytes)))
}

/// The sums of one turn. A file with the same stamp as before is not read again: a model that has
/// read many files would else wait for all of them at each command.
#[derive(Default)]
pub(super) struct Sums(HashMap<PathBuf, (Stamp, String)>);

impl Sums {
    fn of(&mut self, path: &Path) -> Option<String> {
        let stamp = std::fs::metadata(path).ok().as_ref().and_then(Stamp::of);
        if let Some((_, sum)) = self.0.get(path).filter(|(then, _)| Some(then) == stamp.as_ref()) {
            return Some(sum.clone());
        }
        let sum = sum(path);
        match stamp.zip(sum.clone()) {
            Some(known) => self.0.insert(path.into(), known),
            None => self.0.remove(path),
        };
        sum
    }
}

/// Why a call of `write_file` may not run: the file is not the one that the model knows. Another
/// edit is not in question, because it only fits where its old text still stands. The file is read
/// for it each time.
pub(super) fn changed_since(session: &Session, workspace: &Workspace, tool: &str, args: &Value) -> Option<String> {
    let name = args["path"].as_str().filter(|_| tool == "write_file")?;
    let path = workspace.resolve_for_write(name).ok()?;
    let known = session.file_seen(&path)?;
    let now = sum(&path)?;
    (now != known).then(|| {
        let name = name.trim();
        format!(
            "{name} changed after you last read or wrote it, so nothing was written: someone else may be working in it. Read it again, and keep what is new there."
        )
    })
}

/// The files that a step can change, as they are before it.
pub(super) struct Before {
    /// The file that a file tool names.
    file: Option<(PathBuf, Option<String>)>,
    /// What the model knows of a file and is still true. A command may change it for the model.
    known: Vec<PathBuf>,
}

impl Before {
    pub(super) fn look(sums: &mut Sums, session: &Session, workspace: &Workspace, tool: &str, args: &Value) -> Self {
        let named = |sums: &mut Sums| {
            let path = workspace.resolve_for_write(args["path"].as_str()?).ok()?;
            let sum = sums.of(&path);
            Some((path, sum))
        };
        let same = |(path, known): (&PathBuf, &String)| (sums.of(path).as_ref() == Some(known)).then(|| path.clone());
        match tool {
            "read_file" | "write_file" | "edit_file" => Self { file: named(sums), known: Vec::new() },
            "run_command" => Self { file: None, known: session.files_seen().filter_map(same).collect() },
            _ => Self { file: None, known: Vec::new() },
        }
    }

    /// Remember what the model knows now. `true` when it wrote over a file that it had never read.
    pub(super) fn after(self, sums: &mut Sums, session: &mut Session, tool: &str, worked: bool) -> Result<bool, HarnessError> {
        for path in self.known {
            remember(sums, session, path)?;
        }
        let Some((path, before)) = self.file.filter(|_| worked) else { return Ok(false) };
        let known = session.file_seen(&path);
        let was_unknown = known.is_none() && before.as_deref().is_some_and(|before| !before.starts_with("0-"));
        // After an edit the model knows no more of the rest of the file than before it.
        if tool != "edit_file" || known.is_some() && known == before.as_deref() {
            remember(sums, session, path)?;
        }
        Ok(tool == "write_file" && was_unknown)
    }
}

fn remember(sums: &mut Sums, session: &mut Session, path: PathBuf) -> Result<(), HarnessError> {
    match sums.of(&path) {
        Some(now) if session.file_seen(&path) != Some(&now) => session.saw_file(path, now),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_read_again_only_after_a_change() {
        let file = std::env::temp_dir().join(format!("eva-sums-{}", std::process::id()));
        std::fs::write(&file, "one").unwrap();
        let mut sums = Sums::default();
        assert_eq!(sums.of(&file), sum(&file));
        assert!(sums.0.is_empty(), "it changed a moment ago, so nothing is known for sure");
        std::thread::sleep(std::time::Duration::from_millis(2_100));
        assert_eq!(sums.of(&file), sum(&file));
        assert_eq!(sums.0.len(), usize::from(cfg!(unix)));
        if let Some(known) = sums.0.get_mut(&file) {
            known.1 = "as before".into();
            assert_eq!(sums.of(&file).as_deref(), Some("as before"), "it was not read");
        }
        std::fs::write(&file, "two").unwrap();
        assert_eq!(sums.of(&file), sum(&file));
        std::fs::remove_file(&file).unwrap();
        assert_eq!(sums.of(&file), None);
    }
}
