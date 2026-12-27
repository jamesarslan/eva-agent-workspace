//! What a file tool looks at before it changes a file that is there: what the file is, the form of
//! its text, and text that only stands for something else.

use std::path::Path;

use super::fs::normalize_to_crlf;
use super::paths::is_binary;

const MARK: char = '\u{feff}';

/// The text that a call would write over. `None` when no file is there. The error says why nothing
/// may be written.
pub(super) fn text_before(path: &Path, raw_path: &str) -> Result<Option<String>, String> {
    let Ok(about) = std::fs::metadata(path) else { return Ok(None) };
    if !about.is_file() {
        // Writing to a pipe waits until somebody reads from it.
        return Err(format!("'{raw_path}' is not an ordinary file, so nothing was written."));
    }
    // A file that cannot be read can perhaps be written all the same.
    let Ok(bytes) = std::fs::read(path) else { return Ok(None) };
    let size = bytes.len();
    // A picture or a program can be UTF-8 by chance.
    let text = if is_binary(&bytes) { None } else { String::from_utf8(bytes).ok() };
    text.map(Some).ok_or_else(|| {
        format!("'{raw_path}' holds {size} bytes that are not UTF-8 text, and writing over it would lose them, so nothing was written. Use a program that is made for such files, or remove the file first when it is really to go.")
    })
}

/// How most lines of a text end. `None` when no line does, or when it is a draw.
fn line_end(text: &str) -> Option<&'static str> {
    let windows = text.matches("\r\n").count();
    let unix = text.matches('\n').count() - windows;
    match windows.cmp(&unix) {
        std::cmp::Ordering::Greater => Some("\r\n"),
        std::cmp::Ordering::Less => Some("\n"),
        std::cmp::Ordering::Equal => None,
    }
}

/// `new` in the form of the file that it replaces: its mark at the start, its line ends, and a line
/// end behind the last line.
pub(super) fn like_before(before: &str, new: String) -> String {
    if before.is_empty() || new.is_empty() {
        return new;
    }
    let mut new = match line_end(before) {
        Some("\r\n") => normalize_to_crlf(&new),
        // Windows line ends all through are meant.
        Some(_) if line_end(&new) == Some("\n") => new.replace("\r\n", "\n"),
        _ => new,
    };
    if before.ends_with('\n') && !new.ends_with('\n') {
        new.push_str(line_end(before).unwrap_or(if before.ends_with("\r\n") { "\r\n" } else { "\n" }));
    }
    if before.starts_with(MARK) && !new.starts_with(MARK) {
        new.insert(0, MARK);
    }
    new
}

/// The new text of an edit with the line ends of the place that it goes to. An edit that changes
/// nothing but line ends is left as it is.
pub(super) fn like_around(whole: &str, old: &str, new: String) -> String {
    match line_end(old).or_else(|| line_end(whole)) {
        Some("\r\n") => normalize_to_crlf(&new),
        Some(_) if !is_only_line_ends(old, &new) => new.replace("\r\n", "\n"),
        _ => new,
    }
}

/// Whether two texts differ in nothing but how their lines end.
pub(super) fn is_only_line_ends(old: &str, new: &str) -> bool {
    old != new && old.lines().eq(new.lines())
}

/// Every place of `text`, the ones that begin inside another one too.
pub(super) fn places(whole: &str, text: &str) -> Vec<usize> {
    let step = text.chars().next().map_or(1, char::len_utf8);
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = whole[from..].find(text).map(|at| from + at) {
        found.push(at);
        from = at + step;
    }
    found
}

/// What people and models write in the place of lines that they leave out.
const LEFT_OUT: &[&str] = &[
    "unchanged", "rest of ", "remains the same", "remain the same", "existing code", "previous code", "same as before",
    "as before", "more line", "more changed line",
];
/// A longer line says something of its own.
const LONGEST_STAND_IN: usize = 100;

/// Why `new` cannot be the text that is meant: one of its lines only stands for lines that were left
/// out, or belongs to another form of edits. A line that `before` has too is meant.
pub(super) fn not_meant(before: &str, new: &str) -> Option<String> {
    let line = new.lines().find(|line| (stands_for_others(line) || is_a_mark(line)) && !before.lines().any(|old| old == *line))?;
    let shown = line.trim();
    Some(if is_a_mark(line) {
        format!("the line '{shown}' is a mark of another form of edits and would end up in the file. Send only the text that is to be in the file")
    } else {
        format!("the line '{shown}' stands for lines that were left out, and they would be gone. Send the text with all of its lines, or change only a part of the file with edit_file")
    })
}

fn stands_for_others(line: &str) -> bool {
    let bare = line.trim_matches(|c: char| c.is_whitespace() || "/#*<!->;%{}()[]".contains(c));
    let dots = |text: &str| text.starts_with("...") || text.starts_with('…') || text.ends_with("...") || text.ends_with('…');
    if bare.len() > LONGEST_STAND_IN || !dots(bare) {
        return false;
    }
    let bare = bare.to_lowercase();
    LEFT_OUT.iter().any(|words| bare.contains(words))
}

fn is_a_mark(line: &str) -> bool {
    let line = line.trim_end();
    matches!(line, "<<<<<<< SEARCH" | ">>>>>>> REPLACE" | "*** Begin Patch" | "*** End Patch")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_keeps_its_mark_and_most_of_its_line_ends() {
        let like = |before: &str, new: &str| like_before(before, new.to_string());
        assert_eq!(like("a\r\nb\nc\nd\n", "a\nB\n"), "a\nB\n");
        assert_eq!(like("a\r\nb\r\nc\n", "a\nB"), "a\r\nB\r\n");
        assert_eq!(like("a\nb\n", "a\r\nb\nc\n"), "a\nb\nc\n");
        assert_eq!(like("a\nb\n", "a\r\nb\r\n"), "a\r\nb\r\n", "asked for");
        assert_eq!(like("\u{feff}a\n", "b\n"), "\u{feff}b\n");
        assert_eq!(like("\u{feff}a\n", "\u{feff}b"), "\u{feff}b\n");
        assert_eq!(like("a", "b\r\n"), "b\r\n");
        assert_eq!(like("a\n", ""), "");
    }

    #[test]
    fn new_text_ends_its_lines_like_its_place() {
        let like = |whole: &str, old: &str, new: &str| like_around(whole, old, new.to_string());
        assert_eq!(like("a\r\nb\nc\n", "c", "c1\nc2"), "c1\nc2");
        assert_eq!(like("a\r\nb\nc\n", "a\r\n", "A\nB\n"), "A\r\nB\r\n");
        assert_eq!(like("a\nb\n", "b", "b\r\nc"), "b\nc");
        assert_eq!(like("a\nb\n", "a\n", "a\r\n"), "a\r\n", "asked for");
        assert_eq!(like("a", "a", "a\r\nb"), "a\r\nb");
    }

    #[test]
    fn places_can_overlap() {
        assert_eq!(places("aaa", "aa"), [0, 1]);
        assert_eq!(places("ää ää", "ää"), [0, 5]);
        assert!(places("a", "b").is_empty());
    }

    #[test]
    fn only_a_line_that_stands_for_others_is_not_meant() {
        for line in [
            "// ... rest of code unchanged ...", "# ... existing code ...", "    /* … rest of the file … */", "[... 40 more lines]",
            "<!-- ... the rest remains the same ... -->", "... (unchanged)", "<<<<<<< SEARCH", ">>>>>>> REPLACE", "*** Begin Patch",
        ] {
            assert!(not_meant("a\n", &format!("a\n{line}\nb\n")).is_some(), "{line}");
            assert!(not_meant(&format!("{line}\n"), &format!("a\n{line}\n")).is_none(), "in the file already: {line}");
        }
        for line in [
            "// the rest of the code is unchanged", "...", "print('...')", "loading...", "let rest = [...existing, code];", "<<<<<<< HEAD",
            "=======", ">>>>>>> main", "f(...args)", "println!(\"[... {n} more lines]\")", "Wait for the rest of the files",
        ] {
            assert_eq!(not_meant("a\n", line), None, "{line}");
        }
    }
}
