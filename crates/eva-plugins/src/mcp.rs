//! Bridge from added plugin accounts and vault secrets to `eva-mcp` configurations,
//! advisory read-only tool helpers, and model-facing catalogue lines.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use eva_mcp::{Limits, PluginConfig, SecretValue, Timeouts, TransportConfig};

use crate::catalog::{
    bearer_slot, expand_local_path, is_native_script, placeholder_slot, FieldKind, FieldSpec,
    ServiceEntry, ServiceReach, Transport,
};
use crate::launch::{FreehandAcpServer, FreehandNameValue};
use crate::my_chrome;
use crate::own_services::{self, is_own_service};
use crate::store::{find_account, AccountRecord, PluginStore};
use crate::vault::{get_secret, Vault};
use crate::Error;

/// Keep setup checks and connection failures consistent for remote viewers.
pub(crate) fn missing_program_hint(service: &str, program: &str) -> String {
    if program == "neptune-memory" {
        return crate::neptune::MISSING.into();
    }
    // The bundled command resolves beside Eva and never falls back to PATH.
    if program == "eva" || program.is_empty() || Path::new(program).is_absolute() {
        return format!(
            "{service} needs the program eva. Check that it is still in its folder on the computer running Eva."
        );
    }
    let tools = match program {
        "node" | "npx" => "node and npx",
        "uv" | "uvx" => "uv and uvx",
        other => other,
    };
    format!(
        "{service} needs {program} installed on the computer running Eva. Check Eva's PATH for {tools}."
    )
}

/// Checks whether a local program needed by a plugin (e.g. `node`, `uv`, `python`) is installed.
pub trait ProgramLookup {
    /// Return `true` if `program` is available to run on this computer.
    fn exists(&self, program: &str) -> bool;
}

impl ServiceEntry {
    /// Find the first missing prerequisite without launching software or reading a key.
    /// A runtime on PATH does not guarantee its package launcher is installed too.
    pub fn missing_launcher(&self, programs: &dyn ProgramLookup) -> Option<&str> {
        let Some(crate::ServerTemplate::Stdio { command, .. }) = &self.server else {
            return None;
        };
        // Check the runtime and its launcher together before secondary
        // prerequisites such as Git for a uvx source install.
        let mut needs = self.needs().iter().map(String::as_str);
        needs.next()
            .into_iter()
            .chain(std::iter::once(command.as_str()))
            .chain(needs)
            .find(|name| !programs.exists(&crate::catalog::bundled_command(name)))
    }
}

/// Real system lookup checking explicit paths and the current `PATH` environment variable.
#[derive(Debug, Default, Clone, Copy)]
pub struct PathLookup;

impl ProgramLookup for PathLookup {
    fn exists(&self, program: &str) -> bool {
        if program.is_empty() {
            return false;
        }
        if matches!(program, "gh" | "ntn") {
            return crate::vendor_cli::launcher(program).is_some();
        }
        if program == "neptune-memory" {
            return crate::neptune::installed();
        }
        let path = Path::new(program);
        if path.is_absolute() || program.contains('/') || program.contains('\\') {
            return is_executable_file(path);
        }
        let Some(path_var) = std::env::var_os("PATH") else {
            return false;
        };
        #[cfg(windows)]
        if program.eq_ignore_ascii_case("npm") {
            return crate::adapter::npm_available();
        }
        #[cfg(windows)]
        if program.eq_ignore_ascii_case("npx") {
            return eva_mcp::windows_npx_available(std::env::split_paths(&path_var));
        }
        for dir in std::env::split_paths(&path_var) {
            if check_in_dir(&dir, program) {
                return true;
            }
        }
        false
    }
}

fn check_in_dir(dir: &Path, program: &str) -> bool {
    let candidate = dir.join(program);
    if is_executable_file(&candidate) {
        return true;
    }
    #[cfg(windows)]
    {
        let pathext = std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".to_string());
        for ext in pathext.split(';').filter(|s| !s.is_empty()) {
            let mut name = std::path::PathBuf::from(program);
            let ext_trimmed = ext.trim_start_matches('.');
            name.set_extension(ext_trimmed);
            if is_executable_file(&dir.join(name)) {
                return true;
            }
        }
    }
    false
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// In-memory program lookup for tests.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FakeProgramLookup {
    installed: BTreeSet<String>,
}

impl FakeProgramLookup {
    /// Create a lookup reporting the given program names as installed.
    pub fn new(programs: &[&str]) -> Self {
        Self {
            installed: programs.iter().map(|s| (*s).to_string()).collect(),
        }
    }

    /// Create a lookup reporting no programs installed.
    pub fn empty() -> Self {
        Self::default()
    }
}

impl ProgramLookup for FakeProgramLookup {
    fn exists(&self, program: &str) -> bool {
        self.installed.contains(program)
    }
}

/// Format one short catalogue line for the model from a service entry.
///
/// Contains only the service identifier and one-sentence summary — never an account
/// label, account name, URL, or secret. Returns `None` for entries that are not tool servers.
pub fn model_catalogue_line(entry: &ServiceEntry) -> Option<String> {
    if entry.transport == Transport::None {
        return None;
    }
    let summary = entry.summary.trim();
    if summary.is_empty() {
        Some(entry.id.clone())
    } else {
        Some(format!("{}: {summary}", entry.id))
    }
}

impl<V: Vault> PluginStore<V> {
    /// Build an `eva-mcp` [`PluginConfig`] for an added account using the system `PATH` lookup.
    pub fn mcp_config_system(&self, account_id: &str) -> Result<PluginConfig, Error> {
        self.mcp_config(account_id, &PathLookup)
    }

    /// Build an `eva-mcp` [`PluginConfig`] for an added account, reading its secrets from the
    /// vault at this moment and placing them only in the named environment variables or headers.
    ///
    /// Fails with a plain sentence when:
    /// - the entry is not a tool server (`ErrorKind::NotToolServer`),
    /// - a required key or setting is missing (`ErrorKind::MissingKey`), or
    /// - a required local program is not installed (`ErrorKind::MissingProgram`).
    pub fn mcp_config(
        &self,
        account_id: &str,
        programs: &dyn ProgramLookup,
    ) -> Result<PluginConfig, Error> {
        self.open_config(account_id, programs, false)
    }

    /// The same for a program that gets the server itself, so that Eva cannot ask there.
    pub fn direct_mcp_config(&self, account_id: &str, programs: &dyn ProgramLookup) -> Result<PluginConfig, Error> {
        self.open_config(account_id, programs, true)
    }

    fn open_config(&self, account_id: &str, programs: &dyn ProgramLookup, direct: bool) -> Result<PluginConfig, Error> {
        let accounts = self.load_accounts()?;
        let record = find_account(&accounts, account_id)?;
        if record.service == my_chrome::SERVICE {
            return Err(Error::validation(my_chrome::EVA_ONLY));
        }
        if record.enabled.paused {
            return Err(Error::validation(format!("{} is off. Switch it on in Plugins to use it.", record.label)));
        }
        self.config_of(account_id, programs, direct)
    }

    /// The same, including the person's own signed-in Chrome.
    ///
    /// Only for a caller that lists tools without calling one, that asks a
    /// person before each call and refuses when nobody answers, or that reads
    /// the listed websites of a routine whose owner chose this browser for it.
    pub fn attended_mcp_config(
        &self,
        account_id: &str,
        programs: &dyn ProgramLookup,
    ) -> Result<PluginConfig, Error> {
        self.config_of(account_id, programs, false)
    }

    fn config_of(&self, account_id: &str, programs: &dyn ProgramLookup, direct: bool) -> Result<PluginConfig, Error> {
        let accounts = self.load_accounts()?;
        let record = find_account(&accounts, account_id)?;
        let entry = record.entry(self.catalog()).ok_or_else(Error::no_service)?;

        if direct && crate::inbox::private_reader(&entry.id) {
            return Err(Error::validation("Use the Eva tool bridge to read mail. Direct program access is unavailable."));
        }
        let reach = entry.reach(if direct { record.reads_only_elsewhere() } else { record.read_only });
        if matches!(reach, ServiceReach::NotAToolServer) {
            return Err(Error::not_tool_server(format!(
                "{} is not a tool server and cannot be connected as a plugin.",
                entry.label
            )));
        }

        // Check required keys and settings up front with plain sentences.
        for field in &entry.fields {
            if !field.required {
                continue;
            }
            if field.secret {
                if record.has.get(&field.slot).copied() != Some(true) {
                    return Err(Error::missing_key(format!(
                        "{} needs its {} saved before it can connect.",
                        entry.label, field.label
                    )));
                }
            } else if record
                .fields
                .get(&field.slot)
                .is_none_or(|v| v.is_empty())
            {
                return Err(Error::missing_key(format!(
                    "{} needs its {} filled in before it can connect.",
                    entry.label, field.label
                )));
            }
        }

        let fields_by_slot: BTreeMap<&str, &FieldSpec> = entry
            .fields
            .iter()
            .map(|f| (f.slot.as_str(), f))
            .collect();

        // Fields can also stand inside the command or the address of a server the person added.
        let mut hidden = Vec::new();
        let mut inside = BTreeMap::new();
        if is_own_service(&entry.id) {
            for field in &entry.fields {
                let value = if field.secret {
                    self.fetch_secret_for_mcp(record, entry, field)?.unwrap_or_default()
                } else {
                    resolve_non_secret_field(record, field)
                };
                inside.insert(field.slot.as_str(), (field.secret, value));
            }
        }

        let transport = match reach {
            ServiceReach::NotAToolServer => unreachable!("handled above"),
            ServiceReach::Local {
                command,
                mut args,
                env,
                ..
            } => {
                let mut command = crate::catalog::bundled_command(&command);
                let adapter = self.adapter_state(entry);
                if let Some(issue) = adapter.issue() {
                    return Err(Error::missing_program(issue));
                }
                if let Some(program) = adapter.missing_launcher(programs) {
                    return Err(Error::missing_program(missing_program_hint(&entry.label, program)));
                }

                crate::store::check_blender_program(record, programs)?;

                if command == "python"
                    && args.first().is_some_and(|a| is_native_script(a))
                {
                    if let Some(root) = self.native_root() {
                        if let Ok(resolved) = root.join(&args[0]).canonicalize() {
                            args[0] = resolved.to_string_lossy().into_owned();
                        }
                    }
                }

                let mut plain_env = BTreeMap::new();
                let mut secret_env = BTreeMap::new();

                for (key, text) in env {
                    if let Some(slot) = placeholder_slot(&text) {
                        let Some(field) = fields_by_slot.get(slot).copied() else {
                            continue;
                        };
                        if field.secret {
                            if let Some(secret) = self.fetch_secret_for_mcp(record, entry, field)? {
                                secret_env.insert(key, SecretValue::new(secret));
                            }
                        } else {
                            let val = resolve_non_secret_field(record, field);
                            if !val.is_empty() {
                                plain_env.insert(key, val);
                            }
                        }
                    } else {
                        plain_env.insert(key, text);
                    }
                }

                if entry.id == my_chrome::SERVICE {
                    plain_env.extend(my_chrome::folder_env());
                }
                adapter.configure(&mut command, &mut args, &mut plain_env, self.data_dir(), record.managed_browser)?;
                for arg in &mut args {
                    *arg = own_services::fill(arg, |slot| {
                        let (secret, value) = inside.get(slot)?;
                        if *secret {
                            hidden.push(SecretValue::new(value.clone()));
                        }
                        Some(value.into())
                    });
                }
                TransportConfig::Stdio {
                    command,
                    args,
                    env: plain_env,
                    secret_env,
                }
            }
            ServiceReach::Hosted { url, headers } => {
                let mut plain_headers = BTreeMap::new();
                let mut secret_headers = BTreeMap::new();

                for (header, text) in headers {
                    let b_slot = if header == "Authorization" {
                        bearer_slot(&text)
                    } else {
                        None
                    };
                    if let Some(slot) = b_slot {
                        let Some(field) = fields_by_slot.get(slot).copied() else {
                            continue;
                        };
                        if let Some(secret) = self.fetch_secret_for_mcp(record, entry, field)? {
                            secret_headers
                                .insert(header, SecretValue::new(format!("Bearer {secret}")));
                        }
                    } else if let Some(slot) = placeholder_slot(&text) {
                        let Some(field) = fields_by_slot.get(slot).copied() else {
                            continue;
                        };
                        if field.secret {
                            if let Some(secret) = self.fetch_secret_for_mcp(record, entry, field)? {
                                secret_headers.insert(header, SecretValue::new(secret));
                            }
                        } else {
                            let val = resolve_non_secret_field(record, field);
                            if !val.is_empty() {
                                plain_headers.insert(header, val);
                            }
                        }
                    } else {
                        plain_headers.insert(header, text);
                    }
                }

                let url = own_services::fill(&url, |slot| {
                    let (secret, value) = inside.get(slot)?;
                    let encoded: String = url::form_urlencoded::byte_serialize(value.as_bytes()).collect();
                    if *secret {
                        hidden.extend([SecretValue::new(value.clone()), SecretValue::new(encoded.clone())]);
                    }
                    Some(encoded.into())
                });
                TransportConfig::Http {
                    url,
                    headers: plain_headers,
                    secret_headers,
                }
            }
        };

        let config = PluginConfig {
            id: record.name.clone(),
            summary: entry.summary.clone(),
            known_tool_count: None,
            transport,
            timeouts: Timeouts {
                shutdown: if entry.id == my_chrome::SERVICE { my_chrome::CLOSE_WAIT } else { Timeouts::default().shutdown },
                ..Timeouts::default()
            },
            limits: Limits::default(),
            hidden,
        };

        config.validate().map_err(|e| {
            Error::validation(format!(
                "Plugin configuration for {} is not valid: {e}",
                entry.label
            ))
        })?;

        Ok(config)
    }

    /// Return one short catalogue line per added tool-server plugin for the model's
    /// on-demand loading.
    ///
    /// Uses only the catalogue service ID and one-sentence summary (deduplicated per
    /// service, in catalogue order). Never reads the vault and never includes any
    /// account label, account name, or address.
    pub fn model_catalogue_lines(&self) -> Result<Vec<String>, Error> {
        let accounts = self.load_accounts()?;
        let added_services: BTreeSet<&str> =
            accounts.values().map(|r| r.service.as_str()).collect();
        let mut lines = Vec::new();
        for entry in self.catalog().entries() {
            if added_services.contains(entry.id.as_str()) {
                if let Some(line) = model_catalogue_line(entry) {
                    lines.push(line);
                }
            }
        }
        Ok(lines)
    }

    fn fetch_secret_for_mcp(
        &self,
        record: &AccountRecord,
        entry: &ServiceEntry,
        field: &FieldSpec,
    ) -> Result<Option<String>, Error> {
        if record.has.get(&field.slot).copied() != Some(true) {
            return Ok(None);
        }
        let value = get_secret(self.vault(), &record.id, &field.slot)?;
        match value {
            Some(v) if !v.is_empty() => self.to_send(record, &field.slot, v).map(Some),
            _ => Err(Error::missing_key(crate::store::unavailable_key(
                &field.label, &entry.label,
            ))),
        }
    }
}

/// Convert an `eva-mcp` [`PluginConfig`] (including any resolved secret env/headers) into a
/// FreeHand ACP `mcpServers` entry (`{ name, type: "stdio"|"http", ... }`) suitable for passing
/// over private ACP `session/new` / `session/load` stdio pipes.
///
/// Never write the returned entry to disk or logs because it carries resolved secret values.
pub fn freehand_acp_entry_from_config(config: &PluginConfig) -> FreehandAcpServer {
    match &config.transport {
        TransportConfig::Stdio {
            command,
            args,
            env,
            secret_env,
        } => {
            let mut merged: BTreeMap<String, String> = env.clone();
            for (k, v) in secret_env {
                merged.insert(k.clone(), v.expose().to_string());
            }
            FreehandAcpServer::Stdio {
                name: config.id.clone(),
                command: command.clone(),
                args: args.clone(),
                env: merged
                    .into_iter()
                    .map(|(name, value)| FreehandNameValue { name, value })
                    .collect(),
            }
        }
        TransportConfig::Http {
            url,
            headers,
            secret_headers,
        } => {
            let mut merged: BTreeMap<String, String> = headers.clone();
            for (k, v) in secret_headers {
                merged.insert(k.clone(), v.expose().to_string());
            }
            FreehandAcpServer::Http {
                name: config.id.clone(),
                url: url.clone(),
                headers: merged
                    .into_iter()
                    .map(|(name, value)| FreehandNameValue { name, value })
                    .collect(),
            }
        }
    }
}

fn resolve_non_secret_field(record: &AccountRecord, field: &FieldSpec) -> String {
    let text = record
        .fields
        .get(&field.slot)
        .map(String::as_str)
        .unwrap_or("");
    if text.is_empty() {
        return String::new();
    }
    if field.kind == FieldKind::Path {
        expand_local_path(text, &|k| std::env::var(k).ok(), None).unwrap_or_default()
    } else {
        text.to_string()
    }
}
