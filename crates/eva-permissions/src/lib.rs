//! What Eva may do on this computer: the state of each permission, why it is needed, and how to ask for it.
//! Only the operating system and the person give a permission. Eva asks and shows the state.
#![forbid(unsafe_code)]

mod linux;
mod mac;
mod windows;

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    On,
    Off,
    /// The system has not asked the person yet.
    NotAsked,
    /// The system does not say.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Permission {
    /// Stays the same between versions, for example `notifications`.
    pub id: &'static str,
    pub name: &'static str,
    /// One short sentence: what works only with it.
    pub why: &'static str,
    pub state: State,
    /// `false` when only one ability needs it, so that "Later" loses nothing else.
    pub needed: bool,
    /// What the button does, for example `Allow` or `Open System Settings`. `None` when nothing can be pressed.
    pub button: Option<&'static str>,
}

/// The permissions of the computer that Eva runs on, the needed ones first.
pub fn list() -> Vec<Permission> {
    match std::env::consts::OS {
        "macos" => mac::list(),
        "windows" => windows::list(),
        "linux" => linux::list(),
        _ => vec![],
    }
}

/// What the helper program of Computer Use needs. It belongs to that helper and not to Eva, so
/// show it only to somebody who installed Computer Use.
pub fn computer_use() -> Option<Permission> {
    cfg!(target_os = "macos").then(mac::computer_use)
}

/// What the system asks by itself the first time, so that Eva asks for nothing in advance.
pub fn at_first_use() -> Option<&'static str> {
    cfg!(target_os = "macos").then_some(mac::AT_FIRST_USE)
}

/// Ask the system for one, or open the page of its settings where the person allows it.
pub fn ask(id: &str) -> Result<(), String> {
    match std::env::consts::OS {
        "macos" => mac::ask(id),
        "windows" => windows::ask(id),
        "linux" => linux::ask(id),
        _ => Err(unknown(id)),
    }
}

pub(crate) fn unknown(id: &str) -> String {
    format!("This computer has no permission called \"{id}\".")
}
