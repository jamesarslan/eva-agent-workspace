//! Interactive PTY terminal sessions, single-use WebSocket tickets, quick-command presets, and
//! wire protocol types for Eva.
//!
//! All code in this crate is safe Rust (`#![forbid(unsafe_code)]`). Operating system interactions
//! sit behind small traits ([`PtyBackend`], [`PtyProcess`], [`EnvProbe`], [`Clock`]) so unit tests
//! exercise every lifecycle path deterministically without spawning host shells.
#![forbid(unsafe_code)]

pub mod error;
pub mod policy;
pub mod protocol;
pub mod pty;
pub mod session;

pub use error::TerminalError;
pub use policy::{
    resolve_cwd, resolve_cwd_with_probe, resolve_shell, resolve_shell_with_probe, sanitize_env,
    validate_shell_name, EnvProbe, OsEnvProbe, QuickCommand, QuickCommandInfo, TerminalConfig,
    DEFAULT_IDLE_TIMEOUT_SECS, DEFAULT_MAX_SESSIONS, DEFAULT_TICKET_TTL_SECS,
};
pub use protocol::{ClientFrame, PtySignal, ServerFrame, Utf8StreamDecoder};
pub use pty::{
    NativePtyBackend, PtyBackend, PtyEvent, PtyProcess, PtySize, PtySpawnSpec, PtySubscription,
    DEFAULT_COLS, DEFAULT_ROWS, MAX_COLS, MAX_PRE_ATTACH_BACKLOG_BYTES, MAX_ROWS, MIN_COLS,
    MIN_ROWS, OUTPUT_CHANNEL_CAPACITY,
};
pub use session::{
    constant_time_eq, AttachedSession, Clock, CreateSessionRequest, CreatedSession, FnAuditSink,
    NoopAuditSink, SessionSummary, SystemClock, TerminalAuditEvent, TerminalAuditKind,
    TerminalAuditSink, TerminalManager,
};
