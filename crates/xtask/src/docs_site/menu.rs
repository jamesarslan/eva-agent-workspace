//! The menu, read from `docs/README.md`.
//!
//! `##` is a group, a list item is a page, an indented item is folded under the page above it
//! and `###` is a heading inside a group. Every relative link to a page in an item counts. The
//! first place of a page is its home. A `#` after the title may stand above groups, or above
//! pages: then it is a group itself.

use std::collections::BTreeSet;

use pulldown_cmark::{Event, HeadingLevel, Parser, Tag, TagEnd};

use super::markdown::options;
use super::INDEX;

/// The heading of the pages that a user of Eva does not need.
const CONTRIBUTORS: &str = "for contributors";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The file in `docs/`.
    pub file: String,
    /// `#part` of the link, or empty.
    pub part: String,
    pub label: String,
    /// What the index says about the page.
    pub line: String,
    /// The first place of the page: previous, next and the open group follow it.
    pub home: bool,
    pub children: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub heading: Option<String>,
    pub contributors: bool,
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Menu {
    pub title: String,
    pub groups: Vec<Group>,
}

/// One list item while it is read.
#[derive(Default)]
struct Item {
    links: Vec<(String, String, String)>,
    children: Vec<Entry>,
}

pub fn read(index: &str) -> Result<Menu, String> {
    let mut title = String::new();
    let mut groups: Vec<Group> = Vec::new();
    // A `#` that has no `##` below it yet.
    let mut open_part: Option<String> = None;
    let mut heading: Option<String> = None;
    let mut items: Vec<Item> = Vec::new();
    let mut in_link = false;

    for event in Parser::new_ext(index, options()) {
        match event {
            Event::Start(Tag::Heading { .. }) => heading = Some(String::new()),
            Event::End(TagEnd::Heading(level)) => {
                let name = heading.take().unwrap_or_default().trim().to_string();
                match level {
                    HeadingLevel::H1 if title.is_empty() => title = name,
                    HeadingLevel::H1 => open_part = Some(name),
                    HeadingLevel::H2 => {
                        open_part = None;
                        groups.push(Group::new(name));
                    }
                    _ => match groups.last_mut() {
                        Some(group) if open_part.is_none() => group.parts.push(Part::new(Some(name))),
                        _ => return Err(format!("docs/{INDEX}: the heading `{name}` stands in no group")),
                    },
                }
            }
            Event::Start(Tag::Item) => items.push(Item::default()),
            Event::End(TagEnd::Item) => {
                let Some(item) = items.pop() else { continue };
                let entries = item.entries();
                if let Some(above) = items.last_mut() {
                    above.children.extend(entries);
                    continue;
                }
                if let Some(name) = open_part.take() {
                    groups.push(Group::new(name));
                }
                match groups.last_mut().and_then(|group| group.parts.last_mut()) {
                    Some(part) => part.entries.extend(entries),
                    None if entries.is_empty() => {}
                    None => return Err(format!("docs/{INDEX}: a page stands above the first group")),
                }
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                if let Some(item) = items.last_mut() {
                    let (file, part) = dest_url.split_once('#').unwrap_or((&dest_url, ""));
                    if file.ends_with(".md") && !file.contains('/') && !file.contains(':') {
                        let part = if part.is_empty() { String::new() } else { format!("#{part}") };
                        item.links.push((format!("{file}{part}"), String::new(), String::new()));
                        in_link = true;
                    }
                }
            }
            Event::End(TagEnd::Link) => in_link = false,
            Event::Text(text) | Event::Code(text) => {
                if let Some(heading) = heading.as_mut() {
                    heading.push_str(&text);
                } else if let Some((_, label, after)) = items.last_mut().and_then(|item| item.links.last_mut()) {
                    (if in_link { label } else { after }).push_str(&text);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if let Some((_, _, after)) = items.last_mut().and_then(|item| item.links.last_mut()) {
                    after.push(' ');
                }
            }
            _ => {}
        }
    }
    if title.is_empty() {
        return Err(format!("docs/{INDEX} has no title"));
    }
    let mut menu = Menu { title, groups };
    for group in &mut menu.groups {
        group.parts.retain(|part| !part.entries.is_empty());
    }
    menu.groups.retain(|group| !group.parts.is_empty());
    let mut seen = BTreeSet::new();
    for group in &mut menu.groups {
        for part in &mut group.parts {
            for entry in &mut part.entries {
                entry.settle(&mut seen);
            }
        }
    }
    Ok(menu)
}

impl Item {
    fn entries(self) -> Vec<Entry> {
        let after: Vec<String> = self.links.iter().map(|(_, _, after)| tidy(after)).collect();
        let mut entries: Vec<Entry> = Vec::new();
        for (place, (target, label, _)) in self.links.into_iter().enumerate() {
            // "[Voice](a.md) and [engines](b.md): one line" says the line for both.
            let line = after[place..].iter().find(|text| text.contains(' ')).cloned().unwrap_or_default();
            let (file, part) = target.split_once('#').unwrap_or((&target, ""));
            entries.push(Entry {
                file: file.to_string(),
                part: if part.is_empty() { String::new() } else { format!("#{part}") },
                label: capital(label.trim()),
                line,
                home: false,
                children: Vec::new(),
            });
        }
        match entries.first_mut() {
            Some(first) => first.children = self.children,
            None => entries = self.children,
        }
        entries
    }
}

/// The words after a link, without the colon before them, as a sentence.
fn tidy(text: &str) -> String {
    let text = text.trim().trim_start_matches([':', ',', '.', ';', '–', '-']).trim();
    capital(text)
}

/// With a capital letter in front, but `eva run` and iPhone stay as they are.
fn capital(text: &str) -> String {
    let mut letters = text.chars();
    match (letters.next(), letters.clone().next()) {
        (Some(first), second) if !text.starts_with("eva") && !second.is_some_and(char::is_uppercase) => {
            first.to_uppercase().chain(letters).collect()
        }
        _ => text.to_string(),
    }
}

impl Group {
    fn new(name: String) -> Self {
        let contributors = name.eq_ignore_ascii_case(CONTRIBUTORS);
        Self { name, parts: vec![Part { heading: None, contributors, entries: Vec::new() }] }
    }
}

impl Part {
    fn new(heading: Option<String>) -> Self {
        let contributors = heading.as_deref().is_some_and(|name| name.eq_ignore_ascii_case(CONTRIBUTORS));
        Self { heading, contributors, entries: Vec::new() }
    }
}

impl Entry {
    fn settle(&mut self, seen: &mut BTreeSet<String>) {
        self.home = self.part.is_empty() && seen.insert(self.file.clone());
        for child in &mut self.children {
            child.settle(seen);
        }
    }

    /// This entry and the ones folded under it, in order.
    pub fn all(&self) -> Vec<&Entry> {
        std::iter::once(self).chain(self.children.iter().flat_map(Entry::all)).collect()
    }
}

impl Menu {
    /// Every entry with its group and part, in the order of the index.
    pub fn all(&self) -> Vec<(&Group, &Part, &Entry)> {
        self.groups
            .iter()
            .flat_map(|group| group.parts.iter().map(move |part| (group, part)))
            .flat_map(|(group, part)| part.entries.iter().flat_map(Entry::all).map(move |entry| (group, part, entry)))
            .collect()
    }

    /// Each page once, in the order in which one can read them.
    pub fn homes(&self) -> Vec<String> {
        self.all().into_iter().filter(|(_, _, entry)| entry.home).map(|(_, _, entry)| entry.file.clone()).collect()
    }

    pub(super) fn problems<'a>(&self, files: impl Iterator<Item = &'a str>) -> Vec<String> {
        let files: BTreeSet<&str> = files.filter(|name| *name != INDEX).collect();
        let listed: BTreeSet<&str> = self.all().iter().map(|(_, _, entry)| entry.file.as_str()).collect();
        let homes = self.homes();
        let mut problems: Vec<String> = Vec::new();
        for file in listed.difference(&files) {
            problems.push(format!("docs/{INDEX} lists `{file}`, which is no page"));
        }
        for file in files.iter().filter(|file| !homes.iter().any(|home| home == *file)) {
            problems.push(format!("docs/{INDEX} does not list `{file}`"));
        }
        problems
    }
}
