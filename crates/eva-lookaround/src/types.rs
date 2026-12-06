//! Serializable report types for `eva-lookaround`.

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Stable JSON schema version for [`LookReport`].
pub const SCHEMA_VERSION: u32 = 1;

/// Default maximum number of files inspected before stopping.
pub const DEFAULT_MAX_FILES: usize = 5_000;

/// Default maximum wall-clock duration for scanning a folder.
pub const DEFAULT_MAX_DURATION: Duration = Duration::from_secs(5);

/// Default maximum bytes read from the start of a single file.
pub const DEFAULT_MAX_READ_BYTES: usize = 64 * 1024;

/// Default byte threshold above which a file is flagged as very large (1 MiB).
pub const DEFAULT_LARGE_FILE_BYTES: u64 = 1024 * 1024;

/// Options controlling read-only inspection limits.
#[derive(Clone, Debug)]
pub struct LookOptions {
    pub max_files: usize,
    pub max_duration: Duration,
    pub max_read_bytes: usize,
    pub large_file_bytes: u64,
}

impl Default for LookOptions {
    fn default() -> Self {
        Self {
            max_files: DEFAULT_MAX_FILES,
            max_duration: DEFAULT_MAX_DURATION,
            max_read_bytes: DEFAULT_MAX_READ_BYTES,
            large_file_bytes: DEFAULT_LARGE_FILE_BYTES,
        }
    }
}

/// Failure when the target folder cannot be inspected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LookError {
    NotFound(String),
    NotADirectory(String),
    Unreadable(String),
}

impl fmt::Display for LookError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LookError::NotFound(path) => write!(f, "Folder does not exist: {path}."),
            LookError::NotADirectory(path) => write!(f, "Path is not a folder: {path}."),
            LookError::Unreadable(path) => write!(f, "Folder could not be read: {path}."),
        }
    }
}

impl std::error::Error for LookError {}

/// Complete read-only survey of a folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LookReport {
    pub schema_version: u32,
    pub folder: String,
    pub languages: Vec<LanguageStat>,
    pub build_tools: Vec<BuildTool>,
    pub ci_files: Vec<CiFile>,
    pub agent_rules: Vec<AgentRuleFile>,
    pub size: SizeSummary,
    pub git: GitSummary,
    pub risks: Vec<Risk>,
    pub limits: LimitNotice,
    pub proposed_check: ProposedCheck,
}

/// File and line counts for one programming language.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanguageStat {
    pub name: String,
    pub files: usize,
    pub lines: usize,
    pub evidence: Vec<String>,
}

/// How certain Eva is about a detected command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Certainty {
    /// Declared directly in a project file (for example `package.json` scripts or `Makefile`).
    Stated,
    /// The build tool's standard default command.
    Usual,
}

/// A command that would test, lint, or build the project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckCommand {
    pub command: String,
    pub certainty: Certainty,
    pub evidence: Vec<String>,
}

/// A detected build tool and its inferred commands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildTool {
    pub name: String,
    pub test: Option<CheckCommand>,
    pub lint: Option<CheckCommand>,
    pub build: Option<CheckCommand>,
    pub evidence: Vec<String>,
}

/// Commands found in a CI workflow file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CiFile {
    pub path: String,
    pub commands: Vec<String>,
    pub evidence: Vec<String>,
}

/// An existing coding-agent rules file found in the folder tree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRuleFile {
    pub path: String,
    pub bytes: u64,
    pub lines: usize,
}

/// File count, line count, and largest files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SizeSummary {
    pub files: usize,
    pub lines: usize,
    pub bytes: u64,
    pub largest_files: Vec<FileSizeEntry>,
}

/// Size metadata for a single file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSizeEntry {
    pub path: String,
    pub bytes: u64,
    pub lines: usize,
}

/// Read-only git repository summary (remote credentials are never retained).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitSummary {
    pub is_repo: bool,
    pub branch: Option<String>,
    pub clean: Option<bool>,
    pub commits: Option<u64>,
    pub has_remote: bool,
    pub remote_hosts: Vec<String>,
    pub evidence: Vec<String>,
}

/// Category of a detected repository risk.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskKind {
    SecretFile,
    SecretPattern,
    LargeFile,
    Submodule,
    NoTestsFound,
}

/// A potential risk found during inspection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Risk {
    pub kind: RiskKind,
    pub summary: String,
    pub evidence: Vec<String>,
}

/// Record of whether file or time limits stopped the walk early.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitNotice {
    pub hit: bool,
    pub reason: Option<String>,
    pub files_seen: usize,
    pub max_files: usize,
    pub max_duration_ms: u64,
    pub not_looked_at: Vec<String>,
}

/// Smallest ordered list of commands proposed to verify a change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposedCheck {
    pub commands: Vec<String>,
    pub reason: String,
    pub evidence: Vec<String>,
}
