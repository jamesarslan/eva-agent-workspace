//! The documentation as pages of the project site: `docs/*.md` in, `site/docs/` out.
//!
//! `docs/README.md` is the menu, for GitHub and for the site. Nothing is loaded from other
//! hosts, every page works without a script, and the same input gives the same bytes.

pub mod markdown;
pub mod menu;
mod page;
pub mod search;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use markdown::{Heading, Page};
use menu::Menu;

/// The address of the published site.
pub const SITE: &str = "https://jamesarslan.github.io/eva-agent-workspace/";
/// The repository that links outside `docs/` lead to.
pub const REPOSITORY: &str = "https://github.com/jamesarslan/eva-agent-workspace";
/// The menu, and the first page of the documentation.
pub const INDEX: &str = "README.md";

/// Everything the site shows, before it is written.
#[derive(Debug)]
pub struct Site {
    /// Paths inside `site/docs/`, with `/` on every system.
    pub files: BTreeMap<String, Vec<u8>>,
    /// Files of the repository outside `docs/` that pages link to.
    pub outside: BTreeSet<String>,
    pub menu: Menu,
    /// Pages of `docs/` without the index.
    pub pages: usize,
}

/// What the renderer has to know about the whole documentation.
pub(crate) struct Library {
    pub version: String,
    /// The headings of each page, by file name.
    pub headings: BTreeMap<String, Vec<Heading>>,
    /// The checkout, for the width and height of pictures.
    pub root: PathBuf,
}

/// Make the pages from the folder of a checkout. Nothing is written.
pub fn make(root: &Path) -> Result<Site, String> {
    let version = crate::read_eva_version(root)?;
    let texts = read_pages(&root.join("docs"))?;
    let index = texts.get(INDEX).ok_or("docs/README.md is missing: it is the menu of the site")?;
    let menu = menu::read(index)?;
    let mut problems = menu.problems(texts.keys().map(String::as_str));

    let library = Library {
        version,
        headings: texts.iter().map(|(name, text)| (name.clone(), markdown::headings(text))).collect(),
        root: root.to_path_buf(),
    };
    let mut files = BTreeMap::new();
    let mut outside = BTreeSet::new();
    let mut pictures = BTreeSet::new();
    let mut pages: BTreeMap<&str, Page> = BTreeMap::new();
    for (name, text) in &texts {
        let page = markdown::render(name, text, &library);
        problems.extend(page.problems.iter().map(|problem| format!("docs/{name}: {problem}")));
        outside.extend(page.outside.iter().cloned());
        // The site shows the index in its own form, so only the twin needs these pictures.
        pictures.extend(page.pictures.iter().cloned());
        files.insert(name.clone(), page.twin.clone().into_bytes());
        pages.insert(name, page);
    }
    for picture in pictures {
        match fs::read(root.join(&picture)) {
            Ok(bytes) => drop(files.insert(markdown::picture_address(&picture), bytes)),
            Err(e) => problems.push(format!("could not read the picture `{picture}`: {e}")),
        }
    }
    let moved = moved_pages(root, &library, &mut problems)?;
    if !problems.is_empty() {
        return Err(format!("The documentation cannot be shown as a site yet:\n- {}", problems.join("\n- ")));
    }

    let homes = menu.homes();
    for (place, name) in homes.iter().enumerate() {
        let before = place.checked_sub(1).and_then(|i| homes.get(i));
        let html = page::article(&library, &menu, name, &pages[name.as_str()], before, homes.get(place + 1));
        files.insert(format!("{}/index.html", stem(name)), html.into_bytes());
    }
    files.insert("index.html".into(), page::index(&library, &menu).into_bytes());
    for (old, new) in &moved {
        files.insert(format!("{old}/index.html"), page::moved(new).into_bytes());
        files.insert(format!("{old}.md"), page::moved_twin(new).into_bytes());
    }
    files.insert("search.json".into(), search::index(&menu, &pages).into_bytes());
    files.insert("llms.txt".into(), page::for_machines(&library, &menu).into_bytes());
    files.insert("sitemap.xml".into(), page::sitemap(&menu).into_bytes());
    Ok(Site { files, outside, menu, pages: homes.len() })
}

/// Make the pages of `root` and put them in `site/docs/`, in place of the ones that were there.
pub fn write(root: &Path) -> Result<(PathBuf, usize), String> {
    let site = make(root)?;
    let out = root.join("site/docs");
    if out.exists() {
        fs::remove_dir_all(&out).map_err(|e| format!("could not clear `{}`: {e}", out.display()))?;
    }
    for (name, bytes) in &site.files {
        let path = out.join(name);
        let folder = path.parent().unwrap_or(&out);
        fs::create_dir_all(folder).map_err(|e| format!("could not make `{}`: {e}", folder.display()))?;
        fs::write(&path, bytes).map_err(|e| format!("could not write `{}`: {e}", path.display()))?;
    }
    Ok((out, site.pages))
}

/// `safety.md` is the page `safety`.
pub(crate) fn stem(name: &str) -> &str {
    name.strip_suffix(".md").unwrap_or(name)
}

fn read_pages(docs: &Path) -> Result<BTreeMap<String, String>, String> {
    let failed = |e| format!("could not read `{}`: {e}", docs.display());
    let mut texts = BTreeMap::new();
    for entry in fs::read_dir(docs).map_err(failed)? {
        let path = entry.map_err(failed)?.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        if !name.ends_with(".md") || name.starts_with('.') {
            continue;
        }
        let text = fs::read_to_string(&path).map_err(|e| format!("could not read `{}`: {e}", path.display()))?;
        // Git may write the files with Windows line ends. The site stays the same.
        texts.insert(name.to_string(), text.replace("\r\n", "\n"));
    }
    Ok(texts)
}

/// `site/moved-docs.txt`: one `old new#part` a line, so that an old address leads on.
fn moved_pages(root: &Path, library: &Library, problems: &mut Vec<String>) -> Result<BTreeMap<String, String>, String> {
    let path = root.join("site/moved-docs.txt");
    if !path.is_file() {
        return Ok(BTreeMap::new());
    }
    let text = fs::read_to_string(&path).map_err(|e| format!("could not read `{}`: {e}", path.display()))?;
    let mut moved = BTreeMap::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
        let mut say = |what: &str| problems.push(format!("site/moved-docs.txt: `{line}` {what}"));
        let [old, new] = line.split_whitespace().collect::<Vec<_>>()[..] else {
            say("needs an old and a new name");
            continue;
        };
        let (page, part) = new.split_once('#').unwrap_or((new, ""));
        let plain = |name: &str| !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        if !plain(old) || old == "images" {
            say("has an old name that is no page name");
        } else if library.headings.contains_key(&format!("{old}.md")) {
            say("names a page that still exists");
        } else {
            match library.headings.get(&format!("{page}.md")).filter(|_| page != stem(INDEX)) {
                None => say("leads to a page that does not exist"),
                Some(there) if !part.is_empty() && !there.iter().any(|h| h.id == part) => {
                    say("leads to a heading that does not exist")
                }
                Some(_) if moved.insert(old.to_string(), new.to_string()).is_some() => say("names an old page twice"),
                Some(_) => {}
            }
        }
    }
    Ok(moved)
}
