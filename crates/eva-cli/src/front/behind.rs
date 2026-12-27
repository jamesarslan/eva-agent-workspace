//! What Eva finds out after the first drawing. Each part has its own thread and tells what it
//! found through one channel, so none waits for another and the person for none of them.

use super::last::Last;
use super::models::{self, Chosen};
use crate::asking_off::LocalAsking;
use crate::chat::local::{allowed_from_start, ask_in_chat, AskQuestions};
use crate::chat::place::Place;
use crate::chat::turn::TurnEvent;
use crate::harness_cmd::{build_approval_gate, configure_harness, protect_eva, reach, resolve_workspace, ApprovalMode, Connection, HarnessCommonArgs, Listens, WHO};
use crate::plugin_bridge::PluginBridge;
use crate::settings_cmd::{load_settings, SettingsOverrides};
use eva_agent::chats::{self, Refused};
use eva_agent::folder::{kind, Kind};
use eva_approvals::Mode;
use eva_harness::{ApprovalGate, Glance, Harness, Held, Session, UsageObserver};
use eva_turns::LiveMeter;
use eva_worklevel::WorkLevel;

/// Applies a reached model's window to the conversation meter once accepted.
pub(crate) type Count = Box<dyn FnOnce(&Connection, &LiveMeter) + Send>;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;

/// Eva in one folder, ready to work. Only the model is missing.
pub(crate) struct Engine {
    pub(crate) harness: Harness,
    pub(crate) gate: ApprovalGate,
    pub(crate) plugins: Option<Arc<PluginBridge>>,
    pub(crate) settings: crate::settings_cmd::EffectiveSettings,
    /// For the start of the saved chat.
    pub(crate) note: Option<String>,
    /// `AGENTS.md · 6 skills`
    pub(crate) found: String,
}

pub(crate) enum Behind {
    Place(Place),
    Engine(Result<Box<Engine>, String>),
    /// The model that this conversation begins with. `None` when there is none to begin with.
    /// With what the person should hear about it, and whether the first screen should offer
    /// `GOOGLE_APPLICATION_CREDENTIALS` once after a recorded personal Google sign-in expiration.
    Chosen(Option<Chosen>, Option<String>, bool),
    /// What came of reaching the model with this number.
    /// It comes with how much it holds and a callback that updates the meter.
    Model(u64, Result<(Box<Connection>, (String, eva_turns::Window), Count), String>),
    /// What came of checking an installed vendor coding program.
    Program(u64, Result<(eva_programs::Agent, PathBuf), String>),
    /// The newest chat of this folder.
    Newest(Option<Glance>),
    /// Background work going on, waiting, finished, or cut off on terminal close.
    GoingOn(Vec<super::going_on::Banner>),
    /// The chat that goes on. `None` when the folder has none.
    Chat(Result<Option<Box<(Session, Held)>>, (Refused, String)>),
    /// It is known now who started this program, so the screen can name the mode.
    Starter,
    /// The models that were found, for a computer that has none set up.
    Found(Vec<(String, String)>),
    /// Background auto-naming finished for this session file (`None` when dropped or failed).
    ChatNamed { file: PathBuf, name: Option<String> },
    /// Quiet 80 % / 95 % plan-limit warnings from a background post-answer check.
    PlanWarnings(Vec<String>),
}

/// Which chat goes on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Which {
    New,
    /// The newest one of this folder.
    Last,
    /// The person chooses one, starting with this search.
    Choose(String),
    /// The one with this ID.
    Named(String),
}

/// Only the folder and workers that may still deliver news hold a sender.
pub(crate) type Tell = Arc<Sender<Behind>>;

/// The branch of the folder.
pub(crate) fn place(tell: &Tell, folder: &Path) {
    let (tell, folder) = (tell.clone(), folder.to_path_buf());
    thread::spawn(move || tell.send(Behind::Place(Place::of(&folder))));
}

/// Who started this program. A running Eva that hangs answers late.
pub(crate) fn starter(tell: &Tell) {
    let tell = tell.clone();
    thread::spawn(move || {
        crate::asking_off::started_by_eva();
        tell.send(Behind::Starter)
    });
}

/// The model that a new conversation begins with.
pub(crate) fn chosen(tell: &Tell, data: &Path, folder: &Path, last: &Last, args: &HarnessCommonArgs) {
    let (tell, data, folder, last, args) = (tell.clone(), data.to_path_buf(), folder.to_path_buf(), last.clone(), args.clone());
    thread::spawn(move || {
        let chosen = models::at_start(&data, &folder, &last, &args);
        let none = chosen.is_none();
        let notice = chosen.as_ref().filter(|(_, moved)| *moved).map(|(chosen, _)| models::by_lasting_now(&data, chosen));
        let chosen = chosen.map(|(chosen, _)| chosen);
        let offer_env_sa = models::google_signin_expired_unoffered(&data) && {
            let home = crate::base::home_dir();
            let env_path = std::env::var("GOOGLE_APPLICATION_CREDENTIALS").ok();
            models::should_offer_env_service_account_at_start(&data, chosen.as_ref(), env_path.as_deref(), &home)
        };
        let _ = tell.send(Behind::Chosen(chosen, notice, offer_env_sa));
        if none {
            let _ = tell.send(Behind::Found(models::found(&data, &last)));
        }
    });
}

pub(crate) fn model(tell: &Tell, number: u64, args: HarnessCommonArgs, listens: Listens) {
    let tell = tell.clone();
    thread::spawn(move || {
        let reached = reach(&args, &listens).map_err(|failure| failure.message).map(|connection| {
            // Asked here, so that nobody waits for it at the first message.
            let fitted = connection.window();
            let window = (fitted.words(), fitted.window());
            let count: Count = Box::new(move |connection, meter| connection.counted_by(meter, &fitted));
            (Box::new(connection), window, count)
        });
        tell.send(Behind::Model(number, reached))
    });
}

pub(crate) fn program(tell: &Tell, number: u64, chosen: Chosen) {
    let tell = tell.clone();
    thread::spawn(move || {
        let reached = super::programs::reach(&chosen);
        tell.send(Behind::Program(number, reached))
    });
}

pub(crate) fn newest(tell: &Tell, data: &Path, folder: &Path) {
    let (tell, data, folder) = (tell.clone(), data.to_path_buf(), folder.to_path_buf());
    thread::spawn(move || tell.send(Behind::Newest(super::chats::of_folder(&data, &folder).into_iter().next())));
}

pub(crate) fn going_on(tell: &Tell, data: &Path, folder: &Path) {
    let (tell, data, folder) = (tell.clone(), data.to_path_buf(), folder.to_path_buf());
    thread::spawn(move || tell.send(Behind::GoingOn(super::going_on::load_banners(&data, &folder))));
}

/// Open the chat with this ID, or the newest one of the folder.
pub(crate) fn chat(tell: &Tell, data: &Path, folder: &Path, id: Option<String>) {
    let (tell, data, folder) = (tell.clone(), data.to_path_buf(), folder.to_path_buf());
    thread::spawn(move || {
        let id = id.or_else(|| super::chats::of_folder(&data, &folder).into_iter().next().map(|chat| chat.id));
        let opened = id.map(|id| chats::open(&data, &id, WHO).map(Box::new).map_err(|why| (why, id))).transpose();
        tell.send(Behind::Chat(opened))
    });
}

/// How much runs without a question in a conversation in this folder.
pub(crate) fn mode(level: WorkLevel, folder: Kind) -> Mode {
    match (level, folder) {
        (WorkLevel::Safe, _) => Mode::Strict,
        (_, Kind::Project) => Mode::Smart,
        // "Inside the folder" would be nearly everything there.
        (_, Kind::Home | Kind::Broad) => Mode::Changes,
    }
}

pub(crate) struct Wanted {
    pub(crate) args: HarnessCommonArgs,
    pub(crate) folder: PathBuf,
    pub(crate) send: Sender<TurnEvent>,
    pub(crate) asking: Arc<LocalAsking>,
    pub(crate) counts: UsageObserver,
}

/// Look at the folder: its rules, its kit and its skills.
pub(crate) fn engine(tell: &Tell, wanted: Wanted) {
    let tell = tell.clone();
    thread::spawn(move || tell.send(Behind::Engine(look(wanted).map(Box::new))));
}

/// Folder chat keeps its harness between messages. Pick up search changes from
/// Settings or another terminal without replacing the page reader and its cache.
pub(super) fn refresh_search(
    harness: &mut Harness,
    args: &HarnessCommonArgs,
    settings: &crate::settings_cmd::EffectiveSettings,
    asking: &Arc<LocalAsking>,
    runtime: &Path,
) {
    if args.no_web {
        return;
    }
    let web = eva_webtools::WebConfig {
        opened: asking.opened().clone(),
        ..crate::web_search_cmd::web_config_in(settings, runtime)
    };
    if let Some(chain) = eva_webtools::SearchChain::from_config(&web) {
        let tool = Box::new(eva_webtools::SearchWebTool::new(chain));
        harness.register_tool(Box::new(super::helpers::WebTool { tool, asking: Arc::clone(asking) }));
    } else {
        harness.remove_tool("search_web");
    }
}

fn look(wanted: Wanted) -> Result<Engine, String> {
    let Wanted { args, folder, send, asking, counts } = wanted;
    crate::harness_cmd::open_added(&args, &asking);
    let workspace = resolve_workspace(Some(&folder))?.with_opened(asking.opened().clone());
    let root = workspace.root().to_path_buf();
    // The level is read again for every step.
    asking.usually(mode(WorkLevel::Balanced, kind(&root)));
    let settings = load_settings(&SettingsOverrides::default())?;
    let (plugins, note) = PluginBridge::for_command(&args)?;
    if let Some(note) = note {
        let _ = send.send(TurnEvent::Note(note));
    }
    let questions = Arc::new(AskQuestions(Mutex::new(send.clone())));
    let own_web = HarnessCommonArgs { no_web: true, ..args.clone() };
    let tool_images = crate::chat::turn::images::tool_image_observer(folder.clone(), send.clone());
    let (mut harness, note) = configure_harness(workspace, &own_web, &settings, plugins.as_ref(), Some(questions), true, Some(counts), Some(tool_images))?;
    if args.system_prompt.is_none() && crate::terminal::shows_charts() {
        harness = harness.with_standing_note(CHARTS_NOTE);
    }
    if !args.no_web {
        let web = eva_webtools::WebConfig { opened: asking.opened().clone(), ..crate::web_search_cmd::web_config(&settings) };
        for tool in eva_webtools::build_tools(web) {
            harness.register_tool(Box::new(super::helpers::WebTool { tool, asking: Arc::clone(&asking) }));
        }
    }
    // Folder chat always offers helpers; the live per-turn tool replaces this placeholder on each turn.
    harness.register_tool(Box::new(super::helpers::idle_task_tool(&args, settings.clone(), Arc::clone(&asking))));
    protect_eva(true);
    // The mode counts here, and an answer does not wait until it is known who started this program.
    let check = asking.last_check();
    harness.set_last_check(Some(Arc::new(move |answer| crate::asking_off::starter_is_known().then(|| check(answer)).flatten())));
    let waits = send.clone();
    harness.set_wait_observer(Some(Arc::new(move |words| {
        let _ = waits.send(TurnEvent::Doing(words.to_string()));
    })));
    let ask = ask_in_chat(&send, Some(&asking));
    let gate = build_approval_gate(&args, plugins.clone(), ApprovalMode::Chat, &root, asking, Some(ask));
    let rules = ["AGENTS.md", "CLAUDE.md"].into_iter().find(|name| root.join(name).is_file());
    let skills = harness.skills().len();
    let apps = plugins.as_ref().map_or(0, |bridge| bridge.count());
    let count = |n: usize, one: &str| match n {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {one}s")),
    };
    let found: Vec<String> = rules.map(str::to_string).into_iter().chain(count(skills, "skill")).chain(count(apps, "plugin")).collect();
    Ok(Engine { harness, gate, plugins, settings, note, found: found.join(" · ") })
}

/// Fixed note for terminal conversations when `terminal.charts` is on.
pub(crate) const CHARTS_NOTE: &str = "Put numbers to compare into a Markdown table with one unit per column; the screen draws a chart from it, so do not draw one yourself.";

/// Files and commands that `--allow` lets run without a question.
pub(crate) fn asking(data: &Path, send: &Sender<TurnEvent>, args: &HarnessCommonArgs) -> Arc<LocalAsking> {
    let asking = LocalAsking::new(data.to_path_buf(), send.clone(), allowed_from_start(args.allow));
    asking.start_with(args.ask);
    Arc::new(asking)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eva_works_alone_in_a_project_and_never_in_a_home_folder_or_at_level_safe() {
        assert_eq!(mode(WorkLevel::Safe, Kind::Project), Mode::Strict);
        assert_eq!(mode(WorkLevel::Safe, Kind::Home), Mode::Strict);
        assert_eq!([mode(WorkLevel::Balanced, Kind::Project), mode(WorkLevel::Turbo, Kind::Project)], [Mode::Smart, Mode::Smart]);
        assert_eq!([mode(WorkLevel::Turbo, Kind::Home), mode(WorkLevel::Turbo, Kind::Broad)], [Mode::Changes, Mode::Changes]);
    }

    #[test]
    fn a_folder_picks_up_search_changes_between_messages_without_losing_the_reader() {
        use eva_webtools::{SearchChoice, SearchUse};
        let (home, folder) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (send, _heard) = std::sync::mpsc::channel();
        for no_web in [false, true] {
            let args = HarnessCommonArgs { no_web, no_plugins: true, ..Default::default() };
            let asking = asking(home.path(), &send, &args);
            let mut engine = look(Wanted {
                args: args.clone(), folder: folder.path().into(), send: send.clone(),
                asking: asking.clone(), counts: Arc::new(|_, _| {}),
            }).unwrap();
            engine.settings.web_reader_key_env.value = None;
            let mut check = |mode, address, reader: Option<&str>, search| {
                SearchChoice::new(mode, address).unwrap().save(home.path()).unwrap();
                engine.settings.web_reader_url.value = reader.map(str::to_owned);
                refresh_search(&mut engine.harness, &args, &engine.settings, &asking, home.path());
                let tools = engine.harness.tool_specs();
                let count = |name: &str| tools.iter().filter(|t| t.name == name).count();
                assert_eq!(count("search_web"), usize::from(search && !no_web));
                assert_eq!(count("read_page"), usize::from(!no_web));
            };
            let service = Some("http://127.0.0.1:3002");
            check(SearchUse::Auto, "", None, true);
            check(SearchUse::Own, "", None, false);
            check(SearchUse::Own, "http://127.0.0.1:8080", None, true);
            check(SearchUse::Own, "", service, true);
            check(SearchUse::Off, "http://127.0.0.1:8080", service, false);
            check(SearchUse::Auto, "", None, true);
        }
    }

    #[test]
    fn a_conversation_in_a_folder_has_the_check_for_a_turn_that_ends_too_early() {
        let (home, folder) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let args = crate::chat::ChatArgs::of(&["--no-plugins", "--no-web"]).common;
        let (send, _heard) = std::sync::mpsc::channel();
        let asking = asking(home.path(), &send, &args);
        let wanted = Wanted { args, folder: folder.path().into(), send, asking, counts: Arc::new(|_, _| {}) };
        let engine = look(wanted).unwrap_or_else(|why| panic!("{why}"));
        assert!(engine.harness.config().last_check.is_some());
    }
}
