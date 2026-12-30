//! A conversation with Eva in one folder. This program does the work itself, so nothing else has
//! to run. The screen is there first; the model, the folder and the chat come when they are found.

use super::behind::{self, Behind, Engine, Tell, Wanted, Which};
use super::head::Head;
use super::helpers::{self, FolderHelpers};
use super::last::{self, Last};
use super::models::{self, Chosen};
use super::chats as list;
use super::start::Seed;
use crate::asking_off::{starter_is_known, FullFor, LocalAsking};
#[cfg(feature = "full")]
use crate::chat::commands::eva::Of;
use crate::chat::commands::eva::Beside;
use crate::chat::commands::shared::{Asks, Modes, Skill, Spot, Then};
use crate::chat::commands::Surface;
use crate::chat::details::Details;
use crate::chat::facts::Facts;
use crate::chat::helper::{ChatHelper, Here, To};
use crate::chat::local::{translate, trouble, with_files, Before, InTurn};
use crate::chat::place::Place;
use crate::chat::helpers_window::helpers_window;
use crate::chat::steps_window::steps_window;
use crate::chat::turn::{show_lines, watch, TurnEvent};
use crate::chat::working::Answering;
use crate::chat::{short_folder, since, Side};
use crate::harness_cmd::{Connection, HarnessCommonArgs, Listens, SavedChat, WHO};
use crate::terminal::{self, Wishes};
use eva_approvals::Mode;
use eva_agent::chats::{self, Refused};
use eva_agent::folder::{kind, Kind};
use eva_harness::{Held, Message as Said, Session, StopReason};
use eva_tui::{Action, Doing, Item, Keys, Message, Motion, Paint, Picker, Press, Screen, Work};
use eva_turns::gauges::Tokens;
use eva_turns::{sent_files, Gauges, LiveMeter};
use std::collections::VecDeque;
use std::io::{self, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

mod commands;
mod goal_state;
mod handoff;

/// How often the screen looks whether something was found.
const LOOK: Duration = Duration::from_millis(40);

mod acts;
use acts::{Goal, PendingGoal, TurnOrigin};

pub(crate) struct FolderSide {
    data: PathBuf,
    pub(super) root: PathBuf,
    args: HarnessCommonArgs,
    wishes: Wishes,
    last: Last,

    chosen: Option<Chosen>,
    /// Whether it is known which model is wanted.
    decided: bool,
    /// The model answers. Not before it was reached.
    connection: Option<Box<Connection>>,
    /// A vendor coding program answering directly in this folder chat.
    program: Option<(eva_programs::Agent, PathBuf)>,
    /// How much it holds, in words.
    window: String,
    /// The resolved window of the reached model.
    window_size: Option<eva_turns::Window>,
    /// Counts the tries, so that a late answer of an earlier one changes nothing.
    tries: u64,
    reaching: bool,
    /// Why the chosen model cannot be used.
    dead: Option<String>,
    /// Recorded lane/host/account binding of a resumed chat so a removed, disabled, or retyped lane
    /// never silently sends chat data, metadata, or auto-titles to another destination on resume.
    saved_binding: Option<crate::harness_cmd::SavedLaneBinding>,

    engine: Option<Result<Box<Engine>, String>>,
    saved: SavedChat,
    /// A chat that goes on is being opened.
    opening: bool,
    which: Which,

    head: Option<Head>,
    /// Print the full-access notice once the head is closed, so `--yolo` never prints the head twice.
    full_access_note: bool,
    /// What stands below the head about the model.
    model_note: Option<String>,
    /// Avoid re-offering `GOOGLE_APPLICATION_CREDENTIALS` after the user already answered once.
    offered_env_sa: bool,
    /// Offer `GOOGLE_APPLICATION_CREDENTIALS` once at the door after a recorded Google sign-in expiration.
    offer_env_sa_at_door: bool,
    #[cfg(feature = "full")]
    /// The person wants to see the overview next.
    pub(super) home: bool,
    /// The person goes on in this folder.
    pub(super) next: Option<PathBuf>,
    /// The newest chat was looked for.
    looked: bool,
    /// Models that were found on a computer without any.
    offered: bool,
    /// A message waits for what it needs.
    sending: bool,
    /// A queued message was paused so the person can read a destination-switch warning first.
    handoff_pause: bool,
    /// The model was changed on an existing chat; warn once if it no longer fits.
    switched: bool,
    /// A model choice was saved on the open chat; refine its header once the server answers.
    record_on_reach: bool,
    /// The person chose a model while the chat was still opening: `eva -c -m NAME`.
    chosen_first: bool,
    /// Messages submitted while `/compact` ran, handed to the conversation loop next.
    queued: VecDeque<Message>,

    pub(super) asking: Arc<LocalAsking>,
    helpers: Arc<FolderHelpers>,
    one_question: Arc<Mutex<()>>,
    send: Sender<TurnEvent>,
    events: Receiver<TurnEvent>,
    tell: Tell,
    waiting_for_news: bool,
    behind: Receiver<Behind>,
    cancel: eva_harness::Cancel,
    meter: LiveMeter,
    /// What of that is written down already.
    counted: Tokens,
    /// Spend already written to the ledger/disk so cost-only turns are also persisted.
    counted_spend: eva_turns::gauges::Spend,
    /// Vendor program whose one-line permission note has already been shown in this chat.
    noted_program: Option<eva_programs::Agent>,
    /// Actual model ID reported by the last vendor program turn (for ledger recording).
    last_program_model: Option<String>,
    /// Eva works on until this is reached.
    goal: Option<Goal>,
    /// Next goal turn waiting for the loop when no owner message has priority.
    pending_goal: Option<PendingGoal>,
    /// Monotonic token invalidating stale pending goal steps across stops, pauses, and switches.
    goal_generation: u64,
    goal_storage: goal_state::Storage,
    naming: super::chat_name::Naming,
    facts: Facts,
    /// Something was said, so there is something to go on with.
    pub(super) said: bool,
    /// Moved into the background via Ctrl+B or `/background`.
    pub(super) backgrounded: bool,
    /// Last conversation put away from `/resume`, so `/undo` can bring it back.
    pub(super) last_archived: Option<super::resume_list::ArchivedUndo>,
    /// The question about programs that the folder brings came once.
    trust_asked: bool,
    /// Eva has opened here, so it was the time for that question.
    at_the_door: bool,
}

impl FolderSide {
    /// Nothing here looks at the folder or waits for anybody.
    pub(super) fn new(seed: Seed, args: HarnessCommonArgs, which: Which) -> Self {
        let (send, events) = channel();
        let (tell, behind) = channel();
        let asking = behind::asking(&seed.data, &send, &args);
        // What was typed for this start counts more than what always holds.
        if seed.full_access && !args.yolo && args.ask.is_none() && args.allow.is_none() {
            asking.begin_with_full_access();
        }
        let asked = Chosen::of_args(&args);
        let chosen = match (&which, asked) {
            (_, Some(asked)) if !asked.model.is_empty() || !asked.server.is_empty() => Some(asked),
            (Which::New, None) => seed.last.here(&seed.folder).cloned(),
            _ => None,
        };
        let place = Place { path: seed.folder.clone(), folder: seed.folder.file_name().map(|name| eva_tui::clean(&name.to_string_lossy())).unwrap_or_default(), branch: String::new() };
        Self {
            meter: counting(&send),
            counted: Tokens::default(),
            counted_spend: eva_turns::gauges::Spend::default(),
            noted_program: None,
            last_program_model: None,
            goal: None,
            pending_goal: None,
            goal_generation: 0,
            goal_storage: goal_state::Storage::Ready,
            naming: super::chat_name::Naming::default(),
            saved: SavedChat::new(&seed.folder),
            head: Some(Head { first: seed.last.is_new() && seed.wishes.on("art"), ..Head::default() }),
            full_access_note: false,
            model_note: None,
            offered_env_sa: false,
            offer_env_sa_at_door: false,
            facts: Facts { place, ..Facts::default() },
            opening: which != Which::New,
            data: seed.data,
            root: seed.folder,
            wishes: seed.wishes,
            last: seed.last,
            args,
            chosen,
            decided: false,
            connection: None,
            program: None,
            window: String::new(),
            window_size: None,
            tries: 0,
            reaching: false,
            dead: None,
            saved_binding: None,
            engine: None,
            which,
            looked: false,
            offered: false,
            sending: false,
            handoff_pause: false,
            switched: false,
            record_on_reach: false,
            chosen_first: false,
            queued: VecDeque::new(),
            asking,
            helpers: FolderHelpers::new(Some(send.clone())),
            one_question: Arc::default(),
            send,
            events,
            tell: Arc::new(tell),
            waiting_for_news: true,
            behind,
            cancel: eva_harness::Cancel::new(),
            said: false,
            backgrounded: false,
            last_archived: None,
            trust_asked: false,
            at_the_door: false,
            #[cfg(feature = "full")]
            home: false,
            next: None,
        }
    }

    /// ID and title of the current saved chat for the end-of-chat summary lines.
    pub(super) fn exit_summary(&self) -> Option<(String, Option<String>)> {
        let session = self.saved.current()?;
        if !session.is_saved() {
            return None;
        }
        Some((session.id().to_string(), self.chat_title()))
    }

    /// Remove a newly created file when nothing was said in this conversation.
    pub(super) fn discard_if_empty(&mut self) {
        if self.saved.current().is_some_and(|s| s.messages().iter().all(|m| matches!(m, Said::System { .. }))) {
            self.saved.discard();
        }
    }

    /// Why this conversation cannot currently be handed off to `eva-d` without losing model,
    /// permissions, workspace restrictions, limits, or active loop state.
    #[cfg(feature = "full")]
    fn handoff_blocker(&self) -> Option<String> {
        if let Err(why) = crate::harness_cmd::check_background_runtime_args(&self.args) {
            return Some(why);
        }
        if self.args.allow.is_some() {
            return Some("`--allow` permissions cannot be preserved in the background.".into());
        }
        if self.asking.plans() {
            return Some("Planning mode (/plan) cannot be moved into the background.".into());
        }
        if self.asking.full_or_soon() {
            return Some("Full access (/yolo) cannot be moved into the background.".into());
        }
        if super::going_on::mode_to_trust_mode(self.asking.mode()).is_none() {
            return Some("Allow everything cannot be moved into the background; run /ask first.".into());
        }
        if self.asking.has_session_grants() {
            return Some("Temporary session permissions cannot be moved into the background.".into());
        }
        if !self.asking.opened().folders().is_empty() {
            return Some("Extra folders (--add-dir / /add-dir) cannot be moved into the background.".into());
        }
        if self.goal.is_some() {
            return Some("An active /goal loop cannot be moved into the background.".into());
        }
        if self.connection.as_ref().is_some_and(|c| !c.has_background_lane()) {
            return Some(
                "This model is not configured as an Eva lane, so it cannot continue in the background without switching models."
                    .into(),
            );
        }
        None
    }

    #[cfg(not(feature = "full"))]
    fn handoff_blocker(&self) -> Option<String> {
        Some("Background work needs the full Eva daemon.".into())
    }

    /// Start looking. The first drawing is on the screen already.
    pub(super) fn look(&mut self) {
        behind::starter(&self.tell);
        behind::place(&self.tell, &self.root);
        behind::going_on(&self.tell, &self.data, &self.root);
        self.look_for_tools();
        match self.which.clone() {
            Which::New => {
                behind::newest(&self.tell, &self.data, &self.root);
                self.decide();
            }
            Which::Last => behind::chat(&self.tell, &self.data, &self.root, None),
            Which::Named(id) => behind::chat(&self.tell, &self.data, &self.root, Some(id)),
            Which::Choose(_) => {}
        }
    }

    /// The rules, skills, programs and plugins of the folder.
    pub(super) fn look_for_tools(&self) {
        behind::engine(&self.tell, Wanted {
            args: self.args.clone(),
            folder: self.root.clone(),
            send: self.send.clone(),
            asking: Arc::clone(&self.asking),
            counts: self.meter.observer(),
        });
    }

    fn decide(&self) {
        behind::chosen(&self.tell, &self.data, &self.root, &self.last, &self.args);
    }

    /// Check the resumed chat's saved lane binding against the current configuration.
    fn saved_binding_error(&self) -> Option<String> {
        let binding = self.saved_binding.as_ref().filter(|b| b.is_bound())?;
        match crate::harness_cmd::load_resume_lanes(&self.data) {
            Ok((lanes, _)) => crate::harness_cmd::saved_lane_binding_error(binding, &lanes),
            Err(why) => Some(why),
        }
    }

    /// Reach the chosen model, on its own thread.
    fn reach(&mut self) {
        let Some(chosen) = &self.chosen else { return };
        self.tries += 1;
        (self.connection, self.program, self.window_size, self.dead, self.reaching) = (None, None, None, None, true);
        if let Some(why) = self.saved_binding_error() {
            self.reaching = false;
            self.dead = Some(why);
            return;
        }
        if chosen.is_program() {
            behind::program(&self.tell, self.tries, chosen.clone());
        } else {
            behind::model(&self.tell, self.tries, chosen.args(&self.args), self.listens());
        }
    }

    fn model_ready(&self) -> bool {
        self.connection.is_some() || self.program.is_some()
    }

    /// From now on this model answers.
    fn take(&mut self, chosen: Chosen) {
        (self.chosen, self.decided) = (Some(chosen), true);
        self.reach();
    }

    /// Drop the launcher's derived flags when switching to a pinned model.
    fn leave_preset(&mut self) {
        if self.args.folder_preset.take().is_some() {
            self.args.preset = None;
            self.args.lane = None;
            self.args.model = None;
            // Do not reuse a connection with the previous worker, even for the same lane.
            self.tries += 1;
            self.reaching = false;
            self.connection = None;
        }
    }

    /// Remember the choice for new chats here, and save it in the open chat's record right away.
    pub(super) fn keep_choice(&mut self, chosen: &Chosen) {
        self.leave_preset();
        if self.saved_binding_error().is_some() {
            return;
        }
        self.last = last::keep(&self.data, |last| last.chose(&self.root, chosen, seconds()));
        if let Some((model, settings)) = chosen.session_header(&self.data) {
            let _ = self.saved.record_model(model, settings);
            self.record_on_reach = self.saved.current().is_some();
        }
    }

    fn listens(&self) -> Listens {
        let send = Mutex::new(self.send.clone());
        Listens::new(move |text| {
            let _ = send.lock().unwrap_or_else(|e| e.into_inner()).send(TurnEvent::Note(text.to_string()));
        })
        .counted(&self.meter)
    }

    /// Full access from the command line. The person is asked once on a computer.
    pub(super) fn full_access<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<()> {
        if self.asking.full() {
            return Ok(());
        }
        crate::chat::commands::person::known(screen)?;
        if crate::asking_off::started_by_eva() || !crate::full_access::Standing::here().understood {
            screen.drop_head();
        }
        if crate::full_access::confirm(screen)? {
            self.asking.choose_full_access(FullFor::Program);
            if self.head.is_some() {
                self.full_access_note = true;
            } else {
                screen.say(crate::full_access::ON, Paint::warn)?;
            }
        }
        self.show(screen);
        Ok(())
    }

    pub(super) fn stop_plugins(&self) {
        if let Some(bridge) = self.engine.as_ref().and_then(|engine| engine.as_ref().ok()).and_then(|engine| engine.plugins.as_ref()) {
            bridge.shutdown_all();
        }
    }

    fn level(&self) -> &str {
        match &self.connection {
            Some(connection) => match &connection.effort {
                Some(effort) => &effort.level,
                None => connection.thinking.and_then(|t| t.as_api_str()).unwrap_or(""),
            },
            None => self.chosen.as_ref().map_or("", |chosen| &chosen.effort),
        }
    }

    fn name(&self) -> String {
        self.chosen.as_ref().map(Chosen::words).unwrap_or_default()
    }

    fn shown_allowed(&self) -> crate::asking_off::Allowed {
        if self.engine.is_some() || self.asking.has_choice() {
            self.asking.shown().unwrap_or_default()
        } else {
            Default::default()
        }
    }

    /// Bring the head and the status line up to date.
    pub(super) fn show<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) {
        let effort = Some(self.level()).filter(|level| *level != "default").unwrap_or("").to_string();
        let name = self.name();
        let mut gauges = Gauges { model: None, effort: None, ..self.meter.now() };
        if !self.model_ready()
            && gauges.cost.is_some_and(|cost| matches!(cost.kind, eva_turns::gauges::CostKind::Free | eva_turns::gauges::CostKind::Plan))
        {
            gauges.cost = None;
            gauges.spend.free = false;
            gauges.spend.plan_used &= gauges.spend.plan_worth.is_some() || gauges.spend.plan_unknown;
        }
        // A command can arrive while the new connection is still being prepared.
        // Keep the conversation totals. The previous window and tariff no longer apply.
        if self.reaching && !self.model_ready() {
            gauges.context = None;
            gauges.place = None;
            gauges.cost_unknown = gauges.spend.paid_unknown
                || (gauges.cost.is_none() && self.chosen.as_ref().is_some_and(|c| c.cost.is_empty()));
        }
        let cost = match &gauges.cost {
            Some(cost) => crate::chat::facts::cost_words(*cost),
            None => self.chosen.as_ref().map(|chosen| chosen.cost.clone()).unwrap_or_default(),
        };
        let ready = self.model_ready();
        if let Some(head) = &mut self.head {
            head.model = [[name.as_str(), &effort].join(" ").trim().to_string(), cost].iter().filter(|part| !part.is_empty()).cloned().collect::<Vec<_>>().join(" · ");
            head.answers = ready;
            // Do not freeze a stale "No model yet" into the head before a model is chosen.
            head.open = !self.decided || self.chosen.is_none();
            head.place = self.facts.place.words();
            if screen.motion() != Motion::Words {
                let (now, signs) = (head.clone(), screen.paint().signs());
                screen.head(move |columns, height| now.rows(columns, height, signs));
            }
        }
        self.facts.allowed = self.shown_allowed();
        self.facts.model = match (&self.dead, self.chosen.is_some(), self.decided) {
            (Some(_), _, _) => format!("{name}{}", models::DEAD),
            (None, true, _) => name,
            (None, false, true) => models::NONE.into(),
            (None, false, false) => String::new(),
        };
        self.facts.effort = if self.dead.is_some() || self.chosen.is_none() { String::new() } else { effort };
        self.facts.gauges = gauges;
        if let Some(Ok(engine)) = &self.engine {
            self.facts.skills = Some(engine.harness.skills().len());
            self.facts.plugins = engine.plugins.as_ref().map(|bridge| bridge.count());
        }
        self.facts.goal = self.goal.as_ref().map(Goal::shown).unwrap_or_default();
        self.facts.window = self.window_size.map(|w| w.tokens);
        self.facts.show(screen, false);
    }

    fn about<K: Keys, W: Write>(&self, screen: &mut Screen<K, W>) -> io::Result<()> {
        let version = format!("Version {} · MIT License", env!("CARGO_PKG_VERSION"));
        let (model, place) = (self.name(), self.facts.place.words());
        if screen.motion() == Motion::Words {
            return screen.lines(&[format!("Eva. {version}"), model, place]);
        }
        let head = Head { model, place, first: true, answers: self.model_ready(), found: Some(version), ..Head::default() };
        head.print(screen)
    }

    /// Print the head, when everything in it is known or somebody wants to go on.
    fn close_head<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<()> {
        if let Some(head) = self.head.take() {
            head.print(screen)?;
        }
        if std::mem::take(&mut self.full_access_note) {
            screen.say(crate::full_access::ON, Paint::warn)?;
            screen.gap()?;
        }
        if let Some(note) = self.model_note.take() {
            screen.say(&note, Paint::warn)?;
            screen.gap()?;
        }
        Ok(())
    }

    /// Take in what the threads found.
    fn hear<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<()> {
        if let Some(looks) = terminal::heard(screen, &self.wishes) {
            if self.last.looks() != Some(looks) {
                self.last = last::keep(&self.data, |last| last.seen(looks));
            }
        }
        loop {
            // Check for producers *before* checking the queue. The final worker can send
            // and exit in between. A reply is then either here or due on the next tick.
            self.waiting_for_news = Arc::get_mut(&mut self.tell).is_none();
            let Ok(news) = self.behind.try_recv() else { break };
            self.found(screen, news)?;
        }
        if self.head.as_ref().is_some_and(|head| head.found.is_some()) && self.looked && self.decided && !self.reaching && !self.offers() {
            self.show(screen);
            self.close_head(screen)?;
        }
        Ok(())
    }

    /// Models are still being looked for, and nobody chose one.
    fn offers(&self) -> bool {
        self.chosen.is_none() && !self.offered
    }

    fn found<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, news: Behind) -> io::Result<()> {
        match news {
            Behind::Place(place) => self.facts.place = place,
            Behind::Engine(engine) => {
                match &engine {
                    Ok(engine) => {
                        self.saved.notes.extend(engine.note.clone());
                        if let Some(head) = &mut self.head {
                            head.found = Some(engine.found.clone());
                            head.news = match kind(&self.root) {
                                _ if self.asking.full_or_soon() || self.asking.chosen() == Mode::Smart => std::mem::take(&mut head.news),
                                Kind::Home => "Your home folder: Eva asks before each change.".into(),
                                Kind::Broad => "This folder holds far more than one project, so Eva asks before each change.".into(),
                                Kind::Project => std::mem::take(&mut head.news),
                            };
                        }
                    }
                    Err(why) => screen.say(why, Paint::bad)?,
                }
                self.engine = Some(engine);
                if self.saved.current().is_some() && self.meter.now().context.as_ref().is_none_or(|c| c.about) {
                    self.estimate_context();
                    self.show(screen);
                    self.warn_if_too_long(screen)?;
                }
            }
            Behind::Chosen(chosen, notice, offer_env_sa) => {
                // The person may have chosen meanwhile.
                if !self.decided {
                    let before = self.chosen.clone();
                    self.decided = true;
                    self.model_note = notice;
                    self.offer_env_sa_at_door = offer_env_sa;
                    if self.head.is_none() {
                        self.close_head(screen)?;
                    }
                    if let Some(chosen) = chosen {
                        let warning = self.handoff_warning(before.as_ref(), &chosen);
                        self.take(chosen);
                        if let Some(warning) = warning {
                            self.show(screen);
                            self.close_head(screen)?;
                            screen.say(&warning, Paint::warn)?;
                            if self.sending {
                                self.handoff_pause = true;
                            }
                        }
                    } else {
                        self.chosen = None;
                    }
                }
            }
            Behind::Model(number, reached) if number == self.tries => {
                self.reaching = false;
                match reached {
                    Ok((connection, (words, window), count)) => {
                        self.reached(&connection);
                        if std::mem::take(&mut self.record_on_reach) {
                            let _ = self.saved.record_connection(&connection);
                        }
                        count(&connection, &self.meter);
                        if self.saved.current().is_some() && self.meter.now().context.is_none() {
                            self.estimate_context();
                        }
                        (self.connection, self.window, self.window_size) = (Some(connection), words, Some(window));
                        self.show(screen);
                        self.warn_if_too_long(screen)?;
                    }
                    Err(why) => self.dead = Some(why),
                }
            }
            Behind::Program(number, reached) if number == self.tries => {
                self.reaching = false;
                match reached {
                    Ok((agent, bin)) => {
                        self.meter.program(agent.in_plan());
                        self.program = Some((agent, bin));
                        self.show(screen);
                    }
                    Err(why) => self.dead = Some(why),
                }
            }
            Behind::Starter => self.asking.settle(),
            Behind::Model(..) | Behind::Program(..) => {}
            Behind::Newest(chat) => {
                self.looked = true;
                if let (Some(chat), Some(head)) = (chat, &mut self.head) {
                    if head.news.is_empty() {
                        let ago = Some(since(chat.used_ms / 1000)).filter(|ago| !ago.is_empty()).map(|ago| format!(", {ago}")).unwrap_or_default();
                        head.news = format!("Last here: {}{ago} · eva -c goes on with it", eva_tui::clip(&list::title(&chat), 40));
                    }
                }
            }
            Behind::GoingOn(banners) => {
                if !banners.is_empty() {
                    if let Some(head) = &mut self.head {
                        head.banners = banners;
                    } else {
                        let signs = screen.paint().signs();
                        let cols = screen.columns();
                        for banner in &banners {
                            screen.say(&banner.line(signs, cols).plain(), Paint::dim)?;
                        }
                    }
                }
            }
            Behind::Chat(opened) => {
                self.opening = false;
                self.looked = true;
                match opened {
                    Ok(Some(chat)) => self.go_on(screen, *chat)?,
                    Ok(None) => {
                        self.show(screen);
                        self.close_head(screen)?;
                        screen.say("No chat in this folder yet. This is a new one.\n", Paint::dim)?;
                        self.decide();
                    }
                    Err((why, id)) => self.busy(screen, &why, &id)?,
                }
                self.chosen_first = false;
            }
            Behind::Found(models) => {
                self.offered = true;
                // With a message waiting, the list itself comes.
                if self.chosen.is_none() && !self.sending {
                    self.show(screen);
                    self.close_head(screen)?;
                    offer(screen, &models)?;
                }
            }
            Behind::ChatNamed { file, name } => {
                self.naming.finish(&file);
                self.keep_used();
                if let Some(name) = name.filter(|_| eva_harness::session_name(&file).is_none()) {
                    if let Ok(saved) = eva_harness::name_session(&file, &name) {
                        if self.saved.current().is_some_and(|session| session.path() == file) {
                            self.facts.title = saved;
                            self.show(screen);
                            screen.frame()?;
                        }
                    }
                }
            }
            Behind::PlanWarnings(lines) => {
                for line in lines {
                    screen.say(&line, Paint::dim)?;
                }
                self.show(screen);
            }
        }
        Ok(())
    }

    /// Fill the Ctrl+O steps list from the saved session, or clear it for a new chat.
    pub(super) fn load_steps(&mut self) {
        self.facts.forget_steps();
        let Some(session) = self.saved.current() else { return };
        let file = session.path().to_path_buf();
        self.facts.look_in(&file.to_string_lossy(), || Details::of_file(file.clone()));
        for event in session.events() {
            if let Some(TurnEvent::Step(step)) = translate(event) {
                if !step.open() && step.kind != eva_tui::panels::StepKind::Own {
                    self.facts.did(step);
                }
            }
        }
    }

    /// Estimate the open conversation's tokens and put them into the gauge with "~".
    pub(super) fn estimate_context(&self) {
        let Some(session) = self.saved.current() else { return };
        let has_talk = session.messages().iter().any(|message| !matches!(message, Said::System { .. }));
        if !has_talk {
            return;
        }
        let (view, specs) = match &self.engine {
            Some(Ok(engine)) => (engine.harness.model_view(session), engine.harness.active_tool_specs(session)),
            _ => (session.view(), Vec::new()),
        };
        let tokens = if view.is_empty() && specs.is_empty() {
            0
        } else {
            session.estimator().estimate_request(&view, &specs)
        };
        self.meter.shortened(tokens);
    }

    /// Warn in one row when switching to a smaller model means the conversation no longer fits.
    fn warn_if_too_long<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<()> {
        if !self.switched || self.connection.is_none() {
            return Ok(());
        }
        let Some(context) = self.meter.now().context else {
            if self.saved.current().is_none() {
                self.switched = false;
            }
            return Ok(());
        };
        self.switched = false;
        if context.used > context.room {
            let notice = format!(
                "This chat (~{} tokens) does not fit into {} ({}); Eva will shorten it.",
                eva_tui::count(context.used),
                self.name(),
                eva_tui::count(context.room),
            );
            screen.say(&notice, Paint::warn)?;
        }
        Ok(())
    }

    /// Write down what was used since the last time: beside the chat, and for the day.
    pub(super) fn keep_used(&mut self) {
        let used = self.meter.now();
        if used.tokens == self.counted && used.spend == self.counted_spend {
            return;
        }
        if let (Some(session), Ok(text)) = (self.saved.current(), serde_json::to_string(&used)) {
            let _ = eva_harness::keep_beside(session.path(), "used", &text);
        }
        let delta = used.tokens.since(&self.counted);
        let model = if let Some(m) = self.last_program_model.as_deref().filter(|_| self.program.is_some()) {
            m.to_string()
        } else {
            self.connection.as_ref().map_or_else(|| self.name(), |connection| connection.model.clone())
        };
        #[cfg(feature = "full")]
        if delta.read > 0 || delta.reused > 0 || delta.written > 0 {
            super::counted::add(&self.data, &model, &delta);
        }
        let (account, kind, dollars) = if let Some((agent, _)) = self.program {
            if agent.in_plan() {
                (agent.label(), "plan", used.turn_spend.plan_worth)
            } else {
                (agent.label(), "paid", used.turn_spend.paid)
            }
        } else if used.turn_spend.plan_used && !used.turn_spend.paid_used {
            let acct = self.chosen.as_ref().map(|c| c.account.as_str()).filter(|a| !a.is_empty()).unwrap_or("Plan");
            (acct, "plan", used.turn_spend.plan_worth)
        } else if used.turn_spend.paid_used && !used.turn_spend.plan_used {
            let acct = self.connection.as_ref().map(|c| c.place.as_str()).filter(|l| !l.is_empty()).unwrap_or("API key");
            (acct, "paid", used.turn_spend.paid)
        } else if used.turn_spend.free && !used.turn_spend.paid_used && !used.turn_spend.plan_used {
            ("This computer", "free", Some(0.0))
        } else {
            ("API key", "paid", used.turn_spend.paid)
        };
        if delta.read > 0 || delta.reused > 0 || delta.written > 0 || dollars.is_some() {
            super::counted::record_ledger(&self.data, account, &model, kind, delta.read, delta.reused, delta.written, dollars);
        }
        self.counted = used.tokens;
        self.counted_spend = used.spend;
    }

    /// Learn from a model that answers how it is called and what it costs.
    fn reached(&mut self, connection: &Connection) {
        let Some(chosen) = &mut self.chosen else { return };
        if chosen.lane.is_empty() && chosen.model.is_empty() {
            chosen.model.clone_from(&connection.model);
        }
        if chosen.name.is_empty() {
            chosen.name = models::short(&connection.model);
        }
        if chosen.cost.is_empty() && connection.is_own_server() {
            chosen.cost = "free".into();
        }
    }

    fn handoff_warning(&self, before: Option<&Chosen>, target: &Chosen) -> Option<String> {
        let session = self.saved.current()?;
        handoff::notice(&self.data, &self.root, session, before, target)
    }

    /// Go on with a chat that is open now, and with the model that answered in it.
    fn go_on<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, chat: (Session, Held)) -> io::Result<()> {
        self.leave_preset();
        let of_chat = Chosen::of_chat(&chat.0).map(|chosen| models::named(chosen, &self.data));
        let asked_args = Chosen::of_args(&self.args);
        let chosen_first = std::mem::take(&mut self.chosen_first);
        let asked_other = chosen_first || asked_args.is_some();
        self.saved_binding = if !chosen_first && asked_args.as_ref().is_none_or(|a| !a.has_place()) {
            Some(crate::harness_cmd::SavedLaneBinding::of_session(&chat.0))
                .filter(crate::harness_cmd::SavedLaneBinding::is_bound)
        } else {
            None
        };
        let reuse_ready = self.saved_binding_error().is_none()
            && self.model_ready()
            && self
                .connection
                .as_deref()
                .is_none_or(|c| self.saved_binding.as_ref().is_none_or(|b| b.matches_connection(c)));
        match (asked_args.as_ref(), of_chat.as_ref()) {
            // It is on its way already.
            _ if chosen_first => {}
            // `--model` without an explicit place keeps the chat's saved lane, server, key, account or plan.
            (Some(asked), Some(saved)) if !asked.has_place() => {
                let target = models::named(asked.on_saved(saved), &self.data);
                if !self.chosen.as_ref().is_some_and(|now| now.same(&target) && reuse_ready) {
                    self.take(target);
                }
            }
            // Another place was asked for, or the chat does not say which one it had.
            (Some(_), _) | (_, None) if !self.model_ready() => {
                self.decided = false;
                self.decide();
            }
            (None, Some(chosen)) if !self.chosen.as_ref().is_some_and(|now| now.same(chosen) && reuse_ready) => self.take(chosen.clone()),
            _ => {}
        }
        if self.dead.is_none() && self.decided && !self.offered_env_sa && models::google_signin_expired_unoffered(&self.data) {
            self.offer_env_sa_at_door = self.chosen.as_ref().is_some_and(|c| models::uses_personal_google_signin(&self.data, c));
        }
        self.show(screen);
        self.close_head(screen)?;
        let session = &chat.0;
        let count = commands::transcript(session).count();
        if let Some(glance) = eva_harness::glance(session.path()) {
            let ago = Some(since(glance.used_ms / 1000)).filter(|ago| !ago.is_empty()).map(|ago| format!(" · {ago}")).unwrap_or_default();
            let title = eva_tui::clip(&list::title(&glance), screen.columns().saturating_sub(40).max(16));
            screen.say(&format!("   {title}{ago}, {count} message{}\n", if count == 1 { "" } else { "s" }), Paint::dim)?;
        }
        show_recent(screen, session, count)?;
        if let Some(why) = cut_off(session) {
            screen.say(&format!("{why}\n"), Paint::warn)?;
        }
        let file = chat.0.path().to_path_buf();
        super::going_on::mark_looked_at(&self.data, chat.0.id());
        self.naming.reset();
        self.facts.title = eva_harness::session_name(&file).unwrap_or_default();
        self.reset_goal_runtime();
        self.saved.replace(Some(chat));
        self.record_on_reach = false;
        if let Some(chosen) = self.chosen.clone().filter(|_| chosen_first) {
            self.keep_choice(&chosen);
        }
        self.load_steps();
        self.helpers = FolderHelpers::new(Some(self.send.clone()));
        self.facts.crew = None;
        self.asking.forget();
        // What was typed for this start counts more than what the chat had.
        // A different explicit `--workspace` resets to the folder's usual mode and never inherits
        // permissions saved for the original folder.
        if self.args.ask.is_some() {
            // A /permissions choice in the previous chat belongs to that chat alone.
            self.asking.start_with(self.args.ask);
        } else if self.args.allow.is_none() {
            if self.saved.current().is_some_and(|session| crate::harness_cmd::session_matches_folder(session, &self.root)) {
                self.asking.come_back(&file);
            } else {
                self.asking.start_with(None);
            }
        }
        self.meter.start_over();
        if let Some(kept) = eva_harness::beside(&file, "used").and_then(|kept| serde_json::from_str(&kept).ok()) {
            self.meter.resume(kept);
        }
        let resumed = self.meter.now();
        self.counted = resumed.tokens;
        self.counted_spend = resumed.spend;
        self.noted_program = super::programs::KeptProgram::load(&file)
            .and_then(|k| eva_programs::Agent::parse(&k.program));
        self.last_program_model = None;
        if resumed.context.as_ref().is_none_or(|c| c.room == 0) {
            self.estimate_context();
        }
        if asked_other {
            self.switched = true;
        }
        if let Some(saved_goal) = self
            .saved
            .current()
            .and_then(|session| goal_state::load_for_session(session, &self.root, acts::ROUNDS))
        {
            let shown = eva_tui::clip(&eva_tui::clean(&saved_goal.text), 160);
            self.restore_paused_goal(saved_goal);
            screen.say(
                &format!("Saved goal (paused): {shown}. /goal go on continues, /goal off clears it."),
                Paint::dim,
            )?;
        }
        self.show(screen);
        self.warn_if_too_long(screen)?;
        if let Some(notice) = self.chosen.as_ref().or(asked_args.as_ref()).and_then(|target| self.handoff_warning(None, target)) {
            screen.say(&notice, Paint::warn)?;
            if self.sending {
                self.handoff_pause = true;
            }
        }
        self.said = true;
        Ok(())
    }

    /// Another program writes into this chat.
    fn busy<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, why: &Refused, id: &str) -> io::Result<()> {
        self.show(screen);
        self.close_head(screen)?;
        if !matches!(why, Refused::InUse(_)) {
            screen.say(&format!("{why}\n"), Paint::bad)?;
            return self.start_new();
        }
        let rows = vec![Item::new("Go on in a copy", ""), Item::new("Start a new conversation", "")];
        let title = if matches!(why, Refused::InUse(by) if by.by == "eva-d") { "Eva is at work on this chat." } else { "This chat is open in another terminal." };
        match screen.pick(title, Picker::new(rows, 0), true)?.made().as_deref() {
            Some([0]) => match chats::copy(&self.data, id, WHO) {
                Ok(chat) => self.go_on(screen, chat),
                Err(why) => {
                    screen.say(&format!("{why}\n"), Paint::bad)?;
                    self.start_new()
                }
            },
            Some([1]) => self.begin_new(screen),
            _ => self.start_new(),
        }
    }

    /// Start an empty conversation. The old one stays saved as it is.
    pub(super) fn begin_new<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<()> {
        self.naming.reset();
        self.facts.title.clear();
        self.saved.replace(None);
        self.saved_binding = None;
        self.record_on_reach = false;
        self.load_steps();
        self.helpers = FolderHelpers::new(Some(self.send.clone()));
        self.facts.crew = None;
        self.asking.forget();
        self.meter.start_over();
        self.counted = Tokens::default();
        self.counted_spend = eva_turns::gauges::Spend::default();
        self.noted_program = None;
        self.last_program_model = None;
        self.reset_goal_runtime();
        self.handoff_pause = false;
        self.switched = false;
        self.start_new()?;
        self.show(screen);
        screen.say("This is a new chat.", Paint::dim)
    }

    fn start_new(&mut self) -> io::Result<()> {
        if !self.decided {
            self.decide();
        }
        Ok(())
    }

    /// Wait until a message can be sent. Says whether it can. What the person types meanwhile
    /// waits too.
    fn get_ready<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, waiting: &mut VecDeque<Message>) -> io::Result<bool> {
        let since = Instant::now();
        // It did not answer before. Perhaps it does now.
        if self.dead.is_some() {
            self.reach();
        }
        loop {
            self.hear(screen)?;
            if let Some(Err(why)) = &self.engine {
                let why = why.clone();
                screen.work(None);
                screen.say(&why, Paint::bad)?;
                return Ok(false);
            }
            if let Some(why) = &self.dead {
                let name = self.name();
                let why = eva_tui::clip(why.lines().next().unwrap_or(""), 300);
                screen.work(None);
                let why = if why.contains(&name) { why } else { format!("{name} does not answer: {why}") };
                screen.say(&why, Paint::bad)?;
                screen.say("Nothing was sent. Ctrl+X takes another model, Enter tries again.\n", Paint::dim)?;
                self.show(screen);
                return Ok(false);
            }
            if self.decided && self.chosen.is_none() {
                screen.work(None);
                if !self.choose_model(screen, "Who should answer?", "")? {
                    return Ok(false);
                }
            }
            if std::mem::take(&mut self.handoff_pause) {
                screen.work(None);
                screen.say("Nothing was sent. Your message is back in the line.\n", Paint::dim)?;
                return Ok(false);
            }
            if self.model_ready() && self.engine.is_some() && !self.opening {
                return Ok(true);
            }
            let words = if self.opening {
                "Opening the chat".into()
            } else if !self.model_ready() {
                format!("Connecting to {}", Some(self.name()).filter(|name| !name.is_empty()).unwrap_or_else(|| "the model".into()))
            } else {
                "Looking at the folder".into()
            };
            screen.work(Some(Work { doing: Doing::Other(words), since, heard: Instant::now(), stop: "Esc" }));
            match screen.poll(LOOK, true)? {
                Some(Action::Escape | Action::Interrupt | Action::Leave) => {
                    screen.work(None);
                    return Ok(false);
                }
                Some(Action::Submit(message)) => waiting.push_back(crate::login::hide(message)),
                Some(Action::Press(Press::Models)) => {
                    screen.work(None);
                    self.choose_model(screen, TITLE, "")?;
                }
                Some(Action::Press(Press::Helpers)) => helpers_window(screen, &self.facts, "", &mut || true)?,
                Some(Action::Press(_)) => {}
                Some(Action::Steps) => steps_window(screen, &self.facts, &mut || true)?,
                None => {}
            }
        }
    }

    /// Let the person take a model from the list. Says whether one was taken.
    pub(super) fn choose_model<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, title: &str, find: &str) -> io::Result<bool> {
        self.choose_model_for(screen, title, find, self.sending)
    }

    pub(super) fn choose_model_for<K: Keys, W: Write>(
        &mut self,
        screen: &mut Screen<K, W>,
        title: &str,
        find: &str,
        answers_now: bool,
    ) -> io::Result<bool> {
        let before = self.chosen.clone();
        if self.chosen.as_ref().is_some_and(|chosen| models::is_left(&self.data, chosen)) {
            // Its account is signed out, so nothing goes there any more, also when the person takes no other.
            (self.chosen, self.connection, self.program, self.dead, self.saved_binding) = (None, None, None, None, None);
            self.show(screen);
        }
        let now = self.chosen.clone().map(|chosen| Chosen { effort: self.level().to_string(), ..chosen });
        let written_before = screen.written().0;
        let chosen = models::choose(screen, &self.data, now.as_ref(), title, find)?;
        if screen.written().0 > written_before {
            // Opening the list already flushed the live head to the scrollback.
            self.head = None;
        }
        let Some(chosen) = chosen else { return Ok(false) };
        if let Some(head) = &mut self.head {
            head.model.clear();
        }
        let changed = self.chosen.as_ref().is_some_and(|before| !before.same(&chosen));
        if changed && self.saved.current().is_some() {
            self.switched = true;
        }
        let handoff = self.handoff_warning(before.as_ref(), &chosen);
        let pause = answers_now && handoff.is_some();
        let effort = if chosen.effort.is_empty() { String::new() } else { format!(" {}", chosen.effort) };
        let words = if answers_now && !pause {
            format!("{}{effort} answers now.", chosen.words())
        } else {
            format!("{}{effort} answers from your next message.", chosen.words())
        };
        self.saved_binding = None;
        self.keep_choice(&chosen);
        self.chosen_first = self.opening;
        self.take(chosen);
        self.show(screen);
        self.close_head(screen)?;
        screen.say(&words, Paint::dim)?;
        if let Some(notice) = handoff {
            screen.say(&notice, Paint::warn)?;
            if pause {
                self.handoff_pause = true;
            }
        }
        Ok(true)
    }

    fn resume<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, find: &str) -> io::Result<()> {
        use super::resume_list::Conversations;
        let query = find.trim();
        let picked = if !query.is_empty() {
            #[cfg(feature = "full")]
            let all = list::load_all(&self.data, None);
            #[cfg(not(feature = "full"))]
            let all = list::merge(chats::all(&self.data));
            match chats::resolve(&all, list::Entry::id, list::Entry::title, query) {
                chats::Match::One(i) => super::resume_list::Chosen { entry: Some(all[i].clone()), last_archived: None },
                chats::Match::Many(hits) => {
                    let narrowed: Vec<_> = hits.into_iter().map(|i| all[i].clone()).collect();
                    super::resume_list::choose(screen, &self.data, &self.root, "", Conversations::Matches(narrowed))?
                }
                chats::Match::None => {
                    screen.say(&format!("No conversation matches \"{query}\"."), Paint::dim)?;
                    super::resume_list::choose(screen, &self.data, &self.root, "", Conversations::All(all))?
                }
            }
        } else {
            super::resume_list::choose(screen, &self.data, &self.root, "", Conversations::Load)?
        };
        if let Some(undo) = picked.last_archived {
            self.last_archived = Some(undo);
        }
        let Some(entry) = picked.entry else {
            self.opening = false;
            return self.start_new();
        };
        self.opening = false;
        super::going_on::mark_looked_at(&self.data, entry.id());
        match entry {
            list::Entry::Local(chat) => {
                if self.saved.current().is_some_and(|session| session.id() == chat.id) {
                    return screen.say("You are in this chat.", Paint::dim);
                }
                match chat.workspace.as_deref().map(str::trim).filter(|w| !w.is_empty()).map(|w| PathBuf::from(chats::clean_folder_str(w))) {
                    Some(other_folder) if !chats::same_folder(&other_folder, &self.root) => {
                        if !other_folder.is_dir() {
                            return screen.say(&crate::harness_cmd::missing_saved_folder_message(&other_folder), Paint::bad);
                        }
                        #[cfg(feature = "full")]
                        {
                            screen.say(&crate::harness_cmd::opening_in_line(&other_folder), Paint::dim)?;
                            let history = eva_tui::History::for_folder(&self.data.join("terminal"), &other_folder.to_string_lossy());
                            list::open_local(screen, &history, &chat.id, Some(other_folder))?;
                            self.show(screen);
                            return self.start_new();
                        }
                        #[cfg(not(feature = "full"))]
                        {
                            return screen.say(&format!("Open this chat with: eva chat --session {}", chat.id), Paint::dim);
                        }
                    }
                    Some(_) => {}
                    None => return screen.say(crate::harness_cmd::NO_SAVED_FOLDER_MESSAGE, Paint::bad),
                }
                match chats::open(&self.data, &chat.id, WHO) {
                    Ok(opened) => self.go_on(screen, opened),
                    Err(why) => self.busy(screen, &why, &chat.id),
                }
            }
            #[cfg(feature = "full")]
            list::Entry::Chat { agent, id, .. } => {
                let otherwise = format!("Open this chat with: eva chat --agent {agent} --thread {id}");
                let start = crate::chat::daemon::Start { agent: Some(agent), thread: Some(id), ..Default::default() };
                self.with_eva(screen, start, &otherwise)?;
                self.start_new()
            }
            #[cfg(feature = "full")]
            list::Entry::Work { work, .. } => {
                self.close_head(screen)?;
                let history = eva_tui::History::for_folder(&self.data.join("terminal"), &self.root.to_string_lossy());
                match crate::work_cmd::connect_work_api() {
                    Ok(api) => {
                        crate::work_cmd::attach::open(screen, &history, api, &work.id)?;
                        screen.say("Back in the conversation from before.", Paint::dim)?;
                    }
                    Err(_) => screen.say(&format!("Open this Work session with: eva work attach {}", work.id), Paint::dim)?,
                }
                self.show(screen);
                self.start_new()
            }
        }
    }

    /// Another account of the person that can go on when the plan of this one is used up.
    fn other_plan(&self) -> Option<String> {
        let now = self
            .chosen
            .as_ref()
            .map(|c| if !c.account.is_empty() { c.account.as_str() } else { c.lane.as_str() })
            .unwrap_or_default();
        super::accounts::other_plan(&self.data, now)
    }

    /// Refresh active plan limits (Codex, Claude Code, Antigravity) in the background, at most once a minute.
    fn refresh_plan_limits(&self) {
        let tell = self.tell.clone();
        crate::usage_cmd::refresh_active_plan(&self.data, self.connection.as_deref(), self.program.as_ref(), self.chosen.as_ref(), &self.meter, move |w| { let _ = tell.send(Behind::PlanWarnings(w)); });
    }

    /// A chat with the running Eva in this terminal, until the person leaves it.
    #[cfg(feature = "full")]
    pub(super) fn with_eva<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, start: crate::chat::daemon::Start, otherwise: &str) -> io::Result<()> {
        self.close_head(screen)?;
        let history = eva_tui::History::for_folder(&self.data.join("terminal"), &self.root.to_string_lossy());
        let start = crate::chat::daemon::Start { folder: Some(self.root.clone()), ..start };
        match crate::chat::daemon::connect() {
            Ok(api) => match crate::chat::daemon::enter(screen, &history, api, &start, None, !crate::asking_off::started_by_eva())? {
                Ok(_) => screen.say("Back in the conversation from before.", Paint::dim)?,
                Err(why) => screen.say(&why, Paint::bad)?,
            },
            Err(_) => screen.say(otherwise, Paint::dim)?,
        }
        self.show(screen);
        Ok(())
    }

    /// A chat that was named at the start is opened now, when the person has to choose it.
    pub(super) fn first_choice<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<()> {
        if let Which::Choose(find) = self.which.clone() {
            self.which = Which::New;
            self.looked = true;
            self.show(screen);
            self.close_head(screen)?;
            self.resume(screen, &find)?;
        }
        Ok(())
    }

    /// The name of the open chat, from the one place it is kept on disk.
    pub(super) fn chat_title(&self) -> Option<String> {
        let session = self.saved.current()?;
        eva_harness::glance(session.path()).and_then(|chat| chat.title)
    }

    fn status<K: Keys, W: Write>(&self, screen: &mut Screen<K, W>) -> io::Result<()> {
        let level = match self.connection.as_ref().and_then(|c| c.effort.as_ref()) {
            Some(effort) => effort.to_string(),
            None if self.level().is_empty() => "the model's own".into(),
            None => self.level().into(),
        };
        let (place, window) = match (&self.connection, &self.program) {
            (Some(c), _) => (c.place.clone(), self.window.clone()),
            (None, Some((agent, _))) => (agent.label().into(), self.window.clone()),
            (None, None) => ("not reached yet".into(), String::new()),
        };
        let chat = match self.saved.current() {
            None => "not saved yet".to_string(),
            Some(s) => match self.chat_title() {
                Some(title) if !title.is_empty() => format!("{title} ({})", s.id()),
                _ => s.id().to_string(),
            },
        };
        let facts = [
            ("Model", self.name()),
            ("Runs on", place),
            ("Window", window),
            ("Effort", level),
            ("Folder", short_folder(&self.root)),
            ("Mode", self.shown_allowed().words),
            ("Chat", chat),
            ("Works in", "this terminal. When you leave, the work ends here".into()),
        ];
        let facts: Vec<(&str, String)> = facts.into_iter().filter(|(_, value)| !value.is_empty()).collect();
        crate::chat::show_facts(screen, &facts)
    }

    /// Ask once whether the programs that this folder brings may run. False when the person pressed
    /// Ctrl+C: then the question comes again before the next message.
    fn ask_about_the_folder<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<bool> {
        // Where nothing asks, the answer would change nothing.
        if self.trust_asked || self.asking.asks_nothing() {
            return Ok(true);
        }
        // It came now, so it does not come a second time only because Eva has opened.
        self.at_the_door = true;
        self.trust_asked = crate::trust_cmd::ask(screen, &self.data, &self.root)?;
        Ok(self.trust_asked)
    }

    /// Answer one message. Everything is ready.
    fn answer<K: Keys, W: Write>(
        &mut self,
        screen: &mut Screen<K, W>,
        message: &Message,
        origin: TurnOrigin,
        waiting: &mut VecDeque<Message>,
    ) -> io::Result<bool> {
        if self.program.is_some() {
            let ok = self.answer_program(screen, message, origin, waiting)?;
            self.refresh_plan_limits();
            return Ok(ok);
        }
        let give_back = |screen: &mut Screen<K, W>, waiting: &mut VecDeque<Message>, why: &str| {
            screen.set_status("")?;
            if origin == TurnOrigin::Owner {
                screen.editor().give_back(std::iter::once(message.clone()).chain(waiting.drain(..)));
            } else if !waiting.is_empty() {
                screen.editor().give_back(waiting.drain(..));
            }
            screen.say(&format!("{why}\n"), Paint::bad)?;
            Ok(false)
        };
        self.naming.cancel_for_next_message(self.saved.current().map(Session::path));
        self.cancel.reset();
        let mut spot = Side::<K, W>::spot(self);
        let handoff_blocker = self.handoff_blocker();
        let created_session = self.saved.current().is_none();
        let (Some(connection), Some(Ok(engine))) = (&self.connection, &mut self.engine) else { return Ok(false) };
        let session = match self.saved.open(connection) {
            Ok(session) => session,
            Err(why) => return give_back(screen, waiting, &why),
        };
        let file = session.path().to_path_buf();
        spot.session = Some(file.clone());
        if crate::harness_cmd::session_matches_folder(session, &self.root) {
            self.asking.keep_beside(&file);
        }
        self.facts.look_in(&file.to_string_lossy(), || Details::of_file(file.clone()));
        if !message.files.is_empty() {
            screen.set_status("Reading the files…")?;
        }
        let said = Before::of(session).and_then(|before| Ok((before, with_files(session, &message.text, &message.files)?)));
        let (before, said) = match said {
            Ok(said) => said,
            Err(why) => {
                if created_session {
                    self.saved.discard();
                }
                return give_back(screen, waiting, &why);
            }
        };
        if let Some(window) = self.window_size.filter(|w| !w.source.is_guess()) {
            let tokens = session.estimator().estimate_message(&said).min(eva_harness::TokenEstimator::raw_estimate_message(&said));
            if tokens > window.tokens.saturating_add(window.tokens / 4) {
                before.clean_files(session);
                if created_session {
                    self.saved.discard();
                }
                let model = Some(self.name()).filter(|name| !name.is_empty()).unwrap_or_else(|| "this model".into());
                let why = if origin == TurnOrigin::Owner {
                    format!(
                        "This message (about {} tokens) is larger than {model} holds ({}), so it was not sent and is back in the line.",
                        eva_tui::count(tokens as u64),
                        eva_tui::count(window.tokens as u64),
                    )
                } else {
                    format!(
                        "This goal step (about {} tokens) is larger than {model} holds ({}), so it was not sent.",
                        eva_tui::count(tokens as u64),
                        eva_tui::count(window.tokens as u64),
                    )
                };
                return give_back(screen, waiting, &why);
            }
        }
        self.said = true;
        let mut noted = false;
        if let Some(told) = crate::judge_cmd::before_turn(&self.data, &self.asking, &connection.working()) {
            screen.say(&told, Paint::dim)?;
            noted = true;
        }
        self.asking.hears(crate::judge_cmd::talk(session, &said, connection.working()));
        if let Some(chosen) = &self.chosen {
            self.last = last::keep(&self.data, |last| last.chose(&self.root, chosen, seconds()));
        }
        engine.harness.attach(sent_files(session));
        // The mode can be another one for this model. The line below the input must not lag behind.
        self.facts.allowed = self.asking.shown().unwrap_or_default();
        let directives = eva_helpers::Directives::parse_without(&message.text, &message.folds);
        if let Some(notice) = directive_notice(
            &directives,
            connection.deepest_level(),
            if self.args.no_workers { 0 } else { eva_helpers::MAX_WORKERS },
            screen.motion(),
            screen.paint().depth(),
        ) {
            screen.say(&notice, Paint::dim)?;
            noted = true;
        }
        if noted {
            screen.gap()?;
        }
        let deep = directives.deep.then(|| connection.ultrathink_client(&self.listens())).flatten();
        let goal_rollback = self.prepare_goal_before_work(origin);
        let (Some(connection), Some(Ok(engine))) = (&self.connection, &mut self.engine) else { return Ok(false) };
        let Some(session) = self.saved.current_mut() else { return Ok(false) };
        self.facts.show(screen, false);
        self.meter.begin_turn();
        let client = match &deep {
            Some(deep) => connection.with_files_for(deep.as_ref()),
            None => connection.with_files(),
        };
        let Engine { harness, gate, plugins, settings, .. } = &mut **engine;
        let helper_plugins = plugins.clone();
        let (client, cancel) = (&client, &self.cancel);
        let (send, meter) = (self.send.clone(), &self.meter);
        let (args, asking, helpers, one_question) = (&self.args, &self.asking, &self.helpers, &self.one_question);
        let talk = session.view();
        let programs = crate::own_programs::Programs::here(&self.root);
        let shows_thinking = self.args.show_thinking || terminal::shows_thinking();
        let over = Arc::new(AtomicBool::new(false));
        let session_file_for_close = session.path().to_path_buf();
        let session_id = session.id().to_string();
        // A closed window ends the work cleanly, saves the chat, and notes it for the next `eva`.
        let _saves = eva_tui::before_end({
            let (cancel, over, file) = (cancel.clone(), Arc::clone(&over), session_file_for_close.clone());
            move || {
                wind_up(&cancel, &over);
                let _ = chats::set_cut_off_on_close(&file, true);
            }
        });
        #[cfg(feature = "full")]
        let mut handoff_requested = false;
        let input = &InTurn::default();
        let (watched, taken_back, too_long, limit, reauth, by_itself, answered, declined, lowered_window) = thread::scope(|scope| {
            let ask = |question: &str| {
                let (beside, tell, stop) = Beside::new();
                let (talk, question) = (talk.clone(), question.to_string());
                scope.spawn(move || drop(tell.send(commands::answer_beside(client, talk, &question, &stop))));
                beside
            };
            let done = Arc::clone(&over);
            let running = scope.spawn(move || {
                let mut lowered_window = None;
                let steered = std::cell::Cell::new(false);
                let result = catch_unwind(AssertUnwindSafe(|| {
                    // This asks the server, so it is not done while the screen waits.
                    let window = connection.window();
                    window.apply(harness, session);
                    connection.counted_by(meter, &window);
                    behind::refresh_search(harness, args, settings, asking, &crate::base::resolve_eva_home());
                    if !args.no_workers {
                        let turn_helpers = helpers::for_folder_turn(
                            directives.workers || !connection.preset_active,
                            helper_plugins,
                            connection,
                            window.window().tokens,
                            args,
                            settings,
                            asking,
                            one_question,
                            helpers,
                            meter,
                            &send,
                        );
                        harness.register_tool(Box::new(turn_helpers));
                    }
                    let prev_note = harness.standing_note().map(str::to_string);
                    let extra = helpers::instruction(&directives, args.no_workers, connection.preset_active);
                    if !extra.is_empty() {
                        let combined = match &prev_note {
                            Some(base) if !base.is_empty() => format!("{base}\n\n{extra}"),
                            _ => extra,
                        };
                        harness.set_standing_note(Some(combined));
                    }
                    let mut steer = |session: &mut Session| {
                        let Some(message) = input.deliver(session, cancel, window.window().tokens)? else { return Ok(false) };
                        steered.set(true);
                        asking.also_said(&message.text);
                        let _ = send.send(TurnEvent::Steered(message));
                        Ok(true)
                    };
                    let mut output_started = false;
                    let mut res = harness.run_message_with_steering(client, session, said.clone(), gate, cancel, &mut |event| {
                        if matches!(
                            event,
                            eva_harness::HarnessEvent::TextDelta { .. }
                                | eva_harness::HarnessEvent::ToolStarted { .. }
                                | eva_harness::HarnessEvent::QuestionsPending { .. }
                                | eva_harness::HarnessEvent::QuestionsAnswered { .. }
                                | eva_harness::HarnessEvent::TodoUpdated { .. }
                        ) {
                            output_started = true;
                        }
                        if let eva_harness::HarnessEvent::ContextWindowLowered { new_window, .. } = event {
                            lowered_window = Some(*new_window);
                        }
                        window.learn(event);
                        programs.hears(event);
                        meter.hears_harness(event);
                        if let Some(event) = translate(event) {
                            let _ = send.send(event);
                        }
                    }, &mut steer);
                    if let Err(error) = &res {
                        if !output_started && !steered.get() && !cancel.is_stopped() {
                            if let Some(note) = connection.fallback_to_google_key(error) {
                                if session.back_to(before.end()).is_ok() {
                                    let _ = send.send(TurnEvent::Note(note.to_string()));
                                    let key_client = connection.with_files();
                                    res = harness.run_message_with_steering(&key_client, session, said, gate, cancel, &mut |event| {
                                        if let eva_harness::HarnessEvent::ContextWindowLowered { new_window, .. } = event {
                                            lowered_window = Some(*new_window);
                                        }
                                        window.learn(event);
                                        programs.hears(event);
                                        meter.hears_harness(event);
                                        if let Some(event) = translate(event) {
                                            let _ = send.send(event);
                                        }
                                    }, &mut steer);
                                }
                            }
                        }
                    }
                    harness.set_standing_note(prev_note);
                    // Drop the per-turn TaskTool (stopping any stragglers) and keep `task` registered.
                    if !args.no_workers {
                        harness.register_tool(Box::new(helpers::idle_task_tool(args, settings.clone(), Arc::clone(asking))));
                    }
                    res
                }));
                let too_long = matches!(&result, Ok(Err(error)) if eva_harness::is_context_too_long(error));
                let limit = matches!(
                    &result,
                    Ok(Err(error))
                        if eva_turns::codex::is_limit(error)
                            || matches!(error, eva_harness::HarnessError::ModelHttp { status: 429, .. })
                            || matches!(error, eva_harness::HarnessError::ModelAccount(msg) if msg.to_ascii_lowercase().contains("limit"))
                );
                let reauth = matches!(&result, Ok(Err(error)) if eva_model_vertex::is_reauth_error(error));
                let taken_back = matches!(&result, Ok(Err(error)) if before.go_back_after(error, session));
                let answered = matches!(&result, Ok(Ok(done)) if !matches!(done.stop_reason, StopReason::Cancelled));
                let declined = matches!(&result, Ok(Ok(done)) if done.declined);
                let by_itself = !steered.get() && matches!(&result, Ok(Ok(done)) if !matches!(done.stop_reason, StopReason::Cancelled | StopReason::NoProgress));
                done.store(true, Ordering::SeqCst);
                let _ = send.send(TurnEvent::Done(trouble(result.ok())));
                (taken_back, too_long, limit, reauth, by_itself, answered, declined, lowered_window)
            });
            let mut answering = Answering {
                steering: Some(input),
                stop: &mut |by_person| {
                    if by_person {
                        cancel.stop_by_person();
                    } else {
                        cancel.stop();
                    }
                },
                spot,
                ask: Some(&ask),
                waiting: waiting.drain(..).collect(),
                handoff_blocker,
            };
            let watched = watch(screen, &self.events, shows_thinking, &mut self.facts, &mut answering);
            #[cfg(feature = "full")]
            if matches!(&watched, Ok(w) if w.background) {
                handoff_requested = true;
                wind_up(cancel, &over);
                let (taken_back, too_long, limit, reauth, by_itself, answered, declined, lowered_window) = running.join().unwrap_or_default();
                return (watched, taken_back, too_long, limit, reauth, by_itself, answered, declined, lowered_window);
            }
            if !matches!(&watched, Ok(w) if !w.leave) {
                // The model may take long to notice. Whoever presses Ctrl+C twice wants out now.
                let _ = screen.close();
                if let Some(bridge) = plugins {
                    bridge.shutdown_all();
                }
                eva_tui::restore();
                wind_up(cancel, &over);
                std::process::exit(130);
            }
            let (taken_back, too_long, limit, reauth, by_itself, answered, declined, lowered_window) = running.join().unwrap_or_default();
            (watched, taken_back, too_long, limit, reauth, by_itself, answered, declined, lowered_window)
        });
        drop(_saves);
        #[cfg(feature = "full")]
        if handoff_requested {
            let watched_waiting = match &watched {
                Ok(w) => w.waiting.clone(),
                Err(_) => Vec::new(),
            };
            if taken_back {
                screen.say(
                    "The message did not reach the model, so nothing was moved into the background.",
                    Paint::dim,
                )?;
            } else if answered && watched_waiting.is_empty() {
                screen.say("The answer already finished.", Paint::dim)?;
            } else if let Some(reason) = self.handoff_blocker() {
                screen.say(&format!("Cannot move into the background: {reason}"), Paint::warn)?;
            } else {
                self.keep_used();
                let trust_mode = super::going_on::mode_to_trust_mode(self.asking.mode());
                let ids = super::resume_list::all_local_ids(&self.data);
                let short_hint = chats::short_id(&session_id, ids.iter().map(String::as_str));
                let queued_texts: Vec<String> = if watched_waiting.iter().all(|m| m.files.is_empty()) {
                    watched_waiting
                        .iter()
                        .map(|m| m.text.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                } else {
                    Vec::new()
                };
                // Drop the local `.lock` so `eva-d` can adopt and continue the conversation right away.
                self.saved.replace(None);
                let _ = chats::set_cut_off_on_close(&session_file_for_close, false);
                let opts = super::going_on::HandoffOptions {
                    continue_turn: Some(!answered),
                    trust_mode,
                    queued: &queued_texts,
                    ..Default::default()
                };
                match super::going_on::handoff_to_daemon(
                    &self.data,
                    &session_id,
                    &opts,
                    &[],
                    &watched_waiting,
                    &mut |msg| {
                        let _ = screen.say(msg, Paint::dim);
                    },
                ) {
                    Ok((short, shown)) => {
                        let signs = screen.paint().signs();
                        for line in super::going_on::background_lines(&short, &shown, &crate::Style::detect_term(), signs) {
                            screen.say(&line, Paint::dim)?;
                        }
                        self.backgrounded = true;
                        return Ok(false);
                    }
                    Err(err) => {
                        match chats::open(&self.data, &session_id, WHO) {
                            Ok(reopened) => {
                                self.saved.replace(Some(reopened));
                                screen.say(&format!("Could not move into the background: {}", err.message), Paint::bad)?;
                                screen.say(
                                    &format!("Your conversation is still open here (eva resume {short_hint}). Write \"go on\" to continue."),
                                    Paint::dim,
                                )?;
                            }
                            Err(chats::Refused::InUse(_)) if err.ambiguous => {
                                screen.editor().give_back(watched_waiting);
                                screen.say(&format!("Could not confirm handoff: {}", err.message), Paint::warn)?;
                                screen.say(
                                    &format!("Your conversation is still saved and may already be running in the background. Check `eva sessions` or `eva resume {short_hint}`."),
                                    Paint::dim,
                                )?;
                                return Ok(false);
                            }
                            Err(_) => {
                                screen.editor().give_back(watched_waiting);
                                screen.say(&format!("Could not move into the background: {}", err.message), Paint::bad)?;
                                screen.say(
                                    &format!("Your conversation is still saved on disk. Resume it with: eva resume {short_hint}"),
                                    Paint::dim,
                                )?;
                                return Ok(false);
                            }
                        }
                    }
                }
            }
        }
        #[cfg(not(feature = "full"))]
        let _ = session_id;
        if let Some(tokens) = lowered_window {
            let learned = eva_turns::Window { tokens, source: eva_turns::WindowSource::Learned };
            (self.window, self.window_size) = (learned.to_string(), Some(learned));
        }
        waiting.extend(watched?.waiting);
        if let Some(words) = limit.then(|| self.other_plan()).flatten() {
            screen.say(&words, Paint::dim)?;
        }
        self.facts.place.refresh();
        if reauth {
            let home = crate::base::home_dir();
            if eva_router::personal_gcloud_adc_exists(Some(&home)) {
                models::note_google_signin_expired(&self.data);
            }
            if !std::mem::replace(&mut self.offered_env_sa, true) {
                let env_path = std::env::var("GOOGLE_APPLICATION_CREDENTIALS").ok();
                if let Some(chosen) = offer_env_service_account_with(
                    screen,
                    &self.data,
                    env_path.as_deref(),
                    &home,
                    crate::lanes_cmd::verify_service_account_file,
                )? {
                    self.saved_binding = None;
                    self.keep_choice(&chosen);
                    self.take(chosen);
                }
            }
        } else if answered
            && self.chosen.as_ref().is_some_and(|c| models::uses_personal_google_signin(&self.data, c))
            && std::env::var_os("GOOGLE_APPLICATION_CREDENTIALS").is_none()
        {
            models::clear_google_signin_expired(&self.data);
        }
        let by_itself = by_itself && !self.cancel.is_stopped();
        if taken_back {
            if origin == TurnOrigin::Owner {
                screen.editor().give_back(std::iter::once(message.clone()).chain(waiting.drain(..)));
            } else if !waiting.is_empty() {
                screen.editor().give_back(waiting.drain(..));
            }
            if too_long {
                screen.say(
                    if origin == TurnOrigin::Owner {
                        "Your message did not fit, so it was not kept in the chat and is back in the line."
                    } else {
                        "The goal step did not fit, so it was not kept in the chat."
                    },
                    Paint::dim,
                )?;
            }
            if self.saved.current().is_some_and(|session| session.messages().iter().all(|m| matches!(m, Said::System { .. }))) {
                self.saved.discard();
                self.said = false;
                self.meter.start_over();
                self.counted = Tokens::default();
            }
            self.rollback_goal_turn(goal_rollback);
        } else if !answered {
            self.estimate_context();
        }
        self.keep_used();
        if answered && !declined && !taken_back {
            if let (Some(session), Some(connection)) = (self.saved.current(), &self.connection) {
                self.naming.maybe_start(
                    terminal::Wishes::here().on("chat_names"),
                    session,
                    Arc::clone(&connection.client),
                    connection.lane(),
                    self.meter.clone(),
                    self.data.clone(),
                    self.tell.clone(),
                );
            }
        }
        self.refresh_plan_limits();
        self.facts.place.refresh();
        self.show(screen);
        screen.frame()?;
        Ok(by_itself)
    }

    /// Answer one message through a signed-in vendor coding program directly inside this folder chat.
    fn answer_program<K: Keys, W: Write>(
        &mut self,
        screen: &mut Screen<K, W>,
        message: &Message,
        origin: TurnOrigin,
        waiting: &mut VecDeque<Message>,
    ) -> io::Result<bool> {
        let give_back = |screen: &mut Screen<K, W>, waiting: &mut VecDeque<Message>, why: &str| {
            screen.set_status("")?;
            if origin == TurnOrigin::Owner {
                screen.editor().give_back(std::iter::once(message.clone()).chain(waiting.drain(..)));
            } else if !waiting.is_empty() {
                screen.editor().give_back(waiting.drain(..));
            }
            screen.say(&format!("{why}\n"), Paint::bad)?;
            Ok(false)
        };
        let (Some((agent, bin)), Some(chosen)) = (self.program.clone(), self.chosen.clone()) else { return Ok(false) };
        self.cancel.reset();
        let mut spot = Side::<K, W>::spot(self);
        let created_session = self.saved.current().is_none();
        let session = match self.saved.open_program(&chosen) {
            Ok(session) => session,
            Err(why) => return give_back(screen, waiting, &why),
        };
        let file = session.path().to_path_buf();
        spot.session = Some(file.clone());
        self.asking.keep_beside(&file);
        self.facts.look_in(&file.to_string_lossy(), || Details::of_file(file.clone()));
        let prior = super::programs::prior_messages(session);
        let kept = super::programs::KeptProgram::load(&file)
            .filter(|k| k.messages == session.messages().len());
        // Keep evidence on the owner's job during automatic follow-ups. The next
        // human request is numbered after *all* user-role messages in the transcript.
        let turn_num = if origin.is_automatic() {
            session.asked().next_back().map_or(1, |(number, _)| number)
        } else {
            goal_state::next_turn_number(session)
        };
        let user_text = message.linked();
        let files = message.files.clone();
        // A program may use a private model. Do not send its chat to a hosted judge by default.
        let working = eva_judge::Working::somewhere(true);
        if let Some(told) = crate::judge_cmd::before_turn(&self.data, &self.asking, &working) {
            screen.say(&told, Paint::dim)?;
        }
        self.asking.hears(crate::asking_off::Talk {
            id: session.id().to_string(),
            said: prior.iter().filter(|(u, _)| *u).map(|(_, t)| t.clone()).chain(std::iter::once(user_text.clone())).collect(),
            working,
            since: Some(session.started_ms().map_or_else(std::time::SystemTime::now, |ms| std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_millis(ms))),
        });
        self.last = last::keep(&self.data, |last| last.chose(&self.root, &chosen, seconds()));
        self.said = true;
        self.meter.begin_turn();
        let goal_rollback = self.prepare_goal_before_work(origin);
        let show_permission_note = self.noted_program != Some(agent);
        self.noted_program = Some(agent);
        let before_turn = eva_harness::Kept::beside(&file).before_turn(
            turn_num,
            &format!("program-{turn_num}"),
            &self.root.canonicalize().unwrap_or_else(|_| self.root.clone()),
        );
        let only_looks = self.asking.plans();
        let (allow_files, allow_all) = crate::chat::local::allowed_from_start(self.args.allow);
        let shows_thinking = self.args.show_thinking || terminal::shows_thinking();
        let (data, folder, asking, send, cancel, meter) = (
            self.data.clone(),
            self.root.clone(),
            Arc::clone(&self.asking),
            self.send.clone(),
            self.cancel.clone(),
            self.meter.clone(),
        );
        let over = Arc::new(AtomicBool::new(false));
        let _saves = eva_tui::before_end({
            let (cancel, over) = (cancel.clone(), Arc::clone(&over));
            move || wind_up(&cancel, &over)
        });
        let chosen_for_turn = chosen.clone();
        let user_text_for_turn = user_text.clone();
        let (watched, run) = thread::scope(|scope| {
            let done = Arc::clone(&over);
            let cancel_worker = cancel.clone();
            let send_done = send.clone();
            let running = scope.spawn(move || {
                let run = super::programs::run_folder_turn(
                    &data,
                    &folder,
                    agent,
                    &bin,
                    &chosen_for_turn,
                    only_looks,
                    show_permission_note,
                    &user_text_for_turn,
                    &files,
                    &prior,
                    kept.as_ref(),
                    asking,
                    allow_all,
                    allow_files,
                    &meter,
                    send,
                    cancel_worker.flag(),
                );
                done.store(true, Ordering::SeqCst);
                let err = run.outcome.as_ref().err().map(|e| e.message.clone());
                let _ = send_done.send(TurnEvent::Done(err));
                run
            });
            let mut answering = Answering {
                steering: None,
                stop: &mut |by_person| if by_person { cancel.stop_by_person() } else { cancel.stop() },
                spot,
                ask: None,
                waiting: waiting.drain(..).collect(),
                handoff_blocker: Some("A chat using an external program needs this terminal to stay open.".into()),
            };
            let watched = watch(screen, &self.events, shows_thinking, &mut self.facts, &mut answering);
            if !matches!(&watched, Ok(w) if !w.leave) {
                let _ = screen.close();
                eva_tui::restore();
                wind_up(&cancel, &over);
                std::process::exit(130);
            }
            let run = running.join().unwrap_or(super::programs::FolderProgramRun {
                outcome: Err(eva_programs::TurnError::new(eva_programs::ErrorKind::Failed, "The program stopped unexpectedly.")),
                events: Vec::new(),
                partial_answer: String::new(),
                total_cost_usd: 0.0,
                handed_over: false,
            });
            (watched, run)
        });
        if let Some(bt) = before_turn {
            bt.finish();
        }
        waiting.extend(watched?.waiting);
        let by_itself = match &run.outcome {
            Ok(outcome) => {
                self.last_program_model = Some(outcome.model_used.clone());
                if let Some(session) = self.saved.open_program(&chosen).ok() {
                    super::programs::record_turn(
                        session,
                        agent,
                        &self.root,
                        &user_text,
                        outcome,
                        &run.events,
                        run.total_cost_usd,
                    );
                }
                !outcome.cancelled && !self.cancel.is_stopped()
            }
            Err(err) => {
                let had_progress = !run.events.is_empty() || !run.partial_answer.trim().is_empty();
                if had_progress {
                    if let Some(session) = self.saved.open_program(&chosen).ok() {
                        super::programs::record_partial_turn(
                            session,
                            &user_text,
                            &run.partial_answer,
                            &run.events,
                        );
                    }
                    if !waiting.is_empty() {
                        screen.editor().give_back(waiting.drain(..));
                    }
                } else {
                    if origin == TurnOrigin::Owner {
                        screen.editor().give_back(std::iter::once(message.clone()).chain(waiting.drain(..)));
                    } else if !waiting.is_empty() {
                        screen.editor().give_back(waiting.drain(..));
                    }
                    if created_session
                        && self.saved.current().is_some_and(|session| session.messages().iter().all(|m| matches!(m, Said::System { .. })))
                    {
                        self.saved.discard();
                        self.said = false;
                        self.meter.start_over();
                        self.counted = Tokens::default();
                    }
                    self.rollback_goal_turn(goal_rollback);
                }
                if err.kind == eva_programs::ErrorKind::PlanLimit {
                    if let Some(words) = super::accounts::other_plan(&self.data, agent.id()) {
                        screen.say(&words, Paint::dim)?;
                    }
                }
                false
            }
        };
        self.keep_used();
        self.facts.place.refresh();
        self.show(screen);
        screen.frame()?;
        Ok(by_itself)
    }

    /// Execute one turn with an explicit origin (genuine owner message vs. goal start/resume/auto).
    fn run_turn<K: Keys, W: Write>(
        &mut self,
        screen: &mut Screen<K, W>,
        message: &Message,
        origin: TurnOrigin,
        waiting: &mut VecDeque<Message>,
    ) -> io::Result<bool> {
        if origin == TurnOrigin::Owner {
            self.pause_goal(screen)?;
        } else if self.asking.plans() {
            self.pause_goal(screen)?;
            return Ok(true);
        }
        let mut later = VecDeque::new();
        self.handoff_pause = false;
        self.sending = true;
        let ready = self.get_ready(screen, &mut later);
        self.sending = false;
        waiting.extend(later);
        if !ready? {
            if origin == TurnOrigin::Owner {
                screen.editor().give_back(std::iter::once(message.clone()).chain(waiting.drain(..)));
            } else {
                if !waiting.is_empty() {
                    screen.editor().give_back(waiting.drain(..));
                }
                self.pause_goal(screen)?;
            }
            return Ok(true);
        }
        self.show(screen);
        if !self.ask_about_the_folder(screen)? {
            if origin == TurnOrigin::Owner {
                screen.editor().give_back(std::iter::once(message.clone()).chain(waiting.drain(..)));
                screen.say("Nothing was sent. Your message is back in the line.\n", Paint::dim)?;
            } else {
                if !waiting.is_empty() {
                    screen.editor().give_back(waiting.drain(..));
                }
                self.pause_goal(screen)?;
                screen.say("Nothing was sent.\n", Paint::dim)?;
            }
            return Ok(true);
        }
        // If an owner message was queued while waiting for model readiness before a goal step
        // could start, pause the goal and give the queued owner message priority.
        if origin.is_goal() && !waiting.is_empty() {
            self.pause_goal(screen)?;
            return Ok(true);
        }
        let before_messages = self.saved.current().map_or(0, |session| session.messages().len());
        let by_itself = self.answer(screen, message, origin, waiting)?;
        if self.backgrounded {
            return Ok(false);
        }
        if origin == TurnOrigin::Owner
            && self.asking.plans()
            && self
                .saved
                .current()
                .and_then(|session| session.messages().last())
                .is_some_and(|last| matches!(last, Said::Assistant { .. }))
        {
            self.after_plan(screen, waiting)?;
        } else if origin.is_goal() {
            self.toward_goal(screen, origin, by_itself, before_messages, waiting)?;
        }
        Ok(true)
    }

    /// Offer `GOOGLE_APPLICATION_CREDENTIALS` once on the first interactive screen when Eva has
    /// recorded reliable evidence that personal Google sign-in expired, without interrupting a
    /// draft or typed keys. Returns `Ok(false)` when pending input asked to leave.
    fn offer_env_service_account_at_door<K: Keys, W: Write>(
        &mut self,
        screen: &mut Screen<K, W>,
        waiting: &mut VecDeque<Message>,
    ) -> io::Result<bool> {
        if self.offered_env_sa || !std::mem::take(&mut self.offer_env_sa_at_door) {
            return Ok(true);
        }
        let env_path = std::env::var("GOOGLE_APPLICATION_CREDENTIALS").ok();
        match offer_env_service_account_on_first_screen(
            screen,
            &self.data,
            self.chosen.as_ref(),
            env_path.as_deref(),
            &crate::base::home_dir(),
            waiting,
            &self.facts,
        )? {
            FirstScreenOffer::Leave => return Ok(false),
            FirstScreenOffer::OpenModels => { self.choose_model(screen, TITLE, "")?; }
            FirstScreenOffer::Continue => {}
            FirstScreenOffer::Prompted(chosen) => {
                self.offered_env_sa = true;
                if let Some(chosen) = chosen {
                    self.saved_binding = None;
                    self.keep_choice(&chosen);
                    self.take(chosen);
                    self.show(screen);
                }
            }
        }
        Ok(true)
    }
}

/// Stop the work and wait a moment until it is saved.
fn wind_up(cancel: &eva_harness::Cancel, over: &AtomicBool) {
    wind_up_with(cancel, over, eva_harness::tools::stop_running_commands);
}

fn wind_up_with(cancel: &eva_harness::Cancel, over: &AtomicBool, stop_commands: impl FnOnce()) {
    cancel.stop();
    stop_commands();
    let end = Instant::now() + Duration::from_millis(1_500);
    while !over.load(Ordering::SeqCst) && Instant::now() < end {
        thread::sleep(Duration::from_millis(10));
    }
}

/// What to say about a chat whose last answer never came to its end, for example because the
/// computer went off.
fn cut_off(session: &Session) -> Option<&'static str> {
    match session.messages().iter().rev().find(|message| !matches!(message, Said::System { .. }))? {
        message if message.is_stopped_note() => None,
        Said::User { .. } => Some("This message has no answer yet. Write \"go on\" and Eva answers it."),
        Said::Assistant { tool_calls, .. } if tool_calls.is_empty() => None,
        _ => Some("This work was cut off before its end. Write \"go on\" and Eva goes on."),
    }
}

const TITLE: &str = "Model from your next message";

fn seconds() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// The numbers of this chat, told to the screen when they change.
fn counting(send: &Sender<TurnEvent>) -> LiveMeter {
    let send = Mutex::new(send.clone());
    LiveMeter::default().telling(move |gauges| {
        // The chat knows the name of its model better.
        let gauges = Gauges { model: None, effort: None, ..gauges };
        let _ = send.lock().unwrap_or_else(|e| e.into_inner()).send(TurnEvent::Gauges(Box::new(gauges)));
    })
}

#[derive(Debug, PartialEq, Eq)]
enum FirstScreenOffer {
    Continue,
    Prompted(Option<Chosen>),
    OpenModels,
    Leave,
}

/// Offer `GOOGLE_APPLICATION_CREDENTIALS` once on the first interactive screen when Eva has
/// recorded reliable evidence of expired personal Google sign-in, and only while no message,
/// draft, or pending typed keys would be interrupted.
fn offer_env_service_account_on_first_screen<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    data: &Path,
    chosen: Option<&Chosen>,
    env_path: Option<&str>,
    home: &Path,
    waiting: &mut VecDeque<Message>,
    facts: &Facts,
) -> io::Result<FirstScreenOffer> {
    offer_env_service_account_on_first_screen_with(
        screen, data, chosen, env_path, home, waiting, facts, crate::lanes_cmd::verify_service_account_file,
    )
}

#[allow(clippy::too_many_arguments)]
fn offer_env_service_account_on_first_screen_with<K: Keys, W: Write, F>(
    screen: &mut Screen<K, W>,
    data: &Path,
    chosen: Option<&Chosen>,
    env_path: Option<&str>,
    home: &Path,
    waiting: &mut VecDeque<Message>,
    facts: &Facts,
    verify_sa: F,
) -> io::Result<FirstScreenOffer>
where
    F: FnOnce(&Path) -> Result<(), String> + Send + 'static,
{
    if !waiting.is_empty()
        || !screen.editor().is_empty()
        || !models::should_offer_env_service_account_at_start(data, chosen, env_path, home)
    {
        return Ok(FirstScreenOffer::Continue);
    }
    match screen.poll(Duration::ZERO, false)? {
        Some(Action::Leave) => return Ok(FirstScreenOffer::Leave),
        Some(Action::Submit(message)) => {
            waiting.push_back(crate::login::hide(message));
            return Ok(FirstScreenOffer::Continue);
        }
        Some(Action::Steps) => {
            steps_window(screen, facts, &mut || true)?;
            return Ok(FirstScreenOffer::Continue);
        }
        Some(Action::Press(Press::Models)) => return Ok(FirstScreenOffer::OpenModels),
        Some(Action::Press(_) | Action::Interrupt | Action::Escape) => return Ok(FirstScreenOffer::Continue),
        None => {}
    }
    if !screen.editor().is_empty() {
        return Ok(FirstScreenOffer::Continue);
    }
    Ok(FirstScreenOffer::Prompted(offer_env_service_account_with(screen, data, env_path, home, verify_sa)?))
}

/// Offer `GOOGLE_APPLICATION_CREDENTIALS` with one yes when personal Google sign-in has run out.
/// Verifies the service account only after user confirmation, and never saves before checks pass.
fn offer_env_service_account_with<K: Keys, W: Write, F>(
    screen: &mut Screen<K, W>,
    data: &Path,
    env_path: Option<&str>,
    home: &Path,
    verify_sa: F,
) -> io::Result<Option<Chosen>>
where
    F: FnOnce(&Path) -> Result<(), String> + Send + 'static,
{
    let saved = crate::lanes_cmd::run_env_service_account_offer(
        data,
        env_path,
        home,
        screen,
        |screen| {
            let items = vec![
                Item::new("Yes, use this service account", "from GOOGLE_APPLICATION_CREDENTIALS"),
                Item::new("No", "keep current setup"),
            ];
            let choice = screen.pick("Google sign-in has run out. Use GOOGLE_APPLICATION_CREDENTIALS?", Picker::new(items, 0), true)?;
            Ok(choice.made().and_then(|v| v.first().copied()) == Some(0))
        },
        |screen, path| crate::chat::commands::eva::wait_or_leave(screen, "Checking the service account", move || verify_sa(&path)),
        |screen, msg, look| screen.say(msg, look),
        "kept",
    )?;
    let model = eva_model_vertex::GEMINI_CHOICES[0];
    Ok(saved.map(|lane| Chosen { lane, model: model.into(), name: models::short(model), ..Chosen::default() }))
}

/// What the first start shows on a computer without a model.
fn offer<K: Keys, W: Write>(screen: &mut Screen<K, W>, models: &[(String, String)]) -> io::Result<()> {
    if models.is_empty() {
        screen.say("No model found on this computer. Each of these helps:", Paint::warn)?;
        #[cfg(feature = "full")]
        screen.lines(&[
            "  eva setup            chooses and downloads one that fits".into(),
            "  /login               signs in to a plan or a service, or takes a key".into(),
            "  Ctrl+X               takes the address of a model server".into(),
        ])?;
        #[cfg(not(feature = "full"))]
        screen.lines(&[
            "  /login               signs in to a plan or a service, or takes a key".into(),
            "  Ctrl+X               takes the address of a model server".into(),
        ])?;
        return screen.print("\n");
    }
    screen.say("Which model should Eva use? Found so far:", Paint::bold)?;
    let wide = models.iter().take(5).map(|(name, _)| eva_tui::width(name)).max().unwrap_or(0).min(32);
    let paint = screen.paint();
    let rows: Vec<String> = models.iter().take(5).map(|(name, place)| format!("  {}   {}", eva_tui::pad(&eva_tui::clip(name, 32), wide), paint.dim(place))).collect();
    screen.lines(&rows)?;
    screen.say("Ctrl+X or /model opens the list. Or just write: Eva asks then.", Paint::dim)?;
    screen.say("/login signs in to a plan or a service.\n", Paint::dim)
}

/// Restore about two screens of recent exchanges to the terminal's own history. Keep
/// the newest exchange even if it is longer, and only that one for a screen reader.
fn show_recent<K: Keys, W: Write>(screen: &mut Screen<K, W>, session: &Session, count: usize) -> io::Result<()> {
    let columns = screen.columns();
    let rows = |s: &str| 1 + s.split('\n').map(|line| eva_tui::width(line).div_ceil(columns).max(1)).sum::<usize>();
    let mut room = if screen.motion() == Motion::Words { 0 } else { screen.size().1.min(100) * 2 };
    let mut lines = Vec::new();
    let mut answer = None;
    for (mine, text) in commands::transcript(session).rev() {
        if !mine {
            // Only the last reply to each question. /scrollback includes intermediate replies.
            answer.get_or_insert(text);
            continue;
        }
        let needed = rows(text) + answer.map_or(0, rows);
        if !lines.is_empty() && needed > room {
            break;
        }
        lines.extend(answer.take().map(|reply| (false, reply)));
        lines.push((true, text));
        room = room.saturating_sub(needed);
        if room == 0 {
            break;
        }
    }
    if lines.is_empty() {
        lines.extend(answer.map(|reply| (false, reply)));
    }
    if lines.len() < count {
        screen.say("Type /scrollback to see all saved messages.\n", Paint::dim)?;
    }
    show_lines(screen, lines.into_iter().rev().map(|(mine, text)| (mine, text.to_owned())))
}

impl<K: Keys, W: Write> Side<K, W> for FolderSide {
    fn surface(&self) -> Surface {
        Surface::Local
    }

    fn spot(&self) -> Spot {
        Spot {
            surface: Surface::Local,
            #[cfg(feature = "full")]
            eva: None,
            #[cfg(feature = "full")]
            of: Of::Nothing,
            session: self.saved.current().map(|s| s.path().to_path_buf()),
            folder: Some(self.root.clone()),
            asks: Asks::Local(Arc::clone(&self.asking)),
            modes: if self.args.allow.is_some() && !self.asking.full() { Modes::None("--allow chose that when this chat was started.") } else { Modes::Local(Arc::clone(&self.asking)) },
            gauges: self.facts.here(),
            plan: Vec::new(),
            #[cfg(feature = "full")]
            page: String::new(),
            #[cfg(feature = "full")]
            history: eva_tui::History::for_folder(&self.data.join("terminal"), &self.root.to_string_lossy()),
        }
    }

    fn plan_used(&self) -> Vec<(String, String)> {
        self.connection.as_ref().map(|connection| connection.plan_used()).unwrap_or_default()
    }

    fn skills(&self) -> Vec<Skill> {
        self.known_skills()
    }

    fn recent_commands(&self) -> Vec<String> {
        self.last.commands().to_vec()
    }

    fn remember_command(&mut self, name: &str) {
        self.last = last::keep(&self.data, |last| last.used_command(name));
    }

    fn look_again(&mut self) {
        self.facts.allowed = self.shown_allowed();
        if let Some(name) = self.saved.current().and_then(|s| eva_harness::session_name(s.path())) {
            if name != self.facts.title {
                self.naming.reset();
                self.facts.title = name;
            }
        }
    }

    fn helper(&self) -> ChatHelper {
        #[cfg(feature = "full")]
        {
            ChatHelper::new(To::Model, Arc::new(Mutex::new(Here { folder: Some(self.root.clone()), thread: None })), None)
        }
        #[cfg(not(feature = "full"))]
        {
            ChatHelper::new(To::Model, Arc::new(Mutex::new(Here { folder: Some(self.root.clone()) })))
        }
    }

    fn last_answer(&mut self) -> Result<Option<String>, String> {
        let said = |message: &Said| match message {
            Said::Assistant { content, .. } if !content.trim().is_empty() => Some(content.to_string()),
            _ => None,
        };
        Ok(self.saved.current().and_then(|session| session.messages().iter().rev().find_map(said)))
    }

    fn facts(&self) -> &Facts {
        &self.facts
    }

    fn record_paste(&mut self, message: &Message) {
        self.facts.pasted(message);
    }

    /// Things still arrive, so the screen looks often.
    fn tick(&self) -> Duration {
        let open = self.head.is_some()
            || self.reaching
            || self.opening
            || !self.decided
            || self.offers()
            || self.engine.is_none()
            || !starter_is_known()
            || self.naming.is_running();
        if open {
            LOOK
        } else if self.waiting_for_news || Arc::strong_count(&self.tell) != 1 {
            Duration::from_secs(1)
        } else {
            // Only a maintenance check remains. Keys, resizes and the screen's own
            // deadlines still wake it directly. Avoid rebuilding an idle menu every second.
            Duration::from_secs(60)
        }
    }

    fn turn(&mut self, screen: &mut Screen<K, W>, message: &Message, waiting: &mut VecDeque<Message>) -> io::Result<bool> {
        self.run_turn(screen, message, TurnOrigin::Owner, waiting)
    }

    fn next_auto(&mut self, screen: &mut Screen<K, W>, waiting: &mut VecDeque<Message>) -> io::Result<Option<bool>> {
        if !waiting.is_empty() {
            if self.pending_goal.is_some() {
                self.pause_goal(screen)?;
            }
            return Ok(None);
        }
        let Some(pending) = self.take_pending_goal() else {
            return Ok(None);
        };
        if self.asking.plans() || std::mem::take(&mut self.handoff_pause) {
            self.pause_goal(screen)?;
            return Ok(Some(true));
        }
        crate::chat::show_message(screen, &pending.message)?;
        let keep_going = self.run_turn(screen, &pending.message, pending.origin, waiting)?;
        Ok(Some(keep_going))
    }

    fn catch_up(&mut self, screen: &mut Screen<K, W>, waiting: &mut VecDeque<Message>) -> io::Result<bool> {
        waiting.extend(self.queued.drain(..));
        if self.goal_storage.take_warning() {
            screen.say("Eva could not update the saved goal. Reopening this chat may show an earlier goal or none.", Paint::warn)?;
        }
        self.first_choice(screen)?;
        self.hear(screen)?;
        // Before a queued message prints (e.g. `eva -c "..."` or first-model pick), finish opening
        // the earlier chat and deciding the model so the order and head stay true.
        if !waiting.is_empty() && (self.opening || (!self.decided && self.chosen.is_none())) {
            let since = Instant::now();
            self.sending = true;
            while self.opening || (!self.decided && self.chosen.is_none()) {
                self.hear(screen)?;
                if !self.opening && (self.decided || self.chosen.is_some()) {
                    break;
                }
                let words = if self.opening { "Opening the chat" } else { "Looking for a model" };
                screen.work(Some(Work { doing: Doing::Other(words.into()), since, heard: Instant::now(), stop: "Esc" }));
                match screen.poll(LOOK, true)? {
                    Some(Action::Leave) => {
                        self.sending = false;
                        screen.work(None);
                        return Ok(false);
                    }
                    Some(Action::Escape | Action::Interrupt) => {
                        screen.editor().give_back(waiting.drain(..));
                        break;
                    }
                    Some(Action::Submit(message)) => waiting.push_back(crate::login::hide(message)),
                    Some(Action::Steps) => steps_window(screen, &self.facts, &mut || true)?,
                    Some(Action::Press(Press::Helpers)) => helpers_window(screen, &self.facts, "", &mut || true)?,
                    Some(Action::Press(_)) | None => {}
                }
            }
            screen.work(None);
            self.sending = false;
        }
        if !waiting.is_empty() && self.decided && self.chosen.is_none() {
            if !self.choose_model_for(screen, "Who should answer?", "", true)? {
                screen.editor().give_back(waiting.drain(..));
            }
        }
        if std::mem::take(&mut self.handoff_pause) {
            if !waiting.is_empty() {
                screen.editor().give_back(waiting.drain(..));
                screen.say("Nothing was sent. Your message is back in the line.\n", Paint::dim)?;
            }
            if self.pending_goal.is_some() {
                self.pause_goal(screen)?;
            }
        }
        self.show(screen);
        // At the door: Eva has opened, and nothing was sent yet.
        if waiting.is_empty()
            && self.pending_goal.is_none()
            && self.head.is_none()
            && self.looked
            && self.decided
            && !self.opening
            && !std::mem::replace(&mut self.at_the_door, true)
        {
            if self.ask_about_the_folder(screen)? && !self.offer_env_service_account_at_door(screen, waiting)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn go_on_from_head(&mut self, screen: &mut Screen<K, W>) -> io::Result<()> {
        self.show(screen);
        self.close_head(screen)
    }

    fn nothing_typed(&mut self, screen: &mut Screen<K, W>) -> io::Result<()> {
        if self.decided && self.chosen.is_none() {
            self.choose_model(screen, "Which model should Eva use?", "")?;
        }
        Ok(())
    }

    fn command(&mut self, screen: &mut Screen<K, W>, name: &str, rest: &str) -> io::Result<Then> {
        self.act(screen, name, rest)
    }
}

/// Show the directive notice in a conversation only when the person cannot already see it from the
/// coloured words in their sent message: without colour (`NO_COLOR`), in `Motion::Words`, or when
/// it names a concrete thinking level or unavailable helpers.
fn directive_notice(
    directives: &eva_helpers::Directives,
    deepest_level: Option<&str>,
    max_helpers: usize,
    motion: eva_tui::Motion,
    depth: eva_tui::Depth,
) -> Option<String> {
    let coloured = motion != eva_tui::Motion::Words
        && !matches!(depth, eva_tui::Depth::Plain | eva_tui::Depth::None);
    if coloured && !directives.notice_adds_fact(deepest_level, max_helpers) {
        return None;
    }
    directives.notice(deepest_level, max_helpers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_says_that_its_last_answer_never_came() {
        let folder = tempfile::tempdir().unwrap();
        let mut session = Session::create(folder.path(), "one").unwrap();
        assert_eq!(cut_off(&session), None, "nothing was said");
        session.append_message(Said::user("count")).unwrap();
        assert!(cut_off(&session).unwrap().starts_with("This message has no answer yet."));
        let call = eva_harness::ToolCall { id: "1".into(), name: "list_dir".into(), arguments: "{}".into(), provider_data: None };
        session.append_message(Said::Assistant { content: "I look.".into(), reasoning: None, tool_calls: vec![call], provider_data: None }).unwrap();
        assert!(cut_off(&session).unwrap().starts_with("This work was cut off"));
        session.append_message(Said::Assistant { content: "Three.".into(), reasoning: None, tool_calls: Vec::new(), provider_data: None }).unwrap();
        assert_eq!(cut_off(&session), None);
    }

    #[test]
    fn the_end_waits_for_the_work_but_not_for_ever() {
        let (cancel, over) = (eva_harness::Cancel::new(), Arc::new(AtomicBool::new(false)));
        let stopped = std::sync::atomic::AtomicUsize::new(0);
        let stop = || {
            assert!(cancel.is_stopped() && !cancel.is_by_person());
            stopped.fetch_add(1, Ordering::SeqCst);
        };
        let start = Instant::now();
        wind_up_with(&cancel, &over, stop);
        assert!(cancel.is_stopped() && !cancel.is_by_person() && start.elapsed() < Duration::from_secs(4));
        assert_eq!(stopped.load(Ordering::SeqCst), 1);
        cancel.reset();
        over.store(true, Ordering::SeqCst);
        let start = Instant::now();
        wind_up_with(&cancel, &over, stop);
        assert!(cancel.is_stopped() && !cancel.is_by_person() && start.elapsed() < Duration::from_secs(1));
        assert_eq!(stopped.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn offer_names_ctrl_x_and_model_instead_of_enter() {
        let (mut screen, paper) = eva_tui::testing::Reader::sit((80, 24), Vec::new());
        offer(&mut screen, &[("Demo 32B".into(), "this computer, free".into())]).unwrap();
        screen.close().unwrap();
        let shown = paper.text();
        assert!(shown.contains("Ctrl+X or /model opens the list. Or just write: Eva asks then."), "{shown}");
        assert!(shown.contains("/login signs in to a plan or a service."), "{shown}");
        assert!(!shown.contains("Enter on the empty line"), "{shown}");
    }

    #[test]
    fn directive_notice_skips_redundant_line_when_coloured_and_keeps_it_when_needed() {
        use eva_helpers::Directives;
        use eva_tui::{Depth, Motion};

        let swarm = Directives { workers: true, deep: false };
        let deep = Directives { workers: false, deep: true };
        let both = Directives { workers: true, deep: true };

        // Coloured conversation: redundant lines go.
        assert_eq!(directive_notice(&swarm, None, 4, Motion::Full, Depth::True), None);
        assert_eq!(directive_notice(&both, None, 4, Motion::Full, Depth::True), None);
        assert_eq!(directive_notice(&both, Some("default"), 4, Motion::Still, Depth::Basic), None);
        assert_eq!(directive_notice(&deep, None, 4, Motion::Full, Depth::Palette), None);

        // NO_COLOR, plain, and Motion::Words keep the line.
        assert_eq!(
            directive_notice(&both, None, 4, Motion::Full, Depth::None).as_deref(),
            Some("Swarm and ultrathink: up to 4 helpers work on this message.")
        );
        assert_eq!(
            directive_notice(&both, None, 4, Motion::Words, Depth::True).as_deref(),
            Some("Swarm and ultrathink: up to 4 helpers work on this message.")
        );

        // A concrete thinking level or unavailable helpers always stay, even with colour.
        assert_eq!(
            directive_notice(&deep, Some("high"), 4, Motion::Full, Depth::True).as_deref(),
            Some("Ultrathink: thinking at high for this message.")
        );
        assert_eq!(
            directive_notice(&both, Some("high"), 4, Motion::Full, Depth::True).as_deref(),
            Some("Swarm and ultrathink: up to 4 helpers, thinking at high for this message.")
        );
        assert_eq!(
            directive_notice(&swarm, None, 0, Motion::Full, Depth::True).as_deref(),
            Some("Swarm: helpers are not available here.")
        );
    }

    #[test]
    fn resuming_an_old_folder_chat_without_a_kept_mode_starts_in_the_usual_mode() {
        let dir = tempfile::tempdir().unwrap();
        let (data, project) = (dir.path().join("data"), dir.path().join("demo-repo"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        eva_worklevel::set(&data, eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        let (chat_a, held_a) = chats::create(&data, &project.to_string_lossy(), WHO).unwrap();
        let (chat_b, held_b) = chats::create(&data, &project.to_string_lossy(), WHO).unwrap();
        let (id_a, id_b, path_b) = (chat_a.id().to_string(), chat_b.id().to_string(), chat_b.path().to_path_buf());
        drop((chat_a, held_a, chat_b, held_b));

        let seed = Seed { data: data.clone(), folder: project.clone(), wishes: Wishes::read(&data, None), last: Last::default(), full_access: false };
        let mut side = FolderSide::new(seed, crate::chat::ChatArgs::of(&[]).common, Which::New);
        side.decided = true;
        let (mut screen, _) = eva_tui::testing::Reader::sit((80, 24), Vec::new());

        // Choose a mode in chat A; /new keeps it.
        side.asking.set_mode(Mode::Strict);
        side.begin_new(&mut screen).unwrap();
        assert_eq!(side.asking.mode(), Mode::Strict);

        // Resuming an old chat B without a kept mode starts in the usual mode and writes nothing down for B.
        side.go_on(&mut screen, chats::open(&data, &id_b, WHO).unwrap()).unwrap();
        assert_eq!(side.asking.mode(), Mode::Smart);
        side.asking.keep_beside(side.saved.current().unwrap().path());
        assert!(!path_b.with_extension("asks").exists(), "A's mode must not be written down for B");

        // Full access turned on for this window stays on across /resume.
        side.asking.choose_full_access(FullFor::Program);
        side.go_on(&mut screen, chats::open(&data, &id_a, WHO).unwrap()).unwrap();
        assert!(side.asking.full() && side.asking.mode() == Mode::Full);
    }

    #[test]
    fn switching_destinations_in_folder_chat_warns_before_sending_and_stays_reversible() {
        let dir = tempfile::tempdir().unwrap();
        let (data, project, other_repo) = (
            dir.path().join("data"),
            dir.path().join("demo-repo"),
            dir.path().join("other-repo"),
        );
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&other_repo).unwrap();
        eva_worklevel::set(&data, eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        std::fs::write(
            data.join("eva.toml"),
            concat!(
                "[[lanes]]\n",
                "id = \"home-1\"\n",
                "label = \"Demo 32B\"\n",
                "kind = \"openai\"\n",
                "enabled = true\n",
                "base_url = \"http://127.0.0.1:9/v1\"\n",
                "model = \"demo-32b\"\n",
            ),
        )
        .unwrap();

        let local = Chosen { lane: "home-1".into(), name: "Demo 32B".into(), ..Chosen::default() };
        let agy = Chosen {
            program: "agy".into(),
            model: "gemini-4-carbon".into(),
            name: "Gemini 4 Carbon".into(),
            cost: "your plan".into(),
            ..Chosen::default()
        };
        // Keep Antigravity in `last.used()` under a second folder so switching in `project` keeps it selectable.
        let seeded_last = last::keep(&data, |l| {
            l.chose(&other_repo, &agy, 1);
            l.chose(&project, &local, 2);
        });

        let seed = Seed {
            data: data.clone(),
            folder: project.clone(),
            wishes: Wishes::read(&data, None),
            last: seeded_last,
            full_access: false,
        };
        let mut side = FolderSide::new(seed, crate::chat::ChatArgs::of(&[]).common, Which::New);
        side.decided = true;
        side.chosen = Some(local.clone());
        let (mut screen, paper) = eva_tui::testing::Reader::sit((80, 24), Vec::new());

        // 1. Empty chat: switching to a program emits no handoff warning.
        let before_empty = paper.text().len();
        assert!(side.choose_model_for(&mut screen, TITLE, "Gemini 4 Carbon", false).unwrap());
        let out_empty = paper.text()[before_empty..].to_string();
        assert!(out_empty.contains("Gemini 4 Carbon high answers from your next message."), "{out_empty}");
        assert!(!out_empty.contains("Next message"), "{out_empty}");

        // 2. Ongoing short chat answered by `local`: switching to Antigravity warns before sending,
        //    wraps cleanly to 80 columns, and works with NO_COLOR (Paint::PLAIN).
        let (mut short_chat, held_short) = chats::create(&data, &project.to_string_lossy(), WHO).unwrap();
        let (model_enc, settings) = local.session_header(&data).unwrap();
        short_chat.use_model(model_enc, settings).unwrap();
        short_chat.append_message(Said::user("Check the build")).unwrap();
        short_chat.append_message(Said::assistant("All clear.", None, Vec::new())).unwrap();
        let short_id = short_chat.id().to_string();
        drop((short_chat, held_short));

        side.go_on(&mut screen, chats::open(&data, &short_id, WHO).unwrap()).unwrap();
        let before_switch = paper.text().len();
        assert!(side.choose_model_for(&mut screen, TITLE, "Gemini 4 Carbon", false).unwrap());
        let out_switch = paper.text()[before_switch..].to_string();
        assert!(out_switch.contains("Gemini 4 Carbon high answers from your next message."), "{out_switch}");
        assert!(
            out_switch.contains("Next message will send this chat to Antigravity. /new starts fresh."),
            "{out_switch}"
        );
        for line in eva_tui::wrap(
            "Next message will send this chat to Antigravity. /new starts fresh.",
            80,
        ) {
            assert!(eva_tui::width(&line) <= 80, "overflowed 80 columns: {line}");
            assert!(!Paint::warn(Paint::PLAIN, &line).contains('\x1b'), "NO_COLOR emitted escape");
        }
        // Nothing was sent or appended to the transcript.
        assert_eq!(side.saved.current().unwrap().messages().len(), 2);

        // 3. Changing thinking level on Antigravity produces no repeated warning.
        let before_effort = paper.text().len();
        assert!(side.choose_model_for(&mut screen, TITLE, "Gemini 4 Carbon low", false).unwrap());
        let out_effort = paper.text()[before_effort..].to_string();
        assert!(out_effort.contains("Gemini 4 Carbon low answers from your next message."), "{out_effort}");
        assert!(!out_effort.contains("Next message"), "{out_effort}");

        // 4. Changing mind and switching back to `local` before sending produces no misleading warning.
        let before_back = paper.text().len();
        assert!(side.choose_model_for(&mut screen, TITLE, "Demo 32B", false).unwrap());
        let out_back = paper.text()[before_back..].to_string();
        assert!(out_back.contains("Demo 32B answers from your next message."), "{out_back}");
        assert!(!out_back.contains("Next message"), "{out_back}");

        // 5. Starting /new clears the history so subsequent switches emit no warning.
        side.begin_new(&mut screen).unwrap();
        let before_after_new = paper.text().len();
        assert!(side.choose_model_for(&mut screen, TITLE, "Gemini 4 Carbon", false).unwrap());
        let out_after_new = paper.text()[before_after_new..].to_string();
        assert!(!out_after_new.contains("Next message"), "{out_after_new}");

        // 6. Resuming a longer chat directly with another destination (`eva -c -m agy`) reports
        //    partial history accurately before the user enters a message.
        let (mut long_chat, held_long) = chats::create(&data, &project.to_string_lossy(), WHO).unwrap();
        let (model_enc, settings) = local.session_header(&data).unwrap();
        long_chat.use_model(model_enc, settings).unwrap();
        for i in 0..10 {
            if i % 2 == 0 {
                long_chat.append_message(Said::user(format!("Question {i}"))).unwrap();
            } else {
                long_chat.append_message(Said::assistant(format!("Answer {i}"), None, Vec::new())).unwrap();
            }
        }
        let long_id = long_chat.id().to_string();
        drop((long_chat, held_long));

        side.chosen = Some(agy.clone());
        side.chosen_first = true;
        let before_resume = paper.text().len();
        side.go_on(&mut screen, chats::open(&data, &long_id, WHO).unwrap()).unwrap();
        let out_resume = paper.text()[before_resume..].to_string();
        assert!(
            out_resume.contains("Next message will send part of this chat to Antigravity. /new starts fresh."),
            "{out_resume}"
        );

        // 7. Picker saved a new choice (`agy`) with no new message before exit: resuming without `-m`
        //    still warns, and switching back to `local` (which actually answered) does not warn.
        let (mut picker_saved, held_saved) = chats::create(&data, &project.to_string_lossy(), WHO).unwrap();
        let (model_enc, settings) = local.session_header(&data).unwrap();
        picker_saved.use_model(model_enc, settings).unwrap();
        picker_saved.append_message(Said::user("Explain this")).unwrap();
        picker_saved.append_message(Said::assistant("Here is how it works.", None, Vec::new())).unwrap();
        let (agy_enc, agy_settings) = agy.session_header(&data).unwrap();
        picker_saved.use_model(agy_enc, agy_settings).unwrap();
        let picker_saved_id = picker_saved.id().to_string();
        drop((picker_saved, held_saved));

        side.chosen = None;
        side.chosen_first = false;
        let before_saved = paper.text().len();
        side.go_on(&mut screen, chats::open(&data, &picker_saved_id, WHO).unwrap()).unwrap();
        let out_saved = paper.text()[before_saved..].to_string();
        assert!(
            out_saved.contains("Next message will send this chat to Antigravity. /new starts fresh."),
            "{out_saved}"
        );
        let before_return = paper.text().len();
        assert!(side.choose_model_for(&mut screen, TITLE, "Demo 32B", false).unwrap());
        let out_return = paper.text()[before_return..].to_string();
        assert!(!out_return.contains("Next message"), "{out_return}");

        // 8. Immediate-send (`answers_now = true`) on an existing chat pauses sending instead of
        //    saying "answers now" and shipping the transcript before the person reads the warning.
        let before_now = paper.text().len();
        assert!(side.choose_model_for(&mut screen, TITLE, "Gemini 4 Carbon", true).unwrap());
        let out_now = paper.text()[before_now..].to_string();
        assert!(out_now.contains("Gemini 4 Carbon high answers from your next message."), "{out_now}");
        assert!(!out_now.contains("answers now."), "{out_now}");
        assert!(
            out_now.contains("Next message will send this chat to Antigravity. /new starts fresh."),
            "{out_now}"
        );
        assert!(side.handoff_pause);
        let mut queued = VecDeque::from([Message::sent("queued prompt")]);
        side.catch_up(&mut screen, &mut queued).unwrap();
        assert!(queued.is_empty(), "queued prompt should be returned to the input line");
        assert_eq!(screen.editor().text(), "queued prompt");
    }

    #[test]
    fn resuming_with_only_a_model_keeps_the_saved_account_server_or_lane() {
        let dir = tempfile::tempdir().unwrap();
        let (data, project) = (dir.path().join("data"), dir.path().join("demo-repo"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        eva_worklevel::set(&data, eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        std::fs::write(
            data.join("eva.toml"),
            concat!(
                "[[lanes]]\n",
                "id = \"paid\"\n",
                "label = \"Paid Cloud\"\n",
                "kind = \"openai\"\n",
                "enabled = true\n",
                "base_url = \"http://127.0.0.1:8/v1\"\n",
                "api_key_env = \"DEMO_PAID_KEY\"\n",
                "model = \"paid-large\"\n",
                "\n",
                "[[lanes]]\n",
                "id = \"home-1\"\n",
                "label = \"Demo 32B\"\n",
                "kind = \"openai\"\n",
                "enabled = true\n",
                "base_url = \"http://127.0.0.1:9/v1\"\n",
                "model = \"demo-32b\"\n",
            ),
        )
        .unwrap();

        let plan_id = "vp_0123456789abcdef0123456789abcdef";
        super::super::accounts::tests::save_plan(&data, plan_id, "Personal", "ready");
        let paid = Chosen { lane: "paid".into(), name: "Paid Cloud".into(), ..Chosen::default() };
        // Folder's last choice and first configured lane are both the paid provider.
        let last = last::keep(&data, |l| l.chose(&project, &paid, 10));
        let seed = || Seed {
            data: data.clone(),
            folder: project.clone(),
            wishes: Wishes::read(&data, None),
            last: last.clone(),
            full_access: false,
        };
        let save = |chosen: &Chosen| {
            let (mut chat, _held) = chats::create(&data, &project.to_string_lossy(), WHO).unwrap();
            let (enc, settings) = chosen.session_header(&data).unwrap();
            chat.use_model(enc, settings).unwrap();
            chat.append_message(Said::user("Continue here")).unwrap();
            chat.id().to_string()
        };

        // 1. Saved ChatGPT plan chat resumed with `eva -c --model demo-mini` (no account/lane/server)
        //    must stay on the saved plan account and never switch to `paid`.
        let saved_plan = Chosen {
            account: plan_id.into(),
            provider: "chatgpt".into(),
            model: "demo-plan".into(),
            effort: "high".into(),
            ..Chosen::default()
        };
        let plan_chat_id = save(&saved_plan);

        let mut side = FolderSide::new(seed(), crate::chat::ChatArgs::of(&["-c", "--model", "demo-mini"]).common, Which::Last);
        let (mut screen, paper) = eva_tui::testing::Reader::sit((140, 38), Vec::new());
        side.go_on(&mut screen, chats::open(&data, &plan_chat_id, WHO).unwrap()).unwrap();
        let chosen = side.chosen.as_ref().expect("saved plan choice must stay decided");
        assert_eq!(chosen.account, plan_id, "must keep saved plan account instead of paid lane");
        assert!(chosen.lane.is_empty(), "must not substitute paid lane: {chosen:?}");
        assert_eq!(chosen.model, "demo-mini");
        assert_eq!(chosen.effort, "high");
        assert!(!paper.text().contains("Next message"), "same plan account must not warn: {}", paper.text());

        drop(side);

        // 2. Saved direct server + key_env chat resumed with `--session <id> --model demo-small`
        //    must keep that server and key_env instead of switching to `paid`.
        let saved_server = Chosen {
            server: "http://127.0.0.1:9/v1".into(),
            key_env: "DEMO_LOCAL_KEY".into(),
            model: "demo-32b".into(),
            ..Chosen::default()
        };
        let server_chat_id = save(&saved_server);

        let mut side = FolderSide::new(
            seed(),
            crate::chat::ChatArgs::of(&["--session", &server_chat_id, "--model", "demo-small"]).common,
            Which::Named(server_chat_id.clone()),
        );
        side.go_on(&mut screen, chats::open(&data, &server_chat_id, WHO).unwrap()).unwrap();
        let chosen = side.chosen.as_ref().unwrap();
        assert_eq!(chosen.server, "http://127.0.0.1:9/v1");
        assert_eq!(chosen.key_env, "DEMO_LOCAL_KEY");
        assert!(chosen.lane.is_empty());
        assert_eq!(chosen.model, "demo-small");

        // 3. `/resume` mid-session after starting with `--model demo-small` (even when another model
        //    was already active/ready in the session) must resume the target chat's saved lane, not
        //    silently keep `paid`.
        let home = Chosen { lane: "home-1".into(), name: "Demo 32B".into(), ..Chosen::default() };
        let home_chat_id = save(&home);

        let mut side = FolderSide::new(seed(), crate::chat::ChatArgs::of(&["--model", "demo-small"]).common, Which::New);
        side.decided = true;
        side.chosen = Some(Chosen { model: "demo-small".into(), ..paid.clone() });
        // Simulate an already-ready unrelated destination before `/resume`.
        side.program = Some((eva_programs::Agent::Antigravity, PathBuf::from("agy")));
        side.go_on(&mut screen, chats::open(&data, &home_chat_id, WHO).unwrap()).unwrap();
        let chosen = side.chosen.as_ref().unwrap();
        assert_eq!(chosen.lane, "home-1", "/resume must keep target chat's saved lane");
        assert_eq!(chosen.model, "demo-small");

        drop(side);

        // 4. Stale signed-out account on resume with `--model`: keeps the signed-out account
        //    instead of silently moving to `paid`, and cancelling `/model` clears the stale choice.
        rusqlite::Connection::open(data.join("eva.db"))
            .unwrap()
            .execute("DELETE FROM agent_profiles", [])
            .unwrap();
        let mut side = FolderSide::new(seed(), crate::chat::ChatArgs::of(&["-c", "--model", "demo-mini"]).common, Which::Last);
        side.go_on(&mut screen, chats::open(&data, &plan_chat_id, WHO).unwrap()).unwrap();
        assert_eq!(side.chosen.as_ref().unwrap().account, plan_id);
        assert!(models::is_left(&data, side.chosen.as_ref().unwrap()));
        side.dead = Some("Account is signed out.".into());
        let (mut cancel_screen, _) = eva_tui::testing::Reader::sit(
            (80, 24),
            vec![(TITLE, vec![eva_tui::testing::press(eva_tui::KeyCode::Esc)])],
        );
        assert!(!side.choose_model_for(&mut cancel_screen, TITLE, "", false).unwrap());
        assert!(side.chosen.is_none() && side.dead.is_none(), "cancelling after a signed-out account must clear stale state");

        // 5. Removed Vertex API-key lane on resume with `--model`: keeps the saved lane ID instead
        //    of falling back to `paid` or Google sign-in.
        let (mut vkey_chat, held_vkey) = chats::create(&data, &project.to_string_lossy(), WHO).unwrap();
        vkey_chat
            .use_model(
                "vertex:gemini-4-neon",
                std::collections::BTreeMap::from([
                    ("lane".into(), "gone-vkey".into()),
                    ("sign_in".into(), crate::harness_cmd::BY_KEY.into()),
                ]),
            )
            .unwrap();
        vkey_chat.append_message(Said::user("Keep this on gone-vkey")).unwrap();
        let vkey_chat_id = vkey_chat.id().to_string();
        drop((vkey_chat, held_vkey));

        let mut side = FolderSide::new(
            seed(),
            crate::chat::ChatArgs::of(&["--session", &vkey_chat_id, "--model", "gemini-4-carbon"]).common,
            Which::Named(vkey_chat_id.clone()),
        );
        side.go_on(&mut screen, chats::open(&data, &vkey_chat_id, WHO).unwrap()).unwrap();
        let chosen = side.chosen.as_ref().unwrap();
        assert_eq!(chosen.lane, "gone-vkey", "removed API-key lane must not silently fall back");
        assert_eq!(chosen.model, "gemini-4-carbon");
        let reach_args = chosen.args(&side.args);
        assert_eq!(reach_args.lane.as_deref(), Some("gone-vkey"));
        assert_eq!(reach_args.model.as_deref(), Some("gemini-4-carbon"));
        assert!(reach_args.provider.is_none() && reach_args.server.is_none() && reach_args.account.is_none());

        // 6. Deliberate switch via explicit `--lane paid` still switches and warns before sending
        //    existing messages from `home-1` to `paid`.
        let mut side = FolderSide::new(
            seed(),
            crate::chat::ChatArgs::of(&["-c", "--lane", "paid", "--model", "paid-small"]).common,
            Which::Last,
        );
        let before_warn = paper.text().len();
        side.go_on(&mut screen, chats::open(&data, &home_chat_id, WHO).unwrap()).unwrap();
        let out_warn = paper.text()[before_warn..].split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            out_warn.contains("Next message can send up to this whole chat to another local server. /new starts fresh."),
            "deliberate switch via --lane must still warn: {out_warn}"
        );
    }

    #[test]
    fn env_service_account_offer_accepts_declines_and_never_leaks_path_or_secret() {
        use eva_tui::testing::{press, Reader};
        use eva_tui::KeyCode;

        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let sa_dir = home.join("my keys");
        std::fs::create_dir_all(&sa_dir).unwrap();
        let sa = sa_dir.join("my sa.json");
        let secret = "sample-account-value-for-offer-must-never-appear";
        std::fs::write(
            &sa,
            format!(r#"{{"type":"service_account","project_id":"demo-proj","private_key":"{secret}"}}"#),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&sa, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        let tilde_path = "~/my keys/my sa.json";

        // 1. Accepting with one Enter in 80x24 verifies then saves credentials_file and never leaks path or secret.
        let data = tmp.path().join("data-accept");
        std::fs::create_dir_all(&data).unwrap();
        let verified = Arc::new(AtomicBool::new(false));
        let verified_bg = Arc::clone(&verified);
        let expected_sa = sa.clone();
        let (mut screen, paper) = Reader::sit(
            (80, 24),
            vec![("GOOGLE_APPLICATION_CREDENTIALS", vec![press(KeyCode::Enter)])],
        );
        let chosen = offer_env_service_account_with(&mut screen, &data, Some(tilde_path), &home, move |p| {
            assert_eq!(p, expected_sa);
            verified_bg.store(true, Ordering::SeqCst);
            Ok(())
        })
        .unwrap()
        .expect("accepted");
        assert!(verified.load(Ordering::SeqCst));
        assert_eq!(chosen.lane, "gemini");
        assert_eq!(chosen.model, eva_model_vertex::GEMINI_CHOICES[0]);
        let toml = std::fs::read_to_string(data.join("eva.toml")).unwrap();
        assert!(toml.contains("credentials_file = \"~/my keys/my sa.json\"") && toml.contains("demo-proj"), "{toml}");
        assert!(!toml.contains(secret));
        let shown = paper.text();
        assert!(!shown.contains(secret) && !shown.contains("my sa.json") && !shown.contains("my keys"), "{shown}");
        #[cfg(unix)]
        assert!(shown.contains("0644"), "{shown}");

        // 2. Once an enabled lasting Vertex lane exists, nothing is offered.
        let (mut screen_skip, _) = Reader::sit((80, 24), vec![]);
        assert!(offer_env_service_account_with(&mut screen_skip, &data, Some(tilde_path), &home, |_| unreachable!()).unwrap().is_none());

        // 3. Motion::Words ("1" + Enter) works cleanly in 80x24, even with a disabled lasting lane.
        let data_words = tmp.path().join("data-words");
        std::fs::create_dir_all(&data_words).unwrap();
        std::fs::write(
            data_words.join("eva.toml"),
            "[[lanes]]\nid = \"old\"\nkind = \"vertex\"\nenabled = false\nmodel = \"gemini-4-neon\"\napi_key_file = \"~/gone.key\"\n",
        )
        .unwrap();
        let (mut screen2, paper2) = Reader::sit(
            (80, 24),
            vec![("GOOGLE_APPLICATION_CREDENTIALS", vec![press(KeyCode::Char('1')), press(KeyCode::Enter)])],
        );
        screen2.set_motion(Motion::Words);
        assert!(offer_env_service_account_with(&mut screen2, &data_words, Some(tilde_path), &home, |_| Ok(())).unwrap().is_some(), "{}", paper2.text());

        // 4. Declining ("No") writes nothing and never runs the verifier.
        let data_no = tmp.path().join("data-no");
        std::fs::create_dir_all(&data_no).unwrap();
        let decline_checked = Arc::new(AtomicBool::new(false));
        let decline_checked_bg = Arc::clone(&decline_checked);
        let (mut screen_no, _) = Reader::sit(
            (80, 24),
            vec![("GOOGLE_APPLICATION_CREDENTIALS", vec![press(KeyCode::Down), press(KeyCode::Enter)])],
        );
        assert!(offer_env_service_account_with(&mut screen_no, &data_no, Some(tilde_path), &home, move |_| {
            decline_checked_bg.store(true, Ordering::SeqCst);
            Ok(())
        }).unwrap().is_none());
        assert!(!decline_checked.load(Ordering::SeqCst), "verifier must not run when user declines");
        assert!(!data_no.join("eva.toml").exists());

        // 5. Accepting when gcloud is missing or SA check fails writes nothing and leaks no path/secret.
        for err_msg in [
            eva_router::GCLOUD_MISSING_FOR_SERVICE_ACCOUNT.to_string(),
            format!("bad credentials at {}", sa.display()),
        ] {
            let data_fail = tmp.path().join("data-fail");
            let _ = std::fs::remove_dir_all(&data_fail);
            std::fs::create_dir_all(&data_fail).unwrap();
            models::note_google_signin_expired(&data_fail);
            let (mut screen_fail, paper_fail) = Reader::sit(
                (80, 24),
                vec![("GOOGLE_APPLICATION_CREDENTIALS", vec![press(KeyCode::Enter)])],
            );
            assert!(offer_env_service_account_with(&mut screen_fail, &data_fail, Some(tilde_path), &home, move |_| Err(err_msg)).unwrap().is_none());
            assert!(!data_fail.join("eva.toml").exists(), "failed check must not write eva.toml");
            assert!(models::google_signin_expired_unoffered(&data_fail));
            let fail_text = paper_fail.text();
            let normalized = fail_text.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(
                normalized.contains("Nothing was kept")
                    && !fail_text.contains("my sa.json")
                    && !fail_text.contains("my keys")
                    && !fail_text.contains(secret),
                "{fail_text}"
            );
        }

        // 6. Missing/wrong/projectless env file or None does not prompt or run verifier.
        let wrong = home.join("wrong.json");
        std::fs::write(&wrong, r#"{"type":"authorized_user"}"#).unwrap();
        let projectless = home.join("no-project.json");
        std::fs::write(&projectless, r#"{"type":"service_account","private_key":"made-up"}"#).unwrap();
        let (mut screen_none, _) = Reader::sit((80, 24), vec![]);
        assert!(offer_env_service_account_with(&mut screen_none, &data_no, None, &home, |_| unreachable!()).unwrap().is_none());
        assert!(offer_env_service_account_with(&mut screen_none, &data_no, Some(wrong.to_str().unwrap()), &home, |_| unreachable!()).unwrap().is_none());
        assert!(offer_env_service_account_with(&mut screen_none, &data_no, Some(projectless.to_str().unwrap()), &home, |_| unreachable!()).unwrap().is_none());
    }

    #[test]
    fn first_screen_env_service_account_offers_once_respects_draft_and_typed_keys_and_hides_secrets() {
        use eva_tui::testing::{key, press, Reader, Script};
        use eva_tui::{Editor, KeyCode};

        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let sa_dir = home.join("my keys");
        std::fs::create_dir_all(&sa_dir).unwrap();
        let sa = sa_dir.join("first sa.json");
        let secret = "sample-account-value-for-startup-must-never-appear";
        std::fs::write(
            &sa,
            format!(r#"{{"type":"service_account","project_id":"demo-first-proj","private_key":"{secret}"}}"#),
        )
        .unwrap();
        let tilde_path = "~/my keys/first sa.json";
        let bare = Chosen { provider: "vertex".into(), model: "gemini-4-neon".into(), ..Chosen::default() };
        let facts = Facts::default();

        // 1. Without recorded expiry (mere lack of a sign-in), the first screen does not prompt.
        let data = tmp.path().join("data-first");
        std::fs::create_dir_all(&data).unwrap();
        let (mut screen_idle, paper_idle) = Reader::sit((80, 24), vec![]);
        let mut waiting = VecDeque::new();
        assert_eq!(
            offer_env_service_account_on_first_screen(
                &mut screen_idle, &data, Some(&bare), Some(tilde_path), &home, &mut waiting, &facts
            )
            .unwrap(),
            FirstScreenOffer::Continue
        );
        assert!(paper_idle.text().is_empty());

        // 2. With recorded expiry and an existing draft in the editor, never interrupt or mark declined.
        models::note_google_signin_expired(&data);
        let (mut screen_draft, paper_draft) = Reader::sit((80, 24), vec![]);
        screen_draft.editor().set("work in progress");
        assert_eq!(
            offer_env_service_account_on_first_screen(
                &mut screen_draft, &data, Some(&bare), Some(tilde_path), &home, &mut waiting, &facts
            )
            .unwrap(),
            FirstScreenOffer::Continue
        );
        assert_eq!(screen_draft.editor().text(), "work in progress");
        assert!(paper_draft.text().is_empty());
        assert!(models::google_signin_expired_unoffered(&data));

        // 3. With pending typed keys arriving before the door, keep the typed key and do not prompt.
        let mut screen_typed = Screen::new(
            Script::new().sized(80, 24).now(key('h')),
            Vec::new(),
            Paint::PLAIN,
            Editor::default(),
        );
        assert_eq!(
            offer_env_service_account_on_first_screen(
                &mut screen_typed, &data, Some(&bare), Some(tilde_path), &home, &mut waiting, &facts
            )
            .unwrap(),
            FirstScreenOffer::Continue
        );
        assert_eq!(screen_typed.editor().text(), "h");
        assert!(models::google_signin_expired_unoffered(&data));

        // 4. With a queued message in `waiting`, never interrupt and keep marker armed.
        waiting.push_back("queued".into());
        let (mut screen_wait, paper_wait) = Reader::sit((80, 24), vec![]);
        assert_eq!(
            offer_env_service_account_on_first_screen(
                &mut screen_wait, &data, Some(&bare), Some(tilde_path), &home, &mut waiting, &facts
            )
            .unwrap(),
            FirstScreenOffer::Continue
        );
        assert_eq!(waiting.len(), 1);
        assert!(paper_wait.text().is_empty());
        waiting.clear();

        // 5. Idle first screen with recorded expiry offers once, accepts with one Enter, hides
        // path/project/secret, clears marker, and does not prompt again.
        let (mut screen_yes, paper_yes) = Reader::sit(
            (80, 24),
            vec![("GOOGLE_APPLICATION_CREDENTIALS", vec![press(KeyCode::Enter)])],
        );
        let accepted = offer_env_service_account_on_first_screen_with(
            &mut screen_yes, &data, Some(&bare), Some(tilde_path), &home, &mut waiting, &facts, |_| Ok(()),
        )
        .unwrap();
        let FirstScreenOffer::Prompted(Some(chosen)) = accepted else {
            panic!("expected accepted offer, got {accepted:?}");
        };
        assert_eq!(chosen.lane, "gemini");
        assert!(!models::google_signin_expired_unoffered(&data));
        let shown = paper_yes.text();
        assert!(
            !shown.contains(secret)
                && !shown.contains("first sa.json")
                && !shown.contains("my keys")
                && !shown.contains("demo-first-proj"),
            "{shown}"
        );
        let (mut screen_again, _) = Reader::sit((80, 24), vec![]);
        assert_eq!(
            offer_env_service_account_on_first_screen_with(
                &mut screen_again, &data, Some(&bare), Some(tilde_path), &home, &mut waiting, &facts, |_| unreachable!(),
            )
            .unwrap(),
            FirstScreenOffer::Continue
        );

        // 6. Declining on the first screen never runs the verifier, writes nothing to eva.toml, and suppresses repeat prompts.
        let data_no = tmp.path().join("data-first-no");
        std::fs::create_dir_all(&data_no).unwrap();
        models::note_google_signin_expired(&data_no);
        let first_decline_checked = Arc::new(AtomicBool::new(false));
        let first_decline_checked_bg = Arc::clone(&first_decline_checked);
        let (mut screen_no, _) = Reader::sit(
            (80, 24),
            vec![("GOOGLE_APPLICATION_CREDENTIALS", vec![press(KeyCode::Down), press(KeyCode::Enter)])],
        );
        assert_eq!(
            offer_env_service_account_on_first_screen_with(
                &mut screen_no, &data_no, Some(&bare), Some(tilde_path), &home, &mut waiting, &facts,
                move |_| {
                    first_decline_checked_bg.store(true, Ordering::SeqCst);
                    Ok(())
                },
            )
            .unwrap(),
            FirstScreenOffer::Prompted(None)
        );
        assert!(!first_decline_checked.load(Ordering::SeqCst), "first screen must not run verifier on decline");
        assert!(!data_no.join("eva.toml").exists());
        assert!(!models::google_signin_expired_unoffered(&data_no));
        models::note_google_signin_expired(&data_no);
        let (mut screen_no2, _) = Reader::sit((80, 24), vec![]);
        assert_eq!(
            offer_env_service_account_on_first_screen_with(
                &mut screen_no2, &data_no, Some(&bare), Some(tilde_path), &home, &mut waiting, &facts, |_| unreachable!(),
            )
            .unwrap(),
            FirstScreenOffer::Continue
        );
    }

    #[test]
    fn resumed_service_account_chat_refuses_removed_or_retyped_lane() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let project = dir.path().join("demo-repo");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        let seed = || {
            Seed::read(
                &crate::front::start::Disk,
                &data,
                &data.join("settings.toml"),
                project.clone(),
            )
        };
        let (mut screen, _) = eva_tui::testing::Reader::sit((80, 24), vec![]);
        let (mut sa_chat, held) = chats::create(&data, &project.to_string_lossy(), WHO).unwrap();
        sa_chat
            .use_model(
                "vertex:gemini-4-neon",
                std::collections::BTreeMap::from([
                    ("lane".into(), "sa-main".into()),
                    ("sign_in".into(), crate::harness_cmd::BY_SERVICE_ACCOUNT.into()),
                ]),
            )
            .unwrap();
        sa_chat.append_message(Said::user("Keep on service account")).unwrap();
        let chat_id = sa_chat.id().to_string();
        drop((sa_chat, held));

        // 1. Retyped to an API-key lane -> immediately refused without connecting.
        std::fs::write(
            data.join("eva.toml"),
            "[[lanes]]\nid = \"sa-main\"\nkind = \"vertex\"\nenabled = true\nmodel = \"gemini-4-neon\"\napi_key_env = \"DEMO_KEY\"\n",
        )
        .unwrap();
        let mut side = FolderSide::new(
            seed(),
            crate::chat::ChatArgs::of(&["--session", &chat_id]).common,
            Which::Named(chat_id.clone()),
        );
        side.go_on(&mut screen, chats::open(&data, &chat_id, WHO).unwrap()).unwrap();
        assert!(!side.reaching, "retyped service-account lane must not start connecting");
        let why = side.dead.as_deref().expect("retyped service-account lane must set dead reason");
        assert!(why.contains("sa-main") && why.contains("service account"), "{why}");

        drop(side);

        // 2. Removed lane alongside another Vertex lane -> refused instead of falling back.
        std::fs::write(
            data.join("eva.toml"),
            "[[lanes]]\nid = \"other-key\"\nkind = \"vertex\"\nenabled = true\nmodel = \"gemini-4-neon\"\napi_key_env = \"DEMO_KEY\"\n",
        )
        .unwrap();
        let mut side = FolderSide::new(
            seed(),
            crate::chat::ChatArgs::of(&["--session", &chat_id, "--model", "gemini-4-carbon"]).common,
            Which::Named(chat_id.clone()),
        );
        side.go_on(&mut screen, chats::open(&data, &chat_id, WHO).unwrap()).unwrap();
        assert!(!side.reaching);
        assert_eq!(side.chosen.as_ref().unwrap().lane, "sa-main");
        assert!(side.dead.as_deref().is_some_and(|w| w.contains("sa-main") && w.contains("service account")));
    }

    struct ResumeFixture {
        _dir: tempfile::TempDir,
        data: PathBuf,
        project: PathBuf,
    }

    impl ResumeFixture {
        fn new(lanes_toml: &str) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let data = dir.path().join("data");
            let project = dir.path().join("demo-repo");
            let sa_file = dir.path().join("demo-sa.json");
            std::fs::create_dir_all(&data).unwrap();
            std::fs::create_dir_all(&project).unwrap();
            eva_worklevel::set(&data, eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
            std::fs::write(
                &sa_file,
                r#"{"type":"service_account","project_id":"demo-sa-proj","private_key":"made-up"}"#,
            )
            .unwrap();
            let sa_quoted = serde_json::to_string(&sa_file.to_string_lossy().into_owned()).unwrap();
            std::fs::write(data.join("eva.toml"), lanes_toml.replace("__SA_FILE__", &sa_quoted)).unwrap();
            Self { _dir: dir, data, project }
        }

        fn seed(&self) -> Seed {
            Seed::read(
                &crate::front::start::Disk,
                &self.data,
                &self.data.join("settings.toml"),
                self.project.clone(),
            )
        }

        fn save_chat(&self, model: &str, settings: &[(&str, &str)]) -> String {
            let (mut chat, held) = chats::create(&self.data, &self.project.to_string_lossy(), WHO).unwrap();
            let map: std::collections::BTreeMap<String, String> =
                settings.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect();
            chat.use_model(model, map).unwrap();
            chat.append_message(Said::user("Earlier turn")).unwrap();
            chat.append_message(Said::assistant("Earlier reply.", None, Vec::new())).unwrap();
            let id = chat.id().to_string();
            drop((chat, held));
            id
        }

        fn resume(
            &self,
            chat_id: &str,
            extra_args: &[&str],
        ) -> (FolderSide, Screen<eva_tui::testing::Reader, eva_tui::testing::Paper>, eva_tui::testing::Paper) {
            let mut argv = vec!["--session", chat_id];
            argv.extend_from_slice(extra_args);
            let mut side = FolderSide::new(
                self.seed(),
                crate::chat::ChatArgs::of(&argv).common,
                Which::Named(chat_id.to_string()),
            );
            let (mut screen, paper) = eva_tui::testing::Reader::sit((100, 24), Vec::new());
            side.go_on(&mut screen, chats::open(&self.data, chat_id, WHO).unwrap()).unwrap();
            (side, screen, paper)
        }
    }

    #[test]
    fn resumed_chatgpt_lane_reused_as_local_refuses_silent_reroute() {
        let fx = ResumeFixture::new(concat!(
            "[[lanes]]\n",
            "id = \"shared-lane\"\n",
            "label = \"Reused Local\"\n",
            "kind = \"openai\"\n",
            "enabled = true\n",
            "base_url = \"http://127.0.0.1:9/v1\"\n",
            "model = \"demo-model\"\n",
        ));
        let chat_id = fx.save_chat("chatgpt:demo-model", &[("lane", "shared-lane")]);

        for (extra, expected_model) in [(&[][..], "demo-model"), (&["--model", "demo-other"][..], "demo-other")] {
            let (mut side, mut screen, paper) = fx.resume(&chat_id, extra);
            assert!(!side.reaching, "retyped ChatGPT->local lane must not start connecting ({extra:?})");
            assert!(side.connection.is_none());
            let why = side
                .dead
                .as_deref()
                .unwrap_or_else(|| panic!("retyped ChatGPT->local lane must record refusal ({extra:?})"));
            assert!(why.to_ascii_lowercase().contains("changed"), "{why}");
            let chosen = side.chosen.as_ref().unwrap();
            assert_eq!(chosen.lane, "shared-lane");
            assert_eq!(chosen.model, expected_model);

            let mut waiting = VecDeque::new();
            assert!(!side.get_ready(&mut screen, &mut waiting).unwrap(), "retry must stay refused ({extra:?})");
            assert!(!side.reaching && side.dead.is_some());
            assert!(paper.text().contains("Nothing was sent."), "{}", paper.text());
            drop(side);
        }
    }

    #[test]
    fn resumed_local_lane_with_changed_base_url_refuses_silent_reroute() {
        let fx = ResumeFixture::new(concat!(
            "[[lanes]]\n",
            "id = \"home-lane\"\n",
            "label = \"Moved Local\"\n",
            "kind = \"openai\"\n",
            "enabled = true\n",
            "base_url = \"http://127.0.0.1:10/v1\"\n",
            "model = \"demo-model\"\n",
        ));
        let chat_id = fx.save_chat(
            "local:demo-model",
            &[("lane", "home-lane"), ("server", "http://127.0.0.1:9/v1")],
        );

        for (extra, expected_model) in [(&[][..], "demo-model"), (&["--model", "demo-small"][..], "demo-small")] {
            let (mut side, mut screen, paper) = fx.resume(&chat_id, extra);
            assert!(!side.reaching, "local lane with moved base_url must not start connecting ({extra:?})");
            assert!(side.connection.is_none());
            let why = side
                .dead
                .as_deref()
                .unwrap_or_else(|| panic!("local lane with moved base_url must record refusal ({extra:?})"));
            assert!(why.to_ascii_lowercase().contains("changed"), "{why}");
            let chosen = side.chosen.as_ref().unwrap();
            assert_eq!(chosen.lane, "home-lane");
            assert_eq!(chosen.model, expected_model);

            let mut waiting = VecDeque::new();
            assert!(!side.get_ready(&mut screen, &mut waiting).unwrap(), "retry must stay refused ({extra:?})");
            assert!(!side.reaching && side.dead.is_some());
            assert!(paper.text().contains("Nothing was sent."), "{}", paper.text());
            drop(side);
        }
    }

    #[test]
    fn resumed_personal_google_lane_without_sign_in_refuses_service_account_reroute() {
        let fx = ResumeFixture::new(concat!(
            "[[lanes]]\n",
            "id = \"g-personal\"\n",
            "label = \"Google Main\"\n",
            "kind = \"vertex\"\n",
            "enabled = true\n",
            "project_id = \"demo-sa-proj\"\n",
            "location = \"global\"\n",
            "model = \"gemini-4-neon\"\n",
            "credentials_file = __SA_FILE__\n",
        ));
        // Old personal Google sessions do not store a `sign_in` key in settings.
        let chat_id = fx.save_chat("vertex:gemini-4-neon", &[("lane", "g-personal"), ("location", "global")]);

        for (extra, expected_model) in [
            (&[][..], "gemini-4-neon"),
            (&["--model", "gemini-4-carbon"][..], "gemini-4-carbon"),
        ] {
            let (mut side, mut screen, paper) = fx.resume(&chat_id, extra);
            assert!(
                !side.reaching,
                "personal Google lane retyped to service_account must not start connecting ({extra:?})"
            );
            assert!(side.connection.is_none());
            let why = side.dead.as_deref().unwrap_or_else(|| {
                panic!("personal Google lane retyped to service_account must record refusal ({extra:?})")
            });
            assert!(
                !why.contains("demo-sa.json") && !why.contains("demo-sa-proj") && !why.contains("made-up"),
                "refusal must not leak credentials path, project, or key: {why}"
            );
            let chosen = side.chosen.as_ref().unwrap();
            assert_eq!(chosen.lane, "g-personal");
            assert_eq!(chosen.model, expected_model);

            let mut waiting = VecDeque::new();
            assert!(!side.get_ready(&mut screen, &mut waiting).unwrap(), "retry must stay refused ({extra:?})");
            assert!(!side.reaching && side.dead.is_some());
            assert!(paper.text().contains("Nothing was sent."), "{}", paper.text());
            drop(side);
        }
    }

    #[test]
    fn resumed_unchanged_lane_remains_allowed_with_or_without_model_override() {
        let fx = ResumeFixture::new(concat!(
            "[[lanes]]\n",
            "id = \"home-ok\"\n",
            "label = \"Demo Local\"\n",
            "kind = \"openai\"\n",
            "enabled = true\n",
            "base_url = \"http://127.0.0.1:9/v1\"\n",
            "model = \"demo-model\"\n",
            "\n",
            "[[lanes]]\n",
            "id = \"g-personal\"\n",
            "label = \"Personal Google\"\n",
            "kind = \"vertex\"\n",
            "enabled = true\n",
            "project_id = \"demo-proj\"\n",
            "location = \"global\"\n",
            "model = \"gemini-4-neon\"\n",
        ));
        let local_id = fx.save_chat(
            "local:demo-model",
            &[("lane", "home-ok"), ("server", "http://127.0.0.1:9/v1")],
        );
        let google_id = fx.save_chat(
            "vertex:gemini-4-neon",
            &[("lane", "g-personal"), ("location", "global")],
        );

        for (chat_id, lane_id, cases) in [
            (&local_id, "home-ok", [(&[][..], "demo-model"), (&["--model", "demo-small"][..], "demo-small")]),
            (
                &google_id,
                "g-personal",
                [(&[][..], "gemini-4-neon"), (&["--model", "gemini-4-carbon"][..], "gemini-4-carbon")],
            ),
        ] {
            for (extra, expected_model) in cases {
                let (side, _screen, paper) = fx.resume(chat_id, extra);
                assert!(side.dead.is_none(), "unchanged lane {lane_id} must not be refused ({extra:?}): {:?}", side.dead);
                assert!(side.reaching, "unchanged lane {lane_id} must proceed to connect ({extra:?})");
                let chosen = side.chosen.as_ref().unwrap();
                assert_eq!(chosen.lane, lane_id);
                assert_eq!(chosen.model, expected_model);
                let reach_args = chosen.args(&side.args);
                assert_eq!(reach_args.lane.as_deref(), Some(lane_id));
                assert_eq!(reach_args.model.as_deref(), Some(expected_model));
                assert!(!paper.text().contains("Next message"), "unchanged lane must not warn: {}", paper.text());
                drop(side);
            }
        }
    }

    #[test]
    fn resumed_chat_explicit_model_switch_is_permitted_with_handoff_review() {
        let fx = ResumeFixture::new(concat!(
            "[[lanes]]\n",
            "id = \"home-moved\"\n",
            "label = \"Moved Local\"\n",
            "kind = \"openai\"\n",
            "enabled = true\n",
            "base_url = \"http://127.0.0.1:10/v1\"\n",
            "model = \"demo-model\"\n",
            "\n",
            "[[lanes]]\n",
            "id = \"other-home\"\n",
            "label = \"Backup 8B\"\n",
            "kind = \"openai\"\n",
            "enabled = true\n",
            "base_url = \"http://127.0.0.1:11/v1\"\n",
            "model = \"other-model\"\n",
        ));
        let chat_id = fx.save_chat(
            "local:demo-model",
            &[("lane", "home-moved"), ("server", "http://127.0.0.1:9/v1")],
        );

        // 1. Explicit `--lane other-home` on resume is permitted and shows the existing handoff review.
        let (mut side, mut screen, paper) = fx.resume(&chat_id, &["--lane", "other-home"]);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !side.decided {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let news = side.behind.recv_timeout(remaining).expect("explicit --lane must resolve");
            side.found(&mut screen, news).unwrap();
        }
        assert!(side.dead.is_none(), "explicit --lane must not be refused: {:?}", side.dead);
        assert!(side.reaching, "explicit --lane must proceed to connect");
        assert_eq!(side.chosen.as_ref().unwrap().lane, "other-home");
        let cli_out = paper.text().split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            cli_out.contains("Next message can send up to this whole chat to another local server. /new starts fresh."),
            "explicit --lane must preserve handoff review: {cli_out}"
        );
        drop(side);

        // 2. Interactive explicit choice (`choose_model_for`) clears any refusal, proceeds to connect,
        //    and pauses an immediate send behind the existing handoff review warning.
        let (mut side, mut screen, paper) = fx.resume(&chat_id, &[]);
        let before_pick = paper.text().len();
        assert!(side.choose_model_for(&mut screen, TITLE, "Backup 8B", true).unwrap());
        assert!(side.dead.is_none(), "explicit picker choice must clear refusal: {:?}", side.dead);
        assert!(side.reaching, "explicit picker choice must proceed to connect");
        assert_eq!(side.chosen.as_ref().unwrap().lane, "other-home");
        assert!(side.handoff_pause, "immediate send on explicit switch must pause for review");
        let pick_out = paper.text()[before_pick..].split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            pick_out.contains("Next message can send up to this whole chat to another local server. /new starts fresh."),
            "explicit picker switch must preserve handoff review: {pick_out}"
        );
    }
}
