//! Calls that repeat an earlier one: the same failure again, or the same text again.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::Value;

use super::teaching::cap_teaching_result;
use crate::approval::canonicalize_step_key;
use crate::context::{DO_SOMETHING_ELSE, SEND_AGAIN};
use crate::message::Message;
use crate::repair::{without_note, NOTE_START};
use crate::session::Session;
use crate::tools::edit::Edit;
use crate::tools::command::{is_from_a_program, RUN_COMMAND_NAME};
use crate::tools::fs::{asked, is_made_from_a_file, LineRange, TO_THE_END};
use crate::workspace::Workspace;

pub(super) const REPEATED_FAILURE_NOTICE: &str =
    "This exact call already failed the same way; change the arguments or try a different step instead of repeating it.";

/// In the place of a result when such a call comes once more. The one after it runs.
pub(super) const REFUSED_REPEAT: &str =
    "This exact call already failed the same way twice, so it was not tried again. Change the arguments or try a different step. If you expect another result now, send it once more and it will be tried.";

const UNCHANGED_NOTE: &str = "[note: unchanged since step";
const ALREADY_SHOWN: &str = "You already have ";
/// A shorter text is shown once more at once: a model that needs it would spend another step.
const WORTH_LEAVING_OUT: usize = 2_000;

/// What a tool returned, without what Eva added about a repeat. `None` when Eva left all of it out,
/// and for a failure that the model already knows.
pub(super) fn without_repeat_note(result: &str) -> Option<&str> {
    let known_failure = || [REPEATED_FAILURE_NOTICE, REFUSED_REPEAT].iter().any(|end| without_note(result).ends_with(end));
    if is_only_a_notice(result) || known_failure() {
        return None;
    }
    Some(result.split_once(UNCHANGED_NOTE).map_or(result, |(text, _)| text))
}

/// What a call brought, for whoever compares one step with the next, without Eva's own words about a
/// repeat. `None` when the call did not run.
pub(super) fn brought(result: &str) -> Option<&str> {
    let text = without_note(result);
    let text = text.strip_suffix(REPEATED_FAILURE_NOTICE).unwrap_or(text);
    (text != REFUSED_REPEAT).then(|| text.split_once(UNCHANGED_NOTE).map_or(text, |(text, _)| text).trim_end())
}

/// Whether a result only says that the model has it already.
pub(super) fn is_only_a_notice(result: &str) -> bool {
    result.starts_with(ALREADY_SHOWN) && [SEND_AGAIN, DO_SOMETHING_ELSE].iter().any(|end| result.ends_with(end))
}

/// The file, the asked lines, and whether lines were numbered.
type ReadKey = (PathBuf, LineRange, bool);
/// The tool name and its arguments in one fixed spelling.
pub(super) type CallKey = (String, String);

struct ReadRecord {
    /// Whether the result ended before the last asked line.
    cut: bool,
    last_shown_step: usize,
    /// Which message of the session holds the text.
    shown_at: usize,
    fingerprint: FileFingerprint,
    repeat_count: usize,
}

struct WrittenRecord {
    step: usize,
    fingerprint: FileFingerprint,
    /// The message with the call, when that call holds the whole text of the file.
    written_at: Option<usize>,
}

struct QueryRecord {
    last_shown_step: usize,
    shown_at: usize,
    write_epoch: u64,
    repeat_count: usize,
}

struct FailureRecord {
    last_error: String,
    same_error_count: usize,
    write_epoch: u64,
    shown_at: usize,
    /// The last call like this did not run, so the next one does.
    refused: bool,
}

/// "You already have …", said in one message of the session about the text in another.
struct Notice {
    said_at: usize,
    shown_at: usize,
    /// What to say in a request that no longer holds the whole text.
    once_shortened: String,
}

impl Notice {
    fn new(visible: &Visible<'_>, shown_at: usize, what: &str, step: usize) -> Self {
        Self {
            said_at: visible.next(),
            shown_at,
            once_shortened: format!(
                "You saw {what} in step {step}, but that result was shortened since to make room; ask for it again if you need it."
            ),
        }
    }
}

/// The results the model can read in full: those in its last request that were not shortened, and
/// those of the step that is running.
pub(super) struct Visible<'a> {
    request: &'a [Message],
    session: &'a [Message],
    /// Where the results of the running step begin in the session.
    step_start: usize,
}

impl<'a> Visible<'a> {
    pub(super) fn new(request: &'a [Message], session: &'a Session, step_start: usize) -> Self {
        Self { request, session: session.messages(), step_start }
    }

    pub(super) fn is_whole(&self, index: usize) -> bool {
        index >= self.step_start
            || self.session.get(index).is_some_and(|result| self.request.contains(result))
    }

    /// Whether that result was this text, apart from a note under it.
    fn was(&self, index: usize, text: &str) -> bool {
        let Some(Message::Tool { content, .. }) = self.session.get(index) else { return false };
        content.strip_prefix(text).is_some_and(|rest| {
            let note = rest.trim_start_matches('\n');
            rest.is_empty() || note.starts_with(UNCHANGED_NOTE) || note.starts_with(NOTE_START)
        })
    }

    /// Two writes can share a timestamp. Check a narrower read against the
    /// actual lines in the earlier result, without opening the file again.
    fn held_lines(&self, index: usize, offset: usize, text: &str) -> bool {
        let Some(Message::Tool { content, .. }) = self.session.get(index) else { return false };
        fn lines(result: &str) -> Option<(&str, &str)> {
            if is_made_from_a_file(result) {
                return None;
            }
            let (body, footer) = result.rsplit_once("\n[eva: lines ")?;
            let (_, total) = footer.lines().next()?.strip_suffix(']')?.split_once(" of ")?;
            total.parse::<usize>().ok()?;
            Some((body, total))
        }
        let (Some((before, old_total)), Some((now, total))) = (lines(content), lines(text)) else { return false };
        old_total == total && before.split('\n').skip(offset).take(now.split('\n').count()).eq(now.split('\n'))
    }

    /// The message with the calls of the running step.
    fn running_calls(&self) -> Option<usize> {
        self.session[..self.step_start].iter().rposition(|message| matches!(message, Message::Assistant { .. }))
    }

    /// Where the result of the running call will be.
    fn next(&self) -> usize {
        self.session.len()
    }
}

/// What this turn already tried, and what it already showed to the model.
#[derive(Default)]
pub(super) struct Repeats {
    /// Raised by every step that may have changed a file.
    write_epoch: u64,
    /// The launch itself completes synchronously. Its job continues outside this turn.
    handed_off: bool,
    /// Trying a new spelling of a blocked path is not a new source of files.
    failed_deliveries: u8,
    reads: HashMap<ReadKey, ReadRecord>,
    queries: HashMap<CallKey, QueryRecord>,
    /// Reads that were answered with "You already have …". The next one like it runs.
    pointed_back: HashMap<ReadKey, FileFingerprint>,
    written_files: HashMap<PathBuf, WrittenRecord>,
    failed_calls: HashMap<CallKey, FailureRecord>,
    /// Edits that put something beside a text that stays, so that they fit once more: the step, and
    /// the file right after it.
    additions: HashMap<CallKey, (usize, FileFingerprint)>,
    notices: Vec<Notice>,
    pub(super) repeated_reads: usize,
    pub(super) repeated_failures: usize,
}

impl Repeats {
    /// Hiding the tool also prevents additional calls in the same response.
    pub(super) fn pause_reason(&self, tool: &str) -> Option<&'static str> {
        match tool {
            "start_workbench_run" if self.handed_off =>
                Some("A job already started for this request. Use check_runs for its actual state and files. Wait for the owner's next message before starting another job."),
            "send_file" if self.failed_deliveries >= 3 =>
                Some("File delivery paused after three failures. Stop guessing paths. Check the job's outputs or ask the owner to attach the missing file."),
            _ => None,
        }
    }

    pub(super) fn note_delivery(&mut self, tool: &str, failed: bool) {
        match (tool, failed) {
            ("start_workbench_run", false) => self.handed_off = true,
            ("send_file", true) => self.failed_deliveries = self.failed_deliveries.saturating_add(1),
            ("send_file" | "write_file" | "edit_file", false) => self.failed_deliveries = 0,
            _ => {}
        }
    }

    /// Something other than a read ran, so files may have changed.
    pub(super) fn files_may_have_changed(&mut self) {
        self.write_epoch = self.write_epoch.saturating_add(1);
    }

    pub(super) fn note_written_file(&mut self, workspace: &Workspace, args: &Value, step: usize, visible: &Visible<'_>) {
        let Some(path) = named_file(workspace, args) else { return };
        let Some(fingerprint) = FileFingerprint::capture(&path) else { return };
        let as_sent = |text: &str| std::fs::read(&path).is_ok_and(|bytes| bytes == text.as_bytes());
        let whole = args["content"].as_str().is_some_and(as_sent);
        let written_at = visible.running_calls().filter(|_| whole);
        self.written_files.insert(path, WrittenRecord { step, fingerprint, written_at });
    }

    /// The last time the model wrote this file, when that was the text it reads now. It writes a
    /// notebook as JSON, and reads its cells.
    fn as_written(&self, path: &Path, now: &FileFingerprint, output: &str) -> Option<&WrittenRecord> {
        // After a large write there is no content hash. Show the first read
        // so later reads can be checked against its text.
        self.written_files.get(path).filter(|file| now.small_hash.is_some() && file.fingerprint == *now && !is_made_from_a_file(output))
    }

    /// Where the model still has the lines that `key` asks for, and since which step.
    fn has_already(&self, key: &ReadKey, now: &FileFingerprint, output: &str, visible: &Visible<'_>) -> Option<(usize, usize)> {
        let (path, range, numbered) = key;
        let written = self.as_written(path, now, output).filter(|_| !numbered);
        if let Some((at, step)) = written.and_then(|file| Some((file.written_at?, file.step))) {
            if visible.is_whole(at) {
                return Some((at, step));
            }
        }
        let holds = |outer: &LineRange| outer.0 <= range.0 && range.1 <= outer.1;
        let mut reads = self.reads.iter().filter(|((file, shown, numbers), read)| {
            let has_the_lines = || if shown == range {
                visible.was(read.shown_at, output)
            } else {
                !read.cut && holds(shown) && visible.held_lines(read.shown_at, range.0 - shown.0, output)
            };
            file == path && numbers == numbered && read.fingerprint == *now && has_the_lines()
        });
        reads.find(|(_, read)| visible.is_whole(read.shown_at)).map(|(_, read)| (read.shown_at, read.last_shown_step))
    }

    /// Leave long lines out of the output of `read_file` when the model still has them, and say
    /// how to get them all the same. Short ones only get a note, and from the third time on they
    /// are left out too.
    pub(super) fn note_read(
        &mut self,
        file: Option<PathBuf>,
        args: &Value,
        step: usize,
        visible: &Visible<'_>,
        output: &mut String,
    ) {
        let (Some(path), Some(raw_path)) = (file, args["path"].as_str()) else { return };
        let Some(fingerprint) = FileFingerprint::capture(&path) else { return };
        let Ok(range) = asked(args) else { return };
        let numbered = args.get("numbered").and_then(Value::as_bool).unwrap_or(false);
        let key = (path.clone(), range, numbered);
        if output.len() >= WORTH_LEAVING_OUT && self.pointed_back.get(&key) != Some(&fingerprint) {
            if let Some((at, since)) = self.has_already(&key, &fingerprint, output, visible) {
                self.repeated_reads += 1;
                let lines = match range {
                    (1, TO_THE_END) => String::new(),
                    (first, TO_THE_END) => format!(", lines {first}-,"),
                    (first, last) => format!(", lines {first}-{last},"),
                };
                let name = format!("{}{lines}", plain_path(raw_path));
                *output = format!("{ALREADY_SHOWN}{name} from step {since} and it has not changed{SEND_AGAIN}");
                self.notices.push(Notice::new(visible, at, &name, since));
                self.pointed_back.insert(key, fingerprint);
                return;
            }
        }
        let written_step = self.as_written(&path, &fingerprint, output).map(|file| file.step);

        let mut repeat_count = 1;
        if let Some(earlier) = self.reads.get_mut(&key).filter(|r| r.fingerprint == fingerprint && visible.was(r.shown_at, output)) {
            self.repeated_reads += 1;
            let shown = earlier.last_shown_step;
            if earlier.repeat_count >= 2 && visible.is_whole(earlier.shown_at) {
                let name = plain_path(raw_path);
                *output = format!(
                    "{ALREADY_SHOWN}{name} from step {shown} and it has not changed{DO_SOMETHING_ELSE}"
                );
                self.notices.push(Notice::new(visible, earlier.shown_at, name, shown));
                return;
            }
            append_note(output, &match written_step {
                Some(written) => format!(
                    "{UNCHANGED_NOTE} {shown}; this file was written in step {written} and that result already showed the lines]"
                ),
                None => format!("{UNCHANGED_NOTE} {shown}]"),
            });
            repeat_count = earlier.repeat_count + 1;
        } else if let Some(written) = written_step {
            self.repeated_reads += 1;
            append_note(output, &format!(
                "[note: this file was just written in step {written} and that result already showed the lines; unchanged since then]"
            ));
        }
        let shown_at = visible.next();
        let cut = output.lines().rev().take(4).any(|line| line.starts_with("[eva: ") && line.contains("; truncated"));
        self.reads.insert(key, ReadRecord { cut, last_shown_step: step, shown_at, fingerprint, repeat_count });
    }

    /// The same for `list_dir` and `search_files`.
    pub(super) fn note_query(
        &mut self,
        tool: &str,
        args: &Value,
        step: usize,
        visible: &Visible<'_>,
        output: &mut String,
    ) {
        let key = canonicalize_step_key(tool, args);
        let write_epoch = self.write_epoch;
        let mut repeat_count = 1;
        if let Some(earlier) = self
            .queries
            .get(&key)
            .filter(|q| q.write_epoch == write_epoch && visible.was(q.shown_at, output))
        {
            self.repeated_reads += 1;
            let shown = earlier.last_shown_step;
            if earlier.repeat_count >= 2 && visible.is_whole(earlier.shown_at) {
                let what = if tool == "list_dir" { "folder listing" } else { "search result" };
                *output = format!(
                    "{ALREADY_SHOWN}this {what} from step {shown} and nothing has changed{DO_SOMETHING_ELSE}"
                );
                let what = format!("this {what}");
                self.notices.push(Notice::new(visible, earlier.shown_at, &what, shown));
                return;
            }
            append_note(output, &format!("{UNCHANGED_NOTE} {shown}]"));
            repeat_count = earlier.repeat_count + 1;
        }
        let shown_at = visible.next();
        self.queries.insert(key, QueryRecord { last_shown_step: step, shown_at, write_epoch, repeat_count });
    }

    /// Room is made after a notice was written, so its text may be gone from this request.
    /// Say so instead of claiming that the model still has it.
    pub(super) fn correct_notices(&self, session: &[Message], request: &mut [Message]) {
        for notice in &self.notices {
            let (Some(said), Some(text)) = (session.get(notice.said_at), session.get(notice.shown_at)) else {
                continue;
            };
            if request.contains(text) {
                continue;
            }
            for message in request.iter_mut().filter(|message| *message == said) {
                if let Message::Tool { content, .. } = message {
                    *content = notice.once_shortened.as_str().into();
                }
            }
        }
    }

    /// Whether this call is left undone: it failed twice in the same way, no file changed since,
    /// and the model can still read why. Never twice in a row: what it depends on may lie outside,
    /// where Eva sees no change.
    pub(super) fn refuses(&mut self, key: &CallKey, visible: &Visible<'_>) -> bool {
        let write_epoch = self.write_epoch;
        let Some(record) = self.failed_calls.get_mut(key) else { return false };
        record.refused = !record.refused
            && record.same_error_count >= 2
            && record.write_epoch == write_epoch
            && visible.is_whole(record.shown_at);
        self.repeated_failures += usize::from(record.refused);
        record.refused
    }

    /// Remember a failure. The second one like it says so. Long output counts as the same when
    /// it begins the same: its end often holds a time that differs in every run.
    pub(super) fn record_failure(
        &mut self,
        key: CallKey,
        error: String,
        window_tokens: usize,
        visible: &Visible<'_>,
    ) -> String {
        let last_error = cap_teaching_result(error.clone(), window_tokens);
        let write_epoch = self.write_epoch;
        let earlier = self
            .failed_calls
            .get(&key)
            .filter(|r| r.write_epoch == write_epoch && r.last_error == last_error)
            .map_or(0, |r| r.same_error_count);
        let same_error_count = earlier.saturating_add(1);
        let shown_at = visible.next();
        self.failed_calls
            .insert(key, FailureRecord { last_error, same_error_count, write_epoch, shown_at, refused: false });
        if earlier == 0 {
            return error;
        }
        self.repeated_failures += 1;
        format!("{error}\n{REPEATED_FAILURE_NOTICE}")
    }

    /// A command can change files and then fail. Other calls may now end differently, but the
    /// same command right after itself is still a repeat.
    pub(super) fn failed_command_may_have_changed_files(&mut self, key: &CallKey, output: &str) {
        if !did_run(key, output) {
            return;
        }
        self.files_may_have_changed();
        if let Some(record) = self.failed_calls.get_mut(key) {
            record.write_epoch = self.write_epoch;
        }
    }

    /// Remember an edit that would fit again although it was made.
    pub(super) fn note_edit(&mut self, key: &CallKey, workspace: &Workspace, args: &Value, step: usize) {
        if !Edit::of(args).is_some_and(|edit| edit.new_text != edit.old_text && edit.new_text.contains(edit.old_text)) {
            return;
        }
        if let Some(file) = named_file(workspace, args).and_then(|path| FileFingerprint::capture(&path)) {
            self.additions.insert(key.clone(), (step, file));
        }
    }

    /// Whether this same edit was made already and nobody touched the file since. The next one runs.
    pub(super) fn refuses_same_edit(&mut self, key: &CallKey, workspace: &Workspace, args: &Value) -> Option<String> {
        let (step, file) = self.additions.remove(key)?;
        let now = named_file(workspace, args).and_then(|path| FileFingerprint::capture(&path))?;
        file.same_text(&now).then(|| {
            format!("This exact edit was already made in step {step}, so it was not made again. If the text is to be there twice, send it once more.")
        })
    }

    pub(super) fn forget_failure(&mut self, key: &CallKey) {
        self.failed_calls.remove(key);
    }
}

/// The file in the workspace that `path` names.
pub(super) fn named_file(workspace: &Workspace, args: &Value) -> Option<PathBuf> {
    workspace.resolve_existing(args["path"].as_str()?).ok()
}

/// Whether a failed command ran at all. `run_command` says how a command ended, and anything else
/// it says is about one that was never started. Nobody knows this of other tools.
fn did_run((tool, _): &CallKey, output: &str) -> bool {
    tool != RUN_COMMAND_NAME || is_from_a_program(output)
}

fn plain_path(raw: &str) -> &str {
    let trimmed = raw.trim();
    match trimmed.strip_prefix("./").unwrap_or(trimmed) {
        "" => "this file",
        path => path,
    }
}

fn append_note(output: &mut String, note: &str) {
    if !output.is_empty() && !output.ends_with('\n') {
        output.push('\n');
    }
    output.push_str(note);
    output.push('\n');
}

const SMALL_FILE_HASH_LIMIT: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FileFingerprint {
    len: u64,
    modified: Option<SystemTime>,
    changed: Option<(i64, i64)>,
    small_hash: Option<u64>,
}

impl FileFingerprint {
    /// Whether a file that was saved in between still holds the same text. The time of a large
    /// file decides, because only small ones are read. Not the time that the system keeps: it also
    /// moves when a person only opens the file to look at it.
    pub(super) fn same_text(&self, later: &Self) -> bool {
        match (self.small_hash, later.small_hash) {
            (Some(before), Some(after)) => self.len == later.len && before == after,
            _ => (self.len, self.modified) == (later.len, later.modified),
        }
    }

    pub(super) fn capture(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        if !meta.is_file() {
            return None;
        }
        let len = meta.len();
        let modified = meta.modified().ok();
        let small_hash = if len <= SMALL_FILE_HASH_LIMIT {
            std::fs::read(path).ok().map(|bytes| fnv1a_64(&bytes))
        } else {
            None
        };
        Some(Self {
            len,
            modified,
            changed: changed(&meta),
            small_hash,
        })
    }
}

/// When the system last saw a change. A program can give a file its old time back, but not this one.
#[cfg(unix)]
fn changed(meta: &std::fs::Metadata) -> Option<(i64, i64)> {
    use std::os::unix::fs::MetadataExt;
    Some((meta.ctime(), meta.ctime_nsec()))
}

#[cfg(not(unix))]
fn changed(_: &std::fs::Metadata) -> Option<(i64, i64)> {
    None
}

pub(super) fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x00000100000001B3);
    }
    hash
}

pub(super) fn exact_call_key(tool_name: &str, args: &Value) -> CallKey {
    let mut buf = String::new();
    write_exact_canonical_json(args, &mut buf);
    (tool_name.to_string(), buf)
}

fn write_exact_canonical_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&n.to_string()),
        Value::String(s) => {
            if let Ok(encoded) = serde_json::to_string(s) {
                out.push_str(&encoded);
            }
        }
        Value::Array(items) => {
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_exact_canonical_json(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut sorted: BTreeMap<&str, &Value> = BTreeMap::new();
            for (k, v) in map {
                sorted.insert(k.as_str(), v);
            }
            out.push('{');
            for (idx, (k, v)) in sorted.into_iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                if let Ok(encoded) = serde_json::to_string(k) {
                    out.push_str(&encoded);
                }
                out.push(':');
                write_exact_canonical_json(v, out);
            }
            out.push('}');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_narrower_read_checks_the_lines_even_when_file_metadata_matches() {
        let messages = [Message::tool_result("first", "read_file", "a\nb\n\nc\n[eva: lines 8-11 of 20]\n", false)];
        let visible = Visible { request: &messages, session: &messages, step_start: 1 };
        let key = (PathBuf::from("a.txt"), (9, 10), false);
        let fingerprint = FileFingerprint { len: 90_000, modified: None, changed: None, small_hash: None };
        let mut turn = Repeats::default();
        turn.reads.insert((key.0.clone(), (8, 11), false), ReadRecord {
            cut: false, last_shown_step: 1, shown_at: 0, fingerprint: fingerprint.clone(), repeat_count: 1,
        });
        let held = |text| turn.has_already(&key, &fingerprint, text, &visible).is_some();
        assert!(held("b\n\n[eva: lines 9-10 of 20]\n"));
        assert!(!held("B\n\n[eva: lines 9-10 of 20]\n"));
        assert!(!held("b\n\n[eva: lines 9-10 of 21]\n"));
        assert!(!held("b\n[eva: lines 9-9 of 20; truncated]\n"));
        assert!(!held("a\nb\n[eva: lines 9-10 of 20]\n"));
    }

    #[test]
    fn a_handoff_and_repeated_file_failures_pause_only_the_relevant_actions() {
        let mut turn = super::Repeats::default();
        turn.note_delivery("start_workbench_run", true);
        assert!(turn.pause_reason("start_workbench_run").is_none());
        turn.note_delivery("start_workbench_run", false);
        assert!(turn.pause_reason("start_workbench_run").unwrap().contains("check_runs"));
        for _ in 0..3 {
            turn.note_delivery("send_file", true);
            turn.note_delivery("list_dir", false);
        }
        assert!(turn.pause_reason("send_file").is_some());
        assert!(turn.pause_reason("check_runs").is_none());
        turn.note_delivery("write_file", false);
        assert!(turn.pause_reason("send_file").is_none());
        assert!(super::Repeats::default().pause_reason("start_workbench_run").is_none());
    }

    #[test]
    fn only_a_command_that_ran_may_have_changed_files() {
        let command = ("run_command".to_string(), String::new());
        for ran in ["exit status: 1\n", "Command timed out after 5s.\n", "Command cancelled.\nhalf"] {
            assert!(did_run(&command, ran), "{ran}");
        }
        for never in ["failed to start 'x': No such file", "Command cancelled before starting.", "program must not be empty"] {
            assert!(!did_run(&command, never), "{never}");
        }
        assert!(did_run(&("other_command".to_string(), String::new()), "no idea"));
    }
}
