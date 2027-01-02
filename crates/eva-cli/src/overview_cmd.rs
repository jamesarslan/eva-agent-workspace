//! `eva overview`: what the Eva on this computer has and what it is doing.
//!
//! Another Eva of the same owner runs `eva overview --json` and the hidden `eva other-eva` over
//! SSH. Both print one line of JSON: the answer, or `{"problem": code}` with a few known codes.

use std::io::{self, Read};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use eva_machines::other_eva::{line, look, OtherLine, Overview, RunResult, SessionState, MAX_COPY};
use serde_json::{json, Value};

use crate::daemon_client::{DaemonClient, DaemonError};
use crate::machines_cmd::format_age_words;
use crate::project_cmd::{local_socket_path, socket_request_within};
use crate::{emit_error, out_line, plural, Style};

/// Said when no Eva answers. This command starts her with and without a start-up unit.
pub(crate) const NOT_RUNNING: &str = "Eva is not running. Start her with eva open --start.";

/// Why the Eva on this computer gave no answer.
#[derive(Debug, PartialEq)]
pub(crate) struct Failure {
    pub code: String,
    pub text: String,
}

impl Failure {
    fn new(code: &str, text: &str) -> Self {
        Self { code: code.into(), text: text.into() }
    }

    fn not_running() -> Self {
        Self::new("not_running", NOT_RUNNING)
    }

    fn unanswered() -> Self {
        Self::new("unanswered", "Eva did not answer. It may have done this all the same. Look again before you repeat it.")
    }

    fn too_old() -> Self {
        Self::new("too_old", "The Eva that is running is older than this command. Restart it with eva service restart.")
    }
}

/// The running Eva on this computer.
pub(crate) trait LocalEva {
    fn call(&self, method: &str, path: &str, body: Option<&Value>, wait: Duration) -> Result<Value, Failure>;
}

pub(crate) struct ThisEva;

impl LocalEva for ThisEva {
    fn call(&self, method: &str, path: &str, body: Option<&Value>, wait: Duration) -> Result<Value, Failure> {
        // A remote session or command needs an OS-verified local caller.
        // A missing pipe never authorizes a retry with the HTTP sign-in.
        #[cfg(windows)]
        if let ("POST", "/api/local/other-eva", Some(ask)) = (method, path, body) {
            if ask["do"].as_str().is_some_and(eva_machines::other_eva::work::Work::uses_work_pipe) {
                let data = crate::setup_cmd::daemon_data_dir(&eva_setup::SetupHost::home_dir(&eva_setup::RealHost::new()));
                return match eva_local::windows_projects::work(&data, ask, wait) {
                    Ok(Some((status, text))) => read(status, serde_json::from_str(&text).unwrap_or(Value::Null)),
                    Ok(None) => Ok(json!({"no": "only_by_command"})),
                    Err(_) => Err(Failure::unanswered()),
                };
            }
        }
        if let Some(socket) = local_socket_path() {
            match socket_request_within(&socket, method, path, body, wait) {
                Ok((status, text)) => return read(status, serde_json::from_str(&text).unwrap_or(Value::Null)),
                // A change is never asked for a second time.
                Err(missed) if method != "GET" => return Err(missing(missed.sent)),
                Err(_) => {}
            }
        }
        let client = match DaemonClient::connect_local() {
            Ok(client) => client,
            Err(DaemonError::Config(text)) => return Err(Failure::new("refused", &text)),
            Err(_) => return Err(Failure::not_running()),
        };
        match client.request_value(method, path, body) {
            Ok((status, answer)) => read(status, answer),
            Err(_) => Err(missing(method != "GET")),
        }
    }
}

fn missing(sent: bool) -> Failure {
    if sent { Failure::unanswered() } else { Failure::not_running() }
}

fn read(status: u16, answer: Value) -> Result<Value, Failure> {
    if status == 200 && answer.is_object() {
        return Ok(answer);
    }
    Err(match (answer["code"].as_str(), answer["error"].as_str()) {
        (Some(code), Some(text)) => Failure::new(code, text),
        _ if status == 404 => Failure::too_old(),
        _ if matches!(status, 401 | 403) => Failure::new("refused", "Eva did not allow this. Check its sign-in settings with eva doctor."),
        _ => Failure::new("failed", "Eva could not answer. Run eva doctor to see why."),
    })
}

pub(crate) fn run_overview(json: bool, style: &Style) -> io::Result<ExitCode> {
    match ThisEva.call("GET", "/api/local/overview", None, Duration::from_secs(15)) {
        Err(failure) if json => {
            out_line(&json!({"problem": failure.code, "error": failure.text}).to_string())?;
            Ok(ExitCode::FAILURE)
        }
        Err(failure) => emit_error(&failure.text, false, 1),
        Ok(answer) if json => {
            out_line(&answer.to_string())?;
            Ok(ExitCode::SUCCESS)
        }
        Ok(answer) => match Overview::read(answer) {
            Ok(overview) => {
                out_line(&render(&overview, &Place { name: "this computer", ..Place::default() }, style))?;
                Ok(ExitCode::SUCCESS)
            }
            Err(_) => emit_error(&Failure::too_old().text, false, 1),
        },
    }
}

/// Hands one request of another Eva to the one that runs here, and prints its answer. With `many`
/// they come and go for as long as the connection lasts.
pub(crate) fn run_other_eva(open: bool, many: bool) -> io::Result<ExitCode> {
    if many {
        let by_an_agent = crate::asking_off::started_by_eva();
        let keys = Keys::now();
        line::listen(io::stdin(), io::stdout(), move || keys.are_the_same(), move |ask| {
            pass_on(&ThisEva, ask.to_string().as_bytes(), || by_an_agent).0
        })?;
        return Ok(ExitCode::SUCCESS);
    }
    let (line, code) = if open {
        let_in(&ThisEva, crate::asking_off::started_by_eva())
    } else {
        let mut sent = Vec::new();
        io::stdin().take(MAX_COPY as u64 + 1).read_to_end(&mut sent)?;
        pass_on(&ThisEva, &sent, crate::asking_off::started_by_eva)
    };
    out_line(&line.to_string())?;
    Ok(code)
}

/// The lists of the keys that may sign in to this computer. A connection stays open after its key was
/// taken out of them, so Eva looks herself.
struct Keys(Vec<(PathBuf, Option<Vec<u8>>)>);

impl Keys {
    fn now() -> Self {
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
        let shared = std::env::var_os("ProgramData").filter(|_| cfg!(windows)).map(|dir| PathBuf::from(dir).join("ssh").join("administrators_authorized_keys"));
        let own = home.into_iter().flat_map(|home| ["authorized_keys", "authorized_keys2"].map(|name| home.join(".ssh").join(name)));
        Self::of(own.chain(shared).collect())
    }

    fn of(files: Vec<PathBuf>) -> Self {
        Self(files.into_iter().map(|file| { let keys = std::fs::read(&file).ok(); (file, keys) }).collect())
    }

    /// No key that was there before is missing. A new one ends no connection.
    fn are_the_same(&self) -> bool {
        let lines = |keys: &[u8]| keys.split(|b| *b == b'\n').map(|line| line.trim_ascii().to_vec()).filter(|line| !line.is_empty()).collect::<std::collections::HashSet<_>>();
        self.0.iter().all(|(file, before)| {
            let Some(before) = before else { return true };
            let now = std::fs::read(file).unwrap_or_default();
            now == *before || lines(before).is_subset(&lines(&now))
        })
    }
}

/// A code for the page of a person who opens this Eva from another computer. An agent never gets
/// one, as with `eva connect`.
fn let_in(eva: &dyn LocalEva, started_by_eva: bool) -> (Value, ExitCode) {
    if started_by_eva {
        return (json!({"no": "not_allowed"}), ExitCode::FAILURE);
    }
    hand_over(eva, &json!({"do": "open"}))
}

/// What only a person may do in a chat or session here. An agent of this Eva that runs this command
/// itself could otherwise answer its own question.
const ONLY_A_PERSON: [&str; 4] = ["chat_say", "chat_answer", "chat_stop", "session_answer"];

fn pass_on(eva: &dyn LocalEva, sent: &[u8], by_an_agent: impl FnOnce() -> bool) -> (Value, ExitCode) {
    let request = serde_json::from_slice::<Value>(sent).ok().filter(|v| v.is_object() && sent.len() <= MAX_COPY);
    let Some(request) = request else {
        return (json!({"no": "unreadable"}), ExitCode::FAILURE);
    };
    // The words of the command ask for that, and never what arrives.
    let verb = request["do"].as_str().unwrap_or_default();
    if ["open", eva_machines::signin::introduce::DO].contains(&verb) || ONLY_A_PERSON.contains(&verb) && by_an_agent() {
        return (json!({"no": "not_allowed"}), ExitCode::FAILURE);
    }
    hand_over(eva, &request)
}

fn hand_over(eva: &dyn LocalEva, request: &Value) -> (Value, ExitCode) {
    match eva.call("POST", "/api/local/other-eva", Some(request), Duration::from_secs(40)) {
        Ok(answer) => (answer, ExitCode::SUCCESS),
        Err(failure) => (json!({"problem": failure.code}), ExitCode::FAILURE),
    }
}

/// The computer of an answer.
#[derive(Default)]
pub(crate) struct Place<'a> {
    pub name: &'a str,
    /// More about it than its name, one line each.
    pub about: Vec<String>,
    /// How old the answer is, in seconds.
    pub age: u64,
}

fn seconds(time: &str) -> Option<u64> {
    chrono::DateTime::parse_from_rfc3339(time).ok()?.timestamp().try_into().ok()
}

/// Said below the sessions that Eva started herself.
const NOT_HERS: &str = "Eva did not start these. She can show them, but cannot tell whether one waits for you.";

/// An agent that Eva did not start, as its name and what is known about it.
fn other_row(line: &OtherLine, o: &Overview, age: u64) -> (String, String) {
    if line.service {
        return (line.program.clone(), "runs as a service".into());
    }
    let known = |text: &str| Some(text.to_string()).filter(|t| !t.is_empty());
    // tmux numbers a session that got no name.
    let numbered = |name: &String| name.bytes().all(|b| b.is_ascii_digit());
    let session = line.session.clone().map(|name| if numbered(&name) { format!("tmux {name}") } else { name });
    let mut about: Vec<String> = known(&line.project).into_iter().chain(session).collect();
    // Both times are from the clock of that computer.
    if let (Some(wrote), Some(made)) = (line.last_wrote.as_deref().and_then(seconds), seconds(&o.made_at)) {
        about.push(format!("last wrote {}", format_age_words(wrote, made.max(wrote) + age)));
    }
    about.extend(known(&line.title).map(|title| format!("\"{title}\"")));
    (line.program.clone(), about.join(", "))
}

pub(crate) fn local_time(time: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(time)
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|_| time.into())
}

/// Rows below each other, with what is known about each in one column.
pub(crate) fn columns(rows: &[(String, String)], width: usize) -> impl Iterator<Item = String> + '_ {
    rows.iter().map(move |(name, about)| format!("  {name:<width$}  {about}").trim_end().to_string())
}

/// Who works there now: first Eva's own sessions, then what was started without her.
fn working(o: &Overview, place: &Place) -> Vec<String> {
    let own: Vec<_> = o.sessions.iter().map(|s| {
        let project = Some(s.project.as_str()).filter(|p| !p.is_empty()).unwrap_or("no project");
        let title = if s.title.is_empty() { String::new() } else { format!(", \"{}\"", s.title) };
        (s.agent.clone(), format!("{project}, {}{title}", state_words(s.state)))
    }).collect();
    let others: Vec<_> = o.others.iter().map(|line| other_row(line, o, place.age)).collect();
    let agents = o.others.iter().filter(|line| !line.service).count();
    let width = own.iter().chain(&others).map(|(name, _)| name.chars().count()).max().unwrap_or(0);
    let mut lines = vec![String::new(), format!("Working now ({})", own.len() + o.left_out.sessions + agents + o.left_out.others)];
    lines.extend(columns(&own, width));
    if o.left_out.sessions > 0 {
        lines.push(more(o.left_out.sessions));
    }
    if !others.is_empty() {
        if !own.is_empty() {
            lines.push(String::new());
        }
        lines.push(format!("  {NOT_HERS}"));
        lines.extend(columns(&others, width));
    }
    if o.left_out.others > 0 {
        lines.push(format!("  {} more that Eva did not start.", o.left_out.others));
    }
    if !o.can(look::CAN) {
        lines.push(format!("  Update the Eva on {} to see agents that were started without her.", place.name));
    }
    lines
}

fn more(count: usize) -> String {
    format!("  {count} more. Open that Eva to see them.")
}

/// The names and states of one Eva, for a person.
pub(crate) fn render(o: &Overview, place: &Place, style: &Style) -> String {
    let mut lines = vec![format!("Eva {} on {}", o.version, place.name)];
    lines.extend(place.about.iter().map(|line| format!("  {line}")));
    if let Some(address) = &o.web_address {
        lines.push(format!("  Web address  {address}"));
    }
    lines.push(match o.needs_you {
        Some(0) => "  Nothing needs you.".into(),
        Some(n) => format!("  {}", style.yellow(&format!("{} you.", plural(n as usize, "thing needs", "things need")))),
        None => "  Eva could not count what needs you.".into(),
    });
    lines.extend(working(o, place));
    let mut section = |title: &str, rows: Vec<(String, String)>, left_out: usize| {
        lines.push(String::new());
        lines.push(format!("{title} ({})", rows.len() + left_out));
        let width = rows.iter().map(|(name, _)| name.chars().count()).max().unwrap_or(0);
        lines.extend(columns(&rows, width));
        if left_out > 0 {
            lines.push(more(left_out));
        }
    };
    let agents = o.agents.iter().map(|a| {
        let mut about = vec![a.engine.clone()];
        about.extend(Some(a.model.clone()).filter(|m| !m.is_empty()));
        about.push(a.last_used.as_deref().map_or("not used yet".into(), |t| format!("last used {}", local_time(t))));
        (format!("{} ({})", a.name, a.id), about.join(", "))
    });
    section("Agents", agents.collect(), o.left_out.agents);
    let routines = o.routines.iter().map(|r| {
        let mut about = vec![r.schedule.clone(), if r.on { "on" } else { "off" }.into()];
        about.extend(r.next_run.as_deref().map(|t| format!("next {}", local_time(t))));
        about.extend(r.last_result.map(|result| result_words(result).to_string()));
        (r.name.clone(), about.join(", "))
    });
    section("Routines", routines.collect(), o.left_out.routines);
    lines.join("\n")
}

fn result_words(result: RunResult) -> &'static str {
    match result {
        RunResult::Running => "running now",
        RunResult::Done => "last run finished, not checked",
        RunResult::Failed => "last run failed",
        RunResult::Skipped => "last run skipped",
        RunResult::Missed => "last run missed",
        RunResult::Interrupted => "last run interrupted",
        RunResult::Stopped => "last run stopped",
    }
}

fn state_words(state: SessionState) -> &'static str {
    match state {
        SessionState::Starting => "starting",
        SessionState::Running => "working",
        SessionState::NeedsYou => "needs you",
        SessionState::Idle => "waiting for a message",
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn a_key_that_is_taken_away_ends_the_connection_and_a_new_one_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let (file, other) = (dir.path().join("authorized_keys"), dir.path().join("authorized_keys2"));
        std::fs::write(&file, "ssh-ed25519 AAAA one\nssh-ed25519 BBBB two\n").unwrap();
        let keys = Keys::of(vec![file.clone(), other.clone()]);
        assert!(keys.are_the_same());
        std::fs::write(&file, "ssh-ed25519 CCCC three\nssh-ed25519 AAAA one\nssh-ed25519 BBBB two").unwrap();
        std::fs::write(&other, "ssh-ed25519 DDDD four\n").unwrap();
        assert!(keys.are_the_same());
        std::fs::write(&file, "ssh-ed25519 AAAA one\n").unwrap();
        assert!(!keys.are_the_same());
        std::fs::remove_file(&file).unwrap();
        assert!(!keys.are_the_same());
    }

    /// A running Eva with prepared answers.
    #[derive(Default)]
    pub(crate) struct Fake {
        pub answers: RefCell<Vec<Result<Value, Failure>>>,
        pub calls: RefCell<Vec<(String, Value)>>,
    }

    impl LocalEva for Fake {
        fn call(&self, method: &str, path: &str, body: Option<&Value>, _: Duration) -> Result<Value, Failure> {
            self.calls.borrow_mut().push((format!("{method} {path}"), body.cloned().unwrap_or_default()));
            self.answers.borrow_mut().remove(0)
        }
    }

    pub(crate) fn example() -> Value {
        json!({
            "format": "eva-overview-2", "version": "0.24.1", "web_address": "https://eva.example.com",
            "made_at": "2026-01-02T03:04:05Z",
            "agents": [{"id": "agent-reviewer", "name": "Reviewer", "engine": "Claude Code", "model": "", "last_used": null}],
            "routines": [{"id": "r1", "name": "Morning check", "schedule": "Every day at 09:00", "on": false, "next_run": null, "last_result": "failed"}],
            "sessions": [{"id": "ws_1", "agent": "Reviewer", "project": "demo-repo", "state": "needs_you", "title": "Plan the release"}],
            "needs_you": 1, "left_out": {"agents": 2, "routines": 0, "sessions": 0},
            "can": ["look"], "others": [
                {"id": "a1", "program": "OMP", "project": "demo-repo", "session": "review", "title": "Fix the login",
                    "last_wrote": "2026-01-02T03:01:05Z", "service": false, "screen": true},
                {"id": "a2", "program": "Claude Code", "project": "home folder", "session": "0", "title": "",
                    "last_wrote": null, "service": false, "screen": false},
                {"id": "a3", "program": "Hermes", "project": "", "session": null, "title": "",
                    "last_wrote": null, "service": true, "screen": false}
            ]
        })
    }

    #[test]
    fn an_answer_of_the_daemon_becomes_a_result_or_a_known_problem() {
        let code = |status, answer| read(status, answer).unwrap_err().code;
        assert_eq!(read(200, json!({"ok": true})), Ok(json!({"ok": true})));
        assert_eq!(code(404, Value::Null), "too_old");
        assert_eq!(code(403, json!({"error": "no"})), "refused");
        assert_eq!(code(500, Value::Null), "failed");
        assert_eq!(code(200, Value::Null), "failed");
        assert_eq!(read(409, json!({"code": "changed", "error": "Look again."})), Err(Failure::new("changed", "Look again.")));
    }

    #[test]
    fn a_request_of_another_eva_is_passed_on_as_it_is_and_only_codes_go_back() {
        let eva = Fake::default();
        eva.answers.borrow_mut().extend([Ok(json!({"ok": true})), Err(Failure::new("refused", "Local words.")), Ok(json!({"ok": true}))]);
        let request = json!({"do": "routine_on", "id": "r1"});
        assert_eq!(pass_on(&eva, request.to_string().as_bytes(), || false).0, json!({"ok": true}));
        assert_eq!(*eva.calls.borrow(), [("POST /api/local/other-eva".to_string(), request.clone())]);
        assert_eq!(pass_on(&eva, request.to_string().as_bytes(), || false).0, json!({"problem": "refused"}));

        let long = json!({"do": "x".repeat(MAX_COPY)}).to_string();
        for bad in ["", "[]", "routine_on r1", long.as_str()] {
            assert_eq!(pass_on(&eva, bad.as_bytes(), || false).0, json!({"no": "unreadable"}));
        }
        // A key that may run only this command gets no code that signs somebody in, and no agent does.
        assert_eq!(pass_on(&eva, br#"{"do":"open"}"#, || false).0, json!({"no": "not_allowed"}));
        assert_eq!(let_in(&eva, true).0, json!({"no": "not_allowed"}));
        assert_eq!(pass_on(&eva, br#"{"do":"chat_answer"}"#, || true).0, json!({"no": "not_allowed"}), "an agent does not answer itself");
        assert_eq!(eva.calls.borrow().len(), 2, "nothing else reaches Eva");
        assert_eq!(let_in(&eva, false).0, json!({"ok": true}));
        assert_eq!(eva.calls.borrow().last().unwrap().1, json!({"do": "open"}), "a person's own SSH gets one");
    }

    #[cfg(unix)]
    #[test]
    fn a_request_that_was_sent_is_not_called_undone_when_the_answer_is_lost() {
        let path = std::env::temp_dir().join(format!("eva-lost-{}.sock", std::process::id()));
        let missed = |path: &std::path::Path| socket_request_within(path, "POST", "/x", None, Duration::from_secs(5)).err().map(|m| m.sent);
        assert_eq!(missed(&path), Some(false));
        let socket = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let hang_up = std::thread::spawn(move || socket.accept().unwrap().0.read(&mut [0; 4096]).unwrap());
        assert_eq!(missed(&path), Some(true));
        assert!(hang_up.join().unwrap() > 0);
        std::fs::remove_file(&path).unwrap();
        assert_eq!((missing(false).code, missing(true).code), ("not_running".to_string(), "unanswered".to_string()));
    }

    #[test]
    fn a_person_reads_names_states_and_what_is_missing() {
        let about = vec!["demo@192.0.2.10, Fedora Linux 44".to_string(), "Answered 1 minute ago".to_string()];
        let text = render(&Overview::read(example()).unwrap(), &Place { name: "gpu-box", about, age: 60 }, &Style { color: false });
        for line in [
            "Eva 0.24.1 on gpu-box",
            "  demo@192.0.2.10, Fedora Linux 44",
            "  Answered 1 minute ago",
            "Working now (3)",
            "  Reviewer     demo-repo, needs you, \"Plan the release\"",
            "  Eva did not start these. She can show them, but cannot tell whether one waits for you.",
            "  OMP          demo-repo, review, last wrote 4 minutes ago, \"Fix the login\"",
            "  Claude Code  home folder, tmux 0",
            "  Hermes       runs as a service",
            "  Web address  https://eva.example.com",
            "  1 thing needs you.",
            "Agents (3)",
            "  Reviewer (agent-reviewer)  Claude Code, not used yet",
            "  2 more. Open that Eva to see them.",
            "  Morning check  Every day at 09:00, off, last run failed",
        ] {
            assert!(text.lines().any(|l| l == line), "{line:?} is missing in\n{text}");
        }
        assert!(!text.contains("Update the Eva"));
    }

    #[test]
    fn an_older_eva_says_what_it_cannot_show() {
        let mut old = example();
        old["format"] = json!("eva-overview-1");
        old["sessions"][0].as_object_mut().unwrap().remove("title");
        for newer in ["can", "others"] {
            old.as_object_mut().unwrap().remove(newer);
        }
        let place = Place { name: "gpu-box", ..Place::default() };
        let text = render(&Overview::read(old).unwrap(), &place, &Style { color: false });
        assert!(text.contains("Working now (1)\n  Reviewer  demo-repo, needs you\n  Update the Eva on gpu-box to see agents that were started without her."), "{text}");
        assert!(!text.contains(NOT_HERS));
    }
}
