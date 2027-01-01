//! SQLite WAL Persistent Store for Eva Runtime (`~/.eva-runtime/eva.db`).
//! Stores Specialist Dots, Spaces (persistent knowledge/memory pages), Chat Threads,
//! Human-in-the-Loop Approval Queue, and Immutable Audit Trail.

mod starters;

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DotProfile {
    pub id: String,
    pub name: String,
    pub role: String,
    pub capability: String, // orchestrator | worktree_write | draft_only | read_only
    pub model_tier: String, // tier0_local_gpu | tier1_fallback | wb_omp
    pub instructions: String,
    pub schedule_cron: String,
    pub enabled: bool,
    pub updated_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SpacePage {
    pub id: String,
    pub space: String,
    pub title: String,
    pub body_md: String,
    pub updated_by: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatThread {
    pub id: String,
    pub dot_id: String,
    pub title: String,
    pub created_at: String,
    pub updated_at: String,
    /// Project (folder) this chat belongs to, or `None` for a chat outside any project.
    #[serde(default)]
    pub project_id: Option<String>,
    /// When the person put this chat away, or `None` while it is in the list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<String>,
    /// When Eva asks in this chat, once a person chose it: `strict`, `ask`, `edits` or `smart`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asks: Option<String>,
}

const THREAD_SELECT: &str = "SELECT id, dot_id, title, created_at, updated_at, project_id, archived_at, asks FROM threads";

fn thread_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ChatThread> {
    Ok(ChatThread {
        id: r.get(0)?,
        dot_id: r.get(1)?,
        title: r.get(2)?,
        created_at: r.get(3)?,
        updated_at: r.get(4)?,
        project_id: r.get(5)?,
        archived_at: r.get(6)?,
        asks: r.get(7)?,
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageNotice {
    pub kind: String,
    pub text: String,
    /// ID of the core note change that this notice can take back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo: Option<String>,
    /// Agent and routine ID whose missing step this notice is about, as `agent/routine`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<String>,
    /// What the connect box under the reply starts with. Never holds a key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect: Option<String>,
    /// What the card of this kind shows, for `web/ui/message-cards.js`. Never holds a key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    /// The choice of model and level before Eva followed the words of the message, for "Undo".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    /// The model that the message named, for the button that switches to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switch_to: Option<crate::local::menu::asked::Other>,
}

impl MessageNotice {
    pub fn new(kind: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            text: text.into(),
            undo: None,
            setup: None,
            connect: None,
            data: None,
            before: None,
            switch_to: None,
        }
    }

    /// A card under an answer, in Chat and in Work: its kind, one sentence that says what it is
    /// for, and what it shows.
    pub fn card(kind: impl Into<String>, text: impl Into<String>, data: serde_json::Value) -> Self {
        Self { data: Some(data), ..Self::new(kind, text) }
    }

    /// What a setup still needs, with its button in the web interface.
    pub fn about_setup(agent: &str, routine: &str, todo: &str) -> Self {
        let text = format!("Setup not finished: {todo}.");
        Self { setup: Some(format!("{agent}/{routine}")), ..Self::new("setup_needed", text) }
    }
}

/// Maximum number of individual tool calls recorded on one message/event before counting omitted calls.
pub const MAX_RECORDED_TOOLS: usize = 30;

/// Summary of one tool call executed during a turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolUsageRecord {
    pub name: String,
    pub summary: String,
    pub duration_ms: u64,
    pub failed: bool,
    /// The person allowed this step by hand.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allowed: bool,
}

/// The first words of a message as a chat title, never cut in the middle of a word.
fn short_title(line: &str) -> String {
    const LONGEST: usize = 48;
    if line.chars().count() <= LONGEST {
        return line.into();
    }
    let cut: String = line.chars().take(LONGEST).collect();
    let words = cut.rsplit_once(' ').map_or(cut.as_str(), |(words, _)| words);
    format!("{}…", words.trim_end_matches([' ', ',', ';', ':', '-']))
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

/// Destination stamped onto a saved message that was not sent through `claim_turn_with_model`
/// (such as a routine's answer).
#[derive(Clone, Copy, Debug)]
pub(crate) struct MessageRoute<'a> {
    pub engine: &'a str,
    pub profile: Option<&'a str>,
    pub model: Option<&'a str>,
    pub target: Option<&'a str>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: i64,
    pub dot_id: String,
    #[serde(default)]
    pub thread_id: String,
    /// Stable pairing even when a detached turn finishes after a newer question.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    /// On the question, so the outcome survives even without an assistant row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_outcome: Option<String>,
    /// Opaque selection on the question. No account names or sign-in data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_engine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_profile: Option<String>,
    /// Exact model selector chosen in the composer. Accounts are stored separately.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_model: Option<String>,
    /// Resolved destination used to check history, even on an automatic turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_target: Option<String>,
    /// None uses the existing grants, an empty list mutes all Eva plugins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_plugins: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) route_native: Option<crate::chat_route::NativeScope>,
    /// Keep the recorded choice, but never reuse it after changing projects.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub route_plugins_reset: bool,
    pub sender: String, // user | assistant | system
    pub model_used: String,
    pub content: String,
    #[serde(default)]
    pub notices: Vec<MessageNotice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools_used: Vec<ToolUsageRecord>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub tools_used_omitted: u32,
    /// Images and text files sent with a question.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<crate::chat_files::ChatFile>,
    pub created_at: String,
}

impl ChatMessage {
    /// Return a display copy of this message. When `separate` is `false` and `notices` is
    /// non-empty, preserves legacy inline notices on replies. A question
    /// must keep the original prompt when copied, reviewed or retried.
    pub fn for_notices_mode(&self, separate: bool) -> Self {
        let mut copy = self.clone();
        if !separate && copy.sender != "user" && !copy.notices.is_empty() {
            let joined = copy
                .notices
                .iter()
                .map(|n| n.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            if copy.content.is_empty() {
                copy.content = joined;
            } else {
                copy.content.push_str("\n\n");
                copy.content.push_str(&joined);
            }
        }
        copy
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ApprovalCard {
    pub id: String,
    pub dedupe_key: String,
    pub source_dot: String,
    pub kind: String, // wb_approval | wb_failure | wb_stall | email_draft | slack_draft | general
    pub title: String,
    pub body: String,
    pub action_payload_json: String,
    pub status: String, // pending | approved | declined | executed
    pub created_at: String,
    pub decided_at: Option<String>,
    pub decision_note: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuditEntry {
    pub id: i64,
    pub actor: String,
    pub action: String,
    pub detail: String,
    pub created_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatSessionAllow {
    pub dot_id: String,
    pub thread_id: String,
    pub allow_key: String,
    pub label: String,
    pub created_at: String,
}

pub(crate) fn upsert_chat_session_allow_on_conn(
    conn: &Connection,
    dot_id: &str,
    thread_id: &str,
    allow_key: &str,
    label: &str,
    created_at: &str,
) -> Result<(), String> {
    let dot = dot_id.trim();
    let thread = thread_id.trim();
    let key = allow_key.trim();
    if dot.is_empty() || key.is_empty() {
        return Err("dot_id and allow_key must be non-empty".to_string());
    }
    let clean_label = label.trim();
    let final_label = if clean_label.is_empty() { key } else { clean_label };
    conn.execute(
        "INSERT OR REPLACE INTO chat_session_allows (dot_id, thread_id, allow_key, label, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![dot, thread, key, final_label, created_at],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) const CHAT_BUSY: &str = "Eva is still answering in this chat. Wait for the answer or stop it, then send again.";
pub(crate) const CHAT_CHANGED: &str = "The conversation changed. Review the latest messages before sending again.";

#[derive(Clone)]
struct RecordedTurn {
    dot: String,
    thread: String,
    id: String,
    question: i64,
    history: crate::chat_route::History,
    /// What the person reads when this turn fails.
    failure: std::sync::Arc<std::sync::Mutex<Option<String>>>,
}

#[derive(Clone)]
pub struct EvaDb {
    #[cfg(unix)]
    pub(crate) whatsapp: crate::channels::linked::device::Device,
    path: PathBuf,
    /// Only true for a reviewed, same-origin stream from this desktop.
    pub(crate) direct_chat: bool,
    /// An owner writing a reviewed message in hosted Chat, including attachments.
    pub(crate) hub_chat: bool,
    /// Set only after verifying both Chat and Work for this Native browser request.
    pub(crate) hosted_mode_owner: Option<String>,
    /// A signed Chat owner may ask for a skill card, with no desktop privileges.
    pub(crate) hub_skills: bool,
    /// A signed hub turn may request a draft after it ends. No desktop privileges.
    pub(crate) hub_dream: bool,
    /// The message was written on another computer of the owner. See [`EvaDb::work_level`].
    pub(crate) from_afar: bool,
    /// The person typed this message in Eva, so the chats it mentions may be quoted.
    pub(crate) mentions: bool,
    /// What the agent of this turn can do on the other computers that a message names.
    pub(crate) reaches: crate::agent_spaces::OtherComputers,
    pub(crate) project_access: crate::agent_spaces::access::Access,
    /// Compare the profile the user saw with the settings used for this turn.
    pub(crate) reviewed_agent_revision: Option<i64>,
    /// The question that the next one replaces, with every message after it.
    pub(crate) replace_from: Option<i64>,
    /// Uploaded files to send with the next question.
    pub(crate) files: Vec<String>,
    /// The owner's selection at the time we checked where this question's history can go.
    pub(crate) native_preset: Option<eva_helpers::presets::Preset>,
    pub(crate) reviewed_native_preset: Option<Option<eva_helpers::presets::Preset>>,
    pub(crate) model_routes: Option<std::sync::Arc<crate::agent_spaces::routes::Plan>>,
    /// Models of accounts that take over when the default model cannot answer this message.
    pub(crate) stand_ins: Option<std::sync::Arc<crate::stand_ins::StandIns>>,
    /// The chats and Work sessions in which the owner turned asking off.
    /// The access chosen for a turn of a chat that runs, by its scope.
    pub(crate) chosen_access: crate::chat_mode::Chosen,
    pub(crate) screens:crate::agent_screen::Hub,
    pub(crate) chrome: crate::my_chrome::Hub,
    pub(crate) computers: crate::other_evas::Memory,
    pub(crate) doors: crate::open_eva::Doors,
    pub(crate) voice: crate::voice::Desk,
    pub(crate) market:crate::market::Market,
    /// Settings snapshotted under the same lock as the question.
    pub(crate) agent: Option<crate::agent_spaces::Preferences>,
    turn: Option<RecordedTurn>,
    /// What the current turn did, and work waiting for a quiet moment.
    pub(crate) trace: std::sync::Arc<crate::agent_spaces::learning::Trace>,
    pub(crate) learning: std::sync::Arc<crate::agent_spaces::learning::Queue>,
    pub secrets_vault: std::sync::Arc<crate::secrets::SessionSecretVault>,
    // Per-fixture signals shared only by clones of this test database. Never global:
    // independent daemons can use identical assistant and thread names concurrently.
    #[cfg(test)]
    pub(crate) approval_ready: tokio::sync::broadcast::Sender<String>,
    #[cfg(test)]
    pub(crate) first_delta: std::sync::Arc<tokio::sync::Notify>,
    #[cfg(test)]
    _scratch: Option<std::sync::Arc<tempfile::TempDir>>,
}

/// The agents that a new Eva has.
pub(crate) const FIRST_AGENTS: [&str; 5] = ["eva", "forge", "dispatch", "scout", "sentinel"];

impl EvaDb {
    /// Keep a test database and its side files until the last worker drops its copy.
    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        let scratch = tempfile::tempdir().unwrap();
        let mut db = Self::open(scratch.path().join("eva.db")).unwrap();
        db._scratch = Some(std::sync::Arc::new(scratch));
        db
    }

    #[cfg(test)]
    pub fn open(path: PathBuf) -> Result<Self, String> {
        Self::open_inner(path, None).map(|(db, _)| db)
    }

    /// The safety level that counts for this turn. A message from another computer is answered as at
    /// Safe, whatever is chosen here: nobody at this computer sees what its agent changes.
    pub(crate) fn work_level(&self) -> eva_worklevel::WorkLevel {
        if self.from_afar { eva_worklevel::WorkLevel::Safe } else { eva_worklevel::current_level(&self.data_dir()) }
    }

    pub fn open_daemon(data_dir: &std::path::Path) -> Result<(Self, (usize, usize)), String> {
        Self::open_inner(data_dir.join("eva.db"), Some(data_dir))
    }

    fn open_inner(path: PathBuf, seeds: Option<&std::path::Path>) -> Result<(Self, (usize, usize)), String> {
        if let Some(p) = path.parent() {
            let _ = fs::create_dir_all(p);
        }
        let db = Self {
            path,
            turn: None,
            #[cfg(unix)]
            whatsapp: Default::default(),
            direct_chat: false,
            hub_chat: false,
            hosted_mode_owner: None,
            hub_skills: false,
            hub_dream: false,
            from_afar: false,
            mentions: false,
            reaches: crate::agent_spaces::OtherComputers::Off,
            project_access: Default::default(),
            reviewed_agent_revision: None,
            replace_from: None,
            files: Vec::new(),
            native_preset: None,
            reviewed_native_preset: None,
            model_routes: None,
            stand_ins: None,
            chosen_access: Default::default(),
            screens:Default::default(),
            chrome: Default::default(),
            computers: Default::default(),
            doors: Default::default(),
            voice: Default::default(),
            market:Default::default(),
            agent: None,
            trace: Default::default(),
            learning: Default::default(),
            secrets_vault: std::sync::Arc::new(crate::secrets::SessionSecretVault::new()),
            #[cfg(test)]
            approval_ready: tokio::sync::broadcast::channel(16).0,
            #[cfg(test)]
            first_delta: std::sync::Arc::new(tokio::sync::Notify::new()),
            #[cfg(test)]
            _scratch: None,
        };
        let counts = db.init(seeds)?;
        db.seed_defaults()?;
        Ok((db, counts))
    }

    /// Folder containing this database (`EVA_HOME` in production, or the test's temp folder).
    pub fn data_dir(&self) -> PathBuf {
        self.path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(crate::config::default_data_dir)
    }

    pub(crate) fn open_conn(&self) -> Result<Connection, String> {
        let conn = Connection::open(&self.path).map_err(|e| format!("SQLite open failed: {e}"))?;
        let _ = conn.busy_timeout(Duration::from_secs(5));
        let _ = conn.execute_batch("PRAGMA journal_mode=WAL;");
        Ok(conn)
    }

    fn conn(&self) -> Result<Connection, String> {
        self.open_conn()
    }

    fn init(&self, seeds: Option<&std::path::Path>) -> Result<(usize, usize), String> {
        let mut conn = self.conn()?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS dots (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                role TEXT NOT NULL,
                capability TEXT NOT NULL,
                model_tier TEXT NOT NULL,
                instructions TEXT NOT NULL,
                schedule_cron TEXT NOT NULL DEFAULT '',
                enabled INTEGER NOT NULL DEFAULT 1,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS market_skills (
                digest TEXT PRIMARY KEY,
                name TEXT NOT NULL COLLATE NOCASE UNIQUE,
                summary TEXT NOT NULL,
                package TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS agent_settings (
                dot_id TEXT PRIMARY KEY,
                revision INTEGER NOT NULL,
                profile_id TEXT NOT NULL UNIQUE,
                custom INTEGER NOT NULL,
                archived INTEGER NOT NULL,
                options TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS agent_full_folders (
                dot_id TEXT NOT NULL REFERENCES agent_settings(dot_id) ON DELETE CASCADE,
                project_id TEXT NOT NULL,
                folder TEXT NOT NULL,
                identity TEXT NOT NULL,
                PRIMARY KEY (dot_id,project_id)
            );
            CREATE TABLE IF NOT EXISTS agent_notebooks (
                dot_id TEXT PRIMARY KEY REFERENCES agent_settings(dot_id) ON DELETE CASCADE,
                preferences TEXT NOT NULL,
                facts TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS spaces (
                id TEXT PRIMARY KEY,
                space TEXT NOT NULL,
                title TEXT NOT NULL,
                body_md TEXT NOT NULL,
                updated_by TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS threads (
                id TEXT PRIMARY KEY,
                dot_id TEXT NOT NULL,
                title TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                dot_id TEXT NOT NULL,
                thread_id TEXT NOT NULL DEFAULT '',
                sender TEXT NOT NULL,
                model_used TEXT NOT NULL DEFAULT '',
                content TEXT NOT NULL,
                notices TEXT NOT NULL DEFAULT '[]',
                tools_used TEXT NOT NULL DEFAULT '[]',
                tools_used_omitted INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS approvals (
                id TEXT PRIMARY KEY,
                dedupe_key TEXT UNIQUE,
                source_dot TEXT NOT NULL,
                kind TEXT NOT NULL,
                title TEXT NOT NULL,
                body TEXT NOT NULL,
                action_payload_json TEXT NOT NULL DEFAULT '{}',
                status TEXT NOT NULL DEFAULT 'pending',
                created_at TEXT NOT NULL,
                decided_at TEXT,
                decision_note TEXT
            );
            CREATE TABLE IF NOT EXISTS audit_log (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                actor TEXT NOT NULL,
                action TEXT NOT NULL,
                detail TEXT NOT NULL,
                created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS chat_session_allows (
                dot_id TEXT NOT NULL,
                thread_id TEXT NOT NULL,
                allow_key TEXT NOT NULL,
                label TEXT NOT NULL,
                created_at TEXT NOT NULL,
                PRIMARY KEY (dot_id, thread_id, allow_key)
            );",
        )
        .map_err(|e| format!("SQLite schema init failed: {e}"))?;
        crate::asking_off::init_schema(&conn)?;
        crate::open_folder::init_schema(&conn)?;
        crate::other_evas::late::init_schema(&conn)?;
        let _ = conn.execute("ALTER TABLE messages ADD COLUMN thread_id TEXT NOT NULL DEFAULT ''", []);
        // Without it, each look at one chat reads the messages of all.
        conn.execute("CREATE INDEX IF NOT EXISTS messages_by_thread ON messages(dot_id, thread_id, id)", [])
            .map_err(|e| format!("SQLite index failed: {e}"))?;
        conn.execute("CREATE INDEX IF NOT EXISTS threads_by_updated ON threads(updated_at DESC)", [])
            .map_err(|e| format!("SQLite index failed: {e}"))?;
        let _ = conn.execute("ALTER TABLE messages ADD COLUMN notices TEXT NOT NULL DEFAULT '[]'", []);
        let _ = conn.execute("ALTER TABLE messages ADD COLUMN tools_used TEXT NOT NULL DEFAULT '[]'", []);
        let _ = conn.execute("ALTER TABLE messages ADD COLUMN tools_used_omitted INTEGER NOT NULL DEFAULT 0", []);
        for column in ["turn_id", "turn_outcome", "route_engine", "route_profile", "route_plugins", "route_model", "route_target", "typed_in_eva"] {
            let present: bool = conn
                .query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name=?1)", [column], |r| r.get(0))
                .map_err(|e| e.to_string())?;
            if !present {
                conn.execute(&format!("ALTER TABLE messages ADD COLUMN {column} TEXT"), [])
                    .map_err(|e| format!("Could not add chat {column}: {e}"))?;
            }
        }
        let counts = crate::memory::initialize_memory(&mut conn, seeds)?;
        crate::channels::init_schema(&conn)?;
        crate::runs::init_schema(&conn)?;
        // v0.9.4: `settings` (owner's run route) and `run_launches` (policy each launch used).
        crate::route::init_schema(&conn)?;
        crate::custom_routines::init_schema(&conn)?;
        crate::agent_usage::init(&conn)?;
        crate::agent_spaces::saved::init(&conn)?;
        crate::agent_spaces::suggestions::init(&conn)?;
        crate::agent_spaces::steps::init(&conn)?;
        crate::agent_spaces::setup::init(&conn)?;
        crate::agent_spaces::learning::init(&conn)?;
        crate::agent_spaces::own_skills::init(&conn)?;
        crate::agent_screen::init_sites(&conn)?;
        crate::market::init(&conn)?;
        crate::vertex_accounts::init(&conn)?;
        crate::local::menu::init(&conn)?;
        // v0.10: projects (folders that chats belong to) and `threads.project_id`.
        crate::projects::init_schema(&conn)?;
        crate::chat_history::init_schema(&conn)?;
        crate::chat_files::init_schema(&conn)?;
        crate::work_files::init_schema(&conn)?;
        // Work Sessions (persistent interactive sessions, events, per-project profiles).
        crate::work_sessions::init_schema(&conn)?;
        // Proof Ledger (verification proof bundles bound to candidate_sha).
        crate::proof_api::init_schema(&conn)?;
        Ok(counts)
    }

    fn seed_defaults(&self) -> Result<(), String> {
        let conn = self.conn()?;
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM dots", [], |r| r.get(0))
            .unwrap_or(0);
        if count > 0 {
            return Ok(());
        }
        let now = now_iso();
        starters::insert(&conn, &now)?;
        conn.execute(
            "INSERT INTO spaces (id, space, title, body_md, updated_by, updated_at)
             VALUES (?1, 'Operating Rules', 'Eva Team Charter', ?2, 'system', ?3)",
            params![
                Uuid::new_v4().to_string(),
                "# Operating Rules\n\n- **Verified work:** Nothing is reported as done until checks pass.\n- **Approval before sending:** Outbound messages and production actions always wait for your approval.\n- **Isolated coding runs:** Coding tasks run in separate Workbench workspaces so your main branch stays clean.\n",
                now
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_dots(&self) -> Result<Vec<DotProfile>, String> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare("SELECT id, name, role, capability, model_tier, instructions, schedule_cron, enabled, updated_at FROM dots ORDER BY CASE id WHEN 'eva' THEN 0 WHEN 'forge' THEN 1 WHEN 'dispatch' THEN 2 WHEN 'scout' THEN 3 ELSE 4 END")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(DotProfile {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    role: r.get(2)?,
                    capability: r.get(3)?,
                    model_tier: r.get(4)?,
                    instructions: r.get(5)?,
                    schedule_cron: r.get(6)?,
                    enabled: r.get::<_, i64>(7)? != 0,
                    updated_at: r.get(8)?,
                })
            })
            .map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect())
    }

    pub fn get_dot(&self, id: &str) -> Result<Option<DotProfile>, String> {
        Ok(self.list_dots()?.into_iter().find(|d| d.id == id))
    }

    pub fn upsert_dot(&self, dot: &DotProfile) -> Result<(), String> {
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO dots (id, name, role, capability, model_tier, instructions, schedule_cron, enabled, updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)
             ON CONFLICT(id) DO UPDATE SET name=excluded.name, role=excluded.role, capability=excluded.capability,
                model_tier=excluded.model_tier, instructions=excluded.instructions, schedule_cron=excluded.schedule_cron,
                enabled=excluded.enabled, updated_at=excluded.updated_at
             WHERE NOT EXISTS (SELECT 1 FROM agent_settings WHERE dot_id=?1)",
            params![
                dot.id,
                dot.name,
                dot.role,
                dot.capability,
                dot.model_tier,
                dot.instructions,
                dot.schedule_cron,
                if dot.enabled { 1 } else { 0 },
                now_iso(),
            ],
        )
        .map_err(|e| e.to_string())
        .and_then(|changed| if changed == 1 { Ok(()) } else { Err("Use Agents to update this profile.".into()) })
    }

    pub fn list_spaces(&self) -> Result<Vec<SpacePage>, String> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare("SELECT id, space, title, body_md, updated_by, updated_at FROM spaces ORDER BY updated_at DESC")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(SpacePage {
                    id: r.get(0)?,
                    space: r.get(1)?,
                    title: r.get(2)?,
                    body_md: r.get(3)?,
                    updated_by: r.get(4)?,
                    updated_at: r.get(5)?,
                })
            })
            .map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect())
    }

    pub fn upsert_space_page(&self, id: Option<&str>, space: &str, title: &str, body_md: &str, updated_by: &str) -> Result<SpacePage, String> {
        let conn = self.conn()?;
        let page = SpacePage {
            id: id.map(str::to_string).unwrap_or_else(|| Uuid::new_v4().to_string()),
            space: space.into(),
            title: title.into(),
            body_md: body_md.into(),
            updated_by: updated_by.into(),
            updated_at: now_iso(),
        };
        conn.execute(
            "INSERT OR REPLACE INTO spaces (id, space, title, body_md, updated_by, updated_at) VALUES (?1,?2,?3,?4,?5,?6)",
            params![page.id, page.space, page.title, page.body_md, page.updated_by, page.updated_at],
        )
        .map_err(|e| e.to_string())?;
        Ok(page)
    }

    pub fn create_thread(&self, dot_id: &str, title: &str) -> Result<ChatThread, String> {
        self.create_thread_in_project(dot_id, title, None)
    }

    /// Create a chat, optionally inside a project. The caller checks that the project exists.
    pub fn create_thread_in_project(
        &self,
        dot_id: &str,
        title: &str,
        project_id: Option<&str>,
    ) -> Result<ChatThread, String> {
        let conn = self.conn()?;
        let now = now_iso();
        let title = self.secrets_vault.scrub_output(title);
        let t = ChatThread {
            id: Uuid::new_v4().to_string(),
            dot_id: dot_id.into(),
            title: if title.trim().is_empty() { "New Chat".into() } else { title.trim().chars().take(60).collect() },
            created_at: now.clone(),
            updated_at: now,
            project_id: project_id.map(str::to_string),
            archived_at: None,
            asks: None,
        };
        conn.execute(
            "INSERT INTO threads (id, dot_id, title, created_at, updated_at, project_id) VALUES (?1,?2,?3,?4,?5,?6)",
            params![t.id, t.dot_id, t.title, t.created_at, t.updated_at, t.project_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(t)
    }

    pub fn list_threads(&self, dot_id: &str, limit: usize) -> Result<Vec<ChatThread>, String> {
        self.threads(dot_id, limit, false)
    }

    pub(crate) fn threads(&self, dot_id: &str, limit: usize, archived: bool) -> Result<Vec<ChatThread>, String> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare(&format!("{THREAD_SELECT} WHERE dot_id = ?1 AND deleted_at IS NULL AND (archived_at IS NOT NULL) = ?3
                ORDER BY updated_at DESC, created_at DESC LIMIT ?2"))
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![dot_id, limit as i64, archived], thread_row)
            .map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect())
    }

    /// A deleted chat is gone for every reader, also while Undo can still bring it back.
    pub fn get_thread(&self, thread_id: &str) -> Result<Option<ChatThread>, String> {
        self.conn()?
            .query_row(&format!("{THREAD_SELECT} WHERE id = ?1 AND deleted_at IS NULL"), params![thread_id], thread_row)
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn touch_thread_title_if_default(&self, thread_id: &str, first_msg: &str) {
        if thread_id.is_empty() {
            return;
        }
        if let Ok(conn) = self.conn() {
            let safe = self.secrets_vault.scrub_output(first_msg);
            let clean = short_title(&crate::chat_references::plain_words(safe.trim().lines().next().unwrap_or("Chat")));
            let _ = conn.execute(
                // A new message brings a chat back that was put away.
                "UPDATE threads SET title = CASE WHEN title = 'New Chat' THEN ?1 ELSE title END, updated_at = ?2, archived_at = NULL WHERE id = ?3",
                params![clean, now_iso(), thread_id],
            );
        }
    }

    pub fn update_thread_title(&self, thread_id: &str, title: &str) -> Result<(), String> {
        if thread_id.is_empty() {
            return Ok(());
        }
        let conn = self.conn()?;
        let title = self.secrets_vault.scrub_output(title);
        let clean: String = if title.trim().is_empty() {
            "Routine".into()
        } else {
            title.trim().chars().take(80).collect()
        };
        conn.execute(
            "UPDATE threads SET title = ?1, updated_at = ?2 WHERE id = ?3",
            params![clean, now_iso(), thread_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    #[cfg(test)]
    pub fn list_messages(&self, dot_id: &str, limit: usize) -> Result<Vec<ChatMessage>, String> {
        self.list_messages_for_thread(dot_id, "", limit)
    }

    pub fn list_messages_for_thread(&self, dot_id: &str, thread_id: &str, limit: usize) -> Result<Vec<ChatMessage>, String> {
        self.messages_before(dot_id, thread_id, limit, i64::MAX, false)
    }

    /// Apply the same sender filter as the reviewed handoff before LIMIT.
    /// Internal rows must neither reach the model nor displace a reviewed reply.
    pub(crate) fn prompt_history(&self, dot: &str, thread: &str, limit: usize) -> Result<Vec<ChatMessage>, String> {
        self.messages_before(dot, thread, limit, i64::MAX, true)
    }

    /// The next messages of a chat after this one, oldest first.
    pub(crate) fn messages_after(&self, dot: &str, thread: &str, after: i64, limit: usize) -> Result<Vec<ChatMessage>, String> {
        let end: Option<i64> = self
            .conn()?
            .query_row(
                "SELECT MAX(id) FROM (SELECT id FROM messages WHERE dot_id=?1 AND thread_id=?2 AND id>?3
                 AND sender IN ('user','assistant') ORDER BY id LIMIT ?4)",
                params![dot, thread, after, limit as i64],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        let Some(end) = end else { return Ok(Vec::new()) };
        let mut found = self.messages_before(dot, thread, limit, end + 1, true)?;
        found.retain(|message| message.id > after);
        Ok(found)
    }

    /// The number of the last message in a chat, or 0. `chat_only` leaves out what is not shown.
    pub(crate) fn last_message(&self, dot: &str, thread: &str, chat_only: bool) -> Result<i64, String> {
        self.conn()?
            .query_row(
                "SELECT COALESCE(MAX(id), 0) FROM messages WHERE dot_id=?1 AND thread_id=?2
                 AND (?3=0 OR sender IN ('user','assistant'))",
                params![dot, thread, chat_only],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())
    }

    pub(crate) fn messages_before(&self, dot_id: &str, thread_id: &str, limit: usize, before: i64, chat_only: bool) -> Result<Vec<ChatMessage>, String> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare("SELECT id, dot_id, COALESCE(thread_id,''), sender, model_used, content, COALESCE(notices,'[]'), COALESCE(tools_used,'[]'), COALESCE(tools_used_omitted,0), created_at, turn_id, turn_outcome, route_engine, route_profile, route_plugins,
                CASE WHEN sender='user' AND route_engine IN ('codex','claude') AND route_plugins <> '[]'
                    AND id <= (SELECT plugin_reset_through FROM threads WHERE id=?2 AND dot_id=?1)
                    THEN 1 ELSE 0 END, route_model, route_target
                FROM messages
                WHERE dot_id = ?1 AND thread_id = ?2 AND id < ?4
                AND (?5 = 0 OR sender IN ('user','assistant')) ORDER BY id DESC LIMIT ?3")
            .map_err(|e| e.to_string())?;
        let mut out: Vec<ChatMessage> = stmt
            .query_map(params![dot_id, thread_id, limit as i64, before, chat_only], |r| {
                let raw_notices: String = r.get(6)?;
                let notices: Vec<MessageNotice> =
                    serde_json::from_str(&raw_notices).unwrap_or_default();
                let raw_tools: String = r.get(7)?;
                let tools_used: Vec<ToolUsageRecord> =
                    serde_json::from_str(&raw_tools).unwrap_or_default();
                let omitted: i64 = r.get(8)?;
                let raw: Option<String> = r.get(14)?;
                let route_native = raw.as_deref().filter(|s| s.starts_with('{'))
                    .and_then(|s| serde_json::from_str::<crate::chat_route::NativeScope>(s).ok());
                Ok(ChatMessage {
                    id: r.get(0)?,
                    dot_id: r.get(1)?,
                    thread_id: r.get(2)?,
                    sender: r.get(3)?,
                    model_used: r.get(4)?,
                    content: r.get(5)?,
                    notices,
                    tools_used,
                    tools_used_omitted: omitted.max(0) as u32,
                    files: Vec::new(),
                    created_at: r.get(9)?,
                    turn_id: r.get(10)?,
                    turn_outcome: r.get(11)?,
                    route_engine: r.get(12)?,
                    route_profile: r.get(13)?,
                    route_model: r.get(16)?,
                    route_target: r.get(17)?,
                    route_plugins: raw.map(|s| match &route_native {
                        Some(scope) => scope.accounts.clone(),
                        None => serde_json::from_str(&s).unwrap_or_default(),
                    }),
                    route_native,
                    route_plugins_reset: r.get(15)?,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        for (message, file) in crate::chat_files::of_chat(&conn, dot_id, thread_id)? {
            if let Some(owner) = out.iter_mut().find(|m| m.id == message) {
                owner.files.push(file);
            }
        }
        out.reverse();
        Ok(out)
    }

    /// Scope just this clone to the recorder. Save before invoking a provider, including
    /// setup errors and early Stop. Other turns on the same thread get their own clone.
    #[cfg(test)]
    pub(crate) fn for_turn(
        &self, dot: &str, thread: &str, id: &str, text: &str, latest_message_id: Option<i64>,
    ) -> Result<Self, String> {
        self.claim_turn(dot, thread, id, text, latest_message_id, crate::config::ChatEngine::Harness, None)
    }

    pub(crate) fn chat_bridge(&self) -> Option<&crate::model_connections::Bridge> {
        self.turn.as_ref().and_then(|turn| turn.history.api.as_deref())
    }

    /// The ChatGPT sign-in that Eva Native uses for this message.
    pub(crate) fn chat_sign_in(&self) -> Option<&crate::agent_profiles::lent::Lent> {
        self.turn.as_ref().and_then(|turn| turn.history.lent.as_deref())
    }

    /// The account of this message, when it cannot answer and other models take over.
    pub(crate) fn absent_account(&self) -> Option<&crate::chat_route::Absent> {
        self.turn.as_ref().and_then(|turn| turn.history.absent.as_deref())
    }

    pub(crate) fn chat_plugins(&self) -> Option<&[String]> {
        self.turn.as_ref().and_then(|turn| turn.history.plugins.as_deref())
    }

    pub(crate) fn native_scope(&self) -> Option<&crate::chat_route::NativeScope> {
        self.turn.as_ref().and_then(|turn| turn.history.native.as_ref())
    }

    pub(crate) fn chat_agent_default(&self) -> bool {
        self.turn.as_ref().is_some_and(|turn| turn.history.agent_default)
    }

    pub(crate) fn handoff(&self) -> Option<&str> {
        self.turn.as_ref().and_then(|turn| turn.history.block.as_deref())
    }

    pub(crate) fn native_epoch(&self) -> Option<i64> {
        self.turn.as_ref().and_then(|turn| turn.history.native_epoch)
    }

    #[allow(clippy::too_many_arguments)]
    #[cfg(test)]
    pub(crate) fn claim_turn(
        &self, dot: &str, thread: &str, id: &str, text: &str, latest_message_id: Option<i64>,
        engine: crate::config::ChatEngine, route: Option<&crate::chat_route::Route>,
    ) -> Result<Self, String> {
        self.claim_turn_with_model(dot, thread, id, text, latest_message_id, engine, route, Default::default())
    }

    pub(crate) fn claim_turn_with_model(
        &self, dot: &str, thread: &str, id: &str, text: &str, latest_message_id: Option<i64>,
        engine: crate::config::ChatEngine, route: Option<&crate::chat_route::Route>,
        model: crate::chat_route::ModelChoice<'_>,
    ) -> Result<Self, String> {
        if self.get_dot(dot)?.is_none() {
            return Err(format!("Dot `{dot}` not found"));
        }
        let safe_text = self.secrets_vault.scrub_output(text);
        let text = safe_text.as_str();
        // Verify and claim the reviewed position in one SQLite write. Two tabs
        // reviewing the same history cannot both start work from it.
        let mut connection = self.conn()?;
        let conn = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        let preferences=crate::agent_spaces::read(&conn,dot)?;
        if self.reviewed_agent_revision.is_some_and(|r| r != preferences.as_ref().map_or(0, |p| p.revision)) {
            return Err(CHAT_CHANGED.into());
        }
        if preferences.as_ref().is_some_and(|p|p.archived){return Err("Restore this agent first.".into());}
        let preset = self.native_preset.as_ref().filter(|_| {
            !preferences.as_ref().is_some_and(|p| p.has_own_model())
                && engine == crate::config::ChatEngine::Harness && model.target.is_none()
                && route.and_then(crate::chat_route::Route::profile).is_none()
        });
        if self.reviewed_native_preset.as_ref().is_some_and(|seen| seen.as_ref() != preset) {
            return Err("The Native preset changed. Refresh Chat and review the models before sending.".into());
        }
        let destination = preset.map(|p| format!("lane:{}", p.primary));
        // Save the destination for history checks without turning an automatic
        // choice into a single-model pin when the composer reopens.
        let model = crate::chat_route::ModelChoice {
            selector: model.selector,
            target: destination.as_deref().or(model.target),
        };
        if model.selector.into_iter().chain(model.target).any(|s| self.secrets_vault.unsafe_for_memory(s)) {
            return Err("Choose a model without private text in its name.".into());
        }
        if !thread.is_empty() && conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM threads WHERE id=?1 AND deleted_at IS NOT NULL)", [thread], |r| r.get(0))
            .map_err(|e| e.to_string())? {
            return Err("This chat was deleted.".into());
        }
        let latest_message_id = match self.replace_from {
            Some(question) => Some(crate::chat_history::rewind(&conn, dot, thread, question, latest_message_id)?),
            None => latest_message_id,
        };
        // Both checks below fail while an earlier question is still being answered. Say that instead.
        let changed = |error: String| {
            let busy = error == CHAT_CHANGED && conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM messages WHERE dot_id=?1 AND thread_id=?2 AND turn_outcome='running')",
                params![dot, thread], |r| r.get::<_, bool>(0)).unwrap_or(false);
            if busy { CHAT_BUSY.to_string() } else { error }
        };
        let history = crate::chat_route::history(&conn, dot, thread, engine, route, latest_message_id, model.target)
            .map_err(changed)?;
        let inserted = conn.execute(
            "INSERT INTO messages (dot_id, thread_id, sender, model_used, content, created_at, turn_id, turn_outcome, route_engine, route_profile, route_plugins, route_model, route_target, typed_in_eva)
             SELECT ?1, ?2, 'user', '', ?3, ?4, ?5, 'running', ?7, ?8, ?9, ?10, ?11, ?12
             WHERE ?6 IS NULL OR (
                ?6 = COALESCE((SELECT MAX(id) FROM messages WHERE dot_id=?1 AND thread_id=?2), 0)
                AND NOT EXISTS (SELECT 1 FROM messages WHERE dot_id=?1 AND thread_id=?2 AND turn_outcome='running')
             )",
            params![dot, thread, text, now_iso(), id, latest_message_id, engine.as_str(),
                route.and_then(crate::chat_route::Route::profile), history.encoded_plugins()?,
                model.selector, model.target, self.mentions.then_some("1")],
        ).map_err(|e| e.to_string())?;
        if inserted == 0 {
            return Err(changed(CHAT_CHANGED.into()));
        }
        let question = conn.last_insert_rowid();
        crate::chat_files::attach(&conn, dot, thread, question, &self.files)?;
        conn.commit().map_err(|e| e.to_string())?;
        if self.replace_from.is_some() {
            // Saved model sessions still hold the replaced messages.
            crate::chat_history::forget_sessions(&self.data_dir(), dot, thread);
        }
        if !thread.is_empty() {
            self.touch_thread_title_if_default(thread, text);
        }
        let mut scoped = self.clone();
        scoped.replace_from = None;
        scoped.files = Vec::new();
        // Older clients cannot opt into screen control or unattended approvals.
        scoped.direct_chat &= scoped.reviewed_agent_revision.is_some();
        scoped.native_preset = preset.cloned();
        scoped.agent = preferences;
        scoped.trace = Default::default();
        scoped.turn = Some(RecordedTurn {
            dot: dot.into(), thread: thread.into(), id: id.into(), question, history,
            failure: Default::default(),
        });
        Ok(scoped)
    }

    /// Engines may also be called directly, outside a TurnRecorder. Keep their existing
    /// save-on-entry behavior. A recorded fallback must never replay its question twice.
    pub(crate) fn turn_history(
        &self, dot: &str, thread: &str, text: &str, limit: usize, already_saved: bool,
    ) -> Result<Vec<ChatMessage>, String> {
        if let Some(turn) = self.turn.as_ref().filter(|t| t.dot == dot && t.thread == thread) {
            return self.messages_before(dot, thread, limit, turn.question, true);
        }
        if already_saved {
            let mut rows = self.prompt_history(dot, thread, limit + 1)?;
            if rows.last().is_some_and(|m| m.sender == "user" && m.content == text) {
                rows.pop();
            }
            rows.drain(..rows.len().saturating_sub(limit));
            return Ok(rows);
        }
        let question = self.append_message_in_thread(dot, thread, "user", "", text)?;
        self.messages_before(dot, thread, limit, question.id, true)
    }

    /// Turns saved chat history rows into `(sender, content)` pairs for a model prompt, adding
    /// [`eva_turns::TURN_STOPPED_BY_PERSON`] after every turn that the person stopped.
    pub(crate) fn history_for_model(rows: &[ChatMessage]) -> Vec<(String, String)> {
        let mut out = Vec::with_capacity(rows.len());
        let mut pending_stopped = false;
        for row in rows {
            if row.sender == "user" && std::mem::take(&mut pending_stopped) {
                out.push(("user".to_string(), eva_turns::TURN_STOPPED_BY_PERSON.to_string()));
            }
            if row.sender == "user" {
                pending_stopped = row.turn_outcome.as_deref() == Some("stopped");
            } else if row.notices.iter().any(|n| n.kind == "time_limit") {
                pending_stopped = false;
            }
            out.push((row.sender.clone(), row.content.clone()));
        }
        if pending_stopped {
            out.push(("user".to_string(), eva_turns::TURN_STOPPED_BY_PERSON.to_string()));
        }
        out
    }

    /// What the person wrote in this chat, up to the question of the turn that runs, oldest first.
    pub(crate) fn said_in_chat(&self, dot: &str, thread: &str) -> Vec<String> {
        let until = self.turn.as_ref().filter(|turn| turn.dot == dot && turn.thread == thread).map_or(i64::MAX, |turn| turn.question + 1);
        let rows = self.messages_before(dot, thread, 200, until, true).unwrap_or_default();
        rows.iter().filter(|row| row.sender == "user").filter_map(|row| crate::second_look::own_words(&row.content)).collect()
    }

    /// The turn that runs with this handle. Empty outside of one.
    pub(crate) fn turn_id(&self) -> String {
        self.turn.as_ref().map(|turn| turn.id.clone()).unwrap_or_default()
    }

    /// The turn id recorded for this agent and thread, matching `messages.turn_id`.
    pub(crate) fn turn_id_for(&self, dot: &str, thread: &str) -> String {
        self.turn
            .as_ref()
            .filter(|turn| turn.dot == dot && turn.thread == thread)
            .map(|turn| turn.id.clone())
            .unwrap_or_default()
    }

    /// The files sent with the question of this turn.
    pub(crate) fn turn_files(&self) -> Vec<crate::chat_files::ChatFile> {
        let Some(turn) = &self.turn else { return Vec::new() };
        self.conn()
            .and_then(|conn| crate::chat_files::of_chat(&conn, &turn.dot, &turn.thread))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(message, file)| (message == turn.question).then_some(file))
            .collect()
    }

    /// The saved question of a turn.
    pub(crate) fn question_id(&self, turn_id: &str) -> Option<i64> {
        self.conn().ok()?
            .query_row("SELECT id FROM messages WHERE turn_id=?1 AND sender='user'", [turn_id], |r| r.get(0))
            .ok()
    }

    /// Keep what the person reads about this failed turn. It must not hold a provider's own text.
    pub(crate) fn set_failure_notice(&self, notice: &str) {
        if let Some(turn) = &self.turn {
            *turn.failure.lock().unwrap_or_else(|e| e.into_inner()) = Some(notice.to_string());
        }
    }

    pub(crate) fn failure_notice(&self) -> Option<String> {
        // With stand-ins the relay knows only its own part of what went wrong.
        self.chat_bridge().filter(|_| self.stand_ins.is_none()).and_then(|b| b.native_failure()).map(str::to_string)
            .or_else(|| self.turn.as_ref()?.failure.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }

    /// Save finished steps with their question at once, so an answer that fails or is cut off still
    /// shows what was carried out.
    pub(crate) fn keep_steps(&self, steps: &[ToolUsageRecord], omitted: u32) {
        let Some(turn) = self.turn.as_ref().filter(|_| !steps.is_empty()) else { return };
        let keep = || -> Result<(), String> {
            let mut conn = self.conn()?;
            // Reads before it writes: only a transaction that starts as a writer waits its turn.
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
            let (saved, mut left_out): (String, i64) = tx
                .query_row(
                    "SELECT COALESCE(tools_used,'[]'), COALESCE(tools_used_omitted,0) FROM messages WHERE id=?1 AND turn_id=?2",
                    params![turn.question, turn.id], |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(|e| e.to_string())?;
            let mut list: Vec<ToolUsageRecord> = serde_json::from_str(&saved).unwrap_or_default();
            left_out += i64::from(omitted);
            for step in steps {
                if list.len() >= MAX_RECORDED_TOOLS {
                    left_out += 1;
                    continue;
                }
                let summary = self.secrets_vault.scrub_output(&step.summary);
                list.push(ToolUsageRecord { summary, ..step.clone() });
            }
            let list = serde_json::to_string(&list).map_err(|e| e.to_string())?;
            tx.execute(
                "UPDATE messages SET tools_used=?1, tools_used_omitted=?2 WHERE id=?3 AND turn_id=?4",
                params![list, left_out, turn.question, turn.id],
            )
            .map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())
        };
        if let Err(e) = keep() {
            eprintln!("eva-d: could not save a finished step: {e}");
        }
    }

    pub(crate) fn finish_question(&self, outcome: &str) -> Result<(), String> {
        if self.turn.is_none() {
            return Ok(());
        }
        self.finish_question_on(&self.conn()?, outcome)
    }

    pub(crate) fn finish_question_on(&self, conn: &Connection, outcome: &str) -> Result<(), String> {
        let turn = self.turn.as_ref().ok_or(CHAT_CHANGED)?;
        // Only fixed words and names from the settings, separate from the prompt and model history.
        let notices = if outcome == "failed" {
            self.failure_notice()
                .map(|reason| serde_json::json!([MessageNotice::new("model_error", reason)]).to_string())
        } else {
            None
        };
        // An answer with its own list of steps replaces the list kept with the question.
        let changed = conn.execute(
            "UPDATE messages SET turn_outcome=?1, notices=COALESCE(?4,notices),
             (tools_used, tools_used_omitted) = (SELECT CASE WHEN n THEN '[]' ELSE tools_used END,
                CASE WHEN n THEN 0 ELSE tools_used_omitted END
                FROM (SELECT EXISTS(SELECT 1 FROM messages WHERE turn_id=?3 AND sender='assistant'
                    AND tools_used NOT IN ('','[]')) AS n))
             WHERE id=?2 AND turn_id=?3 AND sender='user'",
            params![outcome, turn.question, turn.id, notices],
        ).map_err(|e| e.to_string())?;
        if changed != 1 {
            return Err("The original question could not be updated.".into());
        }
        Ok(())
    }

    #[allow(dead_code)]
    pub fn append_message(&self, dot_id: &str, sender: &str, model_used: &str, content: &str) -> Result<ChatMessage, String> {
        self.append_message_in_thread(dot_id, "", sender, model_used, content)
    }

    pub fn append_message_in_thread(
        &self,
        dot_id: &str,
        thread_id: &str,
        sender: &str,
        model_used: &str,
        content: &str,
    ) -> Result<ChatMessage, String> {
        self.append_message_with_notices(dot_id, thread_id, sender, model_used, content, &[])
    }

    pub fn append_message_with_notices(
        &self,
        dot_id: &str,
        thread_id: &str,
        sender: &str,
        model_used: &str,
        content: &str,
        notices: &[MessageNotice],
    ) -> Result<ChatMessage, String> {
        self.append_message_with_meta(dot_id, thread_id, sender, model_used, content, notices, &[], 0)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn append_message_with_meta(
        &self,
        dot_id: &str,
        thread_id: &str,
        sender: &str,
        model_used: &str,
        content: &str,
        notices: &[MessageNotice],
        tools_used: &[ToolUsageRecord],
        tools_used_omitted: u32,
    ) -> Result<ChatMessage, String> {
        self.append_message_on(
            &self.conn()?, dot_id, thread_id, sender, model_used, content, notices, tools_used,
            tools_used_omitted,
        )
    }

    /// Add a notice to an answer that is already saved, unless it has one of this kind.
    pub(crate) fn add_notice(&self, conn: &Connection, message: i64, notice: MessageNotice) -> Result<(), String> {
        let saved: String = conn.query_row("SELECT COALESCE(notices,'[]') FROM messages WHERE id=?1", [message], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        let mut notices: Vec<MessageNotice> = serde_json::from_str(&saved).unwrap_or_default();
        if notices.iter().all(|n| n.kind != notice.kind) {
            notices.push(notice);
            conn.execute("UPDATE messages SET notices=?2 WHERE id=?1", params![message, serde_json::json!(notices).to_string()])
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn append_message_with_route(
        &self,
        dot_id: &str,
        thread_id: &str,
        sender: &str,
        model_used: &str,
        content: &str,
        notices: &[MessageNotice],
        tools_used: &[ToolUsageRecord],
        tools_used_omitted: u32,
        route: MessageRoute<'_>,
    ) -> Result<ChatMessage, String> {
        self.insert_message_on(
            &self.conn()?, dot_id, thread_id, sender, model_used, content, notices, tools_used,
            tools_used_omitted, Some(route),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn append_message_on(
        &self,
        conn: &Connection,
        dot_id: &str,
        thread_id: &str,
        sender: &str,
        model_used: &str,
        content: &str,
        notices: &[MessageNotice],
        tools_used: &[ToolUsageRecord],
        tools_used_omitted: u32,
    ) -> Result<ChatMessage, String> {
        self.insert_message_on(
            conn, dot_id, thread_id, sender, model_used, content, notices, tools_used,
            tools_used_omitted, None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_message_on(
        &self,
        conn: &Connection,
        dot_id: &str,
        thread_id: &str,
        sender: &str,
        model_used: &str,
        content: &str,
        notices: &[MessageNotice],
        tools_used: &[ToolUsageRecord],
        tools_used_omitted: u32,
        route: Option<MessageRoute<'_>>,
    ) -> Result<ChatMessage, String> {
        let now = now_iso();
        // Protect both the durable record and the message returned to the UI.
        let content = self.secrets_vault.scrub_output(content);
        let mut notices = notices.to_vec();
        let turn = self.turn.as_ref()
            .filter(|t| t.dot == dot_id && t.thread == thread_id && sender == "assistant");
        if let Some(text) = turn.and_then(|t| t.history.window_notice) {
            notices.push(MessageNotice::new("history_window", text));
        }
        for notice in &mut notices {
            notice.text = self.secrets_vault.scrub_output(&notice.text);
        }
        let mut tools_used = tools_used.to_vec();
        for tool in &mut tools_used {
            tool.summary = self.secrets_vault.scrub_output(&tool.summary);
        }
        let notices_json = serde_json::to_string(&notices).unwrap_or_else(|_| "[]".to_string());
        let tools_json = serde_json::to_string(&tools_used).unwrap_or_else(|_| "[]".to_string());
        let turn_id = turn.map(|t| t.id.clone());
        let route_engine = route.map(|r| r.engine);
        let route_profile = route.and_then(|r| r.profile);
        let route_model = route.and_then(|r| r.model);
        let route_target = route.and_then(|r| r.target);
        conn.execute(
            "INSERT INTO messages (dot_id, thread_id, sender, model_used, content, notices, tools_used, tools_used_omitted, created_at, turn_id, route_engine, route_profile, route_model, route_target) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
            params![dot_id, thread_id, sender, model_used, content, notices_json, tools_json, i64::from(tools_used_omitted), now, turn_id, route_engine, route_profile, route_model, route_target],
        )
        .map_err(|e| e.to_string())?;
        if !thread_id.is_empty() && sender == "user" {
            self.touch_thread_title_if_default(thread_id, &content);
        }
        Ok(ChatMessage {
            id: conn.last_insert_rowid(),
            dot_id: dot_id.into(),
            thread_id: thread_id.into(),
            turn_id,
            turn_outcome: None,
            route_engine: route_engine.map(Into::into),
            route_profile: route_profile.map(Into::into),
            route_model: route_model.map(Into::into),
            route_target: route_target.map(Into::into),
            route_plugins: None,
            route_native: None,
            route_plugins_reset: false,
            sender: sender.into(),
            model_used: model_used.into(),
            content,
            notices,
            tools_used,
            tools_used_omitted,
            files: Vec::new(),
            created_at: now,
        })
    }

    pub fn enqueue_approval_if_new(
        &self,
        dedupe_key: &str,
        source_dot: &str,
        kind: &str,
        title: &str,
        body: &str,
        action_payload_json: &str,
    ) -> Result<bool, String> {
        let conn = self.conn()?;
        let id = Uuid::new_v4().to_string();
        let inserted = conn
            .execute(
                "INSERT OR IGNORE INTO approvals (id, dedupe_key, source_dot, kind, title, body, action_payload_json, status, created_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,'pending',?8)",
                params![id, dedupe_key, source_dot, kind, title, body, action_payload_json, now_iso()],
            )
            .map_err(|e| e.to_string())?;
        Ok(inserted > 0)
    }

    /// True when the run already has a failure card that stands in the way of a new one: any
    /// card still waiting, or any decided card without the "Check again and deliver" action.
    /// A decided card with that action does not count: its run was checked again, and if that
    /// check held the run back once more the owner must hear of it with a new card.
    pub fn has_wb_failure_card_for_run(&self, wb_run_id: &str) -> Result<bool, String> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare("SELECT action_payload_json, status FROM approvals WHERE kind = 'wb_failure'")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        for (raw, status) in rows.flatten() {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
                if v.get("wb_run_id").and_then(|x| x.as_str()) == Some(wb_run_id) {
                    let decided_recheck = status != "pending" && v.get("recheck").and_then(|x| x.as_bool()) == Some(true);
                    if !decided_recheck {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    pub fn list_pending_wb_failure_run_ids(&self) -> Result<Vec<String>, String> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare("SELECT action_payload_json FROM approvals WHERE kind = 'wb_failure' AND status = 'pending'")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        let mut ids = Vec::new();
        for raw in rows.flatten() {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
                if let Some(id) = v.get("wb_run_id").and_then(|x| x.as_str()).filter(|s| !s.is_empty()) {
                    if !ids.iter().any(|existing| existing == id) {
                        ids.push(id.to_string());
                    }
                }
            }
        }
        Ok(ids)
    }

    pub fn close_pending_wb_failure_cards(&self, wb_run_id: &str, note: &str) -> Result<usize, String> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare("SELECT id, action_payload_json FROM approvals WHERE kind = 'wb_failure' AND status = 'pending'")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        let mut matched_ids = Vec::new();
        for (id, raw) in rows.flatten() {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
                if v.get("wb_run_id").and_then(|x| x.as_str()) == Some(wb_run_id) {
                    matched_ids.push(id);
                }
            }
        }
        drop(stmt);
        let mut closed = 0usize;
        let now = now_iso();
        for id in matched_ids {
            let n = conn
                .execute(
                    "UPDATE approvals SET status = 'closed', decided_at = ?1, decision_note = ?2
                     WHERE id = ?3 AND status = 'pending'",
                    params![now, note, id],
                )
                .map_err(|e| e.to_string())?;
            closed += n;
        }
        Ok(closed)
    }

    #[cfg(test)]
    pub fn create_harness_approval(
        &self,
        source_dot: &str,
        title: &str,
        body: &str,
        action_payload_json: &str,
    ) -> Result<String, String> {
        let id = Uuid::new_v4().to_string();
        self.insert_harness_approval(&id, source_dot, title, body, action_payload_json)?;
        Ok(id)
    }

    /// The same card under an id that somebody waits for already.
    pub(crate) fn insert_harness_approval(
        &self,
        id: &str,
        source_dot: &str,
        title: &str,
        body: &str,
        action_payload_json: &str,
    ) -> Result<(), String> {
        let conn = self.conn()?;
        let dedupe_key = format!("harness:{id}");
        conn.execute(
            "INSERT INTO approvals (id, dedupe_key, source_dot, kind, title, body, action_payload_json, status, created_at)
             VALUES (?1,?2,?3,'harness_tool',?4,?5,?6,'pending',?7)",
            params![id, dedupe_key, source_dot, title, body, action_payload_json, now_iso()],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn expire_pending_approval(&self, id: &str, note: Option<&str>) -> Result<bool, String> {
        let conn = self.conn()?;
        let updated = conn
            .execute(
                "UPDATE approvals SET status = 'expired', decided_at = ?1, decision_note = COALESCE(?2, decision_note)
                 WHERE id = ?3 AND status = 'pending'",
                params![now_iso(), note, id],
            )
            .map_err(|e| e.to_string())?;
        Ok(updated > 0)
    }

    pub fn expire_open_harness_approvals(&self) -> Result<usize, String> {
        let conn = self.conn()?;
        let updated = conn
            .execute(
                "UPDATE approvals SET status = 'expired', decided_at = ?1,
                     decision_note = COALESCE(decision_note, 'Expired when the service restarted.')
                 WHERE kind = 'harness_tool' AND status = 'pending'",
                params![now_iso()],
            )
            .map_err(|e| e.to_string())?;
        Ok(updated)
    }

    /// Keep a single snapshot of all pending cards. Only tool approvals need
    /// a thread address. Never load a tool's arguments, command or card body.
    pub fn pending_approval_summary(&self) -> Result<(u64, Vec<serde_json::Value>), String> {
        Self::pending_approval_summary_in(&self.conn()?)
    }

    pub(crate) fn pending_approval_summary_in(conn: &Connection) -> Result<(u64, Vec<serde_json::Value>), String> {
        let mut stmt = conn
            .prepare(
                "SELECT CASE WHEN kind = 'harness_tool' THEN source_dot END AS dot,
                        CASE WHEN kind = 'harness_tool' AND json_valid(action_payload_json)
                             THEN json_extract(action_payload_json, '$.thread_id') END AS thread,
                        COUNT(*)
                 FROM approvals WHERE status = 'pending'
                 GROUP BY dot, thread ORDER BY dot, thread",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, String>(1).ok(),
                    row.get::<_, u64>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut total = 0;
        let mut threads = Vec::new();
        for row in rows {
            let (dot, thread, count) = row.map_err(|e| e.to_string())?;
            total += count;
            if let (Some(dot_id), Some(thread_id)) = (dot, thread) {
                threads.push(serde_json::json!({
                    "dot_id": dot_id, "thread_id": thread_id, "count": count
                }));
            }
        }
        Ok((total, threads))
    }

    pub fn list_approvals(&self, limit: usize) -> Result<Vec<ApprovalCard>, String> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, COALESCE(dedupe_key,''), source_dot, kind, title, body, action_payload_json, status, created_at, decided_at, decision_note
                 FROM approvals
                 ORDER BY CASE status WHEN 'pending' THEN 0 ELSE 1 END, created_at DESC
                 LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit as i64], |r| {
                Ok(ApprovalCard {
                    id: r.get(0)?,
                    dedupe_key: r.get(1)?,
                    source_dot: r.get(2)?,
                    kind: r.get(3)?,
                    title: r.get(4)?,
                    body: r.get(5)?,
                    action_payload_json: r.get(6)?,
                    status: r.get(7)?,
                    created_at: r.get(8)?,
                    decided_at: r.get(9)?,
                    decision_note: r.get(10)?,
                })
            })
            .map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect())
    }

    pub fn get_approval(&self, id: &str) -> Result<Option<ApprovalCard>, String> {
        Ok(self.list_approvals(200)?.into_iter().find(|a| a.id == id))
    }

    #[allow(dead_code)] // v0.9.1: decisions go through `approvals_exec` (claim + single execution)
    pub fn decide_approval(&self, id: &str, status: &str, note: Option<&str>) -> Result<bool, String> {
        let conn = self.conn()?;
        let updated = conn
            .execute(
                "UPDATE approvals SET status = ?1, decided_at = ?2, decision_note = ?3 WHERE id = ?4",
                params![status, now_iso(), note, id],
            )
            .map_err(|e| e.to_string())?;
        Ok(updated > 0)
    }

    pub fn append_audit(&self, actor: &str, action: &str, detail: &str) {
        if let Ok(conn) = self.conn() {
            let _ = self.append_audit_on(&conn, actor, action, detail);
        }
    }

    pub(crate) fn append_audit_on(
        &self,
        conn: &Connection,
        actor: &str,
        action: &str,
        detail: &str,
    ) -> Result<(), String> {
        let detail = self.secrets_vault.scrub_output(detail);
        conn.execute(
            "INSERT INTO audit_log (actor, action, detail, created_at) VALUES (?1,?2,?3,?4)",
            params![actor, action, detail, now_iso()],
        ).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_audit(&self, limit: usize) -> Result<Vec<AuditEntry>, String> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare("SELECT id, actor, action, detail, created_at FROM audit_log ORDER BY id DESC LIMIT ?1")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit as i64], |r| {
                Ok(AuditEntry {
                    id: r.get(0)?,
                    actor: r.get(1)?,
                    action: r.get(2)?,
                    detail: r.get(3)?,
                    created_at: r.get(4)?,
                })
            })
            .map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect())
    }

    #[allow(dead_code)]
    pub fn add_chat_session_allow(
        &self,
        dot_id: &str,
        thread_id: &str,
        allow_key: &str,
        label: &str,
    ) -> Result<(), String> {
        let conn = self.conn()?;
        upsert_chat_session_allow_on_conn(&conn, dot_id, thread_id, allow_key, label, &now_iso())
    }

    pub fn has_chat_session_allow(&self, dot_id: &str, thread_id: &str, allow_key: &str) -> bool {
        let dot = dot_id.trim();
        let thread = thread_id.trim();
        let key = allow_key.trim();
        if dot.is_empty() || key.is_empty() {
            return false;
        }
        let Ok(conn) = self.conn() else {
            return false;
        };
        conn.query_row(
            "SELECT 1 FROM chat_session_allows WHERE dot_id = ?1 AND thread_id = ?2 AND allow_key = ?3 LIMIT 1",
            params![dot, thread, key],
            |_| Ok(()),
        )
        .is_ok()
    }

    pub fn list_chat_session_allows(
        &self,
        dot_id: &str,
        thread_id: &str,
    ) -> Result<Vec<ChatSessionAllow>, String> {
        let dot = dot_id.trim();
        let thread = thread_id.trim();
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT dot_id, thread_id, allow_key, label, created_at
                 FROM chat_session_allows
                 WHERE dot_id = ?1 AND thread_id = ?2
                 ORDER BY created_at ASC, allow_key ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![dot, thread], |r| {
                Ok(ChatSessionAllow {
                    dot_id: r.get(0)?,
                    thread_id: r.get(1)?,
                    allow_key: r.get(2)?,
                    label: r.get(3)?,
                    created_at: r.get(4)?,
                })
            })
            .map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect())
    }

    pub fn clear_chat_session_allows(
        &self,
        dot_id: &str,
        thread_id: &str,
        allow_key: Option<&str>,
    ) -> Result<usize, String> {
        let dot = dot_id.trim();
        let thread = thread_id.trim();
        let conn = self.conn()?;
        let deleted = match allow_key.map(str::trim).filter(|k| !k.is_empty()) {
            Some(key) => conn
                .execute(
                    "DELETE FROM chat_session_allows WHERE dot_id = ?1 AND thread_id = ?2 AND allow_key = ?3",
                    params![dot, thread, key],
                )
                .map_err(|e| e.to_string())?,
            None => conn
                .execute(
                    "DELETE FROM chat_session_allows WHERE dot_id = ?1 AND thread_id = ?2",
                    params![dot, thread],
                )
                .map_err(|e| e.to_string())?,
        };
        self.chosen_access.bump(&crate::asking_off::Scope::chat(dot, thread));
        Ok(deleted)
    }

    /// Clear every narrow scoped grant (`scoped:...`) for one chat while leaving independent
    /// explicit allowances (`web`, `plugin:...`, `screen:...`) intact.
    pub(crate) fn clear_scoped_chat_session_allows(
        &self,
        dot_id: &str,
        thread_id: &str,
    ) -> Result<usize, String> {
        let dot = dot_id.trim();
        let thread = thread_id.trim();
        let conn = self.conn()?;
        let deleted = conn
            .execute(
                "DELETE FROM chat_session_allows WHERE dot_id = ?1 AND thread_id = ?2 AND allow_key LIKE 'scoped:%'",
                params![dot, thread],
            )
            .map_err(|e| e.to_string())?;
        self.chosen_access.bump(&crate::asking_off::Scope::chat(dot, thread));
        Ok(deleted)
    }

    /// Drop narrow scoped grants for `(dot_id, thread_id)` whose work-level/mode prefix no longer
    /// matches `keep_prefix`, so changing mode or lowering work level and returning never revives them.
    pub(crate) fn prune_scoped_chat_session_allows(
        &self,
        dot_id: &str,
        thread_id: &str,
        keep_prefix: &str,
    ) -> Result<usize, String> {
        let dot = dot_id.trim();
        let thread = thread_id.trim();
        let conn = self.conn()?;
        conn.execute(
            "DELETE FROM chat_session_allows
             WHERE dot_id = ?1 AND thread_id = ?2
               AND allow_key LIKE 'scoped:%'
               AND substr(allow_key, 1, length(?3)) <> ?3",
            params![dot, thread, keep_prefix],
        )
        .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scratch_database_follows_its_last_worker_and_removes_side_files() {
        let db = EvaDb::for_test();
        let dir = db.data_dir();
        let worker = db.clone();
        let other = EvaDb::for_test();
        std::fs::write(dir.join("worker.log"), "done").unwrap();
        drop(db);
        assert!(dir.join("worker.log").is_file());
        assert!(worker.open_conn().is_ok());
        drop(worker);
        assert!(!dir.exists());
        assert!(other.open_conn().is_ok());
    }

    #[test]
    fn a_decided_check_again_card_does_not_block_a_new_failure_card() {
        let tmp = std::env::temp_dir().join(format!("eva-recheck-cards-{}.db", Uuid::new_v4()));
        let db = EvaDb::open(tmp.clone()).unwrap();
        let set = |key: &str, status: &str| {
            db.conn().unwrap().execute("UPDATE approvals SET status = ?2 WHERE dedupe_key = ?1", rusqlite::params![key, status]).unwrap();
        };
        assert!(!db.has_wb_failure_card_for_run("run-a").unwrap());

        // A waiting card always blocks a second one, with or without the action.
        db.enqueue_approval_if_new("k1", "sentinel", "wb_failure", "t", "b", r#"{"wb_run_id":"run-a","recheck":true}"#).unwrap();
        assert!(db.has_wb_failure_card_for_run("run-a").unwrap());
        // Decided: the run was checked again, so a new hold-back may raise a new card.
        set("k1", "approved");
        assert!(!db.has_wb_failure_card_for_run("run-a").unwrap());
        db.enqueue_approval_if_new("k2", "sentinel", "wb_failure", "t", "b", r#"{"wb_run_id":"run-a","recheck":true}"#).unwrap();
        assert!(db.has_wb_failure_card_for_run("run-a").unwrap());

        // A plain failure card blocks for good, decided or not, as before.
        db.enqueue_approval_if_new("k3", "sentinel", "wb_failure", "t", "b", r#"{"wb_run_id":"run-b"}"#).unwrap();
        set("k3", "approved");
        assert!(db.has_wb_failure_card_for_run("run-b").unwrap());
        assert!(!db.has_wb_failure_card_for_run("run-c").unwrap());
        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn threads_isolate_messages_and_auto_title() {
        let tmp = std::env::temp_dir().join(format!("eva-threads-{}.db", Uuid::new_v4()));
        let db = EvaDb::open(tmp.clone()).unwrap();
        let t1 = db.create_thread("eva", "").unwrap();
        assert_eq!(t1.title, "New Chat");

        db.append_message("eva", "user", "", "main thread msg").unwrap();
        db.append_message_in_thread("eva", &t1.id, "user", "", "Check Slack today for urgent bugs").unwrap();

        let main_msgs = db.list_messages("eva", 20).unwrap();
        let t1_msgs = db.list_messages_for_thread("eva", &t1.id, 20).unwrap();
        assert_eq!(main_msgs.len(), 1);
        assert_eq!(main_msgs[0].content, "main thread msg");
        assert_eq!(t1_msgs.len(), 1);
        assert_eq!(t1_msgs[0].content, "Check Slack today for urgent bugs");

        let refreshed = db.get_thread(&t1.id).unwrap().unwrap();
        assert_eq!(refreshed.title, "Check Slack today for urgent bugs");

        let long = db.create_thread("eva", "").unwrap();
        db.append_message_in_thread("eva", &long.id, "user", "", "Click the first link on your screen and tell me its title").unwrap();
        assert_eq!(db.get_thread(&long.id).unwrap().unwrap().title, "Click the first link on your screen and tell me…");
        let _ = std::fs::remove_file(tmp);
    }

    /// A database written before chats could belong to a project still opens, and its chats
    /// list exactly as before: same ids, titles and newest-first order.
    #[test]
    fn database_from_before_projects_opens_and_lists_old_chats_unchanged() {
        let tmp = std::env::temp_dir().join(format!("eva-pre-projects-{}.db", Uuid::new_v4()));
        {
            let conn = Connection::open(&tmp).unwrap();
            conn.execute_batch(
                "CREATE TABLE threads (
                    id TEXT PRIMARY KEY,
                    dot_id TEXT NOT NULL,
                    title TEXT NOT NULL,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL
                );
                INSERT INTO threads VALUES ('th-a', 'eva', 'Older chat', '2026-11-01T00:00:00Z', '2026-11-01T00:00:00Z');
                INSERT INTO threads VALUES ('th-b', 'eva', 'Newer chat', '2026-11-02T00:00:00Z', '2026-11-03T00:00:00Z');
                INSERT INTO threads VALUES ('th-c', 'forge', 'Other agent', '2026-11-02T00:00:00Z', '2026-11-02T00:00:00Z');",
            )
            .unwrap();
        }
        let db = EvaDb::open(tmp.clone()).unwrap();
        let listed = db.list_threads("eva", 40).unwrap();
        let got: Vec<(&str, &str)> = listed.iter().map(|t| (t.id.as_str(), t.title.as_str())).collect();
        assert_eq!(got, vec![("th-b", "Newer chat"), ("th-a", "Older chat")]);
        let json = serde_json::to_value(&listed[0]).unwrap();
        assert_eq!(json["id"], "th-b");
        assert_eq!(json["dot_id"], "eva");
        assert_eq!(json["created_at"], "2026-11-02T00:00:00Z");
        assert_eq!(json["updated_at"], "2026-11-03T00:00:00Z");
        assert!(json.get("project_id").is_some_and(|v| v.is_null()), "{json}");
        assert!(listed.iter().all(|t| t.project_id.is_none()));
        // Opening twice must not fail on the migration that already ran.
        drop(db);
        let db = EvaDb::open(tmp.clone()).unwrap();
        assert_eq!(db.list_threads("forge", 40).unwrap().len(), 1);
        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn simultaneous_reviewed_retries_claim_the_same_history_only_once() {
        let dir = std::env::temp_dir().join(format!("eva-retry-{}", Uuid::new_v4()));
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let old = db.append_message("eva", "user", "", "Again").unwrap();
        db.append_message("forge", "user", "", "Other assistant").unwrap();
        db.append_message_in_thread("eva", "other", "user", "", "Other chat").unwrap();
        let gate = std::sync::Arc::new(std::sync::Barrier::new(2));
        let joins = ["first", "second"].map(|turn| {
            let db = db.clone();
            let gate = gate.clone();
            std::thread::spawn(move || {
                gate.wait();
                db.for_turn("eva", "", turn, "Again", Some(old.id))
            })
        });
        let mut results = joins.map(|join| join.join().unwrap());
        results.sort_by_key(Result::is_err);
        assert!(results[0].is_ok());
        assert_eq!(results[1].as_ref().err().map(String::as_str), Some(CHAT_BUSY));
        let rows = db.list_messages("eva", 10).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(db.for_turn("eva", "", "another", "Again", Some(rows[1].id)).is_err(), "still running");
        results[0].as_ref().unwrap().finish_question("stopped").unwrap();
        assert!(db.for_turn("eva", "", "another", "Again", Some(rows[1].id)).is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A step is kept with its question as soon as it is finished. An answer that lists its own
    /// steps takes them over; an answer that failed, was stopped or was cut off leaves them there.
    #[test]
    fn finished_steps_stay_with_a_question_that_got_no_answer() {
        let dir = std::env::temp_dir().join(format!("eva-steps-{}", Uuid::new_v4()));
        let path = dir.join("eva.db");
        let db = EvaDb::open(path.clone()).unwrap();
        let step = |summary: &str| ToolUsageRecord {
            allowed: false,
            name: "use_browser".into(), summary: summary.into(), duration_ms: 20, failed: false,
        };
        let steps = |db: &EvaDb, n: usize| -> Vec<String> {
            db.list_messages("eva", 20).unwrap()[n].tools_used.iter().map(|t| t.summary.clone()).collect()
        };
        for (n, outcome) in ["failed", "stopped"].into_iter().enumerate() {
            let turn = db.for_turn("eva", "", outcome, "Open the page", None).unwrap();
            turn.keep_steps(&[step("Opened example.com")], 0);
            turn.keep_steps(&[step("Clicked \"Learn more\"")], 2);
            turn.finish_question(outcome).unwrap();
            assert_eq!(steps(&db, n), ["Opened example.com", "Clicked \"Learn more\""], "{outcome}");
            assert_eq!(db.list_messages("eva", 20).unwrap()[n].tools_used_omitted, 2);
        }
        let turn = db.for_turn("eva", "", "answered", "Open the page", None).unwrap();
        turn.keep_steps(&[step("Opened example.com")], 0);
        turn.append_message_with_meta("eva", "", "assistant", "demo", "Done.", &[], &[step("Opened example.com")], 0).unwrap();
        turn.finish_question("done").unwrap();
        assert!(steps(&db, 2).is_empty(), "the answer lists them");
        assert_eq!(steps(&db, 3), ["Opened example.com"]);

        // The daemon stopped in the middle of the turn.
        let turn = db.for_turn("eva", "", "cut-off", "Open the page", None).unwrap();
        turn.keep_steps(&vec![step("Scrolled down"); MAX_RECORDED_TOOLS + 3], 0);
        let db = EvaDb::open(path).unwrap();
        crate::activity::recover_interrupted(&db).unwrap();
        assert_eq!(steps(&db, 4).len(), MAX_RECORDED_TOOLS);
        assert_eq!(db.list_messages("eva", 20).unwrap()[4].tools_used_omitted, 3);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Another part of Eva writes all the time while an agent works. No finished step gets lost.
    #[test]
    fn finished_steps_are_kept_while_another_writer_is_busy() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = std::env::temp_dir().join(format!("eva-two-writers-{}", Uuid::new_v4()));
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let turn = db.for_turn("eva", "", "busy", "Open the pages", None).unwrap();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let other = std::thread::spawn({
            let (db, stop) = (db.clone(), stop.clone());
            move || {
                while !stop.load(Ordering::Relaxed) {
                    db.append_audit("test", "busy", "another writer");
                }
            }
        });
        for n in 0..MAX_RECORDED_TOOLS {
            let step = ToolUsageRecord { allowed: false, name: "use_browser".into(), summary: format!("Opened page {n}"), duration_ms: 1, failed: false };
            turn.keep_steps(&[step], 0);
        }
        stop.store(true, Ordering::Relaxed);
        other.join().unwrap();
        assert_eq!(db.list_messages("eva", 5).unwrap()[0].tools_used.len(), MAX_RECORDED_TOOLS);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn upgrades_legacy_questions_and_recovers_only_the_interrupted_turn() {
        let dir = std::env::temp_dir().join(format!("eva-question-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("eva.db");
        Connection::open(&path).unwrap().execute_batch(
            "CREATE TABLE messages (id INTEGER PRIMARY KEY AUTOINCREMENT, dot_id TEXT NOT NULL,
                thread_id TEXT NOT NULL DEFAULT '', sender TEXT NOT NULL, model_used TEXT NOT NULL DEFAULT '',
                content TEXT NOT NULL, created_at TEXT NOT NULL);
             INSERT INTO messages VALUES (1,'eva','','user','','Again','2026-01-01T00:00:00Z');"
        ).unwrap();
        let db = EvaDb::open(path.clone()).unwrap();
        let first = db.for_turn("eva", "", "earlier", "Again", None).unwrap();
        let next = db.for_turn("eva", "", "later", "Again", None).unwrap();
        assert_eq!(first.turn_history("eva", "", "Again", 6, false).unwrap().len(), 1);
        assert_eq!(next.turn_history("eva", "", "Again", 6, true).unwrap().len(), 2);
        next.append_message("eva", "assistant", "demo", "Second answer").unwrap();
        next.finish_question("done").unwrap();
        let other = next.append_message("forge", "assistant", "demo", "Separate").unwrap();
        assert!(other.turn_id.is_none());
        let db = EvaDb::open(path).unwrap();
        crate::activity::recover_interrupted(&db).unwrap();
        crate::activity::recover_interrupted(&db).unwrap();
        let rows = db.list_messages("eva", 10).unwrap();
        assert_eq!(rows.len(), 4);
        assert!(rows[0].turn_outcome.is_none() && rows[0].turn_id.is_none());
        assert_eq!(rows[1].turn_outcome.as_deref(), Some("interrupted"));
        assert_eq!(rows[2].turn_outcome.as_deref(), Some("done"));
        assert_eq!(rows[3].turn_id.as_deref(), Some("later"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn migrates_pre_notices_database_and_round_trips_notices() {
        let tmp = std::env::temp_dir().join(format!("eva-notices-mig-{}.db", Uuid::new_v4()));
        {
            // Simulate a database created before the `notices` column existed.
            let conn = Connection::open(&tmp).unwrap();
            conn.execute_batch(
                "CREATE TABLE messages (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    dot_id TEXT NOT NULL,
                    thread_id TEXT NOT NULL DEFAULT '',
                    sender TEXT NOT NULL,
                    model_used TEXT NOT NULL DEFAULT '',
                    content TEXT NOT NULL,
                    created_at TEXT NOT NULL
                );
                INSERT INTO messages (dot_id, thread_id, sender, model_used, content, created_at)
                VALUES ('eva', '', 'assistant', 'demo-model', 'Old answer text', '2026-12-04T00:00:00Z');",
            )
            .unwrap();
        }

        let db = EvaDb::open(tmp.clone()).unwrap();
        let notice = MessageNotice::new("memory_saved", "Saved a note to memory (`project.x`).");
        let saved = db
            .append_message_with_notices("eva", "", "assistant", "demo-model", "Clean answer", &[notice.clone()])
            .unwrap();
        assert_eq!(saved.content, "Clean answer");
        assert_eq!(saved.notices, vec![notice.clone()]);

        let msgs = db.list_messages("eva", 10).unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].content, "Old answer text");
        assert!(msgs[0].notices.is_empty());
        assert_eq!(msgs[0].for_notices_mode(false).content, "Old answer text");
        assert_eq!(msgs[0].for_notices_mode(true).content, "Old answer text");

        assert_eq!(msgs[1].content, "Clean answer");
        assert_eq!(msgs[1].notices, vec![notice.clone()]);
        assert_eq!(msgs[1].for_notices_mode(true).content, "Clean answer");
        assert_eq!(
            msgs[1].for_notices_mode(false).content,
            "Clean answer\n\nSaved a note to memory (`project.x`)."
        );
        assert_eq!(msgs[1].for_notices_mode(false).notices, vec![notice]);

        let failed = MessageNotice::new("model_error", "The model server rejected access.");
        let question = db.append_message_with_notices(
            "eva", "", "user", "", "Review this change", &[failed.clone()]
        ).unwrap();
        for separate in [false, true] {
            let view = question.for_notices_mode(separate);
            assert_eq!(view.content, "Review this change");
            assert_eq!(view.notices, vec![failed.clone()]);
        }

        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn database_forward_and_backward_compatibility() {
        let tmp = std::env::temp_dir().join(format!("eva-fwd-bwd-{}.db", Uuid::new_v4()));
        {
            // 1) Create an older-schema SQLite DB (pre-thread_id/pre-notices/pre-tools_used `messages`
            //    plus core legacy tables: dots, spaces, threads, approvals, audit_log, core_state, memory_archive).
            let conn = Connection::open(&tmp).unwrap();
            conn.execute_batch(
                "CREATE TABLE dots (
                    id TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    role TEXT NOT NULL,
                    capability TEXT NOT NULL,
                    model_tier TEXT NOT NULL,
                    instructions TEXT NOT NULL,
                    schedule_cron TEXT NOT NULL DEFAULT '',
                    enabled INTEGER NOT NULL DEFAULT 1,
                    updated_at TEXT NOT NULL
                );
                CREATE TABLE spaces (
                    id TEXT PRIMARY KEY,
                    space TEXT NOT NULL,
                    title TEXT NOT NULL,
                    body_md TEXT NOT NULL,
                    updated_by TEXT NOT NULL,
                    updated_at TEXT NOT NULL
                );
                CREATE TABLE threads (
                    id TEXT PRIMARY KEY,
                    dot_id TEXT NOT NULL,
                    title TEXT NOT NULL,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL
                );
                CREATE TABLE messages (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    dot_id TEXT NOT NULL,
                    sender TEXT NOT NULL,
                    model_used TEXT NOT NULL DEFAULT '',
                    content TEXT NOT NULL,
                    created_at TEXT NOT NULL
                );
                CREATE TABLE approvals (
                    id TEXT PRIMARY KEY,
                    dedupe_key TEXT UNIQUE,
                    source_dot TEXT NOT NULL,
                    kind TEXT NOT NULL,
                    title TEXT NOT NULL,
                    body TEXT NOT NULL,
                    action_payload_json TEXT NOT NULL DEFAULT '{}',
                    status TEXT NOT NULL DEFAULT 'pending',
                    created_at TEXT NOT NULL,
                    decided_at TEXT,
                    decision_note TEXT
                );
                CREATE TABLE audit_log (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    actor TEXT NOT NULL,
                    action TEXT NOT NULL,
                    detail TEXT NOT NULL,
                    created_at TEXT NOT NULL
                );
                CREATE TABLE core_state (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL,
                    category TEXT NOT NULL DEFAULT 'fact',
                    updated_at TEXT NOT NULL
                );
                CREATE TABLE memory_archive (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    source TEXT NOT NULL,
                    topic TEXT NOT NULL,
                    summary TEXT NOT NULL,
                    created_at TEXT NOT NULL
                );
                INSERT INTO dots (id, name, role, capability, model_tier, instructions, schedule_cron, enabled, updated_at)
                VALUES ('eva', 'Eva', 'Main Assistant', 'orchestrator', 'tier0_local_gpu', 'Legacy instructions', '', 1, '2026-12-01T00:00:00Z');
                INSERT INTO spaces (id, space, title, body_md, updated_by, updated_at)
                VALUES ('sp-old', 'notes', 'Legacy Note', 'Old body', 'owner', '2026-12-01T00:00:00Z');
                INSERT INTO threads (id, dot_id, title, created_at, updated_at)
                VALUES ('th-old', 'eva', 'Legacy Thread', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z');
                INSERT INTO messages (dot_id, sender, model_used, content, created_at)
                VALUES ('eva', 'assistant', 'legacy-model', 'Legacy message', '2026-12-01T00:00:00Z');
                INSERT INTO approvals (id, dedupe_key, source_dot, kind, title, body, action_payload_json, status, created_at)
                VALUES ('ap-old', 'legacy-key', 'eva', 'note', 'Legacy Approval', 'Old approval body', '{}', 'pending', '2026-12-01T00:00:00Z');
                INSERT INTO core_state (key, value, category, updated_at)
                VALUES ('project.legacy', 'kept', 'project', '2026-12-01T00:00:00Z');
                INSERT INTO memory_archive (source, topic, summary, created_at)
                VALUES ('legacy', 'old-topic', 'Legacy archived summary', '2026-12-01T00:00:00Z');",
            )
            .unwrap();
        }

        // 2) Open with current EvaDb (forward migration), insert/update every core entity, then close.
        let new_thread_id: String;
        let new_space_id: String;
        {
            let db = EvaDb::open(tmp.clone()).unwrap();
            db.patch_core_state("project.demo", "active", "project").unwrap();
            db.append_archive("eva", "demo-topic", "New archived summary").unwrap();
            let page = db
                .upsert_space_page(None, "projects", "Demo Space", "# Demo", "local-owner")
                .unwrap();
            new_space_id = page.id;
            db.upsert_dot(&DotProfile {
                id: "demo-dot".into(),
                name: "Demo Dot".into(),
                role: "Helper".into(),
                capability: "read_only".into(),
                model_tier: "tier0_local_gpu".into(),
                instructions: "Help with demo-repo".into(),
                schedule_cron: String::new(),
                enabled: true,
                updated_at: now_iso(),
            })
            .unwrap();
            let thread = db.create_thread("demo-dot", "Demo Thread").unwrap();
            new_thread_id = thread.id;
            let notice = MessageNotice::new("memory_saved", "Saved demo fact.");
            db.append_message_with_notices(
                "demo-dot",
                &new_thread_id,
                "assistant",
                "demo-model",
                "New message body",
                &[notice],
            )
            .unwrap();
            let added = db
                .enqueue_approval_if_new(
                    "demo-dedupe-1",
                    "demo-dot",
                    "demo_action",
                    "Demo Approval",
                    "Approve demo action",
                    "{}",
                )
                .unwrap();
            assert!(added);
            db.append_audit("local-owner", "compat_test", "forward write ok");
        }

        // 3) Reopen with raw SQLite and verify older-schema SELECTs read every core table cleanly.
        let conn = Connection::open(&tmp).unwrap();

        let dot_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM dots WHERE id IN ('eva', 'demo-dot')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(dot_count, 2);

        let space_rows: Vec<(String, String, String, String)> = {
            let mut st = conn
                .prepare("SELECT id, space, title, body_md FROM spaces ORDER BY id")
                .unwrap();
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };
        assert!(space_rows.iter().any(|r| r.0 == "sp-old" && r.2 == "Legacy Note"));
        assert!(space_rows.iter().any(|r| r.0 == new_space_id && r.2 == "Demo Space"));

        let thread_rows: Vec<(String, String, String)> = {
            let mut st = conn
                .prepare("SELECT id, dot_id, title FROM threads")
                .unwrap();
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };
        assert!(thread_rows.iter().any(|r| r.0 == "th-old" && r.1 == "eva"));
        assert!(thread_rows.iter().any(|r| r.0 == new_thread_id && r.1 == "demo-dot"));

        // Older-schema SELECT on messages (without thread_id / notices / tools_used columns).
        let msg_rows: Vec<(String, String, String, String)> = {
            let mut st = conn
                .prepare("SELECT dot_id, sender, model_used, content FROM messages ORDER BY id")
                .unwrap();
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };
        assert_eq!(msg_rows.len(), 2);
        assert_eq!(msg_rows[0], ("eva".into(), "assistant".into(), "legacy-model".into(), "Legacy message".into()));
        assert_eq!(msg_rows[1], ("demo-dot".into(), "assistant".into(), "demo-model".into(), "New message body".into()));

        let approval_titles: Vec<String> = {
            let mut st = conn
                .prepare("SELECT title FROM approvals WHERE status = 'pending' ORDER BY title")
                .unwrap();
            st.query_map([], |r| r.get(0))
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };
        assert_eq!(approval_titles, vec!["Demo Approval", "Legacy Approval"]);

        let core_val: String = conn
            .query_row(
                "SELECT value FROM core_state WHERE key = 'project.demo'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(core_val, "active");
        let legacy_core_val: String = conn
            .query_row(
                "SELECT value FROM core_state WHERE key = 'project.legacy'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(legacy_core_val, "kept");

        let archive_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM memory_archive", [], |r| r.get(0))
            .unwrap();
        assert_eq!(archive_count, 2);

        let audit_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM audit_log WHERE action = 'compat_test'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(audit_count, 1);

        drop(conn);
        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn chat_session_allows_crud_and_thread_isolation() {
        let tmp = std::env::temp_dir().join(format!("eva-session-allows-{}.db", Uuid::new_v4()));
        let db = EvaDb::open(tmp.clone()).unwrap();

        assert!(!db.has_chat_session_allow("forge", "th-1", "cmd:cargo"));
        assert!(db.list_chat_session_allows("forge", "th-1").unwrap().is_empty());

        db.add_chat_session_allow("forge", "th-1", "cmd:cargo", "cargo commands").unwrap();
        db.add_chat_session_allow(
            "forge",
            "th-1",
            "plugin:blender:execute_blender_code",
            "Blender: execute_blender_code",
        )
        .unwrap();
        db.add_chat_session_allow("forge", "th-2", "tool:write_file", "file writes").unwrap();
        db.add_chat_session_allow("eva", "th-1", "tool:send_file", "sending files").unwrap();

        // Isolated per (dot_id, thread_id).
        assert!(db.has_chat_session_allow("forge", "th-1", "cmd:cargo"));
        assert!(db.has_chat_session_allow("forge", "th-1", "plugin:blender:execute_blender_code"));
        assert!(!db.has_chat_session_allow("forge", "th-1", "tool:write_file"));
        assert!(!db.has_chat_session_allow("forge", "th-2", "cmd:cargo"));
        assert!(!db.has_chat_session_allow("eva", "th-1", "cmd:cargo"));
        assert!(db.has_chat_session_allow("eva", "th-1", "tool:send_file"));

        // Upserting same key updates label without duplicating rows.
        db.add_chat_session_allow("forge", "th-1", "cmd:cargo", "Cargo CLI").unwrap();
        let listed = db.list_chat_session_allows("forge", "th-1").unwrap();
        assert_eq!(listed.len(), 2);
        let cargo_row = listed.iter().find(|r| r.allow_key == "cmd:cargo").unwrap();
        assert_eq!(cargo_row.label, "Cargo CLI");
        assert!(!cargo_row.created_at.is_empty());

        // Clear single key.
        assert_eq!(db.clear_chat_session_allows("forge", "th-1", Some("cmd:cargo")).unwrap(), 1);
        assert!(!db.has_chat_session_allow("forge", "th-1", "cmd:cargo"));
        assert!(db.has_chat_session_allow("forge", "th-1", "plugin:blender:execute_blender_code"));
        // Other thread and dot remain untouched.
        assert!(db.has_chat_session_allow("forge", "th-2", "tool:write_file"));
        assert!(db.has_chat_session_allow("eva", "th-1", "tool:send_file"));

        // Clear all for thread.
        assert_eq!(db.clear_chat_session_allows("forge", "th-1", None).unwrap(), 1);
        assert!(db.list_chat_session_allows("forge", "th-1").unwrap().is_empty());
        assert!(db.has_chat_session_allow("forge", "th-2", "tool:write_file"));

        let _ = std::fs::remove_file(tmp);
    }
}
