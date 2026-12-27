//! Linux. Nothing asks for permission there. What can be missing is a program or a service.
use std::process::{Command, Stdio};

use eva_setup::{AutostartStatus, RealHost, SetupHost, SetupOptions, StepId};

use crate::{unknown, Permission, State};

const UNIT: &str = "eva-d.service";

pub(crate) fn list() -> Vec<Permission> {
    let host = RealHost::new();
    let unit = unit(&host);
    let mut lines = vec![notifications(
        said("notify-send", &["--version"]).is_some(),
        said("busctl", &["--user", "list", "--no-legend"]).as_deref(),
    )];
    lines.extend(autostart(said("systemctl", &["--user", "is-enabled", &unit]).as_deref()));
    let person = std::env::var("USER").ok().or_else(|| said("id", &["-un"])).unwrap_or_default();
    lines.extend(linger(said("loginctl", &["show-user", person.trim(), "-p", "Linger"]).as_deref()));
    lines.sort_by_key(|line| !line.needed);
    lines
}

pub(crate) fn ask(id: &str) -> Result<(), String> {
    match id {
        "autostart" => start_with_the_computer(),
        "notifications" | "linger" => Err("Only you can change this, in a terminal.".into()),
        other => Err(unknown(other)),
    }
}

/// The same step as in `eva setup`.
fn start_with_the_computer() -> Result<(), String> {
    let host = RealHost::new();
    let program = std::env::current_exe().map_err(|e| format!("Eva could not find her own program: {e}"))?;
    let options = SetupOptions::new(eva_setup::own_data_dir(&host.home_dir()), program);
    let mut plan = eva_setup::plan_setup(&host, &options);
    plan.steps.retain(|step| step.id == StepId::AutoStart);
    let report = eva_setup::apply(&host, &plan);
    if report.all_ok() {
        return Ok(());
    }
    Err(report.results.into_iter().map(|step| step.detail).collect::<Vec<_>>().join(" "))
}

/// The unit that starts this Eva, or the usual one, which a package may have brought.
fn unit(host: &RealHost) -> String {
    match eva_setup::autostart_status_for(host, &eva_setup::own_data_dir(&host.home_dir())) {
        AutostartStatus::Owned { unit_name, .. } => unit_name,
        _ => UNIT.into(),
    }
}

/// `names` are the services on the session's bus, also those that start when somebody needs them.
fn notifications(sender: bool, names: Option<&str>) -> Permission {
    let desktop = names.map(|names| {
        names.lines().any(|line| line.split_whitespace().next() == Some("org.freedesktop.Notifications"))
    });
    let (state, why) = match (desktop, sender) {
        (Some(true), true) => (State::On, "Eva tells you when a routine is done or an agent needs you."),
        (Some(false), _) => (State::Off, "This computer has no desktop that shows notifications. Eva's pages and your phone still show what happened."),
        (_, false) => (State::Off, "The program notify-send is missing. Install the package libnotify (Fedora) or libnotify-bin (Debian, Ubuntu)."),
        (None, true) => (State::Unknown, "Eva tells you when a routine is done or an agent needs you."),
    };
    Permission { id: "notifications", name: "Notifications", why, state, needed: desktop == Some(true), button: None }
}

/// `None` where no systemd runs for the person, as in most containers.
fn autostart(enabled: Option<&str>) -> Option<Permission> {
    let state = match enabled?.trim() {
        "" => return None,
        "enabled" | "enabled-runtime" | "linked" => State::On,
        _ => State::Off,
    };
    Some(Permission {
        id: "autostart",
        name: "Start when you sign in",
        why: "Routines run and messages arrive without you opening Eva first.",
        state,
        needed: true,
        button: (state != State::On).then_some("Turn on"),
    })
}

fn linger(answer: Option<&str>) -> Option<Permission> {
    let state = match answer?.trim().strip_prefix("Linger=")? {
        "yes" => State::On,
        "no" => State::Off,
        _ => State::Unknown,
    };
    Some(Permission {
        id: "linger",
        name: "Keep running after you sign out",
        why: match state {
            State::On => "Eva works on when nobody is signed in.",
            _ => "Eva stops when you sign out. To change that, run in a terminal: loginctl enable-linger",
        },
        state,
        needed: false,
        button: None,
    })
}

/// What a program writes, or `None` when it is missing or writes nothing.
/// `systemctl is-enabled` ends with an error for "disabled", so the words count and not the number.
fn said(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    (!text.trim().is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifications_need_a_desktop_and_the_program_that_sends_them() {
        let running = "org.freedesktop.Notifications                1412409 gjs             user :1.1745       user@1000.service  -    -\n";
        let sleeping = "org.freedesktop.Notifications                -       -               -    (activatable) -                  -    -\n";
        let none = "org.freedesktop.DBus                         1       systemd         user :1.0          -                  -    -\n";
        for names in [running, sleeping] {
            assert_eq!(notifications(true, Some(names)).state, State::On);
            let missing = notifications(false, Some(names));
            assert!(missing.state == State::Off && missing.needed && missing.why.contains("libnotify-bin"));
        }
        // On a server nothing is missing that the person could want.
        let server = notifications(true, Some(none));
        assert!(server.state == State::Off && !server.needed && server.why.contains("no desktop"));
        assert_eq!(notifications(true, None).state, State::Unknown);
    }

    #[test]
    fn starting_and_staying_are_read_from_what_systemd_says() {
        let line = autostart(Some("enabled\n")).unwrap();
        assert!(line.state == State::On && line.button.is_none());
        for off in ["disabled\n", "not-found\n", "masked\n"] {
            let line = autostart(Some(off)).unwrap();
            assert!(line.state == State::Off && line.button == Some("Turn on"), "{off}");
        }
        assert_eq!(autostart(None), None);

        assert_eq!(linger(Some("Linger=yes\n")).unwrap().state, State::On);
        let off = linger(Some("Linger=no\n")).unwrap();
        assert!(off.state == State::Off && off.button.is_none() && !off.needed);
        assert!(off.why.ends_with("loginctl enable-linger") && !off.why.contains("sudo"));
        assert_eq!(linger(None), None);
    }
}
