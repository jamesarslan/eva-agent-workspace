//! The one place that decides whether a step runs, asks or is refused. Chat, Work, the agent's
//! screen, plugins and the terminal all ask here.
use crate::judge::{analyze, is_eva_own, knows_tests};
use crate::{
    assess, judged_line, plugin_tool_acts, plugin_tool_deletes, reason, request_kind, shell_line, starts_helpers, tool_kind,
    ApprovalSubject, Finding, ToolKind,
};
use serde_json::Value;
use std::path::Path;

/// What "Allow everything" does with a step that has this reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goes {
    /// It runs. The step stays in the list of what ran without a question.
    Runs,
    /// It asks while "paying, sending and publishing in my name" is ticked.
    InMyName,
    /// It asks while "deleting outside the project" is ticked.
    Deletes,
    /// Nobody can tell what it does, so it asks while either box is ticked.
    Unclear,
    /// It asks whatever the person chose.
    Always,
    /// It is refused in every mode, without a question.
    Refused,
}

/// Family of a reason so two findings of the same kind do not repeat themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Topic {
    Refused,
    Push,
    Send,
    Install,
    Outside,
    Delete,
    Secrets,
    System,
    Database,
    AutoRun,
    Agent,
    Plugin,
    Page,
    Web,
    Unclear,
    Judge,
    Always,
}

macro_rules! places {
    ($($name:ident => $goes:ident, $tier:expr, $topic:ident,)*) => {
        /// Where every reason goes. A reason that is missing here fails a test, and asks.
        const PLACES: &[(&str, &str, Goes)] = &[$((stringify!($name), reason::$name, Goes::$goes),)*];
        /// Priority tier (lower comes first) and kind of each reason, in tie-break order.
        const RANKS: &[(&str, u8, Topic)] = &[$((reason::$name, $tier, Topic::$topic),)*];
    };
}

places! {
    WIPE => Refused, 0, Refused,
    EVA_SETTINGS => Refused, 0, Refused,

    FORCE_PUSH => Deletes, 0, Push,
    PUBLISH => InMyName, 0, Send,
    DEPLOY => InMyName, 0, Send,
    SEND => InMyName, 0, Send,
    NETWORK_WRITE => InMyName, 0, Send,
    MERGE => InMyName, 0, Push,
    DELETE_REMOTE => Deletes, 0, Send,
    INFRA_DESTROY => Deletes, 0, Send,
    CLUSTER_DELETE => Deletes, 0, Send,
    SHARES_COMPUTER => InMyName, 0, Send,
    OWN_CHROME => InMyName, 0, Page,
    PAGE_ACTS => InMyName, 0, Page,
    PLUGIN_DELETES => Deletes, 0, Plugin,
    PLUGIN_DESTRUCTIVE => Deletes, 0, Plugin,

    DELETE_PROJECT => Deletes, 1, Delete,
    DELETE_FOLDER_OUTSIDE => Deletes, 1, Outside,
    DATABASE_DROP => Deletes, 1, Database,
    RESET_HARD => Runs, 1, Delete,
    GIT_CLEAN => Runs, 1, Delete,
    GIT_DISCARD => Runs, 1, Delete,

    PUSH => Runs, 2, Push,
    GITHUB => InMyName, 2, Push,
    CODE_HOST => InMyName, 2, Push,
    PLUGIN_ACTS => InMyName, 2, Plugin,
    PLUGIN_COMMENT => InMyName, 2, Plugin,
    PIPE_TO_SHELL => Runs, 2, Install,
    RUNS_DOWNLOAD => Runs, 2, Install,
    ADDS_SKILL => Unclear, 2, Install,
    INSTALL => Runs, 2, Install,
    NEW_PACKAGE => Runs, 2, Install,
    INFRA => Runs, 2, Send,

    DELETE_OUTSIDE => Deletes, 3, Outside,
    WRITE_OUTSIDE => Runs, 3, Outside,
    CHANGE_OUTSIDE => Runs, 3, Outside,
    PERMISSIONS_OUTSIDE => Runs, 3, Outside,
    GIT_SETTINGS => Runs, 3, Outside,
    GIT_ELSEWHERE => Runs, 3, Outside,
    PRINTS_KEY => Runs, 3, Secrets,
    SECRET_VALUE => Runs, 3, Secrets,
    SECRETS_CHANGE => Runs, 3, Secrets,
    SECRETS => Runs, 3, Secrets,
    SIGNS_OUT => Runs, 3, Secrets,
    ADMIN => Runs, 3, System,
    SYSTEM => Runs, 3, System,
    EVA_BY_CODE => Always, 3, AutoRun,
    EVA_PORT => Unclear, 3, AutoRun,
    AGENT_SETTINGS => Runs, 3, AutoRun,
    AGENT_SETTINGS_HOME => Runs, 3, AutoRun,
    RUNS_LATER => Runs, 3, AutoRun,
    FOLDER_PROGRAMS => Runs, 3, AutoRun,
    AGENT_MEMORY => Runs, 3, AutoRun,
    STEERS_APPS => Unclear, 3, System,
    DATABASE_CHANGE => Runs, 3, Database,

    REMOTE => Runs, 4, Send,

    WORK_OUTSIDE => Runs, 5, Outside,

    DELETE_FOLDER => Runs, 6, Delete,
    BRANCH_FORCE_DELETE => Runs, 6, Delete,
    CLEARS_FILE => Runs, 6, Delete,
    KILL => Runs, 6, System,
    OTHER_AGENTS => Runs, 6, Agent,
    HELPERS => Unclear, 6, Agent,
    HELPERS_LIMITED => Runs, 6, Agent,
    READ_OUTSIDE => Runs, 6, Outside,
    READ_UNKNOWN => Runs, 6, Unclear,
    UNREADABLE => Unclear, 6, Unclear,
    CUT_SHORT => Unclear, 6, Unclear,
    UNKNOWN_PROGRAM => Unclear, 6, Unclear,
    UNKNOWN_TOOL => Unclear, 6, Unclear,
    UNKNOWN_FILE => Unclear, 6, Unclear,
    WINDOWS_SHELL => Unclear, 6, Unclear,
    FEEDS_SCRIPT => Runs, 6, Unclear,
    RUNS_CODE => Runs, 6, Unclear,
    MCP => Runs, 6, Plugin,
    PLUGIN => Runs, 6, Plugin,
    PLUGIN_RUNS => Unclear, 6, Plugin,
    PLUGIN_UNSURE => Unclear, 6, Plugin,
    PLUGIN_CHANGES => Runs, 6, Plugin,
    PLUGIN_NEW => Runs, 6, Plugin,
    PLUGIN_READS => Runs, 6, Plugin,
    PAGE_UNCLEAR => Unclear, 6, Page,
    PAGE_STEP => Runs, 6, Page,
    CHECK_ADDRESS => Always, 5, Page,
    JUDGE_STOPS => Runs, 6, Judge,
    JUDGE_BLIND => Runs, 6, Judge,
    JUDGE_SILENT => Runs, 6, Judge,
    CODE_UNSEEN => Runs, 6, Judge,

    READ_WEB => Runs, 7, Web,
    SEARCH_WEB => Runs, 7, Web,
    SAFETY_CHECKS => Always, 7, Always,
    PERSON_HERE => Always, 7, Always,
    EVERY_TIME => Always, 7, Always,
}

fn place(reason: &str) -> Goes {
    PLACES.iter().find(|(_, text, _)| *text == reason).map_or(Goes::Always, |(_, _, goes)| *goes)
}

pub(crate) fn rank(reason: &str) -> u8 {
    RANKS.iter().find(|(text, ..)| *text == reason).map_or(7, |(_, tier, _)| *tier)
}

fn topic(reason: &str) -> Topic {
    RANKS.iter().find(|(text, ..)| *text == reason).map_or(Topic::Always, |(_, _, topic)| *topic)
}

/// The two groups that "Allow everything" still asks about, until the person unticks them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Boxes {
    pub in_my_name: bool,
    pub deletes: bool,
}

impl Default for Boxes {
    fn default() -> Self {
        Self { in_my_name: true, deletes: true }
    }
}

pub const BOX_IN_MY_NAME: &str = "Still ask before paying, or sending and publishing in my name";
pub const BOX_DELETES: &str = "Still ask before deleting outside the project, or overwriting history that others use";

/// What the person confirms the first time.
pub const WARNING: &str = "Eva then runs commands, changes files and uses its browser without asking, until you turn it off or the session ends. Use it only for work you trust.";
/// What stays under every mode.
pub const NEVER: &str = "In every mode Eva refuses to wipe a disk or a home folder, and to change its own safety level, approvals or keys.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Ask for everything.
    Strict,
    /// Ask for changes.
    Changes,
    /// Accept edits: files in the project change alone, other commands ask.
    Edits,
    Smart,
    /// Allow everything.
    Everything(Boxes),
    /// Full access: no question at all. Only a person in a terminal can choose it, for the
    /// conversation there.
    Full,
}

impl Mode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Strict => "Ask for everything",
            Self::Changes => "Ask for changes",
            Self::Edits => "Accept edits",
            Self::Smart => "Smart",
            Self::Everything(_) => "Allow everything",
            Self::Full => "Full access",
        }
    }

    /// One line for the menu.
    pub const fn line(self) -> &'static str {
        match self {
            Self::Strict => "Asks before each change, command and web page.",
            Self::Changes => "Looks and tests alone. Asks before changes and other commands.",
            Self::Edits => "Edits files in the project and tests alone. Asks before other commands.",
            Self::Smart => "Works in the project alone. Asks before risky steps and what leaves this computer.",
            Self::Everything(_) => "Skips routine approvals here. Ticked groups and protected actions can still ask.",
            Self::Full => "Asks nothing: every command, every folder, the network.",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Run,
    Ask(&'static str),
    Refuse(&'static str),
}

/// Why a mode asks about a step that no rule marks.
pub const ASKS_EACH: &str = "In this mode Eva asks before this kind of step.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Reading and searching in the project.
    Look,
    /// Opening pages and searching the web.
    Web,
    /// A test, a build or a command that only looks.
    Check,
    /// Writing or changing a file.
    Edit,
    /// Everything else: a command, a page to click on, a plugin.
    Acts,
    /// A tool of an app that the person did not allow in Plugins.
    Plugin,
}

/// One step, judged.
#[derive(Clone, Debug)]
pub struct Step {
    pub findings: Vec<Finding>,
    pub kind: Kind,
}

/// A step that nobody judged always asks.
impl Default for Step {
    fn default() -> Self {
        Self::new(Kind::Acts).with(Some(reason::EVERY_TIME))
    }
}

const KINDS: &[(&str, Kind)] =
    &[("look", Kind::Look), ("web", Kind::Web), ("check", Kind::Check), ("edit", Kind::Edit), ("acts", Kind::Acts), ("plugin", Kind::Plugin)];

impl Step {
    /// For a question that waits in a database: its kind and the names of its reasons.
    pub fn saved(&self) -> Value {
        let kind = KINDS.iter().find(|(_, kind)| *kind == self.kind).map(|(name, _)| *name);
        let name = |f: &Finding| PLACES.iter().find(|(_, text, _)| *text == f.reason).map_or("", |(name, ..)| *name);
        serde_json::json!({"kind": kind, "reasons": self.findings.iter().map(name).collect::<Vec<_>>()})
    }

    /// The same step again. What this version does not know always asks.
    pub fn restored(saved: &Value) -> Self {
        let kind = KINDS.iter().find(|(name, _)| saved["kind"] == *name).map(|(_, kind)| *kind);
        let (Some(kind), Some(names)) = (kind, saved["reasons"].as_array()) else { return Self::default() };
        names.iter().fold(Self::new(kind), |step, name| {
            let known = PLACES.iter().find(|(place, ..)| name == place).map(|(_, text, _)| *text);
            step.with(Some(known.unwrap_or(reason::EVERY_TIME)))
        })
    }

    pub fn new(kind: Kind) -> Self {
        Self { findings: Vec::new(), kind }
    }

    /// The step with one more reason, when there is one.
    pub fn with(mut self, reason: Option<&'static str>) -> Self {
        if let Some(reason) = reason.filter(|reason| self.findings.iter().all(|f| f.reason != *reason)) {
            self.findings.push(Finding::ask(reason));
        }
        self
    }

    /// Why nobody may do this at all.
    pub fn refused(&self) -> Option<&'static str> {
        self.findings.iter().map(|f| f.reason).filter(|reason| place(reason) == Goes::Refused).min_by_key(|r| rank(r))
    }

    pub fn irreversible(&self) -> bool {
        self.findings.iter().any(|f| f.irreversible)
    }
}

/// Up to two reasons for which `mode` asks about `step`, ordered with irreversible and outgoing
/// steps first, and at most one per kind.
fn chosen(mode: Mode, step: &Step) -> Vec<&'static str> {
    let web = |f: &&Finding| matches!(f.reason, reason::READ_WEB | reason::SEARCH_WEB);
    let mut picked: Vec<&'static str> = match mode {
        // These two are no permissions: only a person can do what is wanted.
        Mode::Full => step
            .findings
            .iter()
            .filter(|f| matches!(f.reason, reason::PERSON_HERE | reason::SAFETY_CHECKS))
            .map(|f| f.reason)
            .collect(),
        Mode::Everything(boxes) => {
            let open = |goes: Goes| match goes {
                Goes::Runs => false,
                Goes::InMyName => boxes.in_my_name,
                Goes::Deletes => boxes.deletes,
                Goes::Unclear => boxes.in_my_name || boxes.deletes,
                Goes::Always | Goes::Refused => true,
            };
            step.findings.iter().map(|f| f.reason).filter(|reason| open(place(reason))).collect()
        }
        Mode::Strict | Mode::Changes | Mode::Edits | Mode::Smart => {
            let marked: Vec<&'static str> = step.findings.iter().filter(|f| !web(f)).map(|f| f.reason).collect();
            if !marked.is_empty() {
                marked
            } else {
                let runs = match mode {
                    Mode::Strict => step.kind == Kind::Look && step.findings.is_empty(),
                    Mode::Changes => matches!(step.kind, Kind::Look | Kind::Web | Kind::Check),
                    Mode::Edits => matches!(step.kind, Kind::Look | Kind::Web | Kind::Check | Kind::Edit),
                    Mode::Smart => step.kind != Kind::Plugin,
                    Mode::Everything(_) | Mode::Full => true,
                };
                if runs {
                    Vec::new()
                } else if mode == Mode::Smart && step.kind == Kind::Plugin {
                    vec![reason::PLUGIN]
                } else {
                    vec![step.findings.first().map_or(ASKS_EACH, |f| f.reason)]
                }
            }
        }
    };
    if picked.iter().any(|r| *r != reason::EVERY_TIME) {
        picked.retain(|r| *r != reason::EVERY_TIME);
    }
    picked.sort_by_key(|r| rank(r));
    picked.dedup();
    let mut out: Vec<&'static str> = Vec::with_capacity(2);
    for r in picked {
        if out.first().is_none_or(|first| topic(first) != topic(r)) {
            out.push(r);
            if out.len() == 2 {
                break;
            }
        }
    }
    out
}

/// Whether a step runs, asks or is refused. Every finding counts: a step that runs for one reason
/// still asks for another.
pub fn decide(mode: Mode, step: &Step) -> Verdict {
    if let Some(reason) = step.refused() {
        return Verdict::Refuse(reason);
    }
    match chosen(mode, step).first().copied() {
        Some(reason) => Verdict::Ask(reason),
        None => Verdict::Run,
    }
}

/// Plain-English reason for a question or refusal: irreversible and outgoing risks first, and when
/// there is a second kind, both in one short sentence each (at most two).
pub fn why(mode: Mode, step: &Step) -> Option<String> {
    if let Some(reason) = step.refused() {
        return Some(reason.to_string());
    }
    let reasons = chosen(mode, step);
    (!reasons.is_empty()).then(|| reasons.join(" "))
}

/// A call of Eva's own tools, from the arguments the model sent.
pub fn judge_call(tool: &str, arguments: &Value, project: &Path) -> Step {
    let text = |key: &str| arguments.get(key).and_then(Value::as_str).unwrap_or("").trim();
    match tool {
        "run_command" => judge_command(arguments, project),
        "write_file" | "edit_file" => {
            let path = text("path");
            if path.is_empty() {
                return Step::new(Kind::Acts).with(Some(reason::UNKNOWN_FILE));
            }
            let subject = ApprovalSubject { paths: vec![path.to_string()], ..Default::default() };
            let findings = assess(tool, &subject, project).findings;
            let empty = tool == "write_file" && arguments.get("content").and_then(Value::as_str) == Some("");
            let file = project.join(path);
            // Eva may not look on another computer before a yes, so there she takes it that the file has text.
            let clears = empty && (crate::own::is_elsewhere(&file, Some(project)) || file.metadata().is_ok_and(|file| file.is_file() && file.len() > 0));
            Step { findings, kind: Kind::Edit }.with(clears.then_some(reason::CLEARS_FILE))
        }
        // A prompt to the explicitly configured model. There is no input
        // file, destination address, shell, or message to another person.
        "eva_generate_image" => Step::new(Kind::Web),
        "read_page" | "search_web" => {
            let (place, why) = if tool == "read_page" { (text("url"), reason::READ_WEB) } else { ("", reason::SEARCH_WEB) };
            let secret = tool == "read_page" && crate::judge::exposes_protected_secret(place, Some(project), false);
            Step::new(Kind::Web)
                .with(crate::own::reaches_address(place).then_some(reason::EVA_SETTINGS))
                .with(secret.then_some(reason::SECRETS))
                .with(Some(why))
        }
        // The other tools of the harness that name a place only look.
        "read_file" | "list_dir" | "search_files" => {
            let own = ["path", "folder"].iter().any(|key| !text(key).is_empty() && is_eva_own(text(key), project));
            Step::new(Kind::Look)
                .with(own.then_some(reason::EVA_SETTINGS))
                .with(reads_secret_in(tool, arguments, project).then_some(reason::SECRETS))
        }
        // Another computer of the owner. What runs there is judged there once more.
        "look_on_computer" => Step::new(Kind::Look).with(names_eva(arguments, project).then_some(reason::EVA_SETTINGS)),
        "work_on_computer" => {
            let why = if text("do") == "run" { reason::REMOTE } else { reason::OTHER_AGENTS };
            Step::new(Kind::Acts).with(names_eva(arguments, project).then_some(reason::EVA_SETTINGS)).with(Some(why))
        }
        _ => Step::new(Kind::Acts).with(names_eva(arguments, project).then_some(reason::EVA_SETTINGS)).with(Some(reason::UNKNOWN_TOOL)),
    }
}

/// Whether a tool that only looks opens a file that may hold passwords or keys. What the person sent
/// along is theirs to show.
pub fn reads_secret(tool: &str, arguments: &Value) -> bool {
    reads_secret_with(tool, arguments, None)
}

/// Like [`reads_secret`], resolving relative paths against `project`.
pub fn reads_secret_in(tool: &str, arguments: &Value, project: &Path) -> bool {
    reads_secret_with(tool, arguments, Some(project))
}

fn reads_secret_with(tool: &str, arguments: &Value, project: Option<&Path>) -> bool {
    // `secrets.rs` is code about them. A `secrets.py` or `secrets.h` often holds them.
    const CODE: &[&str] = &["rs", "go", "java", "kt", "swift", "cpp", "cs", "ts", "tsx", "vue", "svelte", "css", "html", "md"];
    let reads = matches!(tool, "read_file" | "search_files");
    if !reads && (project.is_none() || tool != "list_dir") {
        return false;
    }
    let searches = tool == "search_files";
    let place = |key: &str| arguments.get(key).and_then(Value::as_str).unwrap_or("").trim();
    let holds = |raw: &str| {
        crate::judge::exposes_protected_secret(raw, project, searches)
            || reads && !raw.starts_with("attached/") && !Path::new(raw).extension().and_then(|e| e.to_str()).is_some_and(|e| CODE.contains(&e)) && crate::is_secret_path(raw)
    };
    let named = ["path", "folder"].iter().any(|key| !place(key).is_empty());
    ["path", "folder"].iter().any(|key| holds(place(key))) || searches && !named && crate::judge::exposes_protected_secret(".", project, true)
}

/// A call of a plugin's tool, with what is known about the tool itself.
pub fn judge_plugin(about: impl IntoIterator<Item = &'static str>, arguments: &Value, project: &Path) -> Step {
    let step = Step::new(Kind::Plugin).with(names_eva(arguments, project).then_some(reason::EVA_SETTINGS));
    about.into_iter().fold(step, |step, reason| step.with(Some(reason)))
}

/// Whether a value of another tool, such as a plugin or the browser, is a path into Eva's folder or
/// her address. A longer text may talk about both, but a home folder can have a blank in its name.
fn names_eva(arguments: &Value, project: &Path) -> bool {
    match arguments {
        Value::String(text) => {
            let text = text.trim();
            let file = text.strip_prefix("file://").unwrap_or(text);
            match file.rsplit_once(char::is_whitespace) {
                None => !text.is_empty() && (crate::own::reaches_address(text) || is_eva_own(file, project)),
                // `~/.eva-runtime is a folder` is a sentence.
                Some((before, after)) => {
                    let path = file.starts_with(['/', '~', '\\']) || crate::own::has_drive(file);
                    path && is_eva_own(file, project) && (after.contains("..") || !is_eva_own(before, project))
                }
            }
        }
        Value::Array(items) => items.iter().any(|item| names_eva(item, project)),
        Value::Object(fields) => fields.values().any(|value| names_eva(value, project)),
        _ => false,
    }
}

fn judge_command(arguments: &Value, project: &Path) -> Step {
    let program = arguments.get("program").and_then(Value::as_str).unwrap_or("").trim();
    let known = |name: &String| matches!(name.as_str(), "program" | "args" | "cwd" | "timeout_secs");
    if matches!(crate::readable::bare_name(program).as_str(), "" | ".exe") || !arguments.as_object().is_some_and(|fields| fields.keys().all(known)) {
        return Step::new(Kind::Acts).with(Some(reason::UNREADABLE));
    }
    let bash = shell_line(arguments).is_some() && !crate::readable::is_windows_shell(&crate::readable::bare_name(program));
    let judged = analyze(&judged_line(arguments), project, true, bash, knows_tests(&crate::readable::bare_name(program)));
    Step { kind: if judged.recognised_safe { Kind::Check } else if judged.makes_scratch || judged.stays { Kind::Edit } else { Kind::Acts }, findings: judged.findings }
}

/// A request that OMP asks about in Work.
pub fn judge_request(tool: &str, subject: &ApprovalSubject, project: &Path) -> Step {
    let assessment = assess(tool, subject, project);
    let own = subject.paths.iter().any(|path| is_eva_own(path, project));
    let web = !assessment.findings.is_empty() && assessment.findings.iter().all(|f| f.session_allow_key == Some("read_web"));
    let plugin = tool_kind(tool) == ToolKind::Mcp || crate::is_plugin_tool(tool);
    let kind = match request_kind(tool, subject) {
        _ if plugin => Kind::Plugin,
        _ if web => Kind::Web,
        ToolKind::Read => Kind::Look,
        _ if assessment.recognised_safe => Kind::Check,
        _ if assessment.makes_scratch => Kind::Edit,
        ToolKind::FileChange => Kind::Edit,
        _ => Kind::Acts,
    };
    let step = Step { findings: assessment.findings, kind }.with(own.then_some(reason::EVA_SETTINGS));
    if plugin {
        return step.with(plugin_reason(tool));
    }
    // A helper of OMP cannot ask, so the person reads its assignment first.
    step.with(starts_helpers(tool).then_some(reason::HELPERS)).with(crate::other_tool_reason(tool))
}

/// Why a tool of a plugin or an MCP server needs a person, going by its name.
pub fn plugin_reason(tool: &str) -> Option<&'static str> {
    if plugin_tool_deletes(tool) {
        Some(reason::PLUGIN_DELETES)
    } else {
        plugin_tool_acts(tool).then_some(reason::PLUGIN_ACTS)
    }
}

#[cfg(test)]
#[path = "mode/tests.rs"]
mod tests;
