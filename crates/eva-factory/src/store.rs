//! Persistence for factory recipes, state/checksums, folder trust, and run limits.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::recipe::{validate_factory_name, FactoryRecipe, SharedFolderRecipe};
use crate::{CommandOutput, FactoryError};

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
    /// Configured worker profile at launch. Older ledgers have no profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    pub started_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
    pub status: RunStatus,
}

/// Run ledger for enforcing `runs_at_once` and `runs_per_day`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RunLedger {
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
            worker: None,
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

/// A live claim and a capacity limit are different from a failed launch.
#[derive(Debug)]
pub enum RunError {
    Active { run_id: String, message: String },
    Changed,
    Limit(FactoryError),
    Failed(FactoryError),
}

impl RunError {
    pub fn into_error(self) -> FactoryError {
        match self {
            Self::Active { message, .. } => FactoryError::new(message),
            Self::Changed => {
                FactoryError::new("This factory changed. Review it again before starting.")
            }
            Self::Limit(e) | Self::Failed(e) => e,
        }
    }
}

impl From<FactoryError> for RunError {
    fn from(error: FactoryError) -> Self {
        Self::Failed(error)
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
        self.write_recipe(recipe)?;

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
        self.write_recipe(recipe)?;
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
    pub fn remove(&self, name: &str) -> Result<(), RunError> {
        let _lock = self.run_lock(name)?;
        let dir = self.factory_dir(name);
        if !dir.is_dir() {
            return Err(FactoryError::new(format!("Factory '{name}' was not found.")).into());
        }
        if let Some(run) = self
            .load_runs(name)?
            .runs
            .iter()
            .find(|r| r.status == RunStatus::Running)
        {
            return Err(RunError::Active {
                run_id: run.id.clone(),
                message: format!(
                    "Cannot remove factory '{name}' while run {} is marked active. Check the run first.", run.id
                ),
            });
        }
        fs::remove_dir_all(&dir).map_err(FactoryError::from)?;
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

    /// Evidence for a reviewed list. Legacy state without a checks_proven field defaults to
    /// true for single runs. Never infer permission to run a list from that default.
    pub fn trusted_baseline(
        &self,
        recipe: &FactoryRecipe,
    ) -> Result<Option<TrustEntry>, FactoryError> {
        validate_factory_name(&recipe.name)?;
        #[derive(Deserialize)]
        struct Evidence {
            checks_proven: bool,
        }
        let raw = fs::read_to_string(self.state_path(&recipe.name))?;
        if !toml::from_str::<Evidence>(&raw).is_ok_and(|e| e.checks_proven) {
            return Ok(None);
        }
        let folder = crate::clean_canonical_path(Path::new(&recipe.folder));
        let trust = self.load_trust()?;
        if !folder.is_dir() || !trust.is_trusted(&folder, &recipe.checks) {
            return Ok(None);
        }
        Ok(trust.folders.get(folder.to_string_lossy().as_ref()).cloned())
    }

    /// Persist the folder trust store.
    pub fn save_trust(&self, store: &TrustStore) -> Result<(), FactoryError> {
        fs::create_dir_all(&self.root)?;
        let raw = toml::to_string_pretty(store)
            .map_err(|e| FactoryError::new(format!("Could not serialize trust.toml: {e}.")))?;
        fs::write(self.trust_path(), raw)?;
        Ok(())
    }

    // Serialize recipe changes with the final check and slot reservation.
    fn write_recipe(&self, recipe: &FactoryRecipe) -> Result<(), FactoryError> {
        let raw = recipe.to_toml_string()?;
        let _lock = self.run_lock(&recipe.name)?;
        fs::create_dir_all(self.factory_dir(&recipe.name))?;
        fs::write(self.recipe_path(&recipe.name), raw)?;
        Ok(())
    }

    fn check_plan(&self, recipe: &FactoryRecipe, work: crate::WorkLevel) -> Result<(), RunError> {
        let home = self
            .root
            .parent()
            .expect("factory root is a child of Eva home");
        if self.load(&recipe.name)?.0 != *recipe || eva_worklevel::current_level(home) != work {
            return Err(RunError::Changed);
        }
        Ok(())
    }

    /// Never lock runs.toml itself: atomic replacement changes its identity.
    /// Keep the sidecar outside the removable directory and never unlink it.
    fn run_lock(&self, name: &str) -> Result<fs::File, FactoryError> {
        validate_factory_name(name)?;
        fs::create_dir_all(&self.root)?;
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join(format!(".{name}.runs.lock")))?;
        file.lock()?;
        Ok(file)
    }

    /// Reading a snapshot does not take a slot. Only a missing file is empty.
    pub fn load_runs(&self, name: &str) -> Result<RunLedger, FactoryError> {
        validate_factory_name(name)?;
        let raw = match fs::read_to_string(self.runs_path(name)) {
            Ok(raw) => raw,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(RunLedger::default()),
            Err(e) => return Err(e.into()),
        };
        toml::from_str(&raw).map_err(|_| {
            FactoryError::new(format!(
                "Check runs.toml for factory '{name}'. Eva could not read the run records."
            ))
        })
    }

    // Only called while holding this factory's lock. A failed write must
    // leave the previous complete snapshot visible, including on Windows.
    fn save_runs(&self, name: &str, ledger: &RunLedger) -> Result<(), FactoryError> {
        let path = self.runs_path(name);
        let raw = toml::to_string_pretty(ledger)
            .map_err(|e| FactoryError::new(format!("Could not serialize runs.toml: {e}.")))?;
        let temp = path.with_extension(format!(
            "toml.{}-{}.tmp",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let mut file = fs::File::create_new(&temp)?;
        let written = file.write_all(raw.as_bytes()).and_then(|_| file.sync_all());
        drop(file);
        if let Err(e) = written.and_then(|_| fs::rename(&temp, &path)) {
            let _ = fs::remove_file(temp);
            return Err(e.into());
        }
        Ok(())
    }

    /// Dry runs only check capacity. A real launch claims one slot before
    /// starting the worker and never holds the ledger lock during its work.
    pub fn run_checked(
        &self,
        recipe: &FactoryRecipe,
        task: &str,
        work: crate::WorkLevel,
        dry_run: bool,
        launch: impl FnOnce() -> Result<CommandOutput, FactoryError>,
    ) -> Result<Option<CommandOutput>, RunError> {
        let name = &recipe.name;
        if dry_run {
            self.check_plan(recipe, work)?;
            self.load_runs(name)?
                .check_limits(name, &recipe.limits, Utc::now())
                .map_err(RunError::Limit)?;
            return Ok(None);
        }
        let id = self.reserve_run(recipe, task, work)?;
        let result = launch();
        let success = result.as_ref().is_ok_and(|out| out.success);
        if let Err(e) = self.complete_run(name, &id, success) {
            let outcome = match &result {
                Ok(_) if success => "reported success".to_owned(),
                Ok(_) => "reported failure".to_owned(),
                Err(error) => format!("returned an error ({error})"),
            };
            return Err(FactoryError::new(format!(
                "Factory run {id} {outcome}, but Eva could not record the result. Check the run before retrying. {e}"
            )).into());
        }
        Ok(Some(result?))
    }

    fn reserve_run(
        &self,
        recipe: &FactoryRecipe,
        task: &str,
        work: crate::WorkLevel,
    ) -> Result<String, RunError> {
        let name = &recipe.name;
        let _lock = self.run_lock(name)?;
        self.check_plan(recipe, work)?;
        let mut ledger = self.load_runs(name)?;
        if let Some(active) = ledger
            .runs
            .iter()
            .find(|r| r.status == RunStatus::Running && r.task.trim() == task.trim())
        {
            return Err(RunError::Active {
                run_id: active.id.clone(),
                message: format!(
                    "This task is already marked active as factory run {}. Check that run before starting another.", active.id
                ),
            });
        }
        let now = Utc::now();
        ledger
            .check_limits(name, &recipe.limits, now)
            .map_err(RunError::Limit)?;
        let id = ledger.start_run(task, now);
        if let Some(run) = ledger.runs.last_mut() {
            run.worker = Some(recipe.worker.clone());
        }
        self.save_runs(name, &ledger)?;
        Ok(id)
    }

    fn complete_run(&self, name: &str, id: &str, success: bool) -> Result<(), FactoryError> {
        let _lock = self.run_lock(name)?;
        let mut ledger = self.load_runs(name)?;
        let mut matches = ledger.runs.iter().filter(|r| r.id == id);
        if !matches!(matches.next(), Some(r) if r.status == RunStatus::Running)
            || matches.next().is_some()
        {
            return Err(FactoryError::new(
                "The original active record is missing or changed.",
            ));
        }
        ledger.finish_run(id, success, Utc::now());
        self.save_runs(name, &ledger)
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
    crate::clean_canonical_path(folder)
        .to_string_lossy()
        .into_owned()
}
