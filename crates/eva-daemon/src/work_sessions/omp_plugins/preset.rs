//! A tool list reviewed for OMP's own login. No credentials enter Eva.
//! Bind it to the selected primary and one running turn at a time.
use super::{Bridge, Host, LiveWorkSession, OmpRpcClient, Reach, Result, CHANGED};
use crate::work_sessions::live_model;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub(super) fn limit_preset_tools(cmd: &mut std::process::Command) {
    cmd.args([
        "--offline", "--no-title", "--no-prewalk", "--no-tools", "--tools", "read,write,edit",
        "--no-extensions", "--no-lsp", "--no-skills", "--no-rules", "--no-context-files",
        "--append-system-prompt", crate::model_connections::omp::HOST_GUIDANCE,
    ]);
}

pub(super) async fn verify(live: &LiveWorkSession, client: &OmpRpcClient, reach: Reach) -> Result<()> {
    if !live.model_connection.is_empty() || live.sandbox_enabled
        || reach == Reach::Only && (live.advisor || live.worktree)
        || live.inner.lock().map_err(|_| CHANGED)?.expected_omp_model.is_none() {
        return Err(CHANGED);
    }
    live_model::before_prompt(live, client).await
}

pub(in crate::work_sessions) struct Pinned {
    host: Arc<Host>,
    // Low bit enables calls. Interrupting a turn clears it and advances
    // the generation, so even a late successful check cannot re-enable it.
    generation: AtomicU64,
}

impl Pinned {
    pub(super) fn new(host: Arc<Host>) -> Self {
        Self { host, generation: AtomicU64::new(0) }
    }

    /// OMP has all its own tools, so its own commands work too.
    pub(in crate::work_sessions) fn full(&self) -> bool {
        self.host.reach() == Reach::Full
    }

    pub(in crate::work_sessions) fn ticket(&self) -> u64 {
        self.generation.load(Ordering::Acquire) >> 1
    }

    pub(in crate::work_sessions) fn current(&self, ticket: u64) -> bool {
        self.ticket() == ticket
    }

    fn active(&self, ticket: u64) -> bool {
        self.generation.load(Ordering::Acquire) == (ticket << 1 | 1)
    }

    async fn permitted(&self) -> bool {
        let host = Arc::clone(&self.host);
        tokio::task::spawn_blocking(move || host.current()).await.unwrap_or(false)
    }

    pub(in crate::work_sessions) async fn admit(
        &self, live: &LiveWorkSession, client: &OmpRpcClient, ticket: u64,
    ) -> Result<()> {
        verify(live, client, self.host.reach()).await?;
        if !self.permitted().await || !live.is_live() { return Err(CHANGED); }
        self.generation.try_update(Ordering::AcqRel, Ordering::Acquire, |v| {
            (v >> 1 == ticket).then_some(v | 1)
        }).map_err(|_| CHANGED)?;
        Ok(())
    }

    fn stop(&self) {
        let _ = self.generation.try_update(Ordering::AcqRel, Ordering::Acquire, |v| {
            Some((v | 1).wrapping_add(1))
        });
        self.host.cancel_all();
    }
}

impl LiveWorkSession {
    pub(in crate::work_sessions) fn plugin_host(&self) -> Option<&Arc<Host>> {
        self.preset_tools.get().map(|p| &p.host)
            .or_else(|| self.bridge.get().and_then(Bridge::plugins))
    }

    pub(in crate::work_sessions) fn stop_preset_tools(&self) {
        if let Some(p) = self.preset_tools.get() { p.stop(); }
    }

    pub(in crate::work_sessions) async fn preset_tool_access(&self, client: &OmpRpcClient) -> bool {
        let Some(p) = self.preset_tools.get() else { return false; };
        let ticket = p.ticket();
        p.active(ticket) && verify(self, client, p.host.reach()).await.is_ok() && p.permitted().await
            && self.is_live() && p.active(ticket)
    }

    // A state check may finish after Stop, cancellation or the next turn.
    // Only the turn that requested the check can lose access because of it.
    pub(super) async fn check_host_call(
        &self, client: &OmpRpcClient, ticket: u64, cancelled: &std::sync::atomic::AtomicBool,
    ) -> bool {
        if cancelled.load(Ordering::Acquire) || !self.plugin_active(ticket) {
            return false;
        }
        let Some(pin) = self.preset_tools.get() else { return true; };
        let permitted = self.preset_tool_access(client).await;
        if cancelled.load(Ordering::Acquire) || !self.plugin_active(ticket) {
            return false;
        }
        if !permitted {
            let active = ticket << 1 | 1;
            if pin.generation.compare_exchange(
                active, active.wrapping_add(1), Ordering::AcqRel, Ordering::Acquire,
            ).is_ok() {
                pin.host.cancel_all();
                self.mark_failed(CHANGED, None, &[]);
                client.kill().await;
            }
        }
        permitted
    }

    pub(super) fn plugin_ticket(&self) -> Option<u64> {
        self.preset_tools.get().map(Pinned::ticket).or_else(|| self.bridge.get().map(Bridge::ticket))
    }

    pub(super) fn plugin_active(&self, ticket: u64) -> bool {
        match self.preset_tools.get() {
            Some(p) => p.active(ticket) && self.is_live(),
            None => self.bridge.get().is_some_and(|b| b.active(ticket)),
        }
    }

    // Runs on the MCP worker, under the endpoint lock before and after the call.
    pub(super) fn plugin_allowed(&self, ticket: u64) -> bool {
        if super::super::assignment::check_omp(self).is_err(){return false;}
        match self.preset_tools.get() {
            Some(p) => self.plugin_active(ticket) && p.host.current() && self.plugin_active(ticket),
            None => self.bridge.get().is_some_and(|b| b.plugin_call_allowed(ticket)),
        }
    }
}
