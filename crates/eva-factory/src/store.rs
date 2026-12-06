//! Persistence for factory recipes, state/checksums, folder trust, and run limits.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::recipe::{validate_factory_name, FactoryRecipe, SharedFolderRecipe};
use crate::FactoryError;

/// Eva-owned metadata stored alongside `factory.toml` in `<EVA_HOME>/factories/<name>/state.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactoryState {
    #[serde(default = "default_true")]
    pub checks_proven: bool,
    #[serde(default)]
    pub keep_in_folder: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_checksum: Option<String>,
}

fn default_true() -> bool {
    true
}

impl Default for FactoryState {
    fn default() -> Self {
        Self {
            checks_proven: true,
            keep_in_folder: false,
            folder_checksum: None,
        }
    }
}

/// Describes differences found when `<folder>/.eva/factory.toml` changed outside Eva.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderDiff {
    pub folder_file: String,
    pub shareable_changes: Vec<String>,
    pub ignored_restricted_keys: Vec<String>,
    pub new_checksum: String,
    pub new_shared: SharedFolderRecipe,
}

/// Outcome of checking `<folder>/.eva/factory.toml` against the stored checksum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderSyncStatus {
    NotLinked,
    Unchanged,
    Missing,
    Changed(FolderDiff),
}

/// Per-folder trust record stored in `<EVA_HOME>/factories/trust.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TrustStore {
    #[serde(default)]
    pub folders: BTreeMap<String, TrustEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustEntry {
    pub commands: Vec<String>,
    pub checksum: String,
    pub trusted_at: DateTime<Utc>,
}

impl TrustStore {
    /// Returns `true` only if `folder` was already trusted for this exact list of commands.
    pub fn is_trusted(&self, folder: &Path, commands: &[String]) -> bool {
        let key = canonical_folder_key(folder);
        let expected = commands_checksum(commands);
        self.folders
            .get(&key)
            .is_some_and(|entry| entry.checksum == expected && entry.commands == commands)
    }

    /// Record trust for `folder` covering this exact command list.
    pub fn record_trust(&mut self, folder: &Path, commands: &[String], now: DateTime<Utc>) {
        let key = canonical_folder_key(folder);
        self.folders.insert(
            key,
            TrustEntry {
                commands: commands.to_vec(),
                checksum: commands_checksum(commands),
                trusted_at: now,
            },
        );
    }
}

/// Status of a recorded factory run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunStatus {
    Running,
    Finished,
    Failed,
}

/// Single run record in `<EVA_HOME>/factories/<name>/runs.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRecord {
    pub id: String,
    pub task: String,
    pub started_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
    pub status: RunStatus,
}

/// Run ledger for enforcing `runs_at_once` and `runs_per_day`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RunLedger {
    #[serde(default)]
    pub runs: Vec<RunRecord>,
}

impl RunLedger {
    /// Count runs currently in `Running` state.
    pub fn active_count(&self) -> usize {
        self.runs
            .iter()
            .filter(|r| r.status == RunStatus::Running)
            .count()
    }

    /// Count runs started on the same UTC date as `now`.
    pub fn runs_today(&self, now: DateTime<Utc>) -> usize {
        let today = now.date_naive();
        self.runs
            .iter()
            .filter(|r| r.started_at.date_naive() == today)
            .count()
    }

    /// Check `runs_at_once` and `runs_per_day` limits; returns a single-sentence error if exceeded.
    pub fn check_limits(
        &self,
        factory_name: &str,
        limits: &crate::recipe::LimitsConfig,
        now: DateTime<Utc>,
    ) -> Result<(), FactoryError> {
        if let Some(max_active) = limits.runs_at_once {
            let active = self.active_count();
            if active >= max_active as usize {
                return Err(FactoryError::new(format!(
                    "Factory '{factory_name}' already has {active} active run(s), which reaches its runs_at_once limit of {max_active}."
                )));
            }
        }
        if let Some(max_day) = limits.runs_per_day {
            let today = self.runs_today(now);
            if today >= max_day as usize {
                return Err(FactoryError::new(format!(
                    "Factory '{factory_name}' has already started {today} run(s) today, which reaches its runs_per_day limit of {max_day}."
                )));
            }
        }
        Ok(())
    }

    /// Start a new run and return its ID.
    pub fn start_run(&mut self, task: &str, now: DateTime<Utc>) -> String {
        let id = format!("run-{}-{}", now.timestamp_millis(), self.runs.len() + 1);
        self.runs.push(RunRecord {
            id: id.clone(),
            task: task.to_string(),
            started_at: now,
            finished_at: None,
            status: RunStatus::Running,
        });
        id
    }

    /// Mark an existing run finished or failed.
    pub fn finish_run(&mut self, id: &str, success: bool, now: DateTime<Utc>) {
        if let Some(rec) = self.runs.iter_mut().find(|r| r.id == id) {
            rec.status = if success {
                RunStatus::Finished
            } else {
                RunStatus::Failed
            };
            rec.finished_at = Some(now);
        }
    }
}

/// Manages `<EVA_HOME>/factories/` on disk.
#[derive(Debug, Clone)]
pub struct FactoryStore {
    root: PathBuf,
}

impl FactoryStore {
    /// Open or target `<eva_home>/factories`.
    pub fn new(eva_home: &Path) -> Self {
        Self {
            root: eva_home.join("factories"),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn factory_dir(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    pub fn recipe_path(&self, name: &str) -> PathBuf {
        self.factory_dir(name).join("factory.toml")
    }

    pub fn state_path(&self, name: &str) -> PathBuf {
        self.factory_dir(name).join("state.toml")
    }

    pub fn runs_path(&self, name: &str) -> PathBuf {
        self.factory_dir(name).join("runs.toml")
    }

    pub fn trust_path(&self) -> PathBuf {
        self.root.join("trust.toml")
    }

    pub fn folder_recipe_path(folder: &Path) -> PathBuf {
        folder.join(".eva").join("factory.toml")
    }

    /// Save a recipe and its state. If `state.keep_in_folder` is true, also writes
    /// `<folder>/.eva/factory.toml` and records its SHA-256 checksum.
    pub fn save(
        &self,
        recipe: &FactoryRecipe,
        state: &mut FactoryState,
    ) -> Result<(), FactoryError> {
        recipe.validate()?;
        let dir = self.factory_dir(&recipe.name);
        fs::create_dir_all(&dir)?;

        let recipe_toml = recipe.to_toml_string()?;
        fs::write(self.recipe_path(&recipe.name), recipe_toml)?;

        if state.keep_in_folder {
            let shared_path = Self::folder_recipe_path(Path::new(&recipe.folder));
            if let Some(parent) = shared_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let shared_toml = recipe.to_shared().to_toml_string()?;
            state.folder_checksum = Some(sha256_hex(shared_toml.as_bytes()));
            fs::write(&shared_path, shared_toml)?;
        }

        let state_toml = toml::to_string_pretty(state)
            .map_err(|e| FactoryError::new(format!("Could not serialize factory state: {e}.")))?;
        fs::write(self.state_path(&recipe.name), state_toml)?;
        Ok(())
    }

    /// Save only the recipe and state in Eva's folder without overwriting `<folder>/.eva/factory.toml`.
    pub fn save_eva_only(
        &self,
        recipe: &FactoryRecipe,
        state: &FactoryState,
    ) -> Result<(), FactoryError> {
        recipe.validate()?;
        let dir = self.factory_dir(&recipe.name);
        fs::create_dir_all(&dir)?;
        let recipe_toml = recipe.to_toml_string()?;
        fs::write(self.recipe_path(&recipe.name), recipe_toml)?;
        let state_toml = toml::to_string_pretty(state)
            .map_err(|e| FactoryError::new(format!("Could not serialize factory state: {e}.")))?;
        fs::write(self.state_path(&recipe.name), state_toml)?;
        Ok(())
    }

    /// Load a factory recipe and its Eva-owned state.
    pub fn load(&self, name: &str) -> Result<(FactoryRecipe, FactoryState), FactoryError> {
        validate_factory_name(name)?;
        let path = self.recipe_path(name);
        if !path.is_file() {
            return Err(FactoryError::new(format!(
                "Factory '{name}' was not found."
            )));
        }
        let raw = fs::read_to_string(&path)?;
        let recipe = FactoryRecipe::from_toml_str(&raw)?;
        let state_path = self.state_path(name);
        let state = if state_path.is_file() {
            let sraw = fs::read_to_string(&state_path)?;
            toml::from_str::<FactoryState>(&sraw).map_err(|e| {
                FactoryError::new(format!("Could not parse state.toml for '{name}': {e}."))
            })?
        } else {
            FactoryState::default()
        };
        Ok((recipe, state))
    }

    /// Check whether `<folder>/.eva/factory.toml` has changed since Eva last wrote or accepted it.
    pub fn check_folder_sync(
        &self,
        recipe: &FactoryRecipe,
        state: &FactoryState,
    ) -> Result<FolderSyncStatus, FactoryError> {
        if !state.keep_in_folder {
            return Ok(FolderSyncStatus::NotLinked);
        }
        let folder_file = Self::folder_recipe_path(Path::new(&recipe.folder));
        if !folder_file.is_file() {
            return Ok(FolderSyncStatus::Missing);
        }
        let raw = fs::read_to_string(&folder_file)?;
        let actual_sum = sha256_hex(raw.as_bytes());
        if state.folder_checksum.as_deref() == Some(actual_sum.as_str()) {
            return Ok(FolderSyncStatus::Unchanged);
        }

        let (new_shared, ignored_restricted_keys) =
            SharedFolderRecipe::parse_and_detect_restricted(&raw)?;
        let current_shared = recipe.to_shared();
        let shareable_changes = diff_shared(&current_shared, &new_shared);

        Ok(FolderSyncStatus::Changed(FolderDiff {
            folder_file: folder_file.display().to_string(),
            shareable_changes,
            ignored_restricted_keys,
            new_checksum: actual_sum,
            new_shared,
        }))
    }

    /// List all factory directories sorted by name.
    pub fn list_names(&self) -> Result<Vec<String>, FactoryError> {
        if !self.root.is_dir() {
            return Ok(Vec::new());
        }
        let mut names = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if self.recipe_path(&name).is_file() {
                    names.push(name);
                }
            }
        }
        names.sort();
        Ok(names)
    }

    /// Remove a saved factory recipe directory under `<EVA_HOME>/factories/<name>/`.
    /// Never touches the code folder or any git branch.
    pub fn remove(&self, name: &str) -> Result<(), FactoryError> {
        validate_factory_name(name)?;
        let dir = self.factory_dir(name);
        if !dir.is_dir() {
            return Err(FactoryError::new(format!(
                "Factory '{name}' was not found."
            )));
        }
        fs::remove_dir_all(&dir)?;
        Ok(())
    }

    /// Load the folder trust store.
    pub fn load_trust(&self) -> Result<TrustStore, FactoryError> {
        let path = self.trust_path();
        if !path.is_file() {
            return Ok(TrustStore::default());
        }
        let raw = fs::read_to_string(&path)?;
        toml::from_str(&raw)
            .map_err(|e| FactoryError::new(format!("Could not parse trust.toml: {e}.")))
    }

    /// Persist the folder trust store.
    pub fn save_trust(&self, store: &TrustStore) -> Result<(), FactoryError> {
        fs::create_dir_all(&self.root)?;
        let raw = toml::to_string_pretty(store)
            .map_err(|e| FactoryError::new(format!("Could not serialize trust.toml: {e}.")))?;
        fs::write(self.trust_path(), raw)?;
        Ok(())
    }

    /// Load a factory's run ledger.
    pub fn load_runs(&self, name: &str) -> Result<RunLedger, FactoryError> {
        let path = self.runs_path(name);
        if !path.is_file() {
            return Ok(RunLedger::default());
        }
        let raw = fs::read_to_string(&path)?;
        toml::from_str(&raw)
            .map_err(|e| FactoryError::new(format!("Could not parse runs.toml for '{name}': {e}.")))
    }

    /// Save a factory's run ledger.
    pub fn save_runs(&self, name: &str, ledger: &RunLedger) -> Result<(), FactoryError> {
        let dir = self.factory_dir(name);
        fs::create_dir_all(&dir)?;
        let raw = toml::to_string_pretty(ledger)
            .map_err(|e| FactoryError::new(format!("Could not serialize runs.toml: {e}.")))?;
        fs::write(self.runs_path(name), raw)?;
        Ok(())
    }
}

fn diff_shared(old: &SharedFolderRecipe, new: &SharedFolderRecipe) -> Vec<String> {
    let mut lines = Vec::new();
    if old.checks != new.checks {
        lines.push(format!("checks: {:?} -> {:?}", old.checks, new.checks));
    }
    if old.rules_file != new.rules_file {
        lines.push(format!(
            "rules_file: {:?} -> {:?}",
            old.rules_file, new.rules_file
        ));
    }
    if old.worker != new.worker {
        lines.push(format!("worker: '{}' -> '{}'", old.worker, new.worker));
    }
    if old.stages != new.stages {
        lines.push(format!("stages: {:?} -> {:?}", old.stages, new.stages));
    }
    if old.notes != new.notes {
        lines.push(format!("notes: {:?} -> {:?}", old.notes, new.notes));
    }
    lines
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn commands_checksum(commands: &[String]) -> String {
    let joined = commands.join("\0");
    sha256_hex(joined.as_bytes())
}

fn canonical_folder_key(folder: &Path) -> String {
    fs::canonicalize(folder)
        .unwrap_or_else(|_| folder.to_path_buf())
        .to_string_lossy()
        .into_owned()
}
