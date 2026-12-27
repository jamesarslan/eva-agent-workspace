//! An engine for tests, and a speech server for tests. Both count: one word for each 400 ms of loud
//! sound.
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

use crate::engine::{About, Engine, Heard, Stop, Trouble, RATE};
use crate::languages::{from_whisper, ALL};
use crate::serve::{answer, form, request};
use crate::sound::read_wav;

const WORDS: [&str; 10] = ["one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten"];
const FRAME: usize = RATE as usize / 100;
/// Quieter than this counts as silence.
const LOUD: i32 = 500;
/// The fake engine takes softer sound than this for the second language.
const SOFT: i32 = 4_000;

#[derive(Debug, Default)]
pub struct FakeEngine {
    /// Every request ends like this.
    pub trouble: Option<Trouble>,
}

fn count(sound: &[i16]) -> String {
    let loud = sound.chunks(FRAME).filter(|frame| frame.iter().any(|s| i32::from(*s).abs() > LOUD)).count();
    WORDS.iter().copied().cycle().take(loud / 40).collect::<Vec<_>>().join(" ")
}

impl Engine for FakeEngine {
    fn hear(&self, sound: &[i16], about: About<'_>, _stop: &Stop) -> Result<Heard, Trouble> {
        if let Some(trouble) = self.trouble {
            return Err(trouble);
        }
        if about.only_language {
            let soft = sound.iter().all(|s| i32::from(*s).abs() < SOFT);
            return Ok(Heard { language: about.languages[usize::from(soft)].clone(), ..Heard::default() });
        }
        let text = count(sound);
        let known = about.languages.iter().find(|language| Some(language.as_str()) == about.known);
        let language = if text.is_empty() { None } else { known.or(about.languages.first()) };
        if let (None, Some(found), Some(language)) = (about.known, about.found, language) {
            let _ = found.set(language.clone());
        }
        Ok(Heard { text, language: language.cloned().unwrap_or_default(), took: Duration::ZERO })
    }
}

#[derive(Debug, Default)]
struct Manner {
    away: bool,
    slow: Duration,
    /// The name of the language in which everybody speaks. English when it is empty.
    speaks: String,
    asked: Vec<Vec<(String, String)>>,
    /// Longer sound is written down only so far, which whisper does now and then.
    early: Option<Duration>,
    /// Said instead of counting, whatever the sound is.
    says: String,
    /// Requests whose connection was closed before their answer.
    left: usize,
}

/// Answers like the server of whisper.cpp at `/health` and `/inference`, one request at a time.
#[derive(Clone, Debug)]
pub struct Server {
    at: SocketAddr,
    manner: Arc<Mutex<Manner>>,
}

impl Server {
    /// On a free port of this computer, until the program ends.
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
        Self::on(listener)
    }

    pub fn on(listener: TcpListener) -> Self {
        let server = Self { at: listener.local_addr().expect("an address"), manner: Arc::default() };
        let (serving, one) = (server.clone(), Arc::new(Mutex::new(())));
        thread::spawn(move || {
            for connection in listener.incoming().flatten() {
                let (server, one) = (serving.clone(), Arc::clone(&one));
                thread::spawn(move || server.answer(connection, &one));
            }
        });
        server
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.at)
    }

    fn manner(&self) -> MutexGuard<'_, Manner> {
        self.manner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every request ends without an answer.
    pub fn away(&self, away: bool) {
        self.manner().away = away;
    }

    pub fn slow(&self, each: Duration) {
        self.manner().slow = each;
    }

    /// The name that whisper has for the language, such as `swedish`.
    pub fn speaks(&self, name: &str) {
        self.manner().speaks = name.into();
    }

    /// Whatever is spoken, these are its words.
    pub fn says(&self, words: &str) {
        self.manner().says = words.into();
    }

    pub fn ends_early(&self, after: Duration) {
        self.manner().early = Some(after);
    }

    /// The fields of every request for words, with the name of the file as `file`.
    pub fn asked(&self) -> Vec<Vec<(String, String)>> {
        self.manner().asked.clone()
    }

    pub fn left(&self) -> usize {
        self.manner().left
    }

    fn answer(&self, mut connection: TcpStream, one: &Mutex<()>) {
        let Some((path, body)) = request(&mut connection) else { return };
        if self.manner().away {
            return;
        }
        let said = if path.ends_with("/health") {
            json!({"status": "ok"})
        } else {
            let (fields, sound) = form(&body);
            self.manner().asked.push(fields.clone());
            let _one = one.lock().unwrap_or_else(PoisonError::into_inner);
            if !self.work(&connection) {
                self.manner().left += 1;
                return;
            }
            self.words(&fields, &sound)
        };
        answer(&mut connection, 200, &said);
    }

    /// Take as long as this server takes. False when nobody waits any more.
    fn work(&self, connection: &TcpStream) -> bool {
        let mut left = self.manner().slow;
        let step = Duration::from_millis(10);
        let _ = connection.set_nonblocking(true);
        while !left.is_zero() {
            if matches!(connection.peek(&mut [0]), Ok(0)) {
                return false;
            }
            thread::sleep(step.min(left));
            left = left.saturating_sub(step);
        }
        let _ = connection.set_nonblocking(false);
        true
    }

    fn words(&self, fields: &[(String, String)], sound: &[u8]) -> Value {
        let is = |name: &str| fields.iter().any(|(key, value)| key == name && value == "true");
        let asked = fields.iter().find(|(key, _)| key == "language").map_or("auto", |(_, value)| value);
        let spoken = match self.manner().speaks.as_str() {
            "" => "english".to_string(),
            name => name.to_string(),
        };
        let language = if asked == "auto" || is("detect_language") { spoken.clone() } else { name(asked) };
        let mut said = json!({"language": language, "text": "", "segments": []});
        if !is("no_language_probabilities") {
            let code = from_whisper(&spoken).unwrap_or("en");
            said["language_probabilities"] = json!({"sv": 0.04, "de": 0.02, "en": 0.01});
            said["language_probabilities"][code] = json!(0.9);
        }
        let mut sound = read_wav(sound).unwrap_or_default();
        if let Some(early) = self.manner().early {
            sound.truncate((early.as_secs_f64() * f64::from(RATE)) as usize);
        }
        let says = self.manner().says.clone();
        let (text, end) = (if says.is_empty() { count(&sound) } else { says }, sound.len() as f64 / f64::from(RATE));
        if !text.is_empty() && !is("detect_language") {
            said["text"] = json!(format!(" {text}"));
            said["segments"] = json!([{"id": 0, "text": format!(" {text}"), "start": 0.0, "end": end, "no_speech_prob": 0.01, "avg_logprob": -0.2}]);
        }
        said
    }
}

fn name(code: &str) -> String {
    ALL.iter().find(|(own, _)| *own == code).map_or(code.into(), |(_, name)| name.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(ms: usize) -> Vec<i16> {
        (0..ms * RATE as usize / 1000).map(|n| if n % 40 < 20 { 6000 } else { -6000 }).collect()
    }

    #[test]
    fn it_counts_loud_sound_and_hears_nothing_in_silence() {
        let languages = ["sv".to_string()];
        let about = About { languages: &languages, ..About::default() };
        let hear = |engine: FakeEngine, sound: &[i16]| engine.hear(sound, about, &Stop::default());
        let mut sound = tone(800);
        sound.extend(vec![0; RATE as usize]);
        sound.extend(tone(400));
        let heard = Heard { text: "one two three".into(), language: "sv".into(), took: Duration::ZERO };
        assert_eq!(hear(FakeEngine::default(), &sound), Ok(heard));
        assert_eq!(hear(FakeEngine::default(), &vec![0; RATE as usize]), Ok(Heard::default()));
        assert_eq!(hear(FakeEngine { trouble: Some(Trouble::Away) }, &sound), Err(Trouble::Away));
    }
}
