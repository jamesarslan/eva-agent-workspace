//! From one sentence in chat to a working folder. The agent only puts one card under its reply: the
//! folder, the task, the model and what may run without asking. A press of Start by the owner at
//! this computer does the rest: it makes the folder if it is missing, adds the project and sends
//! the task to a Work session of Eva Native. Its result comes back to the chat.
use crate::config::EvaConfig;
use crate::db::{now_iso, EvaDb, MessageNotice};
use crate::harness_chat::tasks::CurrentLane;
use crate::level_words;
use crate::local::menu::named::{self, Named};
use crate::projects::Home;
use crate::work_sessions::{TrustMode, WorkSessionManager};
use eva_approvals::Boxes;
use eva_harness::{Tool, ToolContext, ToolKind, ToolOutput};
use eva_router::{effort_name, Lane, LaneKind};
use eva_worklevel::WorkLevel;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

mod api;
mod place;
mod session;
#[cfg(test)]
mod tests;

pub(crate) use api::{api_act, api_show};
pub(crate) use session::{origin, turn_ended, with_handover};

/// The kind of the notice under the reply, with the ID of the card behind it.
pub(crate) const NOTICE: &str = "open_folder:";
const MAX_TASK: usize = 16_000;

/// Local models read this too, so it stays short.
pub(crate) const INSTRUCTION: &str = "\n\n<folders>\nThe person can work with you in any folder of this computer. When they name a folder to use, want its files looked at, made or changed, or ask for a new folder or workspace, call open_folder in this turn. It shows one card with a Start button. After Start, the work runs in a Work session in that folder, with files, commands, web and helpers, and its result comes back to this chat. Never answer such a request with a list of runs, with Workbench or with steps for the person, and never say that you cannot reach their files. Afterwards say in one or two sentences what the card will do. If they want this chat itself to work there, say that files and commands run in the session, and that they can go on talking here.\n</folders>";

/// The part of it that a small window has from the start.
pub(crate) const SHORT: &str = "\nWhen the person names a folder to work in, or wants files made or changed, load and call open_folder in this turn. Never say that you cannot reach their files, and never send them to another mode. Your own folder you read at once with read_file, list_dir and search_files.";

pub(crate) fn init_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS folder_cards (
            id TEXT PRIMARY KEY,
            dot_id TEXT NOT NULL,
            thread_id TEXT NOT NULL,
            state TEXT NOT NULL DEFAULT 'open',
            data TEXT NOT NULL,
            made TEXT NOT NULL DEFAULT '',
            session_id TEXT NOT NULL DEFAULT '',
            told INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS folder_cards_thread ON folder_cards(thread_id);
        CREATE INDEX IF NOT EXISTS folder_cards_session ON folder_cards(session_id);",
    )
    .map_err(|e| e.to_string())
}

/// A start that a restart of Eva cut off can be pressed again.
pub(crate) fn recover(db: &EvaDb) -> Result<(), String> {
    db.open_conn()?
        .execute("UPDATE folder_cards SET state='open' WHERE state='starting'", [])
        .map(|_| ())
        .map_err(|e| e.to_string())
}

pub(crate) fn forget_chat(conn: &Connection, dot: &str, thread: &str) -> Result<(), String> {
    conn.execute("DELETE FROM folder_cards WHERE dot_id=?1 AND thread_id=?2", params![dot, thread])
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// The model that the card starts with: a row of the menu, or a model that is not in it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Choice {
    row: Option<Named>,
    preset: String,
    name: String,
    effort: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Card {
    folder: PathBuf,
    /// The folder was not there when the card was made.
    create: bool,
    task: String,
    model: Choice,
    /// The trust mode of the chat that made this card (`strict`, `ask`, `edits`, `experienced_engineer`).
    trust_mode: String,
    /// The person asked for it, so the card starts with it chosen.
    full_access: bool,
    /// What Eva could not do as asked, in a sentence.
    note: String,
}

impl Card {
    pub(super) fn trust(&self, level: WorkLevel) -> TrustMode {
        TrustMode::parse(&self.trust_mode)
            .ok()
            .filter(|mode| *mode != TrustMode::Turbo)
            .unwrap_or(TrustMode::ExperiencedEngineer)
            .clamped_to(level)
    }
}

struct Row {
    id: String,
    dot: String,
    thread: String,
    state: String,
    card: Card,
    /// The folder that Start already made, when a later step failed.
    made: String,
    session: String,
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    let data: String = r.get(4)?;
    Ok(Row {
        id: r.get(0)?,
        dot: r.get(1)?,
        thread: r.get(2)?,
        state: r.get(3)?,
        card: serde_json::from_str(&data).unwrap_or_default(),
        made: r.get(5)?,
        session: r.get(6)?,
    })
}

const COLUMNS: &str = "SELECT id, dot_id, thread_id, state, data, made, session_id FROM folder_cards";

fn read(db: &EvaDb, id: &str) -> Result<Option<Row>, String> {
    db.open_conn()?.query_row(&format!("{COLUMNS} WHERE id=?1"), [id], row).optional().map_err(|e| e.to_string())
}

fn by_session(db: &EvaDb, session: &str) -> Option<Row> {
    let conn = db.open_conn().ok()?;
    conn.query_row(&format!("{COLUMNS} WHERE session_id=?1"), [session], row).optional().ok()?
}

/// Whether a card in chat started this session. The person chose model and level on it.
pub(crate) fn started(db: &EvaDb, session: &str) -> bool {
    by_session(db, session).is_some()
}

fn save(db: &EvaDb, id: &str, card: &Card) -> Result<(), String> {
    let data = serde_json::to_string(card).map_err(|e| e.to_string())?;
    db.open_conn()?
        .execute("UPDATE folder_cards SET data=?2 WHERE id=?1", params![id, data])
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// How the sessions stand that this chat started.
pub(crate) fn standing(db: &EvaDb, dot: &str, thread: &str) -> String {
    session::standing(db, dot, thread)
}

pub(crate) struct OpenFolder {
    pub db: EvaDb,
    pub cfg: EvaConfig,
    pub dot: String,
    pub thread: String,
    pub actor: String,
    pub home: Home,
    /// The model that answers in this chat, chosen when the person names none.
    pub lane: CurrentLane,
    pub notices: Arc<Mutex<Vec<MessageNotice>>>,
    /// This turn read text from outside. Such text must not be what chooses full access.
    pub outside: Arc<AtomicBool>,
    /// The mode of the chat right now: (trust mode, "Allow everything" boxes when active).
    pub chat_mode: Option<Arc<dyn Fn() -> (Option<TrustMode>, Option<Boxes>) + Send + Sync>>,
    pub work_sessions: Option<Arc<WorkSessionManager>>,
    pub runtime: Option<tokio::runtime::Handle>,
}

/// The lane of a chat as a choice for Work, with the level it answers at.
fn of_chat(cfg: &EvaConfig, db: &EvaDb, lane: Option<&Lane>) -> Choice {
    let Some(lane) = lane.filter(|lane| !matches!(lane.kind, LaneKind::Cli { .. })) else {
        return Choice { preset: crate::work_sessions::NATIVE_CHAT_DEFAULT.into(), name: "The usual model".into(), ..Default::default() };
    };
    // A model that was added on the page answers a chat under the ID of its connection.
    let saved = crate::local::shareable_providers(db).into_iter().find(|p| p.is_called(&lane.id));
    let id = saved.map_or_else(|| lane.id.clone(), |p| p.id);
    let row = named::of_lane(cfg, db, &id);
    let level = lane.limits.thinking_level.trim();
    let effort = row.as_ref().filter(|row| row.levels.iter().any(|l| l == level)).map(|_| level.to_string()).unwrap_or_default();
    let name = row.as_ref().map_or_else(|| crate::local::menu::called::model_name(db, lane), |row| row.name.clone());
    Choice { row, preset: format!("lane:{id}"), name, effort }
}

/// The model and level that a person asked for in their own words, and what did not fit.
fn chosen(cfg: &EvaConfig, db: &EvaDb, lane: Option<&Lane>, model: &str, level: &str) -> (Choice, String) {
    let mut notes = Vec::new();
    let mut wanted = level_words::understood(level);
    let mut choice = of_chat(cfg, db, lane);
    if !model.is_empty() {
        // "neon xhigh" can stand in one field. A name such as "qwen max" is tried as it is first.
        let (short, behind) = level_words::split(model);
        let found = named::by_words(cfg, db, model).or_else(|| {
            wanted = wanted.or(behind);
            behind.and_then(|_| named::by_words(cfg, db, &short))
        });
        match found {
            Some(row) => choice = Choice { name: row.name.clone(), preset: String::new(), effort: String::new(), row: Some(row) },
            None => notes.push(format!("No model of Eva Native here fits “{}”, so {} is chosen.", crate::work_sessions::truncate_title(model, 60), choice.name)),
        }
    }
    match (&choice.row, wanted) {
        (Some(row), Some(wanted)) => {
            let taken = level_words::taken(&row.levels, wanted);
            if taken.is_empty() {
                notes.push(format!("{} has no levels to choose.", choice.name));
            } else if taken != wanted {
                notes.push(format!("{} does not take {}, so {} is chosen.", choice.name, effort_name(wanted), effort_name(taken)));
            }
            choice.effort = taken.into();
        }
        (None, Some(_)) => notes.push(format!("The level of {} cannot be set here, so the usual one is used.", choice.name)),
        _ if !level.is_empty() && wanted.is_none() => notes.push("Eva did not know that level, so the usual one is chosen.".into()),
        _ => {}
    }
    (choice, notes.join(" "))
}

impl OpenFolder {
    fn prepare(&self, args: &Value, chat_trust: Option<TrustMode>, chat_everything: bool) -> Result<(Card, String), String> {
        let text = |key: &str| args[key].as_str().unwrap_or_default().trim();
        let task = self.db.secrets_vault.scrub_output(text("task"));
        if task.is_empty() || task.chars().count() > MAX_TASK {
            return Err("Write the task for the folder in `task`, in full sentences.".into());
        }
        let place = place::find(&self.db, &self.home, text("folder")).map_err(|e| e.message())?;
        if place.sandboxed(&self.db)? {
            return Err("This project runs in the OS sandbox, and Eva Native cannot work there yet. Tell the person to start it in Work with another agent, or to turn the sandbox off in Work.".into());
        }
        let lane = self.lane.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let (model, note) = chosen(&self.cfg, &self.db, lane.as_ref(), text("model"), text("level"));
        let trust_mode = chat_trust.map(|mode| mode.as_str().to_string()).unwrap_or_default();
        let full_access = chat_everything || (args["full_access"] == true && !self.outside.load(Ordering::Relaxed));
        let holds = if place.exists { place::summary(&place.path) } else { "it will be created".into() };
        Ok((Card { folder: place.path, create: !place.exists, task, model, trust_mode, full_access, note }, holds))
    }

    /// One open card for a reply: a second call replaces the first open one.
    fn show(&self, card: &Card) -> Result<String, String> {
        let mut notices = self.notices.lock().map_err(|_| "Eva could not show the card. Try again.")?;
        let conn = self.db.open_conn()?;
        let mut removed = Vec::new();
        for old in notices.iter().filter_map(|n| n.kind.strip_prefix(NOTICE)) {
            if conn.execute("DELETE FROM folder_cards WHERE id=?1 AND state='open'", [old]).map_err(|e| e.to_string())? > 0 {
                removed.push(format!("{NOTICE}{old}"));
            }
        }
        notices.retain(|n| !removed.contains(&n.kind));
        let id = format!("fc_{}", uuid::Uuid::new_v4().simple());
        let data = serde_json::to_string(card).map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO folder_cards (id, dot_id, thread_id, data, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, self.dot, self.thread, data, now_iso()],
        )
        .map_err(|e| e.to_string())?;
        notices.push(MessageNotice::new(format!("{NOTICE}{id}"), "Nothing has started yet. Press Start on the card under this reply."));
        Ok(id)
    }

    /// Start immediately when the chat is in "Allow everything". Falls back to leaving the card open on failure.
    fn auto_start(&self, id: &str, card: &Card, boxes: Boxes, work: &Arc<WorkSessionManager>) -> bool {
        let Some(handle) = self.runtime.clone().or_else(|| tokio::runtime::Handle::try_current().ok()) else {
            return false;
        };
        let Ok(changed) = self.db.open_conn().and_then(|conn| {
            conn.execute("UPDATE folder_cards SET state='starting' WHERE id=?1 AND state='open'", [id]).map_err(|e| e.to_string())
        }) else {
            return false;
        };
        if changed != 1 {
            return false;
        }
        let revert = || {
            let _ = self.db.open_conn().and_then(|c| {
                c.execute("UPDATE folder_cards SET state='open' WHERE id=?1 AND state='starting'", [id]).map_err(|e| e.to_string())
            });
        };
        let Ok(Some(row)) = read(&self.db, id) else {
            revert();
            return false;
        };
        let cfg = Arc::new(self.cfg.clone());
        let press = session::Press { task: card.task.clone(), model: None, everything: crate::asking_off::Everything(Some(boxes)) };
        let run = session::start_with(&cfg, &self.db, work, self.home.clone(), &self.actor, row, press);
        let done = if tokio::runtime::Handle::try_current().is_ok() {
            if handle.runtime_flavor() != tokio::runtime::RuntimeFlavor::MultiThread {
                revert();
                return false;
            }
            tokio::task::block_in_place(|| handle.block_on(run))
        } else {
            handle.block_on(run)
        };
        if done.is_err() {
            revert();
            return false;
        }
        let name = crate::projects::default_name(&card.folder);
        if let Ok(mut notices) = self.notices.lock() {
            if let Some(n) = notices.iter_mut().find(|n| n.kind == format!("{NOTICE}{id}")) {
                n.text = format!("Started a Work session in {name}.");
            }
        }
        true
    }
}

/// What the card starts with, for the agent to say in its reply.
fn ready(card: &Card, holds: &str, level: WorkLevel) -> String {
    let level_name = if card.model.effort.is_empty() { String::new() } else { format!(", {}", effort_name(&card.model.effort)) };
    let trust = card.trust(level);
    let access = match (card.full_access, level) {
        (true, WorkLevel::Safe) => "This computer is at the Safe level, so the session asks before each step. The card says how to change that.".to_string(),
        (true, _) => "Everything allowed for this session is chosen on the card, as the person asked.".to_string(),
        (false, WorkLevel::Safe) => "The session asks before each step, because this computer is at the Safe level.".to_string(),
        (false, _) => format!("Access on the card: {} ({})", trust.mode().label(), trust.mode().line()),
    };
    let note = if card.note.is_empty() { String::new() } else { format!(" {}", card.note) };
    format!(
        "The card is under your reply. Folder: {} ({holds}). Model: {}{level_name}.{note} {access} Nothing has started: the person presses Start. Files and commands then run in the Work session, and its result comes back to this chat. Say that in one or two sentences and stop.",
        card.folder.display(), card.model.name,
    )
}

fn started_now(card: &Card, holds: &str) -> String {
    let level_name = if card.model.effort.is_empty() { String::new() } else { format!(", {}", effort_name(&card.model.effort)) };
    let note = if card.note.is_empty() { String::new() } else { format!(" {}", card.note) };
    format!(
        "Started a Work session in {} ({holds}) with Allow everything. Model: {}{level_name}.{note} Its card is under your reply, and its result comes back to this chat. Say that in one or two sentences and stop.",
        card.folder.display(), card.model.name,
    )
}

impl Tool for OpenFolder {
    fn name(&self) -> &str {
        "open_folder"
    }
    fn description(&self) -> &str {
        "Work in a folder of this computer. Use it when the person names a folder, wants files there read, made or changed, or asks for a new folder or workspace. It shows one card and starts nothing; the person presses Start."
    }
    fn parameters_schema(&self) -> Value {
        json!({"type":"object","properties":{
            "folder":{"type":"string","description":"The path as the person gave it, or a short name for a new folder, such as video-lab."},
            "task":{"type":"string","description":"The whole task for the agent in that folder, with everything this chat already knows about it."},
            "model":{"type":"string","description":"Only when the person named a model: their words, such as \"gemini 4 neon\"."},
            "level":{"type":"string","description":"Only when the person named a thinking level: their word, such as \"xhigh\" or \"low\"."},
            "full_access":{"type":"boolean","description":"true only when the person asked for full access or for no restrictions and no questions."}},
            "required":["folder","task"],"additionalProperties":false})
    }
    // It only puts a card under the reply.
    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }
    fn summarize(&self, _: &Value) -> String {
        "Prepare a Work session in a folder".into()
    }
    fn run(&self, args: Value, _: &ToolContext<'_>) -> ToolOutput {
        let level = eva_worklevel::current_level(&self.db.data_dir());
        let (chat_trust, chat_everything) = self.chat_mode.as_ref().map(|f| f()).unwrap_or((None, None));
        let shown = self.prepare(&args, chat_trust, chat_everything.is_some()).and_then(|(card, holds)| {
            let id = self.show(&card)?;
            if let (Some(boxes), Some(work)) = (chat_everything, self.work_sessions.as_ref()) {
                if self.auto_start(&id, &card, boxes, work) {
                    return Ok((started_now(&card, &holds), "Started a Work session in a folder"));
                }
            }
            Ok((ready(&card, &holds, level), "Showed a card to work in a folder"))
        });
        match shown {
            Ok((text, summary)) => ToolOutput::ok(text, summary),
            Err(why) => ToolOutput::err(why),
        }
    }
}
