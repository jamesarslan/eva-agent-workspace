//! What Eva remembers for the next start: the model of each folder, and how this terminal is. All
//! of it may be missing.

use super::models::Chosen;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// More folders than this are forgotten, the oldest first.
const FOLDERS: usize = 200;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Used {
    #[serde(flatten)]
    pub(crate) chosen: Chosen,
    /// Seconds since 1970.
    pub(crate) at: u64,
}

/// What a terminal answered about itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Looks {
    pub(crate) dark: Option<bool>,
    pub(crate) together: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Last {
    folders: BTreeMap<String, Used>,
    terminals: BTreeMap<String, Looks>,
    commands: Vec<String>,
}

pub(crate) fn file(data: &Path) -> PathBuf {
    data.join("terminal").join("last.json")
}

/// A stable name for a folder that does not tell which one it is.
fn hash_str(text: &str) -> String {
    let sum = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |sum, byte| (sum ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
    format!("{sum:016x}")
}

fn hash(folder: &Path) -> String {
    hash_str(&eva_agent::chats::folder_key(folder))
}

fn hash_raw(folder: &Path) -> String {
    hash_str(&folder.to_string_lossy())
}

/// The name of this terminal program.
fn terminal() -> String {
    let env = |name: &str| std::env::var(name).unwrap_or_default();
    format!("{}/{}", env("TERM_PROGRAM"), env("TERM"))
}

impl Last {
    /// A broken file is the same as none. A bad saved effort is dropped so a folder is not blocked.
    pub(crate) fn of(text: Option<&str>) -> Self {
        Self::of_raw(text).0
    }

    fn of_raw(text: Option<&str>) -> (Self, bool) {
        let mut last: Self = text.and_then(|text| serde_json::from_str(text).ok()).unwrap_or_default();
        let mut cleaned = false;
        for used in last.folders.values_mut() {
            let clean = super::models::clean_effort(&used.chosen.effort);
            if clean != used.chosen.effort {
                used.chosen.effort = clean;
                cleaned = true;
            }
        }
        (last, cleaned)
    }

    /// Nobody ever chose a model or talked here.
    pub(crate) fn is_new(&self) -> bool {
        self.folders.is_empty()
    }

    pub(crate) fn here(&self, folder: &Path) -> Option<&Chosen> {
        self.folders
            .get(&hash(folder))
            .or_else(|| self.folders.get(&hash_raw(folder)))
            .map(|used| &used.chosen)
    }

    /// The models used anywhere, the last one first, each once.
    pub(crate) fn used(&self) -> Vec<&Chosen> {
        let mut used: Vec<&Used> = self.folders.values().collect();
        used.sort_by_key(|used| std::cmp::Reverse(used.at));
        let mut chosen: Vec<&Chosen> = Vec::new();
        for next in used {
            if !chosen.iter().any(|there| there.same(&next.chosen)) {
                chosen.push(&next.chosen);
            }
        }
        chosen
    }

    pub(crate) fn looks(&self) -> Option<Looks> {
        self.terminals.get(&terminal()).copied()
    }

    pub(crate) fn chose(&mut self, folder: &Path, chosen: &Chosen, now: u64) {
        self.folders.insert(hash(folder), Used { chosen: chosen.clone(), at: now });
        while self.folders.len() > FOLDERS {
            let oldest = self.folders.iter().min_by_key(|(_, used)| used.at).map(|(folder, _)| folder.clone());
            let Some(oldest) = oldest else { break };
            self.folders.remove(&oldest);
        }
    }

    pub(crate) fn seen(&mut self, looks: Looks) {
        self.terminals.insert(terminal(), looks);
    }

    pub(crate) fn commands(&self) -> &[String] {
        &self.commands
    }

    pub(crate) fn used_command(&mut self, name: &str) {
        self.commands.retain(|seen| !seen.eq_ignore_ascii_case(name));
        self.commands.insert(0, name.to_string());
        self.commands.truncate(20);
    }
}

/// Change what is kept. Another terminal may have changed it meanwhile, so it is read again. Eva
/// works without it, so a disk that is full is no reason to say something.
pub(crate) fn keep(data: &Path, change: impl FnOnce(&mut Last)) -> Last {
    let file = file(data);
    let (before, cleaned) = Last::of_raw(std::fs::read_to_string(&file).ok().as_deref());
    let mut last = before.clone();
    change(&mut last);
    if cleaned || last != before {
        if let Ok(text) = serde_json::to_string(&last) {
            let _ = std::fs::create_dir_all(data.join("terminal"));
            let _ = crate::lanes_cmd::write_file_atomic(&file, &text);
        }
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(name: &str) -> Chosen {
        Chosen { server: "http://127.0.0.1:8080".into(), model: name.into(), ..Chosen::default() }
    }

    #[test]
    fn a_folder_keeps_its_model_and_the_oldest_folders_go() {
        let data = tempfile::tempdir().unwrap();
        assert!(Last::of(Some("{broken")).is_new());
        for n in 0..FOLDERS as u64 + 3 {
            keep(data.path(), |last| last.chose(Path::new(&format!("/home/user/{n}")), &model(&format!("demo-{}", n % 2)), n));
        }
        let text = std::fs::read_to_string(file(data.path())).unwrap();
        assert!(!text.contains("/home/user"), "{text}");
        let last = Last::of(Some(&text));
        assert_eq!(last.folders.len(), FOLDERS);
        assert!(last.here(Path::new("/home/user/2")).is_none());
        assert_eq!(last.here(Path::new("/home/user/3")).unwrap().model, "demo-1");
        assert_eq!(last.used().iter().map(|used| used.model.as_str()).collect::<Vec<_>>(), ["demo-0", "demo-1"]);
    }

    #[test]
    fn a_bad_saved_effort_is_dropped_on_read_and_healed_on_write() {
        let data = tempfile::tempdir().unwrap();
        let folder = Path::new("/home/user/demo-repo");
        let bad = Chosen { effort: "banana".into(), ..model("demo-1") };
        let mut broken = Last::default();
        broken.chose(folder, &bad, 10);
        std::fs::create_dir_all(data.path().join("terminal")).unwrap();
        std::fs::write(file(data.path()), serde_json::to_string(&broken).unwrap()).unwrap();

        let loaded = Last::of(std::fs::read_to_string(file(data.path())).ok().as_deref());
        assert_eq!(loaded.here(folder).unwrap().effort, "");
        let good = Last::of(Some(&serde_json::to_string(&{
            let mut l = Last::default();
            l.chose(folder, &Chosen { effort: "HIGH".into(), ..model("demo-1") }, 10);
            l
        }).unwrap()));
        assert_eq!(good.here(folder).unwrap().effort, "high");

        let clean = Chosen { effort: String::new(), ..model("demo-1") };
        keep(data.path(), |last| last.chose(folder, &clean, 10));
        let healed = std::fs::read_to_string(file(data.path())).unwrap();
        assert!(!healed.contains("banana"), "{healed}");
    }

    #[test]
    fn unc_and_share_spellings_share_the_last_used_model() {
        let mut last = Last::default();
        let chosen = model("demo-30b");
        last.chose(Path::new(r"\\?\UNC\SERVER\share\demo-repo"), &chosen, 42);
        assert_eq!(
            last.here(Path::new(r"\\server\share\demo-repo")).map(|c| c.model.as_str()),
            Some("demo-30b")
        );
        assert_eq!(
            last.here(Path::new(r"\\?\UNC\SERVER\share\demo-repo\")).map(|c| c.model.as_str()),
            Some("demo-30b")
        );
    }
}
