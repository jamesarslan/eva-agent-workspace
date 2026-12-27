//! What Eva tells the terminal about herself: a title, whether she works or waits, and a sign
//! when a long piece of work ends. The person sees it in tabs and lists, not in the chat.

use crate::clean;
use crate::signs::Signs;
use std::time::{Duration, Instant};

/// A turn that took longer than this ends with a sign.
const LONG: Duration = Duration::from_secs(20);
/// Put the old title away.
pub(crate) const KEEP_TITLE: &str = "\x1b[22;2t";
/// Eva is gone, so she has no state.
pub(crate) const NO_STATE: &str = "\x1b]7501;state=clear:app=eva\x1b\\";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Idle,
    Working,
    /// She waits for a yes or no.
    NeedsYes,
    /// She asked a question.
    Asks,
    Done,
    Failed,
}

/// How a terminal shows a short message outside of its window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Notice {
    None,
    Bell,
    /// OSC 9: iTerm2, Ghostty, WezTerm, Windows Terminal.
    Nine,
    /// OSC 99: kitty.
    NinetyNine,
}

pub struct Tell {
    state: bool,
    folder: Option<String>,
    /// The name of the conversation, when it has one. Falls back to `folder` when `None`.
    title: Option<String>,
    notice: Notice,
    now: Option<State>,
    since: Instant,
    /// The old title is put away.
    kept: bool,
    signs: Signs,
}

impl Tell {
    /// Says nothing.
    pub fn nothing() -> Self {
        Self { state: false, folder: None, title: None, notice: Notice::None, now: None, since: Instant::now(), kept: false, signs: Signs::Full }
    }

    /// `folder` is the name of the folder, for the title. `None` leaves the title alone.
    pub fn new(lookup: impl Fn(&str) -> Option<String>, folder: Option<&str>, notify: bool) -> Self {
        let term = lookup("TERM").unwrap_or_default();
        // The text console of Linux writes such words onto the screen.
        if term == "dumb" || term == "linux" || (term.is_empty() && !cfg!(windows)) {
            return Self::nothing();
        }
        let program = lookup("TERM_PROGRAM").unwrap_or_default().to_lowercase();
        let notice = match program.as_str() {
            _ if !notify => Notice::None,
            "iterm.app" | "ghostty" | "wezterm" => Notice::Nine,
            _ if lookup("WT_SESSION").is_some() => Notice::Nine,
            _ if term == "xterm-kitty" => Notice::NinetyNine,
            _ => Notice::Bell,
        };
        let folder = folder.map(|f| clean(f).replace('\n', " "));
        Self { state: true, folder, title: None, notice, now: None, since: Instant::now(), kept: false, signs: Signs::known(&lookup) }
    }

    fn mark(state: State) -> &'static str {
        match state {
            State::Working => "● ",
            State::NeedsYes | State::Asks => "? ",
            State::Idle | State::Done | State::Failed => "",
        }
    }

    fn title_escape(&mut self, mark: &str) -> String {
        let Some(folder) = &self.folder else { return String::new() };
        let mut out = String::new();
        if !self.kept {
            self.kept = true;
            crate::raw::told(true);
            out.push_str(KEEP_TITLE);
        }
        let shown = self.title.as_deref().filter(|t| !t.is_empty()).unwrap_or(folder.as_str());
        let name = if shown.is_empty() { String::new() } else { format!(" · {shown}") };
        out.push_str(&format!("\x1b]2;{}\x07", self.signs.write(&format!("{mark}Eva{name}"))));
        out
    }

    /// Name the conversation in the terminal's tab. `None` falls back to the folder.
    pub(crate) fn set_title(&mut self, title: Option<&str>) -> String {
        let cleaned = title
            .map(|t| clean(t).replace('\n', " "))
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        if !self.state || self.folder.is_none() || self.title == cleaned {
            return String::new();
        }
        self.title = cleaned;
        let mark = Self::mark(self.now.unwrap_or(State::Idle));
        self.title_escape(mark)
    }

    /// What to write when Eva does something else now. Nothing when she does the same.
    pub(crate) fn change(&mut self, state: State, now: Instant) -> String {
        if !self.state || self.now == Some(state) {
            return String::new();
        }
        let before = self.now.replace(state);
        let word = match state {
            State::Idle => "idle",
            State::Working => "working",
            State::NeedsYes => "blocked:kind=permission",
            State::Asks => "blocked:kind=question",
            State::Done => "done",
            State::Failed => "error",
        };
        let mark = Self::mark(state);
        crate::raw::told(false);
        let mut out = format!("\x1b]7501;state={word}:app=eva\x1b\\");
        out.push_str(&self.title_escape(mark));
        let waits = matches!(state, State::NeedsYes | State::Asks);
        if state == State::Working && !matches!(before, Some(State::NeedsYes | State::Asks)) {
            self.since = now;
        }
        let long = matches!(state, State::Done | State::Failed) && now.saturating_duration_since(self.since) > LONG;
        if waits || long {
            let words = match state {
                State::NeedsYes => "Eva needs a yes from you.",
                State::Asks => "Eva asks you something.",
                State::Failed => "Eva could not finish.",
                _ => "Eva is done.",
            };
            out.push_str(&match self.notice {
                Notice::None => String::new(),
                Notice::Bell => "\x07".into(),
                Notice::Nine => format!("\x1b]9;{words}\x07"),
                Notice::NinetyNine => format!("\x1b]99;;{words}\x1b\\"),
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tell(pairs: &'static [(&'static str, &'static str)], folder: Option<&str>) -> Tell {
        Tell::new(move |name| pairs.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string()), folder, true)
    }

    #[test]
    fn a_state_is_told_once_and_uses_the_chat_name_once_known() {
        let mut to = tell(&[("TERM", "xterm-256color"), ("TERM_PROGRAM", "ghostty")], Some("demo-\x1b]0;x\x07repo"));
        let start = Instant::now();
        assert_eq!(to.change(State::Working, start), "\x1b]7501;state=working:app=eva\x1b\\\x1b[22;2t\x1b]2;● Eva · demo-repo\x07");
        assert_eq!(to.change(State::Working, start), "");
        let ask = to.change(State::NeedsYes, start);
        assert_eq!(ask, "\x1b]7501;state=blocked:kind=permission:app=eva\x1b\\\x1b]2;? Eva · demo-repo\x07\x1b]9;Eva needs a yes from you.\x07");
        assert!(to.change(State::Working, start + Duration::from_secs(19)).ends_with("● Eva · demo-repo\x07"));
        assert!(to.change(State::Done, start + Duration::from_secs(21)).ends_with("\x1b]9;Eva is done.\x07"), "the time of the whole turn counts");
        to.change(State::Working, start);
        assert!(to.change(State::Done, start + Duration::from_secs(3)).ends_with("Eva · demo-repo\x07"), "a short turn ends quietly");

        // Once the chat has a name, it replaces the folder in every state.
        assert_eq!(to.set_title(Some("Repair the shop tests\x1b]0;bad\x07")), "\x1b]2;Eva · Repair the shop tests\x07");
        assert_eq!(to.set_title(Some("Repair the shop tests")), "");
        assert!(to.change(State::Working, start).ends_with("\x1b]2;● Eva · Repair the shop tests\x07"));
        assert!(to.change(State::Asks, start).contains("\x1b]2;? Eva · Repair the shop tests\x07"));
        assert_eq!(to.set_title(None), "\x1b]2;? Eva · demo-repo\x07");
    }

    #[test]
    fn each_terminal_hears_what_it_understands() {
        let end = |pairs, folder| {
            let mut to = tell(pairs, folder);
            to.change(State::Asks, Instant::now())
        };
        assert_eq!(end(&[("TERM", "xterm-kitty")], None), "\x1b]7501;state=blocked:kind=question:app=eva\x1b\\\x1b]99;;Eva asks you something.\x1b\\");
        assert!(end(&[("TERM", "screen-256color"), ("TERM_PROGRAM", "tmux")], None).ends_with("\x1b\\\x07"));
        for silent in ["dumb", "linux"] {
            let mut to = Tell::new(|name| (name == "TERM").then(|| silent.to_string()), Some("demo-repo"), true);
            assert_eq!(to.change(State::Working, Instant::now()), "", "{silent}");
        }
        assert_eq!(Tell::nothing().change(State::Failed, Instant::now()), "");
    }
}
