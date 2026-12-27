//! Sign in to a computer for the first time, or again, without a terminal.
//!
//! The order is the point: first the keys that already work, then the key of the other computer
//! for the person to compare, and only then a password. OpenSSH does all of the signing in.
//!
//! For a computer that is saved already, one yes is enough when the person's own keys work there,
//! or when another saved computer with Eva reaches it: Eva's key goes there over that sign-in.

pub mod introduce;

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::Serialize;

use self::introduce::Helper;
use crate::address::{address, usable_label, Address};
use crate::askpass::{Question, Secret, Try, Who};
use crate::cause::{cause, methods, old_key, on_the_way, speaks_windows, Cause};
use crate::heal::{host_part, key_shown, never_there, went_to, System};
use crate::host::{CommandError, CommandOutput, MachineHost};
use crate::identity::{
    for_any_shell, posix_pairing_line, quoted_path, sha256_prefix16, shlex_quote, win_pairing_line, Pasted, KNOWN_HOSTS,
};
use crate::remote::{is_windows_output, RemoteOs, WIN_DETECT};
use crate::{MachineError, Machines, NO_SSH, PQ_KEX_OPTION};

const ANSWER: Duration = Duration::from_secs(20);
const MOST: usize = 64 * 1024;

/// What the person has agreed to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Yes<'a> {
    #[default]
    No,
    /// Said before Eva asked. It covers her key, on whatever way there is, and never a new host key.
    Before,
    /// To the one question with this [`Outcome::stamp`].
    To(&'a str),
}

/// What the person wrote, and what they have said yes to so far.
#[derive(Default)]
pub struct Request<'a> {
    pub address: &'a str,
    pub user: &'a str,
    /// Empty: the other computer's own name is used.
    pub name: &'a str,
    /// Sign in again to a computer that is saved under this address.
    pub again: bool,
    /// The fingerprint the person compared and said yes to.
    pub confirmed: Option<&'a str>,
    pub password: Option<Secret>,
    /// Show the line to paste there, instead of asking for a password.
    pub line: bool,
    /// Eva's own program, which carries the questions of ssh.
    pub helper: Option<&'a Path>,
    /// What this computer is called, so that no text leaves open which one is meant.
    pub here: &'a str,
    /// Whether Eva may add her own key over a sign-in that works.
    pub yes: Yes<'a>,
    /// The line may have been pasted: look only whether Eva's key works now.
    pub pasted: bool,
    /// ssh may ask for the password itself, in the terminal this runs in.
    pub terminal: bool,
    /// Tells the person something before ssh asks them there.
    pub tell: Option<&'a dyn Fn(&str)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Connected,
    /// A sign-in works, and Eva may add her own key over it after one yes.
    AddKey,
    /// The key of the other computer has to be compared first.
    NewKey,
    ChangedKey,
    /// It refuses the keys of this computer. A password can be tried.
    SignIn,
    WrongPassword,
    /// No password works there. The line has to be pasted.
    Line,
    NoAnswer,
    SshOff,
    NameNotFound,
    NoSsh,
    /// It takes no connection from here for a while.
    Paused,
    Failed,
}

/// Where the sign-in stands, and what to do next.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Outcome {
    pub state: State,
    pub text: String,
    pub target: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    /// A command for the person: to compare the key there, or to forget the old key here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// The line that adds Eva's key, to paste on the other computer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    /// What to do there, one after the other.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<String>,
    /// How the line gets to the other computer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub carry: Option<String>,
    /// For somebody who has waited in vain.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub later: Option<String>,
    /// Names the question of [`State::AddKey`]: the way, who helps and the key of that computer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stamp: Option<String>,
    /// The computer to paste it on, and the program to paste it into.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub program: Option<&'static str>,
    /// The other saved computer that can add Eva's key there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub through: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub windows: Option<bool>,
    /// The password went to the other computer in this step.
    #[serde(skip)]
    pub password_sent: bool,
}

impl Outcome {
    fn then(self, steps: Vec<String>) -> Self {
        Self { steps, ..self }
    }
}

/// The computer at the other end of this attempt.
struct There {
    target: String,
    port: Option<u16>,
    suggested: String,
    saved: bool,
    /// What the person calls it, when it is saved.
    label: Option<String>,
    /// What this computer is called.
    here: String,
}

impl There {
    /// What people call it: its name here, or its address without the user name.
    fn place(&self) -> &str {
        self.label.as_deref().unwrap_or_else(|| host_part(&self.target))
    }

    /// This computer, also when nobody said its name.
    fn this(&self) -> String {
        if self.here.is_empty() { "this computer".into() } else { format!("this computer ({})", self.here) }
    }

    /// Ask whether Eva may add her key. The yes counts only for this way and this host key.
    fn asks(&self, way: &[&str], print: &str, windows: bool, text: String) -> Outcome {
        let mut ask = self.says(State::AddKey, text);
        ask.stamp = Some(sha256_prefix16(serde_json::json!([self.target, way, print]).to_string().as_bytes()));
        ask.windows = Some(windows);
        ask
    }

    fn says(&self, state: State, text: impl Into<String>) -> Outcome {
        Outcome {
            state,
            text: text.into(),
            target: self.target.clone(),
            user: None,
            fingerprint: None,
            command: None,
            line: None,
            steps: Vec::new(),
            carry: None,
            later: None,
            stamp: None,
            on: None,
            program: None,
            through: None,
            windows: None,
            password_sent: false,
        }
    }
}

/// Which list of keys has to know the other computer.
#[derive(Clone, Copy)]
enum Known<'a> {
    /// The lists ssh reads anyway, and Eva's own.
    Usual,
    /// Only this file, with the one key the person said yes to.
    Only(&'a Path),
}

struct HostKey {
    fingerprint: String,
    /// `ed25519`, `ecdsa` or `rsa`.
    kind: String,
    windows: bool,
    /// What the other computer said to a sign-in without any key or password.
    said: CommandOutput,
}

/// The same attempt without Eva's own key. As soon as ssh is told of one key, it no longer offers
/// the usual ones of the person.
fn persons(args: &[String]) -> Vec<String> {
    let mut left = Vec::new();
    let mut args = args.iter();
    while let Some(word) = args.next() {
        let value = matches!(word.as_str(), "-i" | "-o").then(|| args.next()).flatten();
        if word != "-i" && value.is_none_or(|v| v != "IdentitiesOnly=yes") {
            left.extend(std::iter::once(word).chain(value).cloned());
        }
    }
    left
}

fn option(args: &mut Vec<String>, value: &str) {
    args.extend(["-o".to_owned(), value.to_owned()]);
}

/// Whether this ssh lets a program answer its questions. That came with OpenSSH 8.4.
fn asks_programs(version: &str) -> bool {
    let number = version.split("OpenSSH_").nth(1).unwrap_or_default();
    let number = number.strip_prefix("for_Windows_").unwrap_or(number);
    let mut parts = number.split(|c: char| !c.is_ascii_digit());
    let mut next = || parts.next().and_then(|p| p.parse::<u32>().ok()).unwrap_or(0);
    (next(), next()) >= (8, 4)
}

impl<H: MachineHost> Machines<H> {
    /// One step of the sign-in. Nothing is saved before a key has worked.
    pub fn connect(&self, request: Request<'_>) -> Result<Outcome, MachineError> {
        let there = self.place_of(&request)?;
        let folder = self.folder(&there.target)?;
        let fresh = new_list(&folder);
        let waits = request.pasted;
        let outcome = self.connect_with(&there, request, &fresh);
        let _ = self.host.remove_file(&fresh);
        self.host.remove_empty_dir(&folder);
        if let (true, Ok(done)) = (there.saved, &outcome) {
            self.note(&there.target, done, waits);
        }
        outcome
    }

    /// Write down why there is no sign-in to a saved computer, as a check does. While Eva waits
    /// for the line, she looks often, and nothing new is learned.
    fn note(&self, target: &str, done: &Outcome, waits: bool) {
        let cause = match done.state {
            State::NoAnswer => Cause::NoAnswer,
            State::NameNotFound => Cause::NameNotFound,
            State::SshOff => Cause::SshOff,
            State::Paused => Cause::Paused,
            State::NewKey => Cause::NewKey,
            State::ChangedKey => Cause::ChangedKey,
            State::Line | State::SignIn | State::WrongPassword => Cause::SignIn,
            State::Connected | State::AddKey | State::NoSsh | State::Failed => return,
        };
        if !waits {
            self.note_missed(target, &MachineError::Unreachable { message: done.text.clone(), cause });
        }
    }

    fn place_of(&self, request: &Request<'_>) -> Result<There, MachineError> {
        if request.again {
            let target = request.address.trim();
            let Some(label) = self.labels().remove(target) else {
                return Err(MachineError::Message("That computer is no longer saved.".into()));
            };
            return Ok(There {
                target: target.into(), port: self.port(target), suggested: String::new(), saved: true,
                label: Some(label), here: request.here.trim().into(),
            });
        }
        let Address { target, port, suggested } =
            address(request.address, request.user).map_err(MachineError::Message)?;
        if let Some(name) = self.labels().get(&target) {
            return Err(MachineError::Message(format!(
                "This computer is already here, as {name}."
            )));
        }
        let name = request.name.trim();
        if !name.is_empty() {
            self.free(name, &target)?;
        }
        Ok(There { target, port, suggested, saved: false, label: None, here: request.here.trim().into() })
    }

    fn connect_with(
        &self,
        there: &There,
        request: Request<'_>,
        fresh: &Path,
    ) -> Result<Outcome, MachineError> {
        if request.pasted {
            return self.after_paste(there, &request, fresh);
        }
        let mut known = Known::Usual;
        let mut compared = false;
        let mut first = match self.knock_again(there)? {
            Ok(said) => said,
            Err(outcome) => return Ok(outcome),
        };
        let asks = there.saved && !request.line && request.password.is_none();
        // A changed key ends here, whatever was confirmed before.
        if first.exit_code == 255 && cause(&text(&first.stderr)) == Cause::NewKey {
            let key = match self.host_key(there, fresh)? {
                Ok(key) => key,
                Err(outcome) => return Ok(outcome),
            };
            // The yes to a new key is only the person's, and only to the key they saw.
            if request.confirmed != Some(key.fingerprint.as_str()) {
                let others = if asks { self.known_by(there, &key.fingerprint, went_to(&text(&first.stderr)), true) } else { Vec::new() };
                return self.compare(there, &key, request.confirmed.is_some(), &others);
            }
            if there.saved {
                self.keep(there, fresh)?;
            }
            known = Known::Only(fresh);
            compared = true;
            // With a password at hand the keys were refused a moment ago. An OpenSSH server counts
            // every refusal and soon takes no more connections, so they are not tried again.
            first = if request.password.is_some() && cause(&text(&key.said.stderr)) == Cause::SignIn {
                key.said
            } else {
                match self.knock(there, known)? {
                    Ok(said) => said,
                    Err(outcome) => return Ok(outcome),
                }
            };
        }
        if first.exit_code != 255 {
            let windows = is_windows_output(&text(&first.stdout));
            // It can be Eva's key that worked. Then only that one is offered from now on.
            let own = self.host.file_exists(&self.folder(&there.target)?.join("workbench_ed25519"))
                && self.own_key_works(there, known)?;
            if own || !there.saved {
                return self.arrived(there, request.name, known, windows, own);
            }
            let ask = there.asks(&["own"], key_shown(&text(&first.stderr)).unwrap_or_default(), windows, format!(
                "You can sign in to {place} from {here} already. May Eva add a key of her own for {here} on {place}? Every other key there stays.",
                place = there.place(), here = there.this(),
            ));
            // The yes to the key of that computer said what follows it.
            if !compared && !agreed(request.yes, &ask) {
                self.arrived(there, request.name, known, windows, false)?;
                return Ok(ask);
            }
            return self.add_over(there, known, windows);
        }

        let said = text(&first.stderr);
        let why = cause(&said);
        if why != Cause::SignIn {
            return Ok(self.told(there, why, &said));
        }
        let windows = speaks_windows(&said);
        if let Some(print) = key_shown(&said).filter(|_| asks) {
            if let Some(helper) = self.known_by(there, print, went_to(&said), false).into_iter().find(Helper::fits) {
                return self.through(there, &helper, request.yes, compared, known, windows);
            }
        }
        let who = self.who(there)?;
        let allowed = methods(&said);
        let password = allowed.is_empty()
            || allowed.iter().any(|m| m == "password" || m == "keyboard-interactive");
        if request.line {
            return self.paste(there, &who, windows, "");
        }
        if !password {
            return self.paste(there, &who, windows, &format!("{} takes no passwords.", there.place()));
        }
        if request.terminal {
            // Few people know the password of their Windows account, and its PIN never works here.
            return if windows { self.paste(there, &who, windows, "") } else { self.ask_here(there, &who, known, request.tell) };
        }
        if !self.host.can_ask() || !self.programs_may_answer()? {
            return self.paste(there, &who, windows, &no_password_here(there, windows));
        }
        let (Some(secret), Some(helper)) = (request.password, request.helper) else {
            let mut ask = there.says(State::SignIn, format!(
                "{} needs a password once. Eva adds its own key there and then forgets the password.{}", there.place(),
                if windows { format!(" {PIN}") } else { String::new() },
            ));
            ask.user = Some(who.user);
            ask.windows = Some(windows);
            return Ok(ask);
        };
        if !secret.usable() {
            return Err(MachineError::Message("Type the password of that user first.".into()));
        }

        let (key, made) = self.own_public_key_for(&there.target, Some(&there.here))?;
        let (sent, added) = self.add_key(there, known, windows, &who, &key, secret, helper)?;
        let mut outcome = match added {
            Err(stopped) => {
                let outcome = self.explain_stop(there, &who, windows, stopped)?;
                if made && outcome.line.is_none() {
                    self.forget_own_key(&there.target)?;
                }
                outcome
            }
            Ok(()) if self.own_key_works(there, known)? => {
                self.arrived(there, request.name, known, windows, true)?
            }
            Ok(()) => there.says(State::Failed, not_accepted(there, windows)),
        };
        outcome.password_sent = sent;
        Ok(outcome)
    }

    /// Try the keys that already work. A saved computer that is not where it was is looked for.
    fn knock_again(&self, there: &There) -> Result<Result<CommandOutput, Outcome>, MachineError> {
        let first = self.knock(there, Known::Usual)?;
        let Ok(said) = &first else { return Ok(first) };
        if !there.saved || said.exit_code != 255 {
            return Ok(first);
        }
        let record = self.system(&there.target).unwrap_or_default();
        let missed = text(&said.stderr);
        if never_there(&missed) {
            let other_way = record.place.is_some_and(|p| p.first);
            match self.look_for(&there.target) {
                Err(Some((Cause::ChangedKey, said))) => return Ok(Err(self.told(there, Cause::ChangedKey, &said))),
                Err(_) if !other_way => {}
                _ => return self.knock(there, Known::Usual),
            }
        }
        Ok(first)
    }

    /// Whether the pasted line has worked. Only Eva's own key is tried, once.
    fn after_paste(&self, there: &There, request: &Request<'_>, fresh: &Path) -> Result<Outcome, MachineError> {
        let mut known = Known::Usual;
        let mut tried = match self.try_own(there, known)? {
            Ok(tried) => tried,
            Err(why) => return Ok(self.told(there, why, "")),
        };
        if tried.exit_code == 255 && cause(&text(&tried.stderr)) == Cause::NewKey {
            let key = match self.host_key(there, fresh)? {
                Ok(key) => key,
                Err(outcome) => return Ok(outcome),
            };
            if request.confirmed != Some(key.fingerprint.as_str()) {
                return self.compare(there, &key, request.confirmed.is_some(), &[]);
            }
            if there.saved {
                self.keep(there, fresh)?;
            }
            known = Known::Only(fresh);
            tried = match self.try_own(there, known)? {
                Ok(tried) => tried,
                Err(why) => return Ok(self.told(there, why, "")),
            };
        }
        let said = text(&tried.stderr);
        let windows = speaks_windows(&said);
        if tried.exit_code != 255 && accepted_own(&said) {
            return self.arrived(there, request.name, known, windows, true);
        }
        match cause(&said) {
            // It pauses because of the sign-ins before. That goes by.
            Cause::SignIn | Cause::Paused | Cause::Other => {
                let windows = windows || self.windows(&there.target);
                self.paste(there, &self.who(there)?, windows, "")
            }
            why => Ok(self.told(there, why, &said)),
        }
    }

    /// Add Eva's key over a sign-in that works, and prove it.
    fn add_over(&self, there: &There, known: Known<'_>, windows: bool) -> Result<Outcome, MachineError> {
        let (key, made) = self.own_public_key_for(&there.target, Some(&there.here))?;
        let mut args = persons(&self.start(there, known, true)?);
        args.extend(["-T".into(), there.target.clone(), add_line(&key, windows)?]);
        let done = match self.once(&args)? {
            Ok(done) => done,
            Err(why) => return Ok(self.told(there, why, "")),
        };
        if done.exit_code != 0 {
            // The way that worked goes on working without a key that nobody knows.
            if made {
                self.forget_own_key(&there.target)?;
            }
            return Ok(there.says(State::Failed, format!(
                "Eva's key could not be written on {}. Check that your user may write its file with keys there. Nothing else was changed.", there.place()
            )));
        }
        if self.own_key_works(there, known)? {
            return self.arrived(there, "", known, windows, true);
        }
        Ok(there.says(State::Failed, format!(
            "Eva's key is on {place} now, but {place} does not accept it. {}", not_taken(windows), place = there.place()
        )))
    }

    /// Let ssh ask for the password in the terminal of the person. Eva never sees it.
    fn ask_here(&self, there: &There, who: &Who, known: Known<'_>, tell: Option<&dyn Fn(&str)>) -> Result<Outcome, MachineError> {
        let (key, _) = self.own_public_key_for(&there.target, Some(&there.here))?;
        let mut args = self.start(there, known, false)?;
        for value in ["PubkeyAuthentication=no", "PreferredAuthentications=password,keyboard-interactive", "ForwardAgent=no", "ForwardX11=no"] {
            option(&mut args, value);
        }
        args.extend(["-T".into(), there.target.clone(), add_line(&key, false)?]);
        if let Some(tell) = tell {
            tell(&format!(
                "{place} asks for a password now: the one of the account {user} on {place}, not one of {here}. Nothing appears while you type. If you do not know it, press Enter three times. Then Eva shows a line to paste instead.",
                place = there.place(), user = who.user, here = there.this(),
            ));
        }
        if self.host.run_in_terminal(&args) == Ok(0) {
            return if self.own_key_works(there, known)? {
                self.arrived(there, "", known, false, true)
            } else {
                Ok(there.says(State::Failed, not_accepted(there, false)))
            };
        }
        self.paste(there, who, false, &format!("The password did not work for {}.", who.user))
    }

    /// The options every attempt shares: no connection that is already open, no change to the
    /// person's own list of keys.
    fn start(&self, there: &There, known: Known<'_>, batch: bool) -> Result<Vec<String>, MachineError> {
        let mut args: Vec<String>;
        match known {
            Known::Usual if batch => {
                args = self.batch_ssh_argv(&there.target)?;
            }
            _ => {
                args = vec!["ssh".into()];
                args.extend(self.way(&there.target));
                option(&mut args, "ConnectTimeout=7");
                option(&mut args, "ServerAliveInterval=20");
                option(&mut args, if batch { "BatchMode=yes" } else { "BatchMode=no" });
                option(&mut args, "StrictHostKeyChecking=yes");
                if self.require_pq_kex(&there.target) {
                    option(&mut args, PQ_KEX_OPTION);
                }
                let own = self.folder(&there.target)?;
                match known {
                    Known::Only(file) => only(&mut args, file),
                    Known::Usual if self.host.file_exists(&own.join(KNOWN_HOSTS)) => {
                        args.extend(crate::identity::also_known(&own.join(KNOWN_HOSTS)));
                    }
                    Known::Usual => {}
                }
                let key = own.join("workbench_ed25519");
                if batch && self.host.file_exists(&key) {
                    args.extend(["-i".into(), key.to_string_lossy().into_owned()]);
                }
                if let Some(port) = self.port(&there.target) {
                    args.extend(["-p".into(), port.to_string()]);
                }
            }
        }
        if let Some(port) = there.port.filter(|_| self.port(&there.target).is_none()) {
            args.extend(["-p".into(), port.to_string()]);
        }
        option(&mut args, "ControlPath=none");
        option(&mut args, "UpdateHostKeys=no");
        Ok(args)
    }

    fn once(&self, args: &[String]) -> Result<Result<CommandOutput, Cause>, MachineError> {
        match self.host.run_capped(args, None, ANSWER, MOST) {
            Ok(out) => Ok(Ok(out)),
            Err(CommandError::NotFound) => Ok(Err(Cause::NoSsh)),
            Err(CommandError::Timeout) => Ok(Err(Cause::NoAnswer)),
            Err(CommandError::Io(e)) => Err(MachineError::Message(e)),
        }
    }

    /// Try the keys that already work: Eva's own, and when that one is refused the person's.
    fn knock(&self, there: &There, known: Known<'_>) -> Result<Result<CommandOutput, Outcome>, MachineError> {
        let eva = self.start(there, known, true)?;
        let person = persons(&eva);
        let ask = |mut args: Vec<String>| {
            args.extend(["-v".into(), there.target.clone(), WIN_DETECT.into()]);
            self.once(&args)
        };
        let with_hers = eva != person;
        let mut said = ask(eva)?;
        if with_hers && said.as_ref().is_ok_and(|out| out.exit_code == 255 && cause(&text(&out.stderr)) == Cause::SignIn) {
            self.mutate_system(&there.target, false, |rec| rec.own_key = false)?;
            said = ask(person)?;
        }
        Ok(said.map_err(|why| self.told(there, why, "")))
    }

    /// Ask the other computer for its key, without signing in, and keep it in `file`.
    fn host_key(&self, there: &There, file: &Path) -> Result<Result<HostKey, Outcome>, MachineError> {
        self.identity(&there.target)?;
        let _ = self.host.remove_file(file);
        let mut args = vec!["ssh".to_owned(), "-v".into()];
        args.extend(self.way(&there.target));
        for value in ["ConnectTimeout=7", "BatchMode=yes", "StrictHostKeyChecking=accept-new"] {
            option(&mut args, value);
        }
        only(&mut args, file);
        for value in ["HashKnownHosts=no", "UpdateHostKeys=no", "PreferredAuthentications=none", "ControlPath=none"] {
            option(&mut args, value);
        }
        if self.require_pq_kex(&there.target) {
            option(&mut args, PQ_KEX_OPTION);
        }
        if let Some(port) = there.port {
            args.extend(["-p".into(), port.to_string()]);
        }
        args.extend([there.target.clone(), "exit".into()]);
        let out = match self.once(&args)? {
            Ok(out) => out,
            Err(why) => return Ok(Err(self.told(there, why, ""))),
        };
        let said = text(&out.stderr);
        let listed = ["ssh-keygen".to_owned(), "-lf".into(), file.to_string_lossy().into_owned()];
        let read = if self.host.file_exists(file) { self.once(&listed)?.ok() } else { None };
        let read = read.filter(|out| out.exit_code == 0).map(|out| text(&out.stdout));
        let Some((fingerprint, kind)) = read.as_deref().and_then(fingerprint) else {
            let why = match cause(&said) {
                // It is another computer on the way whose key is not known.
                Cause::NewKey | Cause::SignIn => return Ok(Err(there.says(State::Failed, format!(
                    "The way to {} leads through another computer that this one does not know yet. Sign in to that one once in a terminal, then try again.",
                    there.place()
                )))),
                why => why,
            };
            return Ok(Err(self.told(there, why, &said)));
        };
        Ok(Ok(HostKey { fingerprint, kind, windows: speaks_windows(&said), said: out }))
    }

    /// The name and address ssh will use in its questions.
    fn who(&self, there: &There) -> Result<Who, MachineError> {
        let mut args = self.start(there, Known::Usual, true)?;
        args.extend(["-G".into(), there.target.clone()]);
        let settings = self.once(&args)?.map(|out| text(&out.stdout)).unwrap_or_default();
        Ok(Who::read(&settings))
    }

    fn programs_may_answer(&self) -> Result<bool, MachineError> {
        let version = self.once(&["ssh".to_owned(), "-V".into()])?;
        Ok(version.is_ok_and(|out| asks_programs(&text(&out.stderr)) || asks_programs(&text(&out.stdout))))
    }

    /// Sign in with the password, once, and add Eva's key in the same sign-in.
    #[allow(clippy::too_many_arguments)]
    fn add_key(
        &self,
        there: &There,
        known: Known<'_>,
        windows: bool,
        who: &Who,
        key: &str,
        secret: Secret,
        helper: &Path,
    ) -> Result<(bool, Result<(), Stopped>), MachineError> {
        let mut args = self.start(there, known, false)?;
        for value in [
            "PubkeyAuthentication=no",
            "PreferredAuthentications=password,keyboard-interactive",
            "NumberOfPasswordPrompts=1",
            "ForwardAgent=no",
            "ForwardX11=no",
            "PermitLocalCommand=no",
            "RemoteCommand=none",
        ] {
            option(&mut args, value);
        }
        args.extend(["-v".into(), "-T".into(), there.target.clone(), add_line(key, windows)?]);
        let mut one = Try::new(who.clone(), secret);
        let ran = self.host.run_asking(&args, helper, Duration::from_secs(40), &mut |prompt| one.answer(prompt));
        let (asked, given) = (one.stopped, one.given);
        drop(one);
        let out = match ran {
            Ok(out) => out,
            Err(CommandError::Timeout) => return Ok((given, Err(Stopped::Cause(Cause::NoAnswer)))),
            Err(CommandError::NotFound) => return Ok((given, Err(Stopped::Cause(Cause::NoSsh)))),
            Err(CommandError::Io(e)) => return Err(MachineError::Message(e)),
        };
        let said = text(&out.stderr);
        let second = said.lines().any(|l| l.contains("with partial success"));
        let ended = match (asked, out.exit_code) {
            (_, 0) if asked.is_none() => Ok(()),
            _ if second => Err(Stopped::SecondStep),
            (Some(Question::Password), _) => Err(Stopped::Wrong),
            (Some(Question::Other), _) => Err(if given || mentions_code(&said) { Stopped::SecondStep } else { Stopped::Strange }),
            (Some(Question::Elsewhere), _) => Err(Stopped::OnTheWay),
            (Some(Question::Passphrase | Question::HostKey), _) => Err(Stopped::Strange),
            (None, 255 | -1) => Err(match cause(&said) {
                Cause::SignIn if given => Stopped::Wrong,
                Cause::SignIn => Stopped::Strange,
                why => Stopped::Cause(why),
            }),
            (None, _) => Err(Stopped::NotWritten),
        };
        Ok((given, ended))
    }

    fn explain_stop(
        &self,
        there: &There,
        who: &Who,
        windows: bool,
        stopped: Stopped,
    ) -> Result<Outcome, MachineError> {
        let place = there.place();
        let lead = match stopped {
            Stopped::Cause(why) => return Ok(self.told(there, why, "")),
            Stopped::Wrong => {
                let mut again = there.says(State::WrongPassword, format!(
                    "{place} did not accept this password for {}. Check the user name and the password.{}{}",
                    who.user, if there.saved { " For another user name, remove this computer and add it again." } else { "" }, if windows { format!(" {PIN}") } else { String::new() }
                ));
                again.user = Some(who.user.clone());
                again.windows = Some(windows);
                return Ok(again);
            }
            Stopped::SecondStep => format!("{place} wants a second step after the password, which Eva cannot do."),
            Stopped::Strange => format!("{place} asked for something other than the password, so Eva stopped."),
            Stopped::OnTheWay => format!("Another computer on the way to {place} asked for a password, so Eva stopped."),
            Stopped::NotWritten => format!("The password was right, but Eva's key could not be written on {place}."),
        };
        self.paste(there, who, windows, &lead)
    }

    /// Show the line that adds Eva's key: on which computer, in which program, and what follows.
    fn paste(&self, there: &There, who: &Who, windows: bool, lead: &str) -> Result<Outcome, MachineError> {
        let text = format!("{lead} Go to {}, not {}, and do this:", there.place(), there.this());
        let mut show = there.says(State::Line, text.trim_start());
        self.add_the_line(&mut show, there, who, windows, "ed25519")?;
        show.steps.push("When it says Done, come back. Eva goes on by herself.".into());
        Ok(show)
    }

    /// The line, the steps to paste it, and how it gets there.
    fn add_the_line(&self, show: &mut Outcome, there: &There, who: &Who, windows: bool, kind: &str) -> Result<(), MachineError> {
        let (key, _) = self.own_public_key_for(&there.target, Some(&there.here))?;
        let (place, user) = (there.place(), &who.user);
        let here = if there.here.is_empty() { "the computer you came from" } else { &there.here };
        show.line = Some(Pasted { key: &key, user, here, kind }.line(windows)?);
        show.steps = if windows {
            vec![
                format!("Sign in to Windows there as {user}."),
                "Open the Start menu, type PowerShell, choose Run as administrator, and agree when Windows asks. Is that user no administrator? Then open it the usual way.".into(),
                "Paste the line and press Enter. It needs no password.".into(),
            ]
        } else {
            vec![format!("Open a terminal there as {user}."), "Paste the line and press Enter.".into()]
        };
        let me = std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).ok().filter(|me| crate::target(&format!("{me}@x")).is_ok());
        let name = Some(&there.here).filter(|h| usable_label(h) && crate::target(h).is_ok());
        show.carry = Some(match (me, name) {
            (Some(me), Some(here)) => format!(
                "The line holds no secret, so you can send it to {place} in a mail or a chat. Or carry nothing: if Eva runs on {place} too, open a terminal there and run eva machines add {here} {me}@{here}.local, then eva machines pair {here}, then eva machines connect-all. For that, SSH must be switched on here."
            ),
            _ => format!("The line holds no secret, so you can send it to {place} in a mail or a chat."),
        });
        show.later = Some(format!(
            "Did you paste it? Then the user name can be wrong. Eva signs in as {user}. On {place}, whoami shows the right name{}. {}",
            if windows { ", behind the backslash" } else { "" },
            match &there.label {
                Some(label) => format!("If it is another one, run eva machines remove {name} on {here}, then eva machines add {name} USER@{at} with the right name in place of USER.", name = shlex_quote(label), here = there.this(), at = host_part(&there.target)),
                None => "If it is another one, go back and correct it.".into(),
            },
        ));
        show.on = Some(place.to_owned());
        show.program = Some(if windows { "PowerShell as administrator" } else { "a terminal" });
        show.user = Some(user.clone());
        show.windows = Some(windows);
        Ok(())
    }

    /// Show the key of the other computer to the person. `others` are computers that know this key.
    fn compare(&self, there: &There, key: &HostKey, other: bool, others: &[Helper]) -> Result<Outcome, MachineError> {
        let place = there.place();
        let mut ask = there.says(State::NewKey, if other {
            format!("{place} shows another key than a moment ago. Compare it again before you go on.")
        } else {
            format!("This is the key {place} shows. Look at the key on {place} itself and compare the two.")
        });
        let same = others.iter().find(|h| h.surely());
        if let Some(helper) = same.or(others.first()) {
            ask.text += &format!(" {}", if same.is_some() {
                format!("{} signs in to {} already and knows the same key.", helper.label, helper.there())
            } else {
                format!("{} knows this key, but as {}. That can be another computer.", helper.label, helper.there())
            });
        }
        ask.fingerprint = Some(key.fingerprint.clone());
        ask.windows = Some(key.windows);
        ask.command = Some(if key.windows {
            format!("ssh-keygen -lf C:\\ProgramData\\ssh\\ssh_host_{}_key.pub", key.kind)
        } else {
            format!("ssh-keygen -lf /etc/ssh/ssh_host_{}_key.pub", key.kind)
        });
        // Where a line will have to be pasted, one visit is enough for both.
        let allowed = methods(&text(&key.said.stderr));
        let no_password = !allowed.is_empty() && !allowed.iter().any(|m| m == "password" || m == "keyboard-interactive");
        if (key.windows || no_password) && same.is_none() {
            let who = self.who(there)?;
            self.add_the_line(&mut ask, there, &who, key.windows, &key.kind)?;
            ask.steps.push(format!("It adds Eva's key and shows the key of {place}. Compare that one with the key here."));
        } else if there.saved {
            ask.text += &format!(" After your yes Eva adds a key of her own for {} on {place}.", there.this());
        }
        Ok(ask)
    }

    /// Keep the key of the other computer that the person said yes to. A key that is there for the
    /// same name is never written over with another one.
    fn keep(&self, there: &There, file: &Path) -> Result<(), MachineError> {
        let failed = |_| MachineError::Message("Eva could not keep the key of that computer.".into());
        let kept = self.identity(&there.target)?.with_file_name(KNOWN_HOSTS);
        let new = self.host.read_file(file).map_err(failed)?;
        let lines = |bytes: &[u8]| text(bytes).lines().filter_map(|l| {
            let mut words = l.split_whitespace().map(str::to_owned);
            Some((words.next()?, words.next()?, words.next()?))
        }).collect::<Vec<_>>();
        let old = self.host.read_file(&kept).map(|bytes| lines(&bytes)).unwrap_or_default();
        // A key of another kind counts too: ssh calls that one new, and not changed.
        for (name, kind, key) in lines(&new) {
            let known: Vec<_> = old.iter().filter(|(n, _, _)| n.eq_ignore_ascii_case(&name)).collect();
            if known.iter().any(|(_, k, o)| *k == kind && *o == key) {
                return Ok(());
            }
            if !known.is_empty() {
                return Err(MachineError::Message(format!(
                    "{} is known with another key here. Eva changed nothing. If you know the reason, remove it here and add it again.", there.place()
                )));
            }
        }
        self.host.write_file_atomic(&kept, &new).map_err(failed)
    }

    /// Whether Eva's own key signs in, with nothing else to help it.
    fn own_key_works(&self, there: &There, known: Known<'_>) -> Result<bool, MachineError> {
        Ok(self.try_own(there, known)?.is_ok_and(|out| {
            // The settings can name other keys for this computer. Only Eva's own counts.
            out.exit_code != 255 && accepted_own(&text(&out.stderr))
        }))
    }

    fn try_own(&self, there: &There, known: Known<'_>) -> Result<Result<CommandOutput, Cause>, MachineError> {
        let mut args = self.start(there, known, true)?;
        for value in ["IdentitiesOnly=yes", "PreferredAuthentications=publickey"] {
            option(&mut args, value);
        }
        args.extend(["-v".into(), there.target.clone(), "exit".into()]);
        self.once(&args)
    }

    fn forget_own_key(&self, target: &str) -> Result<(), MachineError> {
        let key = self.folder(target)?.join("workbench_ed25519");
        let _ = self.host.remove_file(&key);
        let _ = self.host.remove_file(&key.with_extension("pub"));
        Ok(())
    }

    /// Signed in: keep what was learned, save the computer and look at it once.
    fn arrived(
        &self,
        there: &There,
        name: &str,
        known: Known<'_>,
        windows: bool,
        own: bool,
    ) -> Result<Outcome, MachineError> {
        if let Known::Only(file) = known {
            self.keep(there, file)?;
        }
        self.mutate_system(&there.target, true, |rec| {
            rec.os = Some(if windows { RemoteOs::Windows } else { RemoteOs::Posix });
            rec.port = there.port;
            rec.own_key |= own;
        })?;
        // Its card tells what this finds. The sign-in itself has worked.
        let looked = self.check(&there.target).ok();
        if !there.saved {
            let told = looked.as_ref().and_then(|c| c.info["hostname"].as_str()).unwrap_or_default();
            self.add_new(&self.label_for(there, name.trim(), told), &there.target)?;
        }
        Ok(there.says(State::Connected, "Signed in."))
    }

    /// The name the person chose, else the one the computer has.
    fn label_for(&self, there: &There, chosen: &str, told: &str) -> String {
        if !chosen.is_empty() {
            return chosen.to_owned();
        }
        let short = told.split('.').next().unwrap_or_default().to_lowercase();
        let base = [there.suggested.as_str(), &short, there.place()].into_iter()
            .find(|n| usable_label(n)).unwrap_or("computer").to_owned();
        let mut label = base.clone();
        for n in 2..100 {
            if self.free(&label, &there.target).is_ok() {
                break;
            }
            label = format!("{base}-{n}");
        }
        label
    }

    /// What went wrong before anybody was asked for anything.
    fn told(&self, there: &There, why: Cause, said: &str) -> Outcome {
        let place = there.place();
        let switch_on = || System::of(self.system(&there.target).as_ref()).switch_on(place);
        match why {
            Cause::ChangedKey if on_the_way(said) => there.says(State::ChangedKey, format!(
                "A computer on the way to {place} shows another key than before. It can be another computer, or its system was installed again. Eva stopped here and sent no password. Sign in to the computer on the way in a terminal to see what to do."
            )),
            Cause::ChangedKey => {
                let mine = self.folder(&there.target).ok().map(|f| f.join(KNOWN_HOSTS));
                let known_as = self.settings(&there.target, there.port).map(|s| s.known_as).unwrap_or_default();
                let old = old_key(said).filter(|(file, name)| {
                    // Never a command that takes away the key of another computer.
                    name.eq_ignore_ascii_case(&known_as) && Some(PathBuf::from(file)) != mine && !file.ends_with(NEW_LIST)
                });
                let start = format!(
                    "{place} shows another key than before. It can be another computer, or its system was installed again. Eva stopped here and sent no password."
                );
                let moved = went_to(said).map(|(address, _)| address)
                    .filter(|at| at.parse::<Ipv4Addr>().is_ok())
                    .filter(|at| host_part(&there.target).parse::<Ipv4Addr>().is_ok_and(|saved| saved.to_string() != *at));
                let fresh = |label: &String| {
                    let (name, user) = (shlex_quote(label), there.target.rsplit_once('@').map(|(user, _)| format!("{user}@")).unwrap_or_default());
                    let port = there.port.map(|p| format!(" --port {p}")).unwrap_or_default();
                    let at = moved.unwrap_or_else(|| host_part(&there.target));
                    // One command in each line: every shell understands that, the one of Windows as well.
                    format!("eva machines remove {name} --yes\neva machines add {name} {}{port}\neva machines pair {name}", shlex_quote(&format!("{user}{at}")))
                };
                let again = there.label.as_ref().filter(|_| old.is_none() || moved.is_some()).map(fresh);
                let mut stop = there.says(State::ChangedKey, if old.is_some() || again.is_some() {
                    if again.is_some() {
                        format!("{start} If you know the reason, run these commands on this computer, one after the other. The last one signs in again.")
                    } else {
                        format!("{start} If you know the reason, run this command on this computer and try again.")
                    }
                } else {
                    format!("{start} If you know the reason, remove this computer here and add it again.")
                });
                stop.command = again.or_else(|| old.map(|(file, name)| {
                    let usual = file.replace('\\', "/").ends_with("/.ssh/known_hosts");
                    let at = if usual { String::new() } else { format!(" -f {}", shlex_quote(&file)) };
                    let rights = if file.starts_with("/etc/") { "sudo " } else { "" };
                    format!("{rights}ssh-keygen -R {}{at}", shlex_quote(&name))
                }));
                stop
            }
            Cause::NameNotFound => there.says(State::NameNotFound, format!(
                "No computer named {place} was found. Check the spelling, or use its IP address."
            )),
            Cause::SshOff => there.says(State::SshOff, match there.port {
                Some(port) => format!("{place} is on, but nothing takes a sign-in on port {port}."),
                None => format!("{place} is on, but SSH is switched off there."),
            }).then(vec![switch_on()]),
            Cause::NoAnswer => there.says(State::NoAnswer, format!("{place} does not answer.")).then(vec![
                "Check that it is on, awake and in the same network.".into(),
                "A firewall there can keep SSH out. That looks the same as a computer that is off.".into(),
                format!("Is it on? Then switch SSH on there. {}", switch_on()),
            ]),
            Cause::NoSsh => there.says(State::NoSsh, NO_SSH),
            Cause::Paused => there.says(State::Paused, format!(
                "{place} takes no connections from this computer for a moment, because sign-ins failed. Wait a minute, then try again."
            )),
            Cause::NewKey | Cause::SignIn | Cause::Other => there.says(State::Failed,
                crate::identity::explain(place, 255, said)),
        }
    }
}

/// Why the one try with the password ended.
enum Stopped {
    Wrong,
    SecondStep,
    /// A question Eva does not answer.
    Strange,
    OnTheWay,
    NotWritten,
    Cause(Cause),
}

/// Said wherever a password of Windows could be asked for.
const PIN: &str = "The PIN of Windows never works for SSH.";

fn not_accepted(there: &There, windows: bool) -> String {
    format!("The password was right and Eva's key is on {place} now, but {place} does not accept it. {}", not_taken(windows), place = there.place())
}

/// The file for the key that a computer shows now. Another Eva can look at the same moment, so
/// each look has a file of its own.
fn new_list(folder: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    folder.join(format!("{}-{}{NEW_LIST}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)))
}

const NEW_LIST: &str = ".known_hosts.new";

fn not_taken(windows: bool) -> &'static str {
    if windows {
        "Windows accounts from Microsoft Entra cannot sign in with a key. Use a local account there."
    } else {
        "Check there that its SSH settings allow keys, and that only this user can change the folder .ssh."
    }
}

/// The command that adds a public key over ssh.
fn add_line(key: &str, windows: bool) -> Result<String, MachineError> {
    if windows { win_pairing_line(key) } else { Ok(for_any_shell(&posix_pairing_line(key)?)) }
}

/// Whether the person said yes to this question.
fn agreed(yes: Yes<'_>, ask: &Outcome) -> bool {
    match yes {
        Yes::No => false,
        Yes::Before => true,
        Yes::To(stamp) => ask.stamp.as_deref() == Some(stamp),
    }
}

/// Said when Eva cannot carry a password from here.
fn no_password_here(there: &There, windows: bool) -> String {
    let lead = "Eva cannot pass on a password from this computer.";
    match there.label.as_ref().filter(|_| !windows) {
        Some(name) => format!("{lead} Do you know the password of that account? Then run eva machines pair {} in a terminal here instead.", shlex_quote(name)),
        None => lead.into(),
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn mentions_code(said: &str) -> bool {
    said.to_lowercase().contains("verification code")
}

fn only(args: &mut Vec<String>, file: &Path) {
    // `%` starts a placeholder in this option, and only in this one.
    option(args, &format!("UserKnownHostsFile={}", quoted_path(file).replace('%', "%%")));
    option(args, if cfg!(windows) { "GlobalKnownHostsFile=NUL" } else { "GlobalKnownHostsFile=/dev/null" });
}

/// `256 SHA256:… gpu-box (ED25519)`
fn fingerprint(listed: &str) -> Option<(String, String)> {
    let line = listed.lines().find(|l| l.contains(" SHA256:"))?;
    let print = line.split_whitespace().nth(1)?.to_owned();
    let kind = match line.rsplit_once('(')?.1.trim_end_matches(')').to_lowercase().as_str() {
        kind @ ("ed25519" | "ecdsa" | "rsa") => kind.to_owned(),
        _ => "ed25519".into(),
    };
    Some((print, kind))
}

/// Which key signed in: `debug1: Server accepts key: …/workbench_ed25519 ED25519 SHA256:… explicit`
fn accepted_own(said: &str) -> bool {
    crate::cause::of_ssh(said).lines().rev().find_map(|l| l.trim().strip_prefix("debug1: Server accepts key: "))
        .is_some_and(|key| key.contains("workbench_ed25519"))
}

#[cfg(test)]
mod tests;
