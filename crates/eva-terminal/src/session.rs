//! Terminal session lifecycle management, single-use CSPRNG tickets, idle reaping, and audit
//! event reporting.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::error::TerminalError;
use crate::policy::{
    resolve_cwd_with_probe, resolve_shell_with_probe, sanitize_env, EnvProbe, OsEnvProbe,
    QuickCommand, TerminalConfig,
};
use crate::protocol::{PtySignal, ServerFrame};
use crate::pty::{
    NativePtyBackend, PtyBackend, PtyEvent, PtyProcess, PtySize, PtySpawnSpec, DEFAULT_COLS,
    DEFAULT_ROWS,
};

const SESSION_ID_BYTES: usize = 16;
const TICKET_BYTES: usize = 32;
const DEFAULT_ACTOR: &str = "local-owner";

/// Clock abstraction so ticket expiry and idle reaping are deterministically testable without
/// wall-clock sleeps.
pub trait Clock: Send + Sync {
    fn now(&self) -> Instant;
    fn now_unix_ms(&self) -> u64;
}

/// Real system clock backed by `std::time::Instant` and `std::time::SystemTime`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn now_unix_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }
}

/// Lifecycle event categories recorded for daemon audit logs (`eva.db`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalAuditKind {
    /// A new PTY session was created and its single-use ticket was issued.
    Opened,
    /// A client presented a valid single-use ticket and attached to the session stream.
    Attached,
    /// An open session was closed explicitly by the user or daemon.
    Closed,
    /// An unattached ticket or idle session expired and was reaped.
    Expired,
    /// A create or attach request was refused (disabled, cap reached, bad cwd, bad ticket, etc.).
    Rejected,
}

impl TerminalAuditKind {
    /// Stable action label for `eva-daemon`'s `append_audit(actor, action, detail)`.
    pub fn action_name(self) -> &'static str {
        match self {
            TerminalAuditKind::Opened => "terminal_opened",
            TerminalAuditKind::Attached => "terminal_attached",
            TerminalAuditKind::Closed => "terminal_closed",
            TerminalAuditKind::Expired => "terminal_expired",
            TerminalAuditKind::Rejected => "terminal_rejected",
        }
    }
}

/// Structured audit record emitted by [`TerminalManager`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalAuditEvent {
    pub kind: TerminalAuditKind,
    pub session_id: Option<String>,
    pub actor: String,
    pub shell: Option<String>,
    pub cwd: Option<String>,
    pub command: Option<String>,
    pub detail: String,
    pub timestamp_ms: u64,
}

impl TerminalAuditEvent {
    /// Stable action name matching [`TerminalAuditKind::action_name`].
    pub fn action_name(&self) -> &'static str {
        self.kind.action_name()
    }
}

/// Callback sink invoked by [`TerminalManager`] for security auditing.
pub trait TerminalAuditSink: Send + Sync {
    fn record(&self, event: TerminalAuditEvent);
}

/// Default audit sink that discards events.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopAuditSink;

impl TerminalAuditSink for NoopAuditSink {
    fn record(&self, _event: TerminalAuditEvent) {}
}

/// Closure adapter for [`TerminalAuditSink`].
pub struct FnAuditSink<F>
where
    F: Fn(TerminalAuditEvent) + Send + Sync,
{
    callback: F,
}

impl<F> FnAuditSink<F>
where
    F: Fn(TerminalAuditEvent) + Send + Sync,
{
    pub fn new(callback: F) -> Self {
        Self { callback }
    }
}

impl<F> TerminalAuditSink for FnAuditSink<F>
where
    F: Fn(TerminalAuditEvent) + Send + Sync,
{
    fn record(&self, event: TerminalAuditEvent) {
        (self.callback)(event);
    }
}

/// Parameters for opening a new interactive terminal session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateSessionRequest {
    /// Actor recorded in audit events (e.g. `"local-owner"` or authenticated user identity).
    #[serde(default)]
    pub actor: Option<String>,
    /// Requested working directory (validated against [`TerminalConfig::allowed_cwd_roots`]).
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    /// Optional shell override (validated).
    #[serde(default)]
    pub shell: Option<String>,
    /// Safe toolbar preset to run instead of a bare shell (defaults to [`QuickCommand::Shell`]).
    #[serde(default)]
    pub quick_command: Option<QuickCommand>,
    /// Initial terminal width in columns (defaults to 80).
    #[serde(default)]
    pub cols: Option<u16>,
    /// Initial terminal height in rows (defaults to 24).
    #[serde(default)]
    pub rows: Option<u16>,
    /// Extra validated environment variables for the session.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Variables of this service that the shell must not get. Never read from a request.
    #[serde(skip)]
    pub env_remove: Vec<String>,
}

/// Returned by [`TerminalManager::create_session`].
///
/// The single-use `ws_ticket` must be presented over the WebSocket auth frame before
/// `ticket_expires_in_secs` elapses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedSession {
    pub session_id: String,
    pub ws_ticket: String,
    pub ticket_expires_in_secs: u64,
    pub shell: String,
    pub command: String,
    pub cwd: PathBuf,
    pub cols: u16,
    pub rows: u16,
}

/// Returned by [`TerminalManager::consume_ticket`] once the WebSocket ticket has been verified and
/// consumed.
pub struct AttachedSession {
    pub session_id: String,
    pub shell: String,
    pub command: String,
    pub cwd: PathBuf,
    pub cols: u16,
    pub rows: u16,
    /// Raw bytes emitted by the PTY between spawn and attach (zero lost initial output).
    pub initial_output: Vec<u8>,
    /// Present if the process already exited before the client attached.
    pub exit_code: Option<i32>,
    /// Live async stream of [`PtyEvent`]s (`Output` and `Exit`).
    pub events: broadcast::Receiver<PtyEvent>,
}

impl AttachedSession {
    /// Build the opening [`ServerFrame::Ready`] frame for this attached session.
    pub fn ready_frame(&self) -> ServerFrame {
        ServerFrame::Ready {
            session_id: self.session_id.clone(),
            cols: self.cols,
            rows: self.rows,
            shell: self.shell.clone(),
            cwd: self.cwd.to_string_lossy().into_owned(),
        }
    }
}

/// Public summary of an active terminal session returned by [`TerminalManager::list_sessions`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSummary {
    pub session_id: String,
    pub actor: String,
    pub shell: String,
    pub command: String,
    pub cwd: PathBuf,
    pub cols: u16,
    pub rows: u16,
    pub attached: bool,
    pub exited: bool,
    pub exit_code: Option<i32>,
    pub created_at_ms: u64,
    pub idle_secs: u64,
}

#[derive(Debug, Clone)]
enum TicketState {
    Pending { token: String, expires_at: Instant },
    Consumed,
}

struct AttachGrant {
    process: Arc<dyn PtyProcess>,
    session_id: String,
    shell: String,
    command: String,
    cwd: PathBuf,
    cols: u16,
    rows: u16,
    actor: String,
}

struct ExpiredCleanup {
    process: Arc<dyn PtyProcess>,
    event: TerminalAuditEvent,
}

struct SessionRecord {
    session_id: String,
    actor: String,
    shell: String,
    command: String,
    cwd: PathBuf,
    cols: u16,
    rows: u16,
    ticket: TicketState,
    attached: bool,
    created_at_ms: u64,
    last_activity: Instant,
    process: Arc<dyn PtyProcess>,
}

impl SessionRecord {
    fn audit_event(
        &self,
        kind: TerminalAuditKind,
        detail: impl Into<String>,
        timestamp_ms: u64,
    ) -> TerminalAuditEvent {
        TerminalAuditEvent {
            kind,
            session_id: Some(self.session_id.clone()),
            actor: self.actor.clone(),
            shell: Some(self.shell.clone()),
            cwd: Some(self.cwd.to_string_lossy().into_owned()),
            command: Some(self.command.clone()),
            detail: detail.into(),
            timestamp_ms,
        }
    }
}

/// Generate a lowercase hex token from the operating system's cryptographic random source.
fn generate_hex_token(num_bytes: usize) -> Result<String, TerminalError> {
    let mut bytes = vec![0u8; num_bytes];
    getrandom::getrandom(&mut bytes).map_err(|e| TerminalError::EntropyFailed(e.to_string()))?;
    let mut out = String::with_capacity(num_bytes * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

/// Constant-time byte slice comparison: avoids early exits on mismatching bytes.
pub fn constant_time_eq(given: &[u8], expected: &[u8]) -> bool {
    let mut diff = given.len() ^ expected.len();
    let len = given.len().max(expected.len());
    for i in 0..len {
        let a = given.get(i).copied().unwrap_or(0);
        let b = expected.get(i).copied().unwrap_or(0);
        diff |= usize::from(a ^ b);
    }
    diff == 0
}

fn clean_actor(raw: Option<&str>) -> String {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_ACTOR)
        .to_string()
}

/// Coordinates interactive PTY sessions, single-use WebSocket tickets, concurrency caps, idle
/// reaping, and audit event delivery.
pub struct TerminalManager {
    config: TerminalConfig,
    backend: Arc<dyn PtyBackend>,
    clock: Arc<dyn Clock>,
    probe: Arc<dyn EnvProbe>,
    audit: Arc<dyn TerminalAuditSink>,
    sessions: Mutex<HashMap<String, SessionRecord>>,
}

impl TerminalManager {
    /// Create a manager backed by [`NativePtyBackend`] and the system clock.
    pub fn new(config: TerminalConfig) -> Self {
        Self {
            config,
            backend: Arc::new(NativePtyBackend::new()),
            clock: Arc::new(SystemClock),
            probe: Arc::new(OsEnvProbe),
            audit: Arc::new(NoopAuditSink),
            sessions: Mutex::new(HashMap::new()),
        }
    }

    /// Create a manager with a custom [`PtyBackend`] (useful for deterministic tests).
    pub fn with_backend(config: TerminalConfig, backend: Arc<dyn PtyBackend>) -> Self {
        Self {
            config,
            backend,
            clock: Arc::new(SystemClock),
            probe: Arc::new(OsEnvProbe),
            audit: Arc::new(NoopAuditSink),
            sessions: Mutex::new(HashMap::new()),
        }
    }

    /// Create a manager with all external dependencies injected (PTY backend, clock, environment
    /// probe, and audit sink).
    pub fn with_dependencies(
        config: TerminalConfig,
        backend: Arc<dyn PtyBackend>,
        clock: Arc<dyn Clock>,
        probe: Arc<dyn EnvProbe>,
        audit: Arc<dyn TerminalAuditSink>,
    ) -> Self {
        Self {
            config,
            backend,
            clock,
            probe,
            audit,
            sessions: Mutex::new(HashMap::new()),
        }
    }

    /// Attach a custom [`TerminalAuditSink`] to this manager.
    pub fn with_audit_sink(mut self, audit: Arc<dyn TerminalAuditSink>) -> Self {
        self.audit = audit;
        self
    }

    /// Attach a closure-based audit handler to this manager.
    pub fn with_audit_fn<F>(mut self, callback: F) -> Self
    where
        F: Fn(TerminalAuditEvent) + Send + Sync + 'static,
    {
        self.audit = Arc::new(FnAuditSink::new(callback));
        self
    }

    /// Read the active configuration.
    pub fn config(&self) -> &TerminalConfig {
        &self.config
    }

    fn record_audit(&self, event: TerminalAuditEvent) {
        self.audit.record(event);
    }

    fn make_audit_event(
        &self,
        kind: TerminalAuditKind,
        session_id: Option<String>,
        actor: String,
        detail: impl Into<String>,
    ) -> TerminalAuditEvent {
        TerminalAuditEvent {
            kind,
            session_id,
            actor,
            shell: None,
            cwd: None,
            command: None,
            detail: detail.into(),
            timestamp_ms: self.clock.now_unix_ms(),
        }
    }

    /// Create a new interactive PTY session and issue a single-use WebSocket attach ticket.
    pub fn create_session(
        &self,
        req: CreateSessionRequest,
    ) -> Result<CreatedSession, TerminalError> {
        let actor = clean_actor(req.actor.as_deref());
        let preset = req.quick_command.unwrap_or(QuickCommand::Shell);
        let command_id = preset.id().to_string();
        let req_cwd_str = req.cwd.as_ref().map(|p| p.to_string_lossy().into_owned());

        if !self.config.enabled {
            let mut ev = self.make_audit_event(
                TerminalAuditKind::Rejected,
                None,
                actor,
                "terminal disabled",
            );
            ev.cwd = req_cwd_str;
            ev.command = Some(command_id);
            self.record_audit(ev);
            return Err(TerminalError::Disabled);
        }

        // Free any expired tickets or idle sessions before enforcing max_sessions.
        let _ = self.reap_idle_sessions();

        let size = match PtySize::validated(
            req.cols.unwrap_or(DEFAULT_COLS),
            req.rows.unwrap_or(DEFAULT_ROWS),
        ) {
            Ok(size) => size,
            Err(err) => {
                let mut ev = self.make_audit_event(
                    TerminalAuditKind::Rejected,
                    None,
                    actor,
                    format!("invalid dimensions: {err}"),
                );
                ev.cwd = req_cwd_str;
                ev.command = Some(command_id);
                self.record_audit(ev);
                return Err(err);
            }
        };

        let cwd = match resolve_cwd_with_probe(
            req.cwd.as_deref(),
            &self.config,
            self.probe.as_ref(),
        ) {
            Ok(cwd) => cwd,
            Err(err) => {
                let mut ev = self.make_audit_event(
                    TerminalAuditKind::Rejected,
                    None,
                    actor,
                    err.to_string(),
                );
                ev.cwd = req_cwd_str;
                ev.command = Some(command_id);
                self.record_audit(ev);
                return Err(err);
            }
        };
        let cwd_str = cwd.to_string_lossy().into_owned();

        let shell = match resolve_shell_with_probe(
            req.shell.as_deref(),
            self.config.shell.as_deref(),
            self.probe.as_ref(),
            cfg!(windows),
        ) {
            Ok(shell) => shell,
            Err(err) => {
                let mut ev = self.make_audit_event(
                    TerminalAuditKind::Rejected,
                    None,
                    actor,
                    err.to_string(),
                );
                ev.shell = req.shell;
                ev.cwd = Some(cwd_str);
                ev.command = Some(command_id);
                self.record_audit(ev);
                return Err(err);
            }
        };

        let env = match sanitize_env(&req.env) {
            Ok(env) => env,
            Err(err) => {
                let mut ev = self.make_audit_event(
                    TerminalAuditKind::Rejected,
                    None,
                    actor,
                    err.to_string(),
                );
                ev.shell = Some(shell);
                ev.cwd = Some(cwd_str);
                ev.command = Some(command_id);
                self.record_audit(ev);
                return Err(err);
            }
        };

        // Pre-check capacity before spawning a child process so rejected calls never fork.
        {
            let map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            if map.len() >= self.config.max_sessions {
                drop(map);
                let limit = self.config.max_sessions;
                let mut ev = self.make_audit_event(
                    TerminalAuditKind::Rejected,
                    None,
                    actor,
                    format!("max sessions reached (limit={limit})"),
                );
                ev.shell = Some(shell);
                ev.cwd = Some(cwd_str);
                ev.command = Some(command_id);
                self.record_audit(ev);
                return Err(TerminalError::MaxSessionsReached { limit });
            }
        }

        let session_id = generate_hex_token(SESSION_ID_BYTES)?;
        let ws_ticket = generate_hex_token(TICKET_BYTES)?;

        let (program, args) = preset.resolve_command_with_probe(&shell, self.probe.as_ref());
        let spec = PtySpawnSpec {
            program,
            args,
            cwd: cwd.clone(),
            env,
            env_remove: req.env_remove,
            size,
        };

        let process: Arc<dyn PtyProcess> = match self.backend.spawn(&spec) {
            Ok(proc_box) => Arc::from(proc_box),
            Err(err) => {
                let err = match (err, preset.program_label()) {
                    (TerminalError::CommandSpawnFailed, Some(program)) => {
                        TerminalError::ProgramUnavailable { program }
                    }
                    (other, _) => other,
                };
                let mut ev = self.make_audit_event(
                    TerminalAuditKind::Rejected,
                    Some(session_id),
                    actor,
                    err.to_string(),
                );
                ev.shell = Some(shell);
                ev.cwd = Some(cwd_str);
                ev.command = Some(command_id);
                self.record_audit(ev);
                return Err(err);
            }
        };

        let now = self.clock.now();
        let created_at_ms = self.clock.now_unix_ms();
        let ticket_ttl_secs = self.config.ticket_ttl_secs;
        let expires_at = now + Duration::from_secs(ticket_ttl_secs);

        // Re-check capacity atomically while inserting in case two callers raced past the pre-check.
        {
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            if map.len() >= self.config.max_sessions {
                drop(map);
                let _ = process.terminate();
                let limit = self.config.max_sessions;
                let mut ev = self.make_audit_event(
                    TerminalAuditKind::Rejected,
                    Some(session_id),
                    actor,
                    format!("max sessions reached (limit={limit})"),
                );
                ev.shell = Some(shell);
                ev.cwd = Some(cwd_str);
                ev.command = Some(command_id);
                self.record_audit(ev);
                return Err(TerminalError::MaxSessionsReached { limit });
            }

            map.insert(
                session_id.clone(),
                SessionRecord {
                    session_id: session_id.clone(),
                    actor: actor.clone(),
                    shell: shell.clone(),
                    command: command_id.clone(),
                    cwd: cwd.clone(),
                    cols: size.cols,
                    rows: size.rows,
                    ticket: TicketState::Pending {
                        token: ws_ticket.clone(),
                        expires_at,
                    },
                    attached: false,
                    created_at_ms,
                    last_activity: now,
                    process,
                },
            );
        }

        let mut ev = self.make_audit_event(
            TerminalAuditKind::Opened,
            Some(session_id.clone()),
            actor,
            format!(
                "opened command={} size={}x{}",
                command_id, size.cols, size.rows
            ),
        );
        ev.shell = Some(shell.clone());
        ev.cwd = Some(cwd_str);
        ev.command = Some(command_id.clone());
        self.record_audit(ev);

        Ok(CreatedSession {
            session_id,
            ws_ticket,
            ticket_expires_in_secs: ticket_ttl_secs,
            shell,
            command: command_id,
            cwd,
            cols: size.cols,
            rows: size.rows,
        })
    }

    /// Whether a session with this id is open. Writes no audit row, so callers can turn away an
    /// unknown id (one the client made up) before anything is recorded.
    pub fn has_session(&self, session_id: &str) -> bool {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(session_id)
    }

    /// Validate and consume a session's single-use WebSocket ticket.
    ///
    /// An unknown session id, or any id while the terminal is disabled, is refused without an
    /// audit row: the id came from the client and nothing it names exists. Audit rows for a
    /// refused attach are written only for a real session, from that session's own record.
    ///
    /// Enforces:
    /// - Terminal enabled check
    /// - Constant-time ticket comparison
    /// - Strict single-use (second attempt returns [`TerminalError::TicketAlreadyUsed`])
    /// - Ticket TTL expiry (returns [`TerminalError::TicketExpired`] and terminates the unattached
    ///   session)
    /// - `max_sessions` cap on attached sessions
    pub fn consume_ticket(
        &self,
        session_id: &str,
        ticket: &str,
    ) -> Result<AttachedSession, TerminalError> {
        if !self.config.enabled {
            return Err(TerminalError::Disabled);
        }

        let now = self.clock.now();
        let now_ms = self.clock.now_unix_ms();
        let mut expired_cleanup: Option<ExpiredCleanup> = None;
        let mut rejected_event: Option<TerminalAuditEvent> = None;

        let outcome: Result<AttachGrant, TerminalError> = {
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            let attached_count = map.values().filter(|rec| rec.attached).count();

            match map.get_mut(session_id) {
                None => Err(TerminalError::SessionNotFound {
                    session_id: session_id.to_string(),
                }),
                Some(rec) => match &rec.ticket {
                    TicketState::Consumed => {
                        rejected_event = Some(rec.audit_event(
                            TerminalAuditKind::Rejected,
                            "attach rejected: ticket already used",
                            now_ms,
                        ));
                        Err(TerminalError::TicketAlreadyUsed)
                    }
                    TicketState::Pending { token, expires_at } => {
                        if now >= *expires_at {
                            if let Some(removed) = map.remove(session_id) {
                                let event = removed.audit_event(
                                    TerminalAuditKind::Expired,
                                    "ticket expired before attach",
                                    now_ms,
                                );
                                expired_cleanup = Some(ExpiredCleanup {
                                    process: removed.process,
                                    event,
                                });
                            }
                            Err(TerminalError::TicketExpired)
                        } else if !constant_time_eq(ticket.as_bytes(), token.as_bytes()) {
                            rejected_event = Some(rec.audit_event(
                                TerminalAuditKind::Rejected,
                                "attach rejected: invalid ticket",
                                now_ms,
                            ));
                            Err(TerminalError::InvalidTicket)
                        } else if attached_count >= self.config.max_sessions {
                            let limit = self.config.max_sessions;
                            rejected_event = Some(rec.audit_event(
                                TerminalAuditKind::Rejected,
                                format!("attach rejected: max sessions reached (limit={limit})"),
                                now_ms,
                            ));
                            Err(TerminalError::MaxSessionsReached { limit })
                        } else {
                            rec.ticket = TicketState::Consumed;
                            rec.attached = true;
                            rec.last_activity = now;
                            Ok(AttachGrant {
                                process: Arc::clone(&rec.process),
                                session_id: rec.session_id.clone(),
                                shell: rec.shell.clone(),
                                command: rec.command.clone(),
                                cwd: rec.cwd.clone(),
                                cols: rec.cols,
                                rows: rec.rows,
                                actor: rec.actor.clone(),
                            })
                        }
                    }
                },
            }
        };

        if let Some(cleanup) = expired_cleanup {
            let _ = cleanup.process.terminate();
            self.record_audit(cleanup.event);
        }

        if let Some(event) = rejected_event {
            self.record_audit(event);
        }

        let grant = outcome?;
        let sub = grant.process.attach();

        let mut ev = self.make_audit_event(
            TerminalAuditKind::Attached,
            Some(grant.session_id.clone()),
            grant.actor,
            format!(
                "attached command={} size={}x{}",
                grant.command, grant.cols, grant.rows
            ),
        );
        ev.shell = Some(grant.shell.clone());
        ev.cwd = Some(grant.cwd.to_string_lossy().into_owned());
        ev.command = Some(grant.command.clone());
        self.record_audit(ev);

        Ok(AttachedSession {
            session_id: grant.session_id,
            shell: grant.shell,
            command: grant.command,
            cwd: grant.cwd,
            cols: grant.cols,
            rows: grant.rows,
            initial_output: sub.initial_output,
            exit_code: sub.exit_code,
            events: sub.receiver,
        })
    }

    /// Write raw input bytes to an open session and refresh its idle timer.
    pub fn write_input(&self, session_id: &str, bytes: &[u8]) -> Result<(), TerminalError> {
        let now = self.clock.now();
        let process = {
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            let Some(rec) = map.get_mut(session_id) else {
                return Err(TerminalError::SessionNotFound {
                    session_id: session_id.to_string(),
                });
            };
            rec.last_activity = now;
            Arc::clone(&rec.process)
        };
        process.write_input(bytes)
    }

    /// Resize an open session's PTY and refresh its idle timer.
    pub fn resize(&self, session_id: &str, cols: u16, rows: u16) -> Result<(), TerminalError> {
        let size = PtySize::validated(cols, rows)?;
        let now = self.clock.now();
        let process = {
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            let Some(rec) = map.get_mut(session_id) else {
                return Err(TerminalError::SessionNotFound {
                    session_id: session_id.to_string(),
                });
            };
            rec.cols = size.cols;
            rec.rows = size.rows;
            rec.last_activity = now;
            Arc::clone(&rec.process)
        };
        process.resize(size)
    }

    /// Send a control signal (`SIGINT`, `SIGTERM`, `SIGKILL`, `EOF`, etc.) to an open session.
    pub fn send_signal(&self, session_id: &str, signal: PtySignal) -> Result<(), TerminalError> {
        let now = self.clock.now();
        let process = {
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            let Some(rec) = map.get_mut(session_id) else {
                return Err(TerminalError::SessionNotFound {
                    session_id: session_id.to_string(),
                });
            };
            rec.last_activity = now;
            Arc::clone(&rec.process)
        };
        process.send_signal(signal)
    }

    /// Close and terminate a session explicitly, removing it from the active table.
    pub fn close_session(&self, session_id: &str) -> Result<(), TerminalError> {
        let removed = {
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            map.remove(session_id)
        };
        let Some(rec) = removed else {
            return Err(TerminalError::SessionNotFound {
                session_id: session_id.to_string(),
            });
        };
        let res = rec.process.terminate();
        let event = rec.audit_event(
            TerminalAuditKind::Closed,
            "closed by request",
            self.clock.now_unix_ms(),
        );
        self.record_audit(event);
        res
    }

    /// The process of every shell that still runs.
    pub fn shells(&self) -> Vec<u32> {
        let map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let runs = |rec: &&SessionRecord| rec.process.exit_code().is_none();
        map.values().filter(runs).filter_map(|rec| rec.process.process_id()).collect()
    }

    /// List all currently tracked sessions, ordered deterministically by creation time and ID.
    pub fn list_sessions(&self) -> Vec<SessionSummary> {
        let now = self.clock.now();
        let map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let mut summaries: Vec<SessionSummary> = map
            .values()
            .map(|rec| {
                let exit_code = rec.process.exit_code();
                SessionSummary {
                    session_id: rec.session_id.clone(),
                    actor: rec.actor.clone(),
                    shell: rec.shell.clone(),
                    command: rec.command.clone(),
                    cwd: rec.cwd.clone(),
                    cols: rec.cols,
                    rows: rec.rows,
                    attached: rec.attached,
                    exited: exit_code.is_some(),
                    exit_code,
                    created_at_ms: rec.created_at_ms,
                    idle_secs: now.saturating_duration_since(rec.last_activity).as_secs(),
                }
            })
            .collect();
        summaries.sort_by(|a, b| {
            a.created_at_ms
                .cmp(&b.created_at_ms)
                .then_with(|| a.session_id.cmp(&b.session_id))
        });
        summaries
    }

    /// Reap sessions whose unattached ticket has expired or whose inactivity exceeds
    /// `idle_timeout_secs`. Returns the IDs of all reaped sessions.
    pub fn reap_idle_sessions(&self) -> Vec<String> {
        let now = self.clock.now();
        let idle_limit = Duration::from_secs(self.config.idle_timeout_secs);
        let enforce_idle = self.config.idle_timeout_secs > 0;

        let reaped: Vec<(SessionRecord, &'static str)> = {
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            let mut expired_keys: Vec<(String, &'static str)> = Vec::new();
            for (id, rec) in map.iter() {
                if let TicketState::Pending { expires_at, .. } = &rec.ticket {
                    if now >= *expires_at {
                        expired_keys.push((id.clone(), "ticket expired before attach"));
                        continue;
                    }
                }
                if enforce_idle && now.saturating_duration_since(rec.last_activity) >= idle_limit {
                    expired_keys.push((id.clone(), "idle timeout reached"));
                }
            }
            let mut records = Vec::with_capacity(expired_keys.len());
            for (id, reason) in expired_keys {
                if let Some(rec) = map.remove(&id) {
                    records.push((rec, reason));
                }
            }
            records
        };

        let mut ids = Vec::with_capacity(reaped.len());
        let now_ms = self.clock.now_unix_ms();
        for (rec, reason) in reaped {
            let _ = rec.process.terminate();
            ids.push(rec.session_id.clone());
            self.record_audit(rec.audit_event(TerminalAuditKind::Expired, reason, now_ms));
        }
        ids.sort();
        ids
    }

    /// Terminate and remove every active session (for clean daemon shutdown).
    pub fn close_all(&self) {
        let drained: Vec<SessionRecord> = {
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            map.drain().map(|(_, rec)| rec).collect()
        };
        let now_ms = self.clock.now_unix_ms();
        for rec in drained {
            let _ = rec.process.terminate();
            self.record_audit(rec.audit_event(
                TerminalAuditKind::Closed,
                "closed on shutdown",
                now_ms,
            ));
        }
    }
}

impl Drop for TerminalManager {
    fn drop(&mut self) {
        self.close_all();
    }
}
