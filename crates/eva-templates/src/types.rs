use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Category of a template in the gallery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TemplateKind {
    Chat,
    Work,
    Factory,
}

impl TemplateKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Work => "work",
            Self::Factory => "factory",
        }
    }

    pub const fn heading(self) -> &'static str {
        match self {
            Self::Chat => "Chat starters",
            Self::Work => "Work recipes",
            Self::Factory => "Code factory jobs",
        }
    }

    pub const fn all() -> [Self; 3] {
        [Self::Chat, Self::Work, Self::Factory]
    }
}

impl fmt::Display for TemplateKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for TemplateKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "chat" => Ok(Self::Chat),
            "work" => Ok(Self::Work),
            "factory" => Ok(Self::Factory),
            other => Err(format!(
                "Unknown template kind '{other}'. Use chat, work, or factory."
            )),
        }
    }
}

/// Experience / capability level of a template.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TemplateLevel {
    Chat,
    Work,
    Build,
}

impl TemplateLevel {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Work => "work",
            Self::Build => "build",
        }
    }
}

impl fmt::Display for TemplateLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for TemplateLevel {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "chat" => Ok(Self::Chat),
            "work" => Ok(Self::Work),
            "build" => Ok(Self::Build),
            other => Err(format!(
                "Unknown template level '{other}'. Use chat, work, or build."
            )),
        }
    }
}

/// How `eva templates use` turns filled words into the next step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TemplateAction {
    Chat,
    Run,
    Routine,
    Factory,
}

impl TemplateAction {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Run => "run",
            Self::Routine => "routine",
            Self::Factory => "factory",
        }
    }

    pub const fn default_for(kind: TemplateKind) -> Self {
        match kind {
            TemplateKind::Chat => Self::Chat,
            TemplateKind::Work => Self::Run,
            TemplateKind::Factory => Self::Factory,
        }
    }
}

impl fmt::Display for TemplateAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Prerequisites a template needs to run well.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateNeeds {
    #[serde(default)]
    pub packs: Vec<String>,
    #[serde(default)]
    pub plugins: Vec<String>,
    #[serde(default)]
    pub code_folder: bool,
    #[serde(default)]
    pub factory: bool,
    #[serde(default)]
    pub tool_model: bool,
}

impl TemplateNeeds {
    pub fn is_empty(&self) -> bool {
        self.packs.is_empty()
            && self.plugins.is_empty()
            && !self.code_folder
            && !self.factory
            && !self.tool_model
    }
}

/// One named placeholder in a template's starting words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateBlank {
    pub name: String,
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
}

/// A parsed and validated template definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Template {
    pub id: String,
    pub title: String,
    pub description: String,
    pub kind: TemplateKind,
    pub level: TemplateLevel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<TemplateAction>,
    #[serde(default)]
    pub needs: TemplateNeeds,
    pub words: String,
    #[serde(default)]
    pub blanks: Vec<TemplateBlank>,
}

impl Template {
    pub fn effective_action(&self) -> TemplateAction {
        self.action
            .unwrap_or_else(|| TemplateAction::default_for(self.kind))
    }
}

/// Where a loaded template came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TemplateSource {
    BuiltIn,
    User,
    UserOverridesBuiltIn,
}

impl TemplateSource {
    pub const fn overrides_built_in(self) -> bool {
        matches!(self, Self::UserOverridesBuiltIn)
    }

    pub const fn is_user(self) -> bool {
        matches!(self, Self::User | Self::UserOverridesBuiltIn)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::BuiltIn => "built-in",
            Self::User => "your template",
            Self::UserOverridesBuiltIn => "your template (replaces built-in)",
        }
    }
}

/// A template together with its source metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoadedTemplate {
    pub template: Template,
    pub source: TemplateSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
}

/// Warning recorded when a user template file in `<EVA_HOME>/templates/` cannot be loaded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoadWarning {
    pub path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    pub message: String,
}

/// Kind of prerequisite checked against the environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NeedKind {
    Pack,
    Plugin,
    CodeFolder,
    Factory,
    ToolModel,
}

/// Result of checking one template prerequisite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeedStatus {
    pub kind: NeedKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub met: bool,
    pub label: String,
    pub missing_message: String,
    pub fix_command: String,
}

/// Gallery listing entry ready for CLI or web rendering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateListing {
    pub template: Template,
    pub source: TemplateSource,
    pub overrides_built_in: bool,
    pub needs_status: Vec<NeedStatus>,
    pub ready: bool,
}

/// Rendered template output after all blanks are filled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilledTemplate {
    pub id: String,
    pub title: String,
    pub kind: TemplateKind,
    pub level: TemplateLevel,
    pub action: TemplateAction,
    pub words: String,
    pub values: BTreeMap<String, String>,
}

/// First mistake found while checking a template file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckIssue {
    pub line: usize,
    pub message: String,
}

/// Result of checking a template file or TOML string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<CheckIssue>,
}

/// Library errors with plain user-facing messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateError {
    Io(String),
    NotFound(String),
    MissingBlanks(Vec<String>),
    PreviewTooLarge,
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(msg) => f.write_str(msg),
            Self::PreviewTooLarge => f.write_str("Shorten the answers to fit a 2 MiB preview."),
            Self::NotFound(id) => write!(
                f,
                "No template with id '{id}'. Run `eva templates list` to see available templates."
            ),
            Self::MissingBlanks(names) => write!(
                f,
                "Missing value(s) for blank(s): {}. Pass --set name=value.",
                names.join(", ")
            ),
        }
    }
}

impl std::error::Error for TemplateError {}
