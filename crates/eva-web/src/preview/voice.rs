//! Speech for the message box. The examples are the ones that `eva-voice` checks against its types,
//! and a take gives one word for each 400 ms of loud sound: "one two three".
//!
//! `POST /api/preview/voice {"case"}` chooses what Eva has: an example of the status by its name, or
//! `away`, `slow` and `busy` for an engine in trouble. `GET` on it lists the takes that came.
use serde_json::{json, Value};

const EXAMPLES: &str = include_str!("../../../eva-voice/fixtures/http.json");
const WORDS: [&str; 10] = ["one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten"];
/// The bytes of 400 ms.
const WORD: usize = 16_000 * 2 * 4 / 10;
type Answer = (&'static str, Value);

pub(super) struct Voice {
    examples: Value,
    status: Value,
    case: String,
    takes: Vec<Take>,
}

struct Take {
    id: String,
    asked: Value,
    sound: Vec<u8>,
    state: &'static str,
}

impl Default for Voice {
    fn default() -> Self {
        let examples: Value = serde_json::from_str(EXAMPLES).unwrap_or_default();
        Self { status: examples["status"]["none"].clone(), examples, case: "none".into(), takes: vec![] }
    }
}

impl Take {
    /// The words so far. Every fourth one makes the ones before it stay.
    fn words(&self) -> (String, String) {
        let loud = self.sound.chunks_exact(2).filter(|two| i16::from_le_bytes([two[0], two[1]]).unsigned_abs() > 500).count() * 2;
        let words: Vec<_> = (0..loud.div_ceil(WORD)).map(|n| WORDS[n % WORDS.len()]).collect();
        let stay = words.len() / 4 * 4;
        (words[..stay].join(" "), words[stay..].join(" "))
    }
}

/// The status and body for these addresses, or `None` for any other address.
pub(super) fn answer(voice: &mut Voice, method: &str, path: &str, query: &str, body: &[u8]) -> Option<Answer> {
    let said = || serde_json::from_slice::<Value>(body).unwrap_or_default();
    match (method, path) {
        ("POST", "/api/preview/voice") => {
            voice.choose(said()["case"].as_str().unwrap_or("none"));
            Some(("200 OK", voice.status.clone()))
        }
        ("GET", "/api/preview/voice") => Some(("200 OK", Value::from_iter(voice.takes.iter().map(|take| {
            json!({ "id": take.id, "asked": take.asked, "bytes": take.sound.len(), "state": take.state })
        })))),
        ("GET", "/api/voice") => {
            voice.download();
            Some(("200 OK", voice.status.clone()))
        }
        ("PUT", "/api/voice/languages") => {
            voice.status["languages"] = said()["languages"].clone();
            Some(("200 OK", json!({ "languages": voice.status["languages"] })))
        }
        ("POST" | "DELETE", "/api/voice/setup") => {
            let state = if method == "POST" { "running" } else { "offer" };
            if voice.status["setup"]["better"] == true {
                voice.status["setup"]["state"] = state.into();
                return Some(("200 OK", voice.status.clone()));
            }
            let languages = voice.status["languages"].take();
            voice.choose(state);
            voice.status["languages"] = languages;
            Some(("200 OK", voice.status.clone()))
        }
        ("POST", "/api/voice/takes") if voice.case == "busy" => Some(voice.refuses("busy")),
        ("POST", "/api/voice/takes") if voice.status["ready"] != true => Some(voice.refuses("not_ready")),
        ("POST", "/api/voice/takes") => {
            let id = format!("take-{}", voice.takes.len() + 1);
            voice.takes.push(Take { id: id.clone(), asked: said(), sound: vec![], state: "open" });
            Some(("200 OK", json!({ "id": id })))
        }
        _ => voice.take(method, path.strip_prefix("/api/voice/takes/")?, query, body),
    }
}

impl Voice {
    fn choose(&mut self, case: &str) {
        // Trouble comes from an engine that was ready.
        let status = if matches!(case, "away" | "slow" | "busy") { "ready" } else { case };
        self.status = self.examples["status"][status].clone();
        self.case = case.into();
    }

    /// Each question finds another third of the download.
    fn download(&mut self) {
        if self.status["setup"]["state"] != "running" {
            return;
        }
        let bytes = self.status["setup"]["bytes"].as_u64().unwrap_or_default();
        let done = self.status["setup"]["done"].as_u64().unwrap_or_default() + bytes / 3;
        if done >= bytes {
            let languages = self.status["languages"].take();
            self.choose("ready");
            self.status["languages"] = languages;
        } else {
            self.status["setup"]["done"] = done.into();
        }
    }

    fn refuses(&self, code: &str) -> Answer {
        let all = self.examples["refusals"].as_array().into_iter().flatten();
        let body = all.map(|one| &one["body"]).find(|body| body["code"] == code).cloned().unwrap_or_default();
        let status = match code {
            "no_take" => "404 Not Found",
            "gap" | "not_ready" => "409 Conflict",
            "busy" => "429 Too Many Requests",
            _ => "502 Bad Gateway",
        };
        (status, body)
    }

    fn take(&mut self, method: &str, rest: &str, query: &str, body: &[u8]) -> Option<Answer> {
        let (id, what) = rest.split_once('/').unwrap_or((rest, ""));
        let away = self.case == "away";
        let Some(at) = self.takes.iter().position(|take| take.id == id && take.state == "open") else {
            return Some(if method == "DELETE" { ("204 No Content", Value::Null) } else { self.refuses("no_take") });
        };
        if what == "end" && away {
            return Some(self.refuses("away"));
        }
        let gap = self.refuses("gap");
        let take = &mut self.takes[at];
        let (committed, live) = take.words();
        match (method, what) {
            ("POST", "sound") => {
                let from: usize = query.strip_prefix("from=")?.parse().ok()?;
                let Some(known) = take.sound.len().checked_sub(from) else {
                    let mut gap = gap;
                    gap.1["next"] = take.sound.len().into();
                    return Some(gap);
                };
                take.sound.extend(body.get(known..).unwrap_or_default());
                let (committed, live) = take.words();
                Some(("200 OK", json!({ "next": take.sound.len(), "committed": committed, "live": live })))
            }
            ("POST", "end") => {
                take.state = "ended";
                let text = [committed, live].into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>().join(" ");
                let ms = take.sound.len() / 32;
                Some(("200 OK", json!({ "text": text, "language": take.asked["languages"][0], "sound_ms": ms, "took_ms": 1 })))
            }
            ("DELETE", "") => {
                take.state = "dropped";
                Some(("204 No Content", Value::Null))
            }
            _ => None,
        }
    }

    /// Whether the end of a take has to wait first.
    pub(super) fn is_slow(&self, path: &str) -> bool {
        self.case == "slow" && path.ends_with("/end")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_take_hears_loud_sound_once_and_ends_once() {
        let mut voice = Voice::default();
        let mut ask = |method: &str, path: &str, query: &str, body: &[u8]| answer(&mut voice, method, path, query, body).unwrap();
        assert_eq!(ask("GET", "/api/voice", "", b"").1["ready"], false);
        ask("POST", "/api/preview/voice", "", br#"{"case":"ready"}"#);
        assert_eq!(ask("POST", "/api/voice/takes", "", br#"{"languages":["en"]}"#).1["id"], "take-1");
        let loud: Vec<u8> = 9000i16.to_le_bytes().repeat(16_000);
        let sound = "/api/voice/takes/take-1/sound";
        assert_eq!(ask("POST", sound, "from=0", &loud).1, json!({ "next": 32_000, "committed": "", "live": "one two three" }));
        assert_eq!(ask("POST", sound, "from=0", &loud).1["next"], 32_000, "the same piece again adds nothing");
        let gap = ask("POST", sound, "from=40000", &loud);
        assert_eq!((gap.0, &gap.1["next"]), ("409 Conflict", &json!(32_000)));
        assert_eq!(ask("POST", "/api/voice/takes/take-1/end", "", b"{}").1["text"], "one two three");
        assert_eq!(ask("POST", "/api/voice/takes/take-1/end", "", b"{}").0, "404 Not Found");
        assert_eq!(ask("DELETE", "/api/voice/takes/take-1", "", b"").0, "204 No Content");
        ask("POST", "/api/preview/voice", "", br#"{"case":"offer"}"#);
        ask("POST", "/api/voice/setup", "", b"{}");
        ask("GET", "/api/voice", "", b"");
        assert_eq!(ask("GET", "/api/voice", "", b"").1["ready"], true);
    }
}
