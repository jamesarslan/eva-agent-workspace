//! Inline Markdown parsing and styling: emphasis, code spans, links, HTML entities, and math
//! signs (`$...$`, `\(...\)`, and word-leading `\command`).

use super::math;
use crate::text::{can_break, clean, is_cjk, is_unbreakable_word};
use crate::theme::Role;
use crate::Paint;
use unicode_segmentation::UnicodeSegmentation;

/// Unsettled tail beyond this length is flushed at the last blank to stay linear.
pub(super) const LONG: usize = 1024;
/// A single open sign, which is often only that sign, holds the text behind it back this long.
pub(super) const SHORT: usize = 80;
/// Bold, code and an address hold it back this long, three rows or so.
pub(super) const WIDE: usize = 240;

#[derive(Clone, PartialEq, Eq, Default)]
pub(super) enum Look {
    #[default]
    Text,
    Bold,
    Italic,
    BoldItalic,
    Code,
    ItalicCode,
    Dim,
    Heading,
    /// Link label, with an optional URL for OSC 8 clickable links.
    Link(Option<String>),
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Span {
    pub(super) look: Look,
    pub(super) text: String,
}

impl Span {
    pub(super) fn new(look: Look, text: impl Into<String>) -> Self {
        Self { look, text: text.into() }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BaseLook {
    Prose,
    Quote,
    Heading(u8),
    TableHead,
}

pub(super) enum Item {
    Space,
    Unit(Vec<Span>),
}

pub(super) struct Inline {
    pub(super) spans: Vec<Span>,
    /// Up to here the text can no longer change its look or glue to later signs.
    pub(super) settled: usize,
    /// Whether an unclosed mark was seen.
    pub(super) open: bool,
}

/// How far a mark may be from its end. A text that is whole need not wait for it.
fn reach(at_end: bool, wide: bool) -> usize {
    match (at_end, wide) {
        (true, _) => LONG,
        (_, true) => WIDE,
        _ => SHORT,
    }
}

/// Style a span according to its inline look and enclosing block base look.
pub(super) fn paint_span(paint: Paint, base: BaseLook, look: &Look, text: &str) -> String {
    match look {
        Look::Code => match base {
            BaseLook::Quote => paint.styled("3", Role::Code, text),
            _ => paint.code_text(text),
        },
        Look::ItalicCode => paint.styled("3", Role::Code, text),
        Look::Link(url) => paint.link(text, url.as_deref()),
        Look::Dim => paint.dim(text),
        Look::Heading => paint.role(Role::Heading, text),
        Look::Text => match base {
            BaseLook::Prose => paint.signs().write(text),
            BaseLook::Quote => paint.italic(text),
            BaseLook::TableHead | BaseLook::Heading(1 | 2) => paint.role(Role::Heading, text),
            BaseLook::Heading(3) => paint.role(Role::Subheading, text),
            BaseLook::Heading(_) => paint.bold(text),
        },
        Look::Bold => match base {
            BaseLook::Prose => paint.role(Role::Bold, text),
            BaseLook::Quote => paint.styled("1;3", Role::Bold, text),
            BaseLook::TableHead | BaseLook::Heading(1 | 2) => paint.role(Role::Heading, text),
            BaseLook::Heading(3) => paint.role(Role::Subheading, text),
            BaseLook::Heading(_) => paint.bold(text),
        },
        Look::Italic => match base {
            BaseLook::Prose | BaseLook::Quote => paint.italic(text),
            BaseLook::TableHead | BaseLook::Heading(1 | 2) => paint.styled("1;3", Role::Heading, text),
            BaseLook::Heading(3) => paint.styled("1;3", Role::Subheading, text),
            BaseLook::Heading(_) => paint.styled("1;3", Role::Text, text),
        },
        Look::BoldItalic => match base {
            BaseLook::Prose | BaseLook::Quote => paint.styled("1;3", Role::Bold, text),
            BaseLook::TableHead | BaseLook::Heading(1 | 2) => paint.styled("1;3", Role::Heading, text),
            BaseLook::Heading(3) => paint.styled("1;3", Role::Subheading, text),
            BaseLook::Heading(_) => paint.styled("1;3", Role::Text, text),
        },
    }
}

/// Group spans into spaces and unbreakable units (whole Latin words, CJK break units).
pub(super) fn spans_to_items(spans: &[Span]) -> Vec<Item> {
    let mut items = Vec::new();
    let mut word: Vec<Span> = Vec::new();
    let flush_word = |word: &mut Vec<Span>, items: &mut Vec<Item>| {
        if word.is_empty() {
            return;
        }
        let taken = std::mem::take(word);
        let ascii = taken.iter().all(|s| s.text.is_ascii());
        let all_code = taken.iter().all(|s| matches!(s.look, Look::Code | Look::ItalicCode));
        if ascii || all_code {
            items.push(Item::Unit(taken));
            return;
        }
        let whole: String = taken.iter().map(|s| s.text.as_str()).collect();
        if is_unbreakable_word(&whole) {
            items.push(Item::Unit(taken));
            return;
        }
        let mut cur: Vec<Span> = Vec::new();
        let mut prev: Option<char> = None;
        for span in taken {
            for g in span.text.graphemes(true) {
                if let (Some(p), Some(n)) = (prev, g.chars().next()) {
                    if can_break(p, n) && !cur.is_empty() {
                        items.push(Item::Unit(std::mem::take(&mut cur)));
                    }
                }
                if let Some(last) = cur.last_mut().filter(|l| l.look == span.look) {
                    last.text.push_str(g);
                } else {
                    cur.push(Span::new(span.look.clone(), g));
                }
                prev = g.chars().next_back();
            }
        }
        if !cur.is_empty() {
            items.push(Item::Unit(cur));
        }
    };

    for span in spans {
        let mut start = 0;
        let mut in_space = false;
        for (i, c) in span.text.char_indices() {
            if c.is_whitespace() {
                if !in_space {
                    if start < i {
                        word.push(Span::new(span.look.clone(), &span.text[start..i]));
                    }
                    flush_word(&mut word, &mut items);
                    if !matches!(items.last(), Some(Item::Space)) {
                        items.push(Item::Space);
                    }
                    in_space = true;
                }
                start = i + c.len_utf8();
            } else {
                in_space = false;
            }
        }
        if start < span.text.len() {
            word.push(Span::new(span.look.clone(), &span.text[start..]));
        }
    }
    flush_word(&mut word, &mut items);
    items
}

pub(super) fn inline_spans(text: &str, paint: Paint) -> Vec<Span> {
    inline(text, None, true, false, paint.links()).spans
}

/// Byte offset after at most `n` chars in `s`, and whether `s` has more than `n` chars.
fn take_chars(s: &str, n: usize) -> (usize, bool) {
    match s.char_indices().nth(n) {
        Some((idx, _)) => (idx, true),
        None => (s.len(), false),
    }
}

/// Read bold, italic, strike, code, links, math symbols and HTML entities.
pub(super) fn inline(text: &str, prev_char: Option<char>, at_end: bool, in_url: bool, links_on: bool) -> Inline {
    let mut spans: Vec<Span> = Vec::new();
    let mut open = false;
    let mut settled = 0;
    let mut plain = String::new();
    let mut at = 0;
    let mut last_plain: Option<char> = prev_char;
    let mut word_has_scheme = in_url;
    let mut word_is_path = false;
    let mut word_start = prev_char.is_none_or(char::is_whitespace);

    while let Some(c) = text[at..].chars().next() {
        let rest = &text[at..];
        let before = if at > 0 { text[..at].chars().next_back() } else { prev_char };
        if word_start && !c.is_whitespace() {
            word_is_path = rest.starts_with('/')
                || rest.starts_with("./")
                || rest.starts_with("../")
                || rest.starts_with("~/");
            word_start = false;
        }
        if !word_has_scheme && rest.starts_with("://") {
            word_has_scheme = true;
        }

        let found = match c {
            '\\' => match rest[1..].chars().next() {
                Some('(') => match paren_math(rest, at_end) {
                    Found::No => {
                        if !open && at > 0 && !word_has_scheme && !word_is_path {
                            if let Some(p) = last_plain {
                                if can_break(p, '(') {
                                    settled = at;
                                }
                            }
                        }
                        plain.push('(');
                        last_plain = Some('(');
                        at += 2;
                        continue;
                    }
                    other => other,
                },
                Some(x) if x.is_ascii_punctuation() => {
                    if !open && at > 0 && !word_has_scheme && !word_is_path {
                        if let Some(p) = last_plain {
                            if can_break(p, x) {
                                settled = at;
                            }
                        }
                    }
                    plain.push(x);
                    last_plain = Some(x);
                    at += 2;
                    continue;
                }
                Some(x) if x.is_ascii_alphabetic() => {
                    let starts_word = !word_has_scheme
                        && !word_is_path
                        && before.is_none_or(|b| b.is_whitespace() || matches!(b, '(' | '[' | '{'));
                    if starts_word { latex_command(rest, at_end) } else { Found::No }
                }
                None if !at_end => Found::Open,
                _ => Found::No,
            },
            '`' => code(rest, at_end),
            '*' | '_' if !word_has_scheme => emphasis(rest, c, before, at_end, links_on),
            '~' if !word_has_scheme => strike(rest, at_end, links_on),
            '!' if !word_has_scheme => image_fallback(rest, at_end),
            '[' => link(rest, at_end, links_on),
            '$' => dollar_math(rest, at_end),
            '&' => entity(rest, at_end),
            _ => Found::No,
        };
        match found {
            Found::Yes(more, used) => {
                let first_out = more.iter().find_map(|s| s.text.chars().next());
                if !open && at > 0 && !word_has_scheme && !word_is_path {
                    if let Some(first) = first_out {
                        if first.is_whitespace() || last_plain.is_some_and(|p| can_break(p, first)) {
                            settled = at;
                        }
                    }
                }
                if !plain.is_empty() {
                    spans.push(Span::new(Look::Text, std::mem::take(&mut plain)));
                }
                let mut ends_space = false;
                let mut had_space = false;
                for s in &more {
                    for ch in s.text.chars() {
                        if ch.is_whitespace() {
                            ends_space = true;
                            had_space = true;
                            last_plain = None;
                        } else {
                            ends_space = false;
                            last_plain = Some(ch);
                        }
                    }
                }
                if had_space {
                    word_has_scheme = false;
                    word_is_path = false;
                    word_start = ends_space;
                }
                spans.extend(more);
                at += used;
                if !open && ends_space {
                    settled = at;
                }
            }
            Found::Open => {
                open = true;
                let run = if "*_~`".contains(c) { rest.len() - rest.trim_start_matches(c).len() } else { c.len_utf8() };
                plain.push_str(&rest[..run]);
                last_plain = Some(c);
                at += run;
            }
            Found::No => {
                if c.is_whitespace() {
                    if !open {
                        settled = at + c.len_utf8();
                    }
                    word_has_scheme = false;
                    word_is_path = false;
                    word_start = true;
                    last_plain = None;
                    plain.push(c);
                    at += c.len_utf8();
                } else {
                    if !open && at > 0 && !word_has_scheme && !word_is_path {
                        if let Some(p) = last_plain {
                            if can_break(p, c) {
                                settled = at;
                            }
                        }
                    }
                    let run = if "*_~`".contains(c) { rest.len() - rest.trim_start_matches(c).len() } else { c.len_utf8() };
                    plain.push_str(&rest[..run]);
                    last_plain = Some(c);
                    at += run;
                }
            }
        }
    }
    if !plain.is_empty() {
        spans.push(Span::new(Look::Text, plain));
    }
    Inline { spans, settled, open }
}

enum Found {
    Yes(Vec<Span>, usize),
    /// Looks like the start of a mark, but its end is not here.
    Open,
    No,
}

fn code(rest: &str, at_end: bool) -> Found {
    let ticks = rest.len() - rest.trim_start_matches('`').len();
    if ticks == rest.len() {
        return if at_end { Found::No } else { Found::Open };
    }
    let (cap, exceeded) = take_chars(&rest[ticks..], reach(at_end, true));
    let limit_end = ticks + cap;
    let mark = &rest[..ticks];
    let mut from = ticks;
    while let Some(i) = rest[from..limit_end].find(mark) {
        let end = from + i;
        let run = rest[end..].len() - rest[end..].trim_start_matches('`').len();
        if run == ticks {
            if end + run == rest.len() && !at_end {
                return Found::Open;
            }
            return Found::Yes(vec![Span::new(Look::Code, &rest[ticks..end])], end + ticks);
        }
        from = end + run;
        if from >= limit_end {
            break;
        }
    }
    if exceeded || at_end { Found::No } else { Found::Open }
}

/// Skip over an inline code span starting at `s[at]` (which is `` ` ``) within `s[..limit]`.
fn skip_code_span(s: &str, at: usize, limit: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let ticks = bytes[at..limit].iter().take_while(|&&b| b == b'`').count();
    let mut i = at + ticks;
    while i < limit {
        if bytes[i] == b'`' {
            let run = bytes[i..limit].iter().take_while(|&&b| b == b'`').count();
            if run == ticks {
                return Some(i + run);
            }
            i += run;
        } else {
            i += 1;
        }
    }
    None
}

/// Skip over a markdown link `[...](...)` starting at `s[at]` (which is `[`) within `s[..limit]`.
fn skip_link_span(s: &str, at: usize, limit: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = at + 1;
    while i < limit {
        if bytes[i] == b'\\' && i + 1 < limit {
            i += 2;
        } else if bytes[i] == b'`' {
            i = skip_code_span(s, i, limit).unwrap_or(i + 1);
        } else if bytes[i] == b']' {
            if i + 1 < limit && bytes[i + 1] == b'(' {
                let mut j = i + 2;
                let mut depth = 1usize;
                while j < limit && depth > 0 {
                    if bytes[j] == b'\\' && j + 1 < limit {
                        j += 2;
                        continue;
                    }
                    if bytes[j] == b'(' {
                        depth += 1;
                    } else if bytes[j] == b')' {
                        depth -= 1;
                    }
                    j += 1;
                }
                if depth == 0 {
                    return Some(j);
                }
            }
            return None;
        } else {
            i += 1;
        }
    }
    None
}

fn combine_look(outer: &Look, inner: Look) -> Look {
    match (outer, inner) {
        (Look::Bold, Look::Text) => Look::Bold,
        (Look::Bold, Look::Italic) => Look::BoldItalic,
        (Look::Italic, Look::Text) => Look::Italic,
        (Look::Italic, Look::Bold) => Look::BoldItalic,
        (Look::Italic | Look::BoldItalic, Look::Code) => Look::ItalicCode,
        (Look::BoldItalic, Look::Text | Look::Bold | Look::Italic) => Look::BoldItalic,
        (_, other) => other,
    }
}

fn emphasis(rest: &str, mark: char, before: Option<char>, at_end: bool, links_on: bool) -> Found {
    let run = rest.len() - rest.trim_start_matches(mark).len();
    if run == rest.len() {
        return if at_end { Found::No } else { Found::Open };
    }
    let next = rest[run..].chars().next();
    if next.is_some_and(char::is_whitespace) {
        return Found::No;
    }
    // `snake_case`, `2 * 3` and `a*b` are not marks; relax beside CJK letters or punctuation.
    let before_blocks = before.is_some_and(|b| b.is_alphanumeric() && !is_cjk(b));
    if before_blocks && !next.is_some_and(is_cjk) {
        return Found::No;
    }
    let size = run.min(3);
    let look = match size {
        3 => Look::BoldItalic,
        2 => Look::Bold,
        _ => Look::Italic,
    };
    let wide = size >= 2 || rest[run..].contains('`') || rest[run..].contains("](");
    let (cap, exceeded) = take_chars(&rest[run..], reach(at_end, wide));
    let limit_end = run + cap;
    let mark_byte = mark as u8;
    let bytes = rest.as_bytes();
    let mut i = run;
    while i < limit_end {
        match bytes[i] {
            b'\\' if i + 1 < limit_end => {
                i += 2;
                continue;
            }
            b'`' => {
                if let Some(after_code) = skip_code_span(rest, i, limit_end) {
                    i = after_code;
                    continue;
                }
                if !at_end && !exceeded {
                    return Found::Open;
                }
                i += 1;
                continue;
            }
            b'[' => {
                if let Some(after_link) = skip_link_span(rest, i, limit_end) {
                    i = after_link;
                    continue;
                }
                i += 1;
                continue;
            }
            b if b == mark_byte => {
                let close_run = bytes[i..].iter().take_while(|&&x| x == mark_byte).count();
                if close_run < size {
                    i += close_run;
                    continue;
                }
                let end = i;
                let close_end = end + size;
                if close_end > limit_end {
                    break;
                }
                let inner = &rest[size..end];
                let after = rest[close_end..].chars().next();
                if after.is_none() && !at_end {
                    return Found::Open;
                }
                let longer = close_run > size;
                let inner_cjk = inner.chars().next_back().is_some_and(is_cjk);
                let word = mark == '_' && after.is_some_and(|a| a.is_alphanumeric() && !is_cjk(a)) && !inner_cjk;
                if inner.is_empty() || inner.ends_with(char::is_whitespace) || word || (longer && size == 1) {
                    i += close_run;
                    continue;
                }
                // E.g. `**bold *both***` where closing run is longer than opening run.
                let (inner_end, total_used) = if longer && size == 2 && close_run == 3 {
                    (end + 1, end + 3)
                } else {
                    (end, close_end)
                };
                if total_used > limit_end {
                    break;
                }
                if total_used == rest.len() && !at_end {
                    return Found::Open;
                }
                let spans = inline(&rest[size..inner_end], None, true, false, links_on).spans;
                let spans = spans.into_iter().map(|s| Span::new(combine_look(&look, s.look), s.text)).collect();
                return Found::Yes(spans, total_used);
            }
            _ => {
                i += rest[i..].chars().next().map_or(1, char::len_utf8);
            }
        }
    }
    if exceeded || at_end { Found::No } else { Found::Open }
}

fn strike(rest: &str, at_end: bool, links_on: bool) -> Found {
    let run = rest.len() - rest.trim_start_matches('~').len();
    if run == 1 {
        return if rest.len() == 1 && !at_end { Found::Open } else { Found::No };
    }
    if run != 2 {
        return Found::No;
    }
    if rest.len() == 2 {
        return if at_end { Found::No } else { Found::Open };
    }
    if rest[2..].chars().next().is_some_and(char::is_whitespace) {
        return Found::No;
    }
    let (cap, exceeded) = take_chars(&rest[2..], reach(at_end, true));
    let limit_end = 2 + cap;
    let bytes = rest.as_bytes();
    let mut i = 2;
    while i < limit_end {
        if bytes[i] == b'\\' && i + 1 < limit_end {
            i += 2;
            continue;
        }
        if bytes[i] == b'`' {
            if let Some(after_code) = skip_code_span(rest, i, limit_end) {
                i = after_code;
                continue;
            }
        }
        if bytes[i] == b'~' && i + 1 < limit_end && bytes[i + 1] == b'~' {
            let end = i;
            let inner = &rest[2..end];
            let after = rest[end + 2..].chars().next();
            if after.is_none() && !at_end {
                return Found::Open;
            }
            if inner.is_empty() || inner.ends_with(char::is_whitespace) || after == Some('~') {
                i = end + rest[end..].len() - rest[end..].trim_start_matches('~').len();
                continue;
            }
            let spans = inline(inner, None, true, false, links_on).spans;
            let spans = spans.into_iter().map(|s| Span::new(if s.look == Look::Text { Look::Dim } else { s.look }, s.text)).collect();
            return Found::Yes(spans, end + 2);
        }
        i += rest[i..].chars().next().map_or(1, char::len_utf8);
    }
    if exceeded || at_end { Found::No } else { Found::Open }
}

fn image_fallback(rest: &str, at_end: bool) -> Found {
    if rest.len() == 1 {
        return if at_end { Found::No } else { Found::Open };
    }
    if !rest.starts_with("![") {
        return Found::No;
    }
    let inner = &rest[1..];
    let (cap, exceeded) = take_chars(&inner[1..], reach(at_end, inner.contains("](")));
    let limit_end = 1 + cap;
    let Some(close_rel) = inner[1..limit_end].find(']') else {
        return if exceeded || at_end { Found::No } else { Found::Open };
    };
    let close = 1 + close_rel;
    match inner[close + 1..].chars().next() {
        None => if exceeded || at_end { Found::No } else { Found::Open },
        Some('(') => {
            if close + 2 >= limit_end {
                return if exceeded || at_end { Found::No } else { Found::Open };
            }
            let bytes = inner.as_bytes();
            let mut j = close + 2;
            let mut depth = 1usize;
            while j < limit_end && depth > 0 {
                if bytes[j] == b'\\' && j + 1 < limit_end {
                    j += 2;
                    continue;
                }
                if bytes[j] == b'(' {
                    depth += 1;
                } else if bytes[j] == b')' {
                    depth -= 1;
                }
                j += 1;
            }
            if depth != 0 {
                return if exceeded || at_end { Found::No } else { Found::Open };
            }
            let end_paren = j - 1;
            let name = &inner[1..close];
            let mut target = inner[close + 2..end_paren].trim();
            if target.starts_with('<')
                && target.ends_with('>')
                && target.len() > 2
                && !target[1..target.len() - 1].contains(['<', '>'])
            {
                target = &target[1..target.len() - 1];
            }
            let mut spans = if name.is_empty() {
                Vec::new()
            } else {
                inline(name, None, true, false, false).spans
            };
            let plain_name: String = spans.iter().map(|s| s.text.as_str()).collect();
            if spans.is_empty() && !target.is_empty() {
                spans.push(Span::new(Look::Dim, target));
            } else if plain_name != target && !target.is_empty() {
                spans.push(Span::new(Look::Dim, format!(" ({target})")));
            }
            Found::Yes(spans, 1 + j)
        }
        _ => Found::No,
    }
}

fn link(rest: &str, at_end: bool, links_on: bool) -> Found {
    let (cap, exceeded) = take_chars(&rest[1..], reach(at_end, rest.contains("](")));
    let limit_end = 1 + cap;
    let Some(close_rel) = rest[1..limit_end].find(']') else {
        return if exceeded || at_end { Found::No } else { Found::Open };
    };
    let close = 1 + close_rel;
    match rest[close + 1..].chars().next() {
        None => if exceeded || at_end { Found::No } else { Found::Open },
        Some('(') => {
            if close + 2 >= limit_end {
                return if exceeded || at_end { Found::No } else { Found::Open };
            }
            let Some(end_rel) = rest[close + 2..limit_end].find(')') else {
                return if exceeded || at_end { Found::No } else { Found::Open };
            };
            let (name, target) = (&rest[1..close], &rest[close + 2..close + 2 + end_rel]);
            let clickable = links_on && crate::paint::is_clickable_url(target);
            let link_look = Look::Link(clickable.then(|| target.to_string()));
            let mut spans: Vec<Span> = inline(name, None, true, false, links_on)
                .spans
                .into_iter()
                .map(|s| Span::new(if matches!(s.look, Look::Code | Look::ItalicCode) { s.look } else { link_look.clone() }, s.text))
                .collect();
            let plain_name: String = spans.iter().map(|s| s.text.as_str()).collect();
            if spans.is_empty() && !target.is_empty() {
                spans.push(Span::new(link_look, target));
            } else if !clickable && plain_name != target && !target.is_empty() {
                spans.push(Span::new(Look::Dim, format!(" ({target})")));
            }
            Found::Yes(spans, close + 2 + end_rel + 1)
        }
        _ => Found::No,
    }
}

fn latex_command(rest: &str, at_end: bool) -> Found {
    let after = &rest[1..];
    let len = after.bytes().take_while(u8::is_ascii_alphabetic).count();
    if len == 0 {
        return Found::No;
    }
    if 1 + len == rest.len() && !at_end && len <= 20 {
        return Found::Open;
    }
    // A following backslash indicates a path such as `\times\beta`, not a math sign.
    if rest.as_bytes().get(1 + len) == Some(&b'\\') {
        return Found::No;
    }
    match math::bare_command(rest) {
        Some((sym, used)) => Found::Yes(vec![Span::new(Look::Text, sym)], used),
        None => Found::No,
    }
}

fn paren_math(rest: &str, at_end: bool) -> Found {
    let (cap, exceeded) = take_chars(&rest[2..], reach(at_end, true));
    let limit_end = 2 + cap;
    let bytes = rest.as_bytes();
    let mut i = 2;
    while i < limit_end {
        if bytes[i] == b'\\' {
            if i + 1 >= limit_end {
                return if exceeded || at_end { Found::No } else { Found::Open };
            }
            if bytes[i + 1] == b')' {
                let close_end = i + 2;
                let inner = rest[2..i].trim();
                let out = math::render_formula(inner).unwrap_or_else(|| rest[..close_end].to_string());
                return Found::Yes(vec![Span::new(Look::Text, out)], close_end);
            }
            i += 2;
            continue;
        }
        i += rest[i..].chars().next().map_or(1, char::len_utf8);
    }
    if exceeded || at_end { Found::No } else { Found::Open }
}

fn dollar_math(rest: &str, at_end: bool) -> Found {
    if rest.len() == 1 {
        return if at_end { Found::No } else { Found::Open };
    }
    let double = rest.starts_with("$$");
    let open_len = if double { 2 } else { 1 };
    if rest.len() == open_len {
        return if at_end { Found::No } else { Found::Open };
    }
    let first = rest[open_len..].chars().next();
    if first.is_none_or(|c| c.is_whitespace() || c == '$') {
        return Found::No;
    }
    let (cap, exceeded) = take_chars(&rest[open_len..], reach(at_end, double));
    let limit_end = open_len + cap;
    let bytes = rest.as_bytes();
    let mut i = open_len;
    while i < limit_end {
        if bytes[i] == b'\\' && i + 1 < limit_end {
            i += 2;
            continue;
        }
        let closed = if double {
            i + 1 < limit_end && bytes[i] == b'$' && bytes[i + 1] == b'$'
        } else {
            bytes[i] == b'$'
        };
        if closed {
            let end = i;
            let close_end = end + open_len;
            let after = rest[close_end..].chars().next();
            if after.is_none() && !at_end {
                return Found::Open;
            }
            if !double && after.is_some_and(|c| c.is_ascii_digit()) {
                return Found::No;
            }
            let inner = &rest[open_len..end];
            if math::looks_like_math(inner) {
                if let Some(rendered) = math::render_formula(inner) {
                    return Found::Yes(vec![Span::new(Look::Text, rendered)], close_end);
                }
            }
            return Found::No;
        }
        i += rest[i..].chars().next().map_or(1, char::len_utf8);
    }
    // Prices such as "$5 per month" never hold back streaming text.
    if !double && first.is_some_and(|c| c.is_ascii_digit()) && rest[open_len..limit_end].contains(char::is_whitespace) {
        return Found::No;
    }
    if exceeded || at_end { Found::No } else { Found::Open }
}

fn entity(rest: &str, at_end: bool) -> Found {
    if rest.len() == 1 {
        return if at_end { Found::No } else { Found::Open };
    }
    if let Some(after) = rest.strip_prefix("&#") {
        return numeric_entity(after, at_end);
    }
    const NAMED: &[(&str, &str)] = &[
        ("&amp;", "&"),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&apos;", "'"),
        ("&nbsp;", " "),
    ];
    for &(code, sign) in NAMED {
        if rest.starts_with(code) {
            return Found::Yes(vec![Span::new(Look::Text, sign)], code.len());
        }
    }
    if !at_end && NAMED.iter().any(|(code, _)| code.starts_with(rest)) {
        return Found::Open;
    }
    Found::No
}

fn numeric_entity(after: &str, at_end: bool) -> Found {
    if after.is_empty() {
        return if at_end { Found::No } else { Found::Open };
    }
    let (hex, digits) = match after.as_bytes()[0] {
        b'x' | b'X' => (true, &after[1..]),
        _ => (false, after),
    };
    let prefix = 2 + usize::from(hex);
    let mut n = 0;
    for (i, b) in digits.bytes().enumerate() {
        if b == b';' {
            if n == 0 {
                return Found::No;
            }
            let Ok(val) = u32::from_str_radix(&digits[..i], if hex { 16 } else { 10 }) else {
                return Found::No;
            };
            let Some(ch) = char::from_u32(val) else {
                return Found::No;
            };
            let used = prefix + i + 1;
            if ch.is_control() {
                return Found::Yes(Vec::new(), used);
            }
            let safe = clean(&ch.to_string());
            let spans = if safe.is_empty() { Vec::new() } else { vec![Span::new(Look::Text, safe)] };
            return Found::Yes(spans, used);
        }
        let ok = if hex { b.is_ascii_hexdigit() } else { b.is_ascii_digit() };
        if !ok || n >= 8 {
            return Found::No;
        }
        n += 1;
    }
    if at_end { Found::No } else { Found::Open }
}
