//! What this terminal can do. It is asked once, before the first key is read.

use std::time::Duration;

/// Every terminal answers the last of these, so nobody waits for an answer that never comes.
#[cfg(unix)]
const QUESTIONS: &[u8] = b"\x1b]11;?\x07\x1b[?u\x1b[?2026$p\x1b[c";

/// What the terminal said about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Known {
    /// Whether its background is dark.
    pub dark: Option<bool>,
    /// It can tell every key from every other one.
    pub keys: bool,
    /// It shows everything between two marks in one go.
    pub together: bool,
    /// How long the first answer took.
    pub took: Option<Duration>,
    /// It answered everything there was to answer.
    pub(crate) done: bool,
}

/// Slower than this, a connection is too slow for motion.
const SLOW: Duration = Duration::from_millis(150);

impl Known {
    /// Whether its answer took so long that nothing should move.
    pub fn slow(&self) -> bool {
        self.took.is_some_and(|took| took > SLOW)
    }
}

/// Write the questions. A terminal that is not asked is known at once.
#[cfg(unix)]
pub(crate) fn send_questions() -> Option<Known> {
    use std::io::{IsTerminal, Write};
    let set = |name: &str| std::env::var_os(name).is_some();
    let nothing = || Some(Known { done: true, ..Known::default() });
    let mut out = std::io::stdout();
    if !crate::fancy_terminal() || set("CI") || !std::io::stdin().is_terminal() || !out.is_terminal() {
        return nothing();
    }
    if out.write_all(QUESTIONS).and_then(|()| out.flush()).is_err() { nothing() } else { None }
}

#[cfg(not(unix))]
static ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The console of Windows is not asked: what it can do is known.
#[cfg(not(unix))]
pub fn ask_and_go_on() -> bool {
    ASKED.store(true, std::sync::atomic::Ordering::SeqCst);
    false
}

/// What the terminal said, once.
#[cfg(not(unix))]
pub fn answered() -> Option<Known> {
    ASKED.swap(false, std::sync::atomic::Ordering::SeqCst).then(|| ask_terminal(Duration::ZERO))
}

#[cfg(not(unix))]
pub fn ask_terminal(_: Duration) -> Known {
    Known { together: std::env::var_os("WT_SESSION").is_some(), done: true, ..Known::default() }
}

/// Keep what one whole answer says.
#[cfg(unix)]
pub(crate) fn learn(known: &mut Known, answer: &[u8]) {
    let words = String::from_utf8_lossy(answer.get(2..).unwrap_or_default());
    if let Some(colour) = words.strip_prefix("11;") {
        known.dark = dark(colour.trim_end_matches(['\x07', '\x1b', '\\']));
    } else if words.ends_with('u') {
        known.keys = true;
    } else if let Some(state) = words.strip_prefix("?2026;") {
        known.together = ["1$y", "2$y", "3$y"].contains(&state);
    } else if words.ends_with('c') {
        known.done = true;
    }
}

/// `rgb:1e1e/1e1e/1e1e` is dark.
#[cfg(any(unix, test))]
fn dark(colour: &str) -> Option<bool> {
    let parts: Vec<f64> = colour
        .strip_prefix("rgb:")
        .or_else(|| colour.strip_prefix("rgba:"))?
        .split('/')
        .take(3)
        .filter_map(|p| Some(f64::from(u32::from_str_radix(p, 16).ok()?) / f64::from(16u32.pow(p.len() as u32) - 1)))
        .collect();
    let [r, g, b] = parts[..] else { return None };
    Some(0.2126 * r + 0.7152 * g + 0.0722 * b < 0.5)
}

/// The same from the words of the environment, for a terminal that does not answer.
pub fn dark_by_environment(lookup: impl Fn(&str) -> Option<String>) -> Option<bool> {
    match lookup("COLORFGBG")?.rsplit(';').next()?.parse::<u8>().ok()? {
        0..=6 | 8 => Some(true),
        7 | 15 => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_background_is_dark_or_light() {
        assert_eq!(dark("rgb:28/2c/34"), Some(true));
        assert_eq!(dark("rgba:fdfd/f6f6/e3e3/ffff"), Some(false));
        assert_eq!(dark("nothing"), None);
        assert_eq!(dark("rgb:12/34"), None);
        let by = |v: &'static str| dark_by_environment(move |_| Some(v.to_string()));
        assert_eq!((by("15;0"), by("0;default;15"), by("0;9"), by("x")), (Some(true), Some(false), None, None));
        assert_eq!(dark_by_environment(|_| None), None);
    }
}
