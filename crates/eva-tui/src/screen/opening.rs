//! The picture that is drawn above the input while the program starts.

use super::Screen;
use crate::art::{STEP, STEPS};
use crate::keys::Keys;
use crate::line::Line;
use crate::motion::Motion;
use std::io::{self, Write};
use std::time::{Duration, Instant};

pub(super) struct Opening {
    /// The rows after a step, for a window of these columns and rows.
    rows: Box<dyn Fn(usize, usize, usize) -> Vec<Line>>,
    /// `None`: it does not move, and stays until text is printed.
    since: Option<Instant>,
}

impl Opening {
    fn step(since: Instant, now: Instant) -> usize {
        let steps = now.saturating_duration_since(since).as_millis() / STEP.as_millis();
        usize::try_from(steps).map_or(STEPS, |step| step.min(STEPS))
    }
}

impl<K: Keys, W: Write> Screen<K, W> {
    /// Show the start. `rows` are its rows after a step of [`crate::ART_STEPS`], for a window of
    /// so many columns and rows. It is drawn step by step while everything else goes on, and stays
    /// as printed text. A key, or text that is printed, ends the drawing at once.
    pub fn open(&mut self, rows: impl Fn(usize, usize, usize) -> Vec<Line> + 'static) -> io::Result<()> {
        self.opening = Some(Opening { rows: Box::new(rows), since: Some(self.keys.now()) });
        if self.motion != Motion::Full {
            self.opened();
        }
        self.due = true;
        self.draw()
    }

    /// Show these rows above the input until text is printed or [`Screen::close_head`] is called.
    /// Until then the same call brings other rows, and typing changes nothing about them.
    pub fn head(&mut self, rows: impl Fn(usize, usize) -> Vec<Line> + 'static) {
        self.opening = Some(Opening { rows: Box::new(move |_, columns, height| rows(columns, height)), since: None });
        self.due = true;
    }

    /// The rows of the head are printed text from now on.
    pub fn close_head(&mut self) -> io::Result<()> {
        self.opened();
        self.draw()
    }

    /// Take the live head away without printing it.
    pub fn drop_head(&mut self) {
        if self.opening.take().is_some() {
            self.due = true;
        }
    }

    /// A key ends what moves.
    pub(super) fn hurry(&mut self) {
        if self.opening.as_ref().is_some_and(|opening| opening.since.is_some()) {
            self.opened();
        }
    }

    /// The picture is complete, and is printed text from now on.
    pub(super) fn opened(&mut self) {
        let Some(opening) = self.opening.take() else { return };
        let (columns, height) = self.size;
        let rows = (opening.rows)(STEPS, columns, height);
        let rows: Vec<String> = rows.iter().map(|row| row.paint(self.paint)).collect();
        let start = if self.live.at_line_start() { "" } else { "\n" };
        self.live.hold(&format!("{start}{}\n\n", rows.join("\n")));
        self.due = true;
    }

    /// The rows to draw now, and the time until they change.
    pub(super) fn opening_rows(&mut self, now: Instant, columns: usize, height: usize) -> (Vec<Line>, Option<Duration>) {
        let Some(opening) = &self.opening else { return (Vec::new(), None) };
        let step = opening.since.map_or(0, |since| Opening::step(since, now));
        if step >= STEPS {
            self.opened();
            return (Vec::new(), None);
        }
        let next = opening.since.map(|since| (since + STEP * (step as u32 + 1)).saturating_duration_since(now));
        let mut rows = (opening.rows)(step, columns, height);
        rows.push(Line::new());
        (rows, next)
    }
}

#[cfg(test)]
mod tests {
    use crate::art::{picture, start_rows};
    use crate::testing::{key, show, Script};
    use crate::{Editor, Motion, Paint, Screen, Signs};
    use std::time::Duration;

    fn start(keys: Script, motion: Motion) -> Screen<Script, Vec<u8>> {
        let mut screen = Screen::new(keys, Vec::new(), Paint::PLAIN, Editor::default());
        screen.set_motion(motion);
        screen
            .open(|step, columns, height| start_rows(picture(columns, height, Signs::Full, true), step, "0.26", "~/demo-repo", &[], columns))
            .unwrap();
        screen
    }

    fn seen(screen: &Screen<Script, Vec<u8>>) -> Vec<String> {
        show(screen.live.out().as_ref(), 80)
    }

    #[test]
    fn the_picture_draws_itself_and_then_nothing_is_written() {
        let keys = || Script::new().sized(80, 24);
        let mut screen = start(keys().after(60_000, key('x')), Motion::Full);
        let first = seen(&screen);
        assert!(first.len() == 8 && first[7] == "›" && !first.join("").contains('█'), "{first:#?}");
        screen.poll(Duration::from_millis(300), false).unwrap();
        let half = seen(&screen).join("\n");
        assert!(half.contains("▟██") && !half.contains("▗██\n"), "{half}");
        screen.poll(Duration::from_millis(700), false).unwrap();
        let whole = seen(&screen);
        assert_eq!(whole.len(), 8);
        assert!(whole[4].contains("▝██▄▖    ██") && whole[1].ends_with("Eva 0.26"), "{whole:#?}");
        let before = screen.written();
        screen.poll(Duration::from_secs(30), false).unwrap();
        assert_eq!(screen.written(), before);
        // Without motion it stands there at once.
        assert_eq!(seen(&start(keys(), Motion::Still)), whole);
    }

    #[test]
    fn a_head_stays_while_the_person_writes_and_can_change_until_text_is_printed() {
        let mut screen = Screen::new(Script::new().sized(80, 24).after(10, key('h')).after(10, key('i')), Vec::new(), Paint::PLAIN, Editor::default());
        screen.head(|_, _| vec!["Eva".into(), "Looking around …".into()]);
        screen.poll(Duration::from_millis(15), false).unwrap();
        assert_eq!(seen(&screen), ["Eva", "Looking around …", "", "› h"]);
        screen.head(|_, _| vec!["Eva".into(), "branch main".into()]);
        screen.poll(Duration::from_millis(15), false).unwrap();
        assert_eq!(seen(&screen), ["Eva", "branch main", "", "› hi"]);
        screen.print("Hello\n").unwrap();
        assert_eq!(seen(&screen), ["Eva", "branch main", "", "Hello", "› hi"]);
    }

    #[test]
    fn a_key_or_printed_text_ends_the_drawing_and_loses_nothing() {
        let mut screen = start(Script::new().sized(80, 24).after(100, key('h')), Motion::Full);
        screen.poll(Duration::from_secs(1), false).unwrap();
        let rows = seen(&screen);
        assert!(rows.len() == 8 && rows[7] == "› h" && rows[4].contains("▝██▄▖    ██"), "{rows:#?}");
        let mut screen = start(Script::new().sized(80, 24), Motion::Full);
        screen.print("Hello\n").unwrap();
        let rows = seen(&screen);
        assert!(rows.len() == 9 && rows[7] == "Hello" && rows[4].contains("▝██▄▖    ██"), "{rows:#?}");
    }
}
