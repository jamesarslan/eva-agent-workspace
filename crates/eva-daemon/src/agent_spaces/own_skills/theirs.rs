//! Skills that belong to the person: in their library, or in a folder they gave to Eva. Eva changes
//! one only after they said yes to the difference.
use super::*;

pub(super) enum Theirs {
    /// Key in the library.
    Library(String),
    Disk(PathBuf),
}

impl Theirs {
    /// `None` for a skill that comes with Eva.
    pub(super) fn of(db: &EvaDb, dirs: &[String], key: &str) -> Option<Self> {
        if crate::market::revisable(db, key, usize::MAX).is_some() {
            return Some(Self::Library(key.into()));
        }
        crate::harness_chat::sources::disk_skill(dirs, key).map(Self::Disk)
    }

    pub(super) fn whose(&self) -> &'static str {
        match self {
            Self::Library(_) => "your skill library",
            Self::Disk(_) => "your skills folder",
        }
    }

    /// The name a person knows it by.
    pub(super) fn name(&self, key: &str) -> String {
        match self {
            Self::Library(key) => key.get(29..).unwrap_or(key).into(),
            Self::Disk(_) => key.into(),
        }
    }

    pub(super) fn write(&self, db: &EvaDb, agent: &str, text: &str) -> Result<(), String> {
        match self {
            Self::Library(key) => crate::market::rewrite(db, key, text, agent),
            Self::Disk(dir) => {
                let (name, _) = eva_harness::skills::parse_skill_front_matter(text)?;
                crate::market::shape(&Files::from([(SKILL.into(), text.into())]), &name)?;
                let part = dir.join(format!(".{}.part", uuid::Uuid::new_v4().simple()));
                fs::write(&part, text).and_then(|()| fs::rename(&part, dir.join(SKILL))).map_err(|_| "Could not write the skill. Check its folder.".into())
            }
        }
    }
}
