//! `eva voice`: whether this Eva can write down speech, its setup and languages, and how fast and
//! how right it is. Everything goes through the running Eva, as it does for her pages.
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use clap::{Args, Subcommand};
use eva_voice::measure::{self, Clip, Row, Spread, Try};
use eva_voice::sound::{bytes, read_wav};
use eva_voice::wire::{self, NewTake, Progress, Refusal, Said, SetupState, Status, Words};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};

use crate::daemon_client::{DaemonClient, DaemonError};
use crate::{confirm_yes_no, emit_error, print_json, Style};

#[derive(Args)]
#[command(about = "Set up speaking into the message box, and measure it")]
pub(crate) struct VoiceArgs {
    #[command(subcommand)]
    action: Option<Action>,
}

impl VoiceArgs {
    /// Whether this command changes Eva's speech settings (`setup` refuses itself).
    pub(crate) fn changes(&self) -> bool {
        matches!(&self.action, Some(Action::Languages { codes }) if !codes.is_empty())
    }
}

#[derive(Subcommand)]
enum Action {
    /// Download what this computer needs to write down speech.
    Setup {
        /// Do not ask before the download.
        #[arg(long, short)]
        yes: bool,
    },

    /// Show or choose the languages you speak, such as: eva voice languages en sv.
    Languages {
        /// One to five language codes.
        codes: Vec<String>,
    },

    /// Write down a WAV file, sent as fast as somebody speaks, and show how long it took.
    Try {
        file: PathBuf,
        /// The languages that may be spoken. Your own when left out.
        #[arg(long, value_delimiter = ',', value_name = "CODES")]
        languages: Vec<String>,
    },

    /// Write down many WAV files and count the wrong words.
    Measure {
        /// One recording on each line: its WAV file, a tab, the language, a tab and the spoken text.
        list: PathBuf,
        /// The languages that may be spoken. Only that of the recording when left out.
        #[arg(long, value_delimiter = ',', value_name = "CODES")]
        languages: Vec<String>,
    },
}

/// The requests of `eva voice`, so that tests can answer them without a daemon.
trait Api {
    fn ask(&self, method: &str, path: &str, body: Option<&Value>) -> Result<(u16, Value), DaemonError>;
    fn post(&self, path: &str, body: &[u8]) -> Result<(u16, Value), DaemonError>;
}

/// The end of a take answers within a minute.
const LIMIT: Duration = Duration::from_secs(70);

impl Api for DaemonClient {
    fn ask(&self, method: &str, path: &str, body: Option<&Value>) -> Result<(u16, Value), DaemonError> {
        self.request_value(method, path, body)
    }

    fn post(&self, path: &str, body: &[u8]) -> Result<(u16, Value), DaemonError> {
        self.post_bytes(path, body, LIMIT)
    }
}

const TOO_OLD: &str = "This Eva is too old for `eva voice`. Update Eva (`eva update`) and start it again.";
const BY_A_PERSON: &str = "Setting up speech installs a program, so it needs a person at this computer. Open a terminal yourself and run: eva voice setup";
/// A page sends its sound this often.
const PIECE: Duration = Duration::from_millis(300);

/// Why a command ends early, and its exit code.
#[derive(Debug, PartialEq)]
struct Trouble(String, u8);

impl From<String> for Trouble {
    fn from(why: String) -> Self {
        Self(why, 1)
    }
}

fn read<T: DeserializeOwned>(answer: Result<(u16, Value), DaemonError>) -> Result<T, String> {
    let (status, body) = answer.map_err(|e| e.user_message())?;
    if (200..300).contains(&status) {
        return serde_json::from_value(body).map_err(|_| TOO_OLD.into());
    }
    match serde_json::from_value::<Refusal>(body) {
        Ok(refusal) => Err(refusal.error),
        Err(_) if status == 401 => Err(DaemonError::Unauthorized.user_message()),
        Err(_) if status == 404 => Err(TOO_OLD.into()),
        Err(_) => Err(DaemonError::HttpStatus { status, message: String::new() }.user_message()),
    }
}

fn megabytes(bytes: u64) -> u64 {
    bytes.div_ceil(1_000_000)
}

fn describe(now: &Status) -> String {
    let mut lines = Vec::new();
    if now.ready {
        let when = match now.words {
            Words::Live => "The words appear while you speak.",
            Words::End => "The words appear a few seconds after you stop.",
        };
        lines.push(format!("Eva writes down what you say on {}. {when}", now.computer));
    }
    match &now.setup {
        Some(setup) if setup.state == SetupState::Running => {
            lines.push(format!("The setup is running: {} of {} MB are here.", setup.done / 1_000_000, megabytes(setup.bytes)));
        }
        Some(setup) => {
            // A download that failed, or a speech server of the person that is away.
            if !setup.why.is_empty() {
                lines.push(setup.why.clone());
            }
            let what = if setup.better { "Eva hears English better with another speech model" } else if now.ready { "A better speech model for your languages is missing" } else { "Speaking needs a speech model" };
            lines.push(format!("{what} on {}: {} MB, once. Get it with: eva voice setup", now.computer, megabytes(setup.bytes - setup.done)));
        }
        None if now.ready => {}
        None if cfg!(target_os = "macos") => lines.push("Eva cannot write down speech yet. On a Mac she needs Homebrew for it (https://brew.sh). Then run: eva voice setup".into()),
        None => lines.push("Eva cannot write down speech on this computer yet. Start a whisper.cpp server and set its address as speech_url under [recordings].".into()),
    }
    lines.push(if now.languages.is_empty() {
        "Languages: those of your browser. Choose with: eva voice languages en sv".into()
    } else {
        format!("Languages: {}", now.languages.join(", "))
    });
    lines.join("\n")
}

fn status(api: &dyn Api) -> Result<Status, String> {
    read(api.ask("GET", wire::STATUS, None))
}

/// Ask first, start it and wait. The setup goes on in Eva when this command is stopped.
fn set_up(api: &dyn Api, yes: bool, wait: Duration, ask: &mut dyn FnMut(&str) -> Result<bool, Trouble>, note: &mut dyn FnMut(&str)) -> Result<Status, Trouble> {
    let mut now = status(api)?;
    let Some(setup) = now.setup.clone() else { return Ok(now) };
    if setup.state != SetupState::Running {
        let question = format!(
            "Eva downloads {} MB from the makers of whisper.cpp and transcribe.cpp (github.com and huggingface.co){} to write down speech on {}. Go on? [y/N] ",
            megabytes(setup.bytes - setup.done),
            if cfg!(target_os = "macos") { " and may run: brew install whisper-cpp," } else { "" },
            now.computer
        );
        if !yes && !ask(&question)? {
            return Err(Trouble("Nothing was changed.".into(), 1));
        }
        now = read(api.ask("POST", wire::SETUP, Some(&json!({}))))?;
    }
    while let Some(setup) = now.setup.as_ref().filter(|setup| setup.state == SetupState::Running) {
        note(&format!("{} of {} MB", setup.done / 1_000_000, megabytes(setup.bytes)));
        thread::sleep(wait);
        now = status(api)?;
    }
    match &now.setup {
        Some(setup) if setup.state == SetupState::Failed => Err(Trouble(setup.why.clone(), 1)),
        Some(_) if !now.ready => Err(Trouble("The setup was stopped. Run `eva voice setup` again to go on.".into(), 1)),
        _ => Ok(now),
    }
}

/// What one recording became.
#[derive(Debug, Serialize)]
struct Heard {
    text: String,
    language: String,
    /// From the start of the speech to the first words.
    first_ms: Option<u64>,
    /// From the end of the recording to the text.
    final_ms: u64,
}

/// Send a recording as a page does: a piece each 300 ms, at the pace of speech.
fn hear(api: &dyn Api, sound: &[i16], languages: &[String], pace: Duration) -> Result<Heard, String> {
    let asked = json!(NewTake { languages: languages.to_vec(), hints: Vec::new() });
    let take: wire::Take = read(api.ask("POST", wire::TAKES, Some(&asked)))?;
    let path = |route: &str| route.replace("{id}", &take.id);
    let (raw, begins) = (bytes(sound), measure::begins(sound));
    let (start, piece) = (Instant::now(), PIECE.as_millis() as usize * 32);
    let (mut from, mut first) = (0, None);
    while from < raw.len() {
        let to = (from + piece).min(raw.len());
        // A piece can only be sent once it was spoken.
        let spoken = pace.mul_f64((to - from) as f64 / piece as f64) + pace.mul_f64(from as f64 / piece as f64);
        thread::sleep(spoken.saturating_sub(start.elapsed()));
        let now: Progress = read(api.post(&format!("{}?from={from}", path(wire::SOUND)), &raw[from..to]))?;
        if first.is_none() && !(now.committed.is_empty() && now.live.is_empty()) {
            first = Some(start.elapsed().saturating_sub(begins));
        }
        from = to;
    }
    let ended = Instant::now();
    let said: Said = read(api.post(&path(wire::END), b"{}"))?;
    let ms = |time: Duration| time.as_millis() as u64;
    Ok(Heard { text: said.text, language: said.language, first_ms: first.map(ms), final_ms: ms(ended.elapsed()) })
}

fn sound_of(file: &Path) -> Result<Vec<i16>, String> {
    let raw = std::fs::read(file).map_err(|e| format!("Could not read {}: {e}", file.display()))?;
    let sound = read_wav(&raw).map_err(|e| format!("{}: {e}", file.display()))?;
    if sound.len() as u64 > u64::from(wire::SECONDS * eva_voice::engine::RATE) {
        return Err(format!("{}: Ten minutes is the most in one go.", file.display()));
    }
    Ok(sound)
}

#[derive(Debug, Serialize)]
struct Measured {
    languages: Vec<Row>,
    recordings: Vec<Value>,
}

fn measure_all(api: &dyn Api, clips: &[Clip], folder: &Path, languages: &[String], pace: Duration, note: &mut dyn FnMut(&str)) -> Result<Measured, String> {
    let (mut tries, mut recordings) = (Vec::new(), Vec::new());
    for (n, clip) in clips.iter().enumerate() {
        note(&format!("{} of {}", n + 1, clips.len()));
        let sound = sound_of(&folder.join(&clip.file))?;
        let own = [clip.language.clone()];
        let heard = hear(api, &sound, if languages.is_empty() { &own } else { languages }, pace)?;
        let (wrong, words) = measure::wrong(&clip.text, &heard.text, &clip.language);
        let other = eva_voice::languages::for_whisper(&heard.language) != eva_voice::languages::for_whisper(&clip.language) && !heard.text.is_empty();
        tries.push(Try { language: clip.language.clone(), first: heard.first_ms.map(Duration::from_millis), last: Duration::from_millis(heard.final_ms), wrong, words, other });
        recordings.push(json!({"file": clip.file, "language": clip.language, "seconds": sound.len() as f64 / 16_000.0, "wrong": wrong, "words": words, "heard": heard}));
    }
    Ok(Measured { languages: measure::rows(&tries), recordings })
}

fn table(rows: &[Row]) -> String {
    let time = |spread: Option<Spread>| {
        let seconds = |ms: u64| format!("{:.2}", ms as f64 / 1000.0);
        spread.map_or(["-".to_string(), "-".to_string()], |s| [seconds(s.middle), seconds(s.worst)])
    };
    let mut lines = vec!["language  recordings  first words (s): usual  worst  text (s): usual  worst  wrong words of 100  other language".to_string()];
    for row in rows {
        let ([first, first_worst], [last, last_worst]) = (time(row.first_ms), time(row.final_ms));
        lines.push(format!(
            "{:<8}  {:>10}  {first:>22}  {first_worst:>5}  {last:>15}  {last_worst:>5}  {:>18.1}  {:>14}",
            row.language, row.clips, row.wrong_per_hundred, row.other_language
        ));
    }
    lines.join("\n")
}

/// For `eva batteries`: what is there, getting what is missing after the person's yes, and one take
/// of a sound without a word, which shows that the engine answers.
pub(crate) fn now(data: &Path) -> Result<Status, String> {
    status(&crate::memory_tools::connect(data).map_err(|e| e.user_message())?)
}

/// Ask the running Eva of `data` to stop its speech helpers before removing speech files.
/// Returns `Ok(true)` when Eva stopped them, `Ok(false)` when no Eva of this folder is holding
/// them, or `Err` naming `eva service stop` when a running Eva still holds a speech helper.
pub(crate) fn stop(data: &Path) -> Result<bool, String> {
    let api = match crate::memory_tools::connect(data) {
        Ok(api) => api,
        Err(DaemonError::NotRunning(_) | DaemonError::OtherCopy(_) | DaemonError::Config(_)) => return Ok(false),
        Err(other) => return Err(other.user_message()),
    };
    match api.request_here("DELETE", wire::STATUS, &[], None) {
        Ok((200..=299, _)) => Ok(true),
        _ => {
            let held = ["speech.json", "speech-english.json"].iter().any(|name| data.join("run").join(name).exists());
            if held {
                Err("The running Eva still holds the speech helper. Stop Eva first with `eva service stop`, then run `eva batteries remove voice` again.".into())
            } else {
                Ok(false)
            }
        }
    }
}

pub(crate) fn get(data: &Path) -> Result<(), String> {
    let api = DaemonClient::connect_to(data).map_err(|e| e.user_message())?;
    set_up(&api, true, Duration::from_secs(1), &mut |_| Ok(true), &mut |_| ()).map(drop).map_err(|Trouble(why, _)| why)
}

pub(crate) fn try_once(data: &Path) -> Result<u64, String> {
    let api = DaemonClient::connect_to(data).map_err(|e| e.user_message())?;
    let tone: Vec<i16> = (0..32_000).map(|at| ((at as f32 * 0.17).sin() * 4_000.0) as i16).collect();
    hear(&api, &tone, &["en".to_string()], Duration::from_millis(30)).map(|heard| heard.final_ms)
}

pub(crate) fn run(args: &VoiceArgs, json: bool, style: &Style) -> io::Result<ExitCode> {
    let installs = matches!(args.action, Some(Action::Setup { .. }));
    if installs && crate::asking_off::started_by_eva() {
        return emit_error(BY_A_PERSON, json, 1);
    }
    // One line that is written again and again, for a person only.
    let shows = !json && io::stderr().is_terminal();
    let mut note = |text: &str| {
        if shows {
            let _ = write!(io::stderr(), "\r\x1b[K{}", style.dim(text));
            let _ = io::stderr().flush();
        }
    };
    let done = DaemonClient::connect_local().map_err(|e| Trouble(e.user_message(), 1)).and_then(|api| answer(&api, args, json, &mut note));
    if shows && args.action.is_some() {
        let _ = write!(io::stderr(), "\r\x1b[K");
    }
    match done {
        Ok((value, _)) if json => print_json(&value),
        Ok((_, text)) => {
            writeln!(io::stdout(), "{text}")?;
            Ok(ExitCode::SUCCESS)
        }
        Err(Trouble(why, code)) => emit_error(&why, json, code),
    }
}

/// The answer as JSON and as text.
fn answer(api: &dyn Api, args: &VoiceArgs, json: bool, note: &mut dyn FnMut(&str)) -> Result<(Value, String), Trouble> {
    match &args.action {
        None => Ok(status(api).map(|now| (json!(now), describe(&now)))?),
        Some(Action::Setup { yes }) => {
            let mut ask = |question: &str| {
                let stdin = io::stdin();
                confirm_yes_no(question, "download", stdin.is_terminal(), json, &mut stdin.lock()).map_err(|e| Trouble(e.message().into(), e.exit_code()))
            };
            set_up(api, *yes, Duration::from_secs(1), &mut ask, note).map(|now| (json!(now), describe(&now)))
        }
        Some(Action::Languages { codes }) if codes.is_empty() => {
            let now = status(api)?;
            Ok((json!({"languages": now.languages, "knows": now.knows}), languages_of(&now)))
        }
        Some(Action::Languages { codes }) => {
            let chosen: wire::Languages = read(api.ask("PUT", wire::LANGUAGES, Some(&json!({"languages": codes}))))?;
            let text = format!("Eva listens for: {}", chosen.languages.join(", "));
            Ok((json!(chosen), text))
        }
        Some(Action::Try { file, languages }) => {
            let sound = sound_of(file)?;
            let own = if languages.is_empty() { status(api)?.languages } else { languages.clone() };
            let own = if own.is_empty() { vec!["en".to_string()] } else { own };
            let heard = hear(api, &sound, &own, PIECE)?;
            let seconds = |ms: u64| format!("{:.2} s", ms as f64 / 1000.0);
            let first = heard.first_ms.map_or("No words before the end".to_string(), |ms| format!("First words after {}", seconds(ms)));
            let text = if heard.text.is_empty() { "(no speech)" } else { &heard.text };
            let text = format!("{text}\n{first}, the text {} after the end.", seconds(heard.final_ms));
            Ok((json!(heard), text))
        }
        Some(Action::Measure { list, languages }) => {
            let raw = std::fs::read_to_string(list).map_err(|e| format!("Could not read {}: {e}", list.display()))?;
            let clips = measure::clips(&raw).map_err(|line| format!("Line {line} of {} needs a file, a language and the spoken text, with tabs between them.", list.display()))?;
            if clips.is_empty() {
                return Err(format!("{} has no recordings.", list.display()).into());
            }
            let measured = measure_all(api, &clips, list.parent().unwrap_or(Path::new("")), languages, PIECE, note)?;
            Ok((json!(measured), table(&measured.languages)))
        }
    }
}

fn languages_of(now: &Status) -> String {
    let chosen = if now.languages.is_empty() { "You chose none yet, so Eva takes those of your browser.".into() } else { format!("Eva listens for: {}", now.languages.join(", ")) };
    if now.knows.is_empty() { chosen } else { format!("{chosen}\nShe knows: {}", now.knows.join(" ")) }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;

    use super::*;

    /// An Eva that answers `GET /api/voice` with these, one after the other, and writes down one
    /// word for each request with sound.
    #[derive(Default)]
    struct Fake {
        status: RefCell<VecDeque<Value>>,
        asked: RefCell<Vec<String>>,
        bytes: RefCell<usize>,
    }

    fn example(name: &str) -> Value {
        let all: Value = serde_json::from_str(include_str!("../../eva-voice/fixtures/http.json")).unwrap();
        all["status"][name].clone()
    }

    impl Fake {
        fn with(names: &[&str]) -> Self {
            Self { status: RefCell::new(names.iter().map(|name| example(name)).collect()), ..Self::default() }
        }
    }

    impl Api for Fake {
        fn ask(&self, method: &str, path: &str, body: Option<&Value>) -> Result<(u16, Value), DaemonError> {
            self.asked.borrow_mut().push(format!("{method} {path} {}", body.map(Value::to_string).unwrap_or_default()));
            Ok(match (method, path) {
                (_, wire::TAKES) => (200, json!({"id": "7"})),
                ("PUT", _) => (400, json!({"error": "Choose one to five languages.", "code": "bad_languages"})),
                _ => {
                    let mut all = self.status.borrow_mut();
                    (200, if all.len() > 1 { all.pop_front().unwrap() } else { all[0].clone() })
                }
            })
        }

        fn post(&self, path: &str, body: &[u8]) -> Result<(u16, Value), DaemonError> {
            if path.ends_with("/end") {
                return Ok((200, json!({"text": "open the window", "language": "en", "sound_ms": 1, "took_ms": 1})));
            }
            assert_eq!(path, format!("/api/voice/takes/7/sound?from={}", self.bytes.borrow()));
            *self.bytes.borrow_mut() += body.len();
            let live = if *self.bytes.borrow() > 19_200 { "open" } else { "" };
            Ok((200, json!({"next": *self.bytes.borrow(), "committed": "", "live": live})))
        }
    }

    #[test]
    fn the_status_says_in_words_what_works_and_what_to_do() {
        let says = |name: &str| describe(&serde_json::from_value(example(name)).unwrap());
        assert_eq!(says("ready"), "Eva writes down what you say on gpu-box. The words appear while you speak.\nLanguages: en, sv");
        assert!(says("end").contains("a few seconds after you stop"));
        assert!(says("offer").contains("585 MB, once. Get it with: eva voice setup"), "{}", says("offer"));
        let mut away = example("offer");
        away["setup"]["why"] = "The speech server at gpu-box:4330 does not answer.".into();
        assert!(describe(&serde_json::from_value(away).unwrap()).starts_with("The speech server at gpu-box:4330 does not answer."));
        assert!(says("running").contains("210 of 585 MB"));
        assert!(says("failed").contains("Check the connection") && says("failed").contains("375 MB"));
        assert!(says("better").contains("Eva hears English better with another speech model on gpu-box: 1663 MB, once."), "{}", says("better"));
        assert!(says("none").contains("cannot write down speech") || says("none").contains("cannot write down speech yet"));
    }

    #[test]
    fn a_setup_asks_first_waits_and_tells_the_end() {
        let api = Fake::with(&["offer", "running", "running", "ready"]);
        let mut notes = Vec::new();
        let ready = set_up(&api, true, Duration::ZERO, &mut |_| unreachable!(), &mut |text| notes.push(text.to_string())).unwrap();
        assert!(ready.ready);
        assert_eq!(notes, ["210 of 585 MB", "210 of 585 MB"]);

        let api = Fake::with(&["offer"]);
        let mut question = String::new();
        let no = set_up(&api, false, Duration::ZERO, &mut |text| { question = text.into(); Ok(false) }, &mut |_| {});
        assert_eq!(no.unwrap_err(), Trouble("Nothing was changed.".into(), 1));
        assert!(question.contains("585 MB") && question.contains("huggingface.co"), "{question}");
        assert_eq!(api.asked.borrow().len(), 1, "a no starts nothing");

        let api = Fake::with(&["offer", "running", "failed"]);
        let failed = set_up(&api, true, Duration::ZERO, &mut |_| Ok(true), &mut |_| {});
        assert_eq!(failed.unwrap_err().0, "The download stopped. Check the connection and try again.");
        assert!(set_up(&Fake::with(&["none"]), false, Duration::ZERO, &mut |_| unreachable!(), &mut |_| {}).is_ok());
    }

    #[test]
    fn recordings_go_in_pieces_and_their_wrong_words_are_counted() {
        let folder = tempfile::tempdir().unwrap();
        let sound: Vec<i16> = (0..16_000).map(|n| [4000, -4000][n % 2]).collect();
        std::fs::write(folder.path().join("a.wav"), eva_voice::sound::wav(&sound)).unwrap();
        let clips = [Clip { file: "a.wav".into(), language: "sv".into(), text: "open that window".into() }];
        let api = Fake::default();
        let all = measure_all(&api, &clips, folder.path(), &[], Duration::from_millis(5), &mut |_| {}).unwrap();
        assert_eq!(*api.bytes.borrow(), 32_000);
        assert_eq!(api.asked.borrow()[0], r#"POST /api/voice/takes {"hints":[],"languages":["sv"]}"#);
        let row = &all.languages[0];
        assert_eq!((row.clips, row.wrong_per_hundred, row.other_language), (1, 33.3, 1));
        assert!(row.first_ms.unwrap().middle >= 15 && all.recordings[0]["heard"]["text"] == "open the window");
        let text = table(&all.languages);
        assert!(text.lines().count() == 2 && text.contains("33.3"), "{text}");
        std::fs::write(folder.path().join("a.wav"), "no sound").unwrap();
        assert!(measure_all(&api, &clips, folder.path(), &[], Duration::ZERO, &mut |_| {}).unwrap_err().contains("uncompressed"));
    }

    #[test]
    fn refusals_of_eva_are_told_in_her_words() {
        let args = VoiceArgs { action: Some(Action::Languages { codes: vec!["xx".into()] }) };
        let refused = answer(&Fake::with(&["ready"]), &args, false, &mut |_| {});
        assert_eq!(refused.unwrap_err(), Trouble("Choose one to five languages.".into(), 1));
        assert_eq!(read::<Status>(Ok((404, Value::Null))), Err(TOO_OLD.to_string()));
    }
}
