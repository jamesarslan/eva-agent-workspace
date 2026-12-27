//! How long a model may stay silent, and the sign of life that a turn gets while it waits.
//!
//! The time limits of the connection are not enough. A server that sends something now and then
//! never runs into them, and `ureq` 2 takes them off a connection that it keeps for later. So the
//! caller of a request watches the clock itself.

use std::time::{Duration, Instant};

/// How long a server may only say that it is still there, without a word of the reply.
const ONLY_SIGNS: Duration = Duration::from_secs(30 * 60);
/// The connection has the same limits, and it knows whether the server was reached. It goes first.
const CONNECTION_FIRST: Duration = Duration::from_secs(1);
/// How often a turn that waits hears about it.
const TOLD_EVERY: Duration = Duration::from_secs(1);

/// What the model does, as far as anybody can see.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    /// No word of the reply has come.
    #[default]
    Waits,
    Thinks,
    /// It writes its answer or a tool call.
    Writes,
}

/// The clock of one request. All of it runs on the thread that called the model.
pub struct Silence {
    /// The longest silence before the first word, and between two signs of life after it.
    first: Duration,
    between: Duration,
    stage: Stage,
    /// Something came, even if it was no word of the reply.
    alive: bool,
    last_sign: Instant,
    last_word: Instant,
    told: Instant,
}

impl Silence {
    pub fn new(first: Duration, between: Duration) -> Self {
        let now = Instant::now();
        Self { first, between, stage: Stage::Waits, alive: false, last_sign: now, last_word: now, told: now }
    }

    /// Something came that is no word of the reply, such as the headers or a comment.
    pub fn sign(&mut self) {
        self.alive = true;
        self.last_sign = Instant::now();
    }

    /// A piece of the reply came.
    pub fn word(&mut self, stage: Stage) {
        self.sign();
        self.stage = stage;
        self.last_word = self.last_sign;
        super::note_wait(None);
    }

    /// Whether a piece of the reply has come.
    pub fn has_begun(&self) -> bool {
        self.stage != Stage::Waits
    }

    /// How long nothing at all has come.
    pub(super) fn lasts(&self) -> Duration {
        self.last_sign.elapsed()
    }

    /// What became of a request whose server was reached and then sent nothing for the whole limit.
    /// It follows the name of the server. Other parts of Eva look for "timed out".
    pub fn end(&self) -> String {
        let (what, limit) = match (self.stage, self.alive) {
            (Stage::Waits, false) => ("was reached but sent nothing at all", self.first),
            (Stage::Waits, true) => ("took the request and then sent nothing", self.first),
            _ => ("began to reply and then sent nothing", self.between),
        };
        format!("{what} for {}, so the request timed out", in_words(limit))
    }

    /// To be called again and again while the request runs. An empty thought tells the turn that
    /// the model is still waited for. The error is the end of the request, as in [`Self::end`].
    pub fn check(&mut self, on_thinking: &mut dyn FnMut(&str)) -> Result<(), String> {
        if self.told.elapsed() >= TOLD_EVERY {
            self.told = Instant::now();
            super::note_stage(self.stage);
            on_thinking("");
        }
        let limit = if self.stage == Stage::Waits { self.first } else { self.between };
        if self.lasts() >= limit.saturating_add(CONNECTION_FIRST) {
            return Err(self.end());
        }
        let only_signs = ONLY_SIGNS.max(limit);
        if self.last_word.elapsed() >= only_signs {
            return Err(format!("kept the connection open for {} without a word of the reply, so the request timed out", in_words(only_signs)));
        }
        Ok(())
    }
}

/// A length of time for a person: seconds below two minutes, then whole minutes.
pub fn in_words(time: Duration) -> String {
    let (count, unit) = match time.as_secs() {
        60 => (1, "minute"),
        seconds @ 0..=119 => (seconds, "second"),
        seconds => (seconds / 60, "minute"),
    };
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT: Duration = Duration::from_secs(5);
    const LONG: Duration = Duration::from_secs(60);

    fn after_silence(mut clock: Silence) -> Option<String> {
        clock.last_sign = Instant::now().checked_sub(SHORT + CONNECTION_FIRST).unwrap();
        clock.check(&mut |_| {}).err()
    }

    #[test]
    fn the_wait_for_the_first_word_and_the_wait_between_two_signs_have_their_own_limits() {
        assert!(after_silence(Silence::new(SHORT, LONG)).unwrap().contains("sent nothing at all"));
        assert!(after_silence(Silence::new(LONG, SHORT)).is_none());
        let mut headers = Silence::new(SHORT, LONG);
        headers.sign();
        assert!(after_silence(headers).unwrap().starts_with("took the request and then"));
        for stage in [Stage::Thinks, Stage::Writes] {
            let mut began = Silence::new(LONG, SHORT);
            began.word(stage);
            let end = after_silence(began).unwrap();
            assert!(end.starts_with("began to reply and then") && end.ends_with("timed out"), "{end}");
            let mut began = Silence::new(SHORT, LONG);
            began.word(stage);
            assert_eq!(after_silence(began), None);
        }
    }

    #[test]
    fn signs_without_a_word_do_not_hold_a_request_open_for_ever() {
        let mut clock = Silence::new(LONG, LONG);
        clock.sign();
        assert!(clock.check(&mut |_| {}).is_ok());
        clock.last_word = Instant::now().checked_sub(ONLY_SIGNS).unwrap();
        assert!(clock.check(&mut |_| {}).unwrap_err().contains("for 30 minutes without a word"));
        clock.word(Stage::Thinks);
        assert!(clock.check(&mut |_| {}).is_ok());
    }

    #[test]
    fn the_turn_hears_once_a_second_that_the_model_is_waited_for() {
        let mut clock = Silence::new(LONG, LONG);
        let mut told = Vec::new();
        for _ in 0..3 {
            clock.check(&mut |thought| told.push(thought.to_string())).unwrap();
        }
        assert!(told.is_empty());
        clock.told = Instant::now().checked_sub(TOLD_EVERY).unwrap();
        for _ in 0..3 {
            clock.check(&mut |thought| told.push(thought.to_string())).unwrap();
        }
        assert_eq!(told, [""]);
    }

    #[test]
    fn a_time_is_said_in_words() {
        let said = [1, 30, 60, 90, 180, 600].map(|seconds| in_words(Duration::from_secs(seconds)));
        assert_eq!(said, ["1 second", "30 seconds", "1 minute", "90 seconds", "3 minutes", "10 minutes"]);
    }
}
