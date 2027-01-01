//! v0.9.4 run route: who does the work when Eva starts a Workbench (`wb`) run.
//!
//! Two policies: `default` (Eva picks the agent per task) and `agy-only` (every run uses the
//! `agy-cli` profile, the owner's Gemini subscription through the unmodified Antigravity CLI; nothing
//! else is launched). The config value (`[workbench] run_policy`) is the default; the owner's runtime
//! choice is stored in the database (`settings`) and wins. One message can ask for `agy-only` for its
//! own run; nothing in a message (or from the model) can turn a stored `agy-only` back to default.
//!
//! Eva and wb only ever *run the `agy` binary with a task*: nothing here reads Antigravity or Gemini
//! credential files, and Eva's own chat/model lanes are never routed through agy.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use axum::Router;
use serde_json::{json, Value};

use crate::config::{expand_tilde, EvaConfig, WorkbenchPluginConfig};
use crate::db::EvaDb;

pub const POLICY_DEFAULT: &str = "default";
pub const POLICY_AGY_ONLY: &str = "agy-only";
pub const AGY_PROFILE: &str = "agy-cli";
/// `settings` key of the owner's runtime choice.
pub const SETTING_KEY: &str = "workbench.run_policy";
/// `settings` key of the owner's first pick under `default` (wins over `[workbench] default_profile`).
pub const FIRST_PICK_KEY: &str = "workbench.default_profile";
/// The first pick when the file names none.
pub const FALLBACK_PROFILE: &str = "omp-gemini";

pub const AGY_MISSING: &str =
    "Antigravity (agy) is not installed on the server, so Eva did not start the run. Nothing else was launched.";
const AGY_ONLY_DETAIL: &str =
    "Every run uses the Antigravity command line on your server with your Gemini subscription. Nothing falls back to another provider.";
const DEFAULT_DETAIL: &str = "Eva picks the agent for each task from the ones installed on your server.";

/// (id, label, detail) of the wb workflows, as wb 1.9.1's engine runs them.
pub const WORKFLOWS: [(&str, &str, &str); 3] = [
    (
        "explain-loop",
        "Plan first, then build",
        "Writes a plan, waits for your approval, then builds and checks. Used for anything non-trivial or risky.",
    ),
    ("sdlc", "Plan and build", "Writes a plan, then builds and checks without stopping for approval. Used for clear, low-risk changes."),
    ("direct", "Straight through", "Runs the same stages as plan and build (plan, build, checks) without stopping for approval."),
];
pub const DEFAULT_WORKFLOW: &str = "explain-loop";

/// One wb profile Eva offers: id, the binary wb needs for it, label, one line for the orchestrator.
pub struct ProfileInfo {
    pub id: &'static str,
    pub bin: &'static str,
    pub label: &'static str,
    pub when: &'static str,
}

pub const PROFILES: [ProfileInfo; 14] = [
    ProfileInfo { id: "omp-gemini", bin: "omp", label: "Gemini on Vertex", when: "Gemini via Vertex, paid from GCP credit; falls over to Codex, then Claude" },
    ProfileInfo { id: "omp-claude", bin: "omp", label: "Claude subscription (omp)", when: "Claude subscription via omp; falls over to Codex, then Gemini" },
    ProfileInfo { id: "omp-codex", bin: "omp", label: "Codex (omp)", when: "Codex via omp; falls over to Gemini, then Claude" },
    ProfileInfo { id: "claude-cli", bin: "claude", label: "Claude subscription", when: "Claude Code CLI on the Claude subscription; no failover" },
    ProfileInfo { id: "codex-cli", bin: "codex", label: "Codex", when: "Codex CLI; no failover" },
    ProfileInfo { id: "pi", bin: "pi", label: "Pi", when: "Pi coding agent" },
    ProfileInfo { id: AGY_PROFILE, bin: "agy", label: "Antigravity (Gemini subscription)", when: "Antigravity CLI on the owner's Gemini subscription; no failover" },
    ProfileInfo { id: "freehand", bin: "freehand", label: "Microsoft FreeHand", when: "Microsoft FreeHand CLI using its default configured provider" },
    ProfileInfo { id: "freehand-chatgpt", bin: "freehand", label: "FreeHand (ChatGPT plan)", when: "FreeHand CLI on your ChatGPT plan sign-in" },
    ProfileInfo { id: "freehand-claude", bin: "freehand", label: "FreeHand (Anthropic)", when: "FreeHand CLI using the Anthropic API" },
    ProfileInfo { id: "freehand-copilot", bin: "freehand", label: "FreeHand (Copilot)", when: "FreeHand CLI on your GitHub Copilot sign-in" },
    ProfileInfo { id: "freehand-local", bin: "freehand", label: "FreeHand (Local model)", when: "FreeHand CLI against a local OpenAI-compatible model" },
    ProfileInfo { id: "local-api", bin: "", label: "Local API model", when: "Direct local OpenAI-compatible HTTP model server" },
    ProfileInfo { id: "local-auto", bin: "", label: "Local model (auto)", when: "Auto-detected local OpenAI-compatible HTTP model server" },
];

pub fn profile_info(id: &str) -> Option<&'static ProfileInfo> {
    PROFILES.iter().find(|p| p.id == id)
}

/// Plain words for a run's profile ("Gemini on Vertex"); an unknown profile keeps its id.
pub fn profile_label(id: &str) -> Option<String> {
    let id = id.trim();
    if id.is_empty() {
        return None;
    }
    Some(profile_info(id).map(|p| p.label.to_string()).unwrap_or_else(|| id.to_string()))
}

pub fn policy_label(policy: &str) -> &'static str {
    if policy == POLICY_AGY_ONLY { "Antigravity only" } else { "Eva chooses" }
}

/// `"default"` / `"agy-only"` (trimmed, any case); anything else is not a policy.
pub fn normalize_policy(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "default" => Some(POLICY_DEFAULT),
        "agy-only" => Some(POLICY_AGY_ONLY),
        _ => None,
    }
}

fn workflow_words(wf: &str) -> &'static str {
    match wf {
        "sdlc" => "plan and build without stopping",
        "direct" => "straight through without stopping",
        _ => "plan first then build",
    }
}

// ------------------------------------------------------------------------------------------------
// Message cues
// ------------------------------------------------------------------------------------------------

const MESSAGE_CUES: [&str; 5] = ["agy only", "use agy", "with agy", "antigravity only", "gemini subscription only"];

/// True when the owner's own message asks for Antigravity only ("agy only", "agy-only", "use agy",
/// "with agy", "antigravity only", "gemini subscription only"), matched case-insensitively on whole
/// words (a hyphen counts as a space).
pub fn message_asks_agy_only(user_text: &str) -> bool {
    let low = user_text.to_lowercase();
    let words: Vec<&str> = low.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let joined = format!(" {} ", words.join(" "));
    MESSAGE_CUES.iter().any(|c| joined.contains(&format!(" {c} ")))
}

/// Words in the owner's message or the task that mean work on existing code. A job with one of
/// them stays in the project even when the model asked for the scratch folder: a one-off job that
/// lands in the project only leaves files there, while project work that lands in the empty
/// scratch folder cannot be done at all.
const PROJECT_WORK_CUES: &[&str] = &[
    "fix", "fixes", "fixing", "bug", "bugs", "refactor", "regression", "failing", "tests", "unit test", "the checks",
    "repo", "repository", "codebase", "branch", "commit", "merge", "pull request", "deploy", "migration", "endpoint",
    "the project", "my project", "our project", "the code", "our code", "the app", "the service", "src",
];

/// File endings of source and configuration files; a task that names such a file is project work.
const PROJECT_FILE_ENDINGS: &[&str] = &[
    "rs", "py", "ts", "tsx", "js", "jsx", "java", "kt", "go", "swift", "rb", "php", "cs", "c", "h", "cpp", "sql", "yml", "yaml",
    "toml", "css", "html",
];

fn spaced_words(text: &str) -> String {
    let low = text.to_lowercase();
    let words: Vec<&str> = low.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    format!(" {} ", words.join(" "))
}

/// Ways the owner asks for the scratch folder by name ("from scratch" is not one of them).
const SCRATCH_CUES: &[&str] = &["scratch folder", "scratch project", "scratch space", "scratch directory", "scratch dir", "scratch repo", "in scratch"];

/// Words that mark a stand-alone job that makes something new: such a job runs in the scratch
/// folder even when the model names no folder. Kept narrow on purpose; [`PROJECT_WORK_CUES`] win.
const ONE_OFF_CUES: &[&str] = &[
    "blender", "3d scene", "3d model", "3d render", "picture of", "image of", "drawing of", "illustration of", "render a picture",
    "render one picture", "haiku", "poem",
];

/// The owner's own message asks for the scratch folder by name.
pub fn message_asks_scratch(user_text: &str) -> bool {
    let joined = spaced_words(user_text);
    SCRATCH_CUES.iter().any(|c| joined.contains(&format!(" {c} ")))
}

/// The message or the task reads like a stand-alone job that makes something new.
pub fn looks_like_one_off(user_text: &str, task: &str) -> bool {
    [user_text, task].iter().any(|text| {
        let joined = spaced_words(text);
        ONE_OFF_CUES.iter().any(|c| joined.contains(&format!(" {c} ")))
    })
}

/// The message or the task reads like work on existing code (see [`PROJECT_WORK_CUES`]).
pub fn looks_like_project_work(user_text: &str, task: &str) -> bool {
    [user_text, task].iter().any(|text| {
        let joined = spaced_words(text);
        PROJECT_WORK_CUES.iter().any(|c| joined.contains(&format!(" {c} ")))
            || text.split_whitespace().any(|tok| {
                let tok = tok.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
                matches!(tok.rsplit_once('.'), Some((name, ending)) if !name.is_empty() && PROJECT_FILE_ENDINGS.contains(&ending))
            })
    })
}

// ------------------------------------------------------------------------------------------------
// What is installed (resolved the way wb resolves harness binaries)
// ------------------------------------------------------------------------------------------------

/// Where binaries are looked up: `WB_<BIN>_BIN`, then `PATH`, then `~/.local/bin`, `~/.cargo/bin`,
/// `~/.pi/agent/bin`, `~/.bun/bin` (wb's `resolve_bin`).
#[derive(Clone, Debug, Default)]
pub struct BinEnv {
    pub path: Option<OsString>,
    pub home: Option<PathBuf>,
    pub overrides: HashMap<String, String>,
}

impl BinEnv {
    pub fn from_process() -> Self {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        #[cfg(windows)]
        let home = home.filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from).filter(|p| p.is_absolute()));
        Self {
            path: std::env::var_os("PATH"),
            home,
            overrides: std::env::vars().filter(|(k, _)| k.starts_with("WB_") && k.ends_with("_BIN")).collect(),
        }
    }

    pub fn resolve(&self, bin: &str) -> Option<PathBuf> {
        if eva_local::presets::AgentSearch::handles(bin, cfg!(windows)) {
            return self.agent_binary(bin, cfg!(windows));
        }
        let key = format!("WB_{}_BIN", bin.to_ascii_uppercase().replace('-', "_"));
        if let Some(custom) = self.overrides.get(&key).map(|s| s.trim()).filter(|s| !s.is_empty()) {
            let p = PathBuf::from(custom);
            if p.is_file() {
                return Some(p);
            }
        }
        if let Some(path) = &self.path {
            for dir in std::env::split_paths(path) {
                let p = dir.join(bin);
                if is_executable(&p) {
                    return Some(p);
                }
            }
        }
        let home = self.home.as_ref()?;
        [".local/bin", ".cargo/bin", ".pi/agent/bin", ".bun/bin"].iter().map(|d| home.join(d).join(bin)).find(|p| p.is_file())
    }

    fn agent_binary(&self, bin: &str, windows: bool) -> Option<PathBuf> {
        let key = format!("WB_{}_BIN", bin.to_ascii_uppercase());
        eva_local::presets::AgentSearch {
            windows,
            requested: self.overrides.get(&key).map(String::as_str),
            path: self.path.as_deref(),
            home: self.home.as_deref(),
        }.resolve(bin)
    }
}

pub(crate) fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false)
    }
}

/// The harness binaries that are present right now.
#[derive(Clone, Debug, Default)]
pub struct Installed {
    found: HashMap<&'static str, PathBuf>,
}

impl Installed {
    pub fn probe(env: &BinEnv) -> Self {
        let mut found = HashMap::new();
        for p in &PROFILES {
            if p.bin.is_empty() || found.contains_key(p.bin) {
                continue;
            }
            if let Some(path) = env.resolve(p.bin) {
                found.insert(p.bin, path);
            }
        }
        Self { found }
    }

    #[cfg(test)]
    pub fn with(bins: &[&'static str]) -> Self {
        Self { found: bins.iter().map(|b| (*b, PathBuf::from(format!("/fake/{b}")))).collect() }
    }

    pub fn profile(&self, id: &str) -> bool {
        profile_info(id).is_some_and(|p| p.bin.is_empty() || self.found.contains_key(p.bin))
    }

    pub fn agy(&self) -> Option<&Path> {
        self.found.get("agy").map(PathBuf::as_path)
    }
}

// ------------------------------------------------------------------------------------------------
// Bounded probes (cached): `agy --version`, `wb run --help`
// ------------------------------------------------------------------------------------------------

fn run_bounded(bin: &Path, args: &[&str], limit: Duration) -> Option<(bool, String)> {
    run_bounded_in(bin, args, None, limit)
}

/// Runs `bin args` with a hard limit; `Some(stdout + stderr)` when it exited in time.
pub(crate) fn run_bounded_in(bin: &Path, args: &[&str], folder: Option<&Path>, limit: Duration) -> Option<(bool, String)> {
    let mut cmd = Command::new(bin);
    crate::hide_console_window(&mut cmd);
    if let Some(folder) = folder {
        cmd.current_dir(folder);
    }
    let mut child = cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().ok()?;
    let (tx, rx) = mpsc::channel();
    for pipe in [child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>), child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>)] {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut buf = String::new();
            if let Some(p) = pipe {
                let _ = p.take(256 * 1024).read_to_string(&mut buf);
            }
            let _ = tx.send(buf);
        });
    }
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut out = String::new();
    for _ in 0..2 {
        if let Ok(b) = rx.recv_timeout(Duration::from_secs(1)) {
            out.push_str(&b);
            out.push('\n');
        }
    }
    Some((status.success(), out))
}

const PROBE_LIMIT: Duration = Duration::from_secs(5);
const WB_HELP_TTL: Duration = Duration::from_secs(120);
const AGY_VERSION_TTL: Duration = Duration::from_secs(600);

type ProbeCache<T> = Mutex<HashMap<String, (Instant, T)>>;

fn cached<T: Clone>(cache: &'static std::sync::OnceLock<ProbeCache<T>>, key: &str, ttl: Duration, f: impl FnOnce() -> T) -> T {
    let m = cache.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some((at, v)) = m.lock().unwrap_or_else(|p| p.into_inner()).get(key) {
        if at.elapsed() < ttl {
            return v.clone();
        }
    }
    let v = f();
    m.lock().unwrap_or_else(|p| p.into_inner()).insert(key.to_string(), (Instant::now(), v.clone()));
    v
}

/// The installed wb knows the `agy-only` policy (`wb run --help` mentions it). Cached per wb binary.
pub fn wb_knows_agy_only(wb_bin: &str) -> bool {
    static CACHE: std::sync::OnceLock<ProbeCache<bool>> = std::sync::OnceLock::new();
    cached(&CACHE, wb_bin, WB_HELP_TTL, || {
        run_bounded(Path::new(wb_bin), &["run", "--help"], PROBE_LIMIT).is_some_and(|(_, out)| out.contains(POLICY_AGY_ONLY))
    })
}

/// The installed wb knows `--safety` (`wb run --help` mentions it). Cached per wb binary.
pub fn wb_knows_safety(wb_bin: &str) -> bool {
    static CACHE: std::sync::OnceLock<ProbeCache<bool>> = std::sync::OnceLock::new();
    cached(&CACHE, wb_bin, WB_HELP_TTL, || {
        run_bounded(Path::new(wb_bin), &["run", "--help"], PROBE_LIMIT).is_some_and(|(_, out)| out.contains("--safety"))
    })
}

/// `agy --version` (cached per binary path): the first version-looking word, else the first line.
pub fn agy_version(agy: &Path) -> Option<String> {
    static CACHE: std::sync::OnceLock<ProbeCache<Option<String>>> = std::sync::OnceLock::new();
    cached(&CACHE, &agy.display().to_string(), AGY_VERSION_TTL, || {
        let (ok, out) = run_bounded(agy, &["--version"], PROBE_LIMIT)?;
        if !ok {
            return None;
        }
        parse_version(&out)
    })
}

fn parse_version(out: &str) -> Option<String> {
    let first = out.lines().map(str::trim).find(|l| !l.is_empty())?;
    let word = first
        .split(|c: char| c.is_whitespace() || c == ',')
        .map(|w| w.trim_start_matches(['v', 'V']))
        .find(|w| w.split('.').count() >= 2 && w.split('.').all(|p| !p.is_empty() && p.chars().next().is_some_and(|c| c.is_ascii_digit())));
    Some(word.unwrap_or(first).chars().take(40).collect())
}

// ------------------------------------------------------------------------------------------------
// Policy (config default, owner's stored choice)
// ------------------------------------------------------------------------------------------------

pub fn init_schema(conn: &rusqlite::Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            updated_by TEXT NOT NULL DEFAULT ''
        );
        CREATE TABLE IF NOT EXISTS run_launches (
            id TEXT PRIMARY KEY,
            created_at TEXT NOT NULL,
            source TEXT NOT NULL,
            actor TEXT NOT NULL DEFAULT '',
            repo TEXT NOT NULL,
            profile TEXT NOT NULL,
            workflow TEXT NOT NULL DEFAULT '',
            policy TEXT NOT NULL,
            pid INTEGER,
            task_chars INTEGER NOT NULL,
            output TEXT NOT NULL DEFAULT ''
        );
        CREATE INDEX IF NOT EXISTS run_launches_created ON run_launches(created_at);",
    )
    .map_err(|e| format!("route schema init failed: {e}"))?;
    migrate_launch_origin(conn)
}

fn has_column(conn: &rusqlite::Connection, table: &str, column: &str) -> Result<bool, String> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})")).map_err(|e| format!("reading {table} columns failed: {e}"))?;
    let names = stmt
        .query_map([], |r| r.get::<_, String>(1))
        .map_err(|e| format!("reading {table} columns failed: {e}"))?
        .flatten()
        .collect::<Vec<_>>();
    Ok(names.iter().any(|n| n == column))
}

/// `run_launches.dot_id` / `thread_id` (the chat a launch was asked for in, NULL when none) and
/// `finished_notice_at` (when the "job finished" notice was sent, or the launch was settled without
/// one) and `run_id` (wb's instance id, stored the first time the launch is paired with its run;
/// NULL until then). Added in place on older databases. Launches recorded before the upgrade are marked settled
/// in the same transaction, so the first poll after an upgrade does not announce old history.
fn migrate_launch_origin(conn: &rusqlite::Connection) -> Result<(), String> {
    // Another process opening the same database at the same moment may add a column first: an
    // error is only an error when the column is still missing afterwards.
    for col in ["dot_id", "thread_id", "run_id"] {
        if !has_column(conn, "run_launches", col)? {
            if let Err(e) = conn.execute(&format!("ALTER TABLE run_launches ADD COLUMN {col} TEXT"), []) {
                if !has_column(conn, "run_launches", col)? {
                    return Err(format!("adding run_launches.{col} failed: {e}"));
                }
            }
        }
    }
    if !has_column(conn, "run_launches", "finished_notice_at")? {
        let migrated = conn.execute_batch(&format!(
            "BEGIN IMMEDIATE;
             ALTER TABLE run_launches ADD COLUMN finished_notice_at TEXT;
             UPDATE run_launches SET finished_notice_at = '{}' WHERE finished_notice_at IS NULL;
             COMMIT;",
            crate::db::now_iso()
        ));
        if let Err(e) = migrated {
            let _ = conn.execute_batch("ROLLBACK;");
            if !has_column(conn, "run_launches", "finished_notice_at")? {
                return Err(format!("adding run_launches.finished_notice_at failed: {e}"));
            }
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyState {
    pub policy: &'static str,
    /// `"owner"` (stored runtime choice) or `"config"`.
    pub source: &'static str,
    pub changed_at: Option<String>,
}

/// The owner's stored choice, when there is a valid one: (policy, changed_at).
pub fn stored_policy(db: &EvaDb) -> Option<(&'static str, String)> {
    let conn = db.open_conn().ok()?;
    let (v, at): (String, String) =
        conn.query_row("SELECT value, updated_at FROM settings WHERE key = ?1", [SETTING_KEY], |r| Ok((r.get(0)?, r.get(1)?))).ok()?;
    normalize_policy(&v).map(|p| (p, at))
}

pub fn current_policy(cfg: &EvaConfig, db: &EvaDb) -> PolicyState {
    match stored_policy(db) {
        Some((p, at)) => PolicyState { policy: p, source: "owner", changed_at: Some(at) },
        None => PolicyState { policy: normalize_policy(&cfg.workbench.run_policy).unwrap_or(POLICY_DEFAULT), source: "config", changed_at: None },
    }
}

pub fn set_policy(db: &EvaDb, policy: &str, actor: &str) -> Result<(), String> {
    let conn = db.open_conn()?;
    conn.execute(
        "INSERT INTO settings (key, value, updated_at, updated_by) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at, updated_by = excluded.updated_by",
        rusqlite::params![SETTING_KEY, policy, crate::db::now_iso(), actor],
    )
    .map_err(|e| format!("Saving the run route failed: {e}"))?;
    Ok(())
}

/// `[workbench] default_profile`, or [`FALLBACK_PROFILE`] when it is empty.
pub fn file_first_pick(wb: &WorkbenchPluginConfig) -> String {
    let t = wb.default_profile.trim();
    if t.is_empty() { FALLBACK_PROFILE.to_string() } else { t.to_string() }
}

/// The owner's stored first pick, when there is a known one: (profile, changed_at).
pub fn stored_first_pick(db: &EvaDb) -> Option<(String, String)> {
    let conn = db.open_conn().ok()?;
    let (v, at): (String, String) =
        conn.query_row("SELECT value, updated_at FROM settings WHERE key = ?1", [FIRST_PICK_KEY], |r| Ok((r.get(0)?, r.get(1)?))).ok()?;
    profile_info(v.trim()).map(|p| (p.id.to_string(), at))
}

/// Eva's first pick under `default` and where it comes from (`"owner"` or `"config"`).
pub fn first_pick(cfg: &EvaConfig, db: &EvaDb) -> (String, &'static str) {
    match stored_first_pick(db) {
        Some((p, _)) => (p, "owner"),
        None => (file_first_pick(&cfg.workbench), "config"),
    }
}

/// `[workbench]` with the owner's choices stored in the database: the first pick in
/// `default_profile`, and the folders of the projects that are switched on in `project_folders`.
/// Every launch path hands this to [`resolve_delegation`] / [`prompt_catalog`] / `wb run` and to
/// `crate::run_folders`, so the stored values count everywhere the file values do. (Under
/// `agy-only` the first pick is kept but not used.)
pub fn effective_workbench(cfg: &EvaConfig, db: &EvaDb) -> WorkbenchPluginConfig {
    let mut wb = cfg.workbench.clone();
    if let Some((p, _)) = stored_first_pick(db) {
        wb.default_profile = p;
    }
    wb.project_folders = crate::projects::switched_on_folders(db);
    wb
}

/// Store the owner's first pick (`None` forgets it: the file's value is used again).
pub fn set_first_pick(db: &EvaDb, profile: Option<&str>, actor: &str) -> Result<(), String> {
    let conn = db.open_conn()?;
    match profile {
        Some(p) => conn.execute(
            "INSERT INTO settings (key, value, updated_at, updated_by) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at, updated_by = excluded.updated_by",
            rusqlite::params![FIRST_PICK_KEY, p, crate::db::now_iso(), actor],
        ),
        None => conn.execute("DELETE FROM settings WHERE key = ?1", [FIRST_PICK_KEY]),
    }
    .map_err(|e| format!("Saving Eva's first pick failed: {e}"))?;
    Ok(())
}

/// The policy one launch uses: the current policy, tightened to `agy-only` when `ask_text` (the
/// owner's own words) asks for it. Never loosens.
pub fn launch_policy(cfg: &EvaConfig, db: &EvaDb, ask_text: Option<&str>) -> &'static str {
    let p = current_policy(cfg, db).policy;
    if p == POLICY_AGY_ONLY || ask_text.is_some_and(message_asks_agy_only) { POLICY_AGY_ONLY } else { POLICY_DEFAULT }
}

/// `runs.route` of the overview.
pub fn overview_route(cfg: &EvaConfig, db: &EvaDb) -> Value {
    let p = current_policy(cfg, db).policy;
    json!({ "policy": p, "policy_label": policy_label(p) })
}

// ------------------------------------------------------------------------------------------------
// The decision (pure apart from checking that the repo folder exists)
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delegation {
    pub repo: String,
    pub scratch: bool,
    pub profile: String,
    pub workflow: String,
    pub policy: &'static str,
    /// Why the policy is what it is: `"owner"`, `"config"`, `"message"` or `"model"`.
    pub policy_from: &'static str,
    /// Plain sentences about choices the server corrected.
    pub notes: Vec<String>,
    /// Set when nothing may be launched (the plain sentence says why).
    pub refused: Option<String>,
}

/// What a job passes as `repo` to run in the scratch folder instead of a project.
pub const SCRATCH_REPO_WORD: &str = "scratch";

/// [`resolve_delegation_in`] for a run asked for outside any project (tests).
#[cfg(test)]
pub fn resolve_delegation(wb: &WorkbenchPluginConfig, stored: Option<&str>, action: &Value, user_text: &str, installed: &Installed) -> Delegation {
    resolve_delegation_in(wb, stored, action, user_text, installed, None)
}

/// Decides repo, profile, workflow and policy of a `delegate_forge` action.
/// - policy: `stored` (owner) else the config value; a stored/configured `agy-only` is final. Under
///   `default`, the owner's message cue or the model's `"policy":"agy-only"` tightens it.
/// - workflow: one of [`WORKFLOWS`], else `explain-loop`.
/// - profile: under `agy-only` always `agy-cli` (refused when agy is missing); otherwise a known
///   and installed profile, else `wb.default_profile` (pass [`effective_workbench`] so the owner's
///   first pick counts).
/// - repo: an existing folder (absolute or `~/`) when one is named. Otherwise `[workbench]
///   scratch_repo` (created when missing) when the owner asks for the scratch folder, or when the
///   job does not read like work on existing code and either the model said `scratch` or the job
///   reads like a stand-alone one-off. Everything else: `[workbench] default_repo`.
/// - `project`: the project of the chat that asked. Its folder takes the place of `default_repo`:
///   a run with no folder named starts there, also when the job reads like a one-off (the person
///   chose the project). A folder the model names, the scratch folder by name, and the owner's own
///   "in the scratch folder" still win. A switched-off project's folder is refused, saying so.
pub fn resolve_delegation_in(
    wb: &WorkbenchPluginConfig,
    stored: Option<&str>,
    action: &Value,
    user_text: &str,
    installed: &Installed,
    project: Option<&crate::projects::RunProject>,
) -> Delegation {
    let mut plan = preview_delegation_in(wb, stored, action, user_text, installed, project);
    plan.prepare(wb);
    plan
}

impl Delegation {
    fn prepare(&mut self, wb: &WorkbenchPluginConfig) {
        if self.refused.is_none() && self.scratch {
            match crate::run_folders::check(wb, SCRATCH_REPO_WORD) {
                Ok(path) => self.repo = path.display().to_string(),
                Err(reason) => self.refused = Some(reason.sentence()),
            }
        }
    }
}

/// Resolve the choices on a pending card without touching the destination.
pub fn preview_delegation_in(
    wb: &WorkbenchPluginConfig,
    stored: Option<&str>,
    action: &Value,
    user_text: &str,
    installed: &Installed,
    project: Option<&crate::projects::RunProject>,
) -> Delegation {
    let mut notes = Vec::new();
    let (mut policy, mut policy_from) = match stored.and_then(normalize_policy) {
        Some(p) => (p, "owner"),
        None => (normalize_policy(&wb.run_policy).unwrap_or(POLICY_DEFAULT), "config"),
    };
    if policy == POLICY_DEFAULT {
        if message_asks_agy_only(user_text) {
            (policy, policy_from) = (POLICY_AGY_ONLY, "message");
        } else if action["policy"].as_str().and_then(normalize_policy) == Some(POLICY_AGY_ONLY) {
            (policy, policy_from) = (POLICY_AGY_ONLY, "model");
        }
    }

    let asked_wf = action["workflow"].as_str().map(str::trim).filter(|s| !s.is_empty());
    let workflow = match asked_wf {
        Some(w) if WORKFLOWS.iter().any(|(id, _, _)| *id == w) => w.to_string(),
        Some(w) => {
            notes.push(format!("There is no workflow called {}, so Eva used plan first, then build.", clip(w, 40)));
            DEFAULT_WORKFLOW.to_string()
        }
        None => DEFAULT_WORKFLOW.to_string(),
    };

    let asked_prof = action["profile"].as_str().map(str::trim).filter(|s| !s.is_empty());
    let default_profile = file_first_pick(wb);
    let mut refused = None;
    let profile = if policy == POLICY_AGY_ONLY {
        if installed.agy().is_none() {
            refused = Some(AGY_MISSING.to_string());
        }
        AGY_PROFILE.to_string()
    } else {
        match asked_prof {
            Some(p) if profile_info(p).is_some() && installed.profile(p) => p.to_string(),
            Some(p) if profile_info(p).is_some() => {
                notes.push(format!("{} is not installed on the server, so Eva used {}.", profile_label(p).unwrap_or_default(), profile_label(&default_profile).unwrap_or_default()));
                default_profile
            }
            Some(p) => {
                notes.push(format!("There is no agent called {}, so Eva used {}.", clip(p, 40), profile_label(&default_profile).unwrap_or_default()));
                default_profile
            }
            None => default_profile,
        }
    };

    // The folder a run uses when none is named: the chat's project folder, else `default_repo`.
    let default_repo = match project {
        Some(p) => p.folder.display().to_string(),
        None => wb.default_repo.trim().to_string(),
    };
    let asked_repo = action["repo"].as_str().map(str::trim).filter(|s| !s.is_empty());
    // Scratch or project. The owner's own words come first; then work on existing code stays in
    // the project whatever the model asked; then the model's "scratch", or a one-off job for
    // which it named no folder.
    let task_text = action["task"].as_str().unwrap_or("");
    let model_says_scratch = asked_repo.is_some_and(|r| r.eq_ignore_ascii_case(SCRATCH_REPO_WORD));
    let no_folder_named = asked_repo.is_none() || model_says_scratch;
    let project_work = looks_like_project_work(user_text, task_text);
    let one_off = project.is_none() && looks_like_one_off(user_text, task_text);
    let default_repo_missing = project.is_none()
        && (default_repo.is_empty() || !expand_tilde(&default_repo).is_dir());
    // A pasted address or repository link in the request is not a request
    // to run this computer's main project's build for unrelated files.
    let file_job = project.is_none() && !looks_like_project_work("", task_text)
        && [task_text, user_text].iter().any(|text| {
            let words = spaced_words(text);
            ["screenshot", "screenshots", "inventory", "documents", "receipts", "spreadsheet"]
                .iter().any(|word| words.contains(&format!(" {word} ")))
        });
    let wants_scratch = no_folder_named
        && (file_job || default_repo_missing
            || message_asks_scratch(user_text)
            || (!project_work && (model_says_scratch || one_off)));
    let repo = if wants_scratch {
        let dir = crate::run_folders::scratch_destination(wb).unwrap_or_else(|why| {
            refused = Some(why);
            wb.effective_scratch_repo()
        });
        let shown = dir.display().to_string();
        notes.push(format!("This job belongs to no project, so it runs in the scratch folder {}.", repo_name(&shown)));
        shown
    } else if model_says_scratch {
        notes.push(format!("This reads like work on your project, so Eva used {} and not the scratch folder. Say \"in the scratch folder\" to run it there.", repo_name(&default_repo)));
        expand_tilde(&default_repo).display().to_string()
    } else {
        match asked_repo {
            Some(r) if (std::path::Path::new(r).is_absolute() || r.starts_with("~/")) && expand_tilde(r).is_dir() => expand_tilde(r).display().to_string(),
            Some(r) => {
                notes.push(format!("The folder {} does not exist on the server, so Eva used {}.", clip(r, 80), repo_name(&default_repo)));
                expand_tilde(&default_repo).display().to_string()
            }
            None => expand_tilde(&default_repo).display().to_string(),
        }
    };
    if refused.is_none() && !wants_scratch && !Path::new(&repo).is_dir() {
        refused = Some(format!("The repository folder {} does not exist on the server, so Eva did not start the run.", clip(&repo, 80)));
    }
    // The folder limit. The launch enforces it too; saying so here lets the refusal be audited
    // with the rest of the decision.
    if refused.is_none() && !wants_scratch {
        if let Err(r) = crate::run_folders::check(wb, &repo) {
            refused = Some(match project {
                // The chat's own project, switched off: say that, not "add it to eva.toml".
                Some(p) if !p.switched_on && matches!(r, crate::run_folders::Refusal::Outside(_)) && Path::new(&repo) == p.folder => {
                    switched_off_sentence(&p.name)
                }
                _ => r.sentence(),
            });
        }
    }
    Delegation { repo, scratch: wants_scratch, profile, workflow, policy, policy_from, notes, refused }
}

/// Why a run asked for in a chat of a switched-off project did not start in its folder.
pub fn switched_off_sentence(name: &str) -> String {
    format!(
        "This chat belongs to the project \"{}\", which is switched off, so Eva does not start runs in its folder. Switch the project on, or name another folder for the run.",
        clip(name, 80)
    )
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { format!("{}…", s.chars().take(max).collect::<String>()) }
}

/// "demo-repo" for "/home/user/demo-repo".
pub fn repo_name(repo: &str) -> String {
    let t = repo.trim().trim_end_matches('/');
    Path::new(t).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| t.to_string())
}

/// Title and text of the approval card that asks to start a run (`start_workbench_run`).
pub fn run_card_text(repo: &str, profile: &str, workflow: &str, task: &str) -> (String, String) {
    let repo_label = repo_name(repo);
    let prof_label = profile_label(profile).unwrap_or_else(|| profile.to_string());
    (
        format!("Start a Workbench run in {repo_label}"),
        format!("Repository: {repo_label} ({repo})\nAgent: {prof_label}\nWorkflow: {workflow}\nTask: {task}"),
    )
}

/// The chat note of a started run: "Started a run in demo-repo with Antigravity (Gemini
/// subscription), plan first then build."
pub fn started_note(d: &Delegation) -> String {
    format!(
        "Started a run in {} with {}, {}.",
        repo_name(&d.repo),
        profile_label(&d.profile).unwrap_or_else(|| d.profile.clone()),
        workflow_words(&d.workflow)
    )
}

// ------------------------------------------------------------------------------------------------
// Orchestrator catalog (replaces the hard-coded delegate_forge example)
// ------------------------------------------------------------------------------------------------

/// The compact block that tells the orchestrator how to hand work to wb. Under `agy-only` it lists
/// only `agy-cli`.
pub fn prompt_catalog(wb: &WorkbenchPluginConfig, policy: &str, installed: &Installed) -> String {
    let mut s = String::from(
        "- Hand off an engineering task to Workbench (wb): ```eva_action\n{\"action\":\"delegate_forge\",\"repo\":\"<absolute folder>\",\"profile\":\"<profile>\",\"workflow\":\"<workflow>\",\"task\":\"...\"}\n```\n",
    );
    s.push_str("  Workflows: explain-loop = plan, wait for owner approval, then build (default; non-trivial or risky work); sdlc = plan then build without stopping (clear, low-risk changes); direct = same stages as sdlc.\n");
    let default_profile = file_first_pick(wb);
    if policy == POLICY_AGY_ONLY {
        s.push_str("  Route: Antigravity only. Every run uses profile agy-cli (owner's Gemini subscription; no failover); no other profile is allowed.\n");
        if installed.agy().is_none() {
            s.push_str("  agy is NOT installed on the server, so no run can start; tell the owner.\n");
        }
    } else {
        let (inst, missing): (Vec<&ProfileInfo>, Vec<&ProfileInfo>) = PROFILES.iter().partition(|p| installed.profile(p.id));
        s.push_str("  Route: Eva chooses. Profiles installed:\n");
        for p in inst {
            let dflt = if p.id == default_profile { " (default)" } else { "" };
            s.push_str(&format!("  - {}{dflt}: {}\n", p.id, p.when));
        }
        if !missing.is_empty() {
            s.push_str(&format!("  Not installed: {}.\n", missing.iter().map(|p| p.id).collect::<Vec<_>>().join(", ")));
        }
    }
    s.push_str(&format!("  Default repo: {}", wb.default_repo.trim()));
    s.push_str("\n  Work on the owner's project or on existing code (fixing, changing, testing, reviewing) runs in the default repo: leave \"repo\" out. In a chat that belongs to a project, leaving \"repo\" out runs in that project's folder instead. Only a stand-alone one-off job that belongs to no project and touches no existing file (a picture, a 3D scene, a quick experiment) uses \"repo\":\"scratch\": it then runs in Eva's scratch folder.");
    s
}

// ------------------------------------------------------------------------------------------------
// Launch records (which policy Eva launched a run with)
// ------------------------------------------------------------------------------------------------

/// The pid wb prints for a detached launch ("Detached background factory spawned (pid=242212, …)").
pub fn pid_of(output: &str) -> Option<i64> {
    output.split("pid=").nth(1).and_then(|s| s.split(|c: char| !c.is_ascii_digit()).next()).and_then(|s| s.parse::<i64>().ok())
}

/// Records one launch. `chat` is `(dot_id, thread_id)` of the chat the launch was asked for in
/// (`thread_id` may be empty: the assistant's main chat), `None` for launches from elsewhere. The
/// "job finished" notice goes back to that chat (see `wb_plugin::post_finished_notices`).
#[allow(clippy::too_many_arguments)]
pub fn record_launch(
    db: &EvaDb,
    source: &str,
    actor: &str,
    repo: &str,
    profile: &str,
    workflow: &str,
    policy: &str,
    task: &str,
    output: &str,
    chat: Option<(&str, &str)>,
) -> Option<String> {
    let conn = db.open_conn().ok()?;
    let id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO run_launches (id, created_at, source, actor, repo, profile, workflow, policy, pid, task_chars, output, dot_id, thread_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        rusqlite::params![
            id,
            crate::db::now_iso(),
            source,
            actor,
            repo,
            profile,
            workflow,
            policy,
            pid_of(output),
            task.chars().count() as i64,
            output.chars().take(2000).collect::<String>(),
            chat.map(|(d, _)| d),
            chat.map(|(_, t)| t)
        ],
    ).ok()?;
    Some(id)
}

/// Records the new process `wb resume` started for run `run_id` (from the "Check again and
/// deliver" card), linked by the run id so the finished notice, `check_runs` and `send_file` keep
/// finding the run. Folder, chat, profile, workflow and policy come from Eva's latest launch of
/// that run when there is one.
pub fn record_resume(db: &EvaDb, actor: &str, run_id: &str, output: &str) {
    let Ok(conn) = db.open_conn() else { return };
    type Prev = (String, String, String, String, Option<String>, Option<String>);
    let prev: Option<Prev> = conn
        .query_row(
            "SELECT repo, profile, workflow, policy, dot_id, thread_id FROM run_launches WHERE run_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 1",
            [run_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .ok();
    let (repo, profile, workflow, policy, dot_id, thread_id) = prev.unwrap_or_else(|| (String::new(), String::new(), String::new(), POLICY_DEFAULT.to_string(), None, None));
    let _ = conn.execute(
        "INSERT INTO run_launches (id, created_at, source, actor, repo, profile, workflow, policy, pid, task_chars, output, dot_id, thread_id, run_id)
         VALUES (?1, ?2, 'card', ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9, ?10, ?11, ?12)",
        rusqlite::params![
            uuid::Uuid::new_v4().to_string(),
            crate::db::now_iso(),
            actor,
            repo,
            profile,
            workflow,
            policy,
            pid_of(output),
            output.chars().take(2000).collect::<String>(),
            dot_id,
            thread_id,
            run_id
        ],
    );
}

/// Launch records as `runs::Launch` rows (with `policy`), newest first.
pub fn launches(db: &EvaDb) -> Vec<crate::runs::Launch> {
    let Ok(conn) = db.open_conn() else { return Vec::new() };
    let Ok(mut stmt) = conn.prepare("SELECT created_at, output, pid, task_chars, policy FROM run_launches ORDER BY created_at DESC LIMIT 300") else {
        return Vec::new();
    };
    let rows = stmt.query_map([], |r| {
        Ok(crate::runs::Launch {
            created: crate::runs::parse_iso(&r.get::<_, String>(0)?).unwrap_or(0.0),
            output: r.get(1)?,
            pid: r.get(2)?,
            task_chars: r.get(3)?,
            policy: Some(r.get(4)?),
        })
    });
    match rows {
        Ok(rows) => rows.flatten().collect(),
        Err(_) => Vec::new(),
    }
}

// ------------------------------------------------------------------------------------------------
// Chat delegation
// ------------------------------------------------------------------------------------------------

/// Handles one `delegate_forge` action of an orchestrator turn: decide, launch (or refuse), record,
/// audit. Returns a structured notice (`task_started` or `task_not_started`), or `None` for an action
/// without a task. `chat` is `(dot_id, thread_id)` of the chat the action came from.
#[allow(clippy::too_many_arguments)]
pub fn delegate_from_chat_notice(
    cfg: &EvaConfig,
    db: &EvaDb,
    actor: &str,
    action: &Value,
    user_text: &str,
    env: &BinEnv,
    chat: Option<(&str, &str)>,
    reviewed: Option<&Delegation>,
) -> Option<crate::db::MessageNotice> {
    let task = action["task"].as_str().unwrap_or("");
    if task.trim().is_empty() {
        return None;
    }
    let installed = Installed::probe(env);
    let stored = stored_policy(db).map(|(p, _)| p);
    let wb = effective_workbench(cfg, db);
    let project = chat.and_then(|(_, thread)| crate::projects::project_for_runs(db, thread));
    let mut d = preview_delegation_in(&wb, stored, action, user_text, &installed, project.as_ref());
    if let Some(card) = reviewed {
        // A missing folder, a new default or an unavailable worker must not
        // silently hand an approved task to a different project or agent.
        let destination = if d.scratch {
            Some(PathBuf::from(&d.repo))
        } else {
            crate::run_folders::check(&wb, &d.repo).ok()
        };
        if destination.as_deref() != Some(Path::new(&card.repo)) || d.profile != card.profile
            || d.workflow != card.workflow || d.policy != card.policy
        {
            d.refused = Some("The folder, worker or run settings changed while you were deciding. Review the run again.".into());
        } else {
            d.repo = card.repo.clone();
        }
    }
    d.prepare(&wb);
    if let Some(why) = &d.refused {
        db.append_audit(
            actor,
            "eva_delegate_forge_refused",
            &format!("repo={} profile={} workflow={} policy={} reason={why}", d.repo, d.profile, d.workflow, d.policy),
        );
        return Some(crate::db::MessageNotice::new("task_not_started", why.clone()));
    }
    match crate::wb_plugin::launch_wb_task_with(&wb, &d.repo, &d.profile, &d.workflow, task, d.policy, env, eva_worklevel::current_level(&db.data_dir())) {
        Ok(out) => {
            let launch = record_launch(db, "chat", actor, &d.repo, &d.profile, &d.workflow, d.policy, task, &out, chat);
            db.append_audit(
                actor,
                "eva_delegate_forge",
                &format!("repo={} profile={} workflow={} policy={} task={task}", d.repo, d.profile, d.workflow, d.policy),
            );
            let mut note = started_note(&d);
            for n in &d.notes {
                note.push(' ');
                note.push_str(n);
            }
            let mut notice = crate::db::MessageNotice::new("task_started", note);
            if chat.is_some() {
                if let Some(id) = crate::wb_plugin::id_of_started(&wb.wb_bin, &out).filter(|id| crate::runs::valid_run_id(id)) {
                    // Save the PID/time match before the owner can follow the link.
                    // An id parsed from free text alone never grants file access.
                    if let Some(key) = launch.filter(|_| crate::wb_plugin::extract_run_id(&out).is_none()) {
                        crate::wb_plugin::remember_run_id(db, &key, &id);
                    }
                    notice.data = Some(serde_json::json!({"run_id": id, "repo": db.secrets_vault.scrub_output(&repo_name(&d.repo))}));
                }
            }
            Some(notice)
        }
        Err(e) => Some(crate::db::MessageNotice::new(
            "task_not_started",
            format!("The run did not start: {e}"),
        )),
    }
}

/// Handles one `delegate_forge` action of an orchestrator turn: decide, launch (or refuse), record,
/// audit. Returns the chat note, `None` for an action without a task.
#[allow(dead_code)]
pub fn delegate_from_chat(cfg: &EvaConfig, db: &EvaDb, actor: &str, action: &Value, user_text: &str, env: &BinEnv) -> Option<String> {
    delegate_from_chat_notice(cfg, db, actor, action, user_text, env, None, None).map(|n| n.text)
}

// ------------------------------------------------------------------------------------------------
// HTTP: GET / PUT /api/workbench/route
// ------------------------------------------------------------------------------------------------

#[derive(Clone)]
pub struct RouteState {
    pub cfg: Arc<EvaConfig>,
    pub db: EvaDb,
    pub env: Option<Arc<BinEnv>>,
    /// Served on the local socket (no Cloudflare header there; the socket's permission is the check).
    pub computer: bool,
}

impl RouteState {
    fn env(&self) -> BinEnv {
        self.env.as_deref().cloned().unwrap_or_else(BinEnv::from_process)
    }
}

/// The body of `GET /api/workbench/route` (and of a successful `PUT`).
pub fn route_json(cfg: &EvaConfig, db: &EvaDb, env: &BinEnv) -> Value {
    let pol = current_policy(cfg, db);
    let installed = Installed::probe(env);
    let agy_path = installed.agy().map(Path::to_path_buf);
    let (default_profile, default_profile_source) = first_pick(cfg, db);
    let profiles: Vec<Value> = PROFILES
        .iter()
        .map(|p| {
            json!({
                "id": p.id,
                "label": p.label,
                "installed": installed.profile(p.id),
                "allowed": pol.policy != POLICY_AGY_ONLY || p.id == AGY_PROFILE,
            })
        })
        .collect();
    let workflows: Vec<Value> = WORKFLOWS.iter().map(|(id, label, detail)| json!({ "id": id, "label": label, "detail": detail })).collect();
    json!({
        "policy": pol.policy,
        "policy_label": policy_label(pol.policy),
        "source": pol.source,
        "changed_at": pol.changed_at,
        "detail": if pol.policy == POLICY_AGY_ONLY { AGY_ONLY_DETAIL } else { DEFAULT_DETAIL },
        "agy": {
            "installed": agy_path.is_some(),
            "version": agy_path.as_deref().and_then(agy_version),
            "enforced_by_wb": wb_knows_agy_only(&cfg.workbench.wb_bin),
        },
        "default_profile": default_profile,
        "default_profile_source": default_profile_source,
        "can_set_default_profile": true,
        // The agent a run started now uses when it names none.
        "run_profile": if pol.policy == POLICY_AGY_ONLY { AGY_PROFILE.to_string() } else { default_profile.clone() },
        "profiles": profiles,
        "workflows": workflows,
        // The folders a run may start in (`crate::run_folders`), the projects' folders included.
        "run_folders": crate::run_folders::folders_json(&effective_workbench(cfg, db)),
        "allow_new_folder": true,
    })
}

fn err(status: StatusCode, code: &str, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "error": msg.into(), "code": code }))).into_response()
}

/// Same Cloudflare Access rule as `check_cf_access` in main.rs; returns the actor.
fn owner(cfg: &EvaConfig, headers: &HeaderMap) -> Result<String, Response> {
    let allowed = &cfg.server.cf_access_allowed_emails;
    if allowed.is_empty() {
        return Ok("local-owner".into());
    }
    let email = headers.get("cf-access-authenticated-user-email").and_then(|v| v.to_str().ok()).map(str::trim).unwrap_or("");
    if !email.is_empty() && allowed.iter().any(|a| a.eq_ignore_ascii_case(email)) {
        Ok(email.to_string())
    } else {
        Err(err(StatusCode::FORBIDDEN, "forbidden", "Cloudflare Zero Trust Access header missing or email not allowlisted"))
    }
}

/// The audit actor: `local-socket` on the computer, else the Cloudflare rule of [`owner`].
fn actor_for(s: &RouteState, headers: &HeaderMap) -> Result<String, Response> {
    if s.computer { Ok("local-socket".into()) } else { owner(&s.cfg, headers) }
}

async fn api_get(State(s): State<RouteState>, headers: HeaderMap) -> Response {
    if let Err(e) = actor_for(&s, &headers) {
        return e;
    }
    let env = s.env();
    match tokio::task::spawn_blocking(move || route_json(&s.cfg, &s.db, &env)).await {
        Ok(v) => Json(v).into_response(),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Reading the run route failed."),
    }
}

/// Outcome of a `PUT` body, decided before anything is stored.
pub fn parse_put(body: &[u8]) -> Result<&'static str, String> {
    let v: Value = serde_json::from_slice(body).map_err(|_| "The body must be JSON like {\"policy\": \"agy-only\"}.".to_string())?;
    match v["policy"].as_str().and_then(normalize_policy) {
        Some(p) => Ok(p),
        None => Err("policy must be \"default\" or \"agy-only\".".into()),
    }
}

/// A `PUT /api/workbench/route` body: `policy` and/or `default_profile`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoutePut {
    pub policy: Option<&'static str>,
    /// `Some(None)`: back to the file's value; `Some(Some(id))`: a known profile.
    pub first_pick: Option<Option<String>>,
}

/// Checks a `PUT` body before anything is stored: (status, code, sentence) when refused.
pub fn parse_route_put(body: &[u8]) -> Result<RoutePut, (StatusCode, &'static str, String)> {
    let invalid = |m: &str| (StatusCode::UNPROCESSABLE_ENTITY, "invalid_policy", m.to_string());
    let v: Value = serde_json::from_slice(body).map_err(|_| invalid("The body must be JSON like {\"policy\": \"agy-only\"}."))?;
    let policy = match v.get("policy") {
        None => None,
        Some(_) => Some(parse_put(body).map_err(|m| invalid(&m))?),
    };
    let first_pick = match v.get("default_profile") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(p)) if p.trim().is_empty() => Some(None),
        Some(Value::String(p)) => match profile_info(p.trim()) {
            Some(info) => Some(Some(info.id.to_string())),
            None => {
                return Err((
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "unknown_profile",
                    format!("There is no agent called {}, so Eva's first pick was not changed.", clip(p.trim(), 40)),
                ))
            }
        },
        Some(_) => {
            return Err((
                StatusCode::UNPROCESSABLE_ENTITY,
                "unknown_profile",
                "default_profile must be the name of an agent, or null for the file's value.".to_string(),
            ))
        }
    };
    if policy.is_none() && first_pick.is_none() {
        return Err(invalid("Send policy (\"default\" or \"agy-only\") or default_profile."));
    }
    Ok(RoutePut { policy, first_pick })
}

async fn api_put(State(s): State<RouteState>, headers: HeaderMap, body: Bytes) -> Response {
    let actor = match actor_for(&s, &headers) {
        Ok(a) => a,
        Err(e) => return e,
    };
    let put = match parse_route_put(&body) {
        Ok(p) => p,
        Err((status, code, msg)) => return err(status, code, msg),
    };
    let env = s.env();
    let res = tokio::task::spawn_blocking(move || {
        let installed = Installed::probe(&env);
        // Everything is checked before anything is stored.
        if put.policy == Some(POLICY_AGY_ONLY) && installed.agy().is_none() {
            return Err(err(
                StatusCode::CONFLICT,
                "agy_missing",
                "Antigravity (agy) is not installed on the server, so runs cannot be limited to it. The route was not changed.",
            ));
        }
        if let Some(Some(p)) = &put.first_pick {
            if !installed.profile(p) {
                return Err(err(
                    StatusCode::CONFLICT,
                    "profile_missing",
                    format!("{} is not installed on the server, so Eva's first pick was not changed.", profile_label(p).unwrap_or_else(|| p.clone())),
                ));
            }
        }
        if let Some(policy) = put.policy {
            let before = current_policy(&s.cfg, &s.db).policy;
            set_policy(&s.db, policy, &actor).map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, "storage_error", e))?;
            s.db.append_audit(&actor, "workbench_route_changed", &format!("from={before} to={policy}"));
        }
        if let Some(pick) = &put.first_pick {
            let (before, _) = first_pick(&s.cfg, &s.db);
            set_first_pick(&s.db, pick.as_deref(), &actor).map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, "storage_error", e))?;
            let (after, _) = first_pick(&s.cfg, &s.db);
            s.db.append_audit(&actor, "workbench_first_pick_changed", &format!("from={before} to={after}"));
        }
        Ok(route_json(&s.cfg, &s.db, &env))
    })
    .await;
    match res {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(r)) => r,
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Changing the run route failed."),
    }
}

pub fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb) -> Router<S> {
    routes_with_env(cfg, db, None)
}

/// The same routes for the local socket router (no Cloudflare check; the audit actor is
/// `local-socket`).
pub fn computer_routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb) -> Router<S> {
    routes_for(cfg, db, None, true)
}

pub fn routes_with_env<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb, env: Option<Arc<BinEnv>>) -> Router<S> {
    routes_for(cfg, db, env, false)
}

pub fn routes_for<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb, env: Option<Arc<BinEnv>>, computer: bool) -> Router<S> {
    Router::new().route("/api/workbench/route", get(api_get).put(api_put)).with_state(RouteState { cfg, db, env, computer })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn temp_dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("eva-route-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn wb_cfg(repo: &Path) -> WorkbenchPluginConfig {
        WorkbenchPluginConfig { default_repo: repo.display().to_string(), ..Default::default() }
    }

    /// A fake home whose `~/.local/bin` holds the given stub binaries (PATH empty).
    #[cfg(unix)]
    pub fn fake_env(dir: &Path, bins: &[&str]) -> BinEnv {
        let bin = dir.join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        for b in bins {
            crate::omp_subagent::write_exec_script(&bin.join(b), "#!/bin/sh\necho \"Antigravity 1.5.23\"\n");
        }
        BinEnv { path: Some(OsString::new()), home: Some(dir.to_path_buf()), overrides: HashMap::new() }
    }

    #[test]
    fn message_cues_are_whole_words_any_case() {
        for yes in ["Fix the login bug, agy only", "AGY-ONLY please", "use agy for this", "do it with agy.", "Antigravity only!", "gemini subscription only"] {
            assert!(message_asks_agy_only(yes), "{yes}");
        }
        for no in ["fix the agyle board", "using agy", "magy only", "antigravity is great", "gemini subscription"] {
            assert!(!message_asks_agy_only(no), "{no}");
        }
    }

    #[test]
    fn resolver_validates_and_forces() {
        let dir = crate::projects::canonicalize_clean(temp_dir()).unwrap();
        let repo = dir.join("demo-repo");
        std::fs::create_dir_all(&repo).unwrap();
        let cfg = wb_cfg(&repo);
        let all = Installed::with(&["omp", "claude", "agy"]);

        // Model's valid choice is kept.
        let a = json!({"repo": repo.display().to_string(), "profile": "claude-cli", "workflow": "sdlc", "task": "x"});
        let d = resolve_delegation(&cfg, None, &a, "fix it", &all);
        assert_eq!((d.profile.as_str(), d.workflow.as_str(), d.policy, d.policy_from), ("claude-cli", "sdlc", POLICY_DEFAULT, "config"));
        assert!(d.notes.is_empty() && d.refused.is_none());

        // Unknown workflow -> explain-loop; unknown or not-installed profile -> default; bad repo -> default repo.
        let a = json!({"repo": "/no/such/folder", "profile": "codex-cli", "workflow": "yolo", "task": "x"});
        let d = resolve_delegation(&cfg, None, &a, "fix it", &all);
        assert_eq!((d.profile.as_str(), d.workflow.as_str()), ("omp-gemini", "explain-loop"));
        assert_eq!(d.repo, repo.display().to_string());
        assert_eq!(d.notes.len(), 3, "{:?}", d.notes);
        let d = resolve_delegation(&cfg, None, &json!({"profile": "auto", "repo": "demo-repo"}), "", &all);
        assert_eq!(d.profile, "omp-gemini");
        assert_eq!(d.repo, repo.display().to_string(), "a relative repo is not trusted");

        // "scratch" runs in the scratch folder, made when missing; the project folder is left alone.
        let scratch = dir.join("scratch-jobs");
        let cfg_s = WorkbenchPluginConfig { scratch_repo: scratch.display().to_string(), ..wb_cfg(&repo) };
        assert!(!scratch.exists());
        let d = resolve_delegation(&cfg_s, None, &json!({"repo": "Scratch", "task": "x"}), "", &all);
        assert_eq!(d.repo, scratch.display().to_string());
        assert!(scratch.is_dir() && d.refused.is_none(), "{:?}", d.refused);
        assert_eq!(d.notes, vec!["This job belongs to no project, so it runs in the scratch folder scratch-jobs.".to_string()]);
        // Work on existing code stays in the project even when the model asked for scratch…
        for (text, task) in [("Fix the failing login test", "x"), ("please do it", "Refactor src/auth.rs"), ("", "Update config.toml for the service"), ("Why does the deploy break?", "look into it")] {
            let d = resolve_delegation(&cfg_s, None, &json!({"repo": "scratch", "task": task}), text, &all);
            assert_eq!(d.repo, repo.display().to_string(), "{text} / {task}");
            assert!(d.notes.len() == 1 && d.notes[0].contains("reads like work on your project") && d.notes[0].contains("demo-repo"), "{:?}", d.notes);
        }
        // …and "from scratch" is not a request for the scratch folder.
        assert!(!message_asks_scratch("Rewrite the login page from scratch"));
        let d = resolve_delegation(&cfg_s, None, &json!({"task": "Rewrite the login page"}), "Rewrite the login page from scratch", &all);
        assert_eq!(d.repo, repo.display().to_string());
        assert!(d.notes.is_empty(), "{:?}", d.notes);
        // The owner's words, or a one-off job, reach the scratch folder even when the model names no folder.
        for (text, task) in [("Start a job in the scratch folder: tidy the notes", "tidy the notes"), ("Make a 3D scene of a garden gnome with Blender", "create the scene"), ("do it", "Write a haiku about rain into a text file")] {
            let d = resolve_delegation(&cfg_s, None, &json!({"task": task}), text, &all);
            assert_eq!(d.repo, scratch.display().to_string(), "{text} / {task}");
            assert_eq!(d.notes.len(), 1, "{:?}", d.notes);
        }
        for task in ["Read the files and make an inventory", "Locate the screenshot and report its size"] {
            let d = resolve_delegation(&cfg_s, None, &json!({"task": task}), "Files in Documents. Repo link provided for reference.", &all);
            assert_eq!(d.repo, scratch.display().to_string());
        }
        // A one-off word inside project work does not move the work, and a named folder always wins.
        let d = resolve_delegation(&cfg_s, None, &json!({"task": "Fix the Blender export bug"}), "The Blender export is broken, fix it", &all);
        assert_eq!(d.repo, repo.display().to_string());
        assert!(d.notes.is_empty(), "{:?}", d.notes);
        let d = resolve_delegation(&cfg_s, None, &json!({"repo": repo.display().to_string(), "task": "Make a poem"}), "in the scratch folder", &all);
        assert_eq!(d.repo, repo.display().to_string());
        // …unless the owner says scratch. One-off jobs are not caught by the cues.
        let d = resolve_delegation(&cfg_s, None, &json!({"repo": "scratch", "task": "Fix the script"}), "Try a fix in the scratch folder", &all);
        assert_eq!(d.repo, scratch.display().to_string());
        for (text, task) in [("Make a 3D scene of a garden gnome and render a picture", "Render a gnome scene with Blender to gnome.png"), ("Write a haiku about rain into a text file", "haiku.txt"), ("Draw a test picture of a prefix tree", "x")] {
            assert!(!looks_like_project_work(text, task), "{text} / {task}");
        }
        // A scratch folder that cannot be made refuses the run; it does not fall back to the project.
        let blocker = dir.join("a-file");
        std::fs::write(&blocker, "x").unwrap();
        let cfg_bad = WorkbenchPluginConfig { scratch_repo: blocker.join("under").display().to_string(), ..wb_cfg(&repo) };
        let d = resolve_delegation(&cfg_bad, None, &json!({"repo": "scratch", "task": "x"}), "", &all);
        assert!(d.refused.as_deref().unwrap_or("").contains("could not create the scratch folder"), "{:?}", d.refused);
        assert_ne!(d.repo, repo.display().to_string());

        // agy-only from the message, from the model, from the owner: always agy-cli.
        let a = json!({"profile": "omp-claude", "task": "x"});
        let d = resolve_delegation(&cfg, None, &a, "Do this with agy", &all);
        assert_eq!((d.profile.as_str(), d.policy, d.policy_from), (AGY_PROFILE, POLICY_AGY_ONLY, "message"));
        let d = resolve_delegation(&cfg, None, &json!({"profile": "omp-claude", "policy": "agy-only"}), "", &all);
        assert_eq!((d.profile.as_str(), d.policy, d.policy_from), (AGY_PROFILE, POLICY_AGY_ONLY, "model"));
        let d = resolve_delegation(&cfg, Some("agy-only"), &a, "", &all);
        assert_eq!((d.profile.as_str(), d.policy, d.policy_from), (AGY_PROFILE, POLICY_AGY_ONLY, "owner"));

        // Config agy-only works without a stored value; a stored "default" wins over the config.
        let mut c2 = cfg.clone();
        c2.run_policy = "agy-only".into();
        assert_eq!(resolve_delegation(&c2, None, &a, "", &all).policy, POLICY_AGY_ONLY);
        assert_eq!(resolve_delegation(&c2, Some("default"), &a, "", &all).profile, "omp-claude");

        // agy missing under agy-only: refused, never another profile.
        let no_agy = Installed::with(&["omp", "claude"]);
        let d = resolve_delegation(&cfg, Some("agy-only"), &a, "", &no_agy);
        assert_eq!(d.refused.as_deref(), Some(AGY_MISSING));
        assert_eq!(d.profile, AGY_PROFILE);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_message_or_the_model_cannot_loosen_a_stored_agy_only() {
        let dir = temp_dir();
        let cfg = wb_cfg(&dir);
        let all = Installed::with(&["omp", "claude", "codex", "agy"]);
        for (action, text) in [
            (json!({"policy": "default", "profile": "omp-gemini"}), "use the default route, not agy only? no: Eva chooses"),
            (json!({"policy": "DEFAULT", "profile": "claude-cli"}), "please use claude this time"),
            (json!({"profile": "codex-cli"}), "policy default"),
        ] {
            let d = resolve_delegation(&cfg, Some("agy-only"), &action, text, &all);
            assert_eq!((d.policy, d.profile.as_str(), d.policy_from), (POLICY_AGY_ONLY, AGY_PROFILE, "owner"), "{action} / {text}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn catalog_under_both_policies() {
        let cfg = WorkbenchPluginConfig { default_repo: "/home/x/demo-repo".into(), ..Default::default() };
        let inst = Installed::with(&["omp", "agy"]);
        let c = prompt_catalog(&cfg, POLICY_DEFAULT, &inst);
        assert!(c.contains("delegate_forge") && c.contains("Route: Eva chooses"), "{c}");
        assert!(c.contains(r#""repo":"scratch""#) && c.contains("belongs to no project") && c.contains("leave \"repo\" out"), "{c}");
        assert!(c.contains("- omp-gemini (default):") && c.contains("- agy-cli:") && c.contains("- omp-claude:"), "{c}");
        assert!(c.contains("- local-api:") && c.contains("- local-auto:"), "{c}");
        assert!(c.contains("Not installed: claude-cli, codex-cli, pi, freehand, freehand-chatgpt, freehand-claude, freehand-copilot, freehand-local."), "{c}");
        assert!(c.contains("Default repo: /home/x/demo-repo") && c.contains("explain-loop = plan"), "{c}");
        assert!(!c.contains("/home/user/demo-repo"), "no hard-coded repo");
        assert!(c.len() < 1800, "compact: {} chars", c.len());

        let a = prompt_catalog(&cfg, POLICY_AGY_ONLY, &inst);
        assert!(a.contains("Route: Antigravity only") && a.contains("agy-cli"), "{a}");
        for other in ["omp-gemini", "omp-claude", "omp-codex", "claude-cli", "codex-cli", "- pi"] {
            assert!(!a.contains(other), "{other} listed under agy-only: {a}");
        }
        assert!(!a.contains("NOT installed"));
        assert!(prompt_catalog(&cfg, POLICY_AGY_ONLY, &Installed::with(&["omp"])).contains("agy is NOT installed"));
    }

    #[cfg(unix)]
    #[test]
    fn bins_resolve_like_wb() {
        let dir = temp_dir();
        let env = fake_env(&dir, &["agy", "omp"]);
        let inst = Installed::probe(&env);
        assert!(inst.agy().is_some() && inst.profile("omp-gemini") && inst.profile("omp-codex"));
        assert!(!inst.profile("claude-cli") && !inst.profile("nope"));
        // Override wins; PATH needs the executable bit.
        let other = dir.join("elsewhere");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("claude"), "x").unwrap();
        let mut e2 = env.clone();
        e2.path = Some(other.clone().into_os_string());
        assert!(e2.resolve("claude").is_none(), "not executable on PATH");
        e2.overrides.insert("WB_CLAUDE_BIN".into(), other.join("claude").display().to_string());
        assert_eq!(e2.resolve("claude"), Some(other.join("claude")));
        assert_eq!(agy_version(inst.agy().unwrap()).as_deref(), Some("1.5.23"));
        assert_eq!(parse_version("agy version v2.0.1-beta (abc)\n"), Some("2.0.1-beta".into()));
        assert_eq!(parse_version("antigravity\n"), Some("antigravity".into()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn standalone_agents_prefer_windows_executables_and_respect_pinned_choices() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("fresh");
        let npm = root.path().join("shim folder");
        std::fs::create_dir_all(&npm).unwrap();
        let stub = |path: PathBuf| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "fixture only").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
            path
        };
        for (name, dir) in [
            ("pi", ".pi/agent/bin"), ("omp", ".local/bin"),
            ("codex", ".cargo/bin"), ("claude", ".local/bin"),
        ] {
            let mut env = BinEnv {
                path: Some(npm.clone().into_os_string()),
                home: Some(home.clone()),
                ..BinEnv::default()
            };
            assert!(env.agent_binary(name, true).is_none());
            let bare = stub(npm.join(name));
            assert!(env.agent_binary(name, true).is_none());
            let shim = stub(npm.join(format!("{name}.cmd")));
            assert_eq!(env.agent_binary(name, true), Some(shim));
            let exe = stub(home.join(dir).join(format!("{name}.exe")));
            assert_eq!(env.agent_binary(name, true), Some(exe));
            if matches!(name, "omp" | "pi") {
                assert_eq!(env.agent_binary(name, false), Some(bare));
            }
            let key = format!("WB_{}_BIN", name.to_ascii_uppercase());
            let custom = stub(home.join(format!("custom {name}.exe")));
            env.overrides.insert(key.clone(), custom.display().to_string());
            assert_eq!(env.agent_binary(name, true), Some(custom));
            for other in [home.join("missing.exe"), PathBuf::from("relative.exe")] {
                env.overrides.insert(key.clone(), other.display().to_string());
                assert!(env.agent_binary(name, true).is_none());
                if cfg!(windows) || matches!(name, "omp" | "pi") {
                    assert!(crate::freehand_chat::resolve_cli_bin(&env, name).is_none());
                }
            }
        }
    }

    #[test]
    fn stored_policy_overrides_config() {
        let dir = temp_dir();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let mut cfg = EvaConfig::default();
        assert_eq!(current_policy(&cfg, &db), PolicyState { policy: POLICY_DEFAULT, source: "config", changed_at: None });
        cfg.workbench.run_policy = "agy-only".into();
        assert_eq!(current_policy(&cfg, &db).policy, POLICY_AGY_ONLY);
        set_policy(&db, POLICY_DEFAULT, "owner").unwrap();
        let p = current_policy(&cfg, &db);
        assert_eq!((p.policy, p.source), (POLICY_DEFAULT, "owner"));
        assert!(p.changed_at.is_some());
        set_policy(&db, POLICY_AGY_ONLY, "owner").unwrap();
        assert_eq!(current_policy(&cfg, &db).policy, POLICY_AGY_ONLY);
        assert_eq!(launch_policy(&cfg, &db, Some("normal message")), POLICY_AGY_ONLY);
        set_policy(&db, POLICY_DEFAULT, "owner").unwrap();
        assert_eq!(launch_policy(&cfg, &db, Some("normal message")), POLICY_DEFAULT);
        assert_eq!(launch_policy(&cfg, &db, Some("antigravity only")), POLICY_AGY_ONLY);
        assert_eq!(overview_route(&cfg, &db), json!({"policy": "default", "policy_label": "Eva chooses"}));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn put_body_validation() {
        assert_eq!(parse_put(br#"{"policy":"agy-only"}"#), Ok(POLICY_AGY_ONLY));
        assert_eq!(parse_put(br#"{"policy":" Default "}"#), Ok(POLICY_DEFAULT));
        for bad in [&br#"{"policy":"claude"}"#[..], br#"{"policy":null}"#, br#"{}"#, b"not json", br#"{"policy":1}"#] {
            assert!(parse_put(bad).is_err(), "{}", String::from_utf8_lossy(bad));
        }
    }

    /// `GET`/`PUT /api/workbench/route` over a real socket: shape, 422 for anything but the two
    /// policies, 409 when agy is missing (unchanged), audit line, stored override.
    #[cfg(unix)]
    #[tokio::test]
    async fn route_endpoints_validate_and_store() {
        let dir = temp_dir();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let mut cfg = EvaConfig::default();
        cfg.workbench.wb_bin = dir.join("no-such-wb").display().to_string();
        cfg.workbench.default_repo = "/home/x/demo-repo".into();
        let cfg = Arc::new(cfg);
        let with_agy = Arc::new(fake_env(&dir.join("h1"), &["agy", "omp"]));
        let no_agy = Arc::new(fake_env(&dir.join("h2"), &["omp"]));
        let mut bases = Vec::new();
        for env in [with_agy, no_agy] {
            let app: Router = routes_with_env(Arc::clone(&cfg), db.clone(), Some(env));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            bases.push(format!("http://{}/api/workbench/route", listener.local_addr().unwrap()));
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        }
        let got = tokio::task::spawn_blocking(move || {
            let call = |url: &str, body: Option<&str>| -> (u16, Value) {
                let res = match body {
                    Some(b) => ureq::put(url).set("Content-Type", "application/json").send_string(b),
                    None => ureq::get(url).call(),
                };
                match res {
                    Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
                    Err(ureq::Error::Status(c, r)) => (c, r.into_json().unwrap_or(Value::Null)),
                    Err(e) => panic!("{e}"),
                }
            };
            let (a, b) = (&bases[0], &bases[1]);
            vec![
                call(a, None),
                call(b, Some(r#"{"policy":"agy-only"}"#)),
                call(a, Some(r#"{"policy":"claude"}"#)),
                call(a, Some("nope")),
                call(a, Some(r#"{"policy":"agy-only"}"#)),
                call(b, None),
                call(a, Some(r#"{"policy":"default"}"#)),
            ]
        })
        .await
        .unwrap();
        let codes: Vec<u16> = got.iter().map(|g| g.0).collect();
        assert_eq!(codes, [200, 409, 422, 422, 200, 200, 200]);
        let g = &got[0].1;
        assert_eq!((g["policy"].as_str(), g["policy_label"].as_str(), g["source"].as_str()), (Some("default"), Some("Eva chooses"), Some("config")));
        assert!(g["changed_at"].is_null());
        assert_eq!(g["agy"], json!({"installed": true, "version": "1.5.23", "enforced_by_wb": false}));
        assert_eq!(g["default_profile"], "omp-gemini");
        assert_eq!(g["profiles"].as_array().unwrap().len(), PROFILES.len());
        assert!(g["profiles"].as_array().unwrap().iter().all(|p| p["allowed"] == true));
        assert_eq!(g["workflows"][0], json!({"id": "explain-loop", "label": "Plan first, then build", "detail": WORKFLOWS[0].2}));
        assert_eq!((got[1].1["code"].as_str(), got[2].1["code"].as_str(), got[3].1["code"].as_str()), (Some("agy_missing"), Some("invalid_policy"), Some("invalid_policy")));
        let put = &got[4].1;
        assert_eq!((put["policy"].as_str(), put["policy_label"].as_str(), put["source"].as_str()), (Some("agy-only"), Some("Antigravity only"), Some("owner")));
        assert_eq!(put["detail"], AGY_ONLY_DETAIL);
        assert!(put["changed_at"].is_string());
        let allowed: Vec<&str> = put["profiles"].as_array().unwrap().iter().filter(|p| p["allowed"] == true).map(|p| p["id"].as_str().unwrap()).collect();
        assert_eq!(allowed, [AGY_PROFILE]);
        assert_eq!(got[5].1["agy"]["installed"], false, "the second server sees no agy");
        assert_eq!(got[5].1["policy"], "agy-only", "a stored policy is shown even when agy went missing");
        assert_eq!((got[6].1["policy"].as_str(), got[6].1["source"].as_str()), (Some("default"), Some("owner")));
        let audit = db.list_audit(10).unwrap();
        let changes: Vec<&str> = audit.iter().filter(|a| a.action == "workbench_route_changed").map(|a| a.detail.as_str()).collect();
        assert_eq!(changes, ["from=agy-only to=default", "from=default to=agy-only"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The chat launch path end to end with a stub wb: argv, forced profile, `--policy` only when wb
    /// advertises it, the launch record, the audit line and the chat note; refusal launches nothing.
    #[cfg(unix)]
    #[test]
    fn chat_delegation_launches_through_the_resolver() {
        let dir = temp_dir();
        let repo = dir.join("demo-repo");
        std::fs::create_dir_all(&repo).unwrap();
        let argv = dir.join("argv.log");
        let wb = dir.join("wb");
        let help = dir.join("help.txt");
        std::fs::write(&help, "--policy <POLICY>  Data policy: default | strict-client-local-only\n").unwrap();
        crate::omp_subagent::write_exec_script(
            &wb,
            &format!(
                "#!/bin/sh\nif [ \"$1 $2\" = \"run --help\" ]; then cat '{}'; exit 0; fi\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}'\necho 'Detached background factory spawned (pid=4242, workflow=x, profile=y, ram_guard>=2GB).'\n",
                help.display(),
                argv.display()
            ),
        );
        let mut cfg = EvaConfig::default();
        cfg.workbench.wb_bin = wb.display().to_string();
        cfg.workbench.default_repo = repo.display().to_string();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        // The fake wb below has no --safety, so this computer is at Balanced (today's behaviour).
        eva_worklevel::set(&db.data_dir(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        let env = fake_env(&dir, &["agy", "omp"]);

        // Default policy, model asks for omp-claude + sdlc.
        let act = json!({"action": "delegate_forge", "repo": repo.display().to_string(), "profile": "omp-claude", "workflow": "sdlc", "task": "Fix the login test"});
        let note = delegate_from_chat(&cfg, &db, "owner", &act, "fix the login test", &env).unwrap();
        assert_eq!(note, "Started a run in demo-repo with Claude subscription (omp), plan and build without stopping.");
        let args = std::fs::read_to_string(&argv).unwrap();
        assert!(args.contains("--profile\nomp-claude\n--workflow\nsdlc\n") && !args.contains("--policy"), "{args}");

        // Owner stores agy-only; the model still asks for omp-claude; the wb here does not know agy-only.
        set_policy(&db, POLICY_AGY_ONLY, "owner").unwrap();
        let act = json!({"action": "delegate_forge", "profile": "omp-claude", "workflow": "explain-loop", "task": "Second task"});
        let note = delegate_from_chat(&cfg, &db, "owner", &act, "use the default route please", &env).unwrap();
        assert_eq!(note, "Started a run in demo-repo with Antigravity (Gemini subscription), plan first then build.");
        let args = std::fs::read_to_string(&argv).unwrap();
        assert!(args.contains("--profile\nagy-cli\n") && !args.contains("--policy"), "{args}");

        // A wb that advertises agy-only gets `--policy agy-only` (new binary path = new cache key).
        let wb2 = dir.join("wb2");
        std::fs::copy(&wb, &wb2).unwrap();
        std::fs::write(&help, "--policy <POLICY>  default | strict-client-local-only | agy-only\n").unwrap();
        let mut cfg2 = cfg.clone();
        cfg2.workbench.wb_bin = wb2.display().to_string();
        delegate_from_chat(&cfg2, &db, "owner", &act, "", &env).unwrap();
        let args = std::fs::read_to_string(&argv).unwrap();
        assert!(args.contains("--profile\nagy-cli\n") && args.contains("--policy\nagy-only\n--bg\n"), "{args}");

        // agy missing: refused, nothing launched.
        std::fs::remove_file(&argv).unwrap();
        let no_agy = fake_env(&temp_dir(), &["omp"]);
        let note = delegate_from_chat(&cfg, &db, "owner", &act, "", &no_agy).unwrap();
        assert_eq!(note, AGY_MISSING);
        assert!(!argv.exists(), "nothing was launched");
        assert!(delegate_from_chat(&cfg, &db, "owner", &json!({"task": "  "}), "", &env).is_none());

        // Records and audit.
        let ls = launches(&db);
        assert_eq!(ls.len(), 3);
        assert_eq!(ls.iter().filter(|l| l.policy.as_deref() == Some(POLICY_AGY_ONLY)).count(), 2);
        assert!(ls.iter().all(|l| l.pid == Some(4242)));
        let audit = db.list_audit(10).unwrap();
        assert!(audit.iter().any(|a| a.action == "eva_delegate_forge" && a.detail.contains("profile=agy-cli workflow=explain-loop policy=agy-only")));
        assert!(audit.iter().any(|a| a.action == "eva_delegate_forge_refused"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A fake home with detectable stubs. The first-pick API must never execute them.
    fn plain_env(dir: &Path, bins: &[&str]) -> BinEnv {
        let bin = dir.join(".local").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for b in bins {
            std::fs::write(bin.join(format!("{b}{}", std::env::consts::EXE_SUFFIX)), "x").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(bin.join(b), std::fs::Permissions::from_mode(0o700)).unwrap();
            }
        }
        BinEnv { path: Some(OsString::new()), home: Some(dir.to_path_buf()), overrides: HashMap::new() }
    }

    #[test]
    fn stored_first_pick_is_used_where_the_file_value_was() {
        let dir = temp_dir();
        let repo = dir.join("demo-repo");
        std::fs::create_dir_all(&repo).unwrap();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let mut cfg = EvaConfig::default();
        cfg.workbench.default_repo = repo.display().to_string();
        assert_eq!(first_pick(&cfg, &db), ("omp-gemini".to_string(), "config"));
        cfg.workbench.default_profile = "  ".into();
        assert_eq!(first_pick(&cfg, &db).0, FALLBACK_PROFILE);
        cfg.workbench.default_profile = "codex-cli".into();
        assert_eq!(first_pick(&cfg, &db), ("codex-cli".to_string(), "config"));

        set_first_pick(&db, Some("claude-cli"), "owner").unwrap();
        assert_eq!(first_pick(&cfg, &db), ("claude-cli".to_string(), "owner"));
        assert_eq!(effective_workbench(&cfg, &db).default_profile, "claude-cli");
        let all = Installed::with(&["omp", "claude", "codex", "agy"]);
        // The resolver and the catalog use it when the model names no (usable) profile.
        let d = resolve_delegation(&effective_workbench(&cfg, &db), None, &json!({"task": "x"}), "", &all);
        assert_eq!(d.profile, "claude-cli");
        let c = prompt_catalog(&effective_workbench(&cfg, &db), POLICY_DEFAULT, &all);
        assert!(c.contains("- claude-cli (default):"), "{c}");
        // Under agy-only it is kept but not used.
        let d = resolve_delegation(&effective_workbench(&cfg, &db), Some(POLICY_AGY_ONLY), &json!({"task": "x"}), "", &all);
        assert_eq!(d.profile, AGY_PROFILE);
        assert_eq!(first_pick(&cfg, &db).0, "claude-cli");
        // A stored value that is no profile any more counts as none.
        set_first_pick(&db, Some("retired-agent"), "owner").unwrap();
        assert_eq!(first_pick(&cfg, &db), ("codex-cli".to_string(), "config"));
        set_first_pick(&db, Some("pi"), "owner").unwrap();
        set_first_pick(&db, None, "owner").unwrap();
        assert_eq!(first_pick(&cfg, &db), ("codex-cli".to_string(), "config"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_chat_project_takes_the_place_of_the_default_folder() {
        let dir = crate::projects::canonicalize_clean(temp_dir()).unwrap();
        let (repo, project, scratch, other) = (dir.join("demo-repo"), dir.join("web-app"), dir.join("one-off"), dir.join("other"));
        for d in [&repo, &project, &other] {
            std::fs::create_dir_all(d).unwrap();
        }
        let mut wb = WorkbenchPluginConfig { scratch_repo: scratch.display().to_string(), project_folders: vec![project.clone()], ..wb_cfg(&repo) };
        wb.run_folders = vec![other.display().to_string()];
        let on = crate::projects::RunProject { name: "web-app".into(), folder: project.clone(), switched_on: true, sandbox_enabled: false };
        let all = Installed::with(&["omp"]);
        let ask = |action: Value, words: &str, p: Option<&crate::projects::RunProject>, wb: &WorkbenchPluginConfig| resolve_delegation_in(wb, None, &action, words, &all, p);
        let here = |p: &Path| p.display().to_string();

        // No folder named: the project folder, also for a job that reads like a one-off.
        let d = ask(json!({"task": "Make a small terminal game"}), "make a small terminal game", Some(&on), &wb);
        assert_eq!((d.repo.as_str(), d.refused.as_deref()), (here(&project).as_str(), None));
        assert_eq!(ask(json!({"task": "Draw a picture of a lamp"}), "draw a picture of a lamp", Some(&on), &wb).repo, here(&project));
        // Without a project: the default folder, and a one-off still goes to the scratch folder.
        assert_eq!(ask(json!({"task": "Make a small terminal game"}), "", None, &wb).repo, here(&repo));
        assert_eq!(ask(json!({"task": "Draw a picture of a lamp"}), "", None, &wb).repo, here(&scratch));
        // A named folder wins; so do the scratch folder by name and the owner's own words.
        assert_eq!(ask(json!({"task": "x", "repo": here(&other)}), "", Some(&on), &wb).repo, here(&other));
        assert_eq!(ask(json!({"task": "Make a small terminal game", "repo": "scratch"}), "", Some(&on), &wb).repo, here(&scratch));
        assert_eq!(ask(json!({"task": "Make a small terminal game"}), "do it in the scratch folder", Some(&on), &wb).repo, here(&scratch));
        // Project work the model sent to scratch stays in the project, and a missing folder falls back to it.
        let d = ask(json!({"task": "Fix the failing tests", "repo": "scratch"}), "", Some(&on), &wb);
        assert_eq!(d.repo, here(&project));
        assert!(d.notes.iter().any(|n| n.contains("so Eva used web-app")), "{:?}", d.notes);
        let d = ask(json!({"task": "x", "repo": here(&dir.join("gone"))}), "", Some(&on), &wb);
        assert_eq!(d.repo, here(&project));
        // A switched-off project's folder is not a run folder; the refusal says why.
        let off = crate::projects::RunProject { switched_on: false, ..on.clone() };
        let without = WorkbenchPluginConfig { project_folders: Vec::new(), ..wb.clone() };
        let d = ask(json!({"task": "Make a small terminal game"}), "", Some(&off), &without);
        assert_eq!(d.refused.as_deref(), Some(switched_off_sentence("web-app").as_str()));
        assert!(d.refused.unwrap().contains("switched off"));
        // ... unless the folder is allowed anyway (listed under run_folders).
        let listed = WorkbenchPluginConfig { run_folders: vec![here(&project)], ..without.clone() };
        assert_eq!(ask(json!({"task": "x"}), "", Some(&off), &listed).refused, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn effective_workbench_counts_only_switched_on_projects() {
        let dir = crate::projects::canonicalize_clean(temp_dir()).unwrap();
        let (a, b, c) = (dir.join("alpha"), dir.join("beta"), dir.join("gamma"));
        for d in [&a, &b, &c] {
            std::fs::create_dir_all(d).unwrap();
        }
        let db = EvaDb::open(dir.join("data").join("eva.db")).unwrap();
        let cfg = EvaConfig::default();
        assert!(effective_workbench(&cfg, &db).project_folders.is_empty());
        let added: Vec<String> = [&a, &b, &c]
            .iter()
            .map(|f| match crate::projects::add_project(&db, f, None).unwrap() {
                crate::projects::AddOutcome::Added(p) => p.id,
                other => panic!("{other:?}"),
            })
            .collect();
        crate::projects::update_project(&db, &added[1], None, Some(false)).unwrap();
        crate::projects::remove_project(&db, &added[2]).unwrap();
        assert_eq!(effective_workbench(&cfg, &db).project_folders, vec![a.clone()]);
        // A project folder that a link now turns into a folder holding Eva's data folder, or that
        // is gone, drops out, as it does for a chat turn.
        #[cfg(unix)]
        {
            let d = dir.join("delta");
            std::fs::create_dir_all(&d).unwrap();
            crate::projects::add_project(&db, &d, None).unwrap();
            assert_eq!(effective_workbench(&cfg, &db).project_folders, vec![a.clone(), d.clone()]);
            std::fs::remove_dir_all(&d).unwrap();
            assert_eq!(effective_workbench(&cfg, &db).project_folders, vec![a.clone()], "a gone folder is left out");
            std::os::unix::fs::symlink(&dir, &d).unwrap();
            assert_eq!(effective_workbench(&cfg, &db).project_folders, vec![a.clone()], "a link to the folder holding the data folder is left out");
        }
        assert!(cfg.workbench.project_folders.is_empty(), "the file's settings are not changed");
        // Never written to eva.toml.
        let toml = toml::to_string(&effective_workbench(&cfg, &db)).unwrap();
        assert!(!toml.contains("project_folders") && !toml.contains("alpha"), "{toml}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn route_put_body_validation() {
        let ok = |b: &str| parse_route_put(b.as_bytes()).unwrap();
        assert_eq!(ok(r#"{"policy":"agy-only"}"#), RoutePut { policy: Some(POLICY_AGY_ONLY), first_pick: None });
        assert_eq!(ok(r#"{"default_profile":"claude-cli"}"#), RoutePut { policy: None, first_pick: Some(Some("claude-cli".into())) });
        assert_eq!(ok(r#"{"default_profile":null,"policy":"default"}"#), RoutePut { policy: Some(POLICY_DEFAULT), first_pick: Some(None) });
        assert_eq!(ok(r#"{"default_profile":" "}"#).first_pick, Some(None));
        let code = |b: &str| parse_route_put(b.as_bytes()).unwrap_err().1;
        for (b, c) in [
            ("nope", "invalid_policy"),
            ("{}", "invalid_policy"),
            (r#"{"policy":null}"#, "invalid_policy"),
            (r#"{"policy":"claude","default_profile":"pi"}"#, "invalid_policy"),
            (r#"{"default_profile":"gpt-9"}"#, "unknown_profile"),
            (r#"{"default_profile":3}"#, "unknown_profile"),
        ] {
            assert_eq!(code(b), c, "{b}");
        }
    }

    /// `PUT {"default_profile": ...}` over a real socket: 422 unknown, 409 not installed (nothing
    /// stored, not even a policy sent along), 200 with the new fields, back to the file with null,
    /// and the audit line. Plain stand-in files, so this runs on every OS.
    #[tokio::test]
    async fn first_pick_endpoints_validate_and_store() {
        let dir = temp_dir();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let mut cfg = EvaConfig::default();
        cfg.workbench.wb_bin = dir.join("no-such-wb").display().to_string();
        cfg.workbench.default_repo = "/home/x/demo-repo".into();
        let cfg = Arc::new(cfg);
        let env = Arc::new(plain_env(&dir.join("h"), &["omp", "claude"]));
        let app: Router = routes_with_env(Arc::clone(&cfg), db.clone(), Some(env));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/workbench/route", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let got = tokio::task::spawn_blocking(move || {
            let call = |body: Option<&str>| -> (u16, Value) {
                let res = match body {
                    Some(b) => ureq::put(&url).set("Content-Type", "application/json").send_string(b),
                    None => ureq::get(&url).call(),
                };
                match res {
                    Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
                    Err(ureq::Error::Status(c, r)) => (c, r.into_json().unwrap_or(Value::Null)),
                    Err(e) => panic!("{e}"),
                }
            };
            vec![
                call(None),
                call(Some(r#"{"default_profile":"gpt-9"}"#)),
                call(Some(r#"{"default_profile":"codex-cli","policy":"default"}"#)),
                call(Some(r#"{"default_profile":"claude-cli"}"#)),
                call(Some(r#"{"default_profile":null}"#)),
            ]
        })
        .await
        .unwrap();
        let codes: Vec<u16> = got.iter().map(|g| g.0).collect();
        assert_eq!(codes, [200, 422, 409, 200, 200]);
        let g = &got[0].1;
        assert_eq!((g["default_profile"].as_str(), g["default_profile_source"].as_str(), g["can_set_default_profile"].as_bool()), (Some("omp-gemini"), Some("config"), Some(true)));
        assert_eq!((got[1].1["code"].as_str(), got[2].1["code"].as_str()), (Some("unknown_profile"), Some("profile_missing")));
        assert_eq!(got[2].1["error"], "Codex is not installed on the server, so Eva's first pick was not changed.");
        assert_eq!((got[3].1["default_profile"].as_str(), got[3].1["default_profile_source"].as_str()), (Some("claude-cli"), Some("owner")));
        assert_eq!(got[3].1["source"], "config", "the policy was not touched");
        assert_eq!((got[4].1["default_profile"].as_str(), got[4].1["default_profile_source"].as_str()), (Some("omp-gemini"), Some("config")));
        assert!(stored_policy(&db).is_none(), "the refused PUT stored no policy");
        let audit = db.list_audit(10).unwrap();
        let picks: Vec<&str> = audit.iter().filter(|a| a.action == "workbench_first_pick_changed").map(|a| a.detail.as_str()).collect();
        assert_eq!(picks, ["from=claude-cli to=omp-gemini", "from=omp-gemini to=claude-cli"]);
        assert!(!audit.iter().any(|a| a.action == "workbench_route_changed"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
