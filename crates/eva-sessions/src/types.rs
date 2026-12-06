use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Whether a session store belongs to the user's own tool account or to a workbench-managed slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StoreKind {
    Account,
    Workbench,
}

impl StoreKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Account => "account",
            Self::Workbench => "workbench",
        }
    }
}

impl fmt::Display for StoreKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One history store location on disk for a given agent tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreLocation {
    pub home: PathBuf,
    pub root: PathBuf,
    pub store: StoreKind,
}

/// Raw session metadata extracted by a single tool's history reader before ID and command enrichment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawSession {
    pub session: String,
    pub title: String,
    pub date: String,
    pub updated: String,
    pub path: String,
}

/// One earlier session listed for a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub harness: String,
    pub store: StoreKind,
    pub home: String,
    pub session: String,
    pub title: String,
    pub date: String,
    pub updated: String,
    pub path: String,
    pub command: String,
}

/// Who spoke in a recorded session turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TurnSpeaker {
    User,
    Assistant,
    System,
    Tool,
}

impl TurnSpeaker {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::System => "system",
            Self::Tool => "tool",
        }
    }
}

impl fmt::Display for TurnSpeaker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One turn read from a session transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub speaker: TurnSpeaker,
    pub text: String,
    pub timestamp: String,
}

/// Errors returned by session lookup, validation, resume argument building, and full-turn reading.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionError {
    InvalidProject(String),
    UnsupportedHarness(String),
    Unavailable(String),
    OutsideRoot(String),
    InvalidExport(String),
    Io(String),
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidProject(msg)
            | Self::UnsupportedHarness(msg)
            | Self::Unavailable(msg)
            | Self::OutsideRoot(msg)
            | Self::InvalidExport(msg)
            | Self::Io(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for SessionError {}
