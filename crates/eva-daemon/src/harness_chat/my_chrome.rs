//! Wording, offer and lifetime for the person's own signed-in Chrome in a chat.
//! The checks on Chrome itself live in `eva_plugins::my_chrome`.
use super::{PluginCandidate, PluginLoader, PluginSelection, Value};

mod card;
pub(super) use card::{plain_title, shown, Seen};

pub(super) const GUIDE: &str = "\nThe my-chrome plugin is the person's own browser, signed in as them. Use it when they ask in this conversation for their own, signed-in or logged-in Chrome, or what is open in their browser. For any other page use a different tool. look_at_browser shows it at once when you have it. Otherwise start with list_pages, then take_snapshot for the page you need, and take a new snapshot after a tab moved to another page. You get pages as text. You cannot take pictures, record or audit pages there. Open a new tab instead of changing one they are using. Eva asks them before a step, and Chrome can ask too.";

pub(super) const STOPPED: &str = "My Chrome is not shared any more. Eva closed its connection and did nothing more there. To go on, choose Share with Eva in Plugins and ask again.";

/// The connection was made again in the middle of a message.
pub(super) const AGAIN: &str = "Chrome was closed or started again, so the old tab numbers no longer count. Nothing was done. Call list_pages to go on.";

/// Between the list of tabs and the one that Eva read.
pub(super) const PICKED: &str = "The marked tab follows. When the person means another one, read that one with take_snapshot.";

pub(super) const READ_FIRST: &str = "Read this page in this message first: call take_snapshot for its tab, then use the numbers it gives.";

/// The one step that is missing before a chat can use the person's Chrome.
#[derive(Clone)]
pub(super) enum Missing {
    Unconnected,
    /// The account that is not shared.
    Unshared(String),
    Forbidden,
    SwitchedOff,
}

impl Missing {
    pub fn of(loader: Option<&dyn PluginLoader>, agent: &PluginSelection, offered: &[PluginCandidate]) -> Option<Self> {
        if offered.iter().any(|c| c.my_chrome) {
            return None;
        }
        Some(match loader.and_then(|l| l.every_account().into_iter().find(|c| c.my_chrome)) {
            None => Self::Unconnected,
            Some(c) if !c.eva_enabled => Self::Unshared(c.account_id),
            Some(c) if !agent.allows_account(&c.account_id) => Self::Forbidden,
            Some(_) => Self::SwitchedOff,
        })
    }
    pub fn state(&self) -> &'static str {
        match self {
            Self::Unconnected => "it is not connected to Eva yet",
            Self::Unshared(_) => "it is added to Eva but not shared",
            Self::Forbidden => "it is shared with Eva, but this agent is not allowed to use it",
            Self::SwitchedOff => "it is shared with Eva but switched off for this chat",
        }
    }
    pub fn step(&self) -> &'static str {
        match self {
            Self::Unconnected => "open Plugins, add \"My Chrome (signed in)\", follow its steps and choose Share with Eva",
            Self::Unshared(_) => "open Plugins, open \"My Chrome (signed in)\" and choose Share with Eva",
            Self::Forbidden => "open this agent in Agents and allow My Chrome under Skills & apps",
            Self::SwitchedOff => "open Tools in this chat and turn on My Chrome. It is already added and shared in Plugins",
        }
    }
}

/// Answer a request for the signed-in Chrome with the one step that is missing
/// when this chat cannot use it.
pub(super) fn missing_hint(question: &str, missing: Option<&Missing>) -> String {
    let Some(missing) = missing.filter(|_| asks_for_own_chrome(question)) else {
        return String::new();
    };
    let (state, step) = (missing.state(), missing.step());
    format!("\n\nIf the person is asking you to use their own signed-in Chrome: {state}. Do not look for another way in and never read Chrome's files. Tell them to {step}. For any other question, ignore this paragraph.")
}

fn asks_for_own_chrome(question: &str) -> bool {
    let words: Vec<_> = question.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let question = format!(" {} ", words.join(" ").to_lowercase());
    let has = |phrases: &[&str]| phrases.iter().any(|phrase| question.contains(&format!(" {phrase} ")));
    let own_chrome = has(&["chrome"])
        && has(&[
            "my chrome", "my own chrome", "my real chrome", "my google chrome", "my profile", "chrome profile",
            "logged in", "logged into", "signed in", "signed into",
        ]);
    let extension = [" chrome extension", " browser extension"].iter().any(|phrase| question.contains(phrase));
    (own_chrome || has(&["my browser", "my own browser", "my real browser"])) && !extension
}
