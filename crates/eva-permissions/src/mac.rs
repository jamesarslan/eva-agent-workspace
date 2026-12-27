//! macOS. Notifications belong to the Eva app, so only the app's own program can read their state
//! and ask for them. The same goes for the microphone and for writing down speech, where macOS asks
//! at the first press in the message box. Starting at sign-in is a launchd entry of this person. Accessibility belongs
//! to the helper program of Computer Use, which runs as an app of its own: macOS tells its state
//! to nobody else.
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use eva_notify::app;
use eva_setup::{autostart_status_for, AutostartStatus, RealHost, SetupHost};
use serde_json::Value;

use crate::{unknown, Permission, State};

const NOTIFICATIONS: &str = "notifications";
const START: &str = "start_at_sign_in";
const ACCESSIBILITY: &str = "accessibility";
const MICROPHONE: &str = "microphone";
const SPEECH: &str = "speech_recognition";
const SETTINGS: &str = "Open System Settings";
pub(crate) const AT_FIRST_USE: &str = "macOS asks by itself the first time Eva opens a folder such as Documents, or another computer in your network.";

/// The app reads one answer from macOS.
const READ: Duration = Duration::from_secs(5);
/// The person may need a while to answer the question of macOS.
const ASK: Duration = Duration::from_secs(90);

pub(crate) fn list() -> Vec<Permission> {
    let said = app::find().map(|app| app::run(&app, "permissions", r#"{"all":true}"#, READ).map(|a| a.text));
    let (notifications, speaking) = by_app(said);
    let mut all = vec![notifications];
    if let Some(data) = app::data_folder() {
        all.push(start(&RealHost::new(), data, &switched_off()));
    }
    all.extend(speaking);
    all
}

/// What the app's program said. An older one answers one word, and that is about notifications.
fn by_app(said: Option<Result<String, String>>) -> (Permission, Vec<Permission>) {
    let every: Option<Value> = said.as_ref().and_then(|said| serde_json::from_str(said.as_deref().ok()?).ok());
    let Some(every) = every.filter(Value::is_object) else { return (notifications(said), vec![]) };
    let word = |name: &str| every[name].as_str().unwrap_or_default();
    let mut speaking = vec![microphone(word("microphone"))];
    // Since macOS 26 the app needs only the microphone, and then it does not name the other one.
    speaking.extend(every["speech"].as_str().map(speech));
    (notifications(Some(Ok(word("notifications").into()))), speaking)
}

fn microphone(word: &str) -> Permission {
    spoken(MICROPHONE, "Microphone", word, [
        "Eva listens only after you press the microphone in a message box.",
        "macOS asks when you press the microphone in a message box for the first time.",
    ])
}

fn speech(word: &str) -> Permission {
    spoken(SPEECH, "Speech recognition", word, [
        "This Mac writes down what you say. The sound does not leave it.",
        "macOS asks when this Mac first writes down what you say. The sound does not leave it.",
    ])
}

/// macOS asks for these two itself, at the first press. Asking earlier would only surprise.
fn spoken(id: &'static str, name: &'static str, word: &str, [why, before]: [&'static str; 2]) -> Permission {
    let (state, button) = match word {
        "on" => (State::On, None),
        "off" => (State::Off, Some(SETTINGS)),
        "not_asked" => (State::NotAsked, None),
        _ => (State::Unknown, Some(SETTINGS)),
    };
    let why = if state == State::NotAsked { before } else { why };
    Permission { id, name, why, state, needed: false, button }
}

/// `said` is the answer of the app's program, or `None` when this Mac has no Eva app.
fn notifications(said: Option<Result<String, String>>) -> Permission {
    let (state, button) = match said.as_ref().map(|said| said.as_deref().unwrap_or_default()) {
        Some("on") => (State::On, None),
        Some("off") => (State::Off, Some(SETTINGS)),
        Some("not_asked") => (State::NotAsked, Some("Allow")),
        _ => (State::Unknown, None),
    };
    let why = if said.is_some() {
        "Tells you when something waits for you or is done."
    } else {
        "macOS shows them as Script Editor, and a click does not open Eva. The Eva app changes both."
    };
    Permission { id: NOTIFICATIONS, name: "Notifications", why, state, needed: true, button }
}

/// The names that the person or macOS switched off in Login Items.
fn switched_off() -> String {
    let id = run("/usr/bin/id", &["-u"]);
    run("/bin/launchctl", &["print-disabled", &format!("gui/{}", id.trim())])
}

fn run(program: &str, args: &[&str]) -> String {
    let out = Command::new(program).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output();
    out.map(|out| String::from_utf8_lossy(&out.stdout).into_owned()).unwrap_or_default()
}

fn is_off(disabled: &str, name: &str) -> bool {
    let name = format!("\"{name}\"");
    disabled.lines().any(|line| line.trim().strip_prefix(&name).is_some_and(|rest| rest.ends_with("disabled") || rest.ends_with("true")))
}

fn start(host: &dyn SetupHost, data: &Path, disabled: &str) -> Permission {
    let (state, button) = match autostart_status_for(host, data) {
        AutostartStatus::Owned { unit_name, .. } if is_off(disabled, &unit_name) => (State::Off, Some(SETTINGS)),
        AutostartStatus::Owned { .. } => (State::On, None),
        _ => (State::Off, Some("Turn on")),
    };
    Permission {
        id: START,
        name: "Start when you sign in",
        why: "Routines and messages from your phone work without opening Eva first.",
        state,
        needed: true,
        button,
    }
}

pub(crate) fn computer_use() -> Permission {
    Permission {
        id: ACCESSIBILITY,
        name: "Accessibility for DSH Computer Use",
        why: "Computer Use brings an app to the front with it. macOS shows its state only in System Settings.",
        state: State::Unknown,
        needed: false,
        button: Some(SETTINGS),
    }
}

pub(crate) fn ask(id: &str) -> Result<(), String> {
    match id {
        NOTIFICATIONS => {
            let app = app::find().ok_or("The Eva app is not on this Mac. Notifications come from it.")?;
            let answer = app::run(&app, "ask-notifications", "", ASK)?;
            if answer.ok { Ok(()) } else { Err(answer.text) }
        }
        START => {
            let host = RealHost::new();
            let data = app::data_folder().ok_or("Eva does not know her data folder yet.")?;
            if let AutostartStatus::Owned { .. } = autostart_status_for(&host, data) {
                return open("x-apple.systempreferences:com.apple.LoginItems-Settings.extension");
            }
            let program = std::env::current_exe().and_then(|exe| exe.canonicalize()).map_err(|e| e.to_string())?;
            start_at_sign_in(&host, data, &program)
        }
        MICROPHONE => open("x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"),
        SPEECH => open("x-apple.systempreferences:com.apple.preference.security?Privacy_SpeechRecognition"),
        ACCESSIBILITY => open("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"),
        _ => Err(unknown(id)),
    }
}

/// Write the entry and leave it at that. Loading it now would start a second Eva beside this one,
/// so it counts from the next sign-in on.
fn start_at_sign_in(host: &dyn SetupHost, data: &Path, daemon: &Path) -> Result<(), String> {
    if moves_away(daemon) {
        return Err("Move Eva into the Applications folder first. Here macOS would not find her after a restart.".into());
    }
    let usual = eva_setup::launchd_plist_path(&host.home_dir());
    let (name, entry): (String, PathBuf) = if host.exists(&usual) {
        let name = eva_setup::derived_launchd_label(data);
        let entry = eva_setup::launchd_plist_path_for(&host.home_dir(), &name);
        (name, entry)
    } else {
        (eva_setup::LAUNCHD_LABEL.into(), usual)
    };
    if host.exists(&entry) {
        return Err(format!("{} belongs to another copy of Eva, so it stays as it is.", entry.display()));
    }
    host.write_file(&entry, &eva_setup::render_launchd_plist_with_label(&name, daemon, data), false)
        .map_err(|e| format!("Eva could not write {}: {e}", entry.display()))
}

/// A disk image, or the hidden folder from which macOS runs a downloaded app.
fn moves_away(program: &Path) -> bool {
    program.starts_with("/Volumes") || program.components().any(|part| part.as_os_str() == "AppTranslocation")
}

fn open(page: &str) -> Result<(), String> {
    let status = Command::new("/usr/bin/open").arg(page).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    if status.is_ok_and(|status| status.success()) {
        return Ok(());
    }
    Err("Eva could not open System Settings. Open it yourself.".into())
}

#[cfg(test)]
mod tests;
