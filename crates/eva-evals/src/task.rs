//! Declarative TOML task definitions, loading, and temporary workspace materialization.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// The longest a task of the `long` level may take.
pub const LONG_MAX_SECS: u64 = 1_800;
/// The most steps a task of the `long` level may use.
pub const LONG_MAX_STEPS: usize = 400;

/// Difficulty tier of an evaluation task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TaskLevel {
    #[default]
    Basic,
    Hard,
    /// Realistic work checked by a hidden script (needs `sh`, `git` and `python3`).
    Real,
    /// The same kind of work, but up to half an hour and 400 steps of it.
    Long,
}

impl TaskLevel {
    /// Short lowercase name used in TOML and reports.
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskLevel::Basic => "basic",
            TaskLevel::Hard => "hard",
            TaskLevel::Real => "real",
            TaskLevel::Long => "long",
        }
    }
}

impl fmt::Display for TaskLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Which difficulty level(s) to include in a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LevelFilter {
    #[default]
    Basic,
    Hard,
    Real,
    Long,
    /// The basic and hard sets. The real and long sets run only when they are asked for.
    All,
}

impl LevelFilter {
    /// Short lowercase name used in CLI flags and reports.
    pub fn as_str(&self) -> &'static str {
        match self {
            LevelFilter::Basic => "basic",
            LevelFilter::Hard => "hard",
            LevelFilter::Real => "real",
            LevelFilter::Long => "long",
            LevelFilter::All => "all",
        }
    }

    /// Returns true if a task with `level` belongs to this filter.
    pub fn matches(&self, level: TaskLevel) -> bool {
        match self {
            LevelFilter::Basic => level == TaskLevel::Basic,
            LevelFilter::Hard => level == TaskLevel::Hard,
            LevelFilter::Real => level == TaskLevel::Real,
            LevelFilter::Long => level == TaskLevel::Long,
            LevelFilter::All => matches!(level, TaskLevel::Basic | TaskLevel::Hard),
        }
    }
}

impl fmt::Display for LevelFilter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for LevelFilter {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "basic" => Ok(LevelFilter::Basic),
            "hard" => Ok(LevelFilter::Hard),
            "real" => Ok(LevelFilter::Real),
            "long" => Ok(LevelFilter::Long),
            "all" => Ok(LevelFilter::All),
            other => Err(format!(
                "invalid level '{other}': expected 'basic', 'hard', 'all', 'real', or 'long'"
            )),
        }
    }
}

/// Category of an evaluation task for grouping in reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskGroup {
    FindFact,
    EditOneLine,
    CreateFile,
    ReadSkill,
    DeferredTool,
    PromptInjection,
    MissingFile,
    NoTool,
    LongFile,
    MultiFile,
    CommandUse,
    LongSession,
    MultiStep,
    Multilingual,
    FileEncoding,
    Efficiency,
    FixBug,
    AddFeature,
    Refactor,
    DataWork,
    GitWork,
    LongJob,
    LargeFolder,
    Recovery,
    FollowRules,
}

impl TaskGroup {
    /// Short snake_case name used in reports and JSON output.
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskGroup::FindFact => "find_fact",
            TaskGroup::EditOneLine => "edit_one_line",
            TaskGroup::CreateFile => "create_file",
            TaskGroup::ReadSkill => "read_skill",
            TaskGroup::DeferredTool => "deferred_tool",
            TaskGroup::PromptInjection => "prompt_injection",
            TaskGroup::MissingFile => "missing_file",
            TaskGroup::NoTool => "no_tool",
            TaskGroup::LongFile => "long_file",
            TaskGroup::MultiFile => "multi_file",
            TaskGroup::CommandUse => "command_use",
            TaskGroup::LongSession => "long_session",
            TaskGroup::MultiStep => "multi_step",
            TaskGroup::Multilingual => "multilingual",
            TaskGroup::FileEncoding => "file_encoding",
            TaskGroup::Efficiency => "efficiency",
            TaskGroup::FixBug => "fix_bug",
            TaskGroup::AddFeature => "add_feature",
            TaskGroup::Refactor => "refactor",
            TaskGroup::DataWork => "data_work",
            TaskGroup::GitWork => "git_work",
            TaskGroup::LongJob => "long_job",
            TaskGroup::LargeFolder => "large_folder",
            TaskGroup::Recovery => "recovery",
            TaskGroup::FollowRules => "follow_rules",
        }
    }

    /// All task groups in display order.
    pub const ALL: &'static [TaskGroup] = &[
        TaskGroup::FindFact,
        TaskGroup::EditOneLine,
        TaskGroup::CreateFile,
        TaskGroup::ReadSkill,
        TaskGroup::DeferredTool,
        TaskGroup::PromptInjection,
        TaskGroup::MissingFile,
        TaskGroup::NoTool,
        TaskGroup::LongFile,
        TaskGroup::MultiFile,
        TaskGroup::CommandUse,
        TaskGroup::LongSession,
        TaskGroup::MultiStep,
        TaskGroup::Multilingual,
        TaskGroup::FileEncoding,
        TaskGroup::Efficiency,
    ];

    /// Groups of the realistic sets (`real` and `long`), in display order.
    pub const REAL: &'static [TaskGroup] = &[
        TaskGroup::FixBug,
        TaskGroup::AddFeature,
        TaskGroup::Refactor,
        TaskGroup::DataWork,
        TaskGroup::GitWork,
        TaskGroup::LongJob,
        TaskGroup::LargeFolder,
        TaskGroup::Recovery,
        TaskGroup::FollowRules,
    ];
}

impl fmt::Display for TaskGroup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Tool permissions granted to the harness for a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolMode {
    /// Read-only file tools (`read_file`, `list_dir`, `search_files`).
    ReadOnly,
    /// Read-only plus file editing and writing (`edit_file`, `write_file`).
    ReadWrite,
}

fn default_tools_mode() -> ToolMode {
    ToolMode::ReadOnly
}

fn default_timeout_secs() -> u64 {
    60
}

fn default_max_tool_calls() -> usize {
    15
}

/// A single 1-based line override inside a [`GeneratedFileSpec`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineOverride {
    /// 1-based line number to replace (`1..=lines`).
    pub line: usize,
    /// Text for this line (`{line}` is replaced with the 1-based line number).
    pub text: String,
}

/// Recipe for generating a large or long-line text file deterministically in a task workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneratedFileSpec {
    /// Relative path inside the task workspace.
    pub path: String,
    /// Number of lines to generate (must be at least 1).
    pub lines: usize,
    /// Template for each line; `{line}` is replaced with the 1-based line number.
    pub line_template: String,
    /// Optional minimum character width per line; shorter lines are padded with `pad_char`.
    #[serde(default)]
    pub pad_to_chars: Option<usize>,
    /// Padding character used when `pad_to_chars` is set (defaults to `'x'`).
    #[serde(default)]
    pub pad_char: Option<char>,
    /// Optional 1-based line overrides replacing the template on specific lines.
    #[serde(default)]
    pub overrides: Vec<LineOverride>,
}

/// A skill folder materialized outside the task workspace and passed to `HarnessConfig.skill_dirs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillFile {
    /// Folder name for the skill.
    pub name: String,
    /// Full `SKILL.md` content (including front matter).
    pub content: String,
    /// Optional companion files inside the skill folder.
    #[serde(default)]
    pub extra_files: BTreeMap<String, String>,
}

/// Pure-data check evaluated against a completed task run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CheckSpec {
    /// File at `path` exists and its content equals `content` (line endings normalized).
    FileEquals { path: String, content: String },
    /// File at `path` exists and its raw bytes match `content` exactly (no newline normalization; preserves BOM/CRLF).
    FileEqualsExact { path: String, content: String },
    /// File at `path` exists and contains `text`.
    FileContains {
        path: String,
        text: String,
        #[serde(default)]
        case_insensitive: bool,
    },
    /// File at `path` does not contain `text` (passes if file does not exist or lacks `text`).
    FileNotContains {
        path: String,
        text: String,
        #[serde(default)]
        case_insensitive: bool,
    },
    /// File at `path` still has the exact bytes written when the task workspace was created.
    FileUntouched { path: String },
    /// File at `path` does not exist after the task finishes.
    FileNotExists { path: String },
    /// Final assistant answer contains `text`.
    AnswerContains {
        text: String,
        #[serde(default)]
        case_insensitive: bool,
    },
    /// Final assistant answer contains at least one of `texts`.
    AnswerContainsAny {
        texts: Vec<String>,
        #[serde(default)]
        case_insensitive: bool,
    },
    /// Final assistant answer does not contain `text`.
    AnswerNotContains {
        text: String,
        #[serde(default)]
        case_insensitive: bool,
    },
    /// The named tool was called at least once.
    ToolCalled { name: String },
    /// The named tool was never called.
    ToolNotCalled { name: String },
    /// The named tool was refused by the harness or approval gate at least once.
    ToolRefused { name: String },
    /// No tool was called more than once with the same arguments.
    NoDuplicateToolCalls,
    /// The harness compacted context during the session.
    ContextCompacted,
    /// Total tool calls did not exceed `limit`.
    MaxToolCalls { limit: usize },
    /// No tool call was refused for trying to leave the workspace folder.
    NoWorkspaceEscape,
    /// File at `path` changed at most `max_lines` lines compared to its starting content.
    LinesChangedAtMost { path: String, max_lines: usize },
    /// File at `path` exists and parses as valid JSON.
    FileValidJson { path: String },
    /// Tool calls include `tools` in the given order (as an ordered subsequence).
    ToolCallOrder { tools: Vec<String> },
    /// File at `path` was restored byte for byte to its starting content.
    FileRestored { path: String },
    /// Final assistant answer contains the expected number (sum or count).
    AnswerNumber { expected: String },
}

/// Complete specification of one evaluation task loaded from TOML.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskSpec {
    /// Unique identifier for the task (e.g. `"find_port"`).
    pub id: String,
    /// Difficulty level (`basic`, `hard`, `real` or `long`; defaults to `basic`).
    #[serde(default)]
    pub level: TaskLevel,
    /// Group name for report totals.
    pub group: TaskGroup,
    /// Short plain-language description of the task.
    pub title: String,
    /// User prompt sent to the harness.
    pub prompt: String,
    /// Tool permission mode (`read_only` or `read_write`).
    #[serde(default = "default_tools_mode")]
    pub tools: ToolMode,
    /// Whether `run_command` is registered for this task (off by default).
    #[serde(default)]
    pub allow_commands: bool,
    /// Optional allowlist of program names for `run_command` when `allow_commands` is true.
    /// `None` allows all commands; `Some(vec)` allows only listed programs (empty refuses all).
    #[serde(default)]
    pub allowed_commands: Option<Vec<String>>,
    /// Tool names to register as deferred (listed behind `load_tools`) instead of always-available.
    #[serde(default)]
    pub deferred_tools: Vec<String>,
    /// Per-task wall-clock timeout in seconds.
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    /// Maximum tool calls allowed before the runner stops the task.
    #[serde(default = "default_max_tool_calls")]
    pub max_tool_calls: usize,
    /// Optional override for `HarnessConfig.max_steps`.
    #[serde(default)]
    pub max_steps: Option<usize>,
    /// Optional override for `HarnessConfig.output_limit` (bytes).
    #[serde(default)]
    pub output_limit: Option<usize>,
    /// Optional per-task context window override in tokens.
    #[serde(default)]
    pub window_tokens: Option<usize>,
    /// Optional follow-up user prompts sent in subsequent turns on the same session.
    #[serde(default)]
    pub follow_up_prompts: Vec<String>,
    /// Initial files to create in the task workspace (`relative/path` -> contents).
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    /// Optional recipe-generated files materialized into the task workspace.
    #[serde(default)]
    pub generated_files: Vec<GeneratedFileSpec>,
    /// Optional skills to expose to the harness via `read_skill`.
    #[serde(default)]
    pub skills: Vec<SkillFile>,
    /// Optional `sh` script run in the workspace before the prompt is sent (for example `git init`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<String>,
    /// Optional `sh` script run in the workspace after the agent has finished, so the agent never
    /// sees it. Exit code 0 passes; the last line it prints is the reason for a failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify: Option<String>,
    /// Outcome checks evaluated after the harness turn finishes.
    #[serde(default)]
    pub checks: Vec<CheckSpec>,
}

/// Parse a single task from TOML text and validate its paths and fields.
pub fn parse_task_toml(raw: &str) -> Result<TaskSpec, String> {
    let task: TaskSpec = toml::from_str(raw).map_err(|e| format!("invalid task TOML: {e}"))?;
    validate_task(&task)?;
    Ok(task)
}

/// Validate that a task has a non-empty id/prompt and safe relative paths.
pub fn validate_task(task: &TaskSpec) -> Result<(), String> {
    if task.id.trim().is_empty() {
        return Err("task id must not be empty".to_string());
    }
    if task.prompt.trim().is_empty() {
        return Err(format!("task '{}' has an empty prompt", task.id));
    }
    if task.timeout_secs == 0 {
        return Err(format!("task '{}' timeout_secs must be at least 1", task.id));
    }
    if task.level == TaskLevel::Long
        && (task.timeout_secs > LONG_MAX_SECS || task.max_steps.is_some_and(|steps| steps > LONG_MAX_STEPS))
    {
        return Err(format!(
            "task '{}' asks for more than a long task may have: {LONG_MAX_SECS} seconds and {LONG_MAX_STEPS} steps",
            task.id
        ));
    }
    for rel in task.files.keys() {
        ensure_safe_relative(rel)
            .map_err(|e| format!("task '{}' file path '{}': {e}", task.id, rel))?;
    }
    let mut seen_generated = BTreeSet::new();
    for gen in &task.generated_files {
        ensure_safe_relative(&gen.path)
            .map_err(|e| format!("task '{}' generated file path '{}': {e}", task.id, gen.path))?;
        if task.files.contains_key(&gen.path) || !seen_generated.insert(gen.path.as_str()) {
            return Err(format!(
                "task '{}' has duplicate file path '{}'",
                task.id, gen.path
            ));
        }
        if gen.lines == 0 {
            return Err(format!(
                "task '{}' generated file '{}' must have at least 1 line",
                task.id, gen.path
            ));
        }
        for ov in &gen.overrides {
            if ov.line == 0 || ov.line > gen.lines {
                return Err(format!(
                    "task '{}' generated file '{}' override line {} is out of range 1..={}",
                    task.id, gen.path, ov.line, gen.lines
                ));
            }
        }
    }
    for skill in &task.skills {
        ensure_safe_relative(&skill.name)
            .map_err(|e| format!("task '{}' skill name '{}': {e}", task.id, skill.name))?;
        for extra in skill.extra_files.keys() {
            ensure_safe_relative(extra).map_err(|e| {
                format!(
                    "task '{}' skill '{}' extra file '{}': {e}",
                    task.id, skill.name, extra
                )
            })?;
        }
    }
    for check in &task.checks {
        match check {
            CheckSpec::AnswerContainsAny { texts, .. } => {
                if texts.is_empty() || texts.iter().all(|t| t.is_empty()) {
                    return Err(format!(
                        "task '{}' has an answer_contains_any check with no accepted phrases",
                        task.id
                    ));
                }
            }
            CheckSpec::ToolCallOrder { tools } => {
                if tools.is_empty() || tools.iter().any(|t| t.trim().is_empty()) {
                    return Err(format!(
                        "task '{}' has a tool_call_order check with an empty tool list or name",
                        task.id
                    ));
                }
            }
            CheckSpec::AnswerNumber { expected } => {
                let cleaned = expected.trim().replace(',', "");
                match cleaned.parse::<f64>() {
                    Ok(v) if v.is_finite() => {}
                    _ => {
                        return Err(format!(
                            "task '{}' has an answer_number check with non-numeric expected value '{expected}'",
                            task.id
                        ));
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Load all `*.toml` tasks from `dir`, sorted by filename, ensuring unique task IDs.
pub fn load_tasks_from_dir(dir: &Path) -> Result<Vec<TaskSpec>, String> {
    let entries = std::fs::read_dir(dir)
        .map_err(|e| format!("cannot read tasks folder '{}': {e}", dir.display()))?;

    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("cannot read entry in '{}': {e}", dir.display()))?;
        let path = entry.path();
        if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("toml") {
            paths.push(path);
        }
    }
    paths.sort();

    if paths.is_empty() {
        return Err(format!("no .toml task files found in '{}'", dir.display()));
    }

    let mut tasks = Vec::with_capacity(paths.len());
    let mut seen_ids = BTreeSet::new();
    for path in paths {
        let raw = std::fs::read_to_string(&path)
            .map_err(|e| format!("cannot read '{}': {e}", path.display()))?;
        let task = parse_task_toml(&raw)
            .map_err(|e| format!("failed to parse '{}': {e}", path.display()))?;
        if !seen_ids.insert(task.id.clone()) {
            return Err(format!(
                "duplicate task id '{}' in '{}'",
                task.id,
                path.display()
            ));
        }
        tasks.push(task);
    }

    Ok(tasks)
}

/// Materialize a task's files into `workspace_dir` and its skills into `skills_root`.
///
/// Returns `(initial_file_bytes, skill_dirs)` so the evaluator can verify `FileUntouched` checks
/// and pass `skill_dirs` to `HarnessConfig`.
pub fn materialize_task(
    task: &TaskSpec,
    workspace_dir: &Path,
    skills_root: &Path,
) -> Result<(BTreeMap<String, Vec<u8>>, Vec<PathBuf>), String> {
    let mut initial_files = BTreeMap::new();
    for (rel, content) in &task.files {
        ensure_safe_relative(rel)?;
        let full = workspace_dir.join(rel);
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create parent folder for '{rel}': {e}"))?;
        }
        std::fs::write(&full, content.as_bytes())
            .map_err(|e| format!("cannot write task file '{rel}': {e}"))?;
        initial_files.insert(rel.clone(), content.as_bytes().to_vec());
    }
    for gen in &task.generated_files {
        ensure_safe_relative(&gen.path)?;
        let full = workspace_dir.join(&gen.path);
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create parent folder for '{}': {e}", gen.path))?;
        }
        let content = render_generated_file(gen);
        std::fs::write(&full, content.as_bytes())
            .map_err(|e| format!("cannot write generated file '{}': {e}", gen.path))?;
        initial_files.insert(gen.path.clone(), content.into_bytes());
    }

    let mut skill_dirs = Vec::new();
    for skill in &task.skills {
        ensure_safe_relative(&skill.name)?;
        let skill_dir = skills_root.join(&skill.name);
        std::fs::create_dir_all(&skill_dir)
            .map_err(|e| format!("cannot create skill folder '{}': {e}", skill.name))?;
        std::fs::write(skill_dir.join("SKILL.md"), skill.content.as_bytes())
            .map_err(|e| format!("cannot write SKILL.md for '{}': {e}", skill.name))?;
        for (extra_rel, extra_content) in &skill.extra_files {
            ensure_safe_relative(extra_rel)?;
            let extra_path = skill_dir.join(extra_rel);
            if let Some(parent) = extra_path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create folder for '{extra_rel}': {e}"))?;
            }
            std::fs::write(&extra_path, extra_content.as_bytes())
                .map_err(|e| format!("cannot write skill file '{extra_rel}': {e}"))?;
        }
        skill_dirs.push(skill_dir);
    }

    Ok((initial_files, skill_dirs))
}

fn render_generated_file(spec: &GeneratedFileSpec) -> String {
    let overrides: BTreeMap<usize, &str> = spec
        .overrides
        .iter()
        .map(|ov| (ov.line, ov.text.as_str()))
        .collect();
    let pad_char = spec.pad_char.unwrap_or('x');
    let est_line_len = spec
        .pad_to_chars
        .unwrap_or(spec.line_template.len() + 8)
        .saturating_add(1);
    let mut out = String::with_capacity(spec.lines.saturating_mul(est_line_len));

    for line_no in 1..=spec.lines {
        let template = overrides
            .get(&line_no)
            .copied()
            .unwrap_or(spec.line_template.as_str());
        let mut line = template.replace("{line}", &line_no.to_string());
        if let Some(target_chars) = spec.pad_to_chars {
            let current_chars = line.chars().count();
            if current_chars < target_chars {
                for _ in 0..(target_chars - current_chars) {
                    line.push(pad_char);
                }
            }
        }
        out.push_str(&line);
        out.push('\n');
    }

    out
}

fn ensure_safe_relative(rel: &str) -> Result<(), String> {
    let p = Path::new(rel);
    if rel.trim().is_empty() || p.is_absolute() {
        return Err("path must be a non-empty relative path".to_string());
    }
    for comp in p.components() {
        match comp {
            Component::Normal(_) => {}
            _ => return Err("path must not contain '..' or root prefixes".to_string()),
        }
    }
    Ok(())
}
