//! Replace an installed skill with a reviewed version of the same name. The
//! agents that use it keep it, and the last five versions can be put back.
use super::*;
use rusqlite::{Connection, Transaction};

const KEEP: usize = 5;
const UNUSED_DAYS: i64 = 60;
const GONE: &str = "This skill was removed or changed. Reload the library.";

pub(crate) fn init(c: &Connection) -> Result<(), String> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS market_skill_versions(
            id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL COLLATE NOCASE,
            package TEXT NOT NULL, replaced_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS market_skill_versions_by_name ON market_skill_versions(name,id DESC);",
    ).map_err(|_| STORAGE)?;
    // Older databases did not record a date. Count from today, not from never.
    crate::memory::add_column(c, "market_skills", "installed_at", "TEXT NOT NULL DEFAULT ''")?;
    c.execute("UPDATE market_skills SET installed_at=date('now') WHERE installed_at=''", []).map_err(|_| STORAGE)?;
    Ok(())
}

/// The installed copy with this name, to compare a preview with.
pub(super) fn installed_copy(db: &EvaDb, name: &str) -> Result<Option<Value>, String> {
    let c = db.open_conn()?;
    let digest: Option<String> = c
        .query_row("SELECT digest FROM market_skills WHERE name=?1", [name], |r| r.get(0))
        .optional()
        .map_err(|_| STORAGE)?;
    let Some(digest) = digest else { return Ok(None) };
    let (summary, package) = lookup(db, &digest)?;
    let used = assignments(&c)?.remove(&summary.key).unwrap_or_default();
    Ok(Some(json!({"digest":digest,"stamp":used.stamp()?,"agents":used.agents,"files":package.files})))
}

/// The installed package with a new SKILL.md. Its other documents stay.
pub(super) fn edited(db: &EvaDb, digest: &str, body: String) -> Result<Package, String> {
    let (summary, mut package) = lookup(db, digest).map_err(|_| GONE)?;
    if summary.builtin {
        return Err("Eva's starter skills cannot be changed. Make your own copy with a new name.".into());
    }
    if package.files.get("SKILL.md") == Some(&body) {
        return Err("Nothing changed in this skill.".into());
    }
    package.files.insert("SKILL.md".into(), body);
    if !package.source.ends_with("(edited)") {
        package.source.push_str(" (edited)");
    }
    if !package.summary(None)?.name.eq_ignore_ascii_case(&summary.name) {
        return Err("Keep the same name in the first lines. To use a new name, create a new skill.".into());
    }
    Ok(package)
}

/// Swap in `package` for every agent that uses the skill now. Returns the id
/// of the saved earlier version, which undoes this.
pub(super) fn replace(db: &EvaDb, digest: &str, stamp: &str, package: &Package) -> Result<(Summary, i64), String> {
    let mut c = db.open_conn()?;
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_| STORAGE)?;
    let done = replace_on(&t, digest, stamp, package, None)?;
    t.commit().map_err(|_| STORAGE)?;
    Ok(done)
}

/// Put a new SKILL.md in place of the one of `key`. The person said yes to it in a turn of `agent`.
pub(crate) fn rewrite(db: &EvaDb, key: &str, text: &str, agent: &str) -> Result<(), String> {
    let digest = installed(db)?.into_iter().find(|s| s.key == key).ok_or(GONE)?.digest;
    let package = edited(db, &digest, text.to_owned())?;
    let mut c = db.open_conn()?;
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_| STORAGE)?;
    let stamp = assignments(&t)?.remove(key).unwrap_or_default().stamp()?;
    replace_on(&t, &digest, &stamp, &package, Some(agent))?;
    t.commit().map_err(|_| STORAGE.into())
}

fn replace_on(t: &Transaction, digest: &str, stamp: &str, package: &Package, asking: Option<&str>) -> Result<(Summary, i64), String> {
    let new = package.summary(None)?;
    let (summary, old): (String, String) = t
        .query_row("SELECT summary,package FROM market_skills WHERE digest=?1", [digest], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .map_err(|_| STORAGE)?
        .ok_or(GONE)?;
    let summary: Summary = serde_json::from_str(&summary).map_err(|_| STORAGE)?;
    if !summary.name.eq_ignore_ascii_case(&new.name) {
        return Err("A new version needs the same skill name.".into());
    }
    if summary.digest == new.digest {
        return Err("This version is already installed.".into());
    }
    reassign(t, &summary.key, stamp, Some(&new.key), asking)?;
    t.execute(
        "INSERT INTO market_skill_versions(name,package,replaced_at) VALUES (?1,?2,?3)",
        params![summary.name, old, chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)],
    ).map_err(|_| STORAGE)?;
    let saved = t.last_insert_rowid();
    t.execute(
        "DELETE FROM market_skill_versions WHERE name=?1 AND id NOT IN
            (SELECT id FROM market_skill_versions WHERE name=?1 ORDER BY id DESC LIMIT ?2)",
        params![summary.name, KEEP],
    ).map_err(|_| STORAGE)?;
    t.execute(
        "UPDATE market_skills SET digest=?2,name=?3,summary=?4,package=?5,installed_at=date('now') WHERE digest=?1",
        params![
            digest,
            new.digest,
            new.name,
            serde_json::to_string(&new).map_err(|_| STORAGE)?,
            serde_json::to_string(package).map_err(|_| STORAGE)?
        ],
    ).map_err(|_| STORAGE)?;
    Ok((new, saved))
}

/// Put an earlier version back. The version in use now joins the history.
pub(super) fn restore(db: &EvaDb, digest: &str, stamp: &str, version: i64) -> Result<(Summary, i64), String> {
    let mut c = db.open_conn()?;
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_| STORAGE)?;
    let text: String = t
        .query_row(
            "SELECT v.package FROM market_skill_versions v JOIN market_skills s ON s.name=v.name WHERE v.id=?1 AND s.digest=?2",
            params![version, digest],
            |r| r.get(0),
        )
        .optional()
        .map_err(|_| STORAGE)?
        .ok_or("That version is no longer saved. Reload the library.")?;
    let package: Package = serde_json::from_str(&text).map_err(|_| STORAGE)?;
    t.execute("DELETE FROM market_skill_versions WHERE id=?1", [version]).map_err(|_| STORAGE)?;
    let done = replace_on(&t, digest, stamp, &package, None)?;
    t.commit().map_err(|_| STORAGE)?;
    Ok(done)
}

/// Earlier versions, newest first.
pub(super) fn history(c: &Connection, name: &str) -> Result<Vec<Value>, String> {
    let mut q = c
        .prepare("SELECT id,package,replaced_at FROM market_skill_versions WHERE name=?1 ORDER BY id DESC")
        .map_err(|_| STORAGE)?;
    let rows = q
        .query_map([name], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))
        .map_err(|_| STORAGE)?;
    rows.map(|row| {
        let (id, text, replaced_at) = row.map_err(|_| STORAGE)?;
        let package: Package = serde_json::from_str(&text).map_err(|_| STORAGE)?;
        Ok(json!({"id":id,"replaced_at":replaced_at,"source":package.source,"files":package.files}))
    }).collect()
}

pub(super) fn forget(t: &Connection, name: &str) -> Result<(), String> {
    t.execute("DELETE FROM market_skill_versions WHERE name=?1", [name]).map(|_| ()).map_err(|_| STORAGE.into())
}

/// Installed at least 60 days ago and not opened since. Only a mark. Eva never
/// removes a skill by itself.
pub(super) fn unused(installed_at: &str, last_read: Option<&str>) -> bool {
    let limit = chrono::Utc::now().date_naive() - chrono::Duration::days(UNUSED_DAYS);
    let before = |day: &str| day.parse::<chrono::NaiveDate>().is_ok_and(|d| d <= limit);
    before(installed_at) && last_read.is_none_or(before)
}

/// A skill that a look back may improve, with its whole text.
pub(crate) struct Revisable {
    pub(crate) name: String,
    pub(crate) digest: String,
    pub(crate) text: String,
}

impl Revisable {
    /// Same name, still a valid skill, and really different.
    pub(crate) fn accepts(&self, text: &str) -> bool {
        text.trim() != self.text.trim()
            && Package::single(text.to_owned()).summary(None).is_ok_and(|s| s.name.eq_ignore_ascii_case(&self.name))
    }
}

/// `key` names an installed skill whose SKILL.md is short enough to revise.
pub(crate) fn revisable(db: &EvaDb, key: &str, longest: usize) -> Option<Revisable> {
    let summary = installed(db).ok()?.into_iter().find(|s| s.key == key)?;
    let (_, mut package) = lookup(db, &summary.digest).ok()?;
    let text = package.files.remove("SKILL.md")?;
    (text.chars().count() <= longest).then_some(Revisable { name: summary.name, digest: summary.digest, text })
}
