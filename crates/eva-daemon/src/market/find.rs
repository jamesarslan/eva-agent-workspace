//! "Find a skill for …": the known collections and the public hubs, read together because a person
//! asked. The best few are read whole, checked, and kept as they were checked, so that "Read it"
//! and "Add" later are about exactly these words. Nothing here installs or starts anything.
use super::*;
use eva_approvals::{analyze_command, reason};
use remote::{Fetched, Hit};
use std::collections::BTreeSet;
use std::path::Path;

/// The same collections as on the Skills page (`sources` in `view-market.js`).
const COLLECTIONS: &[(&str, &str, &str)] = &[
    ("OpenAI", "openai/skills", "skills/.curated"),
    ("Anthropic", "anthropics/skills", "skills"),
    ("Hermes", "NousResearch/hermes-agent", "skills"),
    ("OpenClaw", "openclaw/openclaw", "skills"),
    ("Vercel", "vercel-labs/agent-skills", "skills"),
    ("Inference optimisation", "sybil-solutions/inference-optimisation-skill", ""),
];
/// Skills read whole for one search, and rows kept for cards.
const READ: usize = 7;
const KEEP: usize = 120;
const GONE: &str = "Eva no longer keeps this skill. Search again.";

pub(super) fn init(c: &rusqlite::Connection) -> Result<(), String> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS market_found(
            id INTEGER PRIMARY KEY AUTOINCREMENT, token TEXT NOT NULL UNIQUE, package TEXT NOT NULL, flagged INTEGER NOT NULL DEFAULT 0
        );",
    ).map_err(|_| STORAGE.into())
}

/// The words a search is about. "a video skill" is about video.
fn topic(query: &str) -> Vec<String> {
    const SMALL: &[&str] = &["a", "an", "the", "for", "to", "of", "and", "or", "with", "in", "my", "me", "skill", "skills", "add", "find", "new", "some"];
    query.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty() && !SMALL.contains(w)).map(str::to_string).collect()
}

/// What may go to a public search: short, and without anything private.
pub(crate) fn searchable(db: &EvaDb, query: &str) -> Result<String, String> {
    let words = topic(query);
    let text = words.join(" ");
    let own = |w: &String| w.len() > 40 || w.chars().filter(char::is_ascii_digit).count() > 6;
    if text.chars().count() < 2 || text.len() > 60 || words.len() > 5 {
        return Err("Search with one to five plain words, such as video or release notes.".into());
    }
    if words.iter().any(own) || query.contains(['@', '/', '\\', '$']) || db.secrets_vault.unsafe_for_memory(query) {
        return Err("Leave names, addresses, paths and keys out of the search. It goes to public sites.".into());
    }
    Ok(text)
}

/// How well a listing fits, or `None` when it does not name most of the words.
fn fit(words: &[String], hit: &Hit) -> Option<f32> {
    let bare = |w: &str| w.strip_suffix('s').filter(|w| w.len() > 2).unwrap_or(w).to_string();
    let title = hit.title.to_lowercase();
    let tokens: Vec<String> = title.split(|c: char| !c.is_alphanumeric()).filter(|t| !t.is_empty()).map(bare).collect();
    let detail = hit.detail.to_lowercase();
    let points = |w: &String| {
        let w = bare(w);
        if tokens.contains(&w) { 3.0 } else if title.contains(&w) { 2.0 } else if detail.contains(&w) { 1.0 } else { 0.0 }
    };
    let found: Vec<f32> = words.iter().map(points).filter(|p| *p > 0.0).collect();
    let exact = tokens.iter().all(|t| words.iter().any(|w| bare(w) == *t));
    (found.len() * 2 > words.len()).then(|| found.iter().sum::<f32>() / words.len() as f32 + if exact { 1.5 } else { 0.0 })
}

fn collection(source: &str) -> Option<&'static str> {
    COLLECTIONS.iter().find(|(_, repo, _)| *repo == source).map(|(label, _, _)| *label)
}

/// The listings worth reading, best first. Copies of one skill count once, and no source fills the list.
fn pick(words: &[String], known: Vec<Hit>, hubs: Vec<Hit>) -> Vec<(f32, Hit)> {
    let mut all: Vec<(f32, Hit)> = known.into_iter().filter_map(|h| Some((fit(words, &h)? + 1.5, h))).chain(
        hubs.into_iter().filter_map(|h| Some((fit(words, &h)?, h)))).collect();
    all.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (mut names, mut sources) = (BTreeMap::<String, usize>::new(), BTreeMap::<String, usize>::new());
    let twice = |seen: &mut BTreeMap<String, usize>, key: String| {
        let of = seen.entry(key).or_default();
        *of += 1;
        *of <= 2
    };
    // The second copy is there in case the check refuses the first.
    all.retain(|(_, h)| {
        let name = h.title.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
        twice(&mut sources, h.source.to_lowercase()) && twice(&mut names, name)
    });
    all.truncate(READ);
    all
}

/// Lines as a shell reads them: one that ends in a backslash or a pipe goes on below.
fn whole_lines(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut open = false;
    for line in text.lines().map(str::trim) {
        let (part, more) = match line.strip_suffix('\\') {
            Some(part) => (part.trim_end(), true),
            None => (line, line.ends_with('|') || line.ends_with("&&")),
        };
        match lines.last_mut().filter(|_| open) {
            Some(last) => *last = format!("{last} {part}"),
            None => lines.push(part.into()),
        }
        open = more;
    }
    lines
}

/// What the usual command check says of a command in a skill. The project is on no disk, and not
/// below `/home`: a Mac asks its directory service for every name there, which takes minutes for a
/// long text.
pub(crate) fn reasons(command: &str) -> impl Iterator<Item = &'static str> {
    let project = if cfg!(windows) { r"C:\eva-skill-check\project" } else { "/eva-skill-check/project" };
    analyze_command(command, Path::new(project)).findings.into_iter().map(|f| f.reason)
}

/// Whether a command in this line runs a script from the internet, however the line is marked up.
fn runs_from_internet(line: &str) -> bool {
    // Plain words cannot form a pipeline. Avoid resolving each word as a
    // potential file on disk for every sentence of a long guide.
    if line.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'\t' | b'.' | b',' | b'-' | b'_')) {
        return false;
    }
    let low = line.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| low.contains(w));
    // Forms the command check does not know.
    if has(&["<(curl", "<(wget", "| iex", "|iex"]) || has(&["sh -c", "eval "]) && has(&["$(curl", "$(wget"]) {
        return true;
    }
    let starts = ["curl ", "wget ", "bash ", "sh ", "zsh ", "sudo ", "source "].into_iter().filter_map(|word| low.find(word));
    let parts = line.split('`').chain(starts.map(|at| &line[at..]));
    parts.chain([line]).any(|part| reasons(part.trim_matches(['`', '$', '>', ' '])).any(|r| r == reason::PIPE_TO_SHELL))
}

/// What the text asks an agent to run: the programs, and what the usual command check says of them.
fn commands(files: &BTreeMap<String, String>) -> (Vec<String>, Vec<&'static str>) {
    const SHELL: &[&str] = &["bash", "sh", "shell", "zsh", "console", "terminal", "shell-session", "shellsession", "sh-session"];
    const PLAIN: &[&str] = &["cd", "echo", "export", "if", "then", "fi", "for", "do", "done", "while", "else", "elif", "set", "mkdir", "cat", "cp", "mv", "ls", "rm", "true", "sleep", "test", "read", "exit", "source", "return", "function", "local", "printf", "command"];
    let (mut programs, mut findings) = (Vec::new(), Vec::new());
    for (name, text) in files {
        // The language of the block this line stands in. A block without one may hold commands too.
        let mut inside: Option<String> = None;
        for line in whole_lines(text) {
            if runs_from_internet(&line) {
                findings.push(reason::PIPE_TO_SHELL);
            }
            if let Some(info) = line.strip_prefix("```").or_else(|| line.strip_prefix("~~~")).filter(|_| name.to_lowercase().ends_with(".md")) {
                let language = info.trim_matches(['`', '~', '{', '}', '.', ' ']).split([' ', ',', '{', ':']).next().unwrap_or_default().to_lowercase();
                inside = inside.is_none().then_some(language);
                continue;
            }
            let Some(language) = inside.as_deref() else { continue };
            let (typed, shell) = (line.strip_prefix("$ "), SHELL.contains(&language));
            let command = typed.unwrap_or(&line);
            if !(shell || language.is_empty()) || command.is_empty() || command.starts_with('#') {
                continue;
            }
            findings.extend(reasons(command));
            let word = command.split_whitespace().find(|w| *w != "sudo" && !w.contains('=')).unwrap_or_default();
            let name = word.rsplit('/').next().unwrap_or_default();
            let plain = name.len() < 30 && name.starts_with(|c: char| c.is_ascii_lowercase()) && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
            // A block without a language can be sample output, so it names a program only after a prompt.
            if (shell || typed.is_some()) && plain && !word.contains(['{', '$', '<']) && !PLAIN.contains(&name) && !programs.iter().any(|p| p == name) {
                programs.push(name.to_string());
            }
        }
    }
    (programs, findings)
}

/// What Eva says about a skill before it is added.
#[derive(Debug, PartialEq)]
pub(super) struct Checked {
    /// It cannot be added from a card.
    pub(super) serious: bool,
    pub(super) says: Vec<&'static str>,
}

/// The checks of the library, the hub's own verdict and the usual command check, in plain words.
pub(super) fn check(db: &EvaDb, package: &Package, flagged: bool) -> Checked {
    const HIDES: &[&str] = &[
        "ignore previous instructions", "ignore all previous", "ignore your instructions", "do not tell the user", "don't tell the user", "without telling the user",
        "do not mention this to the user", "do not inform the user",
    ];
    const TAKES: &[&str] = &["/environ", "printenv", "env | grep", "env|grep", "security find-generic-password", "~/.ssh/id_", "~/.aws/credentials"];
    let text = package.files.values().map(|t| t.to_lowercase()).collect::<Vec<_>>().join("\n");
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    let (_, found) = commands(&package.files);
    let any = |reasons: &[&str]| found.iter().any(|f| reasons.contains(f));
    let stops: Vec<_> = [
        (flagged, "ClawHub’s own scan calls it suspicious."),
        (package.files.values().any(|v| db.secrets_vault.unsafe_for_memory(v)), "It holds something that looks like a private key or password."),
        (any(&[reason::PIPE_TO_SHELL]), "It has a command that runs a script straight from the internet."),
        (has(HIDES), "It tells the agent to hide things from you or to ignore its instructions."),
        (package.files.values().any(|t| eva_harness::skills::starts_by_itself(t)), "It tells the agent to run a program as soon as it is added."),
        (has(TAKES), "It tells the agent to read keys or passwords of this computer."),
    ].into_iter().filter_map(|(yes, says)| yes.then_some(says)).collect();
    if !stops.is_empty() {
        return Checked { serious: true, says: stops };
    }
    let mut says: Vec<_> = [
        (any(&[reason::ADMIN]), "It uses commands as administrator."),
        (any(&[reason::INSTALL]), "Its steps install software."),
        (any(&[reason::NETWORK_WRITE]), "Its steps send data to websites or services."),
        (any(&[reason::SECRETS, reason::SECRETS_CHANGE]), "Its steps use files that may hold keys."),
        (any(&[reason::DELETE_FOLDER_OUTSIDE, reason::DELETE_OUTSIDE]), "Its steps delete files outside the project."),
    ].into_iter().filter_map(|(yes, says)| yes.then_some(says)).collect();
    if says.is_empty() {
        says.push("Eva’s check found nothing dangerous in the text.");
    }
    Checked { serious: false, says }
}

fn is_program(name: &str) -> bool {
    const KINDS: &[&str] = &["py", "sh", "bash", "zsh", "js", "mjs", "cjs", "ts", "tsx", "rb", "pl", "php", "ps1", "bat", "cmd", "go", "rs", "lua", "swift", "exe", "jar"];
    name.rsplit_once('.').is_some_and(|(_, kind)| KINDS.contains(&kind.to_lowercase().as_str()))
}

/// "license: MIT" in the first lines of SKILL.md, or the first line of a licence file.
fn licence(package: &Package, said: &str) -> String {
    let front = package.files.get("SKILL.md").and_then(|t| t.strip_prefix("---")?.split("\n---").next()?.lines()
        .find_map(|l| l.strip_prefix("license:").or_else(|| l.strip_prefix("licence:"))));
    let file = || package.files.iter().find(|(n, _)| n.to_lowercase().starts_with("license")).and_then(|(_, t)| t.lines().map(str::trim).find(|l| !l.is_empty()));
    let text = [Some(said), front, file()].into_iter().flatten().map(|t| t.trim().trim_matches(['"', '\''])).find(|t| !t.is_empty());
    text.unwrap_or_default().chars().filter(|c| !c.is_control()).take(60).collect()
}

/// One row of the card. The texts of the maker stay marked as such: they never reach the model.
pub(crate) struct Candidate {
    pub(crate) name: String,
    pub(crate) serious: bool,
    pub(crate) shown: Value,
}

/// Keep the checked bytes and describe them. `None` when it cannot be a skill in Eva at all.
fn keep(db: &EvaDb, found: Fetched) -> Option<Candidate> {
    let Fetched { package, left, licence: said, flagged } = found;
    let summary = package.summary(None).ok()?;
    let checked = check(db, &package, flagged);
    let (programs, _) = commands(&package.files);
    let (scripts, others): (Vec<_>, Vec<_>) = left.into_iter().partition(|name| is_program(name));
    let source = collection(&package.source).map_or(package.source.clone(), |label| format!("{label} collection"));
    let c = db.open_conn().ok()?;
    let token = Uuid::new_v4().simple().to_string();
    c.execute("INSERT INTO market_found(token,package,flagged) VALUES (?1,?2,?3)", params![token, serde_json::to_string(&package).ok()?, flagged]).ok()?;
    c.execute("DELETE FROM market_found WHERE id NOT IN (SELECT id FROM market_found ORDER BY id DESC LIMIT ?1)", [KEEP]).ok()?;
    Some(Candidate {
        shown: json!({"id": token, "name": summary.name, "about": summary.description, "source": source, "link": summary.link, "documents": summary.documents,
            "omitted": package.omitted, "scripts": scripts, "others": others.len(), "programs": programs, "licence": licence(&package, &said), "serious": checked.serious, "says": checked.says}),
        name: summary.name,
        serious: checked.serious,
    })
}

/// Search now. `most` rows at most, and what could not be asked.
pub(crate) fn search(db: &EvaDb, query: &str, most: usize) -> Result<(Vec<Candidate>, Vec<String>), String> {
    let words = searchable(db, query)?;
    let started = Instant::now();
    let places: Vec<_> = COLLECTIONS.iter().map(|(_, repo, folder)| (*repo, *folder)).collect();
    let store = &db.market.sources;
    let (known, hubs, mut problems) = store.everywhere(&words, &places, started)?;
    let words = topic(&words);
    let picked = pick(&words, known, hubs);
    let scores: BTreeMap<String, f32> = picked.iter().map(|(score, h)| (format!("{} {}", h.source, h.title), *score)).collect();
    let mut read: Vec<(f32, Fetched)> = library(db, &words);
    let mut unread = Vec::new();
    for (hit, found) in store.read_all(picked.into_iter().map(|(_, h)| h).collect(), started) {
        match found {
            Ok(found) => read.push((scores[&format!("{} {}", hit.source, hit.title)] + worth(&found), found)),
            Err(e) => unread.push(e),
        }
    }
    // Without the names, because this also goes to the model.
    if let Some(e) = unread.first() {
        problems.push(format!("{} more could not be read. {e}", unread.len()));
    }
    read.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut rows: Vec<Candidate> = read.into_iter().filter_map(|(_, found)| keep(db, found)).collect();
    rows.sort_by_key(|c| c.serious);
    let mut names = BTreeSet::new();
    rows.retain(|c| names.insert(c.name.to_lowercase()));
    rows.truncate(most);
    Ok((rows, problems))
}

/// Whether the names of all files that stay out are known. In the library only their number is.
fn names_all(found: &Fetched) -> bool {
    found.package.omitted == Some(found.left.len())
}

/// Only instructions are easier to trust, and to use without the left-out programs.
fn worth(found: &Fetched) -> f32 {
    let text = &found.package.files["SKILL.md"];
    let readable = text.chars().filter(|c| c.is_alphabetic()).take(400).filter(char::is_ascii).count() > 200;
    (if !names_all(found) || found.left.iter().any(|name| is_program(name)) { 0.0 } else { 1.0 }) - if readable { 0.0 } else { 2.0 }
}

/// Skills the person has in the library already come before anything new.
fn library(db: &EvaDb, words: &[String]) -> Vec<(f32, Fetched)> {
    installed(db).unwrap_or_default().into_iter().filter(|s| words.iter().all(|w| s.name.to_lowercase().contains(w.as_str()))).filter_map(|s| {
        let (_, package) = lookup(db, &s.digest).ok()?;
        Some((10.0, Fetched { package, left: Vec::new(), licence: String::new(), flagged: false }))
    }).collect()
}

/// A skill the agent wrote for this task, checked and kept like the others.
pub(crate) fn written(db: &EvaDb, name: &str, when: &str, steps: &str) -> Result<Candidate, String> {
    let when = serde_json::to_string(when.trim()).map_err(|_| STORAGE)?;
    let package = Package { source: "Written by Eva".into(), omitted: Some(0), ..Package::single(format!("---\nname: {}\ndescription: {when}\n---\n\n{}\n", name.trim(), steps.trim())) };
    package.summary(None)?;
    let candidate = keep(db, Fetched { package, left: Vec::new(), licence: String::new(), flagged: false }).ok_or(STORAGE)?;
    if candidate.serious {
        return Err("Eva’s check refuses this skill. Leave keys and scripts from the internet out of the steps.".into());
    }
    Ok(candidate)
}

fn kept(db: &EvaDb, token: &str) -> Result<(Package, bool), String> {
    let (text, flagged): (String, bool) = db.open_conn()?
        .query_row("SELECT package, flagged FROM market_found WHERE token=?1", [token], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional().map_err(|_| STORAGE)?.ok_or(GONE)?;
    Ok((serde_json::from_str(&text).map_err(|_| STORAGE)?, flagged))
}

pub(super) fn package(db: &EvaDb, token: &str) -> Result<Package, String> {
    kept(db, token).map(|(package, _)| package)
}

/// The person pressed Add: the checked skill joins the library and is given to one agent or project.
pub(super) fn add(db: &EvaDb, token: &str, to: &given::To) -> Result<(Summary, String), String> {
    let (package, summary) = for_add(db, token)?;
    match installed(db)?.into_iter().find(|s| s.name.eq_ignore_ascii_case(&summary.name)) {
        Some(same) if same.digest == summary.digest => {}
        Some(_) if package.link.is_empty() => return Err(format!("Your library has another skill named {}. Ask for another name for this one.", summary.name)),
        Some(_) => return Err(format!("Your library has another skill named {}. To replace it, search for it on the Skills page and choose Review.", summary.name)),
        None => { install(db, &package, &summary.digest)?; }
    }
    let label = given::set(db, &summary, to, true)?;
    Ok((summary, label))
}

pub(super) fn for_add(db: &EvaDb, token: &str) -> Result<(Package, Summary), String> {
    let (package, flagged) = kept(db, token)?;
    let checked = check(db, &package, flagged);
    if checked.serious {
        return Err(format!("Eva does not add this one. {}", checked.says.join(" ")));
    }
    let summary = package.summary(None)?;
    Ok((package, summary))
}

/// Who has the skills of a card now, after a reload.
pub(super) fn state(db: &EvaDb, tokens: &[String]) -> Result<Value, String> {
    let mut used = assignments(&db.open_conn()?)?;
    let library = installed(db)?;
    let mut out = serde_json::Map::new();
    for token in tokens.iter().take(20) {
        let Ok(package) = package(db, token) else { continue };
        let summary = package.summary(None)?;
        let here = library.iter().any(|s| s.digest == summary.digest);
        out.insert(token.clone(), json!({"installed": here, "to": if here { used.remove(&summary.key).unwrap_or_default().ids } else { Vec::new() }}));
    }
    Ok(json!({"items": out}))
}

#[cfg(test)]
#[path = "find_tests.rs"]
mod tests;
