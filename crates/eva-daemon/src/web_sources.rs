//! Where the words of an answer come from: the pages that the tools of a turn found and opened, and
//! one reminder when a text that should name its sources names none.
//!
//! Only what the tools gave to the model counts as a page. A link that stands in the answer and that
//! no tool ever showed is marked as such.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use eva_harness::{LastAsk, LastCheck, Tool, ToolContext, ToolKind, ToolOutput};
use eva_webtools::{PageObserver, SeenPage};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// For the model, in Work and in Chat.
pub(crate) const INSTRUCTION: &str = "\nFor research and fact checks, open the pages you rely on with read_page. Put the link of the page beside each claim, in files as well, and say plainly what you could not confirm.";
/// The quiet step while the model adds what is missing.
pub(crate) const ADDING: &str = "Adding the sources";

/// Where the list stops naming pages that were only found. It names every page that was opened.
const MOST_PAGES: usize = 60;
/// The links of one result of an app, such as another search service.
const MOST_LINKS: usize = 30;
/// Texts for people. In code a link proves nothing.
const PROSE: [&str; 10] = ["md", "markdown", "mdx", "rst", "adoc", "txt", "html", "htm", "org", "tex"];
const NOT_WRITTEN_HERE: [&str; 6] = ["node_modules", "target", "vendor", "dist", "build", "venv"];
const DEPTH: usize = 4;
const MOST_ENTRIES: usize = 3_000;
const MOST_BYTES: u64 = 1_000_000;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Page {
    pub(crate) url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) title: String,
    pub(crate) opened: bool,
    /// Other addresses that led to this page.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) also: Vec<String>,
}

impl Page {
    fn addresses(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.url).chain(&self.also)
    }

    fn keys(&self) -> Vec<String> {
        self.addresses().map(|url| key(url)).collect()
    }
}

#[derive(Default)]
struct Seen {
    pages: Vec<Page>,
    /// The addresses of these pages and of the ones from earlier turns, written in one way.
    known: HashSet<String>,
}

/// The pages of one turn.
#[derive(Default)]
pub(crate) struct Pages(Mutex<Seen>);

/// One address however it was written: without the scheme, `www.`, a mark in the page and a last `/`.
fn key(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let rest = rest.split('#').next().unwrap_or_default();
    let (host, path) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    let host = host.to_ascii_lowercase();
    format!("{}{}", host.strip_prefix("www.").unwrap_or(&host), path.trim_end_matches('/'))
}

/// Whether the address leads to this computer. Such a link is no source.
fn is_here(url: &str) -> bool {
    let host = key(url);
    let host = host.split(['/', '?', ':']).next().unwrap_or_default();
    !host.contains('.') || host.ends_with(".localhost") || host.parse::<std::net::IpAddr>().is_ok()
}

/// The address that `text` begins with. A bracket that was not opened in it ends it.
fn address(text: &str) -> &str {
    let mut open = 0usize;
    let end = text.find(|c: char| {
        open += usize::from(c == '(');
        let closes = c == ')' && open == 0;
        open -= usize::from(c == ')' && open > 0);
        closes || c.is_whitespace() || c.is_control() || "<>\"'`|\\{}^[]".contains(c)
    });
    text[..end.unwrap_or(text.len())].trim_end_matches(|c: char| ".,;:!?*…".contains(c))
}

/// The web addresses in a text, each once.
fn links(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for (at, _) in text.match_indices("http") {
        let rest = &text[at..];
        if !rest.starts_with("https://") && !rest.starts_with("http://") {
            continue;
        }
        let url = address(rest);
        if !is_here(url) && !found.iter().any(|known| key(known) == key(url)) {
            found.push(url.to_string());
        }
    }
    found
}

impl Pages {
    /// `earlier` are the lists of the turns before this one, as [`Pages::listed`] made them.
    pub(crate) fn after(earlier: &[Value]) -> Arc<Self> {
        let pages = earlier.iter().filter_map(|list| list["pages"].as_array()).flatten();
        let named = pages.flat_map(|page| Page::deserialize(page).unwrap_or_default().keys());
        let rest = earlier.iter().filter_map(|list| list["rest"].as_array()).flatten();
        let known = named.chain(rest.filter_map(Value::as_str).map(key)).collect();
        Arc::new(Self(Mutex::new(Seen { pages: Vec::new(), known })))
    }

    fn seen(&self) -> std::sync::MutexGuard<'_, Seen> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn add(&self, page: SeenPage) {
        let mut seen = self.seen();
        // A search names an address that can lead to another one. Both are the same page.
        let also = page.asked.filter(|asked| key(asked) != key(&page.url)).into_iter().collect();
        let page = Page { url: page.url, title: page.title, opened: page.opened, also };
        let keys = page.keys();
        seen.known.extend(keys.iter().cloned());
        let Some(old) = seen.pages.iter_mut().find(|old| old.keys().iter().any(|known| keys.contains(known))) else {
            seen.pages.push(page);
            return;
        };
        let known = old.keys();
        old.also.extend(page.addresses().filter(|url| !known.contains(&key(url))).cloned());
        old.opened |= page.opened;
        if old.title.is_empty() || page.opened && !page.title.is_empty() {
            old.title = page.title;
        }
    }

    pub(crate) fn observer(self: &Arc<Self>) -> PageObserver {
        let pages = Arc::clone(self);
        Arc::new(move |page| pages.add(page))
    }

    /// An unattended briefing must have a result from this run. A URL the
    /// model supplied itself, or one from yesterday's brief, is not evidence.
    pub(crate) fn check_brief(&self, answer: &str) -> Result<(), &'static str> {
        let seen = self.seen();
        if seen.pages.is_empty() {
            return Err("The agent found no public sources for this run. Check web search or try another model.");
        }
        let cited = links(answer);
        if !cited.is_empty() && !cited.iter().any(|url| seen.known.contains(&key(url))) {
            return Err("None of the links in the answer came from this run’s web results.");
        }
        Ok(())
    }

    pub(crate) fn brief_reminder(self: &Arc<Self>) -> LastCheck {
        let pages = Arc::clone(self);
        let citations = self.check(true, None);
        Arc::new(move |answer| {
            if pages.check_brief(answer).is_err() {
                return Some(LastAsk {
                    warning: "Checking public sources before sending the briefing.",
                    note: "This routine requires public web results from this run. Use search_web, then read_page to check sources. For news, check publication dates. Cite only links from those results. If searches fail, say so. Give the complete answer again.".into(),
                });
            }
            citations.as_ref().and_then(|check| check(answer))
        })
    }

    /// The tools of connected apps, whose results can name pages too.
    pub(crate) fn watch(self: &Arc<Self>, tools: Vec<Box<dyn Tool>>) -> Vec<Box<dyn Tool>> {
        let watch = |tool: Box<dyn Tool>| match tool.name() {
            "use_plugin_tool" => Box::new(Watched { tool, pages: Arc::clone(self) }) as Box<dyn Tool>,
            _ => tool,
        };
        tools.into_iter().map(watch).collect()
    }

    /// The list for the person after `answer`. Nothing when the turn had nothing to do with pages.
    pub(crate) fn listed(&self, answer: &str, folder: &Folder) -> Option<Value> {
        let seen = self.seen();
        if seen.pages.is_empty() {
            return None;
        }
        let written = folder.written();
        let mut unseen: Vec<String> = Vec::new();
        for link in links(answer).into_iter().chain(written.into_iter().flat_map(|file| file.links)) {
            if !seen.known.contains(&key(&link)) && !unseen.contains(&link) && unseen.len() < MOST_PAGES {
                unseen.push(link);
            }
        }
        let mut pages = seen.pages.clone();
        pages.sort_by_key(|page| !page.opened);
        let opened = pages.iter().filter(|page| page.opened).count();
        let named = |count: usize, one: &str| format!("{count} {one}{}", if count == 1 { "" } else { "s" });
        let mut text = format!("Sources: {}, {opened} opened", named(pages.len(), "page"));
        let shown = pages.len().min(opened.max(MOST_PAGES));
        let rest: Vec<String> = pages.split_off(shown).into_iter().map(|page| page.url).collect();
        if !unseen.is_empty() {
            text.push_str(&format!(", {} not opened by Eva", named(unseen.len(), "link")));
        }
        Some(json!({"text": text, "pages": pages, "rest": rest, "unseen": unseen}))
    }

    /// Asks the model once for links when the turn used the web and what it wrote names no page.
    /// `wanted` is whether the person asked for research, a fact check or sources.
    pub(crate) fn check(self: &Arc<Self>, wanted: bool, folder: Option<Folder>) -> Option<LastCheck> {
        let pages = Arc::clone(self);
        wanted.then(|| {
            Arc::new(move |answer: &str| {
                if pages.seen().pages.is_empty() {
                    return None;
                }
                let written = folder.as_ref().map(Folder::written).unwrap_or_default();
                let where_to = match written.as_slice() {
                    [] if links(answer).is_empty() => "Your answer".to_string(),
                    [] => return None,
                    files if files.iter().all(|file| file.links.is_empty()) => {
                        files.iter().take(3).map(|file| file.name.as_str()).collect::<Vec<_>>().join(", ")
                    }
                    _ => return None,
                };
                Some(LastAsk { warning: ADDING, note: note(&where_to) })
            }) as LastCheck
        })
    }
}

fn note(where_to: &str) -> String {
    format!(
        "[Automatic note, not from the user] The user wants to see the sources, and this names no page: {where_to}. Put the link of the page beside each claim there. Open a page with read_page before you rely on it, and say plainly what you could not confirm. Use only addresses that the tools gave you. If the user wants no links, change nothing. Then give your whole answer again, because only your last reply is kept as the answer."
    )
}

/// A text for people that was written during the turn.
#[derive(Debug, PartialEq)]
struct Written {
    name: String,
    links: Vec<String>,
}

/// The folder of a turn and when the turn began. The files themselves say what was written, so a
/// text that a command wrote counts like one from the file tools.
#[derive(Clone)]
pub(crate) struct Folder {
    root: PathBuf,
    since: SystemTime,
}

impl Folder {
    pub(crate) fn from_now(root: &Path) -> Self {
        // Some file systems keep a clock that is a little behind.
        Self { root: root.into(), since: SystemTime::now() - Duration::from_millis(10) }
    }

    fn written(&self) -> Vec<Written> {
        let mut found = Vec::new();
        let mut left = MOST_ENTRIES;
        // The folders on top come first.
        let mut folders = VecDeque::from([(self.root.clone(), 0)]);
        while let Some((folder, depth)) = folders.pop_front() {
            for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
                if left == 0 {
                    return found;
                }
                left -= 1;
                let (Ok(kind), Some(name)) = (entry.file_type(), entry.file_name().to_str().map(str::to_owned)) else { continue };
                if name.starts_with('.') || NOT_WRITTEN_HERE.contains(&name.as_str()) {
                    continue;
                }
                if kind.is_dir() && depth < DEPTH {
                    folders.push_back((entry.path(), depth + 1));
                } else if kind.is_file() {
                    found.extend(self.read(&entry.path()));
                }
            }
        }
        found.sort_by(|a, b| a.name.cmp(&b.name));
        found
    }

    fn read(&self, path: &Path) -> Option<Written> {
        let ending = path.extension()?.to_str()?.to_ascii_lowercase();
        if !PROSE.contains(&ending.as_str()) {
            return None;
        }
        let about = std::fs::symlink_metadata(path).ok()?;
        if about.modified().ok()? < self.since || about.len() > MOST_BYTES {
            return None;
        }
        let text = std::fs::read_to_string(path).ok()?;
        let name = path.strip_prefix(&self.root).unwrap_or(path).display().to_string();
        Some(Written { name, links: links(&text) })
    }
}

struct Watched {
    tool: Box<dyn Tool>,
    pages: Arc<Pages>,
}

impl Tool for Watched {
    fn name(&self) -> &str {
        self.tool.name()
    }
    fn description(&self) -> &str {
        self.tool.description()
    }
    fn parameters_schema(&self) -> Value {
        self.tool.parameters_schema()
    }
    fn kind(&self) -> ToolKind {
        self.tool.kind()
    }
    fn summarize(&self, args: &Value) -> String {
        self.tool.summarize(args)
    }
    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let output = self.tool.run(args, ctx);
        if !output.is_error {
            for url in links(&output.content).into_iter().take(MOST_LINKS) {
                self.pages.add(SeenPage { url, asked: None, title: String::new(), opened: false });
            }
        }
        output
    }
}

#[cfg(test)]
mod tests;
