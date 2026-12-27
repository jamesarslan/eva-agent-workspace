//! The file of a conversation: only whole lines, also after a crash and on a full disk.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use super::SessionRecord;
use crate::error::HarnessError;

pub(super) const END_LOST: &str = "The end of this chat was lost when Eva or the computer stopped. Everything before it is here.";
const SAVED_AGAIN: &str = "This chat can be saved again. Nothing of it is missing.";

#[derive(Debug)]
pub(super) struct Log {
    path: PathBuf,
    /// As long as this conversation has no file of its own, everything is in `unsaved`.
    is_made: bool,
    file: Option<File>,
    /// Whole lines that are not in the file, because it could not be written.
    unsaved: Vec<u8>,
    /// What was found behind the last whole line when the file was read.
    tail: Option<Tail>,
    /// For the person, until it is said.
    news: Option<String>,
    /// Why the last try to write failed.
    why: Option<ErrorKind>,
}

/// The end of a file that was not written to its end: half a line, or a whole one without its
/// line break.
#[derive(Clone, Copy, Debug)]
struct Tail {
    /// How long the file was with it.
    len: u64,
    /// Where the last line that can be read ends.
    good: u64,
}

impl Log {
    /// Begin a new file. Where nothing can be written, the conversation goes on without one.
    pub(super) fn create(path: PathBuf) -> Result<Self, HarnessError> {
        let mut log = Self { path, is_made: false, file: None, unsaved: Vec::new(), tail: None, news: None, why: None };
        if let Err(e) = log.open() {
            if !cannot_write(&e) {
                return Err(HarnessError::Session(format!("cannot create session '{}': {e}", log.path.display())));
            }
            log.failed(&e);
        }
        Ok(log)
    }

    fn open(&mut self) -> io::Result<&mut File> {
        if self.file.is_none() {
            let mut how = OpenOptions::new();
            how.append(true);
            if !self.is_made {
                if let Some(folder) = self.path.parent() {
                    std::fs::create_dir_all(folder)?;
                }
                how.create_new(true);
            }
            self.file = Some(how.open(&self.path)?);
            self.is_made = true;
        }
        Ok(self.file.as_mut().expect("it was just opened"))
    }

    /// Read a conversation record by record. A line that cannot be read is left out: the rest of
    /// the conversation is worth more than none of it.
    pub(super) fn read(path: PathBuf, each: impl FnMut(SessionRecord)) -> Result<Self, HarnessError> {
        let mut log = Self { path, is_made: true, file: None, unsaved: Vec::new(), tail: None, news: None, why: None };
        log.read_again(each)?;
        log.news = log.tail.filter(|tail| tail.good < tail.len).map(|_| END_LOST.to_string());
        Ok(log)
    }

    /// Give everything to `each` once more, also what is not saved.
    pub(super) fn read_again(&mut self, mut each: impl FnMut(SessionRecord)) -> Result<(), HarnessError> {
        if self.is_made {
            let of = |what: &str, e: &dyn std::fmt::Display| HarnessError::Session(format!("cannot open session '{}'{what}: {e}", self.path.display()));
            let file = File::open(&self.path).map_err(|e| of("", &e))?;
            let len = file.metadata().map_err(|e| of("", &e))?.len();
            let end = read_lines(&self.path, file.take(len), &mut each)?;
            self.tail = (end.is_torn || end.is_open).then_some(Tail { len, good: end.good });
            match OpenOptions::new().append(true).open(&self.path) {
                Ok(file) => self.file = Some(file),
                // It can still be read.
                Err(e) if cannot_write(&e) => self.file = None,
                Err(e) => return Err(of(" for append", &e)),
            }
        }
        read_lines(&self.path, self.unsaved.as_slice(), each).map(drop)
    }

    /// The same conversation, to be read once more.
    pub(super) fn again(&self) -> Self {
        Self { path: self.path.clone(), is_made: self.is_made, file: None, unsaved: self.unsaved.clone(), tail: None, news: self.news.clone(), why: self.why }
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn is_saved(&self) -> bool {
        self.is_made && self.unsaved.is_empty()
    }

    /// All whole lines, also those that are not saved yet.
    pub(super) fn text(&self) -> io::Result<Vec<u8>> {
        let mut text = if self.is_made { std::fs::read(&self.path)? } else { Vec::new() };
        if let Some(tail) = self.tail.filter(|tail| tail.len == text.len() as u64) {
            text.truncate(tail.good as usize);
            if text.last().is_some_and(|last| *last != b'\n') {
                text.push(b'\n');
            }
        }
        text.extend_from_slice(&self.unsaved);
        Ok(text)
    }

    pub(super) fn news(&mut self) -> Option<String> {
        self.news.take()
    }

    /// Add a line. When it cannot be written it is kept, and tried again with the next one.
    pub(super) fn add(&mut self, line: &str) {
        self.unsaved.extend_from_slice(line.as_bytes());
        self.unsaved.push(b'\n');
        match self.save() {
            Ok(()) if self.why.take().is_some() => self.say(SAVED_AGAIN),
            Ok(()) => {}
            Err(e) => self.failed(&e),
        }
    }

    /// Say why the chat is not saved, once for every reason.
    fn failed(&mut self, e: &io::Error) {
        if self.why.replace(e.kind()) != Some(e.kind()) {
            let folder = self.path.parent().unwrap_or(&self.path).display();
            self.say(&format!("This chat is not saved now: {folder} cannot be written ({e}). You can go on. Eva tries again with every step."));
        }
    }

    /// The newest news count, but a lost end is told in any case.
    fn say(&mut self, news: &str) {
        let is_lost = self.news.as_ref().is_some_and(|news| news.starts_with(END_LOST));
        self.news = Some(if is_lost { format!("{END_LOST} {news}") } else { news.into() });
    }

    fn save(&mut self) -> io::Result<()> {
        let mut start = self.open()?.metadata()?.len();
        let mut text = Vec::new();
        match self.tail {
            Some(tail) if tail.len == start && tail.good < start => {
                self.cut(tail.good)?;
                start = tail.good;
                self.tail = None;
            }
            // The last line has no break, or somebody else went on with the file since.
            Some(_) => text.push(b'\n'),
            None => {}
        }
        text.extend_from_slice(&self.unsaved);
        if let Err(e) = self.open()?.write_all(&text) {
            // Half a line would spoil the next one.
            self.cut(start)?;
            return Err(e);
        }
        self.tail = None;
        self.unsaved.clear();
        Ok(())
    }

    /// The open file can be cut where its name no longer allows it. Windows wants the name.
    fn cut(&self, end: u64) -> io::Result<()> {
        let by_name = || OpenOptions::new().write(true).open(&self.path)?.set_len(end);
        self.file.as_ref().map_or_else(by_name, |file| file.set_len(end).or_else(|_| by_name()))
    }

    /// Where the next line that is not saved yet begins in the file.
    fn end_of_file(&self) -> Result<u64, HarnessError> {
        if !self.is_made {
            return Ok(0);
        }
        let len = match &self.file {
            Some(file) => file.metadata()?.len(),
            None => std::fs::metadata(&self.path)?.len(),
        };
        Ok(match self.tail {
            Some(tail) if tail.len == len && tail.good < len => tail.good,
            Some(_) => len + 1,
            None => len,
        })
    }

    /// Where the next line begins.
    pub(super) fn end(&self) -> Result<u64, HarnessError> {
        Ok(self.end_of_file()? + self.unsaved.len() as u64)
    }

    /// Take back everything since `end`.
    pub(super) fn back_to(&mut self, end: u64) -> Result<(), HarnessError> {
        if self.is_made {
            // It is read again afterwards, and what is taken away before that would be missing.
            File::open(&self.path)?;
        }
        let saved = self.end_of_file()?;
        if end < saved {
            self.cut(end)?;
            self.tail = None;
        }
        self.unsaved.truncate(end.saturating_sub(saved) as usize);
        Ok(())
    }
}

/// Whether a computer refuses to write here at all. Any other error is about this one file.
fn cannot_write(e: &io::Error) -> bool {
    matches!(e.kind(), ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem | ErrorKind::StorageFull | ErrorKind::QuotaExceeded)
}

pub(super) struct End {
    /// Where the last line that can be read ends.
    good: u64,
    is_open: bool,
    /// There is half a line behind it.
    is_torn: bool,
}

/// The record in a line. Older versions of Eva wrote the next record right behind half a line.
fn record_in(line: &[u8]) -> Result<SessionRecord, String> {
    let whole = std::str::from_utf8(line).map_err(|e| e.to_string()).and_then(|line| SessionRecord::read(line).map_err(|e| e.to_string()));
    const START: &[u8] = b"{\"record\":\"";
    whole.or_else(|why| {
        let last = line.windows(START.len()).rposition(|bytes| bytes == START).filter(|at| *at > 0).ok_or_else(|| why.clone())?;
        SessionRecord::read(std::str::from_utf8(&line[last..]).map_err(|_| why.clone())?).map_err(|_| why)
    })
}

/// Give every record in `from` to `each`. When there are lines and none of them is a record, this
/// is no conversation.
pub(super) fn read_lines(path: &Path, from: impl Read, mut each: impl FnMut(SessionRecord)) -> Result<End, HarnessError> {
    let mut from = BufReader::new(from);
    let (mut line, mut at, mut number) = (Vec::new(), 0u64, 0usize);
    let mut end = End { good: 0, is_open: false, is_torn: false };
    let mut any = false;
    let mut wrong = None;
    loop {
        line.clear();
        number += 1;
        let of = |what: &str, e: &dyn std::fmt::Display| HarnessError::Session(format!("{what} session '{}' line {number}: {e}", path.display()));
        let read = from.read_until(b'\n', &mut line).map_err(|e| of("failed reading", &e))?;
        if read == 0 {
            break;
        }
        at += read as u64;
        let is_open = !line.ends_with(b"\n");
        let text = line.trim_ascii();
        if text.is_empty() {
            // Nothing but a line break belongs to what is there.
            end = End { good: at, is_open: false, is_torn: false };
            continue;
        }
        match record_in(text) {
            Ok(record) => {
                any = true;
                end = End { good: at, is_open, is_torn: false };
                each(record);
            }
            Err(e) => {
                end.is_torn = is_open;
                wrong.get_or_insert_with(|| of("invalid record in", &e));
            }
        }
    }
    match wrong {
        Some(wrong) if !any => Err(wrong),
        _ => Ok(end),
    }
}
