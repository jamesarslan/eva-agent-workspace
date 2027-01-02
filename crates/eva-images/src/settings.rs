//! One choice per installation. Tools may submit descriptions but never
//! override the provider, grant an audience or raise the daily budget.
use super::*;
use serde::Serialize;
use std::io::Write;
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Model {
    Off,
    #[default]
    Automatic,
    Codex,
    Antigravity,
    #[serde(rename = "gemini-nano-banana-3")]
    Banana,
    #[serde(rename = "gemini-nano-banana-2.1")]
    Fast,
    #[serde(rename = "gemini-3-pro-image")]
    Pro,
}

impl Model {
    pub fn vertex(self) -> Option<&'static str> {
        match self {
            Self::Banana => Some("gemini-nano-banana-3"),
            Self::Fast => Some("gemini-nano-banana-2.1"),
            Self::Pro => Some("gemini-3-pro-image"),
            _ => None,
        }
    }

    /// Check sign-in before choosing. A pinned option cannot change account.
    /// Once the prompt is sent, an error never triggers another paid attempt.
    pub(super) fn select(self, ready: impl Fn(Self) -> bool) -> Option<Self> {
        match self {
            Self::Off => None,
            Self::Automatic => [Self::Codex, Self::Antigravity]
                .into_iter()
                .find(|&m| ready(m)),
            pinned => ready(pinned).then_some(pinned),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub model: Model,
    pub daily_limit: u16,
    pub mcp: bool,
    pub whatsapp: bool,
    pub revision: u64,
}

impl Default for Choice {
    fn default() -> Self {
        Self {
            model: Model::Off,
            daily_limit: 20,
            mcp: false,
            whatsapp: false,
            revision: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(super) struct Settings {
    #[serde(default)]
    pub project: String,
    // Local reference only. Never accepted on a web or tool request or
    // returned to a caller. The daemon and an MCP client may have different
    // environments even when they are running as the same user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adc_file: Option<std::path::PathBuf>,
    #[serde(flatten)]
    pub choice: Choice,
}

impl Settings {
    pub(super) fn permits(&self, audience: Audience) -> bool {
        self.choice.model != Model::Off
            && (self.choice.model.vertex().is_none()
                || (valid_project(&self.project)
                    && self.adc_file.as_deref().is_none_or(Path::is_absolute)))
            && (1..=1000).contains(&self.choice.daily_limit)
            && match audience {
                Audience::Native => true,
                Audience::Mcp => self.choice.mcp,
                Audience::WhatsApp => self.choice.whatsapp,
            }
    }
}

fn valid_project(project: &str) -> bool {
    !project.is_empty()
        && project.len() <= 63
        && project
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub fn current(home: &Path) -> Choice {
    Computer(home)
        .settings()
        .map(|s| s.choice)
        .unwrap_or_default()
}

pub fn ready(model: Model, project: Option<&str>) -> bool {
    model
        .select(|m| match m {
            Model::Codex => codex::available(),
            Model::Antigravity => antigravity::available(),
            _ => project.is_some_and(valid_project) && eva_model_vertex::gcloud_on_path(),
        })
        .is_some()
}

/// This is owner-only. Editors must first fetch the revision, including when
/// turning the battery off. Never include a project or sign-in in the response.
pub fn save(
    home: &Path,
    mut choice: Choice,
    project: Option<&str>,
    adc_file: Option<&Path>,
) -> Result<Choice, &'static str> {
    static SAVE: Mutex<()> = Mutex::new(());
    const WRITE: &str = "Could not save the image model on this computer.";
    let _guard = SAVE.lock().unwrap_or_else(|e| e.into_inner());
    if !home.is_absolute() {
        return Err(WRITE);
    }
    let previous = Computer(home).settings();
    if choice.revision != previous.as_ref().map_or(0, |s| s.choice.revision) {
        return Err("The image settings changed elsewhere. Refresh before saving.");
    }
    if !(1..=1000).contains(&choice.daily_limit) {
        return Err("Choose a daily limit from 1 to 1000.");
    }
    let project = if choice.model.vertex().is_some() {
        project
            .filter(|p| valid_project(p))
            .ok_or(
                "Configure an enabled Google Cloud project with application default sign-in first.",
            )?
            .to_owned()
    } else {
        String::new()
    };
    if choice.model == Model::Off {
        choice.mcp = false;
        choice.whatsapp = false;
    }
    choice.revision = choice.revision.checked_add(1).ok_or(WRITE)?;
    let adc_file = if choice.model.vertex().is_some() {
        if adc_file.is_some_and(|p| !p.is_absolute()) {
            return Err("Use an absolute path for the Google Cloud sign-in on this computer.");
        }
        adc_file.map(Path::to_owned)
    } else {
        None
    };
    if choice.model.vertex().is_some()
        && previous.as_ref().is_some_and(|old| {
            old.choice.model.vertex().is_some()
                && (old.project != project || old.adc_file != adc_file)
        })
    {
        return Err("The Google Cloud project or sign-in changed. Turn AI images off, check your cloud setup and select a model again.");
    }
    let settings = Settings {
        choice: choice.clone(),
        project,
        adc_file,
    };
    let mut temp = tempfile::NamedTempFile::new_in(home).map_err(|_| WRITE)?;
    serde_json::to_writer(&mut temp, &settings).map_err(|_| WRITE)?;
    temp.flush().map_err(|_| WRITE)?;
    temp.as_file().sync_all().map_err(|_| WRITE)?;
    temp.persist(home.join(CONFIG)).map_err(|_| WRITE)?;
    Ok(choice)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn automatic_prefers_subscriptions_and_a_pinned_route_never_falls_through() {
        use Model::*;
        assert_eq!(Automatic.select(|_| true), Some(Codex));
        assert_eq!(Automatic.select(|c| c == Antigravity), Some(Antigravity));
        assert_eq!(Automatic.select(|c| c.vertex().is_some()), None);
        assert_eq!(Codex.select(|c| c != Codex), None);
        assert_eq!(Banana.select(|_| true), Some(Banana));
        assert_eq!(Off.select(|_| true), None);
    }
    #[test]
    fn choice_is_shared_and_revocation_and_stale_edits_are_checked() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let initial = current(home);
        let mut edit = Choice {
            model: Model::Banana,
            mcp: true,
            ..initial.clone()
        };
        assert!(save(home, edit.clone(), None, None).is_err());
        assert!(save(
            home,
            edit.clone(),
            Some("demo-project"),
            Some(Path::new("other"))
        )
        .is_err());
        let local = home.join("sign-in.json");
        edit = save(home, edit, Some("demo-project"), Some(&local)).unwrap();
        assert_eq!(
            Computer(home).settings().unwrap().adc_file,
            Some(local.clone())
        );
        let mut changed = edit.clone();
        changed.daily_limit = 5;
        assert!(save(home, changed.clone(), Some("other-project"), Some(&local)).is_err());
        assert!(save(home, changed, Some("demo-project"), None).is_err());
        assert_eq!(current(home), edit);
        assert!(enabled(home, Audience::Mcp));
        assert!(!enabled(home, Audience::WhatsApp));
        assert!(!serde_json::to_string(&edit)
            .unwrap()
            .contains("demo-project"));
        assert!(save(home, initial, None, None).is_err());
        edit.model = Model::Off;
        assert!(!save(home, edit, None, None).unwrap().mcp);
        assert!(Computer(home).settings().unwrap().adc_file.is_none());
        assert!(!enabled(home, Audience::Mcp));
    }
}
