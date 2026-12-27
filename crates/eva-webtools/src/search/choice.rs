//! What the owner chose for web search. One small file in the data folder, read by the daemon and
//! the command line for every message, so "off" means off everywhere.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::safety::validate_service_url;

/// The file inside the Eva data folder.
pub const SEARCH_FILE: &str = "web-search.json";

/// The places Eva can ask, in the normal order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SourceId {
    Searxng,
    Firecrawl,
    DuckDuckGo,
    Parallel,
    Keenable,
    Exa,
}

impl SourceId {
    pub const ALL: [Self; 6] =
        [Self::Searxng, Self::Firecrawl, Self::DuckDuckGo, Self::Parallel, Self::Keenable, Self::Exa];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Searxng => "searxng",
            Self::Firecrawl => "firecrawl",
            Self::DuckDuckGo => "duckduckgo",
            Self::Parallel => "parallel",
            Self::Keenable => "keenable",
            Self::Exa => "exa",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Searxng => "SearXNG",
            Self::Firecrawl => "Firecrawl",
            Self::DuckDuckGo => "DuckDuckGo",
            Self::Parallel => "Parallel",
            Self::Keenable => "Keenable",
            Self::Exa => "Exa",
        }
    }

    /// A service the owner set up, as opposed to a free one that needs no key.
    pub fn is_own(self) -> bool {
        matches!(self, Self::Searxng | Self::Firecrawl)
    }
}

/// Which sources `search_web` may ask.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SearchUse {
    /// The owner's own service first, then the free sources.
    #[default]
    Auto,
    /// This source first, then the others.
    First(SourceId),
    /// Only a service the owner set up.
    Own,
    Off,
}

impl SearchUse {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::First(id) => id.as_str(),
            Self::Own => "own",
            Self::Off => "off",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        let raw = raw.trim().to_ascii_lowercase();
        let source = SourceId::ALL.into_iter().find(|id| id.as_str() == raw).map(Self::First);
        source.or([Self::Auto, Self::Own, Self::Off].into_iter().find(|u| u.as_str() == raw)).ok_or_else(|| {
            let names: Vec<_> = SourceId::ALL.iter().map(|id| id.as_str()).collect();
            format!("Choose auto, own, off or one source to ask first: {}.", names.join(", "))
        })
    }
}

/// The saved choice. Without a file, search is on and asks the sources in the normal order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchChoice {
    pub sources: SearchUse,
    /// Address of the owner's SearXNG, or empty.
    pub searxng_url: String,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    sources: String,
    #[serde(default)]
    searxng_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resume_sources: Option<String>,
}

impl SearchChoice {
    /// Check a choice before it is saved.
    pub fn new(sources: SearchUse, searxng_url: &str) -> Result<Self, String> {
        let searxng_url = searxng_url.trim().trim_end_matches('/').to_owned();
        if !searxng_url.is_empty() {
            let url = validate_service_url(&searxng_url)
                .map_err(|_| "Enter the full SearXNG address, for example http://127.0.0.1:8080.".to_owned())?;
            if !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
                return Err("Enter the SearXNG address without a password or anything after a question mark.".into());
            }
        }
        if sources == SearchUse::First(SourceId::Searxng) && searxng_url.is_empty() {
            return Err("Add the address of your SearXNG first.".into());
        }
        Ok(Self { sources, searxng_url })
    }

    /// Search switched off.
    pub fn off() -> Self {
        Self { sources: SearchUse::Off, searxng_url: String::new() }
    }

    /// The saved choice. A file that cannot be read means off, so a damaged "off" stays off.
    pub fn load(dir: &Path) -> Self {
        Self::read(dir).unwrap_or_else(|_| Self::off())
    }

    pub fn read(dir: &Path) -> Result<Self, String> {
        Self::read_with_resume(dir).map(|(choice, _)| choice)
    }

    /// An older "off" file has no history. Never guess which services the owner trusted.
    pub fn read_with_resume(dir: &Path) -> Result<(Self, Option<SearchUse>), String> {
        let path = dir.join(SEARCH_FILE);
        let broken = || format!("Could not read {}. Web search stays off until you save its setting again.", path.display());
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((Self::default(), None)),
            Err(_) => return Err(broken()),
        };
        let saved: Saved = serde_json::from_str(&text).map_err(|_| broken())?;
        let choice = Self::new(SearchUse::parse(&saved.sources).map_err(|_| broken())?, &saved.searxng_url)
            .map_err(|_| broken())?;
        let resume = saved.resume_sources.as_deref().and_then(|s| SearchUse::parse(s).ok())
            .filter(|&mode| choice.sources == SearchUse::Off && mode != SearchUse::Off)
            .filter(|&mode| Self::new(mode, &choice.searxng_url).is_ok());
        Ok((choice, resume))
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let path = dir.join(SEARCH_FILE);
        let resume_sources = if self.sources == SearchUse::Off {
            Self::read_with_resume(dir).ok().and_then(|(previous, remembered)| {
                if previous.sources == SearchUse::Off { remembered } else { Some(previous.sources) }
            }).filter(|&mode| Self::new(mode, &self.searxng_url).is_ok()).map(|mode| mode.as_str().to_owned())
        } else {
            None
        };
        let saved = Saved { sources: self.sources.as_str().into(), searxng_url: self.searxng_url.clone(), resume_sources };
        let failed = |e: std::io::Error| format!("Could not save {}: {e}", path.display());
        std::fs::create_dir_all(dir).map_err(failed)?;
        let text = serde_json::to_string_pretty(&saved).map_err(|e| e.to_string())? + "\n";
        // Written beside it first: a half-written file would switch search off.
        let draft = path.with_extension(format!("json.{}", std::process::id()));
        std::fs::write(&draft, text).map_err(failed)?;
        std::fs::rename(&draft, &path).map_err(failed)
    }
}
