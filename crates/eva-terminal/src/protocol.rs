//! Serializable WebSocket wire protocol frames and signal/UTF-8 helpers.

use serde::{Deserialize, Serialize};

use crate::error::TerminalError;

/// Signals a terminal client may send to a running PTY session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum PtySignal {
    /// Interrupt foreground job (`SIGINT` / Ctrl+C).
    SigInt,
    /// Graceful termination request (`SIGTERM`).
    SigTerm,
    /// Immediate termination (`SIGKILL`).
    SigKill,
    /// Controlling terminal hangup (`SIGHUP`).
    SigHup,
    /// Terminal quit (`SIGQUIT` / Ctrl+\).
    SigQuit,
    /// End-of-transmission (`EOF` / Ctrl+D).
    Eof,
}

impl PtySignal {
    /// Parse a signal name sent in [`ClientFrame::Signal`], case-insensitively.
    pub fn parse(raw: &str) -> Result<Self, TerminalError> {
        let normalized = raw.trim().to_ascii_uppercase();
        match normalized.as_str() {
            "SIGINT" | "INT" | "CTRL_C" | "CTRL-C" => Ok(PtySignal::SigInt),
            "SIGTERM" | "TERM" => Ok(PtySignal::SigTerm),
            "SIGKILL" | "KILL" => Ok(PtySignal::SigKill),
            "SIGHUP" | "HUP" => Ok(PtySignal::SigHup),
            "SIGQUIT" | "QUIT" => Ok(PtySignal::SigQuit),
            "EOF" | "EOT" | "CTRL_D" | "CTRL-D" => Ok(PtySignal::Eof),
            _ => Err(TerminalError::InvalidSignal(raw.trim().to_string())),
        }
    }

    /// Canonical wire name for this signal.
    pub fn as_str(self) -> &'static str {
        match self {
            PtySignal::SigInt => "SIGINT",
            PtySignal::SigTerm => "SIGTERM",
            PtySignal::SigKill => "SIGKILL",
            PtySignal::SigHup => "SIGHUP",
            PtySignal::SigQuit => "SIGQUIT",
            PtySignal::Eof => "EOF",
        }
    }
}

/// Frames sent from the browser / client to the daemon over the terminal stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientFrame {
    /// First message on a WebSocket connection: authenticates with the single-use ticket.
    Auth { ticket: String },
    /// UTF-8 input bytes (typed keys, ANSI sequences, or pasted text).
    Input { data: String },
    /// Resize the PTY to the given character grid dimensions.
    Resize { cols: u16, rows: u16 },
    /// Deliver a control signal by name (e.g. `"SIGINT"`, `"SIGTERM"`, `"EOF"`).
    Signal { name: String },
    /// Keepalive probe; daemon responds with [`ServerFrame::Pong`].
    Ping,
}

impl ClientFrame {
    /// Parse a JSON wire message from a client.
    pub fn from_json(raw: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(raw)
    }

    /// Serialize this frame to JSON text.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }
}

/// Frames sent from the daemon to the browser / client over the terminal stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerFrame {
    /// Sent once ticket authentication succeeds and the session is attached.
    Ready {
        session_id: String,
        cols: u16,
        rows: u16,
        shell: String,
        cwd: String,
    },
    /// Streamed PTY output text (ANSI escape sequences preserved).
    Output { data: String },
    /// Sent once the child process terminates.
    Exit { code: i32 },
    /// Plain-word error notice sent before or during a session.
    Error { message: String },
    /// Keepalive reply to [`ClientFrame::Ping`].
    Pong,
}

impl ServerFrame {
    /// Parse a JSON wire message from the server.
    pub fn from_json(raw: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(raw)
    }

    /// Serialize this frame to JSON text.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }
}

/// Stateful UTF-8 stream decoder that buffers incomplete trailing multi-byte sequences across
/// arbitrary PTY read boundaries so box-drawing glyphs and Unicode text are never torn apart.
#[derive(Debug, Default, Clone)]
pub struct Utf8StreamDecoder {
    pending: Vec<u8>,
}

impl Utf8StreamDecoder {
    /// Create a new empty decoder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Decode the next raw byte chunk into valid UTF-8, holding up to 3 trailing bytes if they
    /// form the prefix of an incomplete multi-byte UTF-8 code point.
    pub fn push(&mut self, chunk: &[u8]) -> String {
        if chunk.is_empty() {
            return String::new();
        }
        let mut combined;
        let slice: &[u8] = if self.pending.is_empty() {
            chunk
        } else {
            combined = std::mem::take(&mut self.pending);
            combined.extend_from_slice(chunk);
            &combined
        };

        let mut out = String::new();
        let mut cursor = slice;
        while !cursor.is_empty() {
            match std::str::from_utf8(cursor) {
                Ok(valid) => {
                    out.push_str(valid);
                    break;
                }
                Err(err) => {
                    let valid_up_to = err.valid_up_to();
                    if valid_up_to > 0 {
                        // Safety: `from_utf8` proved `cursor[..valid_up_to]` is valid UTF-8.
                        if let Ok(prefix) = std::str::from_utf8(&cursor[..valid_up_to]) {
                            out.push_str(prefix);
                        }
                    }
                    let rest = &cursor[valid_up_to..];
                    match err.error_len() {
                        Some(invalid_len) => {
                            out.push('\u{FFFD}');
                            cursor = &rest[invalid_len..];
                        }
                        None => {
                            // Incomplete sequence at the end of this chunk; save for next push.
                            self.pending.extend_from_slice(rest);
                            break;
                        }
                    }
                }
            }
        }
        out
    }

    /// Flush any leftover incomplete bytes at EOF as replacement characters.
    pub fn finish(&mut self) -> String {
        if self.pending.is_empty() {
            return String::new();
        }
        let leftover = std::mem::take(&mut self.pending);
        String::from_utf8_lossy(&leftover).into_owned()
    }
}
