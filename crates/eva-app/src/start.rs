//! What the app shows before Eva's own pages: moving into Applications, the first setup, an Eva
//! that is there already, and one that does not answer. Usually nothing of it is needed.
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use eva_setup::{apply, plan_setup, system_service_restart_for, system_service_start_for, SetupHost, SetupOptions, StepId, StepOutcome};
use serde::{Deserialize, Serialize};

use crate::found::{Fit, Found, Mac};
use crate::home::{self, Address};
use crate::{programs, VERSION};

/// One page with at most two buttons. The words are complete here, the page only draws them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Page {
    pub title: String,
    pub text: String,
    pub rows: Vec<Row>,
    pub main: Option<Button>,
    pub other: Option<Button>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Row {
    pub title: &'static str,
    pub text: String,
    /// The person can switch it. The value comes back with the main button.
    pub switch: Option<&'static str>,
    pub on: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Button {
    pub label: &'static str,
    pub does: Does,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Does {
    /// The page is there and wants its words.
    Ready,
    Move,
    SetUp,
    Update,
    Open,
    /// Start the Eva of another computer there.
    Start,
    Quit,
}

/// What a press on the page sends.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Press {
    pub does: Does,
    #[serde(default)]
    pub start_at_sign_in: bool,
    #[serde(default)]
    pub terminal: bool,
}

pub(crate) fn button(label: &'static str, does: Does) -> Option<Button> {
    Some(Button { label, does })
}

fn row(title: &'static str, text: impl Into<String>) -> Row {
    Row { title, text: text.into(), ..Row::default() }
}

/// Which page comes first. `None` opens Eva at once. `new_here` is true as long as this app has
/// not opened this data folder.
pub fn first(data: &Path, own: &Path, found: &Found, fit: &Fit, new_here: bool, must_move: bool) -> Option<Page> {
    if must_move {
        return Some(Page {
            title: "Move Eva into Applications".into(),
            text: "From there Eva can start when you sign in and show notifications.".into(),
            main: button("Move and open", Does::Move),
            other: button("Quit", Does::Quit),
            ..Page::default()
        });
    }
    let folder = row("Your data", format!("{}. Chats, settings and your sign-in stay on this Mac.", data.display()));
    if !found.data {
        let programs = if found.daemon(own).starts_with(own) { "Inside this app. Nothing else is installed.".into() } else { theirs(found, own) };
        return Some(Page {
            title: "Welcome to Eva".into(),
            text: "One press sets her up. Permissions come next.".into(),
            rows: vec![
                row("Programs", programs),
                folder,
                row("When Eva asks", "Before risky steps and before anything leaves this Mac. Ordinary work in a project runs. You can change it any time."),
                Row { switch: Some("start_at_sign_in"), on: true, ..row("Start when you sign in", "Routines and messages from your phone work without opening Eva.") },
                Row { switch: Some("terminal"), ..row("Use eva in the terminal", "Puts links to the programs into ~/.local/bin.") },
            ],
            main: button("Set up Eva", Does::SetUp),
            other: None,
        });
    }
    match fit {
        Fit::Older(version, folder) => Some(Page {
            title: "Eva on this Mac is older".into(),
            text: format!("She is version {version}, this app is {VERSION}. {} Work that runs right now ends.", match folder {
                Some(folder) => format!("The update replaces the programs in {} and keeps the old ones as .previous.", folder.display()),
                None => "A restart brings her up to date.".into(),
            }),
            main: button(if folder.is_some() { "Update Eva" } else { "Restart Eva" }, Does::Update),
            other: button("Not now", Does::Open),
            ..Page::default()
        }),
        Fit::Newer(version) => Some(Page {
            title: "This app is older than Eva".into(),
            text: format!("Eva on this Mac is version {version}, this app is {VERSION}. Get the newer app where you got this one. Until then her programs stay as they are."),
            main: button("Open Eva", Does::Open),
            ..Page::default()
        }),
        Fit::Same if new_here => Some(Page {
            title: "Eva is already on this Mac".into(),
            text: "This app uses her as she is. Nothing is moved or set up twice.".into(),
            rows: vec![
                row("Programs", theirs(found, own)),
                folder,
                row("Start when you sign in", if found.service.is_some() { "On" } else { "Off. You can turn it on next." }),
            ],
            main: button("Open Eva", Does::Open),
            other: None,
        }),
        Fit::Same => None,
    }
}

fn theirs(found: &Found, own: &Path) -> String {
    let daemon = found.daemon(own);
    if daemon.starts_with(own) { "Inside this app.".into() } else { format!("The ones in {}.", daemon.parent().unwrap_or(&daemon).display()) }
}

/// Eva did not come up, or something went wrong before that.
pub fn stopped(title: &str, reason: &str) -> Page {
    Page {
        title: title.into(),
        text: reason.into(),
        main: button("Try again", Does::Open),
        other: button("Quit", Does::Quit),
        ..Page::default()
    }
}

/// Do what the first page said, with the same plan as `eva setup`.
pub fn set_up(host: &dyn SetupHost, data: &Path, own: &Path, found: &Found, press: Press) -> Result<(), String> {
    let usual = eva_worklevel::usual(data);
    let mut options = SetupOptions::new(data, found.daemon(own));
    options.install_autostart = press.start_at_sign_in;
    let mut plan = plan_setup(host, &options);
    // The health check belongs to the page that comes next.
    plan.steps.retain(|step| step.id != StepId::DoctorCheck);
    let report = apply(host, &plan);
    if let Some(failed) = report.results.iter().find(|step| step.outcome == StepOutcome::Failed) {
        return Err(failed.detail.clone());
    }
    if eva_worklevel::read(data).is_ok_and(|now| now.set_at.is_none()) {
        eva_worklevel::set(data, usual, eva_worklevel::SetFrom::Setup).map_err(|e| e.to_string())?;
    }
    if press.terminal {
        programs::link(own, &host.home_dir().join(".local/bin")).map_err(|e| format!("Eva could not put links into ~/.local/bin: {e}"))?;
    }
    Ok(())
}

/// Start the Eva that belongs here and wait until she answers. The program that the app itself
/// started comes back, so that quitting the app can end it.
pub fn bring_up(host: &Mac, data: &Path, own: &Path, address: &Address) -> Result<Option<Child>, String> {
    if home::version_running(address).is_some() {
        return known(data, address).map(|()| None);
    }
    let found = Found::look(host, data, address, own);
    let mut child = None;
    if found.service.is_some() && !host.is_test() {
        // launchd also says no when it has started her already, so the answer below decides.
        let _ = system_service_start_for(host, data, None);
    } else {
        let daemon = found.daemon(own);
        let started = Command::new(&daemon).arg("--home").arg(data).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        child = Some(started.map_err(|e| format!("{} could not start: {e}", daemon.display()))?);
    }
    for _ in 0..100 {
        std::thread::sleep(Duration::from_millis(200));
        if home::version_running(address).is_some() {
            return known(data, address).map(|()| child);
        }
    }
    if let Some(mut child) = child {
        let _ = child.kill();
        let _ = child.wait();
    }
    Err("Her background service did not answer. In the terminal, eva doctor says what is wrong.".into())
}

/// Another Eva may listen on the port. She does not know the sign-in of this data folder.
fn known(data: &Path, address: &Address) -> Result<(), String> {
    let token = home::token(data).ok_or_else(|| format!("There is no sign-in in {}. eva setup makes one.", data.display()))?;
    home::get(address, &token, "/api/this-computer/waiting").or_else(|| home::get(address, &token, "/api/today")).map(|_| ())
        .ok_or_else(|| format!("Another Eva answers at {}. She does not use {}.", address.short(), data.display()))
}

/// Replace older programs where the person has them, then start her again.
pub fn update(host: &dyn SetupHost, data: &Path, own: &Path, found: &Found, fit: &Fit) -> Result<(), String> {
    if let Fit::Older(_, Some(folder)) = fit {
        programs::replace(own, folder).map_err(|e| format!("Eva could not replace the programs in {}: {e}", folder.display()))?;
    }
    if found.running.is_none() {
        return Ok(());
    }
    system_service_restart_for(host, data, None).map(|_| ())
        .map_err(|_| "The programs are up to date, but the old Eva still runs. Quit her where you started her, then try again.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::found::tests::Mac as Stranger;

    const OWN: &str = "/Applications/Eva.app/Contents/MacOS";

    fn page(found: Found, fit: Fit, new_here: bool, must_move: bool) -> Option<Page> {
        first(Path::new("/home/user/.eva-runtime"), Path::new(OWN), &found, &fit, new_here, must_move)
    }

    #[test]
    fn a_page_comes_only_when_something_is_to_be_decided() {
        let there = || Found { data: true, ..Found::default() };
        assert_eq!(page(there(), Fit::Same, false, false), None);
        let main = |page: Option<Page>| page.and_then(|page| page.main).map(|button| button.does);
        assert_eq!(main(page(there(), Fit::Same, false, true)), Some(Does::Move));
        assert_eq!(main(page(Found::default(), Fit::Same, true, false)), Some(Does::SetUp));
        assert_eq!(main(page(there(), Fit::Same, true, false)), Some(Does::Open));
        assert_eq!(main(page(there(), Fit::Newer("9.0.0".into()), false, false)), Some(Does::Open));
        let old = page(there(), Fit::Older("0.1.0".into(), Some("/home/user/.local/bin".into())), false, false).unwrap();
        assert!(old.text.contains("0.1.0") && old.text.contains("/home/user/.local/bin") && old.text.contains(".previous"), "{}", old.text);
        assert_eq!(old.main.unwrap().label, "Update Eva");
    }

    #[test]
    fn it_says_whose_programs_are_used() {
        let found = Found { data: true, service: Some("/home/user/.local/bin/eva-d".into()), ..Found::default() };
        let rows = page(found, Fit::Same, true, false).unwrap().rows;
        assert_eq!(rows[0].text, "The ones in /home/user/.local/bin.");
        assert_eq!(rows[2].text, "On");
        assert!(rows.iter().all(|row| row.switch.is_none()));
    }

    #[cfg(unix)]
    #[test]
    fn the_first_setup_makes_the_folder_and_the_entry_once() {
        let mac = Stranger::new();
        let (data, own) = (mac.home_dir().join("data"), mac.home_dir().join("Eva.app/Contents/MacOS"));
        let press = Press { does: Does::SetUp, start_at_sign_in: true, terminal: false };
        set_up(&mac, &data, &own, &Found::default(), press).unwrap();
        assert!(data.join("eva.toml").is_file() && home::token(&data).is_some());
        let entry = std::fs::read_to_string(eva_setup::launchd_plist_path(&mac.home_dir())).unwrap();
        assert!(entry.contains("Eva.app/Contents/MacOS/eva-d"), "{entry}");
        assert_eq!(eva_worklevel::current_level(&data), eva_worklevel::WorkLevel::Balanced);
        let first_token = home::token(&data);
        set_up(&mac, &data, &own, &Found::default(), press).unwrap();
        assert_eq!(home::token(&data), first_token);
        assert_eq!(std::fs::read_dir(mac.home_dir().join("Library/LaunchAgents")).unwrap().count(), 1);
        assert!(!mac.home_dir().join(".local").exists());
    }

    #[cfg(unix)]
    #[test]
    fn an_update_restarts_only_an_eva_that_runs() {
        let mac = Stranger::new();
        let (data, own, theirs) = (mac.home_dir().join("data"), mac.home_dir().join("Eva.app/Contents/MacOS"), mac.home_dir().join(".local/bin"));
        for name in programs::PROGRAMS {
            mac.write_file(&own.join(name), "new", false).unwrap();
            mac.write_file(&theirs.join(name), "old", false).unwrap();
        }
        let fit = Fit::Older("0.1.0".into(), Some(theirs.clone()));
        let mut found = Found { data: true, terminal: Some(theirs.join("eva-d")), ..Found::default() };
        update(&mac, &data, &own, &found, &fit).unwrap();
        assert_eq!(std::fs::read_to_string(theirs.join("eva-d.previous")).unwrap(), "old");
        assert!(mac.ran.borrow().is_empty());
        // She runs, but nobody here started her.
        found.running = Some("0.1.0".into());
        assert!(update(&mac, &data, &own, &found, &fit).unwrap_err().contains("still runs"));
    }

    #[cfg(unix)]
    #[test]
    fn without_the_switch_nothing_is_registered() {
        let mac = Stranger::new();
        let own = mac.home_dir().join("Eva.app/Contents/MacOS");
        let press = Press { does: Does::SetUp, start_at_sign_in: false, terminal: true };
        set_up(&mac, &mac.home_dir().join("data"), &own, &Found::default(), press).unwrap();
        assert!(!mac.home_dir().join("Library").exists());
        assert!(mac.ran.borrow().iter().all(|ran| !ran.contains("launchctl")), "{:?}", mac.ran.borrow());
        #[cfg(unix)]
        assert_eq!(std::fs::read_link(mac.home_dir().join(".local/bin/eva")).unwrap(), own.join("eva"));
    }
}
