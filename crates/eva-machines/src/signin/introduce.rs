//! Introduce computers of one person to each other.
//!
//! This computer reaches some others already. It carries public keys and checked host keys between
//! them over these connections, so that each one can sign in to each other one. Private keys stay
//! where they are made. The Eva on each side makes her own key, holds the host key against the one
//! that OpenSSH checked here, and saves the computer only after her key has worked.
//!
//! What the other side is asked travels as JSON to `eva other-eva --introduce`. Its answers are
//! data from another computer: strict types, fixed codes, and nothing in them is carried out.

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::time::Duration;

use base64::engine::general_purpose::{STANDARD as B64, STANDARD_NO_PAD};
use base64::Engine;
use ring::digest::{digest, SHA256};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{add_line, agreed, new_list, only, option, text, Known, Outcome, State, There, Yes, ANSWER};
use crate::address::usable_label;
use crate::cause::{cause, refused, Cause};
use crate::heal::{host_part, seen, Place, System};
use crate::host::MachineHost;
use crate::identity::{clean_key_name, machine_key_tag, sha256_prefix16, shlex_quote, target, win_encoded_command};
use crate::other_eva::Problem;
use crate::{MachineError, Machines};

/// The words of the command that starts this on the other computer. They ask for it, never what
/// arrives on standard input, so a key that may run only `eva other-eva` there cannot.
pub const COMMAND: &str = "other-eva --introduce";
/// The name of the request between `eva` and the running Eva.
pub const DO: &str = "introduce";
/// Longest wait for one step on another computer.
const STEP: Duration = Duration::from_secs(45);
/// The name a host key is held against while Eva only looks whether a computer is there.
const LOOKED_AT: &str = "eva-introduces";
const CARD: &str = "eva-card";
const POSIX_CARD: &str = "sh -c 'echo eva-card; id -un; uname -n; cat /etc/ssh/ssh_host_*_key.pub 2>/dev/null; true'";
const WIN_CARD: &str = "'eva-card'; $env:USERNAME; $env:COMPUTERNAME; Get-Content (Join-Path $env:ProgramData 'ssh\\ssh_host_*_key.pub') -ErrorAction SilentlyContinue";

/// What another computer has to know to sign in to this one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Card {
    pub name: String,
    pub user: String,
    pub windows: bool,
    pub port: u16,
    /// Where it can be found, the best place first.
    pub addresses: Vec<String>,
    /// Its host key, `ssh-ed25519 AAAA…`, as OpenSSH checked it.
    pub key: String,
}

/// `SHA256:…` of a public key line, as OpenSSH prints it.
pub fn fingerprint(key: &str) -> Option<String> {
    let mut words = key.split_whitespace();
    print_of(words.next()?, words.next()?)
}

fn print_of(kind: &str, blob: &str) -> Option<String> {
    let blob = B64.decode(blob).ok()?;
    let named = usize::try_from(u32::from_be_bytes(blob.get(..4)?.try_into().ok()?)).ok()?;
    let fits = matches!(kind, "ssh-ed25519" | "ssh-rsa" | "ecdsa-sha2-nistp256" | "ecdsa-sha2-nistp384" | "ecdsa-sha2-nistp521")
        && blob.get(4..4_usize.checked_add(named)?)? == kind.as_bytes();
    fits.then(|| format!("SHA256:{}", STANDARD_NO_PAD.encode(digest(&SHA256, &blob))))
}

/// The two words of a public key that another computer sent. One space is between them, and no
/// other white space or control character is anywhere: a line break would make two lines in a file.
fn two_words(key: &str) -> Option<(&str, &str)> {
    let (kind, blob) = key.split_once(' ')?;
    print_of(kind, blob).map(|_| (kind, blob))
}

/// Cleaned computer name from a sent Eva remark (`eva-<16 hex>-<name>`).
fn remark_computer(remark: &str) -> Option<String> {
    let rest = remark.strip_prefix("eva-")?;
    let (hex, name) = rest.split_once('-')?;
    (hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| clean_key_name(name))
        .flatten()
}

/// The line that this Eva writes for a key that another Eva made. The remark at its end is always
/// hers, so that all keys of Eva can be found by it. Nothing in front of the key is accepted,
/// because sshd would read it as a rule.
fn eva_line(sent: &str) -> Option<String> {
    let (key, remark) = sent.rsplit_once(' ')?;
    let (kind, blob) = two_words(key)?;
    let plain = remark.bytes().all(|b| b.is_ascii_alphanumeric() || b"-:._".contains(&b));
    (kind == "ssh-ed25519" && plain && sent.len() < 400).then(|| {
        let id = sha256_prefix16(blob.as_bytes());
        format!("{kind} {blob} {}", machine_key_tag(&id, remark_computer(remark).as_deref()))
    })
}

impl Card {
    pub fn print(&self) -> String {
        fingerprint(&self.key).unwrap_or_default()
    }

    /// Everything in it becomes part of a command or a file.
    fn ok(&self) -> bool {
        let host = |name: &String| name.len() <= 255 && !name.contains('@') && target(name).is_ok() && !own(name);
        usable_label(&self.name)
            && self.port != 0
            && (1..=64).contains(&self.user.len())
            && target(&format!("{}@x", self.user)).is_ok()
            && (1..=8).contains(&self.addresses.len())
            && self.addresses.iter().all(host)
            && two_words(&self.key).is_some()
    }

    fn port(&self) -> Option<u16> {
        (self.port != 22).then_some(self.port)
    }
}

/// An address that means the computer it is used on.
fn own(name: &str) -> bool {
    name.eq_ignore_ascii_case("localhost") || name.parse::<Ipv4Addr>().is_ok_and(|a| a.is_loopback() || a.is_unspecified())
}

/// What a computer says about one that it signs in to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reached {
    card: Card,
    /// What its person calls that computer, and where it was saved.
    name: String,
    saved: String,
    /// The address where ssh found it now.
    at: Option<String>,
}

/// One step that another Eva is asked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case", deny_unknown_fields)]
pub enum Ask {
    /// Which computers do you sign in to? Changes nothing.
    Look,
    /// Do you sign in to the computer with this host key? Changes nothing.
    Reach { print: String },
    /// Add this public key there, over your own connection.
    LetIn { print: String, key: String },
    /// Is this computer where the card says, with this key? Changes nothing.
    Check { card: Card },
    /// The public key that you will use there.
    Key { card: Card },
    /// Your key is there now. Sign in and save the computer.
    Finish { card: Card },
}

impl Ask {
    fn ok(&self) -> bool {
        let print = |p: &String| p.len() < 80 && p.starts_with("SHA256:");
        match self {
            Self::Look => true,
            Self::Reach { print: p } => print(p),
            Self::LetIn { print: p, key } => print(p) && eva_line(key).is_some(),
            Self::Check { card } | Self::Key { card } | Self::Finish { card } => card.ok(),
        }
    }

    /// Whether this step changes something on the computer that is asked, or on one behind it.
    pub fn changes(&self) -> bool {
        matches!(self, Self::LetIn { .. } | Self::Finish { .. })
    }
}

/// Why a step was not done.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum No {
    NoAnswer,
    SshOff,
    /// Another computer answers there, or this one is known with another key.
    OtherKey,
    /// It is saved there, but nobody has signed in to it yet, and it can be another computer.
    NotChecked,
    /// The key was added and is not accepted.
    Refused,
    Unknown,
    Failed,
}

impl No {
    fn of(cause: Cause) -> Self {
        match cause {
            Cause::SshOff => Self::SshOff,
            Cause::ChangedKey | Cause::NewKey => Self::OtherKey,
            Cause::NoAnswer | Cause::NameNotFound | Cause::Paused => Self::NoAnswer,
            _ => Self::Failed,
        }
    }

    fn text(self, from: &str, to: &str, windows: bool) -> String {
        match self {
            Self::NoAnswer => format!("{from} gets no answer from {to}. Check that both are in the same network and that a firewall on {to} lets SSH in."),
            Self::SshOff => format!("SSH is switched off on {to}. {}", if windows { System::Windows } else { System::Posix }.switch_on(to)),
            Self::OtherKey => format!("{from} knows {to} with another key, so Eva changes nothing there. If the system of {to} was installed again, go to {from}, open a terminal, run eva machines pair {} and do what it says. If {to} has another name there, eva machines shows it.", shlex_quote(to)),
            Self::NotChecked => format!("{from} has saved another computer under the address of {to} and never signed in to it, so Eva changes nothing there. On {from}, run eva machines, then eva machines pair with the name of that computer."),
            Self::Refused => format!("The key of {from} is on {to} now, but {to} does not accept it. {}", super::not_taken(windows)),
            Self::Unknown | Self::Failed => format!("{from} could not do this. Look at its activity log, then try again."),
        }
    }
}

/// A computer that another Eva signs in to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Knows {
    key: String,
    works: bool,
}

/// One of the computers that are introduced to each other.
#[derive(Clone, Debug, Serialize)]
pub struct Computer {
    pub name: String,
    /// `None` is this computer.
    #[serde(skip)]
    host: Option<String>,
    #[serde(skip)]
    card: Option<Card>,
    #[serde(skip)]
    knows: Result<Vec<Knows>, String>,
    /// Why nobody can be introduced to it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// What helps, run on this computer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    Works,
    /// Eva can make it after a yes.
    Missing,
    /// Only the person can do something about it.
    Cannot,
}

/// One direction: may `from` sign in to `to`?
#[derive(Clone, Debug, Serialize)]
pub struct Link {
    pub from: String,
    pub to: String,
    pub way: Way,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// A line to paste on `to`, when only its person may write there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    /// Where the two are in [`Plan::computers`].
    #[serde(skip)]
    pub ends: (usize, usize),
}

/// Every direction between these computers.
#[derive(Clone, Debug, Serialize)]
pub struct Plan {
    pub computers: Vec<Computer>,
    pub links: Vec<Link>,
}

impl Plan {
    /// Said before the yes, on every surface.
    pub const MEANS: &str = "Eva adds one key for each direction. After that every one of these computers opens the others, so keep each of them locked.";

    pub fn missing(&self) -> usize {
        self.count(Way::Missing)
    }

    pub fn count(&self, way: Way) -> usize {
        self.links.iter().filter(|l| l.way == way).count()
    }

    /// Changes when another yes is needed.
    pub fn stamp(&self) -> String {
        let shown: Vec<_> = self.links.iter().filter(|l| l.way == Way::Missing).map(|l| {
            let key = |end: usize| self.computers[end].card.as_ref().map(Card::print);
            (&l.from, &l.to, key(l.ends.0), key(l.ends.1))
        }).collect();
        crate::identity::sha256_prefix16(json!(shown).to_string().as_bytes())
    }
}

/// Another saved computer whose Eva signs in to the one that is meant.
pub(super) struct Helper {
    pub label: String,
    host: String,
    reached: Reached,
    /// It calls that computer the same as this one does.
    same_name: bool,
    /// It finds it at the same address.
    same_place: bool,
}

impl Helper {
    /// It means the same computer. Its key alone does not say that: an impostor shows a key that
    /// is known too, as the one of another computer.
    pub fn surely(&self) -> bool {
        self.same_name && self.same_place
    }

    /// Enough where OpenSSH has checked the key of that computer here already.
    pub fn fits(&self) -> bool {
        self.same_name || self.same_place
    }

    /// The other computer, as the helper knows it.
    pub fn there(&self) -> String {
        let Reached { name, saved, at, .. } = &self.reached;
        format!("{name} ({})", at.as_deref().unwrap_or_else(|| host_part(saved)))
    }
}

/// A short name from what a computer calls itself.
fn short(name: &str) -> String {
    let first = name.split('.').next().unwrap_or_default();
    if usable_label(first) { first.to_owned() } else { "computer".into() }
}

/// Read what [`POSIX_CARD`] or [`WIN_CARD`] printed: the user, the name and the public host keys.
fn read_card(said: &str) -> Option<(String, String, Vec<String>)> {
    // Shell startup files may print something first.
    let mut lines = said.lines().map(str::trim).skip_while(|l| *l != CARD).skip(1);
    let (user, name) = (lines.next()?.to_owned(), lines.next()?.to_owned());
    let keys = lines.filter_map(|line| {
        let mut words = line.split_whitespace();
        let key = format!("{} {}", words.next()?, words.next()?);
        fingerprint(&key).map(|_| key)
    }).collect();
    Some((user, name, keys))
}

impl<H: MachineHost> Machines<H> {
    // ----- What the other Eva does -----

    /// Do one step that an Eva on another computer of the same person asked for.
    pub fn introduced(&self, ask: &Ask) -> Result<Value, No> {
        if !ask.ok() {
            return Err(No::Failed);
        }
        match ask {
            Ask::Look => Ok(json!(self.known_here())),
            Ask::Reach { print } => {
                let host = self.with_key(print).ok_or(No::Unknown)?;
                let label = self.labels().remove(&host).unwrap_or_default();
                let card = self.card_of(&host, &label).map_err(|_| No::NoAnswer)?;
                let at = self.system(&host).and_then(|r| r.place).map(|p| p.address).filter(|a| !a.is_empty());
                Ok(json!(Reached { card, name: label, saved: host, at }))
            }
            Ask::LetIn { print, key } => {
                let host = self.with_key(print).ok_or(No::Unknown)?;
                self.let_in(Some(&host), key, self.windows(&host)).map_err(|_| No::Failed)?;
                Ok(json!({}))
            }
            Ask::Check { card } => self.find(card).map(|_| json!({})),
            Ask::Key { card } => {
                let (host, _) = self.find(card)?;
                self.own_public_key(&host).map(|(key, _)| json!(key)).map_err(|_| No::Failed)
            }
            Ask::Finish { card } => self.finish(card).map(|()| json!({})),
        }
    }

    /// Each saved computer by its host key, and whether a sign-in works now.
    fn known_here(&self) -> Vec<Knows> {
        let until = self.host.now_unix_secs() + 25;
        self.list().into_iter().take(50).filter_map(|m| {
            let mut works = false;
            if self.host.now_unix_secs() < until {
                if let Ok(out) = self.knock_at(&m.target, &self.way(&m.target)) {
                    works = out.exit_code != 255;
                    self.learn(&m.target, &text(&out.stderr), None);
                }
            }
            let key = self.system(&m.target)?.place?.key;
            (!key.is_empty()).then_some(Knows { key, works })
        }).collect()
    }

    /// The saved computer with this host key.
    fn with_key(&self, print: &str) -> Option<String> {
        let saved = self.labels();
        self.systems().into_iter()
            .find(|(host, rec)| saved.contains_key(host) && rec.place.as_ref().is_some_and(|p| p.key == print))
            .map(|(host, _)| host)
    }

    /// The saved computer that a card means, or the address where a new one answers. Only a
    /// computer with exactly the key of the card counts, and a saved one never gets another key.
    fn find(&self, card: &Card) -> Result<(String, Option<String>), No> {
        let mut skip = Vec::new();
        let saved = match self.with_key(&card.print()) {
            Some(host) => Some(host),
            None => self.meant_by(card, &mut skip)?,
        };
        if let Some(host) = &saved {
            match self.knock_at(host, &self.way(host)) {
                Ok(out) if seen(&text(&out.stderr)).is_some_and(|s| s.key == card.print()) => return Ok((host.clone(), None)),
                Ok(_) => return Err(No::OtherKey),
                Err(_) => {}
            }
        }
        let mut worst = No::NoAnswer;
        // Nobody has signed in to it yet, so only the address that the person saved says which one it is.
        let own = saved.as_ref().filter(|host| self.known_keys(host).is_empty()).map(|host| host_part(host).to_owned());
        let meant = |a: &&String| !skip.contains(a) && own.as_ref().is_none_or(|own| own.eq_ignore_ascii_case(a));
        for address in card.addresses.iter().filter(meant) {
            match self.look_at(card, address) {
                Ok(()) => {
                    let host = saved.unwrap_or_else(|| format!("{}@{address}", card.user));
                    return Ok((host, Some(address.clone())));
                }
                Err(Cause::SshOff) => worst = No::SshOff,
                Err(why @ (Cause::ChangedKey | Cause::NewKey)) if worst == No::NoAnswer => worst = No::of(why),
                Err(_) => {}
            }
        }
        Err(worst)
    }

    /// The saved computer at one of the addresses of a card, when it is the same one. An IP address
    /// is where ssh found the computer. Its names are only what it says about itself, so one that
    /// belongs to another saved computer is left out (`skip`).
    fn meant_by(&self, card: &Card, skip: &mut Vec<String>) -> Result<Option<String>, No> {
        let saved: Vec<_> = self.labels().into_iter().filter_map(|(host, label)| {
            let (user, name) = match host.split_once('@') {
                Some((user, name)) => (user.to_owned(), name.to_owned()),
                None => self.settings(&host, None).map(|known| (known.user, known.hostname)).ok()?,
            };
            (user == card.user && self.port(&host).unwrap_or(22) == card.port).then_some((host, label, name))
        }).collect();
        for address in &card.addresses {
            let Some((host, label, _)) = saved.iter().find(|(_, _, name)| name.eq_ignore_ascii_case(address)) else { continue };
            let known = self.known_keys(host);
            let no = if known.is_empty() {
                // Two persons, or the same one twice, gave this name to a computer at this address.
                if label.eq_ignore_ascii_case(&card.name) {
                    return Ok(Some(host.clone()));
                }
                No::NotChecked
            } else if known.contains(&card.print()) {
                return Ok(Some(host.clone()));
            } else {
                No::OtherKey
            };
            // A name of its own that the person gave it here as well says enough.
            if address.parse::<Ipv4Addr>().is_ok() || label.eq_ignore_ascii_case(&card.name) {
                return Err(no);
            }
            skip.push(address.clone());
        }
        Ok(None)
    }

    /// The fingerprints that this computer knows a saved one by: the last one that ssh checked,
    /// else what stands in the lists of ssh, Eva's own and those of the person.
    fn known_keys(&self, host: &str) -> Vec<String> {
        if let Some(place) = self.system(host).and_then(|r| r.place).filter(|p| !p.key.is_empty()) {
            return vec![place.key];
        }
        let Ok(settings) = self.settings(host, self.port(host)) else { return Vec::new() };
        let own = self.folder(host).ok().map(|f| f.join(crate::identity::KNOWN_HOSTS).to_string_lossy().into_owned());
        let mut keys = Vec::new();
        for file in own.into_iter().chain(settings.lists) {
            if !self.host.file_exists(Path::new(&file)) {
                continue;
            }
            let ask = ["ssh-keygen", "-F", &settings.known_as, "-f", &file].map(str::to_owned);
            if let Ok(Ok(out)) = self.once(&ask) {
                keys.extend(text(&out.stdout).lines().filter(|l| !l.starts_with(['#', '@']))
                    .filter_map(|l| fingerprint(l.split_once(' ')?.1)));
            }
        }
        keys
    }

    /// Whether the computer of a card answers at this address. Nobody signs in.
    fn look_at(&self, card: &Card, address: &str) -> Result<(), Cause> {
        let host = format!("{}@{address}", card.user);
        let failed = |_| Cause::Other;
        let folder = self.folder(&host).map_err(failed)?;
        let file = new_list(&folder);
        self.identity(&host).map_err(failed)?;
        self.host.write_file_atomic(&file, format!("{LOOKED_AT} {}\n", card.key).as_bytes()).map_err(|_| Cause::Other)?;
        let mut args = vec!["ssh".to_owned(), "-v".into()];
        for value in ["ConnectTimeout=4", "BatchMode=yes", "StrictHostKeyChecking=yes"] {
            option(&mut args, value);
        }
        only(&mut args, &file);
        option(&mut args, &format!("HostKeyAlias={LOOKED_AT}"));
        for value in ["PreferredAuthentications=none", "UpdateHostKeys=no", "ControlPath=none"] {
            option(&mut args, value);
        }
        args.extend(["-p".into(), card.port.to_string(), host, "exit".into()]);
        let done = self.once(&args);
        let _ = self.host.remove_file(&file);
        self.host.remove_empty_dir(&folder);
        match done.map_err(failed)?? {
            out if out.exit_code != 255 => Ok(()),
            out => match cause(&text(&out.stderr)) {
                _ if refused(&text(&out.stderr)) => Ok(()),
                Cause::SignIn => Err(Cause::Other),
                why => Err(why),
            },
        }
    }

    /// Eva's key is on the other computer. Prove it, then save the computer with the key of the card.
    fn finish(&self, card: &Card) -> Result<(), No> {
        let failed = |_: MachineError| No::Failed;
        let (host, at) = self.find(card)?;
        let label = self.labels().remove(&host);
        let there = There {
            target: host.clone(),
            port: card.port(),
            suggested: card.name.clone(),
            saved: label.is_some(),
            label,
            here: String::new(),
        };
        let settings = self.settings(&host, there.port).map_err(failed)?;
        // A saved computer that is somewhere else now: its name stays, and so does the check of its key.
        let before = self.system(&host).and_then(|r| r.place);
        let moved = at.filter(|at| there.saved && !at.eq_ignore_ascii_case(&settings.hostname) && at.parse::<Ipv4Addr>().is_ok());
        let goes_to = |place: Option<Place>| self.mutate_system(&host, false, |rec| rec.place = place);
        if let Some(at) = &moved {
            goes_to(Some(Place { address: at.clone(), known_as: settings.known_as, key: card.print(), first: true, ..Place::default() })).map_err(failed)?;
        }
        let fresh = new_list(&self.folder(&host).map_err(failed)?);
        let done = self.trust(&there, &card.key, &fresh).and_then(|()| {
            let known = Known::Only(&fresh);
            if self.own_key_works(&there, known)? {
                self.arrived(&there, "", known, card.windows, true).map(|_| true)
            } else {
                Ok(false)
            }
        });
        let _ = self.host.remove_file(&fresh);
        if moved.is_some() && !matches!(done, Ok(true)) {
            let _ = goes_to(before);
        }
        match done {
            Ok(true) => Ok(()),
            Ok(false) => Err(No::Refused),
            Err(_) => Err(No::Failed),
        }
    }

    /// Write a checked host key into `file`, under the name that ssh looks for.
    fn trust(&self, there: &There, key: &str, file: &Path) -> Result<(), MachineError> {
        let found = self.system(&there.target).and_then(|r| r.place).filter(|p| p.first).map(|p| p.known_as);
        let name = match found {
            Some(name) => name,
            None => self.settings(&there.target, there.port)?.known_as,
        };
        let failed = || MachineError::Message("Eva could not keep the key of that computer.".into());
        let (kind, blob) = two_words(key).ok_or_else(failed)?;
        self.identity(&there.target)?;
        self.host.write_file_atomic(file, format!("{name} {kind} {blob}\n").as_bytes()).map_err(|_| failed())
    }

    // ----- What this Eva does -----

    /// Ask the Eva on `host` for one step.
    fn ask_step<T: DeserializeOwned>(&self, host: &str, ask: &Ask) -> Result<Result<T, No>, Problem> {
        self.ask_with(host, ask).map(|done| done.map(|(answer, _)| answer))
    }

    /// The same, with the address that `host` sees this computer under.
    fn ask_with<T: DeserializeOwned>(&self, host: &str, ask: &Ask) -> Result<Result<(T, Option<String>), No>, Problem> {
        let body = json!({"do": DO, "ask": ask}).to_string();
        let mut told = self.ask_eva(host, COMMAND, Some(body.as_bytes()), STEP, 64 * 1024)?;
        if told["ok"] == true {
            let you = told["you"].as_str().map(str::to_owned);
            let answer = serde_json::from_value(told["answer"].take()).map_err(|_| Problem::Unreadable)?;
            return Ok(Ok((answer, you)));
        }
        match told["no"].as_str() {
            Some("unknown") => return Err(Problem::NotRestarted),
            Some("not_allowed" | "only_by_command") => return Err(Problem::Refused),
            _ => {}
        }
        Ok(Err(serde_json::from_value(told["no"].take()).map_err(|_| Problem::Unreadable)?))
    }

    /// The card of a computer that this one signs in to, with the one host key that ssh checked.
    fn card_of(&self, host: &str, label: &str) -> Result<Card, MachineError> {
        let windows = self.windows(host);
        let command = if windows { win_encoded_command(WIN_CARD) } else { POSIX_CARD.to_owned() };
        let (out, said) = self.ssh_run_raw(host, &[&command], None, 30, true)?;
        let unclear = || MachineError::Message(format!("Eva could not read the host key of {label}."));
        self.learn(host, &said, None);
        let there = seen(&said).ok_or_else(unclear)?;
        let (user, name, keys) = read_card(&text(&out)).ok_or_else(unclear)?;
        let key = keys.into_iter().find(|k| fingerprint(k).as_deref() == Some(&there.key)).ok_or_else(unclear)?;
        let port = there.port.or(self.port(host)).unwrap_or(22);
        let addresses = places(there.address.into_iter(), &name, Some(host_part(host)));
        let card = Card { name: short(label), user, windows, port, addresses, key };
        card.ok().then_some(card).ok_or_else(unclear)
    }

    /// The card of this computer. The others said which address they see it under.
    fn own_card(&self, here: &str, seen_at: Vec<String>) -> Option<Card> {
        let argv: Vec<String> = if cfg!(windows) {
            win_encoded_command(WIN_CARD).split(' ').map(str::to_owned).collect()
        } else {
            vec!["sh".into(), "-c".into(), POSIX_CARD.into()]
        };
        let out = self.host.run_command(&argv, None, ANSWER).ok()?;
        let (user, name, keys) = read_card(&text(&out.stdout))?;
        // The one that OpenSSH prefers.
        let key = keys.iter().find(|k| k.starts_with("ssh-ed25519 ")).or(keys.first())?.clone();
        let addresses = places(seen_at.into_iter(), &name, None);
        let card = Card { name: short(here), user, windows: cfg!(windows), port: 22, addresses, key };
        card.ok().then_some(card)
    }

    /// Add a public key of another Eva on `host`, or on this computer.
    fn let_in(&self, host: Option<&str>, key: &str, windows: bool) -> Result<(), MachineError> {
        let key = eva_line(key).ok_or_else(|| MachineError::Message("That is no key of Eva.".into()))?;
        let line = add_line(&key, windows)?;
        let Some(host) = host else {
            let argv: Vec<String> = if windows {
                line.split(' ').map(str::to_owned).collect()
            } else {
                vec!["sh".into(), "-c".into(), line]
            };
            let out = self.host.run_command(&argv, None, ANSWER)
                .map_err(|_| MachineError::Message("The key could not be written on this computer.".into()))?;
            return (out.exit_code == 0).then_some(())
                .ok_or_else(|| MachineError::Message("The key could not be written on this computer.".into()));
        };
        self.ssh_run_raw(host, &[&line], None, 30, false).map(drop)
    }

    /// Look which of the saved computers and this one can sign in to each other. Changes nothing
    /// but what Eva knows about them.
    pub fn together(&self, here: &str) -> Plan {
        let here = short(here);
        let mut computers = vec![Computer { name: here.clone(), host: None, card: None, knows: Ok(Vec::new()), why: None, command: None }];
        let mut seen_at = BTreeSet::new();
        for saved in self.list() {
            let looked = self.check(&saved.target).and_then(|_| self.card_of(&saved.target, &saved.label));
            let mut one = Computer { name: saved.label.clone(), host: Some(saved.target.clone()), card: None, knows: Ok(Vec::new()), why: None, command: None };
            match looked {
                Ok(card) if computers.iter().any(|c| c.card.as_ref().is_some_and(|c| c.key == card.key)) => continue,
                Ok(card) => {
                    one.card = Some(card);
                    one.knows = match self.ask_with::<Vec<Knows>>(&saved.target, &Ask::Look) {
                        Ok(Ok((knows, you))) => {
                            seen_at.extend(you.filter(|you| you.parse::<IpAddr>().is_ok()));
                            Ok(knows)
                        }
                        Ok(Err(no)) => Err(no.text(&saved.label, &here, false)),
                        Err(problem) => Err(problem.text(&saved.label)),
                    };
                }
                Err(e) => (one.why, one.command) = self.repair(&saved.target)
                    .map_or_else(|| (Some(e.message().to_owned()), None), |r| (Some(r.text), r.command)),
            }
            computers.push(one);
        }
        computers[0].card = self.own_card(&here, seen_at.into_iter().collect());
        if computers[0].card.is_none() {
            computers[0].why = Some(no_sign_ins(&here));
        }
        // This computer can be saved here as well, for example as 127.0.0.1.
        let mine = computers[0].card.as_ref().map(|c| c.key.clone());
        let mut first = true;
        computers.retain(|c| std::mem::take(&mut first) || mine.is_none() || c.card.as_ref().map(|c| &c.key) != mine.as_ref());

        let mut links = Vec::new();
        let mut off_here = false;
        for (i, from) in computers.iter().enumerate() {
            for (j, to) in computers.iter().enumerate().filter(|(j, _)| *j != i) {
                let (way, why) = self.link(from, to).unwrap_or_else(|no| {
                    off_here |= j == 0 && no == No::SshOff;
                    (Way::Cannot, Some(no.text(&from.name, &to.name, to.card.as_ref().is_some_and(|c| c.windows))))
                });
                links.push(Link { from: from.name.clone(), to: to.name.clone(), way, why, line: None, ends: (i, j) });
            }
        }
        // That is one thing to do here, not one for each other computer.
        if off_here {
            let why = no_sign_ins(&here);
            for link in links.iter_mut().filter(|l| l.ends.1 == 0 && l.way != Way::Works) {
                (link.way, link.why) = (Way::Cannot, Some(why.clone()));
            }
            computers[0].why = Some(why);
        }
        Plan { computers, links }
    }

    fn link(&self, from: &Computer, to: &Computer) -> Result<(Way, Option<String>), No> {
        let cannot = |why: &String| Ok((Way::Cannot, Some(why.clone())));
        if let Some(why) = from.why.as_ref().filter(|_| from.host.is_some()).or(to.why.as_ref()) {
            return cannot(why);
        }
        let (Some(host), Some(card)) = (&from.host, &to.card) else { return Ok((Way::Works, None)) };
        match &from.knows {
            Err(why) => return cannot(why),
            Ok(knows) if knows.iter().any(|k| k.works && k.key == card.print()) => return Ok((Way::Works, None)),
            Ok(_) => {}
        }
        match self.ask_step::<Value>(host, &Ask::Check { card: card.clone() }) {
            Ok(done) => done.map(|_| (Way::Missing, None)),
            Err(problem) => cannot(&problem.text(&from.name)),
        }
    }

    /// Make the missing directions of a plan that the person said yes to. `told` hears each one
    /// when it is done.
    pub fn introduce(&self, plan: &mut Plan, mut told: impl FnMut(&Link)) {
        let computers = &plan.computers;
        for link in plan.links.iter_mut().filter(|l| l.way == Way::Missing) {
            let (from, to) = (&computers[link.ends.0], &computers[link.ends.1]);
            let (Some(host), Some(card)) = (&from.host, &to.card) else { continue };
            (link.way, link.why) = match self.join(host, to.host.as_deref(), card, &mut link.line) {
                Ok(Ok(())) => (Way::Works, None),
                Ok(Err(no)) => (Way::Cannot, Some(no.text(&from.name, &to.name, card.windows))),
                Err(why) => (Way::Cannot, Some(why.unwrap_or_else(|p| p.text(&from.name)))),
            };
            told(link);
        }
    }

    fn join(&self, from: &str, to: Option<&str>, card: &Card, line: &mut Option<String>) -> Result<Result<(), No>, Result<String, Problem>> {
        let ask = |ask: Ask| self.ask_step::<Value>(from, &ask).map_err(Err);
        let key = match ask(Ask::Key { card: card.clone() })? {
            Ok(key) => key.as_str().unwrap_or_default().to_owned(),
            Err(no) => return Ok(Err(no)),
        };
        if let Err(e) = self.let_in(to, &key, card.windows) {
            if let Some(key) = eva_line(&key).filter(|_| to.is_none() && card.windows) {
                *line = add_line(&key, true).ok();
                return Err(Ok(format!("Windows lets only an administrator do this. On {}, open the Start menu, type PowerShell, choose Run as administrator, paste this line and press Enter. Then connect them again.", card.name)));
            }
            return Err(Ok(e.message().to_owned()));
        }
        Ok(ask(Ask::Finish { card: card.clone() })?.map(drop))
    }

    // ----- One computer that refuses this one -----

    /// The saved computers whose Eva signs in to the computer with this host key, as the same user.
    /// `went` is where ssh of this computer found it. With `sure`, the first one that surely means
    /// the same computer is enough.
    pub(super) fn known_by(&self, there: &There, print: &str, went: Option<(&str, &str)>, sure: bool) -> Vec<Helper> {
        let Ok(mine) = self.settings(&there.target, there.port) else { return Vec::new() };
        let port = there.port.or(self.port(&there.target)).or(went.and_then(|(_, p)| p.trim_end_matches('.').parse().ok())).unwrap_or(22);
        let here = [Some(host_part(&there.target)), Some(mine.hostname.as_str()), went.map(|(address, _)| address)];
        let mut found = Vec::new();
        for m in self.list() {
            if m.target == there.target || m.last_check.as_ref().is_none_or(|c| !c.reachable) {
                continue;
            }
            let Ok(Ok(reached)) = self.ask_step::<Reached>(&m.target, &Ask::Reach { print: print.to_owned() }) else { continue };
            let Reached { card, name, saved, at } = &reached;
            let plain = card.ok() && usable_label(name) && target(saved).is_ok() && at.as_ref().is_none_or(|a| a.parse::<IpAddr>().is_ok());
            if !plain || card.print() != print || card.user != mine.user || card.port != port {
                continue;
            }
            // Only what ssh and the person there say counts, not the names in the card.
            let theirs = [Some(host_part(saved)), at.as_deref()];
            let same_place = here.iter().flatten().any(|h| theirs.iter().flatten().any(|t| t.eq_ignore_ascii_case(h)));
            let same_name = name.eq_ignore_ascii_case(there.place());
            let helper = Helper { label: m.label, host: m.target, reached, same_name, same_place };
            let enough = sure && helper.surely();
            found.push(helper);
            if enough {
                break;
            }
        }
        found
    }

    /// Ask for the yes, or let the helper add Eva's key after it.
    pub(super) fn through(
        &self,
        there: &There,
        helper: &Helper,
        yes: Yes<'_>,
        compared: bool,
        known: Known<'_>,
        windows: bool,
    ) -> Result<Outcome, MachineError> {
        let (place, by, here) = (there.place(), &helper.label, there.this());
        let print = helper.reached.card.print();
        let mut ask = there.asks(&["through", &helper.host, by, &helper.there()], &print, windows, format!(
            "{by} signs in already to {}, which has the same key as {place}. May {by} add a key of Eva on {here} to {place}? Every other key there stays.", helper.there()
        ));
        ask.through = Some(by.clone());
        ask.fingerprint = Some(print.clone());
        // The yes to the key of that computer said what follows it, but not when the other one can
        // mean another computer.
        if !(compared && helper.surely()) && !agreed(yes, &ask) {
            return Ok(ask);
        }
        let (key, _) = self.own_public_key_for(&there.target, Some(&there.here))?;
        match self.ask_step::<Value>(&helper.host, &Ask::LetIn { print, key }) {
            Ok(Ok(_)) => {}
            Ok(Err(no)) => return Ok(there.says(State::Failed, no.text(by, place, windows))),
            Err(problem) => return Ok(there.says(State::Failed, problem.text(by))),
        }
        if self.own_key_works(there, known)? {
            return self.arrived(there, "", known, windows, true);
        }
        Ok(there.says(State::Failed, No::Refused.text(&here, place, windows)))
    }
}

/// Said when nobody can sign in to the computer that Eva runs on.
fn no_sign_ins(here: &str) -> String {
    format!("This computer ({here}) takes no sign-ins, because SSH is switched off here. {}", System::here().switch_on(here))
}

/// Where a computer can be found: the addresses it was seen at, then its names.
fn places(seen: impl Iterator<Item = String>, name: &str, asked: Option<&str>) -> Vec<String> {
    let name = name.split('.').next().unwrap_or_default().to_ascii_lowercase();
    let mut all: Vec<String> = Vec::new();
    let names = [Some(format!("{name}.local")), asked.map(str::to_owned), Some(name)];
    for place in seen.chain(names.into_iter().flatten()) {
        let fits = place.len() <= 255 && !place.contains('@') && target(&place).is_ok() && !own(&place);
        if fits && all.len() < 8 && !all.iter().any(|p| p.eq_ignore_ascii_case(&place)) {
            all.push(place);
        }
    }
    all
}

#[cfg(test)]
pub(crate) mod tests;
