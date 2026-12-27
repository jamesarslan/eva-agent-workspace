//! Append-only JSONL session log that can be reloaded and continued.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::context::{ContinuityIndex, RequestCount, SentBack, TokenEstimator};
use crate::error::HarnessError;
use crate::event::{HarnessEvent, StopReason};
use crate::message::Message;
use crate::tool::ToolSpec;
use crate::tools::shell::{saved_event, saved_message, saved_name};
use log::Log;

mod log;

fn is_false(value: &bool) -> bool {
    !*value
}

/// A persisted summary covering a prefix of earlier session messages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSummary {
    /// Exclusive index into `Session::messages()` covered by this summary.
    pub covers_through_message: usize,
    /// Model-written plain summary of the covered turns.
    pub summary: String,
    /// Whether this summary also stands in for an oversized first user message.
    #[serde(default, skip_serializing_if = "is_false")]
    pub includes_first: bool,
}

/// Results before `through_message` are sent as shorter copies, so that the request keeps its
/// beginning from one step to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShortenedResults {
    /// Exclusive index into `Session::messages()`.
    pub through_message: usize,
    /// About how many characters of each result stay.
    pub keep_chars: usize,
}

mod hold;
mod parts;
pub use parts::Parts;
pub(crate) use hold::BESIDE;
pub use hold::{beside, delete_beside, glance, hold, holder, keep_beside, name_session, named_copy, session_name, Glance, Held, InUse};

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

/// The rules of a folder, as the model got them under a result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderRules {
    /// The index of the message with that result.
    pub message: usize,
    /// The file they are from, as a path in the workspace.
    pub file: String,
    /// Empty when the result itself was the file.
    pub text: String,
}

/// One line stored in a session JSONL file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "record", rename_all = "snake_case")]
pub enum SessionRecord {
    Header {
        timestamp_ms: u64,
        workspace: String,
        model: String,
        /// How to reach the model again, by name. Files written before this was kept have none.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        settings: BTreeMap<String, String>,
    },
    Message {
        timestamp_ms: u64,
        message: Message,
        /// What the server counted for the request before this message.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        counted: Option<RequestCount>,
    },
    Event {
        timestamp_ms: u64,
        event: HarnessEvent,
    },
    Summary {
        timestamp_ms: u64,
        covers_through_message: usize,
        summary: String,
        #[serde(default, skip_serializing_if = "is_false")]
        includes_first: bool,
    },
    ResultsShortened {
        timestamp_ms: u64,
        through_message: usize,
        keep_chars: usize,
    },
    ToolsLoaded {
        timestamp_ms: u64,
        names: Vec<String>,
        /// A record that Eva 0.24.1 would refuse, with the whole file. It ignores this field, and
        /// loading no tools does nothing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        also: Option<Value>,
    },
    FolderRules {
        timestamp_ms: u64,
        #[serde(flatten)]
        rules: FolderRules,
    },
    PicturesNotOpened {
        timestamp_ms: u64,
        #[serde(flatten)]
        pictures: NotOpened,
    },
    FileSeen {
        timestamp_ms: u64,
        path: PathBuf,
        sum: String,
    },
    /// The name of a copy, in front of its messages.
    Title {
        timestamp_ms: u64,
        title: String,
    },
}

/// Pictures that a model refused. The conversation goes on without them as long as it answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotOpened {
    /// `None` when the caller did not name the model.
    pub model: Option<String>,
    pub paths: Vec<PathBuf>,
}

/// Persistent conversation session backed by an append-only JSONL file.
pub struct Session {
    id: String,
    log: Log,
    workspace: Option<String>,
    model: Option<String>,
    settings: BTreeMap<String, String>,
    started_ms: Option<u64>,
    last_used_ms: Option<u64>,
    messages: Vec<Message>,
    /// Without the pieces of text and thinking. They are in the file, and their whole text is in
    /// the messages.
    events: Vec<HarnessEvent>,
    summaries: Vec<SessionSummary>,
    continuity: ContinuityIndex,
    shortened_results: Option<ShortenedResults>,
    folder_rules: Vec<FolderRules>,
    not_opened: Vec<NotOpened>,
    /// What each file held when the model last read or wrote it, as a checksum.
    files_seen: BTreeMap<PathBuf, String>,
    effective_window: Option<usize>,
    loaded_tools: BTreeSet<String>,
    estimator: TokenEstimator,
    /// The count that `estimator` goes by.
    counted: Option<RequestCount>,
    /// The estimate for instructions and tools, until the model that answers now has measured them.
    unmeasured: Option<usize>,
    /// Whether `counted` is new since the last message was saved.
    count_is_new: bool,
    /// The model that answers now, when the caller named it.
    answering: Option<String>,
    /// The name of the answer being written, for kept file changes. Never saved.
    answer: String,
    skill_warnings_emitted: bool,
    /// What the harness told the model during this turn, after how many messages. Never saved.
    notes: Vec<(usize, String)>,
}

impl Session {
    /// Start a new session in `dir` with the given identifier (`<dir>/<id>.jsonl`).
    ///
    /// If a session file with this id already exists, use [`Session::load`] instead.
    pub fn create(dir: impl AsRef<Path>, id: impl Into<String>) -> Result<Self, HarnessError> {
        let id = id.into();
        validate_session_id(&id)?;
        let log = Log::create(dir.as_ref().join(format!("{id}.jsonl")))?;
        Ok(Self {
            id,
            log,
            workspace: None,
            model: None,
            settings: BTreeMap::new(),
            started_ms: None,
            last_used_ms: None,
            messages: Vec::new(),
            events: Vec::new(),
            summaries: Vec::new(),
            continuity: ContinuityIndex::new(),
            shortened_results: None,
            folder_rules: Vec::new(),
            not_opened: Vec::new(),
            files_seen: BTreeMap::new(),
            effective_window: None,
            loaded_tools: BTreeSet::new(),
            estimator: TokenEstimator::new(),
            counted: None,
            unmeasured: None,
            count_is_new: false,
            answering: None,
            answer: String::new(),
            skill_warnings_emitted: false,
            notes: Vec::new(),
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
        let mut session = Self::create_in(dir, id, workspace)?;
        session.use_model(model, BTreeMap::new())?;
        Ok(session)
    }

    /// Start a new session for a workspace. Its header is written by [`Session::use_model`].
    pub fn create_in(
        dir: impl AsRef<Path>,
        id: impl Into<String>,
        workspace: impl Into<String>,
    ) -> Result<Self, HarnessError> {
        let mut session = Self::create(dir, id)?;
        session.workspace = Some(workspace.into());
        Ok(session)
    }

    /// Record the model that answers from now on, with what is needed to reach it again.
    pub fn use_model(
        &mut self,
        model: impl Into<String>,
        settings: BTreeMap<String, String>,
    ) -> Result<(), HarnessError> {
        let model = model.into();
        let ts = now_ms();
        self.write_record(&SessionRecord::Header {
            timestamp_ms: ts,
            workspace: self.workspace.clone().unwrap_or_default(),
            model: model.clone(),
            settings: settings.clone(),
        })?;
        self.model = Some(model);
        self.settings = settings;
        self.started_ms.get_or_insert(ts);
        self.last_used_ms = Some(ts);
        Ok(())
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
        Self::load_with(&path, |each| Log::read(path.clone(), each))
    }

    /// `read` gives every record to the function it gets.
    fn load_with(path: &Path, read: impl FnOnce(&mut dyn FnMut(SessionRecord)) -> Result<Log, HarnessError>) -> Result<Self, HarnessError> {
        let id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or_else(|| {
                HarnessError::Session(format!("invalid session file name '{}'", path.display()))
            })?
            .to_string();

        let mut workspace = None;
        let mut model = None;
        let mut settings = BTreeMap::new();
        let mut started_ms: Option<u64> = None;
        let mut last_used_ms: Option<u64> = None;
        let mut messages = Vec::new();
        let mut events = Vec::new();
        let mut summaries = Vec::new();
        let mut continuity = ContinuityIndex::new();
        let mut shortened_results = None;
        let mut folder_rules = Vec::new();
        let mut not_opened = Vec::new();
        let mut files_seen = BTreeMap::new();
        let mut effective_window = None;
        let mut loaded_tools = BTreeSet::new();
        let mut counted = None;

        let log = read(&mut |record| {
            let ts = record.timestamp_ms();
            if started_ms.is_none() {
                started_ms = Some(ts);
            }
            last_used_ms = Some(last_used_ms.map_or(ts, |prev| prev.max(ts)));

            match record {
                SessionRecord::Header {
                    workspace: ws,
                    model: m,
                    settings: kept,
                    ..
                } => {
                    workspace = Some(ws).filter(|w| !w.is_empty());
                    model = Some(m);
                    settings = kept;
                }
                SessionRecord::Message { message, counted: count, .. } => {
                    let msg = saved_message(message);
                    continuity.observe(messages.len(), &msg);
                    messages.push(msg);
                    if count.is_some() {
                        counted = count;
                    }
                }
                SessionRecord::Event { event, .. } => {
                    if let HarnessEvent::ContextWindowLowered { new_window, .. } = &event {
                        effective_window = Some(*new_window);
                    }
                    if !event.is_piece() {
                        events.push(saved_event(event));
                    }
                }
                SessionRecord::Summary {
                    covers_through_message,
                    summary,
                    includes_first,
                    ..
                } => {
                    summaries.push(SessionSummary {
                        covers_through_message,
                        summary,
                        includes_first,
                    });
                }
                SessionRecord::ResultsShortened { through_message, keep_chars, .. } => {
                    shortened_results = Some(ShortenedResults { through_message, keep_chars });
                }
                SessionRecord::FolderRules { rules, .. } => folder_rules.push(rules),
                SessionRecord::PicturesNotOpened { pictures, .. } => not_opened.push(pictures),
                SessionRecord::FileSeen { path, sum, .. } => {
                    files_seen.insert(path, sum);
                }
                SessionRecord::Title { .. } => {}
                SessionRecord::ToolsLoaded { names, .. } => {
                    loaded_tools.extend(names.into_iter().map(saved_name));
                }
            }
        })?;

        let mut estimator = TokenEstimator::new();
        if let Some(count) = &counted {
            estimator.follow(count);
        }

        Ok(Self {
            id,
            log,
            workspace,
            model,
            settings,
            started_ms,
            last_used_ms,
            messages,
            events,
            summaries,
            continuity,
            shortened_results,
            folder_rules,
            not_opened,
            files_seen,
            effective_window,
            loaded_tools,
            estimator,
            counted,
            unmeasured: None,
            count_is_new: false,
            answering: None,
            answer: String::new(),
            skill_warnings_emitted: false,
            notes: Vec::new(),
        })
    }

    /// Name the answer that the next turn belongs to, for kept file changes.
    pub fn answer_to(&mut self, name: &str) {
        self.answer = name.to_string();
    }

    pub(crate) fn answer(&self) -> &str {
        &self.answer
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// Whether all of it is in its file, so that somebody can go on with it later.
    pub fn is_saved(&self) -> bool {
        self.log.is_saved()
    }

    pub fn path(&self) -> &Path {
        self.log.path()
    }

    /// The folder for copies of the files that the person sent. It goes away with the session.
    pub fn sent_folder(&self) -> PathBuf {
        crate::saved_outputs::outputs_folder(self.path()).join("sent")
    }

    /// Workspace folder recorded in the session header, if present.
    pub fn workspace(&self) -> Option<&str> {
        self.workspace.as_deref()
    }

    /// Model name recorded in the session header, if present.
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    /// What was needed to reach the model, by name. Empty for older files.
    pub fn settings(&self) -> &BTreeMap<String, String> {
        &self.settings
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

    /// What happened in this session, without the pieces of text and thinking.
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

    pub(crate) fn continuity_index(&self) -> &ContinuityIndex {
        &self.continuity
    }

    /// Which old results are sent as shorter copies, if any.
    pub fn shortened_results(&self) -> Option<ShortenedResults> {
        self.shortened_results
    }

    /// Lowered context window learned during this session, if any.
    pub fn effective_window(&self) -> Option<usize> {
        self.effective_window
    }

    /// Get ready for the model that answers next. The window it starts with is the one the caller
    /// worked out: the one learned in this session may belong to another model or to a server that
    /// was restarted. What a server counted is kept as long as the same model answers.
    pub fn next_model(&mut self, model: &str) {
        self.effective_window = None;
        if self.counted.as_ref().is_some_and(|count| count.model.as_deref() != Some(model)) {
            self.unmeasured = self.counted.take().and_then(|count| count.instructions_raw).or(self.unmeasured);
            self.estimator = TokenEstimator::new();
        }
        self.answering = Some(model.to_owned());
    }

    /// Go by what the server counted for a request from now on. It is saved with the next message.
    /// `kept_thinking` is what the thinking of the running turn added to it, see
    /// `HarnessTuning::reasoning_back`.
    pub(crate) fn count_request(
        &mut self,
        messages: &[Message],
        tools: &[ToolSpec],
        sent_back: SentBack,
        kept_thinking: usize,
        reported: u64,
    ) {
        if reported == 0 {
            return;
        }
        let estimated = TokenEstimator::raw_estimate_request(messages, tools) + sent_back.all_tokens(messages) + kept_thinking;
        // A request without tools is one beside the chat, such as a summary: it says nothing about
        // the instructions of the chat.
        let (instructions, instructions_raw) = if tools.is_empty() {
            self.counted.as_ref().map_or((self.unmeasured, None), |prev| (prev.instructions, prev.instructions_raw))
        } else {
            let raw = TokenEstimator::raw_estimate_instructions(messages, tools);
            (self.measure_instructions(estimated, raw, reported), Some(raw))
        };
        let count = RequestCount {
            model: self.answering.clone(),
            estimated,
            reported,
            sent_back,
            instructions,
            instructions_raw,
        };
        self.estimator.follow(&count);
        self.counted = Some(count);
        self.count_is_new = true;
    }

    fn measure_instructions(&self, estimated: usize, instructions_raw: usize, reported: u64) -> Option<usize> {
        if instructions_raw == 0 || estimated == 0 {
            return Some(0);
        }
        let same_model = self.counted.as_ref().filter(|prev| prev.model == self.answering);
        if let Some(prev) = same_model {
            if let (Some(prev_inst), Some(prev_raw)) = (prev.instructions, prev.instructions_raw) {
                if prev_raw == instructions_raw {
                    return Some(prev_inst);
                }
                if prev_raw > 0 && estimated > instructions_raw.saturating_mul(2) {
                    let scaled = ((prev_inst as f64) * (instructions_raw as f64) / (prev_raw as f64)).round() as usize;
                    return Some(scaled.min(reported as usize));
                }
            }
        }
        let measured = ((reported as f64) * (instructions_raw as f64) / (estimated as f64)).round() as usize;
        Some(measured.min(reported as usize))
    }

    /// Names of listed tools that have been loaded in this session.
    pub fn loaded_tools(&self) -> &BTreeSet<String> {
        &self.loaded_tools
    }

    /// Token estimator that goes by the last count of the server.
    pub fn estimator(&self) -> &TokenEstimator {
        &self.estimator
    }

    pub(crate) fn skill_warnings_emitted(&self) -> bool {
        self.skill_warnings_emitted
    }

    pub(crate) fn mark_skill_warnings_emitted(&mut self) {
        self.skill_warnings_emitted = true;
    }

    pub(crate) fn notes(&self) -> &[(usize, String)] {
        &self.notes
    }

    pub(crate) fn add_note(&mut self, text: String) {
        self.notes.push((self.messages.len(), text));
    }

    /// Forget all notes but the first `count`.
    pub(crate) fn keep_notes(&mut self, count: usize) {
        self.notes.truncate(count);
    }

    /// Append a message to the JSONL file and in-memory transcript.
    pub fn append_message(&mut self, message: Message) -> Result<(), HarnessError> {
        let ts = now_ms();
        let record = SessionRecord::Message {
            timestamp_ms: ts,
            message: message.clone(),
            counted: self.counted.clone().filter(|_| self.count_is_new),
        };
        self.write_record(&record)?;
        self.count_is_new = false;
        self.record_timestamp(ts);
        self.continuity.observe(self.messages.len(), &message);
        self.messages.push(message);
        Ok(())
    }

    /// Append an event to the JSONL file and, when it is not a piece of text, to the in-memory
    /// event log.
    pub fn append_event(&mut self, event: HarnessEvent) -> Result<(), HarnessError> {
        if let HarnessEvent::ContextWindowLowered { new_window, .. } = &event {
            self.effective_window = Some(*new_window);
        }
        let ts = now_ms();
        let record = SessionRecord::Event { timestamp_ms: ts, event };
        self.write_record(&record)?;
        self.record_timestamp(ts);
        if let SessionRecord::Event { event, .. } = record {
            if !event.is_piece() {
                self.events.push(event);
            }
        }
        Ok(())
    }

    /// Append a summary record to the JSONL file and in-memory summary list.
    pub fn append_summary(
        &mut self,
        covers_through_message: usize,
        summary: impl Into<String>,
    ) -> Result<(), HarnessError> {
        self.append_summary_full(covers_through_message, summary, false)
    }

    /// Append a summary record, optionally replacing an oversized first user message as well.
    pub(crate) fn append_summary_full(
        &mut self,
        covers_through_message: usize,
        summary: impl Into<String>,
        includes_first: bool,
    ) -> Result<(), HarnessError> {
        let summary = summary.into();
        let ts = now_ms();
        let record = SessionRecord::Summary {
            timestamp_ms: ts,
            covers_through_message,
            summary: summary.clone(),
            includes_first,
        };
        self.write_record(&record)?;
        self.record_timestamp(ts);
        self.summaries.push(SessionSummary {
            covers_through_message,
            summary,
            includes_first,
        });
        Ok(())
    }

    /// Persist which old results are sent as shorter copies from now on.
    pub fn shorten_results(&mut self, shortened: ShortenedResults) -> Result<(), HarnessError> {
        let ts = now_ms();
        self.write_record(&SessionRecord::ResultsShortened {
            timestamp_ms: ts,
            through_message: shortened.through_message,
            keep_chars: shortened.keep_chars,
        })?;
        self.record_timestamp(ts);
        self.shortened_results = Some(shortened);
        Ok(())
    }

    pub(crate) fn folder_rules(&self) -> &[FolderRules] {
        &self.folder_rules
    }

    /// Persist the rules of a folder that the model gets from now on.
    pub(crate) fn add_folder_rules(&mut self, rules: FolderRules) -> Result<(), HarnessError> {
        let ts = now_ms();
        self.write_record(&SessionRecord::FolderRules { timestamp_ms: ts, rules: rules.clone() })?;
        self.record_timestamp(ts);
        self.folder_rules.push(rules);
        Ok(())
    }

    /// The checksum of a file when the model last read or wrote it.
    pub(crate) fn file_seen(&self, path: &Path) -> Option<&str> {
        self.files_seen.get(path).map(String::as_str)
    }

    pub(crate) fn files_seen(&self) -> impl Iterator<Item = (&PathBuf, &String)> {
        self.files_seen.iter()
    }

    pub(crate) fn saw_file(&mut self, path: PathBuf, sum: String) -> Result<(), HarnessError> {
        let ts = now_ms();
        self.write_record(&SessionRecord::FileSeen { timestamp_ms: ts, path: path.clone(), sum: sum.clone() })?;
        self.record_timestamp(ts);
        self.files_seen.insert(path, sum);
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
            also: None,
        };
        self.write_record(&record)?;
        self.record_timestamp(ts);
        for name in new_names {
            self.loaded_tools.insert(name);
        }
        Ok(())
    }

    /// Go on without these pictures while this model answers. It could not open them.
    pub(crate) fn leave_pictures_out(&mut self, paths: Vec<PathBuf>) -> Result<(), HarnessError> {
        let ts = now_ms();
        let pictures = NotOpened { model: self.answering.clone(), paths };
        self.write_record(&SessionRecord::PicturesNotOpened { timestamp_ms: ts, pictures: pictures.clone() })?;
        self.record_timestamp(ts);
        self.not_opened.push(pictures);
        Ok(())
    }

    /// The pictures that the model which answers now could not open.
    pub(crate) fn pictures_not_opened(&self) -> Vec<PathBuf> {
        self.not_opened.iter().filter(|pictures| pictures.model == self.answering).flat_map(|pictures| pictures.paths.clone()).collect()
    }

    /// Where the file ends now, for [`Session::back_to`].
    pub fn end(&self) -> Result<u64, HarnessError> {
        self.log.end()
    }

    /// Take back everything since `end`, such as a message that no model takes.
    pub fn back_to(&mut self, end: u64) -> Result<(), HarnessError> {
        self.log.back_to(end)?;
        let mut log = self.log.again();
        let path = self.path().to_path_buf();
        let before = Self::load_with(&path, |each| log.read_again(each).map(|()| log))?;
        *self = Self {
            workspace: self.workspace.take(),
            answering: self.answering.take(),
            answer: std::mem::take(&mut self.answer),
            ..before
        };
        Ok(())
    }

    /// What the person should know about the file of this conversation, once.
    pub(crate) fn news_of_the_file(&mut self) -> Option<String> {
        self.log.news()
    }

    fn record_timestamp(&mut self, ts: u64) {
        if self.started_ms.is_none() {
            self.started_ms = Some(ts);
        }
        self.last_used_ms = Some(self.last_used_ms.map_or(ts, |prev| prev.max(ts)));
    }

    fn write_record(&mut self, record: &SessionRecord) -> Result<(), HarnessError> {
        self.log.add(&record.line()?);
        Ok(())
    }
}

impl SessionRecord {
    /// Whether Eva 0.24.1 has a word for this record. A new kind of record or event is not known.
    fn known_before(&self) -> bool {
        match self {
            SessionRecord::Header { .. }
            | SessionRecord::Message { .. }
            | SessionRecord::Summary { .. }
            | SessionRecord::ToolsLoaded { .. } => true,
            SessionRecord::Event { event, .. } => {
                !matches!(event, HarnessEvent::TurnFinished { reason: StopReason::NoProgress, .. })
            }
            SessionRecord::ResultsShortened { .. } | SessionRecord::FolderRules { .. } | SessionRecord::PicturesNotOpened { .. } | SessionRecord::FileSeen { .. } | SessionRecord::Title { .. } => false,
        }
    }

    fn line(&self) -> Result<String, serde_json::Error> {
        if self.known_before() {
            return serde_json::to_string(self);
        }
        serde_json::to_string(&SessionRecord::ToolsLoaded {
            timestamp_ms: self.timestamp_ms(),
            names: Vec::new(),
            also: Some(serde_json::to_value(self)?),
        })
    }

    /// The record of one line. One that only a later Eva knows does nothing here.
    pub fn read(line: &str) -> Result<Self, serde_json::Error> {
        let mut record: Self = serde_json::from_str(line)?;
        if let SessionRecord::ToolsLoaded { also, .. } = &mut record {
            if let Some(Ok(later)) = also.take().map(serde_json::from_value) {
                return Ok(later);
            }
        }
        Ok(record)
    }

    fn timestamp_ms(&self) -> u64 {
        match self {
            SessionRecord::Header { timestamp_ms, .. }
            | SessionRecord::Message { timestamp_ms, .. }
            | SessionRecord::Event { timestamp_ms, .. }
            | SessionRecord::Summary { timestamp_ms, .. }
            | SessionRecord::ResultsShortened { timestamp_ms, .. }
            | SessionRecord::ToolsLoaded { timestamp_ms, .. }
            | SessionRecord::FolderRules { timestamp_ms, .. }
            | SessionRecord::PicturesNotOpened { timestamp_ms, .. }
            | SessionRecord::FileSeen { timestamp_ms, .. }
            | SessionRecord::Title { timestamp_ms, .. } => *timestamp_ms,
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
    // A chat that was opened and left without a message has nothing to go on with.
    Ok(sessions.into_iter().filter(|info| info.message_count > 0).find(|info| {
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
    let (mut title, mut copy): (Option<String>, Option<String>) = (None, None);

    log::read_lines(path, file, |record| {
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
                workspace = Some(ws).filter(|w| !w.is_empty());
                model = Some(m);
            }
            SessionRecord::Message { message, .. } => {
                if !message.is_from_eva() {
                    message_count += 1;
                }
                if title.is_none() && message.begins_job() {
                    if let Message::User { content, .. } = message {
                        title = copy.take().or_else(|| shorten_title(&content, 60));
                    }
                }
            }
            SessionRecord::Title { title: name, .. } if copy.is_none() => copy = Some(name),
            SessionRecord::Title { .. }
            | SessionRecord::Event { .. }
            | SessionRecord::Summary { .. }
            | SessionRecord::ResultsShortened { .. }
            | SessionRecord::ToolsLoaded { .. }
            | SessionRecord::FolderRules { .. }
            | SessionRecord::PicturesNotOpened { .. }
            | SessionRecord::FileSeen { .. } => {}
        }
    })?;

    let title = title.map(|first| hold::name_of(path).unwrap_or(first));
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

#[cfg(test)]
mod tests;
