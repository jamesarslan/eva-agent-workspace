//! What a line for a shell starts with `&`, so that it can go on when the time of the line runs out.

/// The jobs that a line leaves to themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Jobs {
    /// How many the shell of the line starts itself. One in brackets belongs to a shell of its own.
    pub(super) own: usize,
    /// Whether the line has a `wait` for them.
    pub(super) waited_for: bool,
}

/// `None` when nothing goes on by itself. An `&` in quotes, in a comment, in the text that `<<`
/// passes on, or as a part of `&&`, `|&`, `2>&1` and `&>` starts nothing.
pub(super) fn jobs_of(line: &str) -> Option<Jobs> {
    let line = line.as_bytes();
    let mut jobs = Jobs { own: 0, waited_for: false };
    let (mut any, mut brackets, mut at) = (false, 0usize, 0);
    let mut passed_on: Vec<PassedOn> = Vec::new();
    while let Some(&byte) = line.get(at) {
        let (before, rest) = (at.checked_sub(1).map_or(b' ', |at| line[at]), &line[at..]);
        at += match byte {
            b'\\' => 2,
            b'\'' | b'"' => quoted_len(rest),
            b'#' if is_between_words(before) => rest.iter().take_while(|byte| **byte != b'\n').count(),
            b'\n' => 1 + passed_on.drain(..).fold(0, |len, text| len + text.len_in(&rest[1 + len..])),
            b'<' if rest.starts_with(b"<<<") => 3,
            b'<' if rest.starts_with(b"<<") => {
                let (text, len) = PassedOn::named_in(&rest[2..]);
                passed_on.push(text);
                2 + len
            }
            b'&' => {
                if !b"&<>|".contains(&before) && !rest[1..].starts_with(b"&") && !rest[1..].starts_with(b">") {
                    any = true;
                    jobs.own += usize::from(brackets == 0);
                }
                1
            }
            b'(' | b')' => {
                brackets = if byte == b'(' { brackets + 1 } else { brackets.saturating_sub(1) };
                1
            }
            b'w' if is_between_words(before) && rest.starts_with(b"wait") => {
                jobs.waited_for |= rest.get(4).is_none_or(|byte| is_between_words(*byte));
                4
            }
            _ => 1,
        };
    }
    any.then_some(jobs)
}

fn is_between_words(byte: u8) -> bool {
    byte.is_ascii_whitespace() || b";&|()".contains(&byte)
}

/// How long the text in quotes is that `text` starts with, quotes included.
fn quoted_len(text: &[u8]) -> usize {
    let mut at = 1;
    while text.get(at).is_some_and(|byte| *byte != text[0]) {
        at += if text[0] == b'"' && text[at] == b'\\' { 2 } else { 1 };
    }
    at + 1
}

/// The text after `<<WORD`, up to a line with only that word.
struct PassedOn {
    end: Vec<u8>,
}

impl PassedOn {
    /// Read the word, and how long it is with what stands before it.
    fn named_in(text: &[u8]) -> (Self, usize) {
        let start = text.iter().take_while(|byte| b"- \t".contains(byte)).count();
        let word = &text[start..];
        let len = word.iter().take_while(|byte| !is_between_words(**byte) && !b"<>".contains(byte)).count();
        let end = word[..len].iter().copied().filter(|byte| !b"'\"\\".contains(byte)).collect();
        (Self { end }, start + len)
    }

    fn len_in(&self, text: &[u8]) -> usize {
        let mut len = 0;
        for line in text.split_inclusive(|byte| *byte == b'\n') {
            len += line.len();
            if line.trim_ascii() == self.end {
                break;
            }
        }
        len
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_really_starts_a_job_counts() {
        for (line, own, waited_for) in [
            ("server &", 1, false),
            ("server > server.log 2>&1 & sleep 1; curl -s localhost:3000", 1, false),
            ("a & b& c", 2, false),
            ("a & b & wait", 2, true),
            ("a & npx wait-on x && await; wait; echo done", 1, true),
            ("(server &); client", 0, false),
            ("x=$(date) ; (a; b) ; server & client", 1, false),
            ("echo \"it's \\\" & \" 'a & b' \\& ; server &", 1, false),
            ("cat > m.rs <<'END' && server & client\nfn f(a: &str) {} // it's & more\nwait\nEND\ncat <<-E; d &\n\tx & y\n\tE\ne &", 3, false),
        ] {
            assert_eq!(jobs_of(line), Some(Jobs { own, waited_for }), "{line}");
        }
    }

    #[test]
    fn a_line_without_a_job_has_none() {
        for line in [
            "", "a && b", "a |& tee log", "a > log 2>&1", "a &> log", "a >& log", "echo 'a & b", "echo \"a & b\"", "ls # a & b", "echo \\",
            "cat <<E\n a & b\nE", "cat <<E\n a & b", "cat <<< 'a & b'", "wait", "cat <<",
        ] {
            assert_eq!(jobs_of(line), None, "{line}");
        }
    }
}
