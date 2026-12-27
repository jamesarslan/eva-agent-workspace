//! What the page and Eva say to each other about speech. `fixtures/http.json` has one example of
//! each, and `fixtures/app.json` the same for the page and the Mac app.
use serde::{Deserialize, Serialize};

/// `?for=en,sv` are the languages of the page. They count as long as the person chose none.
pub const STATUS: &str = "/api/voice";
pub const LANGUAGES: &str = "/api/voice/languages";
/// `?for=` as above.
pub const SETUP: &str = "/api/voice/setup";
pub const TAKES: &str = "/api/voice/takes";
pub const TAKE: &str = "/api/voice/takes/{id}";
/// `?from=` is the byte of the take where the piece begins.
pub const SOUND: &str = "/api/voice/takes/{id}/sound";
pub const END: &str = "/api/voice/takes/{id}/end";

/// The longest take, in seconds.
pub const SECONDS: u32 = 600;
/// The largest piece of sound in one request, in bytes: 1.5 seconds.
pub const PIECE: usize = 48_000;
pub const TAKES_AT_ONCE: usize = 4;
/// A take without a request for so many seconds is dropped.
pub const IDLE_SECONDS: u64 = 20;
pub const MOST_LANGUAGES: usize = 5;
pub const MOST_HINTS: usize = 60;
pub const HINT_LETTERS: usize = 40;

/// Whether words come while the person speaks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Words {
    Live,
    #[default]
    End,
}

/// The answer of `GET /api/voice`, and of both setup routes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    /// Eva can write down speech now.
    pub ready: bool,
    pub words: Words,
    /// The name of the computer that writes the words down.
    pub computer: String,
    /// What the person chose. Empty until then: the page takes the languages of the system.
    pub languages: Vec<String>,
    /// Every language that this engine knows, or that it will know after the setup.
    pub knows: Vec<String>,
    /// What one press would get. `None` when nothing is missing or nothing can be got here.
    pub setup: Option<Setup>,
    pub limits: Limits,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupState {
    Offer,
    Running,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setup {
    pub state: SetupState,
    /// All that is downloaded, and how much of it is here.
    pub bytes: u64,
    pub done: u64,
    /// Why it failed, or that the speech server of the person is away, as a sentence. Empty otherwise.
    pub why: String,
    /// False for a phone or a page behind a proxy: a program is installed at the computer itself.
    pub may: bool,
    /// Eva writes speech down already, and this makes her better at English. Nobody has to have it.
    #[serde(default)]
    pub better: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    pub seconds: u32,
    pub piece_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { seconds: SECONDS, piece_bytes: PIECE }
    }
}

/// Body and answer of `PUT /api/voice/languages`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Languages {
    pub languages: Vec<String>,
}

/// Body of `POST /api/voice/takes`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewTake {
    pub languages: Vec<String>,
    #[serde(default)]
    pub hints: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Take {
    pub id: String,
}

/// The answer to a piece of sound.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    /// The byte where the next piece begins.
    pub next: u64,
    /// Words that stay. This only grows.
    pub committed: String,
    /// Words that may still change, after the ones that stay.
    pub live: String,
}

/// The answer to the end of a take. `text` takes the place of all words before.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Said {
    pub text: String,
    pub language: String,
    pub sound_ms: u64,
    pub took_ms: u64,
}

/// Why a request was refused. The page chooses by it what it offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    BadSound,
    BadLanguages,
    /// Asked for from a phone or through a proxy.
    NotHere,
    NoTake,
    /// Sound between this piece and the one before is missing. `next` says where to go on.
    Gap,
    NotReady,
    SetupRunning,
    TooLong,
    Busy,
    Away,
    Slow,
}

impl Code {
    /// The HTTP status that goes with it.
    pub fn status(self) -> u16 {
        match self {
            Code::BadSound | Code::BadLanguages => 400,
            Code::NotHere => 403,
            Code::NoTake => 404,
            Code::Gap | Code::NotReady | Code::SetupRunning => 409,
            Code::TooLong => 413,
            Code::Busy => 429,
            Code::Away => 502,
            Code::Slow => 504,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    /// A sentence for the person.
    pub error: String,
    pub code: Code,
    /// Only with [`Code::Gap`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::DeserializeOwned;
    use serde_json::Value;

    /// The example is exactly what Eva writes: nothing more, nothing less.
    fn same<T: Serialize + DeserializeOwned>(example: &Value) {
        let read: T = serde_json::from_value(example.clone()).unwrap();
        assert_eq!(&serde_json::to_value(read).unwrap(), example);
    }

    #[test]
    fn the_examples_are_what_eva_says() {
        let all: Value = serde_json::from_str(include_str!("../fixtures/http.json")).unwrap();
        let status = all["status"].as_object().unwrap();
        assert_eq!(status.keys().collect::<Vec<_>>(), ["better", "end", "failed", "none", "offer", "ready", "running"]);
        status.values().for_each(same::<Status>);
        same::<Languages>(&all["languages"]);
        same::<NewTake>(&all["new_take"]);
        same::<Take>(&all["take"]);
        same::<Progress>(&all["progress"]);
        same::<Said>(&all["said"]);
        for refusal in all["refusals"].as_array().unwrap() {
            same::<Refusal>(&refusal["body"]);
            let body: Refusal = serde_json::from_value(refusal["body"].clone()).unwrap();
            assert_eq!(refusal["status"], body.code.status(), "{:?}", body.code);
        }
        assert_eq!(all["refusals"].as_array().unwrap().len(), 11, "one for each code");
    }

    #[test]
    fn a_piece_of_sound_stays_below_the_layer_that_takes_small_requests_whole() {
        assert!(PIECE < 64 * 1024 && PIECE % 2 == 0);
    }
}
