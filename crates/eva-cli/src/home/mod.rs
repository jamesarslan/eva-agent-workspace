//! `eva` by itself on a terminal: what needs you, agents, chats, Work sessions and projects.

pub(crate) mod data;
mod view;

use crate::chat::api::ChatApi;
use crate::chat::commands::eva::Of;
use crate::chat::commands::shared::{self, Asks, Modes, Spot, Then};
use crate::chat::commands::{commands_for, settings, Surface};
use crate::chat::daemon::{enter, fits_several, pick_by_name, pick_model_matching, Start};
use crate::chat::talk::{Models, Project, Recent, Route};
use crate::chat::facts::Facts;
use crate::chat::place::Place;
use crate::chat::{self, daemon, open_terminal, short_folder, ChatArgs, Term};
use crate::daemon_client::DaemonError;
use crate::front::chats as front_chats;
use crate::work_cmd::{self, attach, WorkApi};
use crate::{eva_data_dir, open_cmd, Style};
use data::{News, Part, Target, Update, Work};
use eva_tui::{is_sleep, AltScreen, Answer, Event, History, Item, KeyCode, KeyModifiers, Keys, Motion, Page, Paint, Picker, Screen, TerminalKeys};
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;
use view::{Do, View};

/// How often it is looked whether the lists changed: until they are there, and after that. Only a
/// change is written.
const FIRST_LOOK: Duration = Duration::from_millis(50);
const LOOK: Duration = Duration::from_secs(1);

struct Eva {
    chat: Arc<dyn ChatApi>,
    work: Arc<dyn WorkApi>,
}

impl Eva {
    fn connect() -> Result<Self, DaemonError> {
        Ok(Self { chat: daemon::connect()?, work: work_cmd::connect_work_api()? })
    }
}

/// Where the person goes from the home screen.
enum Next {
    Chat(Box<Start>, Option<String>),
    Work(String),
    Local(String, Option<PathBuf>),
    Leave,
}

/// `direct` says that a person started this at a terminal, not a job of Eva.
pub(crate) fn run(direct: bool, style: &Style) -> io::Result<ExitCode> {
    let (raw, mut screen, history) = open_terminal(false)?;
    let eva = match reach(&mut screen)? {
        Reached::Eva(eva) => eva,
        Reached::Leave => return Ok(ExitCode::SUCCESS),
        Reached::Alone => {
            drop((raw, screen));
            return chat::run(&ChatArgs::of(&["--local"]), false, style);
        }
    };
    let place = Place::of(&std::env::current_dir().unwrap_or_default());
    let view = View::new(history.load(), Facts { place, ..Facts::default() });
    let mut home = Home { eva, view, route: None, models: Models::default() };
    home.read_models();
    loop {
        match home.choose(&mut screen)? {
            Next::Leave => break,
            Next::Chat(start, first) => home.chat(&mut screen, &history, &start, first, direct)?,
            Next::Local(id, folder) => front_chats::open_local(&mut screen, &history, &id, folder)?,
            Next::Work(id) if home.view.overview.work.iter().any(|w| w.id == id && w.of_terminal()) => {
                let folder = home.view.overview.work.iter().find(|w| w.id == id).map(|w| PathBuf::from(&w.cwd));
                front_chats::open_local(&mut screen, &history, &id, folder)?;
            }
            Next::Work(id) => {
                let left = attach::open(&mut screen, &history, Arc::clone(&home.eva.work), &id)?;
                if left == attach::Left::Over {
                    wait_back(&mut screen, &mut TerminalKeys)?;
                    screen.close()?;
                }
                *screen.zone() = Default::default();
            }
        }
    }
    screen.close()?;
    Ok(ExitCode::SUCCESS)
}

enum Reached {
    Eva(Eva),
    /// Chat with a model, without the running Eva.
    Alone,
    Leave,
}

/// What can be done when Eva cannot be reached.
fn without_eva(why: &DaemonError) -> (&'static str, Vec<(char, &'static str)>) {
    let others = [('c', "Chat with a model without it"), ('q', "Leave")];
    match why {
        DaemonError::NotRunning(_) => ("Eva is not running.", [&[('s', "Start Eva")][..], &others].concat()),
        // Another copy of Eva, or settings that cannot be read, are not repaired by starting it.
        _ => ("This command cannot use Eva now.", others.to_vec()),
    }
}

fn reach(screen: &mut Term) -> io::Result<Reached> {
    loop {
        let why = match Eva::connect() {
            Ok(eva) => return Ok(Reached::Eva(eva)),
            Err(why) => why,
        };
        if !eva_data_dir().join("secrets.env").exists() {
            screen.say("Eva is not set up on this computer yet.", Paint::bold)?;
            screen.say("eva setup sets it up. eva try shows it first, without installing anything. eva --help lists all commands.", Paint::dim)?;
            screen.close()?;
            return Ok(Reached::Leave);
        }
        // The menu says that Eva is not running, and starts her.
        if !matches!(why, DaemonError::NotRunning(_)) {
            screen.say(&why.user_message(), Paint::dim)?;
        }
        let (question, choices) = without_eva(&why);
        match screen.choose(question, &choices, || None)? {
            Answer::Key('s') => {
                screen.set_status("Starting Eva…")?;
                let started = open_cmd::start_eva();
                screen.set_status("")?;
                if let Err(why) = started {
                    screen.say(&why, Paint::bad)?;
                }
            }
            Answer::Key('c') => {
                screen.close()?;
                return Ok(Reached::Alone);
            }
            _ => {
                screen.close()?;
                return Ok(Reached::Leave);
            }
        }
    }
}

struct Home {
    eva: Eva,
    view: View,
    /// The model for new chats. `None` leaves it to the agent.
    route: Option<Route>,
    models: Models,
}

impl Home {
    fn read_models(&mut self) {
        match Models::load(self.eva.chat.as_ref()) {
            Ok(models) => self.models = models,
            Err(e) => self.view.notice = e.message,
        }
        let first = Route { engine: "harness".into(), ..Route::default() };
        let route = self.route.as_ref().unwrap_or(&first);
        self.view.facts.model = self.models.label(route);
        self.view.facts.effort = self.models.level(route);
    }

    fn chat(&mut self, screen: &mut Term, history: &History, start: &Start, first: Option<String>, direct: bool) -> io::Result<()> {
        let message = first.clone();
        match enter(screen, history, Arc::clone(&self.eva.chat), start, first, direct)? {
            Ok(chosen) => {
                if let Some(message) = message {
                    self.view.sent(&message);
                }
                self.route = chosen.or(self.route.take());
                self.read_models();
            }
            Err(why) => {
                self.view.notice = why;
                if let Some(message) = message {
                    self.view.keep(&message);
                }
            }
        }
        Ok(())
    }

    /// Show the lists until the person goes somewhere.
    fn choose(&mut self, screen: &mut Term) -> io::Result<Next> {
        *screen.zone() = Default::default();
        if screen.motion() == Motion::Words {
            return self.choose_by_words(screen);
        }
        let _window = AltScreen::enter()?;
        let news = News::start(Arc::clone(&self.eva.chat));
        let mut page = Page::new(io::stdout());
        loop {
            self.view.tick();
            for update in news.drain() {
                match update {
                    Update::Overview(Ok(overview)) => self.view.show(overview),
                    Update::Overview(Err(e)) => self.view.notice = e.message,
                    Update::Computers(all) => self.view.show_computers(all),
                    Update::Computer(one) => self.view.show_computer(one),
                }
            }
            let (columns, height) = TerminalKeys.size();
            let (rows, cursor) = self.view.frame(columns, height, screen.paint());
            page.draw(&rows, cursor)?;
            let wait = if self.view.loaded() { LOOK } else { FIRST_LOOK };
            let Some(ev) = TerminalKeys.next(wait)? else { continue };
            if is_sleep(&ev) {
                page.sleep()?;
                continue;
            }
            let next = match self.view.handle(&ev) {
                Do::Nothing => continue,
                Do::Leave => return Ok(Next::Leave),
                Do::Send(text) => Some(Next::Chat(self.new_chat(), Some(text))),
                Do::Web => {
                    self.show_page("");
                    None
                }
                Do::Model(wanted) => {
                    if !self.choose_model(screen, Some(&mut page), &wanted)? {
                        continue;
                    }
                    None
                }
                Do::Run(name, rest) if name == "find" && !rest.is_empty() => {
                    let Some(found) = self.found(&rest) else { continue };
                    page.clear()?;
                    self.open_found(screen, &found)?
                }
                Do::Run(name, rest) => {
                    page.clear()?;
                    self.command(screen, &name, &rest)?
                }
                Do::Open(target) => {
                    page.clear()?;
                    self.open(screen, target)?
                }
            };
            // A question that was asked in this window is gone again.
            screen.close()?;
            page.clear()?;
            if let Some(next) = next {
                return Ok(next);
            }
        }
    }

    /// A "/" command of the overview, in the empty window.
    fn command(&mut self, screen: &mut Term, name: &str, rest: &str) -> io::Result<Option<Next>> {
        let commands = commands_for(Surface::Home);
        if name == "agents" {
            if rest.is_empty() {
                return self.all(screen, Part::Agents);
            }
            return Ok(match chat::talk::find_agent(&self.view.overview.agents, rest) {
                Ok(agent) => Some(Next::Chat(self.start(&agent.id, None), None)),
                Err(why) => {
                    self.view.notice = why;
                    None
                }
            });
        }
        if name == "new" {
            return Ok(Some(Next::Chat(self.new_chat(), None)));
        }
        if name == "resume" {
            return self.resume(screen);
        }
        let spot = self.spot();
        if commands.iter().any(|command| command.name == name && command.needs) && rest.is_empty() {
            self.view.notice = format!("Write something behind /{name}.");
            return Ok(None);
        }
        match shared::run(screen, &spot, &commands, name, rest, &mut || Ok(None))? {
            Some(Then::Back) => {}
            Some(Then::Run(name, rest)) if name == "model" => {
                self.choose_model(screen, None, &rest)?;
            }
            Some(Then::Run(name, rest)) => return self.command(screen, &name, &rest),
            Some(Then::Row(mut at, mut name, mut rest)) => loop {
                if name == "model" {
                    self.choose_model(screen, None, &rest)?;
                } else if let Some(next) = self.command(screen, &name, &rest)? {
                    return Ok(Some(next));
                }
                match settings::list(screen, &self.spot(), &commands, at)? {
                    Then::Row(next, again, more) => (at, name, rest) = (next, again, more),
                    _ => break,
                }
            },
            _ => wait_back(screen, &mut TerminalKeys)?,
        }
        Ok(None)
    }

    fn spot(&self) -> Spot {
        let place = std::env::current_dir().ok();
        Spot {
            surface: Surface::Home,
            eva: Some(Arc::clone(&self.eva.chat)),
            of: Of::Nothing,
            session: None,
            history: History::for_folder(&eva_data_dir().join("terminal"), &place.as_deref().unwrap_or(std::path::Path::new("")).to_string_lossy()),
            folder: place,
            asks: Asks::Nobody,
            modes: Modes::None(""),
            gauges: self.view.facts.here(),
            plan: Vec::new(),
            page: "app/".into(),
        }
    }

    /// The chats, Work sessions, and folder chats with these words. Without one the overview says so and stays.
    fn found(&mut self, words: &str) -> Option<Vec<front_chats::FoundChat>> {
        match front_chats::find_all(&eva_data_dir(), self.eva.chat.as_ref(), words) {
            Ok(found) if !found.is_empty() => Some(found),
            Ok(_) => {
                self.view.notice = format!("No earlier chat has {words}.");
                None
            }
            Err(why) => {
                self.view.notice = why;
                None
            }
        }
    }

    fn open_found(&mut self, screen: &mut Term, found: &[front_chats::FoundChat]) -> io::Result<Option<Next>> {
        let items = found.iter().map(front_chats::FoundChat::item).collect();
        let Some(chosen) = screen.pick("Open which chat?", Picker::new(items, 0), false)?.made() else { return Ok(None) };
        Ok(Some(match found[chosen[0]].clone() {
            front_chats::FoundChat { kind: front_chats::FoundKind::Chat { agent }, id, .. } => self.go_on(&agent, &id),
            front_chats::FoundChat { kind: front_chats::FoundKind::Work, id, .. } => Next::Work(id),
            front_chats::FoundChat { kind: front_chats::FoundKind::Local { folder }, id, .. } => Next::Local(id, folder),
        }))
    }

    /// Every chat, Work session, and folder chat, the newest first. Typing finds one by any of its words.
    fn resume(&mut self, screen: &mut Term) -> io::Result<Option<Next>> {
        let all = front_chats::merge(eva_agent::chats::all(&eva_data_dir()), Some(&self.view.overview));
        if all.is_empty() {
            self.view.notice = "There are no earlier conversations.".into();
            return Ok(None);
        }
        let items = front_chats::items(&all);
        let Some(chosen) = screen.pick("Go on with which conversation?", Picker::new(items, 0), false)?.made() else { return Ok(None) };
        Ok(Some(match all[chosen[0]].clone() {
            front_chats::Entry::Chat { agent, id, .. } => self.go_on(&agent, &id),
            front_chats::Entry::Work { work, folder, .. } if work.of_terminal() => Next::Local(work.id, folder),
            front_chats::Entry::Work { work, .. } => Next::Work(work.id),
            front_chats::Entry::Local(chat) => Next::Local(chat.id, chat.workspace.map(PathBuf::from)),
        }))
    }

    /// The same places as one list, on a terminal that cannot redraw a window.
    fn choose_by_words(&mut self, screen: &mut Term) -> io::Result<Next> {
        loop {
            match data::Overview::load(self.eva.chat.as_ref(), data::CHATS) {
                Ok(mut overview) => {
                    overview.computers = data::computers(self.eva.chat.as_ref());
                    self.view.show(overview);
                }
                Err(e) => screen.say(&e.message, Paint::bad)?,
            }
            let targets: Vec<Target> = self.view.places().map(|row| row.target.clone()).collect();
            let mut items = vec![Item::new("New chat", ""), Item::new("Choose the model", self.view.facts.model.clone()), Item::new("Leave", "")];
            items.extend(self.view.places().map(|row| Item::new(&row.label, format!("{} · {}", row.part.title(), row.detail))));
            let chosen = screen.pick("Where to?", Picker::new(items, 0), false)?.made().map_or(2, |chosen| chosen[0]);
            let next = match chosen {
                0 => Some(Next::Chat(self.new_chat(), None)),
                1 => {
                    self.choose_model(screen, None, "")?;
                    None
                }
                2 => Some(Next::Leave),
                n => self.open(screen, targets[n - 3].clone())?,
            };
            if let Some(next) = next {
                return Ok(next);
            }
            let notice = std::mem::take(&mut self.view.notice);
            screen.say(&notice, Paint::dim)?;
        }
    }

    /// A new chat with whoever the message box writes to.
    fn new_chat(&self) -> Box<Start> {
        let to = &self.view.to;
        self.start(&to.agent, to.project.as_ref())
    }

    fn start(&self, agent: &str, project: Option<&Project>) -> Box<Start> {
        Box::new(Start {
            agent: Some(agent.to_string()),
            route: self.route.clone(),
            folder: project.map(|p| p.folder.clone()),
            ..Start::default()
        })
    }

    fn go_on(&self, agent: &str, thread: &str) -> Next {
        Next::Chat(Box::new(Start { agent: Some(agent.into()), thread: Some(thread.into()), ..Start::default() }), None)
    }

    fn show_page(&mut self, page: &str) {
        let url = format!("{}/app/{page}", self.eva.chat.base_url());
        self.view.notice = match open_cmd::show_page(&url) {
            Ok(()) => format!("Opened {url} in your browser."),
            Err(why) => why,
        };
    }

    /// Use a model, also one that nobody took before.
    fn reach(&mut self, route: Route) {
        match self.models.reach(self.eva.chat.as_ref(), &route) {
            Ok(None) => self.use_model(route),
            Ok(Some(route)) => {
                self.read_models();
                self.use_model(route);
            }
            Err(why) => self.view.notice = why.message,
        }
    }

    fn use_model(&mut self, route: Route) {
        self.view.facts.model = self.models.label(&route);
        self.view.facts.effort = self.models.level(&route);
        self.view.notice = format!("New chats use {}.", self.view.facts.model);
        self.route = Some(route);
    }

    /// Pick a model, or take the only ready one that matches `wanted`. Returns `true` when the
    /// picker was opened on the screen.
    fn choose_model(&mut self, screen: &mut Term, page: Option<&mut Page<io::Stdout>>, wanted: &str) -> io::Result<bool> {
        self.read_models();
        self.models.add_more(self.eva.chat.as_ref());
        let shown = wanted.strip_suffix(crate::front::models::SHOW);
        let wanted = shown.unwrap_or(wanted).trim();
        if !wanted.is_empty() && shown.is_none() {
            match pick_by_name(&self.models, wanted) {
                Ok(route) => {
                    self.reach(route);
                    return Ok(false);
                }
                Err(why) => {
                    if !fits_several(&self.models, wanted) {
                        self.view.notice = why;
                        return Ok(false);
                    }
                }
            }
        }
        if let Some(page) = page {
            page.clear()?;
        }
        let now = self.route.clone().unwrap_or_default();
        if let Some(route) = pick_model_matching(screen, &self.models, &now, wanted)? {
            self.reach(route);
        }
        Ok(true)
    }

    fn open(&mut self, screen: &mut Term, target: Target) -> io::Result<Option<Next>> {
        Ok(match target {
            Target::Agent(id) => Some(Next::Chat(self.start(&id, None), None)),
            Target::Chat { agent, thread } => Some(self.go_on(&agent, &thread)),
            Target::Work(id) => Some(Next::Work(id)),
            Target::Computer(_) => {
                self.show_page("#/machines");
                None
            }
            Target::Page(page) => {
                self.show_page(page);
                None
            }
            Target::Project(id) => {
                let project = self.view.overview.projects.iter().find(|p| p.id == id).cloned();
                match project {
                    Some(project) => self.project(screen, &project)?,
                    None => None,
                }
            }
            Target::All(part) => self.all(screen, part)?,
        })
    }

    /// Everything of one part, found by any word.
    fn all(&mut self, screen: &mut Term, part: Part) -> io::Result<Option<Next>> {
        let rows = self.view.overview.part(part);
        let question = match part {
            Part::Agents => "Write to which agent?",
            Part::Projects => "Open which project?",
            Part::Computers => "Open which computer?",
            _ => "Open which one?",
        };
        let items = rows.iter().map(|row| Item::new(&row.label, &row.detail)).collect();
        match screen.pick(question, Picker::new(items, 0), false)?.made() {
            Some(chosen) => self.open(screen, rows[chosen[0]].target.clone()),
            None => Ok(None),
        }
    }

    /// What there is in a project, and what can be started there.
    fn project(&mut self, screen: &mut Term, project: &Project) -> io::Result<Option<Next>> {
        let list = &self.view.overview;
        let chats: Vec<&Recent> = list.chats.iter().filter(|c| c.project == project.id).collect();
        let work: Vec<&Work> = list.work.iter().filter(|w| w.project == project.id).collect();
        let mut items = vec![Item::new("New chat", "about this project"), Item::new("Start Work", "a longer task that Eva works on by itself")];
        items.extend(work.iter().map(|w| Item::new(&w.title, format!("Work · {}", w.detail()))));
        items.extend(chats.iter().map(|c| Item::new(&c.title, format!("chat with {}", c.agent_name))));
        let title = format!("{} · {}", project.name, short_folder(&project.folder));
        let Some(chosen) = screen.pick(&title, Picker::new(items, 0), false)?.made() else { return Ok(None) };
        Ok(match chosen[0] {
            0 => Some(Next::Chat(self.start("eva", Some(project)), None)),
            1 => {
                let question = format!("What should be done in {}?", project.name);
                let task = screen.ask_line(&question, false)?.made().filter(|t| !t.is_empty());
                let Some(task) = task else { return Ok(None) };
                screen.set_status("Starting…")?;
                let started = work_cmd::start_in_project(self.eva.work.as_ref(), &project.id, &task);
                screen.set_status("")?;
                match started {
                    Ok(id) => Some(Next::Work(id)),
                    Err(why) => {
                        self.view.notice = why;
                        None
                    }
                }
            }
            n if n - 2 < work.len() => Some(Next::Work(work[n - 2].id.clone())),
            n => chats.get(n - 2 - work.len()).map(|c| self.go_on(&c.agent, &c.id)),
        })
    }
}

/// The overview covers what was printed, so that stays until it was read.
fn wait_back<K: Keys, W: Write, R: Keys>(screen: &mut Screen<K, W>, keys: &mut R) -> io::Result<()> {
    if screen.motion() == Motion::Words {
        return Ok(());
    }
    screen.say("Enter or Esc goes back to the overview.", Paint::dim)?;
    loop {
        let Some(ev) = keys.next(Duration::from_secs(1))? else { continue };
        if let Event::Key(key) = ev {
            let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
            if matches!(key.code, KeyCode::Enter | KeyCode::Esc)
                || (!ctrl && matches!(key.code, KeyCode::Char('b' | 'B' | 'q' | 'Q')))
                || (ctrl && matches!(key.code, KeyCode::Char('c' | 'd')))
            {
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_tui::testing::{key, press, Reader, Script};

    #[test]
    fn starting_eva_is_offered_only_when_that_would_help() {
        let (question, choices) = without_eva(&DaemonError::NotRunning("Nothing answers.".into()));
        assert_eq!((question, choices[0]), ("Eva is not running.", ('s', "Start Eva")));
        for why in [DaemonError::OtherCopy("Another copy answers.".into()), DaemonError::Config("The settings cannot be read.".into())] {
            let (question, choices) = without_eva(&why);
            assert!(!question.contains("not running") && choices.iter().all(|(key, _)| *key != 's'), "{question}");
        }
    }

    #[test]
    fn wait_back_leaves_on_enter_and_esc_without_a_card() {
        for ev in [press(KeyCode::Enter), press(KeyCode::Esc), key('b')] {
            let (mut screen, paper) = Reader::sit((60, 24), vec![]);
            let mut keys = Script::new().now(ev);
            wait_back(&mut screen, &mut keys).unwrap();
            let shown = paper.text();
            assert!(shown.contains("Enter or Esc goes back to the overview."), "{shown}");
            assert!(!shown.contains("[b]"), "no single-answer card: {shown}");
        }
    }
}
