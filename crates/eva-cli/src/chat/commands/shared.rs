//! The commands that are the same wherever they are typed. A conversation only says where it is.

use super::changes::{self, Diff};
#[cfg(feature = "full")]
use super::changes::Undone;
#[cfg(feature = "full")]
use super::eva::{call, wait_or_leave_queuing, Beside, Of};
use super::eva::{wait, wait_or_leave};
use super::{keys_with, look, person, settings, Group, Surface};
#[cfg(feature = "full")]
use crate::asking_off::{kept_word, may_choose, Asking};
use crate::asking_off::{Everything, FullFor, LocalAsking};
use crate::base::text;
#[cfg(feature = "full")]
use crate::chat::api::{encode, ChatApi};
use crate::chat::turn::confirmed;
use crate::chat::working::NONE;
use crate::chat::{copy_command, copy_text, file_command, show_facts, since_text, short_folder};
#[cfg(feature = "full")]
use crate::chat::daemon;
#[cfg(feature = "full")]
use crate::home::data::Overview;
use crate::batteries::{Battery, State};
use crate::full_access::{self, Standing, Start};
use crate::level_cmd::turbo_explanation;
use crate::login;
use crate::own_programs;
use eva_worklevel::TURBO_CONFIRM_PHRASE;
use crate::eva_data_dir;
#[cfg(feature = "full")]
use crate::{open_cmd, work_cmd};
use eva_approvals::Mode;
use eva_tui::{count, Answer, Choice, Command, Item, Keys, Message, Paint, Picker, Screen};
#[cfg(feature = "full")]
use eva_tui::panels::{helper_rows, StepState};
#[cfg(feature = "full")]
use eva_tui::History;
use eva_turns::Gauges;
use eva_worklevel::{SetFrom, WorkLevel};
use serde_json::Value;
#[cfg(feature = "full")]
use serde_json::json;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;
#[cfg(feature = "full")]
use std::sync::Mutex;

/// What comes after a command.
#[derive(Debug)]
pub(crate) enum Then {
    /// The next message.
    Stay,
    /// The person left a menu without doing anything.
    Back,
    /// Send this, as if the person had written it.
    Say(Message),
    /// Go on with this command, as if the person had typed it.
    Run(String, String),
    /// The same for a row of /settings. The list comes back at this row when the command is done.
    Row(usize, String, String),
    Leave,
}

/// Goes on in a chat with the running Eva, where the program behind it answers. Nobody types this.
#[cfg(feature = "full")]
pub(crate) const WITH: &str = "chat with";

/// Whether Eva asks here.
#[derive(Clone)]
pub(crate) enum Asks {
    #[cfg(feature = "full")]
    Nobody,
    Local(Arc<LocalAsking>),
    #[cfg(feature = "full")]
    Eva(Asking),
}

/// Where the mode of this place is kept.
#[derive(Clone)]
pub(crate) enum Modes {
    /// There is nothing to choose, and why.
    None(&'static str),
    #[cfg(feature = "full")]
    /// It goes along with the next message. The second one counts when nobody chose.
    Sent(Arc<Mutex<Option<Mode>>>, Mode),
    Local(Arc<LocalAsking>),
    #[cfg(feature = "full")]
    /// The session has it.
    Session,
}

/// Where a command is typed, and what it is about.
#[derive(Clone)]
pub(crate) struct Spot {
    pub(crate) surface: Surface,
    #[cfg(feature = "full")]
    /// The running Eva. `None` in a chat without her.
    pub(crate) eva: Option<Arc<dyn ChatApi>>,
    #[cfg(feature = "full")]
    pub(crate) of: Of,
    /// The saved session file of a folder chat, when something was said in it.
    pub(crate) session: Option<PathBuf>,
    /// The folder of the work on this computer.
    pub(crate) folder: Option<PathBuf>,
    pub(crate) asks: Asks,
    pub(crate) modes: Modes,
    pub(crate) gauges: Gauges,
    /// What the sign-in says about its limits. Only /usage asks for it.
    pub(crate) plan: Vec<(String, String)>,
    #[cfg(feature = "full")]
    /// The page of this place in the web app, without the address of Eva.
    pub(crate) page: String,
    #[cfg(feature = "full")]
    pub(crate) history: History,
}

type LastAnswer<'a> = &'a mut dyn FnMut() -> Result<Option<String>, String>;

/// Run a command that is the same everywhere. `None` when the conversation has to do it itself.
pub(crate) fn run<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    spot: &Spot,
    commands: &[Command],
    name: &str,
    rest: &str,
    answer: LastAnswer<'_>,
) -> io::Result<Option<Then>> {
    let raw_rest = rest;
    let rest = rest.trim();
    match name {
        "help" => help(screen, commands)?,
        "keys" => keys(screen, commands, spot.surface, rest == "card")?,
        "file" => file_command(screen, rest)?,
        "show" if spot.surface == Surface::Local => {
            let protocol = crate::terminal::inline_images(screen.paint(), screen.motion());
            crate::chat::turn::images::show_project_png(
                screen,
                spot,
                raw_rest,
                protocol,
                &crate::chat::turn::images::LocalImages,
            )?;
        }
        "copy" if rest == "diff" => match read_diff(spot) {
            Ok(diff) if diff.text.trim().is_empty() => screen.say("Nothing changed since the last commit.", Paint::dim)?,
            Ok(diff) => copy_text(screen, "changes", &diff.text)?,
            Err(why) => screen.say(&why, Paint::bad)?,
        },
        "copy" => match answer() {
            Ok(answer) => copy_command(screen, rest, answer.as_deref().unwrap_or(""))?,
            Err(why) => screen.say(&why, Paint::bad)?,
        },
        "theme" => return Ok(Some(if look::theme(screen, rest)? { Then::Stay } else { Then::Back })),
        "login" | "logout" => {
            #[cfg(feature = "full")]
            let mut place = login::Place::new(eva_data_dir(), spot.eva.clone());
            #[cfg(not(feature = "full"))]
            let mut place = login::Place::new(eva_data_dir());
            place.answers = spot.gauges.model.clone().filter(|model| crate::front::models::answers(model));
            let done = if name == "login" { login::run(screen, &place, rest)? } else { login::out(screen, &place, rest)? };
            return Ok(Some(match done {
                login::Done::Back => Then::Back,
                login::Done::Stay => Then::Stay,
                login::Done::Models(find) if commands.iter().any(|command| command.name == "model") && !of_another_program(spot) => Then::Run("model".into(), find),
                // The program of the vendor answers right here too, in the same list as the models.
                // Never block here: `/model` shows "looking …" and asks in the background.
                login::Done::Through(one) if spot.surface == Surface::Local => {
                    Then::Run("model".into(), format!("{}{}", one.answers_as(), crate::front::models::SHOW))
                }
                login::Done::Through(one) => Then::Run("model".into(), one.answers_as().into()),
                login::Done::Models(_) => {
                    screen.say("This session keeps the program it began with. The models are there in a new chat, under /model.", Paint::dim)?;
                    Then::Stay
                }
            }));
        }
        "settings" => return settings::run(screen, spot, commands, rest).map(Some),
        "level" => return Ok(Some(if level(screen, spot, rest)? { Then::Stay } else { Then::Back })),
        "mode" => mode(screen, spot, rest)?,
        "ask" => ask_again(screen, spot)?,
        "allowed" => {
            let said = match &spot.asks {
                #[cfg(feature = "full")]
                Asks::Nobody => Ok("This is a new chat. Nothing ran in it.".into()),
                Asks::Local(asking) => Ok(asking.allowed()),
                #[cfg(feature = "full")]
                Asks::Eva(asking) => asking.allowed(),
            };
            say(screen, said)?
        }
        "hooks" => hooks(screen)?,
        "diff" => changes::diff(screen, rest, || read_diff(spot))?,
        "doctor" => return Ok(Some(if doctor(screen, commands)? { Then::Stay } else { Then::Back })),
        #[cfg(feature = "full")]
        "web" => {
            let Some(eva) = &spot.eva else { return Ok(None) };
            let url = format!("{}/{}", eva.base_url().trim_end_matches('/'), spot.page);
            say(screen, open_cmd::show_page(&url).map(|()| format!("Opened {url} in your browser.")))?
        }
        "usage" => usage(screen, spot, rest)?,
        #[cfg(feature = "full")]
        "undo" | "redo" if spot.surface != Surface::Local => {
            let Some((eva, path)) = there(spot, "undo") else { return empty(screen) };
            let redo = name == "redo";
            let ask = |look, also: &[String]| {
                let mut body = json!({"look": look, "redo": redo});
                if !also.is_empty() {
                    body["also"] = json!(also);
                }
                call(eva.as_ref(), "POST", &path, Some(&body)).and_then(Undone::read)
            };
            changes::undo(screen, redo, &ask)?
        }
        #[cfg(feature = "full")]
        "compact" if spot.surface != Surface::Local => {
            let Some((eva, path)) = there(spot, "shorten") else { return empty(screen) };
            let mut body = json!({"chat_model": model_of(&spot.of)});
            if !rest.is_empty() {
                body["focus"] = json!(rest);
            }
            let (done, mut queued) = wait_or_leave_queuing(screen, "Eva writes a summary", move || call(eva.as_ref(), "POST", &path, Some(&body)))?;
            say(screen, done.unwrap_or_else(|| Err("Eva goes on with that by herself. /context shows when it is done.".into())).map(|done| shorter(done["before"].as_u64().zip(done["after"].as_u64()), done.get("session").is_some())))?;
            if !queued.is_empty() {
                let first = queued.remove(0);
                if !queued.is_empty() {
                    screen.editor().give_back(queued);
                }
                return Ok(Some(Then::Say(first)));
            }
        }
        #[cfg(feature = "full")]
        "context" if matches!(spot.of, Of::Work { native: false, .. }) => context(screen, None, &spot.gauges)?,
        #[cfg(feature = "full")]
        "context" if spot.surface != Surface::Local => {
            let Some((eva, path)) = there(spot, "context") else { return empty(screen) };
            match call(eva.as_ref(), "GET", &path, None) {
                Ok(found) => {
                    let part = |name: &str| found["parts"][name].as_u64().unwrap_or(0);
                    let gauges = serde_json::from_value(found["gauges"].clone()).unwrap_or_default();
                    context(screen, Some((part("instructions"), part("conversation"))), &gauges)?
                }
                Err(why) => screen.say(&why, Paint::dim)?,
            }
        }
        #[cfg(feature = "full")]
        "btw" if spot.surface != Surface::Local => {
            let Some(question) = beside(spot, rest) else { return empty(screen) };
            if let Some(said) = question.wait(screen)? {
                aside(screen, said)?
            }
        }
        #[cfg(feature = "full")]
        "tasks" => return tasks(screen, spot).map(Some),
        #[cfg(feature = "full")]
        "find" if spot.surface != Surface::Local => return find(screen, spot, rest).map(Some),
        #[cfg(feature = "full")]
        "memory" => return Ok(Some(if memory(screen, spot, rest)? { Then::Stay } else { Then::Back })),
        #[cfg(feature = "full")]
        "skills" if spot.surface != Surface::Local => match skills(spot) {
            Ok(found) => choose_skill(screen, &found, rest)?,
            Err(why) => screen.say(&why, Paint::bad)?,
        },
        "rename" if spot.surface == Surface::Local => {
            let Some(file) = &spot.session else { return empty(screen) };
            if rest.trim().is_empty() {
                let current = eva_harness::glance(file).and_then(|chat| chat.title).unwrap_or_default();
                let line = if current.is_empty() { "/rename ".to_string() } else { format!("/rename {current}") };
                screen.editor().set(&line);
                return Ok(Some(Then::Stay));
            }
            let safe = crate::front::chat_name::scrub_text(&crate::eva_data_dir(), rest);
            match eva_harness::name_session(file, &safe) {
                Ok(name) => {
                    let _ = screen.set_title(Some(&name));
                    screen.say(&format!("This conversation is called {name} now."), Paint::dim)?;
                }
                Err(why) => screen.say(&format!("The name cannot be written: {why}"), Paint::bad)?,
            }
        }
        #[cfg(feature = "full")]
        "rename" => {
            if rest.trim().is_empty() {
                let current = match &spot.of {
                    Of::Chat { title, .. } => {
                        let t = title.lock().unwrap_or_else(|e| e.into_inner()).clone();
                        if t == "New Chat" { String::new() } else { t }
                    }
                    Of::Work { title, .. } => {
                        let t = title.lock().unwrap_or_else(|e| e.into_inner()).clone();
                        if t == "Work session" { String::new() } else { t }
                    }
                    Of::Nothing => return empty(screen),
                };
                let line = if current.is_empty() { "/rename ".to_string() } else { format!("/rename {current}") };
                screen.editor().set(&line);
                return Ok(Some(Then::Stay));
            }
            let safe = crate::front::chat_name::scrub_text(&crate::eva_data_dir(), rest);
            let done = match (&spot.eva, &spot.of) {
                (Some(eva), Of::Chat { agent, thread, title, .. }) => {
                    call(eva.as_ref(), "PATCH", &format!("/api/dots/{}/threads/{}", encode(agent), encode(thread)), Some(&json!({"title": safe}))).map(|body| {
                        let name = body["title"].as_str().filter(|t| !t.is_empty()).unwrap_or(&safe).to_string();
                        *title.lock().unwrap_or_else(|e| e.into_inner()) = name.clone();
                        name
                    })
                }
                (Some(eva), of @ Of::Work { title, .. }) => {
                    call(eva.as_ref(), "POST", &of.path("rename").unwrap_or_default(), Some(&json!({"title": safe}))).map(|_| {
                        *title.lock().unwrap_or_else(|e| e.into_inner()) = safe.clone();
                        safe
                    })
                }
                _ => return empty(screen),
            };
            if let Ok(name) = &done {
                let _ = screen.set_title(Some(name));
            }
            say(screen, done.map(|name| format!("This conversation is called {name} now.")))?
        }
        #[cfg(feature = "full")]
        "goal" if spot.surface != Surface::Local => goal(screen, spot, rest)?,
        "yolo" => mode(screen, spot, &format!("full {rest}"))?,
        #[cfg(feature = "full")]
        "plugins" if spot.surface == Surface::Work => apps_of_work(screen, spot)?,
        // While Eva works these are taken before they come here.
        "stop" if spot.surface != Surface::Work => screen.say("Eva is not at work.", Paint::dim)?,
        "queue" if spot.surface != Surface::Work => screen.say(NONE, Paint::dim)?,
        #[cfg(feature = "full")]
        "steer" if spot.surface == Surface::Work && rest.is_empty() => screen.say("Write your message behind /steer.", Paint::dim)?,
        "steer" if spot.surface != Surface::Work => {
            if !rest.is_empty() {
                return Ok(Some(Then::Say(rest.into())));
            }
            screen.say("Eva is not at work. Write your message and press Enter.", Paint::dim)?
        }
        _ => return Ok(None),
    }
    Ok(Some(Then::Stay))
}

/// A Work session in which another program works has the models of that program.
fn of_another_program(spot: &Spot) -> bool {
    #[cfg(feature = "full")]
    return matches!(spot.of, Of::Work { native: false, .. });
    #[cfg(not(feature = "full"))]
    {
        let _ = spot;
        false
    }
}

#[cfg(not(feature = "full"))]
/// Without the running Eva the conversation asks its own model.
pub(crate) fn beside(_: &Spot, _: &str) -> Option<super::eva::Beside> {
    None
}

#[cfg(feature = "full")]
/// A question to the running Eva beside the work.
pub(crate) fn beside(spot: &Spot, question: &str) -> Option<Beside> {
    let (eva, path) = there(spot, "aside")?;
    Some(Beside::ask(eva, path, json!({"question": question, "chat_model": model_of(&spot.of)})))
}

fn say<K: Keys, W: Write>(screen: &mut Screen<K, W>, said: Result<String, String>) -> io::Result<()> {
    match said {
        Ok(said) => screen.say(&said, Paint::dim),
        Err(why) => screen.say(&why, Paint::bad),
    }
}

#[cfg(feature = "full")]
/// Eva, and a route of this conversation.
fn there(spot: &Spot, what: &str) -> Option<(Arc<dyn ChatApi>, String)> {
    spot.eva.clone().zip(spot.of.path(what))
}

fn empty<K: Keys, W: Write>(screen: &mut Screen<K, W>) -> io::Result<Option<Then>> {
    screen.say("Nothing was said here yet.", Paint::dim)?;
    Ok(Some(Then::Stay))
}

#[cfg(feature = "full")]
fn model_of(of: &Of) -> Option<&str> {
    match of {
        Of::Chat { model, .. } if !model.is_empty() => Some(model),
        _ => None,
    }
}

/// The three commands that a new person needs. The head of a new chat and the help name them.
pub(crate) const START: &str = "/model chooses the model · /settings changes the rest · /usage counts tokens";

/// The commands in their groups, and how the names are written.
fn help<K: Keys, W: Write>(screen: &mut Screen<K, W>, commands: &[Command]) -> io::Result<()> {
    let paint = screen.paint();
    let wide = commands.iter().filter(|c| !c.help.is_empty()).map(|c| eva_tui::width(&c.name)).max().unwrap_or(0) + 3;
    let mut rows = Vec::new();
    let mut part = |title: &str, group: Option<Group>| {
        let there = commands.iter().filter(|c| !c.help.is_empty() && super::group(&c.name) == group);
        let columns = screen.columns();
        let found: Vec<String> = there
            .flat_map(|c| explained(paint, &format!("/{}", c.name), &c.help, wide, columns))
            .collect();
        if !found.is_empty() {
            rows.push(paint.dim(title));
            rows.extend(found);
            rows.push(String::new());
        }
    };
    for group in Group::ALL {
        part(group.title(), Some(group));
    }
    part("Your own", None);
    screen.lines(&rows)?;
    screen.say(START, Paint::dim)?;
    screen.say("Type / and a word to find a command. ? on the empty line shows the keys.", Paint::dim)
}

fn keys<K: Keys, W: Write>(screen: &mut Screen<K, W>, commands: &[Command], surface: Surface, card: bool) -> io::Result<()> {
    let tmux = std::env::var_os("TMUX").is_some();
    let columns = screen.columns();
    if card {
        let (raw_cols, height) = screen.size();
        let framed = eva_tui::keymap::card(commands, tmux, surface == Surface::Work, raw_cols);
        let fallback = eva_tui::keymap::card_plain(commands, tmux, surface == Surface::Work, columns);
        if surface == Surface::Home {
            let fits = screen.motion() != eva_tui::Motion::Words && raw_cols >= 30 && framed.len() + 2 <= height;
            return screen.rows(if fits { framed } else { fallback });
        }
        return screen.show_card(framed, fallback);
    }
    let paint = screen.paint();
    let all = keys_with(commands, surface, tmux);
    let wide = all.iter().map(|(_, keys, _)| eva_tui::width(keys)).max().unwrap_or(0) + 2;
    let mut rows = Vec::new();
    for group in eva_tui::keymap::KeyGroup::ALL {
        let found: Vec<String> = all
            .iter()
            .filter(|(g, _, _)| *g == group)
            .flat_map(|(_, keys, does)| explained(paint, keys, does, wide, columns))
            .collect();
        if !found.is_empty() {
            if !rows.is_empty() {
                rows.push(String::new());
            }
            rows.push(paint.dim(group.title()));
            rows.extend(found);
        }
    }
    screen.lines(&rows)
}

/// A name and what it does, all of it: beside the name, or below it in a narrow window.
fn explained(paint: Paint, name: &str, does: &str, wide: usize, columns: usize) -> Vec<String> {
    let beside = columns >= wide + 24;
    let (indent, room) = if beside { (wide, columns - wide) } else { (2, columns.saturating_sub(2)) };
    let mut rows = eva_tui::wrap(does, room).into_iter();
    let first = if beside { paint.bold(&eva_tui::pad(name, wide)) + &rows.next().unwrap_or_default() } else { paint.bold(name) };
    std::iter::once(first).chain(rows.map(|row| " ".repeat(indent) + &row)).collect()
}

/// What a mode does. Kept short enough that each explanation fits in an 80-column list.
fn says(mode: Mode, surface: Surface) -> &'static str {
    match mode {
        Mode::Strict if surface == Surface::Local => "Asks before each change and command.",
        Mode::Strict => "Asks before each change, command and web page.",
        Mode::Changes => "Looks and tests alone. Asks for changes and commands.",
        Mode::Edits => "Edits files and tests alone. Asks for other commands.",
        Mode::Smart => "Works in the project. Asks on risky or outside steps.",
        Mode::Everything(_) => "Asks about nothing until /ask. Needs a second yes.",
        Mode::Full => mode.line(),
    }
}

/// The modes that Shift+Tab goes through, from the one that asks most. "Allow everything" is only
/// in a question of Eva.
const ROUND: [Mode; 4] = [Mode::Strict, Mode::Changes, Mode::Edits, Mode::Smart];
const NEEDS_BALANCED: &str = "The other modes need the level Balanced. /mode offers to raise it.";

fn named_mode(word: &str) -> Option<Mode> {
    match word {
        "ask" | "everything" | "strict" | "ask for everything" => Some(Mode::Strict),
        "changes" | "ask for changes" => Some(Mode::Changes),
        "edits" | "accept edits" => Some(Mode::Edits),
        "smart" | "experienced_engineer" => Some(Mode::Smart),
        _ => None,
    }
}

#[cfg(feature = "full")]
fn sent_as(mode: Mode) -> &'static str {
    match mode {
        Mode::Strict => "strict",
        Mode::Edits => "edits",
        Mode::Smart => "experienced_engineer",
        _ => "ask",
    }
}

/// How long full access lasts, besides this conversation.
const LASTS: [(&str, &str); 3] = [("Only in this conversation", ""), ("Always in this folder", "eva starts with it here"), ("Always, in every folder", "eva starts with it")];

/// Full access, for a conversation that this program works on itself.
fn full<K: Keys, W: Write>(screen: &mut Screen<K, W>, spot: &Spot, asking: &LocalAsking, wanted: &str) -> io::Result<()> {
    let folder = spot.folder.clone().unwrap_or_default();
    if matches!(wanted, "never" | "off") {
        asking.ask_again();
        return say(screen, full_access::always(&folder, None));
    }
    // It begins only after the choice: Esc and a wrong word leave everything as it was.
    let begins = Standing::here().begins(&folder);
    let start = match wanted {
        "here" => Some(Start::Folder),
        "always" => Some(Start::All),
        // The person said before that it is always so.
        "" if begins => None,
        "" => {
            let items = LASTS.iter().map(|(name, about)| Item::new(*name, *about)).collect();
            match screen.pick("Full access: how long?", Picker::new(items, 0), false)?.made().as_deref() {
                Some([0]) => None,
                Some([1]) => Some(Start::Folder),
                Some([2]) => Some(Start::All),
                _ => return screen.say("Nothing was changed.", Paint::dim),
            }
        }
        _ => return screen.say("Nothing was changed. Type /mode full, /mode full here, /mode full always or /mode full never.", Paint::dim),
    };
    let active = asking.full();
    if !active && !full_access::confirm(screen)? {
        return Ok(());
    }
    let saved = start.map(|start| full_access::always(&folder, Some(start)));
    // An explicit choice replaces even --yolo. A bare /yolo with an existing
    // standing choice shows no picker and leaves an active grant alone.
    if !active || start.is_some() || !begins {
        let standing = begins || saved.as_ref().is_some_and(Result::is_ok);
        asking.choose_full_access(if standing { FullFor::Folder } else { FullFor::Conversation });
    }
    if !active {
        screen.say(full_access::ON, Paint::warn)?;
    }
    match saved {
        Some(result) => say(screen, result.map(|said| format!("{said} /mode full never ends that."))),
        None if begins => screen.say("eva starts with it here. /mode full never ends that.", Paint::dim),
        None => Ok(()),
    }
}

/// A mode that needs the level Balanced: one yes of the person raises it here. The caller has
/// checked that it is a person.
fn raise_for<K: Keys, W: Write>(screen: &mut Screen<K, W>, mode: Mode, data: &std::path::Path) -> io::Result<bool> {
    let to = WorkLevel::Balanced;
    screen.say(&format!("{} It counts for this whole computer. /level safe lowers it again.", crate::level_cmd::summary(to)), Paint::dim)?;
    let question = format!("{} needs the level {}. Raise it on this computer?", mode.label(), to.title());
    if screen.choose(&question, &[('y', "Yes"), ('n', "No")], || None)? != Answer::Key('y') {
        screen.say("Nothing was changed.", Paint::dim)?;
        return Ok(false);
    }
    match eva_worklevel::set(data, to, SetFrom::Computer) {
        Ok(_) => screen.say(&format!("This computer is at the level {} now.", to.title()), Paint::dim).map(|()| true),
        Err(why) => screen.say(&why.to_string(), Paint::bad).map(|()| false),
    }
}

#[cfg(feature = "full")]
/// The mode that a Work session keeps itself.
fn of_session(spot: &Spot, method: &str, body: Option<&Value>) -> Result<Value, String> {
    let (eva, path) = there(spot, "access").ok_or("This session has no mode to choose.")?;
    call(eva.as_ref(), method, &path, body)
}

/// What Eva does here without a question, in the words that stand below the input.
pub(super) fn asks_now(spot: &Spot, _data: &std::path::Path) -> String {
    #[cfg(feature = "full")]
    if matches!(spot.modes, Modes::Session) {
        return of_session(spot, "GET", None).map(|state| {
            if state["everything"] == true { "Allow everything".into() } else { text(&state, "access").to_string() }
        }).unwrap_or_default();
    }
    let now = match &spot.asks {
        Asks::Local(asking) => asking.now().words,
        #[cfg(feature = "full")]
        Asks::Eva(asking) => asking.now().words,
        #[cfg(feature = "full")]
        Asks::Nobody => String::new(),
    };
    if !now.is_empty() {
        return now;
    }
    match &spot.modes {
        Modes::Local(asking) => asking.mode().label().into(),
        #[cfg(feature = "full")]
        Modes::Sent(mode, usual) => sent_mode(mode, *usual, _data).label().into(),
        _ => String::new(),
    }
}

#[cfg(feature = "full")]
pub(in crate::chat) fn sent_mode(mode: &Mutex<Option<Mode>>, usual: Mode, data: &std::path::Path) -> Mode {
    if !may_choose(data) { Mode::Strict } else { mode.lock().unwrap_or_else(|e| e.into_inner()).unwrap_or(usual) }
}

/// The agent, not a local list of chat modes, decides which options a Work
/// session has and when they take effect. Allow everything has its own check.
#[cfg(feature = "full")]
fn work_mode<K: Keys, W: Write>(screen: &mut Screen<K, W>, spot: &Spot, wanted: &str, data: &std::path::Path) -> io::Result<()> {
    let state = match of_session(spot, "GET", None) {
        Ok(state) => state,
        Err(why) => return screen.say(&why, Paint::bad),
    };
    let Some(options) = state["options"].as_array() else {
        return screen.say("Update the Eva server to see this session's permissions.", Paint::bad);
    };
    let wanted = wanted.to_ascii_lowercase();
    if wanted == "status" || options.is_empty() {
        return screen.say(&work_cmd::access_summary(&state), Paint::dim);
    }
    if matches!(wanted.as_str(), "allow" | "allow everything") {
        return match everything(screen, spot)? {
            Some(all) => allow_everything(screen, all),
            None => screen.say("Allow everything is not offered here.", Paint::dim),
        };
    }

    // Only normal modes go through /access. Never turn a new or dangerous
    // option from the server into a keyboard shortcut to give more access.
    let ids = ["read_only", "strict", "ask", "edits", "experienced_engineer"];
    let find = |id: &str| options.iter().find(|row| row["id"] == id && row["dangerous"] != true);
    let current = text(&state, "effective_trust_mode");
    let safe = state["level"] == "safe" && eva_worklevel::current_level(data) == WorkLevel::Safe;
    let to = match wanted.as_str() {
        "" => {
            screen.say(&work_cmd::access_summary(&state), Paint::dim)?;
            let rows: Vec<_> = ids.iter().filter_map(|id| find(id)).collect();
            if rows.is_empty() {
                return screen.say("There is no access mode to choose here.", Paint::dim);
            }
            let mut items: Vec<_> = rows.iter().map(|row| {
                let mut item = Item::new(text(row, "label"), text(row, "description"));
                if row["allowed"] != true && !safe {
                    item.blocked = text(row, "reason").to_string();
                }
                item
            }).collect();
            let at = rows.iter().position(|row| row["id"] == current).unwrap_or(0);
            let all = everything(screen, spot)?;
            if all.is_some() {
                items.push(Item::new("Allow everything", Mode::Everything(Default::default()).line()));
            }
            let Some(chosen) = screen.pick("Access for this session only", Picker::new(items, at), false)?.made() else { return Ok(()) };
            match rows.get(chosen[0]).copied() {
                Some(row) => text(row, "id"),
                None => return match all {
                    Some(all) => allow_everything(screen, all),
                    None => Ok(()),
                },
            }
        }
        // Shift+Tab never switches a session out of Read only or into Allow everything.
        "next" if state["everything"] == true => return ask_again(screen, spot),
        "next" if current == "read_only" => return screen.say("Read only. Type /mode to change access for this session.", Paint::dim),
        "next" => {
            let at = ids.iter().position(|id| *id == current).unwrap_or(0);
            let next = ids[at + 1..].iter().chain(&ids[1..]).copied()
                .find(|id| find(id).is_some_and(|row| row["allowed"] == true));
            match next {
                Some(id) if id != current => id,
                _ => return screen.say(&work_cmd::access_summary(&state), Paint::dim),
            }
        }
        "read-only" | "read_only" | "read only" => "read_only",
        word => match named_mode(word) {
            Some(mode) => sent_as(mode),
            None => return screen.say("Type /mode for this session's choices or /mode status to see its access.", Paint::dim),
        },
    };
    let Some(option) = find(to) else {
        return screen.say("That mode is not available here. Type /mode to see this session's choices.", Paint::dim);
    };
    let rank = |id: &str| ids.iter().position(|name| *name == id);
    if (rank(to) > rank(current) || option["allowed"] != true) && !person::only(screen, person::gives_more)? {
        return Ok(());
    }
    if option["allowed"] != true {
        let raise = ROUND.into_iter().find(|mode| sent_as(*mode) == to && *mode != Mode::Strict);
        let Some(mode) = raise.filter(|_| safe && option["allowed"] == false) else {
            return screen.say(text(option, "reason"), Paint::warn);
        };
        if !raise_for(screen, mode, data)? {
            return Ok(());
        }
    }

    // The server checks the request and ends prior grants in the same operation.
    // A refused change must not revoke them or claim that a different mode is active.
    match of_session(spot, "POST", Some(&json!({"trust_mode": to}))) {
        Ok(after) if after["trust_mode"] == to && after["everything"] == false => {
            screen.say(&work_cmd::access_summary(&after), Paint::dim)
        }
        Ok(_) => screen.say("Eva did not confirm the change. Type /mode status to check access.", Paint::warn),
        Err(why) => screen.say(&why, Paint::bad),
    }
}

pub(crate) fn mode<K: Keys, W: Write>(screen: &mut Screen<K, W>, spot: &Spot, wanted: &str) -> io::Result<()> {
    mode_in(screen, spot, wanted, &eva_data_dir())
}

pub(in crate::chat) fn ask_again<K: Keys, W: Write>(screen: &mut Screen<K, W>, spot: &Spot) -> io::Result<()> {
    let said = match &spot.asks {
        #[cfg(feature = "full")]
        Asks::Nobody => Ok("This is a new chat. Eva asks in it.".into()),
        Asks::Local(asking) => Ok(asking.ask_again()),
        #[cfg(feature = "full")]
        Asks::Eva(asking) => asking.ask_again(),
    };
    say(screen, said)
}

fn mode_in<K: Keys, W: Write>(screen: &mut Screen<K, W>, spot: &Spot, wanted: &str, data: &std::path::Path) -> io::Result<()> {
    if let Some(more) = ["full", "yolo", "bypass"].iter().find_map(|word| wanted.strip_prefix(word)).filter(|more| more.is_empty() || more.starts_with(' ')) {
        return match &spot.asks {
            Asks::Local(asking) => full(screen, spot, asking, more.trim().trim_start_matches("access").trim()),
            #[cfg(feature = "full")]
            _ if matches!(spot.modes, Modes::Session) => screen.say("Full access is not available in Work. Type /mode for this session's choices.", Paint::dim),
            #[cfg(feature = "full")]
            _ => screen.say("Full access is for a conversation that eva has in a folder: type eva --yolo there.", Paint::dim),
        };
    }
    let now = match &spot.modes {
        Modes::None(why) => return screen.say(why, Paint::dim),
        #[cfg(feature = "full")]
        Modes::Session => return work_mode(screen, spot, wanted, data),
        #[cfg(feature = "full")]
        Modes::Sent(mode, usual) => {
            person::known(screen)?;
            sent_mode(mode, *usual, data)
        }
        Modes::Local(asking) => {
            person::known(screen)?;
            asking.mode()
        }
    };
    let safe = eva_worklevel::current_level(data) < WorkLevel::Balanced;
    let at = ROUND.iter().position(|mode| *mode == now);
    let by_eva = safe && person::find_out(screen, person::gives_more)?;
    let mut note = "";
    let to = match wanted {
        "next" => match ROUND[at.map_or(0, |at| (at + 1) % ROUND.len())] {
            mode if safe && mode != Mode::Strict => {
                note = NEEDS_BALANCED;
                Mode::Strict
            }
            mode => mode,
        },
        "" => {
            let mut items: Vec<Item> = ROUND.iter().map(|mode| {
                let mut item = Item::new(mode.label(), says(*mode, spot.surface));
                if *mode != Mode::Strict && safe && by_eva {
                    item.blocked = "needs the level Balanced, see /level".into();
                }
                item
            }).collect();
            // Only here, where it is read and chosen, and never with Shift+Tab.
            let everything = everything(screen, spot)?;
            if everything.is_some() {
                items.push(Item::new("Allow everything", says(Mode::Everything(Default::default()), spot.surface)));
            }
            let local = match &spot.modes {
                Modes::Local(asking) => Some(asking),
                _ => None,
            };
            if local.is_some() {
                items.push(Item::new(Mode::Full.label(), says(Mode::Full, spot.surface)));
            }
            let last = items.len() - 1;
            let at = if now == Mode::Full { Some(last) } else { at };
            let Some(chosen) = screen.pick("When should Eva ask you?", Picker::new(items, at.unwrap_or(1)), false)?.made() else { return Ok(()) };
            if let Some(asking) = local.filter(|_| chosen[0] == last) {
                return full(screen, spot, asking, "");
            }
            match (ROUND.get(chosen[0]), everything) {
                (Some(mode), _) => *mode,
                (None, Some(all)) => return allow_everything(screen, all),
                (None, None) => return Ok(()),
            }
        }
        word => {
            let word = word.to_lowercase();
            if matches!(word.as_str(), "allow" | "allow everything") {
                if safe {
                    return screen.say(NEEDS_BALANCED, Paint::warn);
                }
                if !person::only(screen, person::gives_more)? {
                    return Ok(());
                }
                return match everything(screen, spot)? {
                    Some(all) => allow_everything(screen, all),
                    None => screen.say("Allow everything is not offered here.", Paint::dim),
                };
            }
            match named_mode(&word) {
                Some(mode) => mode,
                None => return screen.say("Type /mode ask, /mode changes, /mode edits, /mode smart, /mode allow or /mode full. These say what Eva asks you about.", Paint::dim),
            }
        }
    };
    let more = ROUND.iter().position(|mode| *mode == to) > at.or(Some(ROUND.len()));
    let raise = safe && to != Mode::Strict;
    if (more || raise) && !person::only(screen, person::gives_more)? {
        return Ok(());
    }
    if raise && !raise_for(screen, to, data)? {
        return Ok(());
    }
    // Chat changes the mode and ends its old grants in a single request. A
    // rejected choice must not change the mode shown for the running turn.
    let when = match &spot.modes {
        #[cfg(feature = "full")]
        Modes::Sent(mode, _) => {
            // The chat keeps it, also when no message follows. A new chat gets it with its first one.
            let kept = match (&spot.eva, &spot.of, kept_word(to)) {
                (Some(eva), Of::Chat { agent, thread, .. }, Some(word)) => {
                    let body = json!({"dot_id": agent, "thread_id": thread, "mode": word});
                    if let Err(why) = call(eva.as_ref(), "POST", "/api/chat-mode", Some(&body)) {
                        return screen.say(&why, Paint::bad);
                    }
                    true
                }
                _ => false,
            };
            *mode.lock().unwrap_or_else(|e| e.into_inner()) = Some(to);
            if kept { "" } else { " Counts from your next message." }
        }
        Modes::Local(asking) => {
            asking.set_mode(to);
            if let Some(file) = &spot.session {
                asking.keep_beside(file);
            }
            ""
        }
        _ => unreachable!("only a chat or a local conversation uses this menu"),
    };
    let gap = if note.is_empty() { "" } else { " " };
    screen.say(&format!("{}. {}{when}{gap}{note}", to.label(), says(to, spot.surface)), Paint::dim)
}

/// What Eva offers for this conversation, when the level allows it and a person sits here.
fn everything<K: Keys, W: Write>(screen: &mut Screen<K, W>, spot: &Spot) -> io::Result<Option<Everything>> {
    let asks = spot.asks.clone();
    let offer = move || match asks {
        #[cfg(feature = "full")]
        Asks::Nobody => None,
        Asks::Local(asking) => asking.offer(|| {}),
        #[cfg(feature = "full")]
        Asks::Eva(asking) => asking.offer(),
    };
    Ok(wait(screen, "Looking at what is allowed…", offer)?.flatten())
}

fn allow_everything<K: Keys, W: Write>(screen: &mut Screen<K, W>, mut all: Everything) -> io::Result<()> {
    if !person::only(screen, person::gives_more)? {
        return Ok(());
    }
    if !confirmed(screen, &mut all, &mut || None)? {
        return screen.say("Nothing was changed.", Paint::dim);
    }
    match (all.start)([all.boxes[0].1, all.boxes[1].1]) {
        Ok(_) => screen.say("Allowed this session · /ask restores questions", Paint::dim),
        Err(why) => screen.say(&why, Paint::bad),
    }
}

/// The programs of the person at the fixed points, and how one is set.
fn hooks<K: Keys, W: Write>(screen: &mut Screen<K, W>) -> io::Result<()> {
    let lines = own_programs::all();
    let rows: Vec<(&str, String)> = lines.iter().zip(own_programs::POINTS).map(|((name, line), (_, when))| {
        (*name, line.as_ref().map_or_else(|| format!("{when}. None is set."), |line| format!("{when}: {line}")))
    }).collect();
    show_facts(screen, &rows)?;
    screen.say("In a terminal: eva settings set programs.when_done \"your command\". It gets JSON on its input and counts from the next start.", Paint::dim)
}

/// What Eva can use on this computer, as `eva batteries` says it. `all` also names what is ready.
pub(crate) fn batteries<K: Keys, W: Write>(screen: &mut Screen<K, W>, all: bool) -> io::Result<Vec<Battery>> {
    let data = eva_data_dir();
    let Some(list) = wait(screen, "Looking at what is here…", move || crate::batteries::list(&data))? else { return Ok(Vec::new()) };
    let fine = list.iter().filter(|battery| battery.state == State::Ready).count();
    let shown = list.iter().filter(|battery| all || matches!(battery.state, State::Missing | State::SignIn));
    let rows: Vec<(&str, String)> = shown.map(|battery| {
        let next = battery.next.as_ref().map(|next| format!(" {next}")).unwrap_or_default();
        (battery.name, format!("{}. {}{next}", battery.state.words(), battery.about))
    }).collect();
    show_facts(screen, &rows)?;
    if !all {
        screen.say(&format!("{fine} of {} are ready. /plugins shows all.", list.len()), Paint::dim)?;
    }
    Ok(list)
}

/// The same with the offer to get what is missing.
pub(crate) fn what_eva_has<K: Keys, W: Write>(screen: &mut Screen<K, W>) -> io::Result<()> {
    let list = batteries(screen, true)?;
    offer_batteries(screen, &list, person::changes_eva, crate::batteries::install_profile)
}

fn offer_batteries<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    list: &[Battery],
    an_agent: fn() -> bool,
    install_profile: impl FnOnce(crate::batteries::ProfilePlan) -> Result<Vec<crate::batteries::Outcome>, String> + Send + 'static,
) -> io::Result<()> {
    use crate::batteries::{Profile, ProfilePlan, WEB_EXPLANATION};

    let all_plan = ProfilePlan::from_list(Profile::All, list);
    if all_plan.to_install.is_empty() {
        return screen.say("More: eva plugins catalogue, eva plugins add, or eva mcp add.", Paint::dim);
    }
    let balanced_plan = ProfilePlan::from_list(Profile::Balanced, list);
    if list.iter().any(|b| matches!(b.id, "searxng" | "firecrawl" | "search")) {
        screen.say(WEB_EXPLANATION, Paint::dim)?;
    }
    if !all_plan.unavailable.is_empty() {
        let skipped = all_plan
            .unavailable
            .iter()
            .map(|item| format!("{} ({})", item.name, item.state.words()))
            .collect::<Vec<_>>()
            .join(", ");
        screen.say(&format!("Needs prerequisites or sign-in (skipped): {skipped}."), Paint::dim)?;
    }
    let all_names = all_plan
        .to_install
        .iter()
        .map(|item| item.name)
        .collect::<Vec<_>>()
        .join(", ");
    let all_size = all_plan
        .size_summary
        .as_ref()
        .map(|s| format!(" {s}"))
        .unwrap_or_default();
    let (question, choices) = if !balanced_plan.to_install.is_empty() {
        let bal_names = balanced_plan
            .to_install
            .iter()
            .map(|item| item.name)
            .collect::<Vec<_>>()
            .join(", ");
        let bal_size = balanced_plan
            .size_summary
            .as_ref()
            .map(|s| format!(" {s}"))
            .unwrap_or_default();
        (
            format!(
                "Get what needs no sign-in now? Balanced includes {bal_names}.{bal_size} All includes {all_names}.{all_size}"
            ),
            vec![
                ('n', Profile::Manual.title()),
                ('b', Profile::Balanced.title()),
                ('a', Profile::All.title()),
            ],
        )
    } else {
        (
            format!(
                "Get what needs no sign-in now? All includes {all_names}.{all_size}"
            ),
            vec![
                ('n', Profile::Manual.title()),
                ('a', Profile::All.title()),
            ],
        )
    };
    let chosen = match screen.choose(&question, &choices, || None)? {
        Answer::Key('b') => balanced_plan,
        Answer::Key('a') => all_plan,
        _ => return Ok(()),
    };
    if !person::only(screen, an_agent)? {
        return Ok(());
    }
    let label = "Eva is installing the selected batteries";
    match wait_or_leave(screen, label, move || install_profile(chosen))? {
        Some(Ok(done)) => {
            let rows: Vec<(&str, String)> = done
                .iter()
                .filter(|one| one.new || !one.ok || one.missing)
                .map(|one| (one.name, one.said.clone()))
                .collect();
            if !rows.is_empty() {
                show_facts(screen, &rows)?;
            }
            screen.say("Eva uses them from the next start. eva -c goes on with this conversation.", Paint::dim)
        }
        Some(Err(why)) => screen.say(&why, Paint::bad),
        None => screen.say("Eva goes on with that by herself. /plugins shows when it is done.", Paint::dim),
    }
}

#[cfg(feature = "full")]
/// The apps of a Work session, and why one cannot be used.
fn apps_of_work<K: Keys, W: Write>(screen: &mut Screen<K, W>, spot: &Spot) -> io::Result<()> {
    let Some((eva, path)) = there(spot, "apps") else { return Ok(()) };
    let found = match wait(screen, "Looking at the apps…", || call(eva.as_ref(), "GET", &path, None))? {
        Some(Ok(found)) => found,
        Some(Err(why)) => return screen.say(&why, Paint::bad),
        None => return Ok(()),
    };
    let rows = apps_in(&found);
    if rows.is_empty() {
        return screen.say("No app is connected for this session. /web shows where to add one.", Paint::dim);
    }
    let rows: Vec<(&str, String)> = rows.iter().map(|(name, says)| (name.as_str(), says.clone())).collect();
    show_facts(screen, &rows)?;
    screen.say("/web shows where to change this.", Paint::dim)
}

#[cfg(feature = "full")]
/// Those that can be used first.
fn apps_in(found: &Value) -> Vec<(String, String)> {
    let mut apps: Vec<(bool, String, String)> = found["apps"]["apps"].as_array().into_iter().flatten().map(|app| {
        let usable = app["usable"] == true;
        let says = if usable { "can be used" } else { text(app, "why") };
        (!usable, eva_tui::clean(text(app, "label")), eva_tui::clean(says))
    }).collect();
    apps.sort();
    apps.into_iter().map(|(_, name, says)| (name, says)).collect()
}

/// Full access was typed here, so the level does not end it.
fn level_is_now(level: WorkLevel, asks: &Asks) -> String {
    let title = level.title();
    match asks {
        Asks::Local(asking) if asking.full() => format!("This computer is at the level {title} now. Full access stays on in this conversation: /ask ends it."),
        _ => format!("This computer is at the level {title} now. {}", crate::level_cmd::tagline(level)),
    }
}

/// The safety level of this computer. Lowering it is one step. Raising it is only for a person at a
/// terminal of their own, never for a program that Eva or an agent started.
fn level<K: Keys, W: Write>(screen: &mut Screen<K, W>, spot: &Spot, wanted: &str) -> io::Result<bool> {
    const LEVELS: [WorkLevel; 3] = [WorkLevel::Safe, WorkLevel::Balanced, WorkLevel::Turbo];
    let home = eva_data_dir();
    let now = eva_worklevel::current_level(&home);
    let to = if wanted.is_empty() {
        screen.say(&format!("Level {}: {}", now.title(), crate::level_cmd::tagline(now)), Paint::bold)?;
        for change in eva_worklevel::history(&home, 3) {
            screen.say(&format!("{} {} → {}, {}", since_text(&change.at), change.from.title(), change.to.title(), change.set_from.plain()), Paint::dim)?;
        }
        let items = LEVELS.iter().map(|level| Item::new(level.title(), crate::level_cmd::tagline(*level))).collect();
        let at = LEVELS.iter().position(|level| *level == now).unwrap_or(0);
        let Some(chosen) = screen.pick("How much may Eva do on this computer?", Picker::new(items, at), false)?.made() else { return Ok(false) };
        LEVELS[chosen[0]]
    } else {
        match WorkLevel::parse(wanted) {
            Ok(level) => level,
            Err(why) => {
                screen.say(&why, Paint::bad)?;
                return Ok(true);
            }
        }
    };
    if to == now {
        screen.say(&format!("This computer is at the level {}.", to.title()), Paint::dim)?;
        return Ok(true);
    }
    if to > now {
        if !person::only(screen, person::gives_more)? {
            return Ok(true);
        }
        if to == WorkLevel::Turbo {
            for line in turbo_explanation() {
                screen.say(&line, Paint::dim)?;
            }
            let question = format!("Type {TURBO_CONFIRM_PHRASE} to let Eva work on this computer without ever asking:");
            match screen.ask_line(&question, false)? {
                Choice::Made(line) if line.trim() == TURBO_CONFIRM_PHRASE => {}
                _ => {
                    screen.say(&format!("The level stays {}.", now.title()), Paint::dim)?;
                    return Ok(true);
                }
            }
        } else {
            screen.say(crate::level_cmd::summary(to), Paint::dim)?;
            if screen.choose(&format!("Raise the level to {}?", to.title()), &[('y', "Yes"), ('n', "No")], || None)? != Answer::Key('y') {
                screen.say(&format!("The level stays {}.", now.title()), Paint::dim)?;
                return Ok(true);
            }
        }
    }
    say(screen, eva_worklevel::set(&home, to, SetFrom::Computer).map(|_| level_is_now(to, &spot.asks)).map_err(|e| e.to_string()))?;
    Ok(true)
}

pub(crate) fn read_diff(spot: &Spot) -> Result<Diff, String> {
    // The session knows its folder, also on another computer.
    #[cfg(feature = "full")]
    if let (Some(eva), of @ Of::Work { .. }) = (&spot.eva, &spot.of) {
        return call(eva.as_ref(), "GET", &of.path("diff").unwrap_or_default(), None).map(|found| Diff::read(&found));
    }
    spot.folder.as_deref().map_or_else(|| Err("This conversation has no folder.".into()), Diff::of)
}

/// What `eva doctor` found, which also works without the running Eva: only what is not right, and
/// how it gets right. Then what this terminal can do.
fn doctor<K: Keys, W: Write>(screen: &mut Screen<K, W>, commands: &[Command]) -> io::Result<bool> {
    let run = || {
        let program = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut command = std::process::Command::new(program);
        eva_router::with_own_keys(&mut command);
        command.args(["doctor", "--json"]).stdin(std::process::Stdio::null());
        let out = command.output().map_err(|e| e.to_string())?;
        serde_json::from_slice::<Value>(&out.stdout).map_err(|e| e.to_string())
    };
    match wait_or_leave(screen, "Eva looks at everything", run)? {
        Some(Ok(found)) if found["checks"].is_array() => {
            let paint = screen.paint();
            let columns = screen.columns();
            let mut rows = Vec::new();
            let all = || found["checks"].as_array().into_iter().flatten();
            for check in all() {
                let sign = match text(check, "status") {
                    "ok" | "skip" => continue,
                    "warn" => paint.warn("!"),
                    _ => paint.bad(&paint.signs().write(eva_tui::FAILED)),
                };
                rows.push(format!("{sign} {}", paint.bold(&eva_tui::clean(text(check, "title")))));
                for (words, dim) in [(text(check, "detail"), false), (text(check, "fix"), true)] {
                    let words = eva_tui::wrap(&eva_tui::clean(words), columns.saturating_sub(2));
                    rows.extend(words.iter().filter(|row| !row.is_empty()).map(|row| format!("  {}", if dim { paint.dim(row) } else { row.clone() })));
                }
            }
            let fine = all().filter(|check| text(check, "status") == "ok").count();
            let done = paint.ok(&paint.signs().write(eva_tui::DONE));
            rows.push(if rows.is_empty() { format!("{done} Nothing is wrong. {fine} checks passed.") } else { format!("{done} {fine} other checks passed.") });
            screen.lines(&rows)?;
            screen.say("eva doctor in a shell shows every check.", Paint::dim)?;
        }
        None => return Ok(false),
        _ => screen.say("The check did not run. Type eva doctor in a shell.", Paint::bad)?,
    }
    screen.gap()?;
    screen.say("This terminal", Paint::bold)?;
    let facts = look::this_terminal(screen, commands);
    show_facts(screen, &facts)?;
    screen.gap()?;
    screen.say("What Eva can use", Paint::bold)?;
    batteries(screen, false)?;
    Ok(true)
}

/// Days that /usage can look back.
const DAYS: [u64; 3] = [7, 30, 90];
#[cfg(feature = "full")]
/// Rows of days that are shown. More are added up by the week.
const DAY_ROWS: usize = 10;

fn parse_usage_days(wanted: &str) -> Option<u64> {
    match wanted.trim() {
        "" => Some(DAYS[0]),
        raw => DAYS.iter().copied().find(|days| days.to_string() == raw),
    }
}

fn usage<K: Keys, W: Write>(screen: &mut Screen<K, W>, spot: &Spot, wanted: &str) -> io::Result<()> {
    let data = eva_data_dir();
    let plans = crate::usage_cmd::render_usage_plans_live(screen, &data)?;
    screen.gap()?;

    #[cfg(feature = "full")]
    {
        let eva = spot.eva.clone().or_else(|| {
            data.join("secrets.env").is_file().then(|| daemon::connect().ok()).flatten()
        });
        usage_with_eva(screen, spot, wanted, eva.as_deref(), &data, &plans)
    }
    #[cfg(not(feature = "full"))]
    {
        let Some(days) = parse_usage_days(wanted) else {
            return screen.say("Type /usage, /usage 30 or /usage 90. The number is days.", Paint::dim);
        };
        usage_here(screen, spot)?;
        let (by_model, by_account) = crate::front::counted::query_ledger(&data, days);
        crate::usage_cmd::render_ledger_screen(screen, days, &plans, &by_model, &by_account)
    }
}

/// `42% full, 53k of 128k tokens before Eva shortens it`
fn window_words(window: &eva_turns::gauges::Context) -> String {
    let (used, room) = (u128::from(window.used), u128::from(window.room));
    let about = if window.about { "about " } else { "" };
    let then = if window.of == eva_turns::Of::Shorten { " before Eva shortens it" } else { "" };
    format!("{about}{}% full, {} of {} tokens{then}", ((used * 100 + room / 2) / room).min(100), count(window.used), count(window.room))
}

/// The numbers of now. Eva counts on when this terminal does not look, for example while a session
/// goes on in the web app. During an answer the ones below the input can be newer than hers.
fn newest(spot: &Spot) -> Gauges {
    #[cfg(feature = "full")]
    {
        let all = |gauges: &Gauges| gauges.tokens.read + gauges.tokens.reused + gauges.tokens.written;
        let work = matches!(spot.of, Of::Work { .. });
        let found = there(spot, if work { "gauges" } else { "context" }).and_then(|(eva, path)| call(eva.as_ref(), "GET", &path, None).ok());
        let found = found.and_then(|found| serde_json::from_value::<Gauges>(if work { found } else { found["gauges"].clone() }).ok());
        if let Some(found) = found.filter(|found| all(found) >= all(&spot.gauges)) {
            return Gauges { context: found.context.clone().or_else(|| spot.gauges.context.clone()), ..found };
        }
    }
    spot.gauges.clone()
}

fn usage_here<K: Keys, W: Write>(screen: &mut Screen<K, W>, spot: &Spot) -> io::Result<()> {
    let gauges = newest(spot);
    let tokens = &gauges.tokens;
    screen.say("This conversation", Paint::bold)?;
    // "Read" includes reused tokens here as in the daily totals below.
    let total_read = tokens.read + tokens.reused;
    let read_words = if tokens.reused > 0 {
        format!("{} tokens ({} new, {} reused)", count(total_read), count(tokens.read), count(tokens.reused))
    } else if tokens.read > 0 {
        format!("{} tokens (none reused)", count(tokens.read))
    } else {
        "0 tokens".into()
    };
    let mut facts = vec![
        ("Read", read_words),
        ("Written", format!("{} tokens", count(tokens.written))),
    ];
    let cost = crate::usage_cmd::format_conversation_cost(&gauges);
    if !cost.is_empty() {
        facts.push(("Cost", cost.clone()));
    }
    match gauges.context.as_ref().filter(|window| window.room > 0) {
        Some(window) => facts.push(("Room", window_words(window))),
        None => facts.push(("Room", "known after the next answer".into())),
    }
    facts.extend(spot.plan.iter().map(|(name, words)| (name.as_str(), words.clone())));
    show_facts(screen, &facts)?;
    if cost.is_empty() && gauges.cost_unknown {
        screen.say("Cost: not known for this model", Paint::dim)?;
    }
    Ok(())
}


#[cfg(feature = "full")]
fn usage_with_eva<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    spot: &Spot,
    wanted: &str,
    eva: Option<&dyn ChatApi>,
    data: &std::path::Path,
    plans: &[eva_turns::plan_usage::AccountQuota],
) -> io::Result<()> {
    let Some(days) = parse_usage_days(wanted) else {
        return screen.say("Type /usage, /usage 30 or /usage 90. The number is days.", Paint::dim);
    };
    if spot.surface != Surface::Home {
        usage_here(screen, spot)?;
    }
    let (by_model, by_account) = crate::front::counted::query_ledger(data, days);
    let has_ledger = !by_model.is_empty() || !by_account.is_empty();
    if has_ledger {
        crate::usage_cmd::render_ledger_screen(screen, days, plans, &by_model, &by_account)?;
    }
    let Some(eva) = eva else {
        if !has_ledger {
            screen.gap()?;
            return screen.say(
                "No tokens were counted in the last days. Start Eva to count daemon agents too.",
                Paint::dim,
            );
        }
        return Ok(());
    };
    usage_of_all(screen, spot, eva, days)
}

#[cfg(feature = "full")]
/// What all agents used.
fn usage_of_all<K: Keys, W: Write>(screen: &mut Screen<K, W>, spot: &Spot, eva: &dyn ChatApi, days: u64) -> io::Result<()> {
    let found = match call(eva, "POST", "/api/agents/usage", Some(&json!({"days": days, "agent": ""}))) {
        Ok(found) => found,
        Err(why) => return screen.say(&why, Paint::bad),
    };
    screen.gap()?;
    screen.say(&format!("All agents, the last {days} days (read includes reused)"), Paint::bold)?;
    let rows = usage_rows(&found, days);
    let Some(most) = rows.iter().map(|(_, read, written)| read + written).max().filter(|most| *most > 0) else {
        return screen.say("No tokens were counted.", Paint::dim);
    };
    let paint = screen.paint();
    let wide = screen.columns().saturating_sub(46).clamp(4, 30) as u64;
    let rows: Vec<String> = rows
        .into_iter()
        .map(|(day, read, written)| {
            let long = ((read + written) * wide).div_ceil(most) as usize;
            let bar = paint.signs().write(&eva_tui::FULL.repeat(long));
            format!("{}  {}  {}", paint.dim(&day), eva_tui::pad(&format!("{} read, {} written", count(read), count(written)), 30), paint.accent(&bar))
        })
        .collect();
    screen.lines(&rows)?;
    let models: Vec<String> = found["models"].as_array().into_iter().flatten().take(5).filter_map(|row| Some(format!("{} {}", row[0].as_str()?, row[1].as_u64()?))).collect();
    if !models.is_empty() {
        screen.say(&format!("Answers by model: {}", models.join(", ")), Paint::dim)?;
    }
    if daily_cost_unknown(&found, &spot.gauges, &eva_data_dir()) {
        screen.say("Cost: not known for this model", Paint::dim)?;
    }
    Ok(())
}

#[cfg(feature = "full")]
/// Whether the daily usage includes a remote model whose price is not known.
fn daily_cost_unknown(found: &Value, gauges: &Gauges, data: &std::path::Path) -> bool {
    if gauges.cost_unknown {
        return true;
    }
    let lanes = crate::front::models::lanes(data);
    found["models"].as_array().into_iter().flatten().filter_map(|row| row[0].as_str()).any(|name| {
        let plain = name.split_once('/').map_or(name, |(_, rest)| rest);
        if let Some(lane) = lanes.iter().find(|lane| lane.reach.model == name || lane.reach.model == plain || lane.id == name) {
            return match lane.kind.as_str() {
                "vertex" => true,
                "codex" | "cli" => false,
                _ if eva_harness::is_nearby(&lane.reach.base_url) => false,
                _ => eva_turns::model_facts(&lane.reach.base_url, &lane.reach.model)
                    .and_then(|facts| facts.input_price.zip(facts.output_price))
                    .is_none(),
            };
        }
        name.starts_with("vertex/") || eva_model_vertex::is_listed(plain)
    })
}

#[cfg(feature = "full")]
/// The days with tokens, or the weeks when that would be too many rows.
fn usage_rows(found: &Value, days: u64) -> Vec<(String, u64, u64)> {
    let of = |day: &Value, name: &str| day[name].as_u64().unwrap_or(0);
    let mut all: Vec<(String, u64, u64)> = found["daily"].as_object().into_iter().flatten().map(|(day, row)| (day.clone(), of(row, "incoming"), of(row, "outgoing"))).collect();
    all.sort();
    if days as usize > DAY_ROWS {
        // The last week is a whole one.
        all = all.rchunks(7).rev().map(|week| (format!("from {}", week[0].0), week.iter().map(|day| day.1).sum(), week.iter().map(|day| day.2).sum())).collect();
    }
    all.retain(|(_, read, written)| read + written > 0);
    all
}

/// Percentages of `items` that add up to 100, using largest remainder.
fn shares(items: &[u64]) -> Vec<u64> {
    let total: u128 = items.iter().map(|&n| u128::from(n)).sum();
    if total == 0 {
        return vec![0; items.len()];
    }
    let mut whole: Vec<u64> = items.iter().map(|&n| (u128::from(n) * 100 / total) as u64).collect();
    let mut remainders: Vec<(usize, u128)> = items.iter().enumerate().map(|(i, &n)| (i, (u128::from(n) * 100) % total)).collect();
    remainders.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let left = 100_usize.saturating_sub(whole.iter().sum::<u64>() as usize);
    for (i, _) in remainders.into_iter().take(left) {
        whole[i] += 1;
    }
    whole
}

fn round_percent(tokens: u64, room: u64) -> u64 {
    ((u128::from(tokens) * 100 + u128::from(room) / 2) / u128::from(room)) as u64
}

/// The parts of the window. They are brought to the sum that the server counted.
pub(crate) fn context<K: Keys, W: Write>(screen: &mut Screen<K, W>, parts: Option<(u64, u64)>, gauges: &Gauges) -> io::Result<()> {
    let Some(full) = gauges.context.as_ref().filter(|full| full.used > 0) else {
        return match parts {
            Some((instructions, conversation)) if instructions + conversation > 0 => screen.say(
                &format!("About {} tokens: {} for instructions, {} for the conversation. The size of the window is known after the next answer.", count(instructions + conversation), count(instructions), count(conversation)),
                Paint::dim,
            ),
            _ => screen.say("How full the conversation is shows after the next answer.", Paint::dim),
        };
    };
    let room = full.room.max(1);
    let share = |tokens: u64, pct: u64| format!("{} tokens, {pct} %", count(tokens));
    let about = if full.about { "about " } else { "" };
    screen.say(&format!("{about}{} of {} tokens are used", count(full.used), count(room)), Paint::bold)?;
    let free = room.saturating_sub(full.used);
    let mut facts = Vec::new();
    if let Some((instructions, conversation)) = parts {
        // The server counted the whole. Instructions and tools were measured first, so the rest is the conversation.
        let (instructions, conversation) = if instructions > 0 {
            let instructions = instructions.min(full.used);
            (instructions, full.used - instructions)
        } else {
            let conversation = conversation.min(full.used);
            (full.used - conversation, conversation)
        };
        let pct = shares(&[conversation, instructions, free]);
        facts.push(("Conversation", format!("about {}", share(conversation, pct[0]))));
        facts.push(("Instructions and tools", format!("about {}", share(instructions, pct[1]))));
        facts.push(("Free", share(free, pct[2])));
    } else {
        facts.push(("Free", share(free, round_percent(free, room))));
    }
    show_facts(screen, &facts)?;
    let then = match full.of {
        eva_turns::Of::Shorten if full.window > room => format!(
            "The model holds {} tokens. Eva shortens at {}, so that there is room for the answer. /compact does that now.",
            count(full.window),
            count(room),
        ),
        eva_turns::Of::Shorten => "When it is full, Eva makes it shorter by herself. /compact does that now.".into(),
        _ => String::new(),
    };
    screen.say(&then, Paint::dim)
}

/// What came of /compact. OMP does it by itself and tells it later.
pub(crate) fn shorter(done: Option<(u64, u64)>, by_itself: bool) -> String {
    match done {
        Some((before, after)) => format!("The conversation is shorter now: about {} tokens, before {}. Nothing of it is lost.", count(after), count(before)),
        None if by_itself => "The history is being made shorter.".into(),
        None => "There is too little to make shorter.".into(),
    }
}

pub(crate) fn aside<K: Keys, W: Write>(screen: &mut Screen<K, W>, said: Result<String, String>) -> io::Result<()> {
    let said = match said {
        Ok(said) => said,
        Err(why) => return screen.say(&why, Paint::bad),
    };
    screen.say("Beside the work", Paint::bold)?;
    let mut words = eva_tui::Markdown::new(screen.columns(), screen.paint())
        .charts(crate::terminal::shows_charts() && screen.motion() != eva_tui::Motion::Words);
    let shown = words.push(&said) + &words.finish();
    screen.print(&shown)?;
    if !screen.at_line_start() {
        screen.print("\n")?;
    }
    screen.say("This is not part of the conversation.", Paint::dim)
}

#[cfg(feature = "full")]
/// Everything that is at work or waits for the person. Enter opens it here.
fn tasks<K: Keys, W: Write>(screen: &mut Screen<K, W>, spot: &Spot) -> io::Result<Then> {
    let Some(eva) = spot.eva.clone() else { return Ok(Then::Stay) };
    let overview = wait(screen, "Looking at the work…", || Overview::load(eva.as_ref(), 40))?;
    let overview = match overview {
        Some(Ok(overview)) => overview,
        Some(Err(why)) => {
            screen.say(&why.message, Paint::bad)?;
            return Ok(Then::Stay);
        }
        None => return Ok(Then::Back),
    };
    let here = |id: &str| matches!(&spot.of, Of::Work { id: now, .. } if now == id);
    let helpers: Vec<_> = screen.zone_now().helpers.iter().filter(|helper| matches!(helper.state, StepState::Running | StepState::Waiting)).cloned().collect();
    let work: Vec<_> = overview.work.iter().filter(|work| work.running() && !here(&work.id)).collect();
    let runs = call(eva.as_ref(), "GET", "/api/runs?limit=50", None).unwrap_or_default();
    let runs: Vec<&Value> = runs["runs"].as_array().into_iter().flatten().filter(|run| matches!(text(run, "state"), "running" | "waiting" | "queued")).collect();
    if !helpers.is_empty() {
        let columns = screen.columns();
        let rows = helper_rows(&helpers, usize::MAX).into_iter().flat_map(|row| row.wrap(columns, 4)).collect();
        screen.rows(rows)?;
    }
    if work.is_empty() && runs.is_empty() {
        let nothing = if helpers.is_empty() {
            "Nothing else is at work, and nothing waits for you."
        } else {
            "No other session or run is at work, and nothing waits for you."
        };
        screen.say(nothing, Paint::dim)?;
        return Ok(Then::Stay);
    }
    let mut items: Vec<Item> = work.iter().map(|work| Item::new(&work.title, work.detail())).collect();
    items.extend(runs.iter().map(|run| {
        let mut item = Item::new([text(run, "title"), text(run, "id")].into_iter().find(|name| !name.is_empty()).unwrap_or("Run"), format!("run · {}", text(run, "state")));
        item.blocked = "opens in the web app, /web".into();
        item
    }));
    let title = if helpers.is_empty() { "At work now. Enter opens one." } else { "Also at work now. Enter opens one." };
    let Some(chosen) = screen.pick(title, Picker::new(items, 0), false)?.made() else { return Ok(Then::Back) };
    let Some(work) = work.get(chosen[0]) else { return Ok(Then::Back) };
    match work_cmd::connect_work_api() {
        Ok(api) => {
            work_cmd::attach::open(screen, &spot.history, api, &work.id)?;
            if spot.surface == Surface::Home {
                return Ok(Then::Back);
            }
            screen.say("Back in the conversation from before.", Paint::dim)?;
        }
        Err(why) => screen.say(&why.user_message(), Paint::bad)?,
    }
    Ok(Then::Stay)
}

#[cfg(feature = "full")]
/// Words of earlier chats, Work sessions, and folder chats. Enter opens it, and leaving it comes back here.
fn find<K: Keys, W: Write>(screen: &mut Screen<K, W>, spot: &Spot, words: &str) -> io::Result<Then> {
    let Some(eva) = spot.eva.clone() else { return Ok(Then::Stay) };
    let found = match crate::front::chats::find_all(&eva_data_dir(), eva.as_ref(), words) {
        Ok(found) => found,
        Err(why) => {
            screen.say(&why, Paint::bad)?;
            return Ok(Then::Stay);
        }
    };
    if found.is_empty() {
        screen.say(&format!("No earlier chat has {words}."), Paint::dim)?;
        return Ok(Then::Stay);
    }
    let items = found.iter().map(crate::front::chats::FoundChat::item).collect();
    let Some(chosen) = screen.pick("Open which chat?", Picker::new(items, 0), false)?.made() else { return Ok(Then::Back) };
    match found[chosen[0]].clone() {
        crate::front::chats::FoundChat { kind: crate::front::chats::FoundKind::Chat { agent }, id, .. } => {
            let start = daemon::Start { agent: Some(agent), thread: Some(id), folder: spot.folder.clone(), ..Default::default() };
            match daemon::enter(screen, &spot.history, eva, &start, None, !crate::asking_off::started_by_eva())? {
                Ok(_) => screen.say("Back in the conversation from before.", Paint::dim)?,
                Err(why) => screen.say(&why, Paint::bad)?,
            }
        }
        crate::front::chats::FoundChat { kind: crate::front::chats::FoundKind::Work, id, .. } => {
            match work_cmd::connect_work_api() {
                Ok(api) => {
                    work_cmd::attach::open(screen, &spot.history, api, &id)?;
                    screen.say("Back in the conversation from before.", Paint::dim)?;
                }
                Err(_) => screen.say(&format!("Open this Work session with: eva work attach {id}"), Paint::dim)?,
            }
        }
        crate::front::chats::FoundChat { kind: crate::front::chats::FoundKind::Local { folder }, id, .. } => {
            crate::front::chats::open_local(screen, &spot.history, &id, folder)?;
            screen.say("Back in the conversation from before.", Paint::dim)?;
        }
    }
    Ok(Then::Stay)
}

#[cfg(feature = "full")]
/// What Eva remembers in every conversation. A sentence behind the command is added.
fn memory<K: Keys, W: Write>(screen: &mut Screen<K, W>, spot: &Spot, sentence: &str) -> io::Result<bool> {
    const NOTES: &str = "/api/local/memory/core";
    let eva: Arc<dyn ChatApi> = match spot.eva.clone() {
        Some(eva) => eva,
        None => match crate::memory_tools::connect(&eva_data_dir()) {
            Ok(client) => Arc::new(crate::chat::api::LocalEva(client)),
            Err(_) => {
                screen.say("Eva remembers while she runs in the background. Start her with `eva service start`.", Paint::dim)?;
                return Ok(true);
            }
        },
    };
    if !sentence.is_empty() {
        if !person::only(screen, person::changes_eva)? {
            return Ok(true);
        }
        let key: String = sentence.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).take(6).collect::<Vec<_>>().join("-");
        let key: String = key.chars().take(48).collect();
        if key.is_empty() {
            screen.say("Write a sentence behind /memory.", Paint::dim)?;
            return Ok(true);
        }
        let body = json!({"value": sentence, "category": "fact"});
        say(screen, call(eva.as_ref(), "PUT", &format!("{NOTES}/{}", encode(&key)), Some(&body)).map(|_| "Eva remembers that. /memory shows everything.".into()))?;
        return Ok(true);
    }
    let found = match call(eva.as_ref(), "GET", NOTES, None) {
        Ok(found) => found,
        Err(why) => {
            screen.say(&why, Paint::bad)?;
            return Ok(true);
        }
    };
    let notes: Vec<&Value> = found["notes"].as_array().into_iter().flatten().collect();
    if notes.is_empty() {
        screen.say("Eva has no notes yet. /memory and a sentence adds one.", Paint::dim)?;
        return Ok(true);
    }
    let items = notes.iter().map(|note| Item::new(text(note, "value"), text(note, "category"))).collect();
    let Some(chosen) = screen.pick("What Eva remembers. Enter on one to forget it.", Picker::new(items, 0), false)?.made() else { return Ok(false) };
    let note = notes[chosen[0]];
    if note["protected"] == true {
        screen.say("This note belongs to Eva herself and stays.", Paint::dim)?;
        return Ok(true);
    }
    if !person::only(screen, person::changes_eva)? {
        return Ok(true);
    }
    if screen.choose(&format!("Forget \"{}\"?", text(note, "value")), &[('y', "Yes"), ('n', "No")], || None)? != Answer::Key('y') {
        return Ok(false);
    }
    say(screen, call(eva.as_ref(), "DELETE", &format!("{NOTES}/{}", encode(text(note, "key"))), None).map(|_| "Forgotten.".into()))?;
    Ok(true)
}

/// A skill, by its name and what it is for.
pub(crate) type Skill = (String, String);

#[cfg(not(feature = "full"))]
/// Without the running Eva the conversation knows them itself.
pub(crate) fn skills(_: &Spot) -> Result<Vec<Skill>, String> {
    Ok(Vec::new())
}

#[cfg(feature = "full")]
pub(crate) fn skills(spot: &Spot) -> Result<Vec<Skill>, String> {
    let Some(eva) = &spot.eva else { return Ok(Vec::new()) };
    let named = |rows: &Value| -> Vec<Skill> {
        rows.as_array().into_iter().flatten().map(|row| (text(row, "name").to_string(), text(row, "description").to_string())).filter(|(name, _)| !name.is_empty()).collect()
    };
    match &spot.of {
        of @ Of::Work { native: false, .. } => call(eva.as_ref(), "GET", &of.path("commands").unwrap_or_default(), None).map(|found| named(&found["commands"])),
        of => {
            let agent = if let Of::Chat { agent, .. } = of { agent } else { "eva" };
            call(eva.as_ref(), "GET", &format!("/api/local/plugins/native-sources?agent={}&project_id=", encode(agent)), None).map(|found| named(&found["skills"]))
        }
    }
}

/// How a message asks for a skill.
pub(crate) fn use_skill(name: &str, words: &str) -> String {
    format!("Use the skill {name}: {words}")
}

pub(crate) fn choose_skill<K: Keys, W: Write>(screen: &mut Screen<K, W>, found: &[Skill], wanted: &str) -> io::Result<()> {
    if found.is_empty() {
        return screen.say("No skills here. Put a SKILL.md in .eva/skills/<name>/, .agents/skills/<name>/ or .claude/skills/<name>/.", Paint::dim);
    }
    let wanted = wanted.to_lowercase();
    let found: Vec<&Skill> = found.iter().filter(|(name, about)| wanted.is_empty() || name.to_lowercase().contains(&wanted) || about.to_lowercase().contains(&wanted)).collect();
    if found.is_empty() {
        return screen.say("There is no skill like that here.", Paint::dim);
    }
    let items = found.iter().map(|(name, about)| Item::new(name, about)).collect();
    let Some(chosen) = screen.pick("Which skill? Then write what it should do.", Picker::new(items, 0), false)?.made() else { return Ok(()) };
    screen.editor().insert(&use_skill(&found[chosen[0]].0, ""));
    Ok(())
}

#[cfg(feature = "full")]
/// A goal of Eva Native: /goal and the goal, or pause, go on and off.
fn goal<K: Keys, W: Write>(screen: &mut Screen<K, W>, spot: &Spot, wanted: &str) -> io::Result<()> {
    let Some((eva, path)) = there(spot, "goal") else { return Ok(()) };
    let action = match wanted.to_lowercase().as_str() {
        "" => {
            let detail = call(eva.as_ref(), "GET", &format!("{}?tail=1", spot.of.path("").unwrap_or_default().trim_end_matches('/')), None);
            let goal = match detail {
                Ok(detail) => detail["goal"].clone(),
                Err(why) => return screen.say(&why, Paint::bad),
            };
            if goal.is_null() {
                return screen.say("There is no goal. /goal and a sentence sets one, and Eva works on until it is reached.", Paint::dim);
            }
            screen.say(&format!("Goal: {}", text(&goal, "text")), Paint::bold)?;
            let choices: &[(char, &str)] = match text(&goal, "state") {
                "running" => {
                    let note = text(&goal, "note");
                    if !note.is_empty() {
                        screen.say(note, Paint::dim)?;
                    }
                    &[('p', "Pause"), ('o', "Off"), ('n', "Nothing")]
                }
                "paused" => {
                    let note = text(&goal, "note");
                    let msg = if note.is_empty() { "The goal is paused.".into() } else { format!("The goal is paused. {note}") };
                    screen.say(&msg, Paint::dim)?;
                    &[('g', "Go on"), ('o', "Off"), ('n', "Nothing")]
                }
                "stopped" => {
                    screen.say("The goal is off. /goal and a sentence sets a new one.", Paint::dim)?;
                    &[('g', "Go on"), ('n', "Nothing")]
                }
                "ended" => {
                    let msg = if goal["report"]["reached"] == true {
                        "The goal is reached. /goal and a sentence sets a new one.".into()
                    } else {
                        let why = text(&goal["report"], "why");
                        if why.is_empty() {
                            "The goal is not reached. /goal and a sentence sets a new one.".into()
                        } else {
                            let dot = if why.ends_with(['.', '!', '?']) { "" } else { "." };
                            format!("Not finished. {why}{dot} /goal and a sentence sets a new one.")
                        }
                    };
                    return screen.say(&msg, Paint::dim);
                }
                _ => return screen.say("/goal and a sentence sets a new one.", Paint::dim),
            };
            match screen.choose("What about it?", choices, || None)? {
                Answer::Key('p') => "pause",
                Answer::Key('g') => "go_on",
                Answer::Key('o') => "off",
                _ => return Ok(()),
            }
        }
        "pause" => "pause",
        "go on" | "resume" => "go_on",
        "off" | "stop" => "off",
        _ => {
            let body = json!({"mode": "send", "message": wanted, "persistent": {}, "submission_id": work_cmd::next_submission_id()});
            return say(screen, call(eva.as_ref(), "POST", &spot.of.path("input").unwrap_or_default(), Some(&body)).map(|_| "Eva works on until this is reached. /goal pauses it or switches it off.".into()));
        }
    };
    let done = match action {
        "pause" => "The goal waits. /goal go on continues.",
        "go_on" => "Eva goes on with the goal.",
        _ => "The goal is off.",
    };
    say(screen, call(eva.as_ref(), "POST", &path, Some(&json!({"action": action}))).map(|_| done.into()))
}

/// Write a conversation into a new Markdown file of the folder. An older file is never written over.
pub(crate) fn export<K: Keys, W: Write>(screen: &mut Screen<K, W>, folder: Option<&std::path::Path>, title: &str, name: &str, said: &[(bool, String)]) -> io::Result<()> {
    if said.is_empty() {
        return screen.say("Nothing was said here yet.", Paint::dim);
    }
    let folder = folder.map(PathBuf::from).or_else(|| std::env::current_dir().ok()).unwrap_or_default();
    let name = match name {
        "" => {
            let words: Vec<String> = title.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).take(6).map(String::from).collect();
            if words.is_empty() { "chat.md".into() } else { format!("{}.md", words.join("-")) }
        }
        name if name.contains('.') => name.into(),
        name => format!("{name}.md"),
    };
    let file = folder.join(&name);
    let mut out = format!("# {}\n", if title.is_empty() { "Chat with Eva" } else { title });
    for (mine, words) in said {
        out.push_str(&format!("\n## {}\n\n{}\n", if *mine { "You" } else { "Eva" }, words.trim()));
    }
    let written = std::fs::OpenOptions::new().write(true).create_new(true).open(&file).and_then(|mut to| to.write_all(eva_agent::secrets::without_keys(&out).as_bytes()));
    match written {
        Ok(()) => screen.say(&format!("Written to {}.", short_folder(&file)), Paint::dim),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => screen.say(&format!("There is a file {name} already. /export and another name writes a new one."), Paint::warn),
        Err(e) => screen.say(&format!("Could not write {}: {e}", short_folder(&file)), Paint::bad),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_tui::testing::Reader;

    #[test]
    fn the_parts_of_the_window_add_up_to_what_the_server_counted() {
        let full = |used| Gauges { context: Some(eva_turns::gauges::Context { used, room: 10_000, window: 20_000, about: false, of: eva_turns::Of::Shorten }), ..Gauges::default() };
        for (used, want) in [(4_000, ["1k tokens, 10 %", "3k tokens, 30 %", "6k tokens, 60 %"]), (2_000, ["0 tokens, 0 %", "2k tokens, 20 %", "8k tokens, 80 %"])] {
            let (mut screen, paper) = Reader::sit((80, 24), vec![]);
            context(&mut screen, Some((3_000, 9_999)), &full(used)).unwrap();
            assert!(want.iter().all(|part| paper.text().contains(part)), "{}", paper.text());
        }
    }

    #[test]
    fn rename_without_words_offers_the_present_name_and_rename_writes_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = eva_harness::Session::create_in(dir.path(), "chat_r", "/home/user/demo-repo").unwrap();
        session.append_message(eva_harness::Message::user("Fix the shop tests")).unwrap();
        eva_harness::name_session(session.path(), "Repair the shop tests").unwrap();

        let (tx, _rx) = std::sync::mpsc::channel();
        let asking = Arc::new(LocalAsking::new(dir.path().to_path_buf(), tx, (false, false)));
        let spot = Spot {
            surface: Surface::Local,
            #[cfg(feature = "full")]
            eva: None,
            #[cfg(feature = "full")]
            of: Of::Nothing,
            session: Some(session.path().to_path_buf()),
            folder: Some(PathBuf::from("/home/user/demo-repo")),
            asks: Asks::Local(Arc::clone(&asking)),
            modes: Modes::Local(asking),
            gauges: Gauges::default(),
            plan: Vec::new(),
            #[cfg(feature = "full")]
            page: String::new(),
            #[cfg(feature = "full")]
            history: History::for_folder(dir.path(), "demo"),
        };
        let (mut screen, paper) = Reader::sit((80, 24), vec![]);
        let commands = crate::chat::commands::commands_for(Surface::Local);
        let mut no_answer = || Ok(None);

        // Empty /rename prefills the input line with the present name.
        assert!(matches!(run(&mut screen, &spot, &commands, "rename", "", &mut no_answer).unwrap(), Some(Then::Stay)));
        assert_eq!(screen.editor().text(), "/rename Repair the shop tests");

        // /rename with words saves the new name.
        assert!(matches!(run(&mut screen, &spot, &commands, "rename", "Fix cart discounts", &mut no_answer).unwrap(), Some(Then::Stay)));
        assert_eq!(eva_harness::session_name(session.path()).as_deref(), Some("Fix cart discounts"));
        assert!(paper.text().contains("This conversation is called Fix cart discounts now."), "{}", paper.text());
    }

    #[test]
    fn help_lists_show_in_folder_mode_and_shared_run_handles_local_only() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("demo-repo");
        std::fs::create_dir_all(project.join("demo-scene")).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let asking = Arc::new(LocalAsking::new(dir.path().to_path_buf(), tx, (false, false)));
        let local_spot = Spot {
            surface: Surface::Local,
            #[cfg(feature = "full")]
            eva: None,
            #[cfg(feature = "full")]
            of: Of::Nothing,
            session: None,
            folder: Some(project.clone()),
            asks: Asks::Local(Arc::clone(&asking)),
            modes: Modes::None(""),
            gauges: Gauges::default(),
            plan: Vec::new(),
            #[cfg(feature = "full")]
            page: String::new(),
            #[cfg(feature = "full")]
            history: History::for_folder(dir.path(), "demo-show"),
        };
        let local_cmds = crate::chat::commands::commands_for(Surface::Local);
        let mut no_answer = || Ok(None);

        let (mut screen, paper) = Reader::sit((80, 24), vec![]);
        assert!(matches!(run(&mut screen, &local_spot, &local_cmds, "help", "", &mut no_answer).unwrap(), Some(Then::Stay)));
        let help_text = eva_tui::clean(&paper.text());
        assert!(help_text.contains("/show") && help_text.contains("Show a project PNG in this terminal"), "{help_text}");

        // Control bytes in raw_rest are caught even when trailing (before trim).
        let (mut screen, paper) = Reader::sit((80, 24), vec![]);
        assert!(matches!(run(&mut screen, &local_spot, &local_cmds, "show", "demo-scene/preview.png\n", &mut no_answer).unwrap(), Some(Then::Stay)));
        let shown = eva_tui::clean(&paper.text());
        assert!(shown.contains("Only safe PNG files inside this folder"), "{shown}");

        // Non-local surface never handles /show through shared::run.
        let chat_spot = Spot { surface: Surface::Chat, ..local_spot };
        let chat_cmds = crate::chat::commands::commands_for(Surface::Chat);
        let (mut screen, _) = Reader::sit((80, 24), vec![]);
        assert!(run(&mut screen, &chat_spot, &chat_cmds, "show", "demo-scene/preview.png", &mut no_answer).unwrap().is_none());
    }

    #[cfg(feature = "full")]
    #[test]
    fn the_apps_of_a_session_say_why_one_cannot_be_used() {
        let app = |label: &str, usable: bool, why: &str| json!({"label": label, "usable": usable, "why": why});
        let found = json!({"apps": {"apps": [app("Calendar", false, "Switched off for everyone"), app("Mail", true, "")]}});
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(apps_in(&found), [pair("Mail", "can be used"), pair("Calendar", "Switched off for everyone")]);
        assert!(apps_in(&json!({"apps": null})).is_empty(), "this session has no apps of Eva");
    }

    #[test]
    fn a_card_says_everything_in_a_narrow_window() {
        let rows = |columns| explained(Paint::PLAIN, "Ctrl+S", "puts the draft aside, and brings it back", 8, columns);
        assert_eq!(rows(60), ["Ctrl+S  puts the draft aside, and brings it back"]);
        assert_eq!(rows(36), ["Ctrl+S  puts the draft aside, and", "        brings it back"]);
        assert_eq!(rows(24), ["Ctrl+S", "  puts the draft aside,", "  and brings it back"]);
    }

    #[cfg(feature = "full")]
    #[test]
    fn many_days_are_shown_by_the_week() {
        let day = |n: u64| (format!("2026-12-{n:02}"), json!({"incoming": 1, "outgoing": 1}));
        let found = json!({"daily": (1..=30).map(day).collect::<serde_json::Map<_, _>>()});
        assert_eq!(usage_rows(&found, 7).len(), 30, "Eva sends no more than were asked for");
        let weeks = usage_rows(&found, 30);
        assert_eq!((weeks.len(), weeks[0].clone(), weeks[4].clone()), (5, ("from 2026-12-01".into(), 2, 2), ("from 2026-12-24".into(), 7, 7)));
        assert!(usage_rows(&json!({"daily": {"2026-12-01": {"incoming": 0}}}), 7).is_empty());
    }

    #[test]
    fn an_export_never_writes_over_a_file() {
        let folder = tempfile::tempdir().unwrap();
        let said = [(true, "What is 2 + 2?".to_string()), (false, "4".to_string())];
        let (mut screen, paper) = Reader::sit((100, 24), vec![]);
        export(&mut screen, Some(folder.path()), "A sum, please", "", &said).unwrap();
        let file = folder.path().join("a-sum-please.md");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "# A sum, please\n\n## You\n\nWhat is 2 + 2?\n\n## Eva\n\n4\n");
        std::fs::write(&file, "mine").unwrap();
        export(&mut screen, Some(folder.path()), "A sum, please", "", &said).unwrap();
        assert!(paper.text().contains("already") && std::fs::read_to_string(&file).unwrap() == "mine");
    }

    #[test]
    fn context_shares_add_up_to_100_by_largest_remainder() {
        assert_eq!(shares(&[334, 334, 332]), [34, 33, 33]);
        assert_eq!(shares(&[1, 1, 998]), [0, 0, 100]);
        assert_eq!(shares(&[1, 1, 1]).iter().sum::<u64>(), 100);
        let gauges = Gauges {
            context: Some(eva_turns::gauges::Context { used: 668, room: 1_000, window: 1_250, about: false, of: eva_turns::Of::Shorten }),
            ..Gauges::default()
        };
        let (mut screen, paper) = Reader::sit((80, 24), vec![]);
        context(&mut screen, Some((334, 999)), &gauges).unwrap();
        let text = paper.text();
        assert!(text.contains("334 tokens, 34 %") && text.contains("334 tokens, 33 %") && text.contains("332 tokens, 33 %"), "{text}");
    }

    #[cfg(feature = "full")]
    #[test]
    fn mode_explanations_fit_in_80_columns_and_new_words_work() {
        for surface in [Surface::Local, Surface::Chat] {
            let mut items: Vec<Item> = ROUND.iter().map(|mode| Item::new(mode.label(), says(*mode, surface))).collect();
            items.push(Item::new("Allow everything", says(Mode::Everything(Default::default()), surface)));
            items.push(Item::new(Mode::Full.label(), says(Mode::Full, surface)));
            for at in 0..items.len() {
                let rows: Vec<String> = Picker::new(items.clone(), at).view(80, 10).iter().map(eva_tui::Line::plain).collect();
                assert!(rows.iter().all(|row| !row.contains('…')), "cut in 80 columns ({surface:?}, at={at}): {rows:#?}");
            }
        }
        let data = tempfile::tempdir().unwrap();
        eva_worklevel::set(data.path(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        let (send, _rx) = std::sync::mpsc::channel();
        let asking = Arc::new(LocalAsking::new(data.path().to_path_buf(), send, (false, false)));
        let spot = Spot {
            surface: Surface::Local,
            eva: None,
            of: Of::Nothing,
            session: None,
            folder: None,
            asks: Asks::Local(Arc::clone(&asking)),
            modes: Modes::Local(Arc::clone(&asking)),
            gauges: Gauges::default(),
            plan: Vec::new(),
            page: String::new(),
            history: History::for_folder(data.path(), "demo"),
        };
        let (mut screen, paper) = Reader::sit((80, 24), vec![]);
        mode_in(&mut screen, &spot, "ask", data.path()).unwrap();
        assert_eq!(asking.mode(), Mode::Strict);
        mode_in(&mut screen, &spot, "changes", data.path()).unwrap();
        assert_eq!(asking.mode(), Mode::Changes);
        mode_in(&mut screen, &spot, "smart", data.path()).unwrap();
        assert_eq!(asking.mode(), Mode::Smart);
        mode_in(&mut screen, &spot, "everything", data.path()).unwrap();
        assert_eq!(asking.mode(), Mode::Strict);
        mode_in(&mut screen, &spot, "bogus", data.path()).unwrap();
        assert!(paper.text().contains("Type /mode ask, /mode changes, /mode edits, /mode smart, /mode"), "{}", paper.text());
        // /mode allow asks for the second yes, just like choosing the row.
        let (mut screen, paper) = Reader::sit((80, 24), vec![("Allow everything?", vec![eva_tui::testing::key('y')])]);
        mode_in(&mut screen, &spot, "allow", data.path()).unwrap();
        assert!(asking.now().all, "{}", paper.text());
    }

    #[cfg(feature = "full")]
    #[test]
    fn usage_unifies_read_meaning_and_explains_unknown_remote_cost() {
        struct UsageEva(Value);
        impl ChatApi for UsageEva {
            fn base_url(&self) -> String { "http://127.0.0.1:4310".into() }
            fn send(&self, _: &str, _: &str, _: &[(&str, &str)], _: Option<&Value>) -> Result<(u16, Value), crate::chat::api::Refusal> {
                Ok((200, self.0.clone()))
            }
            fn stream(&self, _: &str, _: &[(&str, &str)], _: &Value) -> Result<crate::chat::api::Stream, crate::chat::api::Refusal> {
                unreachable!()
            }
        }
        let eva = UsageEva(json!({
            "daily": { "2026-12-24": { "incoming": 92_000, "outgoing": 1_200 } },
            "models": [["vertex/gemini-2.5-pro", 3]],
        }));
        let gauges = Gauges {
            tokens: eva_turns::gauges::Tokens { read: 24_000, reused: 68_000, written: 1_200, requests: 3 },
            cost: None,
            cost_unknown: true,
            ..Gauges::default()
        };
        let data = tempfile::tempdir().unwrap();
        let spot = Spot {
            surface: Surface::Chat,
            eva: Some(Arc::new(eva)),
            of: Of::Nothing,
            session: None,
            folder: None,
            asks: Asks::Nobody,
            modes: Modes::None(""),
            gauges,
            plan: Vec::new(),
            page: String::new(),
            history: History::for_folder(data.path(), "demo"),
        };
        let (mut screen, paper) = Reader::sit((100, 24), vec![]);
        usage(&mut screen, &spot, "").unwrap();
        let text = paper.text();
        assert!(text.contains("92k tokens (24k new, 68k reused)"), "{text}");
        assert!(text.contains("read includes reused") && text.contains("92k read, 1.2k written"), "{text}");
        assert_eq!(text.matches("Cost: not known for this model").count(), 2, "{text}");
        // Local models do not report unknown cost.
        let local_found = json!({ "models": [["local-demo", 2]] });
        std::fs::write(data.path().join("eva.toml"), "[[lanes]]\nid = \"local\"\nkind = \"openai\"\nenabled = true\nbase_url = \"http://127.0.0.1:8080/v1\"\nmodel = \"local-demo\"\n").unwrap();
        assert!(!daily_cost_unknown(&local_found, &Gauges::default(), data.path()));
    }

    #[test]
    fn usage_here_reflects_free_paid_unknown_and_plan_transitions_without_discarding_usage() {
        let local = eva_router::Lane {
            id: "local".into(),
            label: "Local".into(),
            enabled: true,
            kind: eva_router::LaneKind::OpenAi {
                base_url: "http://127.0.0.1:9/v1".into(),
                model: "demo".into(),
                api_key: String::new(),
                service: String::new(),
            },
            purposes: Vec::new(),
            limits: Default::default(),
            read_only: false,
        };
        let paid_url = "https://usage-here-paid.example.com/v1";
        eva_turns::learn_facts(
            paid_url,
            vec![(
                "paid-demo".into(),
                eva_endpoints::ModelFacts { input_price: Some(2.0), output_price: Some(10.0), ..Default::default() },
            )],
        );
        let paid = eva_router::Lane {
            kind: eva_router::LaneKind::OpenAi {
                base_url: paid_url.into(),
                model: "paid-demo".into(),
                api_key: String::new(),
                service: String::new(),
            },
            ..local.clone()
        };
        let unknown = eva_router::Lane {
            kind: eva_router::LaneKind::Vertex {
                project_id: "demo".into(),
                location: "global".into(),
                model: "cloud-unlisted".into(),
                fast_model: String::new(),
                api_key: None,
                credentials_file: None,
            },
            ..local.clone()
        };
        let plan = eva_router::Lane {
            kind: eva_router::LaneKind::Codex { model: "gpt-5.4".into(), bin: "codex".into(), home: String::new() },
            ..local.clone()
        };
        let data = tempfile::tempdir().unwrap();
        let (send, _rx) = std::sync::mpsc::channel();
        let asking = Arc::new(LocalAsking::new(data.path().to_path_buf(), send, (false, false)));
        let render = |gauges: Gauges| -> String {
            let spot = Spot {
                surface: Surface::Local,
                #[cfg(feature = "full")]
                eva: None,
                #[cfg(feature = "full")]
                of: Of::Nothing,
                session: None,
                folder: None,
                asks: Asks::Local(Arc::clone(&asking)),
                modes: Modes::None(""),
                gauges,
                plan: Vec::new(),
                #[cfg(feature = "full")]
                page: String::new(),
                #[cfg(feature = "full")]
                history: History::for_folder(data.path(), "demo"),
            };
            let (mut screen, paper) = Reader::sit((100, 24), vec![]);
            usage_here(&mut screen, &spot).unwrap();
            paper.text()
        };

        let mut meter = eva_turns::gauges::Meter::new();
        let turn_one = eva_harness::Usage { prompt_tokens: 1_000, completion_tokens: 100, total_tokens: 1_100, cached_tokens: 0 };
        meter.lane(&local, 40_000, 30_000);
        meter.usage(Some(&turn_one), None, false);
        let on_free = render(meter.now());
        assert!(on_free.contains("1k tokens") && on_free.contains("free"), "{on_free}");

        // Free -> known paid (before paid answer): tokens kept, no "free", no false "not known".
        meter.lane(&paid, 40_000, 30_000);
        let on_paid = render(meter.now());
        assert!(on_paid.contains("1k tokens") && !on_paid.contains("free") && !on_paid.contains("not known"), "{on_paid}");

        // Free -> unknown (before answer): tokens kept, no "free", says "Cost: not known for this model".
        meter.lane(&unknown, 200_000, 160_000);
        let on_unknown = render(meter.now());
        assert!(on_unknown.contains("1k tokens") && !on_unknown.contains("free") && on_unknown.contains("Cost: not known for this model"), "{on_unknown}");

        // Free -> plan (before answer): tokens kept, no "free", says "in your plan".
        meter.lane(&plan, 200_000, 160_000);
        let on_plan = render(meter.now());
        assert!(on_plan.contains("1k tokens") && !on_plan.contains("free") && on_plan.contains("in your plan"), "{on_plan}");

        // Paid ($0.30) + Plan ($0.22 worth) -> Free: both kept separately, never added ($0.52) or dropped.
        meter.lane(&paid, 40_000, 30_000);
        meter.usage(
            Some(&eva_harness::Usage { prompt_tokens: 100_000, completion_tokens: 10_000, total_tokens: 110_000, cached_tokens: 0 }),
            None,
            false,
        );
        meter.lane(&plan, 200_000, 160_000);
        meter.usage(
            Some(&eva_harness::Usage { prompt_tokens: 100_000, completion_tokens: 10_000, total_tokens: 110_000, cached_tokens: 80_000 }),
            None,
            false,
        );
        meter.lane(&local, 40_000, 30_000);
        let mixed = render(meter.now());
        assert!(
            mixed.contains("$0.30 · worth $0.22, in your plan") && !mixed.contains("0.52"),
            "{mixed}"
        );
    }

    #[cfg(feature = "full")]
    #[test]
    fn folder_usage_shows_days_when_eva_answers_and_refuses_days_without_eva() {
        struct UsageEva(Value);
        impl ChatApi for UsageEva {
            fn base_url(&self) -> String { "http://127.0.0.1:4310".into() }
            fn send(&self, _: &str, _: &str, _: &[(&str, &str)], _: Option<&Value>) -> Result<(u16, Value), crate::chat::api::Refusal> {
                Ok((200, self.0.clone()))
            }
            fn stream(&self, _: &str, _: &[(&str, &str)], _: &Value) -> Result<crate::chat::api::Stream, crate::chat::api::Refusal> {
                unreachable!()
            }
        }
        let data = tempfile::tempdir().unwrap();
        let gauges = Gauges {
            tokens: eva_turns::gauges::Tokens { read: 900, reused: 0, written: 40, requests: 1 },
            context: Some(eva_turns::gauges::Context { used: 53_000, room: 128_000, window: 160_000, about: false, of: eva_turns::Of::Shorten }),
            ..Gauges::default()
        };
        let spot = Spot {
            surface: Surface::Local,
            eva: None,
            of: Of::Nothing,
            session: None,
            folder: None,
            asks: Asks::Nobody,
            modes: Modes::None(""),
            gauges,
            plan: vec![("Plan, 5 hours".into(), "42% used, starts again in about 2 hours".into())],
            page: String::new(),
            history: History::for_folder(data.path(), "demo"),
        };

        // Without the running Eva and empty ledger: /usage shows this conversation and notes no days counted yet.
        let (mut screen, paper) = Reader::sit((100, 24), vec![]);
        usage_with_eva(&mut screen, &spot, "", None, data.path(), &[]).unwrap();
        let plain = paper.text();
        assert!(plain.contains("This conversation") && plain.contains("No tokens were counted"), "{plain}");
        assert!(plain.contains("41% full, 53k of 128k tokens before Eva shortens it") && plain.contains("42% used, starts again in about 2 hours"), "{plain}");

        // Without the running Eva, when days exist in the ledger: /usage and /usage 30 show them with plan worth,
        // and do NOT say "The running Eva counts the last days, and she does not answer now".
        crate::front::counted::record_ledger(data.path(), "Claude Code", "claude-opus-5.6", "plan", 100_000, 50_000, 35_000, Some(1.12));
        let (mut screen, paper) = Reader::sit((100, 24), vec![]);
        usage_with_eva(&mut screen, &spot, "30", None, data.path(), &[]).unwrap();
        let ledger_out = paper.text();
        assert!(ledger_out.contains("Last 30 days by model") && ledger_out.contains("worth $1.12, in your plan"), "{ledger_out}");
        assert!(!ledger_out.contains("she does not answer now"), "{ledger_out}");

        // With the running Eva answering: /usage 30 and /usage 90 show the days in the folder chat.
        let eva = UsageEva(json!({
            "daily": { "2026-12-24": { "incoming": 5_000, "outgoing": 500 } },
            "models": [["demo-model", 2]],
        }));
        let (mut screen, paper) = Reader::sit((100, 24), vec![]);
        usage_with_eva(&mut screen, &spot, "30", Some(&eva), data.path(), &[]).unwrap();
        let thirty = paper.text();
        assert!(thirty.contains("This conversation") && thirty.contains("All agents, the last 30 days") && thirty.contains("5k read, 500 written"), "{thirty}");
        let (mut screen, paper) = Reader::sit((100, 24), vec![]);
        usage_with_eva(&mut screen, &spot, "bad", Some(&eva), data.path(), &[]).unwrap();
        assert!(paper.text().contains("Type /usage, /usage 30 or /usage 90."), "{}", paper.text());

        // A session that went on elsewhere: her numbers count, unless the ones here are newer.
        let work = |read, eva: Value| Spot {
            surface: Surface::Work,
            eva: Some(Arc::new(UsageEva(eva))),
            of: Of::Work { id: "s1".into(), native: true, title: Arc::new(Mutex::new(String::new())) },
            gauges: Gauges { tokens: eva_turns::gauges::Tokens { read, ..Default::default() }, ..Gauges::default() },
            plan: Vec::new(),
            history: History::for_folder(data.path(), "demo"),
            modes: Modes::None(""),
            page: String::new(),
            session: None,
            folder: None,
            asks: Asks::Nobody,
        };
        let hers = json!({ "tokens": { "read": 700, "written": 20, "reused": 0, "requests": 3 } });
        for (here, says) in [(0, "700 tokens"), (900, "900 tokens")] {
            let spot = work(here, hers.clone());
            let (mut screen, paper) = Reader::sit((100, 24), vec![]);
            usage_here(&mut screen, &spot).unwrap();
            let text = paper.text();
            assert!(text.contains(says) && text.contains("known after the next answer"), "{text}");
        }
    }

    #[test]
    fn context_keeps_measured_instructions_and_gives_the_rest_to_conversation() {
        let full = |used| Gauges {
            context: Some(eva_turns::gauges::Context { used, room: 160_000, window: 200_000, about: false, of: eva_turns::Of::Shorten }),
            ..Gauges::default()
        };
        for (used, estimated_conv, want_conv) in [
            (2_900, 195, "about 200 tokens, 0 %"),
            (8_000, 5_800, "about 5.3k tokens, 3 %"),
            (155_000, 151_000, "about 152k tokens, 95 %"),
            (150_000, 142_000, "about 147k tokens, 92 %"),
        ] {
            let (mut screen, paper) = Reader::sit((80, 24), vec![]);
            context(&mut screen, Some((2_700, estimated_conv)), &full(used)).unwrap();
            let text = paper.text();
            assert!(text.contains("Instructions and tools  about 2.7k tokens"), "moved at {used}:\n{text}");
            assert!(text.contains(want_conv), "conversation at {used}:\n{text}");
        }
    }

    #[test]
    fn context_explains_why_eva_shortens_before_the_full_window() {
        for (window, room, want_window, want_room) in [
            (200_000, 160_000, "200k", "160k"),
            (196_608, 157_286, "197k", "157k"),
        ] {
            let gauges = Gauges {
                context: Some(eva_turns::gauges::Context { used: 3_000, room, window, about: false, of: eva_turns::Of::Shorten }),
                ..Gauges::default()
            };
            let (mut screen, paper) = Reader::sit((120, 24), vec![]);
            context(&mut screen, Some((2_700, 300)), &gauges).unwrap();
            let text = paper.text();
            assert!(
                text.contains(&format!("The model holds {want_window} tokens. Eva shortens at {want_room}, so that there is room for the answer.")),
                "{text}"
            );
        }
    }

    #[cfg(feature = "full")]
    #[test]
    fn tasks_shows_helpers_at_work_in_this_session() {
        use eva_tui::panels::{HelperRow, StepState};
        use eva_tui::testing::{press, show};
        use eva_tui::KeyCode;

        struct TasksEva(Value);
        impl ChatApi for TasksEva {
            fn base_url(&self) -> String { "http://127.0.0.1:4310".into() }
            fn send(&self, _: &str, path: &str, _: &[(&str, &str)], _: Option<&Value>) -> Result<(u16, Value), crate::chat::api::Refusal> {
                let body = match path {
                    "/api/dots" => json!({ "dots": [] }),
                    "/api/today" => json!({}),
                    "/api/local/projects" => json!({ "projects": [] }),
                    "/api/runs?limit=50" => json!({ "runs": [] }),
                    _ if path.starts_with("/api/local/work-sessions") => json!({ "sessions": self.0, "progress": {} }),
                    _ => json!({}),
                };
                Ok((200, body))
            }
            fn stream(&self, _: &str, _: &[(&str, &str)], _: &Value) -> Result<crate::chat::api::Stream, crate::chat::api::Refusal> {
                unreachable!()
            }
        }
        let data = tempfile::tempdir().unwrap();
        let make_spot = |sessions: Value| Spot {
            surface: Surface::Work,
            eva: Some(Arc::new(TasksEva(sessions))),
            of: Of::Work { id: "ws_1".into(), native: true, title: Arc::new(Mutex::new(String::new())) },
            session: None,
            folder: None,
            asks: Asks::Nobody,
            modes: Modes::Session,
            gauges: Gauges::default(),
            plan: Vec::new(),
            page: String::new(),
            history: History::for_folder(data.path(), "demo"),
        };
        let helper = |id: &str, name: &str, doing: &str| HelperRow {
            id: id.into(),
            name: name.into(),
            state: StepState::Running,
            doing: doing.into(),
            ..HelperRow::default()
        };
        let this = json!({ "id": "ws_1", "title": "Main work", "status": "running", "harness": "eva" });

        // Helpers working in this session, nothing else running: list them instead of saying nothing is at work.
        let (mut screen, paper) = Reader::sit((100, 24), vec![]);
        screen.zone().helpers = vec![
            helper("helper_a_2", "Helper 2", "works on: Read README.md"),
            helper("helper_a_1", "Helper 1", "works on: Read shop.py"),
        ];
        tasks(&mut screen, &make_spot(json!([this.clone()]))).unwrap();
        screen.zone().helpers.clear();
        screen.close().unwrap();
        let seen = show(paper.text().as_bytes(), 100).join("\n");
        assert!(seen.contains("Helpers · 2 working"), "{seen}");
        assert!(seen.contains("Helper 2 works on: Read README.md") && seen.contains("Helper 1 works on: Read shop.py"), "{seen}");
        assert!(seen.contains("No other session or run is at work"), "{seen}");
        assert!(!seen.contains("Nothing else is at work"), "{seen}");

        // Helpers working here and another session running: print the helpers and still offer the other session.
        let other = json!({ "id": "ws_2", "title": "Fix tests", "status": "running", "harness": "eva", "project_name": "demo-repo" });
        let (mut screen, paper) = Reader::sit((100, 24), vec![("Fix tests", vec![press(KeyCode::Esc)])]);
        screen.zone().helpers = vec![helper("helper_a_1", "Helper 1", "works on: Read shop.py")];
        tasks(&mut screen, &make_spot(json!([this.clone(), other]))).unwrap();
        screen.zone().helpers.clear();
        screen.close().unwrap();
        let seen = show(paper.text().as_bytes(), 100).join("\n");
        assert!(seen.contains("Helpers · 1 working") && seen.contains("Helper 1 works on: Read shop.py"), "{seen}");
        assert!(paper.text().contains("Also at work now. Enter opens one."), "{}", paper.text());

        // No helpers and no other session: keep the quiet message.
        let (mut screen, paper) = Reader::sit((100, 24), vec![]);
        tasks(&mut screen, &make_spot(json!([this]))).unwrap();
        screen.close().unwrap();
        let seen = show(paper.text().as_bytes(), 100).join("\n");
        assert!(seen.contains("Nothing else is at work, and nothing waits for you."), "{seen}");
        assert!(!seen.contains("Helpers"), "{seen}");
    }

    #[cfg(feature = "full")]
    #[test]
    fn goal_reports_reached_without_running_choices_and_allows_a_new_one() {
        use eva_tui::testing::{key, show};

        struct GoalEva {
            goal: Mutex<Value>,
            posts: Mutex<Vec<(String, Value)>>,
        }
        impl ChatApi for GoalEva {
            fn base_url(&self) -> String { "http://127.0.0.1:4310".into() }
            fn send(&self, method: &str, path: &str, _: &[(&str, &str)], body: Option<&Value>) -> Result<(u16, Value), crate::chat::api::Refusal> {
                if method == "GET" {
                    return Ok((200, json!({ "goal": self.goal.lock().unwrap().clone() })));
                }
                let sent = body.cloned().unwrap_or(Value::Null);
                self.posts.lock().unwrap().push((path.into(), sent.clone()));
                if path.ends_with("/goal") {
                    let state = self.goal.lock().unwrap()["state"].as_str().unwrap_or("").to_string();
                    let ok = match (sent["action"].as_str().unwrap_or(""), state.as_str()) {
                        ("pause", "running") | ("go_on", "paused" | "stopped") | ("off", "running" | "paused") => true,
                        _ => false,
                    };
                    if !ok {
                        return Ok((409, json!({ "code": "no_goal", "error": "No goal is running in this session." })));
                    }
                }
                Ok((200, json!({ "ok": true })))
            }
            fn stream(&self, _: &str, _: &[(&str, &str)], _: &Value) -> Result<crate::chat::api::Stream, crate::chat::api::Refusal> {
                unreachable!()
            }
        }
        let data = tempfile::tempdir().unwrap();
        let make = |current: Value| {
            let eva = Arc::new(GoalEva { goal: Mutex::new(current), posts: Mutex::default() });
            let spot = Spot {
                surface: Surface::Work,
                eva: Some(Arc::clone(&eva) as Arc<dyn ChatApi>),
                of: Of::Work { id: "ws_1".into(), native: true, title: Arc::new(Mutex::new(String::new())) },
                session: None,
                folder: None,
                asks: Asks::Nobody,
                modes: Modes::Session,
                gauges: Gauges::default(),
                plan: Vec::new(),
                page: String::new(),
                history: History::for_folder(data.path(), "demo"),
            };
            (eva, spot)
        };

        // Reached goal: say so, never offer Pause/Go on/Off, and allow setting a new goal.
        let reached = json!({ "text": "Write notes.txt and check it.", "state": "ended", "report": { "reached": true, "why": "Checked." } });
        let (eva, spot) = make(reached);
        let (mut screen, paper) = Reader::sit((100, 24), vec![("What about it?", vec![key('o')])]);
        goal(&mut screen, &spot, "").unwrap();
        screen.close().unwrap();
        let seen = show(paper.text().as_bytes(), 100).join("\n");
        assert!(seen.contains("Goal: Write notes.txt and check it."), "{seen}");
        assert!(seen.contains("The goal is reached. /goal and a sentence sets a new one."), "{seen}");
        assert!(!paper.text().contains("What about it?") && !seen.contains("No goal is running"), "{seen}");
        assert!(eva.posts.lock().unwrap().is_empty());

        let (mut screen, paper) = Reader::sit((100, 24), vec![]);
        goal(&mut screen, &spot, "Write summary.txt and verify it.").unwrap();
        screen.close().unwrap();
        let seen = show(paper.text().as_bytes(), 100).join("\n");
        assert!(seen.contains("Eva works on until this is reached."), "{seen}");
        let posts = eva.posts.lock().unwrap().clone();
        assert_eq!(posts.len(), 1);
        assert!(posts[0].0.ends_with("/input") && posts[0].1["message"] == "Write summary.txt and verify it." && posts[0].1["persistent"].is_object());

        // Ended without reaching: no Pause/Go on/Off choices either.
        let ended = json!({ "text": "Finish the migration.", "state": "ended", "report": { "reached": false, "why": "The time is up." } });
        let (eva, spot) = make(ended);
        let (mut screen, paper) = Reader::sit((100, 24), vec![("What about it?", vec![key('o')])]);
        goal(&mut screen, &spot, "").unwrap();
        screen.close().unwrap();
        let seen = show(paper.text().as_bytes(), 100).join("\n");
        assert!(seen.contains("Not finished. The time is up. /goal and a sentence sets a new one."), "{seen}");
        assert!(!paper.text().contains("What about it?") && eva.posts.lock().unwrap().is_empty());

        // Running, paused, stopped: only offer the choices the daemon accepts in that state.
        let (eva, spot) = make(json!({ "text": "Run tests.", "state": "running" }));
        let (mut screen, paper) = Reader::sit((100, 24), vec![("What about it?", vec![key('p')])]);
        goal(&mut screen, &spot, "").unwrap();
        screen.close().unwrap();
        assert!(paper.text().contains("[p] Pause") && paper.text().contains("[o] Off") && !paper.text().contains("[g] Go on"), "{}", paper.text());
        assert_eq!(eva.posts.lock().unwrap()[0].1, json!({ "action": "pause" }));

        let (eva, spot) = make(json!({ "text": "Run tests.", "state": "paused", "note": "" }));
        let (mut screen, paper) = Reader::sit((100, 24), vec![("What about it?", vec![key('g')])]);
        goal(&mut screen, &spot, "").unwrap();
        screen.close().unwrap();
        assert!(paper.text().contains("The goal is paused.") && paper.text().contains("[g] Go on") && paper.text().contains("[o] Off") && !paper.text().contains("[p] Pause"), "{}", paper.text());
        assert_eq!(eva.posts.lock().unwrap()[0].1, json!({ "action": "go_on" }));

        let (eva, spot) = make(json!({ "text": "Run tests.", "state": "stopped" }));
        let (mut screen, paper) = Reader::sit((100, 24), vec![("What about it?", vec![key('g')])]);
        goal(&mut screen, &spot, "").unwrap();
        screen.close().unwrap();
        assert!(paper.text().contains("The goal is off.") && paper.text().contains("[g] Go on") && !paper.text().contains("[p] Pause") && !paper.text().contains("[o] Off"), "{}", paper.text());
        assert_eq!(eva.posts.lock().unwrap()[0].1, json!({ "action": "go_on" }));
    }

    #[test]
    fn plugins_offers_manual_balanced_and_all_and_blocks_agents() {
        use crate::batteries::{Offer, Outcome, Profile};
        use eva_tui::testing::key;

        let list = vec![
            Battery { id: "browser", name: "Browser", state: State::Missing, about: "No browser.".into(), offer: Some(Offer { what: "Chromium".into(), megabytes: Some(120) }), next: None },
            Battery { id: "searxng", name: "SearXNG", state: State::Missing, about: "Needs Docker.".into(), offer: None, next: Some("Install Docker.".into()) },
            Battery { id: "firecrawl", name: "Firecrawl Local", state: State::Missing, about: "Not installed.".into(), offer: Some(Offer { what: "via cargo".into(), megabytes: Some(45) }), next: None },
        ];

        // Pressing `n` keeps the expected prompt text and installs nothing.
        let picked = Arc::new(std::sync::Mutex::new(None));
        let picked_clone = Arc::clone(&picked);
        let (mut screen, paper) = Reader::sit((120, 24), vec![("Get what needs no sign-in now", vec![key('n')])]);
        offer_batteries(&mut screen, &list, || false, move |p| {
            *picked_clone.lock().unwrap() = Some(p.profile);
            Ok(Vec::new())
        }).unwrap();
        let text = paper.text();
        assert!(text.contains("Get what needs no sign-in now") && text.contains("Browser"), "{text}");
        assert!(text.contains("SearXNG runs in local Docker"), "{text}");
        assert!(text.contains("Needs prerequisites or sign-in (skipped): SearXNG"), "{text}");
        assert_eq!(*picked.lock().unwrap(), None);

        // Pressing `b` installs Balanced; pressing `a` installs All.
        for (choice, want) in [('b', Profile::Balanced), ('a', Profile::All)] {
            let picked = Arc::new(std::sync::Mutex::new(None));
            let picked_clone = Arc::clone(&picked);
            let (mut screen, paper) = Reader::sit((120, 24), vec![("Get what needs no sign-in now", vec![key(choice)])]);
            offer_batteries(&mut screen, &list, || false, move |p| {
                *picked_clone.lock().unwrap() = Some(p.profile);
                Ok(vec![Outcome { id: "firecrawl", name: "Firecrawl Local", ok: true, new: true, missing: false, said: "installed".into() }])
            }).unwrap();
            assert_eq!(*picked.lock().unwrap(), Some(want));
            assert!(paper.text().contains("Firecrawl Local"), "{}", paper.text());
        }

        // An agent cannot install even if `a` is pressed.
        let picked = Arc::new(std::sync::Mutex::new(None));
        let picked_clone = Arc::clone(&picked);
        let (mut screen, paper) = Reader::sit((120, 24), vec![("Get what needs no sign-in now", vec![key('a')])]);
        offer_batteries(&mut screen, &list, || true, move |p| {
            *picked_clone.lock().unwrap() = Some(p.profile);
            Ok(Vec::new())
        }).unwrap();
        assert_eq!(*picked.lock().unwrap(), None);
        assert!(paper.text().contains("Only a person can do that"), "{}", paper.text());
    }
}
