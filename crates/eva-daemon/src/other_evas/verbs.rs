//! A question or work for the Eva on another computer. The pages and the agents here have only this
//! way, so that the checks, the words and the activity log are the same for both.
use super::answer::{ONLY_BY_COMMAND, UNKNOWN, WHOLE};
use super::*;
use eva_machines::other_eva::look::{self, Found, Look};
use eva_machines::other_eva::work::{self, Done, Work, CAN_CHAT, CAN_WHOLE};

#[cfg(test)]
mod tests;

/// Backward-compatible refusal for a Windows host without an active Work channel.
pub(super) const NOT_ON_WINDOWS: &str = "not_on_windows";

/// Why something was not done: a response for a page, words for an agent.
#[derive(Debug)]
pub(crate) struct Refused {
    pub status: StatusCode,
    pub code: Value,
    pub text: String,
}

impl Refused {
    pub fn new(status: StatusCode, code: impl serde::Serialize, text: impl Into<String>) -> Self {
        Self { status, code: json!(code), text: text.into() }
    }

    fn problem(m: &MachineSummary, problem: Problem) -> Self {
        // Not a broken connection: that Eva is there and does not have this.
        let status = if problem == Problem::TooOld { StatusCode::NOT_IMPLEMENTED } else { StatusCode::BAD_GATEWAY };
        Self::new(status, problem, problem.text(&m.label))
    }

    fn not_on_windows(m: &MachineSummary) -> Self {
        Self::new(StatusCode::CONFLICT, NOT_ON_WINDOWS, words::not_on_windows(&m.label))
    }

    fn doubt(mut self) -> Self {
        self.text += DOUBT;
        self
    }
}

fn windows_work(saved: &Machines, m: &MachineSummary, word: &str) -> bool {
    [work::CAN, work::CAN_RUN].contains(&word) && saved.windows(&m.target)
}

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        (self.status, Json(json!({"error": self.text, "code": self.code}))).into_response()
    }
}

impl std::convert::From<Refused> for Response {
    fn from(refused: Refused) -> Self {
        refused.into_response()
    }
}

impl Computers {
    /// Ask the other Eva something that changes nothing there.
    pub(crate) async fn look(&self, m: &MachineSummary, ask: &Look) -> Result<Found, Refused> {
        if matches!(ask, Look::ScreenText { .. }) && !self.terminal_on() {
            let no = look::No::TerminalOff;
            return Err(Refused::new(StatusCode::CONFLICT, no, words::look_refusal(no, HERE)));
        }
        self.ready(m, ask.ok(), look::CAN).await?;
        let answer = self.send(m, json!(ask)).await?;
        let words = |no| words::look_refusal(no, &m.label);
        ask.read(read(m, answer, false, words)?).ok_or_else(|| Refused::problem(m, Problem::Unreadable))
    }

    /// Ask the other Eva to do something. What can change something there is written down here too.
    pub(crate) async fn work(&self, m: &MachineSummary, ask: &Work, actor: &str) -> Result<Done, Refused> {
        self.ready(m, ask.ok(), ask.word()).await?;
        if matches!(ask, Work::ChatSay { model: Some(_), .. } | Work::SessionStart { model: Some(_), .. } | Work::ChatPlaces { model: Some(_), .. }) {
            self.ready(m, true, work::CAN_MODELS).await?;
        }
        let mut body = json!(ask);
        // An Eva with chats always answers in the form of today.
        let whole = self.named(m, CAN_WHOLE) || ask.is_chat();
        if whole && !ask.is_chat() {
            body[WHOLE] = json!(true);
        }
        let answer = if ask.changes() {
            self.send_change(m, body, actor, "other_eva_work", log_words(ask)).await?
        } else {
            self.send(m, body).await?
        };
        let words = |no| work_words::refusal(no, &m.label);
        let windows = windows_work(&machines(&self.db.data_dir()), m, ask.word());
        let done = ask.read(read(m, answer, windows, words)?).map(|done| if whole { done } else { done.from_before() });
        done.ok_or_else(|| {
            let unreadable = Refused::problem(m, Problem::Unreadable);
            if ask.changes() { unreadable.doubt() } else { unreadable }
        })
    }

    /// Nothing is sent to a computer that the owner did not add, or to an Eva that does not know
    /// the request.
    pub(super) async fn ready(&self, m: &MachineSummary, readable: bool, word: &str) -> Result<(), Refused> {
        if !readable {
            return Err(Refused::new(StatusCode::BAD_REQUEST, "bad_request", BAD));
        }
        let saved = machines(&self.db.data_dir());
        if saved.eva_seen(&m.target).is_none() {
            return Err(Refused::new(StatusCode::CONFLICT, "not_added", words::not_added(&m.label)));
        }
        if self.named(m, word) {
            return Ok(());
        }
        // It may have been updated since. An answer from a few minutes ago is enough to say no.
        let seen = self.ask(m, self.seen(&m.target).problem.is_none()).await;
        match seen.problem {
            Some(problem) => Err(Refused::problem(m, problem)),
            None if self.named(m, word) => Ok(()),
            None if windows_work(&machines(&self.db.data_dir()), m, word) => Err(Refused::not_on_windows(m)),
            None => Err(Refused::problem(m, Problem::TooOld)),
        }
    }

    /// Whether the Eva there named this word when it last answered.
    pub(super) fn named(&self, m: &MachineSummary, word: &str) -> bool {
        let (seen, saved) = (self.seen(&m.target), machines(&self.db.data_dir()));
        let said = |word: &str| match &seen.overview {
            Some(overview) => overview.can(word),
            // After a restart of this Eva only the saved words are there.
            None => seen.asked.is_none() && saved.eva_told(&m.target).is_some_and(|told| told.can.iter().any(|w| w == word)),
        };
        // Until 0.26.0 an Eva on Windows named work that it always refuses.
        let refuses = || saved.windows(&m.target) && !said(CAN_CHAT);
        said(word) && !([work::CAN, work::CAN_RUN].contains(&word) && refuses())
    }
}

/// The answer in the envelope, or why there is none. The codes of the other Eva are fixed, and its
/// words are never shown.
fn read<N: serde::de::DeserializeOwned + serde::Serialize>(
    m: &MachineSummary,
    mut answer: Value,
    windows: bool,
    words: impl Fn(N) -> String,
) -> Result<Value, Refused> {
    if answer["ok"] == true {
        return Ok(answer["answer"].take());
    }
    match answer["no"].as_str() {
        // An older Eva calls every request unreadable that it does not know. What is sent from
        // here is checked before.
        Some(UNKNOWN | "unreadable") if windows => Err(Refused::not_on_windows(m)),
        Some(UNKNOWN | "unreadable") => Err(Refused::problem(m, Problem::TooOld)),
        Some(ONLY_BY_COMMAND) if windows => Err(Refused::not_on_windows(m)),
        Some(ONLY_BY_COMMAND) => Err(Refused::new(StatusCode::CONFLICT, ONLY_BY_COMMAND, words::only_by_command(&m.label))),
        _ => Err(match serde_json::from_value::<N>(answer["no"].take()) {
            Ok(no) => {
                let code = json!(no);
                Refused::new(StatusCode::CONFLICT, code, words(no))
            }
            Err(_) => Refused::problem(m, Problem::Unreadable),
        }),
    }
}

/// What the activity log says about work, on both computers: the verb and the session, never a
/// message or a command.
pub(super) fn log_words(ask: &Work) -> String {
    let sent = json!(ask);
    let verb = sent["do"].as_str().unwrap_or_default();
    match sent["id"].as_str() {
        Some(id) => format!("do={verb} session={id}"),
        None => format!("do={verb}"),
    }
}
