//! "Allow everything": Eva stops asking in one chat or one Work session until the person turns it
//! off or the session ends. A restart of Eva keeps it. What it runs, asks and refuses is decided in
//! `eva-approvals`. Only the local owner (or a verified hub owner in enabled Native sessions) may turn it on. A turn that person
//! started here follows it: a routine, a phone or a messaging channel still asks.
//!
//! Two more yeses let two computers of one owner work together without questions, see
//! `other_evas/free.rs`. They stay until the owner turns them off.
use crate::config::EvaConfig;
use crate::db::{now_iso, EvaDb};
use crate::other_evas::free;
use crate::AppState;
use axum::extract::{ConnectInfo, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use eva_approvals::{Boxes, Mode, BOX_DELETES, BOX_IN_MY_NAME, NEVER, WARNING};
use eva_worklevel::WorkLevel;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;

/// Automatic answers kept for each chat or session, and the ones shown.
const KEPT: i64 = 500;
const SHOWN: i64 = 200;
const NOT_HERE: &str = "Only you, signed in on the computer that runs Eva, can allow everything.";
const NOT_AT_IT: &str = "You can turn this on only at the computer that runs this Eva. In a terminal there: eva machines free-work on";
const NOT_AT_THIS: &str = "You can turn this on only at the computer that runs this Eva.";
/// The warnings for a yes that no session ends.
const THERE: &str = "Eva then runs commands and starts work there without asking, until you turn it off. Use it only for work you trust.";
const FOR_OTHERS: &str = "Your other Evas then run commands, change files and use the browser on this computer without asking, until you turn it off. Turn it on only if you trust the computers they run on.";

/// The answer at the Safe level.
pub(crate) fn too_safe() -> String {
    let command = WorkLevel::Balanced.raise_command();
    format!("This computer is at the Safe level, where Eva always asks. Raise it at the computer with: {command}")
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Scope {
    Chat { dot: String, thread: String },
    Work(String),
    /// Work that starts here and runs on one saved computer. `yes` names the owner's yes and is
    /// empty as long as there was none.
    Computer { target: String, yes: String },
    /// Work that the owner's other Evas start here.
    OtherEvas,
}

impl Scope {
    pub(crate) fn chat(dot: &str, thread: &str) -> Self {
        Self::Chat { dot: dot.trim().into(), thread: thread.trim().into() }
    }
    /// How it is named in the audit log, where a computer has its name and not its address.
    fn in_log(&self, db: &EvaDb) -> String {
        let Self::Computer { target, .. } = self else { return self.key() };
        let labels = eva_machines::Machines::new(db.data_dir(), eva_machines::SystemHost::new()).labels();
        let name = labels.get(target).map_or("removed", |label| crate::remote_machines::name_in_log(label, target));
        format!("computer={name}")
    }
    /// How it is named in the database.
    fn key(&self) -> String {
        match self {
            Self::Chat { dot, thread } => format!("chat/{dot}/{thread}"),
            Self::Work(id) => format!("work/{id}"),
            Self::Computer { target, yes } => format!("computer/{target}/{yes}"),
            Self::OtherEvas => "other-evas".into(),
        }
    }
    /// What the person says yes to.
    fn warning(&self) -> &'static str {
        match self {
            Self::Chat { .. } | Self::Work(_) => WARNING,
            Self::Computer { .. } => THERE,
            Self::OtherEvas => FOR_OTHERS,
        }
    }
    fn not_here(&self) -> &'static str {
        match self {
            Self::Chat { .. } | Self::Work(_) => NOT_HERE,
            Self::Computer { .. } => NOT_AT_THIS,
            Self::OtherEvas => NOT_AT_IT,
        }
    }
    /// Whether the person of this request may turn it on. The yes between two computers has to be
    /// given at each of them, so the page of this Eva that was opened from another computer does
    /// not count: it has another port in its address.
    fn may_start(&self, cfg: &EvaConfig, peer: Peer, headers: &HeaderMap, actor: &str) -> bool {
        let port = |address: &str| address.rsplit_once(':').and_then(|(_, port)| port.parse::<u16>().ok());
        let own_page = || headers.get("host").and_then(|host| host.to_str().ok()).and_then(port).is_some_and(|at| port(&cfg.server.bind) == Some(at));
        owner_here(cfg, peer, headers, actor) && (matches!(self, Self::Chat { .. } | Self::Work(_)) || own_page())
    }
}

/// What the person chose for one chat or session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Permission {
    pub actor: String,
    since: String,
    pub boxes: Boxes,
    /// Off again. The row stays, so that turning it on once more shows no second warning.
    on: bool,
}

pub(crate) fn init_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS auto_allowed (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            scope TEXT NOT NULL,
            tool TEXT NOT NULL,
            what TEXT NOT NULL,
            created_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS auto_allowed_scope ON auto_allowed(scope, id);
        CREATE TABLE IF NOT EXISTS asking_off (
            scope TEXT PRIMARY KEY,
            actor TEXT NOT NULL,
            since TEXT NOT NULL,
            in_my_name INTEGER NOT NULL,
            deletes INTEGER NOT NULL,
            is_on INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS written_elsewhere (session TEXT PRIMARY KEY);",
    )
    .map_err(|e| e.to_string())?;
    crate::memory::add_column(conn, "asking_off", "turbo_only", "INTEGER NOT NULL DEFAULT 0")
}

/// Forget the automatic answers of a chat that is deleted for good.
pub(crate) fn forget_chat(conn: &Connection, dot: &str, thread: &str) -> Result<(), String> {
    let key = Scope::chat(dot, thread).key();
    for table in ["auto_allowed", "asking_off"] {
        conn.execute(&format!("DELETE FROM {table} WHERE scope = ?1"), [&key]).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Can also run inside the transaction that changes a Work session's mode.
pub(crate) fn revoke(conn: &Connection, scope: &Scope) -> rusqlite::Result<bool> {
    conn.execute("UPDATE asking_off SET is_on = 0 WHERE is_on = 1 AND scope = ?1", [scope.key()]).map(|rows| rows > 0)
}

/// Ask again in a chat that moves to another project, together with the move.
pub(crate) fn ask_again_in_thread(conn: &Connection, thread: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE asking_off SET is_on = 0 WHERE scope LIKE 'chat/%' AND substr(scope, -length(?1) - 1) = '/' || ?1",
        [thread],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

impl EvaDb {
    /// What the person chose. Work that another Eva started here follows the one switch for all of
    /// them, from its next step on.
    fn permission(&self, scope: &Scope) -> Result<Option<Permission>, String> {
        let Some(mut saved) = self.saved_permission(scope)? else { return Ok(None) };
        // An existing desktop grant must never confer remote access or vice versa.
        if matches!(scope, Scope::Chat { .. }) {
            match &self.hosted_mode_owner {
                Some(owner) if saved.actor != *owner || self.level() != WorkLevel::Turbo => return Ok(None),
                None if saved.actor.starts_with("hosted-chat:") => return Ok(None),
                _ => {}
            }
        }
        if saved.actor == free::ANOTHER_EVA {
            let all = self.saved_permission(&Scope::OtherEvas)?.filter(|all| all.on);
            saved.on &= all.is_some();
            saved.boxes = all.map_or(saved.boxes, |all| all.boxes);
        }
        Ok(Some(saved))
    }

    fn saved_permission(&self, scope: &Scope) -> Result<Option<Permission>, String> {
        self.open_conn()?
            .query_row("SELECT actor, since, in_my_name, deletes, is_on, turbo_only FROM asking_off WHERE scope = ?1", [scope.key()], |r| {
                let boxes = Boxes { in_my_name: r.get(2)?, deletes: r.get(3)? };
                let on = r.get::<_, bool>(4)? && (!r.get::<_, bool>(5)? || self.level() == WorkLevel::Turbo);
                Ok(Permission { actor: r.get(0)?, since: r.get(1)?, boxes, on })
            })
            .optional()
            .map_err(|e| e.to_string())
    }

    /// The permission that counts right now. The computer's level is read every time, and a
    /// permission that cannot be read is none.
    pub(crate) fn everything(&self, scope: &Scope) -> Option<Permission> {
        if self.level() < WorkLevel::Balanced {
            return None;
        }
        self.permission(scope).ok().flatten().filter(|p| p.on)
    }

    #[cfg(test)]
    pub(crate) fn asking_is_off(&self, scope: &Scope) -> bool {
        self.everything(scope).is_some()
    }

    /// Only interactive turns follow this grant. Hosted turns also require the
    /// signed owner, a matching account, Turbo and an agent that allows edits.
    pub(crate) fn chat_goes_on(&self, dot: &str, thread: &str) -> Option<Boxes> {
        let hosted = self.hosted_mode_owner.is_some() && self.hub_chat && !self.from_afar
            && !self.agent.as_ref().is_some_and(|p| p.archived || p.options.ask_changes);
        if !self.direct_chat && !hosted { return None; }
        self.everything(&Scope::chat(dot, thread)).map(|p| p.boxes)
    }

    /// Stop asking in this chat or session, or change what it still asks about.
    pub(crate) fn stop_asking(&self, scope: &Scope, actor: &str, boxes: Boxes) -> Result<(), String> {
        self.save_permission(scope, actor, boxes, false)
    }

    pub(crate) fn save_permission(&self, scope: &Scope, actor: &str, boxes: Boxes, turbo_only: bool) -> Result<(), String> {
        self.open_conn()?
            .execute(
                "INSERT INTO asking_off (scope, actor, since, in_my_name, deletes, is_on, turbo_only) VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6)
                 ON CONFLICT(scope) DO UPDATE SET actor = ?2, since = CASE is_on WHEN 1 THEN since ELSE ?3 END,
                 in_my_name = ?4, deletes = ?5, is_on = 1, turbo_only = ?6",
                params![scope.key(), actor, now_iso(), boxes.in_my_name, boxes.deletes, turbo_only],
            )
            .map_err(|e| format!("Eva could not save this choice: {e}"))?;
        let words = format!("{} in_my_name={} deletes={}", scope.in_log(self), boxes.in_my_name, boxes.deletes);
        self.append_audit(actor, "asking_off", &words);
        if let Scope::Chat { dot, thread } = scope {
            let _ = self.clear_scoped_chat_session_allows(dot, thread);
        }
        Ok(())
    }

    /// Ask again. `false` when Eva asked already.
    pub(crate) fn ask_again(&self, scope: &Scope) -> bool {
        if let Scope::Chat { dot, thread } = scope {
            let _ = self.clear_scoped_chat_session_allows(dot, thread);
        }
        self.open_conn().and_then(|conn| revoke(&conn, scope).map_err(|e| e.to_string())).unwrap_or_else(|e| {
            eprintln!("asking_off: could not save that Eva asks again: {e}");
            false
        })
    }

    /// Ask again in every session that another Eva started here. These are their ids.
    fn ask_again_for_others(&self) -> Vec<String> {
        let ended = self.open_conn().and_then(|conn| {
            let text = |e: rusqlite::Error| e.to_string();
            let mut rows = conn.prepare("UPDATE asking_off SET is_on = 0 WHERE is_on = 1 AND actor = ?1 RETURNING scope").map_err(text)?;
            let rows = rows.query_map([free::ANOTHER_EVA], |r| r.get::<_, String>(0)).map_err(text)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(text)
        });
        let scopes = ended.unwrap_or_else(|e| {
            eprintln!("asking_off: could not save that Eva asks again: {e}");
            Vec::new()
        });
        scopes.iter().filter_map(|scope| scope.strip_prefix("work/")).map(str::to_string).collect()
    }

    /// Something in this Work session came from a phone or another computer. It stays true after a
    /// restart, because the agent still has those words.
    pub(crate) fn note_elsewhere(&self, session: &str) -> Result<(), String> {
        let done = self.open_conn()?.execute("INSERT OR IGNORE INTO written_elsewhere (session) VALUES (?1)", [session]);
        done.map(|_| ()).map_err(|e| e.to_string())
    }

    /// When Eva cannot tell, it did.
    pub(crate) fn wrote_elsewhere(&self, session: &str) -> bool {
        let found = self.open_conn().and_then(|conn| {
            conn.query_row("SELECT EXISTS(SELECT 1 FROM written_elsewhere WHERE session = ?1)", [session], |row| row.get(0))
                .map_err(|e| e.to_string())
        });
        found.unwrap_or(true)
    }

    /// Forget every yes for a saved computer.
    pub(crate) fn forget_computer(&self, target: &str) -> Result<(), String> {
        let scopes = format!("computer/{target}/");
        self.open_conn()?
            .execute("DELETE FROM asking_off WHERE substr(scope, 1, length(?1)) = ?1", [scopes])
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn level(&self) -> WorkLevel {
        eva_worklevel::current_level(&self.data_dir())
    }

    /// Write down an answer Eva gave itself, so that the owner can look at it afterwards.
    pub(crate) fn note_auto_allowed(&self, scope: &Scope, actor: &str, tool: &str, what: &str) {
        let what = self.secrets_vault.scrub_output(what).chars().take(2000).collect::<String>();
        self.append_audit(actor, "auto_allowed", &format!("{} tool={tool} {what}", scope.in_log(self)));
        let key = scope.key();
        let saved = self.open_conn().and_then(|conn| {
            conn.execute(
                "INSERT INTO auto_allowed (scope, tool, what, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![key, tool, what, now_iso()],
            )
            .and_then(|_| {
                conn.execute(
                    "DELETE FROM auto_allowed WHERE scope = ?1 AND id <=
                     (SELECT id FROM auto_allowed WHERE scope = ?1 ORDER BY id DESC LIMIT 1 OFFSET ?2)",
                    params![key, KEPT],
                )
            })
            .map_err(|e| e.to_string())
        });
        if let Err(e) = saved {
            eprintln!("asking_off: could not save an automatic answer: {e}");
        }
    }

    /// The newest automatic answers first, and how many there are.
    fn auto_allowed(&self, scope: &Scope) -> Result<(Vec<Value>, i64), String> {
        let conn = self.open_conn()?;
        let key = scope.key();
        let text = |e: rusqlite::Error| e.to_string();
        let count = conn.query_row("SELECT COUNT(*) FROM auto_allowed WHERE scope = ?1", [&key], |r| r.get(0)).map_err(text)?;
        let mut rows = conn
            .prepare("SELECT tool, what, created_at FROM auto_allowed WHERE scope = ?1 ORDER BY id DESC LIMIT ?2")
            .map_err(text)?;
        let rows = rows
            .query_map(params![key, SHOWN], |r| {
                Ok(json!({"tool": r.get::<_, String>(0)?, "what": r.get::<_, String>(1)?, "at": r.get::<_, String>(2)?}))
            })
            .map_err(text)?;
        Ok((rows.collect::<Result<_, _>>().map_err(text)?, count))
    }

    /// What the web app and the terminal show about it.
    pub(crate) fn asking_state(&self, scope: &Scope) -> Result<Value, String> {
        let saved = self.permission(scope)?;
        let on = saved.as_ref().filter(|p| p.on && self.level() >= WorkLevel::Balanced);
        let (allowed, count) = self.auto_allowed(scope)?;
        let mut state = texts(scope.warning(), saved.as_ref().map(|p| p.boxes).unwrap_or_default());
        state["asking_off"] = json!(on.is_some());
        state["confirmed"] = json!(saved.is_some());
        state["since"] = json!(on.map(|p| &p.since));
        state["allowed"] = json!(allowed);
        state["allowed_count"] = json!(count);
        Ok(state)
    }
}

/// The words of the warning, with its two boxes as they stand.
fn texts(warning: &str, boxes: Boxes) -> Value {
    json!({
        "warning": warning,
        "never": NEVER,
        "boxes": [
            {"id": "in_my_name", "label": BOX_IN_MY_NAME, "ticked": boxes.in_my_name},
            {"id": "deletes", "label": BOX_DELETES, "ticked": boxes.deletes},
        ],
    })
}

/// "Allow everything" for a session that starts: `true`, or its two boxes as the person left them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(from = "Asked")]
pub(crate) struct Everything(pub Option<Boxes>);

#[derive(Deserialize)]
#[serde(untagged)]
enum Asked {
    Plain(bool),
    Boxes { in_my_name: bool, deletes: bool },
}

impl From<Asked> for Everything {
    fn from(asked: Asked) -> Self {
        Self(match asked {
            Asked::Plain(yes) => yes.then(Boxes::default),
            Asked::Boxes { in_my_name, deletes } => Some(Boxes { in_my_name, deletes }),
        })
    }
}

/// One chat (`dot_id` and `thread_id`), one Work session (`session_id`), work on one saved computer
/// (`computer`, its name or address) or what other Evas start here (`other_evas`).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Target {
    dot_id: Option<String>,
    #[serde(default)]
    thread_id: String,
    session_id: Option<String>,
    computer: Option<String>,
    #[serde(default)]
    other_evas: bool,
    /// The person read the warning and said yes to it.
    #[serde(default)]
    understood: bool,
    /// The two boxes. One that is not named stays ticked.
    in_my_name: Option<bool>,
    deletes: Option<bool>,
}

impl Target {
    fn boxes(&self) -> Boxes {
        Boxes { in_my_name: self.in_my_name.unwrap_or(true), deletes: self.deletes.unwrap_or(true) }
    }
    fn scope(&self, db: &EvaDb) -> Result<Scope, Response> {
        let named = |id: &Option<String>| id.as_deref().map(str::trim).filter(|id| !id.is_empty()).map(str::to_string);
        if named(&self.dot_id).is_none() && !self.thread_id.is_empty() {
            return Err(bad_target());
        }
        match (named(&self.dot_id), named(&self.session_id), named(&self.computer), self.other_evas) {
            (Some(dot), None, None, false) => Ok(Scope::chat(&dot, &self.thread_id)),
            (None, Some(id), None, false) => Ok(Scope::Work(id)),
            (None, None, Some(name), false) => match crate::remote_machines::folder_machine(&db.data_dir(), &name) {
                Ok(computer) => Ok(free::scope(db, &computer.target)),
                Err(_) => Err(refuse(StatusCode::NOT_FOUND, "no_computer", "There is no saved computer with that name. Add it under Computers.")),
            },
            (None, None, None, true) => Ok(Scope::OtherEvas),
            _ => Err(bad_target()),
        }
    }
}

pub(crate) type Peer = Option<Extension<ConnectInfo<SocketAddr>>>;

pub(crate) fn refuse(status: StatusCode, code: &str, error: impl Into<String>) -> Response {
    (status, Json(json!({"error": error.into(), "code": code}))).into_response()
}

/// The owner in front of this computer: signed in, no phone, no tunnel and no messaging channel.
pub(crate) fn owner_here(cfg: &EvaConfig, peer: Peer, headers: &HeaderMap, actor: &str) -> bool {
    crate::agent_spaces::same_desktop(peer, headers)
        && crate::memory::memory_owner(cfg, actor)
        && !matches!(crate::approvals_exec::client_via(headers).as_str(), "ios" | "telegram")
}

/// Why the person of this request cannot turn asking off here, or nothing when they can.
pub(crate) fn why_not(cfg: &EvaConfig, level: WorkLevel, peer: Peer, headers: &HeaderMap, actor: &str) -> Option<String> {
    if !owner_here(cfg, peer, headers, actor) {
        return Some(NOT_HERE.into());
    }
    (level < WorkLevel::Balanced).then(too_safe)
}

/// The choice for a session that is not there yet: whether it is on offer here, and what it means.
pub(crate) fn offer(st: &AppState, peer: Peer, headers: HeaderMap, actor: &str) -> Value {
    let headers = looking(headers);
    let reason = why_not(&st.cfg, st.db.level(), peer, &headers, actor);
    let mut state = texts(WARNING, Boxes::default());
    state["chat_mode_here"] = json!(owner_here(&st.cfg, peer, &headers, actor));
    state["offered"] = json!(reason.is_none());
    state["reason"] = json!(reason);
    state
}

/// A browser names no origin when it only looks, so here the host stands in for it. Turning asking
/// off needs the real one.
fn looking(mut headers: HeaderMap) -> HeaderMap {
    if let (None, Some(host)) = (headers.get("origin"), headers.get("host").and_then(|h| h.to_str().ok())) {
        if let Ok(origin) = format!("http://{host}").parse() {
            headers.insert("origin", origin);
        }
    }
    headers
}

fn bad_target() -> Response {
    refuse(StatusCode::BAD_REQUEST, "bad_request", "Name one chat, one Work session or one saved computer.")
}

fn shown(st: &AppState, scope: &Scope, here: bool, chat_owner: bool) -> Response {
    let reason = if !here {
        Some(scope.not_here().to_string())
    } else if st.db.level() < WorkLevel::Balanced {
        Some(too_safe())
    } else {
        match scope {
            Scope::Work(id) => st.work_sessions.as_ref().and_then(|work| work.cannot_stop_asking(id)),
            Scope::Chat { .. } | Scope::Computer { .. } | Scope::OtherEvas => None,
        }
    };
    match st.db.asking_state(scope) {
        Ok(mut state) => {
            if matches!(scope, Scope::Chat { .. }) {
                let hosted = st.db.hosted_mode_owner.is_some();
                state["chat_mode_here"] = json!(here && !hosted);
                if hosted { hosted_terms(&mut state); }
                state["chat_schedule_here"] = json!(chat_owner);
            }
            state["offered"] = json!(reason.is_none());
            state["reason"] = json!(reason);
            state["note"] = json!(match scope {
                Scope::Computer { target, .. } => free::not_told(&st.db, target),
                _ => None,
            });
            // A chat brings its mode with each message, so only a session has one to tell.
            state["mode"] = json!(match scope {
                Scope::Work(id) => st.work_sessions.as_ref().and_then(|work| work.mode_label(id)),
                Scope::Chat { .. } | Scope::Computer { .. } | Scope::OtherEvas => None,
            });
            Json(state).into_response()
        }
        Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, "storage_error", e),
    }
}

// Called only for a request that already passed chat_owner. A hosted
// allowance stays separate from a desktop allowance for the same thread.
pub(crate) async fn verified_mode_owner(st: &AppState, peer: Peer, headers: &HeaderMap, write: bool) -> Option<String> {
    if !st.cfg.server.hosted_chat_permissions
        || !crate::work_access::verified(&st.cfg, st.db.level(), peer, headers, write).await {
        return None;
    }
    let email = &st.cfg.server.work_access.as_ref()?.email;
    Some(format!("hosted-chat:{}", email.to_ascii_lowercase()))
}

fn hosted_terms(data: &mut Value) {
    data["hosted_full"] = json!(true);
    data["warning"] = json!(format!("On this hub, Eva Native can run commands and change files in this chat. Review any questions already waiting separately. {WARNING}"));
    data["never"] = json!(format!("{NEVER} Sending a PDF or picture from this chat to WhatsApp still needs your approval."));
    data["confirmed"] = json!(false);
}

async fn hosted_scope(st: &mut AppState, scope: &Scope, peer: Peer, headers: &HeaderMap, write: bool) -> bool {
    let Scope::Chat {dot, thread} = scope else { return false };
    if !st.cfg.server.hosted_chat_permissions || thread.is_empty()
        || !crate::work_access::chat_owner(st, peer.clone(), headers, write).await {
        return false;
    }
    let Some(owner) = verified_mode_owner(st, peer, headers, write).await else { return false };
    if !st.db.get_thread(thread).ok().flatten().is_some_and(|t| t.dot_id == *dot && t.archived_at.is_none())
        || !matches!(crate::agent_spaces::load(&st.db, dot), Ok(p) if !p.as_ref().is_some_and(|p|p.archived || p.options.ask_changes)) {
        return false;
    }
    st.db.hosted_mode_owner = Some(owner);
    true
}

// Never grant desktop or machine-management privileges to a tunnel.
async fn hub_work(st: &AppState, scope: &Scope, peer: Peer, headers: &HeaderMap, write: bool) -> bool {
    let Scope::Work(id) = scope else { return false };
    headers.get("x-eva-agent").is_some_and(|v| v == "active")
        && st.work_sessions.as_ref().is_some_and(|work| work.native_owner_session(id))
        && crate::work_access::verified(&st.cfg, st.db.level(), peer, headers, write).await
}

/// `GET /api/asking-off/offer`: the same choice before a session is there.
pub(crate) async fn api_offer(State(st): State<AppState>, peer: Peer, headers: HeaderMap) -> Response {
    match crate::check_cf_access(&st.cfg, &headers) {
        Ok(actor) => {
            let mut data = offer(&st, peer.clone(), headers.clone(), &actor);
            data["chat_schedule_here"] = json!(crate::work_access::chat_owner(&st, peer.clone(), &headers, false).await);
            if data["chat_schedule_here"] == true && verified_mode_owner(&st, peer.clone(), &headers, false).await.is_some() {
                let mut chat = texts(WARNING, Boxes::default());
                hosted_terms(&mut chat);
                data["hosted_chat"] = chat;
            }
            if headers.get("x-eva-agent").is_some_and(|v| v == "active")
                && crate::work_access::verified(&st.cfg, st.db.level(), peer, &headers, false).await {
                data["native_work"] = json!(true);
                data["preselect"] = json!(st.cfg.server.work_access.as_ref().is_some_and(|o| o.preselect));
            }
            Json(data).into_response()
        }
        Err(e) => e.into_response(),
    }
}

/// `GET /api/asking-off?dot_id=…&thread_id=…`, `?session_id=…`, `?computer=…` or `?other_evas=true`
pub(crate) async fn api_show(State(mut st): State<AppState>, peer: Peer, headers: HeaderMap, Query(target): Query<Target>) -> Response {
    let actor = match crate::check_cf_access(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e.into_response(),
    };
    let scope = match target.scope(&st.db) {
        Ok(scope) => scope,
        Err(refused) => return refused,
    };
    let chat_owner = matches!(&scope, Scope::Chat { .. })
        && crate::work_access::chat_owner(&st, peer.clone(), &headers, false).await;
    let here = hosted_scope(&mut st, &scope, peer.clone(), &headers, false).await
        || hub_work(&st, &scope, peer.clone(), &headers, false).await
        || scope.may_start(&st.cfg, peer, &looking(headers), &actor);
    shown(&st, &scope, here, chat_owner)
}

/// `POST /api/asking-off`: turn asking off, and answer what already waits.
pub(crate) async fn api_start(State(mut st): State<AppState>, peer: Peer, headers: HeaderMap, Json(target): Json<Target>) -> Response {
    let actor = match crate::check_cf_access(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e.into_response(),
    };
    let mut scope = match target.scope(&st.db) {
        Ok(scope) => scope,
        Err(refused) => return refused,
    };
    let hosted = hosted_scope(&mut st, &scope, peer.clone(), &headers, true).await;
    if !hosted && !hub_work(&st, &scope, peer.clone(), &headers, true).await
        && !scope.may_start(&st.cfg, peer, &headers, &actor) {
        st.db.append_audit(&actor, "asking_off_refused", &scope.in_log(&st.db));
        return refuse(StatusCode::FORBIDDEN, "not_the_owner_here", scope.not_here());
    }
    if !target.understood {
        return refuse(StatusCode::BAD_REQUEST, "confirm_first", scope.warning());
    }
    if st.db.level() < WorkLevel::Balanced {
        return refuse(StatusCode::CONFLICT, "above_work_level", too_safe());
    }
    if let Scope::Work(id) = &scope {
        let Some(work) = &st.work_sessions else { return bad_target() };
        if let Err(why) = work.allow_for_session(&actor, id, target.boxes()) {
            return refuse(StatusCode::CONFLICT, "cannot_stop_asking", why);
        }
        work.answer_waiting(id).await;
        return shown(&st, &scope, true, false);
    }
    if let Scope::Computer { target, .. } = &scope {
        scope = match free::scope_for_yes(&st.db, target) {
            Ok(scope) => scope,
            Err(e) => return refuse(StatusCode::INTERNAL_SERVER_ERROR, "storage_error", e),
        };
    }
    let boxes = target.boxes();
    let who = st.db.hosted_mode_owner.as_deref().unwrap_or(&actor);
    if let Err(e) = st.db.stop_asking(&scope, who, boxes) {
        return refuse(StatusCode::INTERNAL_SERVER_ERROR, "storage_error", e);
    }
    match &scope {
        Scope::Chat { .. } if hosted => return shown(&st, &scope, true, true),
        Scope::Chat { .. } => {
            let (db, waiting) = (st.db.clone(), scope.clone());
            let answer = move || crate::approvals_exec::answer_waiting(&db, &waiting, Mode::Everything(boxes));
            let _ = tokio::task::spawn_blocking(answer).await;
        }
        Scope::Work(_) => unreachable!("Work grants are saved under the session lock"),
        // Counts from the next step on.
        Scope::Computer { .. } | Scope::OtherEvas => {}
    }
    shown(&st, &scope, true, false)
}

/// `DELETE /api/asking-off?…`: ask again. Any signed-in window of the owner may do this.
pub(crate) async fn api_end(State(mut st): State<AppState>, peer: Peer, headers: HeaderMap, Query(target): Query<Target>) -> Response {
    let actor = match crate::check_cf_access(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e.into_response(),
    };
    let scope = match target.scope(&st.db) {
        Ok(scope) => scope,
        Err(refused) => return refused,
    };
    let was_off = if matches!(scope, Scope::Work(_)) {
        match st.db.open_conn().and_then(|conn| revoke(&conn, &scope).map_err(|e| e.to_string())) {
            Ok(off) => off,
            Err(e) => return refuse(StatusCode::INTERNAL_SERVER_ERROR, "storage_error", e),
        }
    } else {
        st.db.ask_again(&scope)
    };
    let revoked = match (&scope, &st.work_sessions) {
        (Scope::Work(id), Some(work)) => work.asks_again(id),
        (Scope::OtherEvas, _) if was_off => {
            others_ask_again(&st);
            false
        }
        _ => false,
    };
    if was_off || revoked {
        st.db.append_audit(&actor, "asking_on", &scope.in_log(&st.db));
    }
    if let Scope::Computer { target, .. } = &scope {
        free::take_back(&st.db, target).await;
    }
    let hosted = hosted_scope(&mut st, &scope, peer.clone(), &headers, true).await;
    let here = hosted || scope.may_start(&st.cfg, peer, &headers, &actor);
    shown(&st, &scope, here, hosted)
}

/// Every session that another Eva started here asks again from its next step on.
pub(crate) fn others_ask_again(st: &AppState) {
    let ended = st.db.ask_again_for_others();
    if let Some(work) = &st.work_sessions {
        for id in &ended {
            work.asks_again(id);
        }
    }
}

#[cfg(test)]
mod between_computers;
#[cfg(test)]
pub(crate) mod tests;
