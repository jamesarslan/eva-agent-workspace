//! A driver holds the only strong reference for exactly one child lifetime.
//! A process sample can outlive a turn, so Watch gets a weak reference before
//! sampling and only accepts it if that same child is still attached afterward.
use super::WorkSessionManager;
use crate::watch::WorkProcess;
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};

#[derive(Default)]
pub(super) struct ChildSlot(Mutex<Weak<WorkProcess>>);

impl ChildSlot {
    pub(super) fn track(&self, child: Option<WorkProcess>) -> Option<Arc<WorkProcess>> {
        let process = Arc::new(child?);
        *self.0.lock().ok()? = Arc::downgrade(&process);
        Some(process)
    }

    fn current(&self) -> Option<Weak<WorkProcess>> {
        let child = self.0.lock().ok()?;
        (child.strong_count() > 0).then(|| child.clone())
    }
}

impl WorkSessionManager {
    pub(crate) fn watch_processes(
        &self,
        project: &str,
        owns: impl Fn(&Path) -> bool,
    ) -> Vec<(String, Weak<WorkProcess>)> {
        let Ok(live) = self.live.lock() else {
            return Vec::new();
        };
        let sessions: Vec<_> = live.values().cloned().collect();
        drop(live);
        sessions
            .into_iter()
            .filter(|s| {
                s.project_id.as_deref().is_none_or(|id| id == project)
                    && owns(&s.cwd)
                    && s.is_live()
            })
            .filter_map(|s| Some((s.id.clone(), s.process.current()?)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reused_pid_does_not_extend_a_work_turn() {
        let slot = ChildSlot::default();
        assert!(slot.current().is_none());
        let turn = slot.track(Some(WorkProcess::fixture(42))).unwrap();
        let sampling = slot.current().unwrap();
        assert_eq!(sampling.upgrade().unwrap().pid, 42);
        drop(turn);
        assert!(slot.current().is_none());
        let _next = slot.track(Some(WorkProcess::fixture(42))).unwrap();
        assert!(sampling.upgrade().is_none());
        assert!(slot.current().unwrap().upgrade().is_some());
    }
}
