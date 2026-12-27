//! `eva run` at a terminal: the steps, the plan, the work line and the end of a turn as in a chat,
//! only without a line to type in. When the output goes anywhere else, none of this is used.

use super::progress::finished;
use crate::asking_off::Allowed;
use super::AskPerson;
use crate::chat::local::{ask_in_chat, translate};
use crate::chat::place::Place;
use crate::chat::details::Details;
use crate::chat::facts::Facts;
use crate::chat::turn::{watch, TurnEvent};
use crate::chat::working::{pressed, Next, Pressed, Waiting, Worker, CAN_HAND_OFF};
use crate::chat::{at_terminal, Term};
use crate::terminal;
use eva_harness::{HarnessEvent, StopReason};
use eva_tui::{Editor, Keys, Message, Paint, RawMode, Screen, TerminalKeys};
use eva_turns::{Gauges, LiveMeter};
use std::io::{self, Write};
use std::path::PathBuf;

use std::sync::atomic::AtomicBool;
#[cfg(feature = "full")]
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// How often keys are looked at between two turns.
const LOOK: Duration = Duration::from_millis(50);

/// What the thread that owns the terminal is told between two turns.
enum Tell {
    Turn,
    Note(String),
}

/// Where notes and questions go while the terminal is taken, or nowhere.
#[derive(Clone, Default)]
pub(super) struct Taken(Arc<Mutex<Option<Sender<TurnEvent>>>>);

impl Taken {
    fn get(&self) -> Option<Sender<TurnEvent>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set(&self, send: Option<Sender<TurnEvent>>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = send;
    }

    /// The steps that are shown are kept beside this session.
    pub(super) fn steps_of(&self, session: &std::path::Path) {
        if let Some(send) = self.get() {
            let _ = send.send(TurnEvent::Details(Details::of_file(session.into())));
        }
    }

    /// Show a note in the turn that is on the screen. Says whether there is one.
    pub(super) fn note(&self, text: &str) -> bool {
        self.get().is_some_and(|send| send.send(TurnEvent::Note(text.to_string())).is_ok())
    }

    /// Show what the model waits for in the turn that is on the screen.
    pub(super) fn doing(&self, text: &str) {
        if let Some(send) = self.get() {
            let _ = send.send(TurnEvent::Doing(text.to_string()));
        }
    }

    /// Update the mode on the status line of the turn on screen.
    pub(super) fn asking(&self, allowed: Allowed) {
        if let Some(send) = self.get() {
            let _ = send.send(TurnEvent::Asking(allowed));
        }
    }

    /// Current turn event sender while the terminal screen is active.
    pub(super) fn sender(&self) -> Option<Sender<TurnEvent>> {
        self.get()
    }

    /// Ask in the turn that is on the screen, otherwise the way `plain` does.
    pub(super) fn ask(&self, mut plain: AskPerson) -> AskPerson {
        let taken = self.clone();
        Box::new(move |wanted| match taken.get() {
            Some(send) => ask_in_chat(&send, None)(wanted),
            None => plain(wanted),
        })
    }
}

/// What the status line tells about this run, and what a key can do to it.
pub(super) struct About {
    pub(super) folder: PathBuf,
    pub(super) model: String,
    pub(super) allowed: Allowed,
    pub(super) show_thinking: bool,
    /// `--check` runs after each turn.
    pub(super) check: bool,
    pub(super) meter: LiveMeter,
    pub(super) cancel: eva_harness::Cancel,
    /// Set when the person pressed Ctrl+B to move this run into the background.
    #[allow(dead_code)]
    pub(super) background: Arc<AtomicBool>,
    /// Whether this run's configuration can move into `eva-d` without losing fidelity.
    #[allow(dead_code)]
    pub(super) can_background: bool,
    /// Stops what the run started, when the person does not want to wait for the end.
    pub(super) leave: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// The terminal, for as long as the run needs it.
pub(super) struct Shown {
    taken: Taken,
    events: Sender<TurnEvent>,
    tell: Option<Sender<Tell>>,
    over: Receiver<()>,
    thread: Option<JoinHandle<()>>,
    in_turn: bool,
}

/// This terminal can show a run that way.
pub(super) fn wanted() -> bool {
    at_terminal() && eva_tui::fancy_terminal()
}

impl Shown {
    pub(super) fn start(taken: Taken, about: About) -> io::Result<Self> {
        eva_tui::ends_itself();
        let raw = RawMode::enter()?;
        let (events, heard) = channel();
        let (tell, told) = channel();
        let (done, over) = channel();
        let thread = std::thread::Builder::new().name("screen".into()).spawn(move || {
            let _raw = raw;
            let wishes = terminal::Wishes::here();
            let mut screen = Screen::new(TerminalKeys, io::stdout(), terminal::meet(&wishes), Editor::default()).without_input();
            terminal::put_on(&mut screen, &wishes, &about.folder, true);
            // The work goes on when nobody can watch it.
            let _ = turns(&mut screen, &told, &heard, &done, about);
            let _ = screen.close();
        })?;
        Ok(Self { taken, events, tell: Some(tell), over, thread: Some(thread), in_turn: false })
    }

    fn say(&self, what: Tell) {
        if let Some(tell) = &self.tell {
            let _ = tell.send(what);
        }
    }

    pub(super) fn begin(&mut self) {
        self.in_turn = true;
        self.taken.set(Some(self.events.clone()));
        self.say(Tell::Turn);
    }

    pub(super) fn event(&mut self, event: &HarnessEvent) {
        let event = match event {
            // The row at the end tells the first two. Nobody can answer "go on" to the others.
            HarnessEvent::TurnFinished { reason: StopReason::Completed | StopReason::Cancelled, .. } => None,
            HarnessEvent::TurnFinished { reason, steps } => Some(TurnEvent::Note(finished(reason, *steps))),
            event => translate(event),
        };
        if let Some(event) = event {
            let _ = self.events.send(event);
        }
    }

    /// The turn is over and all of it stands on the screen. What went wrong is said by the caller.
    pub(super) fn end(&mut self, worked: bool) {
        if std::mem::take(&mut self.in_turn) {
            self.taken.set(None);
            let _ = self.events.send(TurnEvent::Done((!worked).then(String::new)));
            let _ = self.over.recv();
        }
    }

    pub(super) fn note(&self, text: &str) {
        self.say(Tell::Note(text.to_string()));
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        self.end(false);
        self.tell = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn turns(screen: &mut Term, told: &Receiver<Tell>, events: &Receiver<TurnEvent>, over: &Sender<()>, about: About) -> io::Result<()> {
    let mut facts = Facts { place: Place::of(&about.folder), allowed: about.allowed, model: about.model, checked_after: about.check, ..Facts::default() };
    let mut run = Run { meter: about.meter, last: Gauges::default(), cancel: about.cancel.clone(), can_background: about.can_background };
    let mut waiting = Waiting::new(false);
    loop {
        let leave = match told.recv_timeout(LOOK) {
            Ok(Tell::Note(text)) => {
                screen.say(&text, Paint::dim)?;
                false
            }
            Ok(Tell::Turn) => {
                let watched = watch(screen, events, about.show_thinking, &mut facts, &mut run)?;
                waiting.stopping = false;
                // No status line while a check runs or after the end.
                screen.zone().status.clear();
                #[cfg(feature = "full")]
                if watched.background {
                    about.background.store(true, Ordering::SeqCst);
                    about.cancel.stop();
                    let _ = over.send(());
                    return Ok(());
                }
                if !watched.leave {
                    let _ = over.send(());
                }
                watched.leave
            }
            // A check can run now, and it stops the same way.
            Err(RecvTimeoutError::Timeout) => match screen.poll(Duration::ZERO, true)? {
                Some(action) => match pressed(screen, action, &mut waiting, &mut run)? {
                    Pressed::Leave => true,
                    #[cfg(feature = "full")]
                    Pressed::Background => {
                        about.background.store(true, Ordering::SeqCst);
                        about.cancel.stop();
                        return Ok(());
                    }
                    _ => false,
                },
                None => false,
            },
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        };
        if leave {
            // The model may take long to notice. Whoever presses Ctrl+C twice wants out now.
            let _ = screen.close();
            if let Some(leave) = &about.leave {
                leave();
            }
            eva_harness::tools::stop_running_commands();
            eva_tui::restore();
            std::process::exit(130);
        }
    }
}

struct Run {
    meter: LiveMeter,
    last: Gauges,
    cancel: eva_harness::Cancel,
    can_background: bool,
}

impl<K: Keys, W: Write> Worker<K, W> for Run {
    fn stop(&mut self) {
        self.cancel.stop_by_person();
    }

    fn stop_without_mark(&mut self) {
        self.cancel.stop();
    }

    fn can_background(&self) -> bool {
        CAN_HAND_OFF && self.can_background
    }

    fn stopping(&self) -> bool {
        self.cancel.is_stopped()
    }

    /// There is no line to type in, so nothing can be sent.
    fn line(&mut self, _: &mut Screen<K, W>, _: Message) -> io::Result<Next> {
        Ok(Next::Handled)
    }

    fn gauges(&mut self) -> Option<Gauges> {
        let now = self.meter.now();
        (now != self.last).then(|| {
            self.last = now.clone();
            now
        })
    }
}
