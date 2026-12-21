//! Eva Market. Reading a catalog never starts a program or connects an account.
//! A download is an in-memory preview. Only the exact reviewed text can be
//! installed, and a separate agent selection is required before it is offered.
mod remote;
#[cfg(test)]
mod tests;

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
];
const STORAGE: &str = "Could not read the skill library. Check the local database.";
const EXPIRED: &str = "This preview expired. Open the source and review it again.";
const MAX_TEXT: usize = 128 * 1024;
const MAX_LIBRARY: usize = 256;
const TTL: Duration = Duration::from_secs(900);

/// Only documents cross the boundary. Missing dependencies are disclosed
/// before review. No shell, hook, script, archive or filesystem install path.
#[derive(Clone, Serialize, Deserialize)]
struct Package {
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
    if starters()
        .iter()
        .any(|(s, _)| s.name.eq_ignore_ascii_case(&summary.name))
    {
        return Err("Eva includes a starter skill with this name. Choose a different name.".into());
    }
    let mut c = db.open_conn()?;
    let t = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| STORAGE)?;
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
            "INSERT OR IGNORE INTO market_skills(digest,name,summary,package) VALUES (?1,?2,?3,?4)",
            params![
                digest,
                summary.name,
                serde_json::to_string(&summary).map_err(|_| STORAGE)?,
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
    t.commit().map_err(|_| STORAGE)?;
    Ok(summary)
}
// Read at most one row per agent plus one per installed skill. The market
// never needs a prompt, an answer, or the body of a private memory for this.
#[derive(Serialize, Default)]
struct Use {
    agents: Vec<String>,
    reads: u64,
    last: Option<String>,
    bytes: u64,
    #[serde(skip)]
    assignments: Vec<(String, i64)>,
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
                entry.assignments.push((
                    row.get(0).map_err(|_| STORAGE)?,
                    row.get(2).map_err(|_| STORAGE)?,
                ));
            }
        }
    }
    Ok(usage)
}
fn library_health(db: &EvaDb) -> Result<Value, String> {
    let mut c = db.open_conn()?;
    let t = c.transaction().map_err(|_| STORAGE)?;
    let mut usage = assignments(&t)?;
    let mut q=t.prepare("SELECT skill,SUM(replies),MAX(day) FROM agent_usage
        WHERE day>=date('now','-89 days') AND day<=date('now') AND skill GLOB 'library-*' GROUP BY skill")
        .map_err(|_|STORAGE)?;
    let mut rows = q.query([]).map_err(|_| STORAGE)?;
    while let Some(row) = rows.next().map_err(|_| STORAGE)? {
        let u = usage.entry(row.get(0).map_err(|_| STORAGE)?).or_default();
        u.reads = row.get(1).map_err(|_| STORAGE)?;
        u.last = row.get(2).map_err(|_| STORAGE)?;
    }
    let mut q = t
        .prepare("SELECT summary, length(CAST(package AS BLOB)) FROM market_skills ORDER BY name")
        .map_err(|_| STORAGE)?;
    let mut rows = q.query([]).map_err(|_| STORAGE)?;
    let mut items = Vec::new();
    while let Some(row) = rows.next().map_err(|_| STORAGE)? {
        let s: Summary = serde_json::from_str(&row.get::<_, String>(0).map_err(|_| STORAGE)?)
            .map_err(|_| STORAGE)?;
        let mut u = usage.remove(&s.key).unwrap_or_default();
        u.bytes = row.get(1).map_err(|_| STORAGE)?;
        items.push(json!({"name":s.name,"digest":s.digest,"usage":u}));
    }
    Ok(json!({"items":items,"capacity":MAX_LIBRARY}))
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
    let selected = assignments(&t)?.remove(&s.key).unwrap_or_default();
    if selected.stamp()? != stamp {
        return Err(
            "The assigned agents changed. Close this panel and check the skill again.".into(),
        );
    }
    for (id, _) in selected.assignments {
        let Some(mut prefs) = agent_spaces::read(&t, &id)? else {
            continue;
        };
        let Some(scope) = &mut prefs.options.tools else {
            continue;
        };
        if !scope.skills.contains(&s.key) {
            continue;
        }
        if t.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE dot_id=?1 AND turn_outcome='running')",
            [&id],
            |r| r.get::<_, bool>(0),
        )
        .map_err(|_| STORAGE)?
        {
            return Err("An agent using this skill is busy. Wait for it to finish or stop its message first.".into());
        }
        scope.skills.retain(|name| name != &s.key);
        t.execute(
            "UPDATE agent_settings SET options=?1,revision=revision+1 WHERE dot_id=?2",
            params![
                serde_json::to_string(&prefs.options).map_err(|_| STORAGE)?,
                id
            ],
        )
        .map_err(|_| STORAGE)?;
    }
    t.execute("DELETE FROM market_skills WHERE digest=?1", [digest])
        .map_err(|_| STORAGE)?;
    t.commit().map_err(|_| STORAGE.into())
}

/// A configured skill or kit always takes precedence. An imported file may
/// only be read by agents with its specific digest in their saved selection.
/// The picker can enumerate available choices without loading their contents.
pub(crate) fn available_skills(
    cfg: &crate::config::EvaConfig,
    db: &EvaDb,
    id: &str,
    cap: crate::policy::CapabilityLevel,
    folder: &std::path::Path,
    limit: Option<&[String]>,
    prefs: Option<&agent_spaces::Preferences>,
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
    if manage || approved.is_some_and(|ids| ids.iter().any(|id| id.starts_with("library-"))) {
        for s in installed(db).unwrap_or_default() {
            if (!manage && !approved.is_some_and(|keys| keys.contains(&s.key)))
                || !include(&s.key)
                || list.iter().any(|e| e.name == s.key)
            {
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
        let summary = package.summary(None)?;
        let token = Uuid::new_v4().simple().to_string();
        let mut reviews = self.reviews.lock().map_err(|_| STORAGE)?;
        reviews.retain(|(t, _, _)| t.elapsed() < TTL);
        while reviews.len() >= 16 {
            reviews.pop_front();
        }
        let response = json!({"summary":summary,"token":token,"files":package.files});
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
    Health {},
    Remove {
        digest: String,
        stamp: String,
    },
}

fn catalog(db: &EvaDb) -> Result<Value, String> {
    let mut items = starters()
        .iter()
        .map(|(s, _)| s.clone())
        .collect::<Vec<_>>();
    items.extend(installed(db)?);
    let kits=eva_kits::list_kits().into_iter()
        .map(|kit|json!({"id":kit.id,"name":kit.label,"description":kit.summary,"version":kit.version,
          "skills":kit.skills.iter().map(|s|json!({"name":s.name,"description":s.description})).collect::<Vec<_>>() }))
        .collect::<Vec<_>>();
    Ok(json!({"skills":items,"kits":kits}))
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
            let selected = assignments(&db.open_conn()?)?
                .remove(&summary.key)
                .unwrap_or_default();
            Ok(
                json!({"summary":summary,"files":package.files,"agents":selected.agents,"stamp":selected.stamp()?}),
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
        Action::Health {} => library_health(db),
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
    if !agent_spaces::same_desktop(peer, &headers) {
        return (StatusCode::FORBIDDEN,Json(json!({"error":"Open Eva on the computer running it to browse or change the library."}))).into_response();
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
