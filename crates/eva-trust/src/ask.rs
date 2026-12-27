//! The question that Eva asks before an agent starts in a folder that brings programs. The
//! terminal, Work and Chat all ask with these words, so an answer means the same everywhere.
use std::collections::BTreeMap;
use std::path::Path;

use crate::scan::ALLOWS;
use crate::{classify, git, held, is_inside, load_store, record, short, standing, words, Brought, Found, Record, Standing, Tool};

pub const QUESTION: &str = "Do you trust this folder?";
pub const YES: &str = "Yes, they may run";
pub const NO: &str = "Work without them";
/// Leave the question open. It keeps nothing.
pub const LATER: &str = "Not now";

/// Changes that are named. The rest is a number.
const NAMED: usize = 6;

/// What a person has to know before an agent starts in a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    /// Everything that the folder brings, because a yes counts for all of it. What this tool would
    /// start stands first.
    pub found: Found,
    pub tool: Tool,
    /// The earlier answer, when what the folder brings is no longer the same.
    pub before: Option<bool>,
    /// What is different since then.
    pub changes: Vec<String>,
    /// Without a yes, a Git command that could start a program waits for a question.
    git_waits: bool,
}

/// The question to ask before `tool` starts in this folder. `None` when it would start nothing
/// there by itself, when the person has answered, and in a folder that Eva made herself. For
/// [`Tool::Eva`] and [`Tool::Omp`] the folder's Git settings count too, because Eva sees the commands
/// of both and stops the ones that could start something from there.
pub fn question(data: &Path, folder: &Path, tool: Tool) -> Option<Question> {
    // A work copy that Eva made holds the files of a project of somebody else.
    if is_inside(data, folder) && git::main_folder(folder).is_none_or(|main| is_inside(data, &main)) { return None; }
    let Standing::New(mut found) = standing(data, folder) else { return None };
    let counts = |item: &Brought| held::starts(tool, item) || item.tool == Tool::Git && stops_git(tool);
    if !found.items.iter().any(counts) { return None; }
    found.items.sort_by_key(|item| !counts(item));
    let store = load_store(data);
    let before = record(&store, folder, &found.checksum);
    Some(Question { changes: before.map(|before| changes(before, &found)).unwrap_or_default(), before: before.map(|before| before.trusted), found, tool, git_waits: stops_git(tool) })
}

/// Whether Eva sees the commands of this tool before they run.
fn stops_git(tool: Tool) -> bool { matches!(tool, Tool::Eva | Tool::Omp | Tool::Git) }

impl Question {
    /// The same question where every command runs without one. The answer then changes nothing about
    /// Git, so its settings alone are no reason to ask.
    pub fn where_nothing_asks(self) -> Option<Self> {
        self.found.items.iter().any(|item| held::starts(self.tool, item)).then_some(Self { git_waits: false, ..self })
    }

    /// What the folder brings, or what changed there.
    pub fn brings(&self) -> String {
        let all = says(&self.found);
        let Some(before) = self.before else { return all };
        let said = if before { "yes" } else { "to work without them" };
        let what = if self.changes.is_empty() { "They are not the same as then".into() } else { self.changes.join(", ") };
        format!("You said {said} for this folder, and since then something changed. {what}. {all}")
    }

    /// Every single thing, with its file.
    pub fn rows(&self) -> Vec<String> {
        self.found.items.iter().map(|item| format!("{}: {}", item.file, item.what)).collect()
    }

    pub fn yes_means(&self) -> String {
        let mut says = String::from("They run without another question, until one of them changes.");
        if self.tool == Tool::Codex && self.found.items.iter().any(|item| item.tool == Tool::Codex && item.what.starts_with("hook")) {
            says.push_str(" Codex runs a hook only after you also reviewed it in Codex.");
        }
        says
    }

    pub fn no_means(&self) -> String { self.without(", also next time, until one of them changes", "Eva asks before a Git command that could start one") }

    /// What holds where nobody is there to ask. It is no answer, so nothing is kept.
    pub fn without_a_yes(&self) -> String { self.without("", "A Git command that could start one does not run without a yes") }

    fn without(&self, lasts: &str, git_waits: &str) -> String {
        let git = self.found.items.iter().any(|item| item.tool == Tool::Git);
        let mut says = Vec::new();
        if self.found.items.iter().any(|item| held::starts(self.tool, item)) { says.push(format!("The agent starts without them{lasts}.")); }
        if git && self.git_waits { says.push(format!("{git_waits}{}.", if says.is_empty() { lasts } else { "" })); }
        else if git { says.push("What the Git settings name can still start with a Git command.".into()); }
        says.join(" ")
    }

    /// What it means to leave the question open.
    pub fn later_means(&self) -> &'static str { "Eva works without them this time, and asks again in your next conversation here." }

    /// The whole question as plain text, for a card.
    pub fn text(&self) -> String {
        format!("{}\n\n{YES}: {}\n{NO}: {}\n{LATER}: {}", self.brings(), self.yes_means(), self.no_means(), self.later_means())
    }
}

/// What a folder brings, in a sentence. A permission starts nothing, so it gets its own.
pub(crate) fn says(found: &Found) -> String {
    let (allows, runs): (Vec<&Brought>, Vec<&Brought>) = found.items.iter().partition(|item| item.what.starts_with(ALLOWS));
    let mut says = Vec::new();
    if !runs.is_empty() { says.push(format!("This folder brings things that run by themselves: {}.", words(&runs))); }
    if !allows.is_empty() {
        let them = allows.iter().take(5).map(|item| classify(item).2).collect::<Vec<_>>().join(", ");
        let more = if allows.len() > 5 { format!(", and {} more", allows.len() - 5) } else { String::new() };
        says.push(format!("{} lets an agent do this without a question: {them}{more}.", if runs.is_empty() { "This folder" } else { "It also" }));
    }
    says.join(" ")
}

/// The earlier answer for a folder that needs a new one, and what is different since then.
pub fn since(data: &Path, folder: &Path) -> Option<(bool, Vec<String>)> {
    let Standing::New(found) = standing(data, folder) else { return None };
    let store = load_store(data);
    record(&store, folder, &found.checksum).map(|before| (before.trusted, changes(before, &found)))
}

pub(crate) fn digest(item: &Brought) -> String { short(format!("{:?}\0{}\0{}", item.tool, item.file, item.what).as_bytes()) }
/// "hook in .claude/settings.json". The store does not repeat the command, which can hold a key.
pub(crate) fn kind(item: &Brought) -> String { format!("{} in {}", classify(item).0, item.file) }

fn changes(before: &Record, now: &Found) -> Vec<String> {
    if before.brings.is_empty() { return Vec::new(); }
    let current: BTreeMap<String, &Brought> = now.items.iter().map(|item| (digest(item), item)).collect();
    let new = current.iter().filter(|(id, _)| !before.brings.contains_key(*id)).map(|(_, item)| *item).collect::<Vec<_>>();
    let mut gone = before.brings.iter().filter(|(id, _)| !current.contains_key(*id)).map(|(_, kind)| kind).collect::<Vec<_>>();
    let mut out: Vec<String> = new.iter().map(|item| {
        let (one, _, detail) = classify(item);
        // The permissions of a file are one list, and one more in it does not end the others.
        let same = gone.iter().position(|was| item.what.starts_with(ALLOWS) && **was == kind(item));
        let word = if same.map(|at| gone.remove(at)).is_some() { "Changed" } else { "New" };
        format!("{word}: {one} ({detail})")
    }).collect();
    out.extend(gone.iter().map(|kind| format!("Gone: {kind}")));
    // A file whose things are named above needs no second word.
    let named = |file: &str| new.iter().any(|item| item.file == file) || gone.iter().any(|kind| kind.ends_with(&format!(" in {file}")));
    let shown = |file: &str| file.strip_prefix('=').unwrap_or(file).replace(std::path::MAIN_SEPARATOR, "/");
    for (file, digest) in &now.files {
        match before.files.get(file) {
            Some(old) if old != digest && !named(file) => out.push(format!("Changed: {}", shown(file))),
            None if file.starts_with('=') => out.push(format!("New: {}", shown(file))),
            _ => {}
        }
    }
    out.extend(before.files.keys().filter(|file| file.starts_with('=') && !now.files.contains_key(*file)).map(|file| format!("No longer started: {}", shown(file))));
    out.dedup();
    if out.len() > NAMED {
        let more = out.len() - NAMED;
        out.truncate(NAMED);
        out.push(format!("and {more} more"));
    }
    out
}
