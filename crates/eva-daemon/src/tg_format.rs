//! Markdown -> Telegram HTML (v0.9.0), pure and unit-tested.
//!
//! Telegram's HTML parse mode only needs `&`, `<` and `>` escaped, so model text with underscores,
//! brackets, pipes or asterisks can never break the message the way MarkdownV2 escaping can. Bold,
//! italic, strike, inline code, code blocks (monospace), links and quotes keep their formatting;
//! headings become bold lines; a table becomes one short labelled list per row. Long replies are
//! split on paragraph (block) boundaries so every message stays under Telegram's 4,096-character
//! limit; each chunk also carries its plain-text source for the fallback when Telegram rejects the
//! entities.

/// Telegram's hard limit per message (UTF-16 code units of the text).
pub const TG_LIMIT: usize = 4096;
/// Target size of one chunk's HTML (tags included, so the visible text is always below it).
pub const CHUNK_TARGET: usize = 3800;
const _: () = assert!(CHUNK_TARGET < TG_LIMIT);

/// One message: Telegram HTML plus the Markdown it came from (the plain-text fallback).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunk {
    pub html: String,
    pub plain: String,
}

pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            _ => o.push(c),
        }
    }
    o
}

fn esc_attr(s: &str) -> String {
    esc(s).replace('"', "&quot;")
}

/// UTF-16 length (how Telegram counts).
pub fn tg_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Shortens plain text to at most `max_units` UTF-16 code units (Telegram's length unit),
/// breaking at whitespace when possible and appending `…` when truncated.
pub fn shorten_text(s: &str, max_units: usize) -> String {
    let trimmed = s.trim();
    if tg_len(trimmed) <= max_units {
        return trimmed.to_string();
    }
    if max_units == 0 {
        return String::new();
    }
    if max_units == 1 {
        return "…".to_string();
    }
    let budget = max_units - 1;
    let mut out = String::new();
    let mut units = 0usize;
    let mut cut_at_boundary = false;
    let mut chars = trimmed.chars().peekable();
    while let Some(ch) = chars.next() {
        let w = ch.len_utf16();
        if units + w > budget {
            cut_at_boundary = ch.is_whitespace();
            break;
        }
        out.push(ch);
        units += w;
    }
    if !cut_at_boundary {
        if let Some(next) = chars.peek() {
            if !next.is_whitespace() {
                if let Some(ws_idx) = out.rfind(char::is_whitespace) {
                    let prefix = out[..ws_idx].trim_end();
                    if tg_len(prefix) * 2 >= budget {
                        out.truncate(prefix.len());
                    }
                }
            }
        }
    }
    let clean = out.trim_end();
    format!("{clean}…")
}

// ---------------------------------------------------------------------------------------------
// Inline
// ---------------------------------------------------------------------------------------------

fn is_ws(c: Option<char>) -> bool {
    c.is_none_or(char::is_whitespace)
}

fn is_alnum(c: Option<char>) -> bool {
    c.is_some_and(char::is_alphanumeric)
}

/// Index just past a code span starting at `i` (a run of backticks), if it closes.
fn code_span_end(c: &[char], i: usize) -> Option<(usize, usize, usize)> {
    let mut n = 0;
    while i + n < c.len() && c[i + n] == '`' {
        n += 1;
    }
    let mut j = i + n;
    while j < c.len() {
        if c[j] == '`' {
            let mut m = 0;
            while j + m < c.len() && c[j + m] == '`' {
                m += 1;
            }
            if m == n {
                return Some((i + n, j, j + m));
            }
            j += m;
        } else {
            j += 1;
        }
    }
    None
}

/// Position of the closing delimiter `d` for an opener ending at `from`, skipping code spans.
fn find_closer(c: &[char], from: usize, d: &[char]) -> Option<usize> {
    let n = d.len();
    let underscore = d[0] == '_';
    let mut j = from;
    while j + n <= c.len() {
        if c[j] == '`' {
            if let Some((_, _, end)) = code_span_end(c, j) {
                j = end;
                continue;
            }
        }
        if c[j..j + n] == *d && j > from {
            let prev = c.get(j - 1).copied();
            let next = c.get(j + n).copied();
            let same_run = (n == 1 && (next == Some(d[0]) || prev == Some(d[0]))) || (n == 2 && next == Some(d[0]));
            if !is_ws(prev) && !same_run && !(underscore && is_alnum(next)) {
                return Some(j);
            }
        }
        j += 1;
    }
    None
}

/// `[label](url)` starting at `i`: (label range, url, index past it).
fn link_at(c: &[char], i: usize) -> Option<(usize, usize, String, usize)> {
    let mut depth = 0;
    let mut j = i;
    while j < c.len() {
        match c[j] {
            '\\' => j += 1,
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            '\n' => return None,
            _ => {}
        }
        j += 1;
    }
    if j >= c.len() || c.get(j + 1) != Some(&'(') {
        return None;
    }
    let close = (j + 2..c.len()).find(|&k| c[k] == ')')?;
    let url: String = c[j + 2..close].iter().collect::<String>().trim().to_string();
    if url.is_empty() || url.contains(char::is_whitespace) {
        return None;
    }
    Some((i + 1, j, url, close + 1))
}

fn safe_url(url: &str) -> bool {
    let low = url.to_ascii_lowercase();
    ["http://", "https://", "mailto:", "tg://"].iter().any(|p| low.starts_with(p))
}

/// Inline Markdown of one line (or a few lines) to Telegram HTML.
pub fn inline(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    render_inline(&c, true)
}

fn render_inline(c: &[char], links: bool) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        // Backslash escape of ASCII punctuation.
        if ch == '\\' && c.get(i + 1).is_some_and(|n| n.is_ascii_punctuation()) {
            out.push_str(&esc(&c[i + 1].to_string()));
            i += 2;
            continue;
        }
        if ch == '`' {
            if let Some((a, b, end)) = code_span_end(c, i) {
                let mut code: String = c[a..b].iter().collect();
                if code.len() >= 2 && code.starts_with(' ') && code.ends_with(' ') && code.trim() != "" {
                    code = code[1..code.len() - 1].to_string();
                }
                out.push_str("<code>");
                out.push_str(&esc(&code));
                out.push_str("</code>");
                i = end;
            } else {
                // An unclosed run of backticks stays literal as a whole.
                while i < c.len() && c[i] == '`' {
                    out.push('`');
                    i += 1;
                }
            }
            continue;
        }
        if ch == '[' && links {
            if let Some((a, b, url, end)) = link_at(c, i) {
                let label = render_inline(&c[a..b], false);
                if safe_url(&url) {
                    out.push_str(&format!("<a href=\"{}\">{label}</a>", esc_attr(&url)));
                } else {
                    out.push_str(&label);
                    out.push_str(&esc(&format!(" ({url})")));
                }
                i = end;
                continue;
            }
        }
        // Emphasis: **x** / __x__ bold, ~~x~~ strike, *x* / _x_ italic.
        let pair = |d: char| c.get(i + 1) == Some(&d);
        let delim: Option<(Vec<char>, &str)> = match ch {
            '*' if pair('*') => Some((vec!['*', '*'], "b")),
            '_' if pair('_') => Some((vec!['_', '_'], "b")),
            '~' if pair('~') => Some((vec!['~', '~'], "s")),
            '*' => Some((vec!['*'], "i")),
            '_' => Some((vec!['_'], "i")),
            _ => None,
        };
        if let Some((d, tag)) = delim {
            let n = d.len();
            let next = c.get(i + n).copied();
            let prev = if i == 0 { None } else { Some(c[i - 1]) };
            let opener_ok = !is_ws(next) && !(d[0] == '_' && is_alnum(prev));
            if opener_ok {
                if let Some(j) = find_closer(c, i + n, &d) {
                    let inner = render_inline(&c[i + n..j], links);
                    out.push_str(&format!("<{tag}>{inner}</{tag}>"));
                    i = j + n;
                    continue;
                }
            }
            for _ in 0..n {
                out.push(ch);
            }
            i += n;
            continue;
        }
        out.push_str(&esc(&ch.to_string()));
        i += 1;
    }
    out
}

/// Inline Markdown with formatting markers removed (headings and table labels are bolded whole).
fn strip_strong(s: &str) -> String {
    s.replace("**", "").replace("__", "")
}

// ---------------------------------------------------------------------------------------------
// Blocks
// ---------------------------------------------------------------------------------------------

#[derive(Debug)]
enum Block {
    Code { lang: String, lines: Vec<String> },
    Heading(String),
    Table(Vec<Vec<String>>),
    /// (indent level, marker, text)
    List(Vec<(usize, String, String)>),
    Quote(Vec<String>),
    Rule,
    Para(Vec<String>),
}

fn fence_of(line: &str) -> Option<(&'static str, String)> {
    let t = line.trim_start();
    for f in ["```", "~~~"] {
        if let Some(rest) = t.strip_prefix(f) {
            return Some((f, rest.trim().trim_matches('`').to_string()));
        }
    }
    None
}

fn heading_of(line: &str) -> Option<String> {
    let t = line.trim_start();
    let hashes = t.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
        Some(t[hashes..].trim().trim_end_matches('#').trim().to_string())
    } else {
        None
    }
}

fn is_rule(line: &str) -> bool {
    let t: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    t.len() >= 3 && (t.chars().all(|c| c == '-') || t.chars().all(|c| c == '*') || t.chars().all(|c| c == '_'))
}

/// A list item: (indent level, marker, text).
fn list_item(line: &str) -> Option<(usize, String, String)> {
    let indent = line.chars().take_while(|c| *c == ' ').count() + line.chars().take_while(|c| *c == '\t').count() * 4;
    let t = line.trim_start();
    let level = indent / 2;
    let (marker, rest) = if let Some(r) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")).or_else(|| t.strip_prefix("+ ")) {
        (if level == 0 { "•".to_string() } else { "◦".to_string() }, r)
    } else {
        let digits: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() || digits.len() > 3 {
            return None;
        }
        let r = &t[digits.len()..];
        let r = r.strip_prefix(". ").or_else(|| r.strip_prefix(") "))?;
        (format!("{digits}."), r)
    };
    let (marker, rest) = if let Some(r) = rest.strip_prefix("[ ] ") {
        (format!("{marker} ☐"), r)
    } else if let Some(r) = rest.strip_prefix("[x] ").or_else(|| rest.strip_prefix("[X] ")) {
        (format!("{marker} ☑"), r)
    } else {
        (marker, rest)
    };
    Some((level, marker, rest.trim().to_string()))
}

fn quote_of(line: &str) -> Option<String> {
    let t = line.trim_start();
    t.strip_prefix('>').map(|r| r.strip_prefix(' ').unwrap_or(r).to_string())
}

fn is_table_sep(line: &str) -> bool {
    let t = line.trim();
    t.contains('-')
        && t.contains('|') | t.starts_with(':') | t.starts_with('-')
        && t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
        && t.split('|').map(str::trim).filter(|p| !p.is_empty()).all(|p| p.trim_matches(':').chars().all(|c| c == '-') && p.contains('-'))
}

/// Cells of a table row (outer pipes optional; `\|` and pipes inside code spans do not split).
fn table_cells(line: &str) -> Vec<String> {
    let c: Vec<char> = line.trim().chars().collect();
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut i = 0;
    while i < c.len() {
        match c[i] {
            '\\' if c.get(i + 1) == Some(&'|') => {
                cur.push('|');
                i += 2;
                continue;
            }
            '`' => {
                if let Some((_, _, end)) = code_span_end(&c, i) {
                    cur.extend(&c[i..end]);
                    i = end;
                    continue;
                }
                cur.push('`');
            }
            '|' => cells.push(std::mem::take(&mut cur)),
            ch => cur.push(ch),
        }
        i += 1;
    }
    cells.push(cur);
    if line.trim().starts_with('|') && !cells.is_empty() {
        cells.remove(0);
    }
    if line.trim().ends_with('|') && line.trim().len() > 1 && !cells.is_empty() {
        cells.pop();
    }
    cells.into_iter().map(|s| s.trim().to_string()).collect()
}

fn starts_block(lines: &[&str], i: usize) -> bool {
    let l = lines[i];
    fence_of(l).is_some()
        || heading_of(l).is_some()
        || is_rule(l)
        || list_item(l).is_some()
        || quote_of(l).is_some()
        || (l.contains('|') && lines.get(i + 1).is_some_and(|n| is_table_sep(n)))
}

/// (block, its Markdown source)
fn parse_blocks(md: &str) -> Vec<(Block, String)> {
    let norm = md.replace("\r\n", "\n");
    let lines: Vec<&str> = norm.split('\n').collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i];
        if l.trim().is_empty() {
            i += 1;
            continue;
        }
        let start = i;
        let block = if let Some((fence, lang)) = fence_of(l) {
            let mut body = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].trim_start().starts_with(fence) {
                body.push(lines[i].to_string());
                i += 1;
            }
            i += 1; // closing fence (or past the end)
            while body.last().is_some_and(|l| l.trim().is_empty()) {
                body.pop();
            }
            Block::Code { lang, lines: body }
        } else if let Some(h) = heading_of(l) {
            i += 1;
            Block::Heading(h)
        } else if l.contains('|') && lines.get(i + 1).is_some_and(|n| is_table_sep(n)) {
            let mut rows = vec![table_cells(l)];
            i += 2;
            while i < lines.len() && lines[i].contains('|') && !lines[i].trim().is_empty() {
                rows.push(table_cells(lines[i]));
                i += 1;
            }
            Block::Table(rows)
        } else if is_rule(l) {
            i += 1;
            Block::Rule
        } else if list_item(l).is_some() {
            let mut items: Vec<(usize, String, String)> = Vec::new();
            while i < lines.len() && !lines[i].trim().is_empty() {
                if let Some(it) = list_item(lines[i]) {
                    items.push(it);
                } else if starts_block(&lines, i) {
                    break;
                } else if let Some(last) = items.last_mut() {
                    last.2.push('\n');
                    last.2.push_str(lines[i].trim());
                }
                i += 1;
            }
            Block::List(items)
        } else if quote_of(l).is_some() {
            let mut q = Vec::new();
            while i < lines.len() {
                match quote_of(lines[i]) {
                    Some(t) => q.push(t),
                    None => break,
                }
                i += 1;
            }
            Block::Quote(q)
        } else {
            let mut p = vec![l.to_string()];
            i += 1;
            while i < lines.len() && !lines[i].trim().is_empty() && !starts_block(&lines, i) {
                p.push(lines[i].to_string());
                i += 1;
            }
            Block::Para(p)
        };
        let end = i.min(lines.len());
        out.push((block, lines[start..end].join("\n")));
    }
    out
}

fn code_lang_ok(lang: &str) -> bool {
    !lang.is_empty() && lang.len() <= 20 && lang.chars().all(|c| c.is_ascii_alphanumeric() || "_+#.-".contains(c))
}

fn code_html(lang: &str, body: &str) -> String {
    if code_lang_ok(lang) {
        format!("<pre><code class=\"language-{lang}\">{}</code></pre>", esc(body))
    } else {
        format!("<pre>{}</pre>", esc(body))
    }
}

/// A piece of rendered output with the separator that goes before it when it follows another piece.
#[derive(Debug)]
struct Unit {
    html: String,
    plain: String,
    sep: &'static str,
}

/// Renders one block into units: rows of a table, items of a list and lines of a paragraph are
/// separate units so an oversized block can still be split between them.
fn block_units(block: &Block, source: &str) -> Vec<Unit> {
    let one = |html: String| vec![Unit { html, plain: source.to_string(), sep: "\n\n" }];
    match block {
        Block::Heading(h) => one(format!("<b>{}</b>", inline(&strip_strong(h)))),
        Block::Rule => one("———".into()),
        Block::Code { lang, lines } => {
            let html = code_html(lang, &lines.join("\n"));
            if tg_len(&html) <= CHUNK_TARGET {
                return one(html);
            }
            // Oversized code: several <pre> blocks of whole lines (a giant line is cut by chars).
            let budget = CHUNK_TARGET - 80;
            let mut units = Vec::new();
            let mut cur: Vec<String> = Vec::new();
            let mut cur_len = 0;
            let push = |cur: &mut Vec<String>, units: &mut Vec<Unit>| {
                if !cur.is_empty() {
                    let body = cur.join("\n");
                    units.push(Unit { html: code_html(lang, &body), plain: body, sep: "\n\n" });
                    cur.clear();
                }
            };
            for line in lines {
                let pieces: Vec<String> = if tg_len(&esc(line)) > budget {
                    line.chars().collect::<Vec<_>>().chunks(budget / 5).map(|c| c.iter().collect()).collect()
                } else {
                    vec![line.clone()]
                };
                for p in pieces {
                    let l = tg_len(&esc(&p)) + 1;
                    if cur_len + l > budget {
                        push(&mut cur, &mut units);
                        cur_len = 0;
                    }
                    cur_len += l;
                    cur.push(p);
                }
            }
            push(&mut cur, &mut units);
            units
        }
        Block::Table(rows) => {
            let Some((head, body)) = rows.split_first() else { return Vec::new() };
            let labels: Vec<String> = head.iter().map(|h| inline(&strip_strong(h))).collect();
            if body.is_empty() || labels.len() < 2 {
                let cells: Vec<&String> = if body.is_empty() { head.iter().collect() } else { body.iter().filter_map(|r| r.first()).collect() };
                return cells
                    .into_iter()
                    .filter(|c| !c.is_empty())
                    .enumerate()
                    .map(|(k, c)| Unit { html: format!("• {}", inline(c)), plain: format!("- {c}"), sep: if k == 0 { "\n\n" } else { "\n" } })
                    .collect();
            }
            body.iter()
                .map(|row| {
                    let mut lines = Vec::new();
                    let mut plain = Vec::new();
                    if let Some(first) = row.first().filter(|f| !f.is_empty()) {
                        lines.push(format!("<b>{}</b>", inline(&strip_strong(first))));
                        plain.push(first.clone());
                    }
                    for (k, cell) in row.iter().enumerate().skip(1) {
                        if cell.is_empty() {
                            continue;
                        }
                        let label = labels.get(k).filter(|l| !l.is_empty());
                        lines.push(match label {
                            Some(l) => format!("• {l}: {}", inline(cell)),
                            None => format!("• {}", inline(cell)),
                        });
                        plain.push(format!("- {}{cell}", head.get(k).map(|h| format!("{}: ", strip_strong(h))).unwrap_or_default()));
                    }
                    Unit { html: lines.join("\n"), plain: plain.join("\n"), sep: "\n\n" }
                })
                .collect()
        }
        Block::List(items) => items
            .iter()
            .enumerate()
            .map(|(k, (level, marker, text))| {
                let pad = "   ".repeat(*level);
                let body = text.lines().map(inline).collect::<Vec<_>>().join(&format!("\n{pad}  "));
                Unit { html: format!("{pad}{marker} {body}"), plain: format!("{pad}{marker} {text}"), sep: if k == 0 { "\n\n" } else { "\n" } }
            })
            .collect(),
        Block::Quote(lines) => {
            let body = lines.iter().map(|l| inline(l)).collect::<Vec<_>>().join("\n");
            let html = format!("<blockquote>{body}</blockquote>");
            if tg_len(&html) <= CHUNK_TARGET {
                one(html)
            } else {
                lines
                    .iter()
                    .enumerate()
                    .map(|(k, l)| Unit { html: inline(l), plain: l.clone(), sep: if k == 0 { "\n\n" } else { "\n" } })
                    .collect()
            }
        }
        Block::Para(lines) => {
            let html = lines.iter().map(|l| inline(l)).collect::<Vec<_>>().join("\n");
            if tg_len(&html) <= CHUNK_TARGET {
                return one(html);
            }
            let mut units = Vec::new();
            for line in lines {
                for (k, piece) in split_words(line, CHUNK_TARGET / 2).into_iter().enumerate() {
                    units.push(Unit { html: inline(&piece), plain: piece, sep: if units.is_empty() { "\n\n" } else if k == 0 { "\n" } else { " " } });
                }
            }
            units
        }
    }
}

/// Splits a long line at whitespace so each piece has at most `max` chars (hard cut if no space).
fn split_words(line: &str, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for w in line.split(' ') {
        let w_len = w.chars().count();
        if !cur.is_empty() && cur.chars().count() + 1 + w_len > max {
            out.push(std::mem::take(&mut cur));
        }
        if w_len > max {
            let chars: Vec<char> = w.chars().collect();
            for part in chars.chunks(max) {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                cur = part.iter().collect();
            }
            continue;
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(w);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// The whole reply as Telegram HTML (no splitting).
pub fn md_to_html(md: &str) -> String {
    parse_blocks(md)
        .iter()
        .flat_map(|(b, src)| block_units(b, src))
        .enumerate()
        .map(|(k, u)| if k == 0 { u.html } else { format!("{}{}", u.sep, u.html) })
        .collect::<String>()
}

/// The reply as Telegram messages: blocks packed greedily, split only between blocks (or between
/// rows / items / lines of an oversized block), every chunk at most [`CHUNK_TARGET`] long.
pub fn render_chunks(md: &str) -> Vec<Chunk> {
    let units: Vec<Unit> = parse_blocks(md).iter().flat_map(|(b, src)| block_units(b, src)).collect();
    let mut chunks = Vec::new();
    let mut cur = Chunk { html: String::new(), plain: String::new() };
    for u in units {
        let sep = if cur.html.is_empty() { "" } else { u.sep };
        let plain_sep = if cur.plain.is_empty() { "" } else { u.sep };
        if !cur.html.is_empty() && tg_len(&cur.html) + tg_len(sep) + tg_len(&u.html) > CHUNK_TARGET {
            chunks.push(std::mem::replace(&mut cur, Chunk { html: String::new(), plain: String::new() }));
            cur.html = u.html;
            cur.plain = u.plain;
            continue;
        }
        cur.html.push_str(sep);
        cur.html.push_str(&u.html);
        cur.plain.push_str(plain_sep);
        cur.plain.push_str(&u.plain);
    }
    if !cur.html.trim().is_empty() {
        chunks.push(cur);
    }
    chunks
}

/// Visible text of Telegram HTML (tags removed, entities decoded) - what Telegram counts.
#[cfg(test)]
pub fn visible_text(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Balanced tags from Telegram's allowed set, nothing else: a strict stand-in for Telegram's parser.
    fn assert_valid_tg_html(html: &str) {
        let allowed = ["b", "i", "s", "u", "code", "pre", "a", "blockquote"];
        let mut stack: Vec<String> = Vec::new();
        let mut rest = html;
        while let Some(p) = rest.find(['<', '&']) {
            let tail = &rest[p..];
            if tail.starts_with('&') {
                assert!(
                    ["&amp;", "&lt;", "&gt;", "&quot;"].iter().any(|e| tail.starts_with(e)),
                    "bare & in {html:?}"
                );
                rest = &tail[1..];
                continue;
            }
            let end = tail.find('>').unwrap_or_else(|| panic!("unclosed tag in {html:?}"));
            let tag = &tail[1..end];
            if let Some(name) = tag.strip_prefix('/') {
                assert_eq!(stack.pop().as_deref(), Some(name), "mismatched </{name}> in {html:?}");
            } else {
                let name = tag.split_whitespace().next().unwrap();
                assert!(allowed.contains(&name), "tag <{name}> in {html:?}");
                stack.push(name.to_string());
            }
            rest = &tail[end + 1..];
        }
        assert!(stack.is_empty(), "unclosed {stack:?} in {html:?}");
    }

    #[test]
    fn inline_formatting_and_escaping() {
        assert_eq!(inline("**bold** and *it* and ~~gone~~"), "<b>bold</b> and <i>it</i> and <s>gone</s>");
        assert_eq!(inline("__init__ is fine"), "<b>init</b> is fine");
        assert_eq!(inline("snake_case_name and file_v2_final.md"), "snake_case_name and file_v2_final.md");
        assert_eq!(inline("2 * 3 * 4 = 24, a < b && c > d"), "2 * 3 * 4 = 24, a &lt; b &amp;&amp; c &gt; d");
        assert_eq!(inline("use `Vec<T>` and `a_b*c`"), "use <code>Vec&lt;T&gt;</code> and <code>a_b*c</code>");
        assert_eq!(inline("``code with ` tick``"), "<code>code with ` tick</code>");
        assert_eq!(inline("unclosed `tick and **bold"), "unclosed `tick and **bold");
        assert_eq!(inline("[docs](https://x.io/a_b?q=1&r=\"2\")"), "<a href=\"https://x.io/a_b?q=1&amp;r=&quot;2&quot;\">docs</a>");
        assert_eq!(inline("[click](javascript:alert(1))"), "click (javascript:alert(1))");
        assert_eq!(inline("see [1] and [x] or [a](b c)"), "see [1] and [x] or [a](b c)");
        assert_eq!(inline("\\*not italic\\* and \\_x\\_"), "*not italic* and _x_");
        assert_eq!(inline("**bold *nested* here**"), "<b>bold <i>nested</i> here</b>");
        assert_eq!(inline("*.rs and *.toml files"), "*.rs and *.toml files");
        assert_eq!(inline("a | b | c"), "a | b | c");
    }

    #[test]
    fn blocks_headings_lists_quotes_code_and_tables() {
        let md = "## Status *now*\n\nIntro line\nsecond line\n\n- one\n- two with `x|y`\n  - nested\n1. first\n\n> quoted **bit**\n\n---\n\n```rust\nfn main() { let v: Vec<u8> = vec![]; }\n```\n\n| Name | Status | Owner |\n|---|:---:|---|\n| **API** | down \\| degraded | `ops_team` |\n| Web | ok | |";
        let html = md_to_html(md);
        assert_valid_tg_html(&html);
        assert_eq!(
            html,
            "<b>Status <i>now</i></b>\n\nIntro line\nsecond line\n\n• one\n• two with <code>x|y</code>\n   ◦ nested\n1. first\n\n<blockquote>quoted <b>bit</b></blockquote>\n\n———\n\n<pre><code class=\"language-rust\">fn main() { let v: Vec&lt;u8&gt; = vec![]; }</code></pre>\n\n<b>API</b>\n• Status: down | degraded\n• Owner: <code>ops_team</code>\n\n<b>Web</b>\n• Status: ok"
        );
        // Unclosed fence: still one monospace block.
        assert_eq!(md_to_html("```\nraw <b>\n"), "<pre>raw &lt;b&gt;</pre>");
        // One-column table -> bullets.
        assert_eq!(md_to_html("| Item |\n|---|\n| a |\n| b |"), "• a\n• b");
    }

    #[test]
    fn nasty_sample_is_valid_and_keeps_its_text() {
        let md = include_str!("../tools/testdata/nasty.md");
        let chunks = render_chunks(md);
        assert_eq!(chunks.len(), 1);
        let h = &chunks[0].html;
        assert_valid_tg_html(h);
        let vis = visible_text(h);
        for must in ["snake_case_var", "[1]", "a_b_c", "x < y && y > z", "fn parse(s: &str)", "SELECT * FROM t WHERE a = 'x|y'", "• Owner: Sam"] {
            assert!(vis.contains(must), "{must:?} missing from {vis}");
        }
        assert!(h.contains("<pre><code class=\"language-rust\">"));
    }

    #[test]
    fn long_replies_split_on_paragraph_boundaries_under_the_limit() {
        let para = |k: usize| format!("Paragraph {k}: {}", "lorem ipsum dolor sit amet ".repeat(8));
        let md = (0..30).map(para).collect::<Vec<_>>().join("\n\n");
        assert!(md.chars().count() > 6000);
        let chunks = render_chunks(&md);
        assert!(chunks.len() >= 2, "{}", chunks.len());
        for c in &chunks {
            assert!(tg_len(&c.html) <= CHUNK_TARGET && tg_len(&visible_text(&c.html)) < TG_LIMIT);
            assert_valid_tg_html(&c.html);
            assert!(c.html.starts_with("Paragraph "), "split mid-paragraph: {:?}", &c.html[..40]);
            assert!(c.plain.starts_with("Paragraph "));
        }
        let joined: String = chunks.iter().map(|c| c.html.clone()).collect::<Vec<_>>().join("\n\n");
        assert_eq!(joined, md_to_html(&md), "no text lost or reordered");

        // One giant code block and one giant paragraph are still split under the limit and stay valid.
        let code = format!("```\n{}\n```", (0..400).map(|k| format!("let x{k} = a < b && c;")).collect::<Vec<_>>().join("\n"));
        let chunks = render_chunks(&code);
        assert!(chunks.len() >= 3);
        for c in &chunks {
            assert!(c.html.starts_with("<pre>") && c.html.ends_with("</pre>"));
            assert!(tg_len(&c.html) <= CHUNK_TARGET);
            assert_valid_tg_html(&c.html);
        }
        let giant = "word ".repeat(2000);
        for c in render_chunks(&giant) {
            assert!(tg_len(&c.html) <= CHUNK_TARGET);
        }
        let emoji = "🙂".repeat(3000); // 2 UTF-16 units each
        for c in render_chunks(&emoji) {
            assert!(tg_len(&c.html) <= CHUNK_TARGET);
        }
    }

    #[test]
    fn shorten_text_respects_utf16_limit_and_word_boundaries() {
        assert_eq!(shorten_text("  hello world  ", 20), "hello world");
        assert_eq!(shorten_text("hello world again", 12), "hello world…");
        assert_eq!(shorten_text("abcdefghij", 5), "abcd…");
        assert_eq!(shorten_text("a", 0), "");
        assert_eq!(shorten_text("ab", 1), "…");
        // Surrogate-pair emoji counts as 2 UTF-16 code units.
        let emoji = "🙂".repeat(10);
        let cut = shorten_text(&emoji, 7);
        assert!(tg_len(&cut) <= 7, "cut too long: {} ({cut:?})", tg_len(&cut));
        assert!(cut.ends_with('…'));
    }
}
