//! Error types for Eva's interactive terminal library.

use std::fmt;

/// Errors returned by terminal session management, policy checks, and PTY I/O.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalError {
    /// The terminal feature is turned off in configuration.
    Disabled,
    /// The configured concurrent session cap has been reached.
    MaxSessionsReached { limit: usize },
    /// No active session matched the given identifier.
    SessionNotFound { session_id: String },
    /// The presented WebSocket ticket did not match the session's pending ticket.
    InvalidTicket,
    /// The session's one-time WebSocket ticket expired before use.
    TicketExpired,
    /// The session's one-time WebSocket ticket was already consumed.
    TicketAlreadyUsed,
    /// Terminal dimensions (`cols` or `rows`) were out of the supported range.
    InvalidDimensions { cols: u16, rows: u16 },
    /// Requested working directory is missing, not a folder, or malformed.
    InvalidCwd(String),
    /// Requested working directory escapes or sits outside the allowed roots.
    CwdNotAllowed(String),
    /// Requested shell name or path is empty or contains unsafe characters.
    InvalidShell(String),
    /// Requested quick-command preset identifier is not recognised.
    UnknownQuickCommand(String),
    /// Requested environment variable key or value is disallowed or malformed.
    InvalidEnvironment(String),
    /// Signal name is not supported.
    InvalidSignal(String),
    /// Session has already been closed or its process is no longer accepting input.
    SessionClosed,
    /// A predefined preset's helper program is not installed or could not be started.
    ProgramUnavailable { program: &'static str },
    /// Launching the requested command inside the PTY failed.
    CommandSpawnFailed,
    /// Spawning the PTY or child process failed.
    SpawnFailed(String),
    /// Reading, writing, resizing, or terminating the PTY failed.
    Io(String),
    /// The operating system random source failed while generating an ID or ticket.
    EntropyFailed(String),
}

impl TerminalError {
    /// Stable machine-readable error code for JSON responses and audit records.
    pub fn code(&self) -> &'static str {
        match self {
            TerminalError::Disabled => "terminal_disabled",
            TerminalError::MaxSessionsReached { .. } => "max_sessions_reached",
            TerminalError::SessionNotFound { .. } => "session_not_found",
            TerminalError::InvalidTicket => "invalid_ticket",
            TerminalError::TicketExpired => "ticket_expired",
            TerminalError::TicketAlreadyUsed => "ticket_already_used",
            TerminalError::InvalidDimensions { .. } => "invalid_dimensions",
            TerminalError::InvalidCwd(_) => "invalid_cwd",
            TerminalError::CwdNotAllowed(_) => "cwd_not_allowed",
            TerminalError::InvalidShell(_) => "invalid_shell",
            TerminalError::UnknownQuickCommand(_) => "unknown_quick_command",
            TerminalError::InvalidEnvironment(_) => "invalid_environment",
            TerminalError::InvalidSignal(_) => "invalid_signal",
            TerminalError::SessionClosed => "session_closed",
            TerminalError::ProgramUnavailable { .. } => "program_not_found",
            TerminalError::CommandSpawnFailed | TerminalError::SpawnFailed(_) => "spawn_failed",
            TerminalError::Io(_) => "io_error",
            TerminalError::EntropyFailed(_) => "entropy_failed",
        }
    }

    /// Suggested HTTP status code for daemon handlers mapping this error.
    pub fn http_status_code(&self) -> u16 {
        match self {
            TerminalError::Disabled | TerminalError::CwdNotAllowed(_) => 403,
            TerminalError::MaxSessionsReached { .. } => 429,
            TerminalError::SessionNotFound { .. }
            | TerminalError::ProgramUnavailable { .. } => 404,
            TerminalError::InvalidTicket | TerminalError::TicketExpired => 401,
            TerminalError::TicketAlreadyUsed | TerminalError::SessionClosed => 409,
            TerminalError::InvalidDimensions { .. }
            | TerminalError::InvalidCwd(_)
            | TerminalError::InvalidShell(_)
            | TerminalError::UnknownQuickCommand(_)
            | TerminalError::InvalidEnvironment(_)
            | TerminalError::InvalidSignal(_) => 400,
            TerminalError::CommandSpawnFailed
            | TerminalError::SpawnFailed(_)
            | TerminalError::Io(_)
            | TerminalError::EntropyFailed(_) => 500,
        }
    }
}

impl fmt::Display for TerminalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TerminalError::Disabled => {
                write!(f, "The web terminal is disabled in Eva's configuration.")
            }
            TerminalError::MaxSessionsReached { limit } => write!(
                f,
                "All {limit} terminal sessions are in use. Close a session before opening another."
            ),
            TerminalError::SessionNotFound { session_id } => {
                write!(f, "Terminal session `{session_id}` was not found.")
            }
            TerminalError::InvalidTicket => write!(f, "The terminal ticket is not valid."),
            TerminalError::TicketExpired => {
                write!(
                    f,
                    "The terminal ticket has expired. Start a new terminal session and try again."
                )
            }
            TerminalError::TicketAlreadyUsed => {
                write!(f, "That terminal ticket has already been used.")
            }
            TerminalError::InvalidDimensions { cols, rows } => write!(
                f,
                "Terminal size {cols}x{rows} is outside the allowed bounds."
            ),
            TerminalError::InvalidCwd(reason) => write!(f, "Invalid working directory: {reason}"),
            TerminalError::CwdNotAllowed(reason) => {
                write!(f, "Working directory is not allowed: {reason}")
            }
            TerminalError::InvalidShell(reason) => write!(f, "Invalid shell: {reason}"),
            TerminalError::UnknownQuickCommand(name) => {
                write!(f, "Unknown terminal quick command `{name}`.")
            }
            TerminalError::InvalidEnvironment(reason) => {
                write!(f, "Invalid terminal environment variable: {reason}")
            }
            TerminalError::InvalidSignal(name) => {
                write!(f, "Unsupported terminal signal `{name}`.")
            }
            TerminalError::SessionClosed => write!(f, "The terminal session is already closed."),
            TerminalError::ProgramUnavailable { program } => write!(
                f,
                "Eva could not start {program}. Check that it is installed and available to Eva."
            ),
            TerminalError::CommandSpawnFailed => {
                write!(f, "Could not start the terminal process.")
            }
            TerminalError::SpawnFailed(reason) => {
                write!(f, "Could not start the terminal process: {reason}")
            }
            TerminalError::Io(reason) => write!(f, "Terminal I/O error: {reason}"),
            TerminalError::EntropyFailed(reason) => {
                write!(f, "The computer's random source did not answer: {reason}")
            }
        }
    }
}

impl std::error::Error for TerminalError {}
