//! A text inside a message, in a fence that it cannot close.

/// The start of `text` up to a whole line, at most `most` bytes.
pub fn first_lines(text: &str, most: usize) -> &str {
    if text.len() <= most {
        return text;
    }
    let mut end = most;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..text[..end].rfind('\n').map_or(end, |at| at + 1)]
}

/// `text` between two lines of backticks that are longer than any in it.
pub fn fenced(text: &str) -> String {
    let longest = text.lines().map(|l| l.trim_start().bytes().take_while(|b| *b == b'`').count()).max();
    let fence = "`".repeat(longest.unwrap_or(0).max(2) + 1);
    format!("{fence}\n{}\n{fence}", text.trim_end())
}

/// What a model reads of a text file. `most` cuts it at a whole line, and `rest` says how to read on
/// from the line it gets.
pub fn quoted(body: &str, most: usize, rest: impl Fn(usize) -> String) -> String {
    let shown = first_lines(body, most);
    let more = if shown.len() < body.len() { format!("\n{}", rest(shown.lines().count() + 1)) } else { String::new() };
    format!("{}{more}", fenced(shown))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_cannot_leave_its_fence_and_a_long_one_says_how_to_read_on() {
        assert_eq!(quoted("a\n```\nb\n", 100, |_| unreachable!()), "````\na\n```\nb\n````");
        let long = "name,amount\n".repeat(1000);
        assert!(quoted(&long, 1_000, |line| format!("from {line}")).ends_with("name,amount\n```\nfrom 84"));
        assert_eq!(first_lines("éé", 3), "é");
    }
}
