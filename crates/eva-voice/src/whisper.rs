//! A speech server of whisper.cpp.
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::engine::{About, Engine, Heard, Stop, Trouble};
use crate::http::{self, Request};
use crate::languages::{for_whisper, from_whisper, space};
use crate::level::{frames, goes_on, spoken};
use crate::sound::wav;
use crate::spell::{goes_round, once, without_uh};

/// The end of a take answers within a minute.
const LIMIT: Duration = Duration::from_secs(55);
/// The names take room from the words, and of a longer list whisper leaves out the beginning, where
/// the most important ones stand.
const HINTS: usize = 450;
/// Among the languages of the person, one is spoken for sure when it has this part of what is likely.
/// Of 210 parts of English by people from everywhere, none was taken for Swedish or Turkish.
const SURELY: f64 = 0.9;
/// Below this nobody speaks English. The least that whisper gave it was 0.1 in 191 parts by people from
/// everywhere and 0.18 in noise and music. For Swedish and Turkish it was 0.02 at the most, also where
/// whisper said Icelandic and gave the right one no more than that.
const ENGLISH: f64 = 0.05;
/// It takes so much speech to say that. Of 210 beginnings of up to one second, 5 in English had less.
const ENOUGH: usize = frames(1_500);
/// Which language is spoken, and how likely each one is.
const FIND: [(&str, &str); 2] = [("detect_language", "true"), ("response_format", "verbose_json")];
const BOUNDARY: &str = "eva-sound-7d1c0b5e94a2";

#[derive(Clone, Debug)]
pub struct Whisper {
    /// The address with the path, without a slash at the end.
    base: String,
    limit: Duration,
    /// Another model behind the same address, which takes no names and writes down every "uh".
    other: bool,
}

impl Whisper {
    pub fn new(base: &str) -> Self {
        Self { base: base.trim().trim_end_matches('/').into(), limit: LIMIT, other: false }
    }

    /// A server that answers like whisper's and has another model, see [`crate::both`].
    pub fn other(base: &str) -> Self {
        Self { other: true, ..Self::new(base) }
    }

    /// The server answers and its model is loaded.
    pub fn answers(&self, limit: Duration) -> bool {
        let request = Request { url: format!("{}/health", self.base), body: None };
        let ok = |body: &[u8]| serde_json::from_slice::<Value>(body).is_ok_and(|said| said["status"] == "ok");
        http::send(&request, limit, &Stop::default()).is_ok_and(|answer| answer.status == 200 && ok(&answer.body))
    }

    fn ask(&self, sound: &[u8], fields: &[(&str, &str)], stop: &Stop) -> Result<Value, Trouble> {
        let body = form(fields, sound);
        let kind = format!("multipart/form-data; boundary={BOUNDARY}");
        let request = Request { url: format!("{}/inference", self.base), body: Some((kind, &body)) };
        let answer = http::send(&request, self.limit, stop)?;
        match answer.status {
            200 => serde_json::from_slice(&answer.body).map_err(|_| Trouble::Unclear),
            502..=504 => Err(Trouble::Away),
            _ => Err(Trouble::Unclear),
        }
    }

    /// Which of these languages is spoken. The first question is quick and mostly enough. Only when
    /// it names a language that the person does not speak, whisper is asked how likely each one is.
    pub(crate) fn which<'a>(&self, samples: &[i16], about: About<'a>, stop: &Stop) -> Result<&'a str, Trouble> {
        let (languages, sound) = (about.languages, &wav(samples));
        let said = self.ask(sound, &[FIND[0], FIND[1], ("no_language_probabilities", "true")], stop)?;
        let best = said["language"].as_str().and_then(from_whisper);
        if let Some(code) = languages.iter().find(|code| best.is_some() && for_whisper(code) == best) {
            if let Some(found) = about.found {
                let _ = found.set(code.clone());
            }
            return Ok(code);
        }
        let said = self.ask(sound, &FIND, stop)?;
        likeliest(&said, languages, spoken(samples) >= ENOUGH).map(|(best, _)| best).ok_or(Trouble::Unclear)
    }

    /// The language that is spoken for sure, or none. Nobody asks this about less than two seconds.
    fn surely(&self, sound: &[i16], languages: &[String], stop: &Stop) -> Result<String, Trouble> {
        let said = self.ask(&wav(sound), &FIND, stop)?;
        Ok(likeliest(&said, languages, true).filter(|(_, sure)| *sure).map_or(String::new(), |(best, _)| best.into()))
    }
}

/// The likeliest of these languages, and whether it is spoken for sure.
fn likeliest<'a>(said: &Value, languages: &'a [String], enough: bool) -> Option<(&'a str, bool)> {
    let english = |code: &str| for_whisper(code) == Some("en");
    let another = enough && likely(said, "en") < ENGLISH && languages.iter().any(|code| !english(code));
    let these: Vec<&String> = languages.iter().filter(|code| !(another && english(code))).collect();
    // The first of the list wins when none is more likely than another.
    let best = these.iter().rev().max_by(|a, b| likely(said, a).total_cmp(&likely(said, b)))?;
    let all: f64 = these.iter().map(|code| likely(said, code)).sum();
    let sure = if another { these.len() == 1 || all > 0.0 } else { all > 0.0 && likely(said, best) >= all * SURELY };
    Some((best, sure))
}

fn likely(said: &Value, code: &str) -> f64 {
    for_whisper(code).and_then(|code| said["language_probabilities"][code].as_f64()).unwrap_or(0.0)
}

impl Engine for Whisper {
    fn hear(&self, sound: &[i16], about: About<'_>, stop: &Stop) -> Result<Heard, Trouble> {
        if about.only_language {
            return Ok(Heard { language: self.surely(sound, about.languages, stop)?, ..Heard::default() });
        }
        let language = match (about.languages, about.known) {
            ([one], _) => one,
            (_, Some(known)) => known,
            (_, None) => self.which(sound, about, stop)?,
        };
        let names = if self.other { String::new() } else { names(about.hints) };
        let fields = [
            ("language", for_whisper(language).ok_or(Trouble::Unclear)?),
            ("translate", "false"),
            ("response_format", "verbose_json"),
            ("temperature", "0.0"),
            // Without this the server cuts sentences after 60 letters.
            ("max_len", "1000000"),
            ("no_language_probabilities", "true"),
        ];
        let write = |names: &str| {
            let mut fields = fields.to_vec();
            if !names.is_empty() {
                fields.push(("prompt", names));
            }
            to_the_end(sound, language, |sound| {
                let said = self.ask(&wav(sound), &fields, stop)?;
                let parts = said["segments"].as_array().ok_or(Trouble::Unclear)?;
                let text = words(parts.iter().filter(|part| !nobody(part)).filter_map(|part| part["text"].as_str()), names, language);
                Ok((text, parts.last().and_then(|part| Duration::try_from_secs_f64(part["end"].as_f64()?).ok())))
            })
        };
        let start = Instant::now();
        let mut text = write(&names)?;
        // The names help whisper to spell them, but now and then it writes the names themselves, or a
        // sentence again and again. Without them it does not.
        if !names.is_empty() && (goes_round(&text) || is_from(&text, about.hints)) {
            text = write("")?;
        }
        if self.other {
            // [`crate::both`] looks whether it goes round.
            text = without_uh(&text);
        } else if goes_round(&text) {
            text = once(&text);
        }
        let language = if text.is_empty() { String::new() } else { language.into() };
        Ok(Heard { text, language, took: start.elapsed() })
    }
}

/// The words of all the sound. Now and then whisper ends a long piece early and leaves out the last
/// sentences. When somebody goes on to speak after its last word, it gets the rest in another request.
pub(crate) fn to_the_end(sound: &[i16], language: &str, mut ask: impl FnMut(&[i16]) -> Result<(String, Option<Duration>), Trouble>) -> Result<String, Trouble> {
    let (mut text, mut rest) = (String::new(), sound);
    for _ in 0..4 {
        let (more, end) = ask(rest)?;
        if !text.is_empty() && !more.is_empty() {
            text.push_str(space(language));
        }
        text.push_str(&more);
        match end.and_then(|end| goes_on(rest, end)) {
            Some(from) => rest = &rest[from..],
            None => break,
        }
    }
    Ok(text)
}

/// The names as a sentence that stands before the speech.
pub fn names(hints: &[String]) -> String {
    let mut line = String::new();
    for hint in hints {
        let hint = hint.split(|c: char| c.is_control() || c.is_whitespace()).filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ");
        if line.chars().count() + hint.chars().count() + "Names: , .".len() > HINTS {
            break;
        }
        line.push_str(if line.is_empty() || hint.is_empty() { "" } else { ", " });
        line.push_str(&hint);
    }
    if line.is_empty() { line } else { format!("Names: {line}.") }
}

/// Nothing but names of the list, at least two of them in a row. One alone may well be an answer.
fn is_from(text: &str, hints: &[String]) -> bool {
    let small = |text: &str| text.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).map(str::to_lowercase).collect::<Vec<_>>();
    let (words, names): (Vec<_>, Vec<_>) = (small(text), hints.iter().map(|hint| small(hint)).filter(|name| !name.is_empty()).collect());
    let (mut at, mut found) = (0, 0);
    while at < words.len() {
        let Some(name) = names.iter().filter(|name| words[at..].starts_with(name)).max_by_key(|name| name.len()) else { return false };
        at += name.len();
        found += 1;
    }
    found > 1
}

/// Whisper itself thinks that this part is no speech, and is not sure of its words.
fn nobody(part: &Value) -> bool {
    part["no_speech_prob"].as_f64().is_some_and(|p| p > 0.6) && part["avg_logprob"].as_f64().is_some_and(|p| p < -1.0)
}

/// The parts as one text, without notes about noises such as `[Music]`, without lone dots, which
/// whisper writes for a loud fan, and without the line of names, should whisper repeat it.
pub fn words<'a>(parts: impl Iterator<Item = &'a str>, names: &str, language: &str) -> String {
    let note = |part: &str| [('[', ']'), ('(', ')'), ('*', '*'), ('♪', '♪')].iter().any(|(a, b)| part.starts_with(*a) && part.ends_with(*b));
    let kept = parts.map(str::trim).filter(|part| part.contains(char::is_alphanumeric) && !note(part) && !(part.starts_with("Names: ") && names.starts_with(part)));
    kept.collect::<Vec<_>>().join(space(language))
}

/// The body of a form with a file. No field holds a line break, so none can end its part early.
fn form(fields: &[(&str, &str)], sound: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(sound.len() + 1024);
    for (name, value) in fields {
        body.extend_from_slice(format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
    }
    let file = "Content-Disposition: form-data; name=\"file\"; filename=\"sound.wav\"\r\nContent-Type: audio/wav";
    body.extend_from_slice(format!("--{BOUNDARY}\r\n{file}\r\n\r\n").as_bytes());
    body.extend_from_slice(sound);
    body.extend_from_slice(format!("\r\n--{BOUNDARY}--\r\n").as_bytes());
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::OnceLock;

    use crate::engine::RATE;
    use crate::fake::Server;

    fn list(all: &[&str]) -> Vec<String> {
        all.iter().map(|one| one.to_string()).collect()
    }

    fn tone(ms: usize) -> Vec<i16> {
        (0..ms * RATE as usize / 1000).map(|n| if n % 40 < 20 { 6000 } else { -6000 }).collect()
    }

    fn hear(server: &Server, languages: &[&str], known: Option<&str>) -> Result<Heard, Trouble> {
        let (languages, hints) = (list(languages), list(&["demo-repo", " ", "eva\r\ndaemon"]));
        Whisper::new(&format!("{}/", server.url())).hear(&tone(1250), About { languages: &languages, hints: &hints, known, ..About::default() }, &Stop::default())
    }

    fn value<'a>(request: &'a [(String, String)], name: &str) -> Option<&'a str> {
        request.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }

    #[test]
    fn one_language_is_one_request() {
        let server = Server::start();
        let heard = hear(&server, &["nb"], None).unwrap();
        assert_eq!((heard.text.as_str(), heard.language.as_str()), ("one two three", "nb"));
        let asked = server.asked();
        assert_eq!(asked.len(), 1);
        assert_eq!((value(&asked[0], "language"), value(&asked[0], "prompt")), (Some("no"), Some("Names: demo-repo, eva daemon.")));
        assert_eq!(value(&asked[0], "file"), Some("sound.wav"), "the name of the file says nothing");
    }

    #[test]
    fn with_several_languages_only_one_of_them_is_the_answer() {
        let server = Server::start();
        server.speaks("swedish");
        assert_eq!(hear(&server, &["en", "sv"], None).unwrap().language, "sv");
        assert_eq!(server.asked().len(), 2, "one quick question and the writing");
        // Whisper hears Norwegian, which this person does not speak. Swedish is the likeliest of theirs.
        server.speaks("norwegian");
        assert_eq!(hear(&server, &["en", "sv"], None).unwrap().language, "sv");
        assert_eq!(server.asked().len(), 5);
        assert_eq!(hear(&server, &["en", "sv"], Some("en")).unwrap().language, "en");
        assert_eq!(server.asked().len(), 6, "a known language is not asked for again");
        // The language is told before the words, but only when whisper named it itself.
        for (speaks, sure) in [("swedish", Some("sv")), ("norwegian", None)] {
            server.speaks(speaks);
            let (languages, found) = (list(&["en", "sv"]), OnceLock::new());
            Whisper::new(&server.url()).hear(&tone(1250), About { languages: &languages, found: Some(&found), ..About::default() }, &Stop::default()).unwrap();
            assert_eq!(found.get().map(String::as_str), sure);
        }
    }

    #[test]
    fn a_language_alone_is_told_only_when_it_is_sure() {
        let server = Server::start();
        let languages = list(&["en", "sv"]);
        let about = About { languages: &languages, only_language: true, ..About::default() };
        for (speaks, sure) in [("swedish", "sv"), ("english", "en"), ("norwegian", "sv")] {
            server.speaks(speaks);
            let heard = Whisper::new(&server.url()).hear(&tone(2000), about, &Stop::default()).unwrap();
            assert_eq!((heard.language.as_str(), heard.text.as_str()), (sure, ""), "{speaks}");
        }
        assert_eq!(server.asked().len(), 3, "one request each");
        // What whisper gave to people. It called the fourth and the fifth one Icelandic.
        for (en, sv, tr, wanted) in [
            (0.99, 0.0, 0.0, ("en", true)), (0.7063, 0.0923, 0.0056, ("en", false)), (0.0949, 0.002, 0.8317, ("tr", false)),
            (0.1058, 0.0142, 0.0046, ("en", false)), (0.0076, 0.001, 0.0067, ("tr", true)), (0.0065, 0.0, 0.0, ("sv", false)),
        ] {
            let said = serde_json::json!({"language_probabilities": {"en": en, "sv": sv, "tr": tr}});
            assert_eq!(likeliest(&said, &list(&["en", "sv", "tr"]), true), Some(wanted), "{said}");
        }
        // One second of English, which it called Spanish.
        let short = serde_json::json!({"language_probabilities": {"en": 0.0408, "sv": 0.0144, "tr": 0.0167}});
        assert_eq!(likeliest(&short, &list(&["en", "sv", "tr"]), false), Some(("en", false)));
        let nothing = serde_json::json!({"language_probabilities": {"en": 0.0065}});
        assert_eq!(likeliest(&nothing, &list(&["en", "tr"]), true), Some(("tr", true)), "it is not English, and there is one other");
        assert_eq!(likeliest(&nothing, &list(&["en"]), true), Some(("en", true)));
    }

    #[test]
    fn a_piece_that_ends_early_is_written_down_to_its_end() {
        let server = Server::start();
        server.ends_early(Duration::from_secs(4));
        let heard = Whisper::new(&server.url()).hear(&tone(10_400), About { languages: &list(&["en"]), ..About::default() }, &Stop::default()).unwrap();
        assert_eq!((heard.text.split(' ').count(), server.asked().len()), (26, 3));
    }

    #[test]
    fn a_server_that_is_away_or_slow_is_named_so() {
        let server = Server::start();
        assert!(Whisper::new(&server.url()).answers(LIMIT));
        server.away(true);
        assert!(!Whisper::new(&server.url()).answers(LIMIT));
        assert_eq!(hear(&server, &["en"], None), Err(Trouble::Away));
        server.away(false);
        server.slow(Duration::from_secs(3));
        let engine = Whisper { limit: Duration::from_millis(100), ..Whisper::new(&server.url()) };
        assert_eq!(engine.hear(&tone(500), About { languages: &list(&["en"]), ..About::default() }, &Stop::default()), Err(Trouble::Slow));
    }

    #[test]
    fn what_is_no_speech_is_no_text() {
        let text = |parts: &[&str], language: &str| words(parts.iter().copied(), "Names: demo-repo, eva.", language);
        assert_eq!(text(&[" Open the door.", " Then close it. "], "en"), "Open the door. Then close it.");
        assert_eq!(text(&[" [Music]", "(sighs)", "*Piano*", "♪ la ♪", " ...", ".", " Yes."], "en"), "Yes.");
        assert_eq!(text(&["Names: demo-repo, eva.", " Names are hard."], "en"), "Names are hard.");
        assert_eq!(text(&["今日は。", "はい。"], "ja"), "今日は。はい。");
        assert!(nobody(&serde_json::json!({"no_speech_prob": 0.9, "avg_logprob": -1.4})));
        assert!(!nobody(&serde_json::json!({"no_speech_prob": 0.9, "avg_logprob": -0.4})) && !nobody(&serde_json::json!({})));
    }

    #[test]
    fn names_that_whisper_only_repeats_are_heard_again_without_the_list() {
        for (says, requests) in [("Demo repo. Eva daemon. Demo-repo.", 2), ("Thank you. Thank you. Thank you. Thank you. Thank you. Thank you.", 2), ("Demo repo.", 1), ("Open the demo repo.", 1)] {
            let server = Server::start();
            server.says(says);
            let heard = hear(&server, &["en"], None).unwrap();
            let asked = server.asked();
            assert_eq!(asked.len(), requests, "{says}");
            assert_eq!(value(asked.last().unwrap(), "prompt").is_none(), requests == 2);
            assert_eq!(heard.text, if says.starts_with("Thank") { "Thank you." } else { says });
        }
    }

    #[test]
    fn names_are_cut_before_they_take_too_much_room() {
        let many = vec!["a-name-of-twenty-ones".to_string(); 60];
        let line = names(&many);
        assert!(line.len() <= HINTS && line.len() > HINTS - 30 && line.ends_with("ones."), "{line}");
        assert_eq!(names(&list(&["", " "])), "");
    }
}
