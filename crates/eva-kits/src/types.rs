use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

pub const ORDER: &[&str] = &[
    "general",
    "web",
    "python-data",
    "3d",
    "research-writing",
    "devops",
    "gamedev",
    "blank",
];

pub const HARNESSES: &[&str] = &["OMP", "Pi", "Claude Code", "Codex", "Hermes", "opencode"];

pub const PLATFORMS: &[(&str, &str)] = &[
    ("darwin", "macOS"),
    ("linux", "Linux"),
    ("win32", "Windows"),
];

pub const TOOLS: &[(&str, &str)] = &[("node", "npx"), ("uv", "uvx"), ("docker", "docker")];

pub const CAPS: &[&str] = &["search", "firecrawl", "blender", "desktop"];

pub const PROJECT_FILE: &str = ".eva/project.json";
pub const LEGACY_PROJECT_FILE: &str = ".agent-workbench/project.json";

pub const NO_KIT: &str = "Choose a starter kit from the list.";
pub const BAD_CHOICE: &str = "Choose the kit's skills and tools from the lists shown.";
pub const BAD_AGENT: &str = "Choose a supported agent.";
pub const BAD_PLAN: &str = "That plan holds a file Eva will not write.";
pub const NO_COMMAND: &str = "TODO: add the command";

pub const SCAN_DEPTH: usize = 2;
pub const SCAN_CAP: usize = 5000;
pub const MAX_KIT: usize = 256 * 1024;
pub const MAX_PACKAGE: usize = 1 << 20;
pub const MAX_KIT_FILE: usize = 32 * 1024;
pub const MAX_RULES: usize = 24;
pub const MAX_NESTING: usize = 3;
pub const MAX_SKILLS: usize = 6;
pub const MAX_SERVERS: usize = 12;
pub const MAX_SKILL_FILES: usize = 8;
pub const MAX_BODY_LINES: usize = 500;

pub const MAX_PROJECT: usize = 256 * 1024;
pub const MAX_PROJECT_SERVERS: usize = 32;
pub const MAX_TEXT: usize = 1 << 20;
pub const MAX_FILES: usize = 64;
pub const MAX_FILE: usize = 64 * 1024;
pub const MAX_DIFF: usize = 20_000;
pub const DIFF_WORK: usize = 2_000_000;
pub const MAX_LEVELS: usize = 32;
pub const CODEX_DOC_CAP: usize = 32_768;
pub const HERMES_CHAR_FLOOR: usize = 20_000;
pub const LINE_GUIDE: usize = 200;
pub const CLAUDE_AGENTS_MD: (u32, u32, u32) = (2, 1, 277);

/// Error returned when a kit, skill, folder, or plan request is invalid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KitError(pub String);

impl KitError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    pub fn message(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for KitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for KitError {}

/// A validated detection or conditional rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Rule {
    File {
        file: String,
    },
    Dir {
        dir: String,
    },
    Glob {
        glob: String,
    },
    PackageDep {
        package_dep: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_major: Option<u64>,
    },
    Mostly {
        mostly: Vec<String>,
        share: f64,
        min_files: u64,
    },
    All {
        all: Vec<Rule>,
    },
    Any {
        any: Vec<Rule>,
    },
    None {
        none: Vec<Rule>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DetectRules {
    pub strong: Vec<Rule>,
    pub weak: Vec<Rule>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkillSpec {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<Rule>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillMeta {
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformCommand {
    pub command: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PlatformsSpec {
    List(Vec<String>),
    PerSystem(BTreeMap<String, PlatformCommand>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledCheck {
    pub app: String,
    pub paths: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServerEntry {
    pub name: String,
    pub label: String,
    pub publisher: String,
    pub source: String,
    pub license: String,
    pub version: String,
    pub checked: String,
    pub transport: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env_from: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub header_env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bearer_env: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platforms: Option<PlatformsSpec>,
    #[serde(default)]
    pub requires: Vec<String>,
    pub default: bool,
    pub network: String,
    pub warning: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<Rule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<InstalledCheck>,
    #[serde(default)]
    pub runs_code: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuiltinEntry {
    pub builtin: String,
    pub label: String,
    pub default: bool,
    pub network: String,
    pub warning: String,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<Rule>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum McpEntry {
    Builtin(BuiltinEntry),
    Server(ServerEntry),
}

impl McpEntry {
    pub fn ident(&self) -> String {
        match self {
            McpEntry::Builtin(b) => format!("builtin:{}", b.builtin),
            McpEntry::Server(s) => s.name.clone(),
        }
    }

    pub fn is_per_system(&self) -> bool {
        matches!(
            self,
            McpEntry::Server(ServerEntry {
                platforms: Some(PlatformsSpec::PerSystem(_)),
                ..
            })
        )
    }

    pub fn requires(&self) -> &[String] {
        match self {
            McpEntry::Builtin(b) => &b.requires,
            McpEntry::Server(s) => &s.requires,
        }
    }

    pub fn is_default(&self) -> bool {
        match self {
            McpEntry::Builtin(b) => b.default,
            McpEntry::Server(s) => s.default,
        }
    }

    pub fn when(&self) -> Option<&Rule> {
        match self {
            McpEntry::Builtin(b) => b.when.as_ref(),
            McpEntry::Server(s) => s.when.as_ref(),
        }
    }
}

/// A fully loaded and validated starter kit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Kit {
    pub schema: u32,
    pub id: String,
    pub label: String,
    pub summary: String,
    pub works_with: String,
    pub version: String,
    pub priority: u32,
    pub detect: DetectRules,
    pub skills: Vec<SkillSpec>,
    pub mcp: Vec<McpEntry>,
    pub agents_md: String,
    pub skill_files: BTreeMap<String, BTreeMap<String, String>>,
    pub skill_meta: BTreeMap<String, SkillMeta>,
}

/// Summary of a skill inside a kit (name + front-matter description).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillSummary {
    pub name: String,
    pub description: String,
}

/// A single loaded skill with its front-matter metadata and all relative files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillData {
    pub name: String,
    pub description: String,
    pub files: BTreeMap<String, String>,
}

/// Public summary of an MCP entry (server or built-in) for listing and planning.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builtin: Option<String>,
    pub label: String,
    pub publisher: String,
    pub license: String,
    pub version: String,
    pub checked: String,
    pub transport: String,
    pub summary: String,
    pub requires: Vec<String>,
    pub default: bool,
    pub network: String,
    pub warning: String,
    pub source: String,
    pub needs: Vec<String>,
    pub note: String,
    pub runs_code: bool,
    pub available: bool,
    pub installed: bool,
}

/// Public summary of a starter kit returned by `list_kits`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KitSummary {
    pub id: String,
    pub label: String,
    pub summary: String,
    pub works_with: String,
    pub version: String,
    pub agents_md_lines: usize,
    pub skills: Vec<SkillSummary>,
    pub mcp: Vec<McpRow>,
}

/// Result of scanning a workspace folder to suggest a starter kit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectResult {
    pub suggested: String,
    pub alternatives: Vec<String>,
    pub evidence: BTreeMap<String, Vec<String>>,
    pub scanned: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlanAction {
    Create,
    Update,
    Skip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlanItemKind {
    Instructions,
    Pointer,
    Skill,
    Mcp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanItem {
    pub path: String,
    pub kind: PlanItemKind,
    pub action: PlanAction,
    pub reason: String,
    pub diff: String,
    pub content: String,
    pub sha_before: String,
    pub sha_after: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanSkillRow {
    pub name: String,
    pub description: String,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanServerRow {
    #[serde(flatten)]
    pub row: McpRow,
    pub selected: bool,
    pub missing: Vec<String>,
}

/// Options for planning what a kit would write into a workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanOptions {
    #[serde(default)]
    pub servers: Option<Vec<String>>,
    #[serde(default)]
    pub skills: Option<Vec<String>>,
    #[serde(default)]
    pub cli_version: String,
}

/// Preview plan of every file and MCP entry a starter kit would write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub id: String,
    pub workspace: String,
    pub harness: String,
    pub kit: String,
    pub items: Vec<PlanItem>,
    pub warnings: Vec<String>,
    pub agents_md: String,
    pub skills: Vec<PlanSkillRow>,
    pub servers: Vec<PlanServerRow>,
    pub builtins: BTreeMap<String, bool>,
}
