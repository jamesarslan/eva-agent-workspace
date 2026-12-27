//! A saved computer that no longer answers where it was: Eva looks for it under its other names.
//!
//! Only OpenSSH decides whether a computer is the right one. Every place is tried with
//! `StrictHostKeyChecking=yes` against the key that is known for this computer, so another
//! computer at a new address is never taken for it.

use std::net::Ipv4Addr;
use std::time::Duration;

use eva_doctor::{Row, Status};
use serde::{Deserialize, Serialize};

use crate::cause::{cause, own_words, refused, Cause};
use crate::host::{CommandError, CommandOutput, MachineHost};
use crate::identity::{explain, shlex_quote, target};
use crate::remote::{LastCheck, RemoteOs, SystemRecord};
use crate::{MachineError, Machines, NO_SSH};

const ONE_TRY: Duration = Duration::from_secs(12);
const MOST: usize = 64 * 1024;
/// The first pause before Eva looks again by herself, and the longest one.
const SOON: u64 = 60;
const RARELY: u64 = 3600;

/// Where a computer answered the last time.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    /// Its IP address then.
    pub address: String,
    /// The name that ssh keeps its key under.
    pub known_as: String,
    /// The fingerprint of its key, checked by ssh.
    pub key: String,
    /// What it calls itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    /// Use the address before the name: the name is slow, or leads there no longer.
    pub first: bool,
    /// The name leads there only over IPv6.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub any_family: bool,
}

/// How long nobody has answered, and when Eva looks again by herself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waits {
    pub tries: u32,
    pub next: u64,
}

impl Waits {
    fn after(self, now: u64) -> Self {
        let pause = SOON.saturating_mul(1 << self.tries.min(10)).min(RARELY);
        Self { tries: self.tries.saturating_add(1), next: now.saturating_add(pause) }
    }
}

/// The id of [`Machines::doctor_row`].
pub const DOCTOR: &str = "computers";

/// What only the person can do about a computer, or what Eva does about it herself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repair {
    /// What is wrong, on which computer, and what to do.
    pub text: String,
    /// The command for this computer that does it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// The person has to do something. Otherwise Eva goes on looking.
    pub yours: bool,
}

/// The reasons that can mean: it is somewhere else now.
pub(crate) fn away(cause: Cause) -> bool {
    matches!(cause, Cause::NoAnswer | Cause::NameNotFound | Cause::SshOff)
}

fn moved(cause: Cause) -> bool {
    away(cause) || matches!(cause, Cause::ChangedKey | Cause::NewKey)
}

/// ssh never got as far as the command, so it is safe to say it again.
pub(crate) fn never_there(stderr: &str) -> bool {
    moved(cause(stderr))
        && ["ssh: connect to host", "Could not resolve hostname", "Host key verification failed"]
            .iter().any(|said| stderr.contains(said))
}

/// The systems on which SSH is switched on in different ways.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum System {
    Windows,
    Mac,
    Linux,
    /// Linux or a Mac.
    Posix,
    Unknown,
}

impl System {
    /// The one this Eva runs on.
    pub fn here() -> Self {
        if cfg!(windows) { Self::Windows } else if cfg!(target_os = "macos") { Self::Mac } else { Self::Linux }
    }

    pub fn of(record: Option<&SystemRecord>) -> Self {
        match record.map(|r| (r.os, r.system.as_deref().unwrap_or_default())) {
            Some((Some(RemoteOs::Windows), _)) => Self::Windows,
            Some((_, system)) if system.starts_with("macOS") => Self::Mac,
            Some((_, system)) if !system.is_empty() => Self::Linux,
            Some((Some(RemoteOs::Posix), _)) => Self::Posix,
            _ => Self::Unknown,
        }
    }

    /// How a person switches SSH on, on the computer `name`. A Windows has no SSH server at first.
    pub fn switch_on(self, name: &str) -> String {
        const MAC: &str = "open System Settings, General, Sharing and switch on Remote Login";
        const LINUX: &str = "run sudo systemctl enable --now sshd (on Ubuntu and Debian: ssh)";
        const WINDOWS: &str = "open Settings, System, Optional features and add OpenSSH Server. Then open PowerShell as administrator and run Start-Service sshd; Set-Service sshd -StartupType Automatic";
        match self {
            Self::Windows => format!("On {name}, {WINDOWS}"),
            Self::Mac => format!("On {name}, {MAC}."),
            Self::Linux => format!("On {name}, {LINUX}."),
            Self::Posix => format!("On {name}: if it runs Linux, {LINUX}. If it is a Mac, {MAC}."),
            Self::Unknown => format!("On {name}: if it runs Linux, {LINUX}. If it is a Mac, {MAC}. If it runs Windows, {WINDOWS}"),
        }
    }
}

/// The host part of `user@host`.
pub(crate) fn host_part(target: &str) -> &str {
    target.rsplit('@').next().unwrap_or(target)
}

/// Names that are asked for in the whole network each time. macOS waits about five seconds for
/// an IPv6 address first.
fn slow(name: &str) -> bool {
    let name = name.strip_prefix('[').and_then(|n| n.split(']').next()).unwrap_or(name);
    name.trim_end_matches('.').to_ascii_lowercase().ends_with(".local")
}

/// What `ssh -v` says about the computer at the other end, once its key was the known one.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Seen {
    pub address: Option<String>,
    pub port: Option<u16>,
    pub known_as: String,
    pub key: String,
}

/// What `ssh -v` itself said after `mark`. Nothing that the other computer can write counts.
pub(crate) fn last_said<'a>(stderr: &'a str, mark: &str) -> Option<&'a str> {
    own_words(stderr).lines().rev().find_map(|l| l.trim().strip_prefix("debug1: ")?.strip_prefix(mark))
}

/// The address and port that ssh went to itself: `Connecting to gpu-box.local [192.0.2.10] port 22.`
pub(crate) fn went_to(stderr: &str) -> Option<(&str, &str)> {
    let own = own_words(stderr);
    let on_the_way = own.contains("debug1: Executing proxy command") || own.contains("(via proxy)");
    last_said(stderr, "Connecting to ").filter(|_| !on_the_way)?.split_once(" [")?.1.split_once("] port ")
}

/// The fingerprint of the key that the computer at the other end showed.
pub(crate) fn key_shown(stderr: &str) -> Option<&str> {
    last_said(stderr, "Server host key: ")?.split_whitespace().nth(1).filter(|k| k.starts_with("SHA256:"))
}

pub(crate) fn seen(stderr: &str) -> Option<Seen> {
    let known_as = last_said(stderr, "Host '")?.split_once("' is known and matches").map(|(name, _)| name)?;
    let key = key_shown(stderr)?;
    let at = went_to(stderr);
    Some(Seen {
        address: at.map(|(address, _)| address.to_owned()),
        port: at.and_then(|(_, port)| port.trim_end_matches('.').parse().ok()),
        known_as: known_as.to_owned(),
        key: key.to_owned(),
    })
}

/// What `ssh -G` knows about the way to a computer.
pub(crate) struct Settings {
    pub user: String,
    pub hostname: String,
    pub known_as: String,
    /// It leads through another computer or program.
    pub on_the_way: bool,
    /// The files with known host keys that ssh reads for it.
    pub lists: Vec<String>,
}

impl Settings {
    fn read(text: &str) -> Self {
        let value = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(' '))
            .map(str::trim).filter(|v| *v != "none").unwrap_or_default();
        let (alias, hostname) = (value("hostkeyalias"), value("hostname"));
        let known_as = match value("port") {
            _ if !alias.is_empty() => alias.to_owned(),
            "" | "22" => hostname.to_owned(),
            port => format!("[{hostname}]:{port}"),
        };
        Self {
            user: value("user").to_owned(),
            hostname: hostname.to_owned(),
            known_as,
            on_the_way: !value("proxyjump").is_empty() || !value("proxycommand").is_empty(),
            lists: ["userknownhostsfile", "globalknownhostsfile"].iter().flat_map(|key| paths(value(key))).collect(),
        }
    }
}

/// The paths in one line of `ssh -G`. It does not mark a blank inside a path, and the home folder of
/// a person on Windows often has one. So a path goes on until something starts another one.
fn paths(line: &str) -> Vec<String> {
    let starts = |word: &str| {
        let word = word.trim_start_matches('"');
        word.starts_with(['/', '~', '\\']) || word.as_bytes().get(1) == Some(&b':')
    };
    let mut all: Vec<String> = Vec::new();
    for word in line.split(' ').filter(|w| !w.is_empty()) {
        match all.last_mut() {
            Some(path) if !starts(word) => path.extend([" ", word]),
            _ => all.push(word.to_owned()),
        }
    }
    all.iter().map(|path| path.trim_matches('"').to_owned()).collect()
}

/// Why nothing could be done on a computer.
pub(crate) fn gone(host: &str, cause: Cause, said: &str) -> MachineError {
    MachineError::Unreachable { message: explain(host, 255, said), cause }
}

fn option(value: String) -> [String; 2] {
    ["-o".to_owned(), value]
}

/// Go to this address, and hold its key against the one that is known under `known_as`.
fn straight(address: &str, known_as: &str) -> Vec<String> {
    [option(format!("HostName={address}")), option(format!("HostKeyAlias={known_as}"))].concat()
}

impl Place {
    /// Both become part of an ssh option.
    fn usable(&self) -> bool {
        self.address.parse::<Ipv4Addr>().is_ok()
            && (1..=255).contains(&self.known_as.len())
            && self.known_as.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-:[]".contains(&b))
    }
}

impl<H: MachineHost> Machines<H> {
    /// How ssh gets to a saved computer: what goes in front of its other options.
    pub(crate) fn way(&self, host: &str) -> Vec<String> {
        let Some(record) = self.system(host) else { return Vec::new() };
        let place = record.place.unwrap_or_default();
        if place.first && place.usable() {
            let mut args = option("ConnectTimeout=4".into()).to_vec();
            args.extend(straight(&place.address, &place.known_as));
            args
        } else if slow(host_part(host)) && !place.any_family {
            option("AddressFamily=inet".into()).to_vec()
        } else {
            Vec::new()
        }
    }

    /// Where a computer answers instead of at its saved address, for its card. A name in the
    /// network always stands for an address, so that is nothing to tell.
    pub fn now_at(&self, host: &str) -> Option<String> {
        let place = self.system(host)?.place.filter(|p| p.first && p.usable())?;
        (place.address != host_part(host) && !slow(host_part(host))).then_some(place.address)
    }

    /// Keep what a connection that worked said about the way there.
    pub(crate) fn learn(&self, host: &str, stderr: &str, first: Option<bool>) {
        let Some(seen) = seen(stderr) else { return };
        let record = self.system(host).unwrap_or_default();
        let old = record.place.clone().unwrap_or_default();
        let slow = slow(host_part(host)) || slow(&seen.known_as);
        let mut place = Place {
            address: seen.address.unwrap_or_default(),
            known_as: seen.known_as,
            key: seen.key,
            hostname: old.hostname,
            first: false,
            any_family: old.any_family,
        };
        place.first = (slow || first.unwrap_or(old.first)) && place.usable();
        if record.place.as_ref() != Some(&place) {
            let _ = self.mutate_system(host, false, |rec| rec.place = Some(place));
        }
    }

    /// Keep the name that the computer gave itself, to look for it under that name later.
    pub(crate) fn learn_name(&self, host: &str, told: &str) {
        let name = told.trim().split('.').next().unwrap_or_default().to_ascii_lowercase();
        if name.len() > 63 || name == "localhost" || name.contains('@') || target(&name).is_err() {
            return;
        }
        let known = self.system(host).and_then(|r| r.place);
        if known.as_ref().is_some_and(|p| p.hostname.as_deref() != Some(&name)) {
            let _ = self.mutate_system(host, false, |rec| {
                if let Some(place) = &mut rec.place {
                    place.hostname = Some(name);
                }
            });
        }
    }

    /// The settings of ssh for a computer, without the way that Eva found herself.
    pub(crate) fn settings(&self, host: &str, port: Option<u16>) -> Result<Settings, MachineError> {
        let mut args = self.args_by(host, false, false, &[])?;
        if let Some(port) = port.filter(|_| self.port(host).is_none()) {
            args.extend(["-p".into(), port.to_string()]);
        }
        args.extend(["-G".into(), host.to_owned()]);
        let out = self.host.run_capped(&args, None, ONE_TRY, MOST).map_err(|e| match e {
            CommandError::NotFound => MachineError::Message(NO_SSH.into()),
            _ => MachineError::Message("The settings of ssh could not be read.".into()),
        })?;
        Ok(Settings::read(&String::from_utf8_lossy(&out.stdout)))
    }

    /// Knock at one place. `Ok` when the right computer is there, also when it takes no key.
    pub(crate) fn knock_at(&self, host: &str, way: &[String]) -> Result<CommandOutput, (Cause, String)> {
        let args = self.args_by(host, false, false, way).map(|mut args| {
            args.extend(["-v", "-T", "-o", "ControlPath=none", host, "exit"].map(String::from));
            args
        });
        let out = match args.map(|args| self.host.run_capped(&args, None, ONE_TRY, MOST)) {
            Ok(Ok(out)) => out,
            Ok(Err(CommandError::NotFound)) => return Err((Cause::NoSsh, String::new())),
            _ => return Err((Cause::NoAnswer, "timed out".into())),
        };
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        match cause(&said) {
            _ if out.exit_code != 255 => Ok(out),
            _ if refused(&said) => Ok(out),
            why => Err((why, said)),
        }
    }

    /// Look for a computer that does not answer. `Ok` when it was found and the way there is
    /// kept, else why its own name does not lead there and what ssh said, when that is known now.
    pub(crate) fn look_for(&self, host: &str) -> Result<(), Option<(Cause, String)>> {
        let Some(place) = self.system(host).and_then(|r| r.place) else { return Err(None) };
        let settings = self.settings(host, None).map_err(|_| None)?;
        if settings.on_the_way {
            return Err(None);
        }
        let known_as = if place.known_as.is_empty() { settings.known_as.clone() } else { place.known_as.clone() };
        let name = settings.hostname.as_str();
        let label = self.labels().remove(host).unwrap_or_default();
        let mut places: Vec<(Vec<String>, bool)> = Vec::new();
        // Its own name first. The person may have set it right in the meantime.
        if slow(name) {
            places.push((option("AddressFamily=inet".into()).to_vec(), false));
        }
        places.push((Vec::new(), false));
        let mut names = vec![place.address.clone()];
        for called in [place.hostname.as_deref().unwrap_or_default(), &label] {
            if !called.contains('.') {
                names.push(format!("{called}.local"));
            }
            names.push(called.to_owned());
        }
        let mut tried = vec![name.to_owned()];
        for name in names {
            let fits = !name.contains('@') && target(&name).is_ok() && !name.starts_with("127.");
            if fits && !tried.iter().any(|t| t.eq_ignore_ascii_case(&name)) {
                places.push((straight(&name, &known_as), true));
                tried.push(name);
            }
        }
        let (mut own, mut changed) = (None, None);
        for (way, elsewhere) in places {
            // An address can go to another computer, and the person can call it like another one.
            // The name that it gave itself is its own.
            let itself = place.hostname.as_deref().is_some_and(|own| way.iter()
                .find_map(|w| w.strip_prefix("HostName=")).is_some_and(|n| n.strip_suffix(".local").unwrap_or(n) == own));
            match self.knock_at(host, &way) {
                Ok(out) => {
                    let any_family = way.is_empty() && slow(name);
                    let _ = self.mutate_system(host, false, |rec| {
                        if let Some(place) = &mut rec.place {
                            (place.first, place.any_family) = (false, any_family);
                        }
                    });
                    self.learn(host, &String::from_utf8_lossy(&out.stderr), Some(elsewhere));
                    return Ok(());
                }
                Err((why, said)) if !elsewhere => {
                    own = Some((why, said));
                }
                Err((Cause::ChangedKey, said)) if itself => changed = Some(said),
                Err(_) => {}
            }
        }
        // The address belongs to nobody or to another computer now. Its name is asked again.
        if place.first {
            let _ = self.mutate_system(host, false, |rec| {
                if let Some(place) = &mut rec.place {
                    place.first = false;
                }
            });
        }
        if let Some(said) = changed {
            return Err(Some((Cause::ChangedKey, said)));
        }
        let (mut why, mut said) = own.ok_or(None)?;
        // It has moved before, so whoever has the saved address now says nothing about it.
        if why == Cause::ChangedKey && place.usable() && place.address != name && name.parse::<Ipv4Addr>().is_ok() {
            (why, said) = (Cause::NoAnswer, format!("ssh: connect to host {name}: Operation timed out"));
        }
        Err(Some((why, said)))
    }

    /// Run something that needs the computer. When it is not where it was, look for it once.
    pub(crate) fn finding<T>(
        &self,
        host: &str,
        run: impl Fn() -> Result<T, MachineError>,
    ) -> Result<T, MachineError> {
        let missed = match run() {
            Err(missed) if missed.cause().is_some_and(moved) => missed,
            done => return done,
        };
        match self.look_for(host) {
            Ok(()) => run(),
            Err(Some((why, said))) => Err(gone(host, why, &said)),
            Err(None) => Err(missed),
        }
    }

    /// Whether it is time to look for a computer again, when nobody asked for that.
    pub(crate) fn may_look(&self, host: &str) -> bool {
        self.system(host).and_then(|r| r.waits).is_none_or(|w| self.host.now_unix_secs() >= w.next)
    }

    /// Write down that a computer could not be reached, and when Eva looks for it again.
    pub(crate) fn note_missed(&self, host: &str, missed: &MachineError) {
        let now = self.host.now_unix_secs();
        let cause = missed.cause();
        let _ = self.mutate_system(host, true, |rec| {
            rec.last_check = Some(LastCheck {
                reachable: false,
                kex_algorithm: None,
                pq_kex: false,
                error: Some(missed.message().to_owned()),
                cause,
                checked: now,
            });
            rec.waits = cause.is_some_and(away).then(|| rec.waits.unwrap_or_default().after(now));
        });
    }

    /// The computers that did not answer and may be back. Eva checks these again by herself.
    /// One that refused a key or shows another one waits for the person.
    pub fn due(&self) -> Vec<String> {
        let (saved, now) = (self.labels(), self.host.now_unix_secs());
        self.systems().into_iter()
            .filter(|(host, rec)| saved.contains_key(host)
                && rec.last_check.as_ref().is_some_and(|c| !c.reachable && c.cause.is_some_and(away))
                && rec.waits.is_none_or(|w| now >= w.next))
            .map(|(host, _)| host).collect()
    }

    /// A saved computer that Eva has never signed in to.
    fn never_checked(&self, host: &str) -> Option<Repair> {
        let name = self.labels().remove(host)?;
        self.last_check(host).is_none().then(|| Repair {
            text: format!("Eva on this computer has not signed in to {name} yet."),
            command: Some(format!("eva machines pair {}", shlex_quote(&name))),
            yours: true,
        })
    }

    /// What is wrong with a saved computer after its last check, in one sentence.
    pub fn repair(&self, host: &str) -> Option<Repair> {
        let record = self.system(host)?;
        let check = record.last_check.as_ref().filter(|c| !c.reachable)?;
        let name = self.labels().remove(host)?;
        let pair = Some(format!("eva machines pair {}", shlex_quote(&name)));
        let (text, command, yours) = match check.cause.unwrap_or(Cause::Other) {
            Cause::SignIn => (format!("{name} does not take Eva's key. Sign in again on this computer."), pair, true),
            Cause::NewKey => (format!("Eva on this computer has not signed in to {name} yet. Sign in there and compare its key."), pair, true),
            Cause::ChangedKey => (format!("{name} shows another key than before. It can be another computer, or its system was installed again. Sign in again on this computer to see what to do."), pair, true),
            Cause::SshOff => (format!("{name} is on, but SSH is switched off there. {}", System::of(Some(&record)).switch_on(&name)), None, true),
            Cause::NoAnswer | Cause::NameNotFound => (format!("{name} does not answer. Check that it is on, awake and in the same network, and that a firewall there lets SSH in. Eva looks for it again by herself."), None, false),
            Cause::Paused => (format!("{name} takes no connections from this computer for a moment, because sign-ins failed. Check it again in a minute."), Some(format!("eva machines check {}", shlex_quote(&name))), true),
            Cause::NoSsh => (NO_SSH.to_owned(), None, true),
            Cause::Other => (format!("Eva could not check {name}. {}", check.error.as_deref().unwrap_or_default()).trim_end().to_owned(), Some(format!("eva machines check {}", shlex_quote(&name))), true),
        };
        Some(Repair { text, command, yours })
    }

    /// The row of `eva doctor` about the saved computers, as of their last checks. Asks none of them.
    pub fn doctor_row(&self) -> Row {
        let row = |status, detail: String, fix: String| Row::new(DOCTOR, "Your computers", status, detail, fix);
        let saved = self.list();
        let wrong: Vec<_> = saved.iter().filter_map(|m| {
            Some((&m.label, self.never_checked(&m.target).or_else(|| self.repair(&m.target))?))
        }).collect();
        let texts = |yours| wrong.iter().filter(|(_, r)| r.yours == yours).map(|(_, r)| r.text.as_str()).collect::<Vec<_>>().join(" ");
        if let Some((name, first)) = wrong.iter().find(|(_, r)| r.yours) {
            return row(Status::Warn, texts(true), match &first.command {
                Some(command) => format!("Run: {command}"),
                None => format!("Then run: eva machines check {}", shlex_quote(name)),
            });
        }
        match saved.len() {
            0 => row(Status::Skip, "No other computer is saved.".into(), String::new()),
            _ if !wrong.is_empty() => row(Status::Ok, texts(false), String::new()),
            n => row(Status::Ok, format!("{n} saved. No problem is known."), String::new()),
        }
    }
}

#[cfg(test)]
mod tests;
