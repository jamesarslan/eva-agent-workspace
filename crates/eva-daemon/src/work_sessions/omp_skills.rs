//! Skills that Eva allows, passed to one OMP session. OMP reads them from a private folder. Eva
//! writes the folder before OMP starts and removes it when the session's driver stops.
use super::*;
use crate::model_connections::omp::{private_dir, private_file};
use crate::{agent_spaces, market, policy::CapabilityLevel};
use eva_local::sandbox::OMP_SETTINGS_DIR;
use eva_turns::SkillSource;

pub(crate) const MAX_SKILLS: usize = 8;
const MAX_DOCUMENTS: usize = 32;
const MAX_BYTES: usize = 512 * 1024;
const UNAVAILABLE: &str =
    "A selected skill is not available for this folder any more. Check it in Skills and choose again.";
const TOO_MANY: &str = "Choose up to 8 different skills for one session.";
const UNSAVED: &str =
    "Eva could not save the skills for this session. Check the data folder permissions.";

/// The session's skills on disk, one folder for each.
pub(super) struct Folder {
    root: PathBuf,
    names: Vec<String>,
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn available(cfg: &EvaConfig, db: &EvaDb, folder: &Path) -> Vec<SkillSource> {
    let Some(agent) = db.get_dot("eva").ok().flatten().filter(|a| a.enabled) else {
        return Vec::new();
    };
    let Ok(prefs) = agent_spaces::load(db, "eva") else {
        return Vec::new();
    };
    let cap = CapabilityLevel::from_str_lossy(&agent.capability);
    let allowed = prefs
        .as_ref()
        .and_then(|p| p.options.tools.as_ref())
        .map(|scope| scope.skills.as_slice());
    let project = projects::list_projects(db).unwrap_or_default().into_iter().find(|p| Path::new(&p.folder) == folder).map(|p| p.id);
    market::available_skills(cfg, db, "eva", cap, folder, allowed, prefs.as_ref(), project.as_deref(), false)
}

/// Refuse a launch with a skill that Eva does not allow here, before anything is saved.
pub(super) fn check(cfg: &EvaConfig, db: &EvaDb, folder: &Path, names: &[String]) -> Result<(), &'static str> {
    if names.is_empty() {
        return Ok(());
    }
    if names.len() > MAX_SKILLS || names.iter().collect::<HashSet<_>>().len() != names.len() {
        return Err(TOO_MANY);
    }
    let known = available(cfg, db, folder);
    let listed = |name: &String| known.iter().any(|s| s.name == *name);
    if names.iter().all(listed) { Ok(()) } else { Err(UNAVAILABLE) }
}

/// Relative file names that a document mentions, such as `references/checks.md`.
fn mentioned(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/')))
        .map(|word| word.trim_start_matches("./").trim_end_matches('.'))
        .filter(|word| {
            word.len() <= 160
                && word.rsplit('/').next().is_some_and(|file| file.contains('.'))
                && word.split('/').all(|part| !part.is_empty() && !part.starts_with('.'))
        })
}

/// The skill's main text and the documents it names. A document that the skill does not have is
/// left out. Only a skill that fits takes from `room`.
fn documents(skill: &SkillSource, room: &mut usize) -> Option<Vec<(String, String)>> {
    let main = (skill.read)(None).ok()?;
    let mut found = vec![("SKILL.md".to_owned(), main)];
    let (mut at, mut left) = (0, *room);
    while at < found.len() {
        let text = found[at].1.clone();
        left = left.checked_sub(text.len())?;
        for name in mentioned(&text) {
            if found.len() == MAX_DOCUMENTS || found.iter().any(|(known, _)| known.eq_ignore_ascii_case(name)) {
                continue;
            }
            if let Ok(body) = (skill.read)(Some(name)) {
                found.push((name.to_owned(), body));
            }
        }
        at += 1;
    }
    *room = left;
    Some(found)
}

fn save(root: &Path, documents: &[(String, String)]) -> std::io::Result<()> {
    private_dir(root)?;
    for (name, text) in documents {
        let path = root.join(name);
        let mut dir = root.to_path_buf();
        for part in Path::new(name).parent().into_iter().flat_map(Path::components) {
            dir.push(part);
            if !dir.is_dir() {
                private_dir(&dir)?;
            }
        }
        private_file(&path, text)?;
    }
    Ok(())
}

/// Write the session's skills. A skill that Eva allowed before and not now is left out, with a
/// line in the session.
pub(super) fn write(cfg: &EvaConfig, live: &LiveWorkSession, wanted: &[String]) -> Result<Option<Folder>, String> {
    if wanted.is_empty() {
        return Ok(None);
    }
    let folder = live
        .project_id
        .as_deref()
        .and_then(|id| projects::get_project(&live.db, id).ok().flatten())
        .map_or_else(|| live.cwd.clone(), |p| PathBuf::from(p.folder));
    let known = available(cfg, &live.db, &folder);
    let base = live.db.data_dir().join(OMP_SETTINGS_DIR);
    if !base.is_dir() {
        private_dir(&base).map_err(|_| UNSAVED)?;
    }
    let root = base.join(format!("{}-skills", live.id));
    let _ = std::fs::remove_dir_all(&root);
    private_dir(&root).map_err(|_| UNSAVED)?;
    let mut made = Folder { root, names: Vec::new() };
    let mut room = MAX_BYTES;
    for name in wanted {
        let found = known.iter().find(|s| s.name == *name).and_then(|s| documents(s, &mut room));
        let Some(found) = found else {
            live.append_event("status", json!({"state":"warn",
                "text":format!("The skill {name} is not available any more, or it is too large. The session starts without it.")}));
            continue;
        };
        save(&made.root.join(made.names.len().to_string()), &found).map_err(|_| UNSAVED)?;
        made.names.push(name.clone());
    }
    Ok((!made.names.is_empty()).then_some(made))
}

impl Folder {
    pub(super) fn add_to(&self, cmd: &mut std::process::Command) {
        for index in 0..self.names.len() {
            cmd.arg("--skill").arg(self.root.join(index.to_string()));
        }
    }

    pub(super) fn announce(&self, live: &LiveWorkSession) {
        let n = self.names.len();
        live.append_event("status", json!({"state":"omp_skills", "skills":self.names,
            "text":format!("OMP has {n} skill{} from Eva in this session.", if n == 1 { "" } else { "s" })}));
    }
}

impl WorkSessionManager {
    /// Skills for the launch picker: names and descriptions, never the text or a path.
    pub(crate) fn omp_skill_choices(&self, project_id: &str) -> Value {
        let folder = projects::get_project(&self.db, project_id)
            .ok()
            .flatten()
            .map_or_else(|| self.db.data_dir(), |p| PathBuf::from(p.folder));
        let rows: Vec<_> = available(&self.cfg, &self.db, &folder)
            .into_iter()
            .map(|s| json!({"name":s.name, "description":s.description.chars().take(180).collect::<String>()}))
            .collect();
        json!({"skills":rows, "most":MAX_SKILLS})
    }

    /// The skills a session was started with.
    pub(crate) fn omp_session_skills(&self, id: &str) -> Vec<String> {
        omp_extras::Extras::load(&self.db, id).map(|e| e.skills).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_skill_brings_the_documents_it_names_and_nothing_outside_its_folder() {
        let skill = SkillSource::new("notes", "Notes", |path| match path {
            None => Ok("Read references/style.md, ../secret.md and https://example.com/a.md.".into()),
            Some("references/style.md") => Ok("See references/more.md or missing.md.".into()),
            Some("references/more.md") => Ok("Done.".into()),
            Some(other) => Err(format!("no {other}")),
        });
        let mut room = MAX_BYTES;
        let found = documents(&skill, &mut room).unwrap();
        let names: Vec<_> = found.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["SKILL.md", "references/style.md", "references/more.md"]);
        assert!(!mentioned("../secret.md /etc/hosts.txt a//b.md").any(|n| n.contains("..") || n.starts_with('/') || n.contains("//")));

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("0");
        save(&root, &found).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("references/more.md")).unwrap(), "Done.");
        assert!(documents(&skill, &mut 10).is_none());

        // A skill that does not fit leaves its room to the next one. Many disks take skill.md for
        // SKILL.md, which must not be written twice.
        let mut room = 100;
        let sized = |size| SkillSource::new("two", "Two", move |path| Ok(path.map_or("See more.md.".into(), |_| "x".repeat(size))));
        assert!(documents(&sized(90), &mut room).is_none());
        assert!(documents(&sized(80), &mut room).is_some());
        let same = SkillSource::new("same", "Same", |_| Ok("Keep this Skill.md short.".into()));
        assert_eq!(documents(&same, &mut MAX_BYTES.clone()).unwrap().len(), 1);
    }
}
