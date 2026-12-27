//! The running app servers, one for each sign-in. Starting Codex takes a moment, so a program stays
//! for a while after its last answer.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::{Duration, Instant};

use eva_harness::HarnessError;

use crate::program::{Installed, SignIn, Starter};
use crate::server::{lock, Server};
use crate::{account, failure};

const KEEP: Duration = Duration::from_secs(600);
const LOOK: Duration = Duration::from_secs(30);

type Slot = Arc<Mutex<Option<Arc<Server>>>>;

pub struct Servers {
    starter: Box<dyn Starter>,
    running: Mutex<HashMap<SignIn, Slot>>,
}

impl Servers {
    /// App servers that `starter` starts, apart from those of every other `Servers`.
    pub fn new(starter: impl Starter + 'static) -> Arc<Self> {
        Arc::new(Self { starter: Box::new(starter), running: Mutex::default() })
    }

    /// The app servers of the Codex that is installed on this computer.
    pub fn installed() -> Arc<Self> {
        static INSTALLED: LazyLock<Arc<Servers>> = LazyLock::new(|| Servers::new(Installed));
        Arc::clone(&INSTALLED)
    }

    pub(crate) fn starter(&self) -> &dyn Starter {
        &*self.starter
    }

    /// Ends the program of a sign-in that was changed or removed, so that the next request starts
    /// one that knows the change.
    pub fn end(&self, sign_in: &SignIn) {
        let slot = lock(&self.running).get(sign_in).cloned();
        if let Some(slot) = slot {
            lock(&slot).take();
        }
    }

    pub(crate) fn has_ended(&self, sign_in: &SignIn) -> bool {
        let slot = lock(&self.running).get(sign_in).cloned();
        slot.is_some_and(|slot| lock(&slot).as_ref().is_some_and(|server| server.has_ended()))
    }

    pub(crate) fn get(&self, sign_in: &SignIn) -> Result<Arc<Server>, HarnessError> {
        let slot = Arc::clone(lock(&self.running).entry(sign_in.clone()).or_default());
        // Only requests of the same sign-in wait here while its program starts.
        let mut running = lock(&slot);
        if let Some(server) = running.as_ref().filter(|server| !server.has_ended()) {
            *lock(&server.used) = Instant::now();
            return Ok(Arc::clone(server));
        }
        let server = Arc::new(Server::start(&*self.starter, sign_in).map_err(|e| failure::no_program(&e))?);
        account::check(&server)?;
        let (slot, watched) = (Arc::downgrade(&slot), Arc::downgrade(&server));
        std::thread::spawn(move || end_when_unused(&slot, &watched));
        *running = Some(Arc::clone(&server));
        Ok(server)
    }
}

fn end_when_unused(slot: &Weak<Mutex<Option<Arc<Server>>>>, watched: &Weak<Server>) {
    loop {
        std::thread::sleep(LOOK);
        let (Some(slot), Some(server)) = (slot.upgrade(), watched.upgrade()) else { return };
        let mut running = lock(&slot);
        // One owner is the slot, the other one is this thread. A third is an answer in progress.
        let unused = Arc::strong_count(&server) <= 2 && lock(&server.used).elapsed() > KEEP;
        if server.has_ended() || unused {
            if running.as_ref().is_some_and(|now| Arc::ptr_eq(now, &server)) {
                running.take();
            }
            return;
        }
    }
}
