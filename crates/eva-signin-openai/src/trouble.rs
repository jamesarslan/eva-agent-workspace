//! What can go wrong, in one plain sentence each. None of them holds a token or an address with one.

use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// Nobody is signed in, or the sign-in ended.
    SignIn,
    /// Signed in, but without the permission to use the plan.
    PlanOff,
    /// The person said no in the browser.
    Declined,
    /// The person stopped the sign-in here.
    Stopped,
    TooLate,
    /// Another account came back than the one that was chosen.
    AnotherAccount,
    UnknownAccount,
    /// The answer in the browser or from OpenAI does not prove who signed in.
    NotProven(&'static str),
    /// OpenAI does not know Eva's registration.
    Registration,
    /// OpenAI cannot be reached or does not work now. Nothing of the sign-in was lost.
    Away,
    /// OpenAI refused with this status.
    Refused(u16),
    /// The computer: a file, a port, a lock.
    Computer(String),
    NoRandom,
}

impl Trouble {
    /// Whether the same request can work a little later without a person.
    pub fn passes(&self) -> bool {
        matches!(self, Trouble::Away) || matches!(self, Trouble::Refused(status) if *status == 429 || *status >= 500)
    }
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Trouble::SignIn => "Eva's own ChatGPT sign-in has ended. Sign in to ChatGPT again, or choose another model.",
            Trouble::PlanOff => "This ChatGPT account is signed in, but Eva may not use its plan. Turn it on by signing in again, or choose another model.",
            Trouble::Declined => "You did not allow it in the browser, so Eva is not signed in to ChatGPT.",
            Trouble::Stopped => "The ChatGPT sign-in was stopped. Nothing was changed.",
            Trouble::TooLate => "Nobody finished the ChatGPT sign-in in the browser in time. Nothing was changed. Begin again when you are ready.",
            Trouble::AnotherAccount => "Another ChatGPT account signed in than the one you chose. Nothing was changed. Choose the same account in the browser, or add the other one as a new account.",
            Trouble::UnknownAccount => "Eva does not know this ChatGPT account. Sign in to it first.",
            Trouble::NotProven(what) => return write!(f, "The ChatGPT sign-in did not work: {what}. Nothing was changed. Begin again."),
            Trouble::Registration => "OpenAI does not accept Eva's registration for this ChatGPT account. Remove the account in Eva, then sign in to it as a new one.",
            Trouble::Away => "OpenAI's sign-in service does not answer now. Your sign-in is still there. Try again in a moment.",
            Trouble::Refused(status) => return write!(f, "OpenAI refused the request about the sign-in (HTTP {status}). Try again later."),
            Trouble::Computer(why) => return f.write_str(why),
            Trouble::NoRandom => "This computer gave Eva no random numbers. Try again.",
        })
    }
}

impl std::error::Error for Trouble {}
