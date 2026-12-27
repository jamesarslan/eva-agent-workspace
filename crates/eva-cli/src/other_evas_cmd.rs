//! `eva machines agents` and `eva machines copy-agent`: the Eva on a saved computer.
//!
//! The Eva that runs here asks the other one over SSH, checks the answer and writes the audit
//! log, exactly as for its web page.

use std::io::{self, BufRead, IsTerminal, Write};
use std::process::ExitCode;
use std::time::Duration;

use eva_machines::other_eva::look::{self, Found, FoundSession, Look, Sessions};
use eva_machines::other_eva::{Overview, Problem};
use serde_json::{json, Value};

use crate::machines_cmd::format_age_words;
use crate::overview_cmd::{columns, local_time, render, Failure, LocalEva, Place, ThisEva};
use crate::work_cmd::encode_segment;
use crate::{confirm_yes_no, emit_error, out_line, print_json, ConfirmError, Style};

/// Longer than the daemon itself waits for the other computer.
const WAIT: Duration = Duration::from_secs(60);

fn at(name: &str) -> String {
    format!("/api/local/other-evas/{}", encode_segment(name))
}

/// Ask the other Eva now. `None` in the overview comes with the reason.
fn ask(eva: &dyn LocalEva, name: &str) -> Result<Value, Failure> {
    eva.call("POST", &at(name), Some(&json!({})), WAIT)
}

fn seen(card: &Value) -> Result<Overview, String> {
    if let Some(problem) = card["problem"]["text"].as_str() {
        return Err(problem.into());
    }
    Overview::read(card["overview"].clone()).map_err(|p| p.text(card["name"].as_str().unwrap_or("That computer")))
}

/// The few that say what was done there lately. The page shows all of them.
const EARLIER: usize = 5;

pub(crate) fn run_agents(name: &str, json: bool, style: &Style) -> io::Result<ExitCode> {
    let mut out = io::stdout().lock();
    let mut err = io::stderr().lock();
    agents_with(&ThisEva, name, json, chrono::Utc::now().timestamp(), style, &mut out, &mut err)
}

fn write_line(out: &mut dyn Write, line: &str) -> io::Result<()> {
    out.write_all(line.as_bytes())?;
    out.write_all(b"\n")?;
    out.flush()
}

fn write_error(out: &mut dyn Write, err: &mut dyn Write, message: &str, json: bool, code: u8) -> io::Result<ExitCode> {
    if json {
        let text = serde_json::to_string_pretty(&json!({"error": message}))
            .map_err(|e| io::Error::other(format!("JSON serialization failed: {e}")))?;
        write_line(out, &text)?;
    } else {
        write_line(err, &eva_tui::clean(message))?;
    }
    Ok(ExitCode::from(code))
}

fn agents_with(
    eva: &dyn LocalEva,
    name: &str,
    json: bool,
    now: i64,
    style: &Style,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> io::Result<ExitCode> {
    let mut card = match ask(eva, name) {
        Ok(card) => card,
        Err(failure) => return write_error(out, err, &failure.text, json, 1),
    };
    let problem = seen(&card).err();
    let earlier = if problem.is_none() { earlier(eva, name, &card) } else { None };
    if json {
        if let Some(Ok(found)) = &earlier {
            card["earlier_sessions"] = json!(found);
        }
        let text = serde_json::to_string_pretty(&card)
            .map_err(|e| io::Error::other(format!("JSON serialization failed: {e}")))?;
        write_line(out, &text)?;
        return Ok(if problem.is_none() { ExitCode::SUCCESS } else { ExitCode::FAILURE });
    }
    match (shown(&card, name, now, style), problem) {
        (Some(text), problem) => {
            write_line(out, &text)?;
            if let Some(earlier) = &earlier {
                write_line(out, &earlier_lines(earlier))?;
            }
            Ok(if problem.is_none() { ExitCode::SUCCESS } else { ExitCode::FAILURE })
        }
        (None, Some(text)) => write_error(out, err, &text, false, 1),
        (None, None) => Ok(ExitCode::SUCCESS),
    }
}

/// The text that the terminal of one agent shows now, as the page shows it.
pub(crate) fn run_screen(name: &str, wanted: &str, json: bool) -> io::Result<ExitCode> {
    match screen(&ThisEva, name, wanted) {
        Ok(text) if json => print_json(&json!({"text": text})),
        Ok(text) => out_line(if text.trim().is_empty() { "Its terminal is empty." } else { text.trim_end() }).map(|()| ExitCode::SUCCESS),
        Err(Stopped { text, exit }) => emit_error(&text, json, exit),
    }
}

fn screen(eva: &dyn LocalEva, name: &str, wanted: &str) -> Result<String, Stopped> {
    let overview = seen(&ask(eva, name)?)?;
    let mut found = overview.others.iter().filter(|line| line.id == wanted || line.session.as_deref() == Some(wanted));
    let line = match (found.next(), found.next()) {
        (Some(line), None) => line,
        (Some(_), Some(_)) => return Err(format!("More than one agent works in '{wanted}'. Use the id from --json instead.").into()),
        (None, _) => return Err(format!("The list of {name} shows no agent in '{wanted}' right now. Look again: eva machines agents {name}").into()),
    };
    if !line.screen {
        return Err(format!("The terminal of {} cannot be read. It must be in front in a tmux pane.", line.program).into());
    }
    let ask = Look::ScreenText { id: line.id.clone() };
    match ask.read(eva.call("POST", &(at(name) + "/look"), Some(&json!(ask)), WAIT)?) {
        Some(Found::Screen(screen)) => Ok(screen.text),
        _ => Err(Problem::Unreadable.text(name).into()),
    }
}

/// The last answer of a computer, also when it cannot be reached now.
fn shown(card: &Value, name: &str, now: i64, style: &Style) -> Option<String> {
    let name = card["name"].as_str().filter(|s| !s.is_empty()).unwrap_or(name);
    let problem = card["problem"]["text"].as_str().map(eva_tui::clean);
    let overview = Overview::read(card["overview"].clone()).ok();
    if problem.is_none() && overview.is_none() {
        return None;
    }
    let answered = card["answered_at"]
        .as_str()
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.timestamp());
    let age = answered.map_or(0, |then| u64::try_from(now.saturating_sub(then)).unwrap_or(0));
    let age_words = answered.map(|_| if age < 5 { "just now".to_string() } else { format_age_words(0, age) });

    let answer = overview.map(|overview| {
        let where_it_is: Vec<_> = ["address", "system"]
            .iter()
            .filter_map(|key| card[key].as_str())
            .filter(|text| *text != name)
            .collect();
        let mut about: Vec<String> = Some(where_it_is.join(", "))
            .filter(|line| !line.is_empty())
            .into_iter()
            .collect();
        if problem.is_none() {
            if let Some(words) = &age_words {
                about.push(format!("Answered {words}"));
            }
        }
        let mut text = render(&overview, &Place { name, about, age }, style);
        if problem.is_none() && overview.others.iter().any(|line| line.screen) {
            text += "\n\nAdd --screen and a tmux session to see what its terminal shows.";
        }
        text
    });

    match (problem, answer) {
        (Some(problem), Some(answer)) => {
            let intro = match age_words {
                Some(words) => format!("What it said {words}:"),
                None => "What it said before:".to_string(),
            };
            Some(format!("{name}\n  {}\n\n{intro}\n{answer}", style.yellow(&problem)))
        }
        (Some(problem), None) => Some(format!("{name}\n  {}", style.yellow(&problem))),
        (None, Some(answer)) => Some(answer),
        (None, None) => None,
    }
}

/// The newest sessions of all programs there. `None` when that Eva does not know the question.
fn earlier(eva: &dyn LocalEva, name: &str, card: &Value) -> Option<Result<Sessions, Failure>> {
    let can = card["overview"]["can"].as_array()?;
    if !can.iter().any(|word| word == look::CAN) {
        return None;
    }
    let ask = Look::SessionsFind { harness: None, words: None, project: None, before: None, limit: EARLIER };
    let answer = eva.call("POST", &(at(name) + "/look"), Some(&json!(ask)), WAIT);
    Some(answer.map(|answer| match ask.read(answer) {
        Some(Found::Sessions(found)) => found,
        _ => Sessions::default(),
    }))
}

fn earlier_lines(earlier: &Result<Sessions, Failure>) -> String {
    let mut lines = vec![String::new(), "Earlier sessions".to_string()];
    match earlier {
        Ok(found) if found.sessions.is_empty() => lines.push("  None found.".into()),
        Ok(found) => {
            let row = |s: &FoundSession| {
                let when = if s.running { Some("open now".into()) } else { s.updated.as_deref().map(local_time) };
                let title = Some(format!("\"{}\"", s.title)).filter(|_| !s.title.is_empty());
                let about = [Some(s.project.clone()).filter(|p| !p.is_empty()), when, title];
                (s.harness.clone(), about.into_iter().flatten().collect::<Vec<_>>().join(", "))
            };
            let rows: Vec<_> = found.sessions.iter().map(row).collect();
            let width = rows.iter().map(|(name, _)| name.chars().count()).max().unwrap_or(0);
            lines.extend(columns(&rows, width));
        }
        Err(failure) => lines.push(format!("  {}", failure.text)),
    }
    lines.join("\n")
}

pub(crate) struct CopyAgent {
    pub agent: String,
    pub name: String,
    pub from_there: bool,
    pub yes: bool,
}

pub(crate) fn run_copy_agent(args: &CopyAgent, json: bool) -> io::Result<ExitCode> {
    let is_tty = io::stdin().is_terminal();
    match copy_agent(&ThisEva, args, json, is_tty, &mut io::stdin().lock()) {
        Ok(Outcome { shown, complete }) => {
            let printed = if json { print_json(&shown)? } else { ExitCode::SUCCESS };
            Ok(if complete { printed } else { ExitCode::FAILURE })
        }
        Err(Stopped { text, exit }) => emit_error(&text, json, exit),
    }
}

#[derive(Debug)]
struct Stopped {
    text: String,
    exit: u8,
}

impl From<String> for Stopped {
    fn from(text: String) -> Self {
        Self { text, exit: 1 }
    }
}

impl From<Failure> for Stopped {
    fn from(failure: Failure) -> Self {
        failure.text.into()
    }
}

impl From<ConfirmError> for Stopped {
    fn from(error: ConfirmError) -> Self {
        Self { text: error.message().into(), exit: error.exit_code() }
    }
}

struct Outcome {
    /// For `--json`.
    shown: Value,
    complete: bool,
}

fn copy_agent<R: BufRead>(
    eva: &dyn LocalEva,
    args: &CopyAgent,
    json: bool,
    is_tty: bool,
    answers: &mut R,
) -> Result<Outcome, Stopped> {
    let say = |text: &str| if json { Ok(()) } else { out_line(text).map_err(|e| e.to_string()) };
    let from = if args.from_there {
        seen(&ask(eva, &args.name)?)?
    } else {
        let own = eva.call("GET", "/api/local/overview", None, WAIT)?;
        Overview::read(own).map_err(|p| p.text("this computer"))?
    };
    let id = find(&from, &args.agent)?;
    let path = format!("{}/copy", at(&args.name));
    let mut request = json!({"from": if args.from_there { "there" } else { "here" }, "agent": id});
    let review = eva.call("POST", &path, Some(&request), WAIT)?;
    say(&describe(&review))?;
    if review["nothing_to_do"] == true {
        return Ok(Outcome { shown: json!({"copied": false, "review": review}), complete: true });
    }
    if !args.yes && !confirm_yes_no("Copy this now? [y/N] ", "copy the agent", is_tty, json, answers)? {
        say("Nothing was copied.")?;
        return Ok(Outcome { shown: json!({"copied": false, "review": review}), complete: true });
    }
    request["stamp"] = review["stamp"].clone();
    let done = eva.call("POST", &path, Some(&request), WAIT)?;
    say(done["text"].as_str().unwrap_or_default())?;
    for todo in texts(&done["todo"]) {
        say(&format!("  {todo}"))?;
    }
    let complete = done["complete"] == true;
    Ok(Outcome { shown: json!({"copied": true, "review": review, "result": done}), complete })
}

fn find(overview: &Overview, wanted: &str) -> Result<String, String> {
    if let Some(agent) = overview.agents.iter().find(|a| a.id == wanted) {
        return Ok(agent.id.clone());
    }
    let mut named = overview.agents.iter().filter(|a| a.name.eq_ignore_ascii_case(wanted));
    match (named.next(), named.next()) {
        (Some(agent), None) => Ok(agent.id.clone()),
        (Some(_), Some(_)) => Err("More than one agent has that name. Use its id instead.".into()),
        (None, _) => {
            let names: Vec<_> = overview.agents.iter().map(|a| a.name.as_str()).collect();
            Err(format!("There is no agent named '{wanted}'. Agents there: {}.", names.join(", ")))
        }
    }
}

fn texts(list: &Value) -> impl Iterator<Item = &str> {
    list.as_array().into_iter().flatten().filter_map(Value::as_str)
}

/// The review as the web page shows it: what goes, what changes there and what stays to do.
fn describe(review: &Value) -> String {
    let text = |v: &Value| eva_tui::visible(v.as_str().unwrap_or_default());
    // A text can hold line breaks, but nothing that moves the cursor back.
    let block = |v: &Value| {
        let lines = text(v);
        lines.lines().map(|l| format!("      {l}\n")).collect::<String>()
    };
    let place = text(&review["place"]);
    let agent = &review["agent"];
    let change = |v: &Value| match v["change"].as_str() {
        Some("new") => "new".to_string(),
        Some("changed") => "changed".into(),
        Some("same") => "same".into(),
        _ => format!("not copied. {}", text(&v["why"])),
    };
    let mut out = format!("Copy {} to {place}\n\n  Agent {}: {}", text(&agent["name"]), text(&agent["name"]), change(agent));
    let parts: Vec<_> = texts(&agent["parts"]).collect();
    if !parts.is_empty() {
        out += &format!(" ({})", parts.join(", "));
    }
    out += &format!("\n    Role: {}\n    Instructions:\n{}", text(&agent["new"]["role"]), block(&agent["new"]["instructions"]));
    if agent["now"].is_object() && agent["now"]["instructions"] != agent["new"]["instructions"] {
        out += &format!("    Instructions on {place} now:\n{}", block(&agent["now"]["instructions"]));
    }
    for skill in review["skills"].as_array().into_iter().flatten() {
        out += &format!("  Skill {}: {}\n", text(&skill["name"]), change(skill));
        for (file, body) in skill["files"].as_object().into_iter().flatten().filter(|_| skill["change"] != "same") {
            out += &format!("    {file}:\n{}", block(body));
        }
        let used: Vec<_> = texts(&skill["used_by"]).collect();
        if !used.is_empty() {
            out += &format!("    Also changes it for: {}\n", used.join(", "));
        }
    }
    for routine in review["routines"].as_array().into_iter().flatten() {
        out += &format!("  Routine {}: {}\n    {}\n{}", text(&routine["name"]), change(routine), text(&routine["new"]["when"]), block(&routine["new"]["prompt"]));
        if routine["now"].is_object() {
            out += &format!("    On {place} now: {}\n{}", text(&routine["now"]["when"]), block(&routine["now"]["prompt"]));
        }
        if routine["switches_off"] == true {
            out += &format!("    This copy switches it off on {place}.\n");
        }
    }
    if review["nothing_to_do"] == true {
        out += &format!("\nThere is nothing to copy. All of this is already on {place}.");
        return out;
    }
    let todo: Vec<_> = texts(&review["todo"]).map(|t| format!("  {t}")).collect();
    if !todo.is_empty() {
        out += &format!("\nLeft for you to do:\n{}\n", todo.join("\n"));
    }
    out + "\nChats, notes, keys, sign-ins, connected accounts and project folders stay where they are."
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overview_cmd::tests::{example, Fake};

    fn review() -> Value {
        json!({
            "place": "gpu-box", "nothing_to_do": false, "stamp": "abc",
            "agent": {"name": "Reviewer", "change": "changed", "parts": ["instructions"],
                "new": {"role": "Reviewer", "instructions": "New words.\rHidden"}, "now": {"role": "Reviewer", "instructions": "Old words."}},
            "skills": [{"name": "check-style", "change": "new", "why": null, "used_by": [], "files": {"SKILL.md": "Skill words."}}],
            "routines": [{"name": "Old date", "change": "skipped", "why": "Its date has passed.", "switches_off": false,
                "new": {"when": "Once on 2020-01-02", "prompt": "Say hello."}, "now": null}],
            "todo": ["Choose a model."]
        })
    }

    fn args(agent: &str, yes: bool) -> CopyAgent {
        CopyAgent { agent: agent.into(), name: "gpu box".into(), from_there: false, yes }
    }

    fn eva(answers: Vec<Value>) -> Fake {
        let eva = Fake::default();
        eva.answers.borrow_mut().extend(answers.into_iter().map(Ok));
        eva
    }

    fn card(problem: Value) -> Value {
        json!({"name": "gpu-box", "address": "demo@192.0.2.10:2222", "system": "Fedora Linux 44",
            "answered_at": "2026-01-02T03:04:05Z", "problem": problem, "overview": example()})
    }

    #[test]
    fn a_computer_that_is_gone_still_shows_its_last_answer_with_its_age() {
        let gone = card(json!({"code": "not_reachable", "text": "Eva could not reach gpu-box."}));
        assert_eq!(seen(&gone).unwrap_err(), "Eva could not reach gpu-box.");
        let answered = chrono::DateTime::parse_from_rfc3339("2026-01-02T03:04:05Z").unwrap().timestamp();
        let text = shown(&gone, "gpu box", answered + 2 * 3600, &Style { color: false }).unwrap();
        assert!(
            text.starts_with("gpu-box\n  Eva could not reach gpu-box.\n\nWhat it said 2 hours ago:\nEva 0.24.1 on gpu-box\n  demo@192.0.2.10:2222, Fedora Linux 44\n"),
            "{text}"
        );
        assert!(!text.contains("Answered 2 hours ago"), "{text}");
        assert!(text.contains("last wrote 2 hours ago"), "{text}");
        assert!(!text.contains("Add --screen"), "{text}");
        assert_eq!(shown(&json!({"name": "gpu-box", "overview": null}), "gpu-box", 0, &Style { color: false }), None);
    }

    #[test]
    fn a_computer_that_does_not_answer_puts_its_problem_first_with_no_trailing_error() {
        let answered = chrono::DateTime::parse_from_rfc3339("2026-01-02T03:04:05Z").unwrap().timestamp();
        let run = |response: Value, now: i64, json_out: bool| {
            let there = eva(vec![response]);
            let mut out = Vec::new();
            let mut err = Vec::new();
            let code = agents_with(&there, "gpu-box", json_out, now, &Style { color: false }, &mut out, &mut err).unwrap();
            let calls = there.calls.borrow().len();
            (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap(), calls)
        };

        let gone = card(json!({"code": "not_reachable", "text": "Eva could not reach gpu-box."}));
        let (code, out, err, calls) = run(gone.clone(), answered + 2 * 3600, false);
        assert_eq!(code, ExitCode::FAILURE);
        assert!(err.is_empty(), "expected no trailing stderr line, got: {err:?}");
        assert_eq!(calls, 1, "does not ask for earlier sessions when unreachable");
        let problem_at = out.find("Eva could not reach gpu-box.").expect("problem in output");
        let intro_at = out.find("What it said 2 hours ago:").expect("age intro in output");
        let overview_at = out.find("Eva 0.24.1 on gpu-box").expect("earlier overview in output");
        assert!(problem_at < intro_at && intro_at < overview_at, "{out}");
        assert_eq!(out.matches("Eva could not reach gpu-box.").count(), 1, "problem printed once:\n{out}");

        let (_, just_now_out, _, _) = run(gone.clone(), answered + 2, false);
        assert!(just_now_out.contains("What it said just now:\nEva 0.24.1 on gpu-box"), "{just_now_out}");
        let mut no_time = gone.clone();
        no_time["answered_at"] = Value::Null;
        let (_, before_out, _, _) = run(no_time, answered + 3600, false);
        assert!(before_out.contains("What it said before:\nEva 0.24.1 on gpu-box"), "{before_out}");

        let never_answered = json!({
            "name": "build-node",
            "problem": {"code": "not_reachable", "text": "build-node did not answer."},
            "overview": null
        });
        let (code, out, err, _) = run(never_answered, answered, false);
        assert_eq!(code, ExitCode::FAILURE);
        assert_eq!(out, "build-node\n  build-node did not answer.\n");
        assert!(err.is_empty(), "expected no trailing stderr line, got: {err:?}");

        let (code, out, err, _) = run(gone.clone(), answered + 2 * 3600, true);
        assert_eq!(code, ExitCode::FAILURE);
        assert!(err.is_empty());
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed, gone);
    }

    #[test]
    fn answering_and_several_computers_each_keep_their_own_block() {
        let answered = chrono::DateTime::parse_from_rfc3339("2026-01-02T03:04:05Z").unwrap().timestamp();
        let ok_card = card(Value::Null);
        let there = eva(vec![ok_card.clone(), json!({"sessions": [], "next": null})]);
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = agents_with(&there, "gpu-box", false, answered + 2, &Style { color: false }, &mut out, &mut err).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(err.is_empty());
        assert!(out.starts_with("Eva 0.24.1 on gpu-box\n  demo@192.0.2.10:2222, Fedora Linux 44\n  Answered just now\n"), "{out}");
        assert!(out.contains("Add --screen and a tmux session to see what its terminal shows."), "{out}");
        assert!(out.contains("\nEarlier sessions\n  None found.\n"), "{out}");

        let there_json = eva(vec![ok_card.clone(), json!({"sessions": [], "next": null})]);
        let mut jout = Vec::new();
        let mut jerr = Vec::new();
        let code = agents_with(&there_json, "gpu-box", true, answered + 2, &Style { color: false }, &mut jout, &mut jerr).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(jerr.is_empty());
        let parsed: Value = serde_json::from_slice(&jout).unwrap();
        assert_eq!(parsed["name"], "gpu-box");
        assert_eq!(parsed["earlier_sessions"]["sessions"], json!([]));

        let gone_with_old = json!({
            "name": "build-node",
            "address": "demo@192.0.2.20",
            "answered_at": "2026-01-02T03:04:05Z",
            "problem": {"code": "not_reachable", "text": "build-node did not answer."},
            "overview": example()
        });
        let gone_no_old = json!({
            "name": "workstation",
            "problem": {"code": "not_running", "text": "Eva is installed on workstation but is not running."},
            "overview": null
        });
        let blocks: Vec<String> = [ok_card, gone_with_old, gone_no_old]
            .iter()
            .filter_map(|c| shown(c, "", answered + 2 * 3600, &Style { color: false }))
            .collect();
        assert_eq!(blocks.len(), 3);
        assert!(blocks[0].starts_with("Eva 0.24.1 on gpu-box\n"), "{}", blocks[0]);
        assert!(
            blocks[1].starts_with("build-node\n  build-node did not answer.\n\nWhat it said 2 hours ago:\nEva 0.24.1 on build-node\n"),
            "{}",
            blocks[1]
        );
        assert_eq!(blocks[2], "workstation\n  Eva is installed on workstation but is not running.");
    }

    #[test]
    fn earlier_sessions_are_asked_for_only_where_that_eva_knows_the_question() {
        let row = |title: &str, running: bool| json!({"id": "s1", "harness": "OMP", "title": title, "project": "demo-repo",
            "updated": "2026-01-02T03:04:05Z", "running": running, "can_continue": !running});
        let there = eva(vec![json!({"sessions": [row("Fix the login", true)], "next": null})]);
        let found = earlier(&there, "gpu box", &card(Value::Null)).unwrap();
        assert_eq!(there.calls.borrow()[0].0, "POST /api/local/other-evas/gpu%20box/look");
        assert_eq!(there.calls.borrow()[0].1["limit"], EARLIER);
        assert_eq!(earlier_lines(&found), "\nEarlier sessions\n  OMP  demo-repo, open now, \"Fix the login\"");
        assert!(earlier_lines(&Ok(Sessions::default())).ends_with("None found."));

        let mut old = card(Value::Null);
        old["overview"]["can"] = json!([]);
        assert!(earlier(&eva(vec![]), "gpu-box", &old).is_none(), "nothing is asked");
    }

    #[test]
    fn the_terminal_of_an_agent_is_shown_by_its_session_or_its_id() {
        for wanted in ["review", "a1"] {
            let there = eva(vec![card(Value::Null), json!({"text": "Tests pass.\n"})]);
            assert_eq!(screen(&there, "gpu box", wanted).unwrap(), "Tests pass.\n");
            assert_eq!(there.calls.borrow()[1], ("POST /api/local/other-evas/gpu%20box/look".to_string(), json!({"do": "screen_text", "id": "a1"})));
        }
        // Nothing is asked about one that is not there or cannot be read.
        for (wanted, why) in [("0", "The terminal of Claude Code cannot be read."), ("nobody", "The list of gpu-box shows no agent in 'nobody' right now.")] {
            let there = eva(vec![card(Value::Null)]);
            let no = screen(&there, "gpu-box", wanted).unwrap_err().text;
            assert!(no.starts_with(why), "{no}");
            assert_eq!(there.calls.borrow().len(), 1);
        }
        let mut two = card(Value::Null);
        two["overview"]["others"][1]["session"] = json!("review");
        assert!(screen(&eva(vec![two]), "gpu-box", "review").unwrap_err().text.contains("Use the id"));
        // The words of the daemon, such as that the terminal is switched off, go through.
        let gone = card(json!({"code": "not_reachable", "text": "Eva could not reach gpu-box."}));
        assert_eq!(screen(&eva(vec![gone]), "gpu-box", "review").unwrap_err().text, "Eva could not reach gpu-box.");
    }

    #[test]
    fn nothing_is_copied_without_a_yes() {
        let eva = eva(vec![example(), review()]);
        let got = copy_agent(&eva, &args("reviewer", false), false, true, &mut "n\n".as_bytes()).unwrap();
        assert_eq!(got.shown["copied"], false);
        let calls = eva.calls.borrow();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1], ("POST /api/local/other-evas/gpu%20box/copy".to_string(), json!({"from": "here", "agent": "agent-reviewer"})));
        let unattended = self::eva(vec![example(), review()]);
        let stopped = copy_agent(&unattended, &args("reviewer", false), false, false, &mut "".as_bytes()).err().unwrap();
        assert!(stopped.exit == 2 && stopped.text.contains("--yes"));
        assert_eq!(unattended.calls.borrow().len(), 2);
    }

    #[test]
    fn a_yes_sends_exactly_what_was_reviewed() {
        let done = json!({"complete": true, "text": "Reviewer is up to date on gpu-box.", "todo": []});
        let eva = eva(vec![example(), review(), done]);
        let got = copy_agent(&eva, &args("agent-reviewer", true), true, false, &mut "".as_bytes()).unwrap();
        assert!(got.complete && got.shown["copied"] == true);
        assert_eq!(eva.calls.borrow()[2].1["stamp"], "abc");
    }

    #[test]
    fn an_agent_from_there_is_looked_up_there() {
        let eva = eva(vec![json!({"name": "gpu-box", "problem": {"code": "not_running", "text": "Not running there."}})]);
        let mut wanted = args("Reviewer", true);
        wanted.from_there = true;
        assert_eq!(copy_agent(&eva, &wanted, false, true, &mut "".as_bytes()).err().map(|stopped| stopped.text), Some("Not running there.".to_string()));
        assert_eq!(eva.calls.borrow().len(), 1);
    }

    #[test]
    fn an_unknown_name_lists_the_agents() {
        let overview = Overview::read(example()).unwrap();
        assert!(find(&overview, "Nobody").unwrap_err().contains("Agents there: Reviewer."));
    }

    #[test]
    fn the_review_shows_every_text_and_cannot_move_the_cursor() {
        let text = describe(&review());
        for part in ["changed (instructions)", "New words.", "Old words.", "Skill words.", "not copied. Its date has passed.", "Say hello.", "Choose a model."] {
            assert!(text.contains(part), "{part:?} is missing in\n{text}");
        }
        assert!(!text.contains('\r') && text.contains("New words.\\x0dHidden"));
    }
}
