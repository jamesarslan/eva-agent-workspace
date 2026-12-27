//! This computer as one of the owner's computers: what another Eva asks of it, and what an agent
//! here means when it says `here`. The tool of an agent has only the database, and its runtime ends
//! with it. So the sessions and the runtime of the daemon are kept where the tool finds them.
use super::answer::{envelope, look, work, ACTOR};
use super::*;
use crate::config::EvaConfig;
use crate::projects::Home;
use crate::work_sessions::{LiveWorkSession, WorkSession, WorkSessionError, WorkSessionManager};
use eva_approvals::Boxes;
use eva_machines::other_eva::look::{Found, Look};
use eva_machines::other_eva::work::{Done, Work, No as NoWork};
use std::sync::{OnceLock, Weak};
use tokio::runtime::Handle;
use tokio::sync::Notify;

#[cfg(test)]
mod tests;

const MOST_DOUBTS: usize = 100;

/// What work on this computer needs.
#[derive(Clone)]
pub(crate) struct Here {
    pub cfg: Arc<EvaConfig>,
    pub db: EvaDb,
    pub sessions: Arc<WorkSessionManager>,
    /// The folder under which a session may work.
    pub home: Home,
    /// The owner said yes to free work at the computer that asks, too.
    freely: bool,
    /// Whoever asks can show a step in the length of today. A yes counts only for what they saw.
    pub(super) whole: bool,
    /// What a chat needs. Only another Eva works with the chats of this one.
    pub(super) st: Option<Arc<AppState>>,
}

impl Here {
    pub(super) fn of(st: &AppState, freely: bool) -> Option<Self> {
        Some(Self { freely, st: Some(Arc::new(st.clone())), ..Self::new(&st.cfg, &st.db, Arc::clone(st.work_sessions.as_ref()?)) })
    }

    fn new(cfg: &Arc<EvaConfig>, db: &EvaDb, sessions: Arc<WorkSessionManager>) -> Self {
        let home = db.computers.here.home();
        Self { cfg: Arc::clone(cfg), db: db.clone(), sessions, home, freely: false, whole: true, st: None }
    }

    pub(super) fn shown(self, whole: bool) -> Self {
        Self { whole, ..self }
    }

    /// What the owner allowed their other Evas here. It counts for nobody else, and only with the
    /// yes at the other computer.
    pub(super) fn free_for(&self, actor: &str) -> Option<Boxes> {
        free::here(&self.db).filter(|_| self.freely && actor == ACTOR)
    }

    pub(super) fn turns(&self) -> &work::Turns {
        &self.db.computers.here.0.turns
    }

    pub(super) fn runs(&self) -> &work::Runs {
        &self.db.computers.here.0.runs
    }

    /// Do it, and write down what can change something. `actor` is who asked for it.
    pub(super) async fn work(self, actor: String, ask: Work) -> Result<Done, NoWork> {
        let what = ask.changes().then(|| verbs::log_words(&ask));
        let done = work::answer(&self, &actor, ask).await.map(Done::fit);
        if let Some(what) = what {
            self.db.append_audit(&actor, "other_eva_work", &format!("{what} {}", outcome(&envelope(&done))));
        }
        done
    }
}

/// The part of the daemon that does the work. The sessions hold the database and the database holds
/// this, so they are not kept alive from here.
struct Daemon {
    cfg: Arc<EvaConfig>,
    sessions: Weak<WorkSessionManager>,
    runtime: Handle,
}

#[derive(Clone, Default)]
pub(super) struct Kept(Arc<Held>);

#[derive(Default)]
struct Held {
    daemon: OnceLock<Daemon>,
    turns: work::Turns,
    runs: work::Runs,
    /// Requests that this Eva sent and that nobody knows the end of, with their tickets.
    doubts: Mutex<HashMap<String, String>>,
    /// Told when a chat starts to wait for a result.
    sent: Arc<Notify>,
    /// A test never works in the real home folder.
    #[cfg(test)]
    home: OnceLock<PathBuf>,
}

impl Kept {
    /// The ticket for this request: a new one, or that of the same request before, when its end is
    /// not known. It is kept until [`Kept::settled`], because nobody may be left to hear the end.
    pub(super) fn ticket(&self, request: &str) -> String {
        let mut doubts = self.0.doubts.lock().unwrap_or_else(|e| e.into_inner());
        if doubts.len() >= MOST_DOUBTS && !doubts.contains_key(request) {
            doubts.clear();
        }
        doubts.entry(request.into()).or_insert_with(|| uuid::Uuid::new_v4().simple().to_string()).clone()
    }

    pub(super) fn settled(&self, request: &str) {
        self.0.doubts.lock().unwrap_or_else(|e| e.into_inner()).remove(request);
    }

    pub(super) fn sent(&self) -> Arc<Notify> {
        Arc::clone(&self.0.sent)
    }

    #[cfg(not(test))]
    fn home(&self) -> Home {
        Home::current()
    }

    #[cfg(test)]
    fn home(&self) -> Home {
        Home::new(self.0.home.get().cloned().unwrap_or_else(|| "/no-home-in-this-test".into()))
    }

    #[cfg(test)]
    pub fn home_is(&self, folder: PathBuf) {
        self.0.home.set(folder).unwrap();
    }
}

fn failed_here() -> Refused {
    Refused::new(StatusCode::CONFLICT, NoWork::Failed, work_words::refusal(NoWork::Failed, HERE))
}

impl Memory {
    /// Called once, when the daemon has its sessions.
    pub(crate) fn sessions_are(&self, cfg: &Arc<EvaConfig>, sessions: &Arc<WorkSessionManager>) {
        let (cfg, sessions) = (Arc::clone(cfg), Arc::downgrade(sessions));
        let _ = self.here.0.daemon.set(Daemon { cfg, sessions, runtime: Handle::current() });
    }
}

impl Computers {
    /// The question that [`Computers::look`] sends to another computer, asked on this one.
    pub(crate) async fn look_here(&self, ask: &Look) -> Result<Found, Refused> {
        let (here, runtime) = self.here(ask.ok())?;
        let ask = ask.clone();
        let found = runtime.spawn(async move { look::answer(&here.cfg, &here.db, ask).await.map(Found::fit) }).await;
        found.unwrap_or(Err(eva_machines::other_eva::look::No::Failed))
            .map_err(|no| Refused::new(StatusCode::CONFLICT, no, words::look_refusal(no, HERE)))
    }

    /// The work that [`Computers::work`] sends to another computer, done on this one. `actor` is the
    /// person of the chat, because it is their own work and not that of another Eva.
    pub(crate) async fn work_here(&self, ask: &Work, actor: &str) -> Result<Done, Refused> {
        let (here, runtime) = self.here(ask.ok())?;
        let done = runtime.spawn(here.work(actor.into(), ask.clone())).await;
        done.unwrap_or(Err(NoWork::Failed))
            .map_err(|no| Refused::new(StatusCode::CONFLICT, no, work_words::refusal(no, HERE)))
    }

    /// Eva's own sessions here that are open now.
    pub(crate) async fn open_here(&self) -> Result<Vec<WorkSession>, Refused> {
        let (here, _) = self.here(true)?;
        let all = here.sessions.list_sessions(500).map_err(|_| failed_here())?;
        Ok(all.into_iter().filter(|s| s.live).collect())
    }

    /// End a session here, as [`Computers::change`] does it on another computer.
    pub(crate) async fn stop_here(&self, id: &str, actor: &str) -> Result<(), Refused> {
        let (here, runtime) = self.here(id_ok(id))?;
        let (id, actor) = (id.to_string(), actor.to_string());
        let ended = runtime.spawn(async move { here.sessions.end_session(&actor, &id).await }).await;
        match ended {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(WorkSessionError::NotFound { .. })) => {
                Err(Refused::new(StatusCode::CONFLICT, NoWork::Gone, work_words::refusal(NoWork::Gone, HERE)))
            }
            _ => Err(failed_here()),
        }
    }

    /// The Work session here whose goal rests until an agent on another computer is done.
    pub(super) fn resting(&self, session: &str) -> Option<Arc<LiveWorkSession>> {
        self.memory.here.0.daemon.get()?.sessions.upgrade()?.resting(session)
    }

    /// The owner is told about something on that computer and may look for it on the page Computers.
    /// So the page gets a new answer, and does not keep one from minutes ago. Nobody waits for it.
    pub(super) fn look_again_soon(&self, target: &str) {
        let saved = machines(&self.db.data_dir()).list().into_iter().find(|m| m.target == target);
        let (Some(daemon), Some(m)) = (self.memory.here.0.daemon.get(), saved) else { return };
        let all = self.clone();
        daemon.runtime.spawn(async move { all.ask(&m, false).await });
    }

    /// Whether this Eva may show the text of a terminal, also of one on another computer.
    pub(super) fn terminal_on(&self) -> bool {
        self.memory.here.0.daemon.get().is_some_and(|d| d.cfg.terminal.enabled)
    }

    /// Everything runs on the runtime of the daemon: a session goes on after the tool has ended.
    fn here(&self, readable: bool) -> Result<(Here, Handle), Refused> {
        if !readable {
            return Err(Refused::new(StatusCode::BAD_REQUEST, "bad_request", BAD));
        }
        let daemon = self.memory.here.0.daemon.get();
        let found = daemon.and_then(|d| Some((Here::new(&d.cfg, &self.db, d.sessions.upgrade()?), d.runtime.clone())));
        found.ok_or_else(|| Refused::new(StatusCode::SERVICE_UNAVAILABLE, "unavailable", "The sessions of this computer are not available in this Eva."))
    }
}
