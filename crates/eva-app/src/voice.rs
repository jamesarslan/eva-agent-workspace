//! What a page of Eva and the app say to each other about speech. The page records and sends the
//! sound; the app lets macOS write it down on this Mac and sends the words back.
use std::path::Path;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde::{Deserialize, Serialize};

/// The name of the handler that a page finds in the app.
pub const HANDLER: &str = "evaVoice";
/// The event in which the page gets the answers of the app.
pub const EVENT: &str = "eva-voice";

/// What a page says. Anything else is not answered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Says {
    /// Which languages this Mac can write down. This asks the person nothing.
    Hello {},
    Start { take: String, language: String, hints: Vec<String> },
    /// `from` is the byte of the take where this piece begins, `pcm` the sound in base64.
    Sound { take: String, from: u64, pcm: String },
    End { take: String },
    Cancel { take: String },
    /// Let macOS download a language that it can write down but does not have on this Mac.
    Fetch { language: String },
    StopFetch { language: String },
    /// Open the page of System Settings where the person allows it.
    Settings { of: Permission },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Microphone,
    Speech,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    On = 1,
    Off,
    NotAsked,
}

/// What the app tells the page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum Tells {
    /// `languages` are the ones of the system, the preferred one first. `ready` are those that
    /// macOS writes down on this Mac itself.
    /// It can download the ones in `can_fetch`. Without `speech` it needs no permission for that.
    Hello {
        languages: Vec<String>,
        ready: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        can_fetch: Vec<String>,
        microphone: State,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speech: Option<State>,
    },
    Started { take: String },
    /// `committed` stays and only grows, `live` may still change.
    Words {
        take: String,
        committed: String,
        live: String,
        #[serde(rename = "final")]
        last: bool,
    },
    Trouble { take: String, why: Why },
    /// The download of a language. Before the app says that it is ready, it says hello again.
    Fetch { language: String, state: Fetch, percent: u8 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fetch {
    Running,
    Ready,
    Failed,
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// The person or macOS said no.
    NotAllowed,
    /// This Mac cannot write down that language itself.
    Language,
    /// The recogniser does not answer.
    Away,
}

/// What `eva-app permissions` answers when it is asked for all of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Permissions {
    pub notifications: State,
    pub microphone: State,
    /// Only where macOS asks for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speech: Option<State>,
}

/// Turns sound into words on this Mac and nowhere else. Tests put their own here.
pub trait Recogniser {
    /// Whether it needs no server for this language, such as `en-US`.
    fn knows(&self, language: &str) -> bool;
    /// Begin a take. Its words come later, as [`Tells`].
    fn start(&mut self, take: &str, language: &str, hints: &[String]) -> Result<(), Why>;
    fn sound(&mut self, samples: &[i16]);
    fn end(&mut self);
    fn cancel(&mut self);
}

impl<R: Recogniser + ?Sized> Recogniser for Box<R> {
    fn knows(&self, language: &str) -> bool {
        (**self).knows(language)
    }
    fn start(&mut self, take: &str, language: &str, hints: &[String]) -> Result<(), Why> {
        (**self).start(take, language, hints)
    }
    fn sound(&mut self, samples: &[i16]) {
        (**self).sound(samples);
    }
    fn end(&mut self) {
        (**self).end();
    }
    fn cancel(&mut self) {
        (**self).cancel();
    }
}

/// Whether an error of macOS only says that a part is over. Nobody spoke, or it ended by itself
/// after it had written something down.
pub fn only_ends(domain: &str, code: isize, words: bool) -> bool {
    words || (domain == "kAFAssistantErrorDomain" && code == 1110)
}

/// The way for the words of the app into a page.
pub fn tell_script(told: &Tells) -> String {
    let detail = serde_json::to_string(told).unwrap_or_default();
    format!("dispatchEvent(new CustomEvent({EVENT:?},{{detail:{detail}}}))")
}

// ---------------------------------------------------------------------------
// Who gets the microphone
// ---------------------------------------------------------------------------

/// The last press of a key or the mouse in the app. Which key it was is not kept.
#[derive(Clone, Copy, Debug)]
pub struct Pressed {
    /// The number that macOS gives the window.
    pub window: isize,
    pub at: Instant,
    /// macOS had not asked the person for the microphone yet.
    pub not_asked: bool,
}

/// A page asks for the microphone, the camera or both.
#[derive(Clone, Copy, Debug)]
pub struct Wants {
    pub microphone_alone: bool,
    pub main_frame: bool,
    /// The page is one of the Eva that this window shows.
    pub own_origin: bool,
    pub window: isize,
}

/// A page listens only after a press in its own window. The first time macOS puts its question
/// before this one, and the person may take a while to answer it.
pub fn may_listen(wants: Wants, last: Option<Pressed>, now: Instant) -> bool {
    let Some(last) = last else { return false };
    let long = if last.not_asked { Duration::from_secs(120) } else { JUST_NOW };
    wants.microphone_alone && wants.main_frame && wants.own_origin && last.window == wants.window && now.saturating_duration_since(last.at) <= long
}

/// macOS downloads a language only right after a press in the window that asks for it. No question of
/// macOS comes before that.
pub fn may_fetch(window: isize, last: Option<Pressed>, now: Instant) -> bool {
    last.is_some_and(|last| last.window == window && now.saturating_duration_since(last.at) <= JUST_NOW)
}

const JUST_NOW: Duration = Duration::from_secs(10);

// ---------------------------------------------------------------------------
// One take
// ---------------------------------------------------------------------------

/// One take of one page. A piece that comes twice is heard once.
pub struct Take<R> {
    pub id: String,
    engine: R,
    /// The byte that comes next.
    next: u64,
}

impl<R: Recogniser> Take<R> {
    pub fn start(mut engine: R, id: &str, language: &str, hints: &[String]) -> Result<Self, Why> {
        if !engine.knows(language) {
            return Err(Why::Language);
        }
        let hints: Vec<_> = hints.iter().filter(|hint| !hint.is_empty() && hint.chars().count() <= HINT_LETTERS).take(MOST_HINTS).cloned().collect();
        engine.start(id, language, &hints)?;
        Ok(Self { id: id.into(), engine, next: 0 })
    }

    /// Sound that fits to nothing before it is left out: the page sends in order.
    pub fn sound(&mut self, from: u64, pcm: &str) {
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(pcm) else { return };
        let end = from + bytes.len() as u64;
        let whole = bytes.len() <= MOST_BYTES && bytes.len() % 2 == 0 && from % 2 == 0;
        if !whole || from > self.next || end <= self.next || end > MOST_SOUND {
            return;
        }
        let new = &bytes[(self.next - from) as usize..];
        self.next = end;
        self.engine.sound(&new.chunks_exact(2).map(|two| i16::from_le_bytes([two[0], two[1]])).collect::<Vec<_>>());
    }

    pub fn end(&mut self) {
        self.engine.end();
    }

    pub fn cancel(&mut self) {
        self.engine.cancel();
    }
}

/// The takes of all pages. Only the newest one listens.
pub struct Takes<P, R>(Vec<(P, Take<R>)>);

impl<P, R> Default for Takes<P, R> {
    fn default() -> Self {
        Self(vec![])
    }
}

impl<P: PartialEq, R: Recogniser> Takes<P, R> {
    /// A new take ends the ones before it. Their words still come, also those of the same page: a person
    /// speaks on while the last sentence is written down.
    pub fn begin(&mut self, page: P, start: impl FnOnce() -> Result<Take<R>, Why>) -> Result<(), Why> {
        self.0.iter_mut().for_each(|(_, take)| take.end());
        self.0.push((page, start()?));
        Ok(())
    }

    pub fn of(&mut self, page: &P, id: &str) -> Option<&mut Take<R>> {
        self.0.iter_mut().find(|(one, take)| one == page && take.id == id).map(|(_, take)| take)
    }

    /// This take is over or called off.
    pub fn end(&mut self, page: &P, id: &str) {
        self.0.retain(|(one, take)| one != page || take.id != id);
    }

    /// The page is gone, and what it said goes with it.
    pub fn leave(&mut self, page: &P) {
        self.0.retain(|(one, _)| one != page);
    }
}

const MOST_BYTES: usize = 48_000;
/// Ten minutes.
const MOST_SOUND: u64 = 600 * 2 * RATE as u64;
const MOST_HINTS: usize = 60;
const HINT_LETTERS: usize = 40;

/// The sounds in one second.
pub const RATE: usize = 16_000;

// ---------------------------------------------------------------------------
// The words of the recogniser of macOS 13 to 15
// ---------------------------------------------------------------------------

/// macOS writes down about a minute in one go, so a long take is several parts, one after the
/// other. Inside a part it may begin again after a pause and then tells only what came since.
#[derive(Debug, Default)]
pub struct Heard {
    /// The words of the parts that are over.
    before: String,
    stays: String,
    live: String,
}

impl Heard {
    /// `pause`: macOS says that these words are complete.
    pub fn words(&mut self, text: &str, pause: bool) {
        let text = after(&self.stays, text.trim());
        if begins_again(&self.live, &text) {
            self.stay();
        }
        self.live = text;
        if pause {
            self.stay();
        }
    }

    /// Whether this part has words.
    pub fn has_words(&self) -> bool {
        !self.stays.is_empty() || !self.live.is_empty()
    }

    pub fn part_ends(&mut self) {
        self.stay();
        self.before = joined(&self.before, &std::mem::take(&mut self.stays));
    }

    /// The words that stay, and those that may still change.
    pub fn told(&self) -> (String, String) {
        (joined(&self.before, &self.stays), self.live.clone())
    }

    fn stay(&mut self) {
        self.stays = joined(&self.stays, &std::mem::take(&mut self.live));
    }
}

fn joined(one: &str, two: &str) -> String {
    [one, two].into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>().join(" ")
}

/// A word without its capital letter and the signs around it.
fn bare(word: &str) -> String {
    word.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()
}

/// `text` without the words that stay already, for a macOS that tells them again. It may have
/// changed one in three by then.
fn after(stays: &str, text: &str) -> String {
    let (before, now): (Vec<_>, Vec<_>) = (stays.split_whitespace().collect(), text.split_whitespace().collect());
    if before.is_empty() || now.len() < before.len() {
        return text.into();
    }
    let same = before.iter().zip(&now).filter(|(before, now)| bare(before) == bare(now)).count();
    let again = same == before.len() || (before.len() >= 3 && same * 3 >= before.len() * 2);
    if again { now[before.len()..].join(" ") } else { text.into() }
}

/// Much shorter than before: macOS threw nothing away, it began again after a pause.
fn begins_again(before: &str, now: &str) -> bool {
    let (long, short) = (before.split_whitespace().count(), now.split_whitespace().count());
    let first = |text: &str| bare(text.split_whitespace().next().unwrap_or_default());
    let (a, b) = (first(before), first(now));
    long > 0 && short * 2 <= long && (long >= 4 || short == 0 || !(a.starts_with(&b) || b.starts_with(&a)))
}

/// When the next part begins: in a pause, or shortly before macOS ends this one by itself.
pub fn next_part(samples: usize, quiet: bool) -> bool {
    samples >= RATE * 55 || (quiet && samples >= RATE * 40)
}

/// Whether nobody speaks in this piece.
pub fn is_quiet(samples: &[i16]) -> bool {
    let sum: f64 = samples.iter().map(|one| f64::from(*one).powi(2)).sum();
    (sum / samples.len().max(1) as f64).sqrt() < 330.0
}

// ---------------------------------------------------------------------------
// `eva-app hear`
// ---------------------------------------------------------------------------

/// What `eva-app hear` reads: one file with speech.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hear {
    pub file: String,
    pub language: String,
    #[serde(default)]
    pub hints: Vec<String>,
}

/// Its answer. The times count from the start and from the end of the sound.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HeardFile {
    pub text: String,
    pub first_ms: u64,
    pub final_ms: u64,
}

/// The sound of a WAV file as the page would send it: 16 bit, one channel, 16,000 times a second.
pub fn wav(file: &Path) -> Result<Vec<i16>, String> {
    let bytes = std::fs::read(file).map_err(|why| format!("{}: {why}", file.display()))?;
    samples(&bytes).ok_or_else(|| "This needs a WAV file with 16 bit, one channel and 16,000 Hz. Make one with: afconvert -f WAVE -d LEI16@16000 -c 1 IN OUT.wav".into())
}

fn samples(bytes: &[u8]) -> Option<Vec<i16>> {
    if bytes.get(..4)? != b"RIFF" || bytes.get(8..12)? != b"WAVE" {
        return None;
    }
    let (mut at, mut fits) = (12, false);
    loop {
        let size = u32::from_le_bytes(bytes.get(at + 4..at + 8)?.try_into().ok()?) as usize;
        let body = bytes.get(at + 8..)?;
        match &bytes[at..at + 4] {
            // PCM, one channel, 16,000 Hz, 16 bit.
            b"fmt " => fits = body.get(..2)? == [1, 0] && body.get(2..8)? == [1, 0, 0x80, 0x3e, 0, 0] && body.get(14..16)? == [16, 0],
            b"data" => {
                let body = &body[..size.min(body.len())];
                return fits.then(|| body.chunks_exact(2).map(|two| i16::from_le_bytes([two[0], two[1]])).collect());
            }
            _ => {}
        }
        at += 8 + size + size % 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn the_examples_are_what_the_page_and_the_app_say() {
        let all: Value = serde_json::from_str(include_str!("../../eva-voice/fixtures/app.json")).unwrap();
        for example in all["page"].as_array().unwrap() {
            let said: Says = serde_json::from_value(example.clone()).unwrap();
            assert_eq!(&serde_json::to_value(said).unwrap(), example);
        }
        for example in all["app"].as_array().unwrap() {
            let told: Tells = serde_json::from_value(example.clone()).unwrap();
            assert_eq!(&serde_json::to_value(told).unwrap(), example);
        }
        for example in all["refused"].as_array().unwrap() {
            assert!(serde_json::from_value::<Says>(example.clone()).is_err(), "{example}");
        }
        let state: Permissions = serde_json::from_value(all["permissions"].clone()).unwrap();
        assert_eq!(serde_json::to_value(state).unwrap(), all["permissions"]);
    }
    #[test]
    fn words_reach_the_page_as_data_and_not_as_a_script() {
        let told = Tells::Words { take: "a1".into(), committed: "\"});alert(1)//".into(), live: String::new(), last: true };
        let script = tell_script(&told);
        assert!(script.starts_with(r#"dispatchEvent(new CustomEvent("eva-voice",{detail:{"is":"words""#), "{script}");
        assert!(script.contains(r#""committed":"\"});alert(1)//""#), "{script}");
    }

    #[test]
    fn only_a_press_in_the_same_window_opens_the_microphone() {
        let start = Instant::now();
        let good = Wants { microphone_alone: true, main_frame: true, own_origin: true, window: 7 };
        let press = |not_asked| Some(Pressed { window: 7, at: start, not_asked });
        let after = |seconds| start + Duration::from_secs(seconds);
        for (what, wants, last, now, may) in [
            ("a press just now", good, press(false), after(1), true),
            ("ten seconds later", good, press(false), after(10), true),
            ("eleven seconds later", good, press(false), after(11), false),
            ("while macOS asked for the first time", good, press(true), after(110), true),
            ("long after the first question", good, press(true), after(121), false),
            ("nobody pressed anything", good, None, after(0), false),
            ("the press was in another window", Wants { window: 8, ..good }, press(false), after(1), false),
            ("the camera too", Wants { microphone_alone: false, ..good }, press(false), after(1), false),
            ("a frame inside the page", Wants { main_frame: false, ..good }, press(false), after(1), false),
            ("the page of somebody else", Wants { own_origin: false, ..good }, press(true), after(1), false),
        ] {
            assert_eq!(may_listen(wants, last, now), may, "{what}");
        }
    }

    #[test]
    fn a_language_is_downloaded_only_right_after_a_press_in_the_same_window() {
        let start = Instant::now();
        let press = |not_asked| Some(Pressed { window: 7, at: start, not_asked });
        for (window, last, seconds, may) in [
            (7, press(false), 1, true),
            (7, press(false), 11, false),
            (7, press(true), 10, true),
            (7, press(true), 11, false),
            (8, press(false), 1, false),
            (7, None, 0, false),
        ] {
            assert_eq!(may_fetch(window, last, start + Duration::from_secs(seconds)), may, "window {window}, {last:?}, after {seconds} s");
        }
    }

    #[derive(Clone, Default)]
    struct Fake(Rc<RefCell<Vec<String>>>);

    impl Recogniser for Fake {
        fn knows(&self, language: &str) -> bool {
            language == "en-US"
        }
        fn start(&mut self, take: &str, language: &str, hints: &[String]) -> Result<(), Why> {
            self.0.borrow_mut().push(format!("start {take} {language} {}", hints.join(",")));
            Ok(())
        }
        fn sound(&mut self, samples: &[i16]) {
            self.0.borrow_mut().push(format!("{samples:?}"));
        }
        fn end(&mut self) {
            self.0.borrow_mut().push("end".into());
        }
        fn cancel(&mut self) {
            self.0.borrow_mut().push("cancel".into());
        }
    }

    #[test]
    fn who_speaks_on_at_once_still_gets_the_words_of_the_take_before() {
        let fake = Fake::default();
        let mut takes = Takes::default();
        let begin = |takes: &mut Takes<u8, Fake>, page, id| takes.begin(page, || Take::start(fake.clone(), id, "en-US", &[]));
        begin(&mut takes, 1, "a1").unwrap();
        begin(&mut takes, 1, "a2").unwrap();
        begin(&mut takes, 2, "b1").unwrap();
        assert_eq!(*fake.0.borrow(), ["start a1 en-US ", "end", "start a2 en-US ", "end", "end", "start b1 en-US "]);
        assert!(takes.of(&1, "a1").is_some() && takes.of(&1, "a2").is_some(), "the words of a take before are lost");
        assert!(takes.of(&2, "a1").is_none(), "a page reaches the take of another one");
        takes.end(&2, "a1");
        takes.end(&1, "a1");
        assert!(takes.of(&1, "a1").is_none() && takes.of(&1, "a2").is_some());
        takes.leave(&1);
        assert!(takes.of(&1, "a2").is_none() && takes.of(&2, "b1").is_some());
    }

    #[test]
    fn a_take_hears_each_sound_once_and_in_order() {
        let fake = Fake::default();
        let hints = ["demo-repo".to_owned(), "x".repeat(41), String::new()];
        assert_eq!(Take::start(fake.clone(), "a1", "sv-SE", &hints).err(), Some(Why::Language), "macOS would send Swedish to a server");
        let mut take = Take::start(fake.clone(), "a1", "en-US", &hints).unwrap();
        let pcm = |samples: &[i16]| base64::engine::general_purpose::STANDARD.encode(samples.iter().flat_map(|one| one.to_le_bytes()).collect::<Vec<_>>());
        take.sound(0, &pcm(&[1, 2]));
        take.sound(0, &pcm(&[1, 2]));
        take.sound(2, &pcm(&[2, -3]));
        take.sound(100, &pcm(&[9]));
        take.sound(6, "no sound");
        take.sound(6, &pcm(&[4]));
        take.end();
        take.cancel();
        assert_eq!(*fake.0.borrow(), ["start a1 en-US demo-repo", "[1, 2]", "[-3]", "[4]", "end", "cancel"]);
    }

    fn pair(stays: &str, live: &str) -> (String, String) {
        (stays.into(), live.into())
    }

    #[test]
    fn words_before_a_pause_stay_when_macos_begins_again() {
        let mut heard = Heard::default();
        for text in ["Open", "Open the", "Open the demo project"] {
            heard.words(text, false);
        }
        assert_eq!(heard.told(), pair("", "Open the demo project"));
        heard.words("Run", false);
        assert_eq!(heard.told(), pair("Open the demo project", "Run"));
        heard.words("Run the tests", false);
        // A word that changes is no new beginning.
        heard.words("Run a test", false);
        assert_eq!(heard.told(), pair("Open the demo project", "Run a test"));
        heard.part_ends();
        assert_eq!(heard.told(), pair("Open the demo project Run a test", ""));
    }

    #[test]
    fn words_that_macos_tells_again_count_once() {
        let mut heard = Heard::default();
        heard.words("Open the demo project.", true);
        assert_eq!(heard.told(), pair("Open the demo project.", ""));
        heard.words("Open the demo projects and run", false);
        assert_eq!(heard.told(), pair("Open the demo project.", "and run"));
        heard.words("Open the demo project, and run the tests.", true);
        assert_eq!(heard.told(), pair("Open the demo project. and run the tests.", ""));
        // The last answer can be empty. Nothing is lost by it.
        heard.words("Thanks a lot", false);
        heard.words("", true);
        assert_eq!(heard.told().0, "Open the demo project. and run the tests. Thanks a lot");
    }

    #[test]
    fn a_new_part_may_begin_with_the_words_of_the_one_before() {
        let mut heard = Heard::default();
        heard.words("Yes please", true);
        assert!(heard.has_words());
        heard.part_ends();
        assert!(!heard.has_words());
        heard.words("Yes please", false);
        assert_eq!(heard.told(), pair("Yes please", "Yes please"));
    }

    #[test]
    fn a_new_part_begins_in_a_pause_before_macos_ends_the_old_one() {
        assert!(!next_part(RATE * 39, true) && next_part(RATE * 40, true));
        assert!(!next_part(RATE * 54, false) && next_part(RATE * 55, false));
        assert!(is_quiet(&[0; 800]) && is_quiet(&[]) && is_quiet(&[200, -200].repeat(400)));
        assert!(!is_quiet(&[3000, -3000].repeat(400)));
    }

    #[test]
    fn silence_is_no_trouble() {
        assert!(only_ends("kAFAssistantErrorDomain", 1110, false), "nobody spoke");
        assert!(only_ends("kLSRErrorDomain", 300, true), "macOS ended after a minute");
        assert!(!only_ends("kLSRErrorDomain", 1110, false) && !only_ends("kAFAssistantErrorDomain", 1101, false));
    }

    #[test]
    fn a_file_to_hear_must_be_what_a_page_would_send() {
        let head = |rate: u32| {
            let mut file = b"RIFF\0\0\0\0WAVELIST\x03\0\0\0abc\0fmt \x10\0\0\0\x01\0\x01\0".to_vec();
            file.extend(rate.to_le_bytes());
            file.extend((rate * 2).to_le_bytes());
            file.extend(b"\x02\0\x10\0data\x04\0\0\0\x01\0\xff\xff");
            file
        };
        assert_eq!(samples(&head(16_000)), Some(vec![1, -1]));
        assert_eq!(samples(&head(48_000)), None);
        assert_eq!(samples(b"RIFF"), None);
        assert!(serde_json::from_str::<Hear>(r#"{"file":"/tmp/a.wav","language":"en-US"}"#).unwrap().hints.is_empty());
    }
}
