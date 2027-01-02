//! Native model choices shared by the folder runner and the service.
//! Only the owner's Eva data directory supplies these names. Open a fresh
//! snapshot per turn, then bind its worker to the exact answering lane.
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::Path;

pub const WORKER_GUIDANCE: &str = "\nFor independent investigations that benefit from separate context, use the task tool to assign focused read-only work in one batch. Handle simple or sequential work yourself. You own all edits. Check the evidence and verify the combined result.";
const FILE: &str = "native-presets.json";
const INVALID: &str = "Check native-presets.json in Eva’s data folder. Each preset needs a unique name and a primary model.";
const SAVE: &str = "Could not save Native presets in Eva’s data folder.";
const MISSING: &str = "No Native preset has that name. Run eva native list to see the choices.";
pub const STALE: &str =
    "Native presets changed. Reload the list and review the models before trying again.";

/// Only file lanes understood by both clients can participate. Pass presence
/// flags, never the values or locations of credentials.
pub fn eligible(id: &str, kind: &str, model: &str, key_sources: usize, credentials_file: bool) -> bool {
    !id.is_empty()
        && id.trim() == id
        && !model.trim().is_empty()
        && match kind {
            "openai" => !credentials_file && key_sources <= 1,
            "vertex" => key_sources + usize::from(credentials_file) <= 1,
            // Only the Native Codex adapter, with the program's own sign-in.
            "codex" => !credentials_file && key_sources == 0,
            _ => false,
        }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    pub name: String,
    pub primary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub routes: std::collections::BTreeMap<String, String>,
}

pub const ROLES: &[&str] = &["planner", "reviewer", "researcher"];
pub const TOOLS: &[&str] = &[
    "list_dir",
    "read_file",
    "search_files",
    "search_web",
    "read_page",
];

/// Resolved only after the owner has selected a matching primary.
pub type Routes = std::collections::BTreeMap<String, eva_router::Lane>;

impl Preset {
    pub fn resolve<E>(
        &self,
        mut lane: impl FnMut(&str) -> Result<eva_router::Lane, E>,
    ) -> Result<Routes, E> {
        self.routes
            .iter()
            .map(|(key, id)| Ok((key.clone(), lane(id)?)))
            .collect()
    }
}

impl Preset {
    pub fn worker_for(&self, active_id: &str) -> Option<&str> {
        self.worker
            .as_deref()
            .filter(|worker| self.primary == active_id && *worker != active_id)
    }

    pub fn validate(&self) -> Result<(), String> {
        for name in self.routes.keys() {
            if !ROLES.contains(&name.as_str()) && !TOOLS.contains(&name.as_str()) {
                return Err("Choose a supported Native role or read tool.".into());
            }
        }
        let valid = |s: &str| {
            !s.is_empty()
                && s.len() <= 128
                && !s.starts_with('-')
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        };
        if !valid(&self.name)
            || !valid(&self.primary)
            || self.routes.values().any(|id| !valid(id))
            || self.worker.as_deref().is_some_and(|s| !valid(s))
        {
            return Err("Use a short preset name and exact lane IDs with letters, digits, dots, underscores or hyphens.".into());
        }
        Ok(())
    }
}

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub presets: Vec<Preset>,
    pub active: Option<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub pins: std::collections::BTreeMap<String, String>,
}

impl Catalog {
    pub fn choose(&self, name: Option<&str>) -> Result<Option<Preset>, String> {
        name.or(self.active.as_deref())
            .map(|id| {
                self.presets
                    .iter()
                    .find(|p| p.name == id)
                    .cloned()
                    .ok_or_else(|| MISSING.to_string())
            })
            .transpose()
    }
}

pub fn load(data: &Path) -> Result<Catalog, String> {
    let path = data.join(FILE);
    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Catalog::default()),
        Err(_) => return Err("Could not read the Native presets in Eva’s data folder.".into()),
    };
    let catalog: Catalog = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    let mut names = std::collections::HashSet::new();
    for preset in &catalog.presets {
        preset.validate()?;
        if !names.insert(&preset.name) {
            return Err(INVALID.into());
        }
    }
    catalog.choose(None)?;
    for (agent, name) in &catalog.pins {
        validate_agent(agent)?;
        catalog.choose(Some(name))?;
    }
    Ok(catalog)
}

pub fn selected(data: &Path, name: Option<&str>) -> Result<Option<Preset>, String> {
    load(data)?.choose(name)
}

/// Resolve a bot's entire lineup using one snapshot of both pins and defaults.
pub fn for_agent(data: &Path, agent: &str) -> Result<Option<Preset>, String> {
    let list = load(data)?;
    list.choose(list.pins.get(agent).map(String::as_str))
}

fn validate_agent(agent: &str) -> Result<(), String> {
    if agent.is_empty() || agent.len() > 256 || agent.trim() != agent || agent.chars().any(char::is_control) {
        return Err("Choose an existing agent.".into());
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Add { preset: Preset },
    Use { name: String },
    Clear,
    Pin { agent: String, name: String },
    Unpin { agent: String },
    Remove { name: String },
}

/// Serialise updates from different clients. Creating a preset never activates
/// it. Replacing the active lineup requires an explicit change of selection.
pub fn update(
    data: &Path,
    change: Change,
    check: impl FnOnce(&Preset) -> Result<(), String>,
) -> Result<Catalog, String> {
    update_reviewed(data, change, |_| true, check)
}

struct PresetGuard(fs::File);

impl Drop for PresetGuard {
    fn drop(&mut self) {
        // A concurrent fork can keep a duplicate descriptor until exec.
        // Closing our file alone would leave the next save blocked.
        let _ = self.0.unlock();
    }
}

fn lock_presets(data: &Path) -> Result<PresetGuard, String> {
    fs::create_dir_all(data).map_err(|_| SAVE)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(data.join("native-presets.lock"))
        .map_err(|_| SAVE)?;
    lock.try_lock()
        .map_err(|_| "Another client is changing Native presets. Try again.")?;
    Ok(PresetGuard(lock))
}

/// Check the client's snapshot under the same lock as the write. A saved
/// name can have been removed and reused for a different worker in the CLI.
pub fn update_reviewed(
    data: &Path,
    change: Change,
    reviewed: impl FnOnce(&Catalog) -> bool,
    check: impl FnOnce(&Preset) -> Result<(), String>,
) -> Result<Catalog, String> {
    let _guard = lock_presets(data)?;
    let mut catalog = load(data)?;
    if !reviewed(&catalog) {
        return Err(STALE.into());
    }
    match change {
        Change::Add { preset } => {
            preset.validate()?;
            if catalog.presets.iter().any(|p| p.name == preset.name) {
                return Err("That Native preset already exists. Choose another name.".into());
            }
            check(&preset)?;
            catalog.presets.push(preset);
        }
        Change::Use { name } => {
            let p = catalog.choose(Some(&name))?.ok_or(MISSING)?;
            check(&p)?;
            catalog.active = Some(name);
        }
        Change::Clear => catalog.active = None,
        Change::Pin { agent, name } => {
            validate_agent(&agent)?;
            check(&catalog.choose(Some(&name))?.ok_or(MISSING)?)?;
            catalog.pins.insert(agent, name);
        }
        Change::Unpin { agent } => {
            if catalog.pins.remove(&agent).is_none() {
                return Err("This agent has no pinned preset.".into());
            }
        }
        Change::Remove { name } => {
            if catalog.pins.values().any(|pin| pin == &name) {
                return Err("Unpin this preset from its agents before removing it.".into());
            }
            if catalog.active.as_ref() == Some(&name) {
                return Err("Choose another preset or clear the default first.".into());
            }
            let pos = catalog
                .presets
                .iter()
                .position(|p| p.name == name)
                .ok_or(MISSING)?;
            catalog.presets.remove(pos);
        }
    }
    let mut file = tempfile::NamedTempFile::new_in(data).map_err(|_| SAVE)?;
    serde_json::to_writer_pretty(&mut file, &catalog).map_err(|_| SAVE)?;
    file.write_all(b"\n").map_err(|_| SAVE)?;
    file.as_file().sync_all().map_err(|_| SAVE)?;
    file.persist(data.join(FILE)).map_err(|_| SAVE)?;
    Ok(catalog)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn agent_pins_keep_their_whole_lineup_when_the_default_changes() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let mut pinned = sample();
        pinned.routes.insert("reviewer".into(), "fast".into());
        let other = Preset { name: "other".into(), primary: "other".into(), ..sample() };
        let save = |op| update(data, op, |_| Ok(()));
        save(Change::Add { preset: pinned.clone() }).unwrap();
        save(Change::Add { preset: other.clone() }).unwrap();
        save(Change::Pin { agent: "demo".into(), name: pinned.name.clone() }).unwrap();
        assert_eq!(selected(data, None).unwrap(), None);
        save(Change::Use { name: other.name.clone() }).unwrap();
        assert_eq!(for_agent(data, "demo").unwrap(), Some(pinned.clone()));
        assert_eq!(for_agent(data, "another").unwrap(), Some(other.clone()));
        assert!(save(Change::Remove { name: pinned.name.clone() }).is_err());
        assert!(save(Change::Pin { agent: "demo".into(), name: "missing".into() }).is_err());
        save(Change::Unpin { agent: "demo".into() }).unwrap();
        assert_eq!(for_agent(data, "demo").unwrap(), Some(other));
        save(Change::Remove { name: pinned.name }).unwrap();
    }

    fn sample() -> Preset {
        Preset {
            name: "coding".into(),
            primary: "main".into(),
            worker: Some("fast".into()),
            routes: Default::default(),
        }
    }
    #[test]
    fn named_choice_is_local_and_never_redirects_another_primary() {
        let d = tempfile::tempdir().unwrap();
        let data = d.path();
        let apply = |change| update(data, change, |_| Ok(()));
        assert_eq!(selected(data, None).unwrap(), None);
        apply(Change::Add { preset: sample() }).unwrap();
        assert_eq!(selected(data, None).unwrap(), None);
        assert!(apply(Change::Add { preset: sample() }).is_err());
        assert!(selected(data, Some("other")).is_err());
        assert!(update(
            data,
            Change::Use {
                name: "coding".into()
            },
            |_| Err("offline".into())
        )
        .is_err());
        assert!(selected(data, None).unwrap().is_none());
        apply(Change::Use {
            name: "coding".into(),
        })
        .unwrap();
        let role = selected(data, None).unwrap().unwrap();
        assert_eq!(role.worker_for("main"), Some("fast"));
        assert_eq!(role.worker_for("different"), None);
        assert!(apply(Change::Remove {
            name: role.name.clone()
        })
        .is_err());
        apply(Change::Clear).unwrap();
        assert!(selected(data, None).unwrap().is_none());
        assert_eq!(selected(data, Some("coding")).unwrap(), Some(sample()));
        apply(Change::Remove { name: role.name }).unwrap();
        assert_eq!(load(data).unwrap(), Catalog::default());
    }

    #[cfg(unix)]
    #[test]
    fn a_duplicate_descriptor_cannot_prolong_a_finished_save() {
        let d = tempfile::tempdir().unwrap();
        let guard = lock_presets(d.path()).unwrap();
        let inherited = guard.0.try_clone().unwrap();
        let save = || update(d.path(), Change::Add { preset: sample() }, |_| Ok(()));
        assert_eq!(
            save().unwrap_err(),
            "Another client is changing Native presets. Try again."
        );
        drop(guard);
        save().unwrap();
        drop(inherited);
    }

    #[test]
    fn stale_review_cannot_select_or_remove_a_replacement_or_clear_a_new_default() {
        let d = tempfile::tempdir().unwrap();
        let apply = |change| update(d.path(), change, |_| Ok(()));
        let old = apply(Change::Add { preset: sample() }).unwrap();
        let name = || sample().name;
        apply(Change::Remove { name: name() }).unwrap();
        let current = apply(Change::Add {
            preset: Preset {
                worker: None,
                ..sample()
            },
        })
        .unwrap();
        let stale = |seen: &Catalog, change| {
            let result = update_reviewed(d.path(), change, |now| now == seen, |_| panic!());
            assert_eq!(result.unwrap_err(), STALE);
        };
        stale(&old, Change::Use { name: name() });
        stale(&old, Change::Remove { name: name() });
        assert_eq!(load(d.path()).unwrap(), current);
        let active = apply(Change::Use { name: name() }).unwrap();
        stale(&current, Change::Clear);
        assert_eq!(load(d.path()).unwrap(), active);
    }

    #[test]
    fn malformed_presets_are_never_overwritten_or_applied() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join(FILE);
        for raw in [
            r#"{"presets":[{"name":"a","primary":"main","trust":"all"}]}"#,
            r#"{"presets":[],"active":"gone"}"#,
            "bad",
        ] {
            fs::write(&path, raw).unwrap();
            assert!(update(d.path(), Change::Clear, |_| Ok(())).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        }
        assert!(Preset {
            primary: "../other".into(),
            ..sample()
        }
        .validate()
        .is_err());
    }
}
