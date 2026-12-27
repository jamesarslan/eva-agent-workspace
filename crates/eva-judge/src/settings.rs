//! What the person chose about the judge: `<EVA_HOME>/judge.json`.
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const FILE: &str = "judge.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Use {
    /// The first that has an account here.
    #[default]
    Auto,
    Off,
    Jev,
    #[serde(rename = "gemini-decision-2")]
    Decision,
    #[serde(rename = "gemini-3.5-flash-lite")]
    Lite,
    Own,
}

/// A chat model on a server of the person, with the address up to `/v1`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Own {
    pub url: String,
    pub model: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    #[serde(rename = "use")]
    pub uses: Use,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own: Option<Own>,
    /// A hosted judge may see requests and commands also when the working model is a local one.
    pub with_local_models: bool,
    /// The person was told once that there is no judge.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub offered: bool,
    /// The chat model that became the judge by itself, once the person was told.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub told: String,
}

impl Settings {
    /// Without a file the judge chooses itself. A file that cannot be read turns it off.
    pub fn load(data: &Path) -> Self {
        let off = || Self { uses: Use::Off, ..Self::default() };
        match std::fs::read(data.join(FILE)) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|_| off()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(_) => off(),
        }
    }

    pub fn save(&self, data: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(data)?;
        let new = data.join(format!("{FILE}.new"));
        std::fs::write(&new, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(new, data.join(FILE))
    }
}
