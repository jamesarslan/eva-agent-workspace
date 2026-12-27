//! Pure-Rust HTML-to-Markdown reducer for the built-in fallback backend.
//!
//! Keeps headings, paragraphs, lists, links, blockquotes, and inline/fenced code,
//! while stripping scripts, styles, navigation, footers, and cookie/consent banners.

use url::Url;

/// Result of reducing an HTML document to Markdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReducedHtml {
    pub title: Option<String>,
    pub markdown: String,
}

/// Convert an HTML document into clean, readable Markdown and extract its `<title>`.
pub fn html_to_markdown(html: &str, base_url: Option<&str>) -> ReducedHtml {
    let base = base_url.and_then(|u| Url::parse(u).ok());
    let mut state = Reducer::new(base);
    state.process(html);
    state.finish()
}

#[derive(Debug, Clone)]
enum ListKind {
    Unordered,
    Ordered(usize),
}

struct ActiveLink {
    href: String,
    text: String,
}

struct Reducer {
    base_url: Option<Url>,
    out: String,
    title: String,
    in_title: bool,
    in_pre: bool,
    in_code: bool,
    in_blockquote: bool,
    in_main_or_article: usize,
    /// When `Some((tag, depth))`, we are skipping everything until the matching closing tag.
    skip_until: Option<(String, usize)>,
    list_stack: Vec<ListKind>,
    active_link: Option<ActiveLink>,
    heading_level: Option<u8>,
    heading_buf: String,
    pending_space: bool,
}

impl Reducer {
    fn new(base_url: Option<Url>) -> Self {
        Self {
            base_url,
            out: String::new(),
            title: String::new(),
            in_title: false,
            in_pre: false,
            in_code: false,
            in_blockquote: false,
            in_main_or_article: 0,
            skip_until: None,
            list_stack: Vec::new(),
            active_link: None,
            heading_level: None,
            heading_buf: String::new(),
            pending_space: false,
        }
    }

    fn process(&mut self, html: &str) {
        let bytes = html.as_bytes();
        let len = bytes.len();
        let mut i = 0;
        let mut quotes_close = true;

        while i < len {
            // Inside raw-text elements (<script>, <style>), scan directly for the closing tag
            // so stray '<' characters like `1 < 2` do not swallow the closing tag.
            if let Some((ref skip_tag, _)) = self.skip_until {
                if skip_tag == "script" || skip_tag == "style" {
                    if let Some(after_close) = find_raw_closing_tag(html, i, skip_tag) {
                        self.skip_until = None;
                        i = after_close;
                        continue;
                    } else {
                        break;
                    }
                }
            }

            if bytes[i] == b'<' {
                // HTML comment: <!-- ... -->
                if html[i..].starts_with("<!--") {
                    if let Some(end) = html[i + 4..].find("-->") {
                        i = i + 4 + end + 3;
                    } else {
                        break;
                    }
                    continue;
                }
                // After a quote that never closes, only the next '>' can end a tag.
                let end = if quotes_close { find_tag_end(html, i + 1) } else { None };
                quotes_close = end.is_some();
                let Some(end) = end.or_else(|| html[i..].find('>').map(|at| i + at)) else { break };
                // DOCTYPE or processing instruction: <! ... > or <? ... >
                if !html[i + 1..].starts_with(['!', '?']) {
                    self.handle_tag(&html[i + 1..end]);
                }
                i = end + 1;
                continue;
            }

            // Text run up to next '<'
            let next_lt = html[i..].find('<').map(|off| i + off).unwrap_or(len);
            let text = &html[i..next_lt];
            self.handle_text(text);
            i = next_lt;
        }
    }

    fn handle_tag(&mut self, raw_tag: &str) {
        let trimmed = raw_tag.trim();
        if trimmed.is_empty() {
            return;
        }

        if let Some(rest) = trimmed.strip_prefix('/') {
            let tag = rest
                .split(|c: char| c.is_ascii_whitespace() || c == '/')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            self.handle_close_tag(&tag);
            return;
        }

        let self_closing = trimmed.ends_with('/');
        let inner = if self_closing {
            trimmed[..trimmed.len() - 1].trim()
        } else {
            trimmed
        };

        let mut split_idx = inner.len();
        for (idx, ch) in inner.char_indices() {
            if ch.is_ascii_whitespace() {
                split_idx = idx;
                break;
            }
        }
        let tag = inner[..split_idx].to_ascii_lowercase();
        let attr_str = inner[split_idx..].trim();
        let attrs = parse_attrs(attr_str);

        self.handle_open_tag(&tag, &attrs, self_closing || is_void_tag(&tag));
    }

    fn handle_open_tag(&mut self, tag: &str, attrs: &[(String, String)], self_closing: bool) {
        if let Some((ref skip_tag, ref mut depth)) = self.skip_until {
            if tag == skip_tag && !self_closing {
                *depth += 1;
            }
            return;
        }

        // Always drop non-content and chrome tags.
        if is_always_skipped_tag(tag)
            || (tag == "header" && self.in_main_or_article == 0)
            || is_cookie_or_consent_element(attrs)
        {
            if !self_closing {
                self.skip_until = Some((tag.to_string(), 1));
            }
            return;
        }

        match tag {
            "main" | "article" => {
                if !self_closing {
                    self.in_main_or_article += 1;
                }
                self.ensure_blank_line();
            }
            "title" => {
                if !self_closing {
                    self.in_title = true;
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush_link();
                self.ensure_blank_line();
                let level = tag.as_bytes()[1] - b'0';
                self.heading_level = Some(level);
                self.heading_buf.clear();
                self.pending_space = false;
            }
            "p" | "div" | "section" | "tr" => {
                self.ensure_blank_line();
            }
            "br" => {
                self.push_raw("\n");
                self.pending_space = false;
            }
            "hr" => {
                self.ensure_blank_line();
                self.out.push_str("---\n\n");
                self.pending_space = false;
            }
            "ul" => {
                if !self_closing {
                    if self.list_stack.is_empty() {
                        self.ensure_blank_line();
                    } else {
                        self.ensure_newline();
                    }
                    self.list_stack.push(ListKind::Unordered);
                }
            }
            "ol" => {
                if !self_closing {
                    if self.list_stack.is_empty() {
                        self.ensure_blank_line();
                    } else {
                        self.ensure_newline();
                    }
                    self.list_stack.push(ListKind::Ordered(0));
                }
            }
            "li" => {
                self.ensure_newline();
                let indent = "  ".repeat(self.list_stack.len().saturating_sub(1));
                let marker = match self.list_stack.last_mut() {
                    Some(ListKind::Ordered(n)) => {
                        *n += 1;
                        format!("{indent}{n}. ")
                    }
                    _ => format!("{indent}- "),
                };
                self.out.push_str(&marker);
                self.pending_space = false;
            }
            "blockquote" => {
                self.ensure_blank_line();
                self.in_blockquote = true;
                self.out.push_str("> ");
                self.pending_space = false;
            }
            "pre" => {
                self.flush_link();
                self.ensure_blank_line();
                self.in_pre = true;
                self.out.push_str("```\n");
                self.pending_space = false;
            }
            "code" => {
                if !self.in_pre {
                    self.in_code = true;
                    self.push_inline_prefix("`");
                }
            }
            "a" => {
                if !self_closing {
                    if let Some(href) = find_attr(attrs, "href") {
                        let resolved = self.resolve_href(href);
                        if let Some(url) = resolved {
                            self.active_link = Some(ActiveLink {
                                href: url,
                                text: String::new(),
                            });
                        }
                    }
                }
            }
            "td" | "th" => {
                if !self.out.ends_with('\n') && !self.out.is_empty() {
                    self.out.push_str(" | ");
                    self.pending_space = false;
                }
            }
            _ => {}
        }
    }

    fn handle_close_tag(&mut self, tag: &str) {
        if let Some((ref skip_tag, ref mut depth)) = self.skip_until {
            if tag == skip_tag {
                *depth = depth.saturating_sub(1);
                if *depth == 0 {
                    self.skip_until = None;
                }
            }
            return;
        }

        match tag {
            "main" | "article" => {
                self.in_main_or_article = self.in_main_or_article.saturating_sub(1);
                self.ensure_blank_line();
            }
            "title" => {
                self.in_title = false;
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                if let Some(level) = self.heading_level.take() {
                    let text = collapse_whitespace(&self.heading_buf);
                    self.heading_buf.clear();
                    if !text.is_empty() {
                        self.ensure_blank_line();
                        for _ in 0..level {
                            self.out.push('#');
                        }
                        self.out.push(' ');
                        self.out.push_str(&text);
                        self.out.push_str("\n\n");
                        self.pending_space = false;
                    }
                }
            }
            "p" | "div" | "section" | "tr" => {
                self.ensure_blank_line();
            }
            "ul" | "ol" => {
                self.list_stack.pop();
                if self.list_stack.is_empty() {
                    self.ensure_blank_line();
                } else {
                    self.ensure_newline();
                }
            }
            "li" => {
                self.ensure_newline();
            }
            "blockquote" => {
                self.in_blockquote = false;
                self.ensure_blank_line();
            }
            "pre" => {
                if self.in_pre {
                    self.in_pre = false;
                    if !self.out.ends_with('\n') {
                        self.out.push('\n');
                    }
                    self.out.push_str("```\n\n");
                    self.pending_space = false;
                }
            }
            "code" => {
                if !self.in_pre && self.in_code {
                    self.in_code = false;
                    self.push_inline_suffix("`");
                }
            }
            "a" => {
                self.flush_link();
            }
            _ => {}
        }
    }

    fn handle_text(&mut self, raw: &str) {
        if self.skip_until.is_some() {
            return;
        }

        let decoded = decode_entities(raw);
        if self.in_title {
            self.title.push_str(&decoded);
            return;
        }

        if self.in_pre {
            self.out.push_str(&decoded);
            return;
        }

        if self.heading_level.is_some() {
            self.heading_buf.push_str(&decoded);
            return;
        }

        if let Some(ref mut link) = self.active_link {
            link.text.push_str(&decoded);
            return;
        }

        self.push_collapsed_text(&decoded);
    }

    fn push_inline_prefix(&mut self, s: &str) {
        if self.heading_level.is_some() {
            self.heading_buf.push_str(s);
        } else if let Some(ref mut link) = self.active_link {
            link.text.push_str(s);
        } else {
            if self.pending_space && !self.at_line_start() {
                self.out.push(' ');
                self.pending_space = false;
            }
            self.out.push_str(s);
        }
    }

    fn push_inline_suffix(&mut self, s: &str) {
        if self.heading_level.is_some() {
            self.heading_buf.push_str(s);
        } else if let Some(ref mut link) = self.active_link {
            link.text.push_str(s);
        } else {
            self.out.push_str(s);
        }
    }

    fn push_raw(&mut self, s: &str) {
        if self.heading_level.is_some() {
            self.heading_buf.push(' ');
        } else if let Some(ref mut link) = self.active_link {
            link.text.push(' ');
        } else {
            self.out.push_str(s);
        }
    }

    fn push_collapsed_text(&mut self, text: &str) {
        let mut saw_ws = false;
        for ch in text.chars() {
            if ch.is_whitespace() {
                saw_ws = true;
            } else {
                if (saw_ws || self.pending_space) && !self.at_line_start() {
                    self.out.push(' ');
                }
                saw_ws = false;
                self.pending_space = false;
                self.out.push(ch);
            }
        }
        if saw_ws {
            self.pending_space = true;
        }
    }

    fn flush_link(&mut self) {
        let Some(link) = self.active_link.take() else {
            return;
        };
        let label = collapse_whitespace(&link.text);
        let formatted = if label.is_empty() {
            link.href
        } else if label == link.href {
            label
        } else {
            format!("[{label}]({})", link.href)
        };

        if self.heading_level.is_some() {
            self.heading_buf.push_str(&formatted);
        } else {
            if self.pending_space && !self.at_line_start() {
                self.out.push(' ');
            }
            self.pending_space = false;
            self.out.push_str(&formatted);
        }
    }

    fn resolve_href(&self, raw: &str) -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            return None;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("javascript:") || lower.starts_with("data:") {
            return None;
        }
        if let Some(ref base) = self.base_url {
            if let Ok(joined) = base.join(trimmed) {
                return Some(joined.into());
            }
        }
        Some(trimmed.to_string())
    }

    fn at_line_start(&self) -> bool {
        self.out.is_empty()
            || self.out.ends_with('\n')
            || self.out.ends_with("- ")
            || self.out.ends_with("> ")
            || self.out.ends_with(' ')
    }

    fn ensure_newline(&mut self) {
        if !self.out.is_empty() && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
        self.pending_space = false;
    }

    fn ensure_blank_line(&mut self) {
        if self.out.is_empty() {
            self.pending_space = false;
            return;
        }
        if self.out.ends_with("\n\n") {
            self.pending_space = false;
            return;
        }
        if self.out.ends_with('\n') {
            self.out.push('\n');
        } else {
            self.out.push_str("\n\n");
        }
        self.pending_space = false;
    }

    fn finish(mut self) -> ReducedHtml {
        self.flush_link();
        let title_clean = collapse_whitespace(&self.title);
        let title = if title_clean.is_empty() {
            None
        } else {
            Some(title_clean)
        };
        let markdown = normalize_markdown(&self.out);
        ReducedHtml { title, markdown }
    }
}

/// One element found by its class: the class that matched, its link and its text.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ClassText {
    pub class: String,
    pub href: String,
    pub text: String,
}

/// Every `<tag class="…">text</tag>` that has one of `classes`, in page order.
pub(crate) fn class_texts(html: &str, tag: &str, classes: &[&str]) -> Vec<ClassText> {
    let open = format!("<{tag}");
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = html[from..].find(&open) {
        let inside = from + at + open.len();
        let Some(end) = find_tag_end(html, inside) else { break };
        from = end + 1;
        if !html[inside..].starts_with(|c: char| c.is_ascii_whitespace()) {
            continue;
        }
        let attrs = parse_attrs(&html[inside..end]);
        let class = find_attr(&attrs, "class").and_then(|has| has.split_whitespace().find(|c| classes.contains(c)));
        let Some(class) = class.map(str::to_owned) else { continue };
        let Some(after) = find_raw_closing_tag(html, from, tag) else { break };
        let inner = html[from..after].rsplit_once("</").map_or("", |(text, _)| text);
        found.push(ClassText {
            class,
            href: find_attr(&attrs, "href").unwrap_or("").to_owned(),
            text: decode_entities(&without_tags(inner)),
        });
        from = after;
    }
    found
}

fn without_tags(html: &str) -> String {
    let mut text = String::new();
    let mut rest = html;
    while let Some((before, tag)) = rest.split_once('<') {
        text.push_str(before);
        rest = tag.split_once('>').map_or("", |(_, after)| after);
    }
    text + rest
}

fn find_tag_end(html: &str, start: usize) -> Option<usize> {
    let bytes = html.as_bytes();
    let mut i = start;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
            }
            None => {
                if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'>' {
                    return Some(i);
                }
            }
        }
        i += 1;
    }
    None
}

fn find_raw_closing_tag(html: &str, start: usize, tag: &str) -> Option<usize> {
    let bytes = html.as_bytes();
    let tag_bytes = tag.as_bytes();
    let mut i = start;
    while i + 2 + tag_bytes.len() <= bytes.len() {
        if bytes[i] == b'<' && bytes[i + 1] == b'/' {
            let name_slice = &bytes[i + 2..i + 2 + tag_bytes.len()];
            if name_slice.eq_ignore_ascii_case(tag_bytes) {
                let after = i + 2 + tag_bytes.len();
                if after < bytes.len()
                    && (bytes[after] == b'>' || bytes[after].is_ascii_whitespace())
                {
                    if let Some(gt) = html[after..].find('>') {
                        return Some(after + gt + 1);
                    }
                }
            }
        }
        i += 1;
    }
    None
}

fn parse_attrs(input: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }
        let name_start = i;
        while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        let name = input[name_start..i].to_ascii_lowercase();
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let value = if i < len && bytes[i] == b'=' {
            i += 1;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < len && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                i += 1;
                let val_start = i;
                while i < len && bytes[i] != q {
                    i += 1;
                }
                let v = &input[val_start..i];
                if i < len {
                    i += 1;
                }
                decode_entities(v)
            } else {
                let val_start = i;
                while i < len && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                decode_entities(&input[val_start..i])
            }
        } else {
            String::new()
        };

        if !name.is_empty() {
            attrs.push((name, value));
        }
    }

    attrs
}

fn find_attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

fn is_void_tag(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn is_always_skipped_tag(tag: &str) -> bool {
    matches!(
        tag,
        "script" | "style" | "noscript" | "svg" | "template" | "nav" | "footer" | "aside"
    )
}

fn is_cookie_or_consent_element(attrs: &[(String, String)]) -> bool {
    for (name, value) in attrs {
        if !matches!(name.as_str(), "id" | "class" | "aria-label" | "data-testid") {
            continue;
        }
        let lower = value.to_ascii_lowercase();
        if lower.contains("cookie-banner")
            || lower.contains("cookie_banner")
            || lower.contains("cookiebanner")
            || lower.contains("cookie-consent")
            || lower.contains("cookie_consent")
            || lower.contains("cookieconsent")
            || lower.contains("cookie-notice")
            || lower.contains("cookie-bar")
            || lower.contains("cookie-popup")
            || lower.contains("cookie-modal")
            || lower.contains("consent-banner")
            || lower.contains("consent-modal")
            || lower.contains("gdpr-banner")
            || lower.contains("gdpr-consent")
            || lower.contains("onetrust")
            || lower.contains("cookiebot")
            || lower.contains("cc-banner")
            || lower.contains("privacy-banner")
        {
            return true;
        }
        if lower.contains("cookie")
            && (lower.contains("banner")
                || lower.contains("consent")
                || lower.contains("notice")
                || lower.contains("popup")
                || lower.contains("modal")
                || lower.contains("dialog"))
        {
            return true;
        }
    }
    false
}

fn collapse_whitespace(s: &str) -> String {
    let mut out = String::new();
    let mut in_ws = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            in_ws = true;
        } else {
            if in_ws && !out.is_empty() {
                out.push(' ');
            }
            in_ws = false;
            out.push(ch);
        }
    }
    out
}

fn normalize_markdown(raw: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut in_fence = false;
    let mut blank_run = 0usize;

    for line in raw.lines() {
        let trimmed = line.trim_end();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            blank_run = 0;
            lines.push(trimmed.to_string());
            continue;
        }
        if in_fence {
            lines.push(line.to_string());
            continue;
        }
        if trimmed.is_empty() {
            blank_run += 1;
            if blank_run == 1 && !lines.is_empty() {
                lines.push(String::new());
            }
        } else {
            blank_run = 0;
            lines.push(trimmed.to_string());
        }
    }

    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

/// Decode common named and numeric HTML character entities.
pub fn decode_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }

    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            let entity = &after[..semi];
            if let Some(ch) = decode_single_entity(entity) {
                out.push_str(ch.as_str());
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn decode_single_entity(entity: &str) -> Option<String> {
    match entity {
        "amp" => Some("&".to_string()),
        "lt" => Some("<".to_string()),
        "gt" => Some(">".to_string()),
        "quot" => Some("\"".to_string()),
        "apos" => Some("'".to_string()),
        "nbsp" => Some(" ".to_string()),
        "mdash" => Some("—".to_string()),
        "ndash" => Some("–".to_string()),
        "hellip" => Some("…".to_string()),
        "copy" => Some("©".to_string()),
        "lsquo" => Some("‘".to_string()),
        "rsquo" => Some("’".to_string()),
        "ldquo" => Some("“".to_string()),
        "rdquo" => Some("”".to_string()),
        _ if entity.starts_with("#x") || entity.starts_with("#X") => {
            let code = u32::from_str_radix(&entity[2..], 16).ok()?;
            char::from_u32(code).map(|c| c.to_string())
        }
        _ if entity.starts_with('#') => {
            let code = entity[1..].parse::<u32>().ok()?;
            char::from_u32(code).map(|c| c.to_string())
        }
        _ => None,
    }
}
