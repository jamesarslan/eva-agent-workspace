//! What is kept for the model menu: the last list of each account, and what the owner switched on
//! or off, starred or added. It is on the server, so every window and the phone show the same menu.
use super::super::shared::conflict;
use super::lists::Listed;
use eva_local::LocalError;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;

pub(crate) fn init(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS model_lists (
            account TEXT PRIMARY KEY, models TEXT NOT NULL, listed_at INTEGER NOT NULL, problem TEXT NOT NULL
        );
        -- `model` is empty for the switch of a whole account. `shown` is NULL without a choice.
        CREATE TABLE IF NOT EXISTS model_marks (
            account TEXT NOT NULL, model TEXT NOT NULL, shown INTEGER,
            favourite INTEGER NOT NULL DEFAULT 0, custom INTEGER NOT NULL DEFAULT 0,
            effort TEXT NOT NULL DEFAULT '',
            PRIMARY KEY (account, model)
        );
        -- Accounts that did not answer when they were last asked.
        CREATE TABLE IF NOT EXISTS model_health (
            account TEXT PRIMARY KEY, problem TEXT NOT NULL, fix TEXT NOT NULL, checked_at INTEGER NOT NULL
        );",
    )
    .map_err(|e| e.to_string())
}

#[derive(Clone, Debug, Default)]
pub(super) struct SavedList {
    pub(super) models: Vec<Listed>,
    /// When the provider last answered. Zero when it never did.
    pub(super) listed_at: i64,
    pub(super) problem: String,
}

pub(super) fn lists(conn: &Connection) -> Result<HashMap<String, SavedList>, LocalError> {
    let mut stmt = conn.prepare("SELECT account, models, listed_at, problem FROM model_lists").map_err(conflict)?;
    let rows = stmt
        .query_map([], |r| {
            let models: String = r.get(1)?;
            Ok((r.get(0)?, SavedList {
                models: serde_json::from_str(&models).unwrap_or_default(),
                listed_at: r.get(2)?,
                problem: r.get(3)?,
            }))
        })
        .map_err(conflict)?;
    rows.collect::<Result<_, _>>().map_err(conflict)
}

/// Keep a new list. After a problem the last good list stays, with the reason beside it.
pub(super) fn save_list(
    conn: &Connection, account: &str, answer: Result<&[Listed], &str>, now: i64,
) -> Result<(), LocalError> {
    match answer {
        Ok(models) => {
            let models = serde_json::to_string(models).map_err(|e| LocalError::Conflict(e.to_string()))?;
            conn.execute(
                "INSERT INTO model_lists(account, models, listed_at, problem) VALUES (?1, ?2, ?3, '')
                 ON CONFLICT(account) DO UPDATE SET models=excluded.models, listed_at=excluded.listed_at, problem=''",
                params![account, models, now],
            )
            // The service is there. Whether it takes the key shows with the next message.
            .and_then(|_| conn.execute("DELETE FROM model_health WHERE account=?1 AND fix=''", [account]))
        }
        Err(problem) => conn.execute(
            "INSERT INTO model_lists(account, models, listed_at, problem) VALUES (?1, '[]', 0, ?2)
             ON CONFLICT(account) DO UPDATE SET problem=excluded.problem",
            params![account, problem],
        ),
    }
    .map(|_| ())
    .map_err(conflict)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Mark {
    pub(super) shown: Option<bool>,
    pub(super) favourite: bool,
    pub(super) custom: bool,
    /// The level the person last chose for this model.
    pub(super) effort: String,
}

/// The marks of one account, by model. The empty model is the account itself.
pub(super) type Marks = HashMap<String, Mark>;

pub(super) fn marks(conn: &Connection) -> Result<HashMap<String, Marks>, LocalError> {
    let mut stmt = conn
        .prepare("SELECT account, model, shown, favourite, custom, effort FROM model_marks ORDER BY rowid")
        .map_err(conflict)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?,
                Mark { shown: r.get(2)?, favourite: r.get(3)?, custom: r.get(4)?, effort: r.get(5)? }))
        })
        .map_err(conflict)?;
    let mut all: HashMap<String, Marks> = HashMap::new();
    for row in rows {
        let (account, model, mark) = row.map_err(conflict)?;
        all.entry(account).or_default().insert(model, mark);
    }
    Ok(all)
}

/// Switch single models, or the whole account when `models` is empty.
pub(super) fn show(conn: &mut Connection, account: &str, models: &[String], on: bool) -> Result<(), LocalError> {
    let tx = conn.transaction().map_err(conflict)?;
    if models.is_empty() {
        tx.execute("UPDATE model_marks SET shown=NULL WHERE account=?1", [account]).map_err(conflict)?;
    }
    let whole = [String::new()];
    for model in if models.is_empty() { &whole[..] } else { models } {
        tx.execute(
            "INSERT INTO model_marks(account, model, shown) VALUES (?1, ?2, ?3)
             ON CONFLICT(account, model) DO UPDATE SET shown=excluded.shown",
            params![account, model, on],
        )
        .map_err(conflict)?;
    }
    tx.commit().map_err(conflict)
}

pub(super) fn star(conn: &Connection, account: &str, model: &str, on: bool) -> Result<(), LocalError> {
    conn.execute(
        "INSERT INTO model_marks(account, model, favourite) VALUES (?1, ?2, ?3)
         ON CONFLICT(account, model) DO UPDATE SET favourite=excluded.favourite",
        params![account, model, on],
    )
    .map(|_| ())
    .map_err(conflict)
}

/// Remember the level of a model for the next time. Empty is the model's own default.
pub(super) fn level(conn: &Connection, account: &str, model: &str, effort: &str) -> Result<(), LocalError> {
    conn.execute(
        "INSERT INTO model_marks(account, model, effort) VALUES (?1, ?2, ?3)
         ON CONFLICT(account, model) DO UPDATE SET effort=excluded.effort",
        params![account, model, effort],
    )
    .map(|_| ())
    .map_err(conflict)
}

pub(super) fn add_custom(conn: &Connection, account: &str, model: &str) -> Result<(), LocalError> {
    conn.execute(
        "INSERT INTO model_marks(account, model, shown, custom) VALUES (?1, ?2, 1, 1)
         ON CONFLICT(account, model) DO UPDATE SET shown=1, custom=1",
        params![account, model],
    )
    .map(|_| ())
    .map_err(conflict)
}

/// Take a model that the person typed in out of the menu again.
pub(super) fn drop_custom(conn: &Connection, account: &str, model: &str) -> Result<bool, LocalError> {
    conn.execute("DELETE FROM model_marks WHERE account=?1 AND model=?2 AND custom=1", params![account, model])
        .map(|n| n > 0)
        .map_err(conflict)
}

/// Forget everything about an account that was removed.
pub(crate) fn forget(conn: &Connection, account: &str) -> Result<(), LocalError> {
    for table in ["model_lists", "model_marks"] {
        conn.execute(&format!("DELETE FROM {table} WHERE account=?1"), [account]).map_err(conflict)?;
    }
    Ok(())
}

const DEFAULTS: &str = "model_menu.defaults";

/// A model that was chosen as a default, as a route that Chat and Work can use at once.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct Pick {
    pub(crate) account: String,
    pub(crate) model: String,
    pub(crate) effort: String,
    pub(crate) route: super::Route,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct Defaults {
    pub(crate) chat: Option<Pick>,
    pub(crate) work: Option<Pick>,
}

pub(crate) fn defaults(conn: &Connection) -> Defaults {
    conn.query_row("SELECT value FROM settings WHERE key=?1", [DEFAULTS], |r| r.get::<_, String>(0))
        .optional()
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

/// A later choice for new Work sessions replaces the one from the menu. With `program` it was made
/// for that program only.
pub(crate) fn release_work(conn: &Connection, program: Option<&str>, actor: &str) -> Result<(), LocalError> {
    let saved = defaults(conn);
    match &saved.work {
        Some(work) if program.is_none_or(|p| p == work.route.work.harness) => save_defaults(conn, &Defaults { work: None, ..saved }, actor),
        _ => Ok(()),
    }
}

pub(super) fn save_defaults(conn: &Connection, value: &Defaults, actor: &str) -> Result<(), LocalError> {
    super::super::shared::write_setting(conn, DEFAULTS, value, actor)
}
