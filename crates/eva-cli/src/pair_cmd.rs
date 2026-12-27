//! `eva machines pair` and `eva machines connect-all`: let computers sign in to each other.
//!
//! The steps and their words are those of the page "Computers". Here a person says yes in the
//! terminal, and `--yes` says it before. A new host key is always the person's to compare.

use std::cell::RefCell;
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::process::ExitCode;
use std::time::Duration;

use eva_machines::signin::introduce::{Ask, Link, Plan, Way, DO};
use eva_machines::signin::{Outcome, Request, State, Yes};
use eva_machines::{shlex_quote, MachineError, MachineHost, Machines};
use serde_json::{json, Value};

use crate::overview_cmd::{LocalEva, ThisEva};
use crate::{cli_machine_error, confirm_yes_no, emit_error, out_line, resolve_saved_machine};

/// How often Eva looks whether the line was pasted, and for how long.
/// An OpenSSH server counts refused sign-ins and takes no more for a while when they come faster.
const LOOK: Duration = Duration::from_secs(10);
const LOOKS: u32 = 60;
/// After so many looks the person hears what else can be wrong.
const IN_VAIN: u32 = 3;
/// Longest request of another Eva.
const MOST: u64 = 64 * 1024;

fn before(yes: bool) -> Yes<'static> {
    if yes { Yes::Before } else { Yes::No }
}

fn here() -> String {
    eva_pair::host_name().unwrap_or_else(|| eva_pair::DEFAULT_NAME.into())
}

/// The sign-in of `eva-machines`, one step at a time.
trait Steps {
    fn step(&self, request: Request<'_>) -> Result<Outcome, MachineError>;
}

impl<H: MachineHost> Steps for Machines<H> {
    fn step(&self, request: Request<'_>) -> Result<Outcome, MachineError> {
        self.connect(request)
    }
}

/// How the person answers.
struct Person<'a> {
    yes: bool,
    terminal: bool,
    reader: &'a mut dyn BufRead,
    pause: Duration,
    #[cfg(test)]
    questions: Vec<String>,
}

impl Person<'_> {
    fn says_yes(&mut self, question: &str, action: &str) -> Result<bool, String> {
        #[cfg(test)]
        self.questions.push(question.to_owned());
        confirm_yes_no(&format!("{question} [y/N]: "), action, self.terminal, false, &mut self.reader)
            .map_err(|e| e.message().to_owned())
    }
}

pub(crate) fn run_pair<H: MachineHost>(machines: &Machines<H>, name: &str, yes: bool, json: bool) -> io::Result<ExitCode> {
    let (label, target) = match resolve_saved_machine(machines, name) {
        Ok(pair) => pair,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let here = here();
    if json {
        // One step and no question, so that a program can go on from the state.
        return match machines.step(Request { address: &target, again: true, here: &here, yes: before(yes), ..Request::default() }) {
            Ok(done) => {
                let mut said = json!(done);
                said["name"] = json!(label);
                out_line(&said.to_string())?;
                Ok(if done.state == State::Connected { ExitCode::SUCCESS } else { ExitCode::FAILURE })
            }
            Err(e) => emit_error(&cli_machine_error(e.message(), &label), true, 1),
        };
    }
    let mut stdin = io::stdin().lock();
    let terminal = stdin.is_terminal();
    let mut person = Person { yes, terminal, reader: &mut stdin, pause: LOOK, #[cfg(test)] questions: Vec::new() };
    match pair(machines, &label, &target, &here, &mut person, &mut io::stdout()) {
        Ok(true) => Ok(ExitCode::SUCCESS),
        Ok(false) => Ok(ExitCode::FAILURE),
        Err(text) => emit_error(&cli_machine_error(&text, &label), false, 1),
    }
}

/// Go from step to step until Eva signs in there, or until only the person can go on.
fn pair(steps: &dyn Steps, label: &str, target: &str, here: &str, person: &mut Person<'_>, out: &mut dyn Write) -> Result<bool, String> {
    let out = RefCell::new(out);
    let say = |text: &str| writeln!(out.borrow_mut(), "{}", eva_tui::clean(text)).map_err(|e| e.to_string());
    let again = format!("eva machines pair {}", shlex_quote(label));
    let (mut agreed, mut confirmed, mut looks, mut shown_line): (Option<String>, Option<String>, u32, bool) = (None, None, 0, false);
    say(&format!("Signing in from this computer ({here}) to {label} …"))?;
    loop {
        let pasted = looks > 0;
        let done = steps.step(Request {
            address: target, again: true, here, pasted,
            yes: agreed.as_deref().map_or(before(person.yes), Yes::To),
            confirmed: confirmed.as_deref(),
            terminal: person.terminal,
            tell: Some(&|text| { let _ = say(text); }),
            ..Request::default()
        }).map_err(|e| e.message().to_owned())?;
        match done.state {
            State::Connected => {
                say(&format!("Done. Eva on this computer ({here}) signs in to {label} by herself now."))?;
                return Ok(true);
            }
            // The yes counts for one way and one key. Another question is asked again.
            State::AddKey if agreed.is_none() || agreed != done.stamp => {
                if !person.says_yes(&done.text, "add the key")? {
                    say("Nothing was changed.")?;
                    return Ok(false);
                }
                agreed = done.stamp;
            }
            State::NewKey => {
                let shown = done.fingerprint.clone().unwrap_or_default();
                say(&done.text)?;
                say(&format!("  {shown}"))?;
                shown_line = done.line.is_some();
                match (&done.line, &done.command) {
                    (Some(_), _) => say(&to_paste(&done))?,
                    (None, Some(command)) => say(&format!("On {label}, run:\n  {command}"))?,
                    (None, None) => {}
                }
                if !person.terminal {
                    return Err(format!("Only you can compare the key. Run this in a terminal: {again}"));
                }
                let question = if shown.is_empty() {
                    "Do both show the same key?".into()
                } else {
                    format!("Do both show the same key ({shown})?")
                };
                if !person.says_yes(&question, "compare the key")? {
                    say("Nothing was changed on this computer.")?;
                    return Ok(false);
                }
                confirmed = Some(shown);
            }
            // While Eva waits for the person, the way there may break off for a moment.
            State::Line | State::Paused | State::NoAnswer | State::NameNotFound | State::SshOff if pasted && looks < LOOKS => {
                if looks == IN_VAIN {
                    say(done.later.as_deref().unwrap_or(&done.text))?;
                }
                looks += 1;
                std::thread::sleep(person.pause);
            }
            State::Line if !pasted => {
                if !shown_line {
                    say(&done.text)?;
                    say(&to_paste(&done))?;
                }
                if !person.terminal {
                    return Err(format!("After you pasted it, run this again: {again}"));
                }
                say(&waits(&again))?;
                looks = 1;
                std::thread::sleep(person.pause);
            }
            State::Line => return Err(format!("Eva still cannot sign in to {label}. Run this again when you pasted the line: {again}")),
            _ => {
                let mut said = vec![done.text];
                said.extend(done.steps.iter().map(|step| format!("- {step}")));
                said.extend(done.command.iter().flat_map(|c| c.lines()).map(|line| format!("  {line}")));
                return Err(said.join("\n"));
            }
        }
    }
}

/// Said while the person walks to the other computer.
fn waits(again: &str) -> String {
    format!("Eva looks every few seconds for ten minutes and goes on by herself. Ctrl+C ends the waiting. The line stays good: run {again} when you pasted it.")
}

/// What to do on the other computer, the line for it, and how it gets there.
fn to_paste(done: &Outcome) -> String {
    let mut lines: Vec<String> = done.steps.iter().enumerate().map(|(i, step)| format!("{}. {step}", i + 1)).collect();
    lines.push(format!("\n{}\n", done.line.as_deref().unwrap_or_default()));
    lines.extend(done.carry.clone());
    lines.join("\n")
}

pub(crate) fn run_connect_all<H: MachineHost>(machines: &Machines<H>, yes: bool, json: bool) -> io::Result<ExitCode> {
    if machines.list().is_empty() {
        return emit_error("No computer is saved here yet. Add one with: eva machines add <name> <user@host>", json, 1);
    }
    if !json {
        out_line("Looking which of your computers can sign in to each other. This can take a minute …")?;
    }
    let mut plan = machines.together(&here());
    if !json {
        let text = shown(&plan);
        if !text.is_empty() {
            out_line(&text)?;
        }
    }
    if plan.missing() > 0 {
        // With --json and without --yes it only shows the plan.
        let go = yes || !json && {
            let mut stdin = io::stdin().lock();
            let terminal = stdin.is_terminal();
            let mut person = Person { yes, terminal, reader: &mut stdin, pause: LOOK, #[cfg(test)] questions: Vec::new() };
            match person.says_yes("Connect them?", "connect them") {
                Ok(go) => go,
                Err(text) => return emit_error(&text, false, 1),
            }
        };
        if !go && !json {
            out_line("Nothing was changed.")?;
            return Ok(ExitCode::FAILURE);
        }
        if go {
            machines.introduce(&mut plan, |link| if !json {
                let _ = out_line(&after(link));
            });
        }
    }
    let works = plan.count(Way::Works) == plan.links.len();
    if json {
        out_line(&json!(plan).to_string())?;
    } else if works {
        out_line("All your computers can sign in to each other.")?;
    } else {
        out_line("Some directions are left. When you did what stands above, run this again: eva machines connect-all")?;
    }
    Ok(if works { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

/// The plan, before the question.
fn shown(plan: &Plan) -> String {
    let mut lines: Vec<String> = plan.computers.iter()
        .filter_map(|c| Some(with_command(c.why.as_ref()?, c.command.as_deref()))).collect();
    // What is wrong with a whole computer is said once, not for each direction.
    let cannot = plan.links.iter().filter(|l| l.way == Way::Cannot)
        .filter(|l| !plan.computers.iter().any(|c| c.why.is_some() && c.why == l.why));
    lines.extend(cannot.map(after));
    if plan.missing() > 0 {
        lines.push("New after your yes:".into());
        lines.extend(plan.links.iter().filter(|l| l.way == Way::Missing).map(|l| format!("  {} can sign in to {}", l.from, l.to)));
        lines.push(Plan::MEANS.into());
    }
    eva_tui::clean(&lines.join("\n")).to_string()
}

fn with_command(why: &str, command: Option<&str>) -> String {
    command.map_or_else(|| why.to_owned(), |command| format!("{why} Run: {command}"))
}

/// One direction, after it was tried.
fn after(link: &Link) -> String {
    let Link { from, to, why, line, .. } = link;
    match (link.way, why, line) {
        (Way::Works, ..) => format!("{from} can sign in to {to} now."),
        (_, Some(why), Some(line)) => format!("{from} cannot sign in to {to} yet. {why}\n\n{line}\n"),
        (_, Some(why), None) => format!("{from} cannot sign in to {to} yet. {why}"),
        (_, None, _) => format!("{from} cannot sign in to {to} yet."),
    }
}

/// `eva other-eva --introduce`: one step that the Eva on another computer of the same person asks
/// for. The words of the command ask for it, so a key that may only run `eva other-eva` cannot.
pub(crate) fn run_introduced() -> io::Result<ExitCode> {
    let mut sent = Vec::new();
    io::stdin().take(MOST).read_to_end(&mut sent)?;
    let machines = Machines::new(crate::eva_data_dir(), eva_machines::SystemHost::new());
    let from = std::env::var("SSH_CONNECTION").ok();
    let (line, code) = introduced(&machines, &ThisEva, &sent, crate::asking_off::started_by_eva(), from.as_deref());
    out_line(&line.to_string())?;
    Ok(code)
}

/// `from` is what sshd says about the connection: the address of the asker comes first.
fn introduced<H: MachineHost>(machines: &Machines<H>, eva: &dyn LocalEva, sent: &[u8], started_by_eva: bool, from: Option<&str>) -> (Value, ExitCode) {
    let no = |code: &str| (json!({"no": code}), ExitCode::FAILURE);
    // Only a person connects computers, here as on the page.
    if started_by_eva {
        return no("not_allowed");
    }
    let mut body: Value = serde_json::from_slice(sent).unwrap_or_default();
    if body["do"] != DO {
        return no("unreadable");
    }
    let Ok(ask) = serde_json::from_value::<Ask>(body["ask"].take()) else { return no("unknown") };
    let done = machines.introduced(&ask);
    if ask.changes() {
        // For the activity log. A key was added all the same when Eva is not running.
        let note = json!({"do": "introduced", "done": done.is_ok()});
        let _ = eva.call("POST", "/api/local/other-eva", Some(&note), Duration::from_secs(5));
    }
    match done {
        Ok(answer) => {
            let you = from.and_then(|f| f.split_whitespace().next());
            (json!({"ok": true, "answer": answer, "you": you}), ExitCode::SUCCESS)
        }
        Err(no) => (json!({"no": no}), ExitCode::FAILURE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Prepared answers, and what each step was asked with.
    #[derive(Default)]
    struct Script {
        answers: RefCell<Vec<Outcome>>,
        asked: RefCell<Vec<(String, bool, Option<String>, bool)>>,
    }

    impl Steps for Script {
        fn step(&self, r: Request<'_>) -> Result<Outcome, MachineError> {
            assert!(r.again && r.address == "mila@192.0.2.10" && r.here == "laptop");
            self.asked.borrow_mut().push((format!("{:?}", r.yes), r.pasted, r.confirmed.map(str::to_owned), r.terminal));
            Ok(self.answers.borrow_mut().remove(0))
        }
    }

    fn says(state: State, text: &str) -> Outcome {
        Outcome {
            state, text: text.into(), target: "mila@192.0.2.10".into(), user: None, fingerprint: None, command: None,
            line: None, on: None, program: None, through: None, windows: None, password_sent: false,
            steps: Vec::new(), carry: None, later: None, stamp: None,
        }
    }

    fn run_with_questions(answers: Vec<Outcome>, typed: &str, yes: bool, terminal: bool) -> (Result<bool, String>, String, Script, Vec<String>) {
        let script = Script { answers: answers.into(), ..Script::default() };
        let (mut out, mut typed) = (Vec::new(), typed.as_bytes());
        let mut person = Person { yes, terminal, reader: &mut typed, pause: Duration::ZERO, questions: Vec::new() };
        let done = pair(&script, "gpu-box", "mila@192.0.2.10", "laptop", &mut person, &mut out);
        (done, String::from_utf8(out).unwrap(), script, person.questions)
    }

    fn run(answers: Vec<Outcome>, typed: &str, yes: bool, terminal: bool) -> (Result<bool, String>, String, Script) {
        let (done, out, script, _) = run_with_questions(answers, typed, yes, terminal);
        (done, out, script)
    }

    #[test]
    fn one_yes_adds_the_key_when_a_sign_in_works() {
        let ask = |stamp: &str| Outcome { stamp: Some(stamp.into()), ..says(State::AddKey, "May Eva add a key?") };
        let steps = || vec![ask("one"), says(State::Connected, "")];
        let (done, out, script) = run(steps(), "y\n", false, true);
        assert_eq!(done, Ok(true));
        assert!(out.contains("this computer (laptop)") && out.contains("gpu-box"), "{out}");
        assert_eq!(*script.asked.borrow(), [("No".into(), false, None, true), ("To(\"one\")".into(), false, None, true)]);
        let (done, out, script) = run(steps(), "n\n", false, true);
        assert_eq!(done, Ok(false));
        assert!(out.contains("Nothing was changed.") && script.asked.borrow().len() == 1);
        // The way or the key is another one now: that is another question.
        let (done, _, script) = run(vec![ask("one"), ask("two"), says(State::Connected, "")], "y\ny\n", false, true);
        assert!(done == Ok(true) && script.asked.borrow()[2].0 == "To(\"two\")");
        assert_eq!(run(vec![ask("one"), ask("two")], "y\nn\n", false, true).0, Ok(false));
        assert_eq!(run(vec![says(State::Connected, "")], "", true, false).2.asked.borrow()[0].0, "Before");
        // Without a terminal nobody can say yes.
        assert!(run(steps(), "", false, false).0.unwrap_err().contains("--yes"));
    }

    #[test]
    fn a_new_key_is_never_taken_without_the_person() {
        let mut new = says(State::NewKey, "This is the key gpu-box shows.");
        new.fingerprint = Some("SHA256:demo".into());
        new.command = Some("ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub".into());
        let steps = || vec![new.clone(), says(State::Connected, "")];
        // Not even with --yes.
        let (done, _, script) = run(steps(), "", true, false);
        assert!(done.unwrap_err().contains("Only you can compare the key") && script.asked.borrow().len() == 1);
        let (done, out, script) = run(steps(), "yes\n", false, true);
        assert_eq!(done, Ok(true));
        assert!(out.contains("SHA256:demo") && out.contains("On gpu-box, run:"), "{out}");
        assert_eq!(script.asked.borrow()[1].2.as_deref(), Some("SHA256:demo"));
    }

    #[test]
    fn eva_notices_the_pasted_line_and_goes_on() {
        let mut line = says(State::Line, "Go to gpu-box, not this computer (laptop): open a terminal.");
        line.line = Some("the line".into());
        line.steps = vec!["Open a terminal there as mila.".into(), "Paste the line.".into()];
        line.carry = Some("Send it in a chat.".into());
        line.later = Some("The user name can be wrong.".into());
        let steps = || vec![line.clone(), line.clone(), says(State::NoAnswer, "away"), says(State::Connected, "")];
        let (done, out, script) = run(steps(), "", false, true);
        assert_eq!(done, Ok(true));
        assert_eq!(out.matches("the line\n").count(), 1, "{out}");
        assert_eq!(script.asked.borrow().iter().map(|a| a.1).collect::<Vec<_>>(), [false, true, true, true]);
        assert!(out.contains("1. Open a terminal there as mila.\n2. Paste the line.\n") && out.contains("Send it in a chat."), "{out}");
        assert!(!out.contains("The user name can be wrong."), "not yet");
        // After some looks in vain it says once what else can be wrong.
        let mut long = vec![line.clone(); 7];
        long.push(says(State::Connected, ""));
        assert_eq!(run(long, "", false, true).1.matches("The user name can be wrong.").count(), 1);
        // A program gets the line and is told to come back.
        let (done, out, script) = run(steps(), "", false, false);
        assert!(done.unwrap_err().contains("run this again") && out.contains("the line"));
        assert_eq!(script.asked.borrow().len(), 1);
    }

    #[test]
    fn one_walk_shows_the_key_and_brings_the_line() {
        let mut new = says(State::NewKey, "This is the key windows-box shows.");
        (new.fingerprint, new.line) = (Some("SHA256:demo".into()), Some("the line".into()));
        new.steps = vec!["Paste the line.".into()];
        let (done, out, script) = run(vec![new, says(State::Line, "again"), says(State::Connected, "")], "y\n", false, true);
        assert_eq!(done, Ok(true));
        assert!(out.contains("1. Paste the line.\n\nthe line\n") && !out.contains("again"), "{out}");
        assert!(out.contains("Eva looks every few seconds") && out.contains("run eva machines pair gpu-box when you pasted it"), "{out}");
        assert!(!script.asked.borrow()[1].1, "after the yes Eva tries own keys first");
        assert!(script.asked.borrow()[2].1, "when own keys do not work Eva waits for the line and does not show it again");
    }

    #[test]
    fn a_computer_that_does_not_answer_comes_with_steps() {
        let mut off = says(State::NoAnswer, "gpu-box does not answer.");
        off.steps = vec!["Check that it is on.".into(), "Switch SSH on there.".into()];
        assert_eq!(run(vec![off], "", false, true).0.unwrap_err(), "gpu-box does not answer.\n- Check that it is on.\n- Switch SSH on there.");
    }

    #[test]
    fn a_changed_key_ends_it_with_the_command() {
        let mut changed = says(State::ChangedKey, "gpu-box shows another key than before.");
        changed.command = Some("eva machines remove gpu-box --yes\neva machines pair gpu-box".into());
        let (done, _, _) = run(vec![changed], "y\ny\n", true, true);
        assert_eq!(done.unwrap_err(), "gpu-box shows another key than before.\n  eva machines remove gpu-box --yes\n  eva machines pair gpu-box");
    }

    fn link(from: &str, to: &str, way: Way, why: Option<&str>) -> Link {
        Link { from: from.into(), to: to.into(), way, why: why.map(str::to_owned), line: None, ends: (0, 0) }
    }

    #[test]
    fn the_plan_names_every_new_direction_and_what_it_means() {
        let plan = Plan { computers: Vec::new(), links: vec![
            link("laptop", "gpu-box", Way::Works, None),
            link("gpu-box", "windows-box", Way::Missing, None),
            link("windows-box", "laptop", Way::Cannot, Some("SSH is switched off on laptop.")),
        ] };
        assert_eq!(shown(&plan), format!(
            "windows-box cannot sign in to laptop yet. SSH is switched off on laptop.\nNew after your yes:\n  gpu-box can sign in to windows-box\n{}", Plan::MEANS));
        // A computer that nobody signed in to comes with the command that does it.
        assert_eq!(with_command("Eva has not signed in there yet.", Some("eva machines pair windows-box")), "Eva has not signed in there yet. Run: eva machines pair windows-box");
        let mut pasted = link("gpu-box", "laptop", Way::Cannot, Some("Paste this."));
        pasted.line = Some("the line".into());
        assert_eq!(after(&pasted), "gpu-box cannot sign in to laptop yet. Paste this.\n\nthe line\n");
    }

    #[test]
    fn only_a_person_and_only_the_words_of_the_command_introduce_computers() {
        let home = tempfile::tempdir().unwrap();
        let machines = Machines::new(home.path(), eva_machines::SystemHost::new());
        let eva = crate::overview_cmd::tests::Fake::default();
        let look = json!({"do": DO, "ask": {"step": "look"}}).to_string();
        let ask = |sent: &str, agent| introduced(&machines, &eva, sent.as_bytes(), agent, Some("192.0.2.20 5000 192.0.2.10 22")).0;
        assert_eq!(ask(&look, true), json!({"no": "not_allowed"}));
        assert_eq!(ask(&look, false), json!({"ok": true, "answer": [], "you": "192.0.2.20"}));
        assert_eq!(ask(r#"{"do":"open"}"#, false), json!({"no": "unreadable"}));
        assert_eq!(ask(r#"{"do":"introduce","ask":{"step":"later"}}"#, false), json!({"no": "unknown"}));
        assert!(eva.calls.borrow().is_empty(), "a look is no activity");
        // A step that changes something is written down, also when it fails.
        eva.answers.borrow_mut().push(Ok(json!({"ok": true})));
        let print = "SHA256:demo";
        let let_in = json!({"do": DO, "ask": {"step": "let_in", "print": print, "key": "no key"}}).to_string();
        assert_eq!(ask(&let_in, false), json!({"no": "failed"}));
        assert_eq!(eva.calls.borrow()[0].1, json!({"do": "introduced", "done": false}));
    }

    #[test]
    fn after_new_key_with_line_tries_own_keys_before_waiting() {
        let mut new = says(State::NewKey, "This is the key gpu-box shows.");
        (new.fingerprint, new.line) = (Some("SHA256:demo".into()), Some("the line".into()));
        new.steps = vec!["Paste the line.".into()];
        // Person's own key works right after confirming the host key: no waiting for paste.
        let (done, out, script) = run(vec![new.clone(), says(State::Connected, "")], "y\n", false, true);
        assert_eq!(done, Ok(true));
        assert!(!script.asked.borrow()[1].1, "must try person's own keys first (pasted = false)");
        assert_eq!(script.asked.borrow()[1].2.as_deref(), Some("SHA256:demo"));
        assert!(!out.contains("Eva looks every few seconds"), "{out}");

        // When person's own keys do not work either, Eva falls back to waiting without re-printing the line.
        let (done, out, script) = run(
            vec![new, says(State::Line, "again"), says(State::Connected, "")],
            "y\n",
            false,
            true,
        );
        assert_eq!(done, Ok(true));
        assert!(!script.asked.borrow()[1].1, "first try after yes checks own keys");
        assert!(script.asked.borrow()[2].1, "after State::Line Eva waits for pasted key");
        assert_eq!(out.matches("the line\n").count(), 1, "{out}");
        assert!(!out.contains("again"), "{out}");
        assert!(out.contains("Eva looks every few seconds"), "{out}");
    }

    #[test]
    fn new_key_question_repeats_fingerprint() {
        let mut new = says(State::NewKey, "This is the key windows-box shows.");
        new.fingerprint = Some("SHA256:winDemo".into());
        new.line = Some("x".repeat(4850));
        new.steps = vec!["Paste the line.".into()];
        let (done, _, _, questions) = run_with_questions(vec![new, says(State::Connected, "")], "y\n", false, true);
        assert_eq!(done, Ok(true));
        assert_eq!(questions.len(), 1);
        assert!(
            questions[0].contains("Do both show the same key") && questions[0].contains("SHA256:winDemo"),
            "question was: {:?}",
            questions[0]
        );
    }
}
