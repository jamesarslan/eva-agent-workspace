//! `eva` in a folder: the conversation is there at once, and everything else comes behind it.

mod behind;
pub(crate) mod chat_name;
pub(crate) mod chats;
pub(crate) mod counted;
mod door;
mod folder;
pub(crate) mod accounts;
pub(crate) mod going_on;
pub(crate) mod google;
pub(crate) mod head;
pub(crate) mod helpers;
mod last;
pub(crate) mod models;
pub(crate) mod preference;
pub(crate) mod programs;
pub(crate) mod resume_list;
mod run_model;
mod start;

pub(crate) use behind::Which;
pub(crate) use door::{door, known, to_run, Door, HELP_OPTIONS};
pub(crate) use last::Looks;
pub(crate) use run_model::run_model;

use crate::chat::converse;
use crate::harness_cmd::{self, HarnessCommonArgs};
use crate::{emit_error, eva_data_dir, settings_cmd, terminal, Style};
#[cfg(feature = "full")]
use eva_tui::Keys;
use eva_tui::{Editor, History, Motion, Paint, RawMode, Screen, TerminalKeys};
#[cfg(feature = "full")]
use std::io::Write;
use folder::FolderSide;
use start::{Disk, Seed};
use std::io;
use std::path::PathBuf;
use std::process::ExitCode;

/// What was asked for on the command line.
#[derive(Clone, Debug)]
pub(crate) struct Ask {
    pub(crate) args: HarnessCommonArgs,
    pub(crate) which: Which,
    /// Sent as soon as Eva is ready.
    pub(crate) first: Option<String>,
    /// Words that name a model as in the list.
    pub(crate) model: Option<String>,
}

/// Bind each new folder separately so its own model still takes priority after a folder change.
fn session_args(seed: &Seed, args: &HarnessCommonArgs, which: &Which, model: Option<&str>) -> Result<HarnessCommonArgs, String> {
    let mut session = args.clone();
    if *which == Which::New && model.is_none() && models::Chosen::of_args(args).is_none()
        && (args.preset.is_some() || seed.last.here(&seed.folder).is_none())
    {
        if let Some((chosen, preset)) = models::preset_choice(&seed.data, args)? {
            chosen.apply_to(&mut session);
            session.folder_preset = Some(preset);
        }
    }
    Ok(session)
}

pub(crate) fn run(ask: Ask, style: &Style) -> io::Result<ExitCode> {
    if let Err(why) = harness_cmd::check_args(&ask.args) {
        return emit_error(&why, false, 2);
    }
    let data = eva_data_dir();
    let (folder, which, moved_from_caller) = match resolve_ask_folder(&data, &ask.args, ask.which) {
        Ok(resolved) => resolved,
        Err(why) => return emit_error(&why, false, 1),
    };
    if moved_from_caller {
        crate::out_line(&style.dim(&harness_cmd::opening_in_line(&folder)))?;
    }
    let seed = Seed::read(&Disk, &data, &settings_cmd::settings_path(), folder.clone());
    let session_args = match session_args(&seed, &ask.args, &which, ask.model.as_deref()) {
        Ok(args) => args,
        Err(why) => return emit_error(&why, false, 2),
    };
    // When the folder cannot be made, keeping the chat says so.
    let _ = eva_worklevel::begin(&data);
    let history = History::for_folder(&data.join("terminal"), &folder.to_string_lossy());
    let mut editor = Editor::with_past(history.load_all(), &[]);
    editor.elsewhere = Some(crate::chat::commands::is_somewhere);
    editor.mark_with(crate::chat::words::marks);
    let wishes = seed.wishes.clone();
    let paint = terminal::at_first(&wishes, seed.last.looks());

    let raw = RawMode::enter()?;
    let mut screen = Screen::new(TerminalKeys, io::stdout(), paint, editor);
    terminal::put_on(&mut screen, &wishes, &folder, true);
    let mut side = FolderSide::new(seed, session_args, which);
    side.show(&mut screen);
    if screen.motion() != Motion::Words {
        screen.frame()?;
    }
    // From here on a person can type. Nothing above asked anybody anything.
    eva_tui::ask_and_go_on();
    side.look();
    for mistake in &wishes.mistakes {
        screen.say(mistake, Paint::warn)?;
    }
    for notice in eva_harness::HarnessTuning::gone(ask.args.tuning.iter().map(String::as_str)) {
        screen.say(&notice, Paint::warn)?;
    }
    if crate::full_access::is_wanted_only(&side.root) {
        screen.say(crate::full_access::NOT_CHOSEN, Paint::warn)?;
    }
    let yolo = ask.args.yolo;
    let result = (|| {
        if yolo {
            side.full_access(&mut screen)?;
        }
        if let Some(words) = &ask.model {
            side.choose_model_for(&mut screen, "Which model should answer?", words, ask.first.is_some())?;
        }
        converse(&mut screen, &mut side, &history, ask.first.map(|text| text.as_str().into()))
    })();
    side.stop_plugins();
    drop(raw);
    #[cfg(feature = "full")]
    if result.is_ok() && side.home {
        // Nothing holds the chat any more, so it can be opened from there.
        drop((side, screen));
        return crate::home::run(!crate::asking_off::started_by_eva(), style);
    }
    if let Some(folder) = side.next.take().filter(|_| result.is_ok()) {
        // Only --yolo follows a folder change. The new folder checks its own standing choice.
        let args = HarnessCommonArgs { workspace: Some(folder), yolo: side.asking.full_goes_along(), ..ask.args };
        drop((side, screen));
        return run(Ask { args, which: Which::New, first: None, model: None }, style);
    }
    if result.is_ok() && !side.said {
        side.discard_if_empty();
    }
    if result.is_ok() && side.said && !side.backgrounded {
        let signs = screen.paint().signs();
        if let Some((id, title)) = side.exit_summary() {
            let ids = resume_list::all_local_ids(&data);
            for line in resume_list::end_of_chat_lines(title.as_deref(), &id, &ids, style, signs) {
                println!("{line}");
            }
        } else {
            println!("{}", style.dim("eva -c goes on with this conversation."));
        }
    }
    result.map(|()| ExitCode::SUCCESS)
}

#[cfg(feature = "full")]
/// Run a folder chat on a terminal that is already open (for example from `eva home` or `/resume`).
pub(crate) fn enter<K: Keys, W: Write>(screen: &mut Screen<K, W>, history: &History, mut ask: Ask) -> io::Result<()> {
    loop {
        if let Err(why) = harness_cmd::check_args(&ask.args) {
            return screen.say(&why, Paint::bad);
        }
        let data = eva_data_dir();
        let (folder, which, moved_from_caller) = match resolve_ask_folder(&data, &ask.args, ask.which) {
            Ok(resolved) => resolved,
            Err(why) => return screen.say(&why, Paint::bad),
        };
        if moved_from_caller {
            screen.say(&harness_cmd::opening_in_line(&folder), Paint::dim)?;
        }
        let seed = Seed::read(&Disk, &data, &settings_cmd::settings_path(), folder.clone());
        let _ = eva_worklevel::begin(&data);
        let session_args = match session_args(&seed, &ask.args, &which, ask.model.as_deref()) {
            Ok(args) => args,
            Err(why) => return screen.say(&why, Paint::bad),
        };
        let mut side = FolderSide::new(seed, session_args, which);
        side.show(screen);
        if screen.motion() != Motion::Words {
            screen.frame()?;
        }
        side.look();
        for notice in eva_harness::HarnessTuning::gone(ask.args.tuning.iter().map(String::as_str)) {
            screen.say(&notice, Paint::warn)?;
        }
        if crate::full_access::is_wanted_only(&side.root) {
            screen.say(crate::full_access::NOT_CHOSEN, Paint::warn)?;
        }
        let result = (|| {
            if ask.args.yolo {
                side.full_access(screen)?;
            }
            if let Some(words) = &ask.model {
                side.choose_model_for(screen, "Which model should answer?", words, ask.first.is_some())?;
            }
            converse(screen, &mut side, history, ask.first.map(|text| text.as_str().into()))
        })();
        side.stop_plugins();
        result?;
        if let Some(next_folder) = side.next.take() {
            let args = HarnessCommonArgs { workspace: Some(next_folder), yolo: side.asking.full_goes_along(), ..ask.args };
            ask = Ask { args, which: Which::New, first: None, model: None };
            continue;
        }
        return Ok(());
    }
}

/// Resolve the effective folder (and canonical session ID for `Which::Named`) before reading
/// folder-scoped settings, full-access rules, trust, or starting the folder engine.
fn resolve_ask_folder(data: &std::path::Path, args: &HarnessCommonArgs, which: Which) -> Result<(PathBuf, Which, bool), String> {
    match which {
        Which::Named(query) => {
            let caller = std::env::current_dir().map_err(|e| format!("Could not determine current folder: {e}"))?;
            let target = harness_cmd::resolve_named_session_target(data, args, &caller, &query)
                .map_err(|e| e.to_string())?;
            let folder = PathBuf::from(eva_agent::chats::clean_folder(target.workspace.root()));
            Ok((folder, Which::Named(target.id), target.moved_from_caller))
        }
        other => Ok((folder_of(args)?, other, false)),
    }
}

/// The folder to work in, without looking into it.
fn folder_of(args: &HarnessCommonArgs) -> Result<PathBuf, String> {
    let here = std::env::current_dir().map_err(|e| format!("Could not determine current folder: {e}"))?;
    let raw = match &args.workspace {
        // A folder that was named is looked at: the person waits for exactly this one.
        Some(folder) => here.join(folder).canonicalize().map_err(|e| format!("{} cannot be opened: {e}", folder.display()))?,
        None => here,
    };
    Ok(PathBuf::from(eva_agent::chats::clean_folder(&raw)))
}
