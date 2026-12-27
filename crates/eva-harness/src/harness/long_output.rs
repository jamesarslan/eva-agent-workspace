//! Long command output: the model gets its start and its end, and the whole stays next to the
//! session, where `read_file` finds it under a name such as `output:12`.
//!
//! Of a diff more is shown than of other output, and the files in the missing part are named.
//!
//! What is kept went through the secret filter first. It is outside the project, only this
//! session can name it, and it is deleted with the session.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::repeats::{named_file, REPEATED_FAILURE_NOTICE};
use super::Harness;
use crate::context::clip;
use crate::excerpt::gap_in;
use crate::saved_outputs::{file_name, outputs_folder, save_output};
use crate::session::Session;
use crate::tool::{Tool, ToolContext, ToolOutput, ToolSpec};
use crate::tools::command::RUN_COMMAND_NAME;
use crate::tools::shell::RUN_SHELL_NAME;
use crate::tools::ReadFileTool;
use crate::workspace::Workspace;

/// The most of one output that is captured and kept.
pub(super) const CAPTURE_BYTES: usize = 1024 * 1024;

const NAME_START: &str = "output:";
const ERRORS_START: &str = "\n[stderr]\n";

/// Leaving out less than this costs more than it saves: the model may ask for it in another step.
fn worth_leaving_out(room: usize) -> usize {
    room / 4
}

/// The model asks for the rest of a diff nearly always, and each part is another step.
const MOST_OF_A_DIFF: usize = 48 * 1024;

/// How many bytes the model gets. With what is not worth leaving out it is the limit.
fn room(text: &str, window_tokens: usize, output_limit: usize) -> usize {
    let is_diff = text.lines().any(|line| file_of_a_diff(line).is_some());
    let for_a_diff = if is_diff { (window_tokens / 4).min(MOST_OF_A_DIFF) } else { 0 };
    output_limit.max(for_a_diff) / 5 * 4
}

impl Harness {
    /// Whether the output of this call is shortened here instead of by the tool.
    pub(super) fn shortens_output(&self, tool: &str) -> bool {
        [RUN_COMMAND_NAME, RUN_SHELL_NAME].contains(&tool)
    }

    /// Shorten long output. Without `read_file` the rest is not kept: nobody could read it.
    pub(super) fn shorten_output(
        &self,
        session: &Session,
        specs: &[ToolSpec],
        output: String,
        window_tokens: usize,
        output_limit: usize,
    ) -> String {
        let (text, repeated) = match output.strip_suffix(REPEATED_FAILURE_NOTICE) {
            Some(text) => (text, REPEATED_FAILURE_NOTICE),
            None => (output.as_str(), ""),
        };
        let room = room(text, window_tokens, output_limit);
        if text.len() <= room + worth_leaving_out(room) {
            return output;
        }
        let can_read = specs.iter().any(|spec| spec.name == ReadFileTool.name());
        let kept = can_read.then(|| keep(session, text, room)).flatten();
        let (text, how) = kept.unwrap_or((Cow::Borrowed(text), String::new()));
        let mut short = shorten(&text, room, &how);
        if !repeated.is_empty() {
            if !short.ends_with('\n') {
                short.push('\n');
            }
            short.push_str(repeated);
        }
        short
    }

    /// The answer to a `read_file` call that names a kept output instead of a file.
    pub(super) fn read_kept_output(
        &self,
        session: &Session,
        tool: &str,
        args: &Value,
        ctx: &ToolContext<'_>,
    ) -> Option<ToolOutput> {
        if tool != ReadFileTool.name() {
            return None;
        }
        let number = kept_number(args)?;
        let kept = read_kept(session.path(), number, args, ctx);
        if kept.is_none() && named_file(&self.workspace, args).is_some() {
            return None;
        }
        Some(kept.unwrap_or_else(|| {
            ToolOutput::err(format!("{NAME_START}{number} is not kept in this session. Run the command again if you need its output."))
        }))
    }

    /// The file that a `read_file` call reads: a kept output or one of the project.
    pub(super) fn file_to_read(&self, session: &Session, args: &Value) -> Option<PathBuf> {
        let kept = kept_number(args).map(|number| outputs_folder(session.path()).join(file_name(number)));
        kept.filter(|file| file.is_file()).or_else(|| named_file(&self.workspace, args))
    }
}

fn kept_number(args: &Value) -> Option<usize> {
    args["path"].as_str()?.trim().strip_prefix(NAME_START)?.parse().ok()
}

/// Keep an output. This returns it as it was kept, and how to read it.
fn keep<'a>(session: &Session, text: &'a str, room: usize) -> Option<(Cow<'a, str>, String)> {
    let number = session.messages().len();
    let text = without_long_lines(text, (room / 2).max(256));
    save_output(session.path(), number, &text).ok()?;
    let broken = if matches!(text, Cow::Owned(_)) { "; long lines are broken up" } else { "" };
    let how = format!(", call read_file with path \"{NAME_START}{number}\", start_line and end_line to see them{broken}");
    Some((text, how))
}

/// `read_file` never shows more than the start of a line that is too long for one result, so a
/// line of more than `most` bytes is broken up.
fn without_long_lines(text: &str, most: usize) -> Cow<'_, str> {
    if text.split('\n').all(|line| line.len() <= most) {
        return Cow::Borrowed(text);
    }
    let mut broken = String::with_capacity(text.len() + text.len() / most + 1);
    for mut line in text.split_inclusive('\n') {
        while line.trim_end_matches('\n').len() > most {
            let (part, rest) = line.split_at(boundary(line, most));
            broken.push_str(part);
            broken.push('\n');
            line = rest;
        }
        broken.push_str(line);
    }
    Cow::Owned(broken)
}

/// Only a number reaches this folder, and the folder is the whole world of that call.
fn read_kept(session_file: &Path, number: usize, args: &Value, ctx: &ToolContext<'_>) -> Option<ToolOutput> {
    let folder = Workspace::new(outputs_folder(session_file)).ok()?;
    let file = file_name(number);
    if !folder.root().join(&file).is_file() {
        return None;
    }
    let mut args = args.clone();
    args["path"] = Value::String(file.clone());
    let mut output = ReadFileTool.run(args, &ToolContext { workspace: &folder, ..*ctx });
    let name = format!("{NAME_START}{number}");
    output.summary = output.summary.replace(&file, &name);
    if output.is_error {
        output.content = output.content.replace(&file, &name);
    }
    Some(output)
}

/// The start and the larger end of what was printed, and of the errors on their own, so that a
/// long part never hides the other one. Errors get up to half of the room, and either part may
/// use what the other leaves.
fn shorten(text: &str, room: usize, how: &str) -> String {
    let (printed, errors) = match text.find(ERRORS_START) {
        Some(at) => text.split_at(at + ERRORS_START.len()),
        None => (text, ""),
    };
    let for_errors = errors.len().min((room / 2).max(room.saturating_sub(printed.len())));
    let lines_before = printed.lines().count();
    let mut short = start_and_end(printed, room - for_errors, 0, text, how);
    short.push_str(&start_and_end(errors, for_errors, lines_before, text, how));
    short
}

/// `text` when it about fits. Otherwise its first 30 and its last 70 percent, with a line between them
/// that names the missing ones and says `how` to read them. `before` lines of the `whole` output come
/// before `text`.
fn start_and_end(text: &str, room: usize, before: usize, whole: &str, how: &str) -> String {
    if text.len() <= room + worth_leaving_out(room) {
        return text.to_string();
    }
    let start = first_part(text, room * 3 / 10);
    let end = last_part(text, room - room * 3 / 10);
    let missing = &text[start.len()..text.len() - end.len()];
    let first = before + start.matches('\n').count() + 1;
    let last = first + missing.strip_suffix('\n').unwrap_or(missing).matches('\n').count();
    let lines = if first == last { format!("line {first}") } else { format!("lines {first}-{last}") };
    let gap = if start.is_empty() || start.ends_with('\n') { "" } else { "\n" };
    let total = whole.lines().count();
    let never_kept = never_kept(whole, first, last);
    let files = files_between(whole, first, last);
    format!("{start}{gap}[eva: {} bytes left out here ({lines} of {total}){how}]\n{never_kept}{files}{end}", missing.len())
}

/// What the tool itself left out of a very long output, in the lines from `first` to `last`.
fn never_kept(text: &str, first: usize, last: usize) -> String {
    if text.len() < CAPTURE_BYTES / 2 {
        return String::new();
    }
    let lines = (1..=last).zip(text.lines()).skip(first - 1);
    let gaps = lines.filter_map(|(number, line)| Some((number - 1, gap_in(line)?)));
    gaps.map(|(after, what)| {
        format!("[eva: the command printed more than is kept: after line {after}, {what} are gone, and the line numbers do not count them. To see them, run it again with a filter]\n")
    })
    .collect()
}

/// So many files of a diff are named.
const MOST_NAMED: usize = 20;
const LONGEST_NAME: usize = 120;

/// The file that begins with this line of a diff.
fn file_of_a_diff(line: &str) -> Option<&str> {
    let names = line.strip_prefix("diff --git ")?.trim_end_matches('"');
    names.rsplit_once(" b/").or_else(|| names.rsplit_once(" \"b/")).map(|(_, name)| name)
}

/// One line with the files of a diff that are in the lines from `first` to `last`, and where. Empty
/// when `text` is no diff.
fn files_between(text: &str, first: usize, last: usize) -> String {
    let mut files: Vec<(&str, usize, usize)> = Vec::new();
    for (number, line) in (1..=last).zip(text.lines()) {
        match (file_of_a_diff(line), files.last_mut()) {
            (Some(name), _) => files.push((name, number, number)),
            (None, Some(file)) => file.2 = number,
            (None, None) => {}
        }
    }
    files.retain(|(_, _, end)| *end >= first);
    if files.is_empty() {
        return String::new();
    }
    let named = files.iter().take(MOST_NAMED).map(|(name, start, end)| {
        format!("{} (lines {}-{end})", clip(name, LONGEST_NAME), first.max(*start))
    });
    let named = named.collect::<Vec<_>>().join(", ");
    let more = match files.len().saturating_sub(MOST_NAMED) {
        0 => String::new(),
        more => format!(" and {more} more files"),
    };
    format!("[eva: in those lines: {named}{more}]\n")
}

/// The last place up to `at` that is not inside a character.
fn boundary(text: &str, at: usize) -> usize {
    (0..=at.min(text.len())).rev().find(|at| text.is_char_boundary(*at)).unwrap_or(0)
}

/// The first `room` bytes, up to the end of a line unless that would lose most of them.
fn first_part(text: &str, room: usize) -> &str {
    let cut = boundary(text, room);
    match text[..cut].rfind('\n') {
        Some(at) if at >= cut / 2 => &text[..=at],
        _ => &text[..cut],
    }
}

/// The last `room` bytes, from the start of a line unless that would lose most of them.
fn last_part(text: &str, room: usize) -> &str {
    let mut from = text.len().saturating_sub(room);
    while !text.is_char_boundary(from) {
        from += 1;
    }
    let part = &text[from..];
    match part.find('\n') {
        Some(at) if at < part.len() / 2 => &part[at + 1..],
        _ => part,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log(from: usize, to: usize) -> String {
        (from..=to).map(|n| format!("line {n}\n")).collect()
    }

    #[test]
    fn the_room_follows_the_window_and_never_passes_the_limit() {
        let diff = "exit status: 0\ndiff --git a/a.rs b/a.rs\n";
        for (text, window, limit, whole) in [("log", 200_000, 16_000, 16_000), (diff, 200_000, 16_000, 48 * 1024), (diff, 32_000, 16_000, 16_000)] {
            let room = room(text, window, limit);
            let least = room + worth_leaving_out(room);
            assert!(least <= whole && least + 10 > whole, "{text} {window}: {least}");
        }
    }

    #[test]
    fn the_files_of_a_diff_that_are_missing_are_named_with_their_lines() {
        let file = |name: &str, lines: usize| format!("diff --git a/{name} b/{name}\n@@ -1 +1 @@\n{}", "+a new line\n".repeat(lines - 2));
        let text = format!("exit status: 0\n{}{}{}{}", file("a.rs", 100), file("src/b.rs", 60), file("c d.rs", 40), file("e.rs", 300));
        let short = shorten(&text, 2048, ", call it");
        let (_, rest) = short.split_once("bytes left out here (lines ").unwrap();
        let (first, last) = rest.split_once(" of 501), call it]\n").unwrap().0.split_once('-').unwrap();
        let named = format!("[eva: in those lines: a.rs (lines {first}-101), src/b.rs (lines 102-161), c d.rs (lines 162-201), e.rs (lines 202-{last})]\n");
        assert!(short.contains(&named), "{short}");
        assert_eq!(file_of_a_diff("diff --git \"a/\\303\\251.rs\" \"b/\\303\\251.rs\""), Some("\\303\\251.rs"));
        let many: String = (0..90).map(|n| file(&format!("{n}.rs"), 30)).collect();
        assert!(shorten(&many, 2048, "").contains(" more files]\n"));
        assert!(!shorten(&log(1, 900), 2048, "").contains("in those lines"));
    }

    #[test]
    fn the_named_lines_are_exactly_the_missing_ones() {
        let text = format!("exit status: 1\n{}", log(2, 900));
        let short = shorten(&text, 2048, ", call it");
        assert!(short.starts_with("exit status: 1\nline 2\n") && short.ends_with("line 900\n"), "{short}");
        assert!(short.len() < 2048 + 200, "{}", short.len());
        let (start, rest) = short.split_once("[eva: ").unwrap();
        let (note, end) = rest.split_once("]\n").unwrap();
        assert!(end.len() > 2 * start.len(), "the end gets more room");
        let (first, last) = (start.lines().count() + 1, 900 - end.lines().count());
        let bytes = text.len() - start.len() - end.len();
        assert_eq!(
            note,
            format!("{bytes} bytes left out here (lines {first}-{last} of 900), call it")
        );
        assert_eq!(start, log(1, first - 1).replacen("line 1\n", "exit status: 1\n", 1));
        assert_eq!(end, log(last + 1, 900));
    }

    /// The tool keeps the start and the end of an output that is longer than Eva keeps.
    #[test]
    fn what_was_never_kept_is_named_too() {
        let gap = "[eva: 440041 lines (3040389 bytes) left out here]\n";
        let text = format!("exit status: 0\n{}{gap}{}", log(2, 40_000), log(480_042, 520_000));
        let short = shorten(&text, 2048, ", call it");
        let named = "[eva: the command printed more than is kept: after line 40000, 440041 lines (3040389 bytes) are gone, and the line numbers do not count them. To see them, run it again with a filter]\n";
        assert!(short.contains(&format!(" of 79960), call it]\n{named}line ")), "{short}");
        // A short output that only shows such a line is whole.
        let quoted = format!("{}{gap}{}", log(1, 400), log(401, 900));
        assert!(!shorten(&quoted, 2048, "").contains("more than is kept"));
    }

    #[test]
    fn blank_lines_at_the_cut_are_counted_too() {
        let text = format!("exit status: 0\n{}", "word\n\n\n".repeat(900));
        for room in 2000..2010 {
            let short = shorten(&text, room, "");
            let (start, rest) = short.split_once("[eva: ").unwrap();
            let (note, end) = rest.split_once("]\n").unwrap();
            let (first, last) = (start.lines().count() + 1, text.lines().count() - end.lines().count());
            assert!(note.contains(&format!("(lines {first}-{last} of 2701)")), "{room}: {note}, not {first}-{last}");
        }
    }

    #[test]
    fn a_long_part_never_hides_the_other_one() {
        let failed = "test result: FAILED. 1 passed; 1 failed\n";
        let text = format!("exit status: 101\n{}{failed}\n[stderr]\n{}error: test failed\n", log(2, 500), log(502, 900));
        let short = shorten(&text, 2048, "");
        assert!(short.contains(failed) && short.contains("\n[stderr]\nline 502\n"), "{short}");
        assert!(short.ends_with("error: test failed\n"), "{short}");
        assert_eq!(short.matches("[eva: ").count(), 2, "{short}");
        let named = short.rsplit_once("(lines ").unwrap().1.split_once('-').unwrap().0;
        let first: usize = named.parse().unwrap();
        let shown = short.split_once("[stderr]\n").unwrap().1.split_once("[eva: ").unwrap().0;
        assert!(shown.ends_with(&format!("{}\n", text.lines().nth(first - 2).unwrap())), "{short}");

        let few = format!("exit status: 1\n{}\n[stderr]\nwarning: one\n", log(2, 900));
        let short = shorten(&few, 2048, "");
        assert!(short.ends_with("line 900\n\n[stderr]\nwarning: one\n"), "{short}");
        assert!(short.len() > 1800, "the room errors do not need goes to the rest: {}", short.len());
    }

    #[test]
    fn only_long_lines_are_broken_up_and_never_inside_a_character() {
        assert!(matches!(without_long_lines("1234\n\n1234\n", 4), Cow::Borrowed(_)));
        assert_eq!(without_long_lines("12345678\n1234\n123456", 4), "1234\n5678\n1234\n1234\n56");
        let text = "é🦊\n".repeat(3) + &"é🦊".repeat(100);
        for most in 6..20 {
            let broken = without_long_lines(&text, most);
            assert!(broken.lines().all(|line| line.len() <= most), "{broken}");
            assert_eq!(broken.replace('\n', ""), text.replace('\n', ""));
        }
    }

    #[test]
    fn a_little_too_much_is_shown_whole() {
        let errors = format!("\n[stderr]\n{}", log(1, 150));
        assert!(errors.len() > 1024, "{}", errors.len());
        let text = format!("exit status: 1\n{}{errors}", log(2, 900));
        assert!(shorten(&text, 2048, "").ends_with(&errors));
    }

    #[test]
    fn one_very_long_line_is_cut_between_characters() {
        let text = format!("exit status: 0\n{}", "é🦊".repeat(4000));
        for room in 300..320 {
            let short = shorten(&text, room, "");
            assert!(short.contains("(line 2 of 2)"), "{short}");
            assert!(short.len() <= room + 200, "{}", short.len());
        }
    }
}
