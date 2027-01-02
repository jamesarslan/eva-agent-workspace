//! Named plugin accounts persisted in `integrations.json`, with secrets delegated to [`Vault`].

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::access::{Access, Own, Rule};
use crate::adapter::browser::always_own;
use crate::sort::Group;
use crate::catalog::{
    clean_text, field_ok, is_account_id, is_service_id, is_slot, is_unicode_control, secret_ok,
    Catalog, FieldSpec, Harness, ServiceEntry, Transport,
};
use crate::connect::sign_in;
use crate::known::AccessChange;
use crate::launch::SecretString;
use crate::mcp::{missing_program_hint, PathLookup, ProgramLookup};
use crate::my_chrome;
use crate::own_services;
use crate::vault::{
    delete_secret, get_secret, has_secret, put_secret, vault_account_key, ChainedVault, Vault,
    VaultError,
};
use crate::{Error, MAX_ACCOUNTS, MAX_STORE, STORE_FILE, VAULT_SERVICE};

const BAD_FOLDER: &str = "Choose an existing project folder on the computer running Eva.";
const INVALID_PI_NAMES: &str = "Choose distinct Pi tool names using letters, numbers, underscores, dots or hyphens. Pi treats dots and hyphens as underscores.";
const RELATIVE_FOLDER: &str =
    "Enter the full path to the project folder on the computer running Eva.";

// A first setup checks the absence of this service while holding the same
// lock as a normal save. A second window cannot replace another connection.
#[derive(Clone, Copy, PartialEq, Eq)]
enum InitialAccess {
    Standard,
    Off,
    FirstConnection,
}

/// The only agents, or the only chat, that may use an account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnlyFor {
    Agents(Vec<String>),
    Chat { agent: String, thread: String },
}

impl OnlyFor {
    /// Whether this agent may use the account in this chat.
    pub fn includes(&self, agent: &str, chat: Option<&str>) -> bool {
        match self {
            Self::Agents(ids) => ids.iter().any(|id| id == agent),
            Self::Chat { agent: only, thread } => only == agent && chat == Some(thread.as_str()),
        }
    }
}

/// Per-harness and per-project enable switches stored for an account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountEnabled {
    /// Eva Native chat is independent of the external harness launch targets.
    /// Older accounts had no engine picker for Eva and were available by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eva: Option<bool>,
    /// Native was added without opening the account to outside MCP clients.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub native_only: bool,
    /// Old accounts without any engine choices were available in FreeHand
    /// chat. That never granted delivery to a separate project launch.
    #[serde(default)]
    pub freehand_chat_only: bool,
    /// OMP Chat is a separate opt-in. Never infer it from project settings
    /// or silently extend it when more tools are approved for Eva later.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub omp_chat_tools: Vec<String>,
    /// Also discover the shared OMP tools in any trusted Workbench folder.
    /// An empty project list alone is never permission.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub omp_all_folders: bool,
    /// Native Pi Chat only. Neither OMP nor a Pi project preference grants access.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pi_chat_tools: Vec<String>,
    /// Independent Chat grants. Project launch preferences never enable Chat.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub codex_chat_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub claude_chat_tools: Vec<String>,
    /// `None` means every agent that the other settings allow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_for: Option<OnlyFor>,
    /// Switched off for everyone. The other choices stay for when it is on again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
    /// Programs that get every tool that runs without a question, also a later one. The four lists
    /// above say what each program has now.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub follows: BTreeSet<Program>,
    pub harnesses: BTreeMap<String, bool>,
    pub projects: BTreeMap<String, bool>,
}

/// A program whose chats can use the tools of an app through Eva.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Program {
    Claude,
    Codex,
    Omp,
    Pi,
}

impl Program {
    pub const ALL: [Self; 4] = [Self::Claude, Self::Codex, Self::Omp, Self::Pi];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::Omp => "OMP",
            Self::Pi => "Pi",
        }
    }

    /// The tools with names this program can take.
    fn fitting(self, names: &[String]) -> Vec<String> {
        let mut kept: Vec<String> = Vec::new();
        for name in names {
            kept.push(name.clone());
            let fits = match self {
                Self::Claude | Self::Codex => validate_cli_names(&kept).is_ok(),
                Self::Omp => !name.contains(['*', '?', '[', ']']),
                Self::Pi => valid_pi_chat_names(&kept),
            };
            if !fits {
                kept.pop();
            }
        }
        kept
    }
}

impl AccountEnabled {
    fn chat_grants(&mut self) -> [&mut Vec<String>; 4] {
        [
            &mut self.omp_chat_tools,
            &mut self.pi_chat_tools,
            &mut self.codex_chat_tools,
            &mut self.claude_chat_tools,
        ]
    }

    /// The tools this program has now.
    pub fn program_tools(&self, program: Program) -> &[String] {
        match program {
            Program::Claude => &self.claude_chat_tools,
            Program::Codex => &self.codex_chat_tools,
            Program::Omp => &self.omp_chat_tools,
            Program::Pi => &self.pi_chat_tools,
        }
    }

    /// Whether this program may use the account in a chat.
    pub fn shares_with(&self, program: Program) -> bool {
        self.follows.contains(&program) || !self.program_tools(program).is_empty()
    }

    fn program_tools_mut(&mut self, program: Program) -> &mut Vec<String> {
        match program {
            Program::Claude => &mut self.claude_chat_tools,
            Program::Codex => &mut self.codex_chat_tools,
            Program::Omp => &mut self.omp_chat_tools,
            Program::Pi => &mut self.pi_chat_tools,
        }
    }

    /// Take every program its tools.
    fn close_programs(&mut self) {
        self.omp_all_folders = false;
        self.chat_grants().into_iter().for_each(Vec::clear);
        self.follows.clear();
    }

    /// Whether a program may use this account when Eva does not know which agent asks.
    pub fn open_to_all(&self) -> bool {
        !self.paused && self.only_for.is_none()
    }

    /// Whether this agent may use the account in this chat, as far as these two choices go.
    pub fn includes(&self, agent: &str, chat: Option<&str>) -> bool {
        !self.paused && self.only_for.as_ref().is_none_or(|only| only.includes(agent, chat))
    }

    pub fn freehand_chat_enabled(&self) -> bool {
        self.freehand_chat_only || self.harnesses.get(Harness::Freehand.id()) == Some(&true)
    }
}

/// Last connection-test metadata stored on disk (never contains secrets).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestedInfo {
    pub at: String,
    pub ok: bool,
    pub count: u64,
    /// Why it did not work, in one line without keys.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    /// The app said no to its key, so another key helps.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refused_key: bool,
}

/// Where an account keeps its real `enabled` when 0.24.1 must read another one, see
/// [`AccountRecord::enabled_before`]. That version drops this name when it saves the file, and then
/// the app stays closed until somebody opens it again.
const CHOSEN: &str = "enabled_now";

/// One account record stored on disk in `integrations.json`.
///
/// Never holds secret values — only `has: BTreeMap<String, bool>` flags.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRecord {
    pub id: String,
    pub service: String,
    pub label: String,
    pub name: String,
    pub fields: BTreeMap<String, String>,
    pub has: BTreeMap<String, bool>,
    pub created: String,
    pub updated: String,
    pub enabled: AccountEnabled,
    /// Invalidates per-chat approvals when this account is replaced or disabled.
    /// Older accounts use their original ID until the first such change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_revision: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub managed_browser: bool,
    pub read_only: bool,
    /// A program that gets the server itself, where Eva cannot ask, gets it for reading only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub direct_read_only: bool,
    /// What the person chose for the tools.
    #[serde(default)]
    pub access: Access,
    /// The tools that run without a question, written from `access` for the helpers of other
    /// programs and for an older Eva.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_tools: Vec<String>,
    /// From before the checks had a file of their own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tested: Option<TestedInfo>,
}

impl AccountRecord {
    /// What an ordinary OMP launch may pick up without an explicit account
    /// selection. Project launches and all-folder Chat sharing are separate.
    /// Removing the last project must never turn a project grant into a global one.
    pub fn automatic_omp(&self, folder: &Path) -> bool {
        let enabled = &self.enabled;
        if !enabled.open_to_all() || enabled.omp_chat_tools.is_empty()
            || !self.allows_chat_project(Some(folder))
        {
            return false;
        }
        if enabled.projects.is_empty() {
            enabled.omp_all_folders
        } else {
            enabled.harnesses.get("omp") == Some(&true)
        }
    }

    /// Who may use the app as Eva 0.24.1 reads it. It ignores a limit that it has no word for, so
    /// an app with such a limit is closed there, and it never hands over a server that only reads.
    fn enabled_before(&self) -> AccountEnabled {
        let off = Group::ALL.iter().any(|group| self.access.group(*group) == Rule::Off)
            || self.access.tools.values().any(|own| *own == Own::Off);
        let projects = self.enabled.projects.clone();
        if off || self.enabled.paused || self.enabled.only_for.is_some() {
            return AccountEnabled { eva: Some(false), projects, ..AccountEnabled::default() };
        }
        let mut enabled = self.enabled.clone();
        if self.reads_only_elsewhere() && !self.read_only {
            enabled.harnesses.clear();
        }
        enabled
    }

    /// The other programs keep only what still runs without a question. Those that follow get all of it.
    pub(crate) fn keep_shared_tools(&mut self) {
        for grant in self.enabled.chat_grants() {
            grant.retain(|name| self.allowed_tools.contains(name));
        }
        for program in self.enabled.follows.clone() {
            *self.enabled.program_tools_mut(program) = program.fitting(&self.allowed_tools);
        }
    }

    /// How a program gets the server itself. Eva cannot ask there, so it may change something only
    /// when all of the app is on Allow, or when the person chose that before.
    pub(crate) fn reads_only_elsewhere(&self) -> bool {
        self.read_only || self.direct_read_only && !Group::ALL.iter().all(|group| self.access.group(*group) == Rule::Allow)
    }

    /// Whether the person signed in with the browser instead of entering a key.
    pub fn signed_in(&self) -> bool {
        self.has.get(sign_in::SLOT) == Some(&true)
    }

    /// The catalogue entry this account works with.
    pub fn entry<'a>(&self, catalog: &'a Catalog) -> Option<&'a ServiceEntry> {
        catalog.for_account(&self.service, self.signed_in())
    }

    /// Claude and Codex Chat use only the exact linked folders, when set.
    pub fn allows_chat_project(&self, project: Option<&Path>) -> bool {
        let Some(path) = project else {
            return self.enabled.projects.is_empty();
        };
        path.is_absolute() && path.is_dir() && fs::canonicalize(path).is_ok_and(|root| {
            fold_path(&root.to_string_lossy()) == fold_path(&path.to_string_lossy())
                && (self.enabled.projects.is_empty() || on_project(self, &root))
        })
    }
}

// Finder and Explorer can supply the application bundle or install directory.
// Blender Lab expects BLENDER_PATH to name the executable inside.
fn blender_program_path(raw: &str) -> String {
    let value = raw.trim();
    let value = ['"', '\'']
        .into_iter()
        .find_map(|q| value.strip_prefix(q)?.strip_suffix(q))
        .unwrap_or(value);
    let app = value.trim_end_matches('/');
    if app.starts_with('/') && app.to_ascii_lowercase().ends_with(".app") {
        return format!("{app}/Contents/MacOS/Blender");
    }
    if value.as_bytes().get(1) != Some(&b':') && !value.starts_with('%') {
        return value.to_string();
    }

    let path = value.replace('/', "\\");
    let folder = path.trim_end_matches('\\');
    let name = folder.rsplit('\\').next().unwrap_or_default();
    if name.to_ascii_lowercase().ends_with(".exe") || !crate::is_local_path(folder) {
        return folder.to_string();
    }
    format!(r"{folder}\blender.exe")
}

pub(crate) fn check_blender_program(
    record: &AccountRecord,
    programs: &dyn ProgramLookup,
) -> Result<(), Error> {
    if record.service != "blender" {
        return Ok(());
    }
    if let Some(value) = record.fields.get("blender_path").filter(|v| !v.is_empty()) {
        let expanded = crate::expand_local_path(value, &|k| std::env::var(k).ok(), None);
        if !expanded.is_some_and(|path| programs.exists(&path)) {
            return Err(Error::missing_program(
                "Eva cannot run Blender at the saved path. Check the computer running Eva. Choose blender.exe or its folder on Windows, Blender.app on macOS, or the executable on Linux.",
            ));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StoreFile {
    version: u32,
    pub(crate) accounts: BTreeMap<String, AccountRecord>,
}

impl StoreFile {
    fn empty() -> Self {
        Self {
            version: 1,
            accounts: BTreeMap::new(),
        }
    }
}

/// Status of one project folder enabled on an account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectStatus {
    pub path: String,
    pub exists: bool,
}

/// User-facing view of a named plugin account (never contains secrets).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountView {
    pub id: String,
    /// A new connection or sharing choice invalidates a temporary read grant.
    #[serde(skip)]
    pub native_revision: Option<String>,
    pub service: String,
    pub service_label: String,
    pub known: bool,
    pub label: String,
    pub name: String,
    pub fields: BTreeMap<String, String>,
    pub has: BTreeMap<String, bool>,
    pub created: String,
    pub updated: String,
    pub enabled: AccountEnabled,
    pub harnesses: BTreeMap<String, bool>,
    pub projects: Vec<ProjectStatus>,
    #[serde(default)]
    pub managed_browser: bool,
    pub read_only: bool,
    pub read_only_enforced: bool,
    #[serde(default)]
    pub access: Access,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    pub missing: Vec<String>,
    pub needs_key: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tested: Option<TestedInfo>,
    pub ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_on: Option<bool>,
    /// Connected with a sign-in in the browser. True also while the key store does not answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub signed_in: bool,
}

impl AccountView {
    /// Add Native alongside an existing engine. Never take an account out of
    /// "On for nobody", a private audience, or the separate My Chrome flow.
    pub fn can_add_native(&self) -> bool {
        let on = &self.enabled;
        on.eva == Some(false) && on.open_to_all() && self.service != my_chrome::SERVICE
            && (on.freehand_chat_only || self.harnesses.values().any(|&active| active)
                || Program::ALL.iter().any(|&program| on.shares_with(program)))
            && self.ready && self.runs.is_some()
            && (Group::ALL.iter().any(|&group| self.access.group(group) != Rule::Off)
                || self.access.tools.values().any(|own| *own != Own::Off))
    }

    /// The catalogue entry this account works with.
    pub fn entry<'a>(&self, catalog: &'a Catalog) -> Option<&'a ServiceEntry> {
        catalog.for_account(&self.service, self.signed_in)
    }
}

/// Summary of one plugin service from the catalogue and its local account/key status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginSummary {
    pub id: String,
    pub label: String,
    pub category: String,
    pub summary: String,
    pub added: bool,
    pub needs_key: bool,
    pub accounts: Vec<AccountView>,
}

/// Result of deleting an account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteResult {
    pub removed: bool,
    pub secrets_removed: bool,
    pub message: String,
}

/// One account skipped during a copy operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedAccount {
    pub name: String,
    pub reason: String,
}

/// Result of copying enabled accounts from one project folder to another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyResult {
    pub copied: Vec<String>,
    pub skipped: Vec<SkippedAccount>,
    pub project: String,
}

/// Readiness diagnostic for one saved plugin account (never contains secret values).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountReadiness {
    pub account_id: String,
    pub account_name: String,
    pub service: String,
    pub service_label: String,
    pub transport: Transport,
    pub ready: bool,
    #[serde(default)]
    pub missing_fields: Vec<String>,
    #[serde(default)]
    pub missing_secrets: Vec<String>,
    #[serde(default)]
    pub missing_programs: Vec<String>,
    #[serde(default)]
    pub issues: Vec<String>,
    pub summary: String,
}

/// Store managing named plugin accounts on disk and their secrets in a [`Vault`].
#[derive(Debug)]
pub struct PluginStore<V: Vault> {
    data_dir: PathBuf,
    catalog: Catalog,
    vault: V,
    native_root: Option<PathBuf>,
}

impl PluginStore<ChainedVault> {
    /// Open a store in `data_dir` using the embedded default catalogue and [`ChainedVault`]
    /// (system credential vault with owner-only `0600` file fallback for headless environments).
    pub fn open_default(data_dir: impl Into<PathBuf>) -> Result<Self, Error> {
        let dir = data_dir.into();
        let vault = ChainedVault::for_dir(&dir);
        Self::with_default_catalog(dir, vault)
    }
}

impl<V: Vault> PluginStore<V> {
    /// Create a store using the given data folder, catalogue, and vault.
    pub fn new(data_dir: impl Into<PathBuf>, catalog: Catalog, vault: V) -> Self {
        Self {
            data_dir: data_dir.into(),
            catalog,
            vault,
            native_root: None,
        }
    }

    /// Create a store using the embedded default catalogue and the servers the person added.
    pub fn with_default_catalog(data_dir: impl Into<PathBuf>, vault: V) -> Result<Self, Error> {
        let dir = data_dir.into();
        let catalog = Catalog::default_shipped()?.with_own(own_services::load(&dir));
        Ok(Self::new(dir, catalog, vault))
    }

    /// Save a server the person added, so accounts can use it. Returns the entry with its id.
    pub fn add_own_service(&mut self, entry: ServiceEntry) -> Result<ServiceEntry, Error> {
        let (_guard, _) = self.load_for_update()?;
        let saved = own_services::add(&self.data_dir, entry)?;
        self.catalog = Catalog::default_shipped()?.with_own(own_services::load(&self.data_dir));
        Ok(saved)
    }

    /// Take a server out of the list again when no account came to use it.
    pub(crate) fn forget_unused_service(&self, service: &str) -> Result<(), Error> {
        let (_guard, store) = self.load_for_update()?;
        if !own_services::is_own_service(service) || store.accounts.values().any(|a| a.service == service) {
            return Ok(());
        }
        own_services::remove(&self.data_dir, service)
    }

    /// Say in the list which tools a server the person added has, once a check has seen them.
    pub fn describe_own_service(&self, account_id: &str, tools: &[String]) -> Result<(), Error> {
        let (_guard, store) = self.load_for_update()?;
        let service = &find_account(&store.accounts, account_id)?.service;
        match self.catalog.get(service).filter(|e| own_services::is_own_service(&e.id)) {
            Some(entry) => own_services::describe(&self.data_dir, entry, tools),
            None => Ok(()),
        }
    }

    /// Set an optional root directory for resolving `native_plugins/*.py` scripts.
    pub fn with_native_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.native_root = Some(root.into());
        self
    }

    /// Borrow the loaded service catalogue.
    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    /// Borrow the underlying vault.
    pub fn vault(&self) -> &V {
        &self.vault
    }

    /// Data directory holding `integrations.json`.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Optional root directory for native scripts.
    pub(crate) fn native_root(&self) -> Option<&Path> {
        self.native_root.as_deref()
    }

    /// Path to `integrations.json`.
    pub fn store_path(&self) -> PathBuf {
        self.data_dir.join(STORE_FILE)
    }

    /// Read saved account metadata without checking credentials or project folders.
    pub fn account_records(&self) -> Result<Vec<AccountRecord>, Error> {
        let mut records: Vec<_> = self.load_accounts()?.into_values().collect();
        records.sort_by(|a, b| {
            (a.service.as_str(), a.label.to_lowercase())
                .cmp(&(b.service.as_str(), b.label.to_lowercase()))
        });
        Ok(records)
    }

    /// List every saved account, sorted by service and lowercase label.
    pub fn list_accounts(&self, project: Option<&Path>) -> Result<Vec<AccountView>, Error> {
        let root = project.map(canonical_dir).transpose()?;
        Ok(self.account_records()?.iter()
            .map(|r| self.view_record(r, root.as_deref()))
            .collect())
    }

    /// List every plugin service in the catalogue with its saved accounts and
    /// whether it still needs a key stored in the vault.
    pub fn list_plugins(&self) -> Result<Vec<PluginSummary>, Error> {
        let accounts = self.list_accounts(None)?;
        let mut by_service: BTreeMap<String, Vec<AccountView>> = BTreeMap::new();
        for account in accounts {
            by_service
                .entry(account.service.clone())
                .or_default()
                .push(account);
        }
        let mut out = Vec::new();
        for svc in self.catalog.services() {
            let entry = &svc.entry;
            let svc_accounts = by_service.remove(&entry.id).unwrap_or_default();
            let added = !svc_accounts.is_empty();
            let needs_key = if added {
                svc_accounts.iter().any(|a| a.needs_key)
            } else {
                entry.fields.iter().any(|f| f.secret && f.required)
            };
            out.push(PluginSummary {
                id: entry.id.clone(),
                label: entry.label.clone(),
                category: entry.category.clone(),
                summary: entry.summary.clone(),
                added,
                needs_key,
                accounts: svc_accounts,
            });
        }
        Ok(out)
    }

    /// Check whether a secret for `(account_id, slot)` is stored in the vault
    /// without reading its value into the caller.
    pub fn has_secret(&self, account_id: &str, slot: &str) -> Result<bool, Error> {
        has_secret(&self.vault, account_id, slot)
    }

    /// Fetch one account by ID.
    pub fn account(&self, account_id: &str) -> Result<AccountView, Error> {
        let store = self.load_store()?;
        let record = find_account(&store.accounts, account_id)?;
        Ok(self.view_record(record, None))
    }

    /// Look up one account by its 16-hex `id`, its unique `name` (e.g. `github-work`),
    /// or its `service` slug (e.g. `github`) when exactly one account exists for that service.
    ///
    /// Returns `ErrorKind::NoAccount` if nothing matches, or `ErrorKind::Validation` if a
    /// service slug matches multiple saved accounts.
    pub fn find_account_any(&self, query: &str) -> Result<AccountView, Error> {
        let store = self.load_store()?;
        let record = find_account_record_any(&store.accounts, query)?;
        Ok(self.view_record(record, None))
    }

    /// Create or update a named account.
    ///
    /// Non-secret settings and `has` flags are saved to `integrations.json`;
    /// secret values go exclusively to the configured [`Vault`].
    pub fn save_account(
        &self,
        service: &str,
        label: &str,
        fields: &BTreeMap<String, String>,
        secrets: &BTreeMap<String, String>,
        account_id: Option<&str>,
        forget: &[&str],
    ) -> Result<AccountView, Error> {
        self.save_account_inner(service, label, fields, secrets, account_id, forget, InitialAccess::Standard)
    }

    /// Create an account with no engine access, even if a later setup step fails.
    pub fn save_unassigned_account(
        &self,
        service: &str,
        label: &str,
        fields: &BTreeMap<String, String>,
        secrets: &BTreeMap<String, String>,
    ) -> Result<AccountView, Error> {
        self.save_account_inner(service, label, fields, secrets, None, &[], InitialAccess::Off)
    }

    /// Create a first, unshared connection. An existing account is always left alone.
    pub fn add_first_connection(
        &self,
        service: &str,
        label: &str,
        fields: &BTreeMap<String, String>,
    ) -> Result<AccountView, Error> {
        self.save_account_inner(
            service, label, fields, &BTreeMap::new(), None, &[], InitialAccess::FirstConnection,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn save_account_inner(
        &self,
        service: &str,
        label: &str,
        fields: &BTreeMap<String, String>,
        secrets: &BTreeMap<String, String>,
        account_id: Option<&str>,
        forget: &[&str],
        initial: InitialAccess,
    ) -> Result<AccountView, Error> {
        let signed_in = match account_id {
            Some(id) => self.load_accounts()?.get(id).is_some_and(AccountRecord::signed_in),
            None => secrets.contains_key(sign_in::SLOT),
        };
        let entry = self
            .catalog
            .for_account(service, signed_in)
            .ok_or_else(Error::no_service)?;
        if entry.id == "firecrawl-local" {
            if let Some(issue) = self.adapter_state(entry).issue() {
                return Err(Error::validation(issue));
            }
        }
        let label = validate_label(label)?;
        let (secret_values, dropped) = clean_secrets(entry, secrets, forget)?;

        // If any secret operation is requested, verify the vault is not unavailable up front
        // (especially important when only `forget` is requested).
        if !secret_values.is_empty() || !dropped.is_empty() {
            if let Err(VaultError::Unavailable) = self.vault.get(VAULT_SERVICE, "__eva_probe__") {
                return Err(Error::no_vault());
            }
        }

        let (_guard, mut store) = self.load_for_update()?;
        let is_new = account_id.is_none();
        // There is one signed-in Chrome on a computer. A second account would add nothing.
        let single = initial == InitialAccess::FirstConnection || (is_new && entry.id == my_chrome::SERVICE);
        if single
            && store.accounts.values().any(|a| a.service == entry.id)
        {
            return Err(Error::conflict("This plugin already has a connection. Refresh to see it."));
        }

        let (ident, mut record) = match account_id {
            None => {
                if store.accounts.len() >= MAX_ACCOUNTS {
                    return Err(Error::validation(format!(
                        "Plugins keeps at most {MAX_ACCOUNTS} accounts. Remove one first."
                    )));
                }
                let ident = random_hex_16()?;
                let rec = AccountRecord {
                    id: ident.clone(),
                    service: entry.id.clone(),
                    label: label.clone(),
                    name: String::new(),
                    fields: BTreeMap::new(),
                    has: BTreeMap::new(),
                    created: now_utc(),
                    updated: String::new(),
                    native_revision: None,
                    managed_browser: always_own(&entry.id),
                    enabled: AccountEnabled {
                        eva: Some(initial == InitialAccess::Standard && !matches!(entry.id.as_str(), "neptune-memory" | "firecrawl-local" | my_chrome::SERVICE)),
                        ..AccountEnabled::default()
                    },
                    read_only: matches!(entry.id.as_str(), "github-cli" | "notion-cli" | "firecrawl-local") || entry.reads_only_at_first(),
                    direct_read_only: entry.read_only_enforced() && !entry.reads_only_at_first(),
                    access: Access::default(),
                    allowed_tools: Vec::new(),
                    tested: None,
                };
                (ident, rec)
            }
            Some(existing_id) => {
                let old = find_account(&store.accounts, existing_id)?;
                if old.service != entry.id {
                    return Err(Error::validation(
                        "An account cannot move to another service. Add a new account instead.",
                    ));
                }
                (old.id.clone(), old.clone())
            }
        };

        let label_folded = label.to_lowercase();
        for other in store.accounts.values() {
            if other.id != ident
                && other.service == entry.id
                && other.label.to_lowercase() == label_folded
            {
                return Err(Error::validation(format!(
                    "You already have a {} account named {}. Choose another name.",
                    entry.label, other.label
                )));
            }
        }

        let next_fields = clean_fields(entry, fields, &record.fields)?;
        if next_fields != record.fields || !secret_values.is_empty() || !dropped.is_empty() {
            // A changed identity or endpoint requires a new sharing decision.
            if !is_new {
                record.native_revision = Some(random_hex_16()?);
            }
            record.enabled.close_programs();
        }
        record.fields = next_fields;
        record.label = label.clone();
        record.name = unique_name(&entry.id, &label, &store.accounts, Some(&ident));

        let mut written: Vec<String> = Vec::new();
        for (slot, value) in &secret_values {
            if let Err(err) = put_secret(&self.vault, &ident, slot, value) {
                if is_new {
                    for done_slot in &written {
                        delete_secret(&self.vault, &ident, done_slot);
                    }
                }
                return Err(err);
            }
            written.push(slot.clone());
        }

        for slot in secret_values.keys() {
            record.has.insert(slot.clone(), true);
        }
        for slot in &dropped {
            delete_secret(&self.vault, &ident, slot);
            record.has.remove(slot);
        }
        // A replaced key may leave every public field identical. Keep distinct
        // revisions even if a sharing check and account edit take the same second.
        record.updated = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
        record.tested = None;
        self.update_known(&ident, |known| known.tested = None)?;

        let view = self.view_record(&record, None);
        store.accounts.insert(ident, record);
        self.write_store_atomic(&store)?;
        Ok(view)
    }

    /// Rename an existing account while preserving its service, settings, switches, and secrets.
    pub fn rename_account(&self, account_id: &str, new_label: &str) -> Result<AccountView, Error> {
        let store = self.load_store()?;
        let service = find_account(&store.accounts, account_id)?.service.clone();
        self.save_account(
            &service,
            new_label,
            &BTreeMap::new(),
            &BTreeMap::new(),
            Some(account_id),
            &[],
        )
    }

    /// Remove an account and all of its stored secrets from the vault.
    pub fn delete_account(&self, account_id: &str) -> Result<DeleteResult, Error> {
        let (_guard, mut store) = self.load_for_update()?;
        let record = find_account(&store.accounts, account_id)?.clone();
        let entry = record.entry(&self.catalog);

        let mut slots: BTreeSet<String> = record.has.keys().cloned().collect();
        if let Some(e) = entry {
            for f in &e.fields {
                if f.secret {
                    slots.insert(f.slot.clone());
                }
            }
        }

        let mut all_gone = true;
        for slot in &slots {
            if !delete_secret(&self.vault, &record.id, slot) {
                all_gone = false;
            }
        }

        store.accounts.remove(account_id);
        self.write_store_atomic(&store)?;
        self.forget_known(account_id)?;
        if own_services::is_own_service(&record.service) && !store.accounts.values().any(|a| a.service == record.service) {
            own_services::remove(&self.data_dir, &record.service)?;
        }

        let message = if all_gone {
            "Account removed.".to_string()
        } else {
            format!(
                "Account removed, but the system credential vault refused to delete its secrets; \
                 remove the Agent Workbench entries starting with integration:{} yourself.",
                record.id
            )
        };
        Ok(DeleteResult {
            removed: true,
            secrets_removed: all_gone,
            message,
        })
    }

    /// Switch an account on or off for a harness, a project folder, or both.
    pub fn set_enabled(
        &self,
        account_id: &str,
        harness: Option<Harness>,
        project: Option<&Path>,
        on: bool,
        exclusive: bool,
    ) -> Result<AccountView, Error> {
        if harness.is_none() && project.is_none() {
            return Err(Error::validation(
                "Choose an agent or a project folder to switch.",
            ));
        }
        let root = match project {
            Some(p) => Some(canonical_dir(p)?),
            None => None,
        };
        let (_guard, mut store) = self.load_for_update()?;
        let service = find_account(&store.accounts, account_id)?.service.clone();

        if let Some(root_path) = &root {
            if on && exclusive {
                let now = now_utc();
                for (other_id, other) in &mut store.accounts {
                    if other_id != account_id
                        && other.service == service
                        && on_project(other, root_path)
                    {
                        set_project(other, root_path, false);
                        other.updated = now.clone();
                    }
                }
            }
        }

        let record = store
            .accounts
            .get_mut(account_id)
            .ok_or_else(Error::no_account)?;
        if let Some(h) = harness {
            if on && !record.enabled.open_to_all() {
                return Err(Error::validation("Use an active account available to all agents before sharing with another program."));
            }
            // An empty map after a CLI disable is an explicit choice.
            record.enabled.eva.get_or_insert(true);
            if h == Harness::Freehand {
                record.enabled.freehand_chat_only = false;
            }
            if on {
                record.enabled.harnesses.insert(h.id().to_string(), true);
            } else {
                record.enabled.harnesses.remove(h.id());
            }
        }
        if let Some(root_path) = &root {
            set_project(record, root_path, on);
        }
        record.updated = now_utc();

        let record_clone = record.clone();
        self.write_store_atomic(&store)?;
        Ok(self.view_record(&record_clone, root.as_deref()))
    }

    /// Change one saved project. A stale toggle never overwrites newer decisions
    /// on the same account. Revocation also works for a folder removed from disk.
    pub fn toggle_project(
        &self,
        account_id: &str,
        saved_path: &Path,
        enabled: bool,
    ) -> Result<(), Error> {
        if !saved_path.is_absolute() {
            return Err(Error::validation(RELATIVE_FOLDER));
        }
        let (_guard, mut store) = self.load_for_update()?;
        let record = store.accounts.get_mut(account_id).ok_or_else(Error::no_account)?;
        let key = fold_path(&saved_path.to_string_lossy());
        let target = if enabled {
            let path = canonical_dir(saved_path)?;
            // A folder replaced with a link after it was added is a different target.
            if fold_path(&path.to_string_lossy()) != key {
                return Err(Error::conflict("Project location changed. Reopen Projects and check its folder."));
            }
            path
        } else {
            saved_path.to_owned()
        };
        if on_project(record, &target) == enabled {
            return Err(Error::conflict("Project access changed. Refresh Plugins to check it."));
        }
        set_project(record, &target, enabled);
        record.updated = now_utc();
        self.write_store_atomic(&store)
    }

    /// Switch an account on or off for a single harness.
    ///
    /// Accepts the account's 16-hex ID, unique account name, or unique service slug.
    pub fn set_harness_enabled(
        &self,
        account_id: &str,
        harness: Harness,
        enabled: bool,
    ) -> Result<AccountView, Error> {
        let resolved = self.find_account_any(account_id)?;
        self.set_enabled(&resolved.id, Some(harness), None, enabled, false)
    }

    /// One owner action, restricted to existing connections the caller selected.
    /// Check readiness outside the lock. A later change wins over this request.
    pub fn enable_native(&self, selected: impl Fn(&AccountView) -> bool) -> Result<usize, Error> {
        let accounts: Vec<_> = self.list_accounts(None)?.into_iter().filter(|a| a.can_add_native() && selected(a)).collect();
        if accounts.is_empty() {
            return Ok(0);
        }
        let (_guard, mut store) = self.load_for_update()?;
        let mut count = 0;
        for account in accounts {
            let Some(record) = store.accounts.get_mut(&account.id) else { continue };
            if record.native_revision != account.native_revision || record.updated != account.updated
                || record.enabled != account.enabled || record.access != account.access {
                continue;
            }
            record.enabled.eva = Some(true);
            record.enabled.native_only = true;
            record.native_revision = Some(random_hex_16()?);
            record.updated = now_utc();
            count += 1;
        }
        if count > 0 {
            self.write_store_atomic(&store)?;
        }
        Ok(count)
    }

    /// Replace the engine selection in one write, preserving any project settings.
    pub fn set_account_engines(
        &self,
        account_id: &str,
        eva: bool,
        harnesses: &BTreeSet<Harness>,
    ) -> Result<(), Error> {
        let (_guard, mut store) = self.load_for_update()?;
        let record = store
            .accounts
            .get_mut(account_id)
            .ok_or_else(Error::no_account)?;
        if !eva && record.enabled.eva.unwrap_or(true) {
            record.native_revision = Some(random_hex_16()?);
        }
        record.enabled.eva = Some(eva);
        if !eva {
            record.enabled.native_only = false;
        }
        // A web form round-trips the effective chat choices, including the
        // legacy default. Do not turn that default into a new project grant.
        let chat_only = record.enabled.freehand_chat_only && harnesses.contains(&Harness::Freehand);
        record.enabled.freehand_chat_only = chat_only;
        record.enabled.harnesses = harnesses
            .iter()
            .filter(|&&h| !(chat_only && h == Harness::Freehand))
            .map(|h| (h.id().to_string(), true))
            .collect();
        record.updated = now_utc();
        self.write_store_atomic(&store)
    }

    // Keep repair and installation outside the account lock. A stale selection
    // cannot overwrite this account's newer choice or any unrelated grant.
    pub(crate) fn select_browser(&self, id: &str, service: &str, expected: bool, managed: bool) -> Result<(), Error> {
        let (_guard, mut store) = self.load_for_update()?;
        let record = store.accounts.get_mut(id).ok_or_else(Error::no_account)?;
        record.check_browser(service, expected)?;
        if record.managed_browser == managed {
            return Ok(());
        }
        record.native_revision = Some(random_hex_16()?);
        record.managed_browser = managed;
        record.tested = None;
        self.update_known(id, |known| known.tested = None)?;
        record.updated = now_utc();
        self.write_store_atomic(&store)
    }

    /// OMP Chat can only receive exact tool names separately approved on the account.
    /// Limit an account to some agents or to one chat, or open it to every agent again.
    ///
    /// Programs that start outside Eva's chats have no agent, so a limited account leaves them.
    pub fn set_only_for(&self, account_id: &str, only_for: Option<OnlyFor>) -> Result<(), Error> {
        let (_guard, mut store) = self.load_for_update()?;
        find_account(&store.accounts, account_id)?;
        let Some(record) = store.accounts.get_mut(account_id) else { return Err(Error::no_account()) };
        if record.enabled.only_for == only_for {
            return Ok(());
        }
        if only_for.is_some() {
            record.enabled.omp_all_folders = false;
            record.enabled.freehand_chat_only = record.enabled.freehand_chat_enabled();
            record.enabled.harnesses.clear();
        }
        record.enabled.only_for = only_for;
        record.native_revision = Some(random_hex_16()?);
        record.updated = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
        self.write_store_atomic(&store)
    }

    /// Switch an account off for everyone, or on again with the choices it had.
    pub fn set_paused(&self, account_id: &str, paused: bool) -> Result<(), Error> {
        let (_guard, mut store) = self.load_for_update()?;
        find_account(&store.accounts, account_id)?;
        let Some(record) = store.accounts.get_mut(account_id) else { return Err(Error::no_account()) };
        if record.enabled.paused != paused {
            record.enabled.paused = paused;
            record.native_revision = Some(random_hex_16()?);
            record.updated = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
            self.write_store_atomic(&store)?;
        }
        Ok(())
    }

    pub fn set_omp_chat_tools(&self, account_id: &str, names: &[String]) -> Result<(), Error> {
        self.set_chat_tools(account_id, names, |enabled| &mut enabled.omp_chat_tools)
    }

    /// Native Pi's exposure map recognizes wildcard patterns. Only literal,
    /// unambiguous tool names are eligible for its per-turn allowlist.
    pub fn set_pi_chat_tools(&self, account_id: &str, names: &[String]) -> Result<(), Error> {
        if !valid_pi_chat_names(names) {
            return Err(Error::validation(INVALID_PI_NAMES));
        }
        self.set_chat_tools(account_id, names, |enabled| &mut enabled.pi_chat_tools)
    }

    /// Share previously approved tools with Codex Chat only.
    pub fn set_codex_chat_tools(&self, account_id: &str, names: &[String]) -> Result<(), Error> {
        validate_cli_names(names)?;
        self.set_chat_tools(account_id, names, |enabled| &mut enabled.codex_chat_tools)
    }

    /// Share previously approved tools with Claude Chat only.
    pub fn set_claude_chat_tools(&self, account_id: &str, names: &[String]) -> Result<(), Error> {
        validate_cli_names(names)?;
        self.set_chat_tools(account_id, names, |enabled| &mut enabled.claude_chat_tools)
    }

    fn set_chat_tools(
        &self,
        account_id: &str,
        names: &[String],
        target: fn(&mut AccountEnabled) -> &mut Vec<String>,
    ) -> Result<(), Error> {
        let (_guard, mut store) = self.load_for_update()?;
        let record = store.accounts.get_mut(account_id).ok_or_else(Error::no_account)?;
        if names.iter().any(|name| !record.allowed_tools.contains(name)) {
            return Err(Error::validation(
                "Only saved tools that may run without asking can be shared with Chat.",
            ));
        }
        *target(&mut record.enabled) = names.iter().cloned().collect::<BTreeSet<_>>()
            .into_iter().collect();
        record.enabled.follows.clear();
        record.updated = now_utc();
        self.write_store_atomic(&store)
    }

    /// Exact saved OMP Chat grants, without contacting servers or the vault.
    pub fn omp_chat_accounts(&self) -> Result<Vec<AccountRecord>, Error> {
        self.chat_accounts(|enabled| &enabled.omp_chat_tools)
    }

    /// Native Pi grants only. Project preferences, OMP and legacy settings never count.
    pub fn pi_chat_accounts(&self) -> Result<Vec<AccountRecord>, Error> {
        self.chat_accounts(|enabled| &enabled.pi_chat_tools)
    }

    /// Exact Codex Chat grants. Callers must also check the current project.
    pub fn codex_chat_accounts(&self) -> Result<Vec<AccountRecord>, Error> {
        self.chat_accounts(|enabled| &enabled.codex_chat_tools)
    }

    /// Exact Claude Chat grants. Callers must also check the current project.
    pub fn claude_chat_accounts(&self) -> Result<Vec<AccountRecord>, Error> {
        self.chat_accounts(|enabled| &enabled.claude_chat_tools)
    }

    fn chat_accounts(
        &self,
        target: fn(&AccountEnabled) -> &[String],
    ) -> Result<Vec<AccountRecord>, Error> {
        Ok(self.load_accounts()?.into_values().filter(|account| {
            !account.enabled.paused
                && !target(&account.enabled).is_empty()
                && account.entry(&self.catalog).is_some_and(|entry| {
                    entry.transport != Transport::None && missing_slots(account, entry).is_empty()
                })
        }).collect())
    }

    /// Opt in separately from Chat. Connecting a project later cancels this grant.
    pub fn set_omp_all_folders(&self, account_id: &str, on: bool) -> Result<(), Error> {
        let (_guard, mut store) = self.load_for_update()?;
        let record = store.accounts.get_mut(account_id).ok_or_else(Error::no_account)?;
        if on && (!record.enabled.open_to_all() || record.enabled.omp_chat_tools.is_empty()) {
            return Err(Error::validation("Choose an active account shared with OMP and available to all agents."));
        }
        if on && !record.enabled.projects.is_empty() {
            return Err(Error::validation("This account is limited to connected projects."));
        }
        record.enabled.omp_all_folders = on;
        record.updated = now_utc();
        self.write_store_atomic(&store)
    }

    /// Let the chats of a program use every tool that runs without a question, or none.
    pub fn set_program(&self, account_id: &str, program: Program, on: bool) -> Result<(), Error> {
        let (_guard, mut store) = self.load_for_update()?;
        let record = store.accounts.get_mut(account_id).ok_or_else(Error::no_account)?;
        if on {
            record.enabled.follows.insert(program);
            record.keep_shared_tools();
        } else {
            record.enabled.follows.remove(&program);
            record.enabled.program_tools_mut(program).clear();
            if program == Program::Omp {
                record.enabled.omp_all_folders = false;
            }
        }
        record.updated = now_utc();
        self.write_store_atomic(&store)
    }

    /// Record the result of a live connection/tool-list test on an account. The account itself and
    /// what a person chose for it stay as they are.
    pub fn record_tested(
        &self,
        account_id: &str,
        ok: bool,
        count: u64,
    ) -> Result<AccountView, Error> {
        let (_guard, store) = self.load_for_update()?;
        let record = find_account_record_any(&store.accounts, account_id)?;
        let tested = TestedInfo { at: now_utc(), ok, count, why: String::new(), refused_key: false };
        self.update_known(&record.id, |known| known.tested = Some(tested))?;
        Ok(self.view_record(record, None))
    }

    /// Keep why the last test failed. `why` must be free of keys: it is saved and shown.
    pub fn record_trouble(&self, account_id: &str, why: &str, refused_key: bool) -> Result<(), Error> {
        let (_guard, store) = self.load_for_update()?;
        let id = &find_account_record_any(&store.accounts, account_id)?.id;
        self.update_known(id, |known| {
            if let Some(tested) = known.tested.as_mut().filter(|tested| !tested.ok) {
                tested.why = clean_text(why, 400);
                tested.refused_key = refused_key;
            }
        })?;
        Ok(())
    }

    /// Verify whether a saved account has all required settings, readable vault secrets,
    /// and installed launcher programs on this computer without returning any secret value.
    pub fn test_account_ready(
        &self,
        account_query: &str,
        programs: &dyn ProgramLookup,
    ) -> Result<AccountReadiness, Error> {
        let store = self.load_store()?;
        let record = find_account_record_any(&store.accounts, account_query)?;
        let entry = record.entry(&self.catalog).ok_or_else(Error::no_service)?;

        let mut missing_fields = Vec::new();
        let mut missing_secrets = Vec::new();
        let mut missing_programs = Vec::new();
        let mut issues = Vec::new();

        for field in &entry.fields {
            if !field.required {
                continue;
            }
            if field.secret {
                if record.has.get(&field.slot).copied() != Some(true) {
                    missing_secrets.push(field.slot.clone());
                    issues.push(format!(
                        "{} needs its {} saved before it can connect.",
                        entry.label, field.label
                    ));
                } else {
                    match get_secret(&self.vault, &record.id, &field.slot) {
                        Ok(Some(secret)) if !secret.is_empty() => {
                            drop(secret);
                        }
                        Ok(_) => {
                            missing_secrets.push(field.slot.clone());
                            issues.push(unavailable_key(&field.label, &entry.label));
                        }
                        Err(err) => {
                            missing_secrets.push(field.slot.clone());
                            issues.push(err.to_string());
                        }
                    }
                }
            } else if record
                .fields
                .get(&field.slot)
                .is_none_or(String::is_empty)
            {
                missing_fields.push(field.slot.clone());
                issues.push(format!(
                    "{} needs its {} filled in before it can connect.",
                    entry.label, field.label
                ));
            }
        }

        let adapter = self.adapter_state(entry);
        if let Some(issue) = adapter.issue() {
            issues.push(issue);
        } else if let Some(program) = adapter.missing_launcher(programs) {
            missing_programs.push(program.to_string());
            issues.push(missing_program_hint(&entry.label, program));
        } else if record.managed_browser && !self.browser_available(entry) {
            issues.push(crate::adapter::browser::UNAVAILABLE.into());
        }

        if let Err(err) = check_blender_program(record, programs) {
            issues.push(err.to_string());
        }
        let ready = issues.is_empty();
        let summary = if ready {
            if entry.transport == Transport::None {
                format!(
                    "{} ({}) credentials and settings are ready.",
                    entry.label, record.name
                )
            } else if entry.transport == Transport::Stdio {
                format!(
                    "{} passed setup checks without starting the plugin.",
                    entry.label
                )
            } else {
                format!("{} ({}) is ready to connect.", entry.label, record.name)
            }
        } else {
            issues[0].clone()
        };

        Ok(AccountReadiness {
            account_id: record.id.clone(),
            account_name: record.name.clone(),
            service: record.service.clone(),
            service_label: entry.label.clone(),
            transport: entry.transport,
            ready,
            missing_fields,
            missing_secrets,
            missing_programs,
            issues,
            summary,
        })
    }

    /// Convenience wrapper around [`Self::test_account_ready`] using the system `PATH` lookup.
    pub fn test_account_ready_system(
        &self,
        account_query: &str,
    ) -> Result<AccountReadiness, Error> {
        self.test_account_ready(account_query, &PathLookup)
    }

    /// Set the `read_only` flag on an account.
    pub fn set_read_only(&self, account_id: &str, on: bool) -> Result<AccountView, Error> {
        let (_guard, mut store) = self.load_for_update()?;
        let record = store
            .accounts
            .get_mut(account_id)
            .ok_or_else(Error::no_account)?;
        if on && record.service == "neptune-memory" {
            return Err(Error::validation("NeptuneMemory has no read-only mode. Review each tool before sharing."));
        }
        // The bundled readers have no write mode, including when a
        // generic form submits a false default for services without a switch.
        let on = on || matches!(record.service.as_str(), "github-cli" | "notion-cli" | "firecrawl-local");
        if record.read_only != on {
            record.native_revision = Some(random_hex_16()?);
            record.enabled.close_programs();
        }
        record.read_only = on;
        record.direct_read_only &= on;
        record.updated = now_utc();
        let record_clone = record.clone();
        self.write_store_atomic(&store)?;
        Ok(self.view_record(&record_clone, None))
    }

    /// Return the list of tool names allowed to run without asking for this account (default empty).
    pub fn allowed_tools(&self, account_id: &str) -> Result<Vec<String>, Error> {
        let store = self.load_store()?;
        let record = find_account(&store.accounts, account_id)?;
        Ok(record.allowed_tools.clone())
    }

    /// Make exactly these tools run without asking. Any other tool that did asks from now on.
    pub fn set_allowed_tools(
        &self,
        account_id: &str,
        tools: &[&str],
    ) -> Result<AccountView, Error> {
        let names = tools.iter().map(|raw| validate_tool_name(raw)).collect::<Result<BTreeSet<_>, _>>()?;
        let names: Vec<String> = names.into_iter().collect();
        let before = self.allowed_tools(account_id)?;
        let asks = before.iter().filter(|name| !names.contains(name)).map(|name| (name.clone(), Some(Rule::Ask)));
        let runs = names.iter().map(|name| (name.clone(), Some(Rule::Allow)));
        let change = AccessChange { tools: asks.chain(runs).collect(), ..AccessChange::default() };
        Ok(self.change_access(account_id, &change)?.account)
    }

    /// Allow one tool name to run without asking for this account.
    pub fn allow_tool(&self, account_id: &str, tool: &str) -> Result<AccountView, Error> {
        self.set_tool(account_id, tool, Rule::Allow)
    }

    /// Ask about one tool again.
    pub fn disallow_tool(&self, account_id: &str, tool: &str) -> Result<AccountView, Error> {
        self.set_tool(account_id, tool, Rule::Ask)
    }

    fn set_tool(&self, account_id: &str, tool: &str, rule: Rule) -> Result<AccountView, Error> {
        let change = AccessChange { tools: BTreeMap::from([(validate_tool_name(tool)?, Some(rule))]), ..AccessChange::default() };
        Ok(self.change_access(account_id, &change)?.account)
    }

    /// Switch on in `to_project` the accounts that are enabled in `from_project`.
    pub fn copy_to_project(
        &self,
        ids: Option<&[&str]>,
        from_project: &Path,
        to_project: &Path,
    ) -> Result<CopyResult, Error> {
        let source = canonical_dir(from_project)?;
        let target = canonical_dir(to_project)?;
        if fold_path(&source.to_string_lossy()) == fold_path(&target.to_string_lossy()) {
            return Err(Error::validation("Choose two different project folders."));
        }
        let (_guard, mut store) = self.load_for_update()?;
        let chosen_ids: Vec<String> = match ids {
            None => store.accounts.keys().cloned().collect(),
            Some(list) => {
                let mut seen = BTreeSet::new();
                let mut out = Vec::new();
                for &id in list {
                    if seen.insert(id) {
                        find_account(&store.accounts, id)?;
                        out.push(id.to_string());
                    }
                }
                out
            }
        };

        let mut ordered: Vec<(String, String)> = chosen_ids
            .into_iter()
            .map(|id| {
                let name = store.accounts[&id].name.clone();
                (name, id)
            })
            .collect();
        ordered.sort_by(|a, b| a.0.cmp(&b.0));

        let mut copied = Vec::new();
        let mut skipped = Vec::new();
        let mut changed = false;
        let now = now_utc();
        for (_name, id) in ordered {
            let record = store.accounts.get_mut(&id).unwrap();
            if !on_project(record, &source) {
                skipped.push(SkippedAccount {
                    name: record.name.clone(),
                    reason: "Not switched on in the first folder.".to_string(),
                });
                continue;
            }
            if !on_project(record, &target) {
                set_project(record, &target, true);
                record.updated = now.clone();
                changed = true;
            }
            copied.push(record.name.clone());
        }
        if changed {
            self.write_store_atomic(&store)?;
        }
        Ok(CopyResult {
            copied,
            skipped,
            project: target.to_string_lossy().into_owned(),
        })
    }

    /// Read one saved secret for immediate use (e.g. a trigger); returns a non-serialisable [`SecretString`].
    pub fn secret(&self, account_id: &str, slot: &str) -> Result<SecretString, Error> {
        let store = self.load_store()?;
        let record = find_account(&store.accounts, account_id)?;
        let entry = record.entry(&self.catalog);
        let field = entry
            .and_then(|e| e.fields.iter().find(|f| f.slot == slot))
            .filter(|f| f.secret);
        let Some(field) = field else {
            return Err(Error::validation(format!(
                "This account has no secret named {}.",
                clean_text(slot, 40)
            )));
        };
        if record.has.get(slot).copied() != Some(true) {
            return Err(Error::validation(format!(
                "Save the {} of {} in Plugins first.",
                field.label, record.name
            )));
        }
        self.read_secret(record, field)
    }

    pub(crate) fn read_secret(
        &self,
        record: &AccountRecord,
        field: &FieldSpec,
    ) -> Result<SecretString, Error> {
        let value = get_secret(&self.vault, &record.id, &field.slot)?;
        match value {
            Some(v) if !v.is_empty() => self.to_send(record, &field.slot, v).map(SecretString::new),
            _ => Err(Error::validation(unavailable_key(&field.label, &record.name))),
        }
    }

    pub(crate) fn load_accounts(&self) -> Result<BTreeMap<String, AccountRecord>, Error> {
        Ok(self.load_store()?.accounts)
    }

    // Every writer replaces the whole JSON file. Lock a stable sibling before
    // reading, including for CLI writes and connection-test metadata updates.
    pub(crate) fn load_for_update(&self) -> Result<(File, StoreFile), Error> {
        let lock = self.lock(".integrations.lock")?;
        Ok((lock, self.load_store()?))
    }

    /// Wait for a file lock that other Eva programs use too.
    pub(crate) fn lock(&self, name: &str) -> Result<File, Error> {
        fs::create_dir_all(&self.data_dir).map_err(|_| Error::damaged())?;
        let path = self.data_dir.join(name);
        if fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
            return Err(Error::damaged());
        }
        let mut options = fs::OpenOptions::new();
        options.create(true).truncate(false).read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let lock = options.open(path).map_err(|_| Error::damaged())?;
        lock.lock()
            .map_err(|_| Error::conflict("Plugins are busy. Try again."))?;
        Ok(lock)
    }

    fn load_store(&self) -> Result<StoreFile, Error> {
        let path = self.store_path();
        let file = match File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(StoreFile::empty()),
            Err(_) => return Err(Error::damaged()),
        };
        let mut raw = Vec::new();
        file.take((MAX_STORE + 1) as u64)
            .read_to_end(&mut raw)
            .map_err(|_| Error::damaged())?;
        if raw.len() > MAX_STORE {
            return Err(Error::damaged());
        }
        let text = std::str::from_utf8(&raw).map_err(|_| Error::damaged())?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let data: Value = serde_json::from_str(text).map_err(|_| Error::damaged())?;
        let obj = data.as_object().ok_or_else(Error::damaged)?;
        let version = obj
            .get("version")
            .and_then(Value::as_i64)
            .ok_or_else(Error::damaged)?;
        if version != 1 {
            return Err(Error::damaged());
        }
        let raw_accounts = obj
            .get("accounts")
            .and_then(Value::as_object)
            .ok_or_else(Error::damaged)?;

        let mut accounts = BTreeMap::new();
        for (ident, raw_rec) in raw_accounts {
            if let Some(mut rec) = parse_record(raw_rec, ident) {
                my_chrome::restrict(&mut rec);
                accounts.insert(ident.clone(), rec);
            }
        }
        Ok(StoreFile {
            version: 1,
            accounts,
        })
    }

    /// A test version of Eva saved limits that 0.24.1 overlooks. Close those apps there too, once.
    pub fn close_for_older_versions(&self) -> Result<(), Error> {
        let (_guard, store) = self.load_for_update()?;
        let raw: Value = fs::read(self.store_path()).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        let open = |(id, record): (&String, &AccountRecord)| {
            record.enabled_before() != record.enabled && raw["accounts"][id][CHOSEN].is_null()
        };
        if store.accounts.iter().any(open) {
            self.write_store_atomic(&store)?;
        }
        Ok(())
    }

    pub(crate) fn write_store_atomic(&self, store: &StoreFile) -> Result<(), Error> {
        if store.accounts.values().any(my_chrome::overshared) {
            return Err(Error::validation(my_chrome::EVA_ONLY));
        }
        let mut saved = serde_json::to_value(store).map_err(|_| Error::damaged())?;
        for (id, record) in &store.accounts {
            let before = record.enabled_before();
            // Older versions use the Eva switch for the outward MCP gateway too.
            // Leave their switch off in both saved representations.
            if record.enabled.native_only {
                saved["accounts"][id]["enabled"]["eva"] = Value::Bool(false);
            }
            if before != record.enabled {
                let account = &mut saved["accounts"][id];
                account[CHOSEN] = account["enabled"].take();
                account["enabled"] = serde_json::to_value(before).map_err(|_| Error::damaged())?;
                if record.enabled.native_only {
                    account["enabled"]["eva"] = Value::Bool(false);
                }
            }
        }
        let serialized = serde_json::to_string_pretty(&saved).map_err(|_| Error::damaged())?;
        if serialized.len() > MAX_STORE {
            return Err(Error::validation("These settings exceed the Plugins storage limit."));
        }
        self.replace_file(STORE_FILE, serialized.as_bytes())
    }

    /// Write a whole file of the data folder, so that a reader never sees half of it.
    pub(crate) fn replace_file(&self, name: &str, bytes: &[u8]) -> Result<(), Error> {
        fs::create_dir_all(&self.data_dir).map_err(|_| Error::damaged())?;
        let target = self.data_dir.join(name);
        let suffix = random_hex_16()?;
        let tmp_path = self.data_dir.join(format!("{name}.tmp.{suffix}"));
        {
            let mut f = File::create(&tmp_path).map_err(|_| Error::damaged())?;
            f.write_all(bytes)
                .map_err(|_| Error::damaged())?;
            f.sync_all().map_err(|_| Error::damaged())?;
        }
        fs::rename(&tmp_path, &target).map_err(|_| {
            let _ = fs::remove_file(&tmp_path);
            Error::damaged()
        })?;
        Ok(())
    }

    pub(crate) fn view_record(&self, record: &AccountRecord, root: Option<&Path>) -> AccountView {
        let entry = record.entry(&self.catalog);
        let harnesses: BTreeMap<String, bool> = Harness::ALL
            .iter()
            .map(|h| {
                (
                    h.id().to_string(),
                    record.enabled.harnesses.get(h.id()).copied().unwrap_or(false),
                )
            })
            .collect();
        let projects: Vec<ProjectStatus> = record
            .enabled
            .projects
            .keys()
            .map(|p| ProjectStatus {
                path: p.clone(),
                exists: Path::new(p).is_dir(),
            })
            .collect();
        let mut effective_has = BTreeMap::new();
        for (slot, &present) in &record.has {
            if !present {
                continue;
            }
            let key = vault_account_key(&record.id, slot);
            match self.vault.has(VAULT_SERVICE, &key) {
                // Nobody can tell while the vault is closed, so what was saved counts.
                Ok(true) | Err(VaultError::Unavailable | VaultError::Backend(_)) => {
                    effective_has.insert(slot.clone(), true);
                }
                Ok(false) | Err(VaultError::NotFound) => {}
            }
        }
        let missing = entry
            .map(|e| missing_slots_with_has(record, &effective_has, e))
            .unwrap_or_default();
        let needs_key = entry.is_some_and(|e| {
            e.fields
                .iter()
                .any(|f| f.secret && f.required && effective_has.get(&f.slot).copied() != Some(true))
        });
        let ready = missing.is_empty() && entry.is_some_and(|e| {
            (e.id != "firecrawl-local" || self.adapter_state(e).installed())
                && (!record.managed_browser || self.browser_available(e))
        });
        let runs = entry.and_then(|e| {
            if e.transport != Transport::None {
                Some(e.runs(record.read_only))
            } else {
                None
            }
        });
        let project_on = root.map(|r| on_project(record, r));

        AccountView {
            id: record.id.clone(),
            native_revision: record.native_revision.clone(),
            service: record.service.clone(),
            service_label: entry
                .map(|e| e.label.clone())
                .unwrap_or_else(|| record.service.clone()),
            known: entry.is_some(),
            label: record.label.clone(),
            name: record.name.clone(),
            fields: record.fields.clone(),
            has: effective_has,
            created: record.created.clone(),
            updated: record.updated.clone(),
            enabled: record.enabled.clone(),
            harnesses,
            projects,
            read_only: record.read_only,
            managed_browser: record.managed_browser,
            read_only_enforced: entry.is_some_and(ServiceEntry::read_only_enforced),
            access: record.access.clone(),
            allowed_tools: record.allowed_tools.clone(),
            missing,
            needs_key,
            tested: self.known(&record.id).tested.or_else(|| record.tested.clone()),
            ready,
            runs,
            project_on,
            signed_in: record.signed_in(),
        }
    }
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

// A locked keyring can also return no item. Avoid asking users to replace
// working credentials until the host's vault is accessible.
pub(crate) fn unavailable_key(field: &str, account: &str) -> String {
    format!(
        "The saved {field} for {account} may be locked or missing from the system credential vault. \
         Unlock the vault on the computer running Eva and test again. \
         If the key is still missing, update it in Plugins."
    )
}

pub(crate) fn now_utc() -> String {
    Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub(crate) fn random_hex_16() -> Result<String, Error> {
    let mut buf = [0u8; 8];
    getrandom::getrandom(&mut buf).map_err(|_| Error::damaged())?;
    let mut out = String::with_capacity(16);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

pub(crate) fn find_account<'a>(
    accounts: &'a BTreeMap<String, AccountRecord>,
    account_id: &str,
) -> Result<&'a AccountRecord, Error> {
    accounts.get(account_id).ok_or_else(Error::no_account)
}

pub(crate) fn find_account_record_any<'a>(
    accounts: &'a BTreeMap<String, AccountRecord>,
    query: &str,
) -> Result<&'a AccountRecord, Error> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Err(Error::no_account());
    }
    if let Some(exact_id) = accounts.get(trimmed) {
        return Ok(exact_id);
    }
    if let Some(by_name) = accounts
        .values()
        .find(|rec| rec.name.eq_ignore_ascii_case(trimmed))
    {
        return Ok(by_name);
    }
    let mut by_service: Vec<&AccountRecord> = accounts
        .values()
        .filter(|rec| rec.service.eq_ignore_ascii_case(trimmed))
        .collect();
    match by_service.len() {
        0 => Err(Error::no_account()),
        1 => Ok(by_service[0]),
        _ => {
            by_service.sort_by(|a, b| a.name.cmp(&b.name));
            let names: Vec<&str> = by_service.iter().map(|r| r.name.as_str()).collect();
            Err(Error::validation(format!(
                "More than one {} account exists ({}). Specify the account name or ID instead.",
                by_service[0].service,
                names.join(", ")
            )))
        }
    }
}

fn parse_bool_map(val: Option<&Value>, allowed_keys: Option<&[&str]>) -> BTreeMap<String, bool> {
    let mut out = BTreeMap::new();
    let Some(obj) = val.and_then(Value::as_object) else {
        return out;
    };
    for (k, v) in obj {
        if v.as_bool() == Some(true)
            && allowed_keys.is_none_or(|keys| keys.contains(&k.as_str()))
        {
            out.insert(k.clone(), true);
        }
    }
    out
}

fn is_valid_account_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 48
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn parse_record(raw: &Value, ident: &str) -> Option<AccountRecord> {
    let obj = raw.as_object()?;
    if obj.get("id").and_then(Value::as_str) != Some(ident) || !is_account_id(ident) {
        return None;
    }
    let service = obj.get("service").and_then(Value::as_str)?;
    let label = obj.get("label").and_then(Value::as_str)?;
    let name = obj.get("name").and_then(Value::as_str)?;
    if !is_service_id(service) || !is_valid_account_name(name) {
        return None;
    }

    let mut fields = BTreeMap::new();
    if let Some(fobj) = obj.get("fields").and_then(Value::as_object) {
        for (k, v) in fobj {
            if is_slot(k) {
                if let Some(s) = v.as_str() {
                    // Older accounts may already have the Windows folder saved.
                    let value = if service == "blender" && k == "blender_path" {
                        blender_program_path(s)
                    } else {
                        s.to_string()
                    };
                    fields.insert(k.clone(), value);
                }
            }
        }
    }

    let harness_ids: Vec<&str> = Harness::ALL.iter().map(|h| h.id()).collect();
    let enabled_obj = [CHOSEN, "enabled"].into_iter().find_map(|key| obj.get(key)?.as_object());
    // Inspect the original map before parse_bool_map drops false entries.
    // A previous explicit "off" must not become an inherited "on".
    let legacy_chat = enabled_obj.is_none_or(|settings| {
        !settings.contains_key("eva")
            && settings
                .get("harnesses")
                .is_none_or(|v| v.as_object().is_some_and(|m| m.is_empty()))
    });
    let allowed_tools = parse_allowed_tools(obj.get("allowed_tools"));
    let mut omp_chat_tools = parse_allowed_tools(enabled_obj.and_then(|e| e.get("omp_chat_tools")));
    omp_chat_tools.retain(|name| allowed_tools.contains(name));
    let mut pi_chat_tools = parse_allowed_tools(enabled_obj.and_then(|e| e.get("pi_chat_tools")));
    pi_chat_tools.retain(|name| allowed_tools.contains(name));
    if !valid_pi_chat_names(&pi_chat_tools) {
        pi_chat_tools.clear();
    }
    let raw_projects = enabled_obj.and_then(|e| e.get("projects"));
    let projects = parse_bool_map(raw_projects, None);
    let cli_names = |key| {
        let Some(raw) = enabled_obj.and_then(|e| e.get(key)).and_then(Value::as_array) else {
            return Vec::new();
        };
        // Never reinterpret a missing or damaged restriction as unrestricted.
        if raw_projects.and_then(Value::as_object).is_none_or(|map| map.len() != projects.len()) {
            return Vec::new();
        }
        let mut names: Vec<_> = raw.iter().filter_map(Value::as_str).map(str::to_owned).collect();
        names.sort_unstable();
        if names.len() != raw.len()
            || validate_cli_names(&names).is_err()
            || names.iter().any(|name| !allowed_tools.contains(name))
        {
            return Vec::new();
        }
        names
    };
    let native_only = enabled_obj.and_then(|e| e.get("native_only")).and_then(Value::as_bool) == Some(true);
    let enabled = AccountEnabled {
        native_only,
        codex_chat_tools: cli_names("codex_chat_tools"),
        claude_chat_tools: cli_names("claude_chat_tools"),
        omp_all_folders: raw_projects.and_then(Value::as_object).is_some_and(|p| p.is_empty())
            && !omp_chat_tools.is_empty()
            && enabled_obj.and_then(|e| e.get("omp_all_folders")).and_then(Value::as_bool) == Some(true),
        omp_chat_tools,
        pi_chat_tools,
        eva: if native_only { Some(true) } else { enabled_obj.and_then(|e| e.get("eva")).and_then(Value::as_bool) },
        freehand_chat_only: enabled_obj
            .and_then(|e| e.get("freehand_chat_only"))
            .map_or(legacy_chat, |v| v.as_bool() == Some(true)),
        harnesses: parse_bool_map(
            enabled_obj.and_then(|e| e.get("harnesses")),
            Some(&harness_ids),
        ),
        // A limit Eva cannot read leaves nobody, never everybody.
        only_for: enabled_obj
            .and_then(|e| e.get("only_for"))
            .filter(|v| !v.is_null())
            .map(|v| serde_json::from_value(v.clone()).unwrap_or(OnlyFor::Agents(Vec::new()))),
        paused: enabled_obj.and_then(|e| e.get("paused")).is_some_and(|v| v.as_bool() != Some(false)),
        follows: enabled_obj.and_then(|e| e.get("follows")).and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default(),
        projects,
    };

    let tested = obj
        .get("tested")
        .and_then(Value::as_object)
        .and_then(|t| {
            let ok = t.get("ok")?.as_bool()?;
            let at = t
                .get("at")
                .and_then(Value::as_str)
                .map(|s| clean_text(s, 40))
                .unwrap_or_default();
            let count = t.get("count").and_then(Value::as_u64).unwrap_or(0);
            let why = clean_text(t.get("why").and_then(Value::as_str).unwrap_or_default(), 400);
            let refused_key = t.get("refused_key") == Some(&Value::Bool(true));
            Some(TestedInfo { at, ok, count, why, refused_key })
        });

    Some(AccountRecord {
        id: ident.to_string(),
        service: service.to_string(),
        label: clean_text(label, 60),
        name: name.to_string(),
        fields,
        has: parse_bool_map(obj.get("has"), None),
        created: obj
            .get("created")
            .and_then(Value::as_str)
            .map(|s| clean_text(s, 40))
            .unwrap_or_default(),
        updated: obj
            .get("updated")
            .and_then(Value::as_str)
            .map(|s| clean_text(s, 40))
            .unwrap_or_default(),
        enabled,
        native_revision: match obj.get("native_revision") {
            Some(value) => Some(value.as_str().filter(|s| is_account_id(s))?.to_owned()),
            None => None,
        },
        managed_browser: always_own(service) || obj.get("managed_browser").and_then(Value::as_bool) == Some(true),
        read_only: obj.get("read_only").and_then(Value::as_bool) == Some(true),
        direct_read_only: obj.get("direct_read_only").and_then(Value::as_bool) == Some(true),
        // An account from before the three groups has only the list. Choices that cannot be read ask.
        access: obj.get("access").map_or_else(
            || Access::from_before(&allowed_tools),
            |access| serde_json::from_value(access.clone()).unwrap_or_default(),
        ),
        allowed_tools,
        tested,
    })
}

// mcp__eva_<16 hex digits>__ consumes 27 of 64 characters. Tool names
// cannot contain a second separator, wildcards or syntax in an allowlist.
fn validate_cli_names(names: &[String]) -> Result<(), Error> {
    let mut seen = BTreeSet::new();
    if names.iter().any(|name| {
        !(1..=37).contains(&name.len())
            || name.contains("__")
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            || !seen.insert(name)
    }) {
        return Err(Error::validation(
            "Claude and Codex need unique tool names of 1–37 letters (A–Z or a–z), digits, hyphens or single underscores.",
        ));
    }
    Ok(())
}

fn valid_pi_chat_names(names: &[String]) -> bool {
    let mut normalized = BTreeMap::new();
    names.iter().all(|name| {
        !name.is_empty()
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
            && normalized
                .insert(name.replace(['.', '-'], "_"), name)
                .is_none_or(|prior| prior == name)
    })
}

fn is_valid_tool_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars().count() <= 128
        && !s.chars().any(|c| is_unicode_control(c) || c.is_whitespace())
}

pub(crate) fn validate_tool_name(raw: &str) -> Result<String, Error> {
    let trimmed = raw.trim();
    if !is_valid_tool_name(trimmed) {
        return Err(Error::validation(
            "Tool names must be non-empty, at most 128 characters, and contain no spaces or control characters.",
        ));
    }
    Ok(trimmed.to_string())
}

fn parse_allowed_tools(val: Option<&Value>) -> Vec<String> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut unique = BTreeSet::new();
    for item in arr {
        if let Some(s) = item.as_str() {
            let trimmed = s.trim();
            if is_valid_tool_name(trimmed) {
                unique.insert(trimmed.to_string());
            }
        }
    }
    unique.into_iter().collect()
}

fn validate_label(value: &str) -> Result<String, Error> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > 60
        || trimmed.chars().any(is_unicode_control)
    {
        return Err(Error::validation(
            "Give the account a name of at most 60 characters, such as work or personal.",
        ));
    }
    Ok(trimmed.to_string())
}

fn slug(text: &str) -> String {
    let lower = text.to_lowercase();
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    for ch in lower.chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            cur.push(ch);
        } else if !cur.is_empty() {
            parts.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    let joined = parts.join("-");
    let truncated: String = joined.chars().take(24).collect();
    let trimmed = truncated.trim_matches('-');
    if trimmed.is_empty() {
        "account".to_string()
    } else {
        trimmed.to_string()
    }
}

fn unique_name(
    service: &str,
    label: &str,
    accounts: &BTreeMap<String, AccountRecord>,
    own_id: Option<&str>,
) -> String {
    let raw_base = format!("{service}-{}", slug(label));
    let truncated: String = raw_base.chars().take(44).collect();
    let base = truncated.trim_matches('-').to_string();
    let taken: BTreeSet<&str> = accounts
        .values()
        .filter(|r| Some(r.id.as_str()) != own_id)
        .map(|r| r.name.as_str())
        .collect();
    let mut candidate = base.clone();
    let mut num = 2usize;
    while taken.contains(candidate.as_str()) {
        candidate = format!("{base}-{num}");
        num += 1;
    }
    candidate
}

pub(crate) fn missing_slots(record: &AccountRecord, entry: &ServiceEntry) -> Vec<String> {
    missing_slots_with_has(record, &record.has, entry)
}

fn missing_slots_with_has(
    record: &AccountRecord,
    has: &BTreeMap<String, bool>,
    entry: &ServiceEntry,
) -> Vec<String> {
    let mut out = Vec::new();
    for field in &entry.fields {
        if !field.required {
            continue;
        }
        let present = if field.secret {
            has.get(&field.slot).copied() == Some(true)
        } else {
            record
                .fields
                .get(&field.slot)
                .is_some_and(|v| !v.is_empty())
        };
        if !present {
            out.push(field.slot.clone());
        }
    }
    out
}

fn clean_fields(
    entry: &ServiceEntry,
    given: &BTreeMap<String, String>,
    old: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, Error> {
    let known: BTreeMap<&str, &FieldSpec> = entry
        .fields
        .iter()
        .map(|f| (f.slot.as_str(), f))
        .collect();
    let mut fields = old.clone();
    for (slot, raw_value) in given {
        let Some(field) = known.get(slot.as_str()) else {
            return Err(Error::validation(format!(
                "{} has no setting named {}.",
                entry.label,
                clean_text(slot, 40)
            )));
        };
        if field.secret {
            return Err(Error::validation(format!(
                "Enter the {} in its secret box, not as a setting.",
                field.label
            )));
        }
        let value = raw_value.trim();
        if value.is_empty() {
            fields.remove(slot);
            continue;
        }
        let normalized;
        if entry.id == "notion-cli" {
            normalized = crate::notion::canonical_id(value).ok_or_else(|| {
                Error::validation(format!("Enter the {} as 32 hexadecimal digits with optional hyphens.", field.label))
            })?;
        } else if entry.id == "blender" && slot == "blender_path" {
            normalized = blender_program_path(value);
            if normalized.contains('\\')
                && !normalized.to_ascii_lowercase().ends_with(r"\blender.exe")
            {
                return Err(Error::validation(
                    "Choose blender.exe or its Windows folder on the computer running Eva.",
                ));
            }
        } else {
            normalized = value.to_string();
        }
        if !field_ok(field.kind, &normalized) {
            return Err(Error::validation(format!(
                "The {} is not valid. {}",
                field.label, field.help
            )));
        }
        fields.insert(slot.clone(), normalized);
    }
    for field in &entry.fields {
        if field.secret {
            continue;
        }
        if !fields.contains_key(&field.slot) {
            if let Some(def) = &field.default {
                fields.insert(field.slot.clone(), def.clone());
            }
        }
        if field.required && !fields.contains_key(&field.slot) {
            return Err(Error::validation(format!("Enter the {}.", field.label)));
        }
    }
    if entry.id == "neptune-memory" {
        if !fields.get("graph").is_some_and(|alias| crate::neptune::valid_alias(alias)) {
            return Err(Error::validation("Enter a registered graph alias. Start with a lowercase letter and use up to 32 lowercase letters, digits, hyphens or underscores."));
        }
        if !old.is_empty() && old != &fields {
            return Err(Error::validation("Add a new NeptuneMemory account to choose a graph. Existing sharing stays with the original account."));
        }
    }
    if entry.id == "notion-cli" && !old.is_empty() && old != &fields {
        return Err(Error::validation("Add a new Notion CLI account to change the workspace, connection or page. Existing permissions stay with the original account."));
    }
    if entry.id == "github-cli" {
        let value = |key| fields.get(key).map(String::as_str).unwrap_or_default();
        validate_github_scope(value("login"), value("repository"))?;
        if !old.is_empty() && old != &fields {
            return Err(Error::validation("Add a new GitHub CLI account to change the login or repository. Existing permissions stay with the original account."));
        }
    }
    Ok(fields)
}

/// Validate before saving and again in the companion CLI. Both values are
/// literal GitHub names. No URL, ref, file path or shell syntax is accepted.
pub(crate) fn validate_github_scope(login: &str, repository: &str) -> Result<(), Error> {
    if !valid_github_login(login) {
        return Err(Error::validation("Enter the active GitHub.com username without @ or a URL."));
    }
    if !repository.split_once('/').is_some_and(|(owner, name)| {
        valid_github_login(owner) && (1..=100).contains(&name.len()) && !matches!(name, "." | "..")
            && !name.to_ascii_lowercase().ends_with(".git")
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            && !["github_pat_", "ghp_", "gho_", "ghs_", "ghu_", "ghr_"].iter().any(|prefix| name.starts_with(prefix))
    }) {
        return Err(Error::validation("Enter one GitHub repository as owner/repository without a URL, branch or .git."));
    }
    Ok(())
}

pub(crate) fn valid_github_login(name: &str) -> bool {
    (1..=39).contains(&name.len()) && !name.starts_with('-') && !name.ends_with('-')
        && !name.contains("--") && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn clean_secrets(
    entry: &ServiceEntry,
    given: &BTreeMap<String, String>,
    forget: &[&str],
) -> Result<(BTreeMap<String, String>, Vec<String>), Error> {
    let known: BTreeMap<&str, &FieldSpec> = entry
        .fields
        .iter()
        .filter(|f| f.secret)
        .map(|f| (f.slot.as_str(), f))
        .collect();
    let mut found = BTreeMap::new();
    for (slot, raw_value) in given {
        let Some(field) = known.get(slot.as_str()) else {
            return Err(Error::validation(format!(
                "{} has no secret named {}.",
                entry.label,
                clean_text(slot, 40)
            )));
        };
        if raw_value.is_empty() {
            continue;
        }
        let value = raw_value.trim();
        if !secret_ok(value) {
            return Err(Error::validation(format!(
                "Paste the {} on one line; it has at least 4 characters.",
                field.label
            )));
        }
        found.insert(slot.clone(), value.to_string());
    }
    let mut dropped = Vec::new();
    for &slot in forget {
        if !known.contains_key(slot) {
            return Err(Error::validation(format!(
                "{} has no secret named {}.",
                entry.label,
                clean_text(slot, 40)
            )));
        }
        if !found.contains_key(slot) {
            dropped.push(slot.to_string());
        }
    }
    Ok((found, dropped))
}

fn resolve_dir(raw: &str) -> Result<PathBuf, Error> {
    let expanded = if let Some(rest) = raw.strip_prefix("~/") {
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .map_err(|_| Error::validation(BAD_FOLDER))?;
        PathBuf::from(home).join(rest)
    } else if raw == "~" {
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .map_err(|_| Error::validation(BAD_FOLDER))?;
        PathBuf::from(home)
    } else {
        PathBuf::from(raw)
    };
    if !expanded.is_absolute() {
        return Err(Error::validation(RELATIVE_FOLDER));
    }
    let canonical = fs::canonicalize(&expanded).map_err(|_| Error::validation(BAD_FOLDER))?;
    if !canonical.is_dir() {
        return Err(Error::validation(BAD_FOLDER));
    }
    Ok(canonical)
}

/// Canonicalize an existing project folder path, matching `paths.canonical`.
pub(crate) fn canonical_dir(path: &Path) -> Result<PathBuf, Error> {
    let text = path.to_string_lossy();
    if text.trim().is_empty() {
        return Err(Error::validation(BAD_FOLDER));
    }
    match resolve_dir(&text) {
        Ok(p) => Ok(p),
        Err(err) => {
            let trimmed = text.trim();
            if trimmed == text.as_ref() {
                Err(err)
            } else {
                resolve_dir(trimmed)
            }
        }
    }
}

pub(crate) fn fold_path(path: &str) -> String {
    #[cfg(windows)]
    {
        let path = path.replace('/', "\\").to_lowercase();
        if let Some(unc) = path.strip_prefix(r"\\?\unc\") {
            format!(r"\\{unc}")
        } else {
            path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned()
        }
    }
    #[cfg(not(windows))]
    {
        path.to_string()
    }
}

pub(crate) fn on_project(record: &AccountRecord, root: &Path) -> bool {
    let key = fold_path(&root.to_string_lossy());
    record
        .enabled
        .projects
        .iter()
        .any(|(p, enabled)| *enabled && fold_path(p) == key)
}

fn set_project(record: &mut AccountRecord, root: &Path, on: bool) {
    let key = fold_path(&root.to_string_lossy());
    let mut projects: BTreeMap<String, bool> = record
        .enabled
        .projects
        .keys()
        .filter(|p| fold_path(p) != key)
        .map(|p| (p.clone(), true))
        .collect();
    if on {
        projects.insert(root.to_string_lossy().into_owned(), true);
        record.enabled.omp_all_folders = false;
    }
    // Adding another linked project or removing the last restriction must
    // never extend a saved Chat grant to new folders.
    let old_len = record.enabled.projects.len();
    if old_len > 0 && (projects.is_empty() || projects.len() > old_len) {
        record.enabled.codex_chat_tools.clear();
        record.enabled.claude_chat_tools.clear();
        record.enabled.follows.retain(|program| !matches!(program, Program::Codex | Program::Claude));
    }
    record.enabled.projects = projects;
}
