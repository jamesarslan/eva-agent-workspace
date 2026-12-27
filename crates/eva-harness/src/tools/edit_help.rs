//! What `edit_file` answers when `old_text` is not in the file: the closest lines, or that the
//! change is there already. Nothing here changes a file.

use super::file_lines::FileLines;

/// Larger files are not compared.
const MAX_COMPARED_BYTES: usize = 1024 * 1024;
const MAX_LINES: usize = 12;
const MAX_CHARS: usize = 1000;
/// A shorter new text can be in the file by chance.
const MIN_TELLING_CHARS: usize = 8;
/// How much of the old text has to be in the closest lines.
const MIN_LIKENESS: f64 = 0.6;

/// The start of a line of the old text is enough to find it, and keeps a comparison short.
const MAX_PROBE_CHARS: usize = 400;

/// The only differences that are named, from the most common one.
const SPACES: u8 = 1;
const CASE: u8 = 2;
const MARKS: u8 = 4;

/// Why an edit does not fit.
pub(super) enum Miss {
    /// The old text is not in the file, and nothing more is known.
    NotFound,
    /// The old text is not in the file. The rest of the sentence says why, and which lines to copy.
    Explained(String),
    /// The old text is not in the file, and the new text is, from this line on.
    AlreadyThere(usize),
    /// Something else is wrong, and what to do about it.
    Other { what: String, help: String },
}

pub(super) fn explain(whole: &FileLines<'_>, old_text: &str, new_text: &str) -> Miss {
    let (current, file) = (whole.text, whole.lines.as_slice());
    // A large file takes too long, and there may be nothing to look for.
    let Some(old) = Old::new(old_text).filter(|_| current.len() <= MAX_COMPARED_BYTES) else {
        return Miss::NotFound;
    };
    if let Some(form) = in_another_form(current, old_text) {
        return Miss::Explained(form.to_string());
    }
    let mut near_miss = None;
    if let Some(line) = already_there(current, old_text, new_text) {
        // The same change can be there in one place and still be missing in another.
        let changed = line - 1..line - 1 + new_text.lines().count();
        let outside = |start: usize| start >= changed.end || start + old.lines.len() <= changed.start;
        near_miss = (0..file.len()).find(|start| outside(*start) && holds(file, &old, *start, SPACES | CASE | MARKS));
        if near_miss.is_none() {
            return Miss::AlreadyThere(line);
        }
    }
    let Some(start) = near_miss.or_else(|| closest(file, &old)) else {
        return Miss::Explained(
            ", and nothing in this file is close to it. Find the right file with search_files, or read this one with read_file.".to_string(),
        );
    };
    if holds(file, &old, start, 0) && old.lines.len() > 1 && has_two_line_ends(current) {
        return Miss::Explained(format!(
            ", because this file has two kinds of line ends around line {}. Take only one line as old_text, and change the others one by one.",
            start + 1
        ));
    }
    let same_lines = if old_text.contains('\r') && !current.contains('\r') {
        "its line ends: the file has no \\r"
    } else {
        "line ends, or empty lines before or after it"
    };
    Miss::Explained(format!(". {}", show(whole, &old, start, same_lines)))
}

/// Why the old text is not found although the file holds what is meant. `None` when it does not.
fn in_another_form(current: &str, old_text: &str) -> Option<&'static str> {
    let current = current.replace("\r\n", "\n");
    let holds = |text: String| text != old_text && !text.trim().is_empty() && current.contains(&text);
    if holds(old_text.replace("\\n", "\n").replace("\\t", "\t").replace("\\\"", "\"")) {
        return Some(" as it was sent, but it is with real line breaks, tabs and quotes in the place of \\n, \\t and \\\". Send both texts again with the real characters.");
    }
    let plain = old_text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&");
    if holds(plain) {
        return Some(" as it was sent, but it is with < > & and quotes in the place of &lt; &gt; &amp; and &quot;. Send both texts again with the real characters.");
    }
    let is_patch = old_text.lines().all(|line| line.starts_with(['-', '+', ' ']));
    let removed: Vec<&str> = old_text.lines().filter_map(|line| line.strip_prefix(['-', ' '])).collect();
    (is_patch && old_text.lines().any(|line| line.starts_with('-')) && holds(removed.join("\n")))
        .then_some(" because it has the - and + of a patch. Send the lines as they are in the file as old_text, and the new ones as new_text, without these signs.")
}

fn already_there(current: &str, old_text: &str, new_text: &str) -> Option<usize> {
    let telling = new_text.chars().filter(|c| !c.is_whitespace()).count() >= MIN_TELLING_CHARS;
    // What is only a part of the old text can be there without the change.
    if !telling || old_text.contains(new_text.trim()) && old_text.trim() != new_text.trim() {
        return None;
    }
    let (current, new_text) = (current.replace("\r\n", "\n"), new_text.replace("\r\n", "\n"));
    let mut places = current.match_indices(&new_text);
    let (at, _) = places.next()?;
    places.next().is_none().then(|| current[..at].matches('\n').count() + 1)
}

fn has_two_line_ends(text: &str) -> bool {
    let windows = text.matches("\r\n").count();
    windows > 0 && windows < text.matches('\n').count()
}

/// The old text without empty lines around it.
struct Old<'a> {
    lines: Vec<&'a str>,
    /// Whether the first line is known to be whole at its start, and the last one at its end.
    from_line_start: bool,
    to_line_end: bool,
}

impl<'a> Old<'a> {
    /// `None` when there is nothing but empty lines.
    fn new(text: &'a str) -> Option<Self> {
        let lines: Vec<&str> = text.lines().collect();
        let first = lines.iter().position(|l| !l.trim().is_empty())?;
        let last = lines.iter().rposition(|l| !l.trim().is_empty())?;
        Some(Self {
            lines: lines[first..=last].to_vec(),
            from_line_start: first > 0,
            to_line_end: last + 1 < lines.len() || text.ends_with('\n'),
        })
    }
}

/// The line where the lines that are most like `old` begin.
fn closest(file: &[&str], old: &Old<'_>) -> Option<usize> {
    let probes: Vec<(usize, Vec<u32>)> = old
        .lines
        .iter()
        .enumerate()
        .map(|(offset, line)| (offset, pairs(first_chars(line, MAX_PROBE_CHARS))))
        .filter(|(_, pairs)| !pairs.is_empty())
        .take(MAX_LINES)
        .collect();
    let whole: usize = probes.iter().map(|(_, pairs)| pairs.len()).sum();
    let file: Vec<Vec<u32>> = file.iter().map(|line| pairs(line)).collect();
    let mut best = (0.0, 0);
    for start in 0..file.len() {
        let likeness: f64 = probes
            .iter()
            .filter_map(|(offset, probe)| Some(likeness(probe, file.get(start + offset)?) * probe.len() as f64))
            .sum();
        if likeness > best.0 {
            best = (likeness, start);
        }
    }
    (whole > 0 && best.0 / whole as f64 >= MIN_LIKENESS).then_some(best.1)
}

fn first_chars(line: &str, count: usize) -> &str {
    line.char_indices().nth(count).map_or(line, |(end, _)| &line[..end])
}

/// Neighbouring characters of a line, sorted, without regard to spaces, case and kinds of quotes.
fn pairs(line: &str) -> Vec<u32> {
    let chars: Vec<char> = plain(line, SPACES | CASE | MARKS).chars().collect();
    let mut pairs: Vec<u32> = if chars.len() == 1 {
        vec![chars[0] as u32]
    } else {
        chars.windows(2).map(|p| (p[0] as u32).wrapping_mul(0x0101_0193) ^ p[1] as u32).collect()
    };
    pairs.sort_unstable();
    pairs
}

/// Mostly how much of `probe` is in `line`, and a little how much else the line has.
fn likeness(probe: &[u32], line: &[u32]) -> f64 {
    let (mut i, mut j, mut shared) = (0, 0, 0usize);
    while i < probe.len() && j < line.len() {
        match probe[i].cmp(&line[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => (i, j, shared) = (i + 1, j + 1, shared + 1),
        }
    }
    let shared = shared as f64;
    0.8 * shared / probe.len() as f64 + 0.2 * 2.0 * shared / (probe.len() + line.len()) as f64
}

/// `line` without the differences in `ignored`.
fn plain(line: &str, ignored: u8) -> String {
    let mut out = String::with_capacity(line.len());
    for c in line.chars() {
        let c = match c {
            '“' | '”' | '„' if ignored & MARKS != 0 => '"',
            '‘' | '’' if ignored & MARKS != 0 => '\'',
            '–' | '—' | '\u{2011}' if ignored & MARKS != 0 => '-',
            c => c,
        };
        if c.is_whitespace() && ignored & SPACES != 0 {
            continue;
        }
        if ignored & CASE != 0 { out.extend(c.to_lowercase()) } else { out.push(c) }
    }
    out
}

/// Whether the lines of the file from `start` on hold `old`, apart from the differences in
/// `ignored`. The old text may begin and end inside a line.
fn holds(file: &[&str], old: &Old<'_>, start: usize, ignored: u8) -> bool {
    let Some(lines) = file.get(start..start + old.lines.len()) else { return false };
    (0..old.lines.len()).all(|i| line_holds(lines[i], old, i, ignored))
}

/// Whether `line` holds the line `i` of the old text.
fn line_holds(line: &str, old: &Old<'_>, i: usize, ignored: u8) -> bool {
    let (line, wanted) = (plain(line, ignored), plain(old.lines[i], ignored));
    let may_begin_before = i == 0 && !old.from_line_start;
    let may_go_on = i + 1 == old.lines.len() && !old.to_line_end;
    match (may_begin_before, may_go_on) {
        (true, true) => line.contains(&wanted),
        (true, false) => line.ends_with(&wanted),
        (false, true) => line.starts_with(&wanted),
        (false, false) => line == wanted,
    }
}

/// `same_lines` says what differs when every line is the same.
fn show(whole: &FileLines<'_>, old: &Old<'_>, start: usize, same_lines: &str) -> String {
    let file = whole.lines.as_slice();
    let only = [0, SPACES, CASE, MARKS, SPACES | CASE, SPACES | MARKS, CASE | MARKS, SPACES | CASE | MARKS]
        .into_iter()
        .find(|ignored| holds(file, old, start, *ignored));
    let different = (0..old.lines.len())
        .find(|i| file.get(start + i).is_none_or(|line| !line_holds(line, old, *i, 0)))
        .unwrap_or(0);
    let why = match only {
        Some(0) => format!("It differs from the closest lines only in {same_lines}."),
        Some(ignored) => format!("It differs from the closest lines only in {}.", named(ignored, file, old, start)),
        None => format!("Compared with the closest lines, the first line that differs is line {}.", (start + different).min(file.len() - 1) + 1),
    };
    let again = only.and_then(|ignored| (start + 1..file.len()).find(|at| holds(file, old, *at, ignored)));
    let again = again
        .map(|at| format!(" The same text is also at line {}, so take a line around it with it.", at + 1))
        .unwrap_or_default();

    let end = (start + old.lines.len()).min(file.len());
    let (from, to) = part(file, start, end, (start + different).min(end - 1));
    if from == to {
        return format!("{why} Line {} is very long: use a shorter piece of it as old_text.", from + 1);
    }
    let lines = if to - from == 1 { format!("line {}", from + 1) } else { format!("lines {}-{to}", from + 1) };
    let read = format!("call read_file with \"start_line\":{},\"end_line\":{end} and copy it from there", start + 1);
    let Some(shown) = whole.without_secrets(from..to) else {
        return format!("{why}{again} To replace it, {read}.");
    };
    let copy = if to - from == end - start {
        format!("Copy old_text exactly from {lines}:")
    } else {
        // With only these lines as old_text, a new text for all of them would leave the rest behind.
        format!("To replace all of it, {read}. To change only a part, here are {lines}:")
    };
    format!("{why}{again} {copy}\n{shown}")
}

fn named(ignored: u8, file: &[&str], old: &Old<'_>, start: usize) -> String {
    let has_tab = |lines: &[&str]| lines.iter().any(|line| line.contains('\t'));
    let spaces = match (has_tab(&file[start..start + old.lines.len()]), has_tab(&old.lines)) {
        (true, false) => "spaces or tabs: the file has tabs",
        (false, true) => "spaces or tabs: the file has no tabs",
        _ => "spaces or tabs",
    };
    [(CASE, "upper and lower case"), (MARKS, "the form of quotes or dashes"), (SPACES, spaces)]
        .into_iter()
        .filter(|(flag, _)| ignored & flag != 0)
        .map(|(_, name)| name)
        .collect::<Vec<_>>()
        .join(" and ")
}

/// Which lines from `start` to `end` to show, with `needed` among them. Empty when that line
/// alone is too long.
fn part(file: &[&str], start: usize, end: usize, needed: usize) -> (usize, usize) {
    let size = |line: usize| file[line].chars().count() + 1;
    let (mut from, mut to, mut chars) = (needed, needed, 0);
    while to < end && to - from < MAX_LINES && chars + size(to) <= MAX_CHARS {
        chars += size(to);
        to += 1;
    }
    while to > from && from > start && to - from < MAX_LINES && chars + size(from - 1) <= MAX_CHARS {
        from -= 1;
        chars += size(from);
    }
    (from, to)
}
