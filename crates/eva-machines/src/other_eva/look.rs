//! Looking at the sessions of another computer: what one Eva asks and what the other one answers.
//! Both sides check the sizes, so that a wrong answer is refused whole.
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{block, id_ok, plain, tidy, tidy_block, time_ok, MAX_NAME, MAX_WORD};

/// The word in `Overview::can` of an Eva that answers these questions.
pub const CAN: &str = "look";
pub const MAX_FOUND: usize = 50;
pub const MAX_TURNS: usize = 40;
/// Longest text of one turn, in characters.
pub const MAX_TURN: usize = 4_000;
/// Longest text of one terminal, in characters.
pub const MAX_SCREEN: usize = 20_000;

/// A question that changes nothing on the other computer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Look {
    /// The sessions of all agent programs there, newest first.
    SessionsFind {
        harness: Option<String>,
        words: Option<String>,
        /// The last part of a folder.
        project: Option<String>,
        /// The `next` of the page before.
        before: Option<String>,
        limit: usize,
    },
    /// The newest turns of one session, or those before the turn with this number.
    SessionHistory { id: String, before: Option<u64>, limit: usize },
    /// What one terminal shows now.
    ScreenText { id: String },
}

/// The answers, one for each question.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Found {
    Sessions(Sessions),
    History(History),
    Screen(Screen),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sessions {
    pub sessions: Vec<FoundSession>,
    /// Where the next page starts. `null` when there is none.
    pub next: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FoundSession {
    pub id: String,
    /// Its program: "OMP", "Claude Code".
    pub harness: String,
    pub title: String,
    /// The last part of its folder.
    pub project: String,
    pub updated: Option<String>,
    /// A program still has it open.
    pub running: bool,
    pub can_continue: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct History {
    /// In the order they were said.
    pub turns: Vec<FoundTurn>,
    /// There are earlier ones.
    pub more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FoundTurn {
    /// Its place in the session, from 0.
    pub number: u64,
    pub who: Who,
    pub text: String,
    pub at: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Who {
    User,
    Assistant,
    System,
    Tool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Screen {
    pub text: String,
}

/// Why there is no answer. The words for a person are written on the computer that asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum No {
    /// The session or the terminal is no longer there.
    Gone,
    /// The owner switched the terminal off there, so no text of one is shown.
    TerminalOff,
    Failed,
}

impl Look {
    pub const VERBS: [&str; 3] = ["sessions_find", "session_history", "screen_text"];

    /// Whether every field has a size and form that the other side accepts.
    pub fn ok(&self) -> bool {
        let line = |text: &Option<String>, most| text.as_deref().is_none_or(|t| !t.trim().is_empty() && plain(t, most));
        match self {
            Self::SessionsFind { harness, words, project, before, limit } => {
                line(harness, MAX_WORD)
                    && line(words, 200)
                    && line(project, MAX_NAME)
                    && before.as_deref().is_none_or(id_ok)
                    && (1..=MAX_FOUND).contains(limit)
            }
            Self::SessionHistory { id, limit, .. } => id_ok(id) && (1..=MAX_TURNS).contains(limit),
            Self::ScreenText { id } => id_ok(id),
        }
    }

    /// Read the answer to this question. `None` when it is not one.
    pub fn read(&self, answer: Value) -> Option<Found> {
        let found = match self {
            Self::SessionsFind { .. } => Found::Sessions(serde_json::from_value(answer).ok()?),
            Self::SessionHistory { .. } => Found::History(serde_json::from_value(answer).ok()?),
            Self::ScreenText { .. } => Found::Screen(serde_json::from_value(answer).ok()?),
        };
        found.ok().then_some(found)
    }
}

impl Found {
    fn ok(&self) -> bool {
        let time = |t: &Option<String>| t.as_deref().is_none_or(time_ok);
        match self {
            Self::Sessions(page) => {
                page.sessions.len() <= MAX_FOUND
                    && page.next.as_deref().is_none_or(id_ok)
                    && page.sessions.iter().all(|s| {
                        id_ok(&s.id)
                            && plain(&s.harness, MAX_WORD)
                            && plain(&s.title, MAX_NAME)
                            && plain(&s.project, MAX_NAME)
                            && time(&s.updated)
                    })
            }
            Self::History(part) => {
                part.turns.len() <= MAX_TURNS && part.turns.iter().all(|t| block(&t.text, MAX_TURN) && time(&t.at))
            }
            Self::Screen(screen) => block(&screen.text, MAX_SCREEN),
        }
    }

    /// Make this Eva's own answer fit the limits that the other side checks.
    pub fn fit(mut self) -> Self {
        let keep_time = |t: &mut Option<String>| *t = t.take().filter(|t| time_ok(t));
        match &mut self {
            Self::Sessions(page) => {
                page.sessions.retain(|s| id_ok(&s.id));
                page.sessions.truncate(MAX_FOUND);
                page.next = page.next.take().filter(|id| id_ok(id));
                for s in &mut page.sessions {
                    s.harness = tidy(&s.harness, MAX_WORD);
                    s.title = tidy(&s.title, MAX_NAME);
                    s.project = tidy(&s.project, MAX_NAME);
                    keep_time(&mut s.updated);
                }
            }
            Self::History(part) => {
                // The newest ones stay, as asked for.
                let over = part.turns.len().saturating_sub(MAX_TURNS);
                part.more |= over > 0;
                part.turns.drain(..over);
                for t in &mut part.turns {
                    t.text = tidy_block(&t.text, MAX_TURN);
                    keep_time(&mut t.at);
                }
            }
            Self::Screen(screen) => screen.text = tidy_block(&screen.text, MAX_SCREEN),
        }
        self
    }
}

#[cfg(test)]
mod tests;
