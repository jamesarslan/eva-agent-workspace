//! Turn cancellation flag and why a turn was stopped.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// A cancellation switch that also remembers whether the person asked to stop the request.
///
/// [`Cancel::stop`] ends the turn without calling off the request (timeouts, shutdown,
/// pause, routines, subagents). [`Cancel::stop_by_person`] additionally marks the turn so the
/// model drops the stopped request unless the next message takes it up again.
#[derive(Clone, Debug)]
pub struct Cancel {
    stopped: Arc<AtomicBool>,
    by_person: Arc<AtomicBool>,
}

impl Default for Cancel {
    fn default() -> Self {
        Self::new()
    }
}

impl Cancel {
    pub fn new() -> Self {
        Self {
            stopped: Arc::new(AtomicBool::new(false)),
            by_person: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Wrap an existing flag without a person-stop reason (the default: no mark).
    pub fn from_flag(stopped: Arc<AtomicBool>) -> Self {
        Self {
            stopped,
            by_person: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Stop the running turn without calling off the request.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
    }

    /// Stop the running turn because the person asked to stop it.
    pub fn stop_by_person(&self) {
        self.by_person.store(true, Ordering::Release);
        self.stopped.store(true, Ordering::Release);
    }

    /// Clear both flags before starting a new turn.
    pub fn reset(&self) {
        self.stopped.store(false, Ordering::Release);
        self.by_person.store(false, Ordering::Release);
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    pub fn is_by_person(&self) -> bool {
        self.by_person.load(Ordering::Acquire)
    }

    /// Borrow the underlying stop flag for tools, models, and waits.
    pub fn flag(&self) -> &AtomicBool {
        &self.stopped
    }

    /// Clone the underlying stop flag.
    pub fn flag_arc(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.stopped)
    }
}

/// Borrowed view of a cancellation flag, optionally carrying whether the person stopped the turn.
#[derive(Clone, Copy, Debug)]
pub struct CancelRef<'a> {
    flag: &'a AtomicBool,
    by_person: Option<&'a AtomicBool>,
}

impl<'a> CancelRef<'a> {
    pub fn new(flag: &'a AtomicBool, by_person: Option<&'a AtomicBool>) -> Self {
        Self { flag, by_person }
    }

    pub fn flag(self) -> &'a AtomicBool {
        self.flag
    }

    pub fn is_stopped(self) -> bool {
        self.flag.load(Ordering::Acquire)
    }

    pub fn is_by_person(self) -> bool {
        self.by_person.is_some_and(|flag| flag.load(Ordering::Acquire))
    }
}

impl<'a> From<&'a AtomicBool> for CancelRef<'a> {
    fn from(flag: &'a AtomicBool) -> Self {
        Self { flag, by_person: None }
    }
}

impl<'a> From<&'a Arc<AtomicBool>> for CancelRef<'a> {
    fn from(flag: &'a Arc<AtomicBool>) -> Self {
        Self { flag: flag.as_ref(), by_person: None }
    }
}

impl<'a> From<&'a Cancel> for CancelRef<'a> {
    fn from(cancel: &'a Cancel) -> Self {
        Self {
            flag: &cancel.stopped,
            by_person: Some(&cancel.by_person),
        }
    }
}

impl<'a> From<&'a Arc<Cancel>> for CancelRef<'a> {
    fn from(cancel: &'a Arc<Cancel>) -> Self {
        Self::from(cancel.as_ref())
    }
}
