//! The installation of Computer Use. It goes on without the page that started it, and anybody who
//! asks hears how far it is.
use super::{desktop, BROKEN};
use eva_plugins::Progress;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

enum Job {
    Running(Arc<Progress>),
    Ready,
    Failed(String),
}

/// The last installation of one kind in this process, by data folder.
pub(in crate::local) struct Jobs {
    last: Mutex<BTreeMap<PathBuf, Job>>,
    /// Said when an installation ends without an answer.
    broken: &'static str,
}

static DESKTOP: Jobs = Jobs::new(BROKEN);

impl Jobs {
    pub(in crate::local) const fn new(broken: &'static str) -> Self {
        Self { last: Mutex::new(BTreeMap::new()), broken }
    }

    fn all(&self) -> MutexGuard<'_, BTreeMap<PathBuf, Job>> {
        self.last.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(in crate::local) fn running(&self, home: &Path) -> bool {
        matches!(self.all().get(home), Some(Job::Running(_)))
    }

    /// Start in the background. `active` is held until it ends.
    pub(in crate::local) fn start(
        &'static self,
        home: PathBuf,
        active: impl Send + 'static,
        install: impl FnOnce(&Path, &Progress) -> Result<(), String> + Send + 'static,
    ) {
        let progress = Arc::new(Progress::default());
        self.all().insert(home.clone(), Job::Running(progress.clone()));
        tokio::spawn(async move {
            let _active = active;
            let (folder, watched) = (home.clone(), progress.clone());
            let done = tokio::task::spawn_blocking(move || install(&folder, &watched)).await;
            let job = match done {
                Ok(Ok(())) => Some(Job::Ready),
                Ok(Err(_)) if progress.cancelled() => None,
                Ok(Err(problem)) => Some(Job::Failed(problem)),
                Err(_) => Some(Job::Failed(self.broken.into())),
            };
            let mut jobs = self.all();
            match job {
                Some(job) => jobs.insert(home, job),
                None => jobs.remove(&home),
            };
        });
    }

    pub(in crate::local) fn cancel(&self, home: &Path) {
        if let Some(Job::Running(progress)) = self.all().get(home) {
            progress.cancel();
        }
    }

    /// What the last installation is doing or how it ended. Null when there was none.
    /// It counts files, so it belongs off the async threads.
    pub(in crate::local) fn now(&self, home: &Path) -> Value {
        let progress = match self.all().get(home) {
            None => return Value::Null,
            Some(Job::Ready) => return json!({"ready": true}),
            Some(Job::Failed(problem)) => return json!({"problem": problem}),
            Some(Job::Running(progress)) => progress.clone(),
        };
        json!({"installing": progress.report()})
    }
}

pub(super) fn running(home: &Path) -> bool {
    DESKTOP.running(home)
}

/// `active` keeps every desktop action away until it ends.
pub(super) fn start(
    home: PathBuf,
    active: tokio::sync::MutexGuard<'static, ()>,
    install: impl FnOnce(&Path, &Progress) -> Result<(), String> + Send + 'static,
) {
    DESKTOP.start(home, active, install);
}

pub(super) fn cancel(home: &Path) {
    DESKTOP.cancel(home);
}

pub(super) fn forget(home: &Path) {
    DESKTOP.all().remove(home);
}

pub(in crate::local) fn now(home: &Path) -> Value {
    DESKTOP.now(home)
}

pub(super) fn status(home: &Path) -> Value {
    json!({"ok": true, "setup": desktop::setup(home), "model_review": true, "job": now(home)})
}
