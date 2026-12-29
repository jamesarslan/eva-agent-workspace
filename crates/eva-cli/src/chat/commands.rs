//! The "/" commands and the keys of every surface, in one list. The menu, the help, the card of
//! keys and docs/commands.md read it.

pub(crate) mod changes;
pub(crate) mod eva;
pub(crate) mod look;
pub(crate) mod own;
pub(crate) mod person;
pub(crate) mod settings;
pub(crate) mod shared;
pub(crate) mod shell;

use eva_tui::{Command, Press};
use std::borrow::Cow;

/// Where a command is typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Surface {
    /// The overview.
    Home,
    /// A chat with the running Eva.
    Chat,
    /// A chat that talks to a model by itself.
    Local,
    /// A Work session.
    Work,
}

/// The groups of the help, in its order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Group {
    Talk,
    Busy,
    Model,
    Safety,
    Files,
    Has,
    Look,
}

impl Group {
    pub(crate) const ALL: [Self; 7] = [Self::Talk, Self::Busy, Self::Model, Self::Safety, Self::Files, Self::Has, Self::Look];

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Talk => "Conversation",
            Self::Busy => "While Eva works",
            Self::Model => "Model and numbers",
            Self::Safety => "Safety",
            Self::Files => "Files",
            Self::Has => "What Eva knows and has",
            Self::Look => "Look and help",
        }
    }

}

/// Which program works in a Work session, when a command is not for all of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Works {
    #[cfg(feature = "full")]
    All,
    Native,
    Omp,
    NativeAndOmp,
}

/// One row of the list: where it is there, and what it does there.
struct Known {
    on: &'static [Surface],
    name: &'static str,
    also: &'static [&'static str],
    help: &'static str,
    group: Group,
    /// Something can follow the name.
    takes: bool,
    /// Something has to follow it.
    needs: bool,
    /// It also runs while Eva works. Any other waits for the end of the answer.
    busy: bool,
    /// Higher stands earlier when only "/" is typed, after recently used commands.
    often: u8,
    #[cfg(feature = "full")]
    works: Works,
}

const fn on(on: &'static [Surface], name: &'static str, group: Group, help: &'static str) -> Known {
    Known { on, name, also: &[], help, group, takes: false, needs: false, busy: false, often: 0,
        #[cfg(feature = "full")]
        works: Works::All,
    }
}

impl Known {
    const fn also(self, also: &'static [&'static str]) -> Self {
        Self { also, ..self }
    }
    const fn takes(self) -> Self {
        Self { takes: true, ..self }
    }
    const fn needs(self) -> Self {
        Self { takes: true, needs: true, ..self }
    }
    const fn busy(self) -> Self {
        Self { busy: true, ..self }
    }
    const fn often(self, often: u8) -> Self {
        Self { often, ..self }
    }
    #[cfg(not(feature = "full"))]
    const fn only(self, _: Works) -> Self {
        self
    }
    #[cfg(feature = "full")]
    const fn only(self, works: Works) -> Self {
        Self { works, ..self }
    }
}

use Surface::{Chat, Home, Local, Work};
const CHATS: &[Surface] = &[Chat, Local];
const TALKS: &[Surface] = &[Chat, Local, Work];
const ALL_FOUR: &[Surface] = &[Home, Chat, Local, Work];
const WITH_EVA: &[Surface] = &[Home, Chat, Work];

/// In the order of the menu. Rows without help are names from before, for scripts.
const ALL: &[Known] = &[
    on(ALL_FOUR, "help", Group::Look, "The commands").also(&["commands"]).busy().often(1),
    on(ALL_FOUR, "new", Group::Talk, "A new conversation. The old one stays").also(&["clear", "reset"]).often(6),
    on(ALL_FOUR, "resume", Group::Talk, "Go on with an earlier conversation").also(&["continue", "sessions", "history"]).often(7),
    on(&[Local], "scrollback", Group::Talk, "Print this chat’s messages in the terminal"),
    on(TALKS, "rename", Group::Talk, "Give this conversation another name").also(&["title", "name"]).takes().busy(),
    on(TALKS, "fork", Group::Talk, "Go on in a copy. This one stays as it is").also(&["branch"]).only(Works::Omp),
    on(CHATS, "rewind", Group::Talk, "Go back to an earlier message of yours").also(&["back"]),
    on(TALKS, "undo", Group::Talk, "Put back the files Eva changed last").also(&["restore", "revert"]).only(Works::Native).often(9),
    on(TALKS, "redo", Group::Talk, "Take the last /undo back").only(Works::Native),
    on(CHATS, "retry", Group::Talk, "Ask your last message once more").also(&["again"]),
    on(TALKS, "compact", Group::Talk, "Make the conversation shorter now").also(&["shorten", "compress", "summary"]).takes().only(Works::NativeAndOmp).often(8),
    on(TALKS, "context", Group::Talk, "What fills the conversation").also(&["room", "window", "tokens"]),
    on(TALKS, "btw", Group::Talk, "A question beside the work. It is not kept").also(&["aside", "side question", "by the way"]).needs().busy().only(Works::Native),
    on(TALKS, "export", Group::Talk, "Write the conversation into a file here").also(&["save", "share", "markdown"]).takes(),
    on(TALKS, "copy", Group::Talk, "Copy the last answer. Also /copy code and /copy diff").also(&["clipboard"]).takes(),
    on(&[Home, Chat, Local], "find", Group::Talk, "Find words in earlier chats").also(&["search"]).needs(),
    on(&[Chat], "delete", Group::Talk, "Put this chat away").also(&["remove", "archive"]).takes(),
    on(TALKS, "stop", Group::Busy, "Stop what Eva does now").also(&["cancel"]).busy(),
    on(TALKS, "steer", Group::Busy, "Guide the next step with a message").also(&["now", "correct"]).takes().busy(),
    on(TALKS, "queue", Group::Busy, "The messages that wait").also(&["waiting", "pending"]).takes().busy(),
    #[cfg(feature = "full")]
    on(&[Chat, Local, Work], "background", Group::Busy, "Leave. The work goes on").also(&["detach"]).busy(),
    #[cfg(not(feature = "full"))]
    on(&[Chat, Work], "background", Group::Busy, "Leave. The work goes on").also(&["detach"]).busy(),
    on(WITH_EVA, "tasks", Group::Busy, "Everything that is at work now").also(&["jobs", "runs", "waiting questions"]).busy(),
    on(&[Local], "helpers", Group::Busy, "The helpers of this conversation").also(&["agents", "subagents", "tasks"]).takes().busy(),
    on(&[Chat, Work], "helpers", Group::Busy, "The helpers of this conversation").also(&["subagents"]).takes().busy(),
    on(ALL_FOUR, "model", Group::Model, "Choose the model").also(&["models"]).takes().only(Works::NativeAndOmp).often(12),
    on(ALL_FOUR, "login", Group::Model, "Sign in to a plan or a service, or see what is ready").also(&["connect", "sign in", "account", "key"]).takes().often(8),
    on(ALL_FOUR, "logout", Group::Model, "Sign out, or take a key away").also(&["sign out", "disconnect"]).takes(),
    on(TALKS, "effort", Group::Model, "Choose how long the model thinks").also(&["thinking", "reasoning"]).takes().only(Works::NativeAndOmp).often(10),
    #[cfg(feature = "full")]
    on(ALL_FOUR, "usage", Group::Model, "Plans, tokens and worth, here and in the last days").also(&["cost", "stats"]).takes().busy().often(4),
    #[cfg(not(feature = "full"))]
    on(TALKS, "usage", Group::Model, "Plans, tokens and worth, here and in the last days").also(&["cost", "stats"]).takes().busy().often(4),
    on(TALKS, "status", Group::Model, "What this conversation uses").also(&["info"]),
    on(TALKS, "mode", Group::Safety, "What Eva asks before she does it").also(&["permissions", "approvals"]).takes().busy().often(11),
    on(ALL_FOUR, "level", Group::Safety, "How much Eva may do on this computer").also(&["safety", "turbo"]).takes().busy(),
    on(&[Local], "yolo", Group::Safety, "Full access: Eva asks nothing").also(&["full access", "bypass"]).takes().busy(),
    on(&[Local], "plan", Group::Safety, "Eva only writes a plan. You say when she does it").also(&["plan first"]).needs(),
    on(&[Local], "add-dir", Group::Safety, "Open another folder for this conversation").also(&["folder", "directory"]).takes().busy(),
    on(&[Local], "cd", Group::Safety, "Go to another folder. A new chat begins there").also(&["move"]).needs(),
    on(TALKS, "ask", Group::Safety, "End full access and what you allowed").also(&["ask again"]).busy(),
    on(TALKS, "allowed", Group::Safety, "What ran without a question").also(&["without asking"]).busy(),
    on(TALKS, "diff", Group::Files, "What changed in the project").also(&["changes", "git"]).takes().busy().often(3),
    on(&[Local, Work], "review", Group::Files, "A careful look at the changes").also(&["check changes"]).takes().only(Works::Native),
    on(&[Local, Work], "init", Group::Files, "Write or improve the project guide").also(&["rules"]).only(Works::Native),
    on(TALKS, "file", Group::Files, "Send a file along: /file and its path").also(&["attach"]).takes().busy(),
    on(&[Local], "show", Group::Files, "Show a project PNG in this terminal").needs().busy(),
    on(TALKS, "skills", Group::Has, "The skills. Enter puts one into the line").also(&["abilities"]).takes().busy().only(Works::NativeAndOmp).often(2),
    on(&[Chat, Work], "plugins", Group::Has, "The apps this conversation may use").also(&["batteries", "apps", "mcp", "tools"]).only(Works::Native),
    on(&[Local], "plugins", Group::Has, "What Eva can use here, and what is missing").also(&["batteries", "apps", "mcp", "tools"]),
    on(&[Local], "reload", Group::Has, "Read the folder's rules and skills again").also(&["refresh"]),
    on(ALL_FOUR, "hooks", Group::Has, "Programs of yours that Eva runs while she works").also(&["programs", "statusline"]).busy(),
    on(&[Home, Chat], "agents", Group::Has, "Talk to another agent").also(&["agent", "talk to"]).takes(),
    #[cfg(feature = "full")]
    on(ALL_FOUR, "memory", Group::Has, "What Eva remembers. A sentence behind it is added").also(&["remember", "notes"]).takes().busy(),
    on(&[Local], "goal", Group::Has, "Work on until a goal is reached").also(&["persistent", "until done"]).takes(),
    on(&[Work], "goal", Group::Has, "Work on until a goal is reached").also(&["persistent", "until done"]).takes().busy().only(Works::Native),
    on(ALL_FOUR, "theme", Group::Look, "Choose the colours").also(&["colours", "colors", "dark", "light"]).takes().busy(),
    on(ALL_FOUR, "settings", Group::Look, "Everything you can change, with its value now").also(&["config", "motion", "art", "notify"]).takes().busy().often(5),
    on(ALL_FOUR, "keys", Group::Look, "All keys").also(&["shortcuts", "?"]).busy(),
    on(ALL_FOUR, "doctor", Group::Look, "What is wrong, and what helps").also(&["health", "check", "terminal", "debug"]).busy(),
    #[cfg(feature = "full")]
    on(&[Local], "home", Group::Look, "Everything of Eva: chats, work, projects").also(&["overview"]),
    on(&[Local], "about", Group::Look, "Eva's version, the model and the folder").also(&["version"]),
    on(WITH_EVA, "web", Group::Look, "Open this place in the browser").also(&["browser", "open"]).busy(),
    on(CHATS, "quit", Group::Look, "Leave").also(&["exit", "leave"]).busy(),
    on(&[Work], "quit", Group::Look, "Leave. The work goes on").also(&["exit", "leave"]).busy(),
    on(&[Home], "quit", Group::Look, "Leave").also(&["exit", "leave"]),
    on(&[Work], "send", Group::Busy, "").takes().busy(),
    on(&[Work], "interrupt", Group::Busy, "").busy(),
    on(&[Work], "allow", Group::Busy, "").takes().busy(),
    on(&[Work], "deny", Group::Busy, "").takes().busy(),
    on(&[Work], "answer", Group::Busy, "").takes().busy(),
];

fn commands_of(here: impl Fn(&Known) -> bool) -> Vec<Command> {
    let row = |known: &Known| Command {
        also: Cow::Borrowed(known.also),
        often: known.often,
        takes: known.takes,
        needs: known.needs,
        ..Command::new(known.name, known.help)
    };
    ALL.iter().filter(|known| here(known)).map(row).collect()
}

/// The commands of a surface, whoever works there.
pub(crate) fn commands_for(surface: Surface) -> Vec<Command> {
    commands_of(|known| known.on.contains(&surface))
}

#[cfg(feature = "full")]
/// The commands of a Work session in which this program works.
pub(crate) fn commands_in_work(program: &str) -> Vec<Command> {
    commands_of(|known| {
        let fits = match known.works {
            Works::All => true,
            Works::Native => program == "eva",
            Works::Omp => program == "omp",
            Works::NativeAndOmp => matches!(program, "eva" | "omp"),
        };
        fits && known.on.contains(&Work)
    })
}

fn known(surface: Surface, name: &str) -> Option<&'static Known> {
    ALL.iter().find(|known| known.name == name && known.on.contains(&surface))
}

/// Whether a command also runs while Eva works.
pub(crate) fn works_while_busy(surface: Surface, name: &str) -> bool {
    known(surface, name).is_some_and(|known| known.busy)
}

#[cfg(feature = "full")]
fn shown() -> impl Iterator<Item = &'static Known> {
    ALL.iter().filter(|known| !known.help.is_empty())
}

/// The agent alone has no other place than a folder.
#[cfg(not(feature = "full"))]
fn shown() -> impl Iterator<Item = &'static Known> {
    ALL.iter().filter(|known| !known.help.is_empty() && known.on.contains(&Local))
}

fn named(word: &str) -> Option<&'static Known> {
    shown()
        .find(|known| known.name.eq_ignore_ascii_case(word))
        .or_else(|| shown().find(|known| known.also.iter().any(|name| name.eq_ignore_ascii_case(word))))
}

/// Whether a command of this name is on any surface, or has a one-line redirect.
pub(crate) fn is_somewhere(word: &str) -> bool {
    named(word).is_some() || super::menu_state::instead(word).is_some()
}

/// Where a command works that is not on the surface at hand.
pub(crate) fn where_else(word: &str) -> Option<String> {
    let name = named(word)?.name;
    let same = || shown().filter(|known| known.name == name);
    #[cfg(not(feature = "full"))]
    let with = "";
    #[cfg(feature = "full")]
    let with = match same().find(|known| known.on.contains(&Work)).map(|known| known.works) {
        None | Some(Works::All) => "",
        Some(Works::Native) => " with Eva Native",
        Some(Works::Omp) => " with OMP",
        Some(Works::NativeAndOmp) => " with Eva Native or OMP",
    };
    let places: Vec<String> = [Home, Chat, Local, Work]
        .into_iter()
        .filter(|surface| same().any(|known| known.on.contains(surface)))
        .map(|surface| match surface {
            Home => "the overview (eva home)".into(),
            Chat => "a chat with the running Eva (eva chat --agent eva)".into(),
            Local => "a folder (eva)".into(),
            Work => format!("a Work session{with} (eva work start PROJECT --attach)"),
        })
        .collect();
    let (last, rest) = places.split_last()?;
    let rest = if rest.is_empty() { String::new() } else { format!("{} or ", rest.join(", ")) };
    Some(format!("/{word} works in {rest}{last}."))
}

pub(crate) fn group(name: &str) -> Option<Group> {
    ALL.iter().find(|known| known.name == name).map(|known| known.group)
}

/// The command behind a key.
pub(crate) fn of_press(press: Press) -> (&'static str, &'static str) {
    match press {
        Press::Mode => ("mode", "next"),
        Press::Models => ("model", ""),
        Press::Background => ("background", ""),
        Press::Rewind => ("rewind", ""),
        Press::Keys => ("keys", "card"),
        Press::Now => ("queue", "now"),
        Press::TakeBack => ("queue", "back"),
        Press::Helpers => ("helpers", ""),
    }
}

/// The keys that do something where these commands are, from the single table in `eva_tui::keymap`.
/// In tmux Ctrl+B has to be pressed twice.
pub(crate) fn keys_with(commands: &[Command], surface: Surface, tmux: bool) -> Vec<(eva_tui::keymap::KeyGroup, &'static str, &'static str)> {
    eva_tui::keymap::keys_for(commands, tmux, surface == Work)
}

#[cfg(feature = "full")]
/// What a command does on the overview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HomeDo {
    Model(String),
    Web,
    Leave,
    /// A command that needs the terminal below the overview.
    Run(String, String),
}

#[cfg(feature = "full")]
pub(crate) fn run_home(name: &str, rest: &str) -> Option<HomeDo> {
    known(Home, name)?;
    Some(match name {
        "model" => HomeDo::Model(rest.trim().into()),
        "web" => HomeDo::Web,
        "quit" => HomeDo::Leave,
        _ => HomeDo::Run(name.into(), rest.into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_tui::{parse_command, Typed};

    #[cfg(feature = "full")]
    #[test]
    fn every_surface_has_its_commands_once() {
        let names = |commands: Vec<Command>| commands.iter().filter(|c| !c.help.is_empty()).map(|c| c.name.to_string()).collect::<Vec<_>>().join(" ");
        assert_eq!(names(commands_for(Home)), "help new resume find tasks model login logout usage level hooks agents memory theme settings keys doctor web quit");
        let chat = names(commands_for(Chat));
        assert!(chat.starts_with("help new resume rename fork rewind undo") && !chat.contains("goal"), "{chat}");
        let folder = names(commands_for(Local));
        assert!(folder.ends_with("home about quit"), "a folder has the way to the rest of Eva: {folder}");
        assert!(!names(commands_for(Local)).contains("tasks"), "what only the running Eva has is not in a chat without her");
        assert!(!names(commands_in_work("claude")).split(' ').any(|name| matches!(name, "undo" | "compact" | "fork" | "skills" | "goal")));
        assert!(names(commands_in_work("eva")).contains(" undo ") && names(commands_in_work("omp")).contains(" fork "));
        for surface in [Home, Chat, Local, Work] {
            let all = commands_for(surface);
            let mut words: Vec<&str> = all.iter().flat_map(|c| c.also.iter().copied().chain([&*c.name])).collect();
            words.sort_unstable();
            let before = words.clone();
            words.dedup();
            assert_eq!(words, before, "{surface:?} has a name twice");
            assert!(all.iter().all(|c| c.help.chars().count() <= 54), "a row of the menu fits 80 columns");
        }
        assert!(commands_for(Home).iter().all(|command| run_home(&command.name, "").is_some()));
        assert_eq!(run_home("undo", ""), None);
        for (surface, typed) in [(Work, "/leave"), (Work, "/exit"), (Chat, "/exit"), (Home, "/Exit")] {
            assert_eq!(parse_command(typed, &commands_for(surface)), Typed::Command { name: "quit".into(), rest: String::new() });
        }
        for old in ["models", "detach", "send", "interrupt", "allow", "deny", "answer", "?"] {
            assert!(matches!(parse_command(&format!("/{old} x"), &commands_for(Work)), Typed::Command { .. }), "scripts still say /{old}");
        }
    }

    #[test]
    fn the_card_has_only_keys_that_do_something() {
        let keys = |commands: Vec<Command>, surface, tmux| keys_with(&commands, surface, tmux).iter().map(|(_, keys, _)| *keys).collect::<Vec<_>>();
        #[cfg(feature = "full")]
        let work = keys(commands_in_work("eva"), Work, true);
        #[cfg(feature = "full")]
        assert!(work.contains(&"Ctrl+B twice") && !work.contains(&"Esc Esc"), "{work:?}");
        let local = keys(commands_for(Local), Local, false);
        #[cfg(feature = "full")]
        assert!(local.contains(&"Ctrl+B") && local.contains(&"Esc Esc"), "{local:?}");
        #[cfg(not(feature = "full"))]
        assert!(!local.contains(&"Ctrl+B") && local.contains(&"Esc Esc"), "{local:?}");
    }

    #[cfg(feature = "full")]
    /// The rows of docs/commands.md, as they have to be.
    fn rows() -> String {
        let place = |surface: &Surface| match surface {
            Home => "home",
            Chat => "chat",
            Local => "folder",
            Work => "Work",
        };
        let mut out = String::new();
        for group in Group::ALL {
            let mut seen: Vec<&str> = Vec::new();
            out.push_str(&format!("\n**{}**\n\n| Command | Does | Where |\n|---|---|---|\n", group.title()));
            for known in ALL.iter().filter(|known| known.group == group && !known.help.is_empty()) {
                if seen.contains(&known.name) {
                    continue;
                }
                seen.push(known.name);
                let all: Vec<Surface> = [Home, Local, Chat, Work].into_iter().filter(|s| ALL.iter().any(|k| k.name == known.name && k.on.contains(s))).collect();
                let mut places = if all.len() == 4 { "everywhere".into() } else { all.iter().map(place).collect::<Vec<_>>().join(", ") };
                match known.works {
                    Works::All => {}
                    Works::Native => places.push_str(" with Eva Native"),
                    Works::Omp => places.push_str(" with OMP"),
                    Works::NativeAndOmp => places.push_str(" with Eva Native or OMP"),
                }
                out.push_str(&format!("| `/{}` | {} | {places} |\n", known.name, known.help));
            }
        }
        out
    }

    #[cfg(feature = "full")]
    #[test]
    fn the_documentation_names_exactly_these_commands() {
        let docs = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/commands.md")).unwrap().replace("\r\n", "\n");
        let there = docs.split("<!-- commands -->").nth(1).unwrap_or("");
        assert!(there.trim() == rows().trim(), "docs/commands.md needs these rows between its two marks:\n{}", rows());
    }

    #[cfg(feature = "full")]
    #[test]
    fn the_documentation_names_every_key() {
        let docs = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/commands.md")).unwrap().replace("\r\n", "\n");
        let there = docs.split("<!-- keys -->").nth(1).unwrap_or("");
        let want = eva_tui::keymap::docs_table();
        assert!(there.trim() == want.trim(), "docs/commands.md needs these rows between its two <!-- keys --> marks:\n{want}");
        // The ? card, /keys, and hints all draw from the exact same table.
        let all = commands_for(Chat);
        let card: String = eva_tui::keymap::card(&all, false, false, 80).iter().map(eva_tui::Line::plain).collect::<Vec<_>>().join("\n");
        assert!(card.contains("/keys") && card.contains("Write") && card.contains("While Eva works") && card.contains("Look"));
        for state in [eva_tui::keymap::Hint::Idle, eva_tui::keymap::Hint::Working, eva_tui::keymap::Hint::Waiting] {
            assert!(eva_tui::keymap::hints(state).len() <= 3);
        }
    }

    #[cfg(not(feature = "full"))]
    #[test]
    fn the_readme_of_the_agent_names_every_command_and_no_other() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        // In the Eva workspace that file has another name.
        let own = std::fs::read_to_string(format!("{root}/dist-notes/agent/README.md"));
        let readme = own.or_else(|_| std::fs::read_to_string(format!("{root}/README.md"))).unwrap();
        let list = readme.split("<!-- commands -->").nth(1).unwrap();
        let mut named: Vec<&str> = list.split('`').filter_map(|word| word.strip_prefix('/')).collect();
        let mut there: Vec<_> = ALL.iter().filter(|known| known.on.contains(&Local) && !known.help.is_empty()).map(|known| known.name).collect();
        named.sort_unstable();
        there.sort_unstable();
        assert_eq!(named, there);
    }

    #[cfg(feature = "full")]
    #[test]
    fn a_command_of_another_place_is_never_another_command_and_the_answer_says_where_it_works() {
        use eva_tui::testing::{key, press};
        use eva_tui::{Editor, KeyCode, Outcome};
        let words: Vec<(&str, &str)> = shown()
            .flat_map(|known| std::iter::once(&known.name).chain(known.also).filter(|word| !word.contains(' ')).map(|word| (*word, known.name)))
            .collect();
        let work = ["eva", "omp", "claude"].map(commands_in_work);
        for list in [Home, Chat, Local].map(commands_for).iter().chain(&work) {
            for (word, name) in &words {
                let line = format!("/{word}");
                let hit = list.iter().find(|c| c.name.eq_ignore_ascii_case(word) || c.also.iter().any(|a| a.eq_ignore_ascii_case(word)));
                if let Some(command) = hit {
                    if command.name == *name || matches!(*word, "agents" | "tasks") {
                        assert_eq!(parse_command(&line, list), Typed::Command { name: command.name.to_string(), rest: String::new() });
                        continue;
                    }
                }
                if list.iter().any(|command| command.name == *name) && !matches!(*word, "agents" | "tasks") {
                    assert_eq!(parse_command(&line, list), Typed::Command { name: name.to_string(), rest: String::new() });
                    continue;
                }
                let mut editor = Editor::new(Vec::new(), list);
                editor.elsewhere = Some(is_somewhere);
                line.chars().for_each(|c| {
                    editor.handle(&key(c));
                });
                assert!(editor.view(80, 10).menu.is_empty(), "{line}");
                assert_eq!(editor.handle(&press(KeyCode::Enter)), Outcome::Submit(line.clone().into()));
                assert_eq!(parse_command(&line, list), Typed::Unknown(word.to_string()));
                assert!(where_else(word).unwrap().starts_with(&format!("{line} works in ")));
            }
        }
        assert_eq!(where_else("goal").unwrap(), "/goal works in a folder (eva) or a Work session with Eva Native (eva work start PROJECT --attach).");
        assert_eq!(where_else("agents").unwrap(), "/agents works in the overview (eva home) or a chat with the running Eva (eva chat --agent eva).");
        assert_eq!(where_else("not-a-command"), None);
    }

    #[test]
    fn btw_multi_word_aliases_work_when_typed() {
        let list = commands_for(Local);
        assert_eq!(parse_command("/by the way what is 2+2?", &list), Typed::Command { name: "btw".into(), rest: "what is 2+2?".into() });
        assert_eq!(parse_command("/side question what is 2+2?", &list), Typed::Command { name: "btw".into(), rest: "what is 2+2?".into() });
    }
}
