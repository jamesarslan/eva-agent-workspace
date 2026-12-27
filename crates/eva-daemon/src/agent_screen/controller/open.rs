//! One press of the person gives a chat the agent's own browser: it is turned on for the agent,
//! started and handed to this chat. The press comes in through the same door as every other
//! request here, so no model, routine or message from a phone can make it.
use super::*;

impl Hub {
    pub(super) fn open(&self, db: &EvaDb, id: &str, thread: &str) -> Result<Value> {
        self.open_with(db, id, thread, || super::super::first_needed(&db.data_dir()), |p| opener(db, p))
    }

    /// `first` says what has to be fetched before a browser of this computer can start, and how
    /// big it is. The page asks for that on the same card, and nothing has changed until then.
    pub(super) fn open_with<C: Fn() -> Result<Command> + Send + 'static>(
        &self,
        db: &EvaDb,
        id: &str,
        thread: &str,
        first: impl Fn() -> Result<Value>,
        browser: impl Fn(&Preferences) -> C,
    ) -> Result<Value> {
        let prefs = agent_spaces::load(db, id).map_err(|_| "changed")?;
        if !db.get_dot(id).ok().flatten().is_some_and(|d| d.enabled) || prefs.as_ref().is_some_and(|p| p.archived) {
            return Err("changed");
        }
        let thread = chat(db, id, thread)?;
        if self.1.open(id) {
            return Err("signing_in");
        }
        let on = prefs.filter(|p| p.options.screen != Screen::Off);
        let running = self.free_for(id, &thread, on.as_ref())?;
        if !running && on.as_ref().is_none_or(|p| p.options.machine.is_empty()) {
            let first = first()?;
            if !first.is_null() {
                return Ok(json!({"active":false,"first":first}));
            }
        }
        let p = match on {
            Some(p) => p,
            None => agent_spaces::steps::turn_on_browser(db, id).map_err(|_| {
                if crate::activity::running_threads(id).is_empty() { "changed" } else { "answering" }
            })?,
        };
        self.start(id, &p, false, browser(&p))?;
        let mut map = self.0.lock().map_err(|_| "busy")?;
        let s = map.get_mut(id).filter(|s| s.ready && s.rev == p.revision).ok_or("changed")?;
        // The person is on the page that shows the screen. From here on it has to be seen again.
        s.control.guard.looked();
        if s.thread != thread {
            s.release(if s.thread.is_empty() { "" } else { ended::OTHER_CHAT });
            s.thread = thread;
        }
        let mut now = s.status();
        now["revision"] = json!(p.revision);
        Ok(now)
    }

    /// Whether the screen runs already, unless somebody else works with it now.
    fn free_for(&self, id: &str, thread: &str, p: Option<&Preferences>) -> Result<bool> {
        let mut map = self.0.lock().map_err(|_| "busy")?;
        if map.get(id).is_some_and(|s| s.control.guard.closed.load(SeqCst) || p.is_none_or(|p| p.revision != s.rev)) {
            map.remove(id);
        }
        let Some(s) = map.get_mut(id) else {
            return Ok(false);
        };
        s.expire();
        let works = |other: &str| crate::activity::running_threads(id).contains(other);
        if !s.ready || s.control.guard.routine.load(SeqCst) || s.thread != thread && works(&s.thread) {
            return Err("in_use");
        }
        Ok(true)
    }
}

/// The chat of this agent that may get control of its screen.
pub(super) fn chat(db: &EvaDb, id: &str, thread: &str) -> Result<String> {
    let thread = db.get_thread(thread).ok().flatten().filter(|t| t.dot_id == id).ok_or("thread")?;
    let outside = |pid: &str| {
        crate::projects::get_project(db, pid).ok().flatten().is_some_and(|p| p.shown && !p.sandbox_enabled)
    };
    if thread.project_id.as_deref().is_some_and(|pid| !outside(pid)) {
        return Err("sandbox");
    }
    Ok(thread.id)
}
