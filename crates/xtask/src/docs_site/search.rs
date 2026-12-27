//! The index for the search of the site: which section holds which word.
//!
//! `site/docs.js` loads it at the first search and splits what a person types in the same way.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;

use super::markdown::Page;
use super::menu::Menu;
use super::stem;

/// How much of a section a result shows.
const SHOWN: usize = 140;

/// Letters and digits in small letters; everything else parts words. `AGENTS.md` is two words.
/// An option such as `--check` is a word as well as its parts.
pub fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric() && c != '-').flat_map(|piece| {
        let mut parts: Vec<String> = piece.split('-').filter(|part| !part.is_empty()).map(str::to_lowercase).collect();
        if piece.starts_with("--") && !parts.is_empty() {
            parts.insert(0, format!("--{}", parts.join("-")));
        }
        parts
    })
}

/// How far up the pages of a group stand among equal results.
fn weight(group: &str, contributors: bool) -> f64 {
    match group {
        _ if contributors => 0.45,
        "Reference" => 0.8,
        "Start" | "Guides" | "Everyday use" => 1.2,
        _ => 1.0,
    }
}

pub(super) fn index(menu: &Menu, pages: &BTreeMap<&str, Page>) -> String {
    let mut listed = Vec::new();
    let mut sections = Vec::new();
    let mut found: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (group, part, entry) in menu.all().into_iter().filter(|(_, _, entry)| entry.home) {
        let page = &pages[entry.file.as_str()];
        // The menu names a page in the words of its reader, so the search knows them, too.
        let weight = weight(&group.name, part.contributors);
        listed.push(json!([stem(&entry.file), page.title, group.name, weight, entry.label, entry.line]));
        for section in &page.sections {
            let shown = if part.contributors { String::new() } else { cut(&section.text, SHOWN) };
            if !part.contributors {
                let here: BTreeSet<String> = words(&section.text).collect();
                for word in here {
                    found.entry(word).or_default().push(sections.len());
                }
            }
            sections.push(json!([listed.len() - 1, section.id, section.heading, shown]));
        }
    }
    // Each place is written as the step from the one before it, which packs well.
    let steps: BTreeMap<String, Vec<usize>> = found
        .into_iter()
        .map(|(word, places)| {
            let mut last = 0;
            (word, places.into_iter().map(|place| place - std::mem::replace(&mut last, place)).collect())
        })
        .collect();
    json!({ "pages": listed, "sections": sections, "words": steps }).to_string()
}

/// The first words of a text, whole.
pub(super) fn cut(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_string();
    }
    let start: String = text.chars().take(most).collect();
    let whole = start.rsplit_once(' ').map_or(start.as_str(), |(whole, _)| whole);
    format!("{}…", whole.trim_end_matches([',', ';', ':', '.', ' ']))
}
