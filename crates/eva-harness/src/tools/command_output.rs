//! What a command printed, as the model gets it. The last state of a progress bar and one copy of
//! a line that came many times say as much as all of them, so the rest is left out and counted
//! before the text is cut.

use std::io::Read;
use std::mem::take;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use super::hidden_signs::shown;
use crate::excerpt::Ends;
use crate::tool::ToolContext;

/// Leaving out less than this costs more than the line that says so.
const WORTH_IT: usize = 100;

/// A longer line is passed on as it comes, without looking for either.
const LONGEST_LINE: usize = 8 * 1024;

/// What a command printed so far. It can be read while the command still runs.
pub(super) struct Capture {
    text: Arc<Mutex<Printed>>,
    pub(super) thread: JoinHandle<()>,
}

impl Capture {
    pub(super) fn start<R: Read + Send + 'static>(reader: Option<R>, limit: usize) -> Self {
        let text = Arc::new(Mutex::new(Printed::new(limit)));
        let kept = Arc::clone(&text);
        let thread = std::thread::spawn(move || read_all(reader, &kept));
        Self { text, thread }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.read().len() == 0
    }

    pub(super) fn text(&self, limit: usize) -> String {
        self.read().text(limit, str::to_string)
    }

    fn read(&self) -> Ends {
        self.text.lock().map_or_else(|_| Ends::new(0), |text| text.clone().finish())
    }
}

fn read_all<R: Read>(reader: Option<R>, kept: &Mutex<Printed>) {
    let Some(mut reader) = reader else { return };
    let mut buf = [0u8; 4096];
    while let Ok(n @ 1..) = reader.read(&mut buf) {
        let Ok(mut kept) = kept.lock() else { return };
        kept.push(&buf[..n]);
    }
}

/// What the command printed, in about as many bytes as the output may have. Errors get up to half
/// of them, and either side may use what the other leaves.
pub(super) fn printed(out: &Capture, err: &Capture, ctx: &ToolContext<'_>) -> String {
    let (out, err) = (out.read(), err.read());
    let limit = ctx.output_limit;
    let clean = |text: &str| ctx.without_secrets(&shown(text));
    if out.len() + err.len() == 0 {
        return "(no output)\n".to_string();
    }
    if err.len() == 0 {
        return out.text(limit, clean);
    }
    let for_err = err.len().min((limit / 2).max(limit.saturating_sub(out.len())));
    let mut text = out.text(limit - for_err, clean);
    push_line(&mut text, "[stderr]\n");
    text.push_str(&err.text(for_err, clean));
    text
}

pub(super) fn push_line(text: &mut String, line: &str) {
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(line);
}

#[derive(Clone)]
struct Printed {
    kept: Ends,
    /// The line that is being printed, without the states in `gone`.
    line: Vec<u8>,
    gone: Gone,
    /// The start of this line was passed on already, because it is so long.
    long: bool,
    /// The last whole line, and how often it came again since.
    last: Vec<u8>,
    again: usize,
    /// Inside a key or a certificate. Whoever looks for secrets needs all of its lines.
    in_key: bool,
}

/// States of a line that were printed over.
#[derive(Clone, Copy, Default)]
struct Gone {
    states: usize,
    bytes: usize,
}

impl Printed {
    fn new(limit: usize) -> Self {
        Self {
            kept: Ends::new(limit),
            line: Vec::new(),
            gone: Gone::default(),
            long: false,
            last: Vec::new(),
            again: 0,
            in_key: false,
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
            let ends = part.ends_with(b"\n");
            if self.long {
                self.kept.push(part);
                self.long = !ends;
                continue;
            }
            self.line.extend_from_slice(part);
            if ends {
                self.end_line();
            } else if self.line.len() > LONGEST_LINE {
                self.shorten_line();
            }
        }
    }

    /// Make room in a line that does not end: forget what was printed over, or pass it on.
    fn shorten_line(&mut self) {
        let (gone, from) = printed_over(&self.line);
        if gone.bytes > WORTH_IT {
            self.gone.states += gone.states;
            self.gone.bytes += gone.bytes;
            self.line.drain(..from);
        }
        if self.line.len() > LONGEST_LINE {
            self.long = true;
            self.end_line();
        }
    }

    fn end_line(&mut self) {
        let mut line = take(&mut self.line);
        let mut gone = take(&mut self.gone);
        let (over, from) = printed_over(&line);
        if gone.bytes + over.bytes <= WORTH_IT {
            let has = |mark: &[u8]| line.windows(mark.len()).any(|part| part == mark);
            self.in_key = (self.in_key || has(b"-----BEGIN ")) && !has(b"-----END ");
            if line == self.last && !self.in_key {
                self.again += 1;
                return;
            }
            self.end_repeats();
            self.kept.push(&line);
            self.last = if self.long { Vec::new() } else { line };
            return;
        }
        gone.states += over.states;
        self.end_repeats();
        self.last.clear();
        line.drain(..from);
        self.kept.push(line.trim_ascii_end());
        let (count, states) = (gone.states, if gone.states == 1 { "state" } else { "states" });
        self.kept.push(format!("\n[eva: {count} earlier {states} of the line above left out]\n").as_bytes());
    }

    /// Say how often the last line came again, or show it as often when that is shorter.
    fn end_repeats(&mut self) {
        let again = take(&mut self.again);
        if again * self.last.len() > WORTH_IT {
            self.kept.push(format!("[eva: the line above came {again} more times]\n").as_bytes());
        } else {
            self.kept.push(&self.last.repeat(again));
        }
    }

    fn finish(mut self) -> Ends {
        if !self.line.is_empty() {
            self.end_line();
        }
        self.end_repeats();
        self.kept
    }
}

/// What a terminal no longer shows of this line, because a carriage return let the next text take
/// its place, and where the text begins that is still there. Spaces only wipe a line.
fn printed_over(line: &[u8]) -> (Gone, usize) {
    let is_blank = |state: &[u8]| state.trim_ascii().is_empty();
    let end = line.trim_ascii_end().len();
    let from = line[..end].iter().rposition(|byte| *byte == b'\r').map_or(0, |at| at + 1);
    let states = line[..from].split(|byte| *byte == b'\r').filter(|state| !is_blank(state)).count();
    (Gone { states, bytes: from }, from)
}
