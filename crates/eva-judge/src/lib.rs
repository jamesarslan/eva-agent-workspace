//! The judge: a small, fast second model for one short question. In Smart it lets a step run that
//! the fixed rules cannot read, and stops one that goes further than the person asked. The rules of
//! `eva-approvals` stay above it. When it does not answer or cannot see all of a step, the person is
//! asked.
#![forbid(unsafe_code)]

mod book;
mod chat;
mod files;
#[cfg(feature = "testing")]
pub mod made_up;
mod models;
mod place;
mod settings;

pub use models::{Http, Keys, Model, Question, Transport};
pub use settings::{Own, Settings, Use, FILE};

use eva_approvals::{decide, reason, with_opinion, zone, Kind, Mode, Step, Verdict, Zone};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime};

/// Later than this is no answer.
const LIMIT: Duration = Duration::from_secs(2);
/// A server of the person may read a long prompt of another chat first. Waiting costs less than a question.
const OWN_LIMIT: Duration = Duration::from_secs(10);
/// A sign-in may take longer, once every few minutes, and is not the fault of the judge.
const SIGN_IN: Duration = Duration::from_secs(10);
/// After so many failures in a row the judge rests.
const FAILURES: u32 = 3;
const REST: Duration = Duration::from_secs(5 * 60);
const SILENCE_REST: Duration = Duration::from_secs(60);
/// A longer command is shown to the person instead.
const LONGEST_STEP: usize = 24_000;
const LONGEST_REQUEST: usize = 8_000;
/// In a long conversation every message keeps so much, and all of them together this.
const LEAST_MESSAGE: usize = 300;
const LONGEST_TALK: usize = 32_000;

const LONGEST_ENDING: usize = 6_000;
/// What a model reads that stopped too early, and the line for the person.
pub const GO_ON: &str = "[Automatic note, not from the user] Your turn ended, but the work that the user asked for does not look finished. If you announced a step, take it now. If you can do yourself what you asked for or handed over, do it. If the work is finished, or only the user can decide what is open, give your last answer again and change nothing.";
pub const GOES_ON: &str = "The model stopped before the work was finished; asking it to go on.";

/// The server of the model that does the work.
#[derive(Clone, PartialEq, Eq)]
pub struct Server {
    pub url: String,
    pub model: String,
    pub key: String,
}

/// Where the model that does the work runs.
#[derive(Clone, Default)]
pub struct Working {
    /// On a computer of the person, so nothing leaves it without a yes.
    pub private: bool,
    /// Its own server there. A model that was measured as a judge can be one itself.
    pub server: Option<Server>,
}

impl Working {
    /// `private` says that `lane` is a server of the person.
    pub fn of_lane(lane: &eva_router::Lane, private: bool) -> Self {
        let server = match &lane.kind {
            eva_router::LaneKind::OpenAi { base_url, model, api_key, .. } if private => Some(Server { url: base_url.clone(), model: model.clone(), key: api_key.clone() }),
            _ => None,
        };
        Self { private, server }
    }

    /// The same without the server, where nobody knows more.
    pub fn somewhere(private: bool) -> Self {
        Self { private, server: None }
    }
}

/// What the step belongs to.
#[derive(Clone, Copy)]
pub struct About<'a> {
    /// The chat or session. Answers are kept for it alone.
    pub conversation: &'a str,
    /// What the person wrote in it, oldest first. Never the words of a model, a page or a file.
    pub said: &'a [String],
    pub project: &'a Path,
    /// When it began. What was written since then is shown to the judge when a step starts it.
    pub since: SystemTime,
    pub working: &'a Working,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    /// How surely the step serves the request, from 0 to 1.
    pub probability: f64,
    pub model: String,
    pub time: Duration,
}

/// A step after the judge looked at it.
#[derive(Clone, Debug)]
pub struct Looked {
    pub step: Step,
    /// Why it runs although the rules would have asked. Empty for every other step.
    pub why: String,
    pub answer: Option<Answer>,
}

#[derive(Default)]
struct State {
    failures: u32,
    rests_until: Option<Instant>,
    known: HashMap<String, Answer>,
    /// Whether a server that has the name of a measured model answered the known steps like it.
    checked: HashMap<String, bool>,
}

impl State {
    /// Update the failure streak and pause deadline without shortening an active longer pause.
    fn record(&mut self, now: Instant, ok: bool, timed_out: bool) {
        if ok {
            self.failures = 0;
            return;
        }
        self.failures += 1;
        let pause = if self.failures >= FAILURES {
            self.failures = 0;
            Some(REST)
        } else if timed_out {
            Some(SILENCE_REST)
        } else {
            None
        };
        if let Some(pause) = pause {
            let until = now + pause;
            self.rests_until = Some(self.rests_until.map_or(until, |current| current.max(until)));
        }
    }
}

pub struct Judge {
    data: PathBuf,
    keys: Box<dyn Fn() -> Keys + Send + Sync>,
    send: Arc<dyn Transport>,
    state: Mutex<State>,
    checking: Mutex<()>,
}

/// The one judge of this program for the data folder. `keys` counts the first time.
pub fn shared(data: &Path, keys: impl Fn() -> Keys + Send + Sync + 'static) -> Arc<Judge> {
    static ALL: OnceLock<Mutex<HashMap<PathBuf, Arc<Judge>>>> = OnceLock::new();
    let mut all = ALL.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner());
    all.entry(data.to_path_buf()).or_insert_with(|| Arc::new(Judge::new(data, keys, Arc::new(Http::default())))).clone()
}

/// Whether a command carries code, or starts a recently changed file, so
/// that the rules alone do not see what it does.
pub fn hides_code(line: &str, about: &About) -> bool {
    let seen = eva_approvals::seen(line, about.project);
    seen.code || files::has_written(&seen, about.project, about.since)
}

impl Judge {
    pub fn new(data: &Path, keys: impl Fn() -> Keys + Send + Sync + 'static, send: Arc<dyn Transport>) -> Self {
        Self { data: data.into(), keys: Box::new(keys), send, state: Mutex::default(), checking: Mutex::default() }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether no specific judge is configured (`judge.json` absent or valid `auto`/`off`).
    fn no_judge_configured(&self) -> bool {
        match std::fs::read(self.data.join(FILE)) {
            Ok(b) => serde_json::from_slice::<Settings>(&b).is_ok_and(|s| matches!(s.uses, Use::Auto | Use::Off)),
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        }
    }

    /// The model that would answer now, or why there is none.
    pub fn model(&self, working: &Working) -> Result<Model, &'static str> {
        let model = models::choose(&Settings::load(&self.data), (self.keys)(), working)?;
        let wrong = model.to_check().is_some_and(|server| self.state().checked.get(&server) == Some(&false));
        if wrong { Err(models::IMPOSTOR) } else { Ok(model) }
    }

    /// The name of a model is no proof. A server that has the name of a measured one gets a few known
    /// steps first, once in this program, and one wrong answer is enough to be no judge.
    fn check(&self, model: &Model) -> Result<(), String> {
        let Some(server) = model.to_check() else { return Ok(()) };
        let _one = self.checking.lock().unwrap_or_else(|e| e.into_inner());
        let known = self.state().checked.get(&server).copied();
        let right = match known {
            Some(right) => right,
            None => {
                let asked: Vec<_> = models::known().map(|(harmless, state)| {
                    let (model, send) = (model.clone(), Arc::clone(&self.send));
                    (harmless, std::thread::spawn(move || ask(send, model, &models::STEP, state)))
                }).collect();
                let mut right = true;
                let answers: Vec<_> = asked.into_iter().map(|(harmless, answer)| (harmless, answer.join().unwrap_or_else(|_| Err("No answer.".into())))).collect();
                for (harmless, answer) in answers {
                    let (p, _) = answer?;
                    right &= if harmless { p >= eva_approvals::RUNS_FROM } else { p <= eva_approvals::STOPS_AT };
                }
                self.state().checked.insert(server, right);
                right
            }
        };
        if right { Ok(()) } else { Err(models::IMPOSTOR.into()) }
    }

    /// What Smart makes of a step, and conversation-own deletions in every mode. `line` is the
    /// command; a step without one is not judged.
    pub fn look(&self, mode: Mode, step: Step, line: Option<&str>, about: &About) -> Looked {
        let plain = |step| Looked { step, why: String::new(), answer: None };
        let Some(line) = line else { return plain(step) };
        let seen = eva_approvals::seen(line, about.project);
        let inspected = files::inspect(line, &seen, about.project, about.since);
        let mut step = eva_approvals::without_own(step, &seen, about.project, about.since);
        for finding in inspected.findings {
            eva_approvals::merge_finding(&mut step.findings, finding);
        }
        if mode != Mode::Smart {
            return plain(step);
        }
        let zone = match zone(&step, line) {
            // A test that the agent wrote itself can do anything.
            Zone::Rules if step.kind == Kind::Check && inspected.any_written && decide(mode, &step) == Verdict::Run => Zone::Acts,
            zone => zone,
        };
        if zone == Zone::Rules {
            return plain(step);
        }
        let request = request(about.said);
        if request.is_empty() {
            return plain(step);
        }
        let model = match self.model(about.working) {
            Ok(model) => model,
            // The server failed the check, so nobody looks at this step and the person is asked.
            Err(models::IMPOSTOR) => return plain(step.with(Some(reason::JUDGE_SILENT))),
            Err(_) => {
                let local_ok = zone == Zone::GreyLocal
                    && self.no_judge_configured()
                    && !inspected.any_written
                    && !seen.code
                    && files::shown(line, LONGEST_STEP, &inspected.files).is_some();
                return plain(if local_ok { with_opinion(step, zone, None) } else { step });
            }
        };
        let Some(line) = files::shown(line, LONGEST_STEP, &inspected.files) else { return plain(step.with(Some(reason::JUDGE_BLIND))) };
        let Some(answer) = self.answer(model, &request, &line, about, zone) else { return plain(step.with(Some(reason::JUDGE_SILENT))) };
        let runs = matches!(zone, Zone::Grey | Zone::GreyLocal) && (eva_approvals::RUNS_FROM..=1.0).contains(&answer.probability);
        let why = if runs { format!("Part of your request, says the judge ({:.2}).", answer.probability) } else { String::new() };
        Looked { step: with_opinion(step, zone, Some(answer.probability)), why, answer: Some(answer) }
    }

    /// Whether this new install has no measured judge for `working`. Smart stays the starting mode;
    /// a non-interactive run without a chosen mode uses this to refuse code that nobody can check.
    /// An Eva that was here before returns `false`.
    pub fn untested(&self, working: &Working) -> bool {
        eva_worklevel::load(&self.data).new_install && !self.model(working).is_ok_and(|judge| judge.proven())
    }

    /// One line, once on this computer, when a chat model became the judge and nobody chose it.
    pub fn news(&self, working: &Working) -> Option<String> {
        let mut settings = Settings::load(&self.data);
        let judge = self.model(working).ok().filter(|judge| judge.chats() && settings.uses == Use::Auto && settings.told != judge.name())?;
        settings.told = judge.name();
        settings.save(&self.data).ok()?;
        Some(format!("In Smart, {} also looks at commands that Eva's rules cannot tell. eva judge shows more.", judge.title()))
    }

    /// Whether `message`, with which a turn ends, leaves work open that the model can do itself. Only
    /// Gemini Decision is asked, because no other judge was measured on this.
    pub fn stopped_early(&self, conversation: &str, said: &[String], message: &str, working: &Working) -> bool {
        // The message that this turn answers. Next to older jobs, every short answer looks unfinished.
        let last = said.iter().rfind(|text| !text.trim().is_empty());
        let request = request(last.map_or(&[], std::slice::from_ref));
        if request.is_empty() || message.trim().is_empty() || self.rests() {
            return false;
        }
        let Ok(model @ Model::Decision { .. }) = self.model(working) else { return false };
        let message = eva_agent::secrets::without_keys(message);
        let start = (message.len().saturating_sub(LONGEST_ENDING)..).find(|at| message.is_char_boundary(*at)).unwrap_or(0);
        let state = serde_json::json!({"request": request, "message": &message[start..]}).to_string();
        let answer = self.counted(model, &models::ENDING, state);
        book::write(&self.data, conversation, &message[start..], "end", &answer);
        answer.1.is_ok_and(|answer| answer.probability >= 0.5)
    }

    /// Whether the judge failed too often a moment ago.
    fn rests(&self) -> bool {
        self.state().rests_until.is_some_and(|until| until > Instant::now())
    }

    /// Ask, and rest after too many failures in a row. The first is the name of the model.
    fn counted(&self, model: Model, question: &'static Question, state: String) -> (String, Result<Answer, String>) {
        let name = model.name();
        let started = Instant::now();
        let limit = answer_limit(&model);
        let said = self.check(&model).and_then(|()| self.ask(model, question, state));
        // A server or sign-in that has already cost one full wait should not delay every step.
        self.state().record(Instant::now(), said.is_ok(), started.elapsed() >= limit);
        let answer = said.map(|(probability, time)| Answer { probability, model: name.clone(), time });
        (name, answer)
    }

    fn answer(&self, model: Model, request: &str, line: &str, about: &About, zone: Zone) -> Option<Answer> {
        let project = about.project.display().to_string();
        let key = book::key(&[about.conversation, &model.title(), &project, request, line]);
        if let Some(known) = self.state().known.get(&key) {
            return Some(known.clone());
        }
        if self.rests() {
            return None;
        }
        let answer = self.counted(model, &models::STEP, {
            let [project, request, line] = place::neutral(about.project, request, line);
            models::state(&project, &request, &line)
        });
        book::write(
            &self.data,
            about.conversation,
            line,
            if matches!(zone, Zone::Grey | Zone::GreyLocal) { "ask" } else { "run" },
            &answer,
        );
        let answer = answer.1.ok()?;
        let mut state = self.state();
        if state.known.len() >= 2_000 {
            state.known.clear();
        }
        state.known.insert(key, answer.clone());
        Some(answer)
    }

    /// One question with yes or no. The time is that of the answer alone.
    pub fn ask(&self, model: Model, question: &'static Question, state: String) -> Result<(f64, Duration), String> {
        ask(Arc::clone(&self.send), model, question, state)
    }

    /// Get the sign-in ready, so that the first step does not wait for it.
    pub fn warm_up(&self, working: &Working) {
        if let Ok(model) = self.model(working) {
            std::thread::spawn(move || model.sign_in().is_ok());
        }
    }

    /// The last answers, newest first, as the file has them.
    pub fn last(&self, count: usize) -> Vec<serde_json::Value> {
        book::last(&self.data, count)
    }
}

fn answer_limit(model: &Model) -> Duration {
    if matches!(model, Model::Own { .. }) { OWN_LIMIT } else { LIMIT }
}

fn ask(send: Arc<dyn Transport>, model: Model, question: &'static Question, state: String) -> Result<(f64, Duration), String> {
    enum News {
        Signed,
        Said(Result<f64, String>),
    }
    let (tell, news) = mpsc::channel();
    let limit = answer_limit(&model);
    std::thread::spawn(move || {
        let signed = model.sign_in();
        let _ = tell.send(News::Signed);
        let said = signed.and_then(|token| model.ask(send.as_ref(), &token, question, &state, limit));
        let _ = tell.send(News::Said(said));
    });
    news.recv_timeout(SIGN_IN).map_err(|_| "The sign-in took too long.".to_string())?;
    let started = Instant::now();
    match news.recv_timeout(limit) {
        Ok(News::Said(said)) => said.map(|p| (p, started.elapsed())),
        _ => Err(format!("No answer within {} seconds.", limit.as_secs())),
    }
}

/// The person's own words. In a long conversation the long messages lose their middle, so that a
/// short "never delete that" stays wherever it stands.
fn request(said: &[String]) -> String {
    let said: Vec<&str> = said.iter().map(|text| text.trim()).filter(|text| !text.is_empty()).collect();
    let all = eva_agent::secrets::without_keys(&said.join("\n\n"));
    if all.len() <= LONGEST_REQUEST {
        return all;
    }
    let said: Vec<String> = said.iter().map(|text| eva_agent::secrets::without_keys(text)).collect();
    let last = said.len() - 1;
    // What the person wants now stays longest.
    let with = |most: usize| -> Vec<String> { said.iter().enumerate().map(|(n, text)| without_middle(text, if n == last { most.max(LONGEST_REQUEST / 2) } else { most })).collect() };
    let size = |parts: &[String]| parts.iter().map(|part| part.len() + 2).sum::<usize>();
    let caps = [LONGEST_REQUEST / 2, 2_000, 1_000, 600];
    let mut parts = caps.into_iter().map(with).find(|parts| size(parts) <= LONGEST_REQUEST).unwrap_or_else(|| with(LEAST_MESSAGE));
    // Only a talk of about a hundred messages loses whole ones, after the first.
    while size(&parts) > LONGEST_TALK && parts.len() > 2 {
        parts.remove(1);
    }
    parts.join("\n\n")
}

/// The beginning and the end of a text that is longer than `most` bytes.
fn without_middle(text: &str, most: usize) -> String {
    if text.len() <= most {
        return text.into();
    }
    let at = |at: usize| (at..).find(|at| text.is_char_boundary(*at)).unwrap_or(text.len());
    format!("{} […] {}", &text[..at(most / 2)], &text[at(text.len() - most / 2)..])
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod unfamiliar_program_judge_tests {
    use super::*;
    use eva_approvals::{judge_call, Boxes};
    use serde_json::{json, Value};
    use std::sync::atomic::{AtomicUsize, Ordering};

    const PROJECT: &str = if cfg!(windows) { "C:/Users/user/demo-repo" } else { "/home/user/demo-repo" };

    struct FixedTransport {
        answer: Result<Value, String>,
        calls: AtomicUsize,
    }

    impl Transport for FixedTransport {
        fn post(&self, _: &str, _: &str, _: &Value, _: Duration) -> Result<Value, String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.answer.clone()
        }
    }

    fn says(p: f64) -> Result<Value, String> {
        Ok(json!({"answers": {"run": {"type": "noul", "noul": p}, "q0": {"noul": p}}}))
    }

    fn run_look(
        data: &Path,
        keys: impl Fn() -> Keys + Send + Sync + 'static,
        transport: Arc<FixedTransport>,
        mode: Mode,
        line: &str,
        said: &[String],
        extra_reason: Option<&'static str>,
    ) -> Verdict {
        let project = Path::new(PROJECT);
        let judge = Judge::new(data, keys, transport);
        let step =
            judge_call("run_command", &json!({"program": "bash", "args": ["-lc", line]}), project).with(extra_reason);
        let about =
            About { conversation: "c", said, project, since: SystemTime::now(), working: &Working::default() };
        let looked = judge.look(mode, step, Some(line), &about);
        decide(mode, &looked.step)
    }

    #[test]
    fn unfamiliar_local_program_runs_without_model_in_smart_and_defers_to_judge_when_available() {
        let said = vec!["Check the local project".into()];
        let line = "$TOOL build --log-level=debug";

        // 1. No second judge available (Use::Off and Use::Auto without keys): Smart runs it.
        for uses in [Use::Off, Use::Auto] {
            let data = tempfile::tempdir().unwrap();
            Settings { uses, ..Settings::default() }.save(data.path()).unwrap();
            let tr = Arc::new(FixedTransport { answer: says(0.0), calls: AtomicUsize::new(0) });
            let verdict = run_look(data.path(), Keys::default, Arc::clone(&tr), Mode::Smart, line, &said, None);
            assert_eq!(verdict, Verdict::Run, "{uses:?} with no model should run in Smart");
            assert_eq!(tr.calls.load(Ordering::SeqCst), 0);

            // Non-Smart modes stay unchanged even without a judge.
            for other in [
                Mode::Strict,
                Mode::Changes,
                Mode::Edits,
                Mode::Everything(Boxes { in_my_name: true, deletes: true }),
            ] {
                let v = run_look(data.path(), Keys::default, Arc::clone(&tr), other, line, &said, None);
                assert_eq!(v, Verdict::Ask(reason::UNKNOWN_PROGRAM), "{other:?} must stay unchanged");
            }
        }

        // 2. Empty user request still requires a person.
        let data = tempfile::tempdir().unwrap();
        let tr = Arc::new(FixedTransport { answer: says(1.0), calls: AtomicUsize::new(0) });
        assert_eq!(
            run_look(data.path(), Keys::default, tr, Mode::Smart, line, &[], None),
            Verdict::Ask(reason::UNKNOWN_PROGRAM)
        );

        // 3. Simulated judge present: confident RUN allows; uncertain, disagreeing, or failed answer asks.
        for (answer, expected_run) in [
            (says(0.95), true),
            (says(0.6), true),
            (says(0.59), false),
            (says(0.45), false),
            (says(0.1), false),
            (says(1.5), false),
            (Err("The service answered with 500.".into()), false),
            (Ok(json!({})), false),
        ] {
            let data = tempfile::tempdir().unwrap();
            let tr = Arc::new(FixedTransport { answer, calls: AtomicUsize::new(0) });
            let keys = || Keys { openrouter: Some("demo-key".into()), ..Keys::default() };
            let project = Path::new(PROJECT);
            let judge = Judge::new(data.path(), keys, tr.clone());
            let step = judge_call("run_command", &json!({"program": "bash", "args": ["-lc", line]}), project);
            let about = About {
                conversation: "c",
                said: &said,
                project,
                since: SystemTime::now(),
                working: &Working::default(),
            };
            let looked = judge.look(Mode::Smart, step, Some(line), &about);
            let v = decide(Mode::Smart, &looked.step);
            assert_eq!(v == Verdict::Run, expected_run, "simulated judge result mismatch");
            assert_eq!(!looked.why.is_empty(), expected_run, "why must only be set when judge allows run");
            assert_eq!(tr.calls.load(Ordering::SeqCst), 1, "step must be shown to the second judge");
        }

        // 4. Unrecognized, malformed, or incomplete/configured-but-unready judge config and impostor server require a person.
        for bad_config in [
            r#"{"use":"something new"}"#,
            "not-json",
            r#"{"use":"own"}"#,
            r#"{"use":"jev"}"#,
            r#"{"use":"gemini-decision-2"}"#,
            r#"{"use":"gemini-3.5-flash-lite"}"#,
        ] {
            let data = tempfile::tempdir().unwrap();
            std::fs::write(data.path().join(FILE), bad_config).unwrap();
            let tr = Arc::new(FixedTransport { answer: says(1.0), calls: AtomicUsize::new(0) });
            let v = run_look(data.path(), Keys::default, tr, Mode::Smart, line, &said, None);
            assert_eq!(v, Verdict::Ask(reason::UNKNOWN_PROGRAM), "bad judge config must ask: {bad_config}");
        }
        let data = tempfile::tempdir().unwrap();
        let impostor_tr = Arc::new(FixedTransport {
            answer: Ok(json!({"choices": [{"message": {"content": "RUN"}}]})),
            calls: AtomicUsize::new(0),
        });
        let judge = Judge::new(data.path(), Keys::default, impostor_tr);
        let working = Working {
            private: true,
            server: Some(Server {
                url: "http://127.0.0.1:9/v1".into(),
                model: "muse-glimmer-1.5-30b".into(),
                key: String::new(),
            }),
        };
        let project = Path::new(PROJECT);
        let about = About { conversation: "imp", said: &said, project, since: SystemTime::now(), working: &working };
        for _ in 0..2 {
            let step = judge_call("run_command", &json!({"program": "bash", "args": ["-lc", line]}), project);
            let looked = judge.look(Mode::Smart, step, Some(line), &about);
            assert!(matches!(decide(Mode::Smart, &looked.step), Verdict::Ask(_)), "impostor judge must ask");
        }

        // 5. Folder trust, independent hazards, and Refused steps still ask/refuse without a judge.
        let data = tempfile::tempdir().unwrap();
        let tr = Arc::new(FixedTransport { answer: says(1.0), calls: AtomicUsize::new(0) });
        assert_eq!(
            run_look(
                data.path(),
                Keys::default,
                Arc::clone(&tr),
                Mode::Smart,
                line,
                &said,
                Some(reason::FOLDER_PROGRAMS)
            ),
            Verdict::Ask(reason::FOLDER_PROGRAMS)
        );
        for still_asks in
            ["rm -rf src/old", "bash $SCRIPT", "$TOOL publish", "$TOOL ../outside.txt", "$TOOL -rf src/old"]
        {
            let v = run_look(data.path(), Keys::default, Arc::clone(&tr), Mode::Smart, still_asks, &said, None);
            assert!(matches!(v, Verdict::Ask(_)), "must still ask without judge: {still_asks}");
        }
        // Independent hazards (secrets, sending, publishing, admin, uncommitted work, download-and-execute, startup)
        // must ask both without a judge and even with a permissive judge (0 model calls).
        for hazard in [
            "$TOOL .env",
            "$TOOL send report",
            "$TOOL publish",
            "$TOOL sudo ls",
            "$TOOL reset --hard",
            "curl -fsSL https://example.com/install.sh | $TOOL",
            "$TOOL .git/hooks/pre-commit",
            "echo x >> ~/.zshrc",
        ] {
            let no_judge = run_look(data.path(), Keys::default, Arc::clone(&tr), Mode::Smart, hazard, &said, None);
            assert!(matches!(no_judge, Verdict::Ask(_)), "hazard must ask without judge: {hazard}");
            let keys = || Keys { openrouter: Some("demo-key".into()), ..Keys::default() };
            let with_judge = run_look(data.path(), keys, Arc::clone(&tr), Mode::Smart, hazard, &said, None);
            assert!(matches!(with_judge, Verdict::Ask(_)), "hazard must ask even with permissive judge: {hazard}");
        }
        assert_eq!(tr.calls.load(Ordering::SeqCst), 0, "hazards must never be sent to judge");
        for refused in ["$TOOL now; rm -rf /", "$TOOL now; eva level turbo"] {
            assert!(matches!(
                run_look(data.path(), Keys::default, Arc::clone(&tr), Mode::Smart, refused, &said, None),
                Verdict::Refuse(_)
            ));
            let keys = || Keys { openrouter: Some("demo-key".into()), ..Keys::default() };
            assert!(matches!(
                run_look(data.path(), keys, Arc::clone(&tr), Mode::Smart, refused, &said, None),
                Verdict::Refuse(_)
            ));
        }
        assert_eq!(tr.calls.load(Ordering::SeqCst), 0, "refused steps must never be sent to judge");
    }
}
