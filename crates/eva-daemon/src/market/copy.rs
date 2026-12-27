//! Skills that travel with an agent to another Eva: the reviewed text documents, unchanged.
use super::*;

pub(crate) type SkillCopy = Package;

/// The name of a skill and a fingerprint of its text. Enough to compare it with another library.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SkillMark {
    pub name: String,
    pub digest: String,
}

/// What the installed skills say about a copy that arrives.
pub(crate) enum Standing {
    New,
    /// The same text. It is known here under this key.
    Same(String),
    /// Another text under the same name, used by these agents.
    Differs { key: String, digest: String, stamp: String, agents: Vec<String> },
    /// Eva has a starter skill of its own with this name.
    Starter,
}

impl Package {
    /// Its mark, when this is a skill that may be installed.
    pub(crate) fn mark(&self) -> Result<SkillMark, String> {
        let short = |text: &str| text.len() <= 400 && !text.chars().any(char::is_control);
        let web = self.link.is_empty() || self.link.starts_with("https://");
        if !web || !short(&self.source) || !short(&self.link) || !short(&self.version) || self.files.keys().any(|f| !short(f)) {
            return Err("Use plain names and web links for the documents of a skill.".into());
        }
        let summary = self.summary(None)?;
        Ok(SkillMark { name: summary.name, digest: summary.digest })
    }

    /// Every document by name.
    pub(crate) fn files(&self) -> &BTreeMap<String, String> {
        &self.files
    }
}

/// The starter skills that every Eva of this version has.
pub(crate) fn starter_names() -> Vec<String> {
    starters().iter().map(|(s, _)| s.key.clone()).collect()
}

/// The installed skills among `keys`.
pub(crate) fn carry(db: &EvaDb, keys: &[String]) -> Result<Vec<SkillCopy>, String> {
    installed(db)?
        .into_iter()
        .filter(|s| keys.contains(&s.key))
        .map(|s| Ok(lookup(db, &s.digest)?.1))
        .collect()
}

pub(crate) fn standing(db: &EvaDb, new: &SkillMark) -> Result<Standing, String> {
    if starters().iter().any(|(s, _)| s.name.eq_ignore_ascii_case(&new.name)) {
        return Ok(Standing::Starter);
    }
    let Some(have) = installed(db)?.into_iter().find(|s| s.name.eq_ignore_ascii_case(&new.name)) else {
        return Ok(Standing::New);
    };
    if have.digest == new.digest {
        return Ok(Standing::Same(have.key));
    }
    let used = assignments(&db.open_conn()?)?.remove(&have.key).unwrap_or_default();
    Ok(Standing::Differs { stamp: used.stamp()?, key: have.key, digest: have.digest, agents: used.agents })
}

/// Install the copy, or put it in place of the one with the same name. The replaced text stays
/// among the earlier versions. Returns the key that agents use for it.
pub(crate) fn receive(db: &EvaDb, skill: &SkillCopy) -> Result<String, String> {
    let mark = skill.mark()?;
    match standing(db, &mark)? {
        Standing::Same(key) => Ok(key),
        Standing::New => Ok(install(db, skill, &mark.digest)?.key),
        Standing::Differs { digest, stamp, .. } => Ok(versions::replace(db, &digest, &stamp, skill)?.0.key),
        Standing::Starter => Err("Eva includes a starter skill with this name.".into()),
    }
}
