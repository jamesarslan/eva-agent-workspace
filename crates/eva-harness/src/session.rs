//! Append-only JSONL session log that can be reloaded and continued.

use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::context::TokenEstimator;
use crate::error::HarnessError;
use crate::event::HarnessEvent;
use crate::message::Message;

/// A persisted summary covering a prefix of earlier session messages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSummary {
    /// Exclusive index into `Session::messages()` covered by this summary.
    pub covers_through_message: usize,
    /// Model-written plain summary of the covered turns.
    pub summary: String,
}

/// Summary metadata for a saved session on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    /// Session identifier (file stem without `.jsonl`).
    pub id: String,
    /// Workspace folder recorded when the session began, if present.
    pub workspace: Option<String>,
    /// Model name recorded when the session began, if present.
    pub model: Option<String>,
    /// Unix timestamp in milliseconds when the session began, if known.
    pub started_ms: Option<u64>,
    /// Unix timestamp in milliseconds of the last recorded activity (or file mtime).
    pub last_used_ms: u64,
    /// Number of conversation messages recorded in the session.
    pub message_count: usize,
    /// Shortened first user message, if any.
    pub title: Option<String>,
}

/// One line stored in a session JSONL file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "record", rename_all = "snake_case")]
pub enum SessionRecord {
    Header {
        timestamp_ms: u64,
        workspace: String,
        model: String,
    },
    Message {
        timestamp_ms: u64,
        message: Message,
    },
    Event {
        timestamp_ms: u64,
        event: HarnessEvent,
    },
    Summary {
        timestamp_ms: u64,
        covers_through_message: usize,
        summary: String,
    },
    ToolsLoaded {
        timestamp_ms: u64,
        names: Vec<String>,
    },
}

/// Persistent conversation session backed by an append-only JSONL file.
pub struct Session {
    id: String,
    path: PathBuf,
    file: File,
    workspace: Option<String>,
    model: Option<String>,
    started_ms: Option<u64>,
    last_used_ms: Option<u64>,
    messages: Vec<Message>,
    events: Vec<HarnessEvent>,
    summaries: Vec<SessionSummary>,
    effective_window: Option<usize>,
    loaded_tools: BTreeSet<String>,
    estimator: TokenEstimator,
    skill_warnings_emitted: bool,
}

impl Session {
    /// Start a new session in `dir` with the given identifier (`<dir>/<id>.jsonl`).
    ///
    /// If a session file with this id already exists, use [`Session::load`] instead.
    pub fn create(dir: impl AsRef<Path>, id: impl Into<String>) -> Result<Self, HarnessError> {
        let id = id.into();
        validate_session_id(&id)?;
        std::fs::create_dir_all(dir.as_ref())?;
        let path = dir.as_ref().join(format!("{id}.jsonl"));
        let file = OpenOptions::new()
            .create_new(true)
            .append(true)
            .open(&path)
            .map_err(|e| {
                HarnessError::Session(format!("cannot create session '{}': {e}", path.display()))
            })?;
        Ok(Self {
            id,
            path,
            file,
            workspace: None,
            model: None,
            started_ms: None,
            last_used_ms: None,
            messages: Vec::new(),
            events: Vec::new(),
            summaries: Vec::new(),
            effective_window: None,
            loaded_tools: BTreeSet::new(),
            estimator: TokenEstimator::new(),
            skill_warnings_emitted: false,
        })
    }

    /// Start a new session in `dir` and record its workspace, model, and start time
    /// as the opening `Header` record in the session file.
    pub fn create_with_metadata(
        dir: impl AsRef<Path>,
        id: impl Into<String>,
        workspace: impl Into<String>,
        model: impl Into<String>,
    ) -> Result<Self, HarnessError> {
        let mut session = Self::create(dir, id)?;
        let workspace = workspace.into();
        let model = model.into();
        let ts = now_ms();
        let record = SessionRecord::Header {
            timestamp_ms: ts,
            workspace: workspace.clone(),
            model: model.clone(),
        };
        session.write_record(&record)?;
        session.workspace = Some(workspace);
        session.model = Some(model);
        session.started_ms = Some(ts);
        session.last_used_ms = Some(ts);
        Ok(session)
    }

    /// Load an existing session `<dir>/<id>.jsonl` so it can be inspected and continued.
    pub fn load(dir: impl AsRef<Path>, id: &str) -> Result<Self, HarnessError> {
        validate_session_id(id)?;
        let path = dir.as_ref().join(format!("{id}.jsonl"));
        Self::load_file(path)
    }

    /// Load an existing session directly from its JSONL file path.
    pub fn load_file(path: impl AsRef<Path>) -> Result<Self, HarnessError> {
        let path = path.as_ref().to_path_buf();
        let id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or_else(|| {
                HarnessError::Session(format!("invalid session file name '{}'", path.display()))
            })?
            .to_string();

        let reader_file = File::open(&path).map_err(|e| {
            HarnessError::Session(format!("cannot open session '{}': {e}", path.display()))
        })?;

        let mut workspace = None;
        let mut model = None;
        let mut started_ms: Option<u64> = None;
        let mut last_used_ms: Option<u64> = None;
        let mut messages = Vec::new();
        let mut events = Vec::new();
        let mut summaries = Vec::new();
        let mut effective_window = None;
        let mut loaded_tools = BTreeSet::new();

        for (idx, line_res) in BufReader::new(reader_file).lines().enumerate() {
            let line = line_res.map_err(|e| {
                HarnessError::Session(format!(
                    "failed reading session '{}' line {}: {e}",
                    path.display(),
                    idx + 1
                ))
            })?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let record: SessionRecord = serde_json::from_str(trimmed).map_err(|e| {
                HarnessError::Session(format!(
                    "invalid record in session '{}' line {}: {e}",
                    path.display(),
                    idx + 1
                ))
            })?;
            let ts = record.timestamp_ms();
            if started_ms.is_none() {
                started_ms = Some(ts);
            }
            last_used_ms = Some(last_used_ms.map_or(ts, |prev| prev.max(ts)));

            match record {
                SessionRecord::Header {
                    workspace: ws,
                    model: m,
                    ..
                } => {
                    workspace = Some(ws);
                    model = Some(m);
                }
                SessionRecord::Message { message, .. } => messages.push(message),
                SessionRecord::Event { event, .. } => {
                    if let HarnessEvent::ContextWindowLowered { new_window, .. } = &event {
                        effective_window = Some(*new_window);
                    }
                    events.push(event);
                }
                SessionRecord::Summary {
                    covers_through_message,
                    summary,
                    ..
                } => {
                    summaries.push(SessionSummary {
                        covers_through_message,
                        summary,
                    });
                }
                SessionRecord::ToolsLoaded { names, .. } => {
                    for name in names {
                        loaded_tools.insert(name);
                    }
                }
            }
        }

        let file = OpenOptions::new()
            .append(true)
            .open(&path)
            .map_err(|e| {
                HarnessError::Session(format!(
                    "cannot open session '{}' for append: {e}",
                    path.display()
                ))
            })?;

        Ok(Self {
            id,
            path,
            file,
            workspace,
            model,
            started_ms,
            last_used_ms,
            messages,
            events,
            summaries,
            effective_window,
            loaded_tools,
            estimator: TokenEstimator::new(),
            skill_warnings_emitted: false,
        })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Workspace folder recorded in the session header, if present.
    pub fn workspace(&self) -> Option<&str> {
        self.workspace.as_deref()
    }

    /// Model name recorded in the session header, if present.
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    /// Unix timestamp in milliseconds when the session began, if any record exists.
    pub fn started_ms(&self) -> Option<u64> {
        self.started_ms
    }

    /// Unix timestamp in milliseconds of the last record written to this session.
    pub fn last_used_ms(&self) -> Option<u64> {
        self.last_used_ms
    }

    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    /// Refresh the instructions used for this run only. The append-only file
    /// and the message positions referenced by existing summaries stay intact.
    pub fn refresh_system_prompt(&mut self, prompt: &str) {
        if let Some(Message::System { content }) = self.messages.first_mut() {
            prompt.clone_into(content);
        }
    }

    pub fn events(&self) -> &[HarnessEvent] {
        &self.events
    }

    /// All summaries recorded in this session, oldest first.
    pub fn summaries(&self) -> &[SessionSummary] {
        &self.summaries
    }

    /// Most recent summary recorded in this session, if any.
    pub fn latest_summary(&self) -> Option<&SessionSummary> {
        self.summaries.last()
    }

    /// Lowered context window learned during this session, if any.
    pub fn effective_window(&self) -> Option<usize> {
        self.effective_window
    }

    /// Names of listed tools that have been loaded in this session.
    pub fn loaded_tools(&self) -> &BTreeSet<String> {
        &self.loaded_tools
    }

    /// Running token estimator calibrated from server-reported usage.
    pub fn estimator(&self) -> &TokenEstimator {
        &self.estimator
    }

    /// Mutable access to the session's running token estimator.
    pub fn estimator_mut(&mut self) -> &mut TokenEstimator {
        &mut self.estimator
    }

    pub(crate) fn skill_warnings_emitted(&self) -> bool {
        self.skill_warnings_emitted
    }

    pub(crate) fn mark_skill_warnings_emitted(&mut self) {
        self.skill_warnings_emitted = true;
    }

    /// Append a message to the JSONL file and in-memory transcript.
    pub fn append_message(&mut self, message: Message) -> Result<(), HarnessError> {
        let ts = now_ms();
        let record = SessionRecord::Message {
            timestamp_ms: ts,
            message: message.clone(),
        };
        self.write_record(&record)?;
        self.record_timestamp(ts);
        self.messages.push(message);
        Ok(())
    }

    /// Append an event to the JSONL file and in-memory event log.
    pub fn append_event(&mut self, event: HarnessEvent) -> Result<(), HarnessError> {
        if let HarnessEvent::ContextWindowLowered { new_window, .. } = &event {
            self.effective_window = Some(*new_window);
        }
        let ts = now_ms();
        let record = SessionRecord::Event {
            timestamp_ms: ts,
            event: event.clone(),
        };
        self.write_record(&record)?;
        self.record_timestamp(ts);
        self.events.push(event);
        Ok(())
    }

    /// Append a summary record to the JSONL file and in-memory summary list.
    pub fn append_summary(
        &mut self,
        covers_through_message: usize,
        summary: impl Into<String>,
    ) -> Result<(), HarnessError> {
        let summary = summary.into();
        let ts = now_ms();
        let record = SessionRecord::Summary {
            timestamp_ms: ts,
            covers_through_message,
            summary: summary.clone(),
        };
        self.write_record(&record)?;
        self.record_timestamp(ts);
        self.summaries.push(SessionSummary {
            covers_through_message,
            summary,
        });
        Ok(())
    }

    /// Persist that listed tools were loaded in this session.
    pub fn mark_tools_loaded(&mut self, names: Vec<String>) -> Result<(), HarnessError> {
        let new_names: Vec<String> = names
            .into_iter()
            .filter(|n| !self.loaded_tools.contains(n))
            .collect();
        if new_names.is_empty() {
            return Ok(());
        }
        let ts = now_ms();
        let record = SessionRecord::ToolsLoaded {
            timestamp_ms: ts,
            names: new_names.clone(),
        };
        self.write_record(&record)?;
        self.record_timestamp(ts);
        for name in new_names {
            self.loaded_tools.insert(name);
        }
        Ok(())
    }

    fn record_timestamp(&mut self, ts: u64) {
        if self.started_ms.is_none() {
            self.started_ms = Some(ts);
        }
        self.last_used_ms = Some(self.last_used_ms.map_or(ts, |prev| prev.max(ts)));
    }

    fn write_record(&mut self, record: &SessionRecord) -> Result<(), HarnessError> {
        let mut line = serde_json::to_string(record)?;
        line.push('\n');
        self.file.write_all(line.as_bytes()).map_err(|e| {
            HarnessError::Session(format!(
                "failed writing to session '{}': {e}",
                self.path.display()
            ))
        })?;
        self.file.flush().map_err(|e| {
            HarnessError::Session(format!(
                "failed flushing session '{}': {e}",
                self.path.display()
            ))
        })?;
        Ok(())
    }
}

impl SessionRecord {
    fn timestamp_ms(&self) -> u64 {
        match self {
            SessionRecord::Header { timestamp_ms, .. }
            | SessionRecord::Message { timestamp_ms, .. }
            | SessionRecord::Event { timestamp_ms, .. }
            | SessionRecord::Summary { timestamp_ms, .. }
            | SessionRecord::ToolsLoaded { timestamp_ms, .. } => *timestamp_ms,
        }
    }
}

/// List all saved sessions in `dir`, newest first.
///
/// Only `.jsonl` files are read; other files (such as legacy side files) are ignored.
/// Returns an empty list if `dir` does not exist yet.
pub fn list_sessions(dir: impl AsRef<Path>) -> Result<Vec<SessionInfo>, HarnessError> {
    let entries = match std::fs::read_dir(dir.as_ref()) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(HarnessError::Io(e)),
    };

    let mut items = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        if let Ok(info) = inspect_session_file(&path) {
            items.push(info);
        }
    }

    items.sort_by(|a, b| {
        b.last_used_ms
            .cmp(&a.last_used_ms)
            .then_with(|| b.id.cmp(&a.id))
    });
    Ok(items)
}

/// Find the most recently used session in `dir` whose recorded workspace matches `workspace`.
pub fn find_latest_session(
    dir: impl AsRef<Path>,
    workspace: impl AsRef<Path>,
) -> Result<Option<SessionInfo>, HarnessError> {
    let raw = workspace.as_ref().to_string_lossy().into_owned();
    let canonical = std::fs::canonicalize(workspace.as_ref())
        .ok()
        .map(|p| p.to_string_lossy().into_owned());

    let sessions = list_sessions(dir)?;
    Ok(sessions.into_iter().find(|info| {
        let Some(ws) = info.workspace.as_deref() else {
            return false;
        };
        ws == raw || canonical.as_deref() == Some(ws)
    }))
}

fn inspect_session_file(path: &Path) -> Result<SessionInfo, HarnessError> {
    let id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| {
            HarnessError::Session(format!("invalid session file name '{}'", path.display()))
        })?
        .to_string();

    let file = File::open(path).map_err(|e| {
        HarnessError::Session(format!("cannot open session '{}': {e}", path.display()))
    })?;

    let mut workspace = None;
    let mut model = None;
    let mut started_ms: Option<u64> = None;
    let mut last_used_ms: Option<u64> = None;
    let mut message_count = 0usize;
    let mut title: Option<String> = None;

    for (idx, line_res) in BufReader::new(file).lines().enumerate() {
        let line = line_res.map_err(|e| {
            HarnessError::Session(format!(
                "failed reading session '{}' line {}: {e}",
                path.display(),
                idx + 1
            ))
        })?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let record: SessionRecord = serde_json::from_str(trimmed).map_err(|e| {
            HarnessError::Session(format!(
                "invalid record in session '{}' line {}: {e}",
                path.display(),
                idx + 1
            ))
        })?;
        let ts = record.timestamp_ms();
        if started_ms.is_none() {
            started_ms = Some(ts);
        }
        last_used_ms = Some(last_used_ms.map_or(ts, |prev| prev.max(ts)));

        match record {
            SessionRecord::Header {
                workspace: ws,
                model: m,
                ..
            } => {
                workspace = Some(ws);
                model = Some(m);
            }
            SessionRecord::Message { message, .. } => {
                message_count += 1;
                if title.is_none() {
                    if let Message::User { content } = message {
                        title = shorten_title(&content, 60);
                    }
                }
            }
            SessionRecord::Event { .. }
            | SessionRecord::Summary { .. }
            | SessionRecord::ToolsLoaded { .. } => {}
        }
    }

    let fallback_ms = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    Ok(SessionInfo {
        id,
        workspace,
        model,
        started_ms,
        last_used_ms: last_used_ms.unwrap_or(fallback_ms),
        message_count,
        title,
    })
}

fn shorten_title(text: &str, max_chars: usize) -> Option<String> {
    let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let count = collapsed.chars().count();
    if count <= max_chars {
        return Some(collapsed);
    }
    let keep = max_chars.saturating_sub(3);
    let prefix: String = collapsed.chars().take(keep).collect();
    Some(format!("{}...", prefix.trim_end()))
}

fn validate_session_id(id: &str) -> Result<(), HarnessError> {
    if id.is_empty()
        || id.contains('/')
        || id.contains('\\')
        || id.contains("..")
        || id.chars().any(char::is_control)
    {
        return Err(HarnessError::Session(format!(
            "invalid session id '{id}'"
        )));
    }
    Ok(())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
