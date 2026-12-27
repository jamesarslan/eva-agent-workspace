//! /login, `eva login` and Accounts and keys in /settings: one list of the ways to a model, and
//! the sign-in of each. What is there already stands first.
//!
//! The sign-in to a plan is made and kept by the program of its vendor. Nothing here reads the
//! files of such a program. The one that Eva makes herself is OpenAI's own offer to open-source apps.

mod address;
mod chatgpt;
mod google;
mod here;
mod install;
pub(crate) mod key;
mod list;
mod openrouter;
mod program;
pub(crate) mod shell;
#[cfg(test)]
mod tests;

use crate::chat::commands::eva::wait_or_leave;
use crate::chat::commands::person;
#[cfg(feature = "full")]
use crate::chat::api::ChatApi;
use eva_plugins::sign_ins::{self, looks_like_key, Service, SignIn, Way, ALL};
use eva_tui::{Item, Keys, Message, Paint, Picker, Screen};

use here::{Here, ThisComputer};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;

/// What comes after the list.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Done {
    /// The person left it without doing anything.
    Back,
    Stay,
    /// Choose a model now, with these words in the list.
    Models(String),
    /// Somebody is signed in to a program that answers by itself.
    Through(&'static SignIn),
}

/// Where the sign-in is asked for.
#[derive(Clone)]
pub(crate) struct Place {
    pub(crate) data: PathBuf,
    #[cfg(feature = "full")]
    /// The running Eva, who hears that there is something new.
    pub(crate) eva: Option<Arc<dyn ChatApi>>,
    /// The model that answers now, when one does. A new sign-in leaves it alone.
    pub(crate) answers: Option<String>,
    /// The person is in a shell and not in a chat, so the commands have other names.
    shell: bool,
    here: Arc<dyn Here>,
}

impl Place {
    #[cfg(feature = "full")]
    pub(crate) fn new(data: PathBuf, eva: Option<Arc<dyn ChatApi>>) -> Self {
        // A chat in a folder works without her. When she runs, a new key is hers at once too.
        let eva = eva.or_else(|| if cfg!(test) { None } else { crate::chat::daemon::connect().ok() });
        Self { data, eva, answers: None, shell: false, here: Arc::new(ThisComputer) }
    }

    #[cfg(not(feature = "full"))]
    pub(crate) fn new(data: PathBuf) -> Self {
        Self { data, answers: None, shell: false, here: Arc::new(ThisComputer) }
    }

    /// In a list that knows nothing of the running Eva. She finds a new sign-in by herself.
    pub(crate) fn here(data: &std::path::Path) -> Self {
        Self {
            data: data.into(),
            #[cfg(feature = "full")]
            eva: None,
            answers: None,
            shell: false,
            here: Arc::new(ThisComputer),
        }
    }

    /// `login chatgpt` as the person types it here.
    fn command(&self, what: &str) -> String {
        format!("{}{what}", if self.shell { "eva " } else { "/" })
    }

    /// The running Eva remembers for a while what the programs of the vendors said. Let her ask again.
    /// Says whether somebody is signed in there, when she knows it for certain.
    fn tell_eva(&self, agent: &str) -> Option<bool> {
        #[cfg(feature = "full")]
        if let Some(eva) = &self.eva {
            let body = serde_json::json!({"action": "host", "agent": agent, "recheck": true});
            // Without this she finds it out by herself, only later.
            let said = crate::chat::commands::eva::call(eva.as_ref(), "POST", "/api/local/agent-profiles", Some(&body)).ok()?;
            return match said["sign_in"].as_str() {
                Some("signed_in") => Some(true),
                Some("signed_out") => Some(false),
                _ => None,
            };
        }
        #[cfg(not(feature = "full"))]
        let _ = agent;
        None
    }
}

/// Sign in to what `wanted` names, or to what the person takes from the list.
pub(crate) fn run<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, wanted: &str) -> io::Result<Done> {
    if !person::only(screen, person::changes_eva)? {
        return Ok(Done::Stay);
    }
    eva_turns::keep_facts_in(&place.data);
    if looks_like_file_path(wanted) || wanted.split_whitespace().any(|w| w == HIDDEN || is_secret_input(w)) {
        let what = if looks_like_file_path(wanted) && !wanted.split_whitespace().any(|w| w == HIDDEN || looks_like_key(w)) { "a file path" } else { "a key" };
        return bad(screen, &format!("That looks like {what}, and what you type in a line can be seen and kept. Eva did not take it. Type {} alone and paste it when she asks: then it stays hidden. When the key stands in the history of your shell, make a new one.", place.command("login key")));
    }
    let (name, code) = with_code(wanted);
    if let Some(one) = sign_ins::find(name) {
        // The name of the program says which of the two ways it shall be.
        if one.way == Way::ChatGpt && !code && name.eq_ignore_ascii_case("codex") {
            return chatgpt::run(screen, place, chatgpt::By::Codex);
        }
        return begin(screen, place, one, code);
    }
    let mut find = name.to_string();
    loop {
        let done = match list::choose(screen, place, &find)? {
            Some(list::Taken::One(one)) => begin(screen, place, one, code)?,
            Some(list::Taken::Key(key)) => key::run(screen, place, None, Some(key))?,
            None => return Ok(Done::Back),
        };
        match done {
            // Back to the list, as it was.
            Done::Back => find.clear(),
            done => return Ok(done),
        }
    }
}

/// Take a key that the person pasted into another list.
pub(crate) fn with_key<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, key: String) -> io::Result<Done> {
    if !person::only(screen, person::changes_eva)? {
        return Ok(Done::Stay);
    }
    eva_turns::keep_facts_in(&place.data);
    key::run(screen, place, None, Some(key))
}

/// The name of a service in the list and in the settings file.
fn id_of(service: &Service) -> String {
    match row_of(service) {
        Some(one) => one.id.into(),
        // A service of the person's own is called after its address.
        None => service.name.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty()).collect::<Vec<_>>().join("-"),
    }
}

/// The row of a service. One that the person named by its address has none.
fn row_of(service: &Service) -> Option<&'static SignIn> {
    ALL.iter().find(|one| one.service() == Some(service))
}

/// What the person has to know about this way, before anything is asked.
fn note<K: Keys, W: Write>(screen: &mut Screen<K, W>, one: &SignIn) -> io::Result<()> {
    if one.note.is_empty() { Ok(()) } else { screen.say(one.note, Paint::warn) }
}

/// Stands where a key or file path was typed behind a command.
const HIDDEN: &str = "••••••••";

/// Whether input looks like a local file path rather than a literal Google API key.
pub(crate) fn looks_like_file_path(raw: &str) -> bool {
    let t = raw.trim();
    if t.is_empty() {
        return false;
    }
    let quoted = t.len() >= 2 && matches!((t.as_bytes()[0], t.as_bytes()[t.len() - 1]), (b'"', b'"') | (b'\'', b'\''));
    let c = eva_router::clean_path_text(t);
    quoted || eva_router::looks_like_path(t) || c.starts_with('~') || c == ".."
        || matches!(c.as_bytes(), [b, b':', ..] if b.is_ascii_alphabetic())
}

/// Whether input clearly looks like a local file path rather than an arbitrary vendor API key.
/// Avoids treating base64 keys containing `/` or `id:secret` keys as file paths.
pub(crate) fn looks_like_unambiguous_file_path(raw: &str) -> bool {
    let t = raw.trim();
    if t.is_empty() {
        return false;
    }
    let quoted = t.len() >= 2 && matches!((t.as_bytes()[0], t.as_bytes()[t.len() - 1]), (b'"', b'"') | (b'\'', b'\''));
    if quoted {
        return true;
    }
    let c = eva_router::clean_path_text(t);
    if c.is_empty() {
        return false;
    }
    let has_ext = [".json", ".key", ".txt", ".pem"]
        .iter()
        .any(|e| c.len() > e.len() && c.as_bytes()[c.len() - e.len()..].eq_ignore_ascii_case(e.as_bytes()));
    let win_drive = matches!(c.as_bytes(), [b, b':', b'\\' | b'/', ..] if b.is_ascii_alphabetic());
    let tilde = c == "~" || c.starts_with("~/") || c.starts_with("~\\");
    let rel_dot = c == ".." || c.starts_with("./") || c.starts_with("../") || c.starts_with(".\\") || c.starts_with("..\\");
    let unix_abs = c.starts_with('/') && (c[1..].contains('/') || c.chars().any(char::is_whitespace) || has_ext);
    let spaced_slash = c.contains('/') && c.chars().any(char::is_whitespace);
    tilde
        || rel_dot
        || win_drive
        || c.contains('\\')
        || unix_abs
        || spaced_slash
        || has_ext
        || eva_router::expand_user_path(c, eva_router::default_home().as_deref()).is_file()
}

pub(super) fn is_secret_input(raw: &str) -> bool {
    looks_like_key(raw) || looks_like_file_path(raw)
}

/// A message as it may be shown and kept: a key or file path typed behind /login or /logout is gone.
pub(crate) fn hide(message: Message) -> Message {
    let text = message.text.trim_start();
    let Some((cmd, rest)) = ["/login", "/logout"].iter().find_map(|c| {
        text.strip_prefix(c).filter(|r| r.starts_with(char::is_whitespace)).map(|r| (*c, r.trim_start()))
    }) else {
        return message;
    };
    if message.plain || rest.is_empty() {
        return message;
    }
    if let Some((first, tail)) = rest.split_once(char::is_whitespace) {
        if sign_ins::find(first).is_some() && looks_like_file_path(tail) {
            return format!("{cmd} {first} {HIDDEN}").into();
        }
    }
    if looks_like_file_path(rest) {
        return format!("{cmd} {HIDDEN}").into();
    }
    if !rest.split_whitespace().any(is_secret_input) {
        return message;
    }
    let masked: Vec<&str> = rest.split_whitespace().map(|w| if is_secret_input(w) { HIDDEN } else { w }).collect();
    format!("{cmd} {}", masked.join(" ")).into()
}

/// `chatgpt code` asks for a code to type on another device.
fn with_code(wanted: &str) -> (&str, bool) {
    let wanted = wanted.trim();
    match wanted.rsplit_once(char::is_whitespace) {
        Some((name, "code")) => (name.trim(), true),
        _ => (wanted, false),
    }
}

fn begin<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, one: &'static SignIn, code: bool) -> io::Result<Done> {
    match one.way {
        Way::ChatGpt => chatgpt::run(screen, place, if code { chatgpt::By::Code } else { chatgpt::By::Ask }),
        Way::Program(program) => program::run(screen, place, one, program, code),
        Way::OpenRouter => openrouter::run(screen, place, code),
        Way::Key(service) => key::run(screen, place, Some(service), None),
        Way::AnyKey => key::run(screen, place, None, None),
        Way::Address => address::run(screen, place, None),
        Way::GoogleCloud => google::cloud(screen, place, one, code),
        Way::VertexKey => google::key(screen, place),
        Way::Here => {
            if wait_or_leave(screen, "Looking for model servers", { let here = Arc::clone(&place.here); move || here.servers() })?.is_some_and(|servers| servers.is_empty()) {
                screen.say(NO_SERVER, Paint::dim)?;
                return Ok(Done::Stay);
            }
            Ok(Done::Models(format!("this computer{}", crate::front::models::SHOW)))
        }
        Way::No(why) => {
            screen.say(why, Paint::warn)?;
            Ok(Done::Stay)
        }
    }
}

/// What to do when no model server answers on this computer.
#[cfg(feature = "full")]
const NO_SERVER: &str = "No model server answers on this computer. Start Ollama, LM Studio or another one and try again. eva setup in a shell chooses and downloads a model that fits.";
#[cfg(not(feature = "full"))]
const NO_SERVER: &str = "No model server answers on this computer. Start Ollama, LM Studio or another one and try again.";

/// Sign out of what `wanted` names, or of what the person takes from the list of what is there.
pub(crate) fn out<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, wanted: &str) -> io::Result<Done> {
    if !person::only(screen, person::changes_eva)? {
        return Ok(Done::Stay);
    }
    let taken = if wanted.trim().is_empty() || matches!(sign_ins::find(wanted).map(|one| one.way), Some(Way::AnyKey)) {
        match list::signed_in(screen, place)? {
            Ok(one) => Some(one),
            Err(done) => return Ok(done),
        }
    } else {
        sign_ins::find(wanted)
    };
    let Some(one) = taken else {
        // It can be a key or file path that was typed behind the name of the command.
        let what = if is_secret_input(wanted) { "this".into() } else { format!("\"{}\"", wanted.trim()) };
        return bad(screen, &format!("Eva knows no single sign-in for {what}. {} alone shows what is signed in.", place.command("logout")));
    };
    match one.way {
        Way::ChatGpt => chatgpt::sign_out(screen, place),
        Way::Program(program) => program::out(screen, place, one, program),
        Way::GoogleCloud => program::out(screen, place, one, &sign_ins::GCLOUD),
        Way::OpenRouter => key::take_away(screen, place, &sign_ins::OPENROUTER),
        Way::Key(service) => key::take_away(screen, place, service),
        Way::VertexKey => match google::keyed(place) {
            there if there.is_empty() => screen.say("There is no key of Vertex AI here.", Paint::dim).map(|()| Done::Stay),
            there => key::remove(screen, place, "Vertex AI", &there),
        },
        Way::AnyKey => Ok(Done::Stay),
        Way::Address => address::out(screen, place),
        Way::Here => screen.say("A model on this computer has no sign-in.", Paint::dim).map(|()| Done::Stay),
        Way::No(why) => screen.say(why, Paint::dim).map(|()| Done::Stay),
    }
}

/// Take one of a few. `None` when the person leaves.
fn one_of<K: Keys, W: Write>(screen: &mut Screen<K, W>, title: &str, items: &[(&str, &str)]) -> io::Result<Option<usize>> {
    let items = items.iter().map(|(name, about)| Item::new(*name, *about)).collect();
    Ok(screen.pick(title, Picker::new(items, 0), false)?.made().and_then(|taken| taken.first().copied()))
}

fn bad<K: Keys, W: Write>(screen: &mut Screen<K, W>, why: &str) -> io::Result<Done> {
    screen.say(why, Paint::bad)?;
    Ok(Done::Stay)
}
