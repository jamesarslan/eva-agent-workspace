//! One conversation on the terminal: output that scrolls, a few live rows, the line being typed,
//! and questions that take the place of that line.

use crate::editor::{Editor, Outcome};
use crate::gate::is_text;
use crate::keys::{is_draw_again, is_interrupt, is_plan, is_sleep, is_steps, Keys};
use crate::line::Line;
use crate::live::Frame;
use crate::message::OnlyText;
use crate::motion::{motion, too_slow, Motion};
use crate::picture::{ImageProtocol, Picture};
use crate::tell::{State, Tell};
use crate::raw::other_window;
use crate::status::fit;
use crate::theme::Role;
use crate::zone::{Work, Zone};
use crate::{wrap, Clipboard, Helper, Live, Message, Paint};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use std::collections::VecDeque;
use std::io::{self, Write};
use std::time::{Duration, Instant};

mod ask;
#[cfg(test)]
mod frames;
mod line;
mod opening;
mod view;
mod ways;
mod words;

pub use line::Press;
pub use view::View;
pub use ways::{Decide, Way};

/// A second Ctrl+C within this time leaves.
const LEAVE_AGAIN: Duration = Duration::from_secs(3);
/// A second Esc within this time does more than the first.
const ESC_AGAIN: Duration = Duration::from_millis(500);
/// Enter right behind text that came at once waits so long for more of it.
const HELD: Duration = Duration::from_millis(250);
/// The same when Enter only begins a new row.
const BELOW: Duration = Duration::from_millis(50);
/// So many Enters in a row are looked at, to see whether text follows.
const EMPTY_ROWS: usize = 100;
/// How often it is looked whether more rows for an "@" word were found.
const LOOK: Duration = Duration::from_millis(40);
/// The shortest path that can stand for a file, such as `/a.b`.
const SHORTEST_PATH: usize = 4;
/// Long lines are hard to read, however wide the window is.
const WIDEST: usize = 120;
/// While Eva works, the screen is drawn at most this often. Keys are drawn at once.
const PACE: Duration = Duration::from_millis(66);
/// Without motion it is enough to draw this often.
const CALM_PACE: Duration = Duration::from_millis(250);
/// So many frames in a row that took this long to write mean a slow connection.
const SLOW_FRAME: Duration = Duration::from_millis(100);
const SLOW_FRAMES: u32 = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Submit(Message),
    /// Ctrl+C while Eva works.
    Interrupt,
    /// Esc while Eva works.
    Escape,
    Leave,
    /// Ctrl+O: the steps in a window of their own.
    Steps,
    /// A key that is a command. What it does depends on where it is pressed.
    Press(Press),
}

/// What came of a list or a line that was put in front of the person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice<T> {
    Made(T),
    /// Esc: back to where they were.
    Back,
    /// Ctrl+C.
    Interrupt,
}

impl<T> Choice<T> {
    pub fn made(self) -> Option<T> {
        match self {
            Self::Made(value) => Some(value),
            Self::Back | Self::Interrupt => None,
        }
    }
}

pub struct Screen<K: Keys, W: Write> {
    keys: K,
    live: Live<W>,
    paint: Paint,
    motion: Motion,
    editor: Editor,
    helper: Box<dyn Helper>,
    /// The "@" word that has its rows, and whether more of them may come.
    offered: Option<(String, bool)>,
    /// The size that the window has kept long enough to be drawn in.
    size: (usize, usize),
    /// It got another size since a question was last drawn.
    pulled: bool,
    /// Events read ahead while checking whether Enter was part of a pasted block.
    ahead: VecDeque<Event>,
    flow: line::Flow,
    /// Messages that were finished with Enter while a question was open.
    later: VecDeque<Message>,
    /// What was printed for the question that is open now, so that it can be shown again.
    asked: Option<Vec<Line>>,
    zone: Zone,
    /// The zone or the printed text changed since the last frame.
    due: bool,
    /// No frame before this moment while Eva works, and the moment when the rows look different by
    /// themselves.
    next_frame: Instant,
    next_change: Option<Instant>,
    slow: u32,
    tell: Tell,
    note: String,
    leaving: Option<Instant>,
    /// Esc was pressed then, and a second one soon after it does more.
    escaped: Option<Instant>,
    said: words::Said,
    /// Another window is over this one, and has to be drawn again after Ctrl+Z.
    over: bool,
    over_again: bool,
    /// Nobody types here: there is no input line, only questions.
    no_input: bool,
    opening: Option<opening::Opening>,
    /// Context window of the active model in tokens, when known (pastes > 1/4 auto-attach as files).
    window_tokens: Option<usize>,
    /// Framed card temporarily replacing the input line (for example the `?` keys card).
    card: Option<Vec<Line>>,
}

impl<K: Keys, W: Write> Screen<K, W> {
    pub fn new(keys: K, out: W, paint: Paint, mut editor: Editor) -> Self {
        let (columns, height) = keys.size();
        let live = Live::new(out, columns, height, paint);
        editor.set_can_attach(false);
        Self {
            next_frame: keys.now(),
            keys,
            live,
            paint,
            motion: motion(),
            editor,
            helper: Box::new(OnlyText),
            offered: None,
            size: (columns, height),
            pulled: false,
            ahead: VecDeque::new(),
            flow: line::Flow::default(),
            later: VecDeque::new(),
            asked: None,
            zone: Zone::default(),
            due: false,
            next_change: None,
            slow: 0,
            tell: Tell::nothing(),
            note: String::new(),
            leaving: None,
            escaped: None,
            said: words::Said::default(),
            over: false,
            over_again: false,
            no_input: false,
            opening: None,
            window_tokens: None,
            card: None,
        }
        .with_motion()
    }

    fn with_motion(mut self) -> Self {
        self.editor.quiet = self.words();
        self
    }

    /// Show no input line.
    pub fn without_input(mut self) -> Self {
        self.no_input = true;
        self
    }

    /// What was found out about the terminal: it can show a frame in one go, or cannot put rows
    /// in between.
    pub fn terminal(&mut self, together: bool, plain: bool) {
        (self.live.together, self.live.plain) = (together, plain);
    }

    pub fn paint(&self) -> Paint {
        self.paint
    }

    pub fn set_paint(&mut self, paint: Paint) {
        self.paint = paint;
        self.live.set_paint(paint);
        self.due = true;
    }

    pub fn motion(&self) -> Motion {
        self.motion
    }

    pub fn set_motion(&mut self, motion: Motion) {
        self.motion = motion;
        self.editor.quiet = self.words();
        self.due = true;
    }

    pub fn editor(&mut self) -> &mut Editor {
        self.due = true;
        &mut self.editor
    }

    /// Refresh live states shown in the "/" menu without marking the screen dirty unless changed.
    pub fn set_command_states(&mut self, fill: impl FnMut(&str) -> Option<String>) {
        if self.editor.set_states(fill) {
            self.due = true;
        }
    }

    pub fn zone_now(&self) -> &Zone {
        &self.zone
    }

    /// The live rows. Changes are drawn with the next frame.
    pub fn zone(&mut self) -> &mut Zone {
        self.due = true;
        &mut self.zone
    }

    /// What Eva is at. `None`: nothing.
    pub fn work(&mut self, work: Option<Work>) {
        if self.zone.work != work {
            self.due = true;
            self.zone.work = work;
        }
    }

    /// Who tells the terminal what Eva does.
    pub fn tell_with(&mut self, tell: Tell) {
        self.tell = tell;
    }

    /// Eva does this now. The terminal shows it outside of the window.
    pub fn state(&mut self, state: State) -> io::Result<()> {
        let words = self.tell.change(state, self.keys.now()) + crate::raw::marks_again();
        if words.is_empty() { Ok(()) } else { self.live.tell(&words) }
    }

    /// Name the conversation in the terminal's tab. `None` falls back to the folder.
    pub fn set_title(&mut self, title: Option<&str>) -> io::Result<()> {
        let words = self.tell.set_title(title);
        if words.is_empty() { Ok(()) } else { self.live.tell(&words) }
    }

    /// What could be sent next, the first of it dim in the empty line. Tab takes it, and Tab again
    /// takes the next one.
    pub fn suggest(&mut self, texts: Vec<String>) {
        self.editor.suggestion = texts.first().cloned().unwrap_or_default();
        self.editor.suggestions = texts;
        self.due = true;
    }

    /// What stands in the empty line when there is no suggestion.
    pub fn invite(&mut self, words: &str) {
        if self.editor.hint != words {
            self.editor.hint = words.into();
            self.due = true;
        }
    }

    /// Let this one say what a pasted file, the clipboard and an "@" stand for.
    pub fn help_with(&mut self, helper: Box<dyn Helper>) {
        self.editor.set_can_attach(helper.can_attach_text());
        self.helper = helper;
        self.offered = None;
    }

    /// Tell the screen the active model's context window in tokens. Pastes larger than a quarter
    /// of it automatically become attached files.
    pub fn set_window(&mut self, tokens: Option<usize>) {
        self.window_tokens = tokens.filter(|n| *n > 0);
    }

    /// Give the input line a reader that finds words which do something, with their colour and hint.
    pub fn mark_with(
        &mut self,
        marker: impl Fn(&str, &[(usize, usize)]) -> Vec<crate::Mark> + Send + Sync + 'static,
    ) {
        self.editor.mark_with(marker);
        self.due = true;
    }

    pub fn marker(&self) -> Option<&crate::Marker> {
        self.editor.marker()
    }

    /// Ask the terminal itself for something. `sequence` shows nothing and moves nothing.
    pub fn tell_terminal(&mut self, sequence: &str) -> io::Result<()> {
        self.live.tell(sequence)
    }

    /// Say something below the line until the next key.
    pub fn hint(&mut self, text: &str) -> io::Result<()> {
        self.note = text.into();
        self.draw()
    }

    /// Columns to lay text out in.
    pub fn columns(&self) -> usize {
        self.keys.size().0.saturating_sub(1).clamp(8, WIDEST)
    }

    /// Raw terminal columns and rows.
    pub fn size(&self) -> (usize, usize) {
        self.keys.size()
    }

    /// Whether a temporary card is open in place of the input line.
    pub fn card_open(&self) -> bool {
        self.card.is_some()
    }

    /// Show `card` in place of the input line until the next key or question, without printing
    /// into the conversation. Falls back to printing `fallback` when in `Motion::Words` or when
    /// the terminal has too little room.
    pub fn show_card(&mut self, card: Vec<Line>, fallback: Vec<Line>) -> io::Result<()> {
        if self.words() {
            return self.rows(fallback);
        }
        let (columns, height) = self.window()?;
        let status = fit(&self.zone.status, columns);
        let needed = card.len() + usize::from(!status.is_empty());
        if columns < 30 || needed > height.saturating_sub(1) || card.iter().any(|r| r.width() >= columns) {
            return self.rows(fallback);
        }
        self.opened();
        self.card = Some(card);
        self.draw()
    }

    /// Print text as it is. It may be part of a line.
    pub fn print(&mut self, text: &str) -> io::Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        self.opened();
        self.leave_line();
        self.live.hold(text);
        self.due = true;
        self.frame()
    }

    /// Print whole rows, on a line of their own.
    pub fn lines(&mut self, rows: &[String]) -> io::Result<()> {
        let start = if self.live.at_line_start() { "" } else { "\n" };
        self.print(&format!("{start}{}\n", rows.join("\n")))
    }

    /// The same for rows that name their roles.
    pub fn rows(&mut self, rows: Vec<Line>) -> io::Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        if let Some(asked) = &mut self.asked {
            asked.extend_from_slice(&rows);
        }
        self.lines(&rows.iter().map(|row| row.paint(self.paint)).collect::<Vec<_>>())
    }

    /// Print one plain message, wrapped, in `look`.
    pub fn say(&mut self, text: &str, look: fn(Paint, &str) -> String) -> io::Result<()> {
        let rows: Vec<String> =
            wrap(text, self.columns()).iter().map(|r| look(self.paint, r)).collect();
        self.lines(&rows)
    }

    /// Whether this screen can emit clickable OSC 8 links cleanly (supported terminal, colour
    /// enabled, and not in words/screen-reader mode).
    pub fn can_link(&self) -> bool {
        self.paint.links()
            && !matches!(self.paint.depth(), crate::Depth::Plain | crate::Depth::None)
            && !self.words()
    }

    /// Print an address in one piece, so that it can be opened or copied however long it is.
    pub fn link(&mut self, address: &str) -> io::Result<()> {
        let safe = crate::paint::is_clickable_url(address);
        let clean = crate::text::clean(address).replace('\n', " ");
        if !self.can_link() || !safe {
            return self.lines(&[clean]);
        }
        self.lines(&[format!("\x1b]8;;{clean}\x1b\\{clean}\x1b]8;;\x1b\\")])
    }

    /// Print a short clickable `label` for `address` when the terminal supports OSC 8 links and
    /// `address` is safe. Otherwise prints `label` as plain dim text with no hidden link. Returns
    /// whether an OSC 8 link was emitted.
    pub fn link_label(&mut self, label: &str, address: &str) -> io::Result<bool> {
        let label = crate::text::clean(label).replace('\n', " ");
        if self.can_link() && crate::paint::is_clickable_url(address) {
            self.lines(&[self.paint.link(&label, Some(address))])?;
            Ok(true)
        } else {
            self.lines(&[self.paint.dim(&label)])?;
            Ok(false)
        }
    }

    /// Display a validated still PNG inline using `protocol`, reserving its rows with native
    /// scrolling and restoring live rows underneath. Returns `Ok(false)` when the terminal mode
    /// cannot show inline images or does not have enough room, leaving the caller to print a
    /// fallback.
    pub fn picture(&mut self, protocol: ImageProtocol, picture: &Picture) -> io::Result<bool> {
        if self.words()
            || self.live.plain
            || matches!(self.paint.depth(), crate::Depth::Plain | crate::Depth::None)
        {
            return Ok(false);
        }
        let (columns, height) = self.window()?;
        let now = self.keys.now();
        let (rows, cursor, next_change) = self.live_rows(now, columns, height, false);
        let max_cols = columns.saturating_sub(1);
        let max_rows = height.saturating_sub(rows.len() + 1);
        let Some((cols, img_rows)) = picture.fit(max_cols, max_rows) else {
            return Ok(false);
        };
        self.opened();
        self.leave_line();
        self.live.resize(columns, height);
        self.next_change = next_change;
        let sequence = picture.encode_sequence(protocol, cols, img_rows);
        let frames = self.live.written().0;
        self.live.picture(&sequence, img_rows, Frame { print: "", rows: &rows, cursor })?;
        self.due = false;
        self.paced(frames);
        Ok(true)
    }

    /// Leave one empty row, unless there is one already.
    pub fn gap(&mut self) -> io::Result<()> {
        match (self.live.at_line_start(), self.live.after_blank()) {
            (true, true) => Ok(()),
            (true, false) => self.print("\n"),
            (false, _) => self.print("\n\n"),
        }
    }

    pub fn at_line_start(&self) -> bool {
        self.live.at_line_start()
    }

    /// Say above the input that something short is under way. Empty takes it away.
    pub fn set_status(&mut self, text: &str) -> io::Result<()> {
        let work = (!text.is_empty()).then(|| Work::short(text.trim_end_matches('…'), self.keys.now()));
        self.work(work);
        self.draw()
    }

    /// Frames and bytes written so far.
    pub fn written(&self) -> (u64, u64) {
        self.live.written()
    }

    /// Draw what changed, unless the last frame was only just drawn. [`Screen::poll`] draws it
    /// then.
    pub fn frame(&mut self) -> io::Result<()> {
        if self.zone.work.is_some() && self.keys.now() < self.next_frame {
            return Ok(());
        }
        self.draw()
    }

    /// Wait until the window keeps its size. When it is pulled for long, stop right after a new
    /// size came: then the terminal and Eva are most likely to mean the same one. Keys that come
    /// meanwhile wait, and do not make this longer.
    fn settle(&mut self) -> io::Result<()> {
        let since = self.keys.now();
        let (quiet, most) = self.keys.settles();
        // A single output frame drawn between two jumps in width can put the work row
        // over words already in the terminal. Give a stream one calm frame to settle.
        let mut pause = if self.streaming() && self.ahead.is_empty() { quiet.max(CALM_PACE) } else { quiet };
        let mut last = since;
        loop {
            let left = (last + pause).saturating_duration_since(self.keys.now());
            if left.is_zero() {
                break;
            }
            let Some(next) = self.keys.next(left)? else { break };
            let interrupt = is_interrupt(&next);
            if matches!(next, Event::Resize(..)) {
                last = self.keys.now();
                if last - since >= most {
                    break;
                }
            } else {
                self.ahead.push_back(next);
                // Typing and Esc still get the usual short wait.
                pause = quiet;
            }
            if interrupt {
                break;
            }
        }
        self.size = self.keys.size();
        self.pulled = true;
        Ok(())
    }

    fn streaming(&self) -> bool {
        self.zone.work.as_ref().is_some_and(|work| work.doing == crate::Doing::Writing || self.live.holds())
    }

    /// Columns and rows of the window, once it keeps them.
    pub(crate) fn window(&mut self) -> io::Result<(usize, usize)> {
        if self.keys.size() != self.size {
            self.settle()?;
        }
        Ok(self.size)
    }

    pub(crate) fn draw(&mut self) -> io::Result<()> {
        if self.words() {
            // Nothing is drawn twice there, so any width will do.
            self.size = self.keys.size();
            self.live.resize(self.size.0, self.size.1);
            return self.speak();
        }
        let (columns, height) = self.window()?;
        let now = self.keys.now();
        let (rows, cursor, next_change) = self.live_rows(now, columns, height, true);
        // Layout itself can take long enough for another resize. Keep the pending text
        // for the next draw instead of committing it at a width that no longer fits.
        if self.streaming() && self.keys.size() != (columns, height) {
            self.due = true;
            return Ok(());
        }
        self.live.resize(columns, height);
        self.next_change = next_change;
        self.show(&rows, cursor)
    }

    fn live_rows(
        &mut self,
        now: Instant,
        columns: usize,
        height: usize,
        include_opening: bool,
    ) -> (Vec<Line>, Option<(usize, usize)>, Option<Instant>) {
        let room = columns.saturating_sub(1);
        if let Some(card) = &self.card {
            let status = fit(&self.zone.status, columns);
            let needed = card.len() + usize::from(!status.is_empty());
            if columns >= 30 && needed <= height.saturating_sub(1) && card.iter().all(|r| r.width() < columns) {
                let mut rows = Vec::with_capacity(needed);
                rows.extend(card.iter().cloned());
                if !status.is_empty() {
                    rows.push(status);
                }
                return (rows, None, None);
            }
            if include_opening {
                self.card = None;
            }
        }
        let (mut rows, opening) = if include_opening {
            self.opening_rows(now, columns, height)
        } else {
            (Vec::new(), None)
        };
        if self.no_input {
            let around = self.zone.around(now, self.motion, columns, height, 0);
            rows = around.above.into_iter().chain(around.status).collect();
            let next_change = self.zone.next(now, self.motion).map(|wait| now + wait);
            return (rows, None, next_change);
        }
        let mut input = self.editor.chips(columns);
        let above = input.len();
        // The input gets a third of the window at most.
        let typed = self.editor.view(columns, (height / 3).max(1));
        input.extend(typed.rows);
        let menu = !typed.menu.is_empty();
        if menu {
            input.extend(typed.menu);
        } else if !self.note.is_empty() {
            input.extend(wrap(&self.note, room).iter().map(|row| Line::new().with(Role::Dim, row)));
        } else if let Some(hint) = typed.hint {
            input.push(hint);
        }
        let hide_stop = !self.no_input
            && self.editor.is_empty()
            && self.editor.suggestion.is_empty()
            && !menu
            && self.zone.work.as_ref().is_some_and(|work| {
                !work.stop.is_empty()
                    && self.editor.hint.contains(work.stop)
                    && room >= crate::width(work.stop) + 2
            });
        let around = self.zone.around_with(now, self.motion, columns, height, input.len(), hide_stop, self.editor.is_empty() && !menu);
        rows.extend(around.above);
        let top = rows.len() + above;
        rows.extend(input);
        rows.extend(around.status);
        rows.truncate(height.saturating_sub(1).max(1));
        let next_change = self.zone.next(now, self.motion).into_iter().chain(opening).min().map(|wait| now + wait);
        (rows, Some((top + typed.cursor.0, typed.cursor.1)), next_change)
    }

    /// Bring these live rows to the screen, with the text that was printed since the last frame.
    fn show(&mut self, rows: &[Line], cursor: Option<(usize, usize)>) -> io::Result<()> {
        let frames = self.live.written().0;
        // The costly part of a frame includes painting and reflow, after layout.
        let current = || self.keys.size() == self.size;
        let check = self.streaming().then_some(&current as &dyn Fn() -> bool);
        self.due = !self.live.frame_checked(Frame { print: "", rows, cursor }, check)?;
        self.paced(frames);
        Ok(())
    }

    fn paced(&mut self, frames_before: u64) {
        if self.live.written().0 == frames_before {
            return;
        }
        let took = self.live.took;
        self.slow = if took > SLOW_FRAME { self.slow + 1 } else { 0 };
        if self.slow == SLOW_FRAMES && self.motion == Motion::Full && too_slow() {
            self.motion = Motion::Still;
        }
        let pace = if self.motion == Motion::Full { PACE } else { CALM_PACE };
        self.next_frame = self.keys.now() + pace.max(took * 4);
    }

    pub(crate) fn event(&mut self, wait: Duration) -> io::Result<Option<Event>> {
        let ev = match self.ahead.pop_front() {
            Some(ev) => Some(ev),
            None if self.keys.paste_as_keys() => self.console_event(wait)?,
            None => self.keys.next(wait)?,
        };
        match ev {
            Some(Event::Resize(..)) if !self.words() => {
                self.settle()?;
                Ok(ev)
            }
            Some(ev) if is_sleep(&ev) => {
                self.sleep()?;
                Ok(None)
            }
            Some(ev) if self.words() => Ok(Some(words::enter(ev, self.keys.paste_as_keys()))),
            Some(ev) if is_draw_again(&ev) => {
                self.live.forget();
                (self.due, self.over_again) = (true, self.over);
                Ok(None)
            }
            ev => Ok(ev),
        }
    }

    /// Read what was typed within `wait`. While Eva works, Ctrl+C and Esc are told apart from typing.
    pub fn poll(&mut self, wait: Duration, working: bool) -> io::Result<Option<Action>> {
        self.poll_inner(wait, working, None).map(|(action, _)| action)
    }

    /// Like [`Screen::poll`], while also letting one caller-chosen ASCII letter on the empty input
    /// line trigger during this wait only. Never intercepts pasted text, fast bursts, Ctrl/Alt
    /// shortcuts, Esc/Ctrl+C, or typing once the input line is non-empty.
    pub fn poll_hotkey(&mut self, wait: Duration, working: bool, hotkey: char) -> io::Result<(Option<Action>, bool)> {
        self.poll_inner(wait, working, Some(hotkey))
    }

    fn poll_inner(&mut self, wait: Duration, working: bool, hotkey: Option<char>) -> io::Result<(Option<Action>, bool)> {
        if self.leaving.is_some_and(|t| self.keys.now() - t > LEAVE_AGAIN) {
            self.leaving = None;
            self.note.clear();
            self.draw()?;
        }
        if let Some(message) = self.later.pop_front() {
            self.draw()?;
            return Ok((Some(Action::Submit(message)), false));
        }
        let Some(first) = self.first(wait)? else { return Ok((None, false)) };
        if self.card.is_some() {
            match &first {
                Event::Key(key) => {
                    self.card = None;
                    let close_only = (key.code == KeyCode::Esc && key.modifiers.is_empty())
                        || (key.code == KeyCode::Char('?') && (key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT));
                    if close_only {
                        self.draw()?;
                        return Ok((None, false));
                    }
                }
                Event::Paste(_) => {
                    self.card = None;
                }
                _ => {}
            }
        }
        if self.no_input {
            // Esc stops the work, whatever was typed blindly before.
            self.editor.set("");
        }
        self.hurry();

        let mut next = Some(first);
        let mut action = None;
        let mut triggered = false;
        // Bytes of text that came without a pause, and whether there was a line break in it.
        let mut burst = 0;
        let mut block = false;
        while let Some(ev) = next {
            if working && is_interrupt(&ev) {
                self.leaving = Some(self.keys.now());
                action = Some(Action::Interrupt);
                break;
            }
            if is_steps(&ev) {
                action = Some(Action::Steps);
                break;
            }
            if working && self.no_input && matches!(ev, Event::Key(k) if k.code == KeyCode::Char('b') && k.modifiers == crossterm::event::KeyModifiers::CONTROL) {
                action = Some(Action::Press(Press::Background));
                break;
            }
            if is_plan(&ev) {
                self.zone().next_plan();
                next = self.event(Duration::ZERO)?;
                continue;
            }
            if let Some((text, pasted)) = self.at_once(&ev)? {
                self.note.clear();
                block |= pasted;
                burst = if block { 0 } else { burst + text.len() };
                if block {
                    let mut said = String::new();
                    self.paste(&text, &mut said);
                    self.note = said;
                } else {
                    self.editor.insert(&text);
                }
                next = self.event(Duration::ZERO)?;
                continue;
            }
            block |= self.flow.is_block(self.keys.now());
            if let (true, Some(sign @ ('\n' | '\t'))) = (block, line::sign(&ev)) {
                self.editor.insert(sign.encode_utf8(&mut [0; 4]));
                self.flow.came(self.keys.now(), 1, true);
                next = self.event(Duration::ZERO)?;
                continue;
            }
            // A navigation key or an explicit paste ends any unmarked burst.
            if line::sign(&ev).is_none() {
                self.flow = line::Flow::default();
                block = false;
            }
            // More text soon behind Enter is a pasted block in a terminal that does not say so.
            let enter = is_enter(&ev);
            if line::sign(&ev) == Some('\t') && self.flow.is_fast(self.keys.now()) {
                next = self.event(line::FAST)?;
                if next.as_ref().is_some_and(is_text) {
                    self.editor.insert("\t");
                    self.flow.came(self.keys.now(), 1, false);
                    continue;
                }
                self.ahead.extend(next.take());
            }
            let held = enter && (burst > 1 || self.flow.is_fast(self.keys.now()));
            // Enter behind a backslash sends nothing, so it needs no long look.
            let wait = if self.editor.goes_on_below() { BELOW } else { HELD };
            // Even the first key of a paste may be a CR. Its LF must not send a waiting message.
            let look = if held { wait } else if enter && self.keys.paste_as_keys() { line::REFILL } else { Duration::ZERO };
            let mut more = self.event(look)?;
            if enter {
                // Empty rows can be in it.
                let mut breaks = 1;
                // Two Enters sent together while working can mean queue, then send.
                // Keep both keys unless more text proves this is a multiline paste.
                let collect = held || (working && !self.editor.is_empty());
                while collect && breaks < EMPTY_ROWS && more.as_ref().is_some_and(is_enter) {
                    breaks += 1;
                    more = self.event(HELD)?;
                }
                if more.as_ref().and_then(line::sign).is_some_and(|sign| sign != '\t' || held) {
                    if more.as_ref().is_some_and(line::is_break) {
                        // This LF belongs to the last CR, even across a pause in delivery.
                        more = self.event(Duration::ZERO)?;
                    }
                    self.editor.insert(&"\n".repeat(breaks));
                    self.flow.came(self.keys.now(), breaks, true);
                    block = true;
                    next = more;
                    continue;
                }
                if breaks > 1 {
                    let rest = (1..breaks).map(|_| ev.clone()).chain(more.take());
                    rest.rev().for_each(|ev| self.ahead.push_front(ev));
                }
            }
            match self.press(&ev, more.is_none())? {
                line::Pressed::No => {}
                line::Pressed::Done => {
                    (self.leaving, burst, block) = (None, 0, false);
                    next = more;
                    continue;
                }
                line::Pressed::Act(press) => {
                    self.ahead.extend(more);
                    action = Some(Action::Press(press));
                    break;
                }
            }
            let is_hotkey = hotkey.is_some_and(|want| {
                !block
                    && !more.as_ref().is_some_and(is_text)
                    && !self.flow.is_fast(self.keys.now())
                    && !self.editor.searches()
                    && (self.no_input || self.editor.is_empty())
                    && matches!(
                        &ev,
                        Event::Key(KeyEvent { code: KeyCode::Char(c), modifiers, .. })
                            if c.eq_ignore_ascii_case(&want)
                                && !modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                    )
            });
            if is_hotkey {
                self.ahead.extend(more);
                self.leaving = None;
                self.note.clear();
                triggered = true;
                break;
            }
            let again = is_interrupt(&ev) && self.leaving.is_some_and(|t| self.keys.now() - t <= LEAVE_AGAIN);
            let mut said = String::new();
            burst = match &ev {
                Event::Key(KeyEvent { code: KeyCode::Char(c), .. }) if is_text(&ev) => {
                    self.flow.came(self.keys.now(), 1, false);
                    burst + c.len_utf8()
                }
                _ => 0,
            };
            let escaped = self.escaped.take().is_some_and(|at| self.keys.now() - at <= ESC_AGAIN);
            action = match self.take(&ev, &mut said) {
                Outcome::Submit(line) => {
                    self.leaving = None;
                    // What could come next was meant for the message before.
                    self.suggest(Vec::new());
                    Some(Action::Submit(line))
                }
                Outcome::Escape if working => {
                    self.leaving = None;
                    Some(Action::Escape)
                }
                Outcome::Escape if escaped && self.editor.is_empty() => {
                    self.leaving = None;
                    Some(Action::Press(Press::Rewind))
                }
                Outcome::Escape => {
                    self.leaving = None;
                    if escaped {
                        self.editor.drop_line();
                    } else {
                        self.escaped = Some(self.keys.now());
                    }
                    None
                }
                Outcome::Leave => Some(Action::Leave),
                Outcome::Interrupt if again => Some(Action::Leave),
                Outcome::Interrupt => {
                    self.leaving = Some(self.keys.now());
                    self.note = "Press Ctrl+C again to leave.".into();
                    None
                }
                Outcome::None | Outcome::Changed | Outcome::Paste | Outcome::AttachPaste => {
                    self.leaving = None;
                    self.note = said;
                    None
                }
            };
            if action.is_some() {
                self.ahead.extend(more);
                break;
            }
            next = more;
        }
        self.typed_path(burst);
        self.offer();
        if self.words() && !self.no_input {
            match &action {
                Some(Action::Submit(message)) => self.echo_sent(&message.shown()),
                _ => self.echo_typed(),
            }
        }
        self.draw()?;
        self.flow.drawn(self.keys.now());
        Ok((action, triggered))
    }

    /// The next event within `wait`. The rows behind an "@" can grow meanwhile, the dot moves
    /// while Eva works, and text that was printed too soon after a frame is drawn. Without any of
    /// that nothing runs and nothing is written.
    fn first(&mut self, wait: Duration) -> io::Result<Option<Event>> {
        let mut left = wait;
        loop {
            let now = self.keys.now();
            let changed = self.offer() || self.next_change.is_some_and(|at| at <= now);
            if changed || (self.due && (self.zone.work.is_none() || self.next_frame <= now)) {
                self.draw()?;
            }
            if self.words() && self.zone.work.is_none() && !left.is_zero() {
                self.your_turn()?;
            }
            let mut step = left;
            if self.offered.as_ref().is_some_and(|(_, more)| *more) {
                step = step.min(LOOK);
            }
            for at in self.next_change.into_iter().chain(self.due.then_some(self.next_frame)) {
                step = step.min(at.saturating_duration_since(now).max(Duration::from_millis(1)));
            }
            let event = self.event(step)?;
            left = left.saturating_sub(step);
            if event.is_some() || left.is_zero() {
                return Ok(event);
            }
        }
    }

    /// Ctrl+Z: give the terminal to the shell until the person comes back with `fg`.
    fn sleep(&mut self) -> io::Result<()> {
        if self.over {
            self.live.tell(&other_window(false))?;
        }
        let (rows, cursor) = self.live.below();
        // The shell writes in a row of its own, not behind half a sentence.
        let half = if self.live.at_line_start() { "" } else { "\n" };
        self.live.hold(half);
        self.live.frame(Frame { print: "", rows: &[], cursor: None })?;
        let slept = self.keys.sleep()?;
        if slept {
            self.live.start_over();
            self.said.line_gone();
            let asked = self.asked.take();
            if let Some(rows) = asked.clone().filter(|_| !self.over) {
                self.rows(rows)?;
            }
            self.asked = asked;
        }
        if self.over {
            self.live.tell(&other_window(true))?;
            self.over_again = true;
            return Ok(());
        }
        if self.keys.size() != self.size {
            // These rows were made for another window.
            self.due = true;
            return Ok(());
        }
        self.live.frame(Frame { print: "", rows: &rows, cursor })
    }

    /// Look for rows when the "@" word is a new one or more may have been found. Says whether the
    /// list changed.
    fn offer(&mut self) -> bool {
        let Some(word) = self.editor.mention().map(str::to_string) else {
            self.offered = None;
            let meant = Some(self.editor.plain_word().to_string()).filter(|word| !word.is_empty());
            let meant = meant.and_then(|word| self.helper.stands_for(&word));
            return self.editor.may_mean(meant);
        };
        self.editor.may_mean(None);
        if self.offered.as_ref().is_some_and(|(last, more)| *last == word && !more) {
            return false;
        }
        let found = self.helper.mentions(&word);
        self.offered = Some((word, found.more));
        self.editor.suggest(found.rows)
    }

    /// Give one event to the line. `said` gets what there is to know about it.
    fn take(&mut self, ev: &Event, said: &mut String) -> Outcome {
        match ev {
            Event::Key(k) if k.code == KeyCode::Tab && self.next_suggestion() => Outcome::Changed,
            // A terminal that can only paste text sends nothing when a picture was copied.
            Event::Paste(text) if text.is_empty() => {
                if let Clipboard::Files(taken) = self.helper.clipboard(&self.editor.all_files()) {
                    *said = taken.why;
                    self.editor.attach(taken.files);
                }
                Outcome::Changed
            }
            Event::Paste(text) => {
                self.paste(text, said);
                Outcome::Changed
            }
            _ => match self.editor.handle(ev) {
                Outcome::Paste => {
                    match self.helper.clipboard(&self.editor.all_files()) {
                        Clipboard::Files(taken) => {
                            *said = taken.why;
                            self.editor.attach(taken.files);
                        }
                        Clipboard::Text(text) => self.paste(&text, said),
                        Clipboard::Nothing(why) => *said = why,
                    }
                    Outcome::Changed
                }
                Outcome::AttachPaste => {
                    if let Some(text) = self.editor.active_paste_text() {
                        let taken = self.helper.attach_text(&text, &self.editor.all_files());
                        if !taken.files.is_empty() {
                            let size = crate::editor::paste_size(&text);
                            let mut files = taken.files.into_iter();
                            if let Some(first) = files.next() {
                                self.editor.replace_active_paste_with_file(first, &size);
                            }
                            self.editor.attach(files);
                            *said = if !taken.why.is_empty() {
                                taken.why
                            } else {
                                "Attached as a file · Eva can read it in parts".into()
                            };
                        } else {
                            *said = taken.why;
                        }
                    }
                    Outcome::Changed
                }
                other => other,
            },
        }
    }

    /// Files that the text names go along with the message. Any other text is typed, and so is one
    /// that names no file that can go. A paste larger than a quarter of the model's window becomes
    /// an attached file by itself.
    fn paste(&mut self, text: &str, said: &mut String) {
        if let Some(taken) = self.helper.dropped(text, &self.editor.all_files()) {
            *said = taken.why;
            if !taken.files.is_empty() {
                return self.editor.attach(taken.files);
            }
        }
        let clean = crate::text::clean_to_send(&crate::editor::plain_keys(text).replace("\r\n", "\n").replace('\r', "\n"));
        if self.helper.can_attach_text() && exceeds_quarter_window(&clean, self.window_tokens) {
            let taken = self.helper.attach_text(&clean, &self.editor.all_files());
            if !taken.files.is_empty() {
                let size = crate::editor::paste_size(&clean);
                let mut files = taken.files.into_iter();
                if let Some(first) = files.next() {
                    self.editor.insert_file_chip(first, &size);
                }
                self.editor.attach(files);
                *said = if !taken.why.is_empty() {
                    taken.why
                } else {
                    "Attached as a file · Eva can read it in parts".into()
                };
                return;
            }
            *said = taken.why;
        }
        self.editor.paste(text);
    }

    /// Let the files of a command go along with the next message. Says why one of them does not.
    pub fn bring(&mut self, paths: &[std::path::PathBuf]) -> String {
        let taken = self.helper.named(paths, &self.editor.all_files());
        self.editor.attach(taken.files);
        taken.why
    }

    /// Some terminals type the path of a file that is dropped on them, all of it at once.
    fn typed_path(&mut self, burst: usize) {
        let text = self.editor.before_cursor(burst);
        let starts = text.starts_with(['/', '"', '\'', '~', '\\']) || text.get(1..2) == Some(":") || text.starts_with("file:");
        if burst < SHORTEST_PATH || !starts {
            return;
        }
        if let Some(taken) = self.helper.dropped(&text.to_string(), &self.editor.all_files()) {
            self.note = taken.why;
            if !taken.files.is_empty() {
                self.editor.cut_before_cursor(burst);
                self.editor.attach(taken.files);
            }
        }
    }

    /// Take the input line away, so that something else can use the terminal.
    pub fn close(&mut self) -> io::Result<()> {
        self.card = None;
        self.opened();
        self.due = false;
        self.next_change = None;
        self.leave_line();
        self.live.close()
    }

    #[cfg(test)]
    fn shown(&self) -> Vec<String>
    where
        W: AsRef<[u8]>,
    {
        crate::testing::show(self.live.out().as_ref(), self.keys.size().0)
    }
}

/// Enter alone.
fn is_enter(ev: &Event) -> bool {
    matches!(ev, Event::Key(k) if k.code == KeyCode::Enter && k.modifiers.is_empty())
}

/// Whether `text` would fill more than a quarter of a model's context window (~4 bytes per token).
fn exceeds_quarter_window(text: &str, window_tokens: Option<usize>) -> bool {
    let Some(window) = window_tokens.filter(|w| *w > 0) else { return false };
    text.len().div_ceil(4) > window / 4
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{ctrl, key, press, Script};
    use crate::{Answer, Attached, Command, Item, Mention, Mentions, Picker, Taken};

    const YES_NO: [(char, &str); 3] = [('y', "Yes"), ('n', "No"), ('a', "Always in this chat")];

    fn screen(script: Script) -> Screen<Script, Vec<u8>> {
        let editor = Editor::new(Vec::new(), &[Command::new("help", "Show the commands")]);
        Screen::new(script, Vec::new(), Paint::PLAIN, editor)
    }
    fn wait() -> Duration {
        Duration::from_secs(5)
    }

    #[test]
    fn an_approval_waits_for_a_key_pressed_after_it_appeared() {
        // "yes" and Enter were typed while Eva worked. The question comes up in between.
        let script = Script::new().now(key('y')).now(key('e')).after(100, key('s'))
            .after(100, press(KeyCode::Enter)).after(2000, key('n'));
        let mut s = screen(script);
        s.print("Working on it").unwrap();
        assert_eq!(s.choose("Allow writing a.txt?", &YES_NO, || None).unwrap(), Answer::Key('n'));
        // Nothing typed was lost, and the Enter was for the message: it is sent now.
        assert_eq!(s.shown(), ["Working on it", "›"]);
        assert_eq!(s.poll(wait(), true).unwrap(), Some(Action::Submit("yes".into())));
    }

    /// That Eva asks for nothing is always on the screen, also while a question is open.
    #[test]
    fn what_must_be_seen_stays_below_the_line_and_every_question() {
        let mut s = screen(Script::new().after(2000, key('n')));
        let all = crate::Status { mode: "Allow everything".into(), all_allowed: true, ..Default::default() };
        s.zone().status = all.parts();
        for n in 1..=3 {
            s.print(&format!("Step {n}\n")).unwrap();
        }
        assert_eq!(s.shown(), ["Step 1", "Step 2", "Step 3", "›", "Allow everything"]);
        assert!(s.choose("Allow writing a.txt?", &[('x', "Never")], || Some("gone".into())).is_ok());
        let wrote = String::from_utf8(s.live.out().clone()).unwrap();
        let question = wrote.split("Allow writing a.txt?").nth(1).unwrap();
        assert!(!question.starts_with("Allow everything") && s.shown().iter().filter(|row| row.contains("Allow everything")).count() == 1);
        s.zone().status.clear();
        s.frame().unwrap();
        assert!(!s.shown().iter().any(|row| row.contains("Allow everything")));
    }

    #[test]
    fn a_question_longer_than_the_window_leaves_room_for_its_answers() {
        let question = (1..=40).map(|n| format!("Part {n} of the question.")).collect::<Vec<_>>().join("\n");
        let answers = || Picker::new(vec![Item::new("Use the first", ""), Item::new("Use the second", "")], 0);
        let mut s = screen(Script::new().sized(40, 12));
        // The script ends while the list is on the screen.
        assert!(s.pick(&question, answers(), true).is_err());
        let seen = s.shown();
        let window = &seen[seen.len() - 12..].join("\n");
        assert!(window.contains("Part 40") && window.contains("› 1 Use the first") && window.contains("2 Use the second"), "{window}");
        assert!(seen.iter().any(|r| r == "Part 1 of the question."), "{seen:#?}");

        let mut s = screen(Script::new().sized(40, 12).after(2000, key('x')).after(2000, press(KeyCode::Enter)));
        assert_eq!(s.ask_line(&question, true).unwrap(), Choice::Made("x".into()));
        assert_eq!(s.shown().iter().filter(|r| r.starts_with("Part 1 ")).count(), 1);
    }

    #[test]
    fn a_message_typed_at_an_approval_does_not_allow_anything() {
        // Every one of these holds an "a" or a "y", which would be a yes by itself.
        for words in ["what is that?", "a file I need", "you may not"] {
            let script = Script::new().after(2000, key(words.chars().next().unwrap())).text(&words[1..]).after(2000, key('n'));
            let mut s = screen(script);
            assert_eq!(s.choose("Allow writing a.txt?", &YES_NO, || None).unwrap(), Answer::Key('n'), "{words}");
            assert_eq!(s.editor().text(), words);
        }
    }

    #[test]
    fn ctrl_c_stops_at_an_approval_and_while_eva_works() {
        let mut s = screen(Script::new().after(5, ctrl('c')).text("hi").after(5, ctrl('c')).now(press(KeyCode::Esc)));
        assert_eq!(s.choose("Allow?", &YES_NO, || None).unwrap(), Answer::Interrupt);
        assert_eq!(s.poll(wait(), true).unwrap(), None);
        assert_eq!(s.poll(wait(), true).unwrap(), None);
        // The half-written message stays.
        assert_eq!(s.poll(wait(), true).unwrap(), Some(Action::Interrupt));
        assert_eq!(s.poll(wait(), true).unwrap(), Some(Action::Escape));
        assert_eq!(s.shown(), ["› hi"]);
    }

    #[test]
    fn a_question_answered_elsewhere_goes_away() {
        let mut s = screen(Script::new().after(60_000, key('y')));
        let mut asked = 0;
        let gone = s.choose("Allow?", &YES_NO, || { asked += 1; (asked == 3).then(|| "Answered in the browser.".into()) });
        assert_eq!(gone.unwrap(), Answer::Gone("Answered in the browser.".into()));
    }

    #[test]
    fn a_pasted_block_without_paste_marks_is_still_one_message() {
        let mut script = Script::new();
        for c in "one\ntwo\nthree".chars() {
            script = script.now(if c == '\n' { press(KeyCode::Enter) } else { key(c) });
        }
        let mut s = screen(script.after(300, press(KeyCode::Enter)));
        assert_eq!(s.poll(wait(), false).unwrap(), None);
        assert_eq!(s.shown(), ["› one", "  two", "  three"]);
        assert_eq!(s.poll(wait(), false).unwrap(), Some(Action::Submit("one\ntwo\nthree".into())));
    }

    /// Knows one file, has a picture on the clipboard, and finds a second row after a while.
    struct Files(Clipboard, usize);

    impl Helper for Files {
        fn dropped(&mut self, text: &str, there: &[Attached]) -> Option<Taken> {
            let file = || Attached { word: "Picture", name: "a.png".into(), path: "/home/user/a.png".into() };
            match text.trim() {
                "/home/user/a.png" if there.len() < 2 => Some(Taken { files: vec![file()], ..Taken::default() }),
                "/home/user/a.png" => Some(Taken { why: "Two files are enough.".into(), ..Taken::default() }),
                "/home/user/a.png /home/user/b.mp3" => Some(Taken { files: vec![file()], why: "b.mp3 cannot go.".into() }),
                _ => None,
            }
        }
        fn named(&mut self, _: &[std::path::PathBuf], there: &[Attached]) -> Taken {
            self.dropped("/home/user/a.png", there).unwrap()
        }
        fn clipboard(&mut self, _: &[Attached]) -> Clipboard {
            self.0.clone()
        }
        fn mentions(&mut self, typed: &str) -> Mentions {
            self.1 += 1;
            let row = |name: &str| Mention { name: format!("{typed}{name}"), ..Mention::default() };
            Mentions { rows: ["1", "2"][..self.1.min(2)].iter().map(|n| row(n)).collect(), more: self.1 < 2 }
        }
    }

    #[test]
    fn a_dropped_file_and_a_copied_picture_wait_above_the_line() {
        let shot = Attached { word: "Picture", name: String::new(), path: "/tmp/shot.png".into() };
        let mut script = Script::new().after(5, Event::Paste("/home/user/a.png ".into())).after(5, ctrl('v')).after(5, Event::Paste(String::new()));
        // A terminal without paste marks types the path at once.
        for c in "/home/user/a.png".chars() {
            script = script.now(key(c));
        }
        let mut s = screen(script.after(500, key('?')).after(500, press(KeyCode::Enter)));
        s.help_with(Box::new(Files(Clipboard::Files(Taken { files: vec![shot.clone()], ..Taken::default() }), 0)));
        s.poll(wait(), false).unwrap();
        assert_eq!(s.shown(), ["[Picture 1 a.png]", "Backspace takes the last one away.", "›"]);
        s.poll(wait(), false).unwrap();
        s.poll(wait(), false).unwrap();
        assert_eq!(s.editor().files().len(), 3);
        assert_eq!(s.shown().iter().filter(|row| row.contains("/home/user/a.png")).count(), 1, "refused, so the path stays text");
        assert!(s.shown().contains(&"Two files are enough.".to_string()), "{:?}", s.shown());
        s.poll(wait(), false).unwrap();
        assert!(!s.shown().contains(&"Two files are enough.".to_string()));
        let Some(Action::Submit(message)) = s.poll(wait(), false).unwrap() else { panic!() };
        assert_eq!((message.text.as_str(), message.files.len(), &message.files[1]), ("/home/user/a.png?", 3, &shot));
        assert_eq!(s.shown(), ["›"]);
    }

    #[test]
    fn of_several_dropped_files_those_go_that_can() {
        let mut s = screen(Script::new().after(5, Event::Paste("/home/user/a.png /home/user/b.mp3".into())));
        s.help_with(Box::new(Files(Clipboard::Nothing(String::new()), 0)));
        s.poll(wait(), false).unwrap();
        assert_eq!(s.shown(), ["[Picture 1 a.png]", "Backspace takes the last one away.", "›", "b.mp3 cannot go."]);
        assert_eq!(s.bring(&["a.png".into()]), "");
        assert_eq!((s.bring(&["a.png".into()]).as_str(), s.editor().files().len()), ("Two files are enough.", 2));
    }

    #[test]
    fn copied_text_and_an_empty_clipboard_do_what_they_can() {
        let mut s = screen(Script::new().after(5, ctrl('v')));
        s.help_with(Box::new(Files(Clipboard::Text("two\nrows".into()), 0)));
        s.poll(wait(), false).unwrap();
        assert_eq!(s.shown(), ["› two", "  rows"]);
        let mut s = screen(Script::new().after(5, ctrl('v')));
        s.poll(wait(), false).unwrap();
        assert_eq!(s.shown(), ["›", "Files cannot go along here."]);
    }

    #[test]
    fn the_list_behind_an_at_sign_grows_while_nobody_types() {
        let mut s = screen(Script::new().text("@a").after(900, press(KeyCode::Down)).after(20, press(KeyCode::Enter)));
        s.help_with(Box::new(Files(Clipboard::Nothing(String::new()), 0)));
        s.poll(wait(), false).unwrap();
        assert_eq!(s.shown(), ["› @", "› 1"]);
        s.poll(wait(), false).unwrap();
        assert_eq!(s.shown(), ["› @a", "› a1", "  a2"]);
        s.poll(wait(), false).unwrap();
        assert_eq!(s.poll(wait(), false).unwrap(), None);
        assert_eq!(s.editor().text(), "@a2 ");
    }

    #[test]
    fn the_mouse_stays_with_the_terminal() {
        // Selecting text works because nothing here ever asks for the mouse.
        for source in [include_str!("raw.rs"), include_str!("keys.rs"), include_str!("live.rs")] {
            for asks in ["?1000h", "?1002h", "?1003h", "EnableMouse"] {
                assert!(!source.contains(asks), "{asks}");
            }
        }
    }

    #[test]
    fn leaving_takes_two_presses_and_the_first_clears_the_line() {
        let script = Script::new().now(key('x')).after(9, ctrl('c')).after(9, ctrl('c')).after(9, ctrl('c'));
        let mut s = screen(script);
        for shown in ["› x", "›"] {
            assert_eq!(s.poll(wait(), false).unwrap(), None);
            assert_eq!(s.shown(), [shown]);
        }
        assert_eq!(s.poll(wait(), false).unwrap(), None);
        assert_eq!(s.shown(), ["›", "Press Ctrl+C again to leave."]);
        assert_eq!(s.poll(wait(), false).unwrap(), Some(Action::Leave));
    }

    #[test]
    fn ctrl_c_while_working_lets_a_second_ctrl_c_leave_soon_after() {
        let script = Script::new().after(10, ctrl('c')).after(200, ctrl('c'));
        let mut s = screen(script);
        assert_eq!(s.poll(wait(), true).unwrap(), Some(Action::Interrupt));
        assert_eq!(s.poll(wait(), false).unwrap(), Some(Action::Leave));

        // After the window expires, Ctrl+C asks again instead of leaving at once.
        let late = Script::new().after(10, ctrl('c')).after(3_500, ctrl('c'));
        let mut s = screen(late);
        assert_eq!(s.poll(wait(), true).unwrap(), Some(Action::Interrupt));
        assert_eq!(s.poll(wait(), false).unwrap(), None);
        assert_eq!(s.shown(), ["›", "Press Ctrl+C again to leave."]);
    }


    #[test]
    fn enter_behind_a_backslash_begins_a_row_unless_it_is_in_a_text() {
        let typed = |script: Script, text: &str| text.chars().fold(script, |script, c| script.after(0, if c == '\n' { press(KeyCode::Enter) } else { key(c) }));
        for (pause, want) in [(200, "a\nb"), (0, "a\\\nb")] {
            let script = typed(Script::new(), "a\\\n").after(pause, key('b')).after(600, press(KeyCode::Enter));
            let mut s = screen(script);
            let sent = loop {
                match s.poll(Duration::from_secs(5), false).unwrap() {
                    Some(Action::Submit(message)) => break message.text,
                    other => assert!(other.is_none(), "{other:?}"),
                }
            };
            assert_eq!(sent, want, "{pause}");
        }
    }

    #[test]
    fn a_narrow_window_shows_every_choice() {
        let mut s = screen(Script::new().sized(24, 12).after(2000, key('a')));
        s.set_status("Thinking for 3 s. Ctrl+C stops it.").unwrap();
        assert_eq!(s.shown(), ["─●─ Thinking for 3 s. …", "›"]);
        let mut frames = Vec::new();
        s.choose("Allow running npm test in demo-repo?", &YES_NO, || { None }).unwrap();
        frames.extend_from_slice(s.live.out());
        let text = String::from_utf8(frames).unwrap();
        for part in ["Allow running npm test", "[y] Yes", "[n] No", "[a] Always in this chat"] {
            assert!(text.contains(part), "{part}");
        }
    }

    #[test]
    fn a_list_and_a_line_take_the_place_of_the_input() {
        let script = Script::new().after(5, press(KeyCode::Down)).after(5, press(KeyCode::Enter)).text("ok")
            .after(5, press(KeyCode::Enter));
        let mut s = screen(script);
        let items = vec![Item::new("One", ""), Item::new("Two", "")];
        assert_eq!(s.pick("Which?", Picker::new(items, 0), false).unwrap(), Choice::Made(vec![1]));
        assert_eq!(s.ask_line("At what time?", false).unwrap(), Choice::Made("ok".into()));
        s.lines(&["Done.".into()]).unwrap();
        s.close().unwrap();
        assert_eq!(s.shown(), ["Done.", ""]);
    }

    #[test]
    fn a_mark_and_enter_that_come_together_still_answer_a_list() {
        for together in [vec![key(' '), press(KeyCode::Enter)], vec![Event::Paste(" ".into()), press(KeyCode::Enter)]] {
            let script = together.into_iter().fold(Script::new().after(500, press(KeyCode::Down)), |script, ev| script.now(ev));
            let mut s = screen(script);
            let items = vec![Item::new("One", ""), Item::new("Two", "")];
            assert_eq!(s.pick("What?", Picker::new(items, 0).many(&[]), false).unwrap(), Choice::Made(vec![1]));
        }
    }

    #[test]
    fn a_window_made_narrower_leaves_nothing_behind() {
        let mut s = screen(Script::new().sized(40, 10).after(5, Event::Resize(20, 10)).after(5, key('k')));
        s.print("Text\n").unwrap();
        s.set_status("A status that fits in forty columns").unwrap();
        let mut term = crate::testing::Term::new(40, 10);
        term.feed(s.live.out());
        let before = s.live.out().len();
        s.poll(wait(), false).unwrap();
        term.resize(20);
        term.feed(&s.live.out()[before..]);
        assert_eq!(term.all(), ["Text", "─●─ A status that …", "› k"]);
        assert_eq!(term.cursor(), (2, 3));
    }

    #[test]
    fn ctrl_l_draws_the_live_rows_again() {
        let mut s = screen(Script::new().after(5, key('k')).after(5, ctrl('l')).after(2000, key('x')));
        s.print("Text\n").unwrap();
        s.poll(wait(), false).unwrap();
        let before = s.written().1;
        s.poll(Duration::from_secs(1), false).unwrap();
        s.poll(Duration::ZERO, false).unwrap();
        assert!(s.written().1 > before);
        assert_eq!(s.shown(), ["Text", "› k"]);
    }

    #[test]
    fn a_stream_resized_while_rendering_keeps_the_pending_word_and_draft() {
        for plain in [false, true] {
            let mut s = screen(Script::new().sized(146, 24));
            if !plain {
                s.set_paint(Paint::basic(true));
            }
            s.live.plain = plain;
            s.live.together = !plain;
            let draft = "a message of some length that is typed and not sent yet";
            s.editor.set(draft);
            s.zone.status = status();
            let now = Keys::now(&s.keys);
            s.work(Some(busy(crate::Doing::Writing, &s)));
            let line = "word0070 word0071 word0072 word0073 word0074 word0075 word0076 word0077";
            s.live.hold(line);
            s.draw().unwrap();
            let mut term = crate::testing::Term::new(146, 24);
            term.feed(s.live.out());
            let before = s.written();

            // The input cursor reflows one more row just as the 60-column frame is being made.
            term.resize(90);
            term.resize(60);
            s.keys.size = (60, 24);
            s.window().unwrap();
            s.live.resize(60, 24);
            // Exercise both extending an open line and finishing one.
            s.live.hold(if plain { " word0078\n" } else { " word0078" });
            let (rows, cursor, _) = s.live_rows(now, 60, 24, true);
            s.keys.size = (41, 24);
            term.resize(41);
            s.show(&rows, cursor).unwrap();
            assert_eq!(s.written(), before, "the stale 60-column frame would overwrite the work row");
            assert!(s.due && s.live.holds());

            s.live.hold(if plain { "word0079\n" } else { "\nword0079\n" });
            s.draw().unwrap();
            term.feed(&s.live.out()[before.1 as usize..]);
            assert_eq!(term.all().join("").matches("Writing").count(), 1);
            let fed = s.live.out().len();
            s.work(None);
            s.draw().unwrap();
            term.feed(&s.live.out()[fed..]);
            let text = term.all().join("").replace(' ', "");
            assert!(text.starts_with(&format!("{}word0078word0079", line.replace(' ', ""))), "{text}");
            assert_eq!(text.matches("word").count(), 10);
            assert_eq!(text.matches(&draft.replace(' ', "")).count(), 1);
            assert!(!text.contains("Writing") && !text.contains("Escstops"), "{text}");
        }
    }

    #[test]
    fn a_stream_waits_for_the_last_width_in_a_resize_burst() {
        let script = Script::new().sized(146, 24)
            .after(5, Event::Resize(90, 24))
            .after(160, Event::Resize(60, 24))
            .after(160, Event::Resize(41, 24));
        let mut s = screen(script);
        s.editor.set("a message of some length that is typed and not sent yet");
        s.print("word0080 word0081 word0082 word0083 word0084 word0085").unwrap();
        s.work(Some(busy(crate::Doing::Writing, &s)));
        s.draw().unwrap();
        let mut term = crate::testing::Term::new(146, 24);
        term.feed(s.live.out());
        let before = s.live.out().len();
        s.print(" word0086 word0087 word0088 word0089\n").unwrap();
        assert_eq!(s.poll(wait(), true).unwrap(), None);
        assert_eq!(s.size, (41, 24));
        for width in [90, 60, 41] {
            term.resize(width);
        }
        term.feed(&s.live.out()[before..]);
        let text = term.all().join("").replace(' ', "");
        assert!(text.starts_with("word0080word0081word0082word0083word0084word0085word0086word0087word0088word0089"), "{text}");
        assert_eq!(text.matches("word").count(), 10);
        assert_eq!(text.matches("Writing").count(), 1);
        assert_eq!(text.matches("amessageofsomelengththatistypedandnotsentyet").count(), 1);
    }

    #[test]
    fn a_streaming_resize_does_not_hold_back_typing_or_stop_keys() {
        for event in [key('x'), press(KeyCode::Esc), ctrl('c')] {
            let mut s = screen(Script::new().after(10, event.clone()));
            s.work(Some(busy(crate::Doing::Writing, &s)));
            let start = Keys::now(&s.keys);
            s.settle().unwrap();
            let limit = if is_interrupt(&event) { Duration::from_millis(10) } else { s.keys.settles().0 };
            assert!(Keys::now(&s.keys) - start <= limit);
            assert_eq!(s.event(Duration::ZERO).unwrap(), Some(event));
        }
    }

    #[test]
    fn a_resize_during_layout_preserves_the_pending_stream() {
        struct Jump {
            width: std::cell::Cell<usize>,
            moving: bool,
        }
        impl Keys for Jump {
            fn next(&mut self, _: Duration) -> io::Result<Option<Event>> {
                Ok(None)
            }
            fn size(&self) -> (usize, usize) {
                let width = if self.moving { self.width.replace(41) } else { self.width.get() };
                (width, 24)
            }
        }
        let keys = Jump { width: std::cell::Cell::new(60), moving: false };
        let mut s = Screen::new(keys, Vec::new(), Paint::PLAIN, Editor::new(Vec::new(), &[]));
        s.set_status("Writing").unwrap();
        s.live.hold("word0086 word0087 word0088 word0089");
        let before = s.live.out().len();
        s.keys.moving = true;
        s.draw().unwrap();
        assert_eq!(s.live.out().len(), before, "a stale layout must never be written");
        assert!(s.due && s.live.holds());
        s.draw().unwrap();
        assert_eq!(s.size, (41, 24));
        let written = String::from_utf8_lossy(&s.live.out()[before..]);
        assert_eq!(written.matches("word0086 word0087 word0088 word0089").count(), 1);
    }

    /// While the edge is pulled the terminal may already have another width than the one it told.
    /// So nothing is written then, but once a second, right after a new size came.
    #[test]
    fn a_window_that_is_pulled_is_drawn_once_a_second_and_after_the_last_size() {
        let mut script = Script::new().sized(100, 20);
        for n in 1..=50 {
            script = script.after(50, Event::Resize(100 - n, 20));
        }
        let mut s = screen(script.after(20, key('k')).after(2000, key('x')));
        s.set_status("Answering").unwrap();
        let (frames, start) = (s.written().0, Keys::now(&s.keys));
        let mut drawn = Vec::new();
        while s.editor.text().is_empty() {
            let before = s.written().0;
            s.print("word ").unwrap();
            s.poll(Duration::from_millis(10), true).unwrap();
            if s.written().0 > before {
                drawn.push(((Keys::now(&s.keys) - start).as_millis() / 100, s.size.0));
            }
        }
        assert_eq!(s.size, (50, 20));
        assert!((3..=6).contains(&(s.written().0 - frames)), "{drawn:?}");
        assert!(drawn.iter().any(|(at, _)| (9..=12).contains(at)), "{drawn:?}");
    }

    /// A phone that opens its keyboard makes the window lower, and then its owner types.
    #[test]
    fn letters_typed_after_a_new_size_do_not_hold_the_screen_back() {
        let mut script = Script::new().after(5, Event::Resize(50, 12));
        for _ in 0..40 {
            script = script.after(50, key('k'));
        }
        let mut s = screen(script);
        s.set_status("Answering").unwrap();
        let (start, frames) = (Keys::now(&s.keys), s.written().0);
        while s.written().0 == frames {
            s.poll(Duration::from_millis(10), true).unwrap();
        }
        assert!(Keys::now(&s.keys) - start < Duration::from_millis(200), "{:?}", Keys::now(&s.keys) - start);
    }

    /// While the window is pulled a question cannot be drawn, so nobody has read it yet.
    #[test]
    fn a_key_pressed_before_the_window_stands_still_answers_nothing() {
        let pulled = || {
            let mut script = Script::new();
            for n in 1..=12 {
                script = script.after(50, Event::Resize(60 - n, 20));
                if n == 6 {
                    script = script.after(5, key('y'));
                }
            }
            let mut s = screen(script.after(2000, key('n')).after(2000, press(KeyCode::Enter)));
            // The size is another one already, and nobody has told so.
            s.keys.size = (59, 20);
            s
        };
        let mut s = pulled();
        assert_eq!(s.choose("Allow writing a.txt?", &YES_NO, || None).unwrap(), Answer::Key('n'));
        assert_eq!(s.editor.text(), "y", "it is kept for the message");
        let mut s = pulled();
        s.ask_line("Your name?", true).unwrap();
        assert_eq!(s.editor.text(), "y");
        // The same when the edge is pulled while the question is there.
        let mut script = Script::new().after(400, Event::Resize(50, 20)).after(5, key('y'));
        for n in 1..=12 {
            script = script.after(50, Event::Resize(50 - n, 20));
        }
        let mut s = screen(script.after(2000, key('n')));
        assert_eq!(s.choose("Allow writing a.txt?", &YES_NO, || None).unwrap(), Answer::Key('n'));
    }

    /// A clock that only moves when somebody waits, and a key after an hour.
    fn long() -> Script {
        Script::new().sized(200, 50).after(3_600_000, key('x'))
    }

    fn busy(doing: crate::Doing, s: &Screen<Script, Vec<u8>>) -> Work {
        let now = Keys::now(&s.keys);
        Work { doing, since: now, heard: now, stop: "Esc stops" }
    }

    fn status() -> Vec<crate::Part> {
        crate::Status { mode: "Ask for changes".into(), model: "Demo 32B".into(), folder: "demo-repo".into(), ..Default::default() }.parts()
    }

    /// What was written while `each` ran: frames and bytes.
    fn wrote(s: &mut Screen<Script, Vec<u8>>, mut each: impl FnMut(&mut Screen<Script, Vec<u8>>)) -> (u64, u64) {
        let before = s.written();
        each(s);
        let after = s.written();
        (after.0 - before.0, after.1 - before.1)
    }

    #[test]
    fn nothing_is_written_while_nothing_happens() {
        let mut s = screen(long());
        s.set_paint(Paint::basic(true));
        s.print("Welcome.\n").unwrap();
        s.zone().status = status();
        s.invite("Write to Eva");
        s.poll(Duration::from_millis(1), false).unwrap();
        // One minute, asked for in pieces as the chat does it.
        let idle = |s: &mut Screen<Script, Vec<u8>>| (0..60).for_each(|_| assert_eq!(s.poll(Duration::from_secs(1), false).unwrap(), None));
        assert_eq!(wrote(&mut s, idle), (0, 0));
        s.editor().set("/");
        s.poll(Duration::from_millis(1), false).unwrap();
        assert_eq!(wrote(&mut s, idle), (0, 0), "an open menu");
        s.editor().set("");
        let mut left = 62;
        let mut from = (0, 0);
        let choices = [('y', "Yes")];
        let mut live = screen(long());
        live.zone().status = status();
        let asked = live.choose("Allow writing a.txt?", &choices, || {
            left -= 1;
            (left == 0).then(|| "gone".into())
        });
        assert_eq!(asked.unwrap(), Answer::Gone("gone".into()));
        from = (live.written().0 - from.0, live.written().1);
        assert_eq!(from.0, 2, "an open question is written once and taken away once");
    }

    #[test]
    fn a_thinking_eva_writes_eight_small_frames_a_second() {
        let mut s = screen(long());
        s.set_paint(Paint::basic(true));
        s.zone().status = status();
        let work = busy(crate::Doing::Thinking, &s);
        s.work(Some(work));
        s.poll(Duration::from_millis(1), true).unwrap();
        let (frames, bytes) = wrote(&mut s, |s| (0..4).for_each(|_| assert_eq!(s.poll(Duration::from_secs(1), true).unwrap(), None)));
        assert!((28..=33).contains(&frames) && bytes <= 4 * 700, "{frames} frames, {bytes} bytes in 4 s");
        // Without motion it is the seconds alone, in steps of ten.
        s.set_motion(Motion::Still);
        s.poll(Duration::from_millis(1), true).unwrap();
        let (frames, _) = wrote(&mut s, |s| (0..30).for_each(|_| assert_eq!(s.poll(Duration::from_secs(1), true).unwrap(), None)));
        assert!(frames <= 4, "{frames}");
    }

    #[test]
    fn a_fast_answer_is_collected_and_a_key_is_shown_at_once() {
        for (pieces, times) in [(70, 4.0), (3_000, 1.5)] {
            let mut s = screen(long());
            s.set_paint(Paint::basic(true));
            s.zone().status = status();
            let work = busy(crate::Doing::Other("Writing".into()), &s);
            s.work(Some(work));
            s.poll(Duration::from_millis(1), true).unwrap();
            let mut text = 0;
            let (frames, bytes) = wrote(&mut s, |s| {
                for n in 0..pieces * 2 {
                    let piece = if n % 25 == 24 { "word.\n" } else { "words " };
                    text += piece.len();
                    s.print(piece).unwrap();
                    s.poll(Duration::from_micros(1_000_000 / pieces), true).unwrap();
                }
            });
            assert!(frames <= 33, "{pieces} a second: {frames} frames in 2 s");
            assert!((bytes as f64) < text as f64 * times, "{pieces} a second: {bytes} bytes for {text}");
        }
        let mut s = screen(Script::new().after(3, key('h')).after(3, key('i')));
        let work = busy(crate::Doing::Thinking, &s);
        s.work(Some(work));
        for wanted in ["› h", "› hi"] {
            s.poll(wait(), true).unwrap();
            assert_eq!(s.shown()[1], wanted);
        }
    }

    #[test]
    fn a_full_frame_is_small_and_nothing_clears_the_window() {
        let mut s = screen(long());
        s.set_paint(Paint::basic(true));
        s.zone().status = status();
        s.zone().plan = (0..7).map(|n| crate::panels::PlanItem { state: crate::panels::PlanState::Open, text: format!("Step number {n} of the plan") }).collect();
        s.zone().waiting = vec!["also look at the discount".into()];
        let work = busy(crate::Doing::Thinking, &s);
        s.work(Some(work));
        let (frames, bytes) = wrote(&mut s, |s| s.frame().unwrap());
        assert!(frames == 1 && bytes <= 1_500, "{bytes}");
        for n in 0..300 {
            s.print(&format!("Row {n}\n")).unwrap();
        }
        s.set_status("").unwrap();
        s.close().unwrap();
        assert_eq!(s.shown().iter().filter(|row| row.starts_with("Row ")).count(), 300);
        let all = String::from_utf8(s.live.out().clone()).unwrap();
        for never in ["\x1b[2J", "\x1b[3J", "\x1b[H", "\x1b[r"] {
            assert!(!all.contains(never), "{never:?}");
        }
    }

    #[test]
    fn tab_takes_what_was_suggested() {
        let mut s = screen(Script::new().after(5, press(KeyCode::Tab)).after(5, press(KeyCode::Enter)));
        s.suggest(vec!["run the tests".into()]);
        s.frame().unwrap();
        assert_eq!(s.shown(), ["› run the tests  (Tab takes this)"]);
        s.poll(wait(), false).unwrap();
        assert_eq!(s.shown(), ["› run the tests"]);
        assert_eq!(s.poll(wait(), false).unwrap(), Some(Action::Submit("run the tests".into())));
    }

    #[test]
    fn a_command_typed_during_a_question_stays_a_command() {
        let burst = "/about".chars().fold(Script::new().after(1000, key('/')), |script, c| if c == '/' { script } else { script.now(key(c)) })
            .now(press(KeyCode::Enter)).after(2000, key('n'));
        let mut s = screen(burst);
        assert_eq!(s.choose("Send this to Eva?", &YES_NO, || None).unwrap(), Answer::Key('n'));
        let Some(Action::Submit(message)) = s.poll(wait(), false).unwrap() else { panic!("expected /about") };
        assert_eq!((message.text.as_str(), message.plain), ("/about", false));

        // A real pasted slash text stays plain text, not a command.
        let pasted = Script::new().after(1000, Event::Paste("/about".into())).after(50, press(KeyCode::Enter)).after(2000, key('n'));
        let mut s = screen(pasted);
        assert_eq!(s.choose("Send this to Eva?", &YES_NO, || None).unwrap(), Answer::Key('n'));
        let Some(Action::Submit(message)) = s.poll(wait(), false).unwrap() else { panic!("expected pasted /about") };
        assert_eq!((message.text.as_str(), message.plain), ("/about", true));
    }

    #[test]
    fn card_replaces_input_closes_on_esc_question_or_any_key_and_falls_back_when_tight() {
        let cmds: Vec<Command> = ["rewind", "queue", "mode", "model"].into_iter().map(|n| Command::new(n, "help")).collect();
        let make = |script: Script| {
            let mut s = Screen::new(script, Vec::new(), Paint::PLAIN, Editor::new(Vec::new(), &cmds));
            s.invite("Write to Eva · / commands · ? keys");
            s.zone().status = crate::Status { mode: "Smart".into(), model: "Demo 32B".into(), ..Default::default() }.parts();
            s.print("Earlier answer\n").unwrap();
            s
        };
        let open = |s: &mut Screen<Script, Vec<u8>>| {
            let framed = crate::keymap::card(&cmds, false, false, s.size().0);
            let fallback = crate::keymap::card_plain(&cmds, false, false, s.columns());
            s.show_card(framed, fallback).unwrap();
        };

        // 1. Card replaces input line, status stays below, and Esc closes without printing into conversation.
        let mut s = make(Script::new().sized(80, 24).after(10, press(KeyCode::Esc)));
        open(&mut s);
        assert!(s.card_open());
        let while_open = s.shown();
        assert!(while_open.iter().any(|r| r.starts_with("┌─ Keys ─")), "{while_open:#?}");
        assert!(while_open.last().unwrap().contains("Smart · Demo 32B"), "{while_open:#?}");
        assert!(!while_open.iter().any(|r| r.starts_with("› ")), "replaces input line: {while_open:#?}");
        assert_eq!(s.poll(wait(), true).unwrap(), None, "Esc closes card instead of stopping work");
        assert!(!s.card_open());
        assert_eq!(s.shown(), ["Earlier answer", "› Write to Eva · / commands · ? keys", "Smart · Demo 32B"]);

        // 2. ? closes the card without reopening or typing '?'.
        let mut s = make(Script::new().sized(120, 30).after(10, key('?')));
        open(&mut s);
        assert_eq!(s.poll(wait(), false).unwrap(), None);
        assert!(!s.card_open());
        assert!(s.editor.is_empty());
        assert_eq!(s.shown(), ["Earlier answer", "› Write to Eva · / commands · ? keys", "Smart · Demo 32B"]);

        // 3. Any other key closes the card and performs its normal action.
        let mut s = make(Script::new().sized(120, 30).after(10, key('h')).after(10, ctrl('o')));
        open(&mut s);
        assert_eq!(s.poll(wait(), false).unwrap(), None);
        assert!(!s.card_open());
        assert_eq!(s.editor.text(), "h");
        open(&mut s);
        assert_eq!(s.poll(wait(), false).unwrap(), Some(Action::Steps));
        assert!(!s.card_open());

        // 4. A question of Eva closes the card at once.
        let mut s = make(Script::new().sized(80, 24).after(2000, key('n')));
        open(&mut s);
        assert!(s.card_open());
        assert_eq!(s.choose("Allow writing a.txt?", &YES_NO, || None).unwrap(), Answer::Key('n'));
        assert!(!s.card_open());
        assert_eq!(s.shown(), ["Earlier answer", "› Write to Eva · / commands · ? keys", "Smart · Demo 32B"]);

        // 5. Tight window (no room) prints plain fallback instead of holding an overlay.
        let mut s = make(Script::new().sized(80, 14));
        open(&mut s);
        assert!(!s.card_open());
        assert!(s.shown().iter().any(|r| r.contains("/keys all shortcuts")));

        // 6. Motion::Words prints plain fallback instead of holding an overlay.
        let mut s = make(Script::new().sized(120, 30));
        s.set_motion(Motion::Words);
        open(&mut s);
        assert!(!s.card_open());
        let out = String::from_utf8(s.live.out().clone()).unwrap();
        assert!(out.contains("/keys all shortcuts") && !out.contains("┌─ Keys"), "{out}");
    }

    #[test]
    fn resuming_a_long_styled_markdown_answer_at_80x24_keeps_input_and_status_at_bottom() {
        use crate::testing::Term;
        use crate::{Depth, Fullness, Markdown, Row, Signs, Status, Table, Theme, Took};
        use std::sync::LazyLock;

        static NIGHT: LazyLock<Theme> = LazyLock::new(|| Theme::built_in("night", true).unwrap());
        let paint = Paint::new(&NIGHT, Depth::True, Signs::Full);

        let answer = "\
| Month | Order count |
| --- | ---: |
| January | 150 |
| February | 210 |
| March | 180 |
| April | 90 |
| May | 90 |
| June | 270 |

**Total:** 990 orders across the six months.

**Average:** 165 orders per month across the half year.

**May to June change:** Orders rose by 180 from May to June, tripling the monthly volume to reach the half-year peak.

End of months.";

        let old_status = Status {
            mode: "Smart".into(),
            model: "demo-30b".into(),
            cost: "free".into(),
            folder: "demo-shop".into(),
            branch: "main".into(),
            ..Default::default()
        }
        .parts();
        let new_status = Status {
            mode: "Smart".into(),
            model: "demo-30b".into(),
            cost: "free".into(),
            context: Some(Fullness { percent: 1, about: true }),
            folder: "demo-shop".into(),
            branch: "main".into(),
            title: "Check the shop totals".into(),
            ..Default::default()
        }
        .parts();
        let old_status_text = crate::fit(&old_status, 80).plain();
        let new_status_text = crate::fit(&new_status, 80).plain();
        assert_ne!(old_status_text, new_status_text);

        let script = Script::new().sized(80, 24).now(press(KeyCode::Enter));
        let mut s = Screen::new(script, Vec::new(), paint, Editor::default());
        s.invite("Write to Eva · / commands · ? keys");
        s.zone().status = old_status;

        // Prior answers + /new fill the 80x24 screen.
        for n in 0..30 {
            s.print(&format!("Prior answer line {n}\n")).unwrap();
        }
        s.say("This is a new chat.", Paint::dim).unwrap();

        // /resume picker opens and Enter chooses the first chat.
        let mut table = Table {
            title: "Chats in demo-shop".into(),
            rows: vec![Row::new(&["Check the shop totals", "just now", "demo-30b", ""])],
            gives_way: vec![2, 3],
            tab: true,
            keys: "Enter goes on · Tab all chats · Esc closes".into(),
            ..Table::default()
        };
        assert_eq!(s.table(&mut table, |_| {}).unwrap(), Choice::Made(Took::Row(0, 0)));

        // Replay glance + last turn (matching folder.rs::go_on -> show_last -> show_lines).
        s.say("   Check the shop totals · just now, 10 messages\n", Paint::dim).unwrap();
        s.print("› Check the shop totals\n\n").unwrap();
        let mut md = Markdown::new(s.columns(), s.paint()).charts(true);
        let shown = md.push(answer) + &md.finish();
        s.print(shown.trim_end()).unwrap();
        s.print("\n\n").unwrap();

        // Resumed chat updates context + title in the status line.
        s.zone().status = new_status;
        s.frame().unwrap();

        let mut term = Term::new(80, 24);
        term.feed(s.live.out());
        let all = term.all();
        let screen = term.screen();

        assert!(all.iter().any(|r| r.contains("Order count") && r.contains("first 150") && r.contains("high 270") && r.contains("last 270")), "{all:#?}");
        let idx = |needle: &str| all.iter().position(|r| r.contains(needle)).unwrap_or_else(|| panic!("missing {needle:?}: {all:#?}"));
        let input = "› Write to Eva · / commands · ? keys";
        assert!(idx("Total:") < idx("Average:") && idx("Average:") < idx("May to June change:") && idx("May to June change:") < idx("End of months."));
        assert!(idx("End of months.") < idx(input));
        assert_eq!(all.iter().filter(|r| r.contains(input)).count(), 1, "{all:#?}");
        assert!(!all.iter().any(|r| r == &old_status_text), "stale status left behind: {all:#?}");
        assert_eq!(screen[screen.len() - 2..], [input, new_status_text.as_str()], "{screen:#?}");
        assert_eq!(term.cursor(), (screen.len() - 2, 2));
        assert!(term.visible());

        // Plain screen reader mode (Motion::Words) prints the whole answer without redrawing.
        let mut words_screen = Screen::new(Script::new().sized(80, 24), Vec::new(), Paint::PLAIN, Editor::default());
        words_screen.set_motion(Motion::Words);
        let mut md = Markdown::new(words_screen.columns(), words_screen.paint()).charts(false);
        let shown = md.push(answer) + &md.finish();
        words_screen.print(shown.trim_end()).unwrap();
        words_screen.print("\n\n").unwrap();
        let plain_out = String::from_utf8(words_screen.live.out().clone()).unwrap();
        assert!(plain_out.contains("January") && plain_out.contains("Total:") && plain_out.contains("May to June change:") && plain_out.contains("End of months."), "{plain_out}");
        assert!(!plain_out.contains("\x1b["), "no cursor redraw escapes in plain screen reader mode: {plain_out:?}");
    }

    #[test]
    fn screen_link_and_link_label_respect_capabilities_and_url_safety() {
        let url = "https://auth.example.com/oauth/authorize?state=demo&code_challenge=0123456789abcdef";

        // Supported terminal: can_link is true, link_label emits OSC 8 without showing raw URL.
        let mut s = Screen::new(Script::new().sized(80, 24), Vec::new(), Paint::basic(true).with_links(true), Editor::default());
        s.set_motion(Motion::Full);
        assert!(s.can_link());
        assert!(s.link_label("OpenAI sign-in page", url).unwrap());
        let mut term = crate::testing::Term::new(80, 24);
        term.feed(s.live.out());
        assert!(term.all().iter().any(|row| row == "OpenAI sign-in page"), "{:?}", term.all());
        assert!(!term.all().join("\n").contains(url), "long url should not flood visible rows: {:?}", term.all());
        assert!(term.told().iter().any(|osc| osc == &format!("8;;{url}")), "{:?}", term.told());

        // Unsafe URLs never emit OSC 8, neither via link_label nor via link.
        for bad in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "https://user:secret@auth.example.com/oauth",
            "http://127.0.0.1:4310/app/#pair=0123",
            "https://auth.example.com/oauth?state=demo\x1b]52;c;ZGF0YQ==\x07",
            "https://auth.example.com/oauth?state=demo\u{009c}injected",
            "https://auth.example.com/oauth?state=demo\nspoof",
        ] {
            let mut s = Screen::new(Script::new().sized(80, 24), Vec::new(), Paint::basic(true).with_links(true), Editor::default());
            s.set_motion(Motion::Full);
            assert!(!s.link_label("OpenAI sign-in page", bad).unwrap(), "unsafe url must not emit OSC 8: {bad:?}");
            s.link(bad).unwrap();
            let raw = String::from_utf8(s.live.out().clone()).unwrap();
            assert!(!raw.contains("\x1b]8;;"), "no OSC 8 for {bad:?}: {raw:?}");
            assert!(!raw.contains("\x1b]52;"), "no control injection for {bad:?}: {raw:?}");
        }

        // NO_COLOR, words/screen reader, unsupported terminal, and PLAIN all disable OSC 8.
        let no_color = Paint::new(Paint::PLAIN.theme(), crate::Depth::None, crate::Signs::Full).with_links(true);
        let unsupported = Paint::basic(true);
        for (paint, motion) in [
            (no_color, Motion::Full),
            (Paint::basic(true).with_links(true), Motion::Words),
            (unsupported, Motion::Full),
            (Paint::PLAIN, Motion::Full),
        ] {
            let mut s = Screen::new(Script::new().sized(80, 24), Vec::new(), paint, Editor::default());
            s.set_motion(motion);
            assert!(!s.can_link(), "paint={paint:?} motion={motion:?}");
            s.link(url).unwrap();
            let raw = String::from_utf8(s.live.out().clone()).unwrap();
            assert!(raw.contains(url) && !raw.contains("\x1b]8;;"), "paint={paint:?} motion={motion:?} raw={raw:?}");
        }
    }

    #[test]
    fn poll_hotkey_is_scoped_and_never_steals_paste_typing_or_cancel() {
        // Lone 'u' or 'U' on empty input triggers hotkey without modifying the editor.
        for c in ['u', 'U'] {
            let mut s = screen(Script::new().now(key(c)));
            assert_eq!(s.poll_hotkey(wait(), true, 'u').unwrap(), (None, true));
            assert_eq!(s.editor().text(), "");
        }

        // Pasting "u" must not trigger hotkey.
        let mut s = screen(Script::new().now(Event::Paste("u".into())));
        assert_eq!(s.poll_hotkey(wait(), true, 'u').unwrap(), (None, false));
        assert_eq!(s.editor().text(), "u");

        // Ctrl+U must not trigger hotkey.
        let mut s = screen(Script::new().now(ctrl('u')));
        assert_eq!(s.poll_hotkey(wait(), true, 'u').unwrap(), (None, false));

        // Typing when editor already has text must not trigger hotkey.
        let mut s = screen(Script::new().now(key('h')).after(100, key('u')));
        assert_eq!(s.poll_hotkey(wait(), true, 'u').unwrap(), (None, false));
        assert_eq!(s.poll_hotkey(wait(), true, 'u').unwrap(), (None, false));
        assert_eq!(s.editor().text(), "hu");

        // Fast multi-char burst ("use") must not trigger hotkey.
        let mut s = screen(Script::new().now(key('u')).now(key('s')).now(key('e')));
        assert_eq!(s.poll_hotkey(wait(), true, 'u').unwrap(), (None, false));
        assert_eq!(s.editor().text(), "use");

        // 'u' followed immediately by Esc handles hotkey first and preserves Esc next.
        let mut s = screen(Script::new().now(key('u')).now(press(KeyCode::Esc)));
        assert_eq!(s.poll_hotkey(wait(), true, 'u').unwrap(), (None, true));
        assert_eq!(s.poll_hotkey(wait(), true, 'u').unwrap(), (Some(Action::Escape), false));

        // Normal poll outside the wait never intercepts 'u' or 'U'.
        let mut s = screen(Script::new().now(key('u')).after(100, key('U')));
        assert_eq!(s.poll(wait(), true).unwrap(), None);
        assert_eq!(s.poll(wait(), true).unwrap(), None);
        assert_eq!(s.editor().text(), "uU");
    }

    #[test]
    fn screen_picture_emits_decodable_iterm_and_kitty_keeps_live_rows_and_never_duplicates_on_resize() {
        use base64::engine::general_purpose::STANDARD;
        use base64::Engine as _;

        // Deterministic 16x8 RGB image with recognizable corner pixels.
        let mut rgb = vec![0u8; 16 * 8 * 3];
        for y in 0..8usize {
            for x in 0..16usize {
                let i = (y * 16 + x) * 3;
                rgb[i] = (x * 16) as u8;
                rgb[i + 1] = (y * 32) as u8;
                rgb[i + 2] = 0x5A;
            }
        }
        rgb[0..3].copy_from_slice(&[0x12, 0x34, 0x56]);
        let pic = Picture::from_rgb(16, 8, &rgb).unwrap();

        for protocol in [ImageProtocol::Iterm, ImageProtocol::Kitty] {
            let script = Script::new()
                .sized(80, 24)
                .after(5, Event::Resize(60, 20))
                .after(5, key('k'));
            let mut s = Screen::new(script, Vec::new(), Paint::basic(true), Editor::default());
            s.set_motion(Motion::Full);
            s.invite("Write to Eva");
            s.zone().status = status();

            // Fill 80x24 scrollback, leave an open line before the image, then stream text after.
            for n in 0..26 {
                s.print(&format!("Earlier row {n}\n")).unwrap();
            }
            s.print("Streaming before").unwrap();
            assert!(s.picture(protocol, &pic).unwrap());
            s.print("Streaming after\n").unwrap();

            let mut term = crate::testing::Term::new(80, 24);
            term.feed(s.live.out());
            let before_resize = s.live.out().len();
            let raw_before = String::from_utf8(s.live.out().clone()).unwrap();

            // Never uses alternate screen or clears the window.
            for never in ["\x1b[?1049h", "\x1b[2J", "\x1b[3J", "\x1b[H", "\x1b[r"] {
                assert!(!raw_before.contains(never), "{protocol:?} emitted {never:?}");
            }

            // Capture and decode PNG back from the emitted control sequence.
            let decoded_png = match protocol {
                ImageProtocol::Iterm => {
                    let osc: Vec<&String> = term.told().iter().filter(|t| t.starts_with("1337;File=")).collect();
                    assert_eq!(osc.len(), 1, "one OSC 1337 sequence");
                    let (header, b64) = osc[0].split_once(':').unwrap();
                    assert!(header.contains("inline=1"));
                    assert!(header.contains("preserveAspectRatio=1"));
                    assert!(header.contains("width=76"));
                    assert!(header.contains("height=19"));
                    assert!(!header.contains("name="), "must not emit filename: {header}");
                    STANDARD.decode(b64).unwrap()
                }
                ImageProtocol::Kitty => {
                    let chunks: Vec<&String> = term.told().iter().filter(|t| t.starts_with('G')).collect();
                    assert!(!chunks.is_empty());
                    let mut b64 = String::new();
                    for (i, chunk) in chunks.iter().enumerate() {
                        let (params, payload) = chunk[1..].split_once(';').unwrap();
                        assert!(payload.len() <= 4096);
                        assert!(params.contains("q=2"));
                        if i == 0 {
                            assert!(params.contains("a=T"));
                            assert!(params.contains("f=100"));
                            assert!(params.contains("C=1"));
                            assert!(params.contains("c=76"));
                            assert!(params.contains("r=19"));
                        }
                        b64.push_str(payload);
                    }
                    STANDARD.decode(b64).unwrap()
                }
            };
            let mut reader = png::Decoder::new(std::io::Cursor::new(decoded_png)).read_info().unwrap();
            let mut buf = vec![0u8; reader.output_buffer_size().unwrap()];
            let info = reader.next_frame(&mut buf).unwrap();
            assert_eq!((info.width, info.height), (16, 8));
            assert_eq!(&buf[..3], &[0x12, 0x34, 0x56]);

            // Streaming text, editor, and status all stay ordered with cursor on input.
            let all = term.all();
            let before_idx = all.iter().position(|r| r == "Streaming before").unwrap();
            let after_idx = all.iter().position(|r| r == "Streaming after").unwrap();
            assert_eq!(after_idx - before_idx, 20, "19 reserved image rows between before and after: {all:#?}");
            let status_text = crate::fit(&status(), 80).plain();
            assert_eq!(term.screen()[term.screen().len() - 2..], ["› Write to Eva", status_text.as_str()]);
            assert_eq!(term.cursor(), (term.screen().len() - 2, 2));
            assert!(term.visible());

            // Resize 80x24 -> 60x20 and type 'k': no duplicate image sequence is written.
            s.poll(wait(), false).unwrap();
            let after_resize = String::from_utf8(s.live.out()[before_resize..].to_vec()).unwrap();
            assert!(!after_resize.contains("\x1b]1337;"), "no duplicate iTerm image on resize");
            assert!(!after_resize.contains("\x1b_G"), "no duplicate Kitty image on resize");
            term.resize_to(60, 20);
            term.feed(&s.live.out()[before_resize..]);
            assert_eq!(term.screen()[term.screen().len() - 2], "› k");
            assert_eq!(term.cursor(), (term.screen().len() - 2, 3));
        }
    }

    #[test]
    fn screen_picture_falls_back_on_small_terminal_plain_words_and_no_color() {
        let pic = Picture::from_rgb(16, 8, &vec![0u8; 16 * 8 * 3]).unwrap();
        let no_color = Paint::new(Paint::PLAIN.theme(), crate::Depth::None, crate::Signs::Full);

        // Capability gates: PLAIN, NO_COLOR, Motion::Words, and live.plain.
        for (paint, motion, live_plain) in [
            (Paint::PLAIN, Motion::Full, false),
            (no_color, Motion::Full, false),
            (Paint::basic(true), Motion::Words, false),
            (Paint::basic(true), Motion::Full, true),
        ] {
            let mut s = Screen::new(Script::new().sized(80, 24), Vec::new(), paint, Editor::default());
            s.set_motion(motion);
            s.terminal(false, live_plain);
            assert!(!s.picture(ImageProtocol::Iterm, &pic).unwrap());
            assert!(!s.picture(ImageProtocol::Kitty, &pic).unwrap());
            assert!(s.live.out().is_empty(), "fallback must write nothing");
        }

        // Small terminals: too narrow or too short once prompt + status are accounted for.
        for (w, h) in [(12, 24), (80, 6), (20, 5)] {
            let mut s = Screen::new(Script::new().sized(w, h), Vec::new(), Paint::basic(true), Editor::default());
            s.set_motion(Motion::Full);
            s.zone().status = status();
            assert!(!s.picture(ImageProtocol::Iterm, &pic).unwrap(), "expected fallback at {w}x{h}");
            assert!(!s.picture(ImageProtocol::Kitty, &pic).unwrap(), "expected fallback at {w}x{h}");
            assert!(s.live.out().is_empty(), "fallback must write nothing at {w}x{h}");
        }
    }
}
