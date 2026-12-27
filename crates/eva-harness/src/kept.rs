//! Every change that a file tool makes goes through here, and what a command does to files. The file as it was is kept next to the
//! session, and the lines that changed are written down under the ID of the tool call.

mod checks;
mod command;
mod git;
mod last;
mod stand;
mod tested;
mod undo;

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

/// Serializes index writes when helpers run commands concurrently into the parent session's folder.
static INDEX_LOCK: Mutex<()> = Mutex::new(());

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::saved_outputs::create_private;
use crate::tool::ToolContext;
use crate::workspace::Workspace;

pub(crate) use command::BeforeCommand;
pub use command::BeforeTurn;
pub use last::{ChangedFile, LastChange, Tests};
use stand::Stand;
pub use undo::Back;

/// A larger file is changed, but not kept.
const LARGEST: u64 = 5 * 1024 * 1024;
/// More than this for one session, and the oldest go.
const MOST_BYTES: u64 = 100 * 1024 * 1024;
const MOST_CHANGES: usize = 2_000;
/// Rows that are written down for one change.
const MOST_ROWS: usize = 2_000;
/// Lines a side that are compared one by one. In a larger part all old lines go and all new come.
const MOST_COMPARED: usize = 2_000;
const INDEX: &str = "index.jsonl";

/// What a step did to a file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Change {
    /// The path as the person sees it.
    pub path: String,
    pub added: u32,
    pub removed: u32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub new_file: bool,
}

/// One line of a change: `+` came, `-` went, a space stands beside them. The number is that of the
/// new file, and of the old one for a line that went.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptRow {
    pub sign: char,
    pub line: u32,
    pub text: String,
}

/// What became of the file as it was.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Before {
    /// There was no file.
    Nothing,
    /// It is in the folder, under this number.
    Kept(u64),
    /// It was a link to this path.
    Link(#[serde(with = "stand::path_serde")] PathBuf),
    /// It was too large, or could not be kept.
    NotKept,
}

/// One change, as the index has it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptChange {
    pub number: u64,
    /// The message of the person that it belongs to, counted from 1.
    pub turn: u64,
    pub call: String,
    #[serde(with = "stand::path_serde")]
    pub file: PathBuf,
    pub change: Change,
    pub before: Before,
    /// Checksums of the file before and after. The first is empty when there was none.
    pub was: String,
    pub is: String,
    /// Bytes that the change takes in the folder.
    size: u64,
    /// A command did it, and no file tool.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_command: bool,
    /// Who may read and run the file before a command changed or deleted it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<u32>,
    /// The name of the answer that made this change, when the caller gave one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub answer: String,
    /// Rights of the file after a command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_after: Option<u32>,
    /// A command changed or created this file, and the person may have written it meanwhile. Nobody
    /// tells Eva who wrote.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub long: bool,
    /// Lines added and removed from the first change of this file in this turn up to here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub net: Option<(u32, u32)>,
    /// A reason to say beside the file.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// Whole sentences about what this command changed and Eva did not keep; on the last entry of
    /// that command.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missed: Vec<String>,
}

/// The rows of one change.
#[derive(Serialize, Deserialize)]
pub(super) struct Rows {
    pub(super) rows: Vec<KeptRow>,
    /// Rows that were left out.
    pub(super) more: usize,
}

/// The step that a tool runs in.
#[derive(Clone, Copy)]
pub struct StepOf<'a> {
    pub kept: &'a Kept,
    pub turn: u64,
    pub call: &'a str,
}

/// The changes of one session.
#[derive(Clone, Debug, Default)]
pub struct Kept {
    /// Without one, a change is only made and counted.
    folder: Option<PathBuf>,
    answer: String,
    copies: Arc<Mutex<command::Copies>>,
}

impl Kept {
    pub fn beside(session_file: &Path) -> Self {
        Self { folder: Some(folder(session_file)), answer: String::new(), copies: Arc::default() }
    }

    /// Name the answer that new changes belong to.
    pub fn for_answer(mut self, name: &str) -> Self {
        self.answer = name.into();
        self
    }

    /// Keep the file as it is, write `new` into it, and write down what changed. This is the only
    /// way a file tool writes. When the old file cannot be kept, the change is still made.
    pub fn write(&self, turn: u64, call: &str, path: &Path, shown: &str, new: &str) -> io::Result<Change> {
        let old = match Stand::at_max(path, LARGEST) {
            Ok(Some(Stand::Nothing)) => Some(None),
            Ok(Some(Stand::File(bytes, _))) => Some(Some(bytes)),
            Ok(None) => None,
            // A folder, link, pipe, or unreadable path: it can perhaps be written all the same.
            Ok(Some(Stand::Link(_) | Stand::Other)) | Err(_) => {
                return crate::in_place::write(path, new.as_bytes())
                    .map(|()| Change { path: shown.into(), ..Change::default() });
            }
        };
        let rows = match &old {
            Some(old) => rows(&String::from_utf8_lossy(old.as_deref().unwrap_or_default()), new),
            None => Vec::new(),
        };
        let count = |sign| rows.iter().filter(|row| row.sign == sign).count() as u32;
        let change = Change {
            path: shown.into(),
            added: count('+'),
            removed: count('-'),
            new_file: matches!(old, Some(None)),
        };
        let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let place = self.folder.as_ref().and_then(|folder| Some((folder, next(folder).ok()?)));
        let before = match (&old, &place) {
            (Some(None), _) => Before::Nothing,
            (Some(Some(bytes)), Some((folder, number))) if private(&folder.join(format!("{number}.before")), bytes).is_ok() => {
                Before::Kept(*number)
            }
            _ => Before::NotKept,
        };
        if let Err(why) = crate::in_place::write(path, new.as_bytes()) {
            if let (Before::Kept(number), Some((folder, _))) = (&before, &place) {
                let _ = std::fs::remove_file(folder.join(format!("{number}.before")));
            }
            return Err(why);
        }
        if let Some((folder, number)) = place {
            let more = rows.len().saturating_sub(MOST_ROWS);
            let rows = serde_json::to_vec(&Rows { rows: rows.into_iter().take(MOST_ROWS).collect(), more }).unwrap_or_default();
            let kept = match (&before, &old) {
                (Before::Kept(n), Some(Some(bytes))) if *n == number => bytes.len(),
                _ => 0,
            };
            let was = match &old {
                Some(Some(bytes)) => checksum(bytes),
                _ => String::new(),
            };
            let is = checksum(new.as_bytes());
            let new_stand = Stand::File(new.as_bytes().to_vec(), None);
            let mut entry = KeptChange {
                number,
                turn,
                call: call.into(),
                file: path.into(),
                change: change.clone(),
                before,
                was,
                is,
                size: (rows.len() + kept) as u64,
                by_command: false,
                mode: None,
                answer: self.answer.clone(),
                mode_after: None,
                long: false,
                net: None,
                note: String::new(),
                missed: Vec::new(),
            };
            let existing = index(folder);
            entry.net = net_for_entry(folder, &existing, &entry, Some(&new_stand));
            // The file is changed already. Without these it is only not remembered.
            let _ = private(&folder.join(format!("{number}.rows")), &rows).and_then(|()| remember(folder, vec![entry]));
        }
        Ok(change)
    }

    /// The changes that are still kept, the oldest first.
    pub fn changes(&self) -> Vec<KeptChange> {
        self.folder.as_deref().map(index).unwrap_or_default()
    }

    /// The lines that the last change of this call changed, and how many more there were.
    pub fn rows(&self, call: &str) -> Option<(Vec<KeptRow>, usize)> {
        let folder = self.folder.as_ref()?;
        let change = index(folder).into_iter().rev().find(|change| change.call == call)?;
        let text = std::fs::read(folder.join(format!("{}.rows", change.number))).ok()?;
        let Rows { rows, more } = serde_json::from_slice(&text).ok()?;
        Some((rows, more))
    }
}

/// Where the changes of the session in this file are kept.
pub(crate) fn folder(session_file: &Path) -> PathBuf {
    session_file.with_extension("before")
}

/// SHA-256 in small letters.
pub fn checksum(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(bytes)
}

fn raw_index(folder: &Path) -> Vec<KeptChange> {
    let text = std::fs::read_to_string(folder.join(INDEX)).unwrap_or_default();
    text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
}

/// Active changes in the index, excluding any already persisted in `undone.jsonl` (in case Eva
/// stopped between writing `undone.jsonl` and updating `index.jsonl`) and deduplicated by number.
fn index(folder: &Path) -> Vec<KeptChange> {
    let undone_nums = undo::undone_numbers(folder);
    let mut out: Vec<KeptChange> = Vec::new();
    for entry in raw_index(folder) {
        if undone_nums.contains(&entry.number) {
            continue;
        }
        if let Some(pos) = out.iter().position(|existing| existing.number == entry.number) {
            out[pos] = entry;
        } else {
            out.push(entry);
        }
    }
    out
}

/// The number of the next change. Makes the folder when it is not there.
fn next(folder: &Path) -> io::Result<u64> {
    create_private(folder)?;
    let max_idx = raw_index(folder).iter().map(|c| c.number).max().unwrap_or(0);
    Ok(max_idx.max(undo::highest(folder)) + 1)
}

/// Sentence telling how many more files changed and were not kept.
fn more_changed_note(n: usize) -> String {
    if n == 1 {
        "1 more file changed. Eva did not keep it, so Undo leaves it.".into()
    } else {
        format!("{n} more files changed. Eva did not keep them, so Undo leaves them.")
    }
}

/// Whether consecutive entries of one file form an unbroken chain.
fn follows(group: &[&KeptChange]) -> bool {
    group.windows(2).all(|pair| {
        let (a, b) = (pair[0], pair[1]);
        if !a.is.is_empty() {
            a.is == b.was
        } else {
            is_deleted(a) && b.before == Before::Nothing
        }
    })
}

fn is_deleted(change: &KeptChange) -> bool {
    change.by_command && change.is.is_empty() && !change.change.new_file
}

/// True when a file's unbroken turn chain starts and ends in the exact same state.
fn chain_is_noop(group: &[&KeptChange]) -> bool {
    let (Some(first), Some(last)) = (group.first(), group.last()) else { return false };
    if !follows(group) {
        return false;
    }
    (!first.was.is_empty() && first.was == last.is)
        || (first.before == Before::Nothing && is_deleted(last))
}

/// Count lines added and removed between two optional byte slices. Returns `(0, 0)` for binary.
fn diff_counts(old: Option<&[u8]>, new: Option<&[u8]>) -> (u32, u32) {
    if [old, new].into_iter().flatten().any(|bytes| bytes.contains(&0)) {
        return (0, 0);
    }
    let text = |bytes: Option<&[u8]>| String::from_utf8_lossy(bytes.unwrap_or_default()).into_owned();
    let diff = rows(&text(old), &text(new));
    let count = |sign| diff.iter().filter(|row| row.sign == sign).count() as u32;
    (count('+'), count('-'))
}

/// Compute net `(added, removed)` for `entry` relative to the first kept change of `(turn, file)`.
fn net_for_entry(
    folder: &Path,
    existing: &[KeptChange],
    entry: &KeptChange,
    new_stand: Option<&Stand>,
) -> Option<(u32, u32)> {
    let mut group: Vec<&KeptChange> = existing
        .iter()
        .filter(|c| c.turn == entry.turn && c.file == entry.file)
        .collect();
    group.push(entry);
    if !follows(&group) {
        return None;
    }
    if chain_is_noop(&group) {
        return Some((0, 0));
    }
    let first = group[0];
    let after = new_stand?;
    if after.is_other() {
        return None;
    }
    let before = match &first.before {
        Before::Nothing => Stand::Nothing,
        Before::Link(target) => Stand::Link(target.clone()),
        Before::Kept(number) => {
            let bytes = std::fs::read(folder.join(format!("{number}.before"))).ok()?;
            if checksum(&bytes) != first.was {
                return None;
            }
            Stand::File(bytes, None)
        }
        Before::NotKept => return None,
    };
    if matches!(before, Stand::Link(_)) || matches!(after, Stand::Link(_)) {
        return Some((0, 0));
    }
    if group.len() == 1 {
        if [before.bytes(), after.bytes()].into_iter().flatten().any(|b| b.contains(&0)) {
            return Some((0, 0));
        }
        return Some((entry.change.added, entry.change.removed));
    }
    Some(diff_counts(before.bytes(), after.bytes()))
}

/// Add changes to the index. The oldest go when there are too many.
fn remember(folder: &Path, changes: Vec<KeptChange>) -> io::Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    // Read active entries before clearing undone.jsonl so entries caught in a half-written undo
    // are not resurrected.
    let mut all: VecDeque<KeptChange> = index(folder).into();
    undo::forget(folder);
    all.extend(changes);
    let newest_turn = all.back().map(|c| c.turn).unwrap_or(0);
    let mut size: u64 = all.iter().map(|change| change.size).sum();
    let mut dropped_files: HashSet<PathBuf> = HashSet::new();
    let mut carried_missed: Vec<String> = Vec::new();
    while all.len() > MOST_CHANGES || (size > MOST_BYTES && all.len() > 1) {
        let Some(gone) = all.pop_front() else { break };
        size -= gone.size;
        if gone.turn == newest_turn {
            dropped_files.insert(gone.file);
            for msg in gone.missed {
                if !carried_missed.contains(&msg) {
                    carried_missed.push(msg);
                }
            }
        }
        for name in ["before", "rows"] {
            let _ = std::fs::remove_file(folder.join(format!("{}.{name}", gone.number)));
        }
    }
    if !dropped_files.is_empty() || !carried_missed.is_empty() {
        if let Some(last) = all.back_mut() {
            for msg in carried_missed {
                if !last.missed.contains(&msg) {
                    last.missed.push(msg);
                }
            }
            if !dropped_files.is_empty() {
                let msg = more_changed_note(dropped_files.len());
                if !last.missed.contains(&msg) {
                    last.missed.push(msg);
                }
            }
        }
    }
    write_index(folder, all.make_contiguous())
}

fn write_index(folder: &Path, all: &[KeptChange]) -> io::Result<()> {
    let mut text = String::new();
    for change in all {
        text.push_str(&serde_json::to_string(change).map_err(io::Error::other)?);
        text.push('\n');
    }
    let fresh = folder.join("index.new");
    private(&fresh, text.as_bytes())?;
    std::fs::rename(fresh, folder.join(INDEX))
}

/// The lines that differ, each group with one line around it.
pub fn rows(old: &str, new: &str) -> Vec<KeptRow> {
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| a == b).count();
    let steps = compared(&old[start..old.len() - end], &new[start..new.len() - end]);
    if steps.is_empty() {
        return Vec::new();
    }
    let row = |sign, line: usize, text: &str| KeptRow { sign, line: line as u32 + 1, text: text.to_string() };
    let mut rows = Vec::new();
    if start > 0 {
        rows.push(row(' ', start - 1, new[start - 1]));
    }
    let (mut a, mut b) = (start, start);
    for (at, sign) in steps.iter().enumerate() {
        match sign {
            '-' => {
                rows.push(row('-', a, old[a]));
                a += 1;
            }
            '+' => {
                rows.push(row('+', b, new[b]));
                b += 1;
            }
            _ => {
                let beside = |at: Option<usize>| at.and_then(|at| steps.get(at)).is_some_and(|sign| *sign != ' ');
                if beside(at.checked_sub(1)) || beside(Some(at + 1)) {
                    rows.push(row(' ', b, new[b]));
                }
                (a, b) = (a + 1, b + 1);
            }
        }
    }
    if let Some(after) = new.get(b) {
        rows.push(row(' ', b, after));
    }
    rows
}

/// The way from the old lines to the new ones: `-`, `+`, or a space for a line that stays.
/// Splits large parts on lines unique to both sides in order (patience) before falling back to LCS.
fn compared(old: &[&str], new: &[&str]) -> Vec<char> {
    enum Work<'a> {
        Diff(&'a [&'a str], &'a [&'a str]),
        Same(usize),
    }

    let mut out = Vec::with_capacity(old.len().max(new.len()));
    let mut stack = vec![Work::Diff(old, new)];
    while let Some(task) = stack.pop() {
        match task {
            Work::Same(n) => out.extend(std::iter::repeat_n(' ', n)),
            Work::Diff(a, b) => {
                let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
                let end = a[start..].iter().rev().zip(b[start..].iter().rev()).take_while(|(x, y)| x == y).count();
                if start > 0 {
                    out.extend(std::iter::repeat_n(' ', start));
                }
                if end > 0 {
                    stack.push(Work::Same(end));
                }
                let a = &a[start..a.len() - end];
                let b = &b[start..b.len() - end];
                if a.is_empty() {
                    out.extend(std::iter::repeat_n('+', b.len()));
                    continue;
                }
                if b.is_empty() {
                    out.extend(std::iter::repeat_n('-', a.len()));
                    continue;
                }
                if a.len() <= 64 && b.len() <= 64 {
                    lcs_into(a, b, &mut out);
                    continue;
                }
                let anchors = patience_anchors(a, b);
                if anchors.is_empty() {
                    if a.len() <= MOST_COMPARED && b.len() <= MOST_COMPARED {
                        lcs_into(a, b, &mut out);
                    } else {
                        out.extend(std::iter::repeat_n('-', a.len()));
                        out.extend(std::iter::repeat_n('+', b.len()));
                    }
                    continue;
                }
                // Build segments (gaps and coalesced equal runs) and push in reverse order.
                let mut segs: Vec<Work<'_>> = Vec::new();
                let (mut pa, mut pb) = (0usize, 0usize);
                let mut i = 0;
                while i < anchors.len() {
                    let (oa, nb) = anchors[i];
                    if pa < oa || pb < nb {
                        segs.push(Work::Diff(&a[pa..oa], &b[pb..nb]));
                    }
                    let mut run = 1;
                    while i + run < anchors.len()
                        && anchors[i + run].0 == oa + run
                        && anchors[i + run].1 == nb + run
                    {
                        run += 1;
                    }
                    segs.push(Work::Same(run));
                    pa = oa + run;
                    pb = nb + run;
                    i += run;
                }
                if pa < a.len() || pb < b.len() {
                    segs.push(Work::Diff(&a[pa..], &b[pb..]));
                }
                for seg in segs.into_iter().rev() {
                    stack.push(seg);
                }
            }
        }
    }
    out
}

/// Longest increasing sequence of pairs `(old_idx, new_idx)` for lines appearing once on each side.
fn patience_anchors(old: &[&str], new: &[&str]) -> Vec<(usize, usize)> {
    const DUP: usize = usize::MAX;
    let mut old_pos: HashMap<&str, usize> = HashMap::with_capacity(old.len());
    for (i, line) in old.iter().enumerate() {
        old_pos.entry(*line).and_modify(|p| *p = DUP).or_insert(i);
    }
    let mut new_pos: HashMap<&str, usize> = HashMap::with_capacity(new.len());
    for (j, line) in new.iter().enumerate() {
        if old_pos.get(*line).is_some_and(|&p| p != DUP) {
            new_pos.entry(*line).and_modify(|p| *p = DUP).or_insert(j);
        }
    }
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for (i, line) in old.iter().enumerate() {
        if old_pos.get(*line) == Some(&i) {
            if let Some(&j) = new_pos.get(*line) {
                if j != DUP {
                    pairs.push((i, j));
                }
            }
        }
    }
    if pairs.is_empty() {
        return Vec::new();
    }
    // Longest increasing subsequence on `j` (since `i` is strictly increasing).
    let mut tails: Vec<usize> = Vec::new();
    let mut prev: Vec<Option<usize>> = vec![None; pairs.len()];
    for idx in 0..pairs.len() {
        let j = pairs[idx].1;
        let pos = tails.partition_point(|&t| pairs[t].1 < j);
        if pos > 0 {
            prev[idx] = Some(tails[pos - 1]);
        }
        if pos == tails.len() {
            tails.push(idx);
        } else {
            tails[pos] = idx;
        }
    }
    let mut out = Vec::with_capacity(tails.len());
    let mut cur = tails.last().copied();
    while let Some(idx) = cur {
        out.push(pairs[idx]);
        cur = prev[idx];
    }
    out.reverse();
    out
}

fn lcs_into(old: &[&str], new: &[&str], steps: &mut Vec<char>) {
    let wide = new.len() + 1;
    let mut stay = vec![0u16; (old.len() + 1) * wide];
    for a in (0..old.len()).rev() {
        for b in (0..new.len()).rev() {
            stay[a * wide + b] = if old[a] == new[b] {
                stay[(a + 1) * wide + b + 1] + 1
            } else {
                stay[(a + 1) * wide + b].max(stay[a * wide + b + 1])
            };
        }
    }
    let (mut a, mut b) = (0, 0);
    while a < old.len() || b < new.len() {
        if a < old.len() && b < new.len() && old[a] == new[b] {
            steps.push(' ');
            (a, b) = (a + 1, b + 1);
        } else if b == new.len() || (a < old.len() && stay[(a + 1) * wide + b] >= stay[a * wide + b + 1]) {
            steps.push('-');
            a += 1;
        } else {
            steps.push('+');
            b += 1;
        }
    }
}

/// What a step would change. Nothing is written. `None` when it is no change of a file, or one
/// that would be refused, or one that also touches how lines end: the rows do not show that.
pub fn rows_before(tool: &str, args: &Value, workspace: &Workspace) -> Option<Vec<KeptRow>> {
    let never = AtomicBool::new(false);
    let ctx = ToolContext::new(workspace, &never);
    let (old, new) = match tool {
        "edit_file" => crate::tools::edit::would_change(args, &ctx)?,
        "write_file" => crate::tools::fs::would_write(args, &ctx)?,
        _ => return None,
    };
    let same_ends = Ends::of(&new).is_some_and(|new| old.is_empty() || Ends::of(&old) == Some(new));
    same_ends.then(|| rows(&old, &new))
}

/// How the lines of a text end.
#[derive(PartialEq, Eq)]
struct Ends {
    returns: bool,
    last: bool,
}

impl Ends {
    /// `None` when not all of them end the same way.
    fn of(text: &str) -> Option<Self> {
        let (lines, returns) = (text.matches('\n').count(), text.matches("\r\n").count());
        let last = text.ends_with('\n');
        (returns == 0 || returns == lines).then_some(Self { returns: returns > 0, last })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn shown(old: &str, new: &str) -> Vec<String> {
        rows(old, new).iter().map(|row| format!("{}{} {}", row.sign, row.line, row.text)).collect()
    }

    #[test]
    fn the_rows_are_the_lines_that_differ_with_one_around_them() {
        assert_eq!(shown("a\nb\nc\nd\n", "a\nb\nC\nd\n"), [" 2 b", "-3 c", "+3 C", " 4 d"]);
        assert_eq!(shown("", "a\nb"), ["+1 a", "+2 b"]);
        assert_eq!(shown("a\nb\n", "b\n"), ["-1 a", " 1 b"]);
        // Two places far from each other, and the lines between them.
        assert_eq!(shown("1\n2\n3\n4\n5\n6\n7", "1\nx\n3\n4\n5\ny\n7"), [" 1 1", "-2 2", "+2 x", " 3 3", " 5 5", "-6 6", "+6 y", " 7 7"]);
        assert!(shown("a\r\nb", "a\nb\n").is_empty(), "only the ends of lines differ");
        let long = |from: usize| (from..from + MOST_COMPARED + 1).map(|n| format!("{n}\n")).collect::<String>();
        assert_eq!(rows(&long(0), &long(1_000_000)).len(), 2 * (MOST_COMPARED + 1));
    }

    #[test]
    fn patience_diff_handles_large_files_with_few_changes_and_100k_lines() {
        let mut old: Vec<String> = (0..2_500).map(|i| format!("line-{i}")).collect();
        let mut new = old.clone();
        new[10] = "changed-10".into();
        new[2_490] = "changed-2490".into();
        let diff = rows(&old.join("\n"), &new.join("\n"));
        assert_eq!(diff.iter().filter(|r| r.sign == '+').count(), 2);
        assert_eq!(diff.iter().filter(|r| r.sign == '-').count(), 2);

        // 100 000 lines with 2 edits stays fast and exact.
        old = (0..100_000).map(|i| format!("row-{i}")).collect();
        new = old.clone();
        new[50] = "edited-50".into();
        new[99_950] = "edited-99950".into();
        let started = std::time::Instant::now();
        let big = rows(&old.join("\n"), &new.join("\n"));
        assert_eq!(big.iter().filter(|r| r.sign == '+').count(), 2);
        assert_eq!(big.iter().filter(|r| r.sign == '-').count(), 2);
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "took {:?}", started.elapsed());
    }

    #[test]
    fn remember_records_missed_when_dropping_entries_of_newest_turn() {
        let dir = std::env::temp_dir().join(format!("eva-kept-drop-missed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        create_private(&dir).unwrap();
        let make = |number, name: &str, size| KeptChange {
            number, turn: 1, call: number.to_string(), file: PathBuf::from(name), change: Change::default(),
            before: Before::Kept(number), was: String::new(), is: String::new(), size,
            by_command: false, mode: None, answer: String::new(), mode_after: None, long: false,
            net: None, note: String::new(), missed: Vec::new(),
        };
        remember(&dir, vec![make(1, "a.txt", MOST_BYTES / 2 + 1), make(2, "b.txt", MOST_BYTES / 2 + 1)]).unwrap();
        let kept = index(&dir);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].number, 2);
        assert_eq!(kept[0].missed, ["1 more file changed. Eva did not keep it, so Undo leaves it."]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_change_keeps_the_old_file_and_its_rows() {
        let dir = std::env::temp_dir().join(format!("eva-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (session, file) = (dir.join("one.jsonl"), dir.join("sum.rs"));
        let kept = Kept::beside(&session);
        let first = kept.write(1, "a", &file, "sum.rs", "one\ntwo\n").unwrap();
        assert_eq!(first, Change { path: "sum.rs".into(), added: 2, removed: 0, new_file: true });
        let second = kept.write(2, "b", &file, "sum.rs", "one\n2\n").unwrap();
        assert_eq!((second.added, second.removed, second.new_file), (1, 1, false));
        let changes = kept.changes();
        assert_eq!(changes.iter().map(|c| (c.turn, c.call.as_str(), c.before.clone())).collect::<Vec<_>>(), [(1, "a", Before::Nothing), (2, "b", Before::Kept(2))]);
        assert_eq!((changes[0].was.as_str(), &changes[0].is), ("", &changes[1].was));
        assert_eq!(std::fs::read_to_string(folder(&session).join("2.before")).unwrap(), "one\ntwo\n");
        assert_eq!(kept.rows("b").unwrap().0.len(), 3);
        assert_eq!(kept.rows("c"), None);
        // A file that is too large is changed and named, and not kept.
        std::fs::write(&file, "x".repeat(LARGEST as usize + 1)).unwrap();
        kept.write(3, "c", &file, "sum.rs", "small").unwrap();
        assert_eq!(kept.changes()[2].before, Before::NotKept);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "small");
        // One that cannot be written leaves nothing behind.
        assert!(kept.write(4, "d", &dir, "folder", "x").is_err());
        assert_eq!(kept.changes().len(), 3);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!((mode(&folder(&session)), mode(&folder(&session).join("2.before"))), (0o700, 0o600));
        }
        // Without a folder it only writes and counts.
        assert_eq!(Kept::default().write(1, "a", &file, "sum.rs", "small\nmore").unwrap().added, 1);
        std::fs::write(&session, "").unwrap();
        crate::delete_session_file(&session).unwrap();
        assert!(!folder(&session).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_oldest_changes_go_first() {
        let dir = std::env::temp_dir().join(format!("eva-kept-old-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        create_private(&dir).unwrap();
        let change = |number| KeptChange {
            number, turn: 1, call: number.to_string(), file: "a".into(), change: Change::default(), before: Before::Kept(number), was: String::new(), is: String::new(),
            size: if number == 3 { MOST_BYTES } else { 1 }, by_command: false, mode: None, answer: String::new(),
            mode_after: None, long: false, net: None, note: String::new(), missed: Vec::new(),
        };
        for number in 1..=3 {
            private(&dir.join(format!("{number}.before")), b"x").unwrap();
            remember(&dir, vec![change(number)]).unwrap();
        }
        assert_eq!(index(&dir).iter().map(|c| c.number).collect::<Vec<_>>(), [3]);
        assert!(!dir.join("1.before").exists() && dir.join("3.before").exists());
        assert_eq!(next(&dir).unwrap(), 4);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_step_can_be_looked_at_before_it_is_done() {
        let dir = std::env::temp_dir().join(format!("eva-kept-look-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("sum.rs"), "one\ntwo\n").unwrap();
        let workspace = Workspace::new(&dir).unwrap();
        let look = |tool: &str, args: Value| rows_before(tool, &args, &workspace).map(|rows| rows.iter().map(|row| row.sign).collect::<String>());
        assert_eq!(look("edit_file", json!({"path": "sum.rs", "old_text": "two", "new_text": "2"})).as_deref(), Some(" -+"));
        assert_eq!(look("write_file", json!({"path": "new.rs", "content": "a\nb\n"})).as_deref(), Some("++"));
        assert_eq!(look("edit_file", json!({"path": "sum.rs", "old_text": "three", "new_text": "3"})), None);
        assert_eq!(look("run_command", json!({"command": "ls"})), None);
        assert_eq!(std::fs::read_to_string(dir.join("sum.rs")).unwrap(), "one\ntwo\n");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
