//! Eva Market. Reading a catalog never starts a program or connects an account.
//! A download is an in-memory preview. Only the exact reviewed text can be
//! installed, and a separate agent selection is required before it is offered.
pub(crate) mod copy;
mod card;
pub(crate) mod find;
pub(crate) mod given;
mod remote;
#[cfg(test)]
mod tests;
mod versions;

pub(crate) use versions::{revisable, rewrite};

use crate::{agent_spaces, db::EvaDb, AppState};
use axum::{
    extract::{rejection::JsonRejection, ConnectInfo, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use eva_turns::SkillSource;
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

const STARTERS: &[(&str, &str)] = &[
    (
        "Projects",
        include_str!("../skills/project-orientation/SKILL.md"),
    ),
    (
        "Projects",
        include_str!("../skills/parallel-review/SKILL.md"),
    ),
    ("Models", include_str!("../skills/compare-models/SKILL.md")),
    (
        "Web & browser",
        include_str!("../skills/browser-check/SKILL.md"),
    ),
    (
        "Connections",
        include_str!("../skills/inbox-triage/SKILL.md"),
    ),
    ("Routines", include_str!("../skills/daily-brief/SKILL.md")),
    ("Projects", include_str!("../skills/handoff-notes/SKILL.md")),
    (
        "Connections",
        include_str!("../skills/connection-check/SKILL.md"),
    ),
    (
        "Web & browser",
        include_str!("../skills/research-brief/SKILL.md"),
    ),
    ("Projects", include_str!("../skills/work-planning/SKILL.md")),
    ("Routines", include_str!("../skills/memory-care/SKILL.md")),
    (
        "Projects",
        include_str!("../skills/session-supervision/SKILL.md"),
    ),
    ("Video", include_str!("../skills/video-work/SKILL.md")),
];
pub(crate) fn init(c: &rusqlite::Connection) -> Result<(), String> {
    versions::init(c)?;
    given::init(c)?;
    find::init(c)
}
const STORAGE: &str = "Could not read the skill library. Check the local database.";
const EXPIRED: &str = "This preview expired. Open the source and review it again.";
const MAX_TEXT: usize = 128 * 1024;
const MAX_LIBRARY: usize = 256;
const TTL: Duration = Duration::from_secs(900);

/// Only documents cross the boundary. Missing dependencies are disclosed
/// before review. No shell, hook, script, archive or filesystem install path.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Package {
    source: String,
    link: String,
    version: String,
    files: BTreeMap<String, String>,
    omitted: Option<usize>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Summary {
    name: String,
    key: String,
    description: String,
    category: String,
    source: String,
    link: String,
    version: String,
    documents: usize,
    omitted: Option<usize>,
    digest: String,
    builtin: bool,
}
impl Package {
    fn single(text: String) -> Self {
        Self {
            source: "Local file".into(),
            link: String::new(),
            version: String::new(),
            files: BTreeMap::from([("SKILL.md".into(), text)]),
            omitted: None,
        }
    }
    fn summary(&self, category: Option<&str>) -> Result<Summary, String> {
        let text = self
            .files
            .get("SKILL.md")
            .ok_or("Select a SKILL.md document.")?;
        if self.files.values().map(String::len).sum::<usize>() > MAX_TEXT
            || self.files.values().any(|t| {
                t.chars().any(|ch| {
                    ch.is_control() && !matches!(ch, '\t' | '\n' | '\r')
                        || matches!(ch,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                })
            })
        {
            return Err("Use plain text under 128 KB without hidden control characters.".into());
        }
        let (name, description) = eva_harness::skills::parse_skill_front_matter(text)
            .map_err(|_| "This file needs SKILL.md front matter with a name and a description.")?;
        if !remote::component(&name)
            || name.len() > 96
            || description.trim().is_empty()
            || description.len() > 4096
        {
            return Err("Use a short skill name with letters, digits, dots, underscores or dashes, and a description.".into());
        }
        let digest = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(self).map_err(|_| STORAGE)?)
        );
        let builtin = category.is_some();
        let key = if builtin {
            name.clone()
        } else {
            format!("library-{}-{name}", &digest[..20])
        };
        Ok(Summary {
            name,
            key,
            digest,
            builtin,
            description: description
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(360)
                .collect(),
            category: category.unwrap_or("Your library").into(),
            source: self.source.clone(),
            link: self.link.clone(),
            version: self.version.clone(),
            documents: self.files.len(),
            omitted: self.omitted,
        })
    }
    fn into_skill(self, summary: Summary) -> SkillSource {
        SkillSource::new(summary.key, summary.description, move |path| {
            let path = path
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .unwrap_or("SKILL.md")
                .trim_start_matches("./");
            self.files.get(path).cloned().ok_or_else(|| {
                "This document was not included. Use only the available instructions.".into()
            })
        })
    }
}
/// The rules above, for a skill that Eva writes herself.
pub(crate) fn shape(files: &BTreeMap<String, String>, name: &str) -> Result<(), String> {
    let package = Package { files: files.clone(), ..Package::single(String::new()) };
    if package.summary(None)?.name != name {
        return Err(format!("The first lines name another skill. Keep the name {name}."));
    }
    Ok(())
}
fn starters() -> &'static [(Summary, Package)] {
    static DATA: std::sync::OnceLock<Vec<(Summary, Package)>> = std::sync::OnceLock::new();
    DATA.get_or_init(|| {
        STARTERS
            .iter()
            .map(|(category, text)| {
                let package = Package {
                    source: "Eva".into(),
                    version: env!("CARGO_PKG_VERSION").into(),
                    omitted: Some(0),
                    ..Package::single(text.to_string())
                };
                (
                    package
                        .summary(Some(category))
                        .expect("checked starter skill"),
                    package,
                )
            })
            .collect()
    })
    .as_slice()
}

fn installed(db: &EvaDb) -> Result<Vec<Summary>, String> {
    let c = db.open_conn()?;
    let mut statement = c
        .prepare("SELECT summary FROM market_skills ORDER BY name")
        .map_err(|_| STORAGE)?;
    let mut rows = statement.query([]).map_err(|_| STORAGE)?;
    let mut result = Vec::new();
    while let Some(row) = rows.next().map_err(|_| STORAGE)? {
        result.push(
            serde_json::from_str(&row.get::<_, String>(0).map_err(|_| STORAGE)?)
                .map_err(|_| STORAGE)?,
        );
    }
    Ok(result)
}
fn lookup(db: &EvaDb, digest: &str) -> Result<(Summary, Package), String> {
    if let Some(pair) = starters().iter().find(|(s, _)| s.digest == digest) {
        return Ok(pair.clone());
    }
    let text: String = db
        .open_conn()?
        .query_row(
            "SELECT package FROM market_skills WHERE digest=?1",
            [digest],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| STORAGE)?
        .ok_or("That skill is no longer installed.")?;
    let package: Package = serde_json::from_str(&text).map_err(|_| STORAGE)?;
    let summary = package.summary(None)?;
    if summary.digest != digest {
        return Err(STORAGE.into());
    }
    Ok((summary, package))
}
fn install(db: &EvaDb, package: &Package, digest: &str) -> Result<Summary, String> {
    let summary = package.summary(None)?;
    if digest != summary.digest {
        return Err(EXPIRED.into());
    }
    let mut c = db.open_conn()?;
    let t = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| STORAGE)?;
    insert(&t, package, &summary)?;
    t.commit().map_err(|_| STORAGE)?;
    Ok(summary)
}

fn insert(t: &rusqlite::Transaction<'_>, package: &Package, summary: &Summary) -> Result<(), String> {
    if starters()
        .iter()
        .any(|(s, _)| s.name.eq_ignore_ascii_case(&summary.name))
    {
        return Err("Eva includes a starter skill with this name. Choose a different name.".into());
    }
    if t.query_row("SELECT COUNT(*) FROM market_skills", [], |row| {
        row.get::<_, usize>(0)
    })
    .map_err(|_| STORAGE)?
        >= MAX_LIBRARY
    {
        return Err("The library has 256 skills. Remove one before adding another.".into());
    }
    let changed = t
        .execute(
            "INSERT OR IGNORE INTO market_skills(digest,name,summary,package,installed_at) VALUES (?1,?2,?3,?4,date('now'))",
            params![
                summary.digest,
                summary.name,
                serde_json::to_string(summary).map_err(|_| STORAGE)?,
                serde_json::to_string(package).map_err(|_| STORAGE)?
            ],
        )
        .map_err(|_| STORAGE)?;
    if changed != 1 {
        return Err(
            "That name is already in your library. Review the existing copy before replacing it."
                .into(),
        );
    }
    Ok(())
}
/// Install a one-file skill and return the name that agents use for it.
#[cfg(test)]
pub(crate) fn install_for_test(db: &EvaDb, text: &str) -> String {
    let package = Package::single(text.into());
    let digest = package.summary(None).unwrap().digest;
    install(db, &package, &digest).unwrap().key
}
#[cfg(test)]
pub(crate) fn installed_for_test(db: &EvaDb) -> Vec<String> {
    installed(db).unwrap().into_iter().map(|s| s.key).collect()
}
// Read at most one row per agent plus one per installed skill. The market
// never needs a prompt, an answer, or the body of a private memory for this.
#[derive(Serialize, Default)]
struct Use {
    agents: Vec<String>,
    reads: u64,
    last: Option<String>,
    bytes: u64,
    /// Not opened for 60 days. Only a mark for the person.
    unused: bool,
    /// How turns ended that opened the version in use now.
    results: Results,
    #[serde(skip)]
    assignments: Vec<(String, i64)>,
    /// The same agents and projects as `agent:<id>` and `project:<id>`.
    #[serde(skip)]
    ids: Vec<String>,
}
#[derive(Serialize, Default)]
struct Results {
    done: u64,
    failed: u64,
    stopped: u64,
    corrected: u64,
}
impl Use {
    fn stamp(&self) -> Result<String, String> {
        let bytes = serde_json::to_vec(&self.assignments).map_err(|_| STORAGE)?;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }
}
fn assignments(c: &rusqlite::Connection) -> Result<BTreeMap<String, Use>, String> {
    let mut usage = BTreeMap::<String, Use>::new();
    let mut q = c
        .prepare(
            "SELECT a.dot_id, coalesce(d.name,a.dot_id),a.revision,a.options,a.archived
       FROM agent_settings a LEFT JOIN dots d ON d.id=a.dot_id ORDER BY a.dot_id",
        )
        .map_err(|_| STORAGE)?;
    let mut rows = q.query([]).map_err(|_| STORAGE)?;
    while let Some(row) = rows.next().map_err(|_| STORAGE)? {
        let text: String = row.get(3).map_err(|_| STORAGE)?;
        let p: agent_spaces::Options = serde_json::from_str(&text).map_err(|_| STORAGE)?;
        if let Some(tools) = p.tools {
            for key in tools
                .skills
                .into_iter()
                .filter(|k| k.starts_with("library-"))
            {
                let entry = usage.entry(key).or_default();
                let mut name: String = row.get(1).map_err(|_| STORAGE)?;
                if row.get::<_, bool>(4).map_err(|_| STORAGE)? {
                    name.push_str(" (archived)");
                }
                entry.agents.push(name);
                let id: String = row.get(0).map_err(|_| STORAGE)?;
                entry.ids.push(format!("agent:{id}"));
                entry.assignments.push((id, row.get(2).map_err(|_| STORAGE)?));
            }
        }
    }
    for (key, kind, id, name) in given::all(c)? {
        let entry = usage.entry(key).or_default();
        let id = format!("{kind}:{id}");
        if !entry.ids.contains(&id) {
            entry.agents.push(if kind == "project" { format!("project {name}") } else { name });
            entry.ids.push(id);
        }
    }
    Ok(usage)
}
fn library_health(db: &EvaDb) -> Result<Value, String> {
    let mut c = db.open_conn()?;
    let t = c.transaction().map_err(|_| STORAGE)?;
    let mut usage = assignments(&t)?;
    // Reads count for every version of a skill. The name follows "library-" and 20 digits.
    let mut q=t.prepare("SELECT substr(skill,30),SUM(replies),MAX(day) FROM agent_usage
        WHERE day>=date('now','-89 days') AND day<=date('now') AND skill GLOB 'library-*' GROUP BY 1")
        .map_err(|_|STORAGE)?;
    let reads = q
        .query_map([], |r| Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?))))
        .and_then(Iterator::collect::<Result<BTreeMap<String, (u64, Option<String>)>, _>>)
        .map_err(|_| STORAGE)?;
    let mut q = t.prepare("SELECT skill,SUM(done),SUM(failed),SUM(stopped),SUM(corrected) FROM skill_results
        WHERE day>=date('now','-89 days') AND skill GLOB 'library-*' GROUP BY skill").map_err(|_| STORAGE)?;
    let mut rows = q.query([]).map_err(|_| STORAGE)?;
    while let Some(row) = rows.next().map_err(|_| STORAGE)? {
        let count = |i| row.get(i).map_err(|_| STORAGE);
        usage.entry(row.get(0).map_err(|_| STORAGE)?).or_default().results =
            Results { done: count(1)?, failed: count(2)?, stopped: count(3)?, corrected: count(4)? };
    }
    let mut q = t
        .prepare("SELECT summary, length(CAST(package AS BLOB)), installed_at FROM market_skills ORDER BY name")
        .map_err(|_| STORAGE)?;
    let mut rows = q.query([]).map_err(|_| STORAGE)?;
    let mut items = Vec::new();
    while let Some(row) = rows.next().map_err(|_| STORAGE)? {
        let s: Summary = serde_json::from_str(&row.get::<_, String>(0).map_err(|_| STORAGE)?)
            .map_err(|_| STORAGE)?;
        let mut u = usage.remove(&s.key).unwrap_or_default();
        u.bytes = row.get(1).map_err(|_| STORAGE)?;
        if let Some((count, last)) = reads.get(&s.name) {
            (u.reads, u.last) = (*count, last.clone());
        }
        u.unused = versions::unused(&row.get::<_, String>(2).map_err(|_| STORAGE)?, u.last.as_deref());
        items.push(json!({"name":s.name,"digest":s.digest,"usage":u}));
    }
    Ok(json!({"items":items,"capacity":MAX_LIBRARY}))
}

/// Give every agent that uses `key` the skill `to` instead, or take it away. The turn of `asking`
/// runs while its person answers, so it does not count as busy.
fn reassign(t: &rusqlite::Transaction, key: &str, stamp: &str, to: Option<&str>, asking: Option<&str>) -> Result<(), String> {
    let selected = assignments(t)?.remove(key).unwrap_or_default();
    if selected.stamp()? != stamp {
        return Err(
            "The assigned agents changed. Close this panel and check the skill again.".into(),
        );
    }
    for (id, _) in selected.assignments {
        let Some(mut prefs) = agent_spaces::read(t, &id)? else {
            continue;
        };
        let Some(scope) = &mut prefs.options.tools else {
            continue;
        };
        if !scope.skills.iter().any(|name| name == key) {
            continue;
        }
        if asking != Some(id.as_str()) && t.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE dot_id=?1 AND turn_outcome='running')",
            [&id],
            |r| r.get::<_, bool>(0),
        )
        .map_err(|_| STORAGE)?
        {
            return Err("An agent using this skill is busy. Wait for it to finish or stop its message first.".into());
        }
        match to {
            Some(new) => scope.skills.iter_mut().filter(|name| *name == key).for_each(|name| *name = new.to_owned()),
            None => scope.skills.retain(|name| name != key),
        }
        agent_spaces::saved::change(t, &id, &prefs.options)?;
    }
    Ok(())
}

fn remove(db: &EvaDb, digest: &str, stamp: &str) -> Result<(), String> {
    let mut c = db.open_conn()?;
    let t = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| STORAGE)?;
    let row: String = t
        .query_row(
            "SELECT summary FROM market_skills WHERE digest=?1",
            [digest],
            |r| r.get(0),
        )
        .optional()
        .map_err(|_| STORAGE)?
        .ok_or("This skill was removed or changed. Reload the library.")?;
    let s: Summary = serde_json::from_str(&row).map_err(|_| STORAGE)?;
    reassign(&t, &s.key, stamp, None, None)?;
    versions::forget(&t, &s.name)?;
    given::forget(&t, &s.name)?;
    t.execute("DELETE FROM market_skills WHERE digest=?1", [digest])
        .map_err(|_| STORAGE)?;
    t.commit().map_err(|_| STORAGE.into())
}

/// A configured skill or kit always takes precedence. An imported file may
/// only be read by agents with its specific digest in their saved selection.
/// The picker can enumerate available choices without loading their contents.
/// A skill given to the agent or to `project` comes along, unless this chat has its own selection.
#[allow(clippy::too_many_arguments)]
pub(crate) fn available_skills(
    cfg: &crate::config::EvaConfig,
    db: &EvaDb,
    id: &str,
    cap: crate::policy::CapabilityLevel,
    folder: &std::path::Path,
    limit: Option<&[String]>,
    prefs: Option<&agent_spaces::Preferences>,
    project: Option<&str>,
    manage: bool,
) -> Vec<SkillSource> {
    let mut list = crate::harness_chat::sources::chat_skills(cfg, id, cap, folder, limit);
    let include = |key: &String| limit.is_none_or(|names| names.contains(key));
    if cfg.agents.get(id).is_none_or(|a| a.kits.is_none()) {
        for (s, p) in starters() {
            if include(&s.key) && !list.iter().any(|e| e.name == s.key) {
                list.push(p.clone().into_skill(s.clone()));
            }
        }
    }
    let approved = prefs
        .and_then(|p| p.options.tools.as_ref())
        .map(|s| &s.skills);
    let given = given::names(db, approved.is_none().then_some(id), project);
    let narrowed = limit.is_some() && limit != approved.map(Vec::as_slice);
    if manage || !given.is_empty() || approved.is_some_and(|ids| ids.iter().any(|id| id.starts_with("library-"))) {
        for s in installed(db).unwrap_or_default() {
            let chosen = (manage || approved.is_some_and(|keys| keys.contains(&s.key))) && include(&s.key);
            let given = given.contains(&s.name.to_lowercase()) && (!narrowed || include(&s.key));
            if !(chosen || given) || list.iter().any(|e| e.name == s.key) {
                continue;
            }
            let db = db.clone();
            list.push(SkillSource::new(
                s.key.clone(),
                format!("{} • {} (reviewed documents only)", s.name, s.description),
                move |path| {
                    let (summary, package) = lookup(&db, &s.digest)?;
                    if summary.key != s.key {
                        return Err(STORAGE.into());
                    }
                    (package.into_skill(summary).read)(path)
                },
            ));
        }
    }
    list
}

#[derive(Default, Clone)]
pub(crate) struct Market {
    reviews: Arc<Mutex<VecDeque<(Instant, String, Package)>>>,
    pub(crate) sources: remote::Store,
}
impl Market {
    fn preview(&self, db: &EvaDb, package: Package) -> Result<Value, String> {
        if package
            .files
            .values()
            .any(|v| db.secrets_vault.unsafe_for_memory(v))
        {
            return Err(
                "The file may contain private credentials. Remove them before importing.".into(),
            );
        }
        if package.files.values().any(|text| eva_harness::skills::starts_by_itself(text)) {
            return Err(remote::STARTS.into());
        }
        let summary = package.summary(None)?;
        let token = Uuid::new_v4().simple().to_string();
        let mut reviews = self.reviews.lock().map_err(|_| STORAGE)?;
        reviews.retain(|(t, _, _)| t.elapsed() < TTL);
        while reviews.len() >= 16 {
            reviews.pop_front();
        }
        let response = json!({"summary":summary,"token":token,"files":package.files,
            "installed":versions::installed_copy(db, &summary.name)?});
        reviews.push_back((Instant::now(), token, package));
        Ok(response)
    }
    fn claim(&self, token: &str) -> Result<Package, String> {
        let mut reviews = self.reviews.lock().map_err(|_| STORAGE)?;
        let pos = reviews
            .iter()
            .position(|(t, key, _)| t.elapsed() < TTL && key == token)
            .ok_or(EXPIRED)?;
        Ok(reviews.remove(pos).ok_or(EXPIRED)?.2)
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Action {
    Browse {
        repo: String,
        #[serde(default)]
        folder: String,
    },
    Search {
        hub: remote::Hub,
        query: String,
    },
    Review {
        item: String,
    },
    Paste {
        body: String,
    },
    Inspect {
        digest: String,
    },
    Install {
        token: String,
        digest: String,
        acknowledged: bool,
    },
    /// Preview the installed skill with a changed SKILL.md.
    Edit {
        digest: String,
        body: String,
    },
    /// Put the reviewed `token` in place of the installed `digest`.
    Replace {
        token: String,
        digest: String,
        stamp: String,
        acknowledged: bool,
    },
    Restore {
        digest: String,
        stamp: String,
        version: i64,
    },
    Health {},
    Remove {
        digest: String,
        stamp: String,
    },
    /// Search the known collections and both hubs, and check the best results.
    Find {
        query: String,
    },
    /// Preview one result of a search as it was checked.
    Found {
        id: String,
    },
    /// Install a checked result and give it to one agent or project.
    Add {
        id: String,
        to: given::To,
    },
    /// Take it back from one agent or project. It stays in the library.
    Take {
        id: String,
        to: given::To,
    },
    /// Who has the results of a card now.
    Holders {
        ids: Vec<String>,
    },
}

fn catalog(db: &EvaDb) -> Result<Value, String> {
    let mut items = starters()
        .iter()
        .map(|(s, _)| s.clone())
        .collect::<Vec<_>>();
    items.extend(installed(db)?);
    let mut given = BTreeMap::<String, Vec<String>>::new();
    for (key, kind, id, _) in given::all(&db.open_conn()?)? {
        if kind == "agent" {
            given.entry(id).or_default().push(key);
        }
    }
    let kits=eva_kits::list_kits().into_iter()
        .map(|kit|json!({"id":kit.id,"name":kit.label,"description":kit.summary,"version":kit.version,
          "skills":kit.skills.iter().map(|s|json!({"name":s.name,"description":s.description})).collect::<Vec<_>>() }))
        .collect::<Vec<_>>();
    Ok(json!({"skills":items,"kits":kits,"given":given}))
}

fn run(db: &EvaDb, action: Action, actor: &str) -> Result<Value, String> {
    let m = &db.market;
    match action {
        Action::Browse { repo, folder } => {
            if db.secrets_vault.unsafe_for_memory(&repo)
                || db.secrets_vault.unsafe_for_memory(&folder)
            {
                return Err("Use a public repository and folder.".into());
            }
            m.sources.browse(&repo, &folder)
        }
        Action::Search { hub, query } => {
            if db.secrets_vault.unsafe_for_memory(&query) {
                return Err("Remove private information from the search.".into());
            }
            m.sources.search(hub, &query)
        }
        Action::Review { item } => m.preview(db, m.sources.fetch(&item)?),
        Action::Paste { body } => m.preview(db, Package::single(body)),
        Action::Inspect { digest } => {
            let (summary, package) = lookup(db, &digest)?;
            if summary.builtin {
                return Ok(json!({"summary":summary,"files":package.files}));
            }
            let c = db.open_conn()?;
            let selected = assignments(&c)?
                .remove(&summary.key)
                .unwrap_or_default();
            Ok(
                json!({"summary":summary,"files":package.files,"agents":selected.agents,"stamp":selected.stamp()?,
                    "versions":versions::history(&c, &summary.name)?}),
            )
        }
        Action::Install {
            token,
            digest,
            acknowledged,
        } => {
            if !acknowledged {
                return Err("Review the documents before you install.".into());
            }
            let summary = install(db, &m.claim(&token)?, &digest)?;
            db.append_audit(actor, "install_skill", &format!("digest={digest}"));
            Ok(json!({"ok":true,"summary":summary}))
        }
        Action::Edit { digest, body } => m.preview(db, versions::edited(db, &digest, body)?),
        Action::Replace { token, digest, stamp, acknowledged } => {
            if !acknowledged {
                return Err("Review the documents before you install.".into());
            }
            let (summary, undo) = versions::replace(db, &digest, &stamp, &m.claim(&token)?)?;
            db.append_audit(actor, "replace_skill", &format!("digest={digest} new={}", summary.digest));
            Ok(json!({"ok":true,"summary":summary,"undo":undo}))
        }
        Action::Restore { digest, stamp, version } => {
            let (summary, undo) = versions::restore(db, &digest, &stamp, version)?;
            db.append_audit(actor, "restore_skill", &format!("digest={digest} new={}", summary.digest));
            Ok(json!({"ok":true,"summary":summary,"undo":undo}))
        }
        Action::Health {} => library_health(db),
        Action::Find { query } => {
            let (rows, problems) = find::search(db, &query, 6)?;
            Ok(json!({"items":rows.into_iter().map(|c| c.shown).collect::<Vec<_>>(),"problems":problems}))
        }
        Action::Found { id } => m.preview(db, find::package(db, &id)?),
        Action::Add { id, to } => {
            let (summary, label) = find::add(db, &id, &to)?;
            db.append_audit(actor, "add_skill", &format!("digest={} to={label}", summary.digest));
            Ok(json!({"ok":true,"summary":summary,"label":label}))
        }
        Action::Take { id, to } => {
            let summary = find::package(db, &id)?.summary(None)?;
            let label = given::set(db, &summary, &to, false)?;
            db.append_audit(actor, "take_skill", &format!("digest={} from={label}", summary.digest));
            Ok(json!({"ok":true,"label":label}))
        }
        Action::Holders { ids } => find::state(db, &ids),
        Action::Remove { digest, stamp } => {
            remove(db, &digest, &stamp)?;
            db.append_audit(actor, "remove_skill", &format!("digest={digest}"));
            Ok(json!({"ok":true}))
        }
    }
}
async fn result(task: impl FnOnce() -> Result<Value, String> + Send + 'static) -> Response {
    match tokio::task::spawn_blocking(task).await {
        Ok(Ok(response)) => Json(response).into_response(),
        Ok(Err(message)) => {
            (StatusCode::BAD_REQUEST, Json(json!({"error":message}))).into_response()
        }
        _ => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":STORAGE})),
        )
            .into_response(),
    }
}
pub(super) async fn list(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = crate::check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    result(move || catalog(&st.db)).await
}
pub(super) async fn act(
    State(st): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    action: Result<Json<Action>, JsonRejection>,
) -> Response {
    let actor = match crate::check_cf_access(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e.into_response(),
    };
    if !agent_spaces::same_desktop(peer.clone(), &headers) {
        let mut values = headers.get_all("x-eva-skill-card").iter();
        let message = values.next().and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<i64>().ok());
        if let (Some(message), Ok(Json(action))) = (message.filter(|n| *n > 0), action) {
            if values.next().is_none() && card::supported(&action)
                && crate::work_access::chat_owner(&st, peer, &headers, true).await
            {
                return result(move || card::run(&st.db, message, action, &actor)).await;
            }
        }
        return (StatusCode::FORBIDDEN,Json(json!({"code":"skill_access","error":"Use the skill card in a verified owner chat. Open Eva on the computer running it for other library changes."}))).into_response();
    }
    let Ok(Json(action)) = action else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"Check the skill details."})),
        )
            .into_response();
    };
    result(move || run(&st.db, action, &actor)).await
}
