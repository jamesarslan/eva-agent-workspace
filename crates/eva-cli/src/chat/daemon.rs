//! A chat with an agent of the running Eva.

use super::api::{encode, ChatApi, LocalEva, Refusal, Reply, LOOK_AT_ASKING, LOOK_FOR_NEWS};
use super::talk::{
    agents, engine_name, find_agent, project_of, projects, recent, Line, Recent, Models, Route, Talk,
};
use super::details::{change_in, Details, ONLY_ITS_LINE};
use super::facts::Facts;
use crate::front::head::Head;
use super::place::Place;
use super::turn::{show_lines, watch, Decision, Next, TurnEvent, Worker};
use super::commands::eva::Of;
use super::commands::shared::{Asks, Modes, Spot, Then};
use super::commands::Surface;
use super::helper::{ChatHelper, Eva, Here, To};
use super::{converse, open_terminal, setup, short_folder, since_text, ChatArgs, Side};
use crate::asking_off::{may_choose, Allowed};
use crate::daemon_client::{DaemonClient, DaemonError};
use crate::harness_cmd::AskArg;
use crate::{emit_error, eva_data_dir, out_line, out_str, Style};
use eva_approvals::Mode;
use eva_harness::QuestionBatchResponse;
use eva_tui::panels::StepState;
use eva_tui::{Answer, Keys, Message, Paint, Screen};
use std::collections::VecDeque;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

mod commands;

use commands::with_effort;
pub(crate) use commands::{by_words, effort_items, fits_several, pick_by_name, pick_model, pick_model_matching};

pub(crate) fn connect() -> Result<Arc<dyn ChatApi>, DaemonError> {
    Ok(Arc::new(LocalEva(DaemonClient::connect_local()?)))
}

/// Which chat to start with.
#[derive(Clone, Debug, Default)]
pub(crate) struct Start {
    pub(crate) agent: Option<String>,
    pub(crate) thread: Option<String>,
    /// The newest chat with this agent.
    pub(crate) last: bool,
    /// What the home screen chose. It goes before a model that is named.
    pub(crate) route: Option<Route>,
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<String>,
    pub(crate) folder: Option<PathBuf>,
    /// When Eva asks. Without it, Smart.
    pub(crate) ask: Option<AskArg>,
}

impl From<&ChatArgs> for Start {
    fn from(args: &ChatArgs) -> Self {
        let c = &args.common;
        Self {
            agent: args.agent.clone(),
            thread: args.thread.clone(),
            last: c.continue_session,
            route: None,
            model: c.lane.as_ref().map(|id| format!("lane:{id}")).or_else(|| c.model.clone()),
            effort: c.thinking.clone(),
            folder: c.workspace.clone(),
            ask: c.ask,
        }
    }
}

struct EvaSide {
    talk: Talk,
    folder: PathBuf,
    /// This terminal belongs to a person, not to a job Eva started.
    direct: bool,
    /// The model the person chose, for the next new chat too.
    chosen: Option<Route>,
    /// When it was last looked at whether asking is off, and in which chat.
    looked: Option<(Instant, Option<String>)>,
    /// Where "@" looks for files, and the open chat.
    here: Arc<Mutex<Here>>,
    /// IDs and names of the agents and of the projects, for "@".
    known: [Vec<(String, String)>; 2],
    facts: Facts,
    /// What Eva said about asking when it was last looked.
    asked: Allowed,
    history: eva_tui::History,
    /// The chat that the numbers in `facts` are of.
    counted: Option<String>,
    /// When the open chat last checked for messages sent from elsewhere, and for which thread.
    news_at: Option<(Instant, Option<String>)>,
    news_every: Duration,
    /// The last chat deleted with `/delete`, while `/delete undo` can still bring it back.
    deleted: Option<commands::Deleted>,
}

/// A chat answer: /background and Ctrl+B leave while Eva works on, while Esc and Ctrl+C stop.
struct ChatWorker<'a> {
    stop: &'a mut dyn FnMut(bool),
    spot: Spot,
    steering: Option<&'a super::api::ChatSteering>,
    waiting: Vec<Message>,
}

impl<K: Keys, W: Write> Worker<K, W> for ChatWorker<'_> {
    fn stop(&mut self) {
        (self.stop)(true);
    }
    fn stop_without_mark(&mut self) {
        (self.stop)(false);
    }
    fn steering(&self) -> Option<&dyn super::working::Steering> {
        self.steering.map(|input| input as &dyn super::working::Steering)
    }
    fn queued(&mut self) -> Vec<Message> {
        std::mem::take(&mut self.waiting)
    }
    fn spot(&self) -> Option<Spot> {
        Some(self.spot.clone())
    }
    fn command(&mut self, _: &mut Screen<K, W>, name: &str, _: &str) -> io::Result<Next> {
        Ok(if name == "background" { Next::Leave } else { Next::Later })
    }
}

/// `direct` says that a person started this at a terminal, not a job of Eva.
pub(super) fn run(
    api: Arc<dyn ChatApi>,
    args: &ChatArgs,
    terminal: bool,
    direct: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let (mut side, earlier) = match EvaSide::start(api, &Start::from(args), direct && terminal) {
        Ok(parts) => parts,
        Err(msg) => return emit_error(&msg, false, 1),
    };
    if !terminal {
        return side.plain(style);
    }
    let (_raw, mut screen, history) = open_terminal(false)?;
    if earlier.is_empty() {
        side.front(&mut screen)?;
    } else {
        side.opening(&mut screen, earlier)?;
    }
    converse(&mut screen, &mut side, &history, None)?;
    Ok(ExitCode::SUCCESS)
}

/// Chat from the home screen, on a terminal that is already in use. `first` is sent right away.
/// Returns the model the person chose, if any, to keep it for the next chat, or why there is no chat.
pub(crate) fn enter<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    history: &eva_tui::History,
    api: Arc<dyn ChatApi>,
    start: &Start,
    first: Option<String>,
    direct: bool,
) -> io::Result<Result<Option<Route>, String>> {
    let (mut side, earlier) = match EvaSide::start(api, start, direct) {
        Ok(parts) => parts,
        Err(why) => return Ok(Err(why)),
    };
    side.opening(screen, earlier)?;
    converse(screen, &mut side, history, first.map(Message::from))?;
    Ok(Ok(side.chosen))
}

impl EvaSide {
    fn start(api: Arc<dyn ChatApi>, start: &Start, direct: bool) -> Result<(Self, Vec<Line>), String> {
        let words = |e: Refusal| e.message;
        let folder = match &start.folder {
            Some(folder) => folder.clone(),
            None => std::env::current_dir().map_err(|e| format!("Could not find the current folder: {e}"))?,
        };
        let (list, models, known) = thread::scope(|s| {
            let list = s.spawn(|| agents(api.as_ref()));
            let models = s.spawn(|| Models::load(api.as_ref()));
            let known = projects(api.as_ref());
            (list.join(), models.join(), known)
        });
        let broken = |_| "Eva's answer could not be read.".to_string();
        let list = list.map_err(broken)?.map_err(words)?;
        let models = models.map_err(broken)?.map_err(words)?;
        let known = known.map_err(words)?;
        let project = project_of(&known, &folder).cloned();
        let named = [
            list.iter().filter(|a| a.enabled).map(|a| (a.id.clone(), a.name.clone())).collect(),
            known.into_iter().map(|p| (p.id, p.name)).collect(),
        ];

        let mut agent = find_agent(&list, start.agent.as_deref().unwrap_or("eva"))?.clone();
        let mut thread = start.thread.clone();
        if start.last {
            let last = recent(api.as_ref(), std::slice::from_ref(&agent), 1).map_err(words)?;
            let last = last.into_iter().next();
            thread = Some(last.ok_or_else(|| format!("There is no earlier chat with {}.", agent.name))?.id);
        } else if let (Some(id), None) = (&thread, &start.agent) {
            let all = recent(api.as_ref(), &list, 1000).map_err(words)?;
            let found = all.iter().find(|r| r.id == *id || r.id.starts_with(id.as_str()) && id.len() >= 6);
            let found = found.ok_or_else(|| format!("There is no chat with the ID {id}. eva sessions lists them."))?;
            agent = find_agent(&list, &found.agent)?.clone();
            thread = Some(found.id.clone());
        }
        let mut talk = Talk::new(api, agent.clone(), project, models, direct);
        if let Some(ask) = start.ask {
            talk.choose_mode(ask.mode());
            talk.mode_typed = true;
        }
        let earlier = match &thread {
            Some(id) => talk.open(agent, id).map_err(words)?,
            None => Vec::new(),
        };
        let mut chosen = start.route.clone();
        if let (None, Some(wanted)) = (&chosen, &start.model) {
            chosen = Some(match pick_by_name(&talk.models, wanted) {
                Ok(route) => route,
                Err(why) => {
                    let mut models = talk.models.clone();
                    models.add_more(talk.api.as_ref());
                    let route = pick_by_name(&models, wanted).map_err(|_| why)?;
                    match models.reach(talk.api.as_ref(), &route).map_err(words)? {
                        Some(route) => {
                            talk.models = Models::load(talk.api.as_ref()).map_err(words)?;
                            route
                        }
                        None => route,
                    }
                }
            });
        }
        if let Some(route) = &chosen {
            talk.choose(route.clone());
        }
        if let Some(level) = &start.effort {
            let route = with_effort(&talk, level)?;
            talk.choose(route.clone());
            chosen = Some(route);
        }
        let facts = Facts { place: Place::of(&folder), ..Facts::default() };
        let history = eva_tui::History::for_folder(&eva_data_dir().join("terminal"), &folder.to_string_lossy());
        let news_at = Some((Instant::now(), talk.thread.clone()));
        Ok((Self { talk, folder, direct, chosen, looked: None, here: Arc::default(), known: named, facts, asked: Allowed::default(), history, counted: None, news_at, news_every: LOOK_FOR_NEWS, deleted: None }, earlier))
    }

    fn opening<K: Keys, W: Write>(&self, screen: &mut Screen<K, W>, earlier: Vec<Line>) -> io::Result<()> {
        let paint = screen.paint();
        let talk = &self.talk;
        screen.lines(&[format!("{} {}", paint.bold(&talk.agent.name), paint.dim(&format!("· {}", talk.models.label(&talk.route))))])?;
        screen.say(&format!("{} /help lists the commands.\n", self.files()), Paint::dim)?;
        if !earlier.is_empty() {
            let title = talk.title();
            let title = if title.is_empty() { "Earlier chat" } else { &title };
            screen.say(&format!("{title}\n"), Paint::bold)?;
            show_earlier(screen, earlier)?;
        }
        Ok(())
    }

    /// The start of a new chat.
    fn front<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<()> {
        self.show_facts(screen);
        let news = self.last_here().map(|last| {
            let ago = Some(since_text(&last.updated)).filter(|ago| !ago.is_empty()).map_or_else(String::new, |ago| format!(", {ago}"));
            format!("Last here: {}{ago} · /resume goes on with it", eva_tui::clip(&last.title, 40))
        });
        let effort = Some(self.facts.effort.as_str()).filter(|effort| *effort != "default").unwrap_or_default();
        Head {
            model: format!("{} {effort}", self.facts.model).trim().to_string(),
            answers: true,
            place: self.facts.place.words(),
            found: Some(if self.talk.can_edit() { String::new() } else { self.files() }),
            news: news.unwrap_or_default(),
            ..Head::default()
        }
        .print(screen)
    }

    /// The newest chat about this project.
    fn last_here(&self) -> Option<Recent> {
        let project = self.talk.project.as_ref()?;
        let chats = recent(self.talk.api.as_ref(), std::slice::from_ref(&self.talk.agent), 20).ok()?;
        chats.into_iter().find(|chat| chat.project == project.id)
    }

    /// What this chat can do with files, in one line.
    fn files(&self) -> String {
        let talk = &self.talk;
        match &talk.project {
            Some(p) if talk.can_edit() => match self.mode() {
                Mode::Smart => format!("Works in {} and asks before risky steps. /mode changes that.", p.name),
                Mode::Edits => format!("Edits files in {} and asks before other commands.", p.name),
                Mode::Changes => format!("Works in {} and asks before changes and other commands.", p.name),
                _ => format!("Works in {} and asks before each change.", p.name),
            },
            Some(p) => format!("Belongs to {}. {} cannot change files there from this chat.", p.name, talk.agent.name),
            None if talk.agent.coordinates => format!(
                "Eva cannot read or change files in {}. To allow it, run eva project add . or eva chat --local.",
                short_folder(&self.folder)
            ),
            None => format!("{} cannot read or change files in this folder.", talk.agent.name),
        }
    }

    /// When Eva asks in this chat, after the level and the agent had their say.
    fn mode(&self) -> Mode {
        if self.direct && !self.talk.agent.always_asks && may_choose(&eva_data_dir()) { self.talk.mode() } else { Mode::Strict }
    }

    /// The earlier messages leave for another model or account only after a yes.
    fn may_hand_over<K: Keys, W: Write>(&self, screen: &mut Screen<K, W>) -> io::Result<Option<bool>> {
        if !self.talk.hands_over() {
            return Ok(Some(false));
        }
        let to = self.talk.models.label(&self.talk.route);
        let by = engine_name(&self.talk.route.engine);
        let question = format!("The earlier messages of this chat go to {to} ({by}) from now on. Go on?");
        let answer = screen.choose(&question, &[('y', "Yes"), ('n', "No")], || None)?;
        Ok((answer == Answer::Key('y')).then_some(true))
    }

    /// Fetch and print any messages added since this terminal last looked.
    fn show_news<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<Result<(), Refusal>> {
        match self.talk.news() {
            Ok(lines) => {
                self.news_at = Some((Instant::now(), self.talk.thread.clone()));
                if !lines.is_empty() {
                    show_lines(screen, lines.into_iter().map(|l| (l.mine, l.text)))?;
                }
                Ok(Ok(()))
            }
            Err(e) => Ok(Err(e)),
        }
    }

    /// While an open chat sits idle, show messages added from another computer or a background job.
    fn check_news<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<()> {
        let Some(thread) = self.talk.thread.clone() else {
            self.news_at = None;
            return Ok(());
        };
        match &self.news_at {
            Some((at, Some(of))) if *of == thread && at.elapsed() >= self.news_every => {}
            Some((_, Some(of))) if *of == thread => return Ok(()),
            // A thread that was just opened or created already has its latest messages.
            _ => {
                self.news_at = Some((Instant::now(), Some(thread)));
                return Ok(());
            }
        }
        self.news_at = Some((Instant::now(), Some(thread)));
        if let Ok(lines) = self.talk.news() {
            if !lines.is_empty() {
                show_lines(screen, lines.into_iter().map(|l| (l.mine, l.text)))?;
            }
        }
        Ok(())
    }

    fn refused<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, why: &Refusal) -> io::Result<()> {
        screen.say(&why.message, Paint::bad)?;
        if why.code == "chat_changed" {
            if let Err(e) = self.show_news(screen)? {
                screen.say(&e.message, Paint::bad)?;
            }
        }
        screen.print("\n")
    }

    /// Lines in, plain lines out, for a script or a terminal that cannot move its cursor.
    fn plain(&mut self, style: &Style) -> io::Result<ExitCode> {
        let person = io::stdin().is_terminal() && io::stderr().is_terminal();
        let prompt = || {
            if person {
                eprint!("> ");
            }
        };
        if person {
            eprintln!("Chatting with {}. This terminal is too simple to ask you before a change, so changes are refused.", self.talk.agent.name);
            eprintln!("/quit or Ctrl+D leaves.");
        }
        prompt();
        for line in io::stdin().lock().lines() {
            let line = line?;
            let message = line.trim();
            if message.is_empty() {
                prompt();
                continue;
            }
            if matches!(message, "/quit" | "/exit") {
                break;
            }
            if self.talk.hands_over() {
                let to = self.talk.models.label(&self.talk.route);
                return emit_error(&format!("The earlier messages of this chat would go to {to}. Open the chat with eva chat on a terminal to agree to that."), false, 1);
            }
            let sent = match self.talk.send(&message.into(), false) {
                Ok(sent) => sent,
                Err(e) => return emit_error(&e.message, false, 1),
            };
            let mut failed = None;
            let mut mid_line = false;
            for event in &sent.events {
                if let TurnEvent::Text(text) = &event {
                    out_str(text)?;
                    mid_line = !text.ends_with('\n');
                    continue;
                }
                if mid_line && !matches!(event, TurnEvent::Doing(_) | TurnEvent::Thinking(_)) {
                    out_line("")?;
                    mid_line = false;
                }
                match event {
                    TurnEvent::Step(step) if !step.open() => {
                        let sign = if step.state == StepState::Done { style.green("[ok]") } else { style.red("[fail]") };
                        out_line(&format!("{sign} {}", step.label))?;
                    }
                    TurnEvent::Note(text) => out_line(&style.dim(&format!("Note: {text}")))?,
                    TurnEvent::Approval(approval) => {
                        // A no about a folder would be kept, and nobody said it.
                        let folder = approval.no.is_some();
                        let _ = (approval.reply)(if folder { Decision::Later } else { Decision::No });
                        let what = if folder { "Going on without the programs of this folder" } else { "Not done" };
                        out_line(&format!("{what}, because Eva cannot ask you here: {}", approval.title))?;
                    }
                    TurnEvent::Questions(questions) => {
                        let batch_id = questions.batch.id;
                        let _ = (questions.reply)(QuestionBatchResponse { batch_id, cancelled: true, answers: Vec::new() });
                        out_line("Eva had a question, but cannot ask you here.")?;
                    }
                    TurnEvent::Done(error) => failed = error,
                    _ => {}
                }
            }
            let reply = sent.reply.join().unwrap_or_default();
            if let Some(error) = failed.filter(|e| !e.is_empty()).or_else(|| reply.refused.as_ref().map(|r| r.message.clone())) {
                return emit_error(&error, false, 1);
            }
            if let Err(e) = self.talk.finish(&reply) {
                return emit_error(&e.message, false, 1);
            }
            prompt();
        }
        Ok(ExitCode::SUCCESS)
    }
}

impl<K: Keys, W: Write> Side<K, W> for EvaSide {
    fn surface(&self) -> Surface {
        Surface::Chat
    }

    fn spot(&self) -> Spot {
        let talk = &self.talk;
        let thread = talk.thread.clone();
        let of = thread.map_or(Of::Nothing, |thread| Of::Chat { agent: talk.agent.id.clone(), thread, model: talk.route.model.clone(), title: Arc::clone(&talk.title) });
        Spot {
            surface: Surface::Chat,
            eva: Some(Arc::clone(&talk.api)),
            page: match &of {
                Of::Chat { agent, thread, .. } => format!("app/#/chat/{}/{}", encode(agent), encode(thread)),
                _ => "app/".into(),
            },
            of,
            session: None,
            folder: Some(talk.project.as_ref().map_or_else(|| self.folder.clone(), |project| project.folder.clone())),
            asks: talk.asking().map_or(Asks::Nobody, Asks::Eva),
            modes: match talk.can_edit() {
                true if talk.agent.always_asks => Modes::None("This agent is set to ask before each change and command."),
                true => Modes::Sent(Arc::clone(&talk.mode), talk.usual_mode()),
                false => Modes::None("Eva changes no project from this chat, so there is no mode to choose. She asks before anything else."),
            },
            gauges: self.facts.here(),
            plan: Vec::new(),
            history: self.history.clone(),
        }
    }

    fn helper(&self) -> ChatHelper {
        let [agents, projects] = self.known.clone();
        ChatHelper::new(To::Chat, Arc::clone(&self.here), Some(Eva::new(Arc::clone(&self.talk.api), agents, projects)))
    }

    fn facts(&self) -> &Facts {
        &self.facts
    }

    fn record_paste(&mut self, message: &Message) {
        self.facts.pasted(message);
    }

    fn last_answer(&mut self) -> Result<Option<String>, String> {
        let lines = self.talk.refresh().map_err(|e| e.message)?;
        Ok(lines.into_iter().rev().find(|line| !line.mine).map(|line| line.text))
    }

    fn turn(&mut self, screen: &mut Screen<K, W>, message: &Message, waiting: &mut VecDeque<Message>) -> io::Result<bool> {
        // What waited behind a message that is not sent would lose its place.
        let unsent = |screen: &mut Screen<K, W>, waiting: &mut VecDeque<Message>| {
            screen.editor().give_back(std::iter::once(message.clone()).chain(waiting.drain(..)));
        };
        let mut retried = false;
        loop {
            let Some(agreed) = self.may_hand_over(screen)? else {
                unsent(screen, waiting);
                screen.say("Not sent. /model chooses another model, /new starts an empty chat.\n", Paint::dim)?;
                return Ok(true);
            };
            screen.set_status(if message.files.is_empty() { "Sending…" } else { "Sending the files…" })?;
            let sent = match self.talk.send(message, agreed) {
                Ok(sent) => sent,
                Err(e) if e.code == "chat_changed" && !retried => {
                    retried = true;
                    screen.set_status("")?;
                    if let Err(why) = self.show_news(screen)? {
                        screen.say(&why.message, Paint::bad)?;
                        unsent(screen, waiting);
                        return Ok(true);
                    }
                    continue;
                }
                Err(e) => {
                    screen.set_status("")?;
                    self.refused(screen, &e)?;
                    unsent(screen, waiting);
                    return Ok(true);
                }
            };
            self.look_at_steps();
            let spot = Side::<K, W>::spot(self);
            let (mut stopper, mut stopped) = (self.talk.stopper(), false);
            let mut stop = |by_person| {
                stopped = true;
                stopper(by_person);
            };
            let mut worker = ChatWorker { stop: &mut stop, spot, steering: sent.steering.as_deref(), waiting: waiting.drain(..).collect() };
            let watched = watch(screen, &sent.events, false, &mut self.facts, &mut worker)?;
            // A card or command can change permissions before this turn ends.
            self.looked = None;
            waiting.extend(watched.waiting);
            if watched.leave {
                let what = if stopped { "Eva was asked to stop." } else { "Eva works on." };
                screen.say(&format!("{what} eva resume opens this chat again."), Paint::dim)?;
                return Ok(false);
            }
            let reply = sent.reply.join().unwrap_or_default();
            if let Some(why) = &reply.refused {
                if why.code == "chat_changed" {
                    if let Err(err) = self.show_news(screen)? {
                        screen.say(&err.message, Paint::bad)?;
                        unsent(screen, waiting);
                        screen.gap()?;
                        return Ok(true);
                    }
                    if !retried {
                        retried = true;
                        continue;
                    }
                    screen.say(&why.message, Paint::bad)?;
                    unsent(screen, waiting);
                    screen.gap()?;
                    return Ok(true);
                }
                if let Err(e) = self.talk.finish(&reply) {
                    screen.say(&e.message, Paint::bad)?;
                }
                if why.code.starts_with("chat_") {
                    unsent(screen, waiting);
                }
                screen.gap()?;
                return Ok(true);
            }
            match self.talk.finish(&reply) {
                Ok(missed) => show_lines(screen, missed.into_iter().map(|l| (l.mine, l.text)))?,
                Err(e) => screen.say(&e.message, Paint::bad)?,
            }
            self.news_at = Some((Instant::now(), self.talk.thread.clone()));
            self.say_who_answered(screen, &reply)?;
            if reply.setup && self.direct {
                setup::offer(screen, self.talk.api.as_ref(), &self.talk.agent.id, reply.id)?;
                screen.print("\n")?;
            }
            return Ok(true);
        }
    }

    fn catch_up(&mut self, screen: &mut Screen<K, W>, waiting: &mut VecDeque<Message>) -> io::Result<bool> {
        *self.here.lock().unwrap_or_else(|e| e.into_inner()) =
            Here { folder: self.talk.project.as_ref().map(|p| p.folder.clone()), thread: self.talk.thread.clone() };
        self.show_facts(screen);
        if let Some(sent) = self.talk.follow() {
            screen.say("Eva is still working on this chat.\n", Paint::dim)?;
            self.look_at_steps();
            let spot = Side::<K, W>::spot(self);
            let (mut stopper, mut stopped) = (self.talk.stopper(), false);
            let mut stop = |by_person| {
                stopped = true;
                stopper(by_person);
            };
            let mut worker = ChatWorker { stop: &mut stop, spot, steering: None, waiting: waiting.drain(..).collect() };
            let watched = watch(screen, &sent.events, false, &mut self.facts, &mut worker)?;
            self.looked = None;
            waiting.extend(watched.waiting);
            if watched.leave {
                let what = if stopped { "Eva was asked to stop." } else { "Eva works on." };
                screen.say(&format!("{what} eva resume opens this chat again."), Paint::dim)?;
                return Ok(false);
            }
            let _ = sent.reply.join();
            match self.talk.news() {
                Ok(lines) => show_lines(screen, lines.into_iter().map(|l| (l.mine, l.text)))?,
                Err(e) => screen.say(&e.message, Paint::bad)?,
            }
            self.news_at = Some((Instant::now(), self.talk.thread.clone()));
            return Ok(true);
        }
        self.check_news(screen)?;
        Ok(true)
    }

    fn command(&mut self, screen: &mut Screen<K, W>, name: &str, rest: &str) -> io::Result<Then> {
        self.act(screen, name, rest)
    }

    fn look_again(&mut self) {
        self.looked = None;
    }
}

impl EvaSide {
    /// The steps from now on are of the chat that is open.
    fn look_at_steps(&mut self) {
        let Some(thread) = self.talk.thread.clone() else { return };
        let chat = format!("/api/dots/{}/threads/{}", encode(&self.talk.agent.id), encode(&thread));
        let (steps, change) = (format!("{chat}/steps"), format!("{chat}/change"));
        let (api, of_change) = (Arc::clone(&self.talk.api), Arc::clone(&self.talk.api));
        self.facts.look_in(&steps.clone(), || Details::new(move |id| {
            let found = api.get(&format!("{steps}/{}", encode(id))).map_err(|e| if e.status == 404 { ONLY_ITS_LINE.into() } else { e.message })?;
            serde_json::from_value(found).map_err(|_| ONLY_ITS_LINE.into())
        })
        .with_change(move || change_in(&of_change.get(&change).ok()?)));
    }

    /// Bring the status line up to date. Another window can turn asking off or on, so this looks
    /// again every few seconds.
    fn show_facts<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) {
        let chat = self.talk.thread.clone();
        match self.talk.asking() {
            None => self.asked = Allowed::default(),
            Some(_) if self.looked.as_ref().is_some_and(|(at, of)| at.elapsed() < LOOK_AT_ASKING && *of == chat) => {}
            Some(asking) => {
                self.looked = Some((Instant::now(), chat));
                self.asked = asking.now();
            }
        }
        self.facts.allowed = self.asked.clone();
        if self.talk.can_edit() {
            self.facts.allowed = self.asked.clone().or(self.mode());
        }
        // The numbers belong to one conversation. A new one gets its ID with its first message.
        if self.counted.is_some() && self.counted != self.talk.thread {
            self.facts.gauges = Default::default();
        }
        self.counted.clone_from(&self.talk.thread);
        self.facts.model = self.talk.models.label(&self.talk.route);
        self.facts.effort = self.talk.models.level(&self.talk.route);
        self.facts.to = self.talk.agent.name.clone();
        let title = self.talk.title();
        self.facts.title = if title == "New Chat" { String::new() } else { title };
        self.facts.show(screen, false);
    }

    /// Eva goes on with the next model when the first one does not answer.
    fn say_who_answered<K: Keys, W: Write>(&self, screen: &mut Screen<K, W>, reply: &Reply) -> io::Result<()> {
        let label = self.talk.models.label(&self.talk.route);
        let plain = |name: &str| -> String { name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect() };
        if reply.model.is_empty() || plain(&reply.model).contains(&plain(&label)) {
            return Ok(());
        }
        screen.say(&format!("{} answered this.\n", reply.model), Paint::dim)
    }
}

/// The end of an earlier chat: enough to know where it stopped.
fn show_earlier<K: Keys, W: Write>(screen: &mut Screen<K, W>, lines: Vec<Line>) -> io::Result<()> {
    let start = lines.iter().rposition(|l| l.mine).unwrap_or(lines.len().saturating_sub(1));
    if start > 0 {
        screen.say(&format!("{} earlier messages\n", start), Paint::dim)?;
    }
    show_lines(screen, lines.into_iter().skip(start).map(|l| (l.mine, l.text)))
}

#[cfg(test)]
mod tests {
    use super::super::fake::FakeEva;
    use super::*;
    use crate::chat::talk::Agent;
    use crate::clipboard::{fake::{have, Fake}, System};
    use eva_tui::testing::{ctrl, key, line, press, show, Reader};
    use eva_tui::{Event, History, KeyCode};
    use serde_json::json;

    /// Chat with someone who presses these keys. Returns what is on the screen in the end.
    fn chat(eva: &Arc<FakeEva>, start: &Start, first: Option<&str>, steps: Vec<(&'static str, Vec<Event>)>) -> (Option<Route>, String) {
        let (route, seen, _) = chat_raw(eva, start, first, steps);
        (route, seen)
    }

    fn chat_raw(eva: &Arc<FakeEva>, start: &Start, first: Option<&str>, steps: Vec<(&'static str, Vec<Event>)>) -> (Option<Route>, String, String) {
        let folder = std::env::temp_dir().join(format!("eva-chat-{}", std::process::id()));
        let (mut screen, paper) = Reader::sit((60, 24), steps);
        let api = Arc::clone(eva) as Arc<dyn ChatApi>;
        let route = enter(&mut screen, &History::for_folder(&folder, "demo"), api, start, first.map(str::to_string), true);
        let _ = std::fs::remove_dir_all(folder);
        let raw = paper.text();
        (route.unwrap().unwrap(), show(raw.as_bytes(), 60).join("\n"), raw)
    }

    fn thread(id: &str) -> Start {
        Start { thread: Some(id.into()), ..Start::default() }
    }

    #[test]
    fn a_chat_that_is_still_worked_on_is_followed_and_its_approval_answered_here() {
        let eva = Arc::new(FakeEva::new(true));
        let steps = vec![("Allow once", vec![key('y'), press(KeyCode::Enter)]), ("I wrote", vec![ctrl('d')])];
        let (_, seen, raw) = chat_raw(&eva, &thread("11112222-aaaa"), None, steps);
        assert!(seen.contains("Eva is still working on this chat."), "{seen}");
        assert!(raw.contains("Eva wants to change shop.txt") && seen.contains("I wrote shop.txt."), "{seen}");
        // The title has neither the folder of the file nor how often the text is replaced.
        let said = raw.replace('│', " ").split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(said.contains("Edit lists/shop.txt (replace 4 B with 4 B everywhere in the file)"), "{raw}");
        assert_eq!(eva.decided(), [json!({ "decision": "approve" })]);
    }

    #[test]
    fn a_hosted_question_takes_ask_without_answering_for_the_person() {
        let eva = Arc::new(FakeEva::new(true));
        let steps = vec![
            ("Allow once", line("/ask")),
            ("asks again", vec![]),
            ("Allow once", vec![key('n'), press(KeyCode::Enter)]),
            ("I wrote", vec![ctrl('d')]),
        ];
        let (_, seen, _) = chat_raw(&eva, &thread("11112222-aaaa"), None, steps);
        assert!(seen.contains("asks again"), "{seen}");
        assert_eq!(eva.decided(), [json!({"decision":"decline"})]);
    }

    #[test]
    fn everything_is_allowed_for_the_open_chat_after_a_second_yes_and_ends_by_hand() {
        let eva = Arc::new(FakeEva::new(true));
        let steps = vec![
            ("Everything…", vec![key('e'), press(KeyCode::Enter)]),
            ("It can delete things.", vec![]),
            ("Eva never wipes a disk.", vec![]),
            ("[x] Ask before paying", vec![]),
            ("Keep asking", vec![key('2')]),
            ("", vec![key('y')]),
            ("I wrote", line("/ask")),
            ("asks again", vec![ctrl('d')]),
        ];
        let (_, seen, raw) = chat_raw(&eva, &thread("11112222-aaaa"), None, steps);
        for text in ["+ milk", "in the folder /home/user/demo-repo", "This changes a file."] {
            assert!(raw.contains(text), "{text}: {raw}");
        }
        assert!(seen.contains("Allowed this session · /ask restores questions"), "{seen}");
        assert!(!seen.contains("It can delete things."), "card clears after choice: {seen}");
        assert_eq!(eva.decided(), [json!({ "dot_id": "eva", "thread_id": "11112222-aaaa", "understood": true, "in_my_name": true, "deletes": false })]);
        let off = eva.send("GET", "/api/asking-off", &[("X-Eva-Agent", "active")], None).unwrap().1;
        assert_eq!(off["asking_off"], false);
    }

    #[test]
    fn a_permission_chosen_during_catch_up_survives_the_first_idle_refresh() {
        let eva = Arc::new(FakeEva::new(true));
        let (mut side, _) = EvaSide::start(eva, &thread("11112222-aaaa"), true).unwrap();
        let steps = vec![("Everything…", vec![key('e'), press(KeyCode::Enter)]), ("Keep asking", vec![key('y')])];
        let (mut screen, _) = Reader::sit((80, 24), steps);
        side.catch_up(&mut screen, &mut VecDeque::new()).unwrap();
        side.show_facts(&mut screen);
        assert!(side.facts.allowed.all);
    }

    #[test]
    fn a_message_goes_to_eva_as_a_person_at_the_terminal() {
        let eva = Arc::new(FakeEva::new(false));
        let steps = vec![("there.", vec![]), ("Write to Eva", line("/model Demo One")), ("Now using", vec![ctrl('d')])];
        let (route, seen) = chat(&eva, &Start::default(), Some("Hello"), steps);
        assert_eq!(seen.matches("Hello there.").count(), 1, "{seen}");
        let sent = eva.sent();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "/api/dots/eva/chat/routed/stream");
        assert!(sent[0].1.contains(&("X-Eva-Agent".into(), "active".into())));
        assert_eq!((&sent[0].2["message"], &sent[0].2["thread_id"]), (&json!("Hello"), &json!("33334444-cccc")));
        assert_eq!(route.unwrap().model, "lane:one", "the home screen keeps the model");
    }

    /// Eva judges the steps of a chat by the mode that comes with the message, as on her page.
    #[test]
    fn a_chat_in_a_project_starts_in_smart_and_every_message_says_when_eva_asks() {
        let there = |ask| Start { folder: Some("/home/user/demo-repo".into()), ask, ..Start::default() };
        for (ask, word) in [(None, "usual"), (Some(AskArg::Smart), "smart"), (Some(AskArg::Changes), "ask"), (Some(AskArg::Everything), "strict")] {
            let eva = Arc::new(FakeEva::new(false));
            let (mut side, _) = EvaSide::start(Arc::clone(&eva) as Arc<dyn ChatApi>, &there(ask), true).unwrap();
            side.talk.send(&"Hello".into(), true).unwrap().reply.join().unwrap();
            assert!(eva.sent()[0].1.contains(&("X-Eva-Project-Access".into(), word.into())), "{ask:?}: {:?}", eva.sent()[0].1);
            // Whoever wants every question of an agent gets it, and the opening line says so.
            side.talk.agent.always_asks = true;
            assert_eq!(side.mode(), Mode::Strict);
            assert!(side.files().ends_with("asks before each change."), "{}", side.files());
        }
    }

    #[test]
    fn a_chat_is_found_by_the_start_of_its_id_and_the_last_one_by_nothing() {
        let api = || Arc::new(FakeEva::new(false)) as Arc<dyn ChatApi>;
        let opened = |start: &Start| EvaSide::start(api(), start, true).map(|(side, _)| side.talk.title());
        assert_eq!(opened(&thread("11112222-b")).unwrap(), "Say hello");
        assert_eq!(opened(&Start { last: true, ..Start::default() }).unwrap(), "Write shop.txt");
        assert!(opened(&thread("99999999")).unwrap_err().contains("eva sessions lists them"));
        let off = Start { agent: Some("sentinel".into()), ..Start::default() };
        assert!(opened(&off).unwrap_err().contains("turned off"));
    }

    #[test]
    fn a_refused_message_keeps_the_model_and_the_apps_that_were_chosen_for_it() {
        let eva = Arc::new(FakeEva::new(false));
        eva.asked_with(json!({ "route_engine": "harness", "route_model": "lane:one" }));
        let (mut side, _) = EvaSide::start(Arc::clone(&eva) as Arc<dyn ChatApi>, &thread("11112222-aaaa"), true).unwrap();
        let limit = json!({ "native": { "accounts": [], "servers": [], "skills": [] } });
        side.talk.choose(pick_by_name(&side.talk.models, "Demo Two").unwrap());
        side.talk.limit(Some(limit.clone()));
        eva.refuse_next();
        let reply = side.talk.send(&"Go on".into(), true).unwrap().reply.join().unwrap();
        side.talk.finish(&reply).unwrap();
        assert_eq!((side.talk.route.model.as_str(), &side.talk.plugins), ("lane:two", &Some(limit)));

        // Once it is sent, what was chosen somewhere else since then counts again.
        let reply = side.talk.send(&"Go on".into(), true).unwrap().reply.join().unwrap();
        side.talk.finish(&reply).unwrap();
        side.talk.refresh().unwrap();
        assert_eq!((side.talk.route.model.as_str(), &side.talk.plugins), ("lane:one", &None));
    }

    #[test]
    fn a_model_named_for_a_chat_that_is_still_worked_on_is_used_afterwards() {
        let eva = Arc::new(FakeEva::new(true));
        eva.asked_with(json!({ "route_engine": "harness", "route_model": "lane:one" }));
        let start = Start { model: Some("Demo Two".into()), ..thread("11112222-aaaa") };
        let steps = vec![("Allow once", vec![key('y'), press(KeyCode::Enter)]), ("I wrote", line("Go on")), ("go to Demo Two", vec![key('y')]), ("there.", vec![ctrl('d')])];
        let (_, seen) = chat(&eva, &start, None, steps);
        assert_eq!(eva.sent()[0].2["chat_model"], "lane:two", "{seen}");
    }

    #[test]
    fn a_new_chat_belongs_to_the_folder_and_keeps_the_chosen_model() {
        let eva = Arc::new(FakeEva::new(false));
        let steps = vec![
            ("I wrote", line("/model Demo Two")), ("Now using", line("/new")), ("New chat with Eva, using Demo Two.", line("Hello")),
            ("there.", vec![ctrl('d')]),
        ];
        let (_, seen) = chat(&eva, &thread("11112222-aaaa"), None, steps);
        assert_eq!(eva.made(), [json!({ "title": "Hello" })], "the earlier chat belongs to a project, this folder does not: {seen}");
        assert_eq!(eva.sent()[0].2["chat_model"], "lane:two");
    }

    #[test]
    fn a_chat_that_named_no_model_goes_on_with_the_one_of_its_agent() {
        let eva = Arc::new(FakeEva::new(false));
        eva.works_with("lane:two");
        for (asked, answers) in [(json!({}), "lane:two"), (json!({ "route_engine": "harness" }), "lane:two"),
            (json!({ "route_engine": "harness", "route_model": "lane:one" }), "lane:one")] {
            eva.asked_with(asked);
            let (side, _) = EvaSide::start(Arc::clone(&eva) as Arc<dyn ChatApi>, &thread("11112222-aaaa"), true).unwrap();
            assert_eq!(side.talk.route.model, answers);
        }
    }

    #[test]
    fn a_message_that_is_not_sent_comes_back_in_front_of_what_was_typed_since() {
        let eva = Arc::new(FakeEva::new(false));
        eva.asked_with(json!({ "route_engine": "claude" }));
        let start = Start { model: Some("Demo Two".into()), ..thread("11112222-aaaa") };
        let steps = vec![
            ("I wrote", line("First")),
            // Something else is typed while the question about the model is open.
            ("[n] No", "or is it".chars().map(key).collect()),
            ("Kept for afterwards: or is it", vec![key('n')]),
            // Ctrl+C empties the line before it leaves.
            ("› First\n  or is it", vec![ctrl('c'); 3]),
        ];
        chat(&eva, &start, None, steps);
        assert!(eva.sent().is_empty());
    }

    #[test]
    fn an_answer_that_was_saved_after_the_connection_broke_is_shown() {
        let eva = Arc::new(FakeEva::new(false));
        eva.break_next();
        let steps = vec![("ended early", vec![]), ("I wrote shop.txt.", vec![ctrl('d')])];
        let (_, seen) = chat(&eva, &Start::default(), Some("Write it"), steps);
        assert!(seen.contains("I wrote shop.txt."), "{seen}");
    }

    fn file(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn a_dropped_file_and_a_copied_picture_go_along_with_the_message() {
        const PNG: &[u8] = b"\x89PNG\r\n\x1a\nx";
        let dir = tempfile::tempdir().unwrap();
        let (door, sound) = (file(&dir, "front door.png", PNG), file(&dir, "song.mp3", b"ID3\x03\0\0\0"));
        let copied = Fake {
            env: vec!["DISPLAY"],
            says: vec![("xclip", "TARGETS", b"image/png\n".to_vec()), ("xclip", "image/png", PNG.to_vec())],
            ..Fake::default()
        };
        have(&copied, System::Other);
        let eva = Arc::new(FakeEva::new(false));
        let steps = vec![
            ("Write to Eva", vec![Event::Paste(format!("'{}'", door.display()))]),
            ("[Picture 1 front door.png]", vec![ctrl('v')]),
            ("[Picture 2]", vec![Event::Paste(sound.display().to_string())]),
            // Refused in the words of the web page, and the path stays in the line.
            ("something else.", vec![ctrl('u')]),
            ("Write to Eva", line("Which door?")),
            ("there.", vec![ctrl('d')]),
        ];
        let (_, seen) = chat(&eva, &Start::default(), None, steps);
        assert!(seen.contains("› [Picture 1 front door.png] [Picture 2] Which door?"), "{seen}");
        let place = "/api/dots/eva/chat/files?thread_id=33334444-cccc&name=";
        assert_eq!(eva.uploads(), [(format!("{place}front%20door.png"), PNG.to_vec()), (format!("{place}picture.png"), PNG.to_vec())]);
        let sent = eva.sent();
        assert_eq!((&sent[0].2["message"], &sent[0].2["files"]), (&json!("Which door?"), &json!(["f_1", "f_2"])));
        assert_eq!(eva.made()[0]["title"], "Which door?");
    }

    #[test]
    fn a_refused_file_leaves_the_message_in_the_line_and_nothing_with_eva() {
        let dir = tempfile::tempdir().unwrap();
        let (good, bad) = (file(&dir, "a.txt", b"one"), file(&dir, "bad.pdf", b"%PDF-1.4"));
        let eva = Arc::new(FakeEva::new(false));
        let steps = vec![
            ("Write to Eva", line(&format!("/file {}", good.display()))),
            ("[Text 1 a.txt]", line(&format!("/file {}", bad.display()))),
            ("[PDF 1 bad.pdf]", line("Read them")),
            ("damaged or locked", [vec![ctrl('u')], line("/file")].concat()),
            ("Which file should", vec![press(KeyCode::Down), press(KeyCode::Enter)]),
            ("does not go along", line("Read it")),
            ("there.", vec![ctrl('d')]),
        ];
        let (_, seen) = chat(&eva, &Start::default(), None, steps);
        assert_eq!(eva.deleted(), ["/api/dots/eva/chat/files/f_1"], "{seen}");
        let sent = eva.sent();
        assert_eq!(sent.len(), 1, "{seen}");
        assert_eq!((&sent[0].2["message"], &sent[0].2["files"]), (&json!("Read it"), &json!(["f_2"])));
        assert!(seen.contains("[Text 1 a.txt] Read it"), "{seen}");
    }

    #[test]
    fn a_chat_is_named_with_an_at_sign_and_sent_as_a_link() {
        let eva = Arc::new(FakeEva::new(false));
        let mut typed = line("Like @hel");
        typed.pop();
        let steps = vec![
            ("Write to Eva", typed),
            ("Chat with Scout", vec![press(KeyCode::Tab)]),
            ("@Say hello", vec![press(KeyCode::Enter)]),
            ("there.", vec![ctrl('d')]),
        ];
        let (_, seen) = chat(&eva, &Start::default(), None, steps);
        assert!(seen.contains("› Like @Say hello"), "{seen}");
        assert_eq!(eva.sent()[0].2["message"], "Like [Say hello](#/chat/scout/11112222-bbbb)");
    }

    #[test]
    fn the_last_answer_is_copied_as_the_model_wrote_it() {
        let fake = Fake { takes: vec!["pbcopy"], ..Fake::default() };
        have(&fake, System::Mac);
        let eva = Arc::new(FakeEva::new(false));
        let steps = vec![("I wrote", line("/copy")), ("Copied the last answer.", line("/copy code")), ("no code block", vec![ctrl('d')])];
        chat(&eva, &thread("11112222-aaaa"), None, steps);
        assert_eq!(*fake.written.lock().unwrap(), [("pbcopy".to_string(), "I wrote **shop.txt**.".to_string())]);
        // Over ssh the terminal in front of the person copies it.
        have(&Fake { env: vec!["SSH_TTY"], ..fake }, System::Mac);
        let folder = std::env::temp_dir().join(format!("eva-copy-{}", std::process::id()));
        let (mut screen, paper) = Reader::sit((60, 24), vec![("I wrote", line("/copy")), ("your terminal", vec![ctrl('d')])]);
        let api = Arc::clone(&eva) as Arc<dyn ChatApi>;
        enter(&mut screen, &History::for_folder(&folder, "demo"), api, &thread("11112222-aaaa"), None, true).unwrap().unwrap();
        let _ = std::fs::remove_dir_all(folder);
        assert!(paper.text().contains("\x1b]52;c;SSB3cm90ZSAqKnNob3AudHh0Kiou\x07"));
    }

    #[test]
    fn an_id_is_found_before_a_name_that_looks_like_it() {
        let named = |id: &str, name: &str| {
            let mut agent = Agent::default();
            (agent.id, agent.name, agent.enabled) = (id.into(), name.into(), true);
            agent
        };
        let list = [named("agent-2", "Scout"), named("scout", "Reader")];
        assert_eq!(find_agent(&list, "scout").unwrap().name, "Reader");
        assert_eq!(find_agent(&list, "Scout").unwrap().id, "agent-2");
    }

    /// Wraps FakeEva to simulate messages arriving later, chat_changed refusals, delete/restore, and slow streams.
    struct LiveEva {
        inner: FakeEva,
        extra: Mutex<Vec<serde_json::Value>>,
        stream_refusals: Mutex<usize>,
        http_refusals: Mutex<usize>,
        slow_stream: Mutex<bool>,
        release: Arc<std::sync::atomic::AtomicBool>,
        stopped: Mutex<bool>,
        thread_ops: Mutex<Vec<(String, String)>>,
    }

    impl LiveEva {
        fn new() -> Self {
            let inner = FakeEva::new(false);
            inner.asked_with(json!({ "route_engine": "harness" }));
            Self {
                inner,
                extra: Mutex::default(),
                stream_refusals: Mutex::default(),
                http_refusals: Mutex::default(),
                slow_stream: Mutex::default(),
                release: Arc::default(),
                stopped: Mutex::default(),
                thread_ops: Mutex::default(),
            }
        }
    }

    impl ChatApi for LiveEva {
        fn base_url(&self) -> String {
            self.inner.base_url()
        }
        fn send(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&serde_json::Value>) -> Result<(u16, serde_json::Value), Refusal> {
            if path.ends_with("/stop") {
                *self.stopped.lock().unwrap() = true;
                return Ok((200, json!({ "ok": true })));
            }
            if method == "DELETE" && path.contains("/threads/") {
                self.thread_ops.lock().unwrap().push((method.into(), path.into()));
                return Ok((200, json!({ "ok": true, "undo_seconds": 60 })));
            }
            if method == "POST" && path.ends_with("/restore") {
                self.thread_ops.lock().unwrap().push((method.into(), path.into()));
                return Ok((200, json!({ "ok": true })));
            }
            let (status, mut value) = self.inner.send(method, path, headers, body)?;
            if method == "GET" && path.starts_with("/api/dots/eva/messages") {
                if let Some(list) = value.get_mut("messages").and_then(serde_json::Value::as_array_mut) {
                    list.extend(self.extra.lock().unwrap().iter().cloned());
                }
            }
            Ok((status, value))
        }
        fn stream(&self, path: &str, headers: &[(&str, &str)], body: &serde_json::Value) -> Result<super::super::api::Stream, Refusal> {
            {
                let mut left = self.http_refusals.lock().unwrap();
                if *left > 0 {
                    *left -= 1;
                    return Err(Refusal {
                        status: 409,
                        code: "chat_changed".into(),
                        message: "The conversation changed. Review the latest messages before sending again.".into(),
                    });
                }
            }
            {
                let mut left = self.stream_refusals.lock().unwrap();
                if *left > 0 {
                    *left -= 1;
                    self.inner.refuse_next();
                }
            }
            if *self.slow_stream.lock().unwrap() {
                struct WaitingStream(bool, Arc<std::sync::atomic::AtomicBool>);
                impl std::io::Read for WaitingStream {
                    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                        if !self.0 {
                            self.0 = true;
                            let bytes = b"event: status\ndata: {\"text\":\"Thinking\"}\n\n";
                            let n = bytes.len().min(out.len());
                            out[..n].copy_from_slice(&bytes[..n]);
                            return Ok(n);
                        }
                        while !self.1.load(std::sync::atomic::Ordering::Relaxed) {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Ok(0)
                    }
                }
                return Ok(Box::new(WaitingStream(false, Arc::clone(&self.release))));
            }
            self.inner.stream(path, headers, body)
        }
    }

    #[test]
    fn new_messages_appear_while_idle_and_chat_changed_fetches_and_retries_once() {
        let eva = Arc::new(LiveEva::new());
        let (mut side, _) = EvaSide::start(Arc::clone(&eva) as Arc<dyn ChatApi>, &thread("11112222-aaaa"), true).unwrap();
        side.news_every = Duration::from_millis(1);
        let (mut screen, paper) = Reader::sit((80, 24), vec![]);
        // Nothing new yet: nothing is printed.
        thread::sleep(Duration::from_millis(5));
        let before = paper.text().len();
        side.check_news(&mut screen).unwrap();
        assert_eq!(paper.text().len(), before, "nothing drawn when no new messages arrived");
        // Another computer appends a message: idle check fetches and prints it.
        eva.extra.lock().unwrap().push(json!({ "id": 3, "sender": "assistant", "content": "Finished on gpu-box." }));
        thread::sleep(Duration::from_millis(5));
        side.check_news(&mut screen).unwrap();
        let seen = show(paper.text().as_bytes(), 80).join("\n");
        assert!(seen.contains("Finished on gpu-box."), "{seen}");

        // On send refused with chat_changed (SSE error), fetches new message and retries once by itself.
        eva.extra.lock().unwrap().push(json!({ "id": 4, "sender": "assistant", "content": "Background job done." }));
        *eva.stream_refusals.lock().unwrap() = 1;
        let mut waiting = VecDeque::new();
        assert!(side.turn(&mut screen, &Message::from("What next?"), &mut waiting).unwrap());
        let seen = show(paper.text().as_bytes(), 80).join("\n");
        assert!(seen.contains("Background job done.") && seen.contains("Hello there."), "{seen}");
        assert!(!seen.contains("The conversation changed"), "{seen}");
        assert_eq!(eva.inner.sent().len(), 2, "sent once, refused, fetched, retried once");
        assert!(eva.inner.sent()[1].1.contains(&("X-Eva-Latest-Message-Id".into(), "4".into())));

        // If the retry is also refused (HTTP 409 twice), it stops after one retry and keeps the draft.
        *eva.http_refusals.lock().unwrap() = 2;
        assert!(side.turn(&mut screen, &Message::from("Try again"), &mut waiting).unwrap());
        let seen = show(paper.text().as_bytes(), 80).join("\n");
        assert!(seen.contains("The conversation changed"), "{seen}");
        assert_eq!(screen.editor().text(), "Try again");
    }

    #[test]
    fn background_and_ctrl_b_leave_immediately_while_eva_answers_in_chat() {
        for (name, input) in [("/background", line("/background")), ("Ctrl+B", vec![ctrl('b')])] {
            let eva = Arc::new(LiveEva::new());
            *eva.slow_stream.lock().unwrap() = true;
            let (mut side, _) = EvaSide::start(Arc::clone(&eva) as Arc<dyn ChatApi>, &thread("11112222-aaaa"), true).unwrap();
            let (mut screen, paper) = Reader::sit((80, 24), vec![("Thinking", input)]);
            let commands = crate::chat::commands::commands_for(Surface::Chat);
            screen.editor().offer(&commands);
            let mut waiting = VecDeque::new();
            let stay = side.turn(&mut screen, &Message::from("Long task"), &mut waiting).unwrap();
            eva.release.store(true, std::sync::atomic::Ordering::Relaxed);
            let seen = show(paper.text().as_bytes(), 80).join("\n");
            assert!(!stay, "{name} should leave immediately: {seen}");
            assert!(waiting.is_empty(), "{name} must not queue as a waiting message: {waiting:?}");
            assert!(!*eva.stopped.lock().unwrap(), "{name} must let Eva work on");
            assert!(seen.contains("Eva works on."), "{name}: {seen}");
        }
    }

    #[test]
    fn delete_acts_at_once_without_cards_and_delete_undo_restores_the_chat() {
        let eva = Arc::new(LiveEva::new());
        let (mut side, _) = EvaSide::start(Arc::clone(&eva) as Arc<dyn ChatApi>, &thread("11112222-aaaa"), true).unwrap();
        let (mut screen, paper) = Reader::sit((80, 24), vec![]);
        // No keys are scripted: /delete must not ask [y] [n] or show a second card.
        side.act(&mut screen, "delete", "").unwrap();
        let seen = show(paper.text().as_bytes(), 80).join("\n");
        assert!(seen.contains("Deleted. /delete undo brings it back within 60 seconds."), "{seen}");
        assert!(!seen.contains("[y]") && !seen.contains("[b]"), "no confirmation or undo card: {seen}");
        assert_eq!(side.talk.thread, None, "deleted chat is closed");

        // /delete undo restores and reopens the deleted chat.
        side.act(&mut screen, "delete", "undo").unwrap();
        let seen = show(paper.text().as_bytes(), 80).join("\n");
        assert!(seen.contains("The chat is back."), "{seen}");
        assert_eq!(side.talk.thread.as_deref(), Some("11112222-aaaa"));
        assert_eq!(
            *eva.thread_ops.lock().unwrap(),
            [
                ("DELETE".to_string(), "/api/dots/eva/threads/11112222-aaaa".to_string()),
                ("POST".to_string(), "/api/dots/eva/threads/11112222-aaaa/restore".to_string()),
            ]
        );
    }

    /// The key of a service reaches all of its models. One that nobody took before is found by typing.
    #[test]
    fn a_model_that_only_the_key_reaches_is_set_up_when_somebody_takes_it() {
        let eva = Arc::new(FakeEva::new(false));
        let (mut side, _) = EvaSide::start(Arc::clone(&eva) as Arc<dyn ChatApi>, &Start::default(), true).unwrap();
        let (mut screen, paper) = Reader::sit((90, 24), vec![("type to find 1 more", vec![press(KeyCode::Esc)])]);
        side.act(&mut screen, "model", "").unwrap();
        assert!(!show(paper.text().as_bytes(), 90).join("\n").contains("Fresh 9B"), "a list of hundreds is not shown at once");
        side.act(&mut screen, "model", "fresh").unwrap();
        assert_eq!(side.talk.route.model, "lane:fresh", "{}", paper.text());
        // A mark behind the words opens the list, also when only one model has them.
        let (mut screen, paper) = Reader::sit((90, 24), vec![("Fresh 9B", vec![press(KeyCode::Esc)])]);
        side.act(&mut screen, "model", "fresh *").unwrap();
        assert!(paper.text().contains("Demo service"), "{}", paper.text());
        // It can be named at the start too.
        let named = Start { model: Some("fresh".into()), ..Start::default() };
        let (side, _) = EvaSide::start(Arc::clone(&eva) as Arc<dyn ChatApi>, &named, true).unwrap();
        assert_eq!(side.talk.route.model, "lane:fresh");
    }

    #[test]
    fn choosing_the_model_already_in_use_in_evas_order_does_not_ask_for_handover() {
        struct OrderedEva(FakeEva);
        impl ChatApi for OrderedEva {
            fn base_url(&self) -> String { self.0.base_url() }
            fn send(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&serde_json::Value>) -> Result<(u16, serde_json::Value), Refusal> {
                if method == "GET" && path == "/api/local/model-connections" {
                    return Ok((200, json!({
                        "active_summary": { "chat": { "engine": "harness", "preset": "lane:one" } },
                        "catalog": [
                            { "kind": "lane", "selector": "lane:one", "engine": "harness", "model_label": "Demo One", "ready": true, "can_use_in_chat": true },
                            { "kind": "omp_model", "selector": "vertex/demo-one", "engine": "omp", "model_label": "Demo One", "ready": true, "can_use_in_chat": true },
                            { "kind": "lane", "selector": "lane:two", "engine": "harness", "model_label": "Demo Two", "ready": true, "can_use_in_chat": true },
                        ]
                    })));
                }
                self.0.send(method, path, headers, body)
            }
            fn stream(&self, path: &str, headers: &[(&str, &str)], body: &serde_json::Value) -> Result<super::super::api::Stream, Refusal> {
                self.0.stream(path, headers, body)
            }
        }
        let inner = FakeEva::new(false);
        inner.asked_with(json!({ "route_engine": "harness" }));
        let eva = Arc::new(OrderedEva(inner));
        let (mut side, _) = EvaSide::start(Arc::clone(&eva) as Arc<dyn ChatApi>, &Start::default(), true).unwrap();
        let (mut screen, paper) = Reader::sit((80, 24), vec![]);
        let mut waiting = VecDeque::new();
        // First message goes through Eva's order (which runs lane:one).
        side.turn(&mut screen, &Message::from("Say HI."), &mut waiting).unwrap();
        // Choosing the same model by partial name must work and must not prompt for handover on the next message.
        side.act(&mut screen, "model", "one").unwrap();
        side.turn(&mut screen, &Message::from("Say BYE."), &mut waiting).unwrap();
        let seen = show(paper.text().as_bytes(), 80).join("\n");
        assert!(seen.contains("Now using Demo One."), "{seen}");
        assert!(!seen.contains("Go on?"), "should not ask for handover on the same model:\n{seen}");
        let sent = eva.0.sent();
        assert_eq!(sent.len(), 2, "{seen}");
        assert_eq!(sent[1].2["chat_model"], "lane:one");
        assert_eq!(sent[1].2["route"]["confirm_history"], json!(true), "wire pin satisfies daemon route guard");
        // Switching to a genuinely different model still asks for handover.
        side.act(&mut screen, "model", "two").unwrap();
        assert!(side.talk.hands_over(), "switching to a different model still prompts");
        // Another model with the key that answered goes to the same place, a service account does not.
        side.talk.last = Some(Route { engine: "harness".into(), model: "lane:gemini".into(), ..Route::default() });
        side.talk.route.model = "lane:gemini/gemini-4-carbon:high".into();
        assert!(!side.talk.hands_over(), "one key asks nobody");
        side.talk.route.model = "lane:google-cloud/gemini-4-carbon".into();
        assert!(side.talk.hands_over());
    }

    #[test]
    fn rename_in_daemon_chat_updates_status_and_export() {
        let dir = tempfile::tempdir().unwrap();
        let eva = Arc::new(FakeEva::new(false));
        let start = Start { thread: Some("11112222-aaaa".into()), folder: Some(dir.path().to_path_buf()), ..Start::default() };
        let steps = vec![
            ("I wrote", line("/rename Renamed Title Check")),
            ("Renamed Title Check now.", line("/status")),
            ("Web app", line("/export")),
            ("Written to", vec![ctrl('d')]),
        ];
        let (_, seen) = chat(&eva, &start, None, steps);
        let after_status = seen.rsplit_once("› /status").map_or("", |(_, after)| after);
        assert!(after_status.contains("Renamed Title Check (11112222-aaaa)"), "status kept old title:\n{seen}");
        let exported = dir.path().join("renamed-title-check.md");
        assert!(exported.is_file(), "expected renamed export file in {:?}:\n{seen}", std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name()).collect::<Vec<_>>());
        let content = std::fs::read_to_string(&exported).unwrap();
        assert!(content.starts_with("# Renamed Title Check\n"), "{content}");
    }

    #[test]
    fn resuming_an_old_chat_without_a_kept_mode_starts_in_the_usual_mode() {
        struct ModeEva(FakeEva);
        impl ChatApi for ModeEva {
            fn base_url(&self) -> String { self.0.base_url() }
            fn send(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&serde_json::Value>) -> Result<(u16, serde_json::Value), Refusal> {
                if method == "POST" && path == "/api/chat-mode" {
                    return Ok((403, json!({"error":"Mode unchanged."})));
                }
                if method == "GET" && path.starts_with("/api/dots/eva/threads") {
                    return Ok((200, json!({ "threads": [
                        { "id": "11112222-aaaa", "title": "Old without mode", "project_id": "p_1", "updated_at": "2026-12-20T10:00:00Z" },
                        { "id": "11112222-dddd", "title": "Old with edits", "project_id": "p_1", "asks": "edits", "updated_at": "2026-12-19T10:00:00Z" },
                    ] })));
                }
                self.0.send(method, path, headers, body)
            }
            fn stream(&self, path: &str, headers: &[(&str, &str)], body: &serde_json::Value) -> Result<super::super::api::Stream, Refusal> {
                self.0.stream(path, headers, body)
            }
        }
        let eva = Arc::new(ModeEva(FakeEva::new(false)));
        let start = Start { folder: Some("/home/user/demo-repo".into()), ..Start::default() };
        let (mut side, _) = EvaSide::start(Arc::clone(&eva) as Arc<dyn ChatApi>, &start, true).unwrap();
        let (mut screen, _) = Reader::sit((80, 24), vec![]);
        side.talk.choose_mode(Mode::Strict);
        // /new carries the chosen mode on to the new chat.
        side.act(&mut screen, "new", "").unwrap();
        assert_eq!(side.talk.mode(), Mode::Strict);
        // Opening an old chat without a kept mode starts in the usual mode and does not write A's mode for it.
        let agent = side.talk.agent.clone();
        side.talk.open(agent.clone(), "11112222-aaaa").unwrap();
        assert_eq!(side.talk.mode(), Mode::Smart);
        side.talk.send(&"Hello".into(), true).unwrap().reply.join().unwrap();
        assert!(eva.0.sent()[0].1.contains(&("X-Eva-Project-Access".into(), "usual".into())), "{:?}", eva.0.sent()[0].1);
        // An old chat with a kept mode comes back with it, and another without one returns to the usual mode.
        side.talk.open(agent.clone(), "11112222-dddd").unwrap();
        assert_eq!(side.talk.mode(), Mode::Edits);
        // A refusal from the running Eva leaves the current mode in place.
        let spot = <EvaSide as Side<Reader, eva_tui::testing::Paper>>::spot(&side);
        super::super::commands::shared::mode(&mut screen, &spot, "ask").unwrap();
        assert_eq!(side.talk.mode(), Mode::Edits);
        side.talk.open(agent, "11112222-aaaa").unwrap();
        assert_eq!(side.talk.mode(), Mode::Smart);
    }
}
