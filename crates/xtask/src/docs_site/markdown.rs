//! One Markdown file as HTML for the site, as a repaired Markdown twin, and as text to search.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::ops::Range;
use std::path::Path;

use pulldown_cmark::{Alignment, CodeBlockKind, CowStr, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use super::{stem, Library, INDEX, REPOSITORY};

/// What GitHub shows, too.
pub(super) fn options() -> Options {
    Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    pub level: u8,
    pub id: String,
    pub text: String,
}

/// The words between one heading and the next.
#[derive(Debug, Default, Clone)]
pub struct Section {
    pub id: String,
    pub heading: String,
    pub text: String,
}

#[derive(Debug, Default)]
pub struct Page {
    pub title: String,
    /// The first paragraph as plain text.
    pub lead: String,
    pub html: String,
    pub twin: String,
    pub sections: Vec<Section>,
    /// Paths in the repository.
    pub pictures: BTreeSet<String>,
    pub outside: BTreeSet<String>,
    pub problems: Vec<String>,
}

/// The headings of a page, named as GitHub names them.
pub fn headings(text: &str) -> Vec<Heading> {
    let mut found: Vec<Heading> = Vec::new();
    let mut taken: BTreeMap<String, usize> = BTreeMap::new();
    let mut words: Option<String> = None;
    for event in Parser::new_ext(text, options()) {
        match event {
            Event::Start(Tag::Heading { .. }) => words = Some(String::new()),
            Event::Text(part) | Event::Code(part) => {
                if let Some(words) = words.as_mut() {
                    words.push_str(&part);
                }
            }
            Event::End(TagEnd::Heading(level)) => {
                let text = words.take().unwrap_or_default().trim().to_string();
                let name = anchor(&text);
                let mut id = name.clone();
                while taken.contains_key(&id) {
                    let count = taken.entry(name.clone()).or_default();
                    *count += 1;
                    id = format!("{name}-{count}");
                }
                taken.insert(id.clone(), 0);
                found.push(Heading { level: level as u8, id, text });
            }
            _ => {}
        }
    }
    found
}

fn anchor(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            _ => None,
        })
        .collect()
}

pub(super) fn render(name: &str, text: &str, library: &Library) -> Page {
    let mut writer = Writer {
        name,
        text,
        library,
        page: Page { sections: vec![Section::default()], ..Page::default() },
        headings: library.headings.get(name).cloned().unwrap_or_default().into_iter(),
        edits: Vec::new(),
        columns: Vec::new(),
        column: 0,
        head: false,
        alt: None,
        picture: None,
        block: None,
        code: None,
        reading: Reading::Before,
        in_link: false,
        open: Vec::new(),
    };
    for (event, range) in Parser::new_ext(text, options()).into_offset_iter() {
        writer.event(event, range);
    }
    writer.finish()
}

/// Where the reading stands: the first paragraph after the title introduces the page.
#[derive(PartialEq)]
enum Reading {
    Before,
    Title,
    After,
    Lead,
    Rest,
}

/// The two forms of a `<picture>`.
#[derive(Default)]
struct Pair {
    dark: Option<String>,
    light: Option<String>,
}

struct Writer<'a> {
    name: &'a str,
    text: &'a str,
    library: &'a Library,
    page: Page,
    headings: std::vec::IntoIter<Heading>,
    /// Changed addresses for the twin: where in the source, and what stands there now.
    edits: Vec<(Range<usize>, String)>,
    columns: Vec<Alignment>,
    column: usize,
    head: bool,
    /// The words of a picture while they are read, with its address and place.
    alt: Option<(String, String)>,
    picture: Option<Pair>,
    /// A block of HTML while its lines come in.
    block: Option<(usize, String)>,
    /// A block of code: its language and text.
    code: Option<(String, String)>,
    reading: Reading,
    in_link: bool,
    /// Tags of raw HTML that wait for their end.
    open: Vec<String>,
}

/// An address on a page of the site, and in the twin when it differs from the source.
struct Address {
    html: String,
    twin: Option<String>,
}

impl Writer<'_> {
    fn event(&mut self, event: Event<'_>, range: Range<usize>) {
        if let Some((_, alt)) = self.alt.as_mut() {
            match event {
                Event::End(TagEnd::Image) => {
                    let (source, alt) = self.alt.take().unwrap_or_default();
                    self.image(&source, &escape(&alt), None, "");
                }
                Event::Text(text) | Event::Code(text) => alt.push_str(&text),
                Event::SoftBreak | Event::HardBreak => alt.push(' '),
                _ => {}
            }
            return;
        }
        match event {
            Event::Start(tag) => self.start(tag, range),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => match (&mut self.code, &mut self.block) {
                (Some((_, code)), _) => code.push_str(&text),
                (_, Some((_, block))) => block.push_str(&text),
                _ => {
                    self.words(&text);
                    self.push(&escape(&text));
                }
            },
            Event::Code(text) => {
                self.words(&text);
                self.push(&format!("<code>{}</code>", escape(&text)));
            }
            Event::Html(text) => match self.block.as_mut() {
                Some((_, block)) => block.push_str(&text),
                None => self.raw_html(&text, range),
            },
            Event::InlineHtml(text) => self.raw_html(&text, range),
            Event::SoftBreak => {
                self.words(" ");
                self.push("\n");
            }
            Event::HardBreak => {
                self.words(" ");
                self.push("<br>\n");
            }
            Event::Rule => self.push("<hr>\n"),
            Event::TaskListMarker(done) => {
                self.push(if done { "<span class=\"box\">☑</span> " } else { "<span class=\"box\">☐</span> " })
            }
            other => self.problem(format!("the site cannot show {other:?}")),
        }
    }

    fn start(&mut self, tag: Tag<'_>, range: Range<usize>) {
        match tag {
            Tag::Paragraph => {
                if self.reading == Reading::After {
                    self.reading = Reading::Lead;
                }
                self.push("<p>");
            }
            Tag::Heading { level, .. } => {
                let id = self.headings.next().map(|heading| heading.id).unwrap_or_default();
                if level == HeadingLevel::H1 {
                    // The index may group its parts under a `#` each.
                    if self.reading != Reading::Before && self.name != INDEX {
                        self.problem("has a second title (`#`)".to_string());
                    }
                    if self.reading == Reading::Before {
                        self.reading = Reading::Title;
                    }
                } else {
                    self.reading = Reading::Rest;
                    self.page.sections.push(Section { id: id.clone(), ..Section::default() });
                }
                self.push(&format!("<h{} id=\"{}\">", level as u8, escape(&id)));
            }
            Tag::BlockQuote(_) => self.push("<blockquote>\n"),
            Tag::CodeBlock(kind) => {
                let language = match &kind {
                    CodeBlockKind::Fenced(info) => info.split([' ', ',']).next().unwrap_or("").to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                self.code = Some((language, String::new()));
            }
            Tag::HtmlBlock => self.block = Some((range.start, String::new())),
            Tag::List(None) => self.push("<ul>\n"),
            Tag::List(Some(1)) => self.push("<ol>\n"),
            Tag::List(Some(first)) => self.push(&format!("<ol start=\"{first}\">\n")),
            Tag::Item => self.push("<li>"),
            Tag::Table(columns) => {
                self.columns = columns;
                self.push("<div class=\"table\"><table>\n");
            }
            Tag::TableHead => {
                (self.head, self.column) = (true, 0);
                self.push("<thead><tr>");
            }
            Tag::TableRow => {
                self.column = 0;
                self.push("<tr>");
            }
            Tag::TableCell => {
                // The rule of the page allows no inline style, so the side is a class.
                let side = match self.columns.get(self.column) {
                    Some(Alignment::Right) => " class=\"right\"",
                    Some(Alignment::Center) => " class=\"center\"",
                    _ => "",
                };
                self.push(&if self.head { format!("<th scope=\"col\"{side}>") } else { format!("<td{side}>") });
            }
            Tag::Emphasis => self.push("<em>"),
            Tag::Strong => self.push("<strong>"),
            Tag::Strikethrough => self.push("<del>"),
            Tag::Link { dest_url, .. } => {
                let address = self.link(&dest_url);
                self.edit(range, &dest_url, address.twin.as_deref());
                self.in_link = true;
                self.push(&format!("<a href=\"{}\">", escape(&address.html)));
            }
            Tag::Image { dest_url, .. } => {
                let twin = self.picture_of(&dest_url).map(|path| picture_address(&path));
                self.edit(range, &dest_url, twin.as_deref());
                self.alt = Some((dest_url.to_string(), String::new()));
            }
            other => self.problem(format!("the site cannot show {other:?}")),
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => {
                if self.reading == Reading::Lead {
                    self.reading = Reading::Rest;
                }
                self.push("</p>\n");
            }
            TagEnd::Heading(level) => {
                if self.reading == Reading::Title {
                    self.reading = Reading::After;
                }
                self.push(&format!("</h{}>\n", level as u8));
            }
            TagEnd::BlockQuote(_) => self.push("</blockquote>\n"),
            TagEnd::CodeBlock => {
                let (language, code) = self.code.take().unwrap_or_default();
                self.words(&code);
                self.push(&code_block(&language, &code));
            }
            TagEnd::HtmlBlock => {
                if let Some((start, block)) = self.block.take() {
                    let range = start..start + block.len();
                    self.raw_html(&block, range);
                }
            }
            TagEnd::List(ordered) => self.push(if ordered { "</ol>\n" } else { "</ul>\n" }),
            TagEnd::Item => self.push("</li>\n"),
            TagEnd::Table => self.push("</tbody></table></div>\n"),
            TagEnd::TableHead => {
                self.head = false;
                self.push("</tr></thead><tbody>\n");
            }
            TagEnd::TableRow => self.push("</tr>\n"),
            TagEnd::TableCell => {
                self.column += 1;
                self.push(if self.head { "</th>" } else { "</td>" });
            }
            TagEnd::Emphasis => self.push("</em>"),
            TagEnd::Strong => self.push("</strong>"),
            TagEnd::Strikethrough => self.push("</del>"),
            TagEnd::Link => {
                self.in_link = false;
                self.push("</a>");
            }
            _ => {}
        }
        if !matches!(tag, TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link) {
            self.words(" ");
        }
    }

    fn push(&mut self, html: &str) {
        self.page.html.push_str(html);
    }

    fn problem(&mut self, what: String) {
        self.page.problems.push(what);
    }

    /// Plain words, for the search, the title and the description.
    fn words(&mut self, text: &str) {
        match self.reading {
            Reading::Title => self.page.title.push_str(text),
            Reading::Lead => self.page.lead.push_str(text),
            _ => {}
        }
        if let Some(section) = self.page.sections.last_mut() {
            section.text.push_str(text);
        }
    }

    fn edit(&mut self, range: Range<usize>, old: &str, new: Option<&str>) {
        let Some(new) = new.filter(|new| *new != old) else { return };
        // The last `](address` is the one of the link, also around a picture.
        match self.text.get(range.clone()).and_then(|source| source.rfind(&format!("]({old}"))) {
            Some(at) => {
                let start = range.start + at + 2;
                self.edits.push((start..start + old.len(), new.to_string()));
            }
            None => self.problem(format!("write the address `{old}` inside its link")),
        }
    }

    /// The way from this page to the top of `docs/` on the site.
    fn up(&self) -> &'static str {
        if self.name == INDEX { "" } else { "../" }
    }

    fn link(&mut self, target: &str) -> Address {
        let same = |html: String| Address { html, twin: None };
        if target.starts_with("https://") || target.starts_with("http://") || target.starts_with("mailto:") {
            return same(target.to_string());
        }
        let (path, part) = target.split_once('#').unwrap_or((target, ""));
        let part_link = if part.is_empty() { String::new() } else { format!("#{part}") };
        let path = path.strip_prefix("./").unwrap_or(path);
        let page = if path.is_empty() { self.name } else { path };
        if let Some(there) = self.library.headings.get(page) {
            if !part.is_empty() && !there.iter().any(|heading| heading.id == part) {
                self.problem(format!("`{target}` leads to no heading"));
            }
            if path.is_empty() {
                return same(part_link);
            }
            let folder = if page == INDEX { String::new() } else { format!("{}/", stem(page)) };
            let html = format!("{}{folder}{part_link}", self.up());
            return same(if html.is_empty() { "./".to_string() } else { html });
        }
        let Some(inside) = inside_repository(path) else {
            self.problem(format!("`{target}` leads out of the repository"));
            return same(target.to_string());
        };
        if inside.starts_with("docs/images/") {
            if let Some(picture) = self.picture_of(path) {
                return same(format!("{}{}", self.up(), picture_address(&picture)));
            }
        }
        if path.ends_with(".md") && !path.contains('/') {
            self.problem(format!("`{target}` leads to no page"));
        }
        self.page.outside.insert(inside.clone());
        let kind = if inside.ends_with('/') { "tree" } else { "blob" };
        let html = format!("{REPOSITORY}/{kind}/v{}/{inside}{part_link}", self.library.version);
        Address { twin: Some(html.clone()), html }
    }

    /// The picture behind an address, as a path in the repository, noted for the copy.
    fn picture_of(&mut self, source: &str) -> Option<String> {
        let path = inside_repository(source).filter(|path| {
            (path.starts_with("docs/images/") || path.starts_with("brand/"))
                && [".png", ".svg"].iter().any(|end| path.ends_with(end))
        });
        match path {
            Some(path) => {
                self.page.pictures.insert(path.clone());
                Some(path)
            }
            None => {
                self.problem(format!("the picture `{source}` is no PNG or SVG file in docs/images or brand"));
                None
            }
        }
    }

    /// `alt` is HTML already.
    fn image(&mut self, source: &str, alt: &str, width: Option<u32>, class: &str) {
        let Some(path) = self.picture_of(source) else { return };
        let Some((wide, high)) = size(&self.library.root.join(&path)) else {
            self.problem(format!("the picture `{source}` tells no width and height"));
            return;
        };
        let shown = width.unwrap_or(wide);
        let tall = (f64::from(high) * f64::from(shown) / f64::from(wide)).round() as u32;
        let address = format!("{}{}", self.up(), picture_address(&path));
        let image = |class: &str| {
            format!("<img src=\"{address}\" alt=\"{alt}\" width=\"{shown}\" height=\"{tall}\" loading=\"lazy\"{class}>")
        };
        // A large picture opens in full, which a phone needs.
        self.push(&if self.in_link || width.is_some() {
            image(&if class.is_empty() { String::new() } else { format!(" class=\"{class}\"") })
        } else {
            format!("<a class=\"{}\" href=\"{address}\">{}</a>", format!("shot {class}").trim_end(), image(""))
        });
    }

    /// The few tags that the pages use. Everything else is a fault of the page.
    fn raw_html(&mut self, html: &str, range: Range<usize>) {
        let mut rest = html;
        while let Some(at) = rest.find('<') {
            let before = &rest[..at];
            if !before.trim().is_empty() {
                self.words(before);
            }
            self.push(before);
            rest = &rest[at..];
            let end = if rest.starts_with("<!--") {
                rest.find("-->").map(|end| end + 3)
            } else {
                tag_end(rest)
            };
            let Some(end) = end else {
                self.problem(format!("has an open tag `{}`", rest.trim()));
                return;
            };
            let tag = &rest[..end];
            rest = &rest[end..];
            if !tag.starts_with("<!--") {
                self.tag(tag, &range);
            }
        }
        self.push(rest);
    }

    fn tag(&mut self, tag: &str, range: &Range<usize>) {
        let inner = tag.trim_start_matches('<').trim_end_matches('>').trim_end_matches('/').trim();
        let name = inner.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
        let attributes = attributes(inner);
        let get = |key: &str| attributes.iter().find(|(name, _)| name == key).map(|(_, value)| value.as_str());
        match name.as_str() {
            "br" => self.push("<br>"),
            "details" | "summary" => {
                self.open.push(name.clone());
                self.push(&format!("<{name}>"));
            }
            "p" => {
                self.open.push(name.clone());
                self.push(if get("align") == Some("center") { "<p class=\"center\">" } else { "<p>" });
            }
            "/details" | "/summary" | "/p" => {
                if self.open.pop().as_deref() != name.strip_prefix('/') {
                    self.problem(format!("`{tag}` closes nothing"));
                }
                self.push(&format!("<{name}>"));
            }
            "picture" => self.picture = Some(Pair::default()),
            "/picture" => self.picture = None,
            "source" => {
                let source = get("srcset").unwrap_or("").to_string();
                let dark = get("media").is_some_and(|media| media.contains("dark"));
                self.twin_picture(range, &source);
                if let Some(pair) = self.picture.as_mut() {
                    *(if dark { &mut pair.dark } else { &mut pair.light }) = Some(source);
                }
            }
            "img" => {
                let source = get("src").unwrap_or("").to_string();
                let alt = get("alt").unwrap_or("").to_string();
                let width = get("width").and_then(|width| width.parse().ok());
                self.twin_picture(range, &source);
                // The theme button of the site must reach the picture, which `media` does not allow.
                match self.picture.take() {
                    Some(Pair { dark: Some(dark), light }) => {
                        self.image(&light.unwrap_or(source), &alt, width, "on-light");
                        self.image(&dark, &alt, width, "on-dark");
                    }
                    _ => self.image(&source, &alt, width, ""),
                }
            }
            _ => self.problem(format!("the site knows no `{tag}`")),
        }
    }

    fn twin_picture(&mut self, range: &Range<usize>, source: &str) {
        let Some(path) = self.picture_of(source) else { return };
        let new = picture_address(&path);
        if new == source {
            return;
        }
        let quoted = format!("\"{source}\"");
        let text = self.text;
        for (at, _) in text.get(range.clone()).unwrap_or("").match_indices(&quoted) {
            let start = range.start + at + 1;
            let place = start..start + source.len();
            if !self.edits.iter().any(|(range, _)| *range == place) {
                self.edits.push((place, new.clone()));
            }
        }
    }

    fn finish(mut self) -> Page {
        self.page.title = self.page.title.trim().to_string();
        self.page.lead = one_line(&self.page.lead);
        if let Some(tag) = self.open.pop() {
            self.problem(format!("leaves `<{tag}>` open"));
        }
        if self.page.title.is_empty() {
            self.problem("has no title".to_string());
        }
        let own = self.library.headings.get(self.name).cloned().unwrap_or_default();
        for (section, heading) in self.page.sections.iter_mut().skip(1).zip(own.iter().filter(|h| h.level > 1)) {
            section.heading = heading.text.clone();
        }
        for section in &mut self.page.sections {
            let text = one_line(&section.text);
            let heading = if section.id.is_empty() { &self.page.title } else { &section.heading };
            section.text = text.strip_prefix(heading.as_str()).unwrap_or(&text).trim().to_string();
        }
        if own.iter().any(|heading| super::page::OWN_IDS.contains(&heading.id.as_str())) {
            self.problem("has a heading with a name that the page itself uses".to_string());
        }
        self.edits.sort_by_key(|(range, _)| range.start);
        let mut twin = self.text.to_string();
        for (range, new) in self.edits.iter().rev() {
            twin.replace_range(range.clone(), new);
        }
        self.page.twin = twin;
        self.page
    }
}

/// Commands and files get a copy button from `app.js`. Output does not, and keeps its columns.
fn code_block(language: &str, code: &str) -> String {
    let output = matches!(language, "" | "text" | "http" | "mermaid");
    let commented = matches!(language, "sh" | "bash" | "powershell" | "toml");
    let lines: Vec<String> = code
        .trim_end_matches('\n')
        .split('\n')
        .map(|line| match escape(line) {
            line if commented && line.trim_start().starts_with('#') => format!("<span class=\"note\">{line}</span>"),
            line => line.to_string(),
        })
        .collect();
    let html = lines.join("\n");
    format!("<pre class=\"{}\"><code>{html}</code></pre>\n", if output { "output" } else { "copyable" })
}

/// Where a picture lies under `site/docs/`.
pub(super) fn picture_address(path: &str) -> String {
    match path.strip_prefix("docs/") {
        Some(inside) => inside.to_string(),
        None => format!("images/{path}"),
    }
}

/// An address written in `docs/` as a path from the top of the repository.
fn inside_repository(address: &str) -> Option<String> {
    let mut path = vec!["docs"];
    for step in address.split('/') {
        match step {
            "." => {}
            ".." => drop(path.pop()?),
            step => path.push(step),
        }
    }
    Some(path.join("/"))
}

/// Width and height of a PNG or SVG file.
fn size(path: &Path) -> Option<(u32, u32)> {
    let bytes = fs::read(path).ok()?;
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let number = |at: usize| bytes.get(at..at + 4)?.try_into().ok().map(u32::from_be_bytes);
        return Some((number(16)?, number(20)?)).filter(|(wide, _)| *wide > 0);
    }
    let text = String::from_utf8(bytes).ok()?;
    let view = text.split_once("viewBox=\"")?.1.split_once('"')?.0;
    let numbers: Vec<f64> = view.split([' ', ',']).filter_map(|number| number.parse().ok()).collect();
    match numbers[..] {
        [_, _, wide, high] if wide >= 1.0 && high >= 1.0 => Some((wide.round() as u32, high.round() as u32)),
        _ => None,
    }
}

/// `name="value"` pairs of a tag.
fn attributes(inner: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut rest = inner;
    while let Some((before, after)) = rest.split_once("=\"") {
        let name = before.rsplit(char::is_whitespace).next().unwrap_or("").to_ascii_lowercase();
        let Some((value, next)) = after.split_once('"') else { break };
        found.push((name, value.to_string()));
        rest = next;
    }
    found
}

pub(super) fn escape(text: &str) -> CowStr<'_> {
    if !text.contains(['&', '<', '>', '"']) {
        return CowStr::Borrowed(text);
    }
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").into()
}

/// Where a tag ends. A `>` inside quotes does not end it.
fn tag_end(text: &str) -> Option<usize> {
    let mut quoted = false;
    for (at, c) in text.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '>' if !quoted => return Some(at + 1),
            _ => {}
        }
    }
    None
}

/// All white space as single spaces.
pub(super) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
