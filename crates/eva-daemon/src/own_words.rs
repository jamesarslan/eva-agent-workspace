//! What a person asks for in their own message besides the work itself: a thinking level, another
//! model, or a text with its sources. Fixed rules read it, without a model, and they are strict: a
//! wish that is not clear changes nothing. Quoted, pasted and marked text is never a wish.

mod level;
mod sources;
#[cfg(test)]
mod tests;

pub(crate) use level::{asked, may_ask, Names};
pub(crate) use sources::wants_sources;

/// Stands for a part that is not the person's own wording: a quote, code, a file name, an address.
const GONE: &str = "\u{fffc}";
/// Above this length a message usually holds a pasted text.
const LONG: usize = 700;
/// The last line of a long message is the person's own when it is not longer than this.
const LAST_LINE: usize = 300;
/// "Explain this: …" and "the docs say: …": what follows is somebody else's text.
const CITES: [&str; 26] = [
    "this", "these", "following", "says", "say", "said", "wrote", "text", "quote", "sentence", "error", "message", "article", "docs",
    "note", "reads", "example", "prompt", "title", "headline", "post", "output", "log", "paragraph", "advice", "answer",
];

fn is_stop(word: &str) -> bool {
    matches!(word, "." | "," | ":" | "?")
}

/// Whether the word at `at` begins a part of a sentence.
fn starts(words: &[String], at: usize) -> bool {
    at == 0 || is_stop(&words[at - 1])
}

fn is(words: &[String], at: usize, any: &[&str]) -> bool {
    words.get(at).is_some_and(|word| any.contains(&word.as_str()))
}

/// The sentence around `at`, not further away than `reach` words on each side.
fn before(words: &[String], at: usize, reach: usize) -> &[String] {
    let from = at.saturating_sub(reach);
    let stop = words[from..at].iter().rposition(|w| w == "." || w == "?").map_or(from, |stop| from + stop + 1);
    &words[stop..at]
}

fn after(words: &[String], at: usize, reach: usize) -> &[String] {
    let rest = &words[at.min(words.len())..];
    let end = rest.iter().position(|w| w == "." || w == "?").unwrap_or(rest.len());
    &rest[..end.min(reach)]
}

fn any_of(words: &[String], any: &[&str]) -> bool {
    words.iter().any(|word| any.contains(&word.as_str()))
}

/// Take out every part between `open` and `close`. One that never closes stays, or ends the text.
fn cut(text: &str, open: &str, close: &str, to_the_end: bool) -> String {
    let (mut out, mut rest) = (String::new(), text);
    while let Some(at) = rest.find(open) {
        let inside = &rest[at + open.len()..];
        let Some(end) = inside.find(close) else {
            if !to_the_end {
                break;
            }
            out.push_str(&rest[..at]);
            rest = "";
            break;
        };
        out.push_str(&rest[..at]);
        out.push_str(&format!(" {GONE} "));
        rest = &inside[end + close.len()..];
    }
    out + rest
}

/// `<note>…</note>` goes with what it holds, any other tag goes alone.
fn without_tags(text: &str) -> String {
    let (mut out, mut rest) = (String::new(), text);
    while let Some(at) = rest.find('<') {
        let tag = &rest[at + 1..];
        let name: String = tag.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).collect();
        let Some(end) = tag.find('>').filter(|_| !name.is_empty() || tag.starts_with('/')) else {
            out.push_str(&rest[..=at]);
            rest = tag;
            continue;
        };
        let close = format!("</{name}>");
        let behind = &tag[end + 1..];
        out.push_str(&rest[..at]);
        out.push_str(&format!(" {GONE} "));
        rest = behind.find(&close).filter(|_| !name.is_empty()).map_or(behind, |to| &behind[to + close.len()..]);
    }
    out + rest
}

/// The lines a person wrote. Of a long message with several lines only the first one and a short
/// last one count, because the middle is mostly pasted.
fn own_lines(text: &str) -> Vec<&str> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with(['>', '|'])).collect();
    match lines.as_slice() {
        [first, .., last] if text.chars().count() > LONG => {
            let last = (last.chars().count() <= LAST_LINE).then_some(*last);
            [Some(*first), last].into_iter().flatten().collect()
        }
        _ => lines,
    }
}

/// A file name, an address, a setting or another word that names a thing and wishes nothing.
fn foreign(word: &str) -> bool {
    let ending = word.rsplit_once('.').is_some_and(|(name, ending)| {
        !name.is_empty() && ending.len() <= 8 && ending.starts_with(|c: char| c.is_alphabetic())
    });
    ending || word.contains(|c| "/\\@=_#$%{}<>|+^~*".contains(c))
}

fn read_word(raw: &str, out: &mut Vec<String>) {
    let head = raw.trim_start_matches(|c: char| !c.is_alphanumeric() && !"./#@$~\u{fffc}".contains(c));
    let core = head.trim_end_matches(|c: char| !c.is_alphanumeric() && c != '\u{fffc}');
    if core.is_empty() {
        // A lone dash stands between two thoughts.
        if raw.contains(['-', '–', '—']) {
            out.push(",".into());
        }
    } else if core == GONE || foreign(core) {
        out.push(GONE.into());
    } else {
        for part in core.split(',') {
            let plain = part.replace(['\'', '’'], "").to_lowercase();
            out.extend(plain.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_owned));
            out.push(",".into());
        }
        out.pop();
    }
    out.extend(head[core.len()..].chars().filter_map(|c| match c {
        '?' => Some("?".into()),
        '.' | '!' | ';' | '…' => Some(".".into()),
        ',' | ')' | ']' | '—' => Some(",".into()),
        ':' => Some(":".into()),
        _ => None,
    }));
}

/// The message as small words, each stop as a word of its own. A new line ends a sentence.
fn words(text: &str) -> Vec<String> {
    let mut text = cut(text, "```", "```", true);
    for (open, close) in [("`", "`"), ("„", "“"), ("“", "”"), ("«", "»"), ("\"", "\"")] {
        text = cut(&text, open, close, false);
    }
    let text = without_tags(&text);
    let mut all = Vec::new();
    for line in own_lines(&text) {
        let from = all.len();
        line.split_whitespace().for_each(|raw| read_word(raw, &mut all));
        let cites = (from..all.len()).find(|at| all[*at] == ":" && any_of(&all[at.saturating_sub(3).max(from)..*at], &CITES));
        if let Some(at) = cites {
            let whole = at + 1 == all.len();
            all.truncate(at);
            if whole {
                break;
            }
        }
        all.push(".".into());
    }
    all
}
