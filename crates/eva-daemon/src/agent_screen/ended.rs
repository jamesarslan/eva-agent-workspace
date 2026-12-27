//! Why a chat or a routine lost its screen, in the words that the person reads.
pub(crate) const TAKEN: &str = "You took over the screen.";
pub(crate) const STOPPED: &str = "You stopped the screen.";
pub(crate) const LEFT: &str = "The screen was closed on your side.";
pub(crate) const UNSEEN: &str = "Nobody saw the screen for three minutes.";
pub(crate) const IDLE: &str = "The screen was not used for 15 minutes and closed by itself. Its pages come back when it is opened again.";
pub(crate) const DIED: &str = "The browser on the screen stopped working.";
pub(crate) const SETTINGS: &str = "The settings of this agent changed, so its screen was closed.";
pub(crate) const SIGN_IN: &str = "The sign-in window needed this browser, so the screen was closed.";
pub(crate) const ROUTINE: &str = "A routine took the screen.";
pub(crate) const ROUTINE_DONE: &str = "The routine finished.";
pub(crate) const OTHER_CHAT: &str = "Another chat got the screen.";
pub(crate) const CLOSED: &str = "The screen was closed.";
/// Not an end: the browser stays open and the chat keeps the control until somebody looks again.
pub(crate) const AWAY: &str = "Nobody was looking at the screen, so the work there waited.";

/// Whether the browser itself is gone, and not only the control of it.
pub(crate) fn closed(why: &str) -> bool {
    [STOPPED, IDLE, DIED, SETTINGS, SIGN_IN, CLOSED].contains(&why)
}
