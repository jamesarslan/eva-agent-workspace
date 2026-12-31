//! Plugins: MCP service catalogue, named accounts, vault-backed secrets, and launch planning.
#![forbid(unsafe_code)]

use std::fmt;

pub mod access;
mod adapter;
pub mod catalog;
pub mod connect;
pub mod firecrawl_local;
pub mod github;
pub mod inbox;
pub mod known;
pub mod launch;
pub mod mcp;
pub mod my_chrome;
pub mod neptune;
pub mod notion;
mod own_services;
pub mod profiles;
pub mod openrouter;
pub mod sign_ins;
pub mod skill_check;
pub mod sort;
pub mod store;
pub mod vault;
pub mod vendor_cli;

pub use adapter::AdapterState;
pub use adapter::{desktop, headless, sign_in_browser};
pub use adapter::{stop_installations, Installing, Progress, Step};
pub use adapter::browser::{BrowserAction, BrowserSetup};
pub use catalog::{
    expand_local_path, harnesses, is_local_path, AuthKind, Catalog, FieldKind, FieldSpec, Harness,
    HarnessInfo, ModeOption, ServerTemplate, ServiceEntry, ServiceReach, ServiceView, Transport,
    DEFAULT_CATALOG_JSON,
};
pub use launch::{
    render_codex, render_freehand_acp, render_freehand_acp_resolved, render_freehand_config,
    render_mcp_dialect_json, render_mcp_json, secret_env_var, FreehandAcpServer,
    FreehandNameValue, LaunchPlan, LaunchRow, LaunchSecrets, McpDialect, McpServerEntry,
    RowStatus, SecretString, ServerSpec, SkippedServer,
};
pub use mcp::{
    freehand_acp_entry_from_config, model_catalogue_line,
    FakeProgramLookup, PathLookup, ProgramLookup,
};
pub use own_services::{is_own_service, OWN_SERVICES_FILE};
pub use store::{
    AccountEnabled, AccountReadiness, AccountRecord, AccountView, CopyResult, DeleteResult,
    OnlyFor, PluginStore, PluginSummary, Program, ProjectStatus, SkippedAccount, TestedInfo,
};
pub use vault::{
    is_headless_vault_error, split_chunks, ChainedVault, FileVault, HostVault, MemoryVault, PatientVault,
    SystemVault, UnavailableVault, Vault, VaultError, WithFile, FILE_VAULT_NAME,
};
pub use skill_check::{validate_skill_dir, SkillValidationReport};

/// Service name used when storing entries in the credential vault.
pub const VAULT_SERVICE: &str = "Agent Workbench";

/// Filename for persisted account metadata (never contains secrets).
pub const STORE_FILE: &str = "integrations.json";

/// Prefix used for split vault entries.
pub const SPLIT_MARK: &str = "aw-split:";

/// Maximum UTF-16 code units per split vault chunk.
pub const SPLIT_PART: usize = 1000;

/// Maximum number of chunks per split vault entry.
pub const SPLIT_MAX_PARTS: usize = 24;

/// Maximum length of a secret value in Unicode scalar values.
pub const MAX_SECRET: usize = 16384;

/// Maximum size of `integrations.json` in bytes (4 MiB).
pub const MAX_STORE: usize = 4 << 20;

/// Maximum number of named accounts kept in one store.
pub const MAX_ACCOUNTS: usize = 500;

/// User-facing error messages matching the reference workbench.
pub const NO_SERVICE: &str = "Choose a service from the Plugins catalogue.";
pub const NO_ACCOUNT: &str = "This account no longer exists. Refresh the list.";
pub const BAD_AGENT: &str = "Choose a supported agent.";
pub const DAMAGED: &str = "The Plugins list in the data folder (integrations.json) cannot be read. \
    Move that file aside, then add your accounts again.";
pub const BAD_CATALOG: &str =
    "The Plugins catalogue of this build cannot be read. Install Eva again.";
pub const NO_VAULT: &str = "This computer has no usable system credential vault, so Workbench will not keep the secret. \
    Turn on the system vault, then save the account again.";
pub const VAULT_FAILED: &str = "The system credential vault refused the request. \
    Unlock it or restart Eva, then try again.";

/// Machine-readable category for [`Error`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    BadCatalog,
    NoService,
    NoAccount,
    BadAgent,
    DamagedStore,
    NoVault,
    VaultFailed,
    Validation,
    Conflict,
    NotToolServer,
    MissingKey,
    MissingProgram,
}

/// Error returned by `eva-plugins` operations. Never contains secret values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    kind: ErrorKind,
    message: String,
}

impl Error {
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub(crate) fn bad_catalog() -> Self {
        Self {
            kind: ErrorKind::BadCatalog,
            message: BAD_CATALOG.to_string(),
        }
    }

    pub(crate) fn no_service() -> Self {
        Self {
            kind: ErrorKind::NoService,
            message: NO_SERVICE.to_string(),
        }
    }

    pub(crate) fn no_account() -> Self {
        Self {
            kind: ErrorKind::NoAccount,
            message: NO_ACCOUNT.to_string(),
        }
    }

    pub(crate) fn not_shared(name: &str) -> Self {
        Self {
            kind: ErrorKind::NoAccount,
            message: format!(
                "No '{}' account is shared with OMP. In Plugins, open the account, select the tools in the OMP column of Choose Chat tools, save, then try again.",
                name.trim()
            ),
        }
    }

    pub(crate) fn bad_agent() -> Self {
        Self {
            kind: ErrorKind::BadAgent,
            message: BAD_AGENT.to_string(),
        }
    }

    pub(crate) fn damaged() -> Self {
        Self {
            kind: ErrorKind::DamagedStore,
            message: DAMAGED.to_string(),
        }
    }

    pub(crate) fn no_vault() -> Self {
        Self {
            kind: ErrorKind::NoVault,
            message: NO_VAULT.to_string(),
        }
    }

    pub(crate) fn vault_failed() -> Self {
        Self {
            kind: ErrorKind::VaultFailed,
            message: VAULT_FAILED.to_string(),
        }
    }

    pub(crate) fn validation(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Validation,
            message: message.into(),
        }
    }

    pub(crate) fn conflict(message: &str) -> Self {
        Self {
            kind: ErrorKind::Conflict,
            message: message.to_owned(),
        }
    }

    pub(crate) fn not_tool_server(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::NotToolServer,
            message: message.into(),
        }
    }

    pub(crate) fn missing_key(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::MissingKey,
            message: message.into(),
        }
    }

    pub(crate) fn missing_program(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::MissingProgram,
            message: message.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}
