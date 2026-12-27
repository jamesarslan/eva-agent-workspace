//! Whether something on the screen may move, decided once for everything.

use std::sync::Mutex;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Motion {
    #[default]
    Full,
    /// The dot stands, seconds count in steps of ten, and nothing is drawn for its looks.
    Still,
    /// Nothing is ever drawn again: each state is one printed row.
    Words,
}

/// What the settings say about it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wish {
    pub motion: Option<bool>,
    pub reader: bool,
}

/// The first reason that fits decides. The words are for `/doctor`.
pub fn decide(wish: Wish, lookup: impl Fn(&str) -> Option<String>, terminal: bool, slow: bool) -> (Motion, &'static str) {
    let set = |name: &str| lookup(name).is_some_and(|v| !v.is_empty() && v != "0");
    let wish_motion = match lookup("EVA_MOTION").as_deref() {
        Some("off") => Some(false),
        Some("on") => Some(true),
        _ => wish.motion,
    };
    let dumb = !cfg!(windows) && lookup("TERM").is_none_or(|t| t.is_empty() || t == "dumb");
    if !terminal || dumb {
        (Motion::Words, "This terminal cannot redraw a row.")
    } else if wish.reader || set("EVA_SCREEN_READER") {
        (Motion::Words, "For a screen reader.")
    } else if wish_motion == Some(false) {
        (Motion::Still, "You switched motion off.")
    } else if crate::paint::no_colour(&lookup) {
        (Motion::Still, "NO_COLOR is set.")
    } else if set("CI") {
        (Motion::Still, "CI is set.")
    } else if slow && set("SSH_CONNECTION") && wish_motion != Some(true) {
        (Motion::Still, SLOW)
    } else {
        (Motion::Full, "")
    }
}

const SLOW: &str = "The connection is slow.";

/// How long each place of the dot stays. A program such as tmux draws its whole row again for it,
/// and sends that on to every terminal that looks.
pub(crate) const BEAT: Duration = Duration::from_millis(125);
const CALM_BEAT: Duration = Duration::from_millis(500);

struct Now {
    motion: Motion,
    why: &'static str,
    /// The person wants motion, however slow the connection is.
    always: bool,
    beat: Duration,
}

static NOW: Mutex<Now> = Mutex::new(Now { motion: Motion::Full, why: "", always: false, beat: BEAT });

fn now() -> std::sync::MutexGuard<'static, Now> {
    NOW.lock().unwrap_or_else(|e| e.into_inner())
}

/// What was decided at the start.
pub fn motion() -> Motion {
    now().motion
}

/// Why nothing moves. Empty when it does.
pub fn why_still() -> &'static str {
    now().why
}

pub fn set_motion((motion, why): (Motion, &'static str), always: bool) {
    let inside = ["TMUX", "STY"].iter().any(|name| std::env::var_os(name).is_some());
    *now() = Now { motion, why, always, beat: if inside { CALM_BEAT } else { BEAT } };
}

pub(crate) fn beat() -> Duration {
    now().beat
}

/// Three frames in a row took too long to write. Says whether that changed something.
pub(crate) fn too_slow() -> bool {
    let mut now = now();
    let change = now.motion == Motion::Full && !now.always;
    if change {
        (now.motion, now.why) = (Motion::Still, SLOW);
    }
    change
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_reason_to_stand_still_is_found() {
        let is = |wish: Wish, pairs: &[(&str, &str)], terminal: bool, slow: bool| {
            let pairs: Vec<(String, String)> =
                [("TERM", "xterm")].iter().chain(pairs).map(|(a, b)| (a.to_string(), b.to_string())).collect();
            decide(wish, |name| pairs.iter().rev().find(|(n, _)| n == name).map(|(_, v)| v.clone()), terminal, slow)
        };
        let none = Wish::default();
        let on = Wish { motion: Some(true), ..none };
        let off = Wish { motion: Some(false), ..none };
        assert_eq!(is(none, &[], true, false), (Motion::Full, ""));
        assert_eq!(is(none, &[], false, false).0, Motion::Words);
        assert_eq!(is(on, &[("EVA_SCREEN_READER", "1")], true, false), (Motion::Words, "For a screen reader."));
        assert_eq!(is(Wish { reader: true, ..on }, &[], true, false).0, Motion::Words);
        if cfg!(unix) {
            assert_eq!(is(none, &[("TERM", "dumb")], true, false).0, Motion::Words);
        }
        assert_eq!(is(off, &[], true, false), (Motion::Still, "You switched motion off."));
        assert_eq!(is(none, &[("EVA_MOTION", "off")], true, false).0, Motion::Still);
        assert_eq!(is(off, &[("EVA_MOTION", "on")], true, false).0, Motion::Full, "what is typed for one start wins");
        assert_eq!(is(on, &[("NO_COLOR", "1")], true, false), (Motion::Still, "NO_COLOR is set."));
        assert_eq!(is(none, &[("CI", "true")], true, false), (Motion::Still, "CI is set."));
        assert_eq!(is(none, &[("SSH_CONNECTION", "192.0.2.10")], true, true), (Motion::Still, SLOW));
        assert_eq!(is(none, &[("SSH_CONNECTION", "192.0.2.10")], true, false).0, Motion::Full);
        assert_eq!(is(none, &[], true, true).0, Motion::Full, "a slow terminal on this computer is only busy");
        assert_eq!(is(on, &[("SSH_CONNECTION", "192.0.2.10")], true, true).0, Motion::Full);
    }
}
