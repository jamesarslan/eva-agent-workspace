//! The safety level: one setting for the whole computer that says how much Eva may do without
//! asking. Three values, in order: Safe (the default), Balanced and Turbo.
//!
//! The level lives in a small file under the Eva data folder (`<EVA_HOME>/work-level.json`), not in
//! the database, so `eva level` can change it while the daemon is stopped and the daemon reads it
//! fresh every time it decides something. Every change is appended to
//! `<EVA_HOME>/work-level-history.jsonl` and never rewritten.
//!
//! A missing, unreadable or broken file means Safe: Eva never runs above Safe because of a file it
//! could not read.
//!
//! Who may change it is decided by the callers, with the help of [`lower`]:
//! - raising happens only on the computer (`eva level <name>` or `eva setup`);
//! - lowering works from anywhere (command line, web, phone).
#![forbid(unsafe_code)]

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// File holding the current level, inside the Eva data folder.
pub const LEVEL_FILE: &str = "work-level.json";
/// Append-only change history (one JSON object per line), inside the Eva data folder.
pub const HISTORY_FILE: &str = "work-level-history.jsonl";
/// How many history entries the status answer carries.
pub const HISTORY_LIMIT: usize = 20;
/// The word a person types on the computer to switch Turbo on.
pub const TURBO_CONFIRM_PHRASE: &str = "turbo";
/// Error code of a refusal caused by the ceiling.
pub const ABOVE_WORK_LEVEL: &str = "above_work_level";

/// Environment mark Eva puts on itself, so every process it starts (worker tools, chat commands,
/// project checks) carries it. `eva level` and `eva setup` refuse to raise the level when they see
/// it: a raise has to come from a person at the computer, not from something Eva started.
///
/// This is a seat belt, not a wall: a worker runs as the user's account and could remove the mark
/// or edit the level file itself. The risky-command check also stops a run that tries.
pub const STARTED_BY_EVA_ENV: &str = "EVA_STARTED_BY_EVA";

/// Put the mark on this process. Call once at start-up, before any other thread does work.
pub fn mark_started_by_eva() {
    std::env::set_var(STARTED_BY_EVA_ENV, "1");
}

/// Was this process started by Eva (the daemon, a chat, a worker or a check)?
pub fn started_by_eva() -> bool {
    std::env::var_os(STARTED_BY_EVA_ENV).is_some_and(|v| !v.is_empty())
}

/// The refusal for a raise asked for by something Eva started; `None` when the change may go on
/// (lowering and keeping are always allowed).
pub fn worker_raise_refusal(from: WorkLevel, to: WorkLevel, started_by_eva: bool) -> Option<String> {
    if started_by_eva && to > from {
        Some(format!(
            "The level was not changed. Only a person at this computer can raise it, and this command was started by Eva (a worker, a chat or a check). Open a terminal yourself and run: {}",
            to.raise_command()
        ))
    } else {
        None
    }
}

/// How much Eva may do on this computer without asking. Ordered: Safe < Balanced < Turbo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkLevel {
    /// Eva asks first.
    #[default]
    Safe,
    /// Eva works, and stops at risky steps.
    Balanced,
    /// Eva never asks.
    Turbo,
}

impl WorkLevel {
    /// All levels, lowest first.
    pub const ALL: [WorkLevel; 3] = [WorkLevel::Safe, WorkLevel::Balanced, WorkLevel::Turbo];

    /// Lowercase word used in files, commands and the API.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Safe => "safe",
            Self::Balanced => "balanced",
            Self::Turbo => "turbo",
        }
    }

    /// Parse a level word (case-insensitive).
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "safe" => Ok(Self::Safe),
            "balanced" => Ok(Self::Balanced),
            "turbo" => Ok(Self::Turbo),
            other => Err(format!(
                "Unknown level '{other}'. Choose safe, balanced or turbo."
            )),
        }
    }

    /// Name shown to people.
    pub fn title(self) -> &'static str {
        match self {
            Self::Safe => "Safe",
            Self::Balanced => "Balanced",
            Self::Turbo => "Turbo",
        }
    }

    /// One short sentence.
    pub fn tagline(self) -> &'static str {
        match self {
            Self::Safe => "Eva asks first.",
            Self::Balanced => "Eva works, and stops at risky steps.",
            Self::Turbo => "Eva never asks.",
        }
    }

    /// What the level means, in plain words.
    pub fn summary(self) -> &'static str {
        match self {
            Self::Safe => "Workers plan, then wait for your go-ahead. They may read and edit files inside the project's own work copy, and run only the project's own checks. Nothing is deleted, pushed, installed or sent anywhere without your approval.",
            Self::Balanced => "Workers edit files and run commands inside the work copy without asking. A run stops and asks when it meets a risky step: deleting outside the work copy, force-pushing, installing software, changing protected files, running as administrator.",
            Self::Turbo => "Workers run any command your user account can run, including deleting files anywhere you can. No approval, no stop. For a computer you can afford to lose (a spare machine, a virtual machine, a container).",
        }
    }

    /// The two-line explanation used by `eva setup` and `eva level`.
    pub fn two_lines(self) -> [&'static str; 2] {
        match self {
            Self::Safe => [
                "Workers plan, then wait for your go-ahead; they edit only the project's work copy",
                "and run only its checks. Nothing is deleted, pushed or installed without you.",
            ],
            Self::Balanced => [
                "Workers edit files and run commands in the work copy without asking. A run stops",
                "and asks at risky steps: deleting outside it, force-pushing, installing, admin.",
            ],
            Self::Turbo => [
                "Workers run any command your account can run, including deleting files anywhere,",
                "with no question and no stop. Only for a computer you can afford to lose.",
            ],
        }
    }

    /// What workers do without asking at this level.
    pub fn without_asking(self) -> &'static [&'static str] {
        match self {
            Self::Safe => &[
                "Read and edit files inside the project's work copy",
                "Run the project's own checks",
            ],
            Self::Balanced => &[
                "Read and edit files inside the project's work copy",
                "Run commands inside the work copy",
                "Start the build without waiting for you to approve the plan",
            ],
            Self::Turbo => &[
                "Any command your user account can run",
                "Deleting, pushing and installing",
                "Running factories fully on their own, up to their limits",
            ],
        }
    }

    /// What stops and asks at this level.
    pub fn asks_first(self) -> &'static [&'static str] {
        match self {
            Self::Safe => &[
                "Starting the work: the plan waits for your go-ahead",
                "Any other command",
                "Deleting, pushing, installing",
                "Changing protected files",
            ],
            Self::Balanced => &[
                "Deleting outside the work copy",
                "Force-pushing",
                "Installing software",
                "Changing protected files",
                "Running as administrator",
            ],
            Self::Turbo => &[],
        }
    }

    /// Honest limits of what the level can promise.
    pub fn limits(self) -> &'static [&'static str] {
        match self {
            Self::Safe => &[
                "Workers that cannot be held to these rules are refused at this level.",
                "Eva has no operating-system jail: a worker runs as your user account.",
            ],
            Self::Balanced => &[
                "Risky commands are spotted from what a worker reports after it ran them, so this is a stop, not a jail.",
                "Some workers do not report their commands; their own permission settings apply instead.",
            ],
            Self::Turbo => &[
                "Eva never uses a worker's own switch for skipping all its permission checks, so a worker's own built-in limits still apply.",
                "Use a spare machine or a container for this level.",
            ],
        }
    }

    /// Factory levels allowed at this safety level.
    pub fn factory_levels(self) -> &'static [&'static str] {
        match self {
            Self::Safe => &["guarded"],
            Self::Balanced => &["guarded", "assisted"],
            Self::Turbo => &["guarded", "assisted", "autonomous"],
        }
    }

    /// The command that switches this level on, at the computer.
    pub fn raise_command(self) -> String {
        format!("eva level {}", self.as_str())
    }

    /// Next level up, if any.
    pub fn above(self) -> &'static [WorkLevel] {
        match self {
            Self::Safe => &[WorkLevel::Balanced, WorkLevel::Turbo],
            Self::Balanced => &[WorkLevel::Turbo],
            Self::Turbo => &[],
        }
    }
}

impl fmt::Display for WorkLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.title())
    }
}

/// Where a change came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SetFrom {
    /// `eva setup`.
    Setup,
    /// `eva level` on the computer.
    Computer,
    /// Lowered over HTTP (web or phone).
    App,
}

impl SetFrom {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Setup => "setup",
            Self::Computer => "computer",
            Self::App => "app",
        }
    }

    /// Plain words for people.
    pub fn plain(self) -> &'static str {
        match self {
            Self::Setup => "during setup",
            Self::Computer => "on the computer",
            Self::App => "from an app",
        }
    }
}

/// One recorded change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub at: String,
    pub from: WorkLevel,
    pub to: WorkLevel,
    pub set_from: SetFrom,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredLevel {
    level: WorkLevel,
    set_at: String,
    set_from: SetFrom,
}

/// The level in force now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Current {
    pub level: WorkLevel,
    /// When it was last set; `None` when it was never set (then the level is Safe).
    pub set_at: Option<String>,
    pub set_from: Option<SetFrom>,
}

impl Current {
    fn never_set() -> Self {
        Self {
            level: WorkLevel::Safe,
            set_at: None,
            set_from: None,
        }
    }
}

/// Path of the level file inside `home`.
pub fn level_path(home: &Path) -> PathBuf {
    home.join(LEVEL_FILE)
}

/// Path of the history file inside `home`.
pub fn history_path(home: &Path) -> PathBuf {
    home.join(HISTORY_FILE)
}

/// Read the level. A missing file is "never set" (Safe); an unreadable or broken file is an error.
pub fn read(home: &Path) -> Result<Current, String> {
    let path = level_path(home);
    let raw = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Current::never_set()),
        Err(e) => {
            return Err(format!(
                "Could not read the safety level file {}: {e}.",
                path.display()
            ))
        }
    };
    let stored: StoredLevel = serde_json::from_str(&raw).map_err(|e| {
        format!(
            "The safety level file {} is broken ({e}); Eva treats the level as Safe until it is set again with `eva level`.",
            path.display()
        )
    })?;
    Ok(Current {
        level: stored.level,
        set_at: Some(stored.set_at),
        set_from: Some(stored.set_from),
    })
}

/// The level in force: whatever [`read`] says, or Safe when the file cannot be read.
pub fn load(home: &Path) -> Current {
    read(home).unwrap_or_else(|_| Current::never_set())
}

/// Shorthand for `load(home).level`.
pub fn current_level(home: &Path) -> WorkLevel {
    load(home).level
}

/// Why a change was not made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeError {
    /// The change would raise the level and is not allowed from where it came.
    Raise { to: WorkLevel },
    /// The files could not be written.
    Io(String),
}

impl fmt::Display for ChangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Raise { to } => write!(f, "{}", raise_refusal_sentence(*to)),
            Self::Io(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for ChangeError {}

/// The sentence used when a raise is asked for from somewhere other than the computer.
pub fn raise_refusal_sentence(to: WorkLevel) -> String {
    format!(
        "A higher level can only be switched on at the computer Eva runs on. Run: {}",
        to.raise_command()
    )
}

/// Set the level (raising or lowering). Only callers running on the computer may raise.
///
/// Returns the history entry when the level changed, `None` when it was already `to` (then
/// nothing is recorded; a never-set level is still written down as chosen).
pub fn set(home: &Path, to: WorkLevel, set_from: SetFrom) -> Result<Option<HistoryEntry>, ChangeError> {
    set_at_time(home, to, set_from, Utc::now())
}

/// [`set`] with an explicit clock, for tests.
pub fn set_at_time(
    home: &Path,
    to: WorkLevel,
    set_from: SetFrom,
    now: DateTime<Utc>,
) -> Result<Option<HistoryEntry>, ChangeError> {
    let before = load(home);
    if before.level == to && before.set_at.is_some() {
        return Ok(None);
    }
    let at = now.to_rfc3339_opts(SecondsFormat::Secs, true);
    fs::create_dir_all(home).map_err(|e| {
        ChangeError::Io(format!("Could not create the folder {}: {e}.", home.display()))
    })?;
    let stored = StoredLevel {
        level: to,
        set_at: at.clone(),
        set_from,
    };
    let body = serde_json::to_string_pretty(&stored)
        .map_err(|e| ChangeError::Io(format!("Could not write the safety level: {e}.")))?;
    write_atomic(&level_path(home), &format!("{body}\n"))?;
    if before.level == to {
        // A never-set Safe written down as chosen (for example by setup): not a change.
        return Ok(None);
    }
    let entry = HistoryEntry {
        at,
        from: before.level,
        to,
        set_from,
    };
    append_history(home, &entry)?;
    Ok(Some(entry))
}

/// Lower (or keep) the level. Refuses a raise with [`ChangeError::Raise`]; used by HTTP routes.
pub fn lower(home: &Path, to: WorkLevel, set_from: SetFrom) -> Result<Option<HistoryEntry>, ChangeError> {
    let current = load(home).level;
    if to > current {
        return Err(ChangeError::Raise { to });
    }
    if to == current {
        return Ok(None);
    }
    set(home, to, set_from)
}

fn write_atomic(path: &Path, body: &str) -> Result<(), ChangeError> {
    let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
    fs::write(&tmp, body)
        .map_err(|e| ChangeError::Io(format!("Could not write {}: {e}.", tmp.display())))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        ChangeError::Io(format!("Could not write {}: {e}.", path.display()))
    })
}

fn append_history(home: &Path, entry: &HistoryEntry) -> Result<(), ChangeError> {
    let path = history_path(home);
    let line = serde_json::to_string(entry)
        .map_err(|e| ChangeError::Io(format!("Could not record the change: {e}.")))?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| ChangeError::Io(format!("Could not open {}: {e}.", path.display())))?;
    writeln!(file, "{line}")
        .map_err(|e| ChangeError::Io(format!("Could not record the change in {}: {e}.", path.display())))
}

/// Recorded changes, newest first, at most `limit`. Broken lines are left out.
pub fn history(home: &Path, limit: usize) -> Vec<HistoryEntry> {
    let Ok(raw) = fs::read_to_string(history_path(home)) else {
        return Vec::new();
    };
    let mut out: Vec<HistoryEntry> = raw
        .lines()
        .filter_map(|l| serde_json::from_str(l.trim()).ok())
        .collect();
    out.reverse();
    out.truncate(limit);
    out
}

/// One level described for apps (the `levels` items of the status answer).
pub fn level_json(level: WorkLevel) -> Value {
    json!({
        "id": level.as_str(),
        "title": level.title(),
        "tagline": level.tagline(),
        "summary": level.summary(),
        "without_asking": level.without_asking(),
        "asks_first": level.asks_first(),
        "factory_levels": level.factory_levels(),
        "limits": level.limits(),
    })
}

/// The `GET /api/local/work-level` answer.
pub fn status_json(home: &Path) -> Value {
    let current = load(home);
    let mut raise = serde_json::Map::new();
    for above in current.level.above() {
        raise.insert(above.as_str().to_string(), json!(above.raise_command()));
    }
    json!({
        "level": current.level.as_str(),
        "set_at": current.set_at,
        "set_from": current.set_from.map(SetFrom::as_str),
        "levels": WorkLevel::ALL.iter().map(|l| level_json(*l)).collect::<Vec<_>>(),
        "raise_commands": Value::Object(raise),
        "history": history(home, HISTORY_LIMIT),
    })
}

/// The safety level a factory level needs (`guarded`, `assisted`, `autonomous`).
pub fn needs_for_factory_level(factory_level: &str) -> Option<WorkLevel> {
    match factory_level.trim().to_ascii_lowercase().as_str() {
        "guarded" => Some(WorkLevel::Safe),
        "assisted" => Some(WorkLevel::Balanced),
        "autonomous" => Some(WorkLevel::Turbo),
        _ => None,
    }
}

/// The safety level an agent capability needs.
///
/// - `read_only`, `draft_only`: Safe (they ask before any change).
/// - `worktree_write`: Balanced (writes files in its folder without asking).
/// - `orchestrator`: Balanced (may start coding runs).
/// - anything unknown is treated as `read_only` by the daemon, so Safe.
pub fn needs_for_capability(capability: &str) -> WorkLevel {
    match capability.trim() {
        "worktree_write" | "orchestrator" => WorkLevel::Balanced,
        _ => WorkLevel::Safe,
    }
}

/// The safety level a terminal chat `--allow` choice needs: none → Safe, `files` → Balanced,
/// `all` → Turbo.
pub fn needs_for_chat_allow(allow: Option<&str>) -> WorkLevel {
    match allow.map(|a| a.trim().to_ascii_lowercase()) {
        Some(a) if a == "all" => WorkLevel::Turbo,
        Some(a) if a == "files" => WorkLevel::Balanced,
        _ => WorkLevel::Safe,
    }
}

/// A refusal caused by the ceiling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub error: String,
    pub work_level: WorkLevel,
    pub needs: WorkLevel,
}

impl Refusal {
    /// The command that would allow it, run at the computer.
    pub fn command(&self) -> String {
        self.needs.raise_command()
    }

    /// The 409 body: `{"error","code":"above_work_level","work_level","needs","command"}`.
    pub fn to_json(&self) -> Value {
        json!({
            "error": self.error,
            "code": ABOVE_WORK_LEVEL,
            "work_level": self.work_level.as_str(),
            "needs": self.needs.as_str(),
            "command": self.command(),
        })
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.error)
    }
}

/// Refuse `what` (a plain noun phrase, e.g. "An Autonomous factory") when it needs more than
/// `current`.
pub fn check_ceiling(current: WorkLevel, needs: WorkLevel, what: &str) -> Result<(), Refusal> {
    if needs <= current {
        return Ok(());
    }
    Err(Refusal {
        error: format!(
            "{what} needs the {needs} level, but this computer is at the {current} level. A higher level can only be switched on at the computer Eva runs on: {}",
            needs.raise_command()
        ),
        work_level: current,
        needs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "eva-worklevel-{tag}-{}-{}",
                std::process::id(),
                Utc::now().timestamp_nanos_opt().unwrap_or_default()
            ));
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn missing_or_broken_file_means_safe() {
        let dir = TempDir::new("missing");
        let cur = load(&dir.0);
        assert_eq!(cur.level, WorkLevel::Safe);
        assert_eq!(cur.set_at, None);
        fs::write(level_path(&dir.0), "{not json").unwrap();
        assert!(read(&dir.0).is_err());
        assert_eq!(load(&dir.0).level, WorkLevel::Safe);
        fs::write(level_path(&dir.0), r#"{"level":"turbo","set_at":"x","set_from":"nowhere"}"#).unwrap();
        assert_eq!(load(&dir.0).level, WorkLevel::Safe, "an unknown set_from is a broken file");
    }

    #[test]
    fn set_records_history_newest_first_and_status_matches_contract() {
        let dir = TempDir::new("set");
        let t1 = Utc.with_ymd_and_hms(2026, 12, 4, 21, 14, 3).unwrap();
        let t2 = Utc.with_ymd_and_hms(2026, 12, 4, 22, 0, 0).unwrap();
        let e1 = set_at_time(&dir.0, WorkLevel::Balanced, SetFrom::Setup, t1).unwrap().unwrap();
        assert_eq!(e1.from, WorkLevel::Safe);
        assert_eq!(e1.at, "2026-12-04T21:14:03Z");
        // Same level again: nothing new recorded.
        assert!(set_at_time(&dir.0, WorkLevel::Balanced, SetFrom::Computer, t2).unwrap().is_none());
        set_at_time(&dir.0, WorkLevel::Turbo, SetFrom::Computer, t2).unwrap();
        let h = history(&dir.0, 20);
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].to, WorkLevel::Turbo);
        assert_eq!(h[1].to, WorkLevel::Balanced);

        let body = status_json(&dir.0);
        assert_eq!(body["level"], "turbo");
        assert_eq!(body["set_at"], "2026-12-04T22:00:00Z");
        assert_eq!(body["set_from"], "computer");
        assert_eq!(body["levels"].as_array().unwrap().len(), 3);
        assert_eq!(body["levels"][0]["id"], "safe");
        assert_eq!(body["levels"][0]["tagline"], "Eva asks first.");
        assert_eq!(body["levels"][2]["factory_levels"], json!(["guarded", "assisted", "autonomous"]));
        assert_eq!(body["raise_commands"], json!({}));
        assert_eq!(body["history"][0]["set_from"], "computer");
    }

    #[test]
    fn status_of_a_fresh_install_offers_both_raises() {
        let dir = TempDir::new("fresh");
        let body = status_json(&dir.0);
        assert_eq!(body["level"], "safe");
        assert!(body["set_at"].is_null());
        assert!(body["set_from"].is_null());
        assert_eq!(
            body["raise_commands"],
            json!({"balanced": "eva level balanced", "turbo": "eva level turbo"})
        );
        assert_eq!(body["history"], json!([]));
    }

    #[test]
    fn lower_refuses_raise_and_records_lowering() {
        let dir = TempDir::new("lower");
        assert_eq!(
            lower(&dir.0, WorkLevel::Turbo, SetFrom::App),
            Err(ChangeError::Raise { to: WorkLevel::Turbo })
        );
        assert_eq!(
            ChangeError::Raise { to: WorkLevel::Turbo }.to_string(),
            "A higher level can only be switched on at the computer Eva runs on. Run: eva level turbo"
        );
        set(&dir.0, WorkLevel::Turbo, SetFrom::Computer).unwrap();
        let e = lower(&dir.0, WorkLevel::Safe, SetFrom::App).unwrap().unwrap();
        assert_eq!((e.from, e.to, e.set_from), (WorkLevel::Turbo, WorkLevel::Safe, SetFrom::App));
        assert_eq!(current_level(&dir.0), WorkLevel::Safe);
        assert!(lower(&dir.0, WorkLevel::Safe, SetFrom::App).unwrap().is_none());
    }

    #[test]
    fn ceilings_map_factory_levels_capabilities_and_chat_allow() {
        assert_eq!(needs_for_factory_level("guarded"), Some(WorkLevel::Safe));
        assert_eq!(needs_for_factory_level("Assisted"), Some(WorkLevel::Balanced));
        assert_eq!(needs_for_factory_level("autonomous"), Some(WorkLevel::Turbo));
        assert_eq!(needs_for_capability("read_only"), WorkLevel::Safe);
        assert_eq!(needs_for_capability("draft_only"), WorkLevel::Safe);
        assert_eq!(needs_for_capability("worktree_write"), WorkLevel::Balanced);
        assert_eq!(needs_for_capability("orchestrator"), WorkLevel::Balanced);
        assert_eq!(needs_for_chat_allow(None), WorkLevel::Safe);
        assert_eq!(needs_for_chat_allow(Some("files")), WorkLevel::Balanced);
        assert_eq!(needs_for_chat_allow(Some("all")), WorkLevel::Turbo);
        for level in WorkLevel::ALL {
            for f in level.factory_levels() {
                assert!(needs_for_factory_level(f).unwrap() <= level);
            }
        }

        assert!(check_ceiling(WorkLevel::Balanced, WorkLevel::Balanced, "x").is_ok());
        let r = check_ceiling(WorkLevel::Safe, WorkLevel::Turbo, "An Autonomous factory").unwrap_err();
        assert_eq!(r.command(), "eva level turbo");
        let j = r.to_json();
        assert_eq!(j["code"], "above_work_level");
        assert_eq!(j["work_level"], "safe");
        assert_eq!(j["needs"], "turbo");
        assert!(j["error"].as_str().unwrap().starts_with("An Autonomous factory needs the Turbo level, but this computer is at the Safe level."));
    }

    #[test]
    fn something_eva_started_may_lower_but_never_raise() {
        use WorkLevel::*;
        for (from, to) in [(Safe, Balanced), (Safe, Turbo), (Balanced, Turbo)] {
            let msg = worker_raise_refusal(from, to, true).expect("a raise is refused");
            assert!(msg.contains("Only a person at this computer can raise it"), "{msg}");
            assert!(msg.contains(&to.raise_command()), "{msg}");
            assert!(worker_raise_refusal(from, to, false).is_none(), "a person may raise");
        }
        for (from, to) in [(Turbo, Balanced), (Turbo, Safe), (Balanced, Safe), (Safe, Safe), (Turbo, Turbo)] {
            assert!(worker_raise_refusal(from, to, true).is_none(), "lowering and keeping stay allowed");
        }
    }
}
