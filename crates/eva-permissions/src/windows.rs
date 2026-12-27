//! Windows. Eva needs two things there: to show notifications, and to start when the person signs in.
use std::path::PathBuf;
use std::process::Command;

use eva_setup::windows_app::{registry, start_command, switched_off, APP_ID, APP_KEY, START_KEY, START_NAME, START_SWITCH};
use eva_setup::{RealHost, SetupHost};

use crate::{unknown, Permission, State};

const NOTIFICATIONS: &str = r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings";
const ALL_NOTIFICATIONS: &str = r"Software\Microsoft\Windows\CurrentVersion\PushNotifications";
/// Without Eva's own name her notifications come under this one, which belongs to PowerShell.
const OLD_ID: &str = r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe";

pub(crate) fn list() -> Vec<Permission> {
    let host = RealHost::new();
    let id = if registry::text(APP_KEY, "DisplayName").is_some() { APP_ID } else { OLD_ID };
    let own_entry = start_state(
        registry::text(START_KEY, START_NAME).as_deref(),
        registry::bytes(START_SWITCH, START_NAME).as_deref(),
        &own_start_command(&host),
    );
    // An Eva set up with `eva setup` has a scheduled task for the same.
    let task = || eva_setup::is_autostart_registered_for(&host, &eva_setup::own_data_dir(&host.home_dir()));
    let starts = if own_entry == State::On || task() { State::On } else { State::Off };
    vec![
        notifications(
            registry::number(ALL_NOTIFICATIONS, "ToastEnabled"),
            registry::number(&format!(r"{NOTIFICATIONS}\{id}"), "Enabled"),
        ),
        start_line(starts),
    ]
}

pub(crate) fn ask(id: &str) -> Result<(), String> {
    match id {
        "notifications" => settings("ms-settings:notifications"),
        "autostart" => {
            // Windows keeps the person's own "off" apart. Only its settings take that back.
            if registry::bytes(START_SWITCH, START_NAME).is_some_and(|value| switched_off(&value)) {
                return settings("ms-settings:startupapps");
            }
            if !tray().is_file() {
                return Err("eva-tray.exe is missing beside Eva. Install Eva again.".into());
            }
            registry::set_text(START_KEY, START_NAME, &own_start_command(&RealHost::new()))
                .map_err(|e| format!("Windows did not take Eva into the list of apps that start: {e}"))
        }
        other => Err(unknown(other)),
    }
}

/// Windows writes these values only when somebody used the switch. Without them it is on.
fn notifications(all: Option<u32>, own: Option<u32>) -> Permission {
    let off = all == Some(0) || own == Some(0);
    Permission {
        id: "notifications",
        name: "Notifications",
        why: "Eva tells you when a routine is done or an agent needs you.",
        state: if off { State::Off } else { State::On },
        needed: true,
        button: off.then_some("Open Windows settings"),
    }
}

fn start_line(state: State) -> Permission {
    Permission {
        id: "autostart",
        name: "Start when you sign in",
        why: "Routines run and messages arrive without you opening Eva first.",
        state,
        needed: true,
        button: (state != State::On).then_some("Turn on"),
    }
}

/// `entry` is the command Windows has under Eva's name, `switch` what the person chose in its settings.
fn start_state(entry: Option<&str>, switch: Option<&[u8]>, own: &str) -> State {
    match entry {
        Some(entry) if entry.eq_ignore_ascii_case(own) && !switch.is_some_and(switched_off) => State::On,
        _ => State::Off,
    }
}

fn tray() -> PathBuf {
    std::env::current_exe().map(|me| me.with_file_name("eva-tray.exe")).unwrap_or_default()
}

fn own_start_command(host: &RealHost) -> String {
    let home = eva_setup::own_data_dir(&host.home_dir());
    let usual = eva_setup::paths_match(&home, &host.home_dir().join(".eva-runtime"));
    start_command(&tray(), (!usual).then_some(home.as_path()))
}

/// Explorer answers with an error number even when it opened the page, so only the start counts.
fn settings(page: &str) -> Result<(), String> {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let explorer = Command::new(format!(r"{root}\explorer.exe")).arg(page).spawn();
    explorer.map(drop).map_err(|e| format!("Windows settings did not open: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifications_are_on_until_the_person_switches_them_off() {
        for (all, own, state) in [
            (None, None, State::On),
            (Some(1), None, State::On),
            (Some(1), Some(0), State::Off),
            (Some(0), Some(1), State::Off),
        ] {
            let line = notifications(all, own);
            assert_eq!(line.state, state, "{all:?} {own:?}");
            assert_eq!(line.button.is_some(), state == State::Off);
        }
    }

    #[test]
    fn eva_starts_only_with_her_own_entry_and_while_windows_lets_her() {
        // What Windows 11 writes under StartupApproved for an app that may start and one that may not.
        let (may, may_not): (&[u8], &[u8]) = (&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], &[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let own = "\"C:\\Eva\\eva-tray.exe\" --no-open";
        assert_eq!(start_state(Some("\"c:\\eva\\Eva-Tray.exe\" --no-open"), None, own), State::On);
        assert_eq!(start_state(Some(own), Some(may), own), State::On);
        assert_eq!(start_state(Some(own), Some(may_not), own), State::Off);
        assert_eq!(start_state(Some("\"D:\\Other\\eva-tray.exe\" --no-open"), None, own), State::Off);
        assert_eq!(start_state(None, None, own), State::Off);
    }
}
