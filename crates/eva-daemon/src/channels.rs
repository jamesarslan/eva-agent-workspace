//! Optional private messengers. Incoming text gets a separate, read-only chat.
//! Credentials are never shared with an agent. The public webhook lives on a
//! separate loopback listener with a single path, not in the Eva dashboard.
mod api;
mod conversation;
mod existing;
mod photo;
mod phone_notes;
mod visual;
use photo::Photo;
pub(crate) use visual::PhoneTurn;
mod text;
mod transport;
pub(crate) use text::text_turn;
mod whatsapp;
#[cfg(unix)]
pub(crate) mod linked;

#[cfg(test)]
mod tests;

use crate::{db::EvaDb, AppState};
use axum::{routing::get, Router};
use chrono::Utc;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, MutexGuard,
};
use tokio::sync::watch;
use uuid::Uuid;

const NO_STORAGE: &str = "Could not open messaging data. Check Eva’s data folder.";
const NO_VAULT: &str = "Could not open the saved connection. Check the vault on this computer.";
const PAIR_SECONDS: i64 = 600;
const CAPACITY: usize = 8;
type Result<T> = std::result::Result<T, &'static str>;

pub(crate) fn init_schema(c: &Connection) -> std::result::Result<(), String> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS messaging_links(
            id TEXT PRIMARY KEY, destination TEXT NOT NULL UNIQUE, settings TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS messaging_chats(
            link TEXT NOT NULL, number INTEGER NOT NULL, thread TEXT NOT NULL UNIQUE,
            agent TEXT NOT NULL, project TEXT NOT NULL, selected INTEGER NOT NULL,
            last_phone_message INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(link, number)
        );
        CREATE UNIQUE INDEX IF NOT EXISTS one_selected_chat ON messaging_chats(link)
            WHERE selected=1;
        -- Disconnecting a messenger removes its routing records, not its
        -- history. Keep only the thread ID so a guest's words cannot later
        -- become the owner's memories. Include chats paired before upgrade.
        CREATE TABLE IF NOT EXISTS messaging_threads(thread TEXT PRIMARY KEY NOT NULL);
        INSERT OR IGNORE INTO messaging_threads SELECT thread FROM messaging_chats;
        CREATE TRIGGER IF NOT EXISTS messaging_origin AFTER INSERT ON messaging_chats BEGIN
            INSERT OR IGNORE INTO messaging_threads(thread) VALUES(NEW.thread);
        END;
        CREATE TRIGGER IF NOT EXISTS messaging_forget AFTER DELETE ON threads BEGIN
            DELETE FROM messaging_threads WHERE thread=OLD.id;
        END;
        CREATE TABLE IF NOT EXISTS phone_notes(
            link TEXT NOT NULL, number INTEGER NOT NULL, note TEXT NOT NULL,
            PRIMARY KEY(link, number)
        );
        CREATE TABLE IF NOT EXISTS messaging_receipts(
            link TEXT NOT NULL, event TEXT NOT NULL, received INTEGER NOT NULL,
            PRIMARY KEY(link, event)
        );
        CREATE INDEX IF NOT EXISTS receipt_age ON messaging_receipts(received);",
    )
    .map_err(|e| e.to_string())?;
    if !c.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('messaging_chats') WHERE name='last_phone_message')", [], |r|r.get::<_,bool>(0)).map_err(|e|e.to_string())? {
        c.execute("ALTER TABLE messaging_chats ADD COLUMN last_phone_message INTEGER NOT NULL DEFAULT 0", [])
             .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Telegram,
    Whatsapp,
}

impl Kind {
    fn title(self) -> &'static str {
        match self {
            Self::Telegram => "Telegram",
            Self::Whatsapp => "WhatsApp",
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Link {
    id: String,
    kind: Kind,
    label: String,
    remote_id: String,
    bot_name: String,
    project_ids: Vec<String>,
    /// Optional counts for the selected project. Older connections stay private.
    #[serde(default)]
    show_progress: bool,
    // In-flight replies live only in this process. Removing and re-adding a
    // folder must invalidate messages queued under its previous permissions.
    #[serde(skip)]
    scope_revision: u64,
    created: i64,
    peer: String,
    #[serde(default)]
    existing: bool,
}

impl Link {
    fn vault_slot(&self) -> String {
        format!("messaging:{}", self.id)
    }
    fn destination(&self) -> String {
        format!("{}:{}", self.kind.title(), self.remote_id)
    }
    fn enabled(&self) -> bool {
        !self.peer.is_empty()
    }

    fn key(&self, db: &EvaDb) -> Result<Keys> {
        if self.existing {
            return Ok(Keys::default());
        }
        let v = crate::local::connection_vault(db);
        let s = v
            .get(eva_plugins::VAULT_SERVICE, &self.vault_slot())
            .map_err(|_| NO_VAULT)?
            .ok_or(NO_VAULT)?;
        serde_json::from_str(&s).map_err(|_| NO_VAULT)
    }

    fn save_new(&self, db: &EvaDb, keys: &Keys) -> Result<()> {
        let c = db.open_conn().map_err(|_| NO_STORAGE)?;
        let data = serde_json::to_string(self).map_err(|_| NO_STORAGE)?;
        let v = crate::local::connection_vault(db);
        let slot = self.vault_slot();
        if !self.existing {
            let k = serde_json::to_string(keys).map_err(|_| NO_VAULT)?;
            v.put(eva_plugins::VAULT_SERVICE, &slot, &k)
                .map_err(|_| NO_VAULT)?;
        }
        if c.execute(
            "INSERT INTO messaging_links(id,destination,settings) VALUES(?1,?2,?3)",
            params![self.id, self.destination(), data],
        )
        .is_err()
        {
            if !self.existing {
                let _ = v.delete(eva_plugins::VAULT_SERVICE, &slot);
            }
            return Err("The connection could not be saved. Check it is not already linked.");
        }
        Ok(())
    }

    fn confirm(&mut self, db: &EvaDb, peer: &str) -> Result<()> {
        let mut next = self.clone();
        next.peer = peer.to_string();
        next.created = Utc::now().timestamp();
        self.replace(db, next)
    }

    fn replace(&mut self, db: &EvaDb, mut next: Link) -> Result<()> {
        next.scope_revision = self.scope_revision.wrapping_add(1);
        let json = serde_json::to_string(&next).map_err(|_| NO_STORAGE)?;
        let n = db
            .open_conn()
            .map_err(|_| NO_STORAGE)?
            .execute(
                "UPDATE messaging_links SET settings=?2 WHERE id=?1",
                params![self.id, json],
            )
            .map_err(|_| NO_STORAGE)?;
        if n != 1 {
            return Err(NO_STORAGE);
        }
        *self = next;
        Ok(())
    }

    fn remove(&self, db: &EvaDb) -> Result<()> {
        let mut c = db.open_conn().map_err(|_| NO_STORAGE)?;
        let tx = c.transaction().map_err(|_| NO_STORAGE)?;
        for sql in [
            "DELETE FROM messaging_links WHERE id=?1",
            "DELETE FROM messaging_chats WHERE link=?1",
            "DELETE FROM messaging_receipts WHERE link=?1",
        ] {
            tx.execute(sql, [&self.id]).map_err(|_| NO_STORAGE)?;
        }
        if !self.existing {
            crate::local::connection_vault(db)
                .delete(eva_plugins::VAULT_SERVICE, &self.vault_slot())
                .map_err(|_| NO_VAULT)?;
        }
        tx.commit().map_err(|_| NO_STORAGE)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Keys {
    token: String,
    #[serde(default)]
    app_secret: String,
    #[serde(default)]
    verify_token: String,
}

struct Pairing {
    code: String,
    candidate: String,
}

struct Live {
    link: Link,
    pair: Option<Pairing>,
    offline: bool,
    send_failed: bool,
    waiting: bool,
    verified: bool,
    active: Option<eva_harness::Cancel>,
}
struct Session {
    live: Mutex<Live>,
    closed: watch::Sender<bool>,
    keys: std::sync::OnceLock<Arc<Keys>>,
    serial: tokio::sync::Mutex<()>,
    // WhatsApp's webhook must not wait on a network call to send its response.
    command_replies: std::sync::OnceLock<tokio::sync::mpsc::Sender<(Hub, Link, String)>>,
}
impl Session {
    fn new(link: Link, fresh: bool) -> Arc<Self> {
        let (closed, _) = watch::channel(false);
        let pair = (!link.enabled() && fresh).then(|| Pairing {
            code: Uuid::new_v4().simple().to_string(),
            candidate: String::new(),
        });
        let waiting = link.kind == Kind::Whatsapp;
        Arc::new(Self {
            live: Mutex::new(Live {
                link,
                pair,
                offline: false,
                send_failed: false,
                waiting,
                verified: false,
                active: None,
            }),
            keys: Default::default(),
            closed,
            serial: tokio::sync::Mutex::new(()),
            command_replies: Default::default(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(|p| p.into_inner())
    }
    fn closed(&self) -> bool {
        *self.closed.borrow()
    }
    fn stop(&self) -> bool {
        if let Some(task) = &self.lock().active {
            task.stop_by_person();
            return true;
        }
        false
    }
    fn close(&self) {
        self.closed.send_replace(true);
        if let Some(task) = &self.lock().active {
            task.stop();
        }
    }
}

impl Live {
    fn expired(&self) -> bool {
        !self.link.enabled()
            && (self.pair.is_none() || Utc::now().timestamp() >= self.link.created + PAIR_SECONDS)
    }
}

fn saved_links(db: &EvaDb) -> Result<Vec<Link>> {
    let c = db.open_conn().map_err(|_| NO_STORAGE)?;
    let mut q = c
        .prepare("SELECT settings FROM messaging_links ORDER BY id")
        .map_err(|_| NO_STORAGE)?;
    let rows = q
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|_| NO_STORAGE)?;
    let mut links = Vec::new();
    for row in rows {
        let link: Link =
            serde_json::from_str(&row.map_err(|_| NO_STORAGE)?).map_err(|_| NO_STORAGE)?;
        if Uuid::parse_str(&link.id).is_err() || links.len() >= CAPACITY {
            return Err(NO_STORAGE);
        }
        links.push(link);
    }
    Ok(links)
}

/// The Telegram chat that was confirmed first with a bot of its own.
fn phone_link(db: &EvaDb) -> Option<Link> {
    let own = |l: &Link| l.kind == Kind::Telegram && l.enabled() && !l.existing;
    saved_links(db).ok()?.into_iter().filter(own).min_by_key(|l| l.created)
}

pub(crate) fn has_phone_chat(db: &EvaDb) -> bool {
    phone_link(db).is_some()
}

/// The bot and the chat of that link, to send something that nobody asked for in the chat.
pub(crate) fn phone_chat(db: &EvaDb) -> Option<(crate::telegram::Tg, i64)> {
    let link = phone_link(db)?;
    Some((transport::Official::default().bot(&link.key(db).ok()?), link.peer.parse().ok()?))
}

#[derive(Clone)]
pub(crate) struct Hub {
    pub(crate) batches: crate::factories_api::Batches,
    existing_id: Option<String>,
    st: AppState,
    sessions: Arc<Mutex<BTreeMap<String, Arc<Session>>>>,
    clients: Arc<dyn transport::Clients>,
    edit: Arc<tokio::sync::Mutex<()>>,
    listener: Arc<Mutex<Option<watch::Sender<bool>>>>,
    port: u16,
    failed: Arc<AtomicBool>,
    linked: Arc<Mutex<Option<&'static str>>>,
}

impl Hub {
    fn new(st: AppState, clients: Arc<dyn transport::Clients>, port: u16) -> Self {
        Self {
            st,
            batches: Default::default(),
            existing_id: None,
            sessions: Default::default(),
            clients,
            edit: Default::default(),
            listener: Default::default(),
            port,
            failed: Default::default(),
            linked: Default::default(),
        }
    }

    fn links(&self) -> MutexGuard<'_, BTreeMap<String, Arc<Session>>> {
        self.sessions.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn legacy(&self) -> bool {
        self.st.cfg.telegram.enabled
    }

    fn start(&self, session: Arc<Session>, keys: Keys) {
        let link = session.lock().link.clone();
        let keys = Arc::new(keys);
        if session.keys.set(keys.clone()).is_err() {
            return;
        }
        if link.existing {
            session.lock().offline = !self.matches_existing(&link);
        } else if link.kind == Kind::Telegram {
            if self.legacy() || session.lock().expired() {
                session.lock().offline = true;
            } else {
                transport::poll(self.clone(), session, keys);
            }
        }
    }

    fn read(&self) -> Result<Vec<Link>> {
        saved_links(&self.st.db)
    }

    fn restore(&self) -> Result<()> {
        let mut wa = false;
        for link in self.read()? {
            wa |= link.kind == Kind::Whatsapp;
            let session = Session::new(link.clone(), false);
            self.links().insert(link.id.clone(), session.clone());
            match link.key(&self.st.db) {
                Ok(key) => self.start(session, key),
                Err(_) => session.lock().offline = true,
            }
        }
        if wa {
            let hub = self.clone();
            tokio::spawn(async move {
                let _guard = hub.edit.lock().await;
                if hub.has_whatsapp() {
                    let _ = hub.ensure_listener().await;
                }
            });
        }
        Ok(())
    }

    fn has_whatsapp(&self) -> bool {
        self.links()
            .values()
            .any(|session| session.lock().link.kind == Kind::Whatsapp)
    }
    fn can_connect(&self) -> bool {
        !self.failed.load(Ordering::Acquire)
            && crate::normalize_bearer(self.st.api_bearer.as_deref()).is_some()
    }
    // Only on the user-owned Unix socket, behind the same process check
    // as phone pairing. Do not mount these handlers on the network router.
    pub(crate) fn computer_router(self) -> Router<AppState> {
        Router::new()
            .route("/api/local/channels", get(api::computer_status).post(api::computer_change))
            .layer(axum::extract::DefaultBodyLimit::max(16 * 1024))
            .with_state(self)
    }
    pub(crate) fn router(self) -> Router<AppState> {
        Router::new()
            .route("/api/local/channels", get(api::status).post(api::change))
            .layer(axum::extract::DefaultBodyLimit::max(16 * 1024))
            .with_state(self)
    }
}

impl Hub {
    pub(crate) fn for_routes(st: AppState) -> Self {
        Self::new(st, Arc::new(transport::Official::default()), 4312)
    }

    pub(crate) fn start_host(st: AppState) -> Self {
        let mut hub = Self::for_routes(st);
        if hub.legacy() {
            hub.existing_id = crate::telegram::Tg::from_config(&hub.st.cfg)
                .and_then(|tg| tg.bot_number().map(str::to_owned));
        }
        if hub.can_connect() && hub.restore().is_err() {
            hub.failed.store(true, Ordering::Release);
        }
        #[cfg(unix)]
        if hub.can_connect() {
            linked::start(&hub);
        }
        hub
    }
}
