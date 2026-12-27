//! What the tools of Eva Native did in a turn. Only this counts as progress and as a proof, never
//! what the model says about it.
use super::truncate_title;
use crate::other_evas::tools::{is_from_a_command, is_not_done, LOOK, WORK};
use eva_harness::{
    can_check, is_from_a_program, is_no_change_output, reading_checks, ToolOutput, ASK_USER_NAME, UPDATE_TODO_NAME,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};

const WORDS: usize = 120;
const SHOWS: usize = 160;
/// How much of a check the last look at a goal gets to see.
const PROOF_LINES: usize = 8;
const FILES: usize = 60;

/// A step that shows that something works: what ran, and the end of what it printed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Proof {
    pub(crate) what: String,
    pub(crate) shows: String,
}

/// A step that did not work, and the end of what it said.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Miss {
    pub(crate) what: String,
    pub(crate) why: String,
    pub(crate) times: u32,
}

impl Miss {
    /// The same step with the same result. Times and counts in the result may differ.
    pub(super) fn same(&self, other: &Self) -> bool {
        let words = |text: &str| text.chars().filter(|c| !c.is_ascii_digit()).collect::<String>();
        self.what == other.what && words(&self.why) == words(&other.why)
    }
}

/// What stands between the last change and a task that is done.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Evidence {
    /// A file that changed after the last check.
    changed: Option<String>,
    /// That file is a program, so reading it again proves nothing.
    runs: bool,
    check: Option<Proof>,
    /// The last step that worked, for a task that changes no file.
    last: Option<Proof>,
    /// An agent on another computer got work, and its result was not read yet.
    handed_over: bool,
    /// The last check, when it failed.
    pub(super) failing: Option<String>,
    /// The same for each other computer. What passes here says nothing about a failure there.
    failing_there: BTreeMap<String, String>,
    /// The files that the agent wrote, for the last look at a goal.
    pub(super) wrote: Vec<String>,
}

impl Evidence {
    /// The step that proves a task, or why nothing does.
    pub(super) fn proof(&self) -> Result<Proof, String> {
        if let Some(what) = self.failing.iter().chain(self.failing_there.values()).next() {
            return Err(format!("`{what}` failed and has not passed since."));
        }
        if let Some(file) = &self.changed {
            return Err(format!("{file} changed, and nothing has checked it since."));
        }
        self.check.clone().or_else(|| self.last.clone()).ok_or_else(|| "No step has shown it yet.".into())
    }
}

/// Whether a step of `tool` may run, and the words of its question.
#[derive(Clone, Debug)]
struct Answer {
    tool: String,
    what: String,
    may_run: bool,
}

/// The steps of one turn.
#[derive(Clone, Debug, Default)]
pub(super) struct Ledger {
    pub(super) evidence: Evidence,
    /// One number for each step that worked.
    pub(super) worked: Vec<u64>,
    pub(super) missed: Vec<Miss>,
    /// What worked, so that an earlier failure of the same step is settled.
    pub(super) fixed: Vec<String>,
    /// Steps that a rule or the person refused. They are not failures: no other way may go around them.
    pub(super) refused: Vec<String>,
    /// Steps that waited for a yes until the time to answer was over.
    pub(super) unanswered: Vec<String>,
    /// The person said no to one of them.
    pub(super) declined: bool,
    /// The last answer to a question about a step.
    answer: Option<Answer>,
    /// Steps that did not run because of such an answer.
    held: Vec<u64>,
}

impl Ledger {
    /// For a turn that goes on from `evidence`.
    pub(super) fn of(evidence: Option<Evidence>) -> Self {
        Self { evidence: evidence.unwrap_or_default(), ..Self::default() }
    }

    /// Somebody or a rule decided about a step of this tool. `what` are the words of the question.
    pub(super) fn decided(&mut self, tool: &str, what: String, may_run: bool) {
        self.answer = Some(Answer { tool: tool.into(), what, may_run });
    }

    pub(super) fn forget_answer(&mut self) {
        self.answer = None;
    }

    /// Whether this step only failed because it was not allowed to run. That is no way that failed,
    /// and nobody may look for another one.
    fn is_held(&mut self, answer: Option<&Answer>, step: u64) -> bool {
        match answer {
            Some(answer) if answer.may_run => self.held.retain(|held| *held != step),
            Some(_) => self.held.push(step),
            None => {}
        }
        self.held.contains(&step)
    }

    pub(super) fn ran(&mut self, tool: &str, args: &Value, output: &ToolOutput) {
        if matches!(tool, UPDATE_TODO_NAME | ASK_USER_NAME | "load_tools" | "read_skill") {
            return;
        }
        let answer = self.answer.take().filter(|answer| answer.tool == tool);
        if self.is_held(answer.as_ref(), number(tool, args)) && output.is_error {
            return;
        }
        // A command on another computer checks that computer, and nothing on this one.
        let there = (tool == WORK && args["do"] == "run").then(|| computer(args).to_lowercase());
        let command = tool == "run_command" || there.is_some();
        let checks = match there {
            Some(_) => can_check(&json!({"program": "sh", "args": ["-c", args["command"]]})),
            None => command && can_check(args) || tool == crate::harness_chat::PLUGIN_CALL,
        };
        let what = words(tool, args);
        if output.is_error {
            // A command that never started checked nothing.
            let started = if there.is_some() { is_from_a_command(&output.content) } else { !command || is_from_a_program(&output.content) };
            if checks && started {
                match there {
                    Some(computer) => drop(self.evidence.failing_there.insert(computer, what.clone())),
                    None => self.evidence.failing = Some(what.clone()),
                }
            }
            let miss = Miss { what, why: format!("{}. {}", output.summary, end_of(&output.content)), times: 1 };
            match self.missed.iter_mut().find(|known| known.same(&miss)) {
                Some(known) => known.times += 1,
                None => self.missed.push(miss),
            }
            return;
        }
        if tool == LOOK && is_not_done(&output.content) {
            return;
        }
        self.worked.push(number(tool, args));
        self.missed.retain(|miss| miss.what != what);
        self.fixed.push(what.clone());
        // The question about it can have named it in other words, and it is no longer without an answer.
        self.fixed.extend(answer.map(|answer| answer.what).filter(|asked| *asked != what));
        // Only the result of work that was handed over can show something, not the list of what runs.
        if tool == WORK && there.is_none() {
            let ends = matches!(args["do"].as_str(), Some("interrupt" | "stop"));
            (self.evidence.handed_over, self.evidence.last) = (!ends, None);
            return;
        }
        if tool == LOOK && args["what"] == "read" {
            self.evidence.handed_over = false;
        } else if tool == LOOK && self.evidence.handed_over {
            return;
        }
        let proof = Proof { what, shows: if command { last_lines(&output.content) } else { String::new() } };
        let path = args["path"].as_str().unwrap_or_default();
        let seen = &mut self.evidence;
        match tool {
            "write_file" | "edit_file" if !is_no_change_output(output) => {
                seen.runs = !reading_checks(path) || seen.runs && seen.changed.is_some();
                seen.changed = Some(path.to_string());
                if seen.wrote.len() < FILES && !seen.wrote.iter().any(|known| known == path) {
                    seen.wrote.push(path.to_string());
                }
                seen.check = None;
            }
            "read_file" if !seen.runs && seen.changed.as_deref() == Some(path) => {
                seen.changed = None;
                seen.check = Some(proof.clone());
            }
            _ if there.is_some() => {
                if checks {
                    seen.failing_there.remove(&there.unwrap_or_default());
                    seen.check = Some(proof.clone());
                }
            }
            _ if checks => {
                (seen.changed, seen.runs, seen.failing) = (None, false, None);
                seen.check = Some(proof.clone());
            }
            _ => {}
        }
        seen.last = Some(proof);
    }
}

fn number(tool: &str, args: &Value) -> u64 {
    let mut hasher = DefaultHasher::new();
    (tool, args.to_string()).hash(&mut hasher);
    hasher.finish()
}

/// A step in a few words. The same step always gets the same ones.
pub(super) fn words(tool: &str, args: &Value) -> String {
    let path = args["path"].as_str().unwrap_or("the folder");
    let text = match tool {
        "run_command" => {
            let line = eva_approvals::command_line(args);
            match args["cwd"].as_str().filter(|dir| !matches!(*dir, "" | ".")) {
                Some(dir) => format!("{line} (in {dir})"),
                None => line,
            }
        }
        "write_file" | "edit_file" => format!("change {path}"),
        "read_file" => format!("read {path}"),
        "read_page" => format!("open {}", args["url"].as_str().map(eva_turns::url_host_only).unwrap_or_default()),
        "search_web" => format!("search the web for {}", args["query"].as_str().unwrap_or_default()),
        crate::harness_chat::PLUGIN_CALL => format!("use {}: {}", args["app"].as_str().unwrap_or("an app"), args["tool"].as_str().or(args["name"].as_str()).unwrap_or_default()),
        WORK => return at_work(args),
        LOOK => match args["what"].as_str() {
            Some("read") => format!("read {} on {}", session(args), computer(args)),
            _ => format!("look at {}", computer(args)),
        },
        _ => tool.replace('_', " "),
    };
    in_one_line(&text, WORDS)
}

fn in_one_line(text: &str, most: usize) -> String {
    truncate_title(&text.split_whitespace().collect::<Vec<_>>().join(" "), most)
}

/// As the person calls it.
fn computer(args: &Value) -> &str {
    args["computer"].as_str().map(str::trim).unwrap_or("another computer")
}

fn session(args: &Value) -> String {
    args["session"].as_str().map_or("the agent".into(), |id| format!("session {id}"))
}

/// Work on another computer. The person and the agent have to know which step is meant, so a long
/// command is shortened and its place is not.
fn at_work(args: &Value) -> String {
    let project = args["project"].as_str().map(|name| format!(" in {name}")).unwrap_or_default();
    let place = in_one_line(&format!("on {}{project}", computer(args)), WORDS / 2);
    let what = match args["do"].as_str().unwrap_or_default() {
        "run" => args["command"].as_str().unwrap_or_default().to_string(),
        "start" => format!("start an agent {place}"),
        "say" => format!("write to {} {place}", session(args)),
        "continue" => format!("go on with {} {place}", session(args)),
        verb => format!("{verb} {} {place}", session(args)),
    };
    match (args["do"].as_str(), args["message"].as_str()) {
        (Some("run"), _) => format!("{} {place}", in_one_line(&what, WORDS - place.chars().count() - 1)),
        (_, Some(message)) => in_one_line(&format!("{what}: {message}"), WORDS),
        _ => in_one_line(&what, WORDS),
    }
}

/// The last lines of a check, one below the other.
fn last_lines(content: &str) -> String {
    let telling = |line: &&str| !line.starts_with("[eva:") && !matches!(*line, "stdout:" | "stderr:") && line.chars().any(char::is_alphanumeric);
    let mut lines: Vec<String> = content.lines().rev().map(str::trim).filter(telling).take(PROOF_LINES).map(|line| truncate_title(line, SHOWS)).collect();
    lines.reverse();
    lines.join("\n")
}

/// The last line of a result, which says how a test or a build ended.
fn end_of(content: &str) -> String {
    let line = content.lines().rev().map(str::trim).find(|line| !line.starts_with("[eva:") && line.chars().any(char::is_alphanumeric));
    truncate_title(line.unwrap_or_default(), SHOWS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn command(ledger: &mut Ledger, line: &str, ok: bool, says: &str) {
        let mut words = line.split(' ');
        let args = json!({"program": words.next(), "args": words.collect::<Vec<_>>()});
        let content = format!("exit status: {}\nstdout:\n{says}\n", i32::from(!ok));
        let summary = if ok { "exit 0" } else { "exit 1" };
        ledger.ran("run_command", &args, &ToolOutput { content, is_error: !ok, summary: summary.into(), pictures: Vec::new(), change: None });
    }

    fn file(ledger: &mut Ledger, tool: &str, path: &str) {
        ledger.ran(tool, &json!({"path": path}), &ToolOutput::ok("text", "Wrote it"));
    }

    #[test]
    fn a_task_is_proven_by_a_check_after_the_last_change() {
        let mut ledger = Ledger::default();
        assert!(ledger.evidence.proof().unwrap_err().contains("No step"));
        file(&mut ledger, "write_file", "src/sum.py");
        assert_eq!(ledger.evidence.proof().unwrap_err(), "src/sum.py changed, and nothing has checked it since.");
        // Looking at a program and listing the folder prove nothing.
        file(&mut ledger, "read_file", "src/sum.py");
        command(&mut ledger, "ls -la", true, "sum.py");
        assert!(ledger.evidence.proof().is_err());
        command(&mut ledger, "python3 -m unittest", false, "FAILED (failures=1)");
        assert_eq!(ledger.evidence.proof().unwrap_err(), "`python3 -m unittest` failed and has not passed since.");
        command(&mut ledger, "python3 -m unittest", true, "Ran 3 tests\n\nOK");
        assert_eq!(ledger.evidence.proof().unwrap(), Proof { what: "python3 -m unittest".into(), shows: "exit status: 0\nRan 3 tests\nOK".into() });
        // A text for people is checked by reading it again.
        file(&mut ledger, "write_file", "notes.md");
        assert!(ledger.evidence.proof().is_err());
        file(&mut ledger, "read_file", "notes.md");
        assert_eq!(ledger.evidence.proof().unwrap().what, "read notes.md");
        // A program and a text changed together still need the program to run.
        file(&mut ledger, "write_file", "src/sum.py");
        file(&mut ledger, "write_file", "notes.md");
        file(&mut ledger, "read_file", "notes.md");
        assert!(ledger.evidence.proof().is_err());
        assert_eq!(ledger.evidence.wrote, ["src/sum.py", "notes.md"]);
    }

    #[test]
    fn a_failure_counts_until_the_step_works() {
        let mut ledger = Ledger::default();
        command(&mut ledger, "make demo", false, "took 12 ms\nerror 2");
        command(&mut ledger, "make demo", false, "took 90 ms\nerror 3");
        assert_eq!((ledger.missed.len(), ledger.missed[0].times), (1, 2));
        command(&mut ledger, "make demo", true, "ok");
        assert!(ledger.missed.is_empty());
        // A program that is not here is a way that failed, and no check that did.
        ledger.ran("run_command", &json!({"program": "maker", "args": ["demo"]}), &ToolOutput::err("could not start maker"));
        assert_eq!(ledger.missed[0].what, "maker demo");
        assert_eq!(ledger.evidence.failing, None);
    }

    fn on_box(what: &str, more: Value) -> Value {
        let mut args = json!({"computer": "gpu-box", "do": what});
        args.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        args
    }

    #[test]
    fn a_check_on_another_computer_counts_there_and_not_here() {
        let mut ledger = Ledger::default();
        let test = on_box("run", json!({"command": "make test"}));
        ledger.ran(WORK, &test, &ToolOutput::err("Eva cannot reach gpu-box now."));
        assert!(ledger.evidence.proof().unwrap_err().contains("No step"), "it never ran");
        ledger.ran(WORK, &test, &ToolOutput::err("It ended with code 1 on gpu-box. Output:\nFAILED (errors=1)"));
        let failed = "`make test on gpu-box` failed and has not passed since.";
        assert_eq!(ledger.evidence.proof().unwrap_err(), failed);
        // It passes here, and something else works there.
        command(&mut ledger, "make test", true, "OK");
        ledger.ran(WORK, &on_box("run", json!({"command": "ls -la"})), &ToolOutput::ok("It worked on gpu-box. Output:\nnotes.md", ""));
        assert_eq!(ledger.evidence.proof().unwrap_err(), failed);
        ledger.ran(WORK, &test, &ToolOutput::ok("It worked on gpu-box. Output:\nRan 3 tests\nOK", ""));
        assert_eq!(ledger.evidence.proof().unwrap(), Proof { what: "make test on gpu-box".into(), shows: "It worked on gpu-box. Output:\nRan 3 tests\nOK".into() });
        // And what passes there has not checked a file that changed here.
        file(&mut ledger, "write_file", "src/sum.py");
        ledger.ran(WORK, &test, &ToolOutput::ok("It worked on gpu-box, without output.", ""));
        assert_eq!(ledger.evidence.proof().unwrap_err(), "src/sum.py changed, and nothing has checked it since.");
        // A goal that an older Eva saved has none of this.
        assert_eq!(serde_json::from_value::<Evidence>(json!({"failing": null})).unwrap(), Evidence::default());
    }

    #[test]
    fn work_that_was_handed_over_is_no_proof_before_it_is_done() {
        let mut ledger = Ledger::default();
        let overview = json!({"computer": "gpu-box"});
        ledger.ran(LOOK, &overview, &ToolOutput::ok("Projects on gpu-box: demo-repo", ""));
        assert_eq!(ledger.evidence.proof().unwrap().what, "look at gpu-box");
        ledger.ran(WORK, &on_box("start", json!({"message": "Run the tests."})), &ToolOutput::ok("Eva Native works on it now on gpu-box.", ""));
        ledger.ran(LOOK, &overview, &ToolOutput::ok("One session works on gpu-box.", ""));
        assert!(ledger.evidence.proof().is_err());
        assert_eq!(ledger.worked.len(), 3);
        let read = json!({"computer": "gpu-box", "what": "read"});
        for now in ["The agent still works. Read again when you need its answer.", "The agent waits:\n- A question, request r1: \"Which one?\"."] {
            ledger.ran(LOOK, &read, &ToolOutput::ok(format!("From session ws_1 on gpu-box:\nPerson: Run the tests.\n{now}"), ""));
        }
        assert_eq!((ledger.worked.len(), ledger.evidence.proof().is_err()), (3, true));
        ledger.ran(LOOK, &read, &ToolOutput::ok("From session ws_1 on gpu-box:\nAgent: OK\nThe agent is done. The session is still open.", ""));
        assert_eq!(ledger.evidence.proof().unwrap().what, "read the agent on gpu-box");
        // After a stop no result comes, and the list shows that it ended.
        ledger.ran(WORK, &on_box("stop", json!({})), &ToolOutput::ok("The session on gpu-box has ended.", ""));
        assert!(ledger.evidence.proof().is_err());
        ledger.ran(LOOK, &overview, &ToolOutput::ok("Nothing runs on gpu-box.", ""));
        assert_eq!(ledger.evidence.proof().unwrap().what, "look at gpu-box");
    }

    #[test]
    fn a_step_that_was_not_allowed_is_no_way_that_failed() {
        let mut ledger = Ledger::default();
        let push = on_box("run", json!({"command": "git push"}));
        let no = ToolOutput::err("The person said no. Do not try it in another way.");
        ledger.decided(WORK, String::new(), false);
        ledger.ran(WORK, &push, &no);
        // The same call once more is answered without a question.
        ledger.ran(WORK, &push, &no);
        ledger.decided(crate::harness_chat::PLUGIN_CALL, "Notes: Add a note".into(), false);
        ledger.ran(crate::harness_chat::PLUGIN_CALL, &json!({"app": "notes", "tool": "add"}), &ToolOutput::err("Cannot use Notes: the user said no."));
        assert!(ledger.missed.is_empty() && ledger.evidence == Evidence::default(), "{ledger:?}");
        // After a late yes it really ran, and failed.
        ledger.decided(WORK, String::new(), true);
        ledger.ran(WORK, &push, &ToolOutput::err("It ended with code 1 on gpu-box, without output."));
        assert_eq!(ledger.missed[0].what, "git push on gpu-box");
        // An app names its step in its own words. When it ran, both are settled.
        ledger.decided(crate::harness_chat::PLUGIN_CALL, "Notes: Add a note".into(), true);
        ledger.ran(crate::harness_chat::PLUGIN_CALL, &json!({"app": "notes", "tool": "add"}), &ToolOutput::ok("Added.", ""));
        assert_eq!(ledger.fixed, ["use notes: add", "Notes: Add a note"]);
        // The gate stopped one command. The next one ran, so its failure counts.
        ledger.decided("run_command", String::new(), false);
        ledger.forget_answer();
        command(&mut ledger, "make test", false, "exit code: 1\nFAILED");
        assert_eq!(ledger.evidence.failing.as_deref(), Some("make test"));
    }

    #[test]
    fn two_steps_on_another_computer_never_have_the_same_words() {
        let long = "x".repeat(200);
        let steps = [
            (on_box("run", json!({"command": "touch ../one.txt"})), "touch ../one.txt on gpu-box"),
            (on_box("run", json!({"command": "make", "project": "demo-repo"})), "make on gpu-box in demo-repo"),
            (on_box("start", json!({"message": "Run the tests.", "project": "demo-repo"})), "start an agent on gpu-box in demo-repo: Run the tests."),
            (on_box("say", json!({"message": "Go on.", "session": "ws_1"})), "write to session ws_1 on gpu-box: Go on."),
            (on_box("stop", json!({})), "stop the agent on gpu-box"),
        ];
        for (args, expected) in steps {
            assert_eq!(words(WORK, &args), expected);
        }
        let shown = words(WORK, &on_box("run", json!({"command": long})));
        assert!(shown.ends_with("… on gpu-box") && shown.chars().count() <= WORDS, "{shown}");
    }
}
