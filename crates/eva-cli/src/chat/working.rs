//! What a key does while Eva works, and the messages that wait until she is done.

use super::commands::eva::Beside;
use super::commands::own::Own;
use super::commands::shared::{self, Asks, Spot, Then};
use super::commands::{self, commands_for, works_while_busy, Surface};
use super::{say_unknown, show_own};
use crate::asking_off::Allowed;
use eva_tui::{parse_command, Action, Command, Item, Keys, Message, Paint, Picker, Screen, Typed};
use eva_turns::Gauges;
use std::io::{self, Write};

// Starting work without the terminal needs the daemon.
#[cfg(feature = "full")]
pub(crate) const CAN_HAND_OFF: bool = true;
#[cfg(not(feature = "full"))]
pub(crate) const CAN_HAND_OFF: bool = false;

/// One message in flight. The worker keeps it until the chat records it, or
/// returns it to the queue if the answer ends before the next step.
pub(crate) trait Steering {
    fn ready(&self) -> bool;
    fn offer(&self, message: &Message) -> bool;
    fn unsent(&self) -> Option<Message>;
}

/// File preparation, commands and changes of model settings need the ordinary
/// turn path. Never treat a queued command as the person's words to the model.
fn can_send(message: &Message) -> bool {
    !message.is_blank()
        && message.files.is_empty()
        && message.links.is_empty()
        && (message.plain || !message.text.trim_start().starts_with(['!', '/']))
        && eva_tui::outputs(&message.text).is_empty()
        && eva_helpers::Directives::parse_without(&message.text, &message.folds) == eva_helpers::Directives::default()
}

/// Whoever works on the answer that is being shown.
pub(crate) trait Worker<K: Keys, W: Write> {
    /// Stop because the person pressed Stop / Esc / Ctrl-C to call off this turn.
    fn stop(&mut self);
    /// Leave the terminal without calling off the request.
    fn stop_without_mark(&mut self) {
        self.stop();
    }
    fn steering(&self) -> Option<&dyn Steering> {
        None
    }
    /// What came of the stop, once: something to know about it, or why the work goes on.
    fn stopped(&mut self) -> Option<Result<Option<String>, String>> {
        None
    }
    /// The work was told to stop in another way than here.
    fn stopping(&self) -> bool {
        false
    }
    /// New numbers of the conversation, when they do not come with the events.
    fn gauges(&mut self) -> Option<Gauges> {
        None
    }
    /// The work goes on when the person leaves. Then Ctrl+C leaves, and only Esc stops it.
    fn goes_on(&self) -> bool {
        false
    }
    /// Whether Ctrl+B / `/background` can hand this work off to run without this terminal.
    fn can_background(&self) -> bool {
        false
    }
    /// Where the person is. `None` where nothing can be typed.
    fn spot(&self) -> Option<Spot> {
        None
    }
    fn commands(&self) -> Vec<Command> {
        self.spot().map_or_else(Vec::new, |spot| super::with_own(commands_for(spot.surface), &spot).0)
    }
    /// Messages waiting elsewhere, when they changed or a new view needs its first copy.
    fn waits(&mut self, _empty_view: bool) -> Option<Vec<String>> {
        None
    }
    /// A native Work session keeps its own queue in the daemon.
    fn can_guide_first(&self) -> bool {
        false
    }
    /// Messages that waited before this answer began. They are shown on.
    fn queued(&mut self) -> Vec<Message> {
        Vec::new()
    }
    /// A message sent before the answer was complete.
    fn line(&mut self, _: &mut Screen<K, W>, message: Message) -> io::Result<Next> {
        Ok(Next::Keep(message))
    }
    fn guide(&mut self, screen: &mut Screen<K, W>, message: Message) -> io::Result<Next> {
        self.line(screen, message)
    }
    /// A question beside the work. `None` when there is nobody to ask.
    fn beside(&mut self, question: &str) -> Option<Beside> {
        self.spot().and_then(|spot| shared::beside(&spot, question))
    }
    /// A command that only this kind of conversation knows. It waits when nobody takes it now.
    fn command(&mut self, _: &mut Screen<K, W>, _name: &str, _rest: &str) -> io::Result<Next> {
        Ok(Next::Later)
    }
    /// What Eva does without a question now, after a command while she works may have changed it.
    fn allowed(&mut self) -> Option<Allowed> {
        allowed_here(&self.spot()?)
    }

    /// The conversation's name now, after `/rename` while Eva works may have changed it.
    fn title(&self) -> Option<String> {
        let spot = self.spot()?;
        match spot.surface {
            Surface::Local => spot.session.as_deref().and_then(eva_harness::session_name),
            #[cfg(feature = "full")]
            _ => match &spot.of {
                super::commands::eva::Of::Chat { title, .. } => {
                    let t = title.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    Some(if t == "New Chat" { String::new() } else { t })
                }
                super::commands::eva::Of::Work { title, .. } => {
                    let t = title.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    Some(if t == "Work session" { String::new() } else { t })
                }
                super::commands::eva::Of::Nothing => None,
            },
            #[cfg(not(feature = "full"))]
            _ => None,
        }
    }
}

/// What happens to a message sent before the answer was complete.
pub(crate) enum Next {
    /// It waits here until the answer is there.
    Keep(Message),
    /// The command waits here until the answer is there.
    Later,
    Handled,
    #[cfg(feature = "full")]
    Leave,
    #[cfg(feature = "full")]
    Background,
}

/// Use the same live permission label during work and inside an approval card.
pub(super) fn allowed_here(spot: &Spot) -> Option<Allowed> {
    let current = match &spot.asks {
        Asks::Local(asking) => asking.shown(),
        #[cfg(feature = "full")]
        Asks::Eva(asking) => Some(asking.now()),
        #[cfg(feature = "full")]
        Asks::Nobody => None,
    };
    #[cfg(feature = "full")]
    if let shared::Modes::Sent(mode, usual) = &spot.modes {
        return Some(current.unwrap_or_default().or(shared::sent_mode(mode, *usual, &crate::eva_data_dir())));
    }
    current
}

impl<K: Keys, W: Write, F: FnMut()> Worker<K, W> for F {
    fn stop(&mut self) {
        self();
    }
}

/// An answer in a chat: it can be stopped, and what is the same everywhere works beside it.
pub(crate) struct Answering<'a> {
    pub(crate) stop: &'a mut dyn FnMut(bool),
    pub(crate) steering: Option<&'a dyn Steering>,
    pub(crate) spot: Spot,
    /// How a question beside the work is asked where no running Eva can take it.
    pub(crate) ask: Option<&'a dyn Fn(&str) -> Beside>,
    /// Messages that waited already when it began.
    pub(crate) waiting: Vec<Message>,
    /// Why this local conversation cannot move into the background right now, if any.
    pub(crate) handoff_blocker: Option<String>,
}

impl<K: Keys, W: Write> Worker<K, W> for Answering<'_> {
    fn stop(&mut self) {
        (self.stop)(true);
    }
    fn stop_without_mark(&mut self) {
        (self.stop)(false);
    }
    fn steering(&self) -> Option<&dyn Steering> {
        self.steering
    }
    fn can_background(&self) -> bool {
        CAN_HAND_OFF && self.spot.surface == Surface::Local && self.handoff_blocker.is_none()
    }
    fn queued(&mut self) -> Vec<Message> {
        std::mem::take(&mut self.waiting)
    }
    fn spot(&self) -> Option<Spot> {
        Some(self.spot.clone())
    }
    fn beside(&mut self, question: &str) -> Option<Beside> {
        self.ask.map_or_else(|| shared::beside(&self.spot, question), |ask| Some(ask(question)))
    }
    fn command(&mut self, screen: &mut Screen<K, W>, name: &str, _rest: &str) -> io::Result<Next> {
        #[cfg(feature = "full")]
        if name == "background" && self.spot.surface == Surface::Local {
            if let Some(reason) = &self.handoff_blocker {
                screen.say(&format!("Cannot move into the background: {reason}"), Paint::warn)?;
                return Ok(Next::Handled);
            }
            return Ok(Next::Background);
        }
        let _ = (screen, name);
        Ok(Next::Later)
    }
}

/// What was typed while Eva works.
pub(crate) struct Waiting {
    /// The messages that wait here, oldest first.
    pub(crate) messages: Vec<Message>,
    /// The messages that wait with Eva, as she shows them.
    theirs: Vec<String>,
    /// The person said stop.
    pub(crate) stopping: bool,
    pub(crate) goes_on: bool,
    /// Questions beside the work whose answers are on their way.
    beside: Vec<Beside>,
    /// The newest numbers of this answer.
    pub(crate) gauges: Option<eva_turns::Gauges>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pressed {
    On,
    Refresh,
    Stop,
    Leave,
    #[cfg(feature = "full")]
    Background,
}

impl Waiting {
    pub(crate) fn new(goes_on: bool) -> Self {
        Self::with(goes_on, Vec::new())
    }

    pub(crate) fn with(goes_on: bool, messages: Vec<Message>) -> Self {
        Self { messages, theirs: Vec::new(), stopping: false, goes_on, beside: Vec::new(), gauges: None }
    }

    pub(crate) fn stop<K: Keys, W: Write>(&mut self, worker: &mut dyn Worker<K, W>) {
        self.stopping = true;
        worker.stop();
    }

    pub(crate) fn stop_without_mark<K: Keys, W: Write>(&mut self, worker: &mut dyn Worker<K, W>) {
        self.stopping = true;
        worker.stop_without_mark();
    }

    /// The next answer to a question beside the work, when one is there.
    pub(crate) fn beside(&mut self) -> Option<Result<String, String>> {
        let (at, said) = self.beside.iter().enumerate().find_map(|(at, beside)| Some((at, beside.now()?)))?;
        self.beside.remove(at);
        Some(said)
    }

    /// The work is done. Questions that were asked beside it still get their answers.
    pub(crate) fn last_beside<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<()> {
        for beside in self.beside.drain(..) {
            if let Some(said) = beside.wait(screen)? {
                shared::aside(screen, said)?;
                screen.gap()?;
            }
        }
        Ok(())
    }

    pub(crate) fn can_steer_queue(&self, steering: Option<&dyn Steering>) -> bool {
        !self.goes_on && !self.stopping && self.theirs.is_empty()
            && steering.is_some_and(Steering::ready) && self.messages.first().is_some_and(can_send)
    }

    /// The rows above the line, oldest first.
    pub(crate) fn rows<K: Keys, W: Write>(&mut self, worker: &mut dyn Worker<K, W>) -> Vec<String> {
        if let Some(theirs) = worker.waits(self.theirs.is_empty()) {
            self.theirs = theirs;
        }
        self.theirs.iter().cloned().chain(self.messages.iter().map(Message::shown)).collect()
    }

    /// What goes on after the answer. Once the person said stop it is kept in the line, not sent.
    pub(crate) fn end<K: Keys, W: Write>(mut self, screen: &mut Screen<K, W>, steering: Option<&dyn Steering>, failed: bool) -> io::Result<Vec<Message>> {
        if let Some(message) = steering.and_then(Steering::unsent) {
            self.messages.insert(0, message);
            if failed {
                screen.editor().give_back(self.messages.drain(..));
                screen.say("Eva could not confirm delivery. Check the chat before sending the draft again.", Paint::warn)?;
            }
        }
        if self.stopping && !self.messages.is_empty() {
            screen.editor().give_back(self.messages.drain(..));
        }
        Ok(self.messages)
    }

    /// Give the running answer the first chance to take the message. An older
    /// worker or a step that is already ending simply leaves it first in line.
    fn steer<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, worker: &mut dyn Worker<K, W>, message: Message) -> io::Result<()> {
        if !self.stopping && can_send(&message) && worker.steering().is_some_and(|input| input.offer(&message)) {
            return screen.say("Eva will read this after the current step.", Paint::dim);
        }
        self.messages.insert(0, message);
        screen.say("This message stays first in line.", Paint::dim)
    }

    /// The messages that wait here: send the first now, take the last back, or choose one.
    fn queue<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, worker: &mut dyn Worker<K, W>, rest: &str) -> io::Result<()> {
        if !matches!(rest, "" | "now" | "back") {
            self.messages.push(rest.into());
            return Ok(());
        }
        if self.messages.is_empty() {
            return screen.say(NONE, Paint::dim);
        }
        let (at, what) = match rest {
            "now" => (0, 0),
            "back" => (self.messages.len() - 1, 1),
            _ => {
                let rows: Vec<String> = self.messages.iter().map(Message::shown).collect();
                let Some(chosen) = choose_waiting(screen, &rows, true)? else { return Ok(()) };
                chosen
            }
        };
        let message = self.messages.remove(at);
        match what {
            0 => self.steer(screen, worker, message)?,
            1 => screen.editor().give_back([message]),
            _ => self.messages.insert(0, message),
        }
        Ok(())
    }
}

pub(crate) const NONE: &str = "No message waits.";

/// One of the messages that wait, and what to do: 0 send it now, 1 take it back, 2 put it first.
pub(crate) fn choose_waiting<K: Keys, W: Write>(screen: &mut Screen<K, W>, rows: &[String], order: bool) -> io::Result<Option<(usize, usize)>> {
    let at = match rows.len() {
        1 => 0,
        _ => {
            let items = rows.iter().map(|row| Item::new(row, "")).collect();
            let Some(chosen) = screen.pick("Which message?", Picker::new(items, 0), false)?.made() else { return Ok(None) };
            chosen[0]
        }
    };
    let mut choices = vec![Item::new("Send it now", "at the next opportunity"), Item::new("Take it back", "into the line")];
    if at > 0 && order {
        choices.push(Item::new("Put it first", ""));
    }
    let chosen = screen.pick(&rows[at], Picker::new(choices, 0), false)?.made();
    Ok(chosen.map(|chosen| (at, chosen[0])))
}

/// What the person did while Eva works.
pub(crate) fn pressed<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    action: Action,
    waiting: &mut Waiting,
    worker: &mut dyn Worker<K, W>,
) -> io::Result<Pressed> {
    match action {
        Action::Submit(message) => {
            let message = crate::login::hide(message);
            let (commands, own) = match worker.spot() {
                Some(spot) => super::with_own(worker.commands(), &spot),
                None => (worker.commands(), Vec::new()),
            };
            // A line for the shell and a pasted text wait here like any other message.
            let typed = if message.plain || commands.is_empty() { Typed::Message(message.text.clone()) } else { parse_command(&message.text, &commands) };
            match typed {
                Typed::Message(text) => {
                    if !message.plain && message.text.trim_start().starts_with('!') && !commands.is_empty() {
                        waiting.messages.push(message);
                        return Ok(Pressed::On);
                    }
                    let next = worker.line(screen, message.with_text(text))?;
                    take(waiting, next)
                }
                Typed::Unknown(name) => {
                    say_unknown(screen, &commands, &name)?;
                    Ok(Pressed::On)
                }
                Typed::Command { name, rest } => {
                    // Files wait for a message.
                    if name != "steer" || rest.trim().is_empty() {
                        screen.editor().attach(message.files.iter().cloned());
                    }
                    screen.editor().used_command(&name);
                    run(screen, waiting, worker, &commands, &own, (&name, &rest), Some(message))
                }
            }
        }
        // Empty Enter can only guide a running Work session. Falling through to
        // /queue now could release a held message and interrupt the current job.
        Action::Press(eva_tui::Press::Now) if waiting.goes_on && (waiting.stopping || !worker.can_guide_first()) => Ok(Pressed::On),
        Action::Press(press) => {
            #[cfg(feature = "full")]
            if press == eva_tui::Press::Background && worker.spot().is_none() && worker.can_background() {
                return Ok(Pressed::Background);
            }
            let (commands, own) = match worker.spot() {
                Some(spot) => super::with_own(worker.commands(), &spot),
                None => (worker.commands(), Vec::new()),
            };
            let (name, rest) = commands::of_press(press);
            if !commands.iter().any(|command| command.name == name) {
                return Ok(Pressed::On);
            }
            run(screen, waiting, worker, &commands, &own, (name, rest), None)
        }
        Action::Leave => {
            if !waiting.goes_on && !waiting.stopping {
                waiting.stop_without_mark(worker);
            }
            Ok(Pressed::Leave)
        }
        Action::Interrupt if waiting.stopping || waiting.goes_on => Ok(Pressed::Leave),
        Action::Interrupt | Action::Escape if !waiting.stopping => {
            waiting.stop(worker);
            Ok(Pressed::Stop)
        }
        _ => Ok(Pressed::On),
    }
}

fn take(waiting: &mut Waiting, next: Next) -> io::Result<Pressed> {
    match next {
        Next::Keep(message) => waiting.messages.push(message),
        Next::Later | Next::Handled => {}
        #[cfg(feature = "full")]
        Next::Leave => return Ok(Pressed::Leave),
        #[cfg(feature = "full")]
        Next::Background => return Ok(Pressed::Background),
    }
    Ok(Pressed::On)
}

/// A command while Eva works. What it needs from the conversation itself waits for the end.
fn run<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    waiting: &mut Waiting,
    worker: &mut dyn Worker<K, W>,
    commands: &[Command],
    own: &[Own],
    (name, rest): (&str, &str),
    typed: Option<Message>,
) -> io::Result<Pressed> {
    let Some(mut spot) = worker.spot() else { return Ok(Pressed::On) };
    if let Some(gauges) = &waiting.gauges {
        // The numbers of now, under the name that the conversation has for its model.
        let before = std::mem::replace(&mut spot.gauges, gauges.clone());
        spot.gauges.model = before.model.or(spot.gauges.model.take());
        spot.gauges.effort = before.effort.or(spot.gauges.effort.take());
    }
    let later = |waiting: &mut Waiting| {
        let line = format!("/{name} {rest}");
        waiting.messages.push(typed.clone().map_or_else(|| line.trim_end().into(), |message| Message { files: Vec::new(), ..message }));
        Ok(Pressed::On)
    };
    match name {
        // In a chat the answer has to be stopped first. A session goes on without the person.
        "quit" | "background" if waiting.goes_on => return Ok(Pressed::Leave),
        "quit" => {
            waiting.stop_without_mark(worker);
            return Ok(Pressed::Leave);
        }
        "stop" => {
            if !waiting.stopping {
                waiting.stop(worker);
            }
            return Ok(Pressed::Stop);
        }
        _ => {}
    }
    if !works_while_busy(spot.surface, name) && (spot.surface != Surface::Work || own.iter().any(|file| file.name == name)) {
        return later(waiting);
    }
    if typed.is_some() && name != "steer" {
        show_own(screen, &format!("/{name} {rest}"))?;
    }
    match (name, waiting.goes_on) {
        ("steer", false) if rest.trim().is_empty() => waiting.queue(screen, worker, "now")?,
        ("steer", true) if rest.trim().is_empty() && !waiting.stopping && worker.can_guide_first() => {
            return take(waiting, worker.command(screen, "queue", "now")?);
        }
        ("steer", _) if !rest.trim().is_empty() => {
            // The words behind /steer are text even when the next turn takes them.
            let message = Message { plain: true, ..typed.unwrap_or_default().with_text(rest.into()) };
            if waiting.goes_on {
                return take(waiting, worker.guide(screen, message)?);
            }
            waiting.steer(screen, worker, message)?;
        }
        ("queue", false) => waiting.queue(screen, worker, rest.trim())?,
        ("btw", _) if !rest.trim().is_empty() => match worker.beside(rest.trim()) {
            Some(beside) => {
                waiting.beside.push(beside);
                screen.say("Eva answers that beside the work.", Paint::dim)?;
            }
            None => screen.say("Nothing was said here yet.", Paint::dim)?,
        },
        (_, _) if rest.trim().is_empty() && commands.iter().any(|command| command.name == name && command.needs) => {
            screen.say(&format!("Write something behind /{name}."), Paint::dim)?;
        }
        _ => {
            let mut answer = || Err("The answer is not complete yet. Try again when Eva is done.".to_string());
            let busy = works_while_busy(spot.surface, name);
            let done = if busy { shared::run(screen, &spot, commands, name, rest, &mut answer)? } else { None };
            match done {
                Some(Then::Leave) => return Ok(Pressed::Leave),
                Some(Then::Run(name, rest) | Then::Row(_, name, rest)) => return run(screen, waiting, worker, commands, own, (&name, &rest), None),
                Some(Then::Say(message)) => {
                    let next = worker.line(screen, message)?;
                    return take(waiting, next);
                }
                Some(Then::Stay) if matches!(name, "mode" | "ask" | "yolo" | "level" | "rename") => {
                    screen.gap()?;
                    return Ok(Pressed::Refresh);
                }
                Some(Then::Stay | Then::Back) => {}
                None => match worker.command(screen, name, rest)? {
                    Next::Later => return later(waiting),
                    next => return take(waiting, next),
                },
            }
        }
    }
    if !screen.card_open() {
        screen.gap()?;
    }
    Ok(Pressed::On)
}
