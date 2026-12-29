//! `eva chat`: a conversation on the terminal, with the running Eva or without it.

#[cfg(feature = "full")]
pub(crate) mod api;
pub(crate) mod ask_card;
#[cfg(feature = "full")]
pub(crate) mod daemon;
pub(crate) mod details;
pub(crate) mod facts;
#[cfg(feature = "full")]
#[cfg(test)]
pub(crate) mod fake;
pub(crate) mod commands;
mod files;
pub(crate) mod helper;
pub(crate) mod helpers_seen;
pub(crate) mod helpers_window;
pub(crate) mod local;
pub(crate) mod menu_state;
mod own_message;
pub(crate) mod place;
#[cfg(feature = "full")]
mod setup;
pub(crate) mod steps_window;
#[cfg(feature = "full")]
pub(crate) mod talk;
pub(crate) mod turn;
pub(crate) mod words;
pub(crate) mod working;

pub(crate) use own_message::{show_message, show_own};

use crate::clipboard::{Board, Way};
use crate::front::{self as door, Ask, Which};
use crate::harness_cmd::{self, HarnessCommonArgs};
use crate::{emit_error, eva_data_dir, terminal, Style};
#[cfg(feature = "full")]
use eva_harness::DEFAULT_COMMAND_TIMEOUT_MAX;
use clap::{Args, Parser};
use eva_tui::{
    parse_command, Action, Command, Editor, History, Item, Keys, Message, Motion, OnlyText, Paint, Picker, Press, RawMode, Screen, TerminalKeys, Typed,
};
use commands::own::{self, Own};
use commands::shared::{self, Asks, Skill, Spot, Then};
use commands::{commands_for, shell, Surface};
use facts::Facts;
use helper::ChatHelper;
use std::collections::VecDeque;
use std::io::{self, IsTerminal, Stdout, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

#[derive(Args, Debug, Clone)]
pub(crate) struct ChatArgs {
    #[command(flatten)]
    pub(crate) common: HarnessCommonArgs,

    #[cfg(feature = "full")]
    /// Talk to this agent of the running Eva, by name (see `eva agents`).
    #[arg(long, value_name = "NAME", conflicts_with = "local")]
    pub(crate) agent: Option<String>,

    #[cfg(feature = "full")]
    /// Open this chat of the running Eva by its ID (see `eva sessions`).
    #[arg(long, value_name = "ID", conflicts_with_all = ["local", "continue_session"])]
    pub(crate) thread: Option<String>,

    /// Talk to a model straight from this command, as eva alone does in a folder.
    #[arg(long)]
    pub(crate) local: bool,
}

impl ChatArgs {
    /// The options of `eva chat` as a person would type them.
    pub(crate) fn of(options: &[&str]) -> Self {
        Self::typed(options).unwrap_or_else(|why| why.exit())
    }

    pub(crate) fn typed(options: &[impl AsRef<str>]) -> Result<Self, clap::Error> {
        #[derive(Parser)]
        struct Typed {
            #[command(flatten)]
            args: ChatArgs,
        }
        Typed::try_parse_from(std::iter::once("eva chat").chain(options.iter().map(AsRef::as_ref))).map(|typed| typed.args)
    }

    #[cfg(feature = "full")]
    /// The first option that only works without the running Eva.
    fn needs_local(&self) -> Option<&'static str> {
        let c = &self.common;
        [
            ("--preset", c.preset.is_some()),
            ("--no-workers", c.no_workers),
            ("--server", c.server.is_some()),
            ("--window", c.window.is_some()),
            ("--provider", c.provider.is_some()),
            ("--project", c.project.is_some()),
            ("--location", c.location.is_some()),
            ("--session", c.session.is_some()),
            ("--yolo", c.yolo),
            ("--add-dir", !c.add_dirs.is_empty()),
            ("--system-prompt", c.system_prompt.is_some()),
            ("--append-system-prompt", c.append_system_prompt.is_some()),
            ("--allow", c.allow.is_some()),
            ("--max-steps", c.max_steps != harness_cmd::DEFAULT_MAX_STEPS),
            ("--no-web", c.no_web),
            ("--kit", !c.kits.is_empty()),
            ("--no-kits", c.no_kits),
            ("--plugin", !c.plugins.is_empty()),
            ("--plugins", c.all_plugins),
            ("--no-plugins", c.no_plugins),
            ("--allow-tool", !c.allow_tools.is_empty()),
            ("--command-timeout", c.command_timeout != DEFAULT_COMMAND_TIMEOUT_MAX.as_secs()),
            ("--tuning", !c.tuning.is_empty()),
        ]
        .into_iter()
        .find_map(|(name, given)| given.then_some(name))
    }
}

/// A person can read and answer on this terminal.
pub(crate) fn at_terminal() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

pub(crate) type Term = Screen<TerminalKeys, Stdout>;

/// Take over the terminal for a chat. Raw mode ends when the guard is dropped. With `notices` the
/// terminal tells the person when they are needed; the running Eva has notices of her own.
pub(crate) fn open_terminal(notices: bool) -> io::Result<(RawMode, Term, History)> {
    let folder = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let history = History::for_folder(&eva_data_dir().join("terminal"), &folder.to_string_lossy());
    let mut editor = Editor::with_past(history.load_all(), &[]);
    editor.elsewhere = Some(commands::is_somewhere);
    editor.mark_with(words::marks);
    let raw = RawMode::enter()?;
    let wishes = terminal::Wishes::here();
    let paint = terminal::meet(&wishes);
    let mut screen = Screen::new(TerminalKeys, io::stdout(), paint, editor);
    terminal::put_on(&mut screen, &wishes, &folder, notices);
    for mistake in &wishes.mistakes {
        screen.say(mistake, Paint::warn)?;
    }
    Ok((raw, screen, history))
}

/// Without `--agent` and `--thread` it is the same conversation as `eva` alone: Eva in this folder.
/// That one waits for nothing, so it is asked only for the others who started this command.
pub(crate) fn run(args: &ChatArgs, json: bool, style: &Style) -> io::Result<ExitCode> {
    if let Err(msg) = harness_cmd::check_args(&args.common) {
        return emit_error(&msg, json, 2);
    }
    let terminal = at_terminal() && !json;
    #[cfg(feature = "full")]
    if args.agent.is_some() || args.thread.is_some() {
        if let Some(option) = args.needs_local().or(args.local.then_some("--local")).or(json.then_some("--json")) {
            let msg = format!("{option} works without the running Eva, --agent and --thread need it. Use one or the other.");
            return emit_error(&msg, json, 2);
        }
        return match daemon::connect() {
            Ok(api) => daemon::run(api, args, terminal, !crate::asking_off::started_by_eva(), style),
            Err(why) => emit_error(&why.user_message(), json, 1),
        };
    }
    if !terminal {
        return harness_cmd::run_plain_chat(&args.common, json);
    }
    let which = match args.common.session.as_deref().map(str::trim).filter(|id| !id.is_empty()) {
        Some(id) => Which::Named(id.into()),
        None if args.common.continue_session => Which::Last,
        None => Which::New,
    };
    door::run(Ask { args: args.common.clone(), which, first: None, model: None }, style)
}

/// Whoever answers in a conversation.
pub(crate) trait Side<K: Keys, W: Write> {
    fn surface(&self) -> Surface;
    /// The "/" commands that work here now.
    fn commands(&self) -> Vec<Command> {
        commands_for(self.surface())
    }
    /// Where the person is, for the commands that are the same everywhere.
    fn spot(&self) -> Spot;
    /// Send one message and show the answer. `Ok(false)` ends the chat.
    fn turn(&mut self, screen: &mut Screen<K, W>, message: &Message, waiting: &mut VecDeque<Message>) -> io::Result<bool>;
    /// Run a pending goal or automatic follow-up step when no owner message is waiting.
    /// Returns `Ok(Some(true))` if a step ran and the chat continues, `Ok(Some(false))` to leave,
    /// or `Ok(None)` when nothing automatic is waiting.
    fn next_auto(&mut self, _screen: &mut Screen<K, W>, _waiting: &mut VecDeque<Message>) -> io::Result<Option<bool>> {
        Ok(None)
    }
    /// Run a command that only this kind of conversation knows.
    fn command(&mut self, screen: &mut Screen<K, W>, name: &str, rest: &str) -> io::Result<Then>;
    /// A command can have changed when Eva asks. The line below the input then says it at once.
    fn look_again(&mut self) {}
    /// Stay with an answer that is already under way in this chat. `Ok(false)` ends the chat.
    fn catch_up(&mut self, _: &mut Screen<K, W>, _: &mut VecDeque<Message>) -> io::Result<bool> {
        Ok(true)
    }
    /// How long the screen may wait before it is brought up to date.
    fn tick(&self) -> Duration {
        Duration::from_secs(1)
    }
    /// The person wants to go on: what is still changing above the input is printed now.
    fn go_on_from_head(&mut self, _: &mut Screen<K, W>) -> io::Result<()> {
        Ok(())
    }
    /// Enter on the empty line.
    fn nothing_typed(&mut self, _: &mut Screen<K, W>) -> io::Result<()> {
        Ok(())
    }
    /// What the message line knows about files, the clipboard and "@".
    fn helper(&self) -> ChatHelper;
    /// What the status line and the window of the steps tell.
    fn facts(&self) -> &Facts;
    /// Remember pasted parts of a sent message so Ctrl+O can show them whole.
    fn record_paste(&mut self, _message: &Message) {}
    /// The last answer the way the model wrote it.
    fn last_answer(&mut self) -> Result<Option<String>, String>;
    /// What the sign-in of this conversation says about its limits, for /usage. Empty when nothing does.
    fn plan_used(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    /// The skills that a message can name.
    fn skills(&self) -> Vec<Skill> {
        shared::skills(&self.spot()).unwrap_or_default()
    }
    /// Commands used most recently, for the "/" menu order at start.
    fn recent_commands(&self) -> Vec<String> {
        Vec::new()
    }
    /// Remember that `name` was run, when this side persists recency.
    fn remember_command(&mut self, _name: &str) {}
}

/// The commands of Eva, and behind them the files of the person and of the project.
pub(crate) fn with_own(commands: Vec<Command>, spot: &Spot) -> (Vec<Command>, Vec<Own>) {
    let own = own::all(spot.folder.as_deref(), &commands);
    (commands.into_iter().chain(own.iter().map(Own::command)).collect(), own)
}

/// Update live states in the "/" menu from the already-known `facts`.
pub(crate) fn refresh_menu_states<K: Keys, W: Write>(screen: &mut Screen<K, W>, facts: &Facts, waiting: usize) {
    let theme = screen.paint().theme().name.as_str();
    let state = menu_state::MenuState::from_facts(facts, theme, waiting);
    screen.set_command_states(|name| state.value(name));
}

/// Read and answer until the person leaves.
pub(crate) fn converse<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    side: &mut dyn Side<K, W>,
    history: &History,
    first: Option<Message>,
) -> io::Result<()> {
    let mut waiting: VecDeque<Message> = first.into_iter().collect();
    commands::person::begin();
    let recent = side.recent_commands();
    if !recent.is_empty() {
        screen.editor().set_recent(recent);
    }
    let (mut commands, mut own) = with_own(side.commands(), &side.spot());
    screen.editor().offer(&commands);
    refresh_menu_states(screen, side.facts(), waiting.len());
    screen.help_with(Box::new(side.helper()));
    while side.catch_up(screen, &mut waiting)? {
        refresh_menu_states(screen, side.facts(), waiting.len());
        // Without redrawing, what was typed stands on the screen already.
        let shown = waiting.is_empty() && screen.motion() == Motion::Words;
        let message = match waiting.pop_front() {
            Some(message) => message,
            None => {
                if let Some(keep_going) = side.next_auto(screen, &mut waiting)? {
                    if !keep_going {
                        break;
                    }
                    continue;
                }
                match {
                    screen.editor().blank_counts = true;
                    let action = screen.poll(side.tick(), false);
                    screen.editor().blank_counts = false;
                    action?
                } {
                    Some(Action::Submit(message)) => message,
                    Some(Action::Leave) => break,
                    Some(Action::Steps) => {
                        steps_window::steps_window(screen, side.facts(), &mut || true)?;
                        continue;
                    }
                    Some(Action::Press(Press::Helpers)) => {
                        helpers_window::helpers_window(screen, side.facts(), "", &mut || true)?;
                        continue;
                    }
                    Some(Action::Press(press)) => {
                        side.go_on_from_head(screen)?;
                        let (name, rest) = commands::of_press(press);
                        if commands.iter().any(|command| command.name == name) {
                            side.go_on_from_head(screen)?;
                            match act(screen, side, &commands, &own, name, rest)? {
                                Then::Leave => break,
                                Then::Say(message) => waiting.push_front(message),
                                // Shift+Tab is pressed a few times in a row; a card overlay prints nothing.
                                Then::Stay if name == "mode" || screen.card_open() => {}
                                Then::Stay | Then::Back | Then::Run(..) | Then::Row(..) => screen.gap()?,
                            }
                            (commands, own) = with_own(side.commands(), &side.spot());
                            screen.editor().offer(&commands);
                            refresh_menu_states(screen, side.facts(), waiting.len());
                        }
                        continue;
                    }
                    Some(Action::Interrupt | Action::Escape) | None => continue,
                }
            }
        };
        let message = crate::login::hide(message);
        if message.is_blank() {
            side.nothing_typed(screen)?;
            continue;
        }
        side.go_on_from_head(screen)?;
        let (ran, message) = without_output(message);
        if !message.text.trim().is_empty() {
            screen.editor().remember(&message);
            // The chat goes on when the history cannot be written.
            let _ = history.add(&message);
        }
        if !message.plain && message.text.trim_start().starts_with('/') {
            // A file can have changed since the list was read.
            (commands, own) = with_own(side.commands(), &side.spot());
        }
        let shell = !message.plain && message.text.trim_start().starts_with('!');
        let typed = if message.plain || shell { Typed::Message(message.text.clone()) } else { parse_command(&message.text, &commands) };
        if let (Typed::Message(text), false) = (&typed, shell) {
            let message = message.with_text(text.clone());
            side.record_paste(&message);
            if !shown {
                show_message(screen, &message)?;
            }
            if !side.turn(screen, &message, &mut waiting)? {
                break;
            }
            continue;
        }
        if !shown {
            show_message(screen, &message)?;
        }
        // Files, and the output of a command, wait for a message.
        screen.editor().attach(message.files.iter().cloned());
        ran.iter().for_each(|ran| screen.editor().add_piece(ran));
        let then = match typed {
            _ if shell => {
                if let Some(output) = shell::run(screen, message.text.trim(), side.spot().folder.as_deref())? {
                    screen.editor().add_piece(&output);
                }
                Then::Stay
            }
            Typed::Command { name, rest } => {
                screen.editor().used_command(&name);
                side.remember_command(&name);
                act(screen, side, &commands, &own, &name, &rest)?
            }
            Typed::Unknown(name) => unknown(screen, side, &commands, &name, &message.text)?,
            Typed::Message(_) => Then::Stay,
        };
        match then {
            Then::Stay | Then::Back | Then::Run(..) | Then::Row(..) => screen.gap()?,
            Then::Say(message) => waiting.push_front(message),
            Then::Leave => break,
        }
        (commands, own) = with_own(side.commands(), &side.spot());
        screen.editor().offer(&commands);
        refresh_menu_states(screen, side.facts(), waiting.len());
    }
    *screen.zone() = Default::default();
    screen.help_with(Box::new(OnlyText));
    screen.close()
}

fn act<K: Keys, W: Write>(screen: &mut Screen<K, W>, side: &mut dyn Side<K, W>, commands: &[Command], files: &[Own], name: &str, rest: &str) -> io::Result<Then> {
    if name == "quit" {
        return Ok(Then::Leave);
    }
    if name == "helpers" {
        helpers_window::helpers_window(screen, side.facts(), rest, &mut || true)?;
        return Ok(Then::Stay);
    }
    if let Some(file) = files.iter().find(|file| file.name == name) {
        return own::run(screen, file, rest);
    }
    if commands.iter().any(|command| command.name == name && command.needs) && rest.trim().is_empty() {
        screen.say(&format!("Write something behind /{name}."), Paint::dim)?;
        return Ok(Then::Stay);
    }
    if let Some(then) = own::built_in(name, rest) {
        if let (true, Asks::Local(asking)) = (name == "plan", side.spot().asks) {
            asking.plan(true);
        }
        return Ok(then);
    }
    let mut spot = side.spot();
    if name == "usage" {
        spot.plan = side.plan_used();
    }
    match shared::run(screen, &spot, commands, name, rest, &mut || side.last_answer())? {
        Some(Then::Run(name, rest)) => act(screen, side, commands, files, &name, &rest),
        Some(Then::Row(mut at, mut name, mut rest)) => loop {
            match act(screen, side, commands, files, &name, &rest)? {
                Then::Stay | Then::Back => screen.gap()?,
                then => return Ok(then),
            }
            match commands::settings::list(screen, &side.spot(), commands, at)? {
                Then::Row(next, again, more) => (at, name, rest) = (next, again, more),
                then => return Ok(then),
            }
        },
        Some(then) => {
            side.look_again();
            Ok(then)
        }
        None => side.command(screen, name, rest),
    }
}

/// A name that is none of the commands: a skill, or a slip of the keys. It is never sent.
fn unknown<K: Keys, W: Write>(screen: &mut Screen<K, W>, side: &mut dyn Side<K, W>, commands: &[Command], name: &str, text: &str) -> io::Result<Then> {
    if commands.iter().any(|command| command.name == "skills") {
        if let Some((name, _)) = side.skills().iter().find(|(skill, _)| skill.eq_ignore_ascii_case(name)) {
            return Ok(Then::Say(shared::use_skill(name, words_behind(text)).into()));
        }
    }
    say_unknown(screen, commands, name)?;
    Ok(Then::Stay)
}

fn words_behind(text: &str) -> &str {
    text.trim().split_once(char::is_whitespace).map_or("", |(_, words)| words.trim())
}

pub(crate) fn say_unknown<K: Keys, W: Write>(screen: &mut Screen<K, W>, commands: &[Command], name: &str) -> io::Result<()> {
    if let Some(where_text) = commands::where_else(name) {
        return screen.say(&where_text, Paint::dim);
    }
    if let Some(instead) = menu_state::instead(name) {
        return screen.say(instead, Paint::dim);
    }
    let close = eva_tui::did_you_mean(name, commands).map(|close| format!(" Did you mean /{close}?"));
    screen.say(&format!("There is no /{name}.{}", close.unwrap_or_else(|| " /help lists the commands.".into())), Paint::dim)
}

/// Take the output of earlier "!" lines from the front of a command. It is for the next message.
fn without_output(message: Message) -> (Vec<String>, Message) {
    let found = eva_tui::outputs(&message.text);
    let from = found.last().map_or(0, |(_, end)| *end);
    let rest = message.text[from..].trim_start().to_string();
    if from == 0 || message.plain || !rest.starts_with(['!', '/']) {
        return (Vec::new(), message);
    }
    let ran = found.into_iter().map(|(start, end)| message.text[start..end].to_string()).collect();
    (ran, Message { folds: Vec::new(), text: rest, ..message })
}

fn file_command<K: Keys, W: Write>(screen: &mut Screen<K, W>, path: &str) -> io::Result<()> {
    if path.is_empty() {
        let names = eva_tui::labels(&screen.editor().all_files());
        if names.is_empty() {
            return screen.say("No file is waiting. Type /file and a path, drop a file on this window, or press Ctrl+V.", Paint::dim);
        }
        let items = names.iter().map(|name| Item::new(name, "")).collect();
        let Some(chosen) = screen.pick("Which file should not go along?", Picker::new(items, 0), false)?.made() else { return Ok(()) };
        screen.editor().detach(chosen[0]);
        return screen.say(&format!("{} does not go along.", names[chosen[0]]), Paint::dim);
    }
    match screen.bring(&eva_tui::named_paths(path, helper::home().as_deref())) {
        why if why.is_empty() => Ok(()),
        why => screen.say(&why, Paint::bad),
    }
}

fn copy_command<K: Keys, W: Write>(screen: &mut Screen<K, W>, what: &str, answer: &str) -> io::Result<()> {
    if answer.trim().is_empty() {
        return screen.say("There is no answer to copy yet.", Paint::dim);
    }
    let (name, text) = match what {
        "" => ("last answer", answer.trim().to_string()),
        "code" => match last_code_block(answer) {
            Some(code) => ("last code block", code),
            None => return screen.say("The last answer has no code block.", Paint::dim),
        },
        _ => return screen.say("Type /copy for the last answer, /copy code for its last code block, or /copy diff for the changes.", Paint::dim),
    };
    copy_text(screen, name, &text)
}

pub(crate) fn copy_text<K: Keys, W: Write>(screen: &mut Screen<K, W>, name: &str, text: &str) -> io::Result<()> {
    match Board::here().write(text) {
        Way::Done => screen.say(&format!("Copied the {name}."), Paint::dim),
        Way::Terminal(sequence) => {
            screen.tell_terminal(&sequence)?;
            screen.say(&format!("Sent the {name} to your terminal, which copies it if its settings allow that."), Paint::dim)
        }
        Way::TooLong => screen.say(&format!("The {name} is too long to copy through this terminal. Select it with the mouse."), Paint::bad),
    }
}

/// The text between the last two fences of an answer, or behind the last one when it is still open.
fn last_code_block(answer: &str) -> Option<String> {
    let mut last = None;
    let mut open: Option<(char, usize, usize, Vec<&str>)> = None;
    for line in answer.lines() {
        let text = line.trim_start();
        let indent = line.len() - text.len();
        let sign = text.chars().next().filter(|c| matches!(c, '`' | '~'));
        let long = sign.map_or(0, |sign| text.chars().take_while(|c| *c == sign).count());
        match &mut open {
            Some((same, least, _, _)) if sign == Some(*same) && long >= *least && text[long..].trim().is_empty() => {
                last = open.take().map(|(.., rows)| rows.join("\n"));
            }
            // A block in a list is moved to the right as a whole.
            Some((_, _, by, rows)) => rows.push(line.get(line.len().min(*by).min(indent)..).unwrap_or(line)),
            None if long >= 3 && !(sign == Some('`') && text[long..].contains('`')) => {
                open = sign.map(|sign| (sign, long, indent, Vec::new()));
            }
            None => {}
        }
    }
    open.map(|(.., rows)| rows.join("\n")).or(last)
}

/// The row by which a message is known in a list.
pub(crate) fn first_row(text: &str) -> String {
    Message::sent(text).shown().lines().next().unwrap_or_default().to_string()
}

/// Names and values below each other, with long values kept in their own column.
pub(crate) fn show_facts<K: Keys, W: Write>(screen: &mut Screen<K, W>, facts: &[(&str, String)]) -> io::Result<()> {
    let names = facts.iter().map(|(name, _)| name.len()).max().unwrap_or(0) + 2;
    let paint = screen.paint();
    let mut rows = Vec::new();
    for (name, value) in facts {
        for (n, row) in eva_tui::wrap(value, screen.columns().saturating_sub(names)).iter().enumerate() {
            rows.push(format!("{}{row}", paint.dim(&eva_tui::pad(if n == 0 { name } else { "" }, names))));
        }
    }
    screen.lines(&rows)
}

/// The folder a person is in, the way they would write it.
pub(crate) fn short_folder(path: &std::path::Path) -> String {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    // Windows writes a folder without its links so. Nobody types it.
    let words = path.to_string_lossy();
    let path = std::path::Path::new(words.strip_prefix(r"\\?\").filter(|rest| !rest.starts_with("UNC")).unwrap_or(&words));
    match home.as_ref().and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => std::path::Path::new("~").join(rest).display().to_string(),
        None => path.display().to_string(),
    }
}

/// How long ago a time in seconds since 1970 was.
pub(crate) fn since(seconds: u64) -> String {
    eva_tui::ago(chrono::Utc::now().timestamp() - i64::try_from(seconds).unwrap_or(i64::MAX))
}

/// How long ago a time that Eva wrote was. Empty when it cannot be read.
pub(crate) fn since_text(time: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(time.trim())
        .map_or_else(|_| String::new(), |t| since(t.timestamp().max(0) as u64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_tui::testing::Reader;

    #[test]
    fn the_last_code_block_is_found_in_any_fence() {
        let block = |text: &str| last_code_block(text);
        assert_eq!(block("One\n```rust\nfn a() {}\n```\ntwo\n~~~\nls\n\n  -l\n~~~\nend").unwrap(), "ls\n\n  -l");
        // In a list, with a fence inside, and cut off at the end.
        assert_eq!(block("1. Do\n   ````md\n   ```\n     x\n   ```\n   ````\n").unwrap(), "```\n  x\n```");
        assert_eq!(block("```sh\nmake").unwrap(), "make");
        assert_eq!(block("Use ```this``` or `that`."), None);
    }

    #[test]
    fn a_long_message_is_shown_shortened_but_says_that_all_of_it_was_sent() {
        let (mut screen, paper) = Reader::sit((60, 24), vec![]);
        let long: Vec<String> = (1..=40).map(|n| format!("row {n}")).collect();
        show_own(&mut screen, &long.join("\n")).unwrap();
        let seen = eva_tui::testing::show(paper.text().as_bytes(), 60).join("\n");
        assert!(seen.contains("› row 1\n") && !seen.contains("row 30"), "{seen}");
        assert!(seen.contains("more rows, all of them sent"), "{seen}");
    }
}
